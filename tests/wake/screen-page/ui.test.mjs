// The screen page's UI, wake/app/screen-ui.js, by itself: the elements it reads, every card and
// every stage state it draws from a view, what it reports as pressed, the scanner, the test
// panel, the line for a screen reader and where the focus goes; then the picture: its fit, the
// gestures that zoom and pan it, the pill and the close button fading over it, its frames, the
// pointer, the pill's sheet and full screen. The module runs in Node on the stand-in browser
// of harness.mjs (a faked DOM with the ids of screen.html, which counts what is written to it,
// and timers that move only when the test moves them). The driver, screen.js, is not loaded:
// the test stands where it does, and hands over views as screen-view.js's reduce and screenOf
// make them. Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/ui.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  APP, VIEW, advance, browser, dom, focusedEl, hide, keys, root, seen, settle, timers, unhide, winListeners,
  finger, down, move, up, tap, wait,
} from './harness.mjs';

const nav = browser();
const ui = await import(new URL('screen-ui.js', APP).href);
const sv = await import(new URL('screen-view.js', APP).href);
const logic = await import(new URL('screen-logic.js', APP).href);
const { els } = ui;
const css = readFileSync(new URL('screen.css', APP), 'utf8');

// ---- The views, as the driver gets them ----

/** The model of a paired page after these events. */
const after = (...events) => events.reduce((model, ev) => sv.reduce(model, ev), sv.initialModel(true));
const ASKED = { type: 'asked', at: 0 };
const TO_LINKING = [ASKED, { type: 'stream_open' }, { type: 'start_sent', at: 0 }, { type: 'offer' }];
const TO_UP = [...TO_LINKING, { type: 'answer_sent', at: 0 }, { type: 'linked', at: 0 }];
const TO_LIVE = [...TO_UP, { type: 'state', s: 'live', at: 0 }, { type: 'frame', at: 0 }];
/** A linked session in which the helper has said this state. */
const helperSays = (s) => sv.screenOf(after(...TO_UP, { type: 'state', s, at: 0 }), 0);
/** A session that ended for this reason. */
const ending = (why) => sv.screenOf(after(ASKED, { type: 'end', why }), 0);

const UNPAIRED = sv.screenOf(sv.initialModel(false), 0);
const READY = sv.screenOf(after(), 0);
const ASKING = sv.screenOf(after(ASKED), 0);
const LINKING = sv.screenOf(after(...TO_LINKING), 0);
const LIVE = sv.screenOf(after(...TO_LIVE), 0);
const STALLED = sv.screenOf(after(...TO_LIVE), sv.STALL_MS);
const RESUMING = sv.screenOf(after(...TO_LIVE, { type: 'hidden', wall: 0 }, { type: 'visible', at: 0 }), 0);
const LOCKED = helperSays('locked');
const SECURE = helperSays('secure');
const NO_SIGNAL = helperSays('nosignal');
/** The second start in a row that the PC didn't answer: Try again, with Scan code and the wake link beside it. */
const NO_ANSWER_TWICE = sv.screenOf(after(ASKED, { type: 'end', why: 'reply' }, ASKED, { type: 'end', why: 'reply' }), 0);

const has = (el, name) => el.classList.contains(name);
const camera = () => ({ id: 'the camera' });

// ---- The page and its stylesheet ----

test('every id the module reads is in the page', () => {
  for (const [name, el] of Object.entries(els)) assert.ok(el, `els.${name} is missing from screen.html`);
  assert.equal(els.root, root);
});

test('every class a view puts on the page has a rule in the stylesheet', () => {
  for (const rule of ['.title.long', '.stage-words.long', '.stage-words.rise', '.stage.seen', '.stage.seen.dim']) {
    assert.ok(css.includes(rule), `no rule for ${rule}`);
  }
  // The HDR note has its class from the page itself, and is not drawn where no picture is seen.
  for (const rule of ['.hdr-note {', '.stage:not(.seen) .hdr-note']) assert.ok(css.includes(rule), `no rule for ${rule}`);
});

test('the page says which build it is, on the card and in the picture sheet', () => {
  const html = readFileSync(new URL('screen.html', APP), 'utf8');
  const inside = (id, from, to) => {
    const at = html.indexOf(`id="${id}"`);
    return at > html.indexOf(from) && at < html.indexOf(to);
  };
  assert.ok(els.pageBuild, 'a place for it on the card');
  assert.ok(els.sheetBuild, 'a place for it in the sheet');
  assert.ok(inside('pageBuild', '<main id="card"', '</main>'), 'the first is on the card');
  assert.ok(inside('sheetBuild', '<dialog id="sheet"', '<dialog id="ask"'), 'the second is in the sheet');
  for (const el of [els.pageBuild, els.sheetBuild]) {
    assert.equal(el.textContent, `Page ${logic.PAGE_BUILD}`);
    assert.equal(el.hidden, false);
  }
});

// ---- The cards ----

test('Not paired shows the steps and the Scan code button', () => {
  // This is the first view the module draws.
  ui.show(UNPAIRED);
  assert.equal(root.dataset.state, 'unpaired');
  assert.equal(els.card.hidden, false);
  assert.equal(els.stage.hidden, true);
  assert.equal(els.title.textContent, 'Pair');
  assert.equal(has(els.title, 'long'), false);
  assert.equal(els.words.textContent, "Pair this phone with your PC's screen");
  assert.equal(els.words.hidden, false);
  assert.equal(els.steps.hidden, false);
  // The steps say where the code is found, so the view's one-line path is not drawn beside them.
  assert.equal(els.detail.textContent, '');
  assert.equal(els.detail.hidden, true);
  assert.equal(els.mainButton.textContent, 'Scan code');
  assert.equal(els.mainButton.hidden, false);
  assert.equal(els.dial.hidden, true);
  assert.equal(els.scanButton.hidden, true);
  assert.equal(els.wakeLink.hidden, true);
  assert.equal(focusedEl(), null, 'the first view takes no focus');
});

test('Ready shows the dial with View screen, and no words', () => {
  ui.show(UNPAIRED);
  ui.show(READY);
  assert.equal(root.dataset.state, 'ready');
  assert.equal(els.card.hidden, false);
  assert.equal(els.stage.hidden, true);
  assert.equal(els.title.textContent, 'Ready');
  assert.equal(has(els.title, 'long'), false);
  assert.equal(els.words.hidden, true);
  assert.equal(els.detail.hidden, true);
  assert.equal(els.steps.hidden, true);
  assert.equal(els.dial.hidden, false);
  assert.equal(els.mainButton.hidden, true);
  assert.equal(els.scanButton.hidden, true);
  assert.equal(els.wakeLink.hidden, true);
});

