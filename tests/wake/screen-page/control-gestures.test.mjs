// The screen page's UI, wake/app/screen-ui.js, with control on (stage 2, build step 2): the
// stage's fingers routed to the gesture sorter, Pad and Touch, the clicks, the drag, the right
// click, the scroll and its fling, pinch and pan, the view following the pointer in Pad, and the
// pointer the phone draws itself. With control off the stage is stage 1's: that is
// stage1-gestures.test.mjs's to show. The module runs on the stand-in browser of harness.mjs, as
// in ui.test.mjs, and the test stands where the driver does: it hands over the views and reads
// what the UI tells it. Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/control-gestures.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  APP, VIEW, advance, browser, clock, seen, timers, winListeners, down, move, up, finger, moveThrough, moveTogether,
} from './harness.mjs';

browser();
const ui = await import(new URL('screen-ui.js', APP).href);
const sv = await import(new URL('screen-view.js', APP).href);
const { els } = ui;

// ---- The views, as the driver gets them ----

const after = (...events) => events.reduce((model, ev) => sv.reduce(model, ev), sv.initialModel(true));
const TO_LIVE = [
  { type: 'asked', at: 0 }, { type: 'stream_open', at: 0 }, { type: 'start_sent', at: 0 }, { type: 'offer', at: 0 },
  { type: 'answer_sent', at: 0 }, { type: 'linked', at: 0 }, { type: 'state', s: 'live', at: 0 }, { type: 'frame', at: 0 },
];
const TO_ON = [
  ...TO_LIVE, { type: 'can', can: 'yes' }, { type: 'ctl_state', bonded: true, allow: true }, { type: 'ctl_tap', at: 0 },
  { type: 'ctl_granted', g: 7, at: 0 }, { type: 'inp_open', at: 0 },
  { type: 'ctl_control', on: true, g: 7, epoch: 1, why: 'granted', keep: true, at: 0 },
];
const READY = sv.screenOf(after(), 0);
const LIVE = sv.screenOf(after(...TO_LIVE), 0);
const PAD = sv.screenOf(after(...TO_ON), 0);
const TOUCH = sv.screenOf(after(...TO_ON, { type: 'mode', mode: 'touch', at: 0 }), 0);
/** Still granted, but the PC has suspended it: input isn't taken. */
const HELD = sv.screenOf(after(...TO_ON, { type: 'ctl_control', on: false, g: 7, epoch: null, why: 'nosignal', keep: true, at: 0 }), 0);

test('the views are what the test means them to be', () => {
  assert.deepEqual([READY.name, LIVE.name, PAD.name, TOUCH.name, HELD.name], ['ready', 'live', 'live', 'live', 'live']);
  assert.deepEqual([LIVE.control, PAD.control, PAD.mode, TOUCH.control, TOUCH.mode, HELD.control], ['off', 'on', 'pad', 'on', 'touch', 'held']);
});

// ---- What the UI tells the driver ----

const inputs = [];
let leadCount = 0;
/** How often the UI said a scroll gesture ended. */
let scrollEnds = 0;
ui.wire({ onInput: (items) => inputs.push(items), onLead: () => { leadCount += 1; }, onScrollEnd: () => { scrollEnds += 1; } });
/** Every list the UI handed over since the last call, in order, one list per handler. */
const said = () => inputs.splice(0);
const button = (b, downs, x, y) => ({ type: 'button', button: b, down: downs, x, y });
const click = (b, x, y) => [button(b, true, x, y), button(b, false, x, y)];
const place = (x, y) => ({ type: 'place', x, y });

/**
 * The pointer events' time on the page's own clock, as Chrome stamps them. A test that waits for
 * the long press lines the two up; one that only taps moves `stamp` on by itself.
 */
const sync = () => { stamp = clock.steady; };
const later = async (ms) => {
  await advance(ms);
  sync();
};

