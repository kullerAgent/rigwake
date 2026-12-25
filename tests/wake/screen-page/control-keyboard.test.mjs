// The screen page with the phone's keyboard (stage 2, build step 3): the hidden box and Live, the
// key row with its repeat and its sticky modifiers, and the keyboard read from the visual viewport.
// The driver runs in Node on the stand-in browser of harness.mjs, and the test plays the helper
// (play.mjs), with the gate of tests/wake/screen-input/helper.mjs behind inp: what the PC would
// type is read from the stand-in helper's calls. Typing is replayed through the hidden box's own
// listeners, as keyboard A sent it in proof 2. Nothing listens on a port and nothing touches the
// network. The texts typed here are the test's own; no test line prints one.
// Run alone: node --test tests/wake/screen-page/control-keyboard.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  APP, VIEW, advance, browser, clock, down, finger, focusedEl, hide, keyboard, keyboardTo, load, move, moveTogether, seen, settle,
  typeOn, unhide, up, winListeners,
} from './harness.mjs';
import { player } from './play.mjs';
import { TRACE_TEXT, liveEvents, readTrace } from '../screen-input/trace.mjs';
import {
  FILLER, INP_KEYS, KEYBOARD_GONE_MS, KEYBOARD_LEAST, TYPED_START, readInp, tailOf, typedStep,
} from '../../../wake/app/screen-input.js';

browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic, driver, view } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const dev = () => globalThis.window.screenDev;
const html = readFileSync(new URL('screen.html', APP), 'utf8');
const tagOf = (id) => html.match(new RegExp(`<[a-z]+\\b[^>]*\\bid="${id}"[^>]*>`))?.[0] ?? '';

const NOTHING_HELD = { buttons: 0, keys: [] };
const model = () => driver.modelNow();
const zoomNow = () => els.picture.style.transform;

/** The events of packets, read as the helper reads them. */
const eventsOf = (packets) => packets.flatMap((bytes) => readInp(bytes, { epoch: 1, w: 1280, h: 720 }).reads?.events ?? []);
/** A key event as `code action`, a character key as `chr unit`, anything else by its kind. */
const shortOf = (e) => (e.kind === 'key' ? `key ${e.code} ${e.action}` : e.kind === 'chr' ? `chr ${e.unit}` : e.kind);

/** A live picture of 1280 x 720, fitted to the stage, control asked for and granted. */
async function controlOn() {
  keyboardTo(0);
  await p.fresh();
  const r = await p.toControllable();
  els.video.videoWidth = 1280;
  els.video.videoHeight = 720;
  els.video.fire('resize');
  els.control.fire('click');
  p.grant(r, 1);
  await settle();
  assert.equal(els.dock.hidden, false, 'control is on');
  return r;
}

/** Control on, and the keyboard opened with the dock's ⌨: the box has the focus. */
async function typing() {
  const r = await controlOn();
  els.dockKeys.fire('click');
  keyboardTo(150);
  await settle();
  assert.equal(focusedEl(), els.typed);
  return r;
}

/**
 * A finger on a key-row key: the key's own pointerdown, then the row's and the stage's, as the
 * browser bubbles it. Gives how many of them stopped its default.
 */
function keyDown(el, id = 5) {
  let stopped = 0;
  const ev = { ...finger(300, 340, id), target: el, preventDefault: () => { stopped += 1; } };
  for (const at of [el, els.keyRow, els.stage]) at.fire('pointerdown', ev);
  return stopped;
}

/** The finger lifts from the key, and the browser's click follows. */
function keyUp(el, id = 5) {
  const ev = { ...finger(300, 340, id), target: el };
  el.fire('pointerup', ev);
  els.stage.fire('pointerup', ev);
  el.fire('click', { detail: 1 });
}

/** A tap on a key-row key. */
function keyTap(el) {
  keyDown(el);
  stamp += 40;
  keyUp(el);
  stamp += 60;
}

const NAMES = Object.fromEntries(Object.entries(INP_KEYS).map(([name, code]) => [code, name]));

/**
 * What the PC typed, from the stand-in helper's calls: the text, Enter and Tab as their
 * characters, and the Backspaces, counted, those past the start of what it typed in `past`.
 */
function typedAtPc(calls) {
  const pc = { text: [], backs: 0, past: 0 };
  for (const c of calls) {
    if (c.call === 'text') pc.text.push(...c.text);
    else if (c.call === 'taps' && c.code === INP_KEYS.Enter) pc.text.push('\n');
    else if (c.call === 'taps' && c.code === INP_KEYS.Tab) pc.text.push('\t');
    else if (c.call === 'taps' && c.code === INP_KEYS.Backspace) {
      for (let i = 0; i < c.count; i += 1) {
        pc.backs += 1;
        if (pc.text.length > 0) pc.text.pop();
        else pc.past += 1;
      }
    }
  }
  return { text: pc.text.join(''), backs: pc.backs, past: pc.past };
}

/** The key taps the PC got, by name, each with its count. */
const tapsAtPc = (calls) => calls.filter((c) => c.call === 'taps').map((c) => `${NAMES[c.code]} ${c.count}`);

