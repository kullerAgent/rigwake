// The screen page and a pointer that Windows hides. Windows gives no valid place for a hidden
// pointer, often 0, 0, and the helper sends it all the same with visible 0. The page takes the
// flag and the shape and never that place: the next finger move, the packet it makes and the
// zoomed view all go on from where the pointer was last seen. The page's driver runs on the
// stand-in browser of harness.mjs, and the test plays the helper (play.mjs), its fast packets
// among them. Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/control-hidden-pointer.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { browser, clock, down, keyboardTo, load, moveThrough, settle, up } from './harness.mjs';
import { player } from './play.mjs';
import { readInp } from '../../../wake/app/screen-input.js';

browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic, view, driver } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);

const control = () => view.controlOf(driver.modelNow(), clock.steady);
/** The pointer events' time on the page's clock. */
const sync = () => { stamp = clock.steady; };

/** A fast packet: the PC's pointer in shape 7, at x, y, visible or hidden. */
function fastAt(r, x, y, visible = true) {
  const packet = new DataView(new ArrayBuffer(8));
  packet.setUint8(0, 1);
  packet.setUint8(1, visible ? 1 : 0);
  packet.setUint16(2, 7, true);
  packet.setInt16(4, x, true);
  packet.setInt16(6, y, true);
  r.fast.onmessage({ data: packet.buffer });
}
/** What Windows says of a hidden pointer: not visible, at the desktop's top left corner. */
const hiddenAtCorner = (r) => fastAt(r, 0, 0, false);

/** A live 1280 x 720 picture on the stage of 800 x 360, shown at half size from 80, 0. Control is off. */
async function live() {
  keyboardTo(0);
  await p.fresh();
  const r = await p.toControllable();
  els.video.videoWidth = 1280;
  els.video.videoHeight = 720;
  els.video.fire('resize');
  const rgba = Buffer.from(new Uint8Array(32 * 32 * 4).fill(255)).toString('base64');
  r.ctl.onmessage({ data: JSON.stringify({ y: 'shape', id: 7, w: 32, h: 32, hx: 0, hy: 0, rgba }) });
  return r;
}

/** The same with control on, in Pad. No fast packet yet. */
async function controlOn() {
  const r = await live();
  driver.onControl();
  p.grant(r, 1);
  await settle();
  assert.equal(control(), 'on');
  assert.equal(driver.modelNow().mode, 'pad');
  return r;
}

/**
 * A finger moves the pointer in Pad: 9 px that only start the stroke, then `px` more, 1 px every
 * 8 ms, which is 1.42 desktop px each. Gives the newest place the page sent for it.
 */
async function stroke(r, px = 1) {
  const from = r.inp.sent.length;
  sync();
  down(400, 180);
  moveThrough(1, [[409, 180, 8], ...Array.from({ length: px }, (_, i) => [410 + i, 180, 8])]);
  stamp += 8;
  up(409 + px, 180);
  await p.pass(r, 100);
  const reads = r.inp.sent.slice(from).map((bytes) => readInp(bytes, { epoch: 1, w: 1280, h: 720 }).reads);
  return reads.filter((read) => read.pos).map((read) => [read.x, read.y]).at(-1) ?? null;
}

/** The place is one small step to the right of x, y. */
function oneStepFrom(place, [x, y], why) {
  assert.ok(place, 'a place went out');
  assert.ok(place[0] > x && place[0] <= x + 3 && place[1] === y, `${why}: went to ${place}, from ${[x, y]}`);
}

/** Where a desktop place is seen on the stage, from the picture's own transform. */
function seenAt([x, y]) {
  const [, tx, ty, z] = els.picture.style.transform.match(/^translate\((.+)px, (.+)px\) scale\((.+)\)$/).map(Number);
  return [80 + tx + (x / 2) * z, ty + (y / 2) * z];
}

test('Pad: a hidden pointer\'s place is not taken, and the next finger move goes on from where it was last seen', async () => {
  const r = await controlOn();
  fastAt(r, 1000, 500);
  hiddenAtCorner(r);
  oneStepFrom(await stroke(r), [1000, 500], 'one small step');
});

test('Pad: the pointer the phone led, then hidden by Windows: the next finger move goes on from where the phone left it', async () => {
  const r = await controlOn();
  fastAt(r, 1000, 500);
  const left = await stroke(r, 40);
  assert.ok(left[0] > 1040 && left[1] === 500, 'the phone led it away from the PC\'s place');
  // The phone stops leading 300 ms after the finger's last move.
  await p.pass(r, 400);
  hiddenAtCorner(r);
  oneStepFrom(await stroke(r), left, 'one small step');
});

test('Pad: the first word of the pointer says hidden: the place is not known, and a finger starts from the desktop\'s middle', async () => {
  const r = await controlOn();
  hiddenAtCorner(r);
  oneStepFrom(await stroke(r), [640, 360], 'one small step');
});

test('Pad, zoomed: after a hidden place the keyboard opening and shutting keeps the last seen place in sight', async () => {
  const r = await controlOn();
  const place = [1000, 500];
  fastAt(r, ...place);
  els.dockZoom.fire('click');
  assert.match(els.picture.style.transform, /scale\(2\)$/);
  hiddenAtCorner(r);
  const inSight = (height, why) => {
    const [x, y] = seenAt(place);
    assert.ok(x >= 0 && x <= 800 && y >= 0 && y <= height, `${why}: the place is seen at ${[x, y]}`);
  };
  els.dockKeys.fire('click');
  keyboardTo(150);
  assert.equal(driver.modelNow().keyboard, true);
  inSight(210, 'the keyboard open');
  keyboardTo(0);
  inSight(360, 'the keyboard shut');
});

test('control off: a hidden pointer is not drawn, and one seen again is drawn at its new place', async () => {
  const r = await live();
  assert.equal(control(), 'off');
  const drawnAt = () => (els.pointer.hidden ? null : els.pointer.style.transform);
  fastAt(r, 1000, 500);
  assert.equal(drawnAt(), 'translate(500px, 250px)');
  hiddenAtCorner(r);
  assert.equal(drawnAt(), null);
  fastAt(r, 200, 100);
  assert.equal(drawnAt(), 'translate(100px, 50px)');
});
