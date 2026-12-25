// The screen page's ⋯ panel, Compose, the pastes and Lock PC (stage 2, build step 3): the panel's
// keys and shortcut chips, Paste from phone and a paste into the box through the paste check, the
// question dialog, Lock PC, Ctrl+Alt+Del's note, the Live | Compose switch and the Compose bar,
// Back with the panel's close watcher, and a character the PC has no key for. The driver runs in
// Node on the stand-in browser of harness.mjs, with a stand-in clipboard and CloseWatcher, and the
// test plays the helper (play.mjs), with the gate of tests/wake/screen-input/helper.mjs behind inp:
// what the PC would type is read from the stand-in helper's calls. Nothing listens on a port and
// nothing touches the network. The texts typed here are the test's own; no test line prints one.
// Run alone: node --test tests/wake/screen-page/control-panel.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { APP, advance, browser, clock, down, finger, focusedEl, keyboardTo, load, seen, settle, typeOn, up } from './harness.mjs';
import { controlText, player, stateText } from './play.mjs';
import { FILLER, INP_KEYS, KEYBOARD_GONE_MS, readInp } from '../../../wake/app/screen-input.js';

/** Chrome's CloseWatcher, as far as the page uses it: Android Back calls back() on the newest. */
const watchers = [];
class StandInWatcher {
  constructor() {
    this.destroyed = false;
    watchers.push(this);
  }
  destroy() { this.destroyed = true; }
  /** Back: the newest watcher that is still there closes, once. */
  back() {
    if (this.destroyed) return;
    this.destroyed = true;
    this.onclose?.({});
  }
}
const live = () => watchers.filter((w) => !w.destroyed);
/** Android Back, as Chrome gives it: to the newest watcher still there. */
const back = () => live().at(-1)?.back();

const nav = browser({ hostname: '127.0.0.1', search: '?dev' });
globalThis.CloseWatcher = StandInWatcher;
/** The phone's clipboard: its text, whether Chrome refuses to read it, and how often it was read. */
const clip = { text: '', refused: false, reads: 0 };
nav.clipboard = {
  readText() {
    clip.reads += 1;
    return clip.refused ? Promise.reject(new DOMException('Not allowed', 'NotAllowedError')) : Promise.resolve(clip.text);
  },
};

const page = await load();
const { els, logic, driver } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const html = readFileSync(new URL('screen.html', APP), 'utf8');
const tagOf = (id) => html.match(new RegExp(`<[a-z]+\\b[^>]*\\bid="${id}"[^>]*>`))?.[0] ?? '';
const textOf = (id) => html.match(new RegExp(`id="${id}"[^>]*>([^<]*)<`))?.[1] ?? '';

const NOTHING_HELD = { buttons: 0, keys: [] };
const model = () => driver.modelNow();
const NAMES = Object.fromEntries(Object.entries(INP_KEYS).map(([name, code]) => [code, name]));

/** The events of packets, read as the helper reads them. */
const eventsOf = (packets) => packets.flatMap((bytes) => readInp(bytes, { epoch: 1, w: 1280, h: 720 }).reads?.events ?? []);

/**
 * What the PC got, from the stand-in helper's calls: a key down or up as `Name down`, a tap by
 * its name (with its count past one), a character key as `chr c`, text as `text`.
 */
const pcGot = (calls) => calls.map((c) => {
  if (c.call === 'key') return `${NAMES[c.code]} ${c.down ? 'down' : 'up'}`;
  if (c.call === 'taps') return c.count > 1 ? `${NAMES[c.code]} x${c.count}` : NAMES[c.code];
  if (c.call === 'char') return `chr ${String.fromCharCode(c.unit)}`;
  return c.call;
});

/** What the PC typed: the text, with Enter as a line break; and how many Backspaces it got. */
function typedAtPc(calls) {
  let text = '';
  let backs = 0;
  for (const c of calls) {
    if (c.call === 'text') text += c.text;
    else if (c.call === 'taps' && c.code === INP_KEYS.Enter) text += '\n'.repeat(c.count);
    else if (c.call === 'taps' && c.code === INP_KEYS.Backspace) backs += c.count;
  }
  return { text, backs };
}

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
  p.said(r);
  return r;
}

/** Control on, and the keyboard opened with the dock's ⌨: the box has the focus. */
async function typing() {
  const r = await controlOn();
  els.dockKeys.fire('click');
  keyboardTo(150);
  await settle();
  assert.equal(focusedEl(), els.typed);
  await p.pass(r, 100);
  return r;
}

/** A tap on a key-row key: its press, the row's and the stage's, then the lift and the click. */
function keyTap(el, id = 5) {
  const press = { ...finger(300, 340, id), target: el };
  for (const at of [el, els.keyRow, els.stage]) at.fire('pointerdown', press);
  stamp += 40;
  el.fire('pointerup', { ...finger(300, 340, id), target: el });
  els.stage.fire('pointerup', { ...finger(300, 340, id), target: el });
  el.fire('click', { detail: 1 });
  stamp += 60;
}

/** A tap on a button of the panel or the Compose bar: the click, as the browser gives it. */
const click = (el) => el.fire('click', { detail: 1 });

