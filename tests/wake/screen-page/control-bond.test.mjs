// The screen page's driver, wake/app/screen.js, with the bond (stage 2, build step 4): what the
// page stores and when, the bond's session from Finish pairing to "Pairing is finished.", and
// every way it fails. On a host that is not the development one, so the key store counts: a
// stand-in IndexedDB that the test reads. The driver runs in Node on the stand-in browser of
// harness.mjs, and the test plays the helper (play.mjs). Nothing listens on a port and nothing
// touches the network.
// Every key, secret, number and fingerprint here is made up for the tests, or is the shared
// vectors'. A bond value is compared as true or false, so a failing test prints none of it.
// Each visit() is a new run of the driver alone on the same stand-in page, with its own store.
// Run alone: node --test tests/wake/screen-page/control-bond.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  TEST_D, TEST_U, advance, browser, channel, clock, codesToFind, fakeIndexedDB, fakeLocalStorage, freeze, hide, load, makeCode,
  pageHide, reload, seen, settle, state, timers, unhide, until,
} from './harness.mjs';
import {
  BOND_B, BOND_D, BOND_U, HELLO, HELLO_BOND, HELLO_CTL, NH, PC_PRINT, assertOver, bondKeyText, bondNoText, bondNonceText,
  bondShowText, byeText, controlText, ctlStateOf, grantText, helperCommitment, made32, player, sdpWith, stateText,
} from './play.mjs';

/** The shared vectors: the bond's cases are made and checked by wake/tools/screen-vectors.mjs. */
const vectors = JSON.parse(readFileSync(new URL('../../../wake/screen-vectors.json', import.meta.url), 'utf8'));
const hex = (text) => Uint8Array.from(text.match(/../g), (pair) => parseInt(pair, 16));
const b64 = (text) => new Uint8Array(Buffer.from(text, 'base64url'));
/** True when both are the same bytes. Compared so, a failing test prints no value. */
const same = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);

const storage = fakeLocalStorage();
let idb = fakeIndexedDB();
// ?dev on any other host is not development mode.
browser({ hostname: 'phone.test', search: '?dev', indexedDB: idb, localStorage: storage });
const page = await load();
const { els, logic } = page;
/** The scanned code's keys, and the keys of the secret the stand-in helper's bond_key carries. */
const qrKeys = await logic.deriveKeys(logic.parseScreenCode(makeCode(logic)).k);
const bondKeys = await logic.deriveKeys(Uint8Array.from(BOND_B));
const qr = player(page, qrKeys);
const bonded = player(page, bondKeys);

/** The page's stored record, or undefined. */
const record = () => idb.stores.get('pairing')?.get('pairing');
/** A record as a scan stores it, scanned `age` ms ago; one as a made bond stores it; and stage 1's. */
const scannedRecord = (age = 0) => ({ up: qrKeys.up, down: qrKeys.down, u: TEST_U, d: TEST_D, scanned: clock.wall - age });
const bondedRecord = () => ({ up: bondKeys.up, down: bondKeys.down, u: BOND_U, d: BOND_D, bonded: true });
const oldRecord = () => ({ up: qrKeys.up, down: qrKeys.down, u: TEST_U, d: TEST_D });

/**
 * A new visit: the page opened again, on a new day with nothing running, on a store that holds
 * what `make` gives then (nothing when it is left out). Gives that load's driver.
 */
async function visit(make, options) {
  pageHide(); // The page before goes away: a session a failed test left up ends here.
  await qr.fresh();
  idb = fakeIndexedDB(options);
  if (make) idb.stores.set('pairing', new Map([['pairing', make()]]));
  globalThis.indexedDB = idb;
  const driver = await reload();
  await settle();
  return driver;
}

const words = () => els.words.textContent;
const detail = () => (els.detail.hidden ? '' : els.detail.textContent);
const FINISH_LINE = 'One more step at the PC: compare a 6-digit code.';
const RAN_OUT = 'Pairing ran out. Pair again at the PC.';

/** Ready, with Finish pairing on the plain main button and its line. */
function assertFinish(what = 'Ready') {
  assert.equal(state(), 'ready', what);
  assert.equal(els.mainButton.hidden, false, what);
  assert.equal(els.mainButton.textContent, 'Finish pairing', what);
  assert.equal(els.dial.hidden, true, what);
  assert.equal(detail(), FINISH_LINE, what);
}
/** Ready, with View screen on the dial. */
function assertView(what = 'Ready') {
  assert.equal(state(), 'ready', what);
  assert.equal(els.dial.hidden, false, what);
  assert.equal(els.mainButton.hidden, true, what);
}
/** A card whose one way on is Scan code. */
function assertScanAlone(what) {
  assert.equal(els.mainButton.hidden, false, what);
  assert.equal(els.mainButton.textContent, 'Scan code', what);
  assert.equal(els.scanButton.hidden, true, what);
  assert.equal(els.dial.hidden, true, what);
}

// ---- What is stored, and what Ready offers ----

test('a scanned code is stored with its scan time, and Ready says Finish pairing with its line', async () => {
  assert.equal(state(), 'unpaired');
  codesToFind.push([makeCode(logic)]);
  const at = clock.wall;
  els.mainButton.fire('click');
  await until(() => state() === 'ready', 'Ready');
  assertFinish();
  await until(() => record() !== undefined, 'the stored record');
  const stored = record();
  assert.deepEqual(Object.keys(stored).sort(), ['d', 'down', 'scanned', 'u', 'up']);
  assert.equal(stored.scanned, at, "the scan's time on the phone's own clock, in ms");
  assert.deepEqual([stored.u, stored.d], [TEST_U, TEST_D]);
  assert.ok(stored.up instanceof CryptoKey && stored.down instanceof CryptoKey);
  assert.deepEqual([stored.up.extractable, stored.down.extractable], [false, false]);
  await advance(1000);
  assert.equal(timers.size, 0);
});

test("the record's kind at the load: a scanned one offers Finish pairing, a bonded one and stage 1's View screen, and nothing else is a pairing", async () => {
  await visit(() => scannedRecord());
  assertFinish('a scanned record');
  await visit(() => bondedRecord());
  assertView('a bonded record');
  assert.equal(detail(), '', 'a bond of an earlier visit is no news');
  await visit(() => oldRecord());
  assertView("stage 1's record");
  const notRecords = [
    () => ({ ...scannedRecord(), bonded: true }),
    () => ({ ...oldRecord(), bonded: false }),
    () => ({ ...oldRecord(), bonded: 1 }),
    () => ({ ...scannedRecord(), more: 1 }),
    () => ({ ...bondedRecord(), up: 'a key' }),
    () => ({ ...bondedRecord(), d: BOND_U }),
  ];
  for (const [i, make] of notRecords.entries()) {
    await visit(make);
    assert.equal(state(), 'unpaired', `not a record, ${i}`);
    assert.equal(els.mainButton.textContent, 'Scan code', `not a record, ${i}`);
  }
});

test('Finish pairing asks for no full screen, and View screen still does, inside the tap', async () => {
  await visit(() => scannedRecord());
  assertFinish();
  const was = { ...seen.fullScreen };
  const r = await qr.bondToReply();
  assert.deepEqual([seen.fullScreen.asked, seen.fullScreen.locked], [was.asked, was.locked], 'no full screen and no orientation asked for');
  // The bond's session is a card, upright: no stage, and none of stage 1's Asking.
  assert.equal(els.card.hidden, false);
  assert.equal(els.stage.hidden, true);
  assert.equal(els.title.textContent, 'Finish pairing');
  assert.equal(words(), 'Finishing pairing…');
  // Its start goes out as stage 1's does, under the scanned code's keys on its channels.
  assert.equal(r.start.y, 'start');
  assert.equal(r.source.url, `https://ntfy.sh/${TEST_D}/sse`);
  assert.equal(r.startCall.url, '/api/relay');
  assert.deepEqual(r.startCall.init.headers, { 'X-Rws-Channel': TEST_U });
  els.bondCancel.fire('click');
  await assertOver(r);
  assert.deepEqual([seen.fullScreen.asked, seen.fullScreen.locked], [was.asked, was.locked]);

  await visit(() => bondedRecord());
  assertView();
  const asked = seen.fullScreen.asked;
  bonded.tap();
  assert.equal(seen.fullScreen.asked, asked + 1, 'full screen is asked for inside the tap');
  assert.equal(state(), 'asking');
  els.close.fire('click');
  await assertOver();
});

