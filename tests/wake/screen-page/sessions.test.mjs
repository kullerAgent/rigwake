// The screen page's driver, wake/app/screen.js: whole sessions, from the tap to the picture,
// with every wait and every ending, in development mode. The real screen.js, screen-ui.js,
// screen-view.js and screen-logic.js run in Node on the stand-in browser of harness.mjs (a faked
// DOM, clocks and timers moved by hand, fetch, EventSource, RTCPeerConnection and navigator),
// and the test plays the helper (play.mjs). Nothing listens on a port and nothing touches the
// network.
// Run alone: node --test tests/wake/screen-page/sessions.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  ANSWER_SDP, advance, browser, channel, clock, freeze, load, plan, realWait, seen, settle, state, until,
} from './harness.mjs';
import { BYE_CLOSED, HELLO, HELLO_HDR, OFFER_SDP, STATS, assertOver, byeText, event, player, stateText } from './play.mjs';

const navigator = browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const UP = '/dev-ntfy/rws-devBondUp0000000000000';
const DOWN = '/dev-ntfy/rws-devBondDown00000000000/sse';
const words = () => els.words.textContent;
const NO_SERVICE = "Couldn't reach the message service. Check the internet connection.";
const NO_ANSWER = "No answer from the PC. It may be asleep, or the screen helper isn't running.";

