// The screen page's driver, wake/app/screen.js: development mode's test panel, its posts to the
// test channel, and window.screenDev's report. The driver runs in Node on the stand-in browser
// of harness.mjs (a faked DOM with the panel's buttons, clocks and timers moved by hand, fetch,
// EventSource, RTCPeerConnection and navigator), and the test plays the helper (play.mjs).
// Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/dev-report.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ANSWER_SDP, advance, browser, keys as panelKeys, load, plan, response, seen, settle, state, until } from './harness.mjs';
import { HELLO, OFFER_SDP, assertOver, event, player, stateText } from './play.mjs';

browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const dev = () => globalThis.window.screenDev;
const TIMES = ['streamOpen', 'startSent', 'reply', 'answerSent', 'linked', 'firstFrame'];
const SHAPE = [
  'view', 'sizes', 'times', 'bestRoundTripMs', 'delayMs', 'frames', 'states', 'longestSilenceMs', 'sameSize',
  'control', 'touch', 'grant', 'sent', 'answer', 'target', 'tapMs',
  // Stage 3: the forms of the starts that went, and the path's word.
  'forms', 'path',
];

/** Every string anywhere in a value. */
function strings(value) {
  if (typeof value === 'string') return [value];
  if (value && typeof value === 'object') return Object.values(value).flatMap(strings);
  return [];
}

test('the panel is shown, and the report before any session is empty', () => {
  assert.equal(els.panel.hidden, false);
  assert.deepEqual(Object.keys(dev()), ['report', 'test', 'outside', 'play', 'record', 'still']);
  const report = dev().report();
  assert.deepEqual(Object.keys(report), SHAPE);
  assert.equal(report.view, 'ready');
  assert.deepEqual([report.forms, report.path], [[], null]);
  assert.deepEqual(report.sizes, { start: null, offer: null, answer: null, limit: logic.MAX_BODY });
  assert.deepEqual(report.times, Object.fromEntries(TIMES.map((name) => [name, null])));
  assert.deepEqual(report.frames, { shown: 0, dropped: null, lost: null, keyFrames: null });
  assert.deepEqual([report.bestRoundTripMs, report.delayMs, report.states, report.longestSilenceMs, report.sameSize], [null, null, [], 0, false]);
});

test('a panel button posts its text, unsealed, to the test channel', async () => {
  assert.ok(panelKeys.length > 0, 'the panel has buttons');
  for (const key of panelKeys) {
    const fetches = seen.fetches.length;
    key.fire('click');
    assert.equal(seen.fetches.length, fetches + 1);
    const call = seen.fetches.at(-1);
    assert.equal(call.url, '/dev-ntfy/rws-dev-test');
    assert.equal(call.init.method, 'POST');
    assert.equal(call.init.body, key.dataset.test);
  }
  await settle();
  assert.equal(await dev().test('drop 3'), true);
  assert.equal(seen.fetches.at(-1).init.body, 'drop 3');
  plan.fetch.push('fail');
  assert.equal(await dev().test('stop'), false, 'a post that fails says so, and throws nothing');
  plan.fetch.push({ status: 500 });
  assert.equal(await dev().test('stop'), false);
  assert.equal(state(), 'ready');
});

