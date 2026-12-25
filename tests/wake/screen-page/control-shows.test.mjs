// The screen page's UI, wake/app/screen-ui.js, with control (stage 2, build step 2): what shows.
// The Control tool among stage 1's tools, the amber and grey frame, the dock and its buttons, the
// note line and the long press's dots, drawn from the views screen-view.js's screenOf gives. The
// module runs on the stand-in browser of harness.mjs, as in ui.test.mjs, and the test stands where
// the driver does: it hands over the views and reads what the UI tells it. The design's labels are
// read from screen.html itself. Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/control-shows.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { APP, advance, browser, clock, down, finger, move, up } from './harness.mjs';

browser();
const ui = await import(new URL('screen-ui.js', APP).href);
const sv = await import(new URL('screen-view.js', APP).href);
const { els } = ui;
const html = readFileSync(new URL('screen.html', APP), 'utf8');
const css = readFileSync(new URL('screen.css', APP), 'utf8').replaceAll('\r\n', '\n');

// ---- The views, as the driver gets them ----

const after = (...events) => events.reduce((model, ev) => sv.reduce(model, ev), sv.initialModel(true));
const TO_LIVE = [
  { type: 'asked', at: 0 }, { type: 'stream_open', at: 0 }, { type: 'start_sent', at: 0 }, { type: 'offer', at: 0 },
  { type: 'answer_sent', at: 0 }, { type: 'linked', at: 0 }, { type: 'state', s: 'live', at: 0 }, { type: 'frame', at: 0 },
];
const CAN = [{ type: 'can', can: 'yes' }, { type: 'ctl_state', bonded: true, allow: true }];
const TO_ASKING = [...TO_LIVE, ...CAN, { type: 'ctl_tap', at: 0 }];
const TO_ON = [
  ...TO_ASKING, { type: 'ctl_granted', g: 7, at: 0 }, { type: 'inp_open', at: 0 },
  { type: 'ctl_control', on: true, g: 7, epoch: 1, why: 'granted', keep: true, at: 0 },
];
const READY = sv.screenOf(after(), 0);
const LIVE = sv.screenOf(after(...TO_LIVE), 0);
const CAN_ASK = sv.screenOf(after(...TO_LIVE, ...CAN), 0);
const STALLED = sv.screenOf(after(...TO_LIVE, ...CAN), sv.STALL_MS);
const LOCKED = sv.screenOf(after(...TO_LIVE, ...CAN, { type: 'state', s: 'locked', at: 0 }), 0);
const ASKING = sv.screenOf(after(...TO_ASKING), 0);
const PAD = sv.screenOf(after(...TO_ON), 0);
const TOUCH = sv.screenOf(after(...TO_ON, { type: 'mode', mode: 'touch', at: 0 }), 0);
const QUICK = sv.screenOf(after(...TO_ON, { type: 'quick', open: true }), 0);
const MORE = sv.screenOf(after(...TO_ON, { type: 'more', open: true }), 0);
const HELD = sv.screenOf(after(...TO_ON, { type: 'ctl_control', on: false, g: 7, epoch: null, why: 'nosignal', keep: true, at: 0 }), 0);
const OFF = sv.screenOf(after(...TO_ON, { type: 'ctl_off', why: 'tap', at: 0 }), 0);

test('the views are what the test means them to be', () => {
  assert.deepEqual(
    [LIVE.canAsk, CAN_ASK.canAsk, STALLED.name, STALLED.canAsk, LOCKED.name, ASKING.control, PAD.control, HELD.control, OFF.control],
    [false, true, 'stalled', false, 'locked', 'asking', 'on', 'held', 'off'],
  );
});

// ---- What the UI tells the driver ----

const pressed = [];
const inputs = [];
ui.wire({
  onControl: () => pressed.push('control'),
  onMode: (mode) => pressed.push(`mode ${mode}`),
  onClose: () => pressed.push('close'),
  onQuick: (open) => pressed.push(`quick ${open}`),
  onMore: (open) => pressed.push(`more ${open}`),
  onInput: (items) => inputs.push(items),
});
const said = () => pressed.splice(0);
const sync = () => { stamp = clock.steady; };
const later = async (ms) => {
  await advance(ms);
  sync();
};