test('Error and Ended show their words, with the detail and the buttons the ending asks for', () => {
  ui.show(ending('link'));
  assert.equal(root.dataset.state, 'error');
  assert.equal(els.card.hidden, false);
  assert.equal(els.title.textContent, 'No picture');
  assert.equal(has(els.title, 'long'), true, 'a long title is set smaller');
  assert.equal(els.words.textContent, "Couldn't link to the PC. Is the phone on the home Wi-Fi?");
  assert.equal(els.words.hidden, false);
  assert.equal(els.detail.textContent, 'RigWake Screen must be installed on the PC.');
  assert.equal(els.detail.hidden, false);
  assert.equal(els.steps.hidden, true);
  assert.equal(els.dial.hidden, true);
  assert.equal(els.mainButton.textContent, 'Try again');
  assert.equal(els.mainButton.hidden, false);
  assert.equal(els.scanButton.hidden, true);
  assert.equal(els.wakeLink.hidden, true);

  ui.show(ending('picture'));
  assert.equal(root.dataset.state, 'ended');
  assert.equal(els.title.textContent, 'Ended');
  assert.equal(has(els.title, 'long'), false);
  assert.equal(els.words.textContent, 'The picture stopped.');
  assert.equal(els.detail.textContent, '');
  assert.equal(els.detail.hidden, true);
  assert.equal(els.mainButton.textContent, 'View again');

  // The wake link alone, then Scan code and the wake link together.
  ui.show(ending('cap'));
  assert.equal(els.words.textContent, 'No more screen sessions today. The wake button still works.');
  assert.equal(els.wakeLink.hidden, false);
  assert.equal(els.scanButton.hidden, true);
  ui.show(NO_ANSWER_TWICE);
  assert.equal(els.mainButton.textContent, 'Try again');
  assert.equal(els.scanButton.hidden, false);
  assert.equal(els.wakeLink.hidden, false);

  // When Scan code is the main button there is no second one beside it.
  ui.show(ending('unpaired'));
  assert.equal(root.dataset.state, 'ended');
  assert.equal(els.words.textContent, 'This phone is no longer paired');
  assert.equal(els.mainButton.textContent, 'Scan code');
  assert.equal(els.mainButton.hidden, false);
  assert.equal(els.scanButton.hidden, true);
});

test('the main button says which of its four kinds was pressed', () => {
  const pressed = [];
  ui.wire({ onMain: (kind) => pressed.push(kind) });
  ui.show(UNPAIRED);
  els.mainButton.fire('click');
  ui.show(READY);
  els.view.fire('click');
  ui.show(ending('picture'));
  els.mainButton.fire('click');
  ui.show(ending('link'));
  els.mainButton.fire('click');
  assert.deepEqual(pressed, ['scan', 'view', 'again', 'try']);
  // A card with no main button shows neither of the two, and neither says anything.
  ui.show({ ...READY, button: null });
  assert.equal(els.mainButton.hidden, true);
  assert.equal(els.dial.hidden, true);
  els.mainButton.fire('click');
  els.view.fire('click');
  assert.equal(pressed.length, 4);
  ui.wire({});
});

test('what a scan said stays on its card, and goes when the card changes', () => {
  ui.show(UNPAIRED);
  ui.setPairMessage('This browser cannot scan.');
  assert.equal(els.pairMsg.textContent, 'This browser cannot scan.');
  // The same card drawn again for another reason keeps it.
  ui.show({ ...UNPAIRED, wake: true });
  assert.equal(els.pairMsg.textContent, 'This browser cannot scan.');
  ui.setPairMessage(null);
  assert.equal(els.pairMsg.textContent, '');
  ui.setPairMessage('This browser cannot scan.');
  ui.show(READY);
  assert.equal(els.pairMsg.textContent, '');
});

// ---- The stage ----

test('every stage state shows its words over the stage', () => {
  ui.show(READY);
  const states = [
    [ASKING, 'asking', 'Asking the PC…', false],
    [LINKING, 'linking', 'Linking…', false],
    [LOCKED, 'locked', 'The PC is locked', false],
    [SECURE, 'locked', 'Windows is asking for permission at the PC', true],
    [NO_SIGNAL, 'nosignal', 'No picture from the PC right now.', true],
    [RESUMING, 'resuming', 'Resuming…', false],
    [STALLED, 'stalled', 'Reconnecting…', false],
  ];
  for (const [view, name, words, long] of states) {
    ui.show(view);
    assert.equal(root.dataset.state, name);
    assert.equal(els.card.hidden, true, `${name}: the card is away`);
    assert.equal(els.stage.hidden, false, `${name}: the stage is shown`);
    assert.equal(els.stageWords.textContent, words);
    assert.equal(els.note.hidden, false, `${name}: the words are shown`);
    assert.equal(has(els.stageWords, 'long'), long, `${name}: long words are set smaller`);
    assert.equal(has(els.stageWords, 'rise'), true, `${name}: new words rise in`);
  }
  // A live picture has no words over it.
  ui.show(LIVE);
  assert.equal(root.dataset.state, 'live');
  assert.equal(els.stage.hidden, false);
  assert.equal(els.stageWords.textContent, '');
  assert.equal(els.note.hidden, true);
});

test('the picture is seen once there is one, and dimmed while it is stalled or resuming', () => {
  const looks = [
    [ASKING, false, false], [LINKING, false, false], [LOCKED, false, false], [NO_SIGNAL, false, false],
    [LIVE, true, false], [STALLED, true, true], [RESUMING, true, true], [LIVE, true, false],
  ];
  for (const [view, seenNow, dim] of looks) {
    ui.show(view);
    assert.equal(has(els.stage, 'seen'), seenNow, `${view.name}: seen`);
    assert.equal(has(els.stage, 'dim'), dim, `${view.name}: dim`);
  }
});

test('the close button is there whenever the view asks for it', () => {
  for (const view of [ASKING, LINKING, LOCKED, SECURE, NO_SIGNAL, RESUMING, STALLED, LIVE]) {
    ui.show(view);
    assert.equal(els.close.hidden, false, view.name);
  }
  ui.show({ ...ASKING, close: false });
  assert.equal(els.close.hidden, true);
  ui.show(ASKING);
  assert.equal(els.close.hidden, false);
});

test('the view that is already drawn is not drawn again', () => {
  // On a card.
  ui.show(UNPAIRED);
  ui.show(READY);
  let before = dom.writes;
  for (let i = 0; i < 10; i++) ui.show({ ...READY });
  assert.equal(dom.writes, before, 'ten clock ticks on Ready write nothing');
  // On the stage.
  ui.show(LIVE);
  before = dom.writes;
  for (let i = 0; i < 10; i++) ui.show({ ...LIVE });
  assert.equal(dom.writes, before, 'ten clock ticks on a live picture write nothing');
  // No view at all is nothing to draw.
  ui.show(null);
  ui.show(undefined);
  assert.equal(dom.writes, before);
  assert.equal(root.dataset.state, 'live');
  // One field that differs is a view to draw.
  ui.show(STALLED);
  assert.ok(dom.writes > before);
  assert.equal(root.dataset.state, 'stalled');
});

// ---- What was pressed ----