test('an unbonded record older than 10 minutes is deleted at the load and at the tap, and no start goes out', async () => {
  const ranOut = async (what) => {
    assert.equal(state(), 'ended', what);
    assert.equal(words(), RAN_OUT, what);
    assertScanAlone(what);
    await until(() => record() === undefined, `${what}: the record being deleted`);
  };
  // At the load: older than 10 minutes, or a scan time the window can't be judged by.
  const stale = [
    ['10 minutes old', (wall) => wall - 600_000],
    ['a day old', (wall) => wall - 86_400_000],
    ['ahead of the clock', (wall) => wall + 1000],
    ['no number', () => 'yesterday'],
    ['no whole number of ms', (wall) => wall - 1000.5],
  ];
  for (const [what, scanned] of stale) {
    const [sources, fetches] = [seen.sources.length, seen.fetches.length];
    await visit(() => ({ ...scannedRecord(), scanned: scanned(clock.wall) }));
    await ranOut(what);
    assert.deepEqual([seen.sources.length, seen.fetches.length], [sources, fetches], `${what}: nothing went out`);
  }
  // The next visit finds nothing: stage 1's not-paired card.
  await qr.fresh();
  await reload();
  assert.equal(state(), 'unpaired');

  // Just inside the 10 minutes the record is kept.
  await visit(() => scannedRecord(599_999));
  assertFinish('just inside');
  assert.equal(record().scanned, clock.wall - 599_999);

  // At the tap: the page was opened in time and left open. No timer deletes the record; the tap does.
  await visit(() => scannedRecord(590_000));
  assertFinish();
  await advance(10_000);
  assertFinish('nothing happens by itself');
  assert.ok(record());
  let [sources, fetches] = [seen.sources.length, seen.fetches.length];
  els.mainButton.fire('click');
  await ranOut('at the tap');
  assert.deepEqual([seen.sources.length, seen.fetches.length], [sources, fetches], 'no stream and no start');
  await assertOver();

  // Between the tap and the start: the stream took its time, and the 10 minutes ended meanwhile.
  await visit(() => scannedRecord(598_000));
  [sources, fetches] = [seen.sources.length, seen.fetches.length];
  els.mainButton.fire('click');
  assert.equal(state(), 'pairing');
  const source = seen.sources[sources];
  await advance(2500);
  source.opens();
  await until(() => state() === 'ended', 'the ending');
  await ranOut('before the start');
  assert.equal(seen.fetches.length, fetches, 'no start goes out');
  await assertOver({ source });
});

test('a key store that answers late with an unbonded record: taken up inside its 10 minutes, deleted past them', async () => {
  await visit(() => scannedRecord(300_000), { slow: true });
  await advance(3000);
  assert.equal(state(), 'unpaired');
  idb.answer();
  await until(() => state() === 'ready', 'Ready');
  assertFinish();
  assert.equal(timers.size, 0);

  await visit(() => scannedRecord(700_000), { slow: true });
  await advance(3000);
  assert.equal(state(), 'unpaired');
  idb.answer();
  await until(() => state() === 'ended', 'the ending');
  assert.equal(words(), RAN_OUT);
  assertScanAlone();
  idb.answer(); // The delete.
  await until(() => record() === undefined, 'the record being deleted');
  assert.equal(timers.size, 0);
});

test('a page left open on its record never deletes a newer one that the same page stored somewhere else', async () => {
  // Two tabs, or a Chrome tab and the installed app, share one key store. This page still holds
  // the record it loaded, in memory; the other has stored a newer one since.
  const elsewhere = (make) => idb.stores.get('pairing').set('pairing', make());
  const ranOut = (what) => {
    assert.equal(state(), 'ended', what);
    assert.equal(words(), RAN_OUT, what);
  };

  // The other finished the bond. Here the 10 minutes end, and the tap forgets this page's own
  // record: the bonded one stays stored, and the page takes it up.
  await visit(() => scannedRecord(590_000));
  assertFinish();
  elsewhere(bondedRecord);
  await advance(11_000);
  const [sources, fetches] = [seen.sources.length, seen.fetches.length];
  els.mainButton.fire('click');
  await until(() => state() === 'ready', 'Ready');
  assertView('the record the other one stored');
  assert.deepEqual([record().bonded, record().u, record().d], [true, BOND_U, BOND_D], 'the bonded record is still stored');
  assert.deepEqual([seen.sources.length, seen.fetches.length], [sources, fetches], 'no start went out under the dead keys');
  const view = await bonded.toReply();
  assert.equal(view.source.url, `https://ntfy.sh/${BOND_D}/sse`, 'and it views with that record');
  els.close.fire('click');
  await assertOver(view);

  // The other scanned a new code. This page's bonded record is said to be gone (bye / unpaired):
  // the new scan stays stored, and the page offers to finish it.
  await visit(() => bondedRecord());
  const r = await bonded.toLive();
  elsewhere(() => scannedRecord());
  const { scanned } = record();
  r.ctl.onmessage({ data: byeText('unpaired') });
  await until(() => state() === 'ready', 'Ready');
  assertFinish('the scan the other one stored');
  assert.equal(record().scanned, scanned);
  await assertOver(r);

  // What the store holds is this page's own record: it is deleted, as before.
  await visit(() => scannedRecord(590_000));
  elsewhere(() => scannedRecord(590_000));
  await advance(11_000);
  els.mainButton.fire('click');
  ranOut('its own record');
  await until(() => record() === undefined, 'the record being deleted');
  ranOut('nothing is left to take up');
  // And something there that is no record at all is nobody's: it goes too.
  await visit(() => scannedRecord(590_000));
  elsewhere(() => ({ junk: true }));
  await advance(11_000);
  els.mainButton.fire('click');
  await until(() => record() === undefined, 'the junk being deleted');
  ranOut('junk');
  assertScanAlone();
  assert.equal(timers.size, 0);
});

// ---- The bond's session, as far as the code card ----

const AGAIN = "Pairing wasn't finished. Try again.";
/** What the page said about the bond on ctl, and its bye, in order, by kind. */
const kinds = (r) => (r.ctl ? qr.bondSaid(r).map((m) => (m.y === 'bye' ? `bye/${m.r}` : m.y)) : []);
/** The page's bond texts on ctl, as they went. */
const bondTexts = (r) => r.ctl.sent.filter((text) => text.includes('"bond_'));
/** A card whose one way on is Try again. */
function assertTryAgain(what) {
  assert.equal(els.mainButton.hidden, false, what);
  assert.equal(els.mainButton.textContent, 'Try again', what);
  assert.equal(els.scanButton.hidden, true, what);
  assert.equal(els.dial.hidden, true, what);
}
/** The code line shows the six digits the helper made, in two groups. True or false, so no code is printed. */
const showsCode = (r) => els.bondCode.hidden === false && els.bondCode.textContent === `${r.code.slice(0, 3)} ${r.code.slice(3)}`;
/** The fingerprint line of a description sdpWith made. */
const printLine = (print) => sdpWith(print).split('\r\n').find((line) => line.startsWith('a=fingerprint'));

test('a link whose helper says unbonded is still up after 6 s', async () => {
  await visit(() => scannedRecord());
  const locks = seen.locks.length;
  const r = await qr.toBondCode();
  // Stage 1 ends a link with no picture after 5 s. An unbonded link has none, and stays up.
  await qr.bondPass(r, 6000);
  assert.equal(state(), 'pairing');
  assert.equal(r.pc.closed, false);
  // Past stage 1's silence time too: the helper's stats are what arrives.
  await qr.bondPass(r, 30_000);
  assert.equal(state(), 'pairing');
  assert.equal(showsCode(r), true);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open']);
  // No picture is taken from an unbonded link, whatever arrives on it.
  r.pc.ontrack({ receiver: {}, streams: [{}], track: {} });
  assert.equal(els.video.srcObject ?? null, null);
  assert.equal(els.stage.hidden, true);
  assert.equal(seen.locks.length, locks, 'no wake lock is asked for');
  els.bondCancel.fire('click');
  await assertOver(r);
});

