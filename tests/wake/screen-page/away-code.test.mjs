// The screen page's driver, wake/app/screen.js, in development mode, for stage 3's build step 2,
// Part P1 of its plan: the away code's keypad, the helper's answers, the note after a right code,
// the pass kept in memory for the next session, the words for a link that never comes up away,
// and the helper's two new bye words. The driver runs in Node on the stand-in browser of
// harness.mjs and the test plays the helper (play.mjs). Nothing listens on a port and nothing
// touches the network: every post ends in the stand-in fetch. Every code and pass here is made up.
// Run alone: node --test tests/wake/screen-page/away-code.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { advance, browser, clock, load, seen, settle, state, until } from './harness.mjs';
import { HELLO_CTL, assertOver, byeText, ctlStateText, event, player, stateText } from './play.mjs';

const nav = browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic, ui } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const dev = () => globalThis.window.screenDev;

/** Before the code the helper's hello is 0 by 0. */
const HELLO_ZERO = '{"y":"hello","v":1,"w":0,"h":0,"fps":60,"src":"pattern","hdr":false,"ver":"0.5.0","ctl":1,"away":1}';
const HELLO_AWAY = HELLO_CTL.replace('}', ',"away":1}');
const STATE_CODE = '{"y":"state","s":"code"}';
const CODE_NO = '{"y":"code","ok":false}';
const codeOk = ({ wrong = 0, at = 0, s = 0, ctl = false } = {}) => JSON.stringify({ y: 'code', ok: true, wrong, at, s, ctl });
const PASS = 'AbCdEfGhIjKlMnOpQr-_0w';
const passText = (p) => JSON.stringify({ y: 'pass', p });
const pathText = (k) => JSON.stringify({ y: 'path', k });
const nowS = () => Math.floor(clock.wall / 1000);
const LINK_WORDS = "Couldn't link to the PC. Is the phone on the home Wi-Fi?";
const AWAY_LINK = "Couldn't link to the PC from this network.";
const UNTICKED = "Couldn't link to the PC. Allow away from home is not ticked at the PC.";

/** The page's texts on ctl of one kind, parsed. */
const sentOf = (r, y) => r.ctl.sent.map((text) => JSON.parse(text)).filter((m) => m.y === y);
/** The keypad's key for a digit or 'delete'. */
const keyFor = (k) => els.keypadKeys.children.find((b) => (b.dataset.digit ?? b.dataset.key) === k);
/** Presses the keypad's keys, one after the other. */
function press(...list) {
  for (const k of list) els.keypadKeys.fire('click', { target: keyFor(k) });
}
const typeCode = (digits) => press(...digits);
const greyed = () => els.keypadKeys.children.every((b) => b.disabled === true);
/** Every text the page shows anywhere, joined. */
const allText = () => Object.values(els).map((el) => el?.textContent ?? '').join('\n');

/** From the tap to a link up on an offer with `away`, no message on ctl yet. */
async function toAwayLink({ away = true } = {}) {
  const r = await p.toReply();
  assert.equal(r.start.v, 2, 'a form 2 start');
  const fetches = seen.fetches.length;
  r.source.says(event(await p.sealDown({ y: 'offer', sid: r.start.sid, t: nowS(), sdp: 'v=0\r\n', away })));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs.at(-1);
  await settle();
  return r;
}

/** As far as the keypad: the link up, hello 0 by 0, the path direct and state code. */
async function toKeypad() {
  const r = await toAwayLink();
  p.linkUp(r);
  r.ctl.onmessage({ data: HELLO_ZERO });
  r.ctl.onmessage({ data: pathText('direct') });
  r.ctl.onmessage({ data: STATE_CODE });
  await settle();
  return r;
}

/** After the right code: the helper's new hello, ctl_state, live, and a frame. */
async function toPicture(r) {
  r.ctl.onmessage({ data: HELLO_AWAY });
  r.ctl.onmessage({ data: ctlStateText(true) });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  assert.equal(state(), 'live');
}

/** A live away session that has the right code and a pass. */
async function toPassed() {
  const r = await toKeypad();
  typeCode('123456');
  r.ctl.onmessage({ data: codeOk() });
  r.ctl.onmessage({ data: passText(PASS) });
  await toPicture(r);
  return r;
}

/**
 * The link goes quiet with its channel closed, so no bye can go: the page ends it at 20 s. The
 * phone is offline meanwhile, so the page starts no new session by itself (Part P2, whose own
 * tests are in away-chain.test.mjs).
 */