/** A live picture of 1280 x 720 on the stage of 800 x 360, at half size, the PC's pointer in its middle. */
async function picture(view) {
  ui.show(READY);
  ui.setPicture(null);
  ui.show(LIVE);
  ui.setPicture({ id: 'the PC stream' });
  els.video.videoWidth = 1280;
  els.video.videoHeight = 720;
  els.video.fire('resize');
  ui.setDesktop({ w: 1280, h: 720 });
  ui.setShape({ id: 1, w: 32, h: 32, hx: 0, hy: 0, rgba: new Uint8Array(32 * 32 * 4) });
  ui.movePointer({ visible: true, id: 1, x: 640, y: 360 });
  ui.show(view);
  await later(1000);
  said();
  inputs.splice(0);
}

/** The opening tag of the element with this id in screen.html. */
const tagOf = (id) => html.match(new RegExp(`<[a-z]+\\b[^>]*\\bid="${id}"[^>]*>`))?.[0] ?? '';
/**
 * The text between an element's tags in screen.html, without the tags inside it and without the
 * padlock's hidden words (notes.test.mjs looks at those).
 */
const textOf = (id) => {
  const found = html.match(new RegExp(`<([a-z]+)\\b[^>]*\\bid="${id}"[^>]*>([\\s\\S]*?)</\\1>`));
  return found ? found[2].replace(/<span class="sr lock-words">[^<]*<\/span>/, '').replace(/<[^>]+>/g, '').replace(/\s+/g, ' ').trim() : '';
};

// ---- The labels ----

test('every label is the design\'s own words', () => {
  // "Labels on the phone": the tool and the lit chip say Control; the switch says Pad and
  // Touch; the icons have these names for a screen reader.
  assert.equal(textOf('control'), 'Control');
  assert.equal(textOf('dockControl'), 'Control');
  assert.equal(textOf('modePad'), 'Pad');
  assert.equal(textOf('modeTouch'), 'Touch');
  assert.match(tagOf('dockKeys'), /aria-label="Keyboard"/);
  assert.match(tagOf('dockZoom'), /aria-label="Zoom in"/);
  assert.match(tagOf('dockClose'), /aria-label="Close"/);
  // The note line is read out; the frame and the ring are not.
  assert.match(tagOf('ctlNote'), /role="status"/);
  assert.match(tagOf('ctlFrame'), /aria-hidden="true"/);
  assert.match(tagOf('holdRing'), /aria-hidden="true"/);
  // The new things are on the stage, and none of them is shown before there is a reason.
  assert.match(tagOf('dockQuick'), /aria-label="Quick keys"/);
  assert.match(tagOf('dockMore'), /aria-label="More keys"/);
  assert.equal(textOf('dockMore'), '⋯');
  for (const id of ['ctlFrame', 'holdRing', 'control', 'topTools', 'dock', 'quick']) {
    assert.match(tagOf(id), /\shidden[\s>]/, id);
    assert.ok(html.indexOf(`id="${id}"`) > html.indexOf('id="stage"') && html.indexOf(`id="${id}"`) < html.indexOf('id="scanner"'), id);
  }
});

// ---- Control off: the tool ----

test('off: the Control tool is one of stage 1\'s tools, greyed until the helper can and Allow control is ticked', async () => {
  await picture(LIVE);
  assert.equal(els.control.hidden, false, 'shown whenever a picture is seen');
  assert.equal(els.control.ariaDisabled, 'true', 'greyed before hello says the helper can');
  assert.equal(els.close.hidden, false);
  assert.deepEqual([els.ctlFrame.hidden, els.dock.hidden, els.ctlNote.textContent], [true, true, '']);
  ui.show(CAN_ASK);
  assert.equal(els.control.ariaDisabled, 'false');
  assert.equal(els.control.classList.contains('asking'), false);
  // Greyed in Stalled; not shown where there is no picture to see.
  ui.show(STALLED);
  assert.deepEqual([els.control.hidden, els.control.ariaDisabled], [false, 'true']);
  ui.show(LOCKED);
  assert.equal(els.control.hidden, true);
  // A greyed tool is still pressed: the driver's note says why.
  ui.show(LIVE);
  els.control.fire('click');
  assert.deepEqual(said(), ['control']);
  // It fades and wakes with the other tools.
  await later(3000);
  assert.equal(els.stage.classList.contains('quiet'), true);
});