/** A shape of the PC's pointer: 32 x 32 with its hot spot at the top left corner. */
const SHAPE = { id: 1, w: 32, h: 32, hx: 0, hy: 0, rgba: new Uint8Array(32 * 32 * 4) };
const drawnAt = () => (els.pointer.hidden ? null : els.pointer.style.transform);
const zoomNow = () => els.picture.style.transform;
/** The picture's place on the stage: 1280 x 720 shown at half size, at 80, 0. */
const BOX = { x: 80, y: 0, w: 640, h: 360 };
const transformOf = (t) => `translate(${t.x}px, ${t.y}px) scale(${t.z})`;

/**
 * A live picture of 1280 x 720 on the stage of 800 x 360: it lies at 80, 0 and is 640 x 360, so
 * one desktop px is half a CSS px. The PC's pointer is at the desktop's middle. `view` is the
 * view with control as the test wants it. Nothing is left of the test before.
 */
async function picture(view = PAD, { pointer = true } = {}) {
  ui.show(READY);
  ui.setPicture(null);
  ui.show(LIVE);
  ui.setPicture({ id: 'the PC stream' });
  els.video.videoWidth = 1280;
  els.video.videoHeight = 720;
  els.video.fire('resize');
  ui.setDesktop({ w: 1280, h: 720 });
  ui.setShape(SHAPE);
  if (pointer) ui.movePointer({ visible: true, id: 1, x: 640, y: 360 });
  ui.show(view);
  ui.setLeading(false);
  await later(1000);
  said();
  leadCount = 0;
}

/** A tap: down and up 40 ms apart, at `stamp` as it is. */
function tapAt(x, y, id = 1) {
  down(x, y, id);
  stamp += 40;
  up(x, y, id);
}

/** Two fingers pinch out to 2x, the gap passing the zoom's threshold first: about 410, 180, then the pinch slides 30 px left. */
function pinchTo2() {
  down(380, 180, 1);
  down(420, 180, 2);
  move(440, 180, 2); // the gap goes from 40 to 60: a zoom, from here
  move(320, 180, 1); // 60 to 120: twice, about the midpoint 410, 180, which moves to 380
  stamp += 8;
  up(320, 180, 1);
  up(440, 180, 2);
}

// ---- Pad ----

test('Pad: a tap clicks where the pointer is, at once, with no wait for a second tap', async () => {
  await picture(PAD);
  tapAt(400, 180);
  assert.deepEqual(said(), [click('left', 640, 360)]);
  // A second tap is a second click; Windows makes the pair a double click.
  stamp += 60;
  tapAt(410, 190);
  assert.deepEqual(said(), [click('left', 640, 360)]);
  assert.equal(timers.size, 0, 'no timer is left from a tap');
});

test('Pad: a stroke moves the pointer with the curve, drawn in the same handler, and the next tap clicks there', async () => {
  await picture(PAD);
  assert.equal(drawnAt(), 'translate(320px, 180px)', 'the PC\'s own place, while the phone doesn\'t lead');
  down(400, 180);
  // A sample every 8 ms: 16 px each is 2,000 px/s, so a gain of 3. The first step past 8 px only
  // starts the stroke; each after it is 16 x 3 screen px, 96 desktop px at half size.
  moveThrough(1, [[416, 180, 8], [432, 180, 8], [448, 180, 8]]);
  assert.deepEqual(said(), [[place(832, 360)]], 'one place, the newest, for the handler');
  assert.equal(drawnAt(), 'translate(416px, 180px)', 'drawn at the aim at once, with no timer between');
  assert.equal(leadCount, 1, 'the driver is told the phone leads');
  stamp += 8;
  up(448, 180);
  assert.deepEqual(said(), [], 'the end of a stroke clicks nothing');
  stamp += 100;
  tapAt(448, 180);
  assert.deepEqual(said(), [click('left', 832, 360)]);
  // A slow stroke: 1 px every 8 ms is 125 px/s, a gain of 0.71. Slow and fine.
  stamp += 100;
  down(400, 180);
  const slow = [[409, 180, 8]];
  for (let x = 410; x <= 429; x += 1) slow.push([x, 180, 8]);
  moveThrough(1, slow);
  const [[moved]] = said();
  assert.deepEqual(moved, place(860, 360), '20 px slowly: 20 x 0.71 x 2 is 28 desktop px');
  up(429, 180);
});

