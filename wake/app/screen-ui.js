// RigWake Screen UI: every element of the Screen view, and what the owner sees and touches.
// No network, no storage, no keys and no WebRTC: screen.js hands it what to show (the views
// screen-view.js's screenOf returns) and is told what was pressed. It keeps nothing of a
// session beyond what it needs to draw: the view on the page, the zoom, the pointer's shapes
// and the timer that fades the pill and the close button. With control on (stage 2) it also
// keeps the gesture sorter's state and the aim, the pointer the phone draws itself, and hands
// the driver lists of input in desktop px. With the keyboard (step 3) it keeps the hidden box the
// phone's keyboard types into and the key row, and reads the keyboard from the visual viewport.
// With the bond (step 4) it draws the 'pairing' card: the code line, Cancel, and the phone's
// question. Of the bond it sees the six digits of the code in the view and nothing else, and it
// keeps only whether the question on the card has had its answer. On Windows' own screens (full
// access, build step 3) it draws their label, and the phone's keyboard types into a password box
// that keeps nothing.
import {
  BAR_REACH, ENTER_JOIN_MS, FILLER, INP, KEYBOARD_COMES_MS, KEYBOARD_GONE_MS, KEYBOARD_LEAST, KEYBOARD_SKIRT,
  KEY_REPEAT_AFTER_MS, KEY_REPEAT_EVERY_MS, MODS_OFF, MOD_KEYS, PAD_START, SNAP_MS, SORT_START, TYPED_START, flingStep, padStep,
  secretStep, sortTouch, typedStep, wheelUnits,
} from './screen-input.js';
import { PAGE_BUILD } from './screen-logic.js';
import {
  GLIDE_OVER_PX, POINTER_LEAST, UNZOOMED, ZOOM_TAP, areaOf, clampView, doubleTap, fitBox, follow, panBy, pointerBox,
  reframe, toDesktop, toView, zoomAt,
} from './screen-view.js';

const $ = (id) => document.getElementById(id);

/** Every element the page draws on. */
export const els = {
  root: document.documentElement,
  card: $('card'), stage: $('stage'), scanner: $('scanner'),
  brand: $('brand'), title: $('title'), words: $('words'), detail: $('detail'),
  steps: $('steps'), dial: $('dial'), view: $('view'), pairMsg: $('pairMsg'),
  mainButton: $('mainButton'), scanButton: $('scanButton'), wakeLink: $('wakeLink'),
  picture: $('picture'), video: $('video'), pointer: $('pointer'),
  note: $('note'), stageWords: $('stageWords'), pill: $('pill'), pillText: $('pillText'), close: $('close'),
  hdrNote: $('hdrNote'), deskLabel: $('deskLabel'), unlock: $('unlock'), endLockNote: $('endLockNote'),
  scanVideo: $('scanVideo'), scanMsg: $('scanMsg'), scanCancel: $('scanCancel'),
  sheet: $('sheet'), sheetRows: $('sheetRows'), sheetClose: $('sheetClose'),
  panel: $('panel'), panelControl: $('panelControl'), announce: $('announce'),
  // The page's build, on the card and in the picture sheet.
  pageBuild: $('pageBuild'), sheetBuild: $('sheetBuild'),
  // Stage 2: the Control tool, the frame, the long press's dots, the note line with the stack it and
  // the lock line are in, and the dock.
  control: $('control'), ctlFrame: $('ctlFrame'), holdRing: $('holdRing'), ctlNote: $('ctlNote'), noteStack: $('noteStack'),
  dock: $('dock'), dockKeys: $('dockKeys'), modePad: $('modePad'), modeTouch: $('modeTouch'),
  dockQuick: $('dockQuick'), dockZoom: $('dockZoom'), dockMore: $('dockMore'),
  // With control on: the lit chip and the ✕, at the top right.
  topTools: $('topTools'), dockControl: $('dockControl'), dockClose: $('dockClose'),
  // Step 3: the hidden box and the key row; and full access's password box.
  typed: $('typed'), secret: $('secret'), keyRow: $('keyRow'), keyEsc: $('keyEsc'), keyTab: $('keyTab'), keyCtrl: $('keyCtrl'),
  keyAlt: $('keyAlt'), keyShift: $('keyShift'), keyWin: $('keyWin'), keyLeft: $('keyLeft'), keyUp: $('keyUp'),
  keyDown: $('keyDown'), keyRight: $('keyRight'), keyMore: $('keyMore'), keyQuick: $('keyQuick'),
  // The ⋯ panel: its keys, the F keys and the button that folds them, the shortcut chips, Paste from
  // phone, the Live | Compose switch, Lock PC and Ctrl+Alt+Del. Quick: the first four chips.
  quick: $('quick'), more: $('more'), moreFn: $('moreFn'), moreFnKeys: $('moreFnKeys'),
  moreF1: $('moreF1'), moreF2: $('moreF2'), moreF3: $('moreF3'), moreF4: $('moreF4'),
  moreF5: $('moreF5'), moreF6: $('moreF6'), moreF7: $('moreF7'), moreF8: $('moreF8'), moreF9: $('moreF9'),
  moreF10: $('moreF10'), moreF11: $('moreF11'), moreF12: $('moreF12'), moreHome: $('moreHome'), moreEnd: $('moreEnd'),
  morePgUp: $('morePgUp'), morePgDn: $('morePgDn'), moreIns: $('moreIns'), moreDel: $('moreDel'),
  chipCopy: $('chipCopy'), chipPaste: $('chipPaste'), chipUndo: $('chipUndo'), chipWinD: $('chipWinD'),
  chipWinTab: $('chipWinTab'), chipWinShiftS: $('chipWinShiftS'), chipTask: $('chipTask'),
  morePaste: $('morePaste'), typingLive: $('typingLive'), typingCompose: $('typingCompose'), moreLock: $('moreLock'),
  moreCad: $('moreCad'),
  // Stage 3, build step 2: the switch of the away modes, in the picture sheet (review: reached
  // with control off too).
  awayModes: $('awayModes'), modeSaver: $('modeSaver'), modeNormal: $('modeNormal'), modeFull: $('modeFull'),
  // The question dialog: its words and its two buttons.
  ask: $('ask'), askWords: $('askWords'), askYes: $('askYes'), askNo: $('askNo'),
  // Compose: the bar, its line and its two buttons.
  composeBar: $('composeBar'), composeLine: $('composeLine'), composeSend: $('composeSend'),
  composeEnter: $('composeEnter'),
  // Step 4, the bond's part of the card: the code line between the card's two lines, and the group
  // of its own buttons, Yes, finish and No for the phone's question, and Cancel. In the page they
  // are one column in that order, so No comes up where Cancel was and Yes, finish never does.
  bondCode: $('bondCode'), bond: $('bond'), bondNo: $('bondNo'), bondYes: $('bondYes'), bondCancel: $('bondCancel'),
  // Stage 3, build step 2: the away code's keypad on the stage, its dots, its note and its keys.
  keypad: $('keypad'), keypadDots: $('keypadDots'), keypadNote: $('keypadNote'), keypadKeys: $('keypadKeys'),
};

/** The key row's keys that go as a tap, with their key names. */
const ROW_TAPS = new Map([
  [els.keyEsc, 'Escape'], [els.keyTab, 'Tab'],
  [els.keyLeft, 'ArrowLeft'], [els.keyUp, 'ArrowUp'], [els.keyDown, 'ArrowDown'], [els.keyRight, 'ArrowRight'],
]);
/** The key row's sticky modifiers, with their key names, in the order of MOD_KEYS. */
const ROW_MODS = new Map([[els.keyCtrl, 'ControlLeft'], [els.keyAlt, 'AltLeft'], [els.keyShift, 'ShiftLeft'], [els.keyWin, 'MetaLeft']]);
/** The ⋯ panel's keys, with their key names: each goes as a tap, with the modifiers as they are. */
const MORE_KEYS = new Map([
  [els.moreF1, 'F1'], [els.moreF2, 'F2'], [els.moreF3, 'F3'], [els.moreF4, 'F4'], [els.moreF5, 'F5'], [els.moreF6, 'F6'],
  [els.moreF7, 'F7'], [els.moreF8, 'F8'], [els.moreF9, 'F9'], [els.moreF10, 'F10'], [els.moreF11, 'F11'], [els.moreF12, 'F12'],
  [els.moreHome, 'Home'], [els.moreEnd, 'End'], [els.morePgUp, 'PageUp'], [els.morePgDn, 'PageDown'],
  [els.moreIns, 'Insert'], [els.moreDel, 'Delete'],
]);
const chipChar = (char) => Object.freeze({ type: 'chr', char });
const chipKey = (key) => Object.freeze({ type: 'key', key, action: 'tap', count: 1 });
/**
 * The shortcut chips, each its own chord: the modifiers it holds, by key name, and its one use, a
 * letter as a character key, so Ctrl+Z works on any layout. The driver wraps the use (chordOf).
 */
const CHIPS = new Map([
  [els.chipCopy, { mods: ['ControlLeft'], use: chipChar('c') }],
  [els.chipPaste, { mods: ['ControlLeft'], use: chipChar('v') }],
  [els.chipUndo, { mods: ['ControlLeft'], use: chipChar('z') }],
  [els.chipWinD, { mods: ['MetaLeft'], use: chipChar('d') }],
  [els.chipWinTab, { mods: ['MetaLeft'], use: chipKey('Tab') }],
  [els.chipWinShiftS, { mods: ['ShiftLeft', 'MetaLeft'], use: chipChar('s') }],
  [els.chipTask, { mods: ['ControlLeft', 'ShiftLeft'], use: chipKey('Escape') }],
].map(([el, chip]) => [el, Object.freeze({ mods: Object.freeze(chip.mods), use: chip.use })]));
/**
 * The phone's keyboard as the visual viewport shows it: whether it is open, and the px of the
 * layout the keyboard takes at the bottom, the skirt with it, and those above the visual viewport.
 * See "The phone's keyboard".
 */
let keyboardNow = { open: false, bottom: 0, top: 0 };

/** The views drawn on the stage, where the picture is. Every other view is a card. */
const STAGE_VIEWS = ['asking', 'linking', 'live', 'stalled', 'resuming', 'locked', 'nosignal', 'code'];
/**
 * A card's title, in the display font. The view's own words go under it. 'pairing' is the card of
 * a bond's session (stage 2, "Finishing a pairing"): a card like the others, never a stage view.
 */
const TITLES = { unpaired: 'Pair', ready: 'Ready', ended: 'Ended', error: 'No picture', pairing: 'Finish pairing' };
/**
 * What the main button says. 'view' is the dial; every other kind is the plain button, Finish
 * pairing (an unbonded record's one tap, stage 2) among them.
 */
const BUTTONS = { view: 'View screen', again: 'View again', try: 'Try again', scan: 'Scan code', finish: 'Finish pairing' };
/** What is said for a view that has no words of its own. */
const SPOKEN = { ready: 'Ready.', live: 'The picture is live.' };
/** A title longer than this is set smaller, as the app's. */
const LONG_TITLE = 6;
/** Words over the stage longer than this are set smaller. */
const LONG_WORDS = 16;
/** The haptic tick, in ms. Android's guidance is 30 ms or less. */
const TICK_MS = 12;
/** The pill and the close button fade this long after the picture goes live, and after a tap. */
const FADE_MS = 3_000;
/** A finger may wander this far, in CSS px, and its touch is still a tap. */
const TAP_SLOP = 10;
/** A touch held longer than this is no tap. */
const TAP_MS = 500;
/** Two taps this close together, in ms and in CSS px, are a double-tap. */
const DOUBLE_MS = 300;
const DOUBLE_SLOP = 40;
/** Two fingers closer together than this, in CSS px, pan but don't zoom: the ratio would jump. */
const PINCH_LEAST = 12;
/** A mouse wheel's step, and a trackpad pinch's, as the power of e one unit of it zooms by. */
const WHEEL_STEP = 0.002;
const WHEEL_PINCH_STEP = 0.01;
/** How many pointer shapes are kept, the newest ones. */
const SHAPES_KEPT = 32;
/**
 * Stage 2: what is never a finger, beside a button: anywhere in the dock, the chip and the ✕ at
 * the top right, the key row, the ⋯ panel, Quick, the Compose bar or the question dialog. (The
 * bond's card is not on the stage, so it needs no entry.)
 */
const NO_FINGER = ['.dock', '.top-tools', '.key-row', '.more', '.quick', '.compose-bar', '.ask', '.keypad'];
/** A size read from the page, in px: 0 where it has none. */
const pxOf = (v) => (Number.isFinite(v) && v > 0 ? v : 0);

const onStage = (view) => Boolean(view) && STAGE_VIEWS.includes(view.name);
/** Control on or held (stage 2): the stage's fingers go to the gesture sorter, and the phone draws the pointer. */
const controlling = (view) => view?.control === 'on' || view?.control === 'held';

/** Writes a text only when it differs, so a redraw of the same thing touches nothing. */
function setText(el, text) {
  if (el.textContent !== text) el.textContent = text;
}

/** Restarts a one-shot CSS animation class. */
function play(el, className) {
  el.classList.remove(className);
  void el.offsetWidth;
  el.classList.add(className);
}

// Which build this page runs, written once: a page that was open during a deploy still says its own.
for (const el of [els.pageBuild, els.sheetBuild]) setText(el, `Page ${PAGE_BUILD}`);

// ---- Small things the driver asks for ----

/** Says a line to a screen reader. */
export function announce(text) {
  els.announce.textContent = text ?? '';
}