test('asking: the tool shows the wait, and the note line says what is waited for', async () => {
  await picture(CAN_ASK);
  ui.show(ASKING);
  assert.equal(els.control.hidden, false);
  assert.equal(els.control.classList.contains('asking'), true, 'it pulses');
  assert.equal(els.control.ariaDisabled, 'false', 'a tap gives the ask up');
  assert.equal(els.ctlNote.textContent, 'Asking the PC…');
  assert.deepEqual([els.ctlFrame.hidden, els.dock.hidden, els.close.hidden], [true, true, false]);
  // Gestures are still stage 1's, and so is the fade: the tool keeps its asking mark meanwhile.
  await later(3000);
  assert.equal(els.stage.classList.contains('quiet'), true);
  assert.equal(els.control.classList.contains('asking'), true);
});

// ---- Control on or held: the frame and the dock ----

test('on: the amber frame, the dock, and the lit chip and ✕ where the tool and stage 1\'s close were', async () => {
  await picture(LIVE);
  assert.equal(els.topTools.hidden, true, 'off, the tool and stage 1\'s close are there');
  await picture(PAD);
  assert.equal(els.topTools.hidden, false, 'the chip and the ✕');
  assert.equal(els.ctlFrame.hidden, false);
  assert.equal(els.ctlFrame.classList.contains('held'), false, 'amber');
  assert.equal(els.dock.hidden, false);
  assert.deepEqual([els.control.hidden, els.close.hidden], [true, true]);
  assert.equal(els.ctlNote.textContent, "You're in control.");
  assert.equal(els.ctlNote.hidden, false);
  assert.deepEqual([els.modePad.ariaPressed, els.modeTouch.ariaPressed], ['true', 'false']);
  assert.match(tagOf('dockControl'), /aria-pressed="true"/, 'the chip is lit');
  assert.doesNotMatch(tagOf('dockKeys'), /\sdisabled[\s>]/, 'the keyboard is there since step 3: the button is alive');
  assert.equal(els.stage.classList.contains('quiet'), false, 'the pill does not fade while a tap is a click');
  ui.show(TOUCH);
  assert.deepEqual([els.modePad.ariaPressed, els.modeTouch.ariaPressed], ['false', 'true']);
  // Held: the grey frame, and the dock stays.
  ui.show(HELD);
  assert.deepEqual([els.ctlFrame.hidden, els.ctlFrame.classList.contains('held'), els.dock.hidden], [false, true, false]);
  assert.equal(els.topTools.hidden, false);
  // Off again: stage 1's tools, with the note of how it went off.
  ui.show(OFF);
  assert.deepEqual([els.ctlFrame.hidden, els.dock.hidden, els.control.hidden, els.close.hidden], [true, true, false, false]);
  assert.equal(els.topTools.hidden, true);
  assert.equal(els.ctlNote.textContent, 'Control is off.');
});