test('Pad: the pointer stays on the desktop, and the drawn pointer is never under 14 px tall', async () => {
  await picture(PAD);
  // A 16 px shape is 8 px tall at half size: it is drawn 14 px tall, its hot spot on the place.
  ui.setShape({ id: 2, w: 16, h: 16, hx: 8, hy: 8, rgba: new Uint8Array(16 * 16 * 4) });
  ui.movePointer({ visible: true, id: 2, x: 640, y: 360 });
  assert.equal(els.pointer.style.height, '14px');
  assert.equal(drawnAt(), 'translate(313px, 173px)');
  // A long fast stroke left and up: the pointer stops at the desktop's corner.
  down(700, 300);
  const samples = [[690, 290, 8]];
  for (let i = 1; i <= 20; i += 1) samples.push([690 - 30 * i, 290 - 15 * i, 8]);
  moveThrough(1, samples);
  assert.deepEqual(said(), [[place(0, 0)]]);
  up(90, -10);
});

test('Pad: a long press holds the left button with a tick, moving drags, lifting drops', async () => {
  await picture(PAD);
  const ticks = seen.vibrations;
  down(400, 180);
  await later(449);
  assert.deepEqual(said(), [], 'not yet at 449 ms');
  await later(1);
  assert.deepEqual(said(), [[button('left', true, 640, 360)]]);
  assert.equal(seen.vibrations, ticks + 1, 'one tick when the drag is armed');
  moveThrough(1, [[416, 180, 8], [432, 180, 8]]);
  assert.deepEqual(said(), [[place(832, 360)]], 'the drag moves with the curve, from its first step');
  stamp += 8;
  up(432, 180);
  assert.deepEqual(said(), [[button('left', false, 832, 360)]]);
});

test('Pad: a two-finger tap right-clicks where the pointer is', async () => {
  await picture(PAD);
  down(400, 180, 1);
  stamp += 20;
  down(440, 180, 2);
  stamp += 100;
  up(440, 180, 2);
  up(400, 180, 1);
  assert.deepEqual(said(), [click('right', 640, 360)]);
});

test('Pad: when zoomed, the view follows the pointer to keep it 48 px inside the stage', async () => {
  await picture(PAD);
  pinchTo2();
  assert.equal(zoomNow(), 'translate(-360px, -180px) scale(2)');
  assert.deepEqual(said(), [], 'a pinch sends nothing to the PC');
  // At 2x one desktop px is one CSS px, and the pointer, at the desktop's middle, is seen at
  // 80 - 360 + 640 = 360. Nine steps of 16 x 3 take it to 1072, seen at 792: past 800 - 48, so
  // the view pans by the 40 px that put it back at 752. A short follow jumps with the pointer.
  stamp += 100;
  down(400, 300);
  const steps = [];
  for (let i = 1; i <= 10; i += 1) steps.push([400 + 16 * i, 300, 8]);
  moveThrough(1, steps);
  assert.deepEqual(said(), [[place(1072, 360)]]);
  assert.equal(zoomNow(), 'translate(-400px, -180px) scale(2)');
  assert.equal(els.picture.classList.contains('glide'), false);
  // One quick 50 px step: 150 desktop px, so a 150 px follow, which glides.
  moveThrough(1, [[610, 300, 8]]);
  assert.deepEqual(said(), [[place(1222, 360)]]);
  assert.equal(zoomNow(), 'translate(-550px, -180px) scale(2)');
  assert.equal(els.picture.classList.contains('glide'), true);
  up(610, 300);
});

