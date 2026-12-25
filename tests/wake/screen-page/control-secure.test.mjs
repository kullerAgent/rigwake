// The screen page on Windows' own screens (full access, build step 3, Part P of its plan): the
// label on the picture for a permission prompt, the lock screen and the sign-in screen; the
// sentence after a lock; the two sentences of the stop key; and the password box, which is the
// typing box there: each character goes as it is typed and nothing of it is kept, and what was
// half written on one screen never reaches another. The driver runs in Node on the stand-in
// browser of harness.mjs, and the test plays the helper (play.mjs), with the gate of
// tests/wake/screen-input/helper.mjs behind inp. Nothing listens on a port and nothing touches the
// network. The texts typed here are made up for the test.
// Run alone: node --test tests/wake/screen-page/control-secure.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  APP, advance, boxEvent, browser, down, finger, focusedEl, hide, keyboardTo, load, settle, typeOn, unhide, up,
} from './harness.mjs';
import { PICTURE, controlText, ctlNoText, player, stateText } from './play.mjs';
import { FILLER, INP_KEYS, KEYBOARD_GONE_MS } from '../../../wake/app/screen-input.js';

const nav = browser({ hostname: '127.0.0.1', search: '?dev' });
/** The phone's clipboard: `give` hands the page the text it waits for. */
const clip = { give: null };
nav.clipboard = { readText: () => new Promise((resolve) => { clip.give = resolve; }) };

const page = await load();
const { els, logic, driver } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const html = readFileSync(new URL('screen.html', APP), 'utf8');
const css = readFileSync(new URL('screen.css', APP), 'utf8');
const tagOf = (id) => html.match(new RegExp(`<[a-z]+\\b[^>]*\\bid="${id}"[^>]*>`))?.[0] ?? '';
const model = () => driver.modelNow();

const LABELS = { prompt: 'Windows asks for permission', lock: 'Lock screen', signin: 'Sign-in screen' };
const PIN_NOTE = 'Windows is locked. Tap Control to type your PIN.';
const ALL = { ptr: true, key: true, txt: true };

/** A live picture, control asked for and granted. */
async function controlOn() {
  keyboardTo(0);
  await p.fresh();
  const r = await p.toControllable();
  els.video.videoWidth = PICTURE.w;
  els.video.videoHeight = PICTURE.h;
  els.video.fire('resize');
  els.control.fire('click');
  p.grant(r, 1);
  await settle();
  assert.equal(model().control, 'on');
  p.said(r);
  return r;
}

/** The keyboard opened with the dock's ⌨. */
async function openKeyboard(r) {
  els.dockKeys.fire('click');
  keyboardTo(150);
  await settle();
  await p.pass(r, 100);
}

/** Control on and the keyboard open. */
async function typing() {
  const r = await controlOn();
  await openKeyboard(r);
  assert.equal(focusedEl(), els.typed);
  return r;
}

const says = (r, s, d) => r.ctl.onmessage({ data: stateText(s, d) });
/** The helper's new epoch on the same grant, as after a change of desktop. */
function newEpoch(r) {
  r.e += 1;
  r.gate.begin({ grant: r.g, epoch: r.e, w: PICTURE.w, h: PICTURE.h, can: ALL }, performance.now());
  r.ctl.onmessage({ data: controlText({ on: true, g: r.g, e: r.e, r: 'back', keep: true }) });
}
/** Suspended, with the helper's reason. */
function suspend(r, why) {
  r.gate.suspend(performance.now());
  r.ctl.onmessage({ data: controlText({ on: false, g: r.g, r: why, keep: true }) });
}
/** The desktop changes to `d` ('' is the normal one) and control goes on there. */
async function goesTo(r, d) {
  says(r, 'live', d);
  newEpoch(r);
  await settle();
  await p.pass(r, 100);
}

