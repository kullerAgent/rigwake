// The screen page with control on, from the finger to the helper (stage 2, build step 2): fingers
// on the stage of the loaded page, screen-ui.js's sorter, the driver's sender, and the gate of
// tests/wake/screen-input/helper.mjs behind inp. A stroke then a tap in Pad and a tap in Touch
// give the right places for the picture's size; right click, drag and scroll send what the design
// says; the PC's pointer wins again once the phone stops leading; and ending control while a
// finger holds a drag leaves nothing held. The test plays the helper (play.mjs). Nothing listens
// on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/control-pointing.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { advance, browser, clock, down, load, move, moveThrough, moveTogether, seen, settle, up } from './harness.mjs';
import { controlText, player } from './play.mjs';
import { readInp } from '../../../wake/app/screen-input.js';

browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic, view, driver } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);

const control = () => view.controlOf(driver.modelNow(), clock.steady);
const NOTHING_HELD = { buttons: 0, keys: [] };
/** A button event as the helper reads it: 0 is left, 1 right; action 1 is down. */
const btn = (button, action, x, y) => ({ kind: 'btn', button, action, x, y });
/** The pointer events' time on the page's clock. */
const sync = () => { stamp = clock.steady; };

/**
 * What the page sent on inp from packet `from` on, read as the helper reads it: each event once,
 * by its number (a packet resent before its answer came carries the same ones again), and the
 * newest place.
 */
function sentSince(inp, from) {
  const reads = inp.sent.slice(from).map((bytes) => readInp(bytes, { epoch: 1, w: 1280, h: 720 }).reads);
  const byNumber = new Map();
  for (const r of reads) r.events.forEach((e, i) => byNumber.set(r.next - r.events.length + i, e));
  const events = [...byNumber.entries()].sort(([a], [b]) => a - b).map(([, e]) => e);
  return { events, place: reads.filter((r) => r.pos).map((r) => [r.x, r.y]).at(-1) ?? null };
}

/** A tap: down and up 40 ms apart. */
function tapAt(x, y) {
  down(x, y);
  stamp += 40;
  up(x, y);
}

/** A fast packet: the PC's pointer, visible, in shape `id`, at x, y. */
function fastAt(r, x, y, id = 7) {
  const packet = new DataView(new ArrayBuffer(8));
  packet.setUint8(0, 1);
  packet.setUint8(1, 1);
  packet.setUint16(2, id, true);
  packet.setInt16(4, x, true);
  packet.setInt16(6, y, true);
  r.fast.onmessage({ data: packet.buffer });
}

/**
 * A live 1280 x 720 picture on the stage of 800 x 360, shown at half size from 80, 0, and control
 * on with its inp open. No fast packet yet: the pointer starts at the desktop's middle.
 */
async function controlOn(granted = {}) {
  await p.fresh();
  const r = await p.toControllable();
  els.video.videoWidth = 1280;
  els.video.videoHeight = 720;
  els.video.fire('resize');
  driver.onControl();
  p.grant(r, 1, granted);
  await settle();
  assert.equal(control(), 'on');
  sync();
  return r;
}

test('a stroke then a tap in Pad, and a tap in Touch, send the right places for the picture\'s size', async () => {
  const r = await controlOn();
  // From the middle, two steps of 16 px at 2,000 px/s: 2 x 16 x 3 x 2 = 192 desktop px right.
  down(400, 180);
  moveThrough(1, [[416, 180, 8], [432, 180, 8], [448, 180, 8]]);
  stamp += 8;
  up(448, 180);
  await p.pass(r, 100);
  assert.deepEqual(sentSince(r.inp, 0), { events: [], place: [832, 360] }, 'the move goes alone, on a drawn frame');
  let from = r.inp.sent.length;
  stamp += 100;
  tapAt(448, 180);
  await p.pass(r, 100);
  assert.deepEqual(sentSince(r.inp, from).events, [btn(0, 1, 832, 360), btn(0, 0, 832, 360)]);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  // Touch: where the finger lands. 500, 250 on the stage is 420, 250 on the picture: 840, 500.
  driver.onMode('touch');
  assert.equal(driver.modelNow().mode, 'touch');
  from = r.inp.sent.length;
  stamp += 600;
  tapAt(500, 250);
  await p.pass(r, 100);
  assert.deepEqual(sentSince(r.inp, from).events, [btn(0, 1, 840, 500), btn(0, 0, 840, 500)]);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  assert.equal(control(), 'on');
});

