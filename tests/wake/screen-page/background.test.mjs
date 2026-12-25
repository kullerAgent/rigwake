// The screen page's driver, wake/app/screen.js: the page in the background and its return
// (pause, resume, "Paused too long", "The link dropped"), the wake lock, and pagehide, in
// development mode. The driver runs in Node on the stand-in browser of harness.mjs (a faked
// DOM with document.hidden, clocks and timers moved by hand, fetch, EventSource,
// RTCPeerConnection and navigator), and the test plays the helper (play.mjs). Nothing listens
// on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/background.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  advance, browser, channel, clock, freeze, hide, load, pageHide, seen, settle, state, timers, unhide, until,
} from './harness.mjs';
import { BYE_CLOSED, HELLO, assertOver, byeText, event, player, stateText } from './play.mjs';

browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const PAUSE = '{"y":"pause"}';
const RESUME = '{"y":"resume"}';
const words = () => els.words.textContent;
const said = (r, text) => r.ctl.sent.filter((sent) => sent === text).length;
const pings = (r) => r.ctl.sent.filter((text) => text.includes('"ping"')).length;

/**
 * Answers every ping the page has sent since the last call, with the helper's clock as it was
 * halfway between the ping's sending and now: a pong that took its time on the way.
 */
function answerLate(r) {
  for (; r.pinged < r.ctl.sent.length; r.pinged++) {
    const m = JSON.parse(r.ctl.sent[r.pinged]);
    if (m.y === 'ping') r.ctl.onmessage({ data: JSON.stringify({ y: 'pong', id: m.id, t1: (m.t0 + clock.steady) / 2 + r.ahead }) });
  }
}

/** Lets `ms` pass as p.pass does, with the pongs answered late at the end of every step. */
async function passLate(r, ms, more = {}) {
  for (let t = 0; t < ms; t += 50) {
    await p.pass(r, 50, { pongs: false, ...more });
    answerLate(r);
  }
}

test('hidden, then back inside a minute', async () => {
  await p.fresh();
  const r = await p.toLive();
  await p.pass(r, 1000);
  const locks = seen.locks.length;
  hide();
  assert.equal(r.ctl.sent.at(-1), PAUSE);
  // Paused: the PC sends no frames, only its heartbeat. Nothing ends, and nothing reads Stalled.
  await p.pass(r, 30_000, { frames: false });
  assert.equal(state(), 'live');
  unhide();
  assert.equal(r.ctl.sent.at(-1), RESUME);
  assert.equal(state(), 'resuming');
  assert.equal(els.stageWords.textContent, 'Resuming…');
  await settle();
  assert.equal(seen.locks.length, locks + 1, 'the wake lock is taken again');
  assert.equal(seen.locks.at(-2).released, true, 'and the old one let go');
  await p.pass(r, 600, { frames: false });
  assert.equal(state(), 'resuming');
  p.showFrame(r);
  assert.equal(state(), 'live');

  // A page that was frozen for 59 s, its own clock too: back, and everything starts again.
  hide();
  freeze(59_000);
  unhide();
  assert.equal(state(), 'resuming');
  assert.equal(said(r, PAUSE), 2);
  assert.equal(said(r, RESUME), 2);
  await advance(0);
  await p.pass(r, 1000);
  assert.equal(state(), 'live');

  // A steady clock that stood still while the page was frozen makes no difference.
  hide();
  freeze(59_000, { steady: false });
  unhide();
  assert.equal(state(), 'resuming');
  await p.pass(r, 500);
  assert.equal(state(), 'live');
  els.close.fire('click');
  await settle();
  assert.equal(seen.locks.at(-1).released, true);
  await assertOver(r);
});

