// The screen page's driver, wake/app/screen.js, on a phone that isn't paired, on a host that
// isn't the development one: Not paired, the scanner and its camera, a wrong code, and the
// right one stored without its raw key. The driver runs in Node on the stand-in browser of
// harness.mjs (a faked DOM, location, timers, navigator with a camera, BarcodeDetector,
// IndexedDB and localStorage); nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/pair-fresh.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  TEST_D, TEST_U, advance, browser, codesToFind, fakeIndexedDB, fakeLocalStorage, focusedEl, hide, load, makeCode, plan,
  seen, settle, state, timers, unhide, until,
} from './harness.mjs';

const idb = fakeIndexedDB();
// ?dev on any other host is not development mode.
browser({ hostname: 'phone.test', search: '?dev', indexedDB: idb, localStorage: fakeLocalStorage() });
const { els, logic } = await load();
const record = () => idb.stores.get('pairing')?.get('pairing');

test('a phone with nothing stored opens Not paired', () => {
  assert.equal(state(), 'unpaired');
  assert.equal(els.card.hidden, false);
  assert.equal(els.mainButton.textContent, 'Scan code');
  assert.equal(idb.opened, 1);
  assert.equal(globalThis.window.screenDev, undefined);
  assert.equal(els.panel.hidden, true);
});

test('a browser that cannot scan says so', async () => {
  const Detector = globalThis.BarcodeDetector;
  delete globalThis.BarcodeDetector;
  els.mainButton.fire('click');
  await settle();
  assert.equal(els.pairMsg.textContent, "This browser can't scan codes. Open RigWake in Chrome.");
  assert.equal(seen.cameraAsked ?? 0, 0);
  globalThis.BarcodeDetector = Detector;
});

test('a refused camera says so, and the next try clears the line', async () => {
  plan.cameraRefused = true;
  els.mainButton.fire('click');
  await settle();
  assert.equal(els.pairMsg.textContent, 'RigWake needs the camera to scan the code. Allow it in Chrome, then try again.');
  assert.equal(els.scanner.hidden, true);
  plan.cameraRefused = false;
});

test('cancel stops the camera and the looking', async () => {
  els.mainButton.fire('click');
  await until(() => !els.scanner.hidden, 'the scanner');
  assert.equal(els.pairMsg.textContent, '');
  assert.equal(els.card.hidden, true);
  await settle();
  assert.equal(els.scanMsg.textContent, 'Point at the code in RigWake Setup.');
  // A second tap while the camera runs does nothing.
  const cameras = seen.cameras.length;
  els.mainButton.fire('click');
  await settle();
  assert.equal(seen.cameras.length, cameras);
  await advance(150);
  els.scanCancel.fire('click');
  assert.equal(seen.cameras.at(-1).stopped, true);
  assert.equal(els.scanner.hidden, true);
  assert.equal(els.card.hidden, false);
  assert.equal(els.scanVideo.srcObject, null);
  await advance(1000);
  assert.equal(timers.size, 0, 'no look is left waiting');
  assert.equal(state(), 'unpaired');
});

test('a page that is hidden lets the camera go, also one still being asked for', async () => {
  els.mainButton.fire('click');
  await until(() => !els.scanner.hidden, 'the scanner');
  hide();
  assert.equal(seen.cameras.at(-1).stopped, true);
  assert.equal(els.scanner.hidden, true);
  unhide();
  await advance(500);
  assert.equal(timers.size, 0);

  plan.cameraHolds = true;
  els.mainButton.fire('click');
  await until(() => typeof plan.cameraHolds === 'function', 'the camera being asked for');
  const granted = plan.cameraHolds;
  plan.cameraHolds = false;
  hide();
  unhide();
  granted();
  await settle();
  assert.equal(seen.cameras.at(-1).stopped, true, 'a camera that arrives after the page was hidden is let go at once');
  assert.equal(els.scanner.hidden, true);
});

test('a scan given up before the browser has said it can scan asks for no camera', async () => {
  const asked = seen.cameraAsked ?? 0;
  plan.formatsHold = true;
  els.mainButton.fire('click');
  await until(() => typeof plan.formatsHold === 'function', 'the formats being asked for');
  const known = plan.formatsHold;
  plan.formatsHold = false;
  hide();
  unhide();
  known();
  await settle();
  assert.equal(seen.cameraAsked ?? 0, asked, 'the camera is not asked for');
  assert.equal(els.scanner.hidden, true);
  assert.equal(els.pairMsg.textContent, '');
  // The next tap scans as usual.
  els.mainButton.fire('click');
  await until(() => !els.scanner.hidden, 'the scanner');
  els.scanCancel.fire('click');
  await advance(500);
  assert.equal(timers.size, 0);
});

test('a wrong code is named, the right one pairs and is stored without its raw key', async () => {
  codesToFind.push([], ['https://example.test/not-a-code'], ['rigwake:abc'], [makeCode(logic)]);
  els.mainButton.fire('click');
  await until(() => !els.scanner.hidden, 'the scanner');
  await settle();
  await advance(150);
  assert.equal(els.scanMsg.textContent, "That's not a RigWake screen code.");
  await advance(150);
  assert.equal(els.scanMsg.textContent, "That's not a RigWake screen code.");
  assert.equal(state(), 'unpaired');
  await advance(150);
  await until(() => state() === 'ready', 'Ready');
  assert.equal(els.scanner.hidden, true);
  assert.equal(els.card.hidden, false);
  assert.equal(seen.cameras.at(-1).stopped, true);
  // A scanned code is not bonded yet (stage 2): Ready offers Finish pairing, on the button that
  // was Scan code and had the focus when the scanner left. The focus stays on it.
  assert.equal(els.mainButton.hidden, false);
  assert.equal(els.mainButton.textContent, 'Finish pairing');
  assert.equal(els.dial.hidden, true);
  assert.equal(focusedEl(), els.mainButton, 'the Finish pairing button has the focus');
  await until(() => record() !== undefined, 'the stored pairing');
  const stored = record();
  assert.deepEqual(Object.keys(stored).sort(), ['d', 'down', 'scanned', 'u', 'up']);
  assert.equal(stored.u, TEST_U);
  assert.equal(stored.d, TEST_D);
  assert.ok(stored.up instanceof CryptoKey && stored.down instanceof CryptoKey);
  assert.equal(stored.up.extractable, false);
  assert.equal(stored.down.extractable, false);
  await settle();
  assert.equal(seen.persistAsked, 1);
  await advance(1000);
  assert.equal(timers.size, 0);
  // Nothing of the code is on the page.
  const page = [els.words, els.detail, els.pairMsg, els.scanMsg, els.title, els.announce].map((el) => el.textContent).join(' ');
  assert.ok(!page.includes('rws-') && !page.includes('rigwake-screen:'));
});