test('Touch: the grant\'s double-click time is the snap\'s', async () => {
  // Two taps 10 px apart, their lifts 400 ms apart: 500, 250 is 840, 500 on the desktop, and
  // 510, 250 is 860, 500.
  const twoTaps = async (r) => {
    driver.onMode('touch');
    const from = r.inp.sent.length;
    stamp += 600;
    tapAt(500, 250);
    stamp += 360;
    tapAt(510, 250);
    await p.pass(r, 100);
    return sentSince(r.inp, from).events.filter((e) => e.action === 1).map((e) => [e.x, e.y]);
  };
  // The PC's is 300 ms: the second tap is too late to snap.
  let r = await controlOn({ dbl: 300 });
  assert.deepEqual(await twoTaps(r), [[840, 500], [860, 500]]);
  // Windows' usual 500 ms: it snaps.
  r = await controlOn({ dbl: 500 });
  assert.deepEqual(await twoTaps(r), [[840, 500], [840, 500]]);
});

test('right click, drag and scroll send what the design says', async () => {
  const r = await controlOn();
  // A two-finger tap: a right click where the pointer is.
  down(400, 180, 1);
  stamp += 20;
  down(440, 180, 2);
  stamp += 100;
  up(440, 180, 2);
  up(400, 180, 1);
  await p.pass(r, 100);
  assert.deepEqual(sentSince(r.inp, 0).events, [btn(1, 1, 640, 360), btn(1, 0, 640, 360)]);
  // A long press holds the left button; moving drags; lifting drops where the pointer went.
  let from = r.inp.sent.length;
  sync();
  down(400, 180);
  await advance(450);
  sync();
  p.answerInp(r);
  assert.deepEqual(r.gate.held(), { buttons: 1, keys: [] });
  moveThrough(1, [[416, 180, 8], [432, 180, 8]]);
  stamp += 8;
  up(432, 180);
  await p.pass(r, 200);
  assert.deepEqual(sentSince(r.inp, from).events, [btn(0, 1, 640, 360), btn(0, 0, 832, 360)]);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  // Two fingers up 50 px: the content goes up, so the wheel turns towards the user, at the pointer.
  from = r.inp.sent.length;
  stamp += 1000;
  down(400, 150, 1);
  down(440, 150, 2);
  moveTogether([{ id: 1, from: [400, 150], to: [400, 100] }, { id: 2, from: [440, 150], to: [440, 100] }], 5, 40);
  stamp += 30;
  up(400, 100, 1);
  up(440, 100, 2);
  await p.pass(r, 200);
  const wheels = sentSince(r.inp, from).events;
  assert.ok(wheels.length >= 1);
  for (const w of wheels) assert.deepEqual([w.kind, w.dx, w.x, w.y], ['whl', 0, 832, 360]);
  assert.equal(wheels.reduce((sum, w) => sum + w.dy, 0), -72, '6 steps of 5 px at half size: 12 units each');
  assert.equal(control(), 'on');
});

test('the phone leads while the finger moves the pointer, and the PC\'s place wins again 300 ms later', async () => {
  const r = await controlOn();
  const rgba = Buffer.from(new Uint8Array(32 * 32 * 4).fill(255)).toString('base64');
  r.ctl.onmessage({ data: JSON.stringify({ y: 'shape', id: 7, w: 32, h: 32, hx: 0, hy: 0, rgba }) });
  fastAt(r, 100, 100);
  assert.equal(els.pointer.style.transform, 'translate(50px, 50px)');
  sync();
  down(400, 180);
  moveThrough(1, [[416, 180, 8], [432, 180, 8], [448, 180, 8]]);
  stamp += 8;
  up(448, 180);
  assert.equal(els.pointer.style.transform, 'translate(146px, 50px)', 'the aim, 192 desktop px on');
  // The PC's echo, or its own mouse, while the phone leads: not taken.
  fastAt(r, 900, 600);
  assert.equal(els.pointer.style.transform, 'translate(146px, 50px)');
  await p.pass(r, 400);
  fastAt(r, 900, 600);
  assert.equal(els.pointer.style.transform, 'translate(450px, 300px)');
  const from = r.inp.sent.length;
  stamp += 100;
  tapAt(400, 180);
  await p.pass(r, 100);
  assert.deepEqual(sentSince(r.inp, from).events, [btn(0, 1, 900, 600), btn(0, 0, 900, 600)]);
});

