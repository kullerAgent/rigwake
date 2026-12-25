// The screen page in development mode, with control (stage 2, build step 2): the test panel's
// buttons for the helper's new test commands, and window.screenDev's play, record and the
// report's control figures. The driver runs in Node on the stand-in browser of harness.mjs, and
// the test plays the helper (play.mjs), with the gate of tests/wake/screen-input/helper.mjs
// behind inp. Nothing listens on a port and nothing touches the network: the panel's posts go to
// the stand-in's fetch.
// Run alone: node --test tests/wake/screen-page/control-dev.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { APP, advance, browser, keys as stage1Keys, load, seen, settle } from './harness.mjs';
import { player } from './play.mjs';
import { readInp } from '../../../wake/app/screen-input.js';

browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic } = page;
const html = readFileSync(new URL('screen.html', APP), 'utf8');
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const dev = () => globalThis.window.screenDev;

/** Every string anywhere in a value. */
function strings(value) {
  if (typeof value === 'string') return [value];
  if (value && typeof value === 'object') return Object.values(value).flatMap(strings);
  return [];
}
/** The events of packets, read as the helper reads them: from hex, as record gives them, or bytes. */
const eventsOf = (packets) => packets.flatMap((bytes) => {
  const b = typeof bytes === 'string' ? Uint8Array.from(bytes.match(/../g), (h) => parseInt(h, 16)) : bytes;
  return readInp(b, { epoch: 1, w: 1280, h: 720 }).reads?.events ?? [];
});

/** A live picture of 1280 x 720, fitted to the stage at half size, control asked for and granted. */
async function controlOn() {
  await p.fresh();
  const r = await p.toControllable();
  els.video.videoWidth = 1280;
  els.video.videoHeight = 720;
  els.video.fire('resize');
  els.control.fire('click');
  p.grant(r, 1);
  await settle();
  assert.equal(els.dock.hidden, false, 'control is on');
  dev().record(); // What came before is not this test's.
  return r;
}

/**
 * "The helper's tests": the new test commands of step 2, and step 4's three for the bond, in the
 * design's exact words.
 */
const COMMANDS = [
  'allow on', 'allow off', 'control stop', 'hotkey taken', 'hotkey free', 'secure on', 'secure off',
  'front normal', 'front admin', 'front none', 'chaos 10 10 10', 'chaos off',
  'bond reset', 'bond matches', 'bond no',
  // Full access, build step 1: the development build's new test commands, in the plan's words.
  'desktop prompt', 'desktop lock', 'desktop signin', 'desktop normal', 'ask yes', 'ask no',
  'face gone', 'face sleep', 'wake now', 'reach normal', 'reach full', 'pause old', 'pause new',
  // Full access, build step 3: the same for the move between Windows' screens and for its stop key.
  'move fail input', 'move fail capture', 'move ok', 'stopkey secure none', 'stopkey secure ok', 'stopkey heard',
  'face close',
];
/**
 * The commands a button posts just as they are. bond reset is not one of them: the page carries
 * it out itself, since it changes the page's own record in the same click (the button's part is
 * in control-bond-card.test.mjs; the driver's comes with the bond's driver).
 */
const POSTED = COMMANDS.filter((command) => command !== 'bond reset');

/** A press on one of the new buttons, as the browser hands the click to the row that holds them. */
const pressCommand = (command) => {
  const button = { tagName: 'button', dataset: { command } };
  button.closest = (sel) => (sel === 'button' ? button : null);
  els.panelControl.fire('click', { target: button });
};

test('the test panel gains a button for each new test command, its text the command', () => {
  const found = [...html.matchAll(/<button type="button" data-command="([^"]+)">([^<]+)<\/button>/g)];
  assert.deepEqual(found.map((m) => m[1]), COMMANDS);
  for (const m of found) assert.equal(m[2], m[1], 'the button says its command');
  // They sit in the panel, beside stage 1's, which stay as they are.
  const panel = html.slice(html.indexOf('id="panel"'), html.indexOf('</details>'));
  assert.ok(panel.includes('id="panelControl"'));
  assert.equal(found.every((m) => panel.includes(m[0])), true);
  assert.deepEqual(stage1Keys.map((key) => key.dataset.test), ['drop 5', 'drop 19', 'drop 25', 'lock on', 'lock off', 'stop', 'quit']);
});

test('a new button posts its command, unsealed, to the test channel', async () => {
  assert.equal(els.panel.hidden, false);
  assert.equal(POSTED.length, COMMANDS.length - 1);
  for (const command of POSTED) {
    const fetches = seen.fetches.length;
    pressCommand(command);
    assert.equal(seen.fetches.length, fetches + 1, command);
    const call = seen.fetches.at(-1);
    assert.equal(call.url, '/dev-ntfy/rws-dev-test');
    assert.equal(call.init.method, 'POST');
    assert.equal(call.init.body, command);
  }
  // A click on the row between its buttons posts nothing.
  const fetches = seen.fetches.length;
  els.panelControl.fire('click');
  assert.equal(seen.fetches.length, fetches);
  await settle();
});

// ---- play and record ----

test('the report before any control: nothing asked, nothing sent, no answer, no target', async () => {
  assert.deepEqual(Object.keys(dev()), ['report', 'test', 'outside', 'play', 'record', 'still']);
  await p.fresh();
  const report = dev().report();
  assert.deepEqual(report.control, { asking: false, on: false, held: false });
  assert.equal(report.touch, false);
  assert.deepEqual(report.grant, { asks: 0, grant: 0, epoch: 0, inp: false });
  assert.deepEqual(report.sent, { place: 0, button: 0, wheel: 0, key: 0, chr: 0, text: 0, rel: 0 });
  assert.deepEqual([report.answer, report.target], [null, null]);
});

