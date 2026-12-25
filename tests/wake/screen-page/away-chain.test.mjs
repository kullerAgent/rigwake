// The screen page's driver, wake/app/screen.js, in development mode, for stage 3's build step 2,
// Part P2 of its plan: the automatic new session (reading 18), the kind of network and the modes
// (reading 19), the megabytes and the 500 MB note (reading 17), "Still there?" and the touch
// (reading 15), and the Test panel's new buttons. The driver runs in Node on the stand-in browser
// of harness.mjs and the test plays the helper (play.mjs). Nothing listens on a port and nothing
// touches the network: every post ends in the stand-in fetch. Every code and pass here is made up.
// Run alone: node --test tests/wake/screen-page/away-chain.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { APP, advance, browser, clock, load, root, seen, settle, state, until } from './harness.mjs';
import { HELLO_CTL, assertOver, byeText, ctlStateText, event, player, stateText } from './play.mjs';

const nav = browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic, ui, view } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const dev = () => globalThis.window.screenDev;

const HELLO_ZERO = '{"y":"hello","v":1,"w":0,"h":0,"fps":60,"src":"pattern","hdr":false,"ver":"0.5.0","ctl":1,"away":1}';
const HELLO_AWAY = HELLO_CTL.replace('}', ',"away":1}');
const STATE_CODE = '{"y":"state","s":"code"}';
const CODE_NO = '{"y":"code","ok":false}';
const CODE_OK = '{"y":"code","ok":true,"wrong":0,"at":0,"s":0,"ctl":false}';
const PASS = 'MnOpQrStUvWxYz01234-_a';
const passText = (p) => JSON.stringify({ y: 'pass', p });
const pathText = (k) => JSON.stringify({ y: 'path', k });
const modeText = (m) => JSON.stringify({ y: 'mode', m });
const dataText = (mb) => JSON.stringify({ y: 'data', mb });
const nowS = () => Math.floor(clock.wall / 1000);

const sentOf = (r, y) => r.ctl.sent.map((text) => JSON.parse(text)).filter((m) => m.y === y);
const keyFor = (k) => els.keypadKeys.children.find((b) => (b.dataset.digit ?? b.dataset.key) === k);
const typeCode = (digits) => { for (const d of digits) els.keypadKeys.fire('click', { target: keyFor(d) }); };
/** The words the page shows: on the stage while it is up, else on the card. */
const shownWords = () => (els.stage.hidden ? els.words.textContent : els.stageWords.textContent);
/** A click on one of the Test panel's stage 3 buttons. */
function pressPanel(field, value) {
  const row = ui.panelAway();
  const button = row.children.find((b) => b.dataset[field] === value);
  assert.ok(button, `a button for ${value}`);
  row.fire('click', { target: button });
}
const network = (kind) => pressPanel('network', kind);

/** An offer with `away` for the start `r` waits on, then the link up. */
async function offerAndLink(r, away = true) {
  const fetches = seen.fetches.length;
  r.source.says(event(await p.sealDown({ y: 'offer', sid: r.start.sid, t: nowS(), sdp: 'v=0\r\n', away })));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs.at(-1);
  await settle();
  p.linkUp(r);
}

async function toKeypad() {
  const r = await p.toReply();
  await offerAndLink(r);
  r.ctl.onmessage({ data: HELLO_ZERO });
  r.ctl.onmessage({ data: pathText('direct') });
  r.ctl.onmessage({ data: STATE_CODE });
  await settle();
  return r;
}

async function toPicture(r) {
  r.ctl.onmessage({ data: HELLO_AWAY });
  r.ctl.onmessage({ data: ctlStateText(true) });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  assert.equal(state(), 'live');
}

/** A live away session after the right code, with a pass, heard for a second. */
async function toPassed() {
  const r = await toKeypad();
  typeCode('246802');
  r.ctl.onmessage({ data: CODE_OK });
  r.ctl.onmessage({ data: passText(PASS) });
  await toPicture(r);
  await p.pass(r, 1000);
  return r;
}