/** ⋯ on the key row opens the panel. */
function openPanel() {
  keyTap(els.keyMore);
  assert.equal(els.more.hidden, false, 'the panel is open');
}

/** The refused ticks and every other buzz, counted from now. */
function ticks() {
  const from = seen.buzzes.length;
  return () => seen.buzzes.length - from;
}

// ---- The panel ----

test('the ⋯ panel has the design\'s own words, and is a sheet on the stage, not a modal dialog', () => {
  const panelKeys = ['F1', 'F2', 'F3', 'F4', 'F5', 'F6', 'F7', 'F8', 'F9', 'F10', 'F11', 'F12', 'Home', 'End', 'PgUp', 'PgDn', 'Ins', 'Del'];
  assert.deepEqual(panelKeys.map((k) => textOf(`more${k}`)), panelKeys);
  // Copy, Paste, Undo and Desktop are Quick's (control-quick.test.mjs).
  const chips = ['chipWinTab', 'chipWinShiftS', 'chipTask'];
  assert.deepEqual(chips.map(textOf), ['Win+Tab', 'Win+Shift+S', 'Task Manager']);
  assert.equal(textOf('moreFn'), 'F keys');
  assert.equal(textOf('morePaste'), 'Paste from phone');
  assert.deepEqual([textOf('typingLive'), textOf('typingCompose')], ['Live', 'Compose']);
  assert.equal(textOf('moreLock'), 'Lock PC');
  assert.equal(textOf('moreCad'), 'Ctrl+Alt+Del');
  assert.match(tagOf('moreCad'), /aria-disabled="true"/, 'greyed');
  // A modal would take the keyboard away.
  assert.match(tagOf('more'), /^<div\b/);
  assert.match(tagOf('more'), /\shidden[\s>]/);
  assert.ok(html.indexOf('id="more"') > html.indexOf('id="stage"') && html.indexOf('id="more"') < html.indexOf('id="scanner"'));
});

test('⋯ opens the panel with a close watcher made in the tap; Back closes the panel, then control', async () => {
  const r = await typing();
  assert.equal(live().length, 1, 'control\'s own watcher');
  const sent = r.inp.sent.length;
  openPanel();
  assert.equal(model().more, true);
  assert.equal(live().length, 2, 'the panel\'s watcher, made in the ⋯ tap');
  assert.equal(r.inp.sent.length, sent, 'opening it sends nothing');
  assert.equal(focusedEl(), els.typed, 'the keyboard stays open');
  back();
  assert.equal(els.more.hidden, true, 'Back closes the panel');
  assert.equal(model().control, 'on', 'and leaves control on');
  assert.deepEqual(p.said(r), [], 'no ctl_end');
  assert.equal(live().length, 1);
  openPanel();
  back();
  back();
  assert.equal(model().control, 'off', 'the next Back turns control off');
  assert.deepEqual(p.said(r), [{ y: 'ctl_end' }]);
  assert.equal(live().length, 0);
  keyboardTo(0);
});

test('a second ⋯, a suspension and control off close the panel, and its watcher goes with it', async () => {
  const r = await typing();
  openPanel();
  keyTap(els.keyMore);
  assert.equal(els.more.hidden, true, 'a second ⋯');
  assert.equal(live().length, 1);
  openPanel();
  // The helper suspends the grant: the panel closes with the keyboard.
  r.gate.suspend(clock.steady);
  r.ctl.onmessage({ data: controlText({ on: false, g: r.g, r: 'paused', keep: true }) });
  await settle();
  assert.equal(model().more, false);
  assert.equal(els.more.hidden, true);
  assert.equal(live().length, 1, 'control\'s watcher stays');
  // Control on again, the panel opened, then control off from the dock.
  r.gate.begin({ grant: r.g, epoch: 2, w: 1280, h: 720, can: { ptr: true, key: true, txt: true } }, clock.steady);
  r.ctl.onmessage({ data: controlText({ on: true, g: r.g, e: 2, r: 'resumed', keep: true }) });
  await settle();
  assert.equal(model().control, 'on');
  openPanel();
  assert.equal(live().length, 2);
  els.dockControl.fire('click');
  assert.equal(model().control, 'off');
  assert.equal(els.more.hidden, true);
  assert.equal(live().length, 0);
  keyboardTo(0);
});

test('a press anywhere on the panel keeps the keyboard open', async () => {
  await typing();
  openPanel();
  let stopped = 0;
  els.more.fire('pointerdown', { ...finger(300, 200, 6), target: els.moreF5, preventDefault: () => { stopped += 1; } });
  assert.equal(stopped, 1);
  keyboardTo(0);
});