test('bond_ask goes once, when hello with ctl, ctl_state not bonded and state / unbonded are all in, in any order', async () => {
  const texts = { hello: HELLO_BOND, ctl_state: ctlStateOf(false, false), state: stateText('unbonded') };
  const orders = [
    ['hello', 'ctl_state', 'state'], ['hello', 'state', 'ctl_state'], ['ctl_state', 'hello', 'state'],
    ['ctl_state', 'state', 'hello'], ['state', 'hello', 'ctl_state'], ['state', 'ctl_state', 'hello'],
  ];
  for (const order of orders) {
    await visit(() => scannedRecord());
    const r = await qr.bondToLinked();
    for (const name of order.slice(0, 2)) r.ctl.onmessage({ data: texts[name] });
    await settle();
    assert.deepEqual(kinds(r), [], `${order}: nothing goes before all three are in`);
    r.ctl.onmessage({ data: texts[order[2]] });
    await until(() => kinds(r).length > 0, 'bond_ask');
    // Said again, they ask for nothing again.
    for (const name of order) r.ctl.onmessage({ data: texts[name] });
    await settle();
    assert.deepEqual(kinds(r), ['bond_ask'], `${order}`);
    assert.equal(state(), 'pairing');
    els.bondCancel.fire('click');
    await assertOver(r);
    assert.deepEqual(kinds(r), ['bond_ask', 'bond_end', 'bye/closed'], `${order}: Cancel`);
  }
  // A helper that says the pairing is bonded is asked for nothing.
  await visit(() => scannedRecord());
  const r = await qr.bondToLinked();
  for (const text of [HELLO_BOND, ctlStateOf(true, true), stateText('unbonded')]) r.ctl.onmessage({ data: text });
  await settle();
  assert.deepEqual(kinds(r), []);
  assert.equal(state(), 'pairing');
  els.bondCancel.fire('click');
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bye/closed'], 'Cancel before bond_ask sends no bond_end');
  assert.equal(words(), AGAIN);
});

test("the page's 10 minutes at bond_ask: a link held up past them is asked for nothing, and the record is forgotten", async () => {
  // The session began in time. What answered says two of its three things, and holds the third
  // back until the 10 minutes since the scan are over. The helper refuses a bond_ask that comes
  // outside its window; the page, which keeps the same window by its own clock, sends none.
  await visit(() => scannedRecord(590_000));
  let r = await qr.bondToLinked();
  r.ctl.onmessage({ data: HELLO_BOND });
  r.ctl.onmessage({ data: stateText('unbonded') });
  await qr.bondPass(r, 12_000);
  assert.equal(state(), 'pairing');
  assert.ok(record());
  r.ctl.onmessage({ data: ctlStateOf(false, false) });
  await until(() => state() !== 'pairing', 'the ending');
  assert.equal(state(), 'ended');
  assert.equal(words(), RAN_OUT);
  assertScanAlone();
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bye/closed'], 'no bond_ask goes out past the 10 minutes');
  await until(() => record() === undefined, 'the record being forgotten');

  // Held up as long, but still inside the 10 minutes: bond_ask goes.
  await visit(() => scannedRecord(560_000));
  r = await qr.bondToLinked();
  r.ctl.onmessage({ data: HELLO_BOND });
  r.ctl.onmessage({ data: stateText('unbonded') });
  await qr.bondPass(r, 12_000);
  r.ctl.onmessage({ data: ctlStateOf(false, false) });
  await until(() => kinds(r).length > 0, 'bond_ask');
  assert.deepEqual(kinds(r), ['bond_ask']);
  els.bondCancel.fire('click');
  await assertOver(r);
  assert.ok(record());
});

test('the commitment, bond_open only after bond_nonce, the code both ends make, and Cancel', async () => {
  await visit(() => scannedRecord(60_000));
  const { scanned } = record();
  const r = await qr.toBondAsk();
  assert.deepEqual(Object.keys(r.ask), ['y', 'c']);
  assert.equal(bondTexts(r)[0].length, 66);
  assert.equal(words(), 'Finishing pairing…');
  assert.equal(els.bondCancel.hidden, false);
  await qr.bondPass(r, 1000);
  assert.deepEqual(kinds(r), ['bond_ask'], "the page's number stays hidden until the helper has given its own");

  qr.bondNonce(r);
  assert.deepEqual(Object.keys(r.open), ['y', 'n']);
  assert.equal(bondTexts(r)[1].length, 67);
  const nP = b64(r.open.n);
  assert.equal(nP.length, 32);
  assert.equal(same(helperCommitment(nP), b64(r.ask.c)), true, 'c fixes nP: SHA-256 of "rws-bond c1" and nP');
  assert.equal(els.bondCode.hidden, true, "no code before the PC's window is up");

  // A second number from the helper, now that the page has shown its own, is not taken: one
  // picked after seeing the page's could be picked to make two codes agree. No second bond_open
  // goes, and the code below is the one made from the first number.
  r.ctl.onmessage({ data: bondNonceText(made32(9)) });
  await settle();
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open'], 'one bond_open, for the first number');

  await qr.bondShow(r);
  assert.equal(state(), 'pairing');
  assert.equal(els.title.textContent, 'Finish pairing');
  assert.equal(words(), 'Check this code at the PC');
  assert.equal(detail(), 'If the PC shows the same code, click Matches there.');
  assert.equal(showsCode(r), true, 'the code the helper makes from both fingerprints, the sid and both numbers');
  assert.equal(els.bondCancel.hidden, false);
  assert.deepEqual([els.bondYes.hidden, els.bondNo.hidden], [true, true]);

  // A second bond_nonce and a second bond_show change nothing.
  r.ctl.onmessage({ data: bondNonceText(made32(9)) });
  r.ctl.onmessage({ data: bondShowText(60) });
  await settle();
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open']);
  assert.equal(showsCode(r), true);
  // Nothing of the bond is stored: the record is the scan's.
  assert.deepEqual(Object.keys(record()).sort(), ['d', 'down', 'scanned', 'u', 'up']);

  // Cancel: bond_end, then the bye. The record stays: the QR key is still good inside the window.
  els.bondCancel.fire('click');
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bond_end', 'bye/closed']);
  assert.equal(bondTexts(r)[2].length, 16);
  assert.equal(state(), 'ended');
  assert.equal(words(), AGAIN);
  assertTryAgain();
  assert.equal(els.bondCode.hidden, true);
  assert.equal(record().scanned, scanned);

  // Try again runs the bond again: no full screen, and a new number.
  const asked = seen.fullScreen.asked;
  const again = await qr.toBondAsk();
  assert.equal(seen.fullScreen.asked, asked);
  assert.equal(again.ask.c === r.ask.c, false, 'a new random number for each bond');
  assert.equal(again.start.sid === r.start.sid, false);
  els.bondCancel.fire('click');
  await assertOver(again);
});

test('a hello without ctl: the older-helper card, and no bond message goes out', async () => {
  await visit(() => scannedRecord(60_000));
  const { scanned } = record();
  const r = await qr.bondToLinked();
  r.ctl.onmessage({ data: ctlStateOf(false, false) });
  r.ctl.onmessage({ data: stateText('unbonded') });
  r.ctl.onmessage({ data: HELLO });
  await until(() => state() !== 'pairing', 'the ending');
  assert.equal(state(), 'ended');
  assert.equal(words(), "The PC's screen helper is older than this app. Update it at the PC.");
  assertTryAgain();
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bye/closed'], 'nothing of the bond was sent');
  assert.equal(record().scanned, scanned, 'the record is kept');
});