test('the buttons with control on: the chip and the close, Pad and Touch, Quick and ⋯', async () => {
  await picture(PAD);
  els.dockControl.fire('click');
  els.modeTouch.fire('click');
  els.modePad.fire('click');
  els.dockClose.fire('click');
  assert.deepEqual(said(), ['control', 'mode touch', 'mode pad', 'close']);
  // The keyboard's button tells the driver nothing: it focuses the hidden box
  // (control-keyboard.test.mjs).
  els.dockKeys.fire('click');
  assert.deepEqual(said(), []);
  // Quick and ⋯ open and close, and each is lit while its own is open.
  assert.deepEqual([els.dockQuick.ariaPressed, els.keyQuick.ariaPressed, els.dockMore.ariaPressed], ['false', 'false', 'false']);
  els.dockQuick.fire('click');
  els.dockMore.fire('click');
  assert.deepEqual(said(), ['quick true', 'more true']);
  ui.show(QUICK);
  assert.deepEqual([els.dockQuick.ariaPressed, els.keyQuick.ariaPressed, els.dockMore.ariaPressed], ['true', 'true', 'false']);
  els.dockQuick.fire('click');
  els.keyQuick.fire('click');
  ui.show(MORE);
  assert.deepEqual([els.dockQuick.ariaPressed, els.keyQuick.ariaPressed, els.dockMore.ariaPressed], ['false', 'false', 'true']);
  els.dockMore.fire('click');
  assert.deepEqual(said(), ['quick false', 'quick false', 'more false']);
  // Pressing any of them never takes the focus or closes a keyboard: the press's default is stopped.
  for (const bar of [els.dock, els.topTools, els.quick]) {
    let stopped = 0;
    bar.fire('pointerdown', { preventDefault: () => { stopped += 1; } });
    assert.equal(stopped, 1, bar.id);
  }
});

test('a press on the dock, the top right or Quick never reaches the gesture sorter, not even with a finger resting on the picture', async () => {
  await picture(PAD);
  for (const button of [
    els.dockControl, els.modeTouch, els.dockZoom, els.dockClose, els.dockKeys, els.dockQuick, els.dockMore, els.chipCopy,
  ]) {
    down(700, 330, 3, { target: button });
    stamp += 40;
    up(700, 330, 3, { target: button });
    stamp += 60;
  }
  // Anywhere in them, between their buttons, too. (The stand-in's elements have no parents: each
  // answers for itself as the browser's closest would.)
  for (const [bar, own] of [[els.dock, '.dock'], [els.topTools, '.top-tools'], [els.quick, '.quick']]) {
    bar.closest = (sel) => (sel === own ? bar : null);
    els.stage.fire('pointerdown', { ...finger(700, 330, 4), target: bar });
    stamp += 40;
    up(700, 330, 4);
    stamp += 60;
  }
  assert.deepEqual(inputs.splice(0), [], 'no click on the PC');
  // A finger rests on the picture; a tap on the chip doesn't end its stroke or click.
  down(400, 180, 1);
  stamp += 20;
  down(700, 330, 2, { target: els.dockControl });
  stamp += 20;
  up(700, 330, 2, { target: els.dockControl });
  move(420, 180, 1); // past the slop: the stroke starts here
  stamp += 8;
  move(440, 180, 1);
  assert.equal(inputs.length, 1, 'the stroke goes on');
  assert.equal(inputs[0][0].type, 'place');
  up(440, 180, 1);
  assert.deepEqual(inputs.splice(1), [], 'the end of the stroke clicks nothing');
});

test('⤢ switches between the whole desktop and 2x, around the pointer in Pad and the stage\'s middle in Touch', async () => {
  await picture(PAD);
  assert.equal(els.dockZoom.ariaLabel, 'Zoom in');
  // The pointer is at the desktop's middle, seen at 400, 180: 2x around it.
  els.dockZoom.fire('click');
  assert.equal(els.picture.style.transform, 'translate(-320px, -180px) scale(2)');
  assert.equal(els.picture.classList.contains('glide'), true, 'with stage 1\'s glide');
  assert.equal(els.dockZoom.ariaLabel, 'Whole desktop');
  els.dockZoom.fire('click');
  assert.equal(els.picture.style.transform, 'translate(0px, 0px) scale(1)');
  assert.equal(els.dockZoom.ariaLabel, 'Zoom in');
  // Pad: the pointer moved to the desktop's top left corner first.
  ui.movePointer({ visible: true, id: 1, x: 0, y: 0 });
  els.dockZoom.fire('click');
  assert.equal(els.picture.style.transform, 'translate(-80px, 0px) scale(2)');
  els.dockZoom.fire('click');
  // Touch: the stage's middle, wherever the pointer is.
  ui.show(TOUCH);
  els.dockZoom.fire('click');
  assert.equal(els.picture.style.transform, 'translate(-320px, -180px) scale(2)');
  els.dockZoom.fire('click');
  assert.equal(inputs.length, 0, 'nothing goes to the PC');
});