/** The stream of a session the page started by itself: opened, and its start read. */
async function autoReply(sources) {
  await until(() => seen.sources.length > sources, 'a new stream');
  const source = seen.sources.at(-1);
  const fetches = seen.fetches.length;
  source.opens();
  await until(() => seen.fetches.length > fetches, 'the start');
  const start = JSON.parse(await logic.open(keys.up, 'up', seen.fetches[fetches].init.body));
  await settle();
  return { source, start };
}

test("the Test panel: the helper's new commands, and the page's stand-ins for the kind of network", async () => {
  assert.deepEqual([...ui.AWAY_COMMANDS], [
    'away ask', 'ask day', 'ask week', 'ask open', 'ask done', 'away off', 'away end', 'pass late', 'still soon',
    'lock read on', 'lock read off', 'phone far', 'phone near', 'knock bad', 'form old', 'form new',
  ]);
  assert.equal(ui.AWAY_COMMANDS.includes('away on'), false, 'no command any more');
  assert.equal(ui.AWAY_COMMANDS.includes('code ok'), false, 'no command any more');
  assert.deepEqual([...ui.NETWORK_BUTTONS], ['wifi', 'mobile', 'real', 'changed']);
  const row = ui.panelAway();
  const buttons = row.children.filter((b) => b.dataset.network);
  assert.deepEqual(buttons.map((b) => [b.dataset.network, b.textContent]), ui.NETWORK_BUTTONS.map((k) => [k, `network ${k}`]));
  // The stand-ins post nothing: they are the page's own.
  const fetches = seen.fetches.length;
  for (const kind of ui.NETWORK_BUTTONS) network(kind);
  assert.equal(seen.fetches.length, fetches);
  network('real');
});

test('the_500_mb_note_shows_once, and the megabytes in the stats line of an away session', async () => {
  await p.fresh();
  network('mobile');
  const r = await toKeypad();
  r.ctl.onmessage({ data: dataText(3) });
  await settle();
  assert.equal(els.pillText.textContent, '– · – · – · Direct · –', 'no figure before the code');
  typeCode('135791');
  r.ctl.onmessage({ data: CODE_OK });
  await toPicture(r);
  await p.pass(r, 10_100); // The note after the right code has gone.
  assert.equal(els.ctlNote.textContent, '');
  r.ctl.onmessage({ data: dataText(12.4) });
  await p.pass(r, 1100);
  assert.match(els.pillText.textContent, /^720p · .+ · Direct · .+ · 12 MB$/);
  r.ctl.onmessage({ data: dataText(499.4) });
  await settle();
  assert.equal(els.ctlNote.textContent, '');
  r.ctl.onmessage({ data: dataText(500) });
  await settle();
  assert.equal(els.ctlNote.textContent, 'This session has used 500 MB of mobile data.');
  await p.pass(r, 10_100);
  assert.equal(els.ctlNote.textContent, '');
  r.ctl.onmessage({ data: dataText(620) });
  await settle();
  assert.equal(els.ctlNote.textContent, '', 'once');
  assert.match(els.pillText.textContent, / · 620 MB$/);
  els.close.fire('click');
  await assertOver(r);
  // On Wi-Fi: the figure, and no note.
  await p.fresh();
  network('wifi');
  const r2 = await toKeypad();
  typeCode('135791');
  r2.ctl.onmessage({ data: CODE_OK });
  await toPicture(r2);
  await p.pass(r2, 10_100);
  r2.ctl.onmessage({ data: dataText(700) });
  await p.pass(r2, 1100);
  assert.equal(els.ctlNote.textContent, '');
  assert.match(els.pillText.textContent, / · 700 MB$/);
  els.close.fire('click');
  await assertOver(r2);
  network('real');
});