test('a start that reaches Live, and the close button', async () => {
  await p.fresh();
  const asked = seen.fullScreen.asked;
  const kinds = seen.orientations.length;
  const sources = seen.sources.length;
  const fetches = seen.fetches.length;
  p.tap();
  assert.equal(state(), 'asking');
  assert.equal(els.stageWords.textContent, 'Asking the PC…');
  assert.equal(els.stage.hidden, false);
  assert.equal(seen.fullScreen.asked, asked + 1, 'full screen is asked for inside the tap');
  const source = seen.sources[sources];
  assert.equal(source.url, DOWN);
  await settle();
  assert.deepEqual(seen.orientations.slice(kinds), ['any'], 'the view follows the phone: any, never landscape');
  assert.equal(seen.fetches.length, fetches, 'nothing is published before the stream is open');
  source.opens();
  await until(() => seen.fetches.length > fetches, 'the start');
  source.opens(); // ntfy's own event named open, or a stream that opened again
  await settle();
  assert.equal(seen.fetches.length, fetches + 1, 'one start only');
  const startCall = seen.fetches[fetches];
  assert.equal(startCall.url, UP);
  assert.equal(startCall.init.method, 'POST');
  assert.equal(startCall.init.cache, 'no-store');
  assert.equal(startCall.init.referrerPolicy, 'no-referrer');
  assert.match(startCall.init.body, /^rws1\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/);
  // Development mode posts to the stand-in as before: the channel in the address, no header.
  assert.equal(Object.hasOwn(startCall.init, 'headers'), false, 'no header in development mode');
  const start = await p.readUp(startCall);
  // Stage 3: a page that knows nothing of its helper yet tries form 2 once. This helper's hello
  // below has no "away", so the page knows it is an older one, and every later start in this
  // file goes in form 1, today's.
  assert.deepEqual(Object.keys(start), ['y', 'sid', 't', 'v']);
  assert.equal(start.v, 2);
  assert.equal(start.y, 'start');
  assert.match(start.sid, /^[0-9a-f]{16}$/);
  assert.equal(start.t, Math.floor(clock.wall / 1000));

  // Junk on the stream never uses up the turn.
  const t = Math.floor(clock.wall / 1000);
  source.says('not json');
  source.says(event('rws1.junk.junk'));
  source.says(event(await logic.seal(keys.up, 'up', JSON.stringify({ y: 'offer', sid: start.sid, t, sdp: OFFER_SDP }))));
  source.says(event(await p.sealDown({ y: 'offer', sid: '0000000000000000', t, sdp: OFFER_SDP })));
  source.says(event(await p.sealDown({ y: 'offer', sid: start.sid, t: t - 61, sdp: OFFER_SDP })));
  source.says(event(await p.sealDown({ y: 'offer', sid: start.sid, t, sdp: OFFER_SDP, extra: 1 })));
  await realWait(40);
  assert.equal(state(), 'asking');
  assert.equal(seen.pcs.length, 0);
  assert.equal(source.closed, false);

  source.says(event(await p.offerFor(start)));
  await until(() => seen.fetches.length > fetches + 1, 'the answer');
  assert.equal(state(), 'linking');
  assert.equal(els.stageWords.textContent, 'Linking…');
  assert.equal(source.closed, true, 'the stream is closed once the offer is in');
  const pc = seen.pcs.at(-1);
  assert.deepEqual(pc.config, { iceServers: [] });
  assert.deepEqual(pc.remote, { type: 'offer', sdp: OFFER_SDP });
  const answerCall = seen.fetches[fetches + 1];
  assert.equal(answerCall.url, UP);
  assert.equal(Object.hasOwn(answerCall.init, 'headers'), false, 'no header in development mode');
  const answer = await p.readUp(answerCall);
  assert.deepEqual(answer, { y: 'answer', sid: start.sid, t, sdp: ANSWER_SDP });
  await settle();

  const r = { source, start, pc };
  const locks = seen.locks.length;
  const buzzes = seen.vibrations;
  p.linkUp(r);
  await settle();
  assert.equal(state(), 'linking', 'linked, but Linking stays until the first frame');
  assert.equal(els.video.srcObject, r.stream);
  assert.equal(r.receiver.jitterBufferTarget, 0);
  assert.equal(r.fast.binaryType, 'arraybuffer');
  assert.match(r.ctl.sent[0], /^\{"y":"ping","id":1,"t0":[\d.]+\}$/);
  r.ctl.onmessage({ data: HELLO });
  r.ctl.onmessage({ data: stateText('live') });
  assert.equal(state(), 'linking');
  assert.equal(seen.vibrations, buzzes);
  p.showFrame(r);
  assert.equal(state(), 'live');
  assert.equal(els.stage.classList.contains('seen'), true);
  assert.equal(seen.vibrations, buzzes + 1, 'one tick when the picture goes live');
  await settle();
  assert.equal(seen.locks.length, locks + 1, 'the wake lock is taken');
  assert.equal(seen.locks.at(-1).released, false);

  // The pointer: a shape, then its place.
  const rgba = Buffer.from(new Uint8Array(2 * 2 * 4).fill(255)).toString('base64');
  r.ctl.onmessage({ data: JSON.stringify({ y: 'shape', id: 7, w: 2, h: 2, hx: 0, hy: 0, rgba }) });
  const packet = new DataView(new ArrayBuffer(8));
  packet.setUint8(0, 1); packet.setUint8(1, 1); packet.setUint16(2, 7, true); packet.setInt16(4, 640, true); packet.setInt16(6, 360, true);
  els.video.videoWidth = 1280; els.video.videoHeight = 720;
  els.video.fire('resize');
  r.fast.onmessage({ data: packet.buffer });
  assert.equal(els.pointer.hidden, false);
  r.fast.onmessage({ data: 'text, not bytes' });
  r.ctl.onmessage({ data: '{"y":"unknown"}' });
  r.ctl.onmessage({ data: 'not json' });
  assert.equal(state(), 'live');

  // Five pings 200 ms apart, then one every 2 s.
  const pings = () => r.ctl.sent.filter((text) => text.includes('"ping"')).length;
  await p.pass(r, 800);
  assert.equal(pings(), 5);
  await p.pass(r, 1950);
  assert.equal(pings(), 5);
  await p.pass(r, 50);
  assert.equal(pings(), 6);
  await p.pass(r, 2000);
  assert.equal(pings(), 7);
  assert.equal(state(), 'live');
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · 24 Mb/s');
  assert.equal(els.pill.hidden, false);

  els.pill.fire('click');
  assert.equal(els.sheet.open, true);
  const rows = () => Object.fromEntries(els.sheetRows.children.map((row) => [row.children[0].textContent, row.children[1].textContent]));
  assert.deepEqual(rows(), {
    'Decode time': '0.2 ms', 'Buffer time': '9 ms', 'Dropped frames': '0', 'Lost packets': '0',
    'Round trip': '0 ms', 'PC encode time': '5.3 ms', 'PC bitrate estimate': '24 Mb/s', 'Tap to picture': '–',
  });
  pc.stats.get('V').packetsLost = 4;
  await p.pass(r, 1000);
  assert.equal(rows()['Lost packets'], '4', 'the open sheet follows the figures');

  // The picture stalls and comes back.
  await p.pass(r, 650, { frames: false });
  assert.equal(state(), 'live');
  await p.pass(r, 100, { frames: false });
  assert.equal(state(), 'stalled');
  assert.equal(els.stageWords.textContent, 'Reconnecting…');
  p.showFrame(r);
  assert.equal(state(), 'live');

  // Locked, then live again.
  r.ctl.onmessage({ data: stateText('locked') });
  assert.equal(state(), 'locked');
  assert.equal(els.stageWords.textContent, 'The PC is locked');
  await p.pass(r, 30_000, { frames: false });
  assert.equal(state(), 'locked', 'frames stopping while locked never ends a session');
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  assert.equal(state(), 'live');

  // Chrome calling the link failed is not the end.
  pc.connectionState = 'failed'; pc.iceConnectionState = 'failed';
  pc.onconnectionstatechange();
  await p.pass(r, 3000);
  assert.equal(state(), 'live');
  pc.connectionState = 'connected';
  pc.onconnectionstatechange();

  const left = seen.fullScreen.left;
  els.close.fire('click');
  assert.equal(state(), 'ready');
  assert.equal(r.ctl.sent.at(-1), BYE_CLOSED);
  assert.equal(els.video.srcObject, null);
  assert.equal(els.sheet.open, false);
  assert.equal(els.pill.hidden, true);
  assert.equal(els.pointer.hidden, true);
  await settle();
  assert.equal(pc.closed, true);
  assert.equal(seen.locks.at(-1).released, true);
  assert.equal(seen.fullScreen.left, left + 1);
  assert.deepEqual(seen.orientations.slice(kinds), ['any'], 'nothing later in the session asks for an orientation');
  await assertOver(r);
  // What comes late from the ended session changes nothing.
  r.ctl.onmessage({ data: byeText('quit') });
  r.fast.onmessage({ data: packet.buffer });
  pc.onconnectionstatechange();
  assert.equal(state(), 'ready');
  assert.equal(seen.storageTouched, 0, 'development mode touches no storage');
});

test('no stream within 5 s', async () => {
  await p.fresh();
  const fetches = seen.fetches.length;
  p.tap();
  const source = seen.sources.at(-1);
  await advance(4900);
  assert.equal(state(), 'asking');
  await advance(100);
  assert.equal(state(), 'error');
  assert.equal(words(), NO_SERVICE);
  assert.equal(els.mainButton.textContent, 'Try again');
  assert.equal(seen.fetches.length, fetches, 'no start is published, so no message is spent');
  await assertOver({ source });
  source.opens();
  await settle();
  assert.equal(seen.fetches.length, fetches, 'a stream that opens after the ending sends nothing');
});

