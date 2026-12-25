// The screen page's driver, wake/app/screen.js, in development mode, for stage 3's build step 1
// (the silent port way, the link): form 2 of the start and the offer, the page's one try of it
// with its fall back to form 1 after 4 s, what the page learns from hello's away, the path's label
// beside the delay figure, the Test panel's new row, and the report's forms and path. The driver
// runs in Node on the stand-in browser of harness.mjs and the test plays the helper (play.mjs).
// Nothing listens on a port and nothing touches the network: every post ends in the stand-in fetch.
// The tests run in order: what the page learns of the helper in one is what the next starts with,
// and reload() gives a page that knows nothing again.
// Run alone: node --test tests/wake/screen-page/away-dev.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { advance, browser, clock, load, plan, realWait, reload, seen, settle, state, until } from './harness.mjs';
import { HELLO, HELLO_CTL, assertOver, event, player, stateText } from './play.mjs';

browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic, ui } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const dev = () => globalThis.window.screenDev;
const UP = '/dev-ntfy/rws-devBondUp0000000000000';
const NO_ANSWER = "No answer from the PC. It may be asleep, or the screen helper isn't running.";
/** The hello of a helper that reads form 2: stage 3 adds "away":1, last. */
const HELLO_AWAY = HELLO_CTL.replace('}', ',"away":1}');
const pathText = (k) => JSON.stringify({ y: 'path', k });
const nowS = () => Math.floor(clock.wall / 1000);
/** The starts the page published since `from`, opened, in order. */
const startsSince = async (from) => {
  const calls = seen.fetches.slice(from).filter((call) => call.url === UP);
  return (await Promise.all(calls.map((call) => p.readUp(call)))).filter((m) => m.y === 'start');
};

/**
 * The page loaded again: a new run of the driver, which knows nothing of the helper. It makes the
 * development bond's keys first, which the test can't see the end of, so it waits a moment.
 */
async function loadAgain() {
  await reload();
  await realWait(150);
  await settle();
}

/** A click on the panel's stage 3 row, on its button for `value` (a command or a mode). */
function pressAway(field, value) {
  const row = ui.panelAway();
  const button = row.children.find((b) => b.dataset[field] === value);
  assert.ok(button, `a button for ${value}`);
  row.fire('click', { target: button });
}

test("the test panel's new row: a button for each new command, posted as it is, and one for each of the stand-in's modes", async () => {
  assert.equal(els.panel.hidden, false);
  const row = ui.panelAway();
  assert.ok(row, 'the row is made when the panel is shown');
  assert.equal(els.panel.children.includes(row), true, 'it sits in the panel');
  // Build step 2: away on and code ok are gone; the new commands of its Rust parts are in.
  assert.deepEqual([...ui.AWAY_COMMANDS], [
    'away ask', 'ask day', 'ask week', 'ask open', 'ask done', 'away off', 'away end', 'pass late', 'still soon',
    'lock read on', 'lock read off', 'phone far', 'phone near', 'knock bad', 'form old', 'form new',
  ]);
  assert.deepEqual([...ui.OUTSIDE_BUTTONS], [...logic.OUTSIDE_MODES], "the stand-in's modes, as the page's logic names them");
  const commands = row.children.filter((b) => b.dataset.command);
  assert.deepEqual(commands.map((b) => [b.dataset.command, b.textContent]), ui.AWAY_COMMANDS.map((c) => [c, c]), 'each says its command');
  const modes = row.children.filter((b) => b.dataset.mode);
  assert.deepEqual(modes.map((b) => [b.dataset.mode, b.textContent]), ui.OUTSIDE_BUTTONS.map((m) => [m, `outside ${m}`]));
  for (const command of ui.AWAY_COMMANDS) {
    const fetches = seen.fetches.length;
    pressAway('command', command);
    assert.equal(seen.fetches.length, fetches + 1, command);
    const call = seen.fetches.at(-1);
    assert.equal(call.url, '/dev-ntfy/rws-dev-test');
    assert.equal(call.init.method, 'POST');
    assert.equal(call.init.body, command);
  }
  for (const mode of ui.OUTSIDE_BUTTONS) {
    const fetches = seen.fetches.length;
    pressAway('mode', mode);
    assert.equal(seen.fetches.length, fetches + 1, mode);
    const call = seen.fetches.at(-1);
    assert.equal(call.url, `/dev-outside/mode/${mode}`);
    assert.deepEqual(call.init, { method: 'POST', cache: 'no-store' }, 'no body, nothing else');
  }
  // A click between the buttons posts nothing; a word that is no mode is never sent.
  const fetches = seen.fetches.length;
  row.fire('click', { target: row });
  assert.equal(await dev().outside('bogus'), false);
  assert.equal(await dev().outside('../dev-ntfy/x'), false);
  assert.equal(seen.fetches.length, fetches);
  assert.equal(await dev().outside('slow'), true);
  plan.fetch.push('fail');
  assert.equal(await dev().outside('right'), false, 'a post that fails says so, and throws nothing');
  await settle();
  assert.equal(state(), 'ready');
});

