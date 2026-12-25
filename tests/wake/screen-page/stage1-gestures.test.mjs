// Stage 1's gestures with control off, kept exactly as they are. A scripted run of every stage 1
// gesture of wake/app/screen-ui.js on a live picture, and after each event what the page did: the
// picture's transform, its glide, the fading tools, pointer captures and default actions stopped.
// The list (stage1-gestures.txt, beside this file) was recorded once, in build step 1, before any
// stage 2 change to screen-ui.js; from then on the run must give the same list. Design: "Control
// off: stage 1's gestures stay exactly as they are" in
// docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
// The module runs on the stand-in browser of harness.mjs, as in ui.test.mjs. Nothing listens on a
// port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/stage1-gestures.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { APP, advance, browser } from './harness.mjs';

browser();
const ui = await import(new URL('screen-ui.js', APP).href);
const sv = await import(new URL('screen-view.js', APP).href);
const { els } = ui;

const LIST = new URL('./stage1-gestures.txt', import.meta.url);

// ---- The views, as the driver gets them ----

const after = (...events) => events.reduce((model, ev) => sv.reduce(model, ev), sv.initialModel(true));
const ASKED = { type: 'asked', at: 0 };
const TO_UP = [ASKED, { type: 'stream_open' }, { type: 'start_sent', at: 0 }, { type: 'offer' }, { type: 'answer_sent', at: 0 }, { type: 'linked', at: 0 }];
const READY = sv.screenOf(after(), 0);
const ASKING = sv.screenOf(after(ASKED), 0);
const LIVE = sv.screenOf(after(...TO_UP, { type: 'state', s: 'live', at: 0 }, { type: 'frame', at: 0 }), 0);
const LOCKED = sv.screenOf(after(...TO_UP, { type: 'state', s: 'locked', at: 0 }), 0);

// ---- What the page did ----

let captures = 0;
let prevented = 0;
els.stage.setPointerCapture = () => { captures += 1; };
const lines = [];
/** A number as the list keeps it: to a millionth, so a float's last bit doesn't count. */
const kept = (text) => text.replace(/-?\d+(?:\.\d+)?(?:e-?\d+)?/g, (n) => String(Number(Number(n).toFixed(6))));
/** One line for an event: what was done, then the page's state after it. */
function note(what) {
  const yes = (on) => (on ? 'yes' : 'no');
  const placed = ['left', 'top', 'width', 'height'].map((side) => els.picture.style[side]).join(' ');
  lines.push(kept(`${what} | ${els.picture.style.transform} | at ${placed} | glide ${yes(els.picture.classList.contains('glide'))}` +
    ` | quiet ${yes(els.stage.classList.contains('quiet'))} | captures ${captures} | stopped ${prevented}`));
}

// ---- The gestures ----

let stamp = 1000;
const finger = (x, y, id, more) => ({
  pointerId: id, clientX: x, clientY: y, pointerType: 'touch', button: 0, timeStamp: stamp, target: els.stage,
  preventDefault: () => { prevented += 1; }, ...more,
});
const fire = (type, x, y, id = 1, more = {}) => {
  els.stage.fire(type, finger(x, y, id, more));
  note(`${type} ${id} ${x},${y}${more.pointerType === 'mouse' ? ` mouse ${more.button}` : ''}${more.target === els.close ? ' on close' : ''}`);
};
const down = (x, y, id, more) => fire('pointerdown', x, y, id, more);
const move = (x, y, id) => fire('pointermove', x, y, id);
const up = (x, y, id, more) => fire('pointerup', x, y, id, more);
function tap(x, y) {
  down(x, y);
  stamp += 40;
  up(x, y);
  stamp += 60;
}
const wait = () => { stamp += 1000; };
function wheel(deltaY, ctrlKey = false) {
  els.stage.fire('wheel', { deltaY, clientX: 400, clientY: 180, ctrlKey, preventDefault: () => { prevented += 1; } });
  note(`wheel ${deltaY}${ctrlKey ? ' ctrl' : ''}`);
}
async function later(ms) {
  await advance(ms);
  note(`${ms} ms on`);
}
function show(name, view) {
  ui.show(view);
  note(`show ${name}`);
}