test('a stream that fails before it opens, and one that can not be made at all', async () => {
  await p.fresh();
  p.tap();
  seen.sources.at(-1).fails();
  assert.equal(state(), 'error');
  assert.equal(words(), NO_SERVICE);
  await assertOver({ source: seen.sources.at(-1) });

  plan.sourceThrows = true;
  p.tap();
  await settle();
  plan.sourceThrows = false;
  assert.equal(state(), 'error');
  assert.equal(words(), NO_SERVICE);
  await assertOver();
});

test('no answer within 8 s, twice, and Scan code offered', async () => {
  await p.fresh();
  let r = await p.toReply();
  // The helper of the first test is an older one: form 1 at once, with no fall back.
  assert.deepEqual(Object.keys(r.start), ['y', 'sid', 't']);
  r.source.fails(); // After it has opened, an error is the stream's own to mend.
  assert.equal(state(), 'asking');
  await advance(7900);
  assert.equal(state(), 'asking');
  await advance(100);
  assert.equal(state(), 'error');
  assert.equal(words(), NO_ANSWER);
  assert.equal(els.wakeLink.hidden, false);
  assert.equal(els.scanButton.hidden, true);
  await assertOver(r);
  // A reply that comes after the wait is not taken.
  r.source.says(event(await p.offerFor(r.start)));
  await realWait(30);
  assert.equal(state(), 'error');

  r = await p.toReply();
  await advance(8000);
  assert.equal(words(), NO_ANSWER);
  assert.equal(els.scanButton.hidden, false, 'Scan code is offered after two in a row');
  await assertOver(r);

  // An answer from the PC starts the count again.
  r = await p.toReply();
  r.source.says(event(await p.noFor(r.start, 'error')));
  await until(() => state() === 'error', 'the refusal');
  assert.equal(words(), 'The PC hit a problem starting the picture.');
  await assertOver(r);
  r = await p.toReply();
  await advance(8000);
  assert.equal(words(), NO_ANSWER);
  assert.equal(els.scanButton.hidden, true);
  await assertOver(r);
});

test('a no', async () => {
  await p.fresh();
  const r = await p.toReply();
  r.source.says(event(await p.noFor(r.start, 'no_encoder')));
  await until(() => state() === 'error', 'the refusal');
  assert.equal(words(), "The PC can't start the picture: no supported graphics card encoder.");
  assert.equal(els.mainButton.textContent, 'Try again');
  await assertOver(r);
});

test('a link that never comes up', async () => {
  await p.fresh();
  const r = await p.toLinking();
  r.pc.iceConnectionState = 'checking';
  r.pc.stats.set('pair', { type: 'candidate-pair', requestsSent: 7, responsesReceived: 0 });
  r.pc.stats.set('remote', { type: 'remote-candidate' });
  r.pc.stats.set('local', { type: 'local-candidate' });
  await advance(9900);
  assert.equal(state(), 'linking');
  await advance(100);
  assert.equal(state(), 'error');
  assert.equal(words(), "Couldn't link to the PC. Is the phone on the home Wi-Fi?");
  // Chrome's own account of the link joins the hint: what it sent, what came back, and its
  // local-network permission (this stand-in browser has none to ask).
  await until(() => els.detail.textContent.includes('Report:'), 'the report');
  assert.equal(
    els.detail.textContent,
    'RigWake Screen must be installed on the PC. '
      + 'Report: sent 7, answered 0, PC addresses 1, phone addresses 1, local network unknown, link checking.',
  );
  await assertOver(r);
});

test('a link that never comes up, in a Chrome that says nothing about it', async () => {
  await p.fresh();
  plan.statsThrow = true;
  navigator.permissions = { query: async () => ({ state: 'denied' }) };
  try {
    const r = await p.toLinking();
    r.pc.iceConnectionState = 'checking';
    await advance(10_000);
    await until(() => els.detail.textContent.includes('Report:'), 'the report');
    assert.match(els.detail.textContent, /Report: sent 0, answered 0, PC addresses 0, phone addresses 0, local network denied, link checking\.$/);
    await assertOver(r);
  } finally {
    plan.statsThrow = false;
    delete navigator.permissions;
  }
});

test('a channel that only reads open is no link', async () => {
  await p.fresh();
  const r = await p.toLinking();
  r.ctl = channel('ctl');
  r.pc.ondatachannel({ channel: r.ctl });
  assert.match(r.ctl.sent[0], /"ping"/);
  await advance(10_000);
  assert.equal(words(), "Couldn't link to the PC. Is the phone on the home Wi-Fi?");
  assert.equal(r.ctl.sent.at(-1), BYE_CLOSED, 'bye is said on a channel that reads open');
  await assertOver(r);
});

test('linked, but no picture', async () => {
  await p.fresh();
  const buzzes = seen.vibrations;
  const r = await p.toLinked();
  r.ctl.onmessage({ data: HELLO });
  r.ctl.onmessage({ data: stateText('live') });
  await p.pass(r, 4900, { frames: false });
  assert.equal(state(), 'linking');
  await p.pass(r, 100, { frames: false });
  assert.equal(state(), 'error');
  assert.equal(words(), 'Linked, but no picture arrived.');
  assert.equal(r.ctl.sent.at(-1), BYE_CLOSED);
  assert.equal(seen.vibrations, buzzes, 'no tick without a picture');
  await assertOver(r);
});

test('a first state other than live is no "no picture", and its first frame comes later', async () => {
  await p.fresh();
  const r = await p.toLinked();
  r.ctl.onmessage({ data: HELLO });
  r.ctl.onmessage({ data: stateText('locked') });
  assert.equal(state(), 'locked');
  await p.pass(r, 30_000, { frames: false });
  assert.equal(state(), 'locked');
  r.ctl.onmessage({ data: stateText('nosignal') });
  assert.equal(els.stageWords.textContent, 'No picture from the PC right now.');
  r.ctl.onmessage({ data: stateText('live') });
  assert.equal(state(), 'linking');
  p.showFrame(r);
  assert.equal(state(), 'live');
  els.close.fire('click');
  await assertOver(r);
});