test('a slow form 2 offer is taken after the fall back went', async () => {
  await p.fresh();
  const from = seen.fetches.length;
  const r = await p.toReply();
  assert.deepEqual(Object.keys(r.start), ['y', 'sid', 't', 'v'], 'a page that knows nothing tries form 2');
  assert.equal(r.start.v, 2);
  await advance(3900);
  assert.equal(seen.fetches.length, from + 1, 'no fall back before 4 s');
  await advance(100);
  await until(() => seen.fetches.length > from + 1, 'the fall back');
  const [, again] = await startsSince(from);
  assert.deepEqual(Object.keys(again), ['y', 'sid', 't'], "the fall back is exactly today's start");
  assert.equal(again.sid, r.start.sid, 'with the same sid');
  assert.ok(again.t > r.start.t, 'and a newer t');
  // The new helper was only slow: its form 2 offer for the first start comes now, and is taken.
  const pcs = seen.pcs.length;
  r.source.says(event(await p.sealDown({ y: 'offer', sid: r.start.sid, t: nowS(), sdp: 'v=0\r\n', away: false })));
  await until(() => seen.pcs.length > pcs, 'the link');
  await until(() => state() === 'linking', 'Linking');
  r.pc = seen.pcs.at(-1);
  assert.deepEqual(r.pc.config, { iceServers: [] }, 'iceServers: [] stays');
  await settle();
  p.linkUp(r);
  r.ctl.onmessage({ data: HELLO_AWAY });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  assert.equal(state(), 'live');
  assert.deepEqual(dev().report().forms, [2, 1]);
  els.close.fire('click');
  await assertOver(r);
  assert.equal((await startsSince(from)).length, 2, 'nothing more went');
});

test('with yes known from hello, form 2 has no fall back', async () => {
  await p.fresh();
  const from = seen.fetches.length;
  const r = await p.toReply();
  assert.equal(r.start.v, 2);
  await advance(7900);
  assert.equal(seen.fetches.length, from + 1, 'no fall back');
  await advance(100);
  assert.equal(state(), 'error');
  assert.equal(els.words.textContent, NO_ANSWER);
  await assertOver(r);
  assert.deepEqual(dev().report().forms, [2]);
});

test('path shown as Home or Direct beside the delay figure, nothing with no word', async () => {
  await p.fresh();
  const r = await p.toLinked();
  r.ctl.onmessage({ data: HELLO_AWAY });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  assert.equal(state(), 'live');
  await p.pass(r, 2100);
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · 24 Mb/s', 'no word, no label');
  r.ctl.onmessage({ data: pathText('home') });
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · Home · 24 Mb/s', 'shown at once');
  await p.pass(r, 1000);
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · Home · 24 Mb/s', 'and kept every second');
  r.ctl.onmessage({ data: pathText('direct') });
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · Direct · 24 Mb/s');
  r.ctl.onmessage({ data: pathText('home') });
  await p.pass(r, 1000);
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · Direct · 24 Mb/s', 'once direct, direct');
  assert.equal(dev().report().path, 'direct');
  assert.equal(state(), 'live');
  els.close.fire('click');
  assert.equal(els.pill.hidden, true);
  await assertOver(r);
});

test('a path word the page does not know shows nothing', async () => {
  await p.fresh();
  const r = await p.toLive();
  await p.pass(r, 2100);
  for (const k of ['relay', 'Home', '', 'away']) r.ctl.onmessage({ data: pathText(k) });
  r.ctl.onmessage({ data: '{"y":"path"}' });
  await p.pass(r, 1000);
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · 24 Mb/s');
  assert.equal(dev().report().path, null);
  assert.equal(state(), 'live', 'and the session goes on');
  els.close.fire('click');
  await assertOver(r);
});