/** What typedStep alone makes of a Live step, as the PC would type it: screen-input.test.mjs's replay. */
function typedStepAlone(s) {
  let state = TYPED_START;
  const pc = { text: [], backs: 0, past: 0 };
  const back = (n) => {
    for (let i = 0; i < n; i += 1) {
      pc.backs += 1;
      if (pc.text.length > 0) pc.text.pop();
      else pc.past += 1;
    }
  };
  for (const { ev } of liveEvents(s)) {
    const r = typedStep(state, ev);
    state = r.state;
    for (const item of r.out) {
      if (item.type === 'text') {
        back(item.back);
        pc.text.push(...item.text);
      } else if (item.key === 'Backspace') back(item.count);
      else if (item.key === 'Enter') pc.text.push('\n');
      else if (item.key === 'Tab') pc.text.push('\t');
    }
  }
  return { text: pc.text.join(''), backs: pc.backs, past: pc.past };
}

const LIVE = readTrace(TRACE_TEXT).steps.filter((s) => s.mode === 'live');
const doneOf = (s) => s.events.find((e) => e.kind === 'done').value;

// ---- The hidden box ----

test('⌨ comes alive: it focuses the hidden box inside the tap, and blurs and focuses again when the keyboard is shut', async () => {
  assert.doesNotMatch(tagOf('dockKeys'), /\sdisabled[\s>]/, 'not greyed any more');
  assert.match(tagOf('typed'), /^<textarea\b/);
  for (const attr of ['autocapitalize="none"', 'autocomplete="off"', 'spellcheck="false"', 'enterkeyhint="enter"']) {
    assert.ok(tagOf('typed').includes(attr), attr);
  }
  await controlOn();
  assert.notEqual(focusedEl(), els.typed);
  els.dockKeys.fire('click');
  assert.equal(focusedEl(), els.typed, 'inside the tap');
  assert.equal(els.typed.value, FILLER, 'the box holds the filler alone');
  // Back shut the keyboard but left the focus: the tap blurs the box and focuses it again.
  const moves = [];
  els.typed.addEventListener('focusout', () => moves.push('blur'));
  els.typed.addEventListener('focusin', () => moves.push('focus'));
  els.dockKeys.fire('click');
  assert.deepEqual(moves, ['blur', 'focus']);
  // With the keyboard open, a tap leaves the box as it is.
  keyboardTo(150);
  moves.length = 0;
  els.dockKeys.fire('click');
  assert.equal(moves.includes('blur'), false);
  assert.equal(focusedEl(), els.typed);
  keyboardTo(0);
});

test('every Live step of keyboard A, through the page\'s own listeners, reaches the PC as typedStep makes it, and rebuilds the box', async () => {
  assert.equal(LIVE.length, 12);
  const r = await controlOn();
  const wait = (ms) => (ms >= 50 ? p.pass(r, Math.min(ms, 1000)) : settle());
  for (const s of LIVE) {
    keyboardTo(0);
    await p.pass(r, 100);
    assert.equal(els.typed.value, FILLER, `${s.id}: the box starts with the filler alone`);
    const from = r.gate.calls.length;
    await keyboard(s.id, { wait });
    await p.pass(r, 1000);
    const pc = typedAtPc(r.gate.calls.slice(from));
    assert.deepEqual(pc, typedStepAlone(s), `${s.id}: what the PC typed`);
    assert.equal(els.typed.value, doneOf(s), `${s.id}: the box as the trace left it`);
    assert.ok(pc.text.endsWith(tailOf(doneOf(s))), `${s.id}: the PC's text ends with the box's tail`);
    assert.deepEqual(r.gate.held(), NOTHING_HELD, `${s.id}: nothing held`);
  }
  keyboardTo(0);
});

test('"The quick brown fox 123 !?" typed key by key reaches the PC as that text', async () => {
  const r = await typing();
  const from = r.gate.calls.length;
  typeOn('The quick brown fox 123 !?');
  await p.pass(r, 600);
  const calls = r.gate.calls.slice(from);
  assert.deepEqual(typedAtPc(calls), { text: 'The quick brown fox 123 !?', backs: 0, past: 0 });
  assert.deepEqual(tapsAtPc(calls), [], 'no Backspace and no key');
  assert.equal(els.typed.value, `${FILLER}The quick brown fox 123 !?`, 'the box holds what the PC typed');
  keyboardTo(0);
});