test('play feeds a script to the stage\'s own listeners: a Pad tap clicks at the pointer, on target 5', async () => {
  const r = await controlOn();
  // The pointer is at the desktop's middle, the model's fifth target.
  const played = dev().play([
    { type: 'down', id: 1, x: 400, y: 300, after: 0 },
    { type: 'up', id: 1, x: 400, y: 300, after: 40 },
  ]);
  await advance(40);
  assert.equal(await played, true);
  assert.deepEqual(eventsOf(r.inp.sent).filter((ev) => ev.kind === 'btn'), [
    { kind: 'btn', button: 0, action: 1, x: 640, y: 360 },
    { kind: 'btn', button: 0, action: 0, x: 640, y: 360 },
  ]);
  p.answerInp(r);
  const report = dev().report();
  assert.deepEqual(report.control, { asking: false, on: true, held: false });
  assert.deepEqual(report.grant, { asks: 1, grant: 7, epoch: 1, inp: true });
  assert.equal(report.sent.button, 2);
  assert.equal(report.target, 5);
  assert.equal(report.answer.buttons, 0, 'the newest answer holds nothing');
  assert.equal(report.answer.done >= 2, true);
  assert.deepEqual([report.answer.keys, report.answer.refusals, report.answer.stuck, report.answer.blocked], [0, 0, false, false]);
  // Nothing in it but figures, flags and stage 1's view and states.
  assert.deepEqual(strings(report), ['live', 'live']);
});

test('record gives the fingers as play takes them, the input and the packets; played again, the same click goes', async () => {
  const r = await controlOn();
  els.modeTouch.fire('click');
  // A Touch tap on the model's first target: 213, 120 on the desktop is 186.5, 60 on the stage.
  const played = dev().play([
    { type: 'down', id: 4, x: 187, y: 60, after: 0 },
    { type: 'up', id: 4, x: 187, y: 60, after: 30 },
  ]);
  await advance(30);
  assert.equal(await played, true);
  p.answerInp(r);
  assert.equal(dev().report().target, 1);
  assert.equal(dev().report().touch, true);
  const rec = dev().record();
  assert.deepEqual(Object.keys(rec), ['fingers', 'input', 'packets']);
  assert.deepEqual(rec.fingers, [
    { type: 'down', id: 4, x: 187, y: 60, after: 0 },
    { type: 'up', id: 4, x: 187, y: 60, after: 30 },
  ]);
  assert.deepEqual(rec.input.map((step) => step.items.map((item) => item.type)), [['place', 'button', 'button']]);
  assert.deepEqual(rec.input[0].items[1], { type: 'button', button: 'left', down: true, x: 214, y: 120 });
  assert.ok(rec.packets.length >= 1 && rec.packets.every((packet) => /^[0-9a-f]+$/.test(packet.hex) && Number.isFinite(packet.at)));
  const clicks = eventsOf(rec.packets.map((packet) => packet.hex)).filter((ev) => ev.kind === 'btn');
  assert.deepEqual(clicks.map((ev) => [ev.action, ev.x, ev.y]), [[1, 214, 120], [0, 214, 120]]);
  // Once read, the record starts afresh.
  assert.deepEqual(dev().record(), { fingers: [], input: [], packets: [] });
  // The fingers, played again 300 ms on, make the same click.
  await advance(300);
  const sent = r.inp.sent.length;
  const again = dev().play(rec.fingers);
  await advance(30);
  assert.equal(await again, true);
  assert.deepEqual(eventsOf(r.inp.sent.slice(sent)).filter((ev) => ev.kind === 'btn').map((ev) => [ev.action, ev.x, ev.y]), [[1, 214, 120], [0, 214, 120]]);
  p.answerInp(r);
});

test('play takes the wheel and a cancel, and refuses a script it can\'t play, playing none of it', async () => {
  const r = await controlOn();
  const sent = r.inp.sent.length;
  const played = dev().play([{ type: 'wheel', x: 400, y: 180, dx: 0, dy: 120, after: 0 }]);
  assert.equal(await played, true);
  await p.pass(r, 100);
  assert.equal(eventsOf(r.inp.sent.slice(sent)).some((ev) => ev.kind === 'whl'), true, 'the wheel scrolls at the PC');
  assert.equal(dev().report().sent.wheel, 1);
  // A finger the browser took away: no click comes of it.
  const before = r.inp.sent.length;
  assert.equal(await dev().play([{ type: 'down', id: 2, x: 400, y: 180 }, { type: 'cancel', id: 2 }]), true);
  await p.pass(r, 500);
  assert.equal(eventsOf(r.inp.sent.slice(before)).some((ev) => ev.kind === 'btn'), false);
  assert.deepEqual(dev().record().fingers.map((step) => step.type), ['wheel', 'down', 'cancel']);
  // Scripts it refuses, whole: no step of them reaches the stage.
  const bad = [
    null, 'down', [{ type: 'jump', id: 1, x: 1, y: 1 }], [{ type: 'down', id: 1, x: Number.NaN, y: 1 }],
    [{ type: 'down', id: -1, x: 1, y: 1 }], [{ type: 'down', id: 1, x: 1, y: 1, after: -5 }],
    [{ type: 'down', id: 1, x: 1, y: 1 }, { type: 'up', id: 1, x: 1, y: 1, after: 120_000 }],
    [{ type: 'wheel', x: 1, y: 1, dx: 0 }], Array.from({ length: 10_001 }, () => ({ type: 'cancel', id: 1 })),
  ];
  for (const script of bad) assert.equal(await dev().play(script), false, JSON.stringify(script)?.slice(0, 60));
  await p.pass(r, 200);
  assert.deepEqual(dev().record().fingers, [], 'none of them played a step');
});