async function dropQuietly(r) {
  r.ctl.readyState = 'closed';
  nav.onLine = false;
  await advance(21_200); // Chrome's counts were last read moving a second after the picture.
  await settle();
  nav.onLine = true;
  assert.equal(state(), 'ended');
  assert.equal(els.words.textContent, 'The link dropped.');
  await assertOver(r);
}

test('the_keypad_shows_only_at_state_code', async () => {
  await p.fresh();
  const r = await toAwayLink();
  p.linkUp(r);
  r.ctl.onmessage({ data: HELLO_ZERO });
  r.ctl.onmessage({ data: pathText('direct') });
  await settle();
  assert.equal(state(), 'linking', 'hello and the path alone are no keypad');
  assert.equal(els.keypad.hidden, true);
  r.ctl.onmessage({ data: STATE_CODE });
  await settle();
  assert.equal(state(), 'code');
  assert.equal(els.keypad.hidden, false);
  assert.equal(els.stage.hidden, false, 'on the stage, with its close button');
  assert.equal(els.close.hidden, false);
  assert.equal(els.control.hidden, true, 'no Control tool before the code');
  // Ten buttons and a delete, and nothing else: no input element a keyboard could learn from.
  assert.deepEqual([...ui.KEYPAD_KEYS], ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0', 'delete']);
  assert.deepEqual(els.keypadKeys.children.map((b) => b.dataset.digit ?? b.dataset.key), [...ui.KEYPAD_KEYS]);
  assert.ok(els.keypadKeys.children.every((b) => b.tagName === 'button' && b.type === 'button'));
  assert.equal(keyFor('delete').ariaLabel, 'Delete');
  assert.equal(els.keypadDots.textContent, '○○○○○○');
  assert.equal(els.keypadNote.textContent, '');
  assert.equal(greyed(), false);
  // The pill has the path's label and no figures before the code.
  assert.equal(els.pillText.textContent, '– · – · – · Direct · –');
  els.close.fire('click');
  await assertOver(r);
  assert.equal(els.keypad.hidden, true, 'gone with the session');
});

test('the code goes once, as six digits, and is kept nowhere', async () => {
  await p.fresh();
  const r = await toKeypad();
  press('0', '4', '8', '2', '1');
  assert.equal(els.keypadDots.textContent, '●●●●●○', 'how many, never which');
  press('delete');
  assert.equal(els.keypadDots.textContent, '●●●●○○');
  assert.deepEqual(sentOf(r, 'code'), [], 'nothing goes before the sixth digit');
  press('1', '3');
  assert.deepEqual(r.ctl.sent.filter((t) => t.includes('"code"')), ['{"y":"code","c":"048213"}'], 'exactly the wire');
  assert.equal(els.keypadDots.textContent, '○○○○○○');
  assert.equal(greyed(), true, 'greyed for 2 s once it went');
  // A press while greyed is not taken.
  press('9');
  assert.equal(els.keypadDots.textContent, '○○○○○○');
  // The digits are nowhere: not on the page, not in the report.
  assert.equal(allText().includes('048213'), false);
  assert.equal(JSON.stringify(dev().report()).includes('048213'), false);
  // The wrong answer: "Wrong code.", greyed 2 s from it.
  await advance(500);
  r.ctl.onmessage({ data: CODE_NO });
  await settle();
  assert.equal(state(), 'code');
  assert.equal(els.keypadNote.textContent, 'Wrong code.');
  assert.equal(greyed(), true);
  await advance(1900);
  assert.equal(greyed(), true);
  await advance(100);
  assert.equal(greyed(), false, 'the keypad is back 2 s after the answer');
  assert.equal(els.keypadNote.textContent, 'Wrong code.', 'its words stay until the next code goes');
  typeCode('111111');
  assert.equal(els.keypadNote.textContent, '');
  assert.deepEqual(sentOf(r, 'code').map((m) => m.c), ['048213', '111111']);
  // The right one: Linking…, then the picture, with the note of the wrong codes and the last session.
  const at = Math.floor(Date.UTC(2026, 11, 20, 18, 4, 0) / 1000);
  r.ctl.onmessage({ data: codeOk({ wrong: 3, at, s: 754, ctl: true }) });
  await settle();
  assert.equal(state(), 'linking');
  assert.equal(els.keypad.hidden, true);
  await toPicture(r);
  assert.match(els.ctlNote.textContent, /^3 wrong codes were tried since you last connected\. Last away session: .+, 12 minutes, with control\.$/);
  assert.equal(allText().includes('111111'), false);
  assert.equal(JSON.stringify(dev().report()).includes('111111'), false);
  els.close.fire('click');
  await assertOver(r);
});

test('the keypad drops its digits when it goes', async () => {
  await p.fresh();
  const r = await toKeypad();
  press('1', '2', '3');
  // The helper ends the session: the three digits go with the keypad.
  r.ctl.onmessage({ data: byeText('idle') });
  await settle();
  assert.equal(state(), 'ended');
  assert.equal(els.words.textContent, 'The session ended. Nobody answered.');
  await assertOver(r);
  const r2 = await toKeypad();
  assert.equal(els.keypadDots.textContent, '○○○○○○', 'a new keypad starts empty');
  press('4', '5', '6');
  assert.deepEqual(sentOf(r2, 'code'), [], 'three digits are no code');
  els.close.fire('click');
  await assertOver(r2);
});

test('a_pass_is_shown_once_and_not_after_80_s_or_a_bye', async () => {
  // Kept after an ending with no bye, and given in place of the code, once.
  await p.fresh();
  let r = await toPassed();
  await dropQuietly(r);
  r = await toKeypad();
  assert.deepEqual(sentOf(r, 'pass'), [{ y: 'pass', p: PASS }]);
  assert.deepEqual(sentOf(r, 'code'), []);
  assert.equal(state(), 'linking');
  assert.equal(els.stageWords.textContent, 'Reconnecting…');
  assert.equal(els.keypad.hidden, true);
  assert.equal(JSON.stringify(dev().report()).includes(PASS), false, 'never in the report');
  assert.equal(allText().includes(PASS), false, 'never on the page');
  r.ctl.onmessage({ data: codeOk({ wrong: 2 }) });
  await toPicture(r);
  assert.equal(els.ctlNote.textContent, '', 'no note after a pass');
  // This session got no new pass: the next one types the code.
  await dropQuietly(r);
  r = await toKeypad();
  assert.deepEqual(sentOf(r, 'pass'), []);
  assert.equal(state(), 'code');
  els.close.fire('click');
  await assertOver(r);

  // Not after 80 s from the old link's last word.
  await p.fresh();
  r = await toPassed();
  await dropQuietly(r);
  await advance(60_000); // 20 s of silence, 1.1 s, and 60 s
  r = await toKeypad();
  assert.deepEqual(sentOf(r, 'pass'), [], 'too late');
  assert.equal(state(), 'code');
  els.close.fire('click');
  await assertOver(r);

  // Not after the helper's bye.
  await p.fresh();
  r = await toPassed();
  r.ctl.onmessage({ data: byeText('stopped') });
  await assertOver(r);
  r = await toKeypad();
  assert.deepEqual(sentOf(r, 'pass'), []);
  els.close.fire('click');
  await assertOver(r);

  // Not after the page's own bye, the close.
  await p.fresh();
  r = await toPassed();
  els.close.fire('click');
  assert.deepEqual(r.ctl.sent.filter((t) => t.includes('"bye"')).length, 1);
  await assertOver(r);
  r = await toKeypad();
  assert.deepEqual(sentOf(r, 'pass'), []);
  els.close.fire('click');
  await assertOver(r);

  // Not after a wait that ran out while the channel was open: the page's bye went.
  await p.fresh();
  r = await toPassed();
  nav.onLine = false; // No new session by itself (Part P2).
  await advance(21_200);
  nav.onLine = true;
  await assertOver(r);
  assert.equal(r.ctl.sent.filter((t) => t.includes('"bye"')).length, 1);
  r = await toKeypad();
  assert.deepEqual(sentOf(r, 'pass'), []);
  els.close.fire('click');
  await assertOver(r);
});

test('a refused pass brings the keypad with no words', async () => {
  await p.fresh();
  let r = await toPassed();
  await dropQuietly(r);
  r = await toKeypad();
  assert.equal(sentOf(r, 'pass').length, 1);
  r.ctl.onmessage({ data: CODE_NO });
  await settle();
  assert.equal(state(), 'code');
  assert.equal(els.keypadNote.textContent, '', 'a pass is no wrong code to the owner');
  assert.equal(greyed(), true);
  await advance(2000);
  assert.equal(greyed(), false);
  els.close.fire('click');
  await assertOver(r);
});

test('a pass is never kept from a home session, nor before the code, and a home session drops one', async () => {
  // A home session: the helper sends a pass it should not; the page keeps none.
  await p.fresh();
  let r = await toAwayLink({ away: true });
  p.linkUp(r);
  r.ctl.onmessage({ data: pathText('home') });
  r.ctl.onmessage({ data: passText(PASS) });
  await toPicture(r);
  await dropQuietly(r);
  r = await toKeypad();
  assert.deepEqual(sentOf(r, 'pass'), []);
  // Before the code a pass is not taken either.
  r.ctl.onmessage({ data: passText(PASS) });
  r.ctl.readyState = 'closed';
  await advance(21_200);
  await assertOver(r);
  r = await toKeypad();
  assert.deepEqual(sentOf(r, 'pass'), []);
  els.close.fire('click');
  await assertOver(r);
  // A pass, then a home session: the pass goes with that session's first state.
  await p.fresh();
  r = await toPassed();
  await dropQuietly(r);
  r = await toAwayLink();
  p.linkUp(r);
  r.ctl.onmessage({ data: pathText('home') });
  await toPicture(r);
  assert.deepEqual(sentOf(r, 'pass'), []);
  await dropQuietly(r);
  r = await toKeypad();
  assert.deepEqual(sentOf(r, 'pass'), [], 'gone with the home session');
  els.close.fire('click');
  await assertOver(r);
});

test('the words for away: an away offer, an unticked one on mobile data, and on Wi-Fi', async () => {
  const cases = [
    [true, undefined, AWAY_LINK],
    [true, 'wifi', AWAY_LINK],
    [false, 'cellular', UNTICKED],
    [false, undefined, UNTICKED],
    [false, 'unknown', UNTICKED],
    [false, 'wifi', LINK_WORDS],
    [false, 'ethernet', LINK_WORDS],
  ];
  for (const [away, type, words] of cases) {
    await p.fresh();
    nav.connection = type === undefined ? undefined : { type };
    const r = await toAwayLink({ away });
    await advance(10_000);
    await settle();
    assert.equal(state(), 'error', `${away} ${type}`);
    assert.equal(els.words.textContent, words, `${away} ${type}`);
    await assertOver(r);
  }
  delete nav.connection;
});

test("away_off and idle: the helper's two new bye words", async () => {
  await p.fresh();
  let r = await toPassed();
  r.ctl.onmessage({ data: byeText('away_off') });
  await settle();
  assert.equal(state(), 'ended');
  assert.equal(els.words.textContent, 'Away from home was switched off at the PC.');
  assert.equal(els.mainButton.textContent, 'View again');
  await assertOver(r);
  r = await toKeypad();
  r.ctl.onmessage({ data: byeText('idle') });
  await settle();
  assert.equal(els.words.textContent, 'The session ended. Nobody answered.');
  await assertOver(r);
});

test('a_home_session_shows_nothing_new', async () => {
  await p.fresh();
  const r = await toAwayLink({ away: true });
  p.linkUp(r);
  r.ctl.onmessage({ data: pathText('home') });
  await toPicture(r);
  await p.pass(r, 2100);
  assert.equal(els.pillText.textContent, '720p · 60 fps · 35 ms · Home · 24 Mb/s');
  assert.equal(els.keypad.hidden, true);
  // The away answers mean nothing here.
  r.ctl.onmessage({ data: CODE_NO });
  r.ctl.onmessage({ data: codeOk({ wrong: 4 }) });
  await settle();
  assert.equal(state(), 'live');
  assert.equal(els.ctlNote.textContent, '');
  // The page said nothing of away: pings and nothing else.
  assert.deepEqual([...new Set(r.ctl.sent.map((t) => JSON.parse(t).y))], ['ping']);
  els.close.fire('click');
  await assertOver(r);
});

test('a home session that turns away ends control and shows the keypad', async () => {
  await p.fresh();
  const r = await toAwayLink({ away: true });
  p.linkUp(r);
  r.ctl.onmessage({ data: pathText('home') });
  await toPicture(r);
  assert.equal(els.control.hidden, false);
  r.ctl.onmessage({ data: pathText('direct') });
  r.ctl.onmessage({ data: HELLO_ZERO });
  r.ctl.onmessage({ data: STATE_CODE });
  await settle();
  assert.equal(state(), 'code');
  assert.equal(els.keypad.hidden, false);
  assert.equal(els.control.hidden, true);
  els.close.fire('click');
  await assertOver(r);
});