/** What the PC got since `from`: the text, with Enter as a line break and each Backspace as '<'. */
const atPc = (r, from) => r.gate.calls.slice(from).map((c) => {
  if (c.call === 'text') return c.text;
  if (c.call === 'char') return String.fromCharCode(c.unit);
  if (c.call === 'taps' && c.code === INP_KEYS.Enter) return '\n'.repeat(c.count);
  if (c.call === 'taps' && c.code === INP_KEYS.Backspace) return '<'.repeat(c.count);
  return '';
}).join('');

/** Puts `value` in a box as the keyboard does, and tells the page. */
function put(box, value, ev = {}) {
  box._value = value;
  box.selectionStart = value.length;
  box.selectionEnd = value.length;
  return boxEvent('input', { inputType: 'insertText', isComposing: false, ...ev }, box);
}

/** Every text the page shows or holds in an element. */
const onPage = () => Object.values(els).map((el) => `${el.value ?? ''}\n${el.textContent ?? ''}`).join('\n');

// ---- The page's files ----

test('the password box is a password box: no capitals, no correcting, no suggestions, in no form', () => {
  const tag = tagOf('secret');
  assert.match(tag, /^<input\b/);
  for (const attr of ['type="password"', 'class="typed"', 'autocapitalize="none"', 'autocomplete="off"', 'autocorrect="off"',
    'spellcheck="false"', 'enterkeyhint="enter"', 'aria-label="Password or PIN for Windows"']) {
    assert.ok(tag.includes(attr), attr);
  }
  // No name and no id a password manager would know, and no form to save.
  assert.doesNotMatch(tag, /\sname=/);
  assert.doesNotMatch(html, /<form\b/);
  assert.doesNotMatch(tag, /\svalue=/);
});

test('the label is on the stage, read and not pressed, and never fades with the tools', () => {
  const tag = tagOf('deskLabel');
  assert.match(tag, /^<p\b/);
  assert.match(tag, /\shidden[\s>]/);
  assert.match(tag, /class="desk-label"/);
  const at = html.indexOf('id="deskLabel"');
  assert.ok(at > html.indexOf('id="stage"') && at < html.indexOf('id="scanner"'));
  assert.match(css, /\.desk-label \{[^}]*pointer-events: none;/);
});

// ---- The labels ----

test('each of the three screens shows its label on the picture, and with no d the page is as today', async () => {
  const r = await controlOn();
  assert.equal(els.deskLabel.hidden, true);
  for (const [d, label] of Object.entries(LABELS)) {
    says(r, 'live', d);
    await settle();
    assert.deepEqual([els.deskLabel.hidden, els.deskLabel.textContent], [false, label]);
    assert.equal(els.announce.textContent, label, 'and is read out');
    says(r, 'live');
    await settle();
    assert.deepEqual([els.deskLabel.hidden, els.deskLabel.textContent], [true, '']);
  }
  // Another state, or a word the page doesn't know: no label.
  says(r, 'live', 'lock');
  says(r, 'nosignal');
  await settle();
  assert.equal(els.deskLabel.hidden, true);
  says(r, 'live', 'elsewhere');
  p.showFrame(r);
  await settle();
  assert.equal(els.deskLabel.hidden, true);
});

// ---- A permission prompt: control goes on ----