test('F1 to F12 and Home to Del go as taps, with the modifiers armed or locked, and no tick', async () => {
  const r = await typing();
  openPanel();
  const tick = ticks();
  const KEYS = [
    ['F1', 'F1'], ['F2', 'F2'], ['F3', 'F3'], ['F4', 'F4'], ['F5', 'F5'], ['F6', 'F6'], ['F7', 'F7'], ['F8', 'F8'],
    ['F9', 'F9'], ['F10', 'F10'], ['F11', 'F11'], ['F12', 'F12'], ['Home', 'Home'], ['End', 'End'], ['PgUp', 'PageUp'],
    ['PgDn', 'PageDown'], ['Ins', 'Insert'], ['Del', 'Delete'],
  ];
  let from = r.gate.calls.length;
  for (const [id] of KEYS) click(els[`more${id}`]);
  await p.pass(r, 200);
  assert.deepEqual(pcGot(r.gate.calls.slice(from)), KEYS.map(([, name]) => name));
  assert.equal(tick(), 0, 'a panel key gives no tick');
  // Alt armed, then F4: Alt goes down round it, and turns off.
  keyTap(els.keyAlt);
  from = r.gate.calls.length;
  click(els.moreF4);
  await p.pass(r, 100);
  assert.deepEqual(pcGot(r.gate.calls.slice(from)), ['AltLeft down', 'F4', 'AltLeft up']);
  assert.equal(model().mods, '----');
  // Ctrl locked, then Home and End: Ctrl is down already, and stays down.
  keyTap(els.keyCtrl);
  keyTap(els.keyCtrl);
  assert.equal(model().mods, 'l---');
  await p.pass(r, 100);
  from = r.gate.calls.length;
  click(els.moreHome);
  click(els.moreEnd);
  await p.pass(r, 100);
  assert.deepEqual(pcGot(r.gate.calls.slice(from)), ['Home', 'End']);
  assert.equal(model().mods, 'l---');
  assert.deepEqual(r.gate.held(), { buttons: 0, keys: [INP_KEYS.ControlLeft] });
  assert.equal(els.more.hidden, false, 'the panel stays open');
  keyboardTo(0);
});

test('each chip sends exactly its chord, letters as character keys, with one tick; Quick and the panel stay open', async () => {
  const r = await typing();
  const QUICK_CHORDS = [
    [els.chipCopy, ['ControlLeft down', 'chr c', 'ControlLeft up']],
    [els.chipPaste, ['ControlLeft down', 'chr v', 'ControlLeft up']],
    [els.chipUndo, ['ControlLeft down', 'chr z', 'ControlLeft up']],
    [els.chipUndo, ['ControlLeft down', 'chr z', 'ControlLeft up']],
    [els.chipUndo, ['ControlLeft down', 'chr z', 'ControlLeft up']],
    [els.chipWinD, ['MetaLeft down', 'chr d', 'MetaLeft up']],
  ];
  const CHORDS = [
    [els.chipWinTab, ['MetaLeft down', 'Tab', 'MetaLeft up']],
    [els.chipWinShiftS, ['ShiftLeft down', 'MetaLeft down', 'chr s', 'MetaLeft up', 'ShiftLeft up']],
    [els.chipTask, ['ControlLeft down', 'ShiftLeft down', 'Escape', 'ShiftLeft up', 'ControlLeft up']],
  ];
  keyTap(els.keyQuick);
  assert.equal(els.quick.hidden, false, 'Quick is open');
  assert.equal(focusedEl(), els.typed, 'and the keyboard with it');
  for (const [chip, chord] of QUICK_CHORDS) {
    const from = r.gate.calls.length;
    const tick = ticks();
    click(chip);
    assert.equal(tick(), 1, `${chip.id}: one tick`);
    await p.pass(r, 100);
    assert.deepEqual(pcGot(r.gate.calls.slice(from)), chord, chip.id);
    assert.deepEqual(r.gate.held(), NOTHING_HELD, chip.id);
    assert.equal(els.quick.hidden, false, `${chip.id}: Quick stays open`);
  }
  openPanel();
  assert.equal(els.quick.hidden, true, 'the panel shuts Quick');
  for (const [chip, chord] of CHORDS) {
    const from = r.gate.calls.length;
    const tick = ticks();
    click(chip);
    assert.equal(tick(), 1, `${chip.id}: one tick`);
    assert.equal(seen.buzzes.at(-1), 12);
    await p.pass(r, 100);
    assert.deepEqual(pcGot(r.gate.calls.slice(from)), chord, chip.id);
    assert.deepEqual(r.gate.held(), NOTHING_HELD, chip.id);
    assert.equal(els.more.hidden, false, `${chip.id}: the panel stays open`);
  }
  keyboardTo(0);
});

test('a chip drops armed modifiers unused, and locked ones stay down through it', async () => {
  const r = await typing();
  openPanel();
  // Alt armed: Copy is Ctrl and c alone, and Alt turns off unused.
  keyTap(els.keyAlt);
  assert.equal(model().mods, '-a--');
  let from = r.gate.calls.length;
  click(els.chipCopy);
  await p.pass(r, 100);
  assert.deepEqual(pcGot(r.gate.calls.slice(from)), ['ControlLeft down', 'chr c', 'ControlLeft up']);
  assert.equal(model().mods, '----');
  // ⇧ locked: Task Manager is Ctrl down, Esc, Ctrl up, and Shift is down all along.
  keyTap(els.keyShift);
  keyTap(els.keyShift);
  assert.equal(model().mods, '--l-');
  await p.pass(r, 100);
  from = r.gate.calls.length;
  click(els.chipTask);
  await p.pass(r, 100);
  assert.deepEqual(pcGot(r.gate.calls.slice(from)), ['ControlLeft down', 'Escape', 'ControlLeft up']);
  assert.equal(model().mods, '--l-');
  assert.deepEqual(r.gate.held(), { buttons: 0, keys: [INP_KEYS.ShiftLeft] });
  keyboardTo(0);
});