test('with the dock down the right edge, the clamp and the following keep to what is left of the stage', async () => {
  // The dock, 56 px wide down the right edge of the sideways stage: the usable area is 744 x 360.
  Object.defineProperty(els.dock, 'offsetWidth', { value: 56, configurable: true });
  try {
    await picture(PAD);
    // The whole desktop, 640 px wide, is centred in the 744 px that are left: 52 px each side.
    assert.equal(zoomNow(), 'translate(-28px, 0px) scale(1)');
    // ⤢ in Pad: 2x around the pointer, which stays where it is seen, at 52 + 320 = 372.
    els.dockZoom.fire('click');
    assert.equal(zoomNow(), 'translate(-348px, -180px) scale(2)');
    // A long stroke right: the pointer goes to the desktop's right edge, and the view follows it as
    // far as the clamp allows, the picture's right edge on the dock's: seen at 80 - 616 + 1279 = 743.
    stamp += 100;
    down(200, 300);
    const steps = [];
    for (let i = 1; i <= 20; i += 1) steps.push([200 + 16 * i, 300, 8]);
    moveThrough(1, steps);
    assert.deepEqual(said(), [[place(1279, 360)]]);
    assert.equal(zoomNow(), 'translate(-616px, -180px) scale(2)', 'the pointer is never under the dock');
    up(520, 300);
    // Control off: the dock goes, the zoom stays, and only the clamp changes, against the whole stage.
    ui.show(LIVE);
    assert.equal(zoomNow(), 'translate(-560px, -180px) scale(2)');
  } finally {
    delete els.dock.offsetWidth;
  }
});

test('a turn with control on keeps the zoom and the desktop point at the middle; with control off it only clamps', async () => {
  const turn = (w, h) => {
    VIEW.w = w;
    VIEW.h = h;
    for (const fn of winListeners.resize ?? []) fn();
  };
  try {
    await picture(PAD);
    els.dockZoom.fire('click');
    assert.equal(zoomNow(), 'translate(-320px, -180px) scale(2)');
    // Upright, 360 x 800: the picture is 360 x 202.5 at 0, 298.75, and the desktop's middle, which
    // was at the stage's middle, is there again.
    turn(360, 800);
    assert.equal(zoomNow(), 'translate(-180px, -101.25px) scale(2)');
    turn(800, 360);
    assert.equal(zoomNow(), 'translate(-320px, -180px) scale(2)', 'and back');
    // With control off a turn is stage 1's: the clamp alone.
    ui.show(LIVE);
    turn(360, 800);
    assert.equal(zoomNow(), 'translate(-320px, -101.25px) scale(2)');
  } finally {
    turn(800, 360);
  }
});

// ---- Touch ----

test('Touch: a tap jumps to where the finger landed and clicks; a second tap near it lands on the first', async () => {
  await picture(TOUCH);
  tapAt(500, 250);
  assert.deepEqual(said(), [[place(840, 500), ...click('left', 840, 500)]]);
  assert.equal(drawnAt(), 'translate(420px, 250px)');
  stamp += 100;
  tapAt(520, 260);
  assert.deepEqual(said(), [[place(840, 500), ...click('left', 840, 500)]], 'snapped, so Windows makes it a double click');
  stamp += 600;
  tapAt(520, 260);
  assert.deepEqual(said(), [[place(880, 520), ...click('left', 880, 520)]], 'too late to snap');
});

test('Touch: a drag presses where the finger landed and drops where it lifts; a long press right-clicks', async () => {
  await picture(TOUCH);
  down(300, 100);
  move(320, 100);
  assert.deepEqual(said(), [[place(440, 200), button('left', true, 440, 200), place(480, 200)]]);
  stamp += 8;
  move(340, 110);
  assert.deepEqual(said(), [[place(520, 220)]]);
  up(350, 110);
  assert.deepEqual(said(), [[place(540, 220), button('left', false, 540, 220)]]);
  // A long press: a tick at 450 ms, then the right click where the finger landed.
  const ticks = seen.vibrations;
  await later(100);
  down(200, 50);
  await later(450);
  assert.equal(seen.vibrations, ticks + 1);
  assert.deepEqual(said(), []);
  up(200, 50);
  assert.deepEqual(said(), [[place(240, 100), ...click('right', 240, 100)]]);
});