test('at a prompt the keyboard stays open and types in the password box: each character goes at once and nothing stays', async () => {
  const r = await typing();
  let blurred = 0;
  els.typed.addEventListener('focusout', () => { blurred += 1; });
  await goesTo(r, 'prompt');
  assert.equal(focusedEl(), els.secret, 'the focus moved');
  assert.equal(blurred, 0, 'straight to the other box, so the keyboard has no reason to close');
  const from = r.gate.calls.length;
  for (const c of 'q7Z!') {
    typeOn(c, els.secret);
    assert.equal(els.secret.value, FILLER, 'emptied in the same event');
    await p.pass(r, 50);
  }
  assert.equal(atPc(r, from), 'q7Z!');
  // Backspace, as a key with no name and as a real one; then Enter.
  const at = r.gate.calls.length;
  boxEvent('keydown', { key: 'Unidentified', keyCode: 229, isComposing: false }, els.secret);
  put(els.secret, '', { inputType: 'deleteContentBackward' });
  assert.equal(els.secret.value, FILLER);
  assert.equal(boxEvent('keydown', { key: 'Backspace', keyCode: 8, isComposing: false }, els.secret), true);
  assert.equal(boxEvent('keydown', { key: 'Enter', keyCode: 13, isComposing: false }, els.secret), true);
  boxEvent('beforeinput', { inputType: 'insertLineBreak', data: null }, els.secret);
  await p.pass(r, 100);
  assert.equal(atPc(r, at), '<<\n');
  // The desktop again: the first box, with the filler alone, as before.
  await goesTo(r, '');
  assert.equal(focusedEl(), els.typed);
  const back = r.gate.calls.length;
  typeOn('ok');
  await p.pass(r, 100);
  assert.equal(atPc(r, back), 'ok');
  assert.equal(els.typed.value, `${FILLER}ok`, 'the tail is kept here, as today');
  keyboardTo(0);
});

test('at a prompt the keyboard shut by Back: the password box gives the focus up after the wait', async () => {
  const r = await typing();
  await goesTo(r, 'prompt');
  keyboardTo(0);
  assert.equal(focusedEl(), els.secret, 'inside the wait');
  await advance(KEYBOARD_GONE_MS);
  assert.equal(focusedEl(), null, 'the password box gave the focus up');
});

test('at a prompt the browser gives the password box the focus back while the keyboard is shut: the next finger on the picture takes it', async () => {
  const r = await typing();
  await goesTo(r, 'prompt');
  keyboardTo(0);
  await p.pass(r, 1500);
  assert.equal(focusedEl(), null);
  els.secret.focus();
  down(400, 180);
  assert.equal(focusedEl(), null, 'the password box gave the focus up');
  up(400, 180);
});

test('a text half written on the desktop never reaches the prompt, in either order of the two messages', async () => {
  for (const stateFirst of [true, false]) {
    const r = await typing();
    // A word still being composed, and a long text that waits for its pace.
    boxEvent('compositionstart');
    put(els.typed, `${FILLER}half`, { inputType: 'insertCompositionText', isComposing: true });
    driver.onInput([{ type: 'text', back: 0, text: 'long '.repeat(100) }]);
    const order = [() => says(r, 'live', 'prompt'), () => newEpoch(r)];
    for (const message of stateFirst ? order : order.reverse()) message();
    const from = r.gate.calls.length;
    // The keyboard ends its word late, on the box it began it in.
    put(els.typed, `${FILLER}half done`, { inputType: 'insertCompositionText', isComposing: true });
    boxEvent('compositionend');
    put(els.typed, `${FILLER}half done now`);
    boxEvent('beforeinput', { inputType: 'insertLineBreak', data: null });
    assert.equal(boxEvent('keydown', { key: 'Enter', keyCode: 13, isComposing: false }), true, 'stopped, and not sent');
    await p.pass(r, 1500);
    assert.equal(atPc(r, from), '', `state ${stateFirst ? 'first' : 'last'}`);
    assert.equal(els.typed.value, FILLER, 'the box was emptied');
    assert.equal(els.secret.value, FILLER);
    // And the password box types what is typed in it.
    typeOn('5', els.secret);
    await p.pass(r, 100);
    assert.equal(atPc(r, from), '5');
    keyboardTo(0);
  }
});