test('the report of a session: sizes, times from the tap, figures, states', async () => {
  await p.fresh();
  p.tap();
  await advance(300);
  const source = seen.sources.at(-1);
  plan.fetch.push('hold');
  let fetches = seen.fetches.length;
  source.opens();
  await until(() => seen.fetches.length > fetches, 'the start');
  const startCall = seen.fetches[fetches];
  await advance(200);
  startCall.resolve(response(200));
  await settle();
  await advance(400);
  const start = await p.readUp(startCall);
  const offer = await p.offerFor(start);
  const pcs = seen.pcs.length;
  fetches = seen.fetches.length;
  source.says(event(offer));
  await until(() => seen.fetches.length > fetches, 'the answer');
  const r = { source, start, startCall, pc: seen.pcs[pcs], answerCall: seen.fetches[fetches] };
  await settle();
  assert.equal(dev().report().view, 'linking');
  await advance(100);
  p.linkUp(r);
  r.ctl.onmessage({ data: HELLO });
  r.ctl.onmessage({ data: stateText('locked') });
  await advance(250);
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  assert.equal(state(), 'live');
  await p.pass(r, 3000);

  const report = dev().report();
  assert.deepEqual(Object.keys(report), SHAPE);
  assert.equal(report.view, 'live');
  assert.deepEqual(report.sizes, {
    start: startCall.init.body.length, offer: offer.length, answer: r.answerCall.init.body.length, limit: logic.MAX_BODY,
  });
  assert.deepEqual(report.times, { streamOpen: 300, startSent: 500, reply: 900, answerSent: 900, linked: 1000, firstFrame: 1250 });
  assert.ok(report.bestRoundTripMs >= 0 && report.bestRoundTripMs <= 50, `round trip ${report.bestRoundTripMs}`);
  assert.ok(report.delayMs > 25 && report.delayMs < 45, `delay ${report.delayMs}`);
  assert.equal(report.frames.shown, r.frames);
  assert.deepEqual([report.frames.dropped, report.frames.lost, report.frames.keyFrames], [0, 0, 1]);
  assert.deepEqual(report.states, ['locked', 'live']);
  assert.ok(report.longestSilenceMs <= 300, `silence ${report.longestSilenceMs}`);
  assert.equal(report.sameSize, true);
  // The first start of this page went in form 2, and was answered before any fall back.
  assert.deepEqual([report.forms, report.path], [[2], null]);
  // Nothing in it but figures, the view's name and the helper's states.
  assert.deepEqual(strings(report), ['live', 'locked', 'live']);
  const text = JSON.stringify(report);
  for (const secret of ['rws-', 'fingerprint', start.sid, OFFER_SDP.slice(0, 12), ANSWER_SDP.slice(0, 12)]) {
    assert.equal(text.includes(secret), false);
  }

  // After the ending the report still tells of that session.
  els.close.fire('click');
  const after = dev().report();
  assert.equal(after.view, 'ready');
  assert.deepEqual(after.times, report.times);
  assert.deepEqual(after.sizes, report.sizes);
  assert.equal(after.frames.shown, report.frames.shown);
  await assertOver(r);
});

test('the longest silence, also one that is still running', async () => {
  await p.fresh();
  const r = await p.toLive();
  await p.pass(r, 1100);
  await p.pass(r, 5000, { frames: false, heartbeat: false, pongs: false });
  const running = dev().report().longestSilenceMs;
  assert.ok(running >= 4900 && running <= 5100, `running ${running}`);
  p.showFrame(r);
  await p.pass(r, 1500);
  const kept = dev().report().longestSilenceMs;
  assert.ok(kept >= 4900 && kept <= 5100, `kept ${kept}`);
  els.close.fire('click');
  assert.equal(dev().report().longestSilenceMs, kept);
  await assertOver(r);
});

test('sameSize is false when the picture is not the size hello gave, and a new session starts a new report', async () => {
  await p.fresh();
  const r = await p.toLinked();
  r.ctl.onmessage({ data: HELLO.replace('1280', '1920').replace('720', '1080') });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  const report = dev().report();
  assert.equal(report.sameSize, false);
  assert.deepEqual(report.states, ['live']);
  assert.equal(report.longestSilenceMs, 0);
  els.close.fire('click');
  await assertOver(r);
});

test('a no: the reply is timed, and there is no offer to size', async () => {
  await p.fresh();
  const r = await p.toReply();
  await advance(700);
  r.source.says(event(await p.noFor(r.start, 'no_encoder')));
  await until(() => state() === 'error', 'the refusal');
  const report = dev().report();
  assert.equal(report.times.reply, 700);
  assert.deepEqual([report.sizes.offer, report.sizes.answer, report.times.linked], [null, null, null]);
  assert.equal(typeof report.sizes.start, 'number');
  await assertOver(r);
});
