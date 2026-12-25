// The screen page's driver, wake/app/screen.js: sessions outside development mode, with a
// stored pairing, the app's own relay for each publish and ntfy's own address for the stream,
// and the daily count in localStorage. The driver runs in
// Node on the stand-in browser of harness.mjs (a faked DOM, clocks and timers moved by hand,
// fetch, EventSource, RTCPeerConnection, navigator, IndexedDB and localStorage), and the test
// plays the helper (play.mjs). ntfy is never reached: every request ends in the stand-in fetch
// or EventSource. Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/paired-sessions.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  APP, TEST_D, TEST_U, advance, browser, clock, codesToFind, fakeIndexedDB, fakeLocalStorage, load, makeBonded, makeCode, plan,
  reload, seen, settle, state, until,
} from './harness.mjs';
import { assertOver, byeText, player } from './play.mjs';

const logic = await import(new URL('screen-logic.js', APP).href);
const idb = fakeIndexedDB();
// The sessions start from a bonded record (stage 2): its keys are the bond's.
const keys = await makeBonded(logic, idb);
const storage = fakeLocalStorage();
browser({ hostname: 'phone.test', search: '?dev&badoffer&badanswer', indexedDB: idb, localStorage: storage });
const page = await load();
const { els } = page;
const p = player(page, keys);
// A scanned code is not bonded yet: its first session is the bond's, under the code's own keys.
const scanned = player(page, await logic.deriveKeys(logic.parseScreenCode(makeCode(logic)).k));
const counts = () => JSON.parse(storage.items.get('rigwake.screenCounts') ?? 'null');
const day = () => new Date(clock.wall).toISOString().slice(0, 10);
const words = () => els.words.textContent;

/**
 * A publish through the app's own relay: POST to /api/relay, the channel `u` in X-Rws-Channel and
 * nowhere in the address, the sealed body, no-store and no referrer.
 */
function assertRelayed(call, u, what = 'the publish') {
  assert.equal(call.url, '/api/relay', what);
  const { signal, ...init } = call.init;
  assert.ok(signal instanceof AbortSignal, what);
  assert.deepEqual(Object.keys(init).sort(), ['body', 'cache', 'headers', 'method', 'referrerPolicy'], what);
  assert.equal(init.method, 'POST', what);
  assert.deepEqual(init.headers, { 'X-Rws-Channel': u }, what);
  assert.equal(init.cache, 'no-store', what);
  assert.equal(init.referrerPolicy, 'no-referrer', what);
  assert.match(init.body, /^rws1\.[A-Za-z0-9_-]{16}\.[A-Za-z0-9_-]{22,}$/, what);
}

test('a session publishes through the relay on the pairing\'s up channel, listens at ntfy.sh, and counts in localStorage before each request leaves', async () => {
  await p.fresh();
  assert.equal(state(), 'ready');
  const atFetch = [];
  const fetches = seen.fetches.length;
  plan.onFetch = () => atFetch.push(counts()?.sent);
  const r = await p.toLive();
  plan.onFetch = null;
  assert.equal(r.source.url, `https://ntfy.sh/${TEST_D}/sse`, 'the stream still opens at ntfy.sh');
  assertRelayed(r.startCall, TEST_U, 'the start');
  assertRelayed(r.answerCall, TEST_U, 'the answer');
  // No request names the up channel in its address, and none goes to ntfy.sh itself.
  for (const call of seen.fetches.slice(fetches)) {
    assert.equal(call.url.includes(TEST_U), false, 'no channel in the address');
    assert.equal(call.url.startsWith('https://ntfy.sh'), false, 'nothing is posted to ntfy.sh');
  }
  assert.deepEqual(atFetch, [1, 2], 'each message is counted and saved before its request goes out');
  assert.deepEqual(counts(), { day: day(), sent: 2, stop: 0 });
  assert.deepEqual([...storage.items.keys()], ['rigwake.screenCounts'], "the wake app's storage is never touched");
  // The switches of development mode do nothing here: the offer and the answer are as they were made.
  assert.equal(r.pc.remote.sdp.includes('a=fingerprint:sha-256 01:23:45:67'), true);
  assert.equal(r.answer.sdp.includes('a=fingerprint:sha-256 AB:CD:EF:01'), true);
  assert.equal(globalThis.window.screenDev, undefined);
  assert.equal(els.panel.hidden, true);
  els.close.fire('click');
  await assertOver(r);
});

test('a count another tab stored is the one that holds', async () => {
  await p.fresh();
  storage.items.set('rigwake.screenCounts', JSON.stringify({ day: day(), sent: 99, stop: 0 }));
  const sources = seen.sources.length;
  p.tap();
  assert.equal(words(), 'No more screen sessions today. The wake button still works.');
  assert.equal(seen.sources.length, sources);
  // Something else under the name counts as nothing stored.
  storage.items.set('rigwake.screenCounts', '{"day":7');
  const r = await p.toReply();
  assert.equal(counts().sent, 1);
  els.close.fire('click');
  await assertOver(r);
});

test('the daily stop mark is stored, and holds for a page opened later', async () => {
  await p.fresh();
  plan.fetch.push({ status: 429, json: { code: 42908 } });
  p.tap();
  seen.sources.at(-1).opens();
  await until(() => state() === 'error', 'the ending');
  assert.equal(words(), "The message service's daily limit is used up. Try again tomorrow.");
  const midnight = Date.UTC(new Date(clock.wall).getUTCFullYear(), new Date(clock.wall).getUTCMonth(), new Date(clock.wall).getUTCDate() + 1);
  assert.deepEqual(counts(), { day: day(), sent: 1, stop: midnight });
  await assertOver();

  await reload(); // A second run of the driver, as a page opened later the same day.
  assert.equal(state(), 'ready');
  const sources = seen.sources.length;
  p.tap();
  assert.equal(state(), 'error');
  assert.equal(words(), "The message service's daily limit is used up. Try again tomorrow.");
  assert.equal(seen.sources.length, sources);
  await assertOver();
});