test('the box is emptied on the way back too, and between two of the screens', async () => {
  const r = await typing();
  await goesTo(r, 'prompt');
  boxEvent('compositionstart', {}, els.secret);
  put(els.secret, `${FILLER}ab`, { inputType: 'insertCompositionText', isComposing: true });
  await goesTo(r, '');
  assert.deepEqual([els.secret.value, els.typed.value], [FILLER, FILLER]);
  let from = r.gate.calls.length;
  boxEvent('compositionend', {}, els.secret);
  put(els.secret, `${FILLER}abc`);
  await p.pass(r, 200);
  assert.equal(atPc(r, from), '', 'what comes late goes nowhere');
  assert.equal(els.secret.value, FILLER);
  // From the sign-in screen to a prompt the box stays the same one. The word it was composing is
  // thrown away up to its end, and the next one is typed.
  await goesTo(r, 'prompt');
  boxEvent('compositionstart', {}, els.secret);
  put(els.secret, `${FILLER}xy`, { inputType: 'insertCompositionText', isComposing: true });
  await p.pass(r, 100);
  says(r, 'live', '');
  says(r, 'live', 'prompt');
  newEpoch(r);
  assert.equal(els.secret.value, FILLER);
  from = r.gate.calls.length;
  boxEvent('compositionend', {}, els.secret);
  typeOn('6', els.secret);
  await p.pass(r, 200);
  assert.equal(atPc(r, from), '6');
  keyboardTo(0);
});

test('the same box on another screen: a word it was composing is thrown away up to its end', async () => {
  const r = await typing();
  await goesTo(r, 'prompt');
  boxEvent('compositionstart', {}, els.secret);
  put(els.secret, `${FILLER}xy`, { inputType: 'insertCompositionText', isComposing: true });
  await p.pass(r, 100);
  // Straight to the lock screen, where a new grant begins.
  says(r, 'live', 'lock');
  p.endGrant(r, 'locked');
  els.control.fire('click');
  p.grant(r, 2, { g: 8 });
  await settle();
  const from = r.gate.calls.length;
  put(els.secret, `${FILLER}xyz`, { inputType: 'insertCompositionText', isComposing: true });
  boxEvent('compositionend', {}, els.secret);
  assert.equal(els.secret.value, FILLER);
  typeOn('4', els.secret);
  await p.pass(r, 200);
  assert.equal(atPc(r, from), '4');
  keyboardTo(0);
});

test('Compose gives way to the password box, its line is emptied, and nothing of it can be sent there', async () => {
  const r = await typing();
  driver.onTyping('compose');
  await settle();
  assert.equal(focusedEl(), els.composeLine);
  els.composeLine.value = 'a draft';
  const from = r.gate.calls.length;
  await goesTo(r, 'prompt');
  assert.deepEqual([els.composeBar.hidden, els.composeLine.value], [true, '']);
  assert.equal(focusedEl(), els.secret);
  assert.equal(driver.onCompose('a draft', true), false);
  els.typingCompose.fire('click');
  await settle();
  assert.equal(els.composeBar.hidden, true);
  await p.pass(r, 200);
  assert.equal(atPc(r, from), '');
  // Back on the desktop the owner's switch is as it was.
  await goesTo(r, '');
  assert.equal(els.composeBar.hidden, false);
  assert.equal(focusedEl(), els.composeLine);
  driver.onTyping('live');
  keyboardTo(0);
});

test('a paste begun on the desktop is not typed into the prompt: not its question, not a clipboard still being read', async () => {
  const r = await typing();
  // The question is up when the prompt comes: it goes, and its Type it is no answer any more.
  driver.onPaste();
  clip.give('one\ntwo');
  await settle();
  assert.equal(els.ask.open, true);
  await goesTo(r, 'prompt');
  assert.equal(els.ask.open, false);
  const from = r.gate.calls.length;
  els.askYes.fire('click');
  await p.pass(r, 200);
  assert.equal(atPc(r, from), '');
  await goesTo(r, '');
  // Chrome is still asking the owner for the clipboard.
  driver.onPaste();
  await goesTo(r, 'prompt');
  clip.give('short');
  await settle();
  await p.pass(r, 200);
  assert.equal(atPc(r, from), '');
  // A paste begun at the prompt is typed there, and is not kept.
  driver.onPaste();
  clip.give('zebra');
  await settle();
  await p.pass(r, 200);
  assert.equal(atPc(r, from), 'zebra');
  assert.equal(onPage().includes('zebra'), false);
  keyboardTo(0);
});