/**
 * One short haptic tick. Nothing happens where vibration isn't there or isn't allowed. Before the
 * first touch on the page Chrome blocks it and logs that, so it isn't asked for then.
 */
export function buzz() {
  if (navigator.userActivation?.hasBeenActive === false) return;
  try {
    navigator.vibrate?.(TICK_MS);
  } catch {
    // Not allowed here: carry on without it.
  }
}

/** The line above a card's buttons that says why a scan couldn't start. An empty text clears it. */
export function setPairMessage(text) {
  setText(els.pairMsg, text ?? '');
}

/** The line under the scanner's frame. */
export function setScanMessage(text) {
  setText(els.scanMsg, text ?? '');
}

/**
 * Stage 3, build step 1: the development build's new test commands, in the plan's words, and the
 * modes of the local stand-in for the PC's outside address. They are a row of their own, made here
 * when the panel is shown, so no page outside development mode holds them.
 */
export const AWAY_COMMANDS = Object.freeze([
  // Build step 2: the tray's switch and its ask window, the end time, the pass's time, "Still
  // there?" soon, and the lock's read. away on and code ok are no commands any more.
  'away ask', 'ask day', 'ask week', 'ask open', 'ask done', 'away off', 'away end', 'pass late', 'still soon',
  'lock read on', 'lock read off',
  'phone far', 'phone near', 'knock bad', 'form old', 'form new',
]);
export const OUTSIDE_BUTTONS = Object.freeze(['right', 'number', 'address', 'slow', 'status']);
/**
 * Build step 2: the page's own stand-ins, posted nowhere: the kind of network as Wi-Fi, as mobile
 * data, or as Chrome says it, and "the network changed".
 */
export const NETWORK_BUTTONS = Object.freeze(['wifi', 'mobile', 'real', 'changed']);

/** The row of stage 3's buttons, once the panel has been shown; null before. */
let awayRow = null;

/** A button of the panel's own kind: its text, and its command or mode in a data field. */
function panelButton(text, field, value) {
  const button = document.createElement('button');
  button.type = 'button';
  button.dataset[field] = value;
  button.textContent = text;
  return button;
}

/**
 * Makes stage 3's row, once: a button for each command, which is posted to the test channel as it
 * is (onTest), and one for each of the stand-in's modes, "outside <mode>", which sets that mode
 * (onOutsideMode).
 */
function addAwayRow() {
  if (awayRow) return;
  awayRow = document.createElement('div');
  awayRow.id = 'panelAway';
  awayRow.className = 'panel-keys';
  awayRow.append(
    ...AWAY_COMMANDS.map((command) => panelButton(command, 'command', command)),
    ...OUTSIDE_BUTTONS.map((mode) => panelButton(`outside ${mode}`, 'mode', mode)),
    ...NETWORK_BUTTONS.map((kind) => panelButton(`network ${kind}`, 'network', kind)),
  );
  awayRow.addEventListener('click', (e) => {
    const button = e.target?.closest?.('button');
    if (button?.dataset.network) press('onNetwork', button.dataset.network);
    else if (button?.dataset.mode) press('onOutsideMode', button.dataset.mode);
    else if (button?.dataset.command) press('onTest', button.dataset.command);
  });
  els.panel.append(awayRow);
}

/** Stage 3, build step 2: the picture sheet's buttons of the away modes, with the mode each asks for. */
const AWAY_MODE_BUTTONS = [[els.modeSaver, 'saver'], [els.modeNormal, 'normal'], [els.modeFull, 'full']];

/** The switch shows once the helper has said the mode in force, in an away session after the code. */
function drawAwayModes(view) {
  const mode = view?.awayMode ?? '';
  if (els.awayModes.hidden !== (mode === '')) els.awayModes.hidden = mode === '';
  for (const [el, m] of AWAY_MODE_BUTTONS) el.ariaPressed = m === mode ? 'true' : 'false';
}

/** The panel's stage 3 row, for the tests: null until the panel was shown. */
export const panelAway = () => awayRow;

/** Shows the test panel. Development mode only: nothing else ever shows it. */
export function showPanel() {
  addAwayRow();
  els.panel.hidden = false;
}

// ---- Showing a view ----

/** The fields of a view that this file draws. */
const FIELDS = [
  'name', 'text', 'detail', 'button', 'scan', 'wake', 'picture', 'dim', 'close', 'control', 'mode', 'frame', 'dock', 'canAsk',
  'ctlNote', 'ctlTone', 'keys', 'typing', 'mods', 'more', 'quick', 'keyboard', 'desk', 'deskLabel', 'code', 'bondStep',
  'keypad', 'keypadNote', 'awayMode', 'unlock', 'endLockNote', 'endLockMark',
];
/** The last view drawn, or null before the first. */
let shown = null;
/** True while the scanner covers the page. */
let scanning = false;

/** The card's main button as it is now: the big one on Ready, the plain one otherwise. */
const mainButton = () => (els.dial.hidden ? els.mainButton : els.view);

/** Puts the focus on something that is shown, without scrolling to it. */
function focusOn(el) {
  if (!el.hidden) el.focus({ preventScroll: true });
}

/**
 * The detail line a card draws under its words. Not paired lists the steps instead, which say
 * where the code is found, so its one-line path isn't drawn beside them.
 */
const cardDetail = (view) => (view.name === 'unpaired' ? '' : view.detail ?? '');

/** Sets hidden only when it differs, so a redraw of the same thing touches nothing. */
function setHidden(el, hidden) {
  if (el.hidden !== hidden) el.hidden = hidden;
}

// The bond's part of the card (stage 2, "Finishing a pairing"): the code line between the card's
// two lines, and the bond's own buttons. It shows in the 'pairing' view only, by the view's step.

/** The steps of the 'pairing' view with Cancel on the card: every step but the last two. */
const BOND_CANCEL_STEPS = ['', 'ask', 'code'];

/**
 * The code as the card and the PC's window show it: six digits in two groups of three, with
 * their leading zeros. '' for anything else: the line never shows half a code or other text.
 */
const codeShown = (code) => (typeof code === 'string' && /^[0-9]{6}$/.test(code) ? `${code.slice(0, 3)} ${code.slice(3)}` : '');

/**
 * What the bond's part shows for a view: { code, cancel, ask }. code is the code line's text, at
 * the 'code' step only ('' is no line); cancel says Cancel is there; ask says the phone's
 * question is up, at 'confirm', with No and Yes, finish (the question's words, with the code in
 * them, are the view's text).
 */
function bondOf(view) {
  const pairing = view?.name === 'pairing';
  return {
    code: pairing && view.bondStep === 'code' ? codeShown(view.code) : '',
    cancel: pairing && BOND_CANCEL_STEPS.includes(view.bondStep),
    ask: pairing && view.bondStep === 'confirm',
  };
}

/** True once the phone's question on the card has its answer: it takes one, and no second. */
let bondAnswered = false;

/** Draws the bond's part. A view that is not the bond's card leaves nothing of it, the code least of all. */
function drawBond(view, was) {
  const { code, cancel, ask } = bondOf(view);
  // A question that comes up is a new one, with its one answer still to give.
  if (ask && !bondOf(was).ask) bondAnswered = false;
  setText(els.bondCode, code);
  setHidden(els.bondCode, !code);
  setHidden(els.bondNo, !ask);
  setHidden(els.bondYes, !ask);
  setHidden(els.bondCancel, !cancel);
  setHidden(els.bond, !(cancel || ask));
}

/**
 * The owner's answer to the phone's question: Yes, finish or No. Only while the question is up,
 * and once: a second press, or a press on the other button, says nothing more.
 */
function answerBond(yes) {
  if (!bondOf(shown).ask || bondAnswered) return;
  bondAnswered = true;
  press('onBondAnswer', yes);
}

/** What a screen reader is told when a view comes up. The code is said between its two lines. */
function spoken(view) {
  const words = view.text || SPOKEN[view.name] || '';
  return onStage(view) ? words : [words, bondOf(view).code, cardDetail(view)].filter(Boolean).join(' ');
}

/**
 * A card: Not paired, Ready, Ended or Error, and the bond's own, 'pairing', whose words follow
 * its step and which has none of the main buttons (its own are drawBond's).
 */
function drawCard(view, was) {
  const title = TITLES[view.name] ?? '';
  setText(els.title, title);
  els.title.classList.toggle('long', title.length > LONG_TITLE);
  setText(els.words, view.text ?? '');
  els.words.hidden = !view.text;
  const detail = cardDetail(view);
  setText(els.detail, detail);
  els.detail.hidden = !detail;
  els.steps.hidden = view.name !== 'unpaired';
  const big = view.button === 'view';
  const label = BUTTONS[view.button] ?? '';
  els.dial.hidden = !big;
  setText(els.mainButton, label);
  els.mainButton.hidden = big || !label;
  els.scanButton.hidden = !view.scan;
  els.wakeLink.hidden = !view.wake;
  // What a scan said belongs to the card it was said on.
  if (!was || was.name !== view.name) setPairMessage('');
  // A card can hide the button that has the focus: Scan code, when a scan pairs the phone and
  // Ready puts its dial there. The focus goes to the button the card shows now.
  if (document.activeElement?.hidden) focusOn(mainButton());
  // The bond's card has no main button to take it: the focus is then on nothing. It is never put
  // on one of the bond's buttons, so a stray key press can't answer the phone's question.
  if (view.name === 'pairing' && document.activeElement?.hidden) document.activeElement.blur();
}

// ---- Stage 3, build step 2: the away code's keypad ----
// Ten buttons and a delete, made here: no input element, so no keyboard of the phone learns the
// code. The digits typed so far are the one thing of the code this file holds, for as long as
// they are being typed: the sixth hands the six to the driver (onCode) and they go from here at
// once, and so do they when the keypad goes. The dots show how many there are, never which.

/** The keypad's keys, in the order a phone's keypad has them: 1 to 9, then 0 and delete. */
export const KEYPAD_KEYS = Object.freeze(['1', '2', '3', '4', '5', '6', '7', '8', '9', '0', 'delete']);
/** How many digits the code has. */
const CODE_DIGITS = 6;

/** The digits typed so far, while the keypad is up; '' at every other time. */
let typedCode = '';

function addKeypadKeys() {
  els.keypadKeys.append(...KEYPAD_KEYS.map((key) => {
    const button = document.createElement('button');
    button.type = 'button';
    button.className = key === 'delete' ? 'keypad-key keypad-delete' : 'keypad-key';
    if (key === 'delete') {
      button.dataset.key = 'delete';
      button.textContent = '⌫';
      button.ariaLabel = 'Delete';
    } else {
      button.dataset.digit = key;
      button.textContent = key;
    }
    return button;
  }));
}
addKeypadKeys();

/** The dots: one filled for each digit typed, one open for each still to type. */
const dotsOf = (n) => '●'.repeat(n) + '○'.repeat(CODE_DIGITS - n);

/** Draws the keypad: shown at view.keypad 'on' or 'grey', its keys greyed at 'grey', its note. */
function drawKeypad(view) {
  const up = view.keypad === 'on' || view.keypad === 'grey';
  // A keypad that goes, or goes grey, takes the digits typed so far with it.
  if (view.keypad !== 'on') typedCode = '';
  setHidden(els.keypad, !up);
  const grey = view.keypad !== 'on';
  for (const button of els.keypadKeys.children) {
    if (button.disabled !== grey) button.disabled = grey;
  }
  setText(els.keypadNote, view.keypadNote ?? '');
  setText(els.keypadDots, up ? dotsOf(typedCode.length) : '');
}

/** A press on one of the keypad's keys. Only while it is up and not greyed. */
function keypadPress(key) {
  if (shown?.keypad !== 'on') return;
  if (key === 'delete') typedCode = typedCode.slice(0, -1);
  else if (/^[0-9]$/.test(key) && typedCode.length < CODE_DIGITS) typedCode += key;
  else return;
  buzz();
  if (typedCode.length < CODE_DIGITS) {
    setText(els.keypadDots, dotsOf(typedCode.length));
    return;
  }
  const code = typedCode;
  typedCode = '';
  setText(els.keypadDots, dotsOf(0));
  press('onCode', code);
}

els.keypadKeys.addEventListener('click', (e) => {
  const button = e.target?.closest?.('button');
  if (button) keypadPress(button.dataset.digit ?? button.dataset.key ?? '');
});
els.keypad.addEventListener('pointerdown', (e) => e.preventDefault());

/** The Locked view's Unlock: there at view.unlock 'on' or 'wait', greyed at 'wait'. */
function drawUnlock(view) {
  setHidden(els.unlock, !view.unlock);
  const grey = view.unlock === 'wait';
  if (Boolean(els.unlock.disabled) !== grey) els.unlock.disabled = grey;
}

els.unlock.addEventListener('click', () => {
  if (shown?.unlock === 'on') press('onUnlock');
});

/**
 * An away session that won't end with a lock: its line, there while the view has its words, and the
 * padlock at Control for as long as it holds. The stylesheet draws the padlock in the lit chip and
 * in the tool, with its hidden words, while the stage has the class.
 */
function drawEndLock(view) {
  setText(els.endLockNote, view.endLockNote ?? '');
  els.stage.classList.toggle('stays-open', Boolean(view.endLockMark));
}