test('Touch: a finger landing far from the picture does nothing; near it, it counts at the picture\'s edge', async () => {
  await picture(TOUCH);
  // The picture starts at x 80: 70 px away is far, 20 px away is near.
  tapAt(10, 180);
  assert.deepEqual(said(), []);
  stamp += 600;
  tapAt(60, 180);
  assert.deepEqual(said(), [[place(0, 360), ...click('left', 0, 360)]]);
  // A two-finger tap right-clicks where the first finger landed.
  stamp += 600;
  down(500, 250, 1);
  down(560, 250, 2);
  stamp += 100;
  up(560, 250, 2);
  up(500, 250, 1);
  assert.deepEqual(said(), [[place(840, 500), ...click('right', 840, 500)]]);
});

// ---- Two and three fingers, the wheel ----

test('two fingers scroll: content follows the fingers, a notch for each 100 desktop px, at the pointer', async () => {
  await picture(PAD);
  down(400, 150, 1);
  down(440, 150, 2);
  // Up by 50 px in 5 steps of 10: the midpoint passes 16 px within the second step, and from
  // there each finger's move scrolls by the midpoint's half step, 5 px, which is 12 units.
  moveTogether([{ id: 1, from: [400, 150], to: [400, 100] }, { id: 2, from: [440, 150], to: [440, 100] }], 5, 40);
  const wheels = said().flat();
  assert.equal(wheels.length, 6);
  for (const item of wheels) assert.deepEqual(item, { type: 'wheel', dx: 0, dy: -12, x: 640, y: 360 }, 'fingers up scroll down');
  // Slow: no fling after the lift.
  stamp += 30;
  up(400, 100, 1);
  up(440, 100, 2);
  await advance(200);
  assert.deepEqual(said(), []);
  // Left: the wheel goes right.
  stamp += 1000;
  down(400, 150, 1);
  down(440, 150, 2);
  moveTogether([{ id: 1, from: [400, 150], to: [350, 150] }, { id: 2, from: [440, 150], to: [390, 150] }], 5, 40);
  assert.deepEqual(said().flat().map((item) => [item.dx, item.dy]), Array(6).fill([12, 0]));
  stamp += 30;
  up(350, 150, 1);
  up(390, 150, 2);
  await advance(200);
  assert.deepEqual(said(), []);
});

test('a quick scroll flings on after the lift, frame by frame, and the next finger stops it', async () => {
  await picture(PAD);
  down(400, 300, 1);
  down(440, 300, 2);
  moveTogether([{ id: 1, from: [400, 300], to: [400, 100] }, { id: 2, from: [440, 300], to: [440, 100] }], 10, 8);
  said();
  up(400, 100, 1);
  up(440, 100, 2);
  // 20 px every 8 ms is 2,500 px/s: the content slides on, up, each drawn frame.
  await advance(16);
  const first = said().flat();
  assert.equal(first.length, 1);
  assert.ok(first[0].dy < 0 && first[0].dx === 0, `a step down: ${JSON.stringify(first[0])}`);
  await advance(48);
  assert.equal(said().length, 3, 'one step for each frame');
  // A finger down ends it: no more steps.
  sync();
  down(400, 300, 3);
  await advance(100);
  assert.deepEqual(said(), []);
  up(400, 300, 3);
  said();
  // Left alone, it ends by itself, under 30 px/s.
  stamp += 1000;
  down(400, 300, 1);
  down(440, 300, 2);
  moveTogether([{ id: 1, from: [400, 300], to: [400, 100] }, { id: 2, from: [440, 300], to: [440, 100] }], 10, 8);
  up(400, 100, 1);
  up(440, 100, 2);
  await advance(3000);
  assert.ok(said().length > 10);
  assert.equal(timers.size, 0, 'the fling stopped by itself');
});