test('Ctrl+Alt+Del shows its note for 4 s and sends nothing', async () => {
  const r = await typing();
  openPanel();
  const sent = r.inp.sent.length;
  click(els.moreCad);
  await settle();
  assert.equal(els.ctlNote.textContent, 'Ctrl+Alt+Del comes with stage 4.');
  assert.deepEqual(p.said(r), []);
  await p.pass(r, 4100);
  assert.equal(els.ctlNote.textContent, '');
  assert.deepEqual(eventsOf(r.inp.sent.slice(sent)), []);
  keyboardTo(0);
});

// ---- Paste from phone, and the question ----

test('the question is a small dialog of its own, off the stage', () => {
  assert.match(tagOf('ask'), /^<dialog\b/);
  assert.ok(html.indexOf('id="ask"') > html.indexOf('id="scanner"'));
  for (const id of ['askWords', 'askYes', 'askNo']) assert.ok(tagOf(id), id);
  assert.match(tagOf('askYes'), /^<button\b/);
  assert.match(tagOf('askNo'), /^<button\b/);
});

test('Paste from phone reads the clipboard inside the tap; refused, empty and too long each say so and send nothing', async () => {
  const r = await typing();
  openPanel();
  const from = r.gate.calls.length;
  const sent = r.inp.sent.length;
  // Chrome refuses.
  clip.refused = true;
  let reads = clip.reads;
  let tick = ticks();
  click(els.morePaste);
  assert.equal(clip.reads, reads + 1, 'read inside the tap');
  await settle();
  assert.equal(els.ctlNote.textContent, "Chrome didn't allow reading the clipboard.");
  assert.equal(tick(), 1, 'a paste refused ticks');
  await p.pass(r, 4100);
  assert.equal(els.ctlNote.textContent, '', 'for 4 s');
  // No text.
  clip.refused = false;
  clip.text = '';
  click(els.morePaste);
  await settle();
  assert.equal(els.ctlNote.textContent, "The phone's clipboard has no text.");
  await p.pass(r, 1000);
  // Over 10,000 characters.
  clip.text = 'w'.repeat(24_100);
  reads = clip.reads;
  tick = ticks();
  click(els.morePaste);
  assert.equal(clip.reads, reads + 1);
  await settle();
  assert.equal(els.ctlNote.textContent, 'Too much to type: 24,100 characters. The limit is 10,000.');
  assert.equal(tick(), 1);
  assert.equal(els.ask.open, false, 'nothing is asked');
  await p.pass(r, 500);
  assert.deepEqual(r.gate.calls.slice(from), [], 'nothing reached the PC');
  assert.equal(eventsOf(r.inp.sent.slice(sent)).some((e) => e.kind === 'txt'), false);
  keyboardTo(0);
});

test('Paste from phone: a short text with no line break is typed at once; a longer one, or one with line breaks, is asked about first', async () => {
  const r = await typing();
  openPanel();
  // 200 characters or fewer, no line break: typed at once, as text.
  clip.text = 'pasted from the phone';
  let from = r.gate.calls.length;
  click(els.morePaste);
  await p.pass(r, 200);
  assert.deepEqual(typedAtPc(r.gate.calls.slice(from)), { text: 'pasted from the phone', backs: 0 });
  assert.equal(els.ask.open, false);
  // Longer: the question first. Cancel types nothing.
  clip.text = 'a'.repeat(3412);
  from = r.gate.calls.length;
  click(els.morePaste);
  await settle();
  assert.equal(els.ask.open, true);
  assert.equal(els.askWords.textContent, "Type 3,412 characters from the phone's clipboard?");
  assert.deepEqual([els.askYes.textContent, els.askNo.textContent], ['Type it', 'Cancel']);
  assert.notEqual(focusedEl(), els.typed, 'the question closes the keyboard');
  click(els.askNo);
  await p.pass(r, 200);
  assert.equal(els.ask.open, false);
  assert.deepEqual(r.gate.calls.slice(from), [], 'Cancel types nothing');
  // Type it types it all, paced.
  click(els.morePaste);
  await settle();
  click(els.askYes);
  assert.equal(els.ask.open, false);
  await p.pass(r, 4000);
  assert.deepEqual(typedAtPc(r.gate.calls.slice(from)), { text: clip.text, backs: 0 });
  // Line breaks: asked even when short, and each goes as Enter.
  clip.text = 'one\ntwo\nthree';
  from = r.gate.calls.length;
  click(els.morePaste);
  await settle();
  assert.equal(els.askWords.textContent, "Type 13 characters from the phone's clipboard? It has 2 line breaks, and each is sent as Enter.");
  assert.deepEqual(r.gate.calls.slice(from), []);
  click(els.askYes);
  await p.pass(r, 300);
  assert.deepEqual(typedAtPc(r.gate.calls.slice(from)), { text: 'one\ntwo\nthree', backs: 0 });
  assert.deepEqual(pcGot(r.gate.calls.slice(from)), ['text', 'Enter', 'text', 'Enter', 'text']);
  keyboardTo(0);
});