test('a Backspace on a tail with text is left to the box and sends one; on an empty tail it is stopped and sent; Enter goes once', async () => {
  const r = await typing();
  typeOn('ab');
  await p.pass(r, 200);
  let from = r.gate.calls.length;
  // A real Backspace while the tail holds text: not stopped. The box loses the b, and that sends it.
  let stops = 0;
  const stop = () => { stops += 1; };
  const backspace = () => els.typed.fire('keydown', { key: 'Backspace', keyCode: 8, isComposing: false, timeStamp: stamp, preventDefault: stop });
  backspace();
  assert.equal(stops, 0);
  els.typed._value = `${FILLER}a`;
  els.typed.fire('input', { inputType: 'deleteContentBackward', isComposing: false });
  await p.pass(r, 200);
  assert.deepEqual(tapsAtPc(r.gate.calls.slice(from)), ['Backspace 1']);
  // The a goes the same way; then the tail is empty, and the key is stopped and sent.
  from = r.gate.calls.length;
  backspace();
  els.typed._value = FILLER;
  els.typed.fire('input', { inputType: 'deleteContentBackward', isComposing: false });
  assert.equal(stops, 0);
  backspace();
  assert.equal(stops, 1, 'on an empty tail it is stopped');
  await p.pass(r, 200);
  assert.deepEqual(tapsAtPc(r.gate.calls.slice(from)), ['Backspace 1', 'Backspace 1']);
  assert.equal(els.typed.value, FILLER);
  // Enter: a real key and its beforeinput 20 ms later are one press. Both stopped, sent once, the tail emptied.
  typeOn('ok');
  await p.pass(r, 200);
  from = r.gate.calls.length;
  stops = 0;
  els.typed.fire('keydown', { key: 'Enter', keyCode: 13, isComposing: false, timeStamp: stamp, preventDefault: stop });
  els.typed.fire('beforeinput', { inputType: 'insertLineBreak', data: null, isComposing: false, timeStamp: stamp + 20, preventDefault: stop });
  await p.pass(r, 200);
  assert.equal(stops, 2);
  assert.deepEqual(tapsAtPc(r.gate.calls.slice(from)), ['Enter 1']);
  assert.equal(els.typed.value, FILLER);
  keyboardTo(0);
});

test('a change that takes the filler and brings text sends one Backspace too many, as typedDiff has it today', async () => {
  // The plan's reading: left as it is, and pinned here. A keyboard that rewrites the whole box
  // takes the filler too, and the PC loses one character before the tail.
  const r = await typing();
  const from = r.gate.calls.length;
  typeOn('ab');
  await p.pass(r, 200);
  els.typed._value = 'xyz';
  els.typed.fire('input', { inputType: 'insertReplacementText', isComposing: false });
  await p.pass(r, 200);
  const calls = r.gate.calls.slice(from);
  assert.deepEqual(tapsAtPc(calls), ['Backspace 3']);
  assert.deepEqual(typedAtPc(calls), { text: 'xyz', backs: 3, past: 1 });
  assert.equal(els.typed.value, `${FILLER}xyz`, 'the filler is put back');
  keyboardTo(0);
});

test('a paste into the box is stopped and goes through the paste check; the caret is kept at the end', async () => {
  // Part D built the paste check: a short paste with no line break is typed at once, as text.
  // control-panel.test.mjs has the rest of the check.
  const r = await typing();
  typeOn('hi');
  await p.pass(r, 200);
  const from = r.gate.calls.length;
  const ticks = seen.vibrations;
  let stopped = false;
  els.typed.fire('beforeinput', { inputType: 'insertFromPaste', data: 'pasted', isComposing: false, timeStamp: stamp, preventDefault: () => { stopped = true; } });
  assert.equal(stopped, true);
  assert.equal(els.typed.value, FILLER, 'the tail is emptied');
  await p.pass(r, 200);
  assert.deepEqual(typedAtPc(r.gate.calls.slice(from)), { text: 'pasted', backs: 0, past: 0 }, 'typed at the PC as text');
  assert.equal(seen.vibrations, ticks, 'and no refused tick');
  // The keyboard's space bar slides the caret into the text: the page puts it back, and sends nothing.
  typeOn('abc');
  await p.pass(r, 200);
  const before = r.gate.calls.length;
  els.typed.setSelectionRange(2, 2);
  els.typed.fire('selectionchange');
  assert.deepEqual([els.typed.selectionStart, els.typed.selectionEnd], [4, 4]);
  await p.pass(r, 200);
  assert.deepEqual(r.gate.calls.slice(before), []);
  keyboardTo(0);
});

// ---- The key row ----

test('every key-row key has the design\'s label, and Shift, the arrows and ⋯ their spoken names', () => {
  const textOf = (id) => html.match(new RegExp(`id="${id}"[^>]*>([^<]*)<`))?.[1] ?? '';
  const row = ['keyEsc', 'keyTab', 'keyCtrl', 'keyAlt', 'keyShift', 'keyWin', 'keyLeft', 'keyUp', 'keyDown', 'keyRight', 'keyMore'];
  assert.deepEqual(row.map(textOf), ['Esc', 'Tab', 'Ctrl', 'Alt', '⇧', 'Win', '←', '↑', '↓', '→', '⋯']);
  const spoken = {
    keyShift: 'Shift', keyLeft: 'Left', keyUp: 'Up', keyDown: 'Down', keyRight: 'Right', keyMore: 'More keys', keyQuick: 'Quick keys',
  };
  // Quick is at the row's start, ⋯ at its end, both outside the part that scrolls.
  assert.ok(html.indexOf('id="keyRow"') < html.indexOf('id="keyQuick"') && html.indexOf('id="keyQuick"') < html.indexOf('class="key-keys"'));
  assert.ok(html.indexOf('id="keyRight"') < html.indexOf('id="keyMore"'));
  for (const [id, name] of Object.entries(spoken)) assert.ok(tagOf(id).includes(`aria-label="${name}"`), id);
  assert.match(tagOf('keyRow'), /\shidden[\s>]/, 'not shown before control is on');
});