/** What the long press's dots do: nothing (null), or 'drawing' or 'taken', and whether they are the finger's size. */
const dots = () => {
  const { hidden, classList } = els.holdRing;
  if (hidden) return null;
  const doing = ['drawing', 'taken'].filter((name) => classList.contains(name)).join(' ');
  return `${doing}${classList.contains('at-finger') ? ' at the finger' : ''}`;
};

test('the long press\'s dots: lit from 300 ms to 450, at the pointer in Pad and, larger, at the finger in Touch', async () => {
  await picture(PAD);
  assert.equal(dots(), null);
  down(500, 300);
  // At the pointer (the desktop's middle, seen at 400, 180), not at the finger.
  assert.equal(dots(), 'drawing');
  assert.equal(els.holdRing.style.transform, 'translate(400px, 180px)');
  assert.equal(els.holdRing.style.animationDelay, '300ms');
  assert.equal(els.holdRing.style.animationDuration, '150ms');
  // A tap takes them away at once, and so does a move past the slop: neither plays the taking.
  stamp += 40;
  up(500, 300);
  assert.equal(dots(), null);
  ui.show(TOUCH);
  stamp += 100;
  down(250, 120);
  assert.equal(dots(), 'drawing at the finger');
  assert.equal(els.holdRing.style.transform, 'translate(250px, 120px)');
  move(270, 120);
  assert.equal(dots(), null);
  up(270, 120);
  ui.show(PAD);
  stamp += 100;
  down(500, 300);
  assert.equal(dots(), 'drawing', 'the pointer\'s size again');
  up(500, 300);
  inputs.splice(0);
  // Off: no dots at all.
  ui.show(OFF);
  down(250, 120);
  assert.equal(dots(), null);
  up(250, 120);
});

test('when the hold takes, the dots play their end once and nothing is left, even with the finger still down', async () => {
  await picture(PAD);
  down(500, 300);
  await later(449);
  assert.equal(dots(), 'drawing');
  await later(1);
  assert.equal(dots(), 'taken');
  await later(399);
  assert.equal(dots(), 'taken');
  await later(1);
  assert.equal(dots(), null, 'gone, and the drag is still held');
  up(500, 300);
  assert.equal(dots(), null);
  // A lift right after the taking does not cut it short, and neither does a move past the slop in Touch.
  sync();
  down(500, 300);
  await later(450);
  up(500, 300);
  assert.equal(dots(), 'taken');
  await later(400);
  assert.equal(dots(), null);
  ui.show(TOUCH);
  sync();
  down(250, 120);
  await later(450);
  move(290, 120);
  assert.equal(dots(), 'taken at the finger');
  await later(400);
  assert.equal(dots(), null);
  up(290, 120);
  // A new touch during the play starts its own dots, and the old play's end does not take them away.
  await later(1000);
  down(250, 120);
  await later(450);
  up(250, 120);
  await later(200);
  down(250, 120);
  assert.equal(dots(), 'drawing at the finger');
  await later(250);
  assert.equal(dots(), 'drawing at the finger');
  up(250, 120);
  assert.equal(dots(), null);
  inputs.splice(0);
  ui.show(OFF);
});

test('a hold that is refused draws no dots and plays nothing', async () => {
  await picture(HELD);
  down(500, 300);
  assert.equal(dots(), null);
  await later(450);
  assert.equal(dots(), null);
  up(500, 300);
  assert.equal(dots(), null);
  ui.show(OFF);
});