test('a hello that says HDR shows the HDR note, without a word to a screen reader', async () => {
  await p.fresh();
  const r = await p.toLinked();
  assert.equal(els.hdrNote.hidden, true);
  r.ctl.onmessage({ data: HELLO_HDR });
  assert.equal(els.hdrNote.hidden, false);
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  assert.equal(state(), 'live');
  assert.equal(els.hdrNote.hidden, false);
  assert.equal(els.announce.textContent, 'The picture is live.');
  // It stays through a lock at the PC: the stylesheet leaves it out while no picture is seen.
  r.ctl.onmessage({ data: stateText('locked') });
  assert.equal(state(), 'locked');
  assert.equal(els.hdrNote.hidden, false);
  els.close.fire('click');
  await assertOver(r);
});

test('a hello that says no HDR shows no note, and takes away one that was there', async () => {
  await p.fresh();
  const r = await p.toLive();
  assert.equal(els.hdrNote.hidden, true, 'the usual hello shows none');
  // The monitor's mode can change while the picture is watched.
  r.ctl.onmessage({ data: HELLO_HDR });
  assert.equal(els.hdrNote.hidden, false);
  r.ctl.onmessage({ data: HELLO });
  assert.equal(els.hdrNote.hidden, true);
  els.close.fire('click');
  await assertOver(r);
});

test('a session after one with HDR starts without the note', async () => {
  await p.fresh();
  let r = await p.toLinked();
  r.ctl.onmessage({ data: HELLO_HDR });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  assert.equal(els.hdrNote.hidden, false);
  els.close.fire('click');
  await assertOver(r);
  assert.equal(els.hdrNote.hidden, true, 'the note goes with the picture');

  await p.fresh();
  r = await p.toLinked();
  assert.equal(els.hdrNote.hidden, true);
  r.ctl.onmessage({ data: HELLO });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  assert.equal(state(), 'live');
  assert.equal(els.hdrNote.hidden, true);
  els.close.fire('click');
  await assertOver(r);
});

test('a 429 of each kind', async () => {
  await p.fresh();
  // The daily limit, on the start.
  plan.fetch.push({ status: 429, json: { code: 42908, http: 429 } });
  p.tap();
  seen.sources.at(-1).opens();
  await until(() => state() === 'error', 'the ending');
  assert.equal(words(), "The message service's daily limit is used up. Try again tomorrow.");
  await assertOver({ source: seen.sources.at(-1) });
  let sources = seen.sources.length;
  let fetches = seen.fetches.length;
  p.tap();
  assert.equal(state(), 'error');
  assert.equal(words(), "The message service's daily limit is used up. Try again tomorrow.");
  assert.equal(seen.sources.length, sources, 'nothing is opened while the stop mark holds');
  assert.equal(seen.fetches.length, fetches);
  await assertOver();
  // It holds until UTC midnight, and not a moment longer. Two seconds before:
  freeze(86_400_000 - (clock.wall % 86_400_000) - 2000, { steady: false });
  p.tap();
  assert.equal(state(), 'error');
  assert.equal(words(), "The message service's daily limit is used up. Try again tomorrow.");
  assert.equal(seen.sources.length, sources, 'no stream is opened before midnight');
  await assertOver();
  freeze(2000, { steady: false });

  // At midnight a start works again. It meets the short-term limit, with a body that is no JSON.
  plan.fetch.push({ status: 429 });
  p.tap();
  assert.equal(state(), 'asking', 'a start works again at midnight');
  assert.equal(seen.sources.length, sources + 1);
  seen.sources.at(-1).opens();
  await until(() => state() === 'error', 'the ending');
  assert.equal(words(), 'Too many messages just now. Try again in a minute.');
  await assertOver({ source: seen.sources.at(-1) });
  sources = seen.sources.length;
  fetches = seen.fetches.length;
  const asked = seen.fullScreen.asked;
  await advance(57_000);
  p.tap();
  assert.equal(words(), 'Too many messages just now. Try again in a minute.');
  assert.equal(seen.sources.length, sources, 'Try again publishes nothing for 60 s');
  assert.equal(seen.fetches.length, fetches);
  assert.equal(seen.fullScreen.asked, asked, 'a start refused before it spends anything asks for no full screen');
  await advance(2000);

  // And on the answer.
  plan.fetch.push('ok', { status: 429, json: { code: 42901 } });
  const r = await p.toReply();
  const pcs = seen.pcs.length;
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => state() === 'error', 'the ending');
  assert.equal(words(), 'Too many messages just now. Try again in a minute.');
  await assertOver({ source: r.source, pc: seen.pcs[pcs] });
});

test('a publish that fails, and one that gets no reply in 5 s', async () => {
  await p.fresh();
  plan.fetch.push('fail');
  p.tap();
  seen.sources.at(-1).opens();
  await until(() => state() === 'error', 'the ending');
  assert.equal(words(), NO_SERVICE);
  await assertOver({ source: seen.sources.at(-1) });

  plan.fetch.push({ status: 500 });
  p.tap();
  seen.sources.at(-1).opens();
  await until(() => state() === 'error', 'the ending');
  assert.equal(words(), NO_SERVICE);
  await assertOver({ source: seen.sources.at(-1) });

  plan.fetch.push('hold');
  const fetches = seen.fetches.length;
  p.tap();
  seen.sources.at(-1).opens();
  await until(() => seen.fetches.length > fetches, 'the start');
  await advance(4900);
  assert.equal(state(), 'asking');
  await advance(100);
  await until(() => state() === 'error', 'the ending');
  assert.equal(seen.fetches[fetches].aborted, true);
  assert.equal(words(), NO_SERVICE);
  await assertOver({ source: seen.sources.at(-1) });

  // The answer's publish.
  plan.fetch.push('ok', 'fail');
  const r = await p.toReply();
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => state() === 'error', 'the ending');
  assert.equal(words(), NO_SERVICE);
  await assertOver({ source: r.source, pc: seen.pcs.at(-1) });
});

