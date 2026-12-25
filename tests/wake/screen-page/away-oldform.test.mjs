// The screen page's driver, wake/app/screen.js, opened with ?dev&oldform (stage 3, build step 1):
// the page as it was before form 2, for the check of an old page against a new helper. Every
// start is form 1 with no fall back, hello's away is not read, and the path's word shows no label.
// The driver runs in Node on the stand-in browser of harness.mjs and the test plays the helper
// (play.mjs). Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/away-oldform.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { advance, browser, clock, load, realWait, seen, settle, state, until } from './harness.mjs';
import { HELLO_CTL, assertOver, event, player, stateText } from './play.mjs';

browser({ hostname: '127.0.0.1', search: '?dev&oldform' });
const page = await load();
const { els, logic } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const dev = () => globalThis.window.screenDev;
const HELLO_AWAY = HELLO_CTL.replace('}', ',"away":1}');
const nowS = () => Math.floor(clock.wall / 1000);

test("oldform: today's start, today's offer, no label, and hello's away is not read", async () => {
  for (let i = 0; i < 2; i += 1) {
    await p.fresh();
    const from = seen.fetches.length;
    const r = await p.toReply();
    assert.deepEqual(Object.keys(r.start), ['y', 'sid', 't'], `start ${i} is form 1`);
    // A form 2 offer is no answer to a form 1 start.
    r.source.says(event(await p.sealDown({ y: 'offer', sid: r.start.sid, t: nowS(), sdp: 'v=0\r\n', away: false })));
    await realWait(40);
    assert.equal(state(), 'asking');
    await advance(4000);
    assert.equal(seen.fetches.length, from + 1, 'no fall back');
    const fetches = seen.fetches.length;
    r.source.says(event(await p.offerFor(r.start)));
    await until(() => seen.fetches.length > fetches, 'the answer');
    r.pc = seen.pcs.at(-1);
    await settle();
    p.linkUp(r);
    r.ctl.onmessage({ data: HELLO_AWAY });
    r.ctl.onmessage({ data: JSON.stringify({ y: 'path', k: 'home' }) });
    r.ctl.onmessage({ data: stateText('live') });
    p.showFrame(r);
    await settle();
    assert.equal(state(), 'live');
    await p.pass(r, 2100);
    assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · 24 Mb/s', 'no label');
    assert.deepEqual([dev().report().forms, dev().report().path], [[1], null]);
    els.close.fire('click');
    await assertOver(r);
  }
});