test('each thing that can be pressed calls its own one of the six callbacks', () => {
  const pressed = [];
  ui.wire({
    onMain: (kind) => pressed.push(`main ${kind}`),
    onScan: () => pressed.push('scan'),
    onClose: () => pressed.push('close'),
    onScanCancel: () => pressed.push('cancel'),
    onPill: () => pressed.push('pill'),
    onTest: (text) => pressed.push(`test ${text}`),
  });
  ui.show(NO_ANSWER_TWICE);
  els.mainButton.fire('click');
  els.scanButton.fire('click');
  els.close.fire('click');
  els.scanCancel.fire('click');
  els.pill.fire('click');
  for (const key of keys) key.fire('click');
  assert.deepEqual(pressed, [
    'main try', 'scan', 'close', 'cancel', 'pill',
    'test drop 5', 'test drop 19', 'test drop 25', 'test lock on', 'test lock off', 'test stop', 'test quit',
  ]);

  // Wiring again replaces all six: one that is left out is simply not called.
  pressed.length = 0;
  ui.wire({ onClose: () => pressed.push('the second close') });
  els.mainButton.fire('click');
  els.scanButton.fire('click');
  els.close.fire('click');
  els.scanCancel.fire('click');
  els.pill.fire('click');
  keys[0].fire('click');
  assert.deepEqual(pressed, ['the second close']);
  ui.wire({});
});

// ---- The scanner ----

test('the scanner covers the card with the camera, and gives the card back', async () => {
  ui.show(READY);
  const stream = camera();
  const playing = ui.showScanner(stream);
  assert.equal(els.scanner.hidden, false);
  assert.equal(els.card.hidden, true);
  assert.equal(els.stage.hidden, true);
  assert.equal(ui.scanSource(), els.scanVideo);
  assert.equal(els.scanVideo.srcObject, stream);
  assert.equal(els.scanVideo.paused, false, 'the camera picture is started');
  await playing;
  // A card drawn while the scanner is up stays under it.
  ui.show(UNPAIRED);
  assert.equal(root.dataset.state, 'unpaired');
  assert.equal(els.card.hidden, true);
  await ui.showScanner(null);
  assert.equal(els.scanner.hidden, true);
  assert.equal(els.card.hidden, false);
  assert.equal(els.scanVideo.srcObject, null);
  // Leaving a scanner that is not up, under a stage view, leaves the card away.
  ui.show(ASKING);
  await ui.showScanner(null);
  assert.equal(els.scanner.hidden, true);
  assert.equal(els.card.hidden, true);
});

test('the scanner has a line of its own, which goes with it, and the card keeps its line', async () => {
  ui.show(UNPAIRED);
  ui.setPairMessage('That is not a RigWake Screen code.');
  await ui.showScanner(camera());
  ui.setScanMessage('Point at the code in RigWake Setup.');
  assert.equal(els.scanMsg.textContent, 'Point at the code in RigWake Setup.');
  assert.equal(els.pairMsg.textContent, 'That is not a RigWake Screen code.');
  ui.setScanMessage(null);
  assert.equal(els.scanMsg.textContent, '');
  ui.setScanMessage('Point at the code in RigWake Setup.');
  await ui.showScanner(null);
  assert.equal(els.scanMsg.textContent, '');
  assert.equal(els.pairMsg.textContent, 'That is not a RigWake Screen code.');
});

test('a camera picture that will not play still shows the scanner', async () => {
  ui.show(UNPAIRED);
  els.scanVideo.play = () => Promise.reject(new DOMException('Not allowed', 'NotAllowedError'));
  await ui.showScanner(camera()); // The promise is kept all the same.
  assert.equal(els.scanner.hidden, false);
  delete els.scanVideo.play;
  await ui.showScanner(null);
  assert.equal(els.scanner.hidden, true);
});

// ---- The small things ----

test('the test panel is shown only when it is asked for', () => {
  assert.equal(els.panel.hidden, true, 'no view drawn so far has shown it');
  ui.showPanel();
  assert.equal(els.panel.hidden, false);
});

/** The text inside every block of the stylesheet that opens with `head`, joined. */
function blocksOf(text, head) {
  const found = [];
  for (let at = text.indexOf(head); at !== -1; at = text.indexOf(head, at + 1)) {
    const open = text.indexOf('{', at);
    let depth = 0;
    for (let i = open; i < text.length; i += 1) {
      if (text[i] === '{') depth += 1;
      if (text[i] === '}' && (depth -= 1) === 0) {
        found.push(text.slice(open + 1, i));
        break;
      }
    }
  }
  return found.join('\n');
}

/** The declarations of the first rule for `selector` in `text`, as { property: value }, or null. */
function ruleOf(text, selector) {
  const at = text.indexOf(`${selector} {`);
  if (at === -1) return null;
  const body = text.slice(text.indexOf('{', at) + 1, text.indexOf('}', at));
  const pairs = body.split(';').map((d) => d.trim()).filter(Boolean).map((d) => [d.slice(0, d.indexOf(':')).trim(), d.slice(d.indexOf(':') + 1).trim()]);
  return Object.fromEntries(pairs);
}

test('the test panel starts closed behind its Test label, and keeps clear of the dock', () => {
  // The first live run: open, its buttons sat over the dock and the lower half of the picture in
  // a phone-shaped window, so the dock couldn't be tapped. A tap on the label opens it.
  const markup = readFileSync(new URL('screen.html', APP), 'utf8');
  const tag = markup.match(/<details id="panel"[^>]*>/)?.[0];
  assert.ok(tag, 'the panel is a details element');
  assert.doesNotMatch(tag, /\sopen[\s>]/, 'closed until its label is tapped');
  assert.match(markup, /<details id="panel"[^>]*>\s*<summary>Test<\/summary>/);
  // While the dock shows, the panel sits above it when it runs along the bottom (upright), and
  // stops short of it when it runs down the right edge (on its side), by the dock's own size.
  const inner = (value) => value.replace(/^calc\((.*)\)$/, '$1');
  const upright = blocksOf(css, '@media (orientation: portrait) {');
  const sideways = blocksOf(css, '@media (orientation: landscape) {');
  const PANEL = 'body:has(.dock:not([hidden])) .panel';
  const tall = inner(ruleOf(upright, '.dock').height);
  assert.equal(tall, '3.5rem + env(safe-area-inset-bottom)');
  assert.ok(ruleOf(upright, PANEL)?.bottom?.includes(tall), 'upright: above the dock');
  const wide = inner(ruleOf(sideways, '.dock').width);
  assert.equal(wide, '3.5rem + env(safe-area-inset-right)');
  assert.ok(ruleOf(sideways, PANEL)?.['max-width']?.includes(wide), 'on its side: short of the dock');
});

