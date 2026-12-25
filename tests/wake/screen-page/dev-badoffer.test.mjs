// The screen page's driver, wake/app/screen.js: development mode's badoffer switch, which
// changes the offer's fingerprints after the offer is opened, so that the link must fail. The
// driver runs in Node on the stand-in browser of harness.mjs (a faked DOM, clocks and timers
// moved by hand, fetch, EventSource, RTCPeerConnection and navigator), and the test plays the
// helper (play.mjs). Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/dev-badoffer.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { advance, browser, load, seen, settle, state, until } from './harness.mjs';
import { assertOver, event, player } from './play.mjs';

browser({ hostname: '127.0.0.1', search: '?dev&badoffer' });
const page = await load();
const { els, logic } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);

test('badoffer changes one character of every fingerprint of the offer, after it is opened', async () => {
  await p.fresh();
  const r = await p.toReply();
  const sdp = 'v=0\r\na=fingerprint:sha-256 01:23:45:67\r\nm=video 9 X 96\r\na=fingerprint:sha-256 AB:CD:EF:01\r\nm=application 9 X y\r\n';
  const pcs = seen.pcs.length;
  const fetches = seen.fetches.length;
  r.source.says(event(await p.offerFor(r.start, sdp)));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs[pcs];
  await settle();
  assert.equal(
    r.pc.remote.sdp,
    'v=0\r\na=fingerprint:sha-256 11:23:45:67\r\nm=video 9 X 96\r\na=fingerprint:sha-256 0B:CD:EF:01\r\nm=application 9 X y\r\n',
  );
  // The answer is left as Chrome made it.
  const answer = await p.readUp(seen.fetches[fetches]);
  assert.equal(answer.sdp.includes('a=fingerprint:sha-256 AB:CD:EF:01'), true);
  // The helper refuses the handshake, so nothing ever arrives: the link wait ends it.
  await advance(9900);
  assert.equal(state(), 'linking');
  await advance(100);
  assert.equal(state(), 'error');
  assert.equal(els.words.textContent, "Couldn't link to the PC. Is the phone on the home Wi-Fi?");
  assert.equal(globalThis.window.screenDev.report().times.linked, null);
  await assertOver(r);
});