test('a paste into the box takes the same check', async () => {
  const r = await typing();
  const paste = (text) => {
    let stopped = false;
    els.typed.fire('beforeinput', { inputType: 'insertFromPaste', data: text, isComposing: false, timeStamp: stamp, preventDefault: () => { stopped = true; } });
    assert.equal(stopped, true, 'stopped');
    assert.equal(els.typed.value, FILLER, 'the tail is emptied');
  };
  let from = r.gate.calls.length;
  paste('a short one');
  await p.pass(r, 200);
  assert.deepEqual(typedAtPc(r.gate.calls.slice(from)), { text: 'a short one', backs: 0 });
  from = r.gate.calls.length;
  paste('first\r\nsecond\nthird');
  await settle();
  assert.equal(els.askWords.textContent, "Type 19 characters from the phone's clipboard? It has 2 line breaks, and each is sent as Enter.");
  click(els.askYes);
  await p.pass(r, 300);
  assert.deepEqual(typedAtPc(r.gate.calls.slice(from)), { text: 'first\nsecond\nthird', backs: 0 });
  from = r.gate.calls.length;
  const tick = ticks();
  paste('x'.repeat(10_001));
  await settle();
  assert.equal(els.ctlNote.textContent, 'Too much to type: 10,001 characters. The limit is 10,000.');
  assert.equal(tick(), 1);
  await p.pass(r, 200);
  assert.deepEqual(r.gate.calls.slice(from), []);
  keyboardTo(0);
});

test('a question goes when control goes off under it, and its answer sends nothing', async () => {
  const r = await typing();
  openPanel();
  clip.text = 'b'.repeat(500);
  click(els.morePaste);
  await settle();
  assert.equal(els.ask.open, true);
  const from = r.gate.calls.length;
  els.dockControl.fire('click');
  assert.equal(model().control, 'off');
  assert.equal(els.ask.open, false, 'the question is closed as Cancel');
  click(els.askYes);
  await p.pass(r, 1000);
  assert.deepEqual(r.gate.calls.slice(from).filter((c) => c.call === 'text'), []);
  keyboardTo(0);
});

// ---- The PC ----

test('Lock PC asks first; Lock sends lock_pc and control ends; the note waits for the unlock', async () => {
  const r = await typing();
  openPanel();
  click(els.moreLock);
  await settle();
  assert.equal(els.ask.open, true);
  assert.equal(els.askWords.textContent, 'Lock the PC? You need its PIN or password to unlock it.');
  assert.deepEqual([els.askYes.textContent, els.askNo.textContent], ['Lock', 'Cancel']);
  assert.notEqual(focusedEl(), els.typed, 'the question closes the keyboard');
  assert.deepEqual(p.said(r), [], 'nothing before the answer');
  click(els.askNo);
  await settle();
  assert.equal(els.ask.open, false);
  assert.equal(model().control, 'on');
  assert.deepEqual(p.said(r), []);
  // Lock: lock_pc, never Win+L as keys; control ends with what was held let go, and one tick.
  const sent = r.inp.sent.length;
  const tick = ticks();
  click(els.moreLock);
  await settle();
  // The order on the two channels: release all goes before lock_pc, as before every ending.
  const order = [];
  for (const [name, channel] of [['ctl', r.ctl], ['inp', r.inp]]) {
    const send = channel.send.bind(channel);
    channel.send = (data) => {
      order.push(name);
      return send(data);
    };
  }
  click(els.askYes);
  await settle();
  assert.deepEqual(p.said(r), [{ y: 'lock_pc' }], 'lock_pc, and no ctl_end');
  assert.ok(order.indexOf('inp') >= 0 && order.indexOf('inp') < order.indexOf('ctl'), `release before lock_pc: ${order.join(', ')}`);
  assert.equal(model().control, 'off');
  assert.equal(els.dock.hidden, true);
  assert.equal(els.more.hidden, true);
  assert.equal(tick(), 1, 'control off ticks');
  const events = eventsOf(r.inp.sent.slice(sent));
  assert.ok(events.some((e) => e.kind === 'rel'), 'release all first');
  assert.equal(events.some((e) => e.kind === 'chr' || e.kind === 'key'), false);
  assert.equal(els.ctlNote.textContent, '', 'no note yet');
  // The development build only logs the lock: its grant ends, and the test pattern's lock on and
  // lock off shows the PC locked and unlocked. The note comes with the unlock.
  p.endGrant(r, 'lock_pc');
  r.ctl.onmessage({ data: stateText('locked') });
  await settle();
  assert.equal(els.ctlNote.textContent, '');
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  assert.equal(els.ctlNote.textContent, 'Control ended when the PC was locked.');
  keyboardTo(0);
});

/** Full access, build step 2: the helper read the PC still unlocked 2 s after Lock PC. */
const NOT_LOCKED = '{"y":"lock_pc","ok":false}';

