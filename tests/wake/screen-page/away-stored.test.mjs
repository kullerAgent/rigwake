// The screen page's driver, wake/app/screen.js, outside development mode, for stage 3's build
// step 1: what the page keeps of its helper's form with the stored record (only "yes"), what it
// keeps in memory only ("old"), the fall back's cost in the day's count, and the records that
// always start in form 1. The driver runs in Node on the stand-in browser of harness.mjs, with a
// stand-in IndexedDB and localStorage, and the test plays the helper (play.mjs). Nothing listens
// on a port and nothing touches the network: every request ends in the stand-in fetch.
// Run alone: node --test tests/wake/screen-page/away-stored.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  APP, TEST_D, TEST_U, advance, browser, clock, fakeIndexedDB, fakeLocalStorage, load, makeBonded, makeCode, realWait, reload,
  seen, settle, state, until,
} from './harness.mjs';
import { HELLO, HELLO_CTL, assertOver, event, player, stateText } from './play.mjs';

const logic = await import(new URL('screen-logic.js', APP).href);
const idb = fakeIndexedDB();
const keys = await makeBonded(logic, idb);
const storage = fakeLocalStorage();
browser({ hostname: 'phone.test', search: '', indexedDB: idb, localStorage: storage });
const page = await load();
const { els } = page;
const p = player(page, keys);
const HELLO_AWAY = HELLO_CTL.replace('}', ',"away":1}');
const NO_ANSWER = "No answer from the PC. It may be asleep, or the screen helper isn't running.";
const stored = () => idb.stores.get('pairing').get('pairing');
const counts = () => JSON.parse(storage.items.get('rigwake.screenCounts') ?? 'null');
const day = () => new Date(clock.wall).toISOString().slice(0, 10);
const nowS = () => Math.floor(clock.wall / 1000);
/** The starts the page published since `from`, opened, in order (the answer goes to the same relay). */
const startsSince = async (from, k = p) => {
  const read = await Promise.all(seen.fetches.slice(from).filter((call) => call.url === '/api/relay').map((call) => k.readUp(call)));
  return read.filter((m) => m.y === 'start');
};

/** The page loaded again on what the store holds now. Its key store answers on the stand-in's own time. */
async function loadAgain() {
  await reload();
  await realWait(150);
  await settle();
}

/** From the start to a live picture, the helper saying `hello`; the offer answers `start`. */
async function linkOn(r, start, hello, sdp = 'v=0\r\n', away = undefined) {
  const fetches = seen.fetches.length;
  const offer = { y: 'offer', sid: start.sid, t: nowS(), sdp, ...(away === undefined ? {} : { away }) };
  r.source.says(event(await p.sealDown(offer)));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs.at(-1);
  await settle();
  p.linkUp(r);
  r.ctl.onmessage({ data: hello });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  assert.equal(state(), 'live');
}

test('old is forgotten at a reload, and yes is kept with the record', async () => {
  const before = stored();
  // A page with no word of its helper tries form 2 once. The helper is an older one.
  await p.fresh();
  let from = seen.fetches.length;
  let r = await p.toReply();
  assert.equal(r.start.v, 2);
  await advance(4000);
  await until(() => seen.fetches.length > from + 1, 'the fall back');
  const [, again] = await startsSince(from);
  await linkOn(r, again, HELLO);
  els.close.fire('click');
  await assertOver(r);
  assert.equal(stored(), before, '"old" is never stored');
  assert.equal(Object.hasOwn(stored(), 'away'), false);
  // The next view of this visit is form 1 at once.
  await p.fresh();
  r = await p.toReply();
  assert.deepEqual(Object.keys(r.start), ['y', 'sid', 't']);
  els.close.fire('click');
  await assertOver(r);

  // A reload forgets it: form 2 is tried again. This time the helper reads it.
  await loadAgain();
  await p.fresh();
  from = seen.fetches.length;
  r = await p.toReply();
  assert.equal(r.start.v, 2);
  await linkOn(r, r.start, HELLO_AWAY, 'v=0\r\n', false);
  await until(() => stored()?.away === 1, 'yes kept with the record');
  const kept = stored();
  assert.deepEqual(Object.keys(kept).sort(), ['away', 'bonded', 'd', 'down', 'u', 'up']);
  assert.deepEqual([kept.up, kept.down, kept.u, kept.d, kept.bonded], [before.up, before.down, TEST_U, TEST_D, true], 'the rest as it was');
  assert.equal(logic.recordKind(kept), 'done');
  els.close.fire('click');
  await assertOver(r);

  // Kept across a reload: form 2 with no fall back.
  await loadAgain();
  assert.equal(els.dial.hidden, false, 'Ready with View screen: the record with yes is a bonded one');
  await p.fresh();
  from = seen.fetches.length;
  r = await p.toReply();
  assert.equal(r.start.v, 2);
  await advance(7900);
  assert.equal(seen.fetches.length, from + 1, 'no fall back');
  await advance(100);
  assert.equal(els.words.textContent, NO_ANSWER);
  await assertOver(r);
});