test('a home session takes no data, no mode and sends no touch', async () => {
  await p.fresh();
  const r = await p.toReply();
  await offerAndLink(r);
  r.ctl.onmessage({ data: pathText('home') });
  await toPicture(r);
  r.ctl.onmessage({ data: dataText(900) });
  r.ctl.onmessage({ data: modeText('saver') });
  root.fire('pointerdown', {});
  await p.pass(r, 6000);
  assert.doesNotMatch(els.pillText.textContent, /MB/);
  assert.equal(els.awayModes.hidden, true);
  assert.equal(els.ctlNote.textContent, '');
  assert.deepEqual([...new Set(r.ctl.sent.map((t) => JSON.parse(t).y))], ['ping']);
  assert.equal(seen.sources.length, seen.sources.indexOf(r.source) + 1, 'no new session by itself at home');
  els.close.fire('click');
  await assertOver(r);
});

test('the modes: Normal asked after the code on Wi-Fi, none on mobile data, and the switch in the picture sheet', async () => {
  await p.fresh();
  network('wifi');
  let r = await toKeypad();
  typeCode('864200');
  assert.deepEqual(sentOf(r, 'mode'), [], 'not before the code');
  r.ctl.onmessage({ data: CODE_OK });
  await settle();
  assert.deepEqual(sentOf(r, 'mode'), [{ y: 'mode', m: 'normal' }], 'exactly the wire');
  await toPicture(r);
  assert.equal(els.awayModes.hidden, true, 'no switch until the helper said its mode');
  r.ctl.onmessage({ data: modeText('normal') });
  await settle();
  assert.equal(els.awayModes.hidden, false);
  assert.deepEqual([els.modeSaver, els.modeNormal, els.modeFull].map((b) => b.ariaPressed), ['false', 'true', 'false']);
  // Full on Wi-Fi: no question.
  els.modeFull.fire('click');
  assert.equal(els.ask.open, false);
  assert.deepEqual(sentOf(r, 'mode').at(-1), { y: 'mode', m: 'full' });
  r.ctl.onmessage({ data: modeText('full') });
  await settle();
  assert.deepEqual([els.modeSaver, els.modeNormal, els.modeFull].map((b) => b.ariaPressed), ['false', 'false', 'true']);
  // A word that is no mode changes nothing.
  r.ctl.onmessage({ data: modeText('max') });
  await settle();
  assert.equal(els.modeFull.ariaPressed, 'true');
  els.close.fire('click');
  await assertOver(r);
  assert.equal(els.awayModes.hidden, true);

  // On mobile data: Saver stays, and Full asks once.
  await p.fresh();
  network('mobile');
  r = await toKeypad();
  typeCode('864200');
  r.ctl.onmessage({ data: CODE_OK });
  await toPicture(r);
  r.ctl.onmessage({ data: modeText('saver') });
  await settle();
  assert.deepEqual(sentOf(r, 'mode'), [], 'Saver, as the helper starts');
  els.modeFull.fire('click');
  assert.equal(els.ask.open, true);
  assert.equal(els.askWords.textContent, 'Full quality can use up to 18 GB an hour on mobile data.');
  els.askNo.fire('click');
  await settle();
  assert.deepEqual(sentOf(r, 'mode'), [], 'Cancel: nothing');
  els.modeFull.fire('click');
  assert.equal(els.ask.open, true);
  els.askYes.fire('click');
  await settle();
  assert.deepEqual(sentOf(r, 'mode'), [{ y: 'mode', m: 'full' }]);
  els.modeNormal.fire('click');
  els.modeFull.fire('click');
  assert.equal(els.ask.open, false, 'asked once in the session');
  assert.deepEqual(sentOf(r, 'mode').map((m) => m.m), ['full', 'normal', 'full']);
  els.close.fire('click');
  await assertOver(r);
  network('real');
});

