// The screen page in an away session with the PC's tick "Lock the PC after away control" off (the
// design of 2026-12-22, its plan's part P1): the line that says so, when it shows and when it goes.
// The driver runs in Node on the stand-in browser of harness.mjs and the test plays the helper
// (play.mjs). Nothing listens on a port and nothing touches the network. The code is made up.
// Run alone: node --test tests/wake/screen-page/end-lock.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { APP, advance, browser, clock, hide, load, seen, settle, state, unhide, until } from './harness.mjs';
import { HELLO_CTL, assertOver, ctlStateText, event, player, stateText } from './play.mjs';

browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const html = readFileSync(new URL('screen.html', APP), 'utf8');
const css = readFileSync(new URL('screen.css', APP), 'utf8');

const WORDS = "This PC won't lock when you leave. Tap Lock PC to lock it.";
const HELLO_ZERO = '{"y":"hello","v":1,"w":0,"h":0,"fps":60,"src":"pattern","hdr":false,"ver":"0.6.0","ctl":1,"away":1,"lock":1}';
const HELLO_LOCK = HELLO_CTL.replace('}', ',"away":1,"lock":1}');
const OFF = '{"y":"end_lock","on":false}';
const ON = '{"y":"end_lock","on":true}';
const says = async (r, ...texts) => {
  for (const data of texts) r.ctl.onmessage({ data });
  await settle();
};
/** The line as the page shows it: its words, or '' while it is not there. */
const line = () => (els.endLockNote.hidden ? '' : els.endLockNote.textContent);
/** Whether the padlock is at Control. */
const padlock = () => els.stage.classList.contains('stays-open');

/** An away link as far as the keypad. */
async function toKeypad() {
  await p.fresh();
  const r = await p.toReply();
  const fetches = seen.fetches.length;
  const offer = { y: 'offer', sid: r.start.sid, t: Math.floor(clock.wall / 1000), sdp: 'v=0\r\n', away: true };
  r.source.says(event(await p.sealDown(offer)));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs.at(-1);
  await settle();
  p.linkUp(r);
  await says(r, HELLO_ZERO, '{"y":"path","k":"direct"}', '{"y":"state","s":"code"}');
  assert.equal(state(), 'code');
  return r;
}

/** The right code, and what the helper says after it, with `more` right after ctl_state; then a picture. */
async function toPicture(r, ...more) {
  for (const digit of '123456') els.keypadKeys.fire('click', { target: els.keypadKeys.children.find((b) => b.dataset.digit === digit) });
  await says(r, '{"y":"code","ok":true,"wrong":0,"at":0,"s":0,"ctl":false}', HELLO_LOCK, ctlStateText(true), ...more, stateText('live'));
  p.showFrame(r);
  await settle();
  assert.equal(state(), 'live');
}

async function closed(r) {
  els.close.fire('click');
  await assertOver(r);
  assert.deepEqual([line(), padlock()], ['', false], 'gone with the session');
}

test('the line is on the stage, read and not pressed, and does not fade with the tools', () => {
  const tag = html.match(/<p\b[^>]*\bid="endLockNote"[^>]*>/)?.[0] ?? '';
  // The notes' own look (notes.test.mjs), and none of stage 1's tools, which fade.
  assert.match(tag, /class="ctl-note"/);
  assert.match(tag, /role="status"/);
  const at = html.indexOf('id="endLockNote"');
  assert.ok(at > html.indexOf('id="deskLabel"') && at < html.indexOf('id="scanner"'));
  assert.match(css, /\.ctl-note \{[^}]*pointer-events: none;/);
});

test('with the tick off an away session says so after the right code for 6 s, and again when it is unticked again', async () => {
  const r = await toKeypad();
  await says(r, OFF);
  assert.equal(line(), '', 'before the code it is dropped');
  await toPicture(r);
  assert.equal(line(), '', 'and not kept for later');
  await says(r, '{"y":"end_lock","on":false,"by":"ask"}', '{"y":"end_lock","on":0}');
  assert.equal(line(), '', 'another shape is dropped');
  await says(r, OFF);
  assert.equal(line(), WORDS);
  assert.equal(padlock(), true);
  await p.pass(r, 5_000);
  assert.equal(line(), WORDS, 'still there after 5 s');
  await says(r, OFF);
  await p.pass(r, 1_200);
  assert.equal(line(), '', 'gone after 6 s by the clock alone, also when the helper said it again');
  await p.pass(r, 10_000);
  assert.deepEqual([line(), padlock()], ['', true], 'the padlock stays');
  await says(r, ON, OFF);
  assert.equal(line(), WORDS, 'off again: it runs again');
  await says(r, ON);
  assert.deepEqual([line(), padlock()], ['', false]);
  await closed(r);
});