test('a screen reader is told of each change of state, once', () => {
  const told = () => els.announce.textContent;
  ui.show(UNPAIRED);
  ui.show(READY);
  assert.equal(told(), 'Ready.');
  ui.show(UNPAIRED);
  assert.equal(told(), "Pair this phone with your PC's screen");
  // A card's detail is said with its words.
  ui.show(ending('link'));
  assert.equal(told(), "Couldn't link to the PC. Is the phone on the home Wi-Fi? RigWake Screen must be installed on the PC.");
  ui.show(ASKING);
  assert.equal(told(), 'Asking the PC…');
  ui.show(LIVE);
  assert.equal(told(), 'The picture is live.');
  ui.show(STALLED);
  assert.equal(told(), 'Reconnecting…');
  // The same state with the same words, drawn again for another reason, is not said again.
  ui.announce('');
  ui.show({ ...STALLED, dim: false });
  ui.show(STALLED);
  assert.equal(told(), '');
  // The same state with other words is.
  ui.show(LOCKED);
  assert.equal(told(), 'The PC is locked');
  ui.show(SECURE);
  assert.equal(told(), 'Windows is asking for permission at the PC');
  // The driver's own lines go the same way.
  ui.announce('Hello');
  assert.equal(told(), 'Hello');
  ui.announce(null);
  assert.equal(told(), '');
});

test('buzz gives one tick, and does nothing where the browser will not vibrate', () => {
  const ticks = seen.vibrations;
  ui.buzz();
  assert.equal(seen.vibrations, ticks + 1);
  const { vibrate } = nav;
  nav.vibrate = () => { throw new DOMException('Not allowed', 'NotAllowedError'); };
  ui.buzz();
  delete nav.vibrate;
  ui.buzz();
  nav.vibrate = vibrate;
  assert.equal(seen.vibrations, ticks + 1);
});

// ---- The focus ----

test('the focus goes to the close button on the stage, and back to the main button on a card', () => {
  ui.show(READY);
  ui.show(ASKING);
  assert.equal(focusedEl(), els.close);
  ui.show(LINKING);
  assert.equal(focusedEl(), els.close);
  ui.show(ending('link'));
  assert.equal(focusedEl(), els.mainButton, 'Try again');
  ui.show(ASKING);
  assert.equal(focusedEl(), els.close);
  ui.show(READY);
  assert.equal(focusedEl(), els.view, 'View screen');
  // A close button that is not shown is not given it.
  ui.show({ ...ASKING, close: false });
  assert.equal(focusedEl(), els.view);
});

test('the focus is never left on a button that the new card hides', () => {
  // A scan pairs the phone: Scan code had the focus, and Ready puts its dial there.
  ui.show(UNPAIRED);
  els.mainButton.focus();
  ui.show(READY);
  assert.equal(focusedEl(), els.view);
  // The extra Scan code button goes with the card that had it.
  ui.show(NO_ANSWER_TWICE);
  els.scanButton.focus();
  ui.show(ending('link'));
  assert.equal(focusedEl(), els.mainButton);
  // A focus on something that is still shown is left where it is.
  els.brand.focus();
  ui.show(ending('picture'));
  assert.equal(focusedEl(), els.brand);
});

test('the scanner takes the focus to Cancel, and gives it back to the main button', async () => {
  ui.show(UNPAIRED);
  els.mainButton.focus();
  await ui.showScanner(camera());
  assert.equal(focusedEl(), els.scanCancel);
  await ui.showScanner(null);
  assert.equal(focusedEl(), els.mainButton);
  ui.show(READY);
  await ui.showScanner(camera());
  await ui.showScanner(null);
  assert.equal(focusedEl(), els.view);
});

// ---- The picture: its fit ----

const quiet = () => has(els.stage, 'quiet');
const zoomNow = () => els.picture.style.transform;
const UNZOOMED = 'translate(0px, 0px) scale(1)';
/** The zoom's three numbers, give or take what floating point does to a pinch or a wheel. */
function zoomIs(x, y, z, why = 'the zoom') {
  const m = zoomNow().match(/^translate\((-?[\d.e-]+)px, (-?[\d.e-]+)px\) scale\((-?[\d.e-]+)\)$/);
  assert.ok(m, `not a transform: ${zoomNow()}`);
  [x, y, z].forEach((want, i) => assert.ok(Math.abs(Number(m[i + 1]) - want) < 1e-6, `${why}: ${zoomNow()}`));
}
/** Where the picture element lies on the stage: left, top, width and height. */
const placed = () => ['left', 'top', 'width', 'height'].map((side) => els.picture.style[side]);
/** The window gets a new size, and says so. */
function resizeTo(w, h) {
  VIEW.w = w;
  VIEW.h = h;
  for (const fn of winListeners.resize) fn();
}
/** The video's own size becomes w x h, as with the first frame or a new display mode on the PC. */
function videoSize(w, h) {
  els.video.videoWidth = w;
  els.video.videoHeight = h;
  els.video.fire('resize');
}

/**
 * A live picture of 1280 x 720 on the stage of 800 x 360: it lies at 80, 0 and is 640 x 360.
 * Nothing is left of the test before: no zoom, no finger, no tap and no pointer.
 */
function livePicture() {
  ui.show(READY);
  ui.setPicture(null);
  ui.show(LIVE);
  ui.setPicture({ id: 'the PC stream' });
  videoSize(1280, 720);
}

test('the classes of the fading tools and the gliding picture have rules in the stylesheet', () => {
  for (const rule of ['.stage.quiet .tool', '.picture.glide']) assert.ok(css.includes(rule), `no rule for ${rule}`);
});

test('the picture is fitted whole into the stage, and again when a size changes', () => {
  ui.show(READY);
  ui.setPicture(null);
  ui.show(ASKING);
  // Until the video has a size, the picture's place is the whole stage.
  assert.deepEqual(placed(), ['0px', '0px', '800px', '360px']);
  assert.equal(zoomNow(), UNZOOMED);
  const stream = { id: 'the PC stream' };
  ui.setPicture(stream);
  assert.equal(els.video.srcObject, stream);
  assert.equal(els.video.paused, false, 'the video is started');
  // The first frame's size.
  videoSize(1280, 720);
  assert.deepEqual(placed(), ['80px', '0px', '640px', '360px']);
  // The PC's display mode changes.
  videoSize(1920, 1200);
  assert.deepEqual(placed(), ['112px', '0px', '576px', '360px']);
  try {
    // The phone is turned.
    resizeTo(360, 800);
    assert.deepEqual(placed(), ['0px', '287.5px', '360px', '225px']);
    // It is turned back while a card is up: the stage is fitted when it is shown again.
    ui.show(READY);
    VIEW.w = 800;
    VIEW.h = 360;
    ui.show(ASKING);
    assert.deepEqual(placed(), ['112px', '0px', '576px', '360px']);
  } finally {
    resizeTo(800, 360);
  }
});

test('a zoom that no longer fits the stage is clamped when its size changes', () => {
  livePicture();
  tap(400, 180);
  tap(402, 181);
  zoomIs(-322, -181, 2);
  assert.equal(has(els.picture, 'glide'), true);
  try {
    resizeTo(360, 800);
    assert.deepEqual(placed(), ['0px', '298.75px', '360px', '202.5px']);
    // Twice its size the picture is 720 x 405: wider than the stage, and not as high, so centred.
    zoomIs(-322, -101.25, 2);
    assert.equal(has(els.picture, 'glide'), false, 'a new fit jumps, it does not glide');
  } finally {
    resizeTo(800, 360);
  }
});

// ---- The picture: gestures ----
// The finger helpers (finger, down, move, up, tap, wait, and their time stamp `stamp`) are the
// harness's: they moved there in stage 2's build step 2.