/** Every stage 1 gesture, on a live picture of 1280 by 720 on the stage of 800 by 360. */
async function run() {
  ui.show(READY);
  ui.setPicture(null);
  show('live', LIVE);
  ui.setPicture({ id: 'the PC stream' });
  els.video.videoWidth = 1280;
  els.video.videoHeight = 720;
  els.video.fire('resize');
  note('video 1280 by 720');
  await later(3000);
  // A tap brings the tools back; two zoom to 2x there and glide; two more go back.
  tap(400, 180);
  tap(402, 181);
  els.picture.fire('transitionend', { propertyName: 'opacity' });
  note('transitionend opacity');
  els.picture.fire('transitionend', { propertyName: 'transform' });
  note('transitionend transform');
  wait();
  tap(300, 100);
  tap(300, 100);
  // Two taps too far apart in place, then in time.
  wait();
  tap(100, 100);
  tap(160, 100);
  wait();
  tap(100, 100);
  stamp += 300;
  tap(100, 100);
  await later(3000);
  // One finger: the whole desktop does not pan; a zoomed one does, and stops at the stage's edge.
  down(400, 180);
  move(500, 250);
  up(500, 250);
  wait();
  tap(400, 180);
  tap(402, 181);
  wait();
  down(400, 180);
  move(404, 180);
  move(430, 180);
  move(430, 150);
  move(2000, 150);
  move(2000, -2000);
  stamp += 50;
  up(2000, -2000);
  stamp += 50;
  tap(2000, -2000);
  // A wander under 10 px is a tap; over it, a drag; a touch held over 500 ms, none.
  for (const by of [9, 9, 11, 11]) {
    if (by === 11) wait();
    down(400, 180);
    stamp += 20;
    move(400 + by, 180);
    stamp += 20;
    up(400 + by, 180);
    stamp += 60;
  }
  wait();
  down(400, 180);
  stamp += 501;
  up(400, 180);
  stamp += 60;
  tap(400, 180);
  // A pinch zooms around the fingers and leaves no tap; it stops at 4x and at the whole desktop.
  wait();
  down(350, 180, 1);
  down(450, 180, 2);
  move(300, 180, 1);
  move(500, 180, 2);
  stamp += 30;
  up(300, 180, 1);
  up(500, 180, 2);
  stamp += 30;
  tap(500, 180);
  wait();
  down(390, 180, 1);
  down(410, 180, 2);
  move(0, 180, 1);
  move(800, 180, 2);
  move(390, 180, 1);
  move(410, 180, 2);
  up(390, 180, 1);
  up(410, 180, 2);
  // A touch the browser takes away is no tap, and no half of a double-tap.
  wait();
  tap(100, 100);
  down(100, 100);
  fire('pointercancel', 100, 100);
  stamp += 20;
  tap(100, 100);
  wait();
  tap(100, 100);
  down(100, 100);
  fire('lostpointercapture', 100, 100);
  stamp += 20;
  tap(100, 100);
  await later(3000);
  down(100, 100);
  fire('pointercancel', 100, 100);
  fire('pointercancel', 100, 100, 7);
  up(100, 100, 7);
  // A press on the close button is its own; a mouse counts by its main button.
  for (let i = 0; i < 2; i += 1) {
    down(780, 20, 1, { target: els.close });
    stamp += 40;
    up(780, 20, 1, { target: els.close });
    stamp += 60;
  }
  wait();
  down(400, 180, 1, { pointerType: 'mouse', button: 2 });
  up(400, 180, 1, { pointerType: 'mouse', button: 2 });
  down(400, 180, 1, { pointerType: 'mouse', button: 0 });
  up(400, 180, 1, { pointerType: 'mouse', button: 0 });
  els.stage.fire('contextmenu', { preventDefault: () => { prevented += 1; } });
  note('contextmenu');
  // The wheel zooms at the mouse; a trackpad pinch, a wheel with Ctrl, in finer steps.
  wheel(-Math.log(2) / 0.002);
  wheel(Math.log(2) / 0.01, true);
  // No gesture moves a picture that is not seen.
  show('locked', LOCKED);
  wait();
  tap(400, 180);
  tap(400, 180);
  wait();
  down(350, 180, 1);
  down(450, 180, 2);
  move(300, 180, 1);
  move(500, 180, 2);
  up(300, 180, 1);
  up(500, 180, 2);
  wheel(-Math.log(2) / 0.002);
  show('asking', ASKING);
  wheel(-Math.log(2) / 0.002);
  await later(3000);
}

test('with control off, every stage 1 gesture gives the list recorded before stage 2 changed the page', async () => {
  await run();
  const recorded = existsSync(LIST) ? readFileSync(LIST, 'utf8').split(/\r?\n/).filter((line) => line !== '') : null;
  assert.ok(recorded, `no list recorded yet; this run gives ${JSON.stringify(lines)}`);
  assert.deepEqual(lines, recorded);
});