/** The stage: the picture's place, the words over it, the pill and the close button. */
function drawStage(view, was) {
  const text = view.text ?? '';
  const changed = els.stageWords.textContent !== text;
  setText(els.stageWords, text);
  els.stageWords.classList.toggle('long', text.length > LONG_WORDS);
  els.note.hidden = !text;
  if (changed && text) play(els.stageWords, 'rise');
  els.stage.classList.toggle('seen', Boolean(view.picture));
  els.stage.classList.toggle('dim', Boolean(view.dim));
  els.close.hidden = !view.close;
  // Which of Windows' own screens is in the picture (full access).
  setText(els.deskLabel, view.deskLabel ?? '');
  setHidden(els.deskLabel, !view.deskLabel);
  // Over a live picture the pill and the close button fade; in every other state they stay, and
  // while control is on or held, when a tap is a click and can't be spent on waking them.
  if (view.name !== 'live' || controlling(view)) keepTools();
  else if (was?.name !== 'live' || controlling(was)) wakeTools();
  drawControl(view);
}

/**
 * Stage 2: the Control tool, the frame, the dock, the key row and the note line. The tool is shown
 * whenever a picture is seen and control isn't on or held, greyed where a tap can't ask (it still
 * says why); it pulses while the PC is asked. With control on or held the lit chip and the ✕ are in
 * its place and the close button's. The frame is amber while input goes to the PC and grey
 * while it is held. The dock's switch shows the mode; the key row's modifiers show armed
 * (outlined) or locked (filled).
 */
function drawControl(view) {
  const asking = view.control === 'asking';
  const tool = Boolean(view.picture) && !view.dock;
  if (els.control.hidden !== !tool) els.control.hidden = !tool;
  els.control.ariaDisabled = view.canAsk ? 'false' : 'true';
  els.control.classList.toggle('asking', asking);
  const frame = view.frame === 'on' || view.frame === 'held';
  if (els.ctlFrame.hidden !== !frame) els.ctlFrame.hidden = !frame;
  els.ctlFrame.classList.toggle('held', view.frame === 'held');
  // The lit chip and the ✕, also while the keyboard has the dock's place.
  setHidden(els.topTools, !view.dock);
  drawKeys(view);
  for (const el of [els.dockQuick, els.keyQuick]) el.ariaPressed = view.quick ? 'true' : 'false';
  for (const el of [els.dockMore, els.keyMore]) el.ariaPressed = view.more ? 'true' : 'false';
  const touchMode = view.mode === 'touch';
  els.modePad.ariaPressed = touchMode ? 'false' : 'true';
  els.modeTouch.ariaPressed = touchMode ? 'true' : 'false';
  const composing = view.typing === 'compose';
  els.typingLive.ariaPressed = composing ? 'false' : 'true';
  els.typingCompose.ariaPressed = composing ? 'true' : 'false';
  for (const [el, m] of ROW_MODS) {
    const state = typeof view.mods === 'string' ? view.mods[MOD_KEYS.indexOf(m)] : '-';
    el.classList.toggle('armed', state === 'a');
    el.classList.toggle('locked', state === 'l');
    el.ariaPressed = state === 'a' || state === 'l' ? 'true' : 'false';
  }
  // The light first, so the words never show with the last note's.
  const tone = view.ctlTone ?? '';
  if ((els.ctlNote.dataset.tone ?? '') !== tone) els.ctlNote.dataset.tone = tone;
  setText(els.ctlNote, view.ctlNote ?? '');
}

/** Sets one style of an element, only when it differs. */
function setStyle(el, name, value) {
  if ((el.style[name] ?? '') !== value) el.style[name] = value;
}

/** The same for a custom property, which is set by its name; '' takes it away. */
function setProp(el, name, value) {
  if (el.style.getPropertyValue(name) !== value) el.style.setProperty(name, value);
}

/** The Compose bar's height as last drawn, in px: what it lifts the key row by. */
let composeLift = 0;

/**
 * Whether the dock, the key row, the ⋯ panel, Quick and the Compose bar show, and where they are.
 * The dock, with control on or held, gives way to the keyboard while the phone is upright. The key
 * row shows with control on or held while the keyboard or the panel is open, whatever way up. The
 * panel is a sheet above the key row. Quick is a row above the dock or the key row, and on its side
 * with the keyboard shut a column left of the dock. In Compose the Compose bar shows upright always,
 * so ⌨ finds its line, and on its side with the key row. It lies under the key row and the rest, and
 * lifts them by its height. With the keyboard open the lowest of them sits on the keyboard, a skirt
 * above the visual viewport's bottom edge (KEYBOARD_SKIRT), and the stylesheet paints the skirt under
 * it. The notes sit above them all. Run again when the phone turns.
 */
function drawKeys(view = shown) {
  if (!view) return;
  const { w, h } = viewSize();
  const upright = h >= w;
  const open = Boolean(view.keyboard);
  const dock = Boolean(view.dock) && !(upright && open);
  const row = Boolean(view.keys) && (open || Boolean(view.more));
  const more = row && Boolean(view.more);
  const quick = Boolean(view.keys) && Boolean(view.quick);
  const compose = Boolean(view.keys) && (upright || row) && view.typing === 'compose';
  setHidden(els.dock, !dock);
  setHidden(els.keyRow, !row);
  setHidden(els.more, !more);
  setHidden(els.quick, !quick);
  setHidden(els.composeBar, !compose);
  // The panel always opens with the F keys folded.
  if (!more) foldFn(true);
  const kb = open && row ? keyboardNow.bottom : null;
  els.stage.classList.toggle('on-keyboard', kb !== null);
  setStyle(els.composeBar, 'bottom', kb === null ? '' : `${kb}px`);
  setStyle(els.keyRow, 'bottom', kb === null ? '' : `${kb}px`);
  // Quick: the key row's 44 px above the keyboard. The panel too, but the stylesheet adds that up: it
  // needs the same heights to keep the panel's top below Control and Close.
  setStyle(els.quick, 'bottom', kb === null ? '' : `calc(${kb}px + 2.75rem)`);
  setProp(els.more, '--keyboard', kb === null ? '' : `${kb}px`);
  // The notes: the key row's 44 px and a gap above the keyboard, and above the panel or Quick's row.
  setStyle(els.noteStack, 'bottom', kb === null ? '' : `calc(${kb}px + 3.25rem)`);
  composeLift = compose ? pxOf(els.composeBar.offsetHeight) : 0;
  const lift = composeLift > 0 ? `${composeLift}px` : '';
  setStyle(els.keyRow, 'marginBottom', lift);
  setProp(els.more, '--compose', lift);
  setStyle(els.quick, 'marginBottom', lift);
  const over = composeLift + (more ? pxOf(els.more.offsetHeight) : 0) + quickSize().bottom;
  setStyle(els.noteStack, 'marginBottom', over > 0 ? `${over}px` : '');
}

/**
 * What Quick covers as it is drawn now, { right, bottom } in px: a row's height, or a column's width
 * on its side with the keyboard shut (the stylesheet's rule too). Nothing while it is shut.
 */
function quickSize() {
  if (els.quick.hidden) return { right: 0, bottom: 0 };
  const { w, h } = viewSize();
  const column = h < w && els.keyRow.hidden;
  return column ? { right: pxOf(els.quick.offsetWidth), bottom: 0 } : { right: 0, bottom: pxOf(els.quick.offsetHeight) };
}

/** Folds F1 to F12 in the ⋯ panel in, or out. */
function foldFn(folded) {
  setHidden(els.moreFnKeys, folded);
  els.moreFn.ariaExpanded = folded ? 'false' : 'true';
}

/**
 * Draws a view from screen-view.js's screenOf: { name, text, detail, button, scan, wake,
 * picture, dim, close }, and stage 2's fields (FIELDS has them all). It is called on every clock
 * tick, so it does nothing at all when the view is the one already drawn. data-state on <html>
 * is the view's name. The 'pairing' view is a card: it never shows the stage, and nothing here
 * asks for full screen.
 */
export function show(view) {
  if (!view || (shown && FIELDS.every((field) => shown[field] === view[field]))) return;
  const was = shown;
  shown = Object.fromEntries(FIELDS.map((field) => [field, view[field]]));
  const stage = onStage(shown);
  const wasStage = onStage(was);
  els.root.dataset.state = shown.name;
  els.stage.hidden = !stage;
  els.card.hidden = stage || scanning;
  // The bond's part first: what it hides can have the focus, which the card then moves.
  drawBond(shown, was);
  // Stage 3: the keypad, drawn with every view, so one that goes takes its digits with it.
  drawKeypad(shown);
  drawAwayModes(shown);
  drawUnlock(shown);
  drawEndLock(shown);
  if (stage) drawStage(shown, was);
  else drawCard(shown, was);
  // The stage has a size only once it is shown: fit the picture's place into it.
  if (stage && !wasStage) fit();
  if (!stage && wasStage) leaveStage();
  // Between the card and the stage the focus goes along, so a key press lands on what is shown.
  if (was && stage !== wasStage) focusOn(stage ? els.close : mainButton());
  const changed = !was || was.name !== shown.name || was.text !== shown.text;
  // One of Windows' own screens that comes up is read out, after the view's words if they are new.
  const label = shown.deskLabel && shown.deskLabel !== was?.deskLabel ? shown.deskLabel : '';
  if (changed || label) announce([changed ? spoken(shown) : '', label].filter(Boolean).join(' '));
  if ((was?.desk ?? '') !== (shown.desk ?? '')) deskChanged();
  controlChanged(was, shown);
}

/** Leaving the stage closes the sheet and any question, and forgets the fade timer and any touch still down. */
function leaveStage() {
  closeSheet();
  answerAsk(false);
  keepTools();
  forgetTouches();
  clearSorter();
}

// ---- The scanner ----

/**
 * Shows the scanner over the page with the camera's stream, or leaves it with null. Returns a
 * promise that is kept once the camera's picture plays (at once for null), and never refused.
 */
export function showScanner(stream) {
  scanning = Boolean(stream);
  els.scanVideo.srcObject = stream ?? null;
  els.scanner.hidden = !scanning;
  els.card.hidden = scanning || !shown || onStage(shown);
  if (!scanning) {
    setScanMessage('');
    focusOn(mainButton());
    return Promise.resolve();
  }
  focusOn(els.scanCancel);
  return Promise.resolve(els.scanVideo.play()).catch(() => {});
}

/** The camera's <video>, for BarcodeDetector.detect. */
export function scanSource() {
  return els.scanVideo;
}

// ---- What was pressed ----

let handlers = {};

/**
 * Hands over what to call: { onMain(button), onScan(), onClose(), onScanCancel(), onPill(),
 * onTest(text) }. onMain gets the main button's kind as the view gave it ('view', 'again',
 * 'try', 'scan', or 'finish' for Finish pairing); onScan is the extra Scan code button beside it.
 * Stage 2 adds onControl() (the
 * tool and the lit chip), onMode(mode), onInput(list), onScrollEnd() (a scroll gesture ended),
 * onLead() and onFinger(step), the last for development mode's record; the keyboard adds onMod(m),
 * onKeyboard(open) and
 * onTypedNote(key); the ⋯ panel and Quick add onMore(open), onQuick(open), onChip(chip) (a chip's { mods, use }) and
 * onCtrlAltDel(). The bond adds onBondCancel() (Cancel on its card) and onBondAnswer(yes) (the
 * phone's question: true for Yes, finish, false for No; once a question), and the Test panel's
 * onBondReset() (its bond reset button; bond matches and bond no go to onTest). Stage 3 adds the
 * Test panel's onOutsideMode(mode), for the stand-in's modes; its new commands go to onTest. Its
 * build step 2 adds onCode(digits), the keypad's six digits as one text, onAwayMode(m) (the
 * picture sheet's Saver | Normal | Full) and the Test panel's onNetwork(kind). onUnlock() is the
 * Locked view's Unlock. Calling it again replaces the handlers; one that is left out is simply not
 * called.
 */
export function wire(given) {
  handlers = { ...given };
}

const press = (name, ...args) => handlers[name]?.(...args);

for (const button of [els.mainButton, els.view]) {
  button.addEventListener('click', () => {
    if (shown?.button) press('onMain', shown.button);
  });
}
els.scanButton.addEventListener('click', () => press('onScan'));
// The bond's Cancel, at the steps that have it and nowhere else.
els.bondCancel.addEventListener('click', () => {
  if (bondOf(shown).cancel) press('onBondCancel');
});
// The phone's question: its two answers.
els.bondYes.addEventListener('click', () => answerBond(true));
els.bondNo.addEventListener('click', () => answerBond(false));
els.close.addEventListener('click', () => press('onClose'));
els.scanCancel.addEventListener('click', () => press('onScanCancel'));
els.pill.addEventListener('click', () => press('onPill'));
// Stage 2: the Control tool and the lit chip ask or end control; the switch sets the mode; the ✕
// beside the chip is stage 1's close. The keyboard's button is in "The phone's keyboard" below.
els.control.addEventListener('click', () => press('onControl'));
els.dockControl.addEventListener('click', () => press('onControl'));
els.modePad.addEventListener('click', () => press('onMode', 'pad'));
els.modeTouch.addEventListener('click', () => press('onMode', 'touch'));
els.dockClose.addEventListener('click', () => press('onClose'));
els.dockZoom.addEventListener('click', () => zoomSwitch());
// Pressing one of these buttons never takes the focus from the hidden text box, nor closes the
// keyboard.
els.dock.addEventListener('pointerdown', (e) => e.preventDefault());
els.topTools.addEventListener('pointerdown', (e) => e.preventDefault());
els.keyRow.addEventListener('pointerdown', (e) => e.preventDefault());
for (const key of els.panel.querySelectorAll('button[data-test]')) {
  key.addEventListener('click', () => press('onTest', key.dataset.test));
}
// Stage 2's test commands, a row of their own: one listener for the row, the command from the
// button pressed. bond reset (step 4) is the driver's own to carry out, since the page's record
// changes in the same click: it has its own handler and is never handed over as a text to post.
els.panelControl.addEventListener('click', (e) => {
  const command = e.target.closest('button')?.dataset.command;
  if (command === 'bond reset') press('onBondReset');
  else if (command) press('onTest', command);
});

