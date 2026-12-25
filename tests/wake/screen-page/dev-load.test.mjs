// The screen page's driver, wake/app/screen.js, opened in development mode: the fixed pairing,
// its keys in memory, and no storage. The driver runs in Node on the stand-in browser of
// harness.mjs (a faked DOM, location, timers, fetch, EventSource, RTCPeerConnection, navigator,
// IndexedDB and localStorage); nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/dev-load.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { browser, load, seen, state } from './harness.mjs';

// IndexedDB and localStorage throw, and count, when anything touches them.
browser({ hostname: '127.0.0.1', search: '?dev' });
const { els } = await load();

test('development mode opens Ready with the fixed pairing, and touches no storage', () => {
  assert.equal(state(), 'ready');
  assert.equal(els.dial.hidden, false);
  assert.equal(seen.storageTouched, 0);
});