test('each bond_no word, bye / expired, Cancel and each wait: its card, what was sent, what is left stored', async () => {
  const to = {
    start: () => qr.bondToReply(),
    linked: () => qr.bondToLinked(),
    ask: () => qr.toBondAsk(),
    open: async () => {
      const r = await qr.toBondAsk();
      qr.bondNonce(r);
      return r;
    },
    code: () => qr.toBondCode(),
  };
  const saidAt = { start: [], linked: [], ask: ['bond_ask'], open: ['bond_ask', 'bond_open'], code: ['bond_ask', 'bond_open'] };
  const no = (word) => (r) => r.ctl.onmessage({ data: bondNoText(word) });
  const bye = (word) => (r) => r.ctl.onmessage({ data: byeText(word) });
  const cancel = () => els.bondCancel.fire('click');
  const BONDED = 'This PC is already paired with a phone. Pair again at the PC.';
  const PROBLEM = 'The PC hit a problem. Try again.';
  // What fails, the step it comes at, how, the card's words, what the page says after it, and
  // whether the record is kept (Try again) or forgotten (Scan code).
  const cases = [
    ['bond_no / window', 'ask', no('window'), RAN_OUT, ['bye/closed'], false],
    ['bond_no / tries', 'ask', no('tries'), RAN_OUT, ['bye/closed'], false],
    ['bond_no / bonded', 'ask', no('bonded'), BONDED, ['bye/closed'], false],
    ['bond_no / busy', 'ask', no('busy'), AGAIN, ['bye/closed'], true],
    ['bond_no / locked', 'ask', no('locked'), 'Unlock the PC, then try again.', ['bye/closed'], true],
    ['bond_no / error', 'ask', no('error'), PROBLEM, ['bye/closed'], true],
    ['bond_no with a word the page does not know', 'ask', no('later'), PROBLEM, ['bye/closed'], true],
    ['bond_no / timeout before the code', 'ask', no('timeout'), AGAIN, ['bye/closed'], true],
    ['bond_no / timeout after bond_open', 'open', no('timeout'), AGAIN, ['bye/closed'], true],
    ['bond_no / bad', 'open', no('bad'), "The PC couldn't check this phone. Try again; if it repeats, pair again at the PC.", ['bye/closed'], true],
    ['bond_no / nohide', 'open', no('nohide'), "The PC couldn't show the code.", ['bye/closed'], true],
    ['bond_no / timeout at the code', 'code', no('timeout'), 'Nobody confirmed at the PC. Try again.', ['bye/closed'], true],
    ['bond_no / mismatch', 'code', no('mismatch'), 'The PC said the codes differ. Pair again at the PC.', ['bye/closed'], false],
    ['bye / expired before the ask', 'linked', bye('expired'), RAN_OUT, [], false],
    ['bye / expired at the code', 'code', bye('expired'), RAN_OUT, [], false],
    ['Cancel before the link', 'start', cancel, AGAIN, [], true],
    ['Cancel before bond_ask', 'linked', cancel, AGAIN, ['bye/closed'], true],
    ['Cancel after bond_ask', 'ask', cancel, AGAIN, ['bond_end', 'bye/closed'], true],
    ['Cancel at the code', 'code', cancel, AGAIN, ['bond_end', 'bye/closed'], true],
  ];
  for (const [what, at, fail, text, said, kept] of cases) {
    await visit(() => scannedRecord(60_000));
    const { scanned } = record();
    const r = await to[at]();
    fail(r);
    // A refusal that keeps the record waits a moment for the helper's bye (see the test below).
    await advance(500);
    await until(() => state() !== 'pairing', `${what}: the ending`);
    assert.equal(state(), 'ended', what);
    assert.equal(words(), text, what);
    assert.equal(els.bondCode.hidden, true, what);
    assert.equal(els.bond.hidden, true, what);
    await assertOver(r);
    assert.deepEqual(kinds(r), [...saidAt[at], ...said], `${what}: what was sent`);
    if (kept) {
      assertTryAgain(what);
      assert.equal(record()?.scanned, scanned, `${what}: the record is kept`);
    } else {
      assertScanAlone(what);
      await until(() => record() === undefined, `${what}: the record being forgotten`);
    }
  }

  // The page's own waits. 5 s with no bond_nonce after bond_ask:
  await visit(() => scannedRecord());
  let r = await qr.toBondAsk();
  await qr.bondPass(r, 4000);
  assert.equal(state(), 'pairing');
  await qr.bondPass(r, 2000);
  assert.equal(words(), AGAIN);
  assertTryAgain();
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bond_ask', 'bye/closed']);
  assert.ok(record());

  // 5 s with no bond_show after bond_open: a wait of its own.
  await visit(() => scannedRecord());
  r = await qr.toBondAsk();
  await qr.bondPass(r, 4000);
  qr.bondNonce(r);
  await qr.bondPass(r, 4000);
  assert.equal(state(), 'pairing');
  await qr.bondPass(r, 2000);
  assert.equal(words(), AGAIN);
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bye/closed']);
  assert.ok(record());

  // Those waits stand still while nothing arrives on ctl, and start again from zero when it is back.
  await visit(() => scannedRecord());
  r = await qr.toBondAsk();
  await qr.bondPass(r, 3000);
  await qr.bondPass(r, 12_000, { heartbeat: false, pongs: false });
  assert.equal(state(), 'pairing', 'no wait runs while ctl is quiet');
  await qr.bondPass(r, 4000);
  assert.equal(state(), 'pairing', 'the wait began again');
  await qr.bondPass(r, 2000);
  assert.equal(words(), AGAIN);
  await assertOver(r);

  // The helper's seconds at the code window and 5 more, with no bond_key.
  await visit(() => scannedRecord());
  r = await qr.toBondCode({ s: 7 });
  await qr.bondPass(r, 11_000);
  assert.equal(state(), 'pairing');
  assert.equal(showsCode(r), true);
  await qr.bondPass(r, 2000);
  assert.equal(state(), 'ended');
  assert.equal(words(), "Pairing couldn't be saved on this phone. Pair again at the PC.");
  assertScanAlone();
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bye/closed']);
  await until(() => record() === undefined, 'the record being forgotten');
});

test('the try that uses up the pairing: bond_no, then at once bye / expired, is "Pairing ran out" with the record forgotten', async () => {
  const NOBODY = 'Nobody confirmed at the PC. Try again.';
  const toOpen = async () => {
    const r = await qr.toBondAsk();
    qr.bondNonce(r);
    return r;
  };
  // On the third failed try the helper says bond_no and, in the same go, bye / expired: the
  // pairing is dead. The page must not show it as one to try again.
  const cases = [
    ['timeout at the code', () => qr.toBondCode(), 'timeout', ['bond_ask', 'bond_open']],
    ['bad after bond_open', toOpen, 'bad', ['bond_ask', 'bond_open']],
    ['timeout before bond_open', () => qr.toBondAsk(), 'timeout', ['bond_ask']],
  ];
  for (const [what, to, word, said] of cases) {
    await visit(() => scannedRecord(60_000));
    const r = await to();
    r.ctl.onmessage({ data: bondNoText(word) });
    r.ctl.onmessage({ data: byeText('expired') });
    await until(() => state() !== 'pairing', `${what}: the ending`);
    assert.equal(state(), 'ended', what);
    assert.equal(words(), RAN_OUT, what);
    assertScanAlone(what);
    await assertOver(r);
    assert.deepEqual(kinds(r), said, `${what}: the helper said bye first, so none is said back`);
    await until(() => record() === undefined, `${what}: the record being forgotten`);
    await again();
    assert.equal(state(), 'unpaired', `${what}: the next visit`);
  }

  // With no bye the refusal's own card comes a moment later, and the record is kept.
  await visit(() => scannedRecord(60_000));
  let { scanned } = record();
  let r = await qr.toBondCode();
  r.ctl.onmessage({ data: bondNoText('timeout') });
  await settle();
  assert.equal(state(), 'pairing', 'the page waits a moment for a bye');
  // What comes in that moment changes nothing: a second refusal, and a bond_key.
  r.ctl.onmessage({ data: bondNoText('error') });
  r.ctl.onmessage({ data: bondKeyText({ b: BOND_B, u: BOND_U, d: BOND_D }) });
  await settle();
  assert.equal(els.bondYes.hidden, true, 'no question after a refusal');
  await qr.bondPass(r, 500);
  assert.equal(state(), 'ended');
  assert.equal(words(), NOBODY);
  assertTryAgain();
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bye/closed']);
  assert.equal(record().scanned, scanned);

  // A bye that says the helper is going, not that the pairing is gone, leaves the refusal's card.
  await visit(() => scannedRecord(60_000));
  ({ scanned } = record());
  r = await qr.toBondCode();
  r.ctl.onmessage({ data: bondNoText('timeout') });
  r.ctl.onmessage({ data: byeText('stopped') });
  await until(() => state() !== 'pairing', 'the ending');
  assert.equal(words(), NOBODY);
  assertTryAgain();
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open']);
  assert.equal(record().scanned, scanned);

  // Cancel in that moment: the refusal's card, and no bond_end, since the helper ended that bond itself.
  await visit(() => scannedRecord(60_000));
  r = await qr.toBondCode();
  r.ctl.onmessage({ data: bondNoText('timeout') });
  els.bondCancel.fire('click');
  await assertOver(r);
  assert.equal(words(), NOBODY);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bye/closed']);
  assert.ok(record());
});