// ---- The picture: its source, its fit and its zoom ----
//
// The picture element has the box fitBox gives and carries the zoom as a transform from its
// top left corner. The video and the pointer layer are both inside it.

/** The zoom and pan, as screen-view.js's maths keeps them. */
let zoom = { ...UNZOOMED };
/** Where the unzoomed picture lies on the stage, or null while the video has no size. */
let box = null;
/** The video's size at the last fit. */
let fitted = { w: 0, h: 0 };
/** The stage's size, the box and the usable area the view was last fitted to, for a turn. */
let framed = null;

const viewSize = () => ({ w: els.stage.clientWidth, h: els.stage.clientHeight });

/** Starts a video that has a source. A refusal is Chrome's to make, and is left at that. */
function start(video) {
  Promise.resolve(video.play()).catch(() => {});
}

function applyZoom() {
  els.picture.style.transform = `translate(${zoom.x}px, ${zoom.y}px) scale(${zoom.z})`;
  // The dock's ⤢ says what it will do, for a screen reader.
  els.dockZoom.ariaLabel = zoom.z > 1 ? 'Whole desktop' : 'Zoom in';
}

/**
 * The dock's ⤢: between the whole desktop and 2x, with stage 1's glide. Pad zooms around the
 * pointer, Touch around the usable area's middle, each point staying where it is seen. Nothing goes
 * to the PC.
 */
function zoomSwitch() {
  if (!shown?.picture || !box) return;
  const view = viewSize();
  const area = usable();
  const space = area ?? { x: 0, y: 0, ...view };
  const middle = { x: space.x + space.w / 2, y: space.y + space.h / 2 };
  const at = (shown.mode === 'touch' ? null : pointerSeen(zoom)) ?? middle;
  // The whole desktop may sit off 0, 0 in the area, so 2x is made from the view as it is.
  setZoom(zoom.z > 1 ? doubleTap(zoom, at, view, box, area) : zoomAt(zoom, ZOOM_TAP, at, view, box, area), true);
  drawPointer();
}

/** Changes the zoom and pan. With `glide` the picture eases there instead of jumping. */
function setZoom(next, glide = false) {
  if (next.z === zoom.z && next.x === zoom.x && next.y === zoom.y) return;
  zoom = next;
  els.picture.classList.toggle('glide', glide);
  applyZoom();
}

/**
 * Fits the picture whole into the stage, from the video's own size, and clamps a zoom that no
 * longer fits. Run again whenever the video's size or the stage's changes.
 */
function fit() {
  // A turn decides where the dock and the key row are, and so what is left of the stage.
  drawKeys();
  const view = viewSize();
  // A new size of the video alone doesn't end the wait for the room Quick left (quickCovers).
  const sameStage = framed?.view.w === view.w && framed?.view.h === view.h;
  if (!areaWaits || !sameStage) quickCovers = quickSize();
  fitted ={ w: els.video.videoWidth, h: els.video.videoHeight };
  const whole = fitBox(view, fitted);
  box = whole.w > 0 && whole.h > 0 ? whole : null;
  // Until the first frame's size is known the picture element takes the whole stage, unseen,
  // so that Chrome has a laid-out video to play into.
  const at = box ?? { x: 0, y: 0, w: view.w, h: view.h };
  const { style } = els.picture;
  style.left = `${at.x}px`;
  style.top = `${at.y}px`;
  style.width = `${at.w}px`;
  style.height = `${at.h}px`;
  els.picture.classList.remove('glide');
  const area = usable();
  // A new size of the stage while control is on or held: the phone turned. The zoom and the desktop
  // point at the usable area's middle are kept, and Pad follows the pointer. Otherwise the clamp.
  const turned = controlling(shown) && box && framed?.box && (framed.view.w !== view.w || framed.view.h !== view.h);
  if (turned) {
    zoom = reframe(zoom, framed.area, framed.box, area ?? { x: 0, y: 0, ...view }, box);
    const seenAt = area && shown.mode !== 'touch' ? pointerSeen(zoom) : null;
    if (seenAt) zoom = follow(zoom, seenAt, area, box);
  } else {
    zoom = clampView(zoom, view, at, area);
  }
  framed = { view, box, area: area ?? { x: 0, y: 0, ...view } };
  applyZoom();
  drawPointer();
}

// The size is 0 x 0 until the first frame's size is known, and it changes with the PC's display mode.
els.video.addEventListener('resize', fit);
window.addEventListener('resize', fit);
els.picture.addEventListener('transitionend', (e) => {
  if (e.target === els.picture && e.propertyName === 'transform') els.picture.classList.remove('glide');
});
// A page that comes back to the front can find its video paused: start it again.
document.addEventListener('visibilitychange', () => {
  if (!document.hidden && els.video.srcObject && els.video.paused) start(els.video);
});

/**
 * The video's source: the link's stream, or null to let it go. Null also forgets the zoom, the
 * pointer with its shapes, the desktop's size, the pill's text and the HDR note, and for
 * control (stage 2) the aim, the sorter's state and the hidden box, so the next session starts
 * clean.
 */
export function setPicture(stream) {
  const source = stream ?? null;
  if (els.video.srcObject !== source) els.video.srcObject = source;
  if (source) {
    // The autoplay attribute would do, but Chrome may hold back a video it can't see yet.
    start(els.video);
  } else {
    zoom = { ...UNZOOMED };
    shapes.clear();
    pointerAt = null;
    desktop = null;
    lastTap = null;
    clearSorter();
    forgetBox();
    aim = null;
    leading = false;
    pad = PAD_START;
    carry = NO_CARRY;
    setPill('');
    setHdrNote(false);
  }
  fit();
}

/**
 * Calls callback(now, metadata) for every frame Chrome shows, as requestVideoFrameCallback
 * hands them over. This is the only source of "a frame was shown": nothing here fires from
 * loadeddata, playing or a track event. Returns a function that stops it.
 */
export function onFrames(callback) {
  if (typeof els.video.requestVideoFrameCallback !== 'function') return () => {};
  let on = true;
  let handle = 0;
  const frame = (now, metadata) => {
    if (!on) return;
    handle = els.video.requestVideoFrameCallback(frame);
    // A frame of a new size can be shown before its resize event is heard: fit first.
    if (els.video.videoWidth !== fitted.w || els.video.videoHeight !== fitted.h) fit();
    callback(now, metadata);
  };
  handle = els.video.requestVideoFrameCallback(frame);
  return () => {
    on = false;
    els.video.cancelVideoFrameCallback?.(handle);
  };
}

// ---- Gestures on the stage ----
//
// Two fingers pinch around their midpoint and pan as it moves. One finger pans a zoomed
// picture. Two quick taps at one place switch between the whole desktop and 2x there. One tap
// brings the pill and the close button back.
// Stage 2: while control is on or held, each listener's routing line sends the event to the
// sorter's path instead (see "The sorter's path" below), and stage 1's code doesn't run.

/** The fingers that are down on the stage: pointerId -> { x, y } in viewport CSS px. */
const fingers = new Map();
/** The touch in progress, from its first finger down to its last finger up: { x, y, at, tap }. */
let touch = null;
/** The first two fingers at the last move: their distance apart and their midpoint { d, x, y }. */
let pinch = null;
/** The last single tap, waiting for a second one: { x, y, at }. */
let lastTap = null;