test('a scroll gesture\'s end is told once, after its last wheel: at the lift, when its fling stops, and at once for the wheel', async () => {
  await picture(PAD);
  scrollEnds = 0;
  down(400, 150, 1);
  down(440, 150, 2);
  moveTogether([{ id: 1, from: [400, 150], to: [400, 100] }, { id: 2, from: [440, 150], to: [440, 100] }], 5, 40);
  assert.equal(said().flat().length, 6);
  assert.equal(scrollEnds, 0, 'not while the fingers scroll');
  stamp += 30;
  up(400, 100, 1);
  assert.equal(scrollEnds, 1, 'the first finger up ends it');
  up(440, 100, 2);
  await advance(200);
  assert.equal(scrollEnds, 1);
  // A quick one flings on: its end is when the slide stops.
  stamp += 1000;
  down(400, 300, 1);
  down(440, 300, 2);
  moveTogether([{ id: 1, from: [400, 300], to: [400, 100] }, { id: 2, from: [440, 300], to: [440, 100] }], 10, 8);
  up(400, 100, 1);
  up(440, 100, 2);
  await advance(100);
  assert.ok(said().length > 3);
  assert.equal(scrollEnds, 1, 'the fling goes on');
  await advance(3000);
  assert.equal(scrollEnds, 2);
  said();
  // A finger down stops a fling, and so ends its gesture.
  stamp += 1000;
  down(400, 300, 1);
  down(440, 300, 2);
  moveTogether([{ id: 1, from: [400, 300], to: [400, 100] }, { id: 2, from: [440, 300], to: [440, 100] }], 10, 8);
  up(400, 100, 1);
  up(440, 100, 2);
  await advance(48);
  sync();
  down(400, 300, 3);
  assert.equal(scrollEnds, 3);
  up(400, 300, 3);
  said();
  // A mouse's notch is a whole gesture.
  els.stage.fire('wheel', { deltaX: 0, deltaY: 100, deltaMode: 0, clientX: 400, clientY: 180 });
  assert.equal(said().length, 1);
  assert.equal(scrollEnds, 4);
  // A tap scrolls nothing, and ends nothing.
  stamp += 1000;
  down(400, 180, 1);
  stamp += 40;
  up(400, 180, 1);
  await advance(600);
  said();
  assert.equal(scrollEnds, 4);
});

test('a pinch zooms and a three-finger pan pans, with stage 1\'s maths, and nothing goes to the PC', async () => {
  await picture(PAD);
  pinchTo2();
  assert.equal(zoomNow(), 'translate(-360px, -180px) scale(2)');
  // Three fingers, each 30 px right and 30 up: the centre moves 30 and 30.
  stamp += 100;
  down(300, 200, 1);
  down(350, 200, 2);
  down(400, 200, 3);
  moveTogether([1, 2, 3].map((id, i) => ({ id, from: [300 + 50 * i, 200], to: [330 + 50 * i, 170] })), 1);
  assert.equal(zoomNow(), 'translate(-330px, -210px) scale(2)');
  for (const id of [1, 2, 3]) up(330 + 50 * (id - 1), 170, id);
  assert.deepEqual(said(), []);
});

test('the wheel scrolls with control on, and zooms with it off', async () => {
  await picture(PAD);
  // A mouse's notch down: the content goes up, as two fingers going up 100 px would move it.
  els.stage.fire('wheel', { deltaX: 0, deltaY: 100, deltaMode: 0, clientX: 400, clientY: 180 });
  assert.deepEqual(said(), [[{ type: 'wheel', dx: 0, dy: -240, x: 640, y: 360 }]]);
  assert.equal(zoomNow(), 'translate(0px, 0px) scale(1)');
  ui.show(LIVE);
  els.stage.fire('wheel', { deltaX: 0, deltaY: -100, deltaMode: 0, clientX: 400, clientY: 180 });
  assert.equal(zoomNow(), transformOf(sv.zoomAt(sv.UNZOOMED, Math.exp(0.2), { x: 400, y: 180 }, VIEW, BOX)));
  assert.deepEqual(said(), []);
});

