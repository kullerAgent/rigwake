// The screen page's driver, wake/app/screen.js: development mode's badanswer switch, which
// changes the answer's fingerprint before the answer is sealed, so that the link must fail. The
// driver runs in Node on the stand-in browser of harness.mjs (a faked DOM, clocks and timers
// moved by hand, fetch, EventSource, RTCPeerConnection and navigator), and the test plays the
// helper (play.mjs). Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/dev-badanswer.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ANSWER_SDP, advance, browser, load, state } from './harness.mjs';
import { OFFER_SDP, assertOver, player } from './play.mjs';

browser({ hostname: '127.0.0.1', search: '?dev&badanswer' });
const page = await load();
const { els, logic } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);

test('badanswer changes one character of the fingerprint of the answer, before it is sealed', async () => {
  await p.fresh();
  const r = await p.toLinking();
  assert.equal(r.answer.sdp, ANSWER_SDP.replace('sha-256 AB', 'sha-256 0B'));
  // The offer is applied as it came, and Chrome's own description is not touched.
  assert.equal(r.pc.remote.sdp, OFFER_SDP);
  assert.equal(r.pc.localDescription.sdp, ANSWER_SDP);
  await advance(10_000);
  assert.equal(state(), 'error');
  assert.equal(els.words.textContent, "Couldn't link to the PC. Is the phone on the home Wi-Fi?");
  await assertOver(r);
});