test('Lock PC that did not lock: the note says so at once, lasts, and goes with the next change of state', async () => {
  const r = await typing();
  openPanel();
  click(els.moreLock);
  await settle();
  click(els.askYes);
  await settle();
  assert.deepEqual(p.said(r), [{ y: 'lock_pc' }]);
  p.endGrant(r, 'lock_pc');
  await p.pass(r, 2000);
  assert.equal(els.ctlNote.textContent, '', 'the note waits for the unlock, as at every lock');
  // Any other shape is dropped, as a message the page doesn't know is.
  for (const data of ['{"y":"lock_pc","ok":true}', '{"y":"lock_pc"}', '{"y":"lock_pc","ok":"false"}', '{"y":"lock_pc","ok":0}']) {
    r.ctl.onmessage({ data });
  }
  await settle();
  assert.equal(els.ctlNote.textContent, '');
  // The helper's word: the note at once, on the note line, with control still off.
  r.ctl.onmessage({ data: NOT_LOCKED });
  await settle();
  assert.equal(els.ctlNote.textContent, 'The PC did not lock.');
  assert.equal(model().control, 'off');
  assert.deepEqual(p.said(r), [], 'the page says nothing back');
  // It lasts while the PC stays as it was, said again or not.
  await p.pass(r, 10_000);
  r.ctl.onmessage({ data: stateText('live') });
  await settle();
  assert.equal(els.ctlNote.textContent, 'The PC did not lock.');
  // The next change of state takes it away, and the unlock after it brings no unlock note.
  r.ctl.onmessage({ data: stateText('locked') });
  await settle();
  assert.equal(els.ctlNote.textContent, '');
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  assert.equal(els.ctlNote.textContent, '');
  keyboardTo(0);
});

test('a word that the PC did not lock is taken once, and only after this page sent Lock PC', async () => {
  // Control on, and no Lock PC: the helper's word is dropped, and control stays on.
  const r = await typing();
  await p.pass(r, 5000);
  assert.equal(els.ctlNote.textContent, '');
  r.ctl.onmessage({ data: NOT_LOCKED });
  await settle();
  assert.equal(els.ctlNote.textContent, '');
  assert.equal(model().control, 'on');
  // Lock PC, then the word twice: the second is dropped.
  openPanel();
  click(els.moreLock);
  await settle();
  click(els.askYes);
  await settle();
  p.endGrant(r, 'lock_pc');
  r.ctl.onmessage({ data: NOT_LOCKED });
  await settle();
  assert.equal(els.ctlNote.textContent, 'The PC did not lock.');
  r.ctl.onmessage({ data: stateText('nosignal') });
  await settle();
  assert.equal(els.ctlNote.textContent, '');
  r.ctl.onmessage({ data: NOT_LOCKED });
  await settle();
  assert.equal(els.ctlNote.textContent, '', 'once');
  keyboardTo(0);
});

// ---- Compose ----

test('the Compose bar has the design\'s own words, and is on the stage', () => {
  assert.match(tagOf('composeBar'), /\shidden[\s>]/);
  assert.match(tagOf('composeLine'), /^<textarea\b/);
  assert.ok(tagOf('composeLine').includes('placeholder="Type here, then Enter"'));
  assert.deepEqual([textOf('composeSend'), textOf('composeEnter')], ['Send', 'Send ⏎']);
  const at = html.indexOf('id="composeBar"');
  assert.ok(at > html.indexOf('id="stage"') && at < html.indexOf('id="scanner"'));
});

test('a press on the Compose bar\'s buttons keeps the keyboard open; a press on the line is its own', async () => {
  await typing();
  openPanel();
  click(els.typingCompose);
  assert.equal(els.composeBar.hidden, false);
  let stopped = 0;
  const stop = () => { stopped += 1; };
  els.composeBar.fire('pointerdown', { ...finger(300, 300, 6), target: els.composeSend, preventDefault: stop });
  assert.equal(stopped, 1, 'a Compose button');
  stopped = 0;
  els.composeBar.fire('pointerdown', { ...finger(100, 300, 6), target: els.composeLine, preventDefault: stop });
  assert.equal(stopped, 0, 'a tap on the line moves its caret');
  click(els.typingLive);
  keyboardTo(0);
});