test('said right after the code it shows with the first picture, and the next session starts without it', async () => {
  const first = await toKeypad();
  await toPicture(first, OFF);
  assert.equal(line(), WORDS);
  await closed(first);
  const next = await toKeypad();
  await toPicture(next);
  assert.deepEqual([line(), padlock()], ['', false]);
  await closed(next);
});

test('with no picture and control off there is no Control button, so the line stays, and goes when the picture is back', async () => {
  const r = await toKeypad();
  await toPicture(r, OFF);
  await p.pass(r, 6_100);
  assert.deepEqual([line(), els.control.hidden], ['', false], 'over, and the padlock is in the plain button');
  await says(r, stateText('nosignal'));
  await p.pass(r, 10_000, { frames: false });
  assert.equal(state(), 'nosignal');
  assert.deepEqual([els.control.hidden, els.topTools.hidden], [true, true], 'neither button');
  assert.equal(line(), WORDS);
  await says(r, stateText('live'));
  p.showFrame(r);
  await settle();
  assert.deepEqual([state(), line(), padlock(), els.control.hidden], ['live', '', true, false]);
  await closed(r);
});

test('leaving the app before the 6 s are over starts them again at the return, and leaving after them does not', async () => {
  const r = await toKeypad();
  await toPicture(r, OFF);
  await p.pass(r, 4_000);
  assert.equal(line(), WORDS);
  hide();
  await p.pass(r, 10_000, { frames: false });
  unhide();
  await p.pass(r, 5_800);
  assert.equal(line(), WORDS, 'a full 6 s in sight');
  await p.pass(r, 400);
  assert.deepEqual([line(), padlock()], ['', true]);
  hide();
  await p.pass(r, 3_000, { frames: false });
  unhide();
  await p.pass(r, 200);
  assert.deepEqual([state(), line(), padlock()], ['live', '', true], 'they were over: nothing starts again');
  await closed(r);
});

test('a try the page starts by itself while it is hidden: the 6 s run once the page is seen', async () => {
  const PASS = 'MnOpQrStUvWxYz01234-_a';
  const first = await toKeypad();
  await toPicture(first, OFF, JSON.stringify({ y: 'pass', p: PASS }));
  await p.pass(first, 1_000);
  const sources = seen.sources.length;
  // 5 s of silence: the first try. The app is left, and the try's stream never opens.
  await advance(5_200);
  assert.equal(page.driver.modelNow().retry, 1);
  hide();
  await advance(20_100);
  assert.equal(page.driver.modelNow().retry, 2, 'the second began on a hidden page');
  assert.equal(seen.sources.length, sources + 2);
  const r = { source: seen.sources.at(-1) };
  let fetches = seen.fetches.length;
  r.source.opens();
  await until(() => seen.fetches.length > fetches, 'the start');
  r.start = await p.readUp(seen.fetches[fetches]);
  await settle();
  fetches = seen.fetches.length;
  r.source.says(event(await p.sealDown({ y: 'offer', sid: r.start.sid, t: Math.floor(clock.wall / 1000), sdp: 'v=0\r\n', away: true })));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs.at(-1);
  await settle();
  p.linkUp(r);
  await says(r, HELLO_ZERO, '{"y":"path","k":"direct"}', '{"y":"state","s":"code"}');
  assert.ok(r.ctl.sent.some((t) => t.includes(PASS)), 'the pass went');
  await says(r, '{"y":"code","ok":true,"wrong":0,"at":0,"s":0,"ctl":false}', HELLO_LOCK, ctlStateText(true), OFF, stateText('live'));
  await p.pass(r, 4_000, { frames: false });
  unhide();
  await p.pass(r, 5_800);
  assert.deepEqual([state(), line(), padlock()], ['live', WORDS, true], 'a full 6 s in sight');
  await p.pass(r, 400);
  assert.deepEqual([line(), padlock()], ['', true]);
  await closed(r);
});

test('a home session never shows it', async () => {
  await p.fresh();
  const r = await p.toControllable();
  await says(r, OFF, '{"y":"path","k":"home"}', OFF);
  assert.deepEqual([line(), padlock()], ['', false]);
  await closed(r);
});