test('Tap to picture: from a tap\'s lift to the first frame taken after the PC had the click, in the sheet', async () => {
  const r = await controlOn();
  // The helper's clock is the page's here, so a frame's stamp and the answer's time compare. Each
  // frame is captured 35 ms before it is expected to show (play.mjs).
  r.ahead = 0;
  const tapRow = () => Object.fromEntries(els.sheetRows.children.map((row) => [row.children[0].textContent, row.children[1].textContent]))['Tap to picture'];
  const tapMs = () => globalThis.window.screenDev.report().tapMs;
  els.pill.fire('click');
  assert.equal(tapRow(), '–', 'no tap yet');
  // A stroke and a long press's drag are no taps.
  down(400, 180);
  moveThrough(1, [[416, 180, 8], [432, 180, 8]]);
  stamp += 8;
  up(432, 180);
  sync();
  down(400, 180);
  await advance(450);
  sync();
  up(400, 180);
  await p.pass(r, 300);
  assert.equal(tapMs(), null);
  // A tap, lifted at T0. The gate answers it in the next step of 50 ms, at T0 + 50: the frame shown
  // in that step was captured before then; the one in the step after, at T0 + 100 - 30, is the
  // first after it, expected at T0 + 105.
  sync();
  down(400, 180);
  await advance(40);
  sync();
  up(400, 180);
  await p.pass(r, 200);
  assert.equal(tapMs(), 105);
  // A second tap whose answer waits 100 ms more: 205. The figure is the median of the two.
  sync();
  down(400, 180);
  await advance(40);
  sync();
  up(400, 180);
  await p.pass(r, 100, { answers: false });
  await p.pass(r, 200);
  assert.equal(tapMs(), 155);
  await p.pass(r, 1000);
  assert.equal(tapRow(), '155 ms');
  // Control off: a dash, whatever was measured.
  driver.onControl();
  await p.pass(r, 1000);
  assert.equal(tapRow(), '–');
  assert.equal(tapMs(), null);
});

test('the refused tick comes at most once a second, whichever part of the page refused', async () => {
  const r = await controlOn();
  // The PC suspends the grant: held.
  r.ctl.onmessage({ data: controlText({ on: false, g: 7, r: 'nosignal', keep: true }) });
  await settle();
  assert.equal(control(), 'held');
  const ticks = seen.vibrations;
  // The stage's sorter refuses a tap, and the driver a down handed to it, in the same second.
  sync();
  tapAt(400, 180);
  assert.equal(seen.vibrations, ticks + 1, 'the sorter\'s refusal');
  driver.onInput([{ type: 'button', button: 'left', down: true, x: 100, y: 200 }]);
  assert.equal(seen.vibrations, ticks + 1, 'and none more in that second');
  await advance(1000);
  driver.onInput([{ type: 'button', button: 'left', down: true, x: 100, y: 200 }]);
  assert.equal(seen.vibrations, ticks + 2, 'a second later, the next');
  sync();
  tapAt(400, 180);
  assert.equal(seen.vibrations, ticks + 2);
});

test('ending control while a finger holds a drag lets go, and that finger sends nothing more', async () => {
  const ways = {
    'the tool': () => driver.onControl(),
    Back: () => driver.onBack(),
    'the tray at the PC': (r) => p.endGrant(r, 'tray'),
  };
  for (const [way, act] of Object.entries(ways)) {
    const r = await controlOn();
    down(400, 180);
    await advance(450);
    sync();
    p.answerInp(r);
    assert.deepEqual(r.gate.held(), { buttons: 1, keys: [] }, way);
    act(r);
    assert.equal(control(), 'off', way);
    p.answerInp(r);
    assert.deepEqual(r.gate.held(), NOTHING_HELD, way);
    const sent = r.inp.sent.length;
    move(500, 200);
    stamp += 8;
    up(500, 200);
    await p.pass(r, 300);
    assert.equal(r.inp.sent.length, sent, way);
    assert.equal(els.picture.style.transform, 'translate(0px, 0px) scale(1)', `${way}: stage 1 took nothing of it`);
  }
});