test('Ctrl armed, then z: Ctrl down, the z key and Ctrl up in one packet, and Ctrl turns off', async () => {
  const r = await typing();
  const sent = r.inp.sent.length;
  keyTap(els.keyCtrl);
  assert.equal(model().mods, 'a---');
  assert.equal(els.keyCtrl.classList.contains('armed'), true, 'shown outlined');
  assert.equal(r.inp.sent.length, sent, 'an armed modifier is not down at the PC');
  typeOn('Z');
  const packets = r.inp.sent.slice(sent);
  assert.equal(packets.length, 1);
  assert.deepEqual(eventsOf(packets).map(shortOf), [`key ${INP_KEYS.ControlLeft} 1`, `chr ${'z'.charCodeAt(0)}`, `key ${INP_KEYS.ControlLeft} 0`]);
  assert.equal(model().mods, '----');
  assert.equal(els.keyCtrl.classList.contains('armed'), false);
  assert.equal(els.typed.value, FILLER, 'the box held a character the PC never typed: the tail is emptied');
  await p.pass(r, 200);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  keyboardTo(0);
});

test('a click with Ctrl armed is one use: Ctrl goes down before it and up after it', async () => {
  const r = await typing();
  await p.pass(r, 100);
  keyTap(els.keyCtrl);
  const from = r.gate.calls.length;
  down(400, 180, 1);
  stamp += 40;
  up(400, 180, 1);
  stamp += 600;
  await p.pass(r, 200);
  const calls = r.gate.calls.slice(from).filter((c) => c.call !== 'move');
  const named = calls.map((c) => (c.call === 'key' ? `${NAMES[c.code]} ${c.down}` : `${c.call} ${c.down}`));
  assert.deepEqual(named, ['ControlLeft true', 'button true', 'button false', 'ControlLeft false']);
  assert.equal(model().mods, '----');
  keyboardTo(0);
});

test('a scroll gesture with Ctrl armed is one use: Ctrl goes down before its first wheel and up after its last', async () => {
  const r = await typing();
  await p.pass(r, 100);
  keyTap(els.keyCtrl);
  const from = r.gate.calls.length;
  down(400, 150, 1);
  down(440, 150, 2);
  moveTogether([{ id: 1, from: [400, 150], to: [400, 100] }, { id: 2, from: [440, 150], to: [440, 100] }], 5, 40);
  assert.equal(model().mods, '----', 'used by the gesture');
  await p.pass(r, 100);
  assert.deepEqual(r.gate.held(), { buttons: 0, keys: [INP_KEYS.ControlLeft] }, 'down while the fingers scroll');
  stamp += 30;
  up(400, 100, 1);
  up(440, 100, 2);
  await p.pass(r, 300);
  const named = r.gate.calls.slice(from).filter((c) => c.call !== 'move')
    .map((c) => (c.call === 'key' ? `${NAMES[c.code]} ${c.down}` : c.call));
  assert.equal(named[0], 'ControlLeft true');
  assert.equal(named.at(-1), 'ControlLeft false');
  assert.ok(named.length > 3 && named.slice(1, -1).every((name) => name === 'wheel'), named.join(', '));
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  keyboardTo(0);
});

test('Ctrl locked while a drag holds it down stays down after the drop, until it is unlocked', async () => {
  const r = await typing();
  await p.pass(r, 100);
  keyTap(els.keyCtrl);
  // A long press with Ctrl armed: Ctrl goes down round the drag.
  stamp = clock.steady;
  down(400, 180, 1);
  await p.pass(r, 500);
  assert.deepEqual(r.gate.held(), { buttons: 1, keys: [INP_KEYS.ControlLeft] });
  assert.equal(model().mods, '----');
  // Locked on the key row during the drag.
  await lock(r, els.keyCtrl);
  assert.equal(model().mods, 'l---');
  stamp = clock.steady;
  up(400, 180, 1);
  await p.pass(r, 200);
  assert.deepEqual(r.gate.held(), { buttons: 0, keys: [INP_KEYS.ControlLeft] }, 'the drop lets go of the button, not of the lock');
  keyTap(els.keyCtrl);
  await p.pass(r, 100);
  assert.equal(model().mods, '----');
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  keyboardTo(0);
});