function pinchNow() {
  const [a, b] = [...fingers.values()];
  return { d: Math.hypot(a.x - b.x, a.y - b.y), x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
}

function forgetTouches() {
  fingers.clear();
  touch = null;
  pinch = null;
  lastTap = null;
}

function fingerDown(e) {
  // The pill and the close button take their own presses. A mouse counts by its main button.
  // Stage 2: so does anywhere in the dock and the key row, between their buttons too.
  const noFinger = NO_FINGER.some((selector) => e.target.closest(selector));
  if (e.target.closest('button') || noFinger || (e.pointerType === 'mouse' && e.button !== 0)) return;
  if (controlling(shown)) {
    // A press on the picture never takes the focus from the hidden box while the keyboard is open:
    // the keyboard stays. While it is shut the focus goes, or this very tap would open it.
    e.preventDefault();
    if (keyboardStaysShut()) letKeyboardGo();
    sortDown(e);
    // The next finger on the picture closes Quick. The touch is taken first and goes on as ever.
    if (shown.quick) press('onQuick', false);
    return;
  }
  els.picture.classList.remove('glide');
  fingers.set(e.pointerId, { x: e.clientX, y: e.clientY });
  try {
    els.stage.setPointerCapture(e.pointerId);
  } catch {
    // The pointer is already gone: its up or cancel follows by itself.
  }
  if (fingers.size === 1) {
    touch = { x: e.clientX, y: e.clientY, at: e.timeStamp, tap: true };
    return;
  }
  // A second finger makes it a pinch: no tap comes of it, and no double-tap with what came before.
  if (touch) touch.tap = false;
  lastTap = null;
  pinch = pinchNow();
}

function fingerMove(e) {
  if (controlling(shown)) return void sortMove(e);
  const finger = fingers.get(e.pointerId);
  if (!finger) return;
  const dx = e.clientX - finger.x;
  const dy = e.clientY - finger.y;
  finger.x = e.clientX;
  finger.y = e.clientY;
  // A finger that has wandered is dragging, not tapping.
  if (touch?.tap && Math.hypot(e.clientX - touch.x, e.clientY - touch.y) > TAP_SLOP) touch.tap = false;
  if (fingers.size >= 2) {
    const now = pinchNow();
    if (pinch && shown?.picture && box) {
      const view = viewSize();
      const factor = pinch.d >= PINCH_LEAST && now.d >= PINCH_LEAST ? now.d / pinch.d : 1;
      const zoomed = zoomAt(zoom, factor, pinch, view, box);
      setZoom(panBy(zoomed, now.x - pinch.x, now.y - pinch.y, view, box));
    }
    pinch = now;
  } else if (touch && !touch.tap && shown?.picture && box) {
    setZoom(panBy(zoom, dx, dy, viewSize(), box));
  }
}

function fingerUp(e) {
  if (controlling(shown)) return void sortUp(e);
  if (!fingers.delete(e.pointerId)) return;
  pinch = fingers.size >= 2 ? pinchNow() : null;
  if (fingers.size > 0) return;
  const done = touch;
  touch = null;
  if (done?.tap && e.timeStamp - done.at <= TAP_MS) tapped({ x: e.clientX, y: e.clientY }, e.timeStamp);
  else lastTap = null; // A drag or a pinch between two taps keeps them from being a double-tap.
}

/** A touch the browser took away ends cleanly: no tap comes of it, and no half of a double-tap stays. */
function fingerGone(e) {
  if (controlling(shown)) return void sortGone(e);
  if (!fingers.delete(e.pointerId)) return;
  if (touch) touch.tap = false;
  lastTap = null;
  pinch = fingers.size >= 2 ? pinchNow() : null;
  if (fingers.size === 0) touch = null;
}

function tapped(point, at) {
  wakeTools();
  const twice = lastTap !== null && at - lastTap.at <= DOUBLE_MS &&
    Math.hypot(point.x - lastTap.x, point.y - lastTap.y) <= DOUBLE_SLOP;
  lastTap = twice ? null : { x: point.x, y: point.y, at };
  if (twice && shown?.picture && box) setZoom(doubleTap(zoom, point, viewSize(), box), true);
}

els.stage.addEventListener('pointerdown', fingerDown);
els.stage.addEventListener('pointermove', fingerMove);
els.stage.addEventListener('pointerup', fingerUp);
els.stage.addEventListener('pointercancel', fingerGone);
// After an up this finds the finger already gone and does nothing.
els.stage.addEventListener('lostpointercapture', fingerGone);
els.stage.addEventListener('contextmenu', (e) => e.preventDefault());
// For a desktop browser: the wheel zooms at the mouse, and a trackpad pinch (which arrives as a
// wheel with Ctrl) zooms the picture instead of the page. With control on it scrolls at the PC.
els.stage.addEventListener('wheel', onWheel, { passive: false });

function onWheel(e) {
  if (controlling(shown)) return void sortWheel(e);
  wheeled(e);
}

function wheeled(e) {
  e.preventDefault();
  if (!shown?.picture || !box) return;
  const factor = Math.exp(-e.deltaY * (e.ctrlKey ? WHEEL_PINCH_STEP : WHEEL_STEP));
  setZoom(zoomAt(zoom, factor, { x: e.clientX, y: e.clientY }, viewSize(), box));
}

// ---- The sorter's path (stage 2) ----
//
// "The gesture sorter" in the stage 2 design: while control is on or held, every finger on the
// stage goes to sortTouch, and its actions are carried out here. The aim moves and is drawn in
// the same handler as the finger; the driver gets the input as one list per handler, in desktop
// px, and is told when the phone leads. Zoom and pan use stage 1's maths, clamped against the
// usable area: the stage less the dock, the key row and the keyboard.

/** The refused tick comes at most this often. */
const REFUSED_EVERY_MS = 1_000;
const NO_CARRY = Object.freeze({ x: 0, y: 0 });

/** The sorter's state, and the timer for its next tick. */
let sorter = SORT_START;
let sortTimer = null;
/** The pointers whose down the sorter's path took: only their moves, ups and cancels go on. */
const taken = new Set();
/** The touch's Pad samples and fractions, and the scroll's fractions of a wheel unit. */
let pad = PAD_START;
let carry = NO_CARRY;
/** The slide after a fling: { v, at } and its frame, or null. */
let fling = null;
let flingFrame = null;
/** A scroll gesture handed wheels over and has not ended yet: two fingers, their fling, or the wheel. */
let scrolling = false;
/** When the refused tick last came. */
let refusedAt = -Infinity;
/** What one handler has done so far: its input, whether the aim moved, the view it leaves. */
let batch = null;

/** The PC's double-click time, from its grant: the Touch snap's. */
let snapMs = null;
const sortCfg = () => ({ mode: shown?.mode === 'touch' ? 'touch' : 'pad', accepts: shown?.control === 'on', snapMs });

/** The grant's double-click time, in ms, for the Touch snap; null for the sorter's own 500 ms. */
export function setDoubleClickMs(ms) {
  snapMs = Number.isFinite(ms) && ms >= 0 ? ms : null;
}
/** The picture's screen px per desktop px, at the zoom `t`; NaN without a size. */
const scaleAt = (t) => (box && desktop?.w > 0 ? (box.w / desktop.w) * t.z : Number.NaN);
/**
 * The usable area, { x, y, w, h } in view px: while control is on or held, the stage less what
 * covers it, as the stylesheet and drawKeys put it. The dock lies along the bottom of an upright
 * stage and down the right edge of a sideways one; the key row lies above the dock, or on the
 * keyboard while it is open; Quick lies above them, or left of the dock; the keyboard covers the
 * stage below the visual viewport, and the visual viewport's top may leave some of the stage above
 * it. Sizes are read from the page, the safe insets in them. Null with control off: the whole
 * stage, with stage 1's maths.
 */
function usable() {
  if (!shown?.dock) return null;
  const view = viewSize();
  const size = pxOf;
  // The key row, and the Compose bar under it.
  const row = (els.keyRow.hidden ? 0 : size(els.keyRow.offsetHeight)) + (els.composeBar.hidden ? 0 : size(els.composeBar.offsetHeight));
  const open = Boolean(shown.keyboard);
  const below = (open ? keyboardNow.bottom : 0) + quickCovers.bottom;
  const top = open ? keyboardNow.top : 0;
  if (view.h >= view.w) return areaOf(view, { top, bottom: below + row + (els.dock.hidden ? 0 : size(els.dock.offsetHeight)) });
  return areaOf(view, { top, right: (els.dock.hidden ? 0 : size(els.dock.offsetWidth)) + quickCovers.right, bottom: below + row });
}
/**
 * What Quick covers, as the usable area counts it: quickSize as of the last change of the area. A
 * finger on the picture closes Quick, and until that touch is over the room Quick left still counts
 * as covered: the picture must not move under the finger, or the tap would land beside its place.
 */
let quickCovers = { right: 0, bottom: 0 };
/** True while the room Quick left waits to be taken, and the timer that ends the wait once no finger is down. */
let areaWaits = false;
let areaTimer = null;

function stopAreaWait() {
  clearTimeout(areaTimer);
  areaTimer = null;
  areaWaits = false;
}

/** The last finger lifted: the wait ends once a second tap can no longer make a double-click of it. */
function areaAfterTouch() {
  if (!areaWaits || taken.size > 0) return;
  clearTimeout(areaTimer);
  areaTimer = setTimeout(areaChanged, snapMs ?? SNAP_MS);
}
/** The usable area, or the whole stage where there is none. */
const usableOrAll = () => usable() ?? { x: 0, y: 0, ...viewSize() };

/** True when a point of the view is on the zoomed picture or within BAR_REACH of it. */
function nearPicture(x, y) {
  if (!box) return false;
  const left = box.x + zoom.x;
  const top = box.y + zoom.y;
  const off = (at, start, size) => Math.max(start - at, 0, at - (start + size));
  return Math.hypot(off(x, left, box.w * zoom.z), off(y, top, box.h * zoom.z)) <= BAR_REACH;
}

/** Runs `work` as one handler: what it does is carried out together, and the driver hears it once. */
function inBatch(work) {
  if (batch) {
    work();
    return;
  }
  batch = { items: [], moved: false, t: zoom, followed: false };
  try {
    work();
  } finally {
    const done = batch;
    batch = null;
    finish(done);
  }
}

function finish(done) {
  const { t } = done;
  const changed = t.z !== zoom.z || t.x !== zoom.x || t.y !== zoom.y;
  if (changed) setZoom(t, done.followed && Math.hypot(t.x - zoom.x, t.y - zoom.y) > GLIDE_OVER_PX);
  if (done.moved) leading = true;
  if (changed || done.moved) drawPointer();
  if (done.moved) press('onLead');
  // A click or a drag may move the PC's caret: the hidden box's tail is emptied.
  if (done.items.some((item) => item.type === 'button')) emptyTail();
  // A scroll gesture is one use of the armed modifiers: the driver hears when it ends, after its
  // last wheel and before anything that comes after it.
  const wheels = done.items.some((item) => item.type === 'wheel');
  if (!wheels) scrollEnded();
  // With a lift's list goes the lift's time stamp: Tap to picture starts there.
  if (done.items.length > 0) press('onInput', done.items, done.liftAt ?? null);
  if (wheels) {
    scrolling = true;
    scrollEnded();
  }
}

/** Tells the driver a scroll gesture ended: no two fingers scroll and no fling slides on. */
function scrollEnded() {
  if (!scrolling || sorter.st === 'scroll' || fling) return;
  scrolling = false;
  press('onScrollEnd');
}

/** One event for the sorter, inside a handler. */
function sortEvent(ev) {
  const { state, out, due } = sortTouch(sorter, ev, sortCfg());
  sorter = state;
  planTick(due);
  for (const action of out) act(action);
}

/** The sorter's tick, at the time it asked for. */
function planTick(due) {
  clearTimeout(sortTimer);
  sortTimer = null;
  if (due === null || due === undefined) return;
  sortTimer = setTimeout(() => {
    sortTimer = null;
    inBatch(() => sortEvent({ type: 'tick', at: performance.now() }));
  }, Math.max(0, due - performance.now()));
}

function sortDown(e) {
  stopFling();
  clearTimeout(areaTimer);
  els.picture.classList.remove('glide');
  taken.add(e.pointerId);
  press('onFinger', { type: 'down', id: e.pointerId, x: e.clientX, y: e.clientY, at: e.timeStamp });
  try {
    els.stage.setPointerCapture(e.pointerId);
  } catch {
    // The pointer is already gone: its up or cancel follows by itself.
  }
  // A new touch starts the Pad's speed and the scroll's fractions afresh.
  if (sorter.st === 'none') {
    pad = PAD_START;
    carry = NO_CARRY;
  }
  const near = nearPicture(e.clientX, e.clientY);
  inBatch(() => sortEvent({ type: 'down', id: e.pointerId, x: e.clientX, y: e.clientY, at: e.timeStamp, near }));
}

/** Every sample of the move, as the touch screen gave them. */
function sortMove(e) {
  if (!taken.has(e.pointerId)) return;
  const coalesced = typeof e.getCoalescedEvents === 'function' ? e.getCoalescedEvents() : [];
  const samples = coalesced.length > 0 ? coalesced : [e];
  for (const p of samples) press('onFinger', { type: 'move', id: e.pointerId, x: p.clientX, y: p.clientY, at: p.timeStamp });
  inBatch(() => {
    for (const p of samples) sortEvent({ type: 'move', id: e.pointerId, x: p.clientX, y: p.clientY, at: p.timeStamp });
  });
}

function sortUp(e) {
  if (!taken.delete(e.pointerId)) return;
  press('onFinger', { type: 'up', id: e.pointerId, x: e.clientX, y: e.clientY, at: e.timeStamp });
  inBatch(() => {
    batch.liftAt = e.timeStamp;
    sortEvent({ type: 'up', id: e.pointerId, x: e.clientX, y: e.clientY, at: e.timeStamp });
  });
  areaAfterTouch();
}

/** pointercancel and lostpointercapture: the browser took the finger away. */
function sortGone(e) {
  if (!taken.delete(e.pointerId)) return;
  press('onFinger', { type: 'cancel', id: e.pointerId, at: e.timeStamp });
  inBatch(() => sortEvent({ type: 'cancel', id: e.pointerId, at: e.timeStamp }));
  areaAfterTouch();
}

/** The wheel scrolls at the pointer, as two fingers moving the content the same way would. */
function sortWheel(e) {
  press('onFinger', { type: 'wheel', x: e.clientX, y: e.clientY, dx: e.deltaX, dy: e.deltaY, at: e.timeStamp });
  e.preventDefault();
  if (shown?.control !== 'on') {
    refusedTick();
    return;
  }
  inBatch(() => act({ a: 'scroll', dx: -e.deltaX, dy: -e.deltaY }));
}

/** The sorter's reset: a button it holds goes up, and the fingers still down are dropped until they lift. */
function resetSorter() {
  stopFling();
  inBatch(() => sortEvent({ type: 'reset' }));
}

/** Starts the sorter's path afresh: nothing held, no finger known, nothing running. */
function clearSorter() {
  resetSorter();
  sorter = SORT_START;
  taken.clear();
  planTick(null);
  stopAreaWait();
}

/**
 * The view's control changed. Between off or asking and on or held, stage 1's touches and the
 * sorter's are both dropped, so the switch happens only between touches, and the aim starts
 * again from the PC's place; going off, the hidden box lets the keyboard go. On to held lets go of
 * what the sorter holds; a new mode drops the touch too. The slide of a fling and the key row's
 * repeat stop whenever control isn't on. The keyboard closed by the model (the helper suspended
 * the grant) goes from the screen too, and the usable area follows the keyboard, the panel, Quick and
 * the Compose bar. In Compose the focus moves between the line and the hidden box with the modifiers.
 */
function controlChanged(was, now) {
  const before = controlling(was);
  const after = controlling(now);
  if (now?.control !== 'on') stopRepeat();
  if (before !== after) {
    forgetTouches();
    clearSorter();
    aim = null;
    leading = false;
    if (!after) {
      letKeyboardGo();
      // A question about the PC has no answer once control is off.
      answerAsk(false);
    }
    areaChanged();
    drawPointer();
    return;
  }
  if (!after) return;
  if (was.keyboard && !now.keyboard && keyboardNow.open) letKeyboardGo();
  if (was.typing !== now.typing || was.mods !== now.mods) moveTyping(now);
  if (was.keyboard !== now.keyboard || was.more !== now.more || was.typing !== now.typing) areaChanged();
  else if (was.quick !== now.quick) {
    // Under a finger the picture stays where it is until the touch is over (quickCovers).
    if (taken.size > 0) areaWaits = true;
    else areaChanged();
  }
  if (was.control === 'on' && now.control !== 'on') resetSorter();
  else if (was.mode !== now.mode) resetSorter();
}

/**
 * The usable area came or went with the dock: the zoom and pan stay, only the clamp changes, and
 * the change glides. In Pad the view follows the pointer into the new area.
 */
function areaChanged() {
  stopAreaWait();
  quickCovers = quickSize();
  if (!box || !onStage(shown)) return;
  const view = viewSize();
  const area = usable();
  let next = clampView(zoom, view, box, area);
  const seenAt = area && shown.mode !== 'touch' ? pointerSeen(next) : null;
  if (seenAt) next = follow(next, seenAt, area, box);
  framed = { view, box, area: area ?? { x: 0, y: 0, ...view } };
  setZoom(next, true);
}

function act(action) {
  const b = batch;
  switch (action.a) {
    case 'move':
      aimBy(action, b);
      break;
    case 'place':
      aimAt(action, b);
      break;
    case 'down':
    case 'up': {
      const at = aimNow();
      if (at) b.items.push({ type: 'button', button: action.b, down: action.a === 'down', x: at.x, y: at.y });
      break;
    }
    case 'scroll':
      scrollBy(action.dx, action.dy, b.items);
      break;
    case 'fling':
      startFling(action);
      break;
    case 'zoom':
      if (shown?.picture && box) {
        const view = viewSize();
        const area = usable();
        b.t = panBy(zoomAt(b.t, action.factor, action, view, box, area), action.dx, action.dy, view, box, area);
      }
      break;
    case 'pan':
      if (shown?.picture && box) b.t = panBy(b.t, action.dx, action.dy, viewSize(), box, usable());
      break;
    case 'armed':
      buzz();
      ringTaken();
      break;
    case 'refused':
      refusedTick();
      break;
    case 'ring':
      ringAt(action, b);
      break;
    case 'unring':
      unring();
      break;
    default:
      // An action this page doesn't know does nothing.
  }
}

/** How long the dots' end plays when the hold takes, in ms: the stylesheet's own time for it. */
const TAKEN_MS = 400;
let takenTimer = null;

/**
 * The long press's twelve dots, at the finger (Touch, and larger there, or the fingertip hides them)
 * or at the drawn pointer (Pad: x and y null). They light one by one from `from` to `to`, the touch's
 * own times, by the CSS animation those two set. Before `from` nothing shows.
 */
function ringAt(action, b) {
  hideRing();
  const at = action.x === null || action.y === null ? pointerSeen(b?.t ?? zoom) : { x: action.x, y: action.y };
  if (!at || ![at.x, at.y, action.from, action.to].every(Number.isFinite)) return;
  const now = performance.now();
  const { style } = els.holdRing;
  style.transform = `translate(${at.x}px, ${at.y}px)`;
  style.animationDelay = `${Math.round(action.from - now)}ms`;
  style.animationDuration = `${Math.max(1, Math.round(action.to - action.from))}ms`;
  els.holdRing.classList.toggle('at-finger', action.x !== null && action.y !== null);
  els.holdRing.hidden = false;
  play(els.holdRing, 'drawing');
}

/** The hold took: the dots play their end once, where they are, and are gone, finger down or not. */
function ringTaken() {
  if (els.holdRing.hidden) return;
  els.holdRing.classList.remove('drawing');
  play(els.holdRing, 'taken');
  clearTimeout(takenTimer);
  takenTimer = setTimeout(hideRing, TAKEN_MS);
}

/** The finger lifted or moved first: the dots go at once. Their end, once it plays, is not cut short. */
function unring() {
  if (!els.holdRing.classList.contains('taken')) hideRing();
}

function hideRing() {
  clearTimeout(takenTimer);
  takenTimer = null;
  setHidden(els.holdRing, true);
  els.holdRing.classList.remove('drawing', 'taken');
}

/** The aim's place, as the newest of the handler's places. */
function placeItem(b) {
  const item = { type: 'place', x: aim.x, y: aim.y };
  if (b.items.at(-1)?.type === 'place') b.items[b.items.length - 1] = item;
  else b.items.push(item);
}

/** Pad: the aim moves by the finger's step with the curve, and the view follows it. */
function aimBy(action, b) {
  const step = padStep(pad, action.dx, action.dy, action.at, scaleAt(b.t));
  pad = step.pad;
  const from = aimNow();
  if (!from || (step.x === 0 && step.y === 0)) return;
  aim = keepOnDesktop({ x: from.x + step.x, y: from.y + step.y });
  b.moved = true;
  placeItem(b);
  if (!shown?.picture || !box) return;
  const seenAt = toView(aim, b.t, desktop, box);
  const next = follow(b.t, seenAt, usableOrAll(), box);
  if (next.x !== b.t.x || next.y !== b.t.y || next.z !== b.t.z) {
    b.t = next;
    b.followed = true;
  }
}

/** Touch: the aim goes to the desktop place under the finger, kept on the desktop. */
function aimAt(action, b) {
  const p = toDesktop({ x: action.x, y: action.y }, b.t, desktop, box);
  if (!p) return;
  aim = keepOnDesktop(p);
  b.moved = true;
  placeItem(b);
}

/**
 * Finger px of a scroll as the wire's wheel: content follows the fingers, so fingers up give a
 * negative dy and fingers left a positive dx. Whole units go, the fractions are kept, and one
 * handler's steps go as one event, at most INP.WHEEL each way.
 */
function scrollBy(dx, dy, items) {
  const at = aimNow();
  const scale = scaleAt(batch?.t ?? zoom);
  const x = wheelUnits(dx, scale, carry.x);
  const y = wheelUnits(dy, scale, carry.y);
  carry = { x: x.carry, y: y.carry };
  if (!at || (x.units === 0 && y.units === 0)) return;
  const keep = (v) => Math.max(-INP.WHEEL, Math.min(INP.WHEEL, v)) + 0;
  const last = items.at(-1);
  if (last?.type === 'wheel') {
    last.dx = keep(last.dx - x.units);
    last.dy = keep(last.dy + y.units);
    if (last.dx === 0 && last.dy === 0) items.pop();
    return;
  }
  items.push({ type: 'wheel', dx: keep(-x.units), dy: keep(y.units), x: at.x, y: at.y });
}

/** Momentum: a scroll step each drawn frame, slowing as flingStep says, until it stops. */
function startFling(action) {
  stopFling();
  fling = { v: { vx: action.vx, vy: action.vy }, at: performance.now() };
  flingFrame = requestAnimationFrame(slide);
}

function slide() {
  flingFrame = null;
  if (!fling) return;
  if (shown?.control !== 'on') {
    fling = null;
    scrollEnded();
    return;
  }
  const now = performance.now();
  const step = flingStep(fling.v, now - fling.at);
  fling = step.done ? null : { v: { vx: step.vx, vy: step.vy }, at: now };
  if (fling) flingFrame = requestAnimationFrame(slide);
  inBatch(() => scrollBy(step.dx, step.dy, batch.items));
}

function stopFling() {
  fling = null;
  if (flingFrame !== null) cancelAnimationFrame(flingFrame);
  flingFrame = null;
}

/**
 * "Haptics": input that was refused ticks, at most once a second for the whole page. The one
 * limiter: the driver's refusals (the sender's, the helper's, a down while held) come here too.
 */
export function refusedTick() {
  const now = performance.now();
  if (now - refusedAt < REFUSED_EVERY_MS) return;
  refusedAt = now;
  buzz();
}

// ---- The phone's keyboard (stage 2, build step 3) ----
//
// "The keyboard" in the stage 2 design. The hidden box, #typed, is what the phone's keyboard types
// into: it holds the filler and then the tail, and every event of it goes through screen-input.js's
// typedStep, whose items the driver gets as one list per event. ⌨ in the dock focuses it. The key
// row's Esc, Tab and arrows go as taps and repeat while held; its Ctrl, Alt, ⇧ and Win are sticky,
// which the driver keeps in the model. The keyboard itself is read from the visual viewport: it
// overlays the stage, and only the visual viewport gets shorter. Nothing typed is kept here
// beyond the box itself.
//
// Full access, build step 3: while one of Windows' own screens shows (the view's `desk`), the
// keyboard types into a second hidden box, #secret, a password box, whose events go through
// secretStep: each character goes at once and the box holds the filler alone again. One of the two
// boxes is in use at a time. A change of screen empties both, whatever was being typed, and what
// the keyboard still brings to the box that is no longer in use is thrown away.

/** The box in use, as typedStep and secretStep keep it. */
let typed = TYPED_START;
/** The screen changed while the box in use was composing a word: that word is thrown away up to its end. */
let staleWord = false;

/** The hidden box in use: the password box on Windows' own screens. */
const boxInUse = () => (shown?.desk ? els.secret : els.typed);

/** One event of a hidden box through its step: stopped, the box set, a note, and the items to the driver. */
function boxStep(ev, e = null, box = boxInUse()) {
  if (box !== boxInUse() || staleWord) {
    if (dropped(ev, box)) {
      e?.preventDefault();
      return;
    }
  }
  const r = box === els.secret ? secretStep(typed, ev) : typedStep(typed, ev);
  typed = r.state;
  if (r.stop) e?.preventDefault();
  if (r.set !== null) setBox(r.set);
  if (r.note) press('onTypedNote', r.note);
  if (r.out.length > 0) press('onInput', r.out, null);
}

/**
 * Whether an event is thrown away: any of the box that is not in use, and what a word begun on
 * another screen still brings to the box in use, its end with it. The box is emptied again, but not
 * in the middle of that word, when the keyboard would put it back.
 */
function dropped(ev, box) {
  const ends = ev.type === 'compositionend' || (ev.type === 'input' && !ev.isComposing);
  if (box === boxInUse()) {
    if (ends) staleWord = false;
    else if (ev.type !== 'input') {
      // A new word of the same box is typed; so is a key.
      if (ev.type === 'compositionstart') staleWord = false;
      return false;
    }
  }
  if (ends) setBox(FILLER, box);
  return true;
}

/** Sets a box, and its caret to the end. */
function setBox(value, box = boxInUse()) {
  if (box.value !== value) box.value = value;
  caretToEnd(box);
}

/** The caret stays at the end of the box. */
function caretToEnd(box = boxInUse()) {
  const end = box.value.length;
  if (box.selectionStart !== end || box.selectionEnd !== end) box.setSelectionRange(end, end);
}

/**
 * Another screen at the PC: the desktop, or one of Windows' own. Nothing typed for the one before
 * may reach this one. Both boxes and the Compose line are emptied, also in the middle of a word,
 * and a question still up is answered with Cancel. If the keyboard was typing in one of the three,
 * the focus goes straight to the one in use now, so the keyboard stays open. The boxes are
 * emptied again after it: a focus that leaves a word unfinished puts the word in its box.
 */
function deskChanged() {
  staleWord = typed.composing && document.activeElement === boxInUse();
  typed = TYPED_START;
  const empty = () => {
    for (const box of [els.typed, els.secret]) setBox(FILLER, box);
    if (els.composeLine.value !== '') els.composeLine.value = '';
  };
  empty();
  answerAsk(false);
  moveTyping(shown);
  empty();
}

/**
 * Empties the hidden box's tail, when the PC's caret may have moved: the box holds the filler
 * alone, now, or at the end of a word being composed. With `use`, it is for what the modifiers
 * made of the typing (a shortcut the PC never typed as text): the floor it sets mid-word goes
 * down with the word (typedStep).
 */
export function emptyTail(use = false) {
  boxStep(use === true ? { type: 'empty', use: true } : { type: 'empty' });
}

/** Control let go of: the sorter's reset, the box's tail emptied, the key row's repeat stopped. */
export function resetInput() {
  resetSorter();
  stopRepeat();
  emptyTail();
}

/**
 * A session's end: both boxes start again with the filler alone, the Compose line is emptied, and
 * the keyboard is let go.
 */
function forgetBox() {
  stopRepeat();
  typed = TYPED_START;
  staleWord = false;
  for (const box of [els.typed, els.secret]) setBox(FILLER, box);
  if (els.composeLine.value !== '') els.composeLine.value = '';
  stopGoneWait();
  letKeyboardGo();
}

/** Neither of the hidden boxes nor the Compose line keeps the focus: the keyboard goes. */
function letKeyboardGo() {
  els.typed.blur();
  els.secret.blur();
  els.composeLine.blur();
}

/**
 * Where the phone's keyboard types: the password box on Windows' own screens; the Compose line in
 * Compose with no modifier armed or locked; and the hidden box otherwise, so the next character
 * makes the chord as in Live.
 */
function typingBox(view) {
  if (view?.desk) return els.secret;
  return view?.typing === 'compose' && view.mods === MODS_OFF ? els.composeLine : els.typed;
}

/**
 * The typing switch, the modifiers or the PC's screen changed: the focus goes where the keyboard
 * now types, if it was in one of the three.
 */
function moveTyping(view) {
  const active = document.activeElement;
  if (![els.typed, els.secret, els.composeLine].includes(active)) return;
  const box = typingBox(view);
  if (active !== box) box.focus({ preventScroll: true });
}

for (const box of [els.typed, els.secret]) {
  setBox(FILLER, box);
  box.addEventListener('keydown', (e) => {
    boxStep({ type: 'keydown', key: e.key, keyCode: e.keyCode, isComposing: e.isComposing, at: e.timeStamp }, e, box);
  });
  box.addEventListener('beforeinput', (e) => {
    // A paste's text is in data, or in its dataTransfer.
    const data = typeof e.data === 'string' ? e.data : e.dataTransfer?.getData('text/plain') ?? null;
    boxStep({ type: 'beforeinput', inputType: e.inputType, data, at: e.timeStamp }, e, box);
  });
  box.addEventListener('input', (e) => {
    boxStep({ type: 'input', value: box.value, isComposing: e.isComposing, inputType: e.inputType }, e, box);
  });
  box.addEventListener('compositionstart', (e) => boxStep({ type: 'compositionstart' }, e, box));
  box.addEventListener('compositionend', (e) => boxStep({ type: 'compositionend' }, e, box));
}
// The keyboard's space bar can slide the caret into the text: it goes back to the end, and nothing
// is sent. Not while a word is being composed, which the keyboard is still changing. Newer Chrome
// tells the box itself; older Chrome tells only the document.
function caretMoved() {
  if (!typed.composing && !staleWord && document.activeElement === boxInUse()) caretToEnd();
}
for (const box of [els.typed, els.secret]) box.addEventListener('selectionchange', caretMoved);
document.addEventListener('selectionchange', caretMoved);

// ⌨: the box is focused inside the tap, so Chrome opens the keyboard; in Compose, the line. Back
// shuts the keyboard and leaves the focus where it was until the wait is over (keyboardMoved):
// inside it the box is blurred first, so the focus is new again, and the wait ends.
els.dockKeys.addEventListener('click', () => {
  stopGoneWait();
  keysAskedAt = performance.now();
  const box = typingBox(shown);
  if (document.activeElement === box && !keyboardNow.open) box.blur();
  box.focus({ preventScroll: true });
});

/**
 * The keyboard as the visual viewport shows it: open while the visual viewport is at least
 * KEYBOARD_LEAST px shorter than the layout; the px of the layout below the visual viewport's
 * bottom edge, which counts its top, and above its top. While it is open the skirt is added to the
 * px below, so all that is placed by them, and the usable area, keep clear of a keyboard that is
 * taller than the phone says (KEYBOARD_SKIRT).
 */
function readKeyboard() {
  const vv = window.visualViewport;
  const layout = document.documentElement.clientHeight;
  if (!vv || !(layout > 0) || !Number.isFinite(vv.height)) return { open: false, bottom: 0, top: 0 };
  const px = (v) => (Number.isFinite(v) && v > 0 ? v : 0);
  const top = px(vv.offsetTop);
  const open = layout - vv.height >= KEYBOARD_LEAST;
  return { open, bottom: px(layout - (top + vv.height)) + (open ? KEYBOARD_SKIRT : 0), top };
}

/** The keyboard was seen to shut: the timer that lets the focus go if it stays shut. Null when none runs. */
let goneTimer = null;
/** When ⌨ was last tapped, on performance.now()'s clock. */
let keysAskedAt = -Infinity;

/** The keyboard is open, or was asked for anew: the focus stays where it is. */
function stopGoneWait() {
  clearTimeout(goneTimer);
  goneTimer = null;
}

/**
 * The keyboard is shut and nothing says it is on its way: it did not shut a moment ago (it may open
 * again by itself, as at a turn of the phone), and ⌨ was not tapped in the last KEYBOARD_COMES_MS.
 * A finger that lands on the picture then makes the boxes give the focus up (fingerDown). A box can
 * have the focus without the page having seen the keyboard shut: it never came up after ⌨, or the
 * browser gave the focus back after a dialog or on the way back to the page. Each tap on the
 * picture would then open the keyboard.
 */
function keyboardStaysShut() {
  return !keyboardNow.open && goneTimer === null && performance.now() - keysAskedAt >= KEYBOARD_COMES_MS;
}

/**
 * The visual viewport changed. A keyboard that closed empties the tail; one that opened or closed
 * is told to the driver; and the key row and the usable area follow where it is.
 *
 * The box keeps the focus only while the keyboard is open: Chrome on Android opens the keyboard at
 * every tap, wherever it lands, while a text box has the focus. So a keyboard that shut by itself
 * (Back, or the page going to the background) and stays shut for KEYBOARD_GONE_MS takes the focus
 * with it. At a turn of the phone it opens again sooner than that, and the focus stays. A box that
 * has the focus in some other way while the keyboard is shut loses it at the next finger on the
 * picture (keyboardStaysShut).
 */
function keyboardMoved() {
  const was = keyboardNow;
  keyboardNow = readKeyboard();
  if (keyboardNow.open) stopGoneWait();
  else if (was.open) {
    emptyTail();
    stopGoneWait();
    goneTimer = setTimeout(() => {
      goneTimer = null;
      if (!readKeyboard().open) letKeyboardGo();
    }, KEYBOARD_GONE_MS);
  }
  if (was.open !== keyboardNow.open) press('onKeyboard', keyboardNow.open);
  if (was.open === keyboardNow.open && was.bottom === keyboardNow.bottom && was.top === keyboardNow.top) return;
  drawKeys();
  areaChanged();
}

window.visualViewport?.addEventListener('resize', keyboardMoved);
window.visualViewport?.addEventListener('scroll', keyboardMoved);

/** A key-row key held down: its pointer and its two timers. Null when none is. */
let repeat = null;
/** Key-row keys pressed by a pointer: the click that follows is not a second press. */
const pointerPressed = new WeakSet();

function stopRepeat() {
  if (!repeat) return;
  clearTimeout(repeat.timeout);
  clearInterval(repeat.interval);
  repeat = null;
}

/** A tap from the key row: the tail is emptied, since the PC's caret may move, and the tap goes. */
function rowTap(key) {
  emptyTail();
  press('onInput', [{ type: 'key', key, action: 'tap', count: 1 }], null);
}

/**
 * Esc, Tab and the arrows: a tap when touched. Held longer than KEY_REPEAT_AFTER_MS, another tap
 * every KEY_REPEAT_EVERY_MS. The page repeats, so nothing is ever held down on the PC.
 */
function rowKeyDown(el, key, e) {
  e.preventDefault();
  if (e.pointerType === 'mouse' && e.button !== 0) return;
  pointerPressed.add(el);
  stopRepeat();
  try {
    el.setPointerCapture(e.pointerId);
  } catch {
    // The pointer is already gone: its up or cancel follows by itself.
  }
  rowTap(key);
  const held = { id: e.pointerId, timeout: null, interval: null };
  held.timeout = setTimeout(() => {
    held.interval = setInterval(() => rowTap(key), KEY_REPEAT_EVERY_MS);
    rowTap(key);
  }, KEY_REPEAT_AFTER_MS);
  repeat = held;
}

/** The finger left the key, or the browser took it: the repeat stops. */
function rowKeyGone(e) {
  if (repeat?.id === e.pointerId) stopRepeat();
}

for (const [el, key] of ROW_TAPS) {
  el.addEventListener('pointerdown', (e) => rowKeyDown(el, key, e));
  for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) el.addEventListener(type, rowKeyGone);
  el.addEventListener('pointercancel', () => pointerPressed.delete(el));
  // A press with no pointer (a keyboard's Enter on the focused key) comes as a click alone.
  el.addEventListener('click', (e) => {
    if (!pointerPressed.delete(el) && e.detail === 0) rowTap(key);
  });
}