test('the cap: 100 messages a day, counted when they are sent', async () => {
  await p.fresh();
  // 98 starts that fail on the way still count.
  for (let i = 0; i < 98; i++) {
    plan.fetch.push('fail');
    p.tap();
    seen.sources.at(-1).opens();
    await until(() => state() === 'error', `ending ${i}`);
    assert.equal(words(), NO_SERVICE);
    await advance(1000);
  }
  // With 98 sent a start is allowed, and its answer too.
  const r = await p.toLinking();
  els.close.fire('click');
  await assertOver(r);
  const sources = seen.sources.length;
  const fetches = seen.fetches.length;
  p.tap();
  assert.equal(state(), 'error');
  assert.equal(words(), 'No more screen sessions today. The wake button still works.');
  assert.equal(els.wakeLink.hidden, false);
  assert.equal(seen.sources.length, sources);
  assert.equal(seen.fetches.length, fetches);
  await assertOver();
  // The next UTC day starts a new count.
  clock.wall += 86_400_000;
  const again = await p.toReply();
  els.close.fire('click');
  await assertOver(again);
});

test('with 99 sent no session starts', async () => {
  await p.fresh();
  for (let i = 0; i < 99; i++) {
    plan.fetch.push('fail');
    p.tap();
    seen.sources.at(-1).opens();
    await until(() => state() === 'error', `ending ${i}`);
    assert.equal(words(), NO_SERVICE, `start ${i} was tried`);
    await advance(1000);
  }
  const sources = seen.sources.length;
  p.tap();
  assert.equal(words(), 'No more screen sessions today. The wake button still works.');
  assert.equal(seen.sources.length, sources);
});

test('each bye reason', async () => {
  const says = {
    stopped: ['ended', 'Stopped at the PC.', 'View again'],
    quit: ['ended', 'The screen helper was closed.', 'View again'],
    replaced: ['ended', 'Viewing started somewhere else.', 'View again'],
    hidden: ['ended', 'Paused too long.', 'View again'],
    error: ['ended', 'The PC hit a problem with the picture.', 'View again'],
    closed: ['ended', 'The link dropped.', 'View again'],
    something_new: ['ended', 'The link dropped.', 'View again'],
  };
  for (const [reason, [name, text, button]] of Object.entries(says)) {
    await p.fresh();
    const r = await p.toLive();
    r.ctl.onmessage({ data: byeText(reason) });
    assert.equal(state(), name, reason);
    assert.equal(words(), text);
    assert.equal(els.mainButton.textContent, button);
    assert.equal(r.ctl.sent.includes(BYE_CLOSED), false, 'the page does not say bye back');
    assert.equal(els.video.srcObject, null);
    await assertOver(r);
  }
});

test('bye / error on a link that came up only to say it', async () => {
  await p.fresh();
  const r = await p.toLinking();
  p.linkUp(r);
  r.ctl.onmessage({ data: byeText('error') });
  assert.equal(state(), 'ended');
  assert.equal(words(), 'The PC hit a problem with the picture.');
  await assertOver(r);
});

test('20 s of nothing', async () => {
  await p.fresh();
  const r = await p.toLive();
  await p.pass(r, 3000);
  await p.pass(r, 19_900, { frames: false, heartbeat: false, pongs: false });
  assert.equal(state(), 'stalled');
  await p.pass(r, 150, { frames: false, heartbeat: false, pongs: false });
  assert.equal(state(), 'ended');
  assert.equal(words(), 'The link dropped.');
  assert.equal(els.mainButton.textContent, 'View again');
  assert.equal(r.ctl.sent.at(-1), BYE_CLOSED);
  await assertOver(r);
});

test('a silence of 19 s rides through, with only the transport counts to say so', async () => {
  await p.fresh();
  const r = await p.toLive();
  await p.pass(r, 2000);
  await p.pass(r, 18_500, { frames: false, heartbeat: false, pongs: false });
  assert.equal(state(), 'stalled');
  // A connection check arrives: nothing but Chrome's counts shows it, at the next reading.
  r.pc.stats.get('P').responsesReceived += 1;
  await p.pass(r, 3000, { frames: false, heartbeat: false, pongs: false });
  assert.equal(state(), 'stalled', 'the link is back, the picture not yet, and the wait starts again');
  p.showFrame(r);
  assert.equal(state(), 'live');
  els.close.fire('click');
  await assertOver(r);
});

test('the picture stopping', async () => {
  await p.fresh();
  const r = await p.toLive();
  await p.pass(r, 2000);
  await p.pass(r, 19_900, { frames: false });
  assert.equal(state(), 'stalled');
  await p.pass(r, 150, { frames: false });
  assert.equal(state(), 'ended');
  assert.equal(words(), 'The picture stopped.');
  assert.equal(els.mainButton.textContent, 'View again');
  assert.equal(r.ctl.sent.at(-1), BYE_CLOSED);
  await assertOver(r);
});