test('⇧ locked goes down at once and up at the unlock, with one tick; a Stalled moment keeps it', async () => {
  const r = await typing();
  await p.pass(r, 100);
  const buzzes = seen.buzzes.length;
  const sent = r.inp.sent.length;
  keyTap(els.keyShift);
  assert.equal(r.inp.sent.length, sent, 'armed: nothing at the PC yet');
  await p.pass(r, 100);
  keyTap(els.keyShift);
  assert.equal(model().mods, '--l-');
  assert.equal(els.keyShift.classList.contains('locked'), true, 'shown filled');
  assert.deepEqual(eventsOf(r.inp.sent.slice(sent)).map(shortOf), [`key ${INP_KEYS.ShiftLeft} 1`], 'down at once');
  assert.equal(seen.buzzes.length, buzzes + 1, 'one tick, for the lock');
  assert.equal(seen.buzzes.at(-1), 12);
  await p.pass(r, 100);
  assert.deepEqual(r.gate.held(), { buttons: 0, keys: [INP_KEYS.ShiftLeft] });
  // A Stalled moment: no frame for 800 ms. Held, but the lock stays, on the phone and at the PC.
  await p.pass(r, 800, { frames: false });
  assert.equal(view.controlOf(model(), clock.steady), 'held');
  assert.equal(model().mods, '--l-');
  assert.deepEqual(r.gate.held(), { buttons: 0, keys: [INP_KEYS.ShiftLeft] });
  p.showFrame(r);
  assert.equal(view.controlOf(model(), clock.steady), 'on');
  // A tap on a locked one turns it off: Shift goes up, with no tick.
  const before = r.inp.sent.length;
  keyTap(els.keyShift);
  assert.equal(model().mods, '----');
  assert.ok(eventsOf(r.inp.sent.slice(before)).map(shortOf).includes(`key ${INP_KEYS.ShiftLeft} 0`));
  await p.pass(r, 100);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  assert.equal(seen.buzzes.length, buzzes + 1);
  keyboardTo(0);
});

test('held, a tap on a locked modifier unlocks it and its key goes up; a tap that would arm one is refused with a tick', async () => {
  const r = await typing();
  await p.pass(r, 100);
  await lock(r, els.keyShift);
  assert.deepEqual(r.gate.held(), { buttons: 0, keys: [INP_KEYS.ShiftLeft] });
  await p.pass(r, 800, { frames: false });
  assert.equal(view.controlOf(model(), clock.steady), 'held');
  const buzzes = seen.buzzes.length;
  const sent = r.inp.sent.length;
  keyTap(els.keyShift);
  assert.equal(model().mods, '----', 'letting go is never refused');
  assert.equal(els.keyShift.classList.contains('locked'), false);
  assert.deepEqual(eventsOf(r.inp.sent.slice(sent)).map(shortOf), [`key ${INP_KEYS.ShiftLeft} 0`]);
  assert.equal(seen.buzzes.length, buzzes, 'no tick');
  await p.pass(r, 100, { frames: false });
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  // Arming is new input: refused while held.
  keyTap(els.keyAlt);
  assert.equal(model().mods, '----');
  assert.equal(seen.buzzes.length, buzzes + 1, 'the refused tick');
  p.showFrame(r);
  keyboardTo(0);
});

test('an arrow held repeats after 400 ms, every 50 ms, with nothing held between, and stops at the lift', async () => {
  const r = await typing();
  await p.pass(r, 100);
  const from = r.gate.calls.length;
  const lefts = () => r.gate.calls.slice(from).filter((c) => c.call === 'taps' && c.code === INP_KEYS.ArrowLeft).length;
  keyDown(els.keyLeft);
  p.answerInp(r);
  assert.equal(lefts(), 1, 'a tap when touched');
  await p.pass(r, 350);
  assert.equal(lefts(), 1);
  await p.pass(r, 50);
  assert.equal(lefts(), 2, 'at 400 ms');
  await p.pass(r, 100);
  assert.equal(lefts(), 4, 'then every 50 ms');
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  assert.equal(r.gate.calls.slice(from).some((c) => c.call === 'key'), false, 'only taps: no key is ever down');
  keyUp(els.keyLeft);
  await p.pass(r, 300);
  assert.equal(lefts(), 4, 'it stops at the lift');
  keyboardTo(0);
});

test('a key-row tap with a finger resting on the picture sends no click and doesn\'t end the stroke; the presses keep the keyboard', async () => {
  const r = await typing();
  await p.pass(r, 100);
  const from = r.gate.calls.length;
  down(400, 180, 1);
  stamp += 20;
  assert.ok(keyDown(els.keyEsc, 2) > 0, 'the key stops its press, so the box keeps the focus');
  stamp += 20;
  keyUp(els.keyEsc, 2);
  move(420, 180, 1); // past the slop: the stroke starts here
  stamp += 8;
  move(440, 180, 1);
  up(440, 180, 1);
  stamp += 600;
  await p.pass(r, 200);
  const calls = r.gate.calls.slice(from);
  assert.equal(calls.some((c) => c.call === 'button'), false, 'no click on the PC');
  assert.ok(calls.some((c) => c.call === 'move'), 'the stroke went on');
  assert.deepEqual(tapsAtPc(calls), ['Escape 1']);
  // Between the keys too, and on ⋯, which opens the panel and sends nothing.
  let stopped = 0;
  els.keyRow.fire('pointerdown', { preventDefault: () => { stopped += 1; } });
  assert.equal(stopped, 1);
  const sent = r.inp.sent.length;
  assert.ok(keyDown(els.keyMore) > 0);
  keyUp(els.keyMore);
  assert.equal(r.inp.sent.length, sent);
  // With control on, a press on the picture stops its default too: the keyboard stays open.
  stopped = 0;
  els.stage.fire('pointerdown', { ...finger(400, 180, 3), preventDefault: () => { stopped += 1; } });
  els.stage.fire('pointercancel', finger(400, 180, 3));
  assert.equal(stopped, 1);
  keyboardTo(0);
});