test('storage that is off: the session runs, and the cap still holds for this visit', async () => {
  await p.fresh();
  const working = globalThis.localStorage;
  globalThis.localStorage = fakeLocalStorage({ broken: true });
  for (let i = 0; i < 99; i++) {
    plan.fetch.push('fail');
    p.tap();
    seen.sources.at(-1).opens();
    await until(() => state() === 'error', `ending ${i}`);
    assert.equal(words(), "Couldn't reach the message service. Check the internet connection.", `start ${i} was tried`);
    await advance(1000);
  }
  p.tap();
  assert.equal(words(), 'No more screen sessions today. The wake button still works.');
  globalThis.localStorage = working;
  await assertOver();
});

test('bye / unpaired forgets the stored pairing; Scan code is the only way on, and a new code pairs', async () => {
  await p.fresh();
  const r = await p.toLive();
  assert.ok(idb.stores.get('pairing').get('pairing'));
  r.ctl.onmessage({ data: byeText('unpaired') });
  assert.equal(state(), 'ended');
  assert.equal(words(), 'This phone is no longer paired');
  assert.equal(els.mainButton.textContent, 'Scan code');
  assert.equal(els.scanButton.hidden, true);
  assert.equal(els.dial.hidden, true);
  assert.equal(r.ctl.sent.some((text) => text.includes('"bye"')), false);
  await until(() => idb.stores.get('pairing').get('pairing') === undefined, 'the record being deleted');
  await assertOver(r);

  // A scan that is cancelled comes back to that same ending.
  els.mainButton.fire('click');
  await until(() => !els.scanner.hidden, 'the scanner');
  els.scanCancel.fire('click');
  assert.equal(els.card.hidden, false);
  assert.equal(state(), 'ended');
  assert.equal(words(), 'This phone is no longer paired');
  await advance(500);

  // A new code from RigWake Setup pairs again, and the next session uses its channels.
  const u = 'rws-newUp'.padEnd(26, '0');
  const d = 'rws-newDown'.padEnd(26, '0');
  codesToFind.push([makeCode(logic, { u, d })]);
  els.mainButton.fire('click');
  await until(() => state() === 'ready', 'Ready');
  await until(() => idb.stores.get('pairing').get('pairing') !== undefined, 'the new record');
  assert.equal(idb.stores.get('pairing').get('pairing').u, u);
  await settle();
  assert.equal(els.mainButton.textContent, 'Finish pairing');
  const again = await scanned.bondToReply();
  assert.equal(again.source.url, `https://ntfy.sh/${d}/sse`);
  assertRelayed(again.startCall, u);
  els.bondCancel.fire('click');
  await assertOver(again);
});

test('a key store that answers after a scan has paired the page changes nothing', async () => {
  await p.fresh();
  // The page opens on a store that is slow, and holds an older pairing.
  const slow = fakeIndexedDB({ slow: true });
  slow.stores.set('pairing', new Map([['pairing', { up: keys.up, down: keys.down, u: TEST_U, d: TEST_D }]]));
  globalThis.indexedDB = slow;
  await reload();
  await advance(3000);
  assert.equal(state(), 'unpaired');
  // A code is scanned meanwhile.
  const u = 'rws-scanUp'.padEnd(26, '0');
  const d = 'rws-scanDown'.padEnd(26, '0');
  codesToFind.push([makeCode(logic, { u, d })]);
  els.mainButton.fire('click');
  await until(() => state() === 'ready', 'Ready');
  // Now the store answers: the read from the start, and the write of the new pairing.
  slow.answer();
  await settle();
  assert.equal(state(), 'ready');
  assert.equal(slow.stores.get('pairing').get('pairing').u, u);
  assert.equal(els.mainButton.textContent, 'Finish pairing');
  const r = await scanned.bondToReply();
  assert.equal(r.source.url, `https://ntfy.sh/${d}/sse`, 'the session talks on the scanned pairing');
  assertRelayed(r.startCall, u);
  els.bondCancel.fire('click');
  await assertOver(r);
  globalThis.indexedDB = idb;
});

test("the relay's answers end a start as ntfy.sh's did: 42908 daily, any other 429 rate, another status publish", async () => {
  const endings = [
    [{ status: 429, json: { code: 42908 } }, "The message service's daily limit is used up. Try again tomorrow."],
    [{ status: 429, json: { code: 42901 } }, 'Too many messages just now. Try again in a minute.'],
    [{ status: 429 }, 'Too many messages just now. Try again in a minute.'],
    [{ status: 403 }, "Couldn't reach the message service. Check the internet connection."],
    [{ status: 502 }, "Couldn't reach the message service. Check the internet connection."],
    ['fail', "Couldn't reach the message service. Check the internet connection."],
  ];
  // The tests before leave a scanned pairing: the page opens again on the bonded record.
  await p.fresh();
  await makeBonded(logic, idb);
  globalThis.indexedDB = idb;
  await reload();
  await settle();
  assert.equal(els.dial.hidden, false, 'Ready with View screen');
  for (const [how, said] of endings) {
    await p.fresh();
    plan.fetch.push(how);
    p.tap();
    seen.sources.at(-1).opens();
    await until(() => state() === 'error', `the ending for ${JSON.stringify(how)}`);
    assertRelayed(seen.fetches.at(-1), TEST_U);
    assert.equal(words(), said, JSON.stringify(how));
    await assertOver();
  }
});