test('Compose: nothing goes before Send; Send sends the line, Send ⏎ the line and Enter; the keyboard\'s Enter is Send ⏎', async () => {
  const r = await typing();
  openPanel();
  click(els.typingCompose);
  assert.equal(model().typing, 'compose');
  assert.deepEqual([els.typingLive.ariaPressed, els.typingCompose.ariaPressed], ['false', 'true']);
  assert.equal(els.composeBar.hidden, false);
  assert.equal(focusedEl(), els.composeLine, 'the focus moves to the line');
  const line = (text) => {
    els.composeLine._value = text;
    els.composeLine.fire('input', { inputType: 'insertText', isComposing: false });
  };
  // The line is typed and corrected on the phone: nothing reaches the PC.
  const sent = r.inp.sent.length;
  let from = r.gate.calls.length;
  line('helo');
  line('hello');
  await p.pass(r, 200);
  assert.equal(r.inp.sent.length, sent, 'nothing before Send');
  click(els.composeSend);
  await p.pass(r, 200);
  assert.deepEqual(typedAtPc(r.gate.calls.slice(from)), { text: 'hello', backs: 0 });
  assert.equal(els.composeLine.value, '', 'the line is emptied');
  assert.equal(focusedEl(), els.composeLine);
  // Send ⏎: the line, then Enter.
  from = r.gate.calls.length;
  line('world');
  click(els.composeEnter);
  await p.pass(r, 200);
  assert.deepEqual(pcGot(r.gate.calls.slice(from)), ['text', 'Enter']);
  // The keyboard's Enter: a real key and its beforeinput 20 ms later are one press, both stopped.
  from = r.gate.calls.length;
  line('again');
  let stops = 0;
  const stop = () => { stops += 1; };
  els.composeLine.fire('keydown', { key: 'Enter', keyCode: 13, isComposing: false, timeStamp: stamp, preventDefault: stop });
  els.composeLine.fire('beforeinput', { inputType: 'insertLineBreak', data: null, isComposing: false, timeStamp: stamp + 20, preventDefault: stop });
  stamp += 100;
  await p.pass(r, 200);
  assert.equal(stops, 2);
  assert.deepEqual(typedAtPc(r.gate.calls.slice(from)), { text: 'again\n', backs: 0 });
  // An Enter that comes only as beforeinput sends too. An empty line with Enter sends just Enter;
  // an empty Send sends nothing.
  from = r.gate.calls.length;
  els.composeLine.fire('beforeinput', { inputType: 'insertParagraph', data: null, isComposing: false, timeStamp: stamp, preventDefault: stop });
  stamp += 300;
  click(els.composeEnter);
  click(els.composeSend);
  await p.pass(r, 200);
  assert.deepEqual(pcGot(r.gate.calls.slice(from)), ['Enter', 'Enter']);
  // The key row still acts on the PC, not on the line; and no Backspace ever went.
  line('kept');
  from = r.gate.calls.length;
  keyTap(els.keyTab);
  await p.pass(r, 100);
  assert.deepEqual(pcGot(r.gate.calls.slice(from)), ['Tab']);
  assert.equal(els.composeLine.value, 'kept');
  assert.equal(r.gate.calls.some((c) => c.code === INP_KEYS.Backspace), false);
  click(els.typingLive);
  assert.equal(els.composeBar.hidden, true);
  assert.equal(focusedEl(), els.typed, 'back to the hidden box');
  keyboardTo(0);
});

test('Compose: a line that can\'t go now stays on the line', async () => {
  const r = await typing();
  openPanel();
  click(els.typingCompose);
  els.composeLine._value = 'later';
  // A Stalled moment: control is held, and the line is refused with the tick.
  await p.pass(r, 800, { frames: false });
  const tick = ticks();
  const from = r.gate.calls.length;
  click(els.composeSend);
  assert.equal(tick(), 1);
  assert.equal(els.composeLine.value, 'later');
  p.showFrame(r);
  await p.pass(r, 200);
  assert.deepEqual(r.gate.calls.slice(from).filter((c) => c.call === 'text'), []);
  click(els.composeSend);
  await p.pass(r, 200);
  assert.deepEqual(typedAtPc(r.gate.calls.slice(from)), { text: 'later', backs: 0 });
  click(els.typingLive);
  keyboardTo(0);
});

test('Compose: a line with line breaks is asked about first, as a paste is; one over 10,000 is refused; a long one with none goes at once', async () => {
  const r = await typing();
  openPanel();
  click(els.typingCompose);
  // Pasted into the line: each line break would go as Enter, so Send asks first.
  els.composeLine._value = 'one\ntwo\nthree';
  let from = r.gate.calls.length;
  click(els.composeSend);
  await settle();
  assert.equal(els.ask.open, true);
  assert.equal(els.askWords.textContent, "Type 13 characters from the phone's clipboard? It has 2 line breaks, and each is sent as Enter.");
  assert.deepEqual([els.askYes.textContent, els.askNo.textContent], ['Type it', 'Cancel']);
  click(els.askNo);
  await p.pass(r, 200);
  assert.deepEqual(r.gate.calls.slice(from), [], 'Cancel types nothing');
  assert.equal(els.composeLine.value, 'one\ntwo\nthree', 'and the line stays');
  click(els.composeEnter);
  await settle();
  assert.equal(els.ask.open, true);
  click(els.askYes);
  await p.pass(r, 300);
  assert.deepEqual(typedAtPc(r.gate.calls.slice(from)), { text: 'one\ntwo\nthree\n', backs: 0 });
  assert.equal(els.composeLine.value, '', 'the line is emptied once it went');
  // Over 10,000 characters: refused, with its note and the tick, and the line stays.
  els.composeLine._value = 'w'.repeat(10_001);
  from = r.gate.calls.length;
  const tick = ticks();
  click(els.composeSend);
  await settle();
  assert.equal(els.ctlNote.textContent, 'Too much to type: 10,001 characters. The limit is 10,000.');
  assert.equal(tick(), 1);
  assert.equal(els.ask.open, false, 'nothing is asked');
  assert.equal(els.composeLine.value.length, 10_001);
  await p.pass(r, 200);
  assert.deepEqual(r.gate.calls.slice(from), [], 'nothing reached the PC');
  // Over 200 with no line break: the owner sees the line, so it goes at once.
  els.composeLine._value = 'v'.repeat(300);
  from = r.gate.calls.length;
  click(els.composeSend);
  assert.equal(els.ask.open, false);
  assert.equal(els.composeLine.value, '');
  await p.pass(r, 4000);
  assert.deepEqual(typedAtPc(r.gate.calls.slice(from)), { text: 'v'.repeat(300), backs: 0 });
  click(els.typingLive);
  keyboardTo(0);
});