test('the label shows before the picture, while it is held back', async () => {
  // toLive's hello above had no away: this page now knows its helper as an old one, until a reload.
  await loadAgain();
  await p.fresh();
  const r = await p.toLinked();
  r.ctl.onmessage({ data: HELLO_AWAY });
  assert.equal(els.pill.hidden, true, 'no pill before the picture with no word');
  r.ctl.onmessage({ data: pathText('direct') });
  assert.equal(els.pill.hidden, false);
  assert.equal(els.pillText.textContent, '– · – · – · Direct · –');
  assert.equal(state(), 'linking', 'no picture yet');
  // The page ends by its first-picture wait, as before.
  await advance(5000);
  assert.equal(state(), 'error');
  assert.equal(els.pill.hidden, true);
  await assertOver(r);
});

test('an offer with away and a sixth field is dropped, and never uses up the turn', async () => {
  await p.fresh();
  const r = await p.toReply();
  assert.equal(r.start.v, 2);
  const t = nowS();
  const pcs = seen.pcs.length;
  for (const extra of [{ relay: [] }, { x: 1 }, { v: 2 }]) {
    r.source.says(event(await p.sealDown({ y: 'offer', sid: r.start.sid, t, sdp: 'v=0\r\n', away: true, ...extra })));
  }
  r.source.says(event(await p.sealDown({ y: 'offer', sid: r.start.sid, t, sdp: 'v=0\r\n', away: 1 })));
  await realWait(40);
  assert.equal(state(), 'asking');
  assert.equal(seen.pcs.length, pcs, 'no link for any of them');
  r.source.says(event(await p.sealDown({ y: 'offer', sid: r.start.sid, t, sdp: 'v=0\r\n', away: true })));
  await until(() => seen.pcs.length > pcs, 'the link');
  await until(() => state() === 'linking', 'Linking');
  els.close.fire('click');
  await assertOver({ ...r, pc: seen.pcs.at(-1) });
});

test("a form 1 helper gets exactly today's start after 4 s", async () => {
  await loadAgain(); // A page that knows nothing of its helper.
  await p.fresh();
  const from = seen.fetches.length;
  const r = await p.toReply();
  assert.deepEqual(Object.keys(r.start), ['y', 'sid', 't', 'v']);
  // The older helper drops form 2 unread: nothing comes back.
  await advance(4000);
  await until(() => seen.fetches.length > from + 1, 'the fall back');
  const [, again] = await startsSince(from);
  assert.deepEqual(again, { y: 'start', sid: r.start.sid, t: again.t });
  assert.ok(again.t > r.start.t);
  // It answers that one, in form 1, and the session runs as today.
  r.source.says(event(await p.offerFor(again)));
  await until(() => state() === 'linking', 'Linking');
  r.pc = seen.pcs.at(-1);
  await until(() => seen.fetches.length > from + 2, 'the answer');
  p.linkUp(r);
  r.ctl.onmessage({ data: HELLO });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  assert.equal(state(), 'live');
  assert.deepEqual(dev().report().forms, [2, 1]);
  els.close.fire('click');
  await assertOver(r);
});

test('a second view starts with form 1 at once, and a form 2 offer to it is dropped', async () => {
  await p.fresh();
  const from = seen.fetches.length;
  const r = await p.toReply();
  assert.deepEqual(Object.keys(r.start), ['y', 'sid', 't'], 'the helper is known as an old one');
  const t = nowS();
  r.source.says(event(await p.sealDown({ y: 'offer', sid: r.start.sid, t, sdp: 'v=0\r\n', away: false })));
  await realWait(40);
  assert.equal(state(), 'asking', 'no form 2 start went, so no form 2 offer is taken');
  await advance(7900);
  assert.equal(seen.fetches.length, from + 1, 'no fall back from form 1');
  await advance(100);
  assert.equal(els.words.textContent, NO_ANSWER);
  await assertOver(r);
});

test('after a reload form 2 is tried again', async () => {
  await loadAgain();
  await p.fresh();
  const r = await p.toReply();
  assert.equal(r.start.v, 2);
  els.close.fire('click');
  await assertOver(r);
});