test('a return that resumes forgets the clock exchanges and pings quickly again', async () => {
  await p.fresh();
  const r = await p.toLive();
  await p.pass(r, 5000);
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · 24 Mb/s');
  // One ping is left waiting for its pong.
  await p.pass(r, 2000, { pongs: false });
  hide();
  // The page is frozen for 30 s and its steady clock stands still: the PC's clock is now 30 s
  // further ahead of it than every exchange so far says.
  freeze(30_000, { steady: false });
  r.ahead = 31_000;
  // From here on a pong takes 20 ms to come back, where before the return it took none: the
  // exchanges from before would win as the best ones, if they were kept.
  const before = pings(r);
  unhide();
  assert.equal(pings(r), before + 1, 'a ping goes out at once');
  assert.equal(r.ctl.sent.at(-1), RESUME);
  await advance(20);
  answerLate(r);
  await passLate(r, 750);
  assert.equal(pings(r), before + 4);
  await passLate(r, 50);
  assert.equal(pings(r), before + 5, 'five pings 200 ms apart, as at the start');
  await passLate(r, 1950);
  assert.equal(pings(r), before + 5);
  await passLate(r, 50);
  assert.equal(pings(r), before + 6, 'then one every 2 s');
  assert.equal(state(), 'live');
  // The delay is worked out from the new exchanges alone: one from before the return would
  // put it 30 s out.
  await passLate(r, 2000);
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · 24 Mb/s');
  els.pill.fire('click');
  const rows = Object.fromEntries(els.sheetRows.children.map((row) => [row.children[0].textContent, row.children[1].textContent]));
  assert.equal(rows['Round trip'], '20 ms');
  els.close.fire('click');
  await assertOver(r);
});

test('a return while linking starts the clock exchanges over, where a channel is open', async () => {
  await p.fresh();
  const r = await p.toLinking();
  // No channel yet: the return has nothing to send on, and starts no pings.
  const running = timers.size;
  hide();
  freeze(5000, { steady: false });
  unhide();
  assert.equal(timers.size, running, 'no ping timer is started');
  assert.equal(state(), 'linking');

  // The channel opens and the first ping goes out on it. Nothing has arrived yet, so the link
  // is not up. Then the page is frozen for 30 s, its steady clock standing still.
  r.ctl = channel('ctl');
  r.pc.ondatachannel({ channel: r.ctl });
  assert.equal(pings(r), 1);
  hide();
  freeze(30_000, { steady: false });
  r.ahead = 31_000;
  unhide();
  assert.equal(pings(r), 2, 'a ping goes out at once');
  assert.equal(r.ctl.sent.at(-1), RESUME);
  assert.equal(state(), 'linking');

  // The pong to the ping from before comes in only now, with the PC's clock as it was then.
  // It is something that arrived, so the link is up; but its ping is forgotten, and it makes
  // no clock exchange: as the quickest one it would put the delay 30 s out.
  const first = JSON.parse(r.ctl.sent[0]);
  r.ctl.onmessage({ data: JSON.stringify({ y: 'pong', id: first.id, t1: first.t0 + 1000 }) });
  r.pinged = 1;
  r.frames = 0;
  r.ctl.onmessage({ data: HELLO });
  r.ctl.onmessage({ data: stateText('live') });
  await advance(20);
  answerLate(r);
  // The helper's heartbeat is left out: this link's stand-in has no statistics to count.
  await passLate(r, 800, { heartbeat: false });
  assert.equal(pings(r), 6, 'five pings 200 ms apart, as at the start');
  assert.equal(state(), 'live');
  await passLate(r, 2500, { heartbeat: false });
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · –');
  els.pill.fire('click');
  const rows = Object.fromEntries(els.sheetRows.children.map((row) => [row.children[0].textContent, row.children[1].textContent]));
  assert.equal(rows['Round trip'], '20 ms');
  els.close.fire('click');
  await assertOver(r);

  // A channel that has closed by the return gets nothing: no ping, and no resume.
  await p.fresh();
  const q = await p.toLinking();
  q.ctl = channel('ctl');
  q.pc.ondatachannel({ channel: q.ctl });
  hide();
  q.ctl.readyState = 'closed';
  const sent = q.ctl.sent.length;
  unhide();
  assert.equal(q.ctl.sent.length, sent);
  assert.equal(state(), 'linking');
  els.close.fire('click');
  await assertOver(q);
});