test('the_mode_switch_is_reached_in_view_only: it sits in the picture sheet, not in the ⋯ panel', async () => {
  // The markup: the switch is inside the sheet the pill opens, and nowhere in the ⋯ panel, which
  // shows only with control on.
  const html = readFileSync(new URL('screen.html', APP), 'utf8');
  const at = html.indexOf('id="awayModes"');
  const sheet = html.indexOf('<dialog id="sheet"');
  assert.ok(at > sheet && at < html.indexOf('</dialog>', sheet), 'in the sheet');
  const more = html.indexOf('<div id="more"');
  assert.ok(at < more || at > html.indexOf('<div id="composeBar"', more), 'not in the ⋯ panel');
  // An away session after the code, control never asked: the pill opens the sheet, with the switch.
  await p.fresh();
  network('wifi');
  const r = await toKeypad();
  typeCode('864200');
  r.ctl.onmessage({ data: CODE_OK });
  await toPicture(r);
  r.ctl.onmessage({ data: modeText('normal') });
  await p.pass(r, 1100);
  assert.equal(els.more.hidden, true, 'the ⋯ panel is shut');
  assert.equal(els.pill.hidden, false);
  els.pill.fire('click');
  assert.equal(els.sheet.open, true);
  assert.equal(els.awayModes.hidden, false);
  els.modeSaver.fire('click');
  assert.deepEqual(sentOf(r, 'mode').at(-1), { y: 'mode', m: 'saver' });
  els.sheetClose.fire('click');
  els.close.fire('click');
  await assertOver(r);
  network('real');
});

test('a new session by itself after 5 s of silence, with no bye, and three_tries_then_view_again', async () => {
  await p.fresh();
  const r = await toPassed();
  const sources = seen.sources.length;
  await advance(4000);
  assert.equal(seen.sources.length, sources, 'not before 5 s');
  await advance(1200);
  await settle();
  assert.equal(seen.sources.length, sources + 1, 'a new stream: a new session');
  assert.equal(state(), 'asking');
  assert.equal(shownWords(), 'Reconnecting…');
  assert.equal(r.ctl.sent.some((t) => t.includes('"bye"')), false, 'no bye: the pass lives on');
  await settle();
  // Pane check fix: no hang-up either, which the helper reads as the end of the chain. The old
  // link waits for the new start, which never goes out here.
  assert.equal(r.pc.closed, false, 'the old link is held for the new start');
  assert.equal(page.driver.modelNow().retry, 1);
  // Its stream never opens: the second try 20 s after the first, the third 20 s after that.
  await advance(5100);
  assert.equal(state(), 'asking', 'waiting for its turn');
  assert.equal(shownWords(), 'Reconnecting…');
  assert.equal(seen.sources.length, sources + 1);
  await advance(15_000);
  assert.equal(seen.sources.length, sources + 2, 'the second try');
  assert.equal(page.driver.modelNow().retry, 2);
  await advance(20_000);
  assert.equal(seen.sources.length, sources + 3, 'the third try');
  await advance(5100);
  await settle();
  assert.equal(state(), 'error');
  assert.equal(els.mainButton.textContent, 'View again');
  await advance(60_000);
  assert.equal(seen.sources.length, sources + 3, 'no fourth');
  assert.equal(r.pc.closed, true, 'the old link goes with the chain');
});

test('a reconnect hangs up nothing: the old link waits until the new start is out, then 2 s more', async () => {
  await p.fresh();
  const r0 = await toPassed();
  const sources = seen.sources.length;
  network('changed');
  await settle();
  assert.equal(r0.ctl.sent.some((t) => t.includes('"bye"')), false, 'no bye');
  assert.equal(r0.pc.closed, false, 'no hang-up before the new start');
  // The new start goes out: the helper takes it and ends the old link as replaced.
  const r = { ...(await autoReply(sources)) };
  assert.equal(r.start.v, 2);
  await advance(1900);
  assert.equal(r0.pc.closed, false, 'still held');
  await advance(200);
  assert.equal(r0.pc.closed, true, 'closed 2 s after the start went');
  // The new session takes the pass, as before.
  await offerAndLink(r);
  r.ctl.onmessage({ data: HELLO_ZERO });
  r.ctl.onmessage({ data: pathText('direct') });
  r.ctl.onmessage({ data: STATE_CODE });
  await settle();
  assert.deepEqual(sentOf(r, 'pass'), [{ y: 'pass', p: PASS }]);
  els.close.fire('click');
  await assertOver(r);
  // A link held when the chain ends another way goes with it.
  await p.fresh();
  const r1 = await toPassed();
  const more = seen.sources.length;
  network('changed');
  await settle();
  assert.equal(r1.pc.closed, false);
  const r2 = { ...(await autoReply(more)) };
  els.close.fire('click');
  await settle();
  assert.equal(r1.pc.closed, true, 'the close takes the held link too');
  assert.ok(r2.start);
  network('real');
});