// ---- Held, cancelled, and what is never a finger ----

test('while held a touch is refused with one tick and clicks nothing; a drag held when it comes is let go', async () => {
  await picture(HELD);
  const ticks = seen.vibrations;
  tapAt(400, 180);
  assert.deepEqual(said(), []);
  assert.equal(seen.vibrations, ticks + 1, 'the refused tick');
  stamp += 100;
  tapAt(400, 180);
  assert.equal(seen.vibrations, ticks + 1, 'at most one a second');
  // A pinch still zooms while held.
  stamp += 100;
  pinchTo2();
  assert.equal(zoomNow(), 'translate(-360px, -180px) scale(2)');
  assert.deepEqual(said(), []);
  // A drag that is held when control is held: its up goes out, and its finger does nothing more.
  ui.show(PAD);
  await later(1000);
  down(400, 180);
  await later(450);
  said();
  ui.show(HELD);
  assert.deepEqual(said(), [[button('left', false, 640, 360)]]);
  move(500, 200);
  up(500, 200);
  assert.deepEqual(said(), []);
  // A second later the refused tick comes again.
  await later(1000);
  tapAt(400, 180);
  assert.equal(seen.vibrations, ticks + 3, 'the drag\'s armed tick, then this one');
});

test('a touch the browser takes away lets go of its button and never clicks; a lost capture is one too', async () => {
  await picture(PAD);
  down(400, 180);
  els.stage.fire('pointercancel', finger(400, 180));
  assert.deepEqual(said(), [], 'no click of a cancelled touch');
  await later(100);
  down(400, 180);
  await later(450);
  said();
  els.stage.fire('lostpointercapture', finger(400, 180));
  assert.deepEqual(said(), [[button('left', false, 640, 360)]]);
  // The up that comes after a lost capture, and a lost capture after an up, are nothing.
  up(400, 180);
  els.stage.fire('lostpointercapture', finger(400, 180));
  assert.deepEqual(said(), []);
});

test('a press on a button is never a finger: with one resting on the picture, a tap on one clicks nothing', async () => {
  await picture(PAD);
  down(400, 180, 1);
  stamp += 20;
  down(780, 20, 2, { target: els.close });
  stamp += 20;
  up(780, 20, 2, { target: els.close });
  assert.deepEqual(said(), [], 'the button\'s own up is no finger\'s');
  stamp += 20;
  up(400, 180, 1);
  assert.deepEqual(said(), [click('left', 640, 360)], 'the resting finger\'s touch is still a tap');
  // A mouse's other buttons do nothing; its main button is a finger.
  stamp += 600;
  down(400, 180, 1, { pointerType: 'mouse', button: 2 });
  up(400, 180, 1, { pointerType: 'mouse', button: 2 });
  assert.deepEqual(said(), []);
  down(400, 180, 1, { pointerType: 'mouse', button: 0 });
  up(400, 180, 1, { pointerType: 'mouse', button: 0 });
  assert.deepEqual(said(), [click('left', 640, 360)]);
});

test('the switch between stage 1\'s gestures and control\'s happens only between touches', async () => {
  await picture(LIVE);
  // A stage 1 touch when control comes on: dropped, so its lift is no click.
  down(400, 180);
  ui.show(PAD);
  up(400, 180);
  assert.deepEqual(said(), []);
  // A control touch when control goes off: dropped too, so it is no first half of a double tap.
  stamp += 600;
  down(400, 180);
  ui.show(LIVE);
  up(400, 180);
  stamp += 60;
  tapAt(400, 180);
  assert.equal(zoomNow(), 'translate(0px, 0px) scale(1)', 'one tap, and no double tap with the dropped one');
  assert.deepEqual(said(), []);
  // The mode changed in the middle of a touch: dropped as well.
  ui.show(PAD);
  stamp += 600;
  down(400, 180);
  ui.show(TOUCH);
  up(400, 180);
  assert.deepEqual(said(), []);
});