// ---- Nothing typed there is kept ----

test('nothing typed in the password box is left on the page, in the model, in the record or in the report', async () => {
  const r = await typing();
  await goesTo(r, 'prompt');
  const dev = globalThis.window.screenDev;
  dev.record();
  const before = dev.report().sent;
  const from = r.gate.calls.length;
  typeOn('vwxq', els.secret);
  await p.pass(r, 200);
  assert.equal(atPc(r, from), 'vwxq');
  for (const c of 'vwxq') assert.equal(`${els.secret.value}${els.typed.value}${els.composeLine.value}`.includes(c), false);
  assert.equal(onPage().includes('vwxq'), false);
  assert.equal(JSON.stringify(model()).includes('vwxq'), false);
  // The development record has no item for it, not even its length.
  const { input, packets } = dev.record();
  assert.deepEqual(input, []);
  assert.deepEqual(packets.filter(({ hex }) => ['76', '77', '78', '71'].every((c) => hex.includes(c))), []);
  assert.deepEqual(dev.report().sent, before, 'nor their number');
  // On the desktop it is as before: the number, never the text.
  await goesTo(r, '');
  dev.record();
  typeOn('ab');
  await p.pass(r, 200);
  assert.deepEqual(dev.record().input.map((l) => l.items[0].text), ['·', '·']);
  assert.equal(dev.report().sent.text, before.text + 2);
  keyboardTo(0);
});

test('a character the PC has no key for is not named when it came from the password box', async () => {
  const r = await typing();
  await goesTo(r, 'prompt');
  r.gate.lacks([0x78]);
  // With Shift locked a character goes as a key, which the PC can lack.
  driver.onMod('ShiftLeft');
  driver.onMod('ShiftLeft');
  assert.equal(model().mods[2], 'l');
  typeOn('x', els.secret);
  await p.pass(r, 200);
  assert.equal(els.ctlNote.textContent, 'The PC refused that input.');
  r.gate.lacks([]);
  keyboardTo(0);
});

test('what the PC never confirmed is not sent again after a return from the background', async () => {
  const r = await typing();
  await goesTo(r, 'prompt');
  typeOn('81', els.secret);
  await settle();
  const sent = r.inp.sent.length;
  hide();
  await settle();
  suspend(r, 'paused');
  assert.equal(els.secret.value, FILLER);
  unhide();
  await settle();
  const from = r.gate.calls.length;
  r.inp.answered = r.inp.sent.length; // Nothing sent before the return ever reached the PC.
  newEpoch(r);
  p.showFrame(r);
  await p.pass(r, 1000);
  assert.ok(r.inp.sent.length > sent);
  assert.equal(atPc(r, from), '');
  keyboardTo(0);
});

// ---- The lock screen: the grant ends, and a new one begins there ----