test('the page drops its pass with every bye it sends: after bye idle the next session types the code', async () => {
  await p.fresh();
  const r = await toPassed();
  await p.pass(r, 600_100);
  await p.pass(r, 60_100);
  await settle();
  assert.deepEqual(r.ctl.sent.filter((t) => t.includes('"bye"')), ['{"y":"bye","r":"idle"}']);
  await assertOver(r);
  // A tap: the new session is asked its code and gives no pass.
  const next = await p.toReply();
  await offerAndLink(next);
  next.ctl.onmessage({ data: HELLO_ZERO });
  next.ctl.onmessage({ data: pathText('direct') });
  next.ctl.onmessage({ data: STATE_CODE });
  await settle();
  assert.deepEqual(sentOf(next, 'pass'), [], 'no pass after a bye');
  assert.equal(state(), 'code');
  els.close.fire('click');
  await assertOver(next);
});

test('a_new_session_asks_control_by_a_tap_only, gives the pass, and asks the mode anew', async () => {
  await p.fresh();
  network('wifi');
  let r = await toPassed();
  assert.deepEqual(sentOf(r, 'mode'), [{ y: 'mode', m: 'normal' }]);
  const sources = seen.sources.length;
  network('changed');
  await settle();
  assert.equal(seen.sources.length, sources + 1, 'at once on a change of network');
  assert.equal(r.ctl.sent.some((t) => t.includes('"bye"')), false);
  const next = await autoReply(sources);
  assert.equal(next.start.v, 2, 'a form 2 start');
  r = { ...next };
  await offerAndLink(r);
  r.ctl.onmessage({ data: HELLO_ZERO });
  r.ctl.onmessage({ data: pathText('direct') });
  r.ctl.onmessage({ data: STATE_CODE });
  await settle();
  assert.deepEqual(sentOf(r, 'pass'), [{ y: 'pass', p: PASS }]);
  assert.equal(els.keypad.hidden, true, 'no keypad');
  assert.equal(shownWords(), 'Reconnecting…');
  r.ctl.onmessage({ data: CODE_OK });
  await settle();
  assert.deepEqual(sentOf(r, 'mode'), [{ y: 'mode', m: 'normal' }], 'asked anew');
  await toPicture(r);
  await p.pass(r, 3000);
  assert.equal(page.driver.modelNow().control, 'off', 'control takes a tap');
  assert.equal(els.control.hidden, false, 'the Control tool is there to tap');
  assert.deepEqual(r.ctl.sent.map((t) => JSON.parse(t).y).filter((y) => y.startsWith('ctl')), [], 'no ask by itself');
  // A home session that follows: the chain ends there.
  els.close.fire('click');
  await assertOver(r);
  network('real');
});

test('no new session by itself while the phone is offline, nor before the code', async () => {
  await p.fresh();
  let r = await toKeypad();
  const sources = seen.sources.length;
  await advance(6000);
  assert.equal(seen.sources.length, sources, 'before the code');
  els.close.fire('click');
  await assertOver(r);
  await p.fresh();
  r = await toPassed();
  nav.onLine = false;
  await advance(6000);
  assert.equal(seen.sources.length, sources + 1, 'only the tapped one');
  nav.onLine = true;
  els.close.fire('click');
  await assertOver(r);
});