test('two quick taps at one place zoom to 2x there, and two more go back to the whole desktop', () => {
  livePicture();
  tap(400, 180);
  assert.equal(zoomNow(), UNZOOMED, 'one tap alone zooms nothing');
  tap(402, 181);
  assert.equal(zoomNow(), 'translate(-322px, -181px) scale(2)');
  // The picture eases there, and the ease is over when the transform's transition ends.
  assert.equal(has(els.picture, 'glide'), true);
  els.picture.fire('transitionend', { propertyName: 'opacity' });
  assert.equal(has(els.picture, 'glide'), true);
  els.picture.fire('transitionend', { propertyName: 'transform' });
  assert.equal(has(els.picture, 'glide'), false);
  wait();
  tap(300, 100);
  tap(300, 100);
  assert.equal(zoomNow(), UNZOOMED);

  // Two taps too far apart, in place or in time, are two single taps.
  wait();
  tap(100, 100);
  tap(160, 100);
  assert.equal(zoomNow(), UNZOOMED);
  wait();
  tap(100, 100);
  stamp += 300;
  tap(100, 100);
  assert.equal(zoomNow(), UNZOOMED);
});

test('one finger pans a zoomed picture, and never off the stage', () => {
  livePicture();
  // The whole desktop does not move under a finger.
  down(400, 180);
  move(500, 250);
  up(500, 250);
  assert.equal(zoomNow(), UNZOOMED);
  wait();
  tap(400, 180);
  tap(402, 181);
  assert.equal(zoomNow(), 'translate(-322px, -181px) scale(2)');
  wait();
  down(400, 180);
  assert.equal(has(els.picture, 'glide'), false, 'a finger on the picture ends the ease');
  move(404, 180);
  assert.equal(zoomNow(), 'translate(-322px, -181px) scale(2)', 'a small wander pans nothing');
  move(430, 180);
  assert.equal(zoomNow(), 'translate(-296px, -181px) scale(2)');
  move(430, 150);
  assert.equal(zoomNow(), 'translate(-296px, -211px) scale(2)');
  move(2000, 150);
  assert.equal(zoomNow(), 'translate(-80px, -211px) scale(2)', "the picture's edge stops at the stage's");
  move(2000, -2000);
  assert.equal(zoomNow(), 'translate(-80px, -360px) scale(2)');
  stamp += 50;
  up(2000, -2000);
  // A tap right after the drag, at the place it ended, is a first tap and no double-tap.
  stamp += 50;
  tap(2000, -2000);
  assert.equal(zoomNow(), 'translate(-80px, -360px) scale(2)');
});

test('a finger that wanders less than 10 px is still a tap, and a touch held too long is none', () => {
  livePicture();
  const wanderingTap = (x, y, by) => {
    down(x, y);
    stamp += 20;
    move(x + by, y);
    stamp += 20;
    up(x + by, y);
    stamp += 60;
  };
  wanderingTap(400, 180, 9);
  wanderingTap(400, 180, 9);
  assert.equal(zoomNow(), 'translate(-329px, -180px) scale(2)', 'two of them are a double-tap');
  // Two that wander further are two short drags: a double-tap would have zoomed back out.
  wait();
  wanderingTap(400, 180, 11);
  wanderingTap(400, 180, 11);
  assert.match(zoomNow(), /scale\(2\)$/);
  // Nor is a finger that rests on the glass a tap.
  wait();
  down(400, 180);
  stamp += 501;
  up(400, 180);
  stamp += 60;
  tap(400, 180);
  assert.match(zoomNow(), /scale\(2\)$/);
});

test('a pinch zooms around the fingers, and leaves no tap behind', async () => {
  livePicture();
  await advance(3000);
  assert.equal(quiet(), true);
  down(350, 180, 1);
  down(450, 180, 2);
  move(300, 180, 1);
  move(500, 180, 2);
  // The fingers are twice as far apart, and the point between them has stayed where it was.
  zoomIs(-320, -180, 2);
  assert.equal(has(els.picture, 'glide'), false, 'a pinch jumps with the fingers');
  stamp += 30;
  up(300, 180, 1);
  up(500, 180, 2);
  assert.equal(quiet(), true, 'lifting a pinch is no tap');
  stamp += 30;
  tap(500, 180);
  zoomIs(-320, -180, 2, 'one tap after a pinch is no double-tap');
  // The zoom stops at 4x, and at the whole desktop.
  wait();
  down(390, 180, 1);
  down(410, 180, 2);
  move(0, 180, 1);
  move(800, 180, 2);
  assert.match(zoomNow(), /scale\(4\)$/);
  move(390, 180, 1);
  move(410, 180, 2);
  assert.equal(zoomNow(), UNZOOMED);
  up(390, 180, 1);
  up(410, 180, 2);
});

test('a touch the browser takes away is no tap, and no half of a double-tap', async () => {
  livePicture();
  tap(100, 100);
  down(100, 100);
  els.stage.fire('pointercancel', finger(100, 100));
  stamp += 20;
  tap(100, 100);
  assert.equal(zoomNow(), UNZOOMED, 'the tap before it and the tap after it are no double-tap');
  wait();
  tap(100, 100);
  down(100, 100);
  els.stage.fire('lostpointercapture', finger(100, 100));
  stamp += 20;
  tap(100, 100);
  assert.equal(zoomNow(), UNZOOMED);
  // It does not bring the pill and the close button back either.
  await advance(3000);
  assert.equal(quiet(), true);
  down(100, 100);
  els.stage.fire('pointercancel', finger(100, 100));
  assert.equal(quiet(), true);
  // A cancel or an up for a finger that is not down is nothing.
  els.stage.fire('pointercancel', finger(100, 100, 7));
  up(100, 100, 7);
  assert.equal(quiet(), true);
});

test("a press on the close button is the button's own, and a mouse counts by its main button", async () => {
  livePicture();
  await advance(3000);
  assert.equal(quiet(), true);
  for (let i = 0; i < 2; i++) {
    down(780, 20, 1, { target: els.close });
    stamp += 40;
    up(780, 20, 1, { target: els.close });
    stamp += 60;
  }
  assert.equal(quiet(), true, 'the stage takes no tap from it');
  assert.equal(zoomNow(), UNZOOMED, 'and no double-tap');
  wait();
  down(400, 180, 1, { pointerType: 'mouse', button: 2 });
  up(400, 180, 1, { pointerType: 'mouse', button: 2 });
  assert.equal(quiet(), true, 'the right button is no tap');
  down(400, 180, 1, { pointerType: 'mouse', button: 0 });
  up(400, 180, 1, { pointerType: 'mouse', button: 0 });
  assert.equal(quiet(), false, 'the main button is');
});