test('a lock ends the grant with its sentence; a tap on Control and ⌨ type the PIN there, and the unlock brings the desktop back', async () => {
  for (const stateFirst of [true, false]) {
    const r = await typing();
    const order = [() => says(r, 'live', 'lock'), () => p.endGrant(r, 'locked')];
    for (const message of stateFirst ? order : order.reverse()) message();
    p.showFrame(r);
    await settle();
    assert.equal(model().control, 'off');
    assert.equal(els.ctlNote.textContent, PIN_NOTE);
    assert.equal(els.deskLabel.textContent, 'Lock screen');
    assert.notEqual(focusedEl(), els.typed, 'the keyboard is let go');
    keyboardTo(0);
    await p.pass(r, 10_000);
    assert.equal(els.ctlNote.textContent, PIN_NOTE, 'it lasts');
    assert.equal(els.control.ariaDisabled, 'false');
    p.said(r);
    els.control.fire('click');
    assert.deepEqual(p.said(r).map((m) => m.y), ['ctl_ask']);
    p.grant(r, 2, { g: 8 });
    await settle();
    assert.equal(model().control, 'on');
    els.dockKeys.fire('click');
    assert.equal(focusedEl(), els.secret, 'inside the tap');
    keyboardTo(150);
    await p.pass(r, 100);
    const from = r.gate.calls.length;
    typeOn('2580', els.secret);
    boxEvent('keydown', { key: 'Enter', keyCode: 13, isComposing: false }, els.secret);
    await p.pass(r, 200);
    assert.equal(atPc(r, from), '2580\n');
    assert.equal(els.secret.value, FILLER);
    // Unlocked: control goes on, with no note about the lock.
    await goesTo(r, '');
    assert.equal(model().control, 'on');
    assert.equal(els.deskLabel.hidden, true);
    assert.equal(focusedEl(), els.typed);
    assert.equal(els.ctlNote.textContent.includes('lock'), false);
    keyboardTo(0);
  }
});

// ---- A screen the helper can't reach ----

test('a move that failed shows the Locked view with control held, and the screen back brings control back; a lock there ends it', async () => {
  // The input thread's move and the capture's fail with the same two messages.
  const outOfReach = async (r) => {
    suspend(r, 'secure');
    says(r, 'locked');
    await settle();
    assert.equal(els.stageWords.textContent, 'The PC is locked');
    assert.equal(model().control, 'on', 'held, not given up');
    assert.equal(els.ctlNote.textContent.includes('lock'), false);
  };
  const r = await controlOn();
  await outOfReach(r);
  const sent = r.inp.sent.length;
  await p.pass(r, 20_000, { frames: false });
  assert.equal(r.inp.sent.length, sent, 'nothing goes while it is held');
  assert.deepEqual(p.said(r).filter((m) => m.y.startsWith('ctl_')), []);
  // The next try works: the prompt shows, then the desktop, and control goes on in each.
  for (const d of ['prompt', '']) {
    await goesTo(r, d);
    assert.equal(model().control, 'on');
    assert.equal(model().epoch, r.e);
    assert.equal(els.ctlNote.textContent.includes('lock'), false);
  }
  // A tap on Control while it is held gives it up, and the helper hears it.
  await outOfReach(r);
  p.said(r);
  els.dockControl.fire('click');
  assert.equal(model().control, 'off');
  assert.deepEqual(p.said(r).map((m) => m.y), ['ctl_end']);
  // A PC that then really locks ends it, with the note at the unlock.
  const locks = await controlOn();
  await outOfReach(locks);
  p.endGrant(locks, 'locked');
  assert.equal(model().control, 'off');
  assert.equal(els.ctlNote.textContent, '');
  says(locks, 'live', '');
  p.showFrame(locks);
  await settle();
  assert.equal(els.ctlNote.textContent, 'Control ended when the PC was locked.');
});

// ---- The stop key ----

test('stop_first and nostop say why control waits, in the words of the design, until it is on again', async () => {
  const words = {
    stop_first: "Control can't go on here yet: press Ctrl+Alt+Backspace once on this screen at the PC.",
    nostop: "Control can't go on here: the stop key can't be set on this screen.",
  };
  for (const [why, text] of Object.entries(words)) {
    const r = await controlOn();
    says(r, 'live', 'prompt');
    suspend(r, why);
    await settle();
    assert.equal(els.ctlNote.textContent, text);
    assert.equal(els.ctlFrame.hidden, false);
    await p.pass(r, 20_000);
    assert.equal(els.ctlNote.textContent, text);
    assert.equal(model().control, 'on', 'held, not given up');
    newEpoch(r);
    await settle();
    assert.equal(els.ctlNote.textContent, '');
    // A grant asked for on the lock screen waits the same way, longer than the page's own 5 s.
    says(r, 'live', 'lock');
    p.endGrant(r, 'locked');
    p.showFrame(r);
    await settle();
    els.control.fire('click');
    p.openInp(r);
    r.ctl.onmessage({ data: JSON.stringify({ y: 'grant', a: 2, g: 8, can: ['ptr', 'key', 'txt'] }) });
    r.ctl.onmessage({ data: controlText({ on: false, g: 8, r: why, keep: true }) });
    await p.pass(r, 20_000);
    assert.equal(els.ctlNote.textContent, text);
    assert.equal(model().control, 'asking');
    // The press at the PC.
    r.g = 8;
    r.e = 0;
    newEpoch(r);
    await settle();
    assert.equal(model().control, 'on');
    assert.equal(els.ctlNote.textContent, "You're in control.");
  }
});