test('back, and the picture never returns: the usual waits end it', async () => {
  await p.fresh();
  let r = await p.toLive();
  hide();
  await p.pass(r, 5000, { frames: false });
  unhide();
  await p.pass(r, 19_900, { frames: false });
  assert.equal(state(), 'resuming');
  await p.pass(r, 150, { frames: false });
  assert.equal(state(), 'ended');
  assert.equal(words(), 'The picture stopped.');
  await assertOver(r);

  // The link died while the page was away, and Chrome hasn't said so yet: 20 s of nothing after the return.
  await p.fresh();
  r = await p.toLive();
  await p.pass(r, 1100, { heartbeat: false });
  hide();
  freeze(30_000);
  unhide();
  await advance(0);
  await p.pass(r, 19_800, { frames: false, heartbeat: false, pongs: false });
  assert.equal(state(), 'resuming');
  await p.pass(r, 300, { frames: false, heartbeat: false, pongs: false });
  assert.equal(state(), 'ended');
  assert.equal(words(), 'The link dropped.');
  await assertOver(r);
});

test('back after more than a minute', async () => {
  await p.fresh();
  let r = await p.toLive();
  hide();
  freeze(60_001);
  unhide();
  assert.equal(state(), 'ended');
  assert.equal(words(), 'Paused too long.');
  assert.equal(els.mainButton.textContent, 'View again');
  assert.equal(said(r, RESUME), 0);
  assert.equal(r.ctl.sent.at(-1), BYE_CLOSED);
  await assertOver(r);

  // By the wall clock alone, when the page's own clock stood still.
  await p.fresh();
  r = await p.toLive();
  hide();
  freeze(61_000, { steady: false });
  unhide();
  assert.equal(words(), 'Paused too long.');
  await assertOver(r);

  // A page that wasn't frozen hears the helper's own bye, and doesn't say it back.
  await p.fresh();
  r = await p.toLive();
  hide();
  await p.pass(r, 60_000, { frames: false });
  assert.equal(state(), 'live', 'hidden for a minute and still up: the helper ends it, not the page');
  r.ctl.onmessage({ data: byeText('hidden') });
  assert.equal(state(), 'ended');
  assert.equal(words(), 'Paused too long.');
  assert.equal(said(r, BYE_CLOSED), 0);
  unhide();
  assert.equal(state(), 'ended');
  await assertOver(r);
});

test('back inside the minute with the link failed', async () => {
  await p.fresh();
  let r = await p.toLive();
  hide();
  await p.pass(r, 3000, { frames: false });
  await p.pass(r, 17_000, { frames: false, heartbeat: false, pongs: false });
  r.pc.connectionState = 'failed';
  r.pc.onconnectionstatechange();
  assert.equal(state(), 'live', 'failed ends nothing while the page is away');
  unhide();
  assert.equal(state(), 'ended');
  assert.equal(words(), 'The link dropped.');
  assert.equal(said(r, RESUME), 0);
  await assertOver(r);

  await p.fresh();
  r = await p.toLive();
  hide();
  r.pc.iceConnectionState = 'failed';
  unhide();
  assert.equal(words(), 'The link dropped.');
  await assertOver(r);
});

test('a hidden page that is up ends nothing by its clock', async () => {
  await p.fresh();
  const r = await p.toLive();
  hide();
  // 45 s of nothing at all, with the clock running: no silence, no "picture stopped".
  await p.pass(r, 45_000, { frames: false, heartbeat: false, pongs: false });
  assert.equal(state(), 'live');
  unhide();
  assert.equal(state(), 'resuming');
  els.close.fire('click');
  await assertOver(r);
});