test('the wheel zooms at the mouse, and a trackpad pinch zooms the picture, not the page', () => {
  livePicture();
  let prevented = 0;
  const wheel = (deltaY, more = {}) => els.stage.fire('wheel', {
    deltaY, clientX: 400, clientY: 180, ctrlKey: false, preventDefault: () => { prevented += 1; }, ...more,
  });
  // One wheel unit zooms by e^0.002, so this much doubles the zoom.
  wheel(-Math.log(2) / 0.002);
  zoomIs(-320, -180, 2);
  assert.equal(has(els.picture, 'glide'), false);
  // A trackpad pinch arrives as a wheel with Ctrl, in finer units: e^0.01 each.
  wheel(Math.log(2) / 0.01, { ctrlKey: true });
  zoomIs(0, 0, 1);
  assert.equal(prevented, 2);
  // With no picture on the stage the wheel moves nothing, and still not the page.
  ui.show(ASKING);
  wheel(-Math.log(2) / 0.002);
  assert.equal(zoomNow(), UNZOOMED);
  assert.equal(prevented, 3);
});

test('no gesture moves a picture that is not seen', () => {
  livePicture();
  ui.show(LOCKED);
  tap(400, 180);
  tap(400, 180);
  assert.equal(zoomNow(), UNZOOMED);
  wait();
  down(350, 180, 1);
  down(450, 180, 2);
  move(300, 180, 1);
  move(500, 180, 2);
  up(300, 180, 1);
  up(500, 180, 2);
  assert.equal(zoomNow(), UNZOOMED);
});

// ---- The pill and the close button come and go ----

test('the pill and the close button fade 3 s after the picture goes live, and stay in every other state', async () => {
  ui.show(READY);
  ui.show(ASKING);
  await advance(10_000);
  assert.equal(quiet(), false);
  ui.show(LIVE);
  await advance(2999);
  assert.equal(quiet(), false);
  await advance(1);
  assert.equal(quiet(), true, 'they fade 3 s after live');
  tap(400, 180);
  assert.equal(quiet(), false, 'a tap brings them back');
  await advance(3000);
  assert.equal(quiet(), true, 'and they fade again');
  wait();

  ui.show(STALLED);
  assert.equal(quiet(), false, 'in every other state they are there');
  await advance(10_000);
  assert.equal(quiet(), false);
  tap(400, 180);
  await advance(10_000);
  assert.equal(quiet(), false, 'a tap starts no fading there either');
  ui.show(LIVE);
  await advance(3000);
  assert.equal(quiet(), true);

  // Reaching one of them with the keyboard brings both back, as a tap does: the focus event
  // of a button on the stage is heard by the stage.
  els.stage.fire('focusin');
  assert.equal(quiet(), false);
  await advance(3000);
  assert.equal(quiet(), true);

  // On a card nothing fades, and no timer is left.
  ui.show(READY);
  assert.equal(quiet(), false);
  assert.equal(timers.size, 0);
});

// ---- Frames ----

test("frames come only from the video's own frame callback, until they are stopped", () => {
  livePicture();
  const got = [];
  const stop = ui.onFrames((now, metadata) => got.push([now, metadata?.presentedFrames, els.picture.style.width]));
  // No other event of the video stands in for a shown frame.
  for (const type of ['loadeddata', 'playing', 'resize', 'timeupdate']) els.video.fire(type);
  assert.deepEqual(got, []);
  els.video.frame(5, { presentedFrames: 1 });
  assert.equal(typeof els.video.frame, 'function', 'each frame asks for the next');
  // A frame of a new size can come before its resize event: it is fitted before it is reported.
  els.video.videoWidth = 1920;
  els.video.videoHeight = 1200;
  els.video.frame(6, { presentedFrames: 2 });
  els.video.frame(7, undefined);
  assert.deepEqual(got, [[5, 1, '640px'], [6, 2, '576px'], [7, undefined, '576px']]);

  // Stopped: the request is taken back, and a callback Chrome had on its way already is dropped.
  const onItsWay = els.video.frame;
  stop();
  assert.equal(els.video.frame, null);
  onItsWay(8, { presentedFrames: 3 });
  assert.equal(got.length, 3);
  assert.equal(els.video.frame, null, 'and it asks for no further frame');

  // A browser without the callback gives no frames, and a stop that does nothing.
  els.video.requestVideoFrameCallback = undefined;
  const nothing = ui.onFrames(() => got.push('a frame'));
  nothing();
  delete els.video.requestVideoFrameCallback;
  assert.equal(got.length, 3);
});

// ---- The pointer ----

/** A pointer shape of 4 x 2 pixels, as parseCtl hands it over. */
const shape = (id, more = {}) => ({ y: 'shape', id, w: 4, h: 2, hx: 0, hy: 0, rgba: new Uint8Array(4 * 2 * 4).fill(255), ...more });

test('the pointer is drawn at its place, in the shape that has its id', () => {
  livePicture();
  const puts = els.pointer.puts;
  ui.movePointer({ visible: true, id: 1, x: 640, y: 360 });
  assert.equal(els.pointer.hidden, true, 'no shape yet');
  ui.setShape(shape(1, { hx: 1, hy: 1 }));
  assert.equal(els.pointer.hidden, true, "the desktop's size is not known yet");
  ui.setDesktop({ w: 1920, h: 1080 });
  assert.equal(els.pointer.hidden, false);
  // The canvas holds the shape at its own size; the page scales it with the picture, here by a third.
  assert.equal(els.pointer.width, 4);
  assert.equal(els.pointer.height, 2);
  assert.equal(els.pointer.puts, puts + 1);
  const k = 640 / 1920;
  assert.equal(els.pointer.style.transform, `translate(${639 * k}px, ${359 * k}px)`, 'the hot spot is on the place');
  assert.equal(els.pointer.style.width, `${4 * k}px`);
  assert.equal(els.pointer.style.height, `${2 * k}px`);

  const before = dom.writes;
  ui.movePointer({ visible: true, id: 1, x: 640, y: 360 });
  assert.equal(dom.writes, before, 'a pointer that stays writes nothing');
  ui.movePointer({ visible: true, id: 1, x: 1, y: 1 });
  assert.equal(els.pointer.style.transform, 'translate(0px, 0px)');
  assert.equal(els.pointer.puts, puts + 1, 'the shape is put on the canvas once');

  ui.movePointer({ visible: false, id: 1, x: 1, y: 1 });
  assert.equal(els.pointer.hidden, true, 'a pointer the PC hides is hidden');
  ui.movePointer({ visible: true, id: 9, x: 0, y: 0 });
  assert.equal(els.pointer.hidden, true, 'an id with no shape draws nothing');
  ui.setShape(shape(9));
  assert.equal(els.pointer.hidden, false, 'the shape arriving after its place shows it');
  assert.equal(els.pointer.puts, puts + 2);
  ui.setShape(shape(10, { rgba: new Uint8Array(8) }));
  ui.movePointer({ visible: true, id: 10, x: 0, y: 0 });
  assert.equal(els.pointer.hidden, true, 'a shape of the wrong length is dropped');

  ui.movePointer({ visible: true, id: 9, x: 0, y: 0 });
  assert.equal(els.pointer.hidden, false);
  ui.setDesktop({ w: 0, h: 0 });
  assert.equal(els.pointer.hidden, true, 'no size to scale by');
  ui.setDesktop({ w: 1920, h: 1080 });
  assert.equal(els.pointer.hidden, false);
  ui.setDesktop(null);
  assert.equal(els.pointer.hidden, true);
  ui.setDesktop({ w: 1920, h: 1080 });
  ui.movePointer(null);
  assert.equal(els.pointer.hidden, true, 'no place at all');
});