test('a tap on Control refused for the stop key: the sentence, nothing retried, and the next tap asks at once', async () => {
  const words = {
    stop_first: "Control can't go on here yet: press Ctrl+Alt+Backspace once on this screen at the PC.",
    nostop: "Control can't go on here: the stop key can't be set on this screen.",
  };
  for (const [why, text] of Object.entries(words)) {
    await p.fresh();
    const r = await p.toControllable();
    says(r, 'live', 'lock');
    p.showFrame(r);
    await settle();
    p.said(r);
    const ask = () => {
      els.control.fire('click');
      const said = p.said(r);
      assert.deepEqual(said.map((m) => m.y), ['ctl_ask']);
      return said[0].a;
    };
    const refuse = (a, word) => r.ctl.onmessage({ data: ctlNoText(a, word) });
    refuse(ask(), why);
    assert.equal(model().control, 'off');
    assert.equal(els.ctlNote.textContent, text);
    assert.equal(els.control.ariaDisabled, 'false');
    // The next tap asks at once, and another refusal says its own.
    refuse(ask(), 'too_many');
    assert.equal(els.ctlNote.textContent, 'Too many tries. Wait a minute.');
    // Refused again, and left alone: nothing goes out by itself.
    refuse(ask(), why);
    assert.equal(els.ctlNote.textContent, text);
    await p.pass(r, 7000);
    assert.equal(els.ctlNote.textContent, text);
    assert.deepEqual(p.said(r).filter((m) => m.y.startsWith('ctl_')), []);
    // The screen changes: it goes.
    says(r, 'live', 'signin');
    await settle();
    assert.equal(els.ctlNote.textContent, '');
    // After the press at the PC the tap gets control on.
    refuse(ask(), why);
    p.grant(r, ask());
    await settle();
    assert.equal(model().control, 'on');
    assert.equal(els.ctlNote.textContent, "You're in control.");
  }
});

test('Ctrl+Alt+Del stays greyed on the three screens', async () => {
  assert.ok(tagOf('moreCad').includes('aria-disabled="true"'));
  const r = await controlOn();
  await goesTo(r, 'prompt');
  const from = r.gate.calls.length;
  els.moreCad.fire('click');
  await p.pass(r, 100);
  assert.equal(els.ctlNote.textContent, 'Ctrl+Alt+Del comes with stage 4.');
  assert.deepEqual(r.gate.calls.slice(from), []);
});

test('the keys of the key row and a tap on the picture work there as on the desktop', async () => {
  const r = await typing();
  await goesTo(r, 'prompt');
  const from = r.gate.calls.length;
  for (const at of [els.keyTab, els.keyRow, els.stage]) at.fire('pointerdown', { ...finger(300, 340, 5), target: els.keyTab });
  els.keyTab.fire('pointerup', { ...finger(300, 340, 5), target: els.keyTab });
  await p.pass(r, 100);
  assert.deepEqual(r.gate.calls.slice(from).map((c) => [c.call, c.code]), [['taps', INP_KEYS.Tab]]);
  assert.equal(focusedEl(), els.secret);
  keyboardTo(0);
});