// ---- The tail ----

test('the tail is emptied after a click, a key-row key, the keyboard closing and control off', async () => {
  const r = await typing();
  typeOn('ab');
  assert.equal(els.typed.value, `${FILLER}ab`);
  down(400, 180, 1);
  stamp += 40;
  up(400, 180, 1);
  stamp += 600;
  assert.equal(els.typed.value, FILLER, 'a click');
  typeOn('cd');
  keyTap(els.keyTab);
  assert.equal(els.typed.value, FILLER, 'a key-row key');
  typeOn('ef');
  keyboardTo(0);
  assert.equal(els.typed.value, FILLER, 'the keyboard closing');
  els.dockKeys.fire('click');
  keyboardTo(150);
  typeOn('gh');
  await p.pass(r, 200);
  els.dockControl.fire('click');
  assert.equal(model().control, 'off');
  assert.equal(els.typed.value, FILLER, 'control off');
  assert.notEqual(focusedEl(), els.typed, 'the box lets the keyboard go');
  keyboardTo(0);
});

/**
 * A word composed on the hidden box, as keyboard A sends one: compositionstart; for each value of
 * the word a key with code 229, its beforeinput, the box's new value and its input; then
 * compositionend. A Backspace inside the word comes the same way, as a shorter value.
 */
function composeOn(values) {
  const fire = (type, ev = {}) => els.typed.fire(type, { timeStamp: stamp, preventDefault: () => {}, ...ev });
  fire('compositionstart', { data: '' });
  for (const value of values) {
    fire('keydown', { key: 'Unidentified', keyCode: 229, isComposing: true });
    fire('beforeinput', { inputType: 'insertCompositionText', data: null, isComposing: true });
    els.typed._value = `${FILLER}${value}`;
    els.typed.selectionStart = els.typed.value.length;
    els.typed.selectionEnd = els.typed.selectionStart;
    fire('input', { inputType: 'insertCompositionText', isComposing: true });
    stamp += 80;
  }
  fire('compositionend', { data: '' });
}

/** What the PC got: a character key as its character, with Shift when Shift was down; a tap by its name and count. */
const keysAtPc = (calls) => calls.filter((c) => c.call === 'char' || c.call === 'taps' || c.call === 'text').map((c) => {
  if (c.call === 'char') return `${String.fromCharCode(c.unit)}${c.shift ? ' with Shift' : ''}`;
  return c.call === 'taps' ? `${NAMES[c.code]} ${c.count}` : 'text';
});

/** Two taps on a key-row modifier 100 ms apart: it locks. */
async function lock(r, el) {
  keyTap(el);
  await p.pass(r, 100);
  keyTap(el);
  await p.pass(r, 100);
}

test('a word composed with ⇧ locked: the tail stays, so a Backspace in the word and the letter after it reach the PC; a refused character empties it', async () => {
  const r = await typing();
  await p.pass(r, 100);
  await lock(r, els.keyShift);
  assert.equal(model().mods, '--l-');
  const from = r.gate.calls.length;
  composeOn(['a', 'ab', 'a', 'ac', 'acd']);
  await p.pass(r, 300);
  assert.deepEqual(keysAtPc(r.gate.calls.slice(from)), ['a with Shift', 'b with Shift', 'Backspace 1', 'c with Shift', 'd with Shift']);
  assert.equal(els.typed.value, `${FILLER}acd`, 'one character in the box for each the PC typed');
  // A character the PC has no key for: refused, and the tail is emptied, since the box holds it.
  r.gate.lacks([0xe9]);
  typeOn('é');
  await p.pass(r, 200);
  assert.equal(r.gate.refused.nokey, 1);
  assert.equal(els.typed.value, FILLER);
  keyTap(els.keyShift);
  await p.pass(r, 100);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  keyboardTo(0);
});

test('a word composed with Ctrl locked: each letter a shortcut, no Backspace for the word, and a letter typed again in it still goes', async () => {
  const r = await typing();
  await p.pass(r, 100);
  await lock(r, els.keyCtrl);
  assert.equal(model().mods, 'l---');
  const from = r.gate.calls.length;
  composeOn(['a', 'ab', 'a', 'ac', 'acd']);
  await p.pass(r, 300);
  assert.deepEqual(keysAtPc(r.gate.calls.slice(from)), ['a', 'b', 'c', 'd'], 'the PC never typed the word, so no Backspace goes for it');
  assert.equal(els.typed.value, FILLER, 'the tail is emptied at the word\'s end');
  keyTap(els.keyCtrl);
  await p.pass(r, 100);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  keyboardTo(0);
});

// ---- The keyboard on the screen ----

test('the keyboard counts as open from 120 px shorter', async () => {
  assert.equal(KEYBOARD_LEAST, 120);
  await controlOn();
  els.dockKeys.fire('click');
  keyboardTo(119);
  assert.equal(model().keyboard, false);
  keyboardTo(120);
  assert.equal(model().keyboard, true);
  keyboardTo(119);
  assert.equal(model().keyboard, false);
  keyboardTo(0);
});