/** Ctrl, Alt, ⇧ and Win: the driver arms, locks or turns them off. A key-row key empties the tail. */
function rowMod(m) {
  emptyTail();
  press('onMod', m);
}

for (const [el, m] of ROW_MODS) {
  el.addEventListener('pointerdown', (e) => {
    e.preventDefault();
    if (e.pointerType === 'mouse' && e.button !== 0) return;
    pointerPressed.add(el);
    rowMod(m);
  });
  el.addEventListener('pointercancel', () => pointerPressed.delete(el));
  el.addEventListener('click', (e) => {
    if (!pointerPressed.delete(el) && e.detail === 0) rowMod(m);
  });
}

// ---- The ⋯ panel ----
//
// "The ⋯ panel" in the stage 2 design: a sheet above the key row, not a modal dialog, since a
// modal would take the keyboard away. ⋯ opens and closes it; the driver makes its close watcher
// inside the tap, so Back closes it first. A press anywhere on it keeps the keyboard open.

// ⋯ keeps the keyboard open too; its click opens the panel, or closes it.
els.keyMore.addEventListener('pointerdown', (e) => e.preventDefault());
for (const el of [els.keyMore, els.dockMore]) el.addEventListener('click', () => press('onMore', !shown?.more));
els.more.addEventListener('pointerdown', (e) => e.preventDefault());
// F keys: F1 to F12 fold out and in. The panel's height changes, so the note line moves with it.
els.moreFn.addEventListener('click', () => {
  foldFn(!els.moreFnKeys.hidden);
  drawKeys();
});