test('a bond waits through a short time in the background, and a page hidden past a minute ends it with the record kept', async () => {
  await visit(() => scannedRecord(60_000));
  const { scanned } = record();
  const r = await qr.toBondCode();
  hide();
  freeze(30_000);
  unhide();
  await qr.bondPass(r, 1000);
  assert.equal(state(), 'pairing');
  assert.equal(showsCode(r), true);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open']);
  hide();
  freeze(61_000);
  unhide();
  await until(() => state() !== 'pairing', 'the ending');
  assert.equal(state(), 'ended');
  assert.equal(words(), 'Paused too long.');
  assert.equal(detail(), AGAIN);
  assertTryAgain();
  await assertOver(r);
  assert.equal(record().scanned, scanned);
});

test('bond messages that come out of place, or that the page cannot read, are dropped', async () => {
  await visit(() => scannedRecord());
  const r = await qr.bondToLinked();
  // Before the page asked: no refusal, no number and no window is taken.
  for (const text of [bondNoText('window'), bondNoText('mismatch'), bondNonceText(NH), bondShowText(120)]) r.ctl.onmessage({ data: text });
  await settle();
  assert.equal(state(), 'pairing');
  assert.deepEqual(kinds(r), []);
  assert.ok(record());
  qr.sayUnbonded(r);
  await until(() => kinds(r).length > 0, 'bond_ask');
  // A window before the helper's number: no code is made.
  r.ctl.onmessage({ data: bondShowText(120) });
  // Numbers that are not 32 bytes.
  r.ctl.onmessage({ data: '{"y":"bond_nonce","n":"c2hvcnQ"}' });
  r.ctl.onmessage({ data: '{"y":"bond_nonce"}' });
  await settle();
  assert.deepEqual(kinds(r), ['bond_ask']);
  assert.equal(els.bondCode.hidden, true);
  qr.bondNonce(r);
  // Seconds the page does not take: none, and more than 10 minutes.
  for (const text of ['{"y":"bond_show","s":0}', '{"y":"bond_show","s":601}', '{"y":"bond_show","s":"120"}', 'not json']) {
    r.ctl.onmessage({ data: text });
  }
  await settle();
  assert.equal(els.bondCode.hidden, true);
  assert.equal(state(), 'pairing');
  await qr.bondShow(r);
  assert.equal(showsCode(r), true);
  els.bondCancel.fire('click');
  await assertOver(r);
});

test("fingerprints the page can't read: no bond_ask goes out, and the card says to try again", async () => {
  const none = sdpWith(PC_PRINT).split('\r\n').filter((line) => !line.startsWith('a=fingerprint')).join('\r\n');
  const two = `${sdpWith(PC_PRINT)}${printLine(made32(8))}\r\n`;
  const sha1 = sdpWith(PC_PRINT).replace('sha-256', 'sha-1');
  const bad = [
    ['the offer names none', { offerSdp: none }], ['the offer names two', { offerSdp: two }], ['the offer names another hash', { offerSdp: sha1 }],
    ['the answer names none', { answerSdp: none }], ['the answer names two', { answerSdp: two }],
  ];
  for (const [what, options] of bad) {
    await visit(() => scannedRecord());
    const r = await qr.bondToLinked(options);
    qr.sayUnbonded(r);
    await until(() => state() !== 'pairing', `${what}: the ending`);
    assert.equal(words(), AGAIN, what);
    assertTryAgain(what);
    await assertOver(r);
    assert.deepEqual(kinds(r), ['bye/closed'], `${what}: nothing of the bond was sent`);
    assert.ok(record(), what);
  }
});

// ---- The phone's question, and what is stored ----

const UNFINISHED = "Pairing wasn't finished on this phone. Pair again at the PC.";
const OTHER = "Something else answered in the PC's place. Pair again at the PC.";
const UNSAVED = "Pairing couldn't be saved on this phone. Pair again at the PC.";
/** How many records the page's store holds. */
const storedCount = () => idb.stores.get('pairing')?.size ?? 0;
/** The page opened again on the store as it is. Gives that load's driver. */
async function again() {
  pageHide();
  await qr.fresh();
  const driver = await reload();
  await settle();
  return driver;
}
/** A bond as far as bond_kept: the question answered with Yes, finish, and the record stored. */
async function toKept(options) {
  const r = await qr.toBondQuestion(options);
  els.bondYes.fire('click');
  await until(() => kinds(r).includes('bond_kept'), 'bond_kept');
  return r;
}
/** The question's card, with the code the helper made. True or false, so no code is printed. */
const asksAbout = (code) => words() === `Did the PC show ${code.slice(0, 3)} ${code.slice(3)}, and did you click Matches there?`;
/** The stored record is a bond's: the keys of the secret the helper sent, its two names, and nothing else. */
function assertBondedRecord(what) {
  const stored = record();
  assert.ok(stored, what);
  assert.deepEqual(Object.keys(stored).sort(), ['bonded', 'd', 'down', 'u', 'up'], what);
  assert.equal(stored.bonded, true, what);
  assert.deepEqual([stored.u, stored.d], [BOND_U, BOND_D], what);
  assert.ok(stored.up instanceof CryptoKey && stored.down instanceof CryptoKey, what);
  assert.deepEqual([stored.up.extractable, stored.down.extractable], [false, false], what);
}

test('the whole bond: the commitment, bond_open after bond_nonce, the code both ends make, the question, Yes, finish, bond_kept, the close, "Pairing is finished."', async () => {
  // The page's two random draws are pinned to a case of the shared vectors, so what it sends
  // and shows can be held against them.
  const v = vectors.bond.cases[0];
  await visit(() => scannedRecord(60_000));
  const real = crypto.getRandomValues;
  crypto.getRandomValues = (into) => {
    if (into.length === 8) into.set(hex(v.sid));
    else if (into.length === 32) into.set(hex(v.nP));
    else real.call(crypto, into);
    return into;
  };
  let r;
  try {
    r = await qr.toBondAsk({ pcPrint: hex(v.pc), phonePrint: hex(v.phone) });
  } finally {
    crypto.getRandomValues = real;
  }
  assert.equal(r.start.sid === v.sid, true);
  assert.equal(same(b64(r.ask.c), hex(v.c)), true, "bond_ask carries the vectors' commitment");
  qr.bondNonce(r, hex(v.nH));
  assert.equal(same(b64(r.open.n), hex(v.nP)), true, 'bond_open carries the number the commitment fixed');
  assert.equal(r.code === v.code, true, "the stand-in helper makes the vectors' code");
  await qr.bondShow(r);
  assert.equal(els.bondCode.textContent === v.shown, true, "the code card shows the vectors' code");

  // Matches at the PC: bond_key. The card becomes the phone's question.
  r.ctl.onmessage({ data: bondKeyText({ b: BOND_B, u: BOND_U, d: BOND_D }) });
  await settle();
  assert.equal(state(), 'pairing');
  assert.equal(els.title.textContent, 'Finish pairing');
  assert.equal(asksAbout(v.code), true, 'the question names the code');
  assert.equal(els.bondCode.hidden, true);
  assert.deepEqual([els.bondYes.hidden, els.bondNo.hidden, els.bondCancel.hidden], [false, false, true]);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open'], 'nothing is said before the answer');

  // Yes, finish: the record is stored, and then bond_kept goes.
  els.bondYes.fire('click');
  assert.equal(words(), 'Saving…');
  assert.deepEqual([els.bondYes.hidden, els.bondNo.hidden, els.bondCancel.hidden], [true, true, true]);
  await until(() => kinds(r).includes('bond_kept'), 'bond_kept');
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bond_kept']);
  assert.equal(bondTexts(r)[2], '{"y":"bond_kept"}');
  assertBondedRecord();
  assert.equal(state(), 'pairing', 'the session stays up for the helper to say it ticked Allow control');
  assert.equal(words(), 'Saving…');
  assert.equal(r.pc.closed, false);

  // The helper's ctl_state: the page closes the session as stage 1's close does.
  const asked = seen.fullScreen.asked;
  r.ctl.onmessage({ data: ctlStateOf(true, true) });
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bond_kept', 'bye/closed']);
  assertView();
  assert.equal(detail(), 'Pairing is finished.');
  assert.equal(seen.fullScreen.asked, asked);
  assertBondedRecord();
});