test('the fall back costs one message of the days count, and goes only while the answer can go after it', async () => {
  await makeBonded(logic, idb); // A record with no word of its helper.
  await loadAgain();
  await p.fresh();
  const from = seen.fetches.length;
  const r = await p.toReply();
  assert.equal(counts().sent, 1);
  await advance(4000);
  await until(() => seen.fetches.length > from + 1, 'the fall back');
  assert.deepEqual(counts(), { day: day(), sent: 2, stop: 0 }, 'the fall back is one message');
  const [, again] = await startsSince(from);
  await linkOn(r, again, HELLO_AWAY);
  assert.equal(counts().sent, 3, 'and the answer the third');
  els.close.fire('click');
  await assertOver(r);

  // With two messages left, the start takes one, and the fall back is not sent: the answer could
  // not go after it. The first wait runs on.
  await makeBonded(logic, idb);
  await loadAgain();
  await p.fresh();
  storage.items.set('rigwake.screenCounts', JSON.stringify({ day: day(), sent: logic.SCREEN_CAP - 2, stop: 0 }));
  const late = seen.fetches.length;
  const last = await p.toReply();
  assert.equal(last.start.v, 2);
  assert.equal(counts().sent, logic.SCREEN_CAP - 1);
  await advance(7900);
  assert.equal(seen.fetches.length, late + 1, 'no fall back');
  assert.equal(counts().sent, logic.SCREEN_CAP - 1);
  await advance(100);
  assert.equal(els.words.textContent, NO_ANSWER);
  await assertOver(last);
});

test('a start under a kept yes that had no reply: the next start of the visit falls back, yes stays, and a form 1 offer works', async () => {
  // The review's finding 2: the owner went back to an older helper, which drops form 2 unread.
  await makeBonded(logic, idb);
  idb.stores.get('pairing').set('pairing', { ...stored(), away: 1 });
  await loadAgain();
  await p.fresh();
  let from = seen.fetches.length;
  let r = await p.toReply();
  assert.equal(r.start.v, 2);
  await advance(7900);
  assert.equal(seen.fetches.length, from + 1, 'no fall back under yes');
  await advance(100);
  assert.equal(els.words.textContent, NO_ANSWER);
  await assertOver(r);
  assert.equal(stored().away, 1, 'yes stays in the record');

  // The next start of this visit tries form 2 once, and form 1 after 4 s, as a page that knows nothing.
  await p.fresh();
  from = seen.fetches.length;
  r = await p.toReply();
  assert.equal(r.start.v, 2);
  await advance(3900);
  assert.equal(seen.fetches.length, from + 1, 'no fall back before 4 s');
  await advance(100);
  await until(() => seen.fetches.length > from + 1, 'the fall back');
  const [, again] = await startsSince(from);
  assert.deepEqual(again, { y: 'start', sid: r.start.sid, t: again.t }, "exactly today's start");
  assert.ok(again.t > r.start.t);
  // The older helper answers it in form 1, and the session runs as today.
  await linkOn(r, again, HELLO);
  els.close.fire('click');
  await assertOver(r);
  assert.equal(stored().away, 1, 'yes is still in the record');

  // Known as an old one now: form 1 at once, until a reload.
  await p.fresh();
  r = await p.toReply();
  assert.deepEqual(Object.keys(r.start), ['y', 'sid', 't']);
  els.close.fire('click');
  await assertOver(r);

  // A reload reads yes from the record again: form 2 with no fall back, as before.
  await loadAgain();
  await p.fresh();
  from = seen.fetches.length;
  r = await p.toReply();
  assert.equal(r.start.v, 2);
  await advance(4000);
  assert.equal(seen.fetches.length, from + 1, 'no fall back');
  els.close.fire('click');
  await assertOver(r);
});

test('an unbonded record always sends form 1, with no fall back', async () => {
  const code = logic.parseScreenCode(makeCode(logic));
  const codeKeys = await logic.deriveKeys(code.k);
  const q = player(page, codeKeys);
  // A scanned record, not bonded yet: its session is the bond's, inside its 10 minutes.
  await q.fresh();
  idb.stores.get('pairing').set('pairing', { up: codeKeys.up, down: codeKeys.down, u: TEST_U, d: TEST_D, scanned: clock.wall });
  await loadAgain();
  let from = seen.fetches.length;
  const bond = await q.bondToReply();
  assert.deepEqual(Object.keys(bond.start), ['y', 'sid', 't']);
  await advance(4000);
  assert.equal(seen.fetches.length, from + 1, 'no fall back');
  els.bondCancel.fire('click');
  await assertOver(bond);

  // A stage 1 record views under the QR key: form 1 too.
  idb.stores.get('pairing').set('pairing', { up: codeKeys.up, down: codeKeys.down, u: TEST_U, d: TEST_D });
  await loadAgain();
  await q.fresh();
  from = seen.fetches.length;
  const r = await q.toReply();
  assert.deepEqual(Object.keys(r.start), ['y', 'sid', 't']);
  await advance(4000);
  assert.equal(seen.fetches.length, from + 1, 'no fall back');
  // Its hello with away changes nothing stored: only a bonded record keeps it.
  r.source.says(event(await q.offerFor(r.start)));
  await until(() => state() === 'linking', 'Linking');
  r.pc = seen.pcs.at(-1);
  await settle();
  q.linkUp(r);
  r.ctl.onmessage({ data: HELLO_AWAY });
  await realWait(40);
  assert.deepEqual(Object.keys(stored()).sort(), ['d', 'down', 'u', 'up']);
  els.close.fire('click');
  await assertOver(r);
});