// Quick: Copy, Paste, Undo and Desktop, a tap away and out of sight otherwise. Its two buttons open
// and shut it, and so does the next finger on the picture (fingerDown). It stays while its chips are used.
els.keyQuick.addEventListener('pointerdown', (e) => e.preventDefault());
for (const el of [els.keyQuick, els.dockQuick]) el.addEventListener('click', () => press('onQuick', !shown?.quick));
els.quick.addEventListener('pointerdown', (e) => e.preventDefault());

// Its keys go as a tap each, as the key row's do: the tail is emptied, and the armed and locked
// modifiers apply. No repeat.
for (const [el, key] of MORE_KEYS) el.addEventListener('click', () => rowTap(key));
// A chip sends its own chord; the driver drops the armed modifiers and ticks.
for (const [el, chip] of CHIPS) el.addEventListener('click', () => press('onChip', chip));
// Ctrl+Alt+Del is greyed: a tap says when it comes.
els.moreCad.addEventListener('click', () => press('onCtrlAltDel'));
// Paste from phone and Lock PC: the driver reads the clipboard inside the tap, or asks first.
els.morePaste.addEventListener('click', () => press('onPaste'));
els.moreLock.addEventListener('click', () => press('onLock'));
// Stage 3, build step 2: Saver | Normal | Full, for an away session. The driver asks first where it must.
for (const [el, mode] of AWAY_MODE_BUTTONS) el.addEventListener('click', () => press('onAwayMode', mode));
// The Live | Compose switch. The focus follows it inside the tap (moveTyping).
els.typingLive.addEventListener('click', () => press('onTyping', 'live'));
els.typingCompose.addEventListener('click', () => press('onTyping', 'compose'));

// ---- Compose ----
//
// "Compose" in the stage 2 design: a line the owner can see and correct, sent when it is right.
// Nothing reaches the PC before Send or Send ⏎, and no Backspace ever does. The keyboard's own
// Enter is Send ⏎. The line is emptied only once the driver took it.

/** When a real Enter key on the line was sent: its beforeinput, if it comes too, is the same press. */
let lineEnterAt = null;

/**
 * The line goes: as text, then the Enter key with `enter`. An empty line goes only with Enter.
 * The driver says whether it went, at once or, after a question, as a promise; the line is
 * emptied only then, and only if it still holds what went.
 */
function sendLine(enter) {
  const line = els.composeLine.value;
  if (line === '' && !enter) return;
  const went = press('onCompose', line, enter);
  if (went === true) clearLine(line);
  else if (typeof went?.then === 'function') went.then((yes) => { if (yes === true) clearLine(line); });
}

function clearLine(line) {
  if (els.composeLine.value !== line) return;
  els.composeLine.value = '';
  lineChanged();
}

/** The line grew or shrank: the key row and the rest move with the bar, and the usable area too. */
function lineChanged() {
  const was = composeLift;
  drawKeys();
  if (composeLift !== was) areaChanged();
}

els.composeSend.addEventListener('click', () => sendLine(false));
els.composeEnter.addEventListener('click', () => sendLine(true));
// The bar's buttons, and the bar between them, keep the focus on the line; a press on the line is
// its own, and asks for the keyboard anew.
els.composeBar.addEventListener('pointerdown', (e) => {
  if (e.target === els.composeLine) stopGoneWait();
  else e.preventDefault();
});
els.composeLine.addEventListener('keydown', (e) => {
  if (e.key !== 'Enter' || e.keyCode === 229 || e.isComposing) return;
  e.preventDefault();
  lineEnterAt = e.timeStamp;
  sendLine(true);
});
els.composeLine.addEventListener('beforeinput', (e) => {
  if (e.inputType !== 'insertLineBreak' && e.inputType !== 'insertParagraph') return;
  e.preventDefault();
  const same = lineEnterAt !== null && e.timeStamp - lineEnterAt <= ENTER_JOIN_MS;
  lineEnterAt = null;
  if (!same) sendLine(true);
});
els.composeLine.addEventListener('input', lineChanged);

// ---- The question (stage 2) ----
//
// "Questions" in the stage 2 design: a small dialog with two buttons, for a long paste and for
// Lock PC. It is modal and takes the focus, which closes the keyboard. One at a time: a newer
// question answers the older one with Cancel, and so do control going off and the stage going.

/** The question shown: the function its answer goes to, or null. */
let answering = null;

/** Answers the question shown, if there is one, and closes it. */
function answerAsk(yes) {
  const resolve = answering;
  answering = null;
  if (els.ask.open) els.ask.close();
  resolve?.(yes);
}

/**
 * Asks a question: `words`, with `buttons.yes` and `buttons.no` on its two buttons. Gives a
 * promise of true for yes, and false for no, for Back, or for a question that went unanswered.
 */
export function showAsk(words, buttons) {
  answerAsk(false);
  byNo = false;
  setText(els.askWords, words ?? '');
  setText(els.askYes, buttons?.yes ?? '');
  setText(els.askNo, buttons?.no ?? '');
  return new Promise((resolve) => {
    answering = resolve;
    try {
      els.ask.showModal();
    } catch {
      // Chrome won't show it now: as if Cancel.
      answerAsk(false);
      return;
    }
    // Cancel has the focus: the keyboard closes, and a stray Enter does nothing it can't undo.
    els.askNo.focus({ preventScroll: true });
  });
}

/**
 * Stage 3, build step 2: whether the last question was answered by its own No button, and not by
 * Back, Escape or the page closing it. "Still there?" ends the session on No only.
 */
let byNo = false;
export const answeredNo = () => byNo;

els.askYes.addEventListener('click', () => answerAsk(true));
els.askNo.addEventListener('click', () => {
  byNo = Boolean(answering);
  answerAsk(false);
});
// Back or Escape closed it: Cancel. Not when it is open again by then, with a newer question.
els.ask.addEventListener('close', () => {
  if (!els.ask.open) answerAsk(false);
});

// ---- The pill and the close button come and go ----

let fadeTimer = null;

/** Keeps the pill and the close button shown, and forgets the fade timer. */
function keepTools() {
  clearTimeout(fadeTimer);
  fadeTimer = null;
  els.stage.classList.remove('quiet');
}

/** Brings them back. Over a live picture they fade again FADE_MS later, unless control is on or held. */
function wakeTools() {
  keepTools();
  if (shown?.name !== 'live' || controlling(shown)) return;
  fadeTimer = setTimeout(() => {
    fadeTimer = null;
    if (shown?.name === 'live') els.stage.classList.add('quiet');
  }, FADE_MS);
}

// Reaching one of them with the keyboard brings both back, as a tap does.
els.stage.addEventListener('focusin', wakeTools);

// ---- The pointer ----
//
// The helper sends each shape once, with an id, and then the pointer's place with the id of
// the shape to draw there. The layer is a canvas that holds the current shape at its own pixel
// size; pointerBox gives its size and place inside the picture element.
// Stage 2, "The pointer": with control on or held the page draws it at the aim, never under
// POINTER_LEAST px tall. While the phone leads, fast's place is not taken and the pointer is
// always drawn, as the page's own plain arrow when the PC's is hidden or its shape not known.
// Windows gives no valid place for a hidden pointer, often 0, 0: that place is never taken.