test('hidden while asking or linking: the waits decide', async () => {
  await p.fresh();
  let r = await p.toReply();
  hide();
  await advance(7900);
  assert.equal(state(), 'asking');
  await advance(100);
  assert.equal(state(), 'error');
  assert.equal(words(), "No answer from the PC. It may be asleep, or the screen helper isn't running.");
  unhide();
  assert.equal(state(), 'error');
  await assertOver(r);

  // Hidden and back while asking; the session goes on to the picture, and nothing is said of it.
  await p.fresh();
  r = await p.toReply();
  hide();
  await advance(2000);
  unhide();
  const pcs = seen.pcs.length;
  const fetches = seen.fetches.length;
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs[pcs];
  await settle();
  p.linkUp(r);
  r.ctl.onmessage({ data: HELLO });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  assert.equal(state(), 'live');
  assert.equal(said(r, PAUSE) + said(r, RESUME), 0);
  els.close.fire('click');
  await assertOver(r);
});

test('the link comes up under a hidden page', async () => {
  await p.fresh();
  const r = await p.toLinking();
  hide();
  p.linkUp(r);
  assert.equal(said(r, PAUSE), 1, 'pause is said as soon as there is a channel to say it on');
  r.ctl.onmessage({ data: HELLO });
  r.ctl.onmessage({ data: stateText('live') });
  // No frame comes, and that is as it should be: nothing ends.
  await p.pass(r, 30_000, { frames: false });
  assert.equal(state(), 'linking');
  unhide();
  assert.equal(said(r, RESUME), 1);
  await p.pass(r, 4900, { frames: false });
  assert.equal(state(), 'linking', 'the first-frame wait starts again at the return');
  p.showFrame(r);
  assert.equal(state(), 'live');
  els.close.fire('click');
  await assertOver(r);

  // Hidden while linking, with the channel open before anything arrived; back before the link is up.
  await p.fresh();
  const q = await p.toLinking();
  q.ctl = channel('ctl');
  q.pc.ondatachannel({ channel: q.ctl });
  hide();
  unhide();
  assert.equal(said(q, PAUSE), 1);
  assert.equal(said(q, RESUME), 1, 'whoever heard pause hears resume');
  els.close.fire('click');
  await assertOver(q);
});

test('full screen is taken again at the first touch', async () => {
  // Full access, build step 1, "The rules for H": if Chrome dropped full screen while the app
  // was away, the page takes it again at the owner's first touch.
  await p.fresh();
  const r = await p.toLive();
  await settle();
  assert.equal(globalThis.document.fullscreenElement, els.root, 'View screen took full screen');
  hide();
  globalThis.document.fullscreenElement = null; // Chrome left it while the app was away.
  const asked = seen.fullScreen.asked;
  unhide();
  assert.equal(seen.fullScreen.asked, asked, 'not on the return itself: Chrome grants it only inside a touch');
  els.root.fire('pointerup', { target: els.stage });
  assert.equal(seen.fullScreen.asked, asked + 1);
  await settle();
  assert.equal(globalThis.document.fullscreenElement, els.root);
  // Once is enough.
  els.root.fire('pointerup', { target: els.stage });
  assert.equal(seen.fullScreen.asked, asked + 1);
  // Kept while the app was away: a touch asks for nothing.
  hide();
  unhide();
  els.root.fire('pointerup', { target: els.stage });
  assert.equal(seen.fullScreen.asked, asked + 1);
  // A touch before any return asks for nothing either.
  globalThis.document.fullscreenElement = null;
  els.root.fire('pointerup', { target: els.stage });
  assert.equal(seen.fullScreen.asked, asked + 1);
  els.close.fire('click');
  await assertOver(r);
});

test('pagehide ends the session quietly', async () => {
  await p.fresh();
  pageHide(); // With no session there is nothing to do.
  assert.equal(state(), 'ready');
  let r = await p.toLive();
  pageHide();
  assert.equal(state(), 'ready');
  assert.equal(r.ctl.sent.at(-1), BYE_CLOSED);
  await settle();
  assert.equal(r.pc.closed, true);
  await assertOver(r);

  r = await p.toReply();
  pageHide();
  assert.equal(state(), 'ready');
  await assertOver(r);
});