test('a frame callback with no new frame is no frame', async () => {
  await p.fresh();
  // The picture has stopped, and Chrome keeps calling back with the count it gave last.
  let r = await p.toLive();
  await p.pass(r, 2000);
  await p.pass(r, 650, { frames: false, repeats: true });
  assert.equal(state(), 'live');
  await p.pass(r, 100, { frames: false, repeats: true });
  assert.equal(state(), 'stalled', 'a repeated callback keeps no picture live');
  await p.pass(r, 19_150, { frames: false, repeats: true });
  assert.equal(state(), 'stalled');
  await p.pass(r, 150, { frames: false, repeats: true });
  assert.equal(state(), 'ended');
  assert.equal(words(), 'The picture stopped.');
  await assertOver(r);

  // Nor is it something that arrived: with nothing else coming, the link has dropped.
  await p.fresh();
  r = await p.toLive();
  await p.pass(r, 2000);
  await p.pass(r, 19_900, { frames: false, heartbeat: false, pongs: false, repeats: true });
  assert.equal(state(), 'stalled');
  await p.pass(r, 150, { frames: false, heartbeat: false, pongs: false, repeats: true });
  assert.equal(state(), 'ended');
  assert.equal(words(), 'The link dropped.');
  await assertOver(r);

  // A new frame after the repeats is a frame again.
  await p.fresh();
  r = await p.toLive();
  await p.pass(r, 1000, { frames: false, repeats: true });
  assert.equal(state(), 'stalled');
  p.showFrame(r);
  assert.equal(state(), 'live');
  els.close.fire('click');
  await assertOver(r);
});

test('a frame callback that gives no count is taken as a frame', async () => {
  await p.fresh();
  const r = await p.toLinked();
  r.ctl.onmessage({ data: HELLO });
  r.ctl.onmessage({ data: stateText('live') });
  els.video.frame(clock.steady, undefined);
  assert.equal(state(), 'live', 'the first picture');
  // Each of these keeps the picture live, though none of them says how many frames were shown.
  for (const metadata of [undefined, {}, { presentedFrames: 'many' }, undefined]) {
    await advance(600);
    els.video.frame(clock.steady, metadata);
    assert.equal(state(), 'live');
  }
  await advance(650);
  assert.equal(state(), 'live');
  await advance(100);
  assert.equal(state(), 'stalled');
  els.close.fire('click');
  await assertOver(r);
});

test('the answer goes out when Chrome has gathered its addresses', async () => {
  await p.fresh();
  const r = await p.toReply();
  const pcs = seen.pcs.length;
  const fetches = seen.fetches.length;
  plan.gatheringHeld = true;
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => seen.pcs[pcs]?.localDescription, 'the answer being made');
  plan.gatheringHeld = false;
  const pc = seen.pcs[pcs];
  await settle();
  await advance(600);
  assert.equal(seen.fetches.length, fetches, 'no answer while Chrome is still gathering');
  assert.equal(state(), 'linking');
  const address = 'a=candidate:1 1 udp 2122260223 127.0.0.1 50000 typ host\r\n';
  pc.gathers(address);
  await until(() => seen.fetches.length > fetches, 'the answer');
  const answer = await p.readUp(seen.fetches[fetches]);
  assert.equal(answer.sdp, ANSWER_SDP + address, 'the answer carries the addresses Chrome gathered');
  await advance(1000); // The wait that was running beside the gathering sends nothing more.
  assert.equal(seen.fetches.length, fetches + 1);
  els.close.fire('click');
  await assertOver({ source: r.source, pc });
});

test('the answer goes out after 1 s when the gathering never finishes', async () => {
  await p.fresh();
  const r = await p.toReply();
  const pcs = seen.pcs.length;
  const fetches = seen.fetches.length;
  plan.gatheringHeld = true;
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => seen.pcs[pcs]?.localDescription, 'the answer being made');
  plan.gatheringHeld = false;
  const pc = seen.pcs[pcs];
  await settle();
  await advance(900);
  assert.equal(seen.fetches.length, fetches);
  await advance(100);
  await until(() => seen.fetches.length > fetches, 'the answer');
  const answer = await p.readUp(seen.fetches[fetches]);
  assert.equal(answer.sdp, ANSWER_SDP, 'the answer goes out with what Chrome has');
  assert.equal(state(), 'linking');
  els.close.fire('click');
  await assertOver({ source: r.source, pc });
});

test('the close button at each stage', async () => {
  await p.fresh();
  // Before the stream is open.
  p.tap();
  let source = seen.sources.at(-1);
  els.close.fire('click');
  assert.equal(state(), 'ready');
  await assertOver({ source });

  // While the start is on its way.
  plan.fetch.push('hold');
  let fetches = seen.fetches.length;
  p.tap();
  source = seen.sources.at(-1);
  source.opens();
  await until(() => seen.fetches.length > fetches, 'the start');
  els.close.fire('click');
  assert.equal(state(), 'ready');
  assert.equal(seen.fetches[fetches].aborted, true, 'the publish in flight is given up');
  await assertOver({ source });
  assert.equal(state(), 'ready', 'the publish that was given up ends nothing');

  // Waiting for the reply.
  let r = await p.toReply();
  els.close.fire('click');
  assert.equal(state(), 'ready');
  await assertOver(r);
  r.source.says(event(await p.offerFor(r.start)));
  await realWait(30);
  assert.equal(state(), 'ready');

  // While the answer is on its way.
  plan.fetch.push('ok', 'hold');
  r = await p.toReply();
  fetches = seen.fetches.length;
  const pcs = seen.pcs.length;
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => seen.fetches.length > fetches, 'the answer');
  assert.equal(state(), 'linking');
  els.close.fire('click');
  assert.equal(state(), 'ready');
  assert.equal(seen.fetches[fetches].aborted, true);
  await assertOver({ source: r.source, pc: seen.pcs[pcs] });

  // Waiting for the link: nothing is said, there is no channel.
  r = await p.toLinking();
  els.close.fire('click');
  assert.equal(state(), 'ready');
  await assertOver(r);

  // Linked, before the picture.
  r = await p.toLinked();
  els.close.fire('click');
  assert.equal(state(), 'ready');
  assert.equal(r.ctl.sent.at(-1), BYE_CLOSED);
  await assertOver(r);

  // Up, with a channel that is not open: nothing is said.
  r = await p.toLive();
  r.ctl.readyState = 'closed';
  els.close.fire('click');
  assert.equal(state(), 'ready');
  assert.equal(r.ctl.sent.includes(BYE_CLOSED), false);
  await assertOver(r);

  // Up, with a bye that doesn't leave: the link closes 200 ms later all the same.
  r = await p.toLive();
  r.ctl.bufferedAmount = 26;
  els.close.fire('click');
  assert.equal(r.ctl.sent.at(-1), BYE_CLOSED);
  await advance(180);
  assert.equal(r.pc.closed, false);
  await advance(40);
  assert.equal(r.pc.closed, true);
  await assertOver(r);
});