// ---- The tools and the pointer ----

test('with control on the pill and the close button don\'t fade; after it goes off they do, 3 s later', async () => {
  await picture(PAD);
  await later(5000);
  assert.equal(els.stage.classList.contains('quiet'), false);
  tapAt(400, 180);
  await later(5000);
  assert.equal(els.stage.classList.contains('quiet'), false, 'a tap is a click now, and wakes nothing');
  ui.show(LIVE);
  await later(2900);
  assert.equal(els.stage.classList.contains('quiet'), false);
  await later(100);
  assert.equal(els.stage.classList.contains('quiet'), true);
  // Faded, and control comes on: they come back and stay.
  ui.show(PAD);
  assert.equal(els.stage.classList.contains('quiet'), false);
});

test('the pointer: the PC\'s place while the phone doesn\'t lead, the aim while it does, and a plain arrow when no shape is known', async () => {
  await picture(PAD);
  ui.movePointer({ visible: true, id: 1, x: 100, y: 200 });
  assert.equal(drawnAt(), 'translate(50px, 100px)');
  // Hidden at the PC, and the phone doesn't lead: not drawn.
  ui.movePointer({ visible: false, id: 1, x: 100, y: 200 });
  assert.equal(drawnAt(), null);
  // A stroke: the phone leads, and the pointer is drawn though the PC's is hidden, as a plain arrow.
  down(400, 180);
  moveThrough(1, [[416, 180, 8], [432, 180, 8]]);
  assert.deepEqual(said(), [[place(196, 200)]]);
  assert.equal(drawnAt(), 'translate(98px, 100px)');
  assert.equal(els.pointer.style.height, '14px', 'the plain arrow, 14 px tall');
  // While it leads, fast's places are not taken: the pointer stays at the aim, in the PC's shape.
  ui.movePointer({ visible: true, id: 1, x: 900, y: 600 });
  assert.equal(drawnAt(), 'translate(98px, 100px)');
  assert.equal(els.pointer.style.height, '16px');
  up(432, 180);
  // The driver says it doesn't lead any more: the next fast place wins, and the next touch starts there.
  ui.setLeading(false);
  ui.movePointer({ visible: true, id: 1, x: 900, y: 600 });
  assert.equal(drawnAt(), 'translate(450px, 300px)');
  stamp += 100;
  tapAt(400, 180);
  assert.deepEqual(said(), [click('left', 900, 600)]);
  // A place from fast outside the picture is kept on it first.
  ui.movePointer({ visible: true, id: 1, x: -1, y: 5000 });
  stamp += 100;
  tapAt(400, 180);
  assert.deepEqual(said(), [click('left', 0, 719)]);
  // A shape not known yet, while the phone leads: the plain arrow.
  ui.setLeading(true);
  ui.movePointer({ visible: true, id: 9, x: 0, y: 0 });
  assert.equal(els.pointer.style.height, '14px');
  assert.equal(drawnAt(), 'translate(0px, 359.5px)');
});

test('the picture let go forgets the aim and the touch, and leaves nothing running', async () => {
  await picture(PAD);
  down(400, 180);
  moveThrough(1, [[416, 180, 8], [432, 180, 8]]);
  said();
  ui.show(READY);
  ui.setPicture(null);
  up(432, 180);
  assert.deepEqual(said(), []);
  assert.equal(timers.size, 0);
  await picture(PAD);
  tapAt(400, 180);
  assert.deepEqual(said(), [click('left', 640, 360)], 'the new session starts at the PC\'s place');
  // With no word from fast yet, at the desktop's middle.
  await picture(PAD, { pointer: false });
  tapAt(400, 180);
  assert.deepEqual(said(), [click('left', 640, 360)]);
});