/** The shapes by id, oldest first: id -> { w, h, hx, hy, image }. */
const shapes = new Map();
/** The desktop's size from hello, { w, h } in the PC's pixels: the pointer's scale. */
let desktop = null;
/**
 * The pointer, { visible, id, x, y }, or null before the first word of it. x and y are where it was
 * last seen, since a hidden pointer has no valid place; null while it has not been seen yet.
 */
let pointerAt = null;
/** With control on or held: where the phone points, { x, y } in desktop px, or null to start from the PC's place. */
let aim = null;
/** The phone leads: a finger moved the pointer lately, or a button is held (the driver says when it ends). */
let leading = false;
/** The page's own plain arrow, its tip the hot spot: X is its edge, a dot its inside. */
const ARROW_ROWS = [
  'X', 'XX', 'X.X', 'X..X', 'X...X', 'X....X', 'X.....X', 'X......X', 'X.......X', 'X........X', 'X.........X',
  'X......XXXXX', 'X...X..X', 'X..XX..X', 'X.X  X..X', 'XX   X..X', 'X     X..X', '      X..X', '       XX',
];
let arrow;

/** The plain arrow as a shape, made once; null where the browser can't make its pixels. */
function arrowShape() {
  if (arrow !== undefined) return arrow;
  const w = Math.max(...ARROW_ROWS.map((row) => row.length));
  const h = ARROW_ROWS.length;
  const rgba = new Uint8ClampedArray(w * h * 4);
  ARROW_ROWS.forEach((row, y) => {
    [...row].forEach((ch, x) => {
      if (ch !== 'X' && ch !== '.') return;
      const v = ch === 'X' ? 0 : 255;
      rgba.set([v, v, v, 255], (y * w + x) * 4);
    });
  });
  try {
    arrow = { w, h, hx: 0, hy: 0, image: new ImageData(rgba, w, h) };
  } catch {
    arrow = null;
  }
  return arrow;
}

/** A place kept on the desktop: 0 to w - 1 and 0 to h - 1, as wirePlace keeps it. Unknown size: as it is. */
function keepOnDesktop(p) {
  if (!(desktop?.w > 0 && desktop?.h > 0)) return { x: p.x, y: p.y };
  const keep = (v, size) => Math.min(Math.ceil(size) - 1, Math.max(0, v)) + 0;
  return { x: keep(p.x, desktop.w), y: keep(p.y, desktop.h) };
}

/**
 * The aim, started when needed: the place where the PC's pointer was last seen, kept on the
 * desktop, or the desktop's middle if it has not been seen yet. The place that comes with a hidden
 * pointer is not valid, so the aim never starts there. Null while the desktop's size isn't known.
 */
function aimNow() {
  if (aim || !controlling(shown) || !(desktop?.w > 0 && desktop?.h > 0)) return aim;
  const known = pointerAt && Number.isFinite(pointerAt.x) && Number.isFinite(pointerAt.y);
  aim = known ? keepOnDesktop(pointerAt) : { x: desktop.w / 2, y: desktop.h / 2 };
  return aim;
}

/** Where the drawn pointer is seen on the stage at the zoom `t`, in view px; null with no aim or no size. */
function pointerSeen(t) {
  const at = aimNow();
  return at && box ? toView(at, t, desktop, box) : null;
}
/** The shape the canvas holds now. */
let painted = null;
let pen = null;
/** The layer's styles as last written, so a pointer that hasn't moved writes nothing. */
const laid = { width: '', height: '', transform: '' };

/** Puts a shape's pixels on the canvas. False when the browser gives no canvas to draw on. */
function paint(shape) {
  if (painted === shape) return true;
  pen ??= els.pointer.getContext('2d');
  if (!pen) return false;
  els.pointer.width = shape.w;
  els.pointer.height = shape.h;
  pen.putImageData(shape.image, 0, 0);
  painted = shape;
  return true;
}

/** Stage 1's pointer: the PC's shape at the PC's place, if it is visible and its shape known. */
function pcPointer() {
  const shape = pointerAt?.visible ? shapes.get(pointerAt.id) : undefined;
  return shape ? { shape, at: pointerBox(pointerAt, shape, desktop, box) } : null;
}

/**
 * Control on or held: the PC's shape at the aim, at least POINTER_LEAST px tall on the screen.
 * While the phone leads it is always drawn: the plain arrow, POINTER_LEAST px tall, when the
 * PC's pointer is hidden or its shape isn't known.
 */
function aimPointer() {
  const at = aimNow();
  if (!at) return null;
  const shape = pointerAt?.visible ? shapes.get(pointerAt.id) : undefined;
  if (shape) return { shape, at: pointerBox(at, shape, desktop, box, POINTER_LEAST, zoom.z) };
  const plain = leading ? arrowShape() : null;
  if (!plain || !box || !(desktop?.w > 0) || ![at.x, at.y].every(Number.isFinite)) return null;
  const k = box.w / desktop.w;
  const height = POINTER_LEAST / zoom.z;
  return { shape: plain, at: { left: at.x * k, top: at.y * k, width: (height * plain.w) / plain.h, height } };
}

/** Draws the pointer where it is, or hides it: not visible, a shape not known yet, or no size to scale by. */
function drawPointer() {
  const { shape, at } = (controlling(shown) ? aimPointer() : pcPointer()) ?? {};
  if (!at || !paint(shape)) {
    if (!els.pointer.hidden) els.pointer.hidden = true;
    return;
  }
  const next = {
    width: `${at.width}px`,
    height: `${at.height}px`,
    transform: `translate(${at.left}px, ${at.top}px)`,
  };
  for (const name of Object.keys(laid)) {
    if (laid[name] === next[name]) continue;
    els.pointer.style[name] = next[name];
    laid[name] = next[name];
  }
  if (els.pointer.hidden) els.pointer.hidden = false;
}

/** The desktop's size from hello, { w, h }: the pointer's scale. No size (0 x 0, or null) hides the pointer. */
export function setDesktop(size) {
  desktop = size ? { w: size.w, h: size.h } : null;
  if (aim) aim = keepOnDesktop(aim);
  drawPointer();
}

/**
 * A pointer shape as parseCtl reads it: { id, w, h, hx, hy, rgba }, rgba being w * h * 4 bytes.
 * The newest SHAPES_KEPT are kept. A shape that doesn't hold together is dropped.
 */
export function setShape(shape) {
  const { id, w, h, hx, hy, rgba } = shape ?? {};
  const whole = Number.isInteger(w) && Number.isInteger(h) && w > 0 && h > 0 &&
    rgba instanceof Uint8Array && rgba.length === w * h * 4;
  if (!whole) return;
  let image;
  try {
    image = new ImageData(new Uint8ClampedArray(rgba), w, h);
  } catch {
    return;
  }
  shapes.delete(id);
  shapes.set(id, { w, h, hx, hy, image });
  for (const oldest of shapes.keys()) {
    if (shapes.size <= SHAPES_KEPT) break;
    shapes.delete(oldest);
  }
  if (pointerAt?.id === id) drawPointer();
}

/**
 * Where the pointer is, as readFast gives it: { visible, id, x, y } in the PC's pixels. With
 * control on or held, while the phone doesn't lead, the aim starts again from this place; while
 * it leads, the aim stays. Of a hidden pointer only the shape and the visible flag are taken:
 * Windows gives no valid place for it, often 0, 0, and the aim would jump to the desktop's top left
 * corner. So the last seen place is kept, and the aim stays as it is.
 */
export function movePointer(place) {
  const visible = Boolean(place?.visible);
  const { x, y } = (visible ? place : pointerAt) ?? { x: null, y: null };
  pointerAt = place ? { visible, id: place.id, x, y } : null;
  if (!leading && (visible || !place)) aim = null;
  drawPointer();
}

/**
 * Whether the phone leads, as the driver works it out (screen-view.js's leads). The page itself
 * says it does as soon as a finger moves the pointer, so the aim is drawn in that handler.
 */
export function setLeading(on) {
  const next = Boolean(on) && controlling(shown);
  if (next === leading) return;
  leading = next;
  drawPointer();
}

// ---- The pill and its sheet ----

/** The stats pill's text. With no text there is no pill. */
export function setPill(text) {
  const words = text ?? '';
  setText(els.pillText, words);
  if (els.pill.hidden !== !words) els.pill.hidden = !words;
}

/**
 * The note that the PC's monitor is in HDR mode, so colours may look washed out: there or not.
 * It is one of the stage's tools: the page fades it and brings it back with the pill, and like
 * the pill doesn't draw it where there is no picture to see.
 */
export function setHdrNote(on) {
  if (els.hdrNote.hidden !== !on) els.hdrNote.hidden = !on;
}

/** The sheet's rows as they are on the page: { label, value, dd }. */
let rows = [];

/**
 * The detail sheet's rows, [[label, value], …], as sheetRows gives them. While the labels stay
 * the same only the values that changed are written, so it can be called every second while
 * the sheet is open.
 */
export function setSheet(list) {
  const next = Array.isArray(list) ? list : [];
  const sameRows = next.length === rows.length && next.every(([label], i) => rows[i].label === label);
  if (!sameRows) {
    rows = next.map(([label, value]) => {
      const row = document.createElement('div');
      const dt = document.createElement('dt');
      const dd = document.createElement('dd');
      dt.textContent = label;
      dd.textContent = value;
      row.append(dt, dd);
      return { label, value, dd, row };
    });
    els.sheetRows.replaceChildren(...rows.map((entry) => entry.row));
    return;
  }
  next.forEach(([, value], i) => {
    if (rows[i].value === value) return;
    rows[i].value = value;
    rows[i].dd.textContent = value;
  });
}

/** Opens the detail sheet over the stage. It does nothing on a card, or when it is open already. */
export function openSheet() {
  if (els.sheet.open || els.stage.hidden) return;
  try {
    els.sheet.showModal();
  } catch {
    // Chrome won't open it now: the pill can be tapped again.
  }
}

/** Closes the detail sheet. Its button, Escape and a tap on its backdrop do the same. */
export function closeSheet() {
  if (els.sheet.open) els.sheet.close();
}

els.sheetClose.addEventListener('click', closeSheet);
// The sheet's padding belongs to its body, so a click on the dialog itself is one on its backdrop.
els.sheet.addEventListener('click', (e) => {
  if (e.target === els.sheet) closeSheet();
});
els.sheet.addEventListener('close', wakeTools);

// ---- Development mode's play (stage 2) ----

/**
 * One step of a script, fed to the stage's own listeners as the browser hands them a touch or
 * the wheel: { type: 'down' | 'move' | 'up' | 'cancel' | 'wheel', id, x, y, dx, dy }, in stage
 * px; the wheel's dx and dy are its deltas. The driver checks the script first and waits between
 * the steps. Used by window.screenDev.play, in development mode only.
 */
export function playStep(step) {
  const e = {
    type: step.type, pointerId: step.id, pointerType: 'touch', button: 0, clientX: step.x, clientY: step.y,
    timeStamp: performance.now(), target: els.stage, preventDefault() {},
  };
  if (step.type === 'down') fingerDown(e);
  else if (step.type === 'move') fingerMove(e);
  else if (step.type === 'up') fingerUp(e);
  else if (step.type === 'cancel') fingerGone(e);
  else if (step.type === 'wheel') onWheel({ ...e, deltaX: step.dx, deltaY: step.dy, deltaMode: 0, ctrlKey: false });
}

/** On its way home the page shows its plain ground alone: no card, and no stage (screen.css). */
export function setHomeward(on) {
  if (on) els.root.dataset.homeward = '';
  else delete els.root.dataset.homeward;
}

// ---- Full screen ----

/** The leaveFullScreen that is still on its way, or null. */
let leaving = null;

/**
 * The installed app itself runs in full screen (the manifest's "display"). The page then asks for
 * none: each request brings up Chrome's message on how to leave, which no page can switch off.
 * The same query also holds while this page has full screen of its own, which is not meant here.
 * An app installed before the manifest said so is false until Chrome has renewed it.
 */
export const appIsFull = () =>
  !document.fullscreenElement && Boolean(window.matchMedia?.('(display-mode: fullscreen)').matches);

/**
 * Asks for full screen, unless the app runs in it, then for the orientation "any", so the view follows the phone as it is
 * held. Letting go alone would return to the manifest's portrait, hence "any" and not unlock().
 * Call it straight from the tap, before any await: Chrome grants full screen only there. The
 * promise is kept whatever Chrome says; where either is refused or isn't there, the page carries
 * on as it is. View screen asks, and so does the Control tap, since Back may have left full
 * screen and Chrome lets the orientation go with it.
 */
export async function enterFullScreen() {
  // While Chrome is still on its way out of full screen the page reads as being in it, and a
  // request made now would be skipped: the new session would run in a window. So the leaving is
  // waited for first. It is over well inside the time Chrome lets a tap ask for full screen.
  if (leaving) await leaving;
  try {
    if (!document.fullscreenElement && !appIsFull()) await els.root.requestFullscreen({ navigationUI: 'hide' });
  } catch {
    // Refused: the page stays as it is.
  }
  try {
    await window.screen.orientation.lock('any');
  } catch {
    // Refused, as outside full screen and on a desktop: the page stays as it is held.
  }
}

/** Gives the orientation back and leaves full screen. The promise is kept whatever Chrome says. */
export function leaveFullScreen() {
  const left = leave();
  leaving = left;
  left.then(() => {
    if (leaving === left) leaving = null;
  });
  return left;
}

async function leave() {
  try {
    window.screen.orientation.unlock();
  } catch {
    // Nothing was locked, or there is no lock here.
  }
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
  } catch {
    // Already out of it.
  }
}