test('the bonded record holds up, down, u, d and bonded, and the next start goes out on the new channel under the new keys', async () => {
  await visit(() => scannedRecord());
  const r = await toKept();
  r.ctl.onmessage({ data: ctlStateOf(true, true) });
  await assertOver(r);
  assertBondedRecord();
  assert.equal(storedCount(), 1);
  // Nothing of the bond is anywhere else on the phone.
  const kept = JSON.stringify([...storage.items]);
  for (const part of [r.code, BOND_U, BOND_D, Buffer.from(BOND_B).toString('base64url'), r.ask.c, r.open.n]) {
    assert.equal(kept.includes(part), false, 'local storage holds nothing of the bond');
  }

  // View screen, in this same visit: full screen inside the tap, the new channels, the new keys.
  const asked = seen.fullScreen.asked;
  const view = await bonded.toReply();
  assert.equal(seen.fullScreen.asked, asked + 1);
  assert.equal(view.source.url, `https://ntfy.sh/${BOND_D}/sse`);
  assert.equal(view.startCall.url, '/api/relay');
  assert.deepEqual(view.startCall.init.headers, { 'X-Rws-Channel': BOND_U }, 'the start goes out on the new up channel');
  assert.equal(view.start.y, 'start', "the start opens under the keys made from the bond's secret");
  assert.equal(await logic.open(qrKeys.up, 'up', view.startCall.init.body), null, "the scanned code's key opens nothing any more");
  els.close.fire('click');
  await assertOver(view);
  assertView();
  assert.equal(detail(), '', '"Pairing is finished." is said once');

  // And on the next visit, from the store.
  await again();
  assertView('the next visit');
  assert.equal(detail(), '');
  const next = await bonded.toReply();
  assert.equal(next.source.url, `https://ntfy.sh/${BOND_D}/sse`);
  assert.equal(next.start.y, 'start');
  els.close.fire('click');
  await assertOver(next);
});

test('bond_key deletes the unbonded record and stores nothing until Yes, finish', async () => {
  await visit(() => scannedRecord());
  const r = await qr.toBondCode();
  assert.equal(storedCount(), 1);
  r.ctl.onmessage({ data: bondKeyText({ b: BOND_B, u: BOND_U, d: BOND_D }) });
  await until(() => storedCount() === 0, 'the unbonded record being deleted');
  assert.equal(asksAbout(r.code), true);
  // The question waits: nothing is stored meanwhile.
  await qr.bondPass(r, 30_000);
  assert.equal(asksAbout(r.code), true);
  assert.equal(storedCount(), 0);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open']);
  els.bondYes.fire('click');
  await until(() => storedCount() === 1, 'the bonded record');
  assertBondedRecord();
  r.ctl.onmessage({ data: ctlStateOf(true, true) });
  await assertOver(r);

  // A store that takes its time: the bonded record is written after the delete, never under it,
  // and bond_kept waits for the write.
  await visit(() => scannedRecord(), { slow: true });
  idb.answer(); // The load's read.
  await until(() => state() === 'ready', 'Ready');
  const slow = await qr.toBondQuestion();
  assert.equal(storedCount(), 1, 'the delete has not been answered yet');
  els.bondYes.fire('click');
  await settle();
  assert.equal(words(), 'Saving…');
  assert.deepEqual(kinds(slow), ['bond_ask', 'bond_open']);
  let opened = idb.opened;
  idb.answer(); // The delete.
  await until(() => storedCount() === 0, 'the delete');
  // The keys are made off the page's own thread, in their own time: the write is asked of the
  // store only once they are there.
  await until(() => idb.opened > opened, 'the write being asked of the store');
  assert.deepEqual(kinds(slow), ['bond_ask', 'bond_open'], 'no bond_kept before the record is stored');
  idb.answer(); // The write.
  await until(() => kinds(slow).includes('bond_kept'), 'bond_kept');
  assertBondedRecord('after a slow store');
  slow.ctl.onmessage({ data: ctlStateOf(true, true) });
  await assertOver(slow);
  assertView();
});

test('after bond_kept the session closes on ctl_state or after 5 s, and every other way out is the same close', async () => {
  // 5 s with no ctl_state.
  await visit(() => scannedRecord());
  let r = await toKept();
  await qr.bondPass(r, 4000);
  assert.equal(state(), 'pairing');
  assert.equal(words(), 'Saving…');
  await qr.bondPass(r, 2000);
  await assertOver(r);
  assertView('after 5 s');
  assert.equal(detail(), 'Pairing is finished.');
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bond_kept', 'bye/closed']);
  assertBondedRecord();

  // A ctl_state that still says not bonded closes nothing.
  await visit(() => scannedRecord());
  r = await toKept();
  r.ctl.onmessage({ data: ctlStateOf(false, false) });
  await settle();
  assert.equal(state(), 'pairing');
  // The helper's bye: the phone is paired all the same.
  r.ctl.onmessage({ data: byeText('stopped') });
  await assertOver(r);
  assertView("after the helper's bye");
  assert.equal(detail(), 'Pairing is finished.');
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bond_kept'], 'no bye is said back');
  assertBondedRecord();

  // The link drops.
  await visit(() => scannedRecord());
  r = await toKept();
  await qr.bondPass(r, 21_000, { heartbeat: false, pongs: false });
  await assertOver(r);
  assertView('after a link drop');
  assert.equal(detail(), 'Pairing is finished.');
  assertBondedRecord();
});

test("after bond_kept the helper's word that the pairing is gone still counts: bye / unpaired and bye / expired forget the bonded record", async () => {
  // Unpair at the PC in that moment, or a bond_kept that came too late for the helper: the
  // record just stored works with nothing. "Pairing is finished." would be wrong.
  for (const [reason, text] of [['unpaired', 'This phone is no longer paired'], ['expired', RAN_OUT]]) {
    await visit(() => scannedRecord());
    const r = await toKept();
    assertBondedRecord(reason);
    r.ctl.onmessage({ data: byeText(reason) });
    await assertOver(r);
    assert.equal(state(), 'ended', reason);
    assert.equal(words(), text, reason);
    assert.notEqual(detail(), 'Pairing is finished.', reason);
    assert.equal(els.dial.hidden, true, reason);
    assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bond_kept'], `${reason}: no bye is said back`);
    await until(() => storedCount() === 0, `${reason}: the bonded record being forgotten`);
    await again();
    assert.equal(state(), 'unpaired', `${reason}: the next visit`);
    assert.equal(els.mainButton.textContent, 'Scan code', reason);
  }
  // The card of bye / unpaired is stage 1's, with Scan code alone.
  await visit(() => scannedRecord());
  const r = await toKept();
  r.ctl.onmessage({ data: byeText('unpaired') });
  await assertOver(r);
  assertScanAlone();
});