test('only the newest 32 pointer shapes are kept', () => {
  livePicture();
  ui.setDesktop({ w: 1920, h: 1080 });
  const shownWith = (id) => {
    ui.movePointer({ visible: true, id, x: 0, y: 0 });
    return !els.pointer.hidden;
  };
  ui.setShape(shape(9));
  for (let id = 100; id < 131; id++) ui.setShape(shape(id));
  assert.equal(shownWith(9), true, '32 shapes are all kept');
  ui.setShape(shape(131));
  assert.equal(shownWith(9), false, 'the 33rd pushes the oldest out');
  assert.equal(shownWith(100), true);
  assert.equal(shownWith(131), true);
  // A shape that is sent again is a new one.
  ui.setShape(shape(100));
  ui.setShape(shape(200));
  assert.equal(shownWith(101), false);
  assert.equal(shownWith(100), true);
});

// ---- The pill and its sheet ----

test('the pill shows its text, and with no text there is no pill', () => {
  livePicture();
  assert.equal(els.pill.hidden, true);
  ui.setPill('720p · 60 fps · 38 ms · 24 Mb/s');
  assert.equal(els.pill.hidden, false);
  assert.equal(els.pillText.textContent, '720p · 60 fps · 38 ms · 24 Mb/s');
  const before = dom.writes;
  ui.setPill('720p · 60 fps · 38 ms · 24 Mb/s');
  assert.equal(dom.writes, before, 'the same text again writes nothing');
  ui.setPill('720p · 59 fps · 38 ms · 24 Mb/s');
  assert.equal(els.pillText.textContent, '720p · 59 fps · 38 ms · 24 Mb/s');
  ui.setPill('');
  assert.equal(els.pill.hidden, true);
  ui.setPill('720p · 60 fps · 38 ms · 24 Mb/s');
  ui.setPill(null);
  assert.equal(els.pill.hidden, true);
  assert.equal(els.pillText.textContent, '');
});

test('the sheet keeps its rows and writes only the values that changed', () => {
  const label = (i) => els.sheetRows.children[i].children[0].textContent;
  const value = (i) => els.sheetRows.children[i].children[1].textContent;
  ui.setSheet(sv.sheetRows({ decodeMs: 0.2, rttMs: 3 }));
  assert.equal(els.sheetRows.children.length, 8);
  assert.equal(label(0), 'Decode time');
  assert.equal(value(0), '0.2 ms');
  assert.equal(label(4), 'Round trip');
  assert.equal(value(4), '3 ms');
  const rows = [...els.sheetRows.children];
  let before = dom.writes;
  ui.setSheet(sv.sheetRows({ decodeMs: 0.2, rttMs: 3 }));
  assert.equal(dom.writes, before, 'the same rows again write nothing');
  ui.setSheet(sv.sheetRows({ decodeMs: 0.3, rttMs: 3 }));
  assert.equal(dom.writes, before + 1, 'one value changed, one text written');
  assert.deepEqual([...els.sheetRows.children], rows, 'the rows themselves are kept');
  assert.equal(value(0), '0.3 ms');
  // Other labels are other rows.
  ui.setSheet([['Round trip', '3 ms']]);
  assert.equal(els.sheetRows.children.length, 1);
  assert.equal(label(0), 'Round trip');
  // What is no list is no rows.
  ui.setSheet(null);
  assert.equal(els.sheetRows.children.length, 0);
});

test('the sheet opens over the stage only, and closes by its button and by its backdrop', async () => {
  ui.show(READY);
  ui.openSheet();
  assert.equal(els.sheet.open, false, 'no sheet on a card');
  ui.show(LIVE);
  ui.openSheet();
  assert.equal(els.sheet.open, true);
  els.sheet.fire('click', { target: els.sheetRows });
  assert.equal(els.sheet.open, true, 'a click inside the sheet leaves it open');
  els.sheet.fire('click');
  assert.equal(els.sheet.open, false, 'a click on the dialog itself is one on its backdrop');
  ui.openSheet();
  els.sheetClose.fire('click');
  assert.equal(els.sheet.open, false);
  ui.openSheet();
  ui.closeSheet();
  assert.equal(els.sheet.open, false);
  ui.closeSheet(); // Closing a sheet that is not open is nothing.

  // The pill and the close button have faded behind the sheet: closing it brings them back.
  ui.openSheet();
  await advance(3000);
  assert.equal(quiet(), true);
  ui.closeSheet();
  assert.equal(quiet(), false);

  // A sheet Chrome will not open is left closed, and nothing is thrown.
  els.sheet.showModal = () => { throw new DOMException('Not now', 'InvalidStateError'); };
  ui.openSheet();
  delete els.sheet.showModal;
  assert.equal(els.sheet.open, false);
});

test('leaving the stage closes the sheet, stops the fading and forgets a finger that was down', async () => {
  livePicture();
  ui.openSheet();
  await advance(3000);
  assert.equal(quiet(), true);
  down(400, 180);
  ui.show(READY);
  assert.equal(els.sheet.open, false);
  assert.equal(quiet(), false);
  assert.equal(timers.size, 0, 'no fade timer is left');
  assert.equal(focusedEl(), els.view);
  // Back on the stage, the lifting of that finger is no tap.
  ui.show(LIVE);
  await advance(3000);
  assert.equal(quiet(), true);
  stamp += 40;
  up(400, 180);
  assert.equal(quiet(), true);
});

test('letting the picture go forgets the zoom, the pointer with its shapes, and the pill', () => {
  livePicture();
  tap(400, 180);
  tap(402, 181);
  assert.equal(zoomNow(), 'translate(-322px, -181px) scale(2)');
  ui.setPill('720p · 60 fps · 38 ms · 24 Mb/s');
  ui.setDesktop({ w: 1920, h: 1080 });
  ui.setShape(shape(1));
  ui.movePointer({ visible: true, id: 1, x: 10, y: 10 });
  assert.equal(els.pointer.hidden, false);
  wait();
  tap(400, 180); // One tap is waiting for a second.

  ui.setPicture(null);
  assert.equal(els.video.srcObject, null);
  assert.equal(zoomNow(), UNZOOMED);
  assert.deepEqual(placed(), ['0px', '0px', '800px', '360px']);
  assert.equal(els.pointer.hidden, true);
  assert.equal(els.pill.hidden, true);
  assert.equal(els.pillText.textContent, '');

  // The next picture starts clean: no shape, no desktop size, and no half of a double-tap.
  ui.setPicture({ id: 'the next stream' });
  videoSize(1280, 720);
  tap(400, 180);
  assert.equal(zoomNow(), UNZOOMED);
  ui.movePointer({ visible: true, id: 1, x: 10, y: 10 });
  ui.setDesktop({ w: 1920, h: 1080 });
  assert.equal(els.pointer.hidden, true, 'the shape is gone');
  ui.setShape(shape(1));
  assert.equal(els.pointer.hidden, false);
});

