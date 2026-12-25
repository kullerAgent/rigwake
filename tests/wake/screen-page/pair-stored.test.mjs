// The screen page's driver, wake/app/screen.js: what the page makes of its key store when it
// opens. A stored pairing, a record that is no pairing, a store that can't be opened, one that
// never answers, and one that can't be written. The driver runs in Node on the stand-in browser
// of harness.mjs (a faked DOM, location, timers, navigator, BarcodeDetector, IndexedDB and
// localStorage); nothing listens on a port and nothing touches the network.
// Each reload() is a second run of the driver alone on the same stand-in page.
// Run alone: node --test tests/wake/screen-page/pair-stored.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  APP, TEST_D, TEST_U, advance, browser, codesToFind, fakeIndexedDB, fakeLocalStorage, load, makeCode, reload, seen,
  settle, state, timers, until,
} from './harness.mjs';

const logic = await import(new URL('screen-logic.js', APP).href);
const keys = await logic.deriveKeys(logic.parseScreenCode(makeCode(logic)).k);
const good = () => {
  const idb = fakeIndexedDB();
  idb.stores.set('pairing', new Map([['pairing', { up: keys.up, down: keys.down, u: TEST_U, d: TEST_D }]]));
  return idb;
};
const holding = (record) => {
  const idb = fakeIndexedDB();
  idb.stores.set('pairing', new Map([['pairing', record]]));
  return idb;
};

browser({ hostname: 'phone.test', search: '', indexedDB: good(), localStorage: fakeLocalStorage() });
const { els } = await load();

test('a stored pairing opens Ready', () => {
  assert.equal(state(), 'ready');
  assert.equal(els.dial.hidden, false);
});

test('a record that is not a pairing counts as not paired', async () => {
  for (const record of [
    { u: TEST_U, d: TEST_D },
    { up: keys.up, down: keys.down, u: TEST_U, d: 'rws-/../x' },
    { up: keys.up, down: keys.down, u: TEST_U, d: TEST_U },
    { up: 'a key', down: keys.down, u: TEST_U, d: TEST_D },
    'text',
  ]) {
    globalThis.indexedDB = holding(record);
    await reload();
    assert.equal(state(), 'unpaired', JSON.stringify(Object.keys(record)));
    globalThis.indexedDB = good();
    await reload();
    assert.equal(state(), 'ready');
  }
});

test('a store that cannot be opened counts as not paired', async () => {
  globalThis.indexedDB = fakeIndexedDB({ broken: true });
  await reload();
  assert.equal(state(), 'unpaired');
  delete globalThis.indexedDB;
  globalThis.indexedDB = good();
  await reload();
  assert.equal(state(), 'ready');
  globalThis.indexedDB = undefined;
  await reload();
  assert.equal(state(), 'unpaired');
});

test('a store that never answers counts as not paired after 3 s', async () => {
  globalThis.indexedDB = good();
  await reload();
  assert.equal(state(), 'ready');
  globalThis.indexedDB = fakeIndexedDB({ hangs: true });
  await reload();
  assert.equal(state(), 'ready', 'the new run has drawn nothing yet');
  await advance(2999);
  assert.equal(state(), 'ready');
  await advance(1);
  assert.equal(state(), 'unpaired');
  assert.equal(timers.size, 0);
});

/** A store that answers only when the test lets it, holding `record` if one is given. */
const slowWith = (record) => {
  const idb = fakeIndexedDB({ slow: true });
  if (record !== undefined) idb.stores.set('pairing', new Map([['pairing', record]]));
  return idb;
};
const pairingRecord = () => ({ up: keys.up, down: keys.down, u: TEST_U, d: TEST_D });

test('a store that answers late with a pairing is taken up, while the page is still not paired', async () => {
  const idb = slowWith(pairingRecord());
  globalThis.indexedDB = idb;
  await reload();
  await advance(3000);
  assert.equal(state(), 'unpaired');
  idb.answer();
  await until(() => state() === 'ready', 'Ready');
  assert.equal(els.dial.hidden, false);
  assert.equal(timers.size, 0);
});

test('a late answer with no pairing changes nothing', async () => {
  for (const record of [undefined, { u: TEST_U, d: TEST_D }]) {
    const idb = slowWith(record);
    globalThis.indexedDB = idb;
    await reload();
    await advance(3000);
    assert.equal(state(), 'unpaired');
    idb.answer();
    await settle();
    await advance(100);
    assert.equal(state(), 'unpaired');
    assert.equal(els.mainButton.textContent, 'Scan code');
  }
});

test('a late answer while a scan is under way changes nothing', async () => {
  const idb = slowWith(pairingRecord());
  globalThis.indexedDB = idb;
  await reload();
  await advance(3000);
  assert.equal(state(), 'unpaired');
  els.mainButton.fire('click');
  await until(() => !els.scanner.hidden, 'the scanner');
  idb.answer();
  await settle();
  assert.equal(state(), 'unpaired');
  assert.equal(els.scanner.hidden, false, 'the scanner stays up');
  els.scanCancel.fire('click');
  await advance(500);
  assert.equal(state(), 'unpaired', 'and it is not taken up afterwards either');
  assert.equal(timers.size, 0);
});

test('a pairing that cannot be stored still works for this visit', async () => {
  globalThis.indexedDB = fakeIndexedDB({ failWrites: true });
  await reload();
  assert.equal(state(), 'unpaired');
  codesToFind.push([makeCode(logic)]);
  els.mainButton.fire('click');
  await until(() => state() === 'ready', 'Ready');
  assert.equal(els.mainButton.textContent, 'Finish pairing');
  assert.equal(seen.cameras.at(-1).stopped, true);
  assert.equal(seen.persistAsked ?? 0, 0);
});