test('No, the 60 s, a link drop, a page hidden past a minute and a reload after bond_key each leave no record and no Finish pairing', async () => {
  /** The card of a bond that left the phone unpaired, and the next visit: stage 1's not-paired card. */
  const assertUnpaired = async (r, text, said, what) => {
    assert.equal(state(), 'ended', what);
    assert.equal(words(), text, what);
    assertScanAlone(what);
    assert.equal(els.bond.hidden, true, what);
    await assertOver(r);
    assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', ...said], `${what}: no bond_kept, and no bond_end`);
    assert.equal(storedCount(), 0, what);
    await again();
    assert.equal(state(), 'unpaired', `${what}: the next visit`);
    assert.equal(els.mainButton.textContent, 'Scan code', what);
  };

  // No.
  await visit(() => scannedRecord());
  let r = await qr.toBondQuestion();
  els.bondNo.fire('click');
  await assertUnpaired(r, OTHER, ['bye/closed'], 'No');

  // 60 s with no answer.
  await visit(() => scannedRecord());
  r = await qr.toBondQuestion();
  await qr.bondPass(r, 59_000);
  assert.equal(asksAbout(r.code), true);
  await qr.bondPass(r, 2000);
  await assertUnpaired(r, OTHER, ['bye/closed'], '60 s');

  // The link drops.
  await visit(() => scannedRecord());
  r = await qr.toBondQuestion();
  await qr.bondPass(r, 21_000, { heartbeat: false, pongs: false });
  await assertUnpaired(r, UNFINISHED, ['bye/closed'], 'a link drop');

  // The helper ends the session.
  await visit(() => scannedRecord());
  r = await qr.toBondQuestion();
  r.ctl.onmessage({ data: byeText('stopped') });
  await assertUnpaired(r, UNFINISHED, [], "the helper's bye");

  // The page is hidden for more than a minute.
  await visit(() => scannedRecord());
  r = await qr.toBondQuestion();
  hide();
  freeze(61_000);
  unhide();
  await assertUnpaired(r, UNFINISHED, ['bye/closed'], 'hidden past a minute');

  // A refusal after bond_key is out of place: the question stays, and its own wait decides.
  await visit(() => scannedRecord());
  r = await qr.toBondQuestion();
  r.ctl.onmessage({ data: bondNoText('busy') });
  await settle();
  assert.equal(asksAbout(r.code), true);
  // The app is closed at the question: no card, and Ready is the not-paired one.
  pageHide();
  await assertOver(r);
  assert.equal(state(), 'unpaired');
  assert.equal(els.mainButton.textContent, 'Scan code');
  assert.equal(storedCount(), 0);

  // A reload at the question.
  await visit(() => scannedRecord());
  r = await qr.toBondQuestion();
  await again();
  assert.equal(state(), 'unpaired', 'after a reload');
  assert.equal(storedCount(), 0);
  await assertOver(r);
});

test('a store that fails at Yes, finish: no bond_kept, "Pairing couldn\'t be saved on this phone."', async () => {
  await visit(() => scannedRecord(), { failWrites: true });
  const r = await qr.toBondQuestion();
  els.bondYes.fire('click');
  await until(() => state() !== 'pairing', 'the ending');
  assert.equal(state(), 'ended');
  assert.equal(words(), UNSAVED);
  assertScanAlone();
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bye/closed'], 'no bond_kept');
  assert.equal(storedCount(), 0);
  await again();
  assert.equal(state(), 'unpaired');
});

test('a second Yes, a late bond_key and a bond_key before the code store nothing', async () => {
  const other = bondKeyText({ b: made32(11), u: 'rws-otherUp'.padEnd(26, '0'), d: 'rws-otherDown'.padEnd(26, '0') });
  // Before the page asked, before the helper's number, and before the code.
  let driver = await visit(() => scannedRecord(60_000));
  const { scanned } = record();
  let r = await qr.bondToLinked();
  r.ctl.onmessage({ data: other });
  qr.sayUnbonded(r);
  await until(() => kinds(r).length > 0, 'bond_ask');
  r.ctl.onmessage({ data: other });
  qr.bondNonce(r);
  r.ctl.onmessage({ data: other });
  await settle();
  assert.equal(state(), 'pairing');
  assert.equal(els.bondYes.hidden, true, 'no question without the code');
  assert.equal(record().scanned, scanned, 'the record is as it was');
  // An answer nobody was asked for does nothing.
  driver.onBondAnswer(true);
  await settle();
  assert.equal(record().scanned, scanned);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open']);

  // A second bond_key at the question: the first one's secret and names are the bond's.
  await qr.bondShow(r);
  r.ctl.onmessage({ data: bondKeyText({ b: BOND_B, u: BOND_U, d: BOND_D }) });
  await settle();
  r.ctl.onmessage({ data: other });
  await settle();
  assert.equal(asksAbout(r.code), true);
  assert.equal(storedCount(), 0);
  // Yes, and Yes again, and No after it: one record, one bond_kept.
  driver.onBondAnswer(true);
  driver.onBondAnswer(true);
  driver.onBondAnswer(false);
  await until(() => kinds(r).includes('bond_kept'), 'bond_kept');
  const opened = idb.opened;
  driver.onBondAnswer(true);
  r.ctl.onmessage({ data: other });
  await settle();
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bond_kept']);
  assert.equal(idb.opened, opened, 'the store is not touched again');
  assertBondedRecord('the first bond_key');
  r.ctl.onmessage({ data: ctlStateOf(true, true) });
  await assertOver(r);
  // After the session: an answer, and a bond_key on the closed link, do nothing.
  driver.onBondAnswer(true);
  r.ctl.onmessage({ data: other });
  await settle();
  assert.equal(idb.opened, opened);
  assertBondedRecord();
  assertView();

  // After No, a Yes stores nothing.
  driver = await visit(() => scannedRecord());
  r = await qr.toBondQuestion();
  driver.onBondAnswer(false);
  driver.onBondAnswer(true);
  await assertOver(r);
  assert.equal(words(), OTHER);
  assert.equal(storedCount(), 0);
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bye/closed']);

  // A bond_key on a viewing session's link is no bond: the bonded record stays as it is.
  await visit(() => bondedRecord());
  const view = await bonded.toLive();
  view.ctl.onmessage({ data: other });
  await settle();
  assert.equal(state(), 'live');
  assert.deepEqual([record().u, record().d], [BOND_U, BOND_D]);
  els.close.fire('click');
  await assertOver(view);
});

test('a session that ends while the bonded record is being written: the write is not undone, and the phone is paired', async () => {
  await visit(() => scannedRecord(), { slow: true });
  idb.answer(); // The load's read.
  await until(() => state() === 'ready', 'Ready');
  const r = await qr.toBondQuestion();
  els.bondYes.fire('click');
  await settle();
  const opened = idb.opened;
  idb.answer(); // The delete.
  await until(() => storedCount() === 0, 'the delete');
  await until(() => idb.opened > opened, 'the write being asked of the store');
  // The helper goes while the write waits for the store.
  r.ctl.onmessage({ data: byeText('stopped') });
  await settle();
  assert.equal(words(), UNFINISHED);
  const home = seen.replaced.length;
  storage.items.set('rigwake.pairing', '{"code":"made-up"}'); // This phone has a wake box too.
  idb.answer(); // The write.
  await until(() => storedCount() === 1, 'the write');
  await until(() => state() === 'ready', 'Ready');
  assertView();
  await until(() => seen.replaced.length > home, 'the way home, once the bye has had its time');
  assert.deepEqual(seen.replaced.slice(home), ['./'], 'and goes home, as every paired phone with nothing to tell');
  storage.items.delete('rigwake.pairing');
  assertBondedRecord();
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open'], 'no bond_kept goes on a session that is over');
  await assertOver(r);
});

test('the helper says the pairing is gone while the bonded record is being written: the write is undone, and the phone is not paired', async () => {
  for (const reason of ['unpaired', 'expired']) {
    await visit(() => scannedRecord(), { slow: true });
    idb.answer(); // The load's read.
    await until(() => state() === 'ready', 'Ready');
    const r = await qr.toBondQuestion();
    els.bondYes.fire('click');
    await settle();
    const opened = idb.opened;
    idb.answer(); // The delete.
    await until(() => storedCount() === 0, 'the delete');
    await until(() => idb.opened > opened, 'the write being asked of the store');
    // The helper's bye comes while the write waits for the store.
    r.ctl.onmessage({ data: byeText(reason) });
    await settle();
    assert.equal(words(), UNFINISHED, reason);
    // The store answers all it is asked, the write among it.
    for (let i = 0; i < 6; i++) {
      idb.answer();
      await settle();
    }
    assert.equal(storedCount(), 0, `${reason}: the bonded record is not left in the store`);
    assert.equal(state(), 'ended', `${reason}: the page did not take the record up`);
    assert.equal(words(), UNFINISHED, reason);
    assertScanAlone(reason);
    assert.deepEqual(kinds(r), ['bond_ask', 'bond_open'], `${reason}: no bond_kept`);
    await assertOver(r);
    // The card's tap can only scan: there is no record behind it.
    const [sources, fetches] = [seen.sources.length, seen.fetches.length];
    els.mainButton.fire('click');
    await settle();
    assert.deepEqual([seen.sources.length, seen.fetches.length], [sources, fetches], `${reason}: no start goes out`);
  }
});