// Chrome on Android opens the keyboard at every tap, wherever it lands, while a text box has the
// focus: so the box keeps the focus only while the keyboard is open.

test('the keyboard shut by Back: after the wait no box has the focus, a tap on the picture leaves it so, and ⌨ focuses it again', async () => {
  await typing();
  keyboardTo(0);
  assert.equal(focusedEl(), els.typed, 'inside the wait');
  await advance(KEYBOARD_GONE_MS - 1);
  assert.equal(focusedEl(), els.typed, 'up to its end');
  await advance(1);
  assert.equal(focusedEl(), null, 'the box gave the focus up');
  down(400, 180, 1);
  stamp += 40;
  up(400, 180, 1);
  stamp += 600;
  await advance(100);
  assert.equal(focusedEl(), null, 'a tap on the picture finds no box to open the keyboard for');
  els.dockKeys.fire('click');
  assert.equal(focusedEl(), els.typed, 'inside the tap');
  keyboardTo(150);
  keyboardTo(0);
  await advance(KEYBOARD_GONE_MS);
});

test('a turn of the phone shuts the keyboard for a moment: the box keeps the focus', async () => {
  const r = await typing();
  keyboardTo(0);
  await p.pass(r, 150);
  keyboardTo(150);
  await p.pass(r, 1000);
  assert.equal(focusedEl(), els.typed);
  keyboardTo(0);
  await advance(KEYBOARD_GONE_MS);
});

test('⌨ inside the wait: the old wait does not take the new focus', async () => {
  const r = await typing();
  keyboardTo(0);
  await p.pass(r, 300);
  els.dockKeys.fire('click');
  await p.pass(r, 300);
  assert.equal(focusedEl(), els.typed, 'the keyboard still reads as shut, but it was asked for anew');
  keyboardTo(150);
  keyboardTo(0);
  await advance(KEYBOARD_GONE_MS);
});

test('the keyboard shut as the page goes to the background: back again, no box has the focus after the wait', async () => {
  await typing();
  keyboardTo(0);
  hide();
  await settle();
  unhide();
  await settle();
  assert.equal(focusedEl(), els.typed, 'inside the wait');
  await advance(KEYBOARD_GONE_MS);
  assert.equal(focusedEl(), null, 'the box gave the focus up');
});

// A box can hold the focus with the keyboard shut without the page having seen it shut. So a finger
// that lands on the picture then makes the box give the focus up, unless the keyboard may still be
// on its way: up after a tap on ⌨, or back up after a turn of the phone.

/** KEYBOARD_COMES_MS of screen-input.js, which screen-input.test.mjs pins. */
const COMES_MS = 1000;

/** A finger lands on the picture. Gives the box that has the focus right then; the finger lifts after. */
function focusAtTouch() {
  stamp = clock.steady;
  down(400, 180, 1);
  const at = focusedEl();
  stamp += 40;
  up(400, 180, 1);
  return at;
}

test('⌨ tapped and the keyboard never came: later than 1 s after it, a finger on the picture makes the box give the focus up', async () => {
  const r = await controlOn();
  els.dockKeys.fire('click');
  assert.equal(focusedEl(), els.typed);
  await p.pass(r, COMES_MS + 50);
  assert.equal(focusedEl(), els.typed, 'nothing takes it by itself');
  assert.equal(focusAtTouch(), null, 'the box gave the focus up');
  // ⌨ again gives the box the focus, and the keyboard its time.
  els.dockKeys.fire('click');
  assert.equal(focusAtTouch(), els.typed);
});

test('⌨ tapped less than 1 s ago: a finger on the picture leaves the focus, since the keyboard may be on its way up', async () => {
  const r = await controlOn();
  els.dockKeys.fire('click');
  await p.pass(r, COMES_MS - 50);
  assert.equal(focusAtTouch(), els.typed);
});

test('the keyboard is open: a finger on the picture leaves the focus where it is', async () => {
  const r = await typing();
  await p.pass(r, COMES_MS + 500);
  assert.equal(focusAtTouch(), els.typed);
  keyboardTo(0);
});

test('the keyboard shut a moment ago: a finger on the picture leaves the focus, and the wait still ends it', async () => {
  const r = await typing();
  await p.pass(r, COMES_MS + 500);
  keyboardTo(0);
  await advance(KEYBOARD_GONE_MS - 100);
  assert.equal(focusAtTouch(), els.typed, 'inside the wait');
  await advance(99);
  assert.equal(focusedEl(), els.typed, 'up to its end');
  await advance(1);
  assert.equal(focusedEl(), null, 'the box gave the focus up');
});

test('the browser gives the box the focus back while the keyboard is shut: the next finger on the picture takes it', async () => {
  const r = await typing();
  keyboardTo(0);
  await p.pass(r, COMES_MS + 500);
  assert.equal(focusedEl(), null);
  els.typed.focus();
  assert.equal(focusAtTouch(), null, 'the box gave the focus up');
});