test('a page that comes back to the front starts a paused video again', () => {
  livePicture();
  els.video.paused = true;
  hide();
  assert.equal(els.video.paused, true);
  unhide();
  assert.equal(els.video.paused, false);
  // With no source there is nothing to start.
  ui.setPicture(null);
  els.video.paused = true;
  hide();
  unhide();
  assert.equal(els.video.paused, true);
});

// ---- The HDR note ----

const html = readFileSync(new URL('screen.html', APP), 'utf8');

test('the HDR note is shown when it is asked for, and not otherwise', () => {
  assert.ok(html.includes('>HDR is on at the PC. Colours may look washed out.</p>'), "the note's sentence is in the page");
  livePicture();
  assert.equal(els.hdrNote.hidden, true, 'a picture starts without it');
  ui.setHdrNote(true);
  assert.equal(els.hdrNote.hidden, false);
  const before = dom.writes;
  ui.setHdrNote(true);
  assert.equal(dom.writes, before, 'asked for again, nothing is written');
  ui.setHdrNote(false);
  assert.equal(els.hdrNote.hidden, true);
  ui.setHdrNote(true);
  ui.setHdrNote(undefined);
  assert.equal(els.hdrNote.hidden, true);
});

test('the HDR note fades and returns with the pill and the close button, and takes no touch', async () => {
  // It is one of the stage's tools in the page's markup, so the rule that fades them fades it.
  assert.match(html, /<p id="hdrNote" class="tool hdr-note" hidden>/);
  livePicture();
  ui.setHdrNote(true);
  await advance(3000);
  assert.equal(quiet(), true);
  assert.equal(els.hdrNote.hidden, false, 'faded with the others, not taken away');
  tap(400, 180);
  assert.equal(quiet(), false, 'a tap brings all three back');
  assert.equal(els.hdrNote.hidden, false);
  await advance(3000);
  assert.equal(quiet(), true);
  // A touch on it goes through to the picture's gestures.
  const rule = css.match(/\.hdr-note \{[^}]*\}/)?.[0] ?? '';
  assert.ok(rule.includes('pointer-events: none;'), 'the note takes no pointer events');
});

test('the HDR note is not drawn where no picture is seen, and is back with the picture', () => {
  livePicture();
  ui.setHdrNote(true);
  // As with the pill, that is the stylesheet's doing: the note itself stays asked for.
  assert.ok(css.includes('.stage:not(.seen) .hdr-note { display: none; }'));
  for (const view of [LOCKED, NO_SIGNAL, LINKING]) {
    ui.show(view);
    assert.equal(has(els.stage, 'seen'), false, view.name);
    assert.equal(els.hdrNote.hidden, false, view.name);
  }
  for (const view of [STALLED, LIVE]) {
    ui.show(view);
    assert.equal(has(els.stage, 'seen'), true, view.name);
    assert.equal(els.hdrNote.hidden, false, view.name);
  }
});

test('letting the picture go forgets the HDR note', () => {
  livePicture();
  ui.setHdrNote(true);
  ui.setPicture(null);
  assert.equal(els.hdrNote.hidden, true);
  ui.setPicture({ id: 'the next stream' });
  videoSize(1280, 720);
  assert.equal(els.hdrNote.hidden, true, 'the next picture starts without it');
});

// ---- Full screen ----

test('full screen and the orientation any are asked for at once, and given back', async () => {
  const was = { ...seen.fullScreen };
  const kinds = seen.orientations.length;
  const entering = ui.enterFullScreen();
  assert.equal(seen.fullScreen.asked, was.asked + 1, 'asked before anything is waited for, so still inside the tap');
  await entering;
  assert.equal(globalThis.document.fullscreenElement, root);
  assert.equal(seen.fullScreen.locked, was.locked + 1);
  // Already in full screen: it is not asked for again, only the orientation is.
  await ui.enterFullScreen();
  assert.equal(seen.fullScreen.asked, was.asked + 1);
  assert.equal(seen.fullScreen.locked, was.locked + 2);
  // The view follows the phone as it is held: never landscape, never portrait.
  assert.deepEqual(seen.orientations.slice(kinds), ['any', 'any']);
  await ui.leaveFullScreen();
  assert.equal(seen.fullScreen.unlocked, was.unlocked + 1);
  assert.equal(seen.fullScreen.left, was.left + 1);
  assert.equal(globalThis.document.fullscreenElement, null);
  // Out of full screen already: there is nothing to leave.
  await ui.leaveFullScreen();
  assert.equal(seen.fullScreen.left, was.left + 1);
});

test('the page carries on where full screen is refused, and where the browser has none', async () => {
  const request = root.requestFullscreen;
  const exit = globalThis.document.exitFullscreen;
  const { screen } = globalThis.window;
  try {
    // Refused, both of them.
    root.requestFullscreen = async () => { throw new TypeError('Not allowed'); };
    globalThis.window.screen = { orientation: { lock: async () => { throw new DOMException('Not supported', 'NotSupportedError'); }, unlock() {} } };
    await ui.enterFullScreen();
    assert.equal(globalThis.document.fullscreenElement, null);
    await ui.leaveFullScreen();
    // Not there at all.
    root.requestFullscreen = undefined;
    delete globalThis.document.exitFullscreen;
    globalThis.window.screen = {};
    await ui.enterFullScreen();
    await ui.leaveFullScreen();
    assert.equal(globalThis.document.fullscreenElement, null);
  } finally {
    root.requestFullscreen = request;
    globalThis.document.exitFullscreen = exit;
    globalThis.window.screen = screen;
  }
});

test('full screen asked for while the last leave is still on its way waits for it', async () => {
  const exit = globalThis.document.exitFullscreen;
  await ui.enterFullScreen();
  assert.equal(globalThis.document.fullscreenElement, root);
  // Chrome takes its time over the leaving, and reads as in full screen until it is done.
  let finish = null;
  globalThis.document.exitFullscreen = () => new Promise((resolve) => {
    finish = () => { seen.fullScreen.left += 1; globalThis.document.fullscreenElement = null; resolve(); };
  });
  try {
    const leaving = ui.leaveFullScreen();
    const asked = seen.fullScreen.asked;
    const entering = ui.enterFullScreen();
    await settle();
    assert.equal(seen.fullScreen.asked, asked, 'not asked for while the page still reads as in full screen');
    finish();
    await leaving;
    await entering;
    assert.equal(seen.fullScreen.asked, asked + 1, 'asked for once the leaving is done');
    assert.equal(globalThis.document.fullscreenElement, root);

    // With no leave on its way, the next one asks at once again.
    globalThis.document.exitFullscreen = exit;
    await ui.leaveFullScreen();
    const next = ui.enterFullScreen();
    assert.equal(seen.fullScreen.asked, asked + 2);
    await next;
  } finally {
    globalThis.document.exitFullscreen = exit;
    await ui.leaveFullScreen();
  }
});