test('no_answer_to_still_there_ends_with_bye_idle, and the touch', async () => {
  await p.fresh();
  const r = await toPassed();
  // A real touch is told to the helper, once in 5 s at most.
  root.fire('pointerdown', {});
  root.fire('pointerdown', {});
  assert.deepEqual(r.ctl.sent.filter((t) => t.includes('"touch"')), ['{"y":"touch"}']);
  await p.pass(r, 5000);
  root.fire('pointerdown', {});
  assert.equal(sentOf(r, 'touch').length, 2);
  // The real clock: 10 minutes with no touch, then 60 s.
  await p.pass(r, 599_000);
  assert.equal(els.ask.open, false);
  await p.pass(r, 1100);
  assert.equal(els.ask.open, true);
  assert.equal(els.askWords.textContent, 'Still there?');
  await p.pass(r, 59_000);
  assert.equal(state(), 'live');
  await p.pass(r, 1100);
  await settle();
  assert.deepEqual(r.ctl.sent.filter((t) => t.includes('"bye"')), ['{"y":"bye","r":"idle"}']);
  assert.equal(state(), 'ended');
  assert.equal(els.words.textContent, 'The session ended. Nobody answered.');
  assert.equal(els.ask.open, false, 'the question goes with the session');
  await assertOver(r);
});

test('"Still there?" answered goes on, End session ends it, and a pass is no touch', async () => {
  await p.fresh();
  let r = await toPassed();
  dev().still({ soon: true });
  await p.pass(r, 10_100);
  assert.equal(els.ask.open, true);
  assert.equal(els.askYes.textContent, 'Yes');
  assert.equal(els.askNo.textContent, 'End session');
  els.askYes.fire('click');
  await settle();
  assert.equal(sentOf(r, 'touch').length, 1, 'an answer is a touch');
  await p.pass(r, 6000);
  assert.equal(state(), 'live', 'it goes on');
  assert.equal(els.ask.open, false);
  // The clock is the chain's: a new session by itself does not start it again.
  await p.pass(r, 3000);
  const sources = seen.sources.length;
  network('changed');
  const next = await autoReply(sources);
  r = { ...next };
  await offerAndLink(r);
  r.ctl.onmessage({ data: HELLO_ZERO });
  r.ctl.onmessage({ data: pathText('direct') });
  r.ctl.onmessage({ data: STATE_CODE });
  r.ctl.onmessage({ data: CODE_OK });
  await toPicture(r);
  await p.pass(r, 1500);
  assert.equal(els.ask.open, true, '10 s from the last touch, not from the new session');
  els.askNo.fire('click');
  await settle();
  assert.deepEqual(r.ctl.sent.filter((t) => t.includes('"bye"')), ['{"y":"bye","r":"closed"}']);
  await assertOver(r);
  // With the page's end held back, the page says nothing and the helper's bye ends it.
  await p.fresh();
  r = await toPassed();
  dev().still({ soon: true, hold: true });
  await p.pass(r, 16_000);
  assert.equal(state(), 'live');
  r.ctl.onmessage({ data: byeText('idle') });
  await settle();
  assert.equal(els.words.textContent, 'The session ended. Nobody answered.');
  assert.equal(r.ctl.sent.some((t) => t.includes('"bye"')), false);
  await assertOver(r);
  dev().still({ soon: false, hold: false });
});

test('the code and the refused pass still work in a session that follows by itself', async () => {
  await p.fresh();
  const r0 = await toPassed();
  const sources = seen.sources.length;
  network('changed');
  const r = { ...(await autoReply(sources)) };
  await offerAndLink(r);
  r.ctl.onmessage({ data: HELLO_ZERO });
  r.ctl.onmessage({ data: pathText('direct') });
  r.ctl.onmessage({ data: STATE_CODE });
  r.ctl.onmessage({ data: CODE_NO });
  await settle();
  assert.equal(state(), 'code', 'a refused pass: the keypad');
  await advance(2000);
  typeCode('975310');
  assert.deepEqual(sentOf(r, 'code'), [{ y: 'code', c: '975310' }]);
  r.ctl.onmessage({ data: CODE_OK });
  await toPicture(r);
  els.close.fire('click');
  await assertOver(r);
  assert.equal(r0.pc.closed, true);
  assert.ok(view.TRIES === 3);
});