test('the usable area leaves out the dock, the key row and the keyboard; upright, the dock gives way to the keyboard', async () => {
  const turn = (w, h) => {
    VIEW.w = w;
    VIEW.h = h;
    for (const fn of winListeners.resize ?? []) fn();
  };
  // The dock is 56 px and the key row 44, as the stylesheet makes them.
  Object.defineProperty(els.dock, 'offsetHeight', { value: 56, configurable: true });
  Object.defineProperty(els.dock, 'offsetWidth', { value: 56, configurable: true });
  Object.defineProperty(els.keyRow, 'offsetHeight', { value: 44, configurable: true });
  try {
    // Upright, 360 x 800: the picture is 360 x 202.5 at 0, 298.75.
    turn(360, 800);
    await controlOn();
    assert.deepEqual([els.dock.hidden, els.keyRow.hidden], [false, true], 'with the keyboard shut the key row is not there, upright too');
    // The area is 360 x 744 above the dock: the picture is centred in it.
    assert.equal(zoomNow(), 'translate(0px, -28px) scale(1)');
    els.dockKeys.fire('click');
    keyboardTo(300);
    assert.deepEqual([els.dock.hidden, els.keyRow.hidden], [true, false], 'the dock gives way to the keyboard');
    assert.equal(els.keyRow.style.bottom, '324px', 'the key row sits on the keyboard, the skirt\'s 24 px between them');
    // 800 - 300 - 24 - 44 = 432 px are left: the picture glides up into them.
    assert.equal(zoomNow(), 'translate(0px, -184px) scale(1)');
    assert.equal(els.picture.classList.contains('glide'), true);
    // The visual viewport's top moves 20 px down: its bottom edge is then 280 px above the layout's.
    keyboardTo(300, 20);
    assert.equal(els.keyRow.style.bottom, '304px');
    assert.equal(zoomNow(), 'translate(0px, -164px) scale(1)');
    keyboardTo(0);
    assert.deepEqual([els.dock.hidden, els.keyRow.hidden], [false, true], 'closing the keyboard brings the dock back and takes the key row');
    assert.equal(els.keyRow.style.bottom, '');
    assert.equal(zoomNow(), 'translate(0px, -28px) scale(1)');
    // The ⋯ panel brings the key row too, above the dock.
    els.dockMore.fire('click');
    assert.deepEqual([els.dock.hidden, els.keyRow.hidden, els.more.hidden], [false, false, false]);
    assert.equal(zoomNow(), 'translate(0px, -50px) scale(1)');
    els.dockMore.fire('click');
    assert.deepEqual([els.keyRow.hidden, els.more.hidden], [true, true]);
    // On its side the same: with the keyboard open, short of the dock, which stays.
    turn(800, 360);
    assert.deepEqual([els.dock.hidden, els.keyRow.hidden], [false, true]);
    els.dockKeys.fire('click');
    keyboardTo(150);
    assert.deepEqual([els.dock.hidden, els.keyRow.hidden], [false, false]);
    assert.equal(els.keyRow.style.bottom, '174px');
    keyboardTo(0);
    assert.equal(els.keyRow.hidden, true);
  } finally {
    delete els.dock.offsetHeight;
    delete els.dock.offsetWidth;
    delete els.keyRow.offsetHeight;
    turn(800, 360);
    keyboardTo(0);
  }
});

// ---- Development mode's record ----

test('the record keeps no typed text and no key name, and no packet with a key, a character or text', async () => {
  const r = await typing();
  await p.pass(r, 100);
  dev().record();
  typeOn('hush 42');
  keyTap(els.keyEsc);
  keyTap(els.keyCtrl);
  typeOn('z');
  // Once the PC has all of that, a click: its packets hold no key.
  await p.pass(r, 200);
  down(400, 180, 1);
  stamp += 40;
  up(400, 180, 1);
  stamp += 600;
  await p.pass(r, 300);
  const { input, packets } = dev().record();
  const items = input.flatMap((entry) => entry.items);
  assert.ok(items.length > 0);
  for (const item of items) {
    if (item.type === 'text' || item.type === 'paste') assert.match(item.text, /^·*$/, 'typed text as dots');
    if (item.type === 'chr') assert.equal(item.char, '·');
    if (item.type === 'key') assert.equal(Object.hasOwn(item, 'key'), false, 'no key name');
  }
  // The box hands over the z with Ctrl armed as text too: the driver makes it the chord.
  assert.equal(items.filter((item) => item.type === 'text').map((item) => item.text).join(''), '·'.repeat('hush 42z'.length));
  assert.ok(packets.length > 0, 'the click\'s packets are kept');
  for (const { hex } of packets) {
    const bytes = Uint8Array.from(hex.match(/../g).map((h) => parseInt(h, 16)));
    const reads = readInp(bytes, { epoch: 1, w: 1280, h: 720 }).reads;
    assert.ok(reads, 'a packet the reader takes');
    assert.deepEqual(reads.keys, [], 'no held key');
    assert.equal(reads.events.some((e) => e.kind === 'key' || e.kind === 'chr' || e.kind === 'txt'), false);
  }
  keyboardTo(0);
});