test('linked before the answer\'s publish returns', async () => {
  await p.fresh();
  plan.fetch.push('ok', 'hold');
  let r = await p.toReply();
  let fetches = seen.fetches.length;
  let pcs = seen.pcs.length;
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs[pcs];
  p.linkUp(r);
  r.ctl.onmessage({ data: HELLO });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  assert.equal(state(), 'live');
  seen.fetches[fetches].resolve({ status: 200, ok: true });
  await p.pass(r, 12_000);
  assert.equal(state(), 'live', 'the late return of the publish starts no link wait');
  els.close.fire('click');
  await assertOver(r);

  // The same, and the publish never returns: its 5 s run out on a session that is live.
  plan.fetch.push('ok', 'hold');
  r = await p.toReply();
  fetches = seen.fetches.length;
  pcs = seen.pcs.length;
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs[pcs];
  p.linkUp(r);
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await p.pass(r, 6000);
  assert.equal(seen.fetches[fetches].aborted, true);
  assert.equal(state(), 'live', 'a linked session is not ended for what the publish says');
  els.close.fire('click');
  await assertOver(r);
});

test('the reply before the start\'s publish returns', async () => {
  await p.fresh();
  plan.fetch.push('hold');
  const fetches = seen.fetches.length;
  p.tap();
  const source = seen.sources.at(-1);
  source.opens();
  await until(() => seen.fetches.length > fetches, 'the start');
  const start = await p.readUp(seen.fetches[fetches]);
  source.says(event(await p.offerFor(start)));
  await until(() => seen.fetches.length > fetches + 1, 'the answer');
  assert.equal(state(), 'linking');
  await advance(5000); // The start's publish gives up; the session has its reply and goes on.
  assert.equal(state(), 'linking');
  await advance(5000);
  assert.equal(state(), 'error');
  assert.equal(words(), "Couldn't link to the PC. Is the phone on the home Wi-Fi?");
  await assertOver({ source, pc: seen.pcs.at(-1) });
});

test('a second start inside the same second waits for the next one', async () => {
  await p.fresh();
  clock.wall = Math.floor(clock.wall / 1000) * 1000 + 100;
  const first = await p.toReply();
  els.close.fire('click');
  await advance(200);
  const fetches = seen.fetches.length;
  p.tap();
  const source = seen.sources.at(-1);
  source.opens();
  await realWait(30);
  assert.equal(seen.fetches.length, fetches, 'no start while the wall clock is in the same second');
  await advance(690);
  await realWait(30);
  assert.equal(seen.fetches.length, fetches);
  await advance(10);
  await until(() => seen.fetches.length > fetches, 'the second start');
  const second = await p.readUp(seen.fetches[fetches]);
  assert.equal(second.t, first.start.t + 1);
  assert.notEqual(second.sid, first.start.sid);
  els.close.fire('click');
  await assertOver({ source });

  // A phone clock that was set back stalls a start for a second at most.
  await advance(2000);
  clock.wall -= 3_600_000;
  const late = seen.fetches.length;
  p.tap();
  seen.sources.at(-1).opens();
  await advance(990);
  await realWait(30);
  assert.equal(seen.fetches.length, late);
  await advance(10);
  await until(() => seen.fetches.length > late, 'the start after a second');
  els.close.fire('click');
  clock.wall += 3_600_000;
  await assertOver();
});

test('a late clock tick only notes the time', async () => {
  await p.fresh();
  // Waiting for the reply: the page was frozen for 9 s, and the offer was waiting to be read.
  let r = await p.toReply();
  freeze(9000);
  await advance(0);
  assert.equal(state(), 'asking', 'the late tick ends nothing');
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => state() === 'linking', 'Linking');
  els.close.fire('click');
  await assertOver(r);

  // The same, and nothing was waiting: the next tick decides.
  r = await p.toReply();
  freeze(9000);
  await advance(0);
  assert.equal(state(), 'asking');
  await advance(100);
  assert.equal(state(), 'error');
  assert.equal(words(), NO_ANSWER);
  await assertOver(r);

  // Live, a throttled page: 25 s with no tick, and the packets were there all along.
  r = await p.toLive();
  await p.pass(r, 1000);
  freeze(25_000);
  await advance(0);
  assert.notEqual(state(), 'ended');
  r.ctl.onmessage({ data: STATS });
  p.showFrame(r);
  await p.pass(r, 500);
  assert.equal(state(), 'live');
  // And with nothing there, the tick after the late one ends it. (First let the page read
  // every count the test has moved.)
  await p.pass(r, 1100, { heartbeat: false });
  freeze(25_000);
  await advance(0);
  assert.notEqual(state(), 'ended');
  await advance(100);
  assert.equal(state(), 'ended');
  assert.equal(words(), 'The link dropped.');
  await assertOver(r);
});