test('Compose: while a modifier is armed or locked the focus is in the hidden box, and back on the line after', async () => {
  const r = await typing();
  openPanel();
  click(els.typingCompose);
  assert.equal(focusedEl(), els.composeLine);
  // Ctrl armed: the next character makes the chord, from the hidden box.
  keyTap(els.keyCtrl);
  assert.equal(focusedEl(), els.typed);
  const from = r.gate.calls.length;
  typeOn('z');
  assert.equal(model().mods, '----');
  assert.equal(focusedEl(), els.composeLine, 'no modifier left: back to the line');
  await p.pass(r, 200);
  assert.deepEqual(pcGot(r.gate.calls.slice(from)), ['ControlLeft down', 'chr z', 'ControlLeft up']);
  // ⇧ locked and unlocked.
  keyTap(els.keyShift);
  keyTap(els.keyShift);
  assert.equal(model().mods, '--l-');
  assert.equal(focusedEl(), els.typed);
  keyTap(els.keyShift);
  assert.equal(model().mods, '----');
  assert.equal(focusedEl(), els.composeLine);
  // ⌨ in Compose opens the keyboard on the line.
  keyboardTo(0);
  els.dockKeys.fire('click');
  assert.equal(focusedEl(), els.composeLine);
  click(els.typingLive);
  keyboardTo(0);
});

test('Compose: the keyboard shut by Back, the line gives the focus up after the wait and keeps its text; a press on the line ends the wait', async () => {
  const r = await typing();
  openPanel();
  click(els.typingCompose);
  els.composeLine._value = 'kept';
  els.composeLine.fire('input', { inputType: 'insertText', isComposing: false });
  keyboardTo(0);
  assert.equal(focusedEl(), els.composeLine, 'inside the wait');
  await advance(KEYBOARD_GONE_MS);
  assert.equal(focusedEl(), null, 'the line gave the focus up');
  assert.equal(els.composeLine.value, 'kept');
  // A press on the line inside the wait asks for the keyboard anew: the old wait does not take the focus.
  els.dockKeys.fire('click');
  keyboardTo(150);
  keyboardTo(0);
  await p.pass(r, 300);
  els.composeBar.fire('pointerdown', { ...finger(100, 300, 6), target: els.composeLine });
  await p.pass(r, 300);
  assert.equal(focusedEl(), els.composeLine);
  assert.equal(els.composeLine.value, 'kept');
  click(els.typingLive);
  keyboardTo(150);
  keyboardTo(0);
  await advance(KEYBOARD_GONE_MS);
});

test('Compose: the browser gives the line the focus back while the keyboard is shut: the next finger on the picture takes it, and the text stays', async () => {
  const r = await typing();
  openPanel();
  click(els.typingCompose);
  els.composeLine._value = 'kept';
  els.composeLine.fire('input', { inputType: 'insertText', isComposing: false });
  keyboardTo(0);
  await p.pass(r, 1500);
  assert.equal(focusedEl(), null);
  els.composeLine.focus();
  down(400, 180);
  assert.equal(focusedEl(), null, 'the line gave the focus up');
  up(400, 180);
  assert.equal(els.composeLine.value, 'kept');
  click(els.typingLive);
});

test('development mode\'s record keeps a chip, a paste and a Compose line as dots, with no key name', async () => {
  const r = await typing();
  const dev = globalThis.window.screenDev;
  dev.record();
  openPanel();
  click(els.chipUndo);
  clip.text = 'pasted words';
  click(els.morePaste);
  await p.pass(r, 200);
  click(els.typingCompose);
  els.composeLine._value = 'hush';
  click(els.composeEnter);
  await p.pass(r, 200);
  const items = dev.record().input.flatMap((entry) => entry.items);
  assert.ok(items.length > 0);
  for (const item of items) {
    if (item.type === 'text' || item.type === 'paste') assert.match(item.text, /^·*$/, 'typed text as dots');
    if (item.type === 'chr') assert.equal(item.char, '·');
    if (item.type === 'key') assert.equal(Object.hasOwn(item, 'key'), false, 'no key name');
  }
  assert.equal(items.filter((item) => item.type === 'text').map((item) => item.text).join(''), '·'.repeat('pasted wordshush'.length));
  click(els.typingLive);
  keyboardTo(0);
});

// ---- A character with no key ----

test('a character the PC has no key for shows its note, with the character, and the refused tick', async () => {
  const r = await typing();
  r.gate.lacks([0xe9]);
  keyTap(els.keyCtrl);
  const tick = ticks();
  const from = r.gate.calls.length;
  typeOn('é');
  await p.pass(r, 200);
  assert.equal(r.gate.refused.nokey, 1);
  assert.deepEqual(pcGot(r.gate.calls.slice(from)), ['ControlLeft down', 'ControlLeft up']);
  assert.equal(els.ctlNote.textContent, 'No key for "é" on the PC\'s keyboard.');
  assert.equal(tick(), 1);
  keyboardTo(0);
});