/** The declarations of the first rule with exactly this selector, or of these @keyframes. */
const ruleOf = (selector, from = css) => from.slice(from.indexOf(`${selector} {`)).match(/^[^{]*\{((?:[^{}]|\{[^{}]*\})*)\}/)?.[1] ?? '';

test('the dots in the stylesheet: twelve, unseen until the start, lit in twelve steps, and the end as long as the page waits', () => {
  // One circle of twelve units: a dash of no length with round ends each is a dot.
  assert.equal([...html.matchAll(/<circle cx="24" cy="24" r="19" pathLength="12"><\/circle>/g)].length, 2, 'a dim set and a lit one');
  assert.match(ruleOf('.hold-ring circle'), /stroke-dasharray: 0 1;/);
  assert.match(ruleOf('.hold-ring circle'), /stroke-linecap: round;/);
  assert.match(ruleOf('.hold-ring circle'), /drop-shadow/, 'seen on a white window too');
  assert.match(ruleOf('@property --hold-angle'), /syntax: '<angle>';/);
  // Before the start nothing at all shows.
  assert.match(ruleOf('@keyframes hold-dim'), /^\s*0% \{ opacity: 0; \}/);
  assert.match(ruleOf('@keyframes hold-light'), /^\s*0% \{ opacity: 0; --hold-angle: 0deg; \}/);
  assert.match(ruleOf('.hold-ring.drawing .hold-lit'), /animation-timing-function: steps\(12\);/);
  for (const part of ['.hold-ring.drawing .hold-dim', '.hold-ring.drawing .hold-lit']) {
    assert.match(ruleOf(part), /animation-delay: inherit;/, part);
    assert.match(ruleOf(part), /animation-duration: inherit;/, part);
    assert.match(ruleOf(part), /animation-fill-mode: both;/, part);
  }
  assert.match(ruleOf('.hold-ring'), /width: 2\.25rem;/);
  assert.match(ruleOf('.hold-ring.at-finger'), /width: 3rem;/);
  for (const part of ['.hold-lit', '.hold-wave', '.hold-spot']) {
    assert.match(ruleOf(`.hold-ring.taken ${part}`), /animation: hold-[a-z]+ 400ms [^;]*both;/, part);
  }
  // Less motion: no growing ring, no scaling, and the lit dots all at once.
  const less = css.slice(css.indexOf('@media (prefers-reduced-motion: reduce)'));
  assert.match(ruleOf('.hold-ring.drawing .hold-lit', less), /animation-name: hold-all;/);
  assert.match(ruleOf('.hold-ring.taken .hold-spot', less), /animation-name: hold-fade;/);
  assert.doesNotMatch(ruleOf('@keyframes hold-fade'), /scale/);
  assert.match(less, /\.hold-ring\.taken \.hold-lit,\s*\.hold-ring\.taken \.hold-wave \{ animation: none; \}/);
});

test('upright, while the dock shows, the key row does not repeat its Quick and its ⋯; on its side it keeps them', () => {
  // Seen in the pane, upright with the panel open: the row's two pinned buttons sat right above
  // the dock's own. On its side the dock shows with the keyboard open too, and the keyboard covers
  // the dock's Quick: there the row's own is the only one in reach.
  const blocks = /@media \(orientation: portrait\) \{\n([\s\S]*?)\n\}/g;
  const upright = [...css.matchAll(blocks)].map((m) => m[1]).join('\n');
  const rest = css.replace(blocks, '').replace(/\/\*[\s\S]*?\*\//g, '');
  assert.match(
    upright,
    /\.stage:has\(\.dock:not\(\[hidden\]\)\) \.key-quick,\s*\.stage:has\(\.dock:not\(\[hidden\]\)\) \.key-more \{ display: none; \}/,
  );
  const hiding = [...rest.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
    .filter(([, selector, body]) => /\.key-(quick|more)\b/.test(selector) && /display: none|visibility: hidden/.test(body))
    .map(([, selector]) => selector.trim());
  assert.deepEqual(hiding, [], 'only upright are they hidden');
  // With the two gone, the ten keys fit a 360 px phone with no scrolling: 10 x (2rem + 0.125rem).
  // Only the row's own keys: the ⋯ panel's keep their size.
  const fit = ruleOf('.stage:has(.dock:not([hidden])) .key-keys .key', upright);
  assert.match(fit, /min-width: 2rem;/);
  assert.match(fit, /margin-inline: 0\.0625rem;/);
  assert.doesNotMatch(css, /\.stage:has\(\.dock:not\(\[hidden\]\)\) \.key \{/);
});