test('an answer too large to send', async () => {
  await p.fresh();
  let noise = '';
  for (let i = 0; i < 400; i++) noise += `a=x:${logic.newSid()}${logic.newSid()}\r\n`;
  plan.answerSdp = ANSWER_SDP + noise;
  const r = await p.toReply();
  const fetches = seen.fetches.length;
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => state() === 'error', 'the ending');
  plan.answerSdp = null;
  assert.equal(words(), "Couldn't start: this phone's reply is too large to send.");
  assert.equal(seen.fetches.length, fetches, 'nothing is published');
  await assertOver({ source: r.source, pc: seen.pcs.at(-1) });
});

test('no internet', async () => {
  await p.fresh();
  navigator.onLine = false;
  const sources = seen.sources.length;
  const asked = seen.fullScreen.asked;
  p.tap();
  navigator.onLine = true;
  assert.equal(state(), 'error');
  assert.equal(words(), 'No internet.');
  assert.equal(seen.sources.length, sources);
  assert.equal(seen.fullScreen.asked, asked);
  await assertOver();
});

test('an offer Chrome refuses, and a browser with no WebRTC', async () => {
  await p.fresh();
  plan.offerThrows = true;
  let r = await p.toReply();
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => state() === 'error', 'the ending');
  plan.offerThrows = false;
  assert.equal(words(), "Couldn't link to the PC. Is the phone on the home Wi-Fi?");
  await assertOver({ source: r.source, pc: seen.pcs.at(-1) });

  const Pc = globalThis.RTCPeerConnection;
  delete globalThis.RTCPeerConnection;
  r = await p.toReply();
  r.source.says(event(await p.offerFor(r.start)));
  await until(() => state() === 'error', 'the ending');
  globalThis.RTCPeerConnection = Pc;
  assert.equal(words(), "Couldn't link to the PC. Is the phone on the home Wi-Fi?");
  await assertOver(r);
});

test('no wake lock, no statistics, no vibration: the session carries on', async () => {
  await p.fresh();
  plan.wakeLockRefused = true;
  plan.statsThrow = true;
  const vibrate = navigator.vibrate;
  navigator.vibrate = undefined;
  const r = await p.toLive();
  await p.pass(r, 3000);
  assert.equal(state(), 'live');
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · –');
  plan.wakeLockRefused = false;
  plan.statsThrow = false;
  navigator.vibrate = vibrate;
  els.close.fire('click');
  await assertOver(r);
});

test('full screen that is refused, and a quick ending, leave the page as it was', async () => {
  await p.fresh();
  const request = globalThis.document.documentElement.requestFullscreen;
  globalThis.document.documentElement.requestFullscreen = async () => { throw new TypeError('not allowed'); };
  let r = await p.toReply();
  assert.equal(state(), 'asking');
  els.close.fire('click');
  await assertOver(r);
  globalThis.document.documentElement.requestFullscreen = request;

  // Chrome answers the request only after the session is over: the page still leaves full screen.
  let grant;
  globalThis.document.documentElement.requestFullscreen = () => new Promise((resolve) => {
    grant = () => { globalThis.document.fullscreenElement = globalThis.document.documentElement; resolve(); };
  });
  const left = seen.fullScreen.left;
  p.tap();
  seen.sources.at(-1).fails();
  assert.equal(state(), 'error');
  grant();
  await settle();
  assert.equal(seen.fullScreen.left, left + 1);
  assert.equal(globalThis.document.fullscreenElement, null);

  // And if a new session began meanwhile, it keeps its full screen.
  await advance(1000);
  p.tap();
  seen.sources.at(-1).fails();
  const first = grant;
  p.tap();
  first();
  await settle();
  assert.equal(seen.fullScreen.left, left + 1, 'the first session leaves nothing while the second runs');
  els.close.fire('click');
  grant();
  await settle();
  assert.equal(seen.fullScreen.left, left + 2);
  globalThis.document.documentElement.requestFullscreen = request;
  await assertOver();
});

test('a tap while the last session is still leaving full screen gets full screen again', async () => {
  await p.fresh();
  const root = globalThis.document.documentElement;
  const exit = globalThis.document.exitFullscreen;
  let leave = null;
  globalThis.document.exitFullscreen = () => new Promise((resolve) => {
    leave = () => { seen.fullScreen.left += 1; globalThis.document.fullscreenElement = null; resolve(); };
  });
  const r = await p.toReply();
  assert.equal(globalThis.document.fullscreenElement, root);
  els.close.fire('click');
  await assertOver(r);
  assert.equal(typeof leave, 'function', 'the page has asked to leave full screen');
  assert.equal(globalThis.document.fullscreenElement, root, 'and Chrome has not left it yet');
  // The owner taps View screen again before Chrome is out of full screen.
  const asked = seen.fullScreen.asked;
  p.tap();
  const source = seen.sources.at(-1);
  assert.equal(state(), 'asking');
  leave();
  await settle();
  assert.equal(seen.fullScreen.asked, asked + 1, 'full screen is asked for again once the leaving is done');
  assert.equal(globalThis.document.fullscreenElement, root, 'the new session is in full screen');
  globalThis.document.exitFullscreen = exit;
  const left = seen.fullScreen.left;
  els.close.fire('click');
  await assertOver({ source });
  assert.equal(seen.fullScreen.left, left + 1);
  assert.equal(globalThis.document.fullscreenElement, null);
});