test('a session that ends while the unbonded record is still being deleted: no bonded record is written', async () => {
  await visit(() => scannedRecord(), { slow: true });
  idb.answer(); // The load's read.
  await until(() => state() === 'ready', 'Ready');
  const r = await qr.toBondQuestion();
  // The record's two keys are made off the page's own thread. The test counts them, so the bye
  // comes after both are there and the page waits for nothing but the delete.
  const real = crypto.subtle.deriveKey;
  let keys = 0;
  crypto.subtle.deriveKey = function deriveKey(...args) {
    return real.apply(this, args).then((key) => {
      keys += 1;
      return key;
    });
  };
  try {
    els.bondYes.fire('click');
    await until(() => keys === 2, "the bonded record's keys");
  } finally {
    delete crypto.subtle.deriveKey;
  }
  assert.equal(crypto.subtle.deriveKey, real);
  assert.equal(words(), 'Saving…');
  // The helper goes before the store has answered the delete.
  r.ctl.onmessage({ data: byeText('stopped') });
  await settle();
  assert.equal(words(), UNFINISHED);
  const opened = idb.opened;
  for (let i = 0; i < 6; i++) {
    idb.answer();
    await settle();
  }
  assert.equal(storedCount(), 0, 'the delete went through, and nothing was written after it');
  assert.equal(idb.opened, opened, 'the store was asked nothing more');
  assert.equal(state(), 'ended');
  assertScanAlone();
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open']);
  await assertOver(r);
});

test('a bonded record whose helper says bye / expired: forgotten, "Pairing ran out", and the card\'s one button opens the scanner', async () => {
  // The owner pressed Pair screen at the PC, and the pairing that replaced this one ran out or
  // was used up: the helper answers the old record's start with bye / expired.
  await visit(() => bondedRecord());
  const r = await bonded.toLive();
  r.ctl.onmessage({ data: byeText('expired') });
  await assertOver(r);
  assert.equal(state(), 'ended');
  assert.equal(words(), RAN_OUT);
  await until(() => storedCount() === 0, 'the record being forgotten');
  // As built: the button keeps stage 1's label for a bonded record's card, and Scan code is
  // not offered beside it. With no record behind it, its tap can only scan. (The design gives
  // this card Scan code. The label is held by stage 1's own tests: see the as-built text.)
  assert.equal(els.mainButton.hidden, false);
  assert.equal(els.mainButton.textContent, 'View again');
  assert.equal(els.scanButton.hidden, true);
  assert.equal(els.dial.hidden, true);
  const [sources, fetches] = [seen.sources.length, seen.fetches.length];
  els.mainButton.fire('click');
  await until(() => !els.scanner.hidden, 'the scanner');
  assert.deepEqual([seen.sources.length, seen.fetches.length], [sources, fetches], 'no start goes out');
  await settle();
  els.scanCancel.fire('click');
  assert.equal(els.scanner.hidden, true);
  await again();
  assert.equal(state(), 'unpaired', 'the next visit');
  assert.equal(els.mainButton.textContent, 'Scan code');
});

test('a stage 1 record at a helper that waits for a bond: the pairing ran out, and the record is forgotten', async () => {
  await visit(() => oldRecord());
  assertView();
  const r = await qr.toLinked();
  r.ctl.onmessage({ data: HELLO_BOND });
  r.ctl.onmessage({ data: ctlStateOf(false, false) });
  r.ctl.onmessage({ data: stateText('unbonded') });
  await until(() => state() === 'ended', 'the ending');
  assert.equal(words(), RAN_OUT);
  assertScanAlone();
  await assertOver(r);
  assert.deepEqual(kinds(r), ['bye/closed'], 'a stage 1 record asks for no bond');
  await until(() => storedCount() === 0, 'the record being forgotten');
});

test("a stage 1 record's first start with no answer offers Scan code at once; a bonded record's does not", async () => {
  const NO_ANSWER = "No answer from the PC. It may be asleep, or the screen helper isn't running.";
  const MORE_OLD = "If the PC's helper was updated, pair again: RigWake Setup → Screen → Pair screen…";
  await visit(() => oldRecord());
  assertView();
  const r = await qr.toReply();
  await advance(8000);
  assert.equal(state(), 'error');
  assert.equal(words(), NO_ANSWER);
  assert.equal(detail(), MORE_OLD, 'the line about an updated helper');
  assert.equal(els.mainButton.hidden, false);
  assert.equal(els.mainButton.textContent, 'Try again');
  assert.equal(els.scanButton.hidden, false, 'Scan code beside Try again, after one start');
  await assertOver(r);
  assert.ok(record(), 'the record stays: Scan code is offered, not forced');

  // A bonded record still gets it only after two in a row. Stage 3: its page knows nothing of the
  // helper yet, so it tries form 2, falls back to form 1 after 4 s, and waits 8 s again.
  await visit(() => bondedRecord());
  assertView();
  const once = await bonded.toReply();
  assert.equal(once.start.v, 2);
  await advance(4000 + 7900);
  assert.equal(state(), 'asking', 'the wait started again at the fall back');
  await advance(100);
  assert.equal(words(), NO_ANSWER);
  assert.equal(els.scanButton.hidden, true, 'no Scan code after one');
  await assertOver(once);
});

test('a stage 1 record whose link says it can do control: the tool is greyed, a tap asks for nothing, and no inp is taken', async () => {
  // No honest helper says so on a stage 1 record's link. What does holds a copy of the scanned
  // key and answers in the PC's place: it may show its own picture, as in stage 1, and no more.
  const driver = await visit(() => oldRecord());
  assertView();
  const r = await qr.toLinked();
  r.ctl.onmessage({ data: HELLO_CTL });
  r.ctl.onmessage({ data: ctlStateOf(true, true) });
  r.ctl.onmessage({ data: stateText('live') });
  qr.showFrame(r);
  await settle();
  assert.equal(state(), 'live');
  assert.equal(els.control.ariaDisabled, 'true', 'greyed');
  const said = () => r.ctl.sent.map((text) => JSON.parse(text).y).filter((y) => y !== 'ping');
  // The tap: the note says why, and nothing is asked.
  driver.onControl();
  await settle();
  assert.deepEqual(said(), [], 'no ctl_ask');
  assert.equal(driver.modelNow().control, 'off');
  assert.equal(els.ctlNote.textContent, 'Control was never set up for this pairing. Pair again: RigWake Setup → Screen → Pair screen…');
  // The far end grants all the same and opens inp: the channel is not wired, and control stays off.
  const inp = channel('inp');
  r.pc.ondatachannel({ channel: inp });
  r.ctl.onmessage({ data: grantText(1, 7, 500) });
  r.ctl.onmessage({ data: controlText({ on: true, g: 7, e: 1, r: 'granted', keep: true }) });
  await settle();
  assert.equal(driver.modelNow().control, 'off');
  assert.deepEqual([inp.onmessage ?? null, inp.onopen ?? null, inp.onclose ?? null], [null, null, null], 'inp is not taken');
  assert.equal(els.dock.hidden, true);
  // Input handed over all the same goes nowhere.
  driver.onInput([{ type: 'key', key: 'KeyA', action: 'tap' }]);
  await qr.pass(r, 300);
  assert.equal(inp.sent.length, 0);
  assert.deepEqual(said(), []);
  els.close.fire('click');
  await assertOver(r);
  assert.ok(record(), 'the record stays: it still views against a stage 1 helper');
});
