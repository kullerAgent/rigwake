// The screen page's driver, wake/app/screen.js, with control (stage 2, build step 2): the ask
// and its answers, the given-up ask, inp, the sender on its clock and its answers read back, and
// every way control ends. The UI that shows control comes later: these tests call the driver's
// handlers as the UI will, and read the model it keeps. The test plays the helper (play.mjs),
// with the gate of tests/wake/screen-input/helper.mjs behind inp. Nothing listens on a port and
// nothing touches the network.
// Run alone: node --test tests/wake/screen-page/control-grant.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { advance, browser, channel, clock, hide, load, seen, settle, unhide } from './harness.mjs';
import { HELLO, STATS, ctlNoText, grantText, controlText, player, stateText } from './play.mjs';
import { readInp } from '../../../wake/app/screen-input.js';

browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic, view, driver } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);

const model = () => driver.modelNow();
const control = () => view.controlOf(model(), clock.steady);
const note = () => model().ctlNote?.text ?? '';
const ASK = (a) => ({ y: 'ctl_ask', a, want: ['ptr', 'key', 'txt'] });
const END = { y: 'ctl_end' };
const LEFT_DOWN = { type: 'button', button: 'left', down: true, x: 100.5, y: 200.25 };
const LEFT_UP = { type: 'button', button: 'left', down: false, x: 100.5, y: 200.25 };
const CTRL_DOWN = { type: 'key', key: 'ControlLeft', action: 'down' };
const CTRL_UP = { type: 'key', key: 'ControlLeft', action: 'up' };
const NOTHING_HELD = { buttons: 0, keys: [] };
/** The helper's messages on ctl, read only for the words of its refusals. */
const CHANNEL_RS = readFileSync(new URL('../../../wake/screen/src/channel.rs', import.meta.url), 'utf8');

/** The events of every packet the page sent on `inp`, read as the helper reads them. */
const eventsOn = (inp, epoch = 1) => inp.sent.flatMap((bytes) => readInp(bytes, { epoch, w: 1280, h: 720 }).reads?.events ?? []);

/**
 * A packet with no event and no place: the page answers each new epoch with one at once (full
 * access, build step 1), so the helper's quiet time starts before a person can tap.
 */
const EMPTY = (epoch) => ({ epoch, pkt: 1, next: 1, x: 0, y: 0, pos: false, buttons: 0, keys: [], events: [] });

/**
 * A live picture, control asked for and granted: control on, with inp open, and the page's
 * answer to the new epoch (one packet with no event) answered by the gate.
 */
async function controlOn(opts) {
  await p.fresh();
  const r = await p.toControllable();
  driver.onControl();
  assert.deepEqual(p.said(r), [ASK(1)]);
  p.grant(r, 1, opts);
  await settle();
  assert.equal(control(), 'on');
  assert.deepEqual(r.inp.sent.map((bytes) => readInp(bytes, { epoch: 1, w: 1280, h: 720 }).reads), [EMPTY(1)]);
  p.answerInp(r);
  return r;
}

test('an ask ends in control: one ctl_ask, the grant, its inp and control on, with one tick', async () => {
  await p.fresh();
  const r = await p.toControllable();
  assert.deepEqual(p.said(r), [], 'nothing of control is said before the tap');
  has(model(), { can: 'yes', allow: true, control: 'off' });
  const ticks = seen.vibrations;
  driver.onControl();
  // The helper's own text, to the letter.
  assert.equal(r.ctl.sent.at(-1), '{"y":"ctl_ask","a":1,"want":["ptr","key","txt"]}');
  assert.deepEqual(p.said(r), [ASK(1)]);
  assert.equal(control(), 'asking');
  assert.equal(note(), 'Asking the PC…');
  // inp comes first, still connecting; then grant and control on.
  const inp = p.openInp(r, 'connecting');
  assert.equal(inp.binaryType, 'arraybuffer');
  r.ctl.onmessage({ data: grantText(1, 7, 500) });
  r.gate.begin({ grant: 7, epoch: 1, w: 1280, h: 720, can: { ptr: true, key: true, txt: true } }, clock.steady);
  r.ctl.onmessage({ data: controlText({ on: true, g: 7, e: 1, r: 'granted', keep: true }) });
  r.g = 7;
  assert.equal(control(), 'asking', 'not on before inp is open');
  assert.equal(seen.vibrations, ticks);
  p.opens(inp);
  assert.equal(control(), 'on');
  assert.equal(note(), "You're in control.");
  assert.equal(seen.vibrations, ticks + 1, 'one tick when control comes on');
  has(model(), { grantNo: 7, epoch: 1, granted: true, inpOpen: true });
  // Turned round in full access, build step 1: one packet with no event goes on inp at once, the
  // answer to the new epoch, and nothing more on ctl.
  assert.deepEqual(inp.sent.map((bytes) => readInp(bytes, { epoch: 1, w: 1280, h: 720 }).reads), [EMPTY(1)]);
  assert.deepEqual(p.said(r), []);
  // The note goes after its 4 s, and control stays on with the picture.
  await p.pass(r, 4100);
  assert.equal(note(), '');
  assert.equal(control(), 'on');
});

function has(m, fields) {
  for (const [name, value] of Object.entries(fields)) assert.deepEqual(m[name], value, name);
}

test('input reaches the gate on inp, and its answers come back', async () => {
  const r = await controlOn();
  driver.onInput([LEFT_DOWN]);
  // After the page's answer to the new epoch.
  assert.equal(r.inp.sent.length, 2, 'a new event goes at once');
  assert.deepEqual(eventsOn(r.inp), [{ kind: 'btn', button: 0, action: 1, x: 100, y: 200 }]);
  assert.deepEqual(p.answerInp(r), ['answer']);
  assert.deepEqual(r.gate.calls.map((c) => c.call), ['move', 'button']);
  assert.deepEqual(r.gate.held(), { buttons: 1, keys: [] });
  // Held: the heartbeat keeps going, and the gate answers each.
  await p.pass(r, 300);
  assert.ok(r.inp.sent.length >= 3, 'a packet at least every 100 ms while something is held');
  driver.onInput([LEFT_UP]);
  await p.pass(r, 100);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  // Nothing held, nothing unconfirmed: nothing more goes.
  const sent = r.inp.sent.length;
  await p.pass(r, 1000);
  assert.equal(r.inp.sent.length, sent);
  // A move alone waits for a drawn frame.
  driver.onInput([{ type: 'place', x: 640, y: 360 }]);
  assert.equal(r.inp.sent.length, sent);
  await advance(16);
  assert.equal(r.inp.sent.length, sent + 1);
  p.answerInp(r);
  assert.deepEqual(r.gate.calls.at(-1), { call: 'move', nx: 32768, ny: 32768 });
  assert.equal(control(), 'on');
  assert.equal(model().unanswered, false);
});

test('the old helper, and Allow control unticked: a note, and no ask', async () => {
  await p.fresh();
  const old = await p.toLive();
  driver.onControl();
  assert.equal(note(), "The screen helper on the PC can't do control yet. Install the new one.");
  assert.equal(control(), 'off');
  assert.ok(old.ctl.sent.every((text) => !text.includes('ctl_')), 'no stage 2 message to a stage 1 helper');
  // An inp from nowhere is never taken.
  const stray = channel('inp');
  old.pc.ondatachannel({ channel: stray });
  assert.equal(stray.onmessage, undefined);

  await p.fresh();
  const r = await p.toControllable({ allow: false });
  driver.onControl();
  assert.equal(note(), "Control is switched off at the PC. Right-click the RigWake screen icon by the PC's clock and tick Allow control.");
  assert.deepEqual(p.said(r), []);
  // Ticked at the PC: the next tap asks.
  r.ctl.onmessage({ data: '{"y":"ctl_state","bonded":true,"allow":true}' });
  driver.onControl();
  assert.deepEqual(p.said(r), [ASK(1)]);
});

test('each refusal when asking shows its own words, and only busy says ctl_end', async () => {
  await p.fresh();
  const r = await p.toControllable();
  const notes = {
    elevated: 'The screen helper on the PC was started as administrator, so control is off. Quit it at the PC and start it normally.',
    not_bonded: 'Control was never set up for this pairing. Pair again: RigWake Setup → Screen → Pair screen…',
    off: "Control is switched off at the PC. Right-click the RigWake screen icon by the PC's clock and tick Allow control.",
    locked: '',
    state: "Control couldn't start. Try again.",
    busy: "Control couldn't start. Try again.",
    too_many: 'Too many tries. Wait a minute.',
    dpi: "Control can't start: the PC's screen size doesn't add up. The PC's log says more.",
    no_hotkey: "Control can't start: another program on the PC has taken Ctrl+Alt+Backspace, the stop key.",
    stop_first: "Control can't go on here yet: press Ctrl+Alt+Backspace once on this screen at the PC.",
    nostop: "Control can't go on here: the stop key can't be set on this screen.",
    error: "Control couldn't start. Try again.",
    later_v2: "Control couldn't start. Try again.",
  };
  // Every reason the helper can send (channel.rs, CtlNo's words) is in this table. Two of them are
  // written there as OffReason's own words.
  const offWords = Object.fromEntries([...CHANNEL_RS.matchAll(/OffReason::(\w+) => "([a-z_]+)"/g)].map((m) => [m[1], m[2]]));
  const helperWords = [...CHANNEL_RS.matchAll(/CtlNo::\w+ => (?:"([a-z_]+)"|OffReason::(\w+)\.word\(\))/g)].map((m) => m[1] ?? offWords[m[2]]);
  assert.equal(helperWords.length, 12);
  assert.equal(helperWords.length, Number(CHANNEL_RS.match(/pub const ALL: \[CtlNo; (\d+)\]/)[1]), 'as many as CtlNo has');
  assert.deepEqual(Object.keys(notes).filter((word) => word !== 'later_v2').sort(), [...helperWords].sort());
  let a = 0;
  for (const [word, words] of Object.entries(notes)) {
    a += 1;
    driver.onControl();
    assert.deepEqual(p.said(r), [ASK(a)], word);
    // A refusal of another ask is not this one's.
    r.ctl.onmessage({ data: ctlNoText(a + 1, word) });
    assert.equal(control(), 'asking', word);
    r.ctl.onmessage({ data: ctlNoText(a, word) });
    assert.equal(control(), 'off', word);
    assert.equal(note(), words, word);
    assert.deepEqual(p.said(r), word === 'busy' ? [END] : [], word);
    await p.pass(r, 100);
  }
  // The tool still asks after all of them.
  driver.onControl();
  assert.deepEqual(p.said(r), [ASK(a + 1)]);
  p.grant(r, a + 1);
  assert.equal(control(), 'on');
});

test('an ask refused state on a Live picture says so on the note line, and the tool still asks', async () => {
  // The first live run: the page was told live, the helper refused with state, and the tap
  // looked dead (no note, the tool not greyed, control off).
  await p.fresh();
  const r = await p.toControllable();
  els.control.fire('click');
  assert.deepEqual(p.said(r), [ASK(1)]);
  r.ctl.onmessage({ data: ctlNoText(1, 'state') });
  assert.equal(control(), 'off');
  assert.equal(els.ctlNote.textContent, "Control couldn't start. Try again.");
  assert.equal(els.control.ariaDisabled, 'false', 'not greyed: the next tap asks');
  assert.deepEqual(p.said(r), [], 'no ctl_end: the helper holds nothing for a refused ask');
  // The note goes after its 4 s; the next tap asks, and this time it is granted.
  await p.pass(r, 4100);
  assert.equal(els.ctlNote.textContent, '');
  els.control.fire('click');
  assert.deepEqual(p.said(r), [ASK(2)]);
  p.grant(r, 2);
  assert.equal(control(), 'on');
});

test('an ask refused for a lock: the Locked view says it, and the unlock brings the note, in either order', async () => {
  await p.fresh();
  const r = await p.toControllable();
  // The helper abandons an ask that is setting up when the PC locks: ctl_no, then the state. An
  // ask that crosses the lock on its way finds the state first.
  const orders = [[ctlNoText(1, 'locked'), stateText('locked')], [stateText('locked'), ctlNoText(2, 'locked')]];
  for (const [i, order] of orders.entries()) {
    els.control.fire('click');
    assert.deepEqual(p.said(r), [ASK(i + 1)]);
    for (const data of order) r.ctl.onmessage({ data });
    assert.equal(control(), 'off', `order ${i}`);
    assert.equal(els.stageWords.textContent, 'The PC is locked', `order ${i}`);
    assert.equal(els.ctlNote.textContent, '', `order ${i}: no note while it is locked`);
    assert.deepEqual(p.said(r), [], `order ${i}: no ctl_end`);
    r.ctl.onmessage({ data: stateText('live') });
    assert.equal(els.ctlNote.textContent, 'Control ended when the PC was locked.', `order ${i}`);
    await p.pass(r, 4100);
  }
  // The tool asks again.
  els.control.fire('click');
  assert.deepEqual(p.said(r), [ASK(3)]);
  p.grant(r, 3);
  assert.equal(control(), 'on');
});

test('a grant or a control for an ask the page gave up changes nothing and says nothing', async () => {
  await p.fresh();
  const r = await p.toControllable();
  driver.onControl();
  driver.onControl(); // given up
  assert.deepEqual(p.said(r), [ASK(1), END]);
  assert.equal(control(), 'off');
  assert.equal(note(), 'Control is off.');
  // The grant that comes late, its inp and its control on: all dropped, with no second ctl_end.
  const late = channel('inp');
  r.pc.ondatachannel({ channel: late });
  assert.equal(late.onmessage, undefined, 'no inp is taken with control off');
  r.ctl.onmessage({ data: grantText(1, 7, 500) });
  r.ctl.onmessage({ data: controlText({ on: true, g: 7, e: 1, r: 'granted', keep: true }) });
  assert.equal(control(), 'off');
  assert.deepEqual(p.said(r), []);
  // And a control for a grant the page never took, while it holds one: dropped too.
  driver.onControl();
  p.grant(r, 2, { g: 8 });
  assert.equal(control(), 'on');
  r.ctl.onmessage({ data: controlText({ on: false, g: 7, r: 'tray', keep: false }) });
  r.ctl.onmessage({ data: controlText({ on: false, g: 9, r: 'nosignal', keep: true }) });
  assert.equal(control(), 'on');
  assert.deepEqual(p.said(r), [ASK(2)]);
});

test('an ask given up and made again at once ends in control when the helper had granted the first', async () => {
  await p.fresh();
  const r = await p.toControllable();
  driver.onControl();
  driver.onControl();
  driver.onControl();
  assert.deepEqual(p.said(r), [ASK(1), END, ASK(2)]);
  assert.equal(control(), 'asking');
  // The helper had granted ask 1 before it read the ctl_end: its inp, grant and control on.
  p.grant(r, 1, { g: 7 });
  const first = r.inp;
  assert.equal(control(), 'asking', 'the first grant is not taken');
  // It reads ctl_end: that grant ends and its inp closes.
  p.endGrant(r, 'ended');
  assert.equal(control(), 'asking');
  // Then ask 2: a new inp, a grant and control on.
  p.grant(r, 2, { g: 8 });
  assert.equal(control(), 'on');
  has(model(), { grantNo: 8, epoch: 1 });
  assert.notEqual(r.inp, first);
  driver.onInput([LEFT_DOWN, LEFT_UP]);
  assert.equal(first.sent.length, 0, 'nothing goes on the first grant\'s inp');
  // The page's answer to the new epoch (one packet with no event), then the click.
  assert.deepEqual(p.answerInp(r), ['answer', 'answer']);
  assert.deepEqual(r.gate.calls.map((c) => c.call), ['move', 'button', 'button']);
  assert.deepEqual(p.said(r), [], 'no ctl_end for the dropped grant');
  // A later tap isn't refused: off, and on again.
  driver.onControl();
  assert.deepEqual(p.said(r), [END]);
  driver.onControl();
  assert.deepEqual(p.said(r), [ASK(3)]);
  p.grant(r, 3, { g: 9 });
  assert.equal(control(), 'on');
});

test('an ask given up and made again at once, answered busy: the words once, and the next tap works', async () => {
  await p.fresh();
  const r = await p.toControllable();
  driver.onControl();
  driver.onControl();
  driver.onControl();
  assert.deepEqual(p.said(r), [ASK(1), END, ASK(2)]);
  // The helper was still setting the first up: ctl_end abandoned it, and the second is busy.
  r.ctl.onmessage({ data: ctlNoText(2, 'busy') });
  assert.equal(control(), 'off');
  assert.equal(note(), "Control couldn't start. Try again.");
  assert.deepEqual(p.said(r), [END]);
  await p.pass(r, 200);
  driver.onControl();
  assert.deepEqual(p.said(r), [ASK(3)]);
  p.grant(r, 3);
  assert.equal(control(), 'on');
});

test('a session with no grant has no inp', async () => {
  await p.fresh();
  const r = await p.toControllable();
  for (const readyState of ['open', 'connecting']) {
    const stray = channel('inp', readyState);
    r.pc.ondatachannel({ channel: stray });
    assert.equal(stray.binaryType, 'blob', 'not taken');
    assert.equal(stray.onmessage, undefined);
    assert.equal(stray.onopen, undefined);
    assert.equal(stray.onclose, undefined);
  }
  // Input with control off goes nowhere.
  driver.onInput([LEFT_DOWN]);
  assert.equal(model().inpOpen, false);
  assert.equal(control(), 'off');
  // And after control ends, the next inp the helper opens isn't taken either.
  driver.onControl();
  p.grant(r, 1);
  driver.onControl();
  const after = channel('inp');
  r.pc.ondatachannel({ channel: after });
  assert.equal(after.onmessage, undefined);
});

test('the three channels are pinned: a second ctl or fast is never wired, and an older inp is forgotten', async () => {
  await p.fresh();
  const r = await p.toControllable();
  const ctl2 = channel('ctl');
  const fast2 = channel('fast');
  r.pc.ondatachannel({ channel: ctl2 });
  r.pc.ondatachannel({ channel: fast2 });
  for (const other of [ctl2, fast2]) {
    assert.equal(other.onmessage, undefined);
    assert.equal(other.onopen, undefined);
  }
  driver.onControl();
  assert.deepEqual(p.said(r), [ASK(1)], 'the page speaks on its first ctl');
  assert.equal(ctl2.sent.length, 0);
  // Two inps, one after the other: the newest is the session's.
  const older = p.openInp(r);
  const newer = p.openInp(r);
  p.grant(r, 1, { inp: false });
  assert.equal(control(), 'on');
  driver.onInput([LEFT_DOWN, LEFT_UP]);
  assert.equal(older.sent.length, 0);
  // The page's answer to the new epoch, then the click.
  assert.equal(newer.sent.length, 2);
  // The older one's answer and its close are ignored.
  older.onmessage({ data: new Uint8Array(28).buffer });
  p.closeInp(older);
  assert.equal(control(), 'on');
  assert.deepEqual(p.said(r), []);
  // The session's own inp closing under it: off, the note, and ctl_end.
  const ticks = seen.vibrations;
  p.closeInp(newer);
  assert.equal(control(), 'off');
  assert.equal(note(), 'Control stopped. Tap Control to carry on.');
  assert.deepEqual(p.said(r), [END]);
  assert.equal(seen.vibrations, ticks + 1);
  assert.equal(newer.sent.length, 2, 'nothing more on a closed inp');
});

test('the ask has 5 s for its grant and 5 s for its channel, and each wait gives the ask up', async () => {
  await p.fresh();
  const r = await p.toControllable();
  driver.onControl();
  p.said(r);
  // The tick runs every 100 ms: the wait is over at the first tick from 5 s on.
  await p.pass(r, 4850);
  assert.equal(control(), 'asking');
  await p.pass(r, 300);
  assert.equal(control(), 'off');
  assert.equal(note(), 'No answer from the PC about control.');
  assert.deepEqual(p.said(r), [END], 'a grant that comes late is ended at once');
  // It comes late: dropped.
  r.ctl.onmessage({ data: grantText(1, 7, 500) });
  assert.equal(control(), 'off');
  // The grant, but neither inp nor control on.
  driver.onControl();
  assert.deepEqual(p.said(r), [ASK(2)]);
  await p.pass(r, 1000);
  r.ctl.onmessage({ data: grantText(2, 8) });
  assert.equal(model().ctlStep, 'channel');
  await p.pass(r, 4850);
  assert.equal(control(), 'asking');
  await p.pass(r, 300);
  assert.equal(control(), 'off');
  assert.equal(note(), "Control couldn't start. Try again.");
  assert.deepEqual(p.said(r), [END]);
  // The session goes on.
  assert.equal(model().phase, 'up');
});

test('an ask waits while ctl is quiet, and the first message after the gap starts its wait again', async () => {
  await p.fresh();
  const r = await p.toControllable();
  driver.onControl();
  // Frames keep coming, but nothing on ctl: the wait stands still after 2 s.
  await p.pass(r, 9000, { heartbeat: false, pongs: false });
  assert.equal(control(), 'asking');
  assert.equal(note(), 'Asking the PC…');
  // ctl is back: 5 s from here.
  r.ctl.onmessage({ data: STATS });
  await p.pass(r, 4850);
  assert.equal(control(), 'asking');
  p.grant(r, 1);
  assert.equal(control(), 'on');
});

test('held: no answers for a second greys it until the first answer', async () => {
  const r = await controlOn();
  driver.onInput([LEFT_DOWN]);
  await p.pass(r, 1100, { answers: false });
  assert.equal(model().unanswered, true);
  assert.equal(control(), 'held');
  assert.equal(note(), 'Waiting for the PC…');
  // New input is refused on the phone, with the tick; an up still goes.
  const ticks = seen.vibrations;
  const sent = r.inp.sent.length;
  driver.onInput([{ ...LEFT_DOWN, button: 'right' }]);
  assert.equal(seen.vibrations, ticks + 1);
  driver.onInput([CTRL_DOWN]);
  assert.equal(seen.vibrations, ticks + 1, 'at most one refused tick a second');
  driver.onInput([LEFT_UP]);
  await p.pass(r, 150, { answers: false });
  assert.ok(r.inp.sent.length > sent);
  assert.ok(eventsOn(r.inp).every((e) => !(e.kind === 'btn' && e.button === 1)), 'the right click never went');
  // The first answer ends it.
  p.answerInp(r);
  assert.equal(model().unanswered, false);
  assert.equal(note(), '');
  assert.equal(control(), 'on');
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
});

test('held: a stalled picture lets ups go and refuses the rest, until the next frame', async () => {
  const r = await controlOn();
  driver.onInput([LEFT_DOWN, CTRL_DOWN]);
  p.answerInp(r);
  await p.pass(r, 800, { frames: false });
  assert.equal(control(), 'held');
  const ticks = seen.vibrations;
  driver.onInput([{ type: 'place', x: 5, y: 5 }, LEFT_UP]);
  assert.equal(seen.vibrations, ticks + 1, 'the move is refused');
  await p.pass(r, 100, { frames: false });
  assert.deepEqual(r.gate.held(), { buttons: 0, keys: [0x1d] }, 'the up went; the held key stays');
  const last = readInp(r.inp.sent.at(-1), { epoch: 1, w: 1280, h: 720 }).reads;
  assert.deepEqual([last.x, last.y], [100, 200], 'the refused move never went');
  p.showFrame(r);
  assert.equal(control(), 'on');
});

test('the helper suspends: nothing is sent, the held set is forgotten, and control on brings it back', async () => {
  const r = await controlOn();
  driver.onInput([LEFT_DOWN]);
  p.answerInp(r);
  r.gate.suspend(clock.steady);
  r.ctl.onmessage({ data: controlText({ on: false, g: 7, r: 'nosignal', keep: true }) });
  assert.equal(control(), 'held');
  has(model(), { epoch: 0, control: 'on' });
  const sent = r.inp.sent.length;
  await p.pass(r, 1000);
  assert.equal(r.inp.sent.length, sent, 'no heartbeat and no rel at epoch 0');
  driver.onInput([LEFT_UP]);
  assert.equal(r.inp.sent.length, sent);
  // Back, at a new epoch: the sender starts clean.
  r.gate.begin({ grant: 7, epoch: 2, w: 1280, h: 720, can: { ptr: true, key: true, txt: true } }, clock.steady);
  r.ctl.onmessage({ data: controlText({ on: true, g: 7, e: 2, r: 'back', keep: true }) });
  assert.equal(control(), 'on');
  driver.onInput([LEFT_DOWN, LEFT_UP]);
  // The page's answer to the new epoch, then the click.
  const fresh = r.inp.sent.slice(sent);
  assert.equal(fresh.length, 2);
  assert.deepEqual(readInp(fresh[0], { epoch: 2, w: 1280, h: 720 }).reads, EMPTY(2));
  assert.deepEqual(readInp(fresh[1], { epoch: 2, w: 1280, h: 720 }).reads.next, 3, 'numbered from 1 again');
  p.answerInp(r);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
});

test('the helper\'s refusals and flags read back as notes and the refused tick', async () => {
  const r = await controlOn();
  r.gate.checks({ at: 'admin', keyboard: 'normal' });
  const ticks = seen.vibrations;
  driver.onInput([LEFT_DOWN]);
  p.answerInp(r);
  assert.equal(note(), 'This window runs as admin. Use it at the PC.');
  assert.ok(model().blockedUntil > clock.steady);
  assert.equal(seen.vibrations, ticks + 1);
  assert.equal(control(), 'on', 'an admin window is not held');
  r.gate.checks({ at: 'own', keyboard: 'normal' });
  await p.pass(r, 1100);
  driver.onInput([LEFT_DOWN]);
  p.answerInp(r);
  assert.equal(note(), "RigWake's own windows can't be used from the phone.");
  assert.equal(seen.vibrations, ticks + 2);
  // The helper lets go by itself (500 ms with nothing heard): the phone lets go too, and says so.
  r.gate.checks({ at: 'normal', keyboard: 'normal' });
  await p.pass(r, 1100);
  driver.onInput([CTRL_DOWN]);
  p.answerInp(r);
  assert.deepEqual(r.gate.held(), { buttons: 0, keys: [0x1d] });
  await advance(600);
  const tick = r.gate.tick(clock.steady);
  assert.equal(tick.gives, 'ticked');
  r.inp.onmessage({ data: tick.answer.buffer });
  // The answer to the next heartbeat holds nothing either: the phone forgets the key.
  await p.pass(r, 200);
  assert.equal(note(), 'The PC let go of what was held.');
  assert.equal(r.gate.held().keys.length, 0);
});

test('ending control by each of its ways leaves nothing held', async () => {
  const ways = {
    'the tool': { act: () => driver.onControl(), words: 'Control is off.', end: true },
    Back: { act: () => driver.onBack(), words: 'Control is off.', end: true },
    'the tray at the PC': { act: (r) => p.endGrant(r, 'tray'), words: 'Control was stopped at the PC.', end: false, helper: true },
    'Allow control unticked': { act: (r) => p.endGrant(r, 'allow_off'), words: 'Allow control was unticked at the PC.', end: false, helper: true },
    'an error at the PC': { act: (r) => p.endGrant(r, 'error'), words: 'Control stopped. Tap Control to carry on.', end: false, helper: true },
    'the PC locked': {
      act: (r) => r.ctl.onmessage({ data: stateText('locked') }), words: '', end: false,
    },
  };
  for (const [way, { act, words, end, helper }] of Object.entries(ways)) {
    const r = await controlOn();
    driver.onInput([LEFT_DOWN, CTRL_DOWN]);
    p.answerInp(r);
    assert.deepEqual(r.gate.held(), { buttons: 1, keys: [0x1d] }, way);
    p.said(r);
    const ticks = seen.vibrations;
    const sent = r.inp.sent.length;
    act(r);
    assert.equal(control(), 'off', way);
    assert.equal(note(), words, way);
    assert.equal(seen.vibrations, ticks + 1, `${way}: one tick`);
    assert.deepEqual(p.said(r), end ? [END] : [], way);
    // rel went before control was off, on the inp that was still open.
    if (!helper) {
      assert.ok(r.inp.sent.length > sent, `${way}: a packet`);
      assert.deepEqual(eventsOn({ sent: r.inp.sent.slice(sent) }).at(-1), { kind: 'rel' }, way);
      p.answerInp(r);
    }
    assert.deepEqual(r.gate.held(), NOTHING_HELD, way);
    // Nothing more goes, whatever comes.
    const after = r.inp.sent.length;
    driver.onInput([LEFT_DOWN]);
    await p.pass(r, 500);
    assert.equal(r.inp.sent.length, after, way);
  }
  // After the lock, the note comes with the unlock.
  const r = await controlOn();
  r.ctl.onmessage({ data: stateText('locked') });
  r.ctl.onmessage({ data: controlText({ on: false, g: 7, r: 'locked', keep: false }) });
  assert.equal(note(), '');
  r.ctl.onmessage({ data: stateText('live') });
  assert.equal(note(), 'Control ended when the PC was locked.');
});

// ---- Full access, build step 1: control held while the app is away ----
// "Control comes back after the app was away" in the full access design, "The rules for H": the
// page lets go and says pause, the helper suspends the grant (control off / paused, keep true),
// and at resume turns it on in a new epoch. Helper 0.2.0 ends the grant at pause (keep false).

const PAUSE = '{"y":"pause"}';
const RESUME = '{"y":"resume"}';
const BACKGROUND = 'Control turned off while the app was in the background.';

/** The new helper at pause: release all, the gate shut, control off / paused with keep true. */
function heldAtPause(r) {
  r.gate.suspend(clock.steady);
  r.ctl.onmessage({ data: controlText({ on: false, g: 7, r: 'paused', keep: true }) });
}

/** The new helper at resume: control on again, in epoch `e`. */
function onAtResume(r, e = 2) {
  r.gate.begin({ grant: 7, epoch: e, w: 1280, h: 720, can: { ptr: true, key: true, txt: true } }, clock.steady);
  r.ctl.onmessage({ data: controlText({ on: true, g: 7, e, r: 'resumed', keep: true }) });
}

test('hidden with control on: everything is let go, pause is said, and no ctl_off goes', async () => {
  const r = await controlOn();
  driver.onInput([LEFT_DOWN, CTRL_DOWN]);
  p.answerInp(r);
  p.said(r);
  const sent = r.inp.sent.length;
  const pauses = r.ctl.sent.length;
  const ticks = seen.vibrations;
  hide();
  // Let go first, then pause, and nothing else on ctl: no ctl_end.
  assert.deepEqual(eventsOn({ sent: r.inp.sent.slice(sent) }).at(-1), { kind: 'rel' });
  assert.equal(r.ctl.sent.at(-1), PAUSE);
  assert.equal(r.ctl.sent.length, pauses + 1, 'only the pause on ctl');
  assert.deepEqual(p.said(r), []);
  // Held, not off: no note of the background, and no tick.
  has(model(), { control: 'on', epoch: 0, grantNo: 7, hidden: true });
  assert.equal(control(), 'held');
  assert.notEqual(note(), BACKGROUND);
  assert.equal(seen.vibrations, ticks);
  p.answerInp(r);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  // Nothing more goes while the app is away, whatever comes.
  heldAtPause(r);
  const after = r.inp.sent.length;
  driver.onInput([LEFT_DOWN]);
  await p.pass(r, 1000, { frames: false });
  assert.equal(r.inp.sent.length, after);
  assert.equal(control(), 'held');
  unhide();
});

test('back inside a minute: resume, then control on at the helper\'s word, with no ask and no tap', async () => {
  const r = await controlOn();
  hide();
  heldAtPause(r);
  await p.pass(r, 20_000, { frames: false });
  p.said(r);
  unhide();
  assert.equal(r.ctl.sent.at(-1), RESUME);
  assert.deepEqual(p.said(r), [], 'no ask, and no ctl_end');
  assert.equal(control(), 'held');
  assert.notEqual(note(), BACKGROUND);
  onAtResume(r);
  p.showFrame(r);
  await settle();
  assert.equal(control(), 'on');
  has(model(), { epoch: 2, grantNo: 7 });
  // Input goes again, in the new epoch.
  const sent = r.inp.sent.length;
  driver.onInput([LEFT_DOWN, LEFT_UP]);
  const clicks = eventsOn({ sent: r.inp.sent.slice(sent) }, 2).filter((ev) => ev.kind === 'btn');
  assert.deepEqual(clicks.map((ev) => ev.action), [1, 0]);
  p.answerInp(r);
  // No wait runs out later, and nothing is asked.
  await p.pass(r, 4000);
  assert.equal(control(), 'on');
  assert.deepEqual(p.said(r), []);
});

test('nothing is sent again on the return', async () => {
  const r = await controlOn();
  // A key and a button held, and text typed, none of it answered yet.
  driver.onInput([CTRL_DOWN, LEFT_DOWN, { type: 'place', x: 300, y: 300 }, { type: 'text', back: 0, text: 'ab' }]);
  hide();
  heldAtPause(r);
  p.answerInp(r);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  await p.pass(r, 5000, { frames: false });
  unhide();
  const atReturn = r.inp.sent.length;
  onAtResume(r);
  p.showFrame(r);
  await p.pass(r, 2000);
  assert.equal(control(), 'on');
  // Turned round in full access, build step 1: one packet, the answer to the new epoch, with no
  // event and nothing held: nothing of before goes.
  assert.deepEqual(r.inp.sent.slice(atReturn).map((bytes) => readInp(bytes, { epoch: 2, w: 1280, h: 720 }).reads), [EMPTY(2)]);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  // The first new input goes alone, with nothing of before it.
  driver.onInput([LEFT_DOWN, LEFT_UP]);
  const events = eventsOn({ sent: r.inp.sent.slice(atReturn) }, 2);
  assert.deepEqual(events.map((ev) => ev.kind), ['btn', 'btn']);
  p.answerInp(r);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
});

test('an old helper\'s keep false: today\'s note, and view only', async () => {
  const r = await controlOn();
  p.said(r);
  hide();
  // Helper 0.2.0 ends the grant at pause.
  p.endGrant(r, 'paused');
  await settle();
  assert.equal(control(), 'off');
  assert.equal(note(), BACKGROUND);
  await advance(30_000);
  assert.equal(model().ctlNote.until, null, 'no end while hidden');
  unhide();
  assert.equal(model().ctlNote.until, clock.steady + 4000);
  // View only: nothing is asked by itself, and nothing ends.
  await p.pass(r, 5000);
  assert.equal(control(), 'off');
  assert.deepEqual(p.said(r), []);
  // A frozen page reads the old helper's answer only after the return: the note still gets its 4 s.
  const q = await controlOn();
  hide();
  unhide();
  p.endGrant(q, 'paused');
  await settle();
  assert.equal(control(), 'off');
  assert.equal(note(), BACKGROUND);
  assert.equal(model().ctlNote.until, clock.steady + 4000);
  await p.pass(q, 4100);
  assert.equal(note(), '');
});

test('held, and control does not come back in 3 s: the note', async () => {
  const r = await controlOn();
  hide();
  heldAtPause(r);
  await p.pass(r, 5000, { frames: false });
  p.said(r);
  unhide();
  p.showFrame(r);
  await p.pass(r, 2900);
  assert.equal(control(), 'held');
  assert.notEqual(note(), BACKGROUND);
  assert.deepEqual(p.said(r), []);
  await p.pass(r, 200);
  assert.equal(control(), 'off', 'view only');
  assert.equal(note(), BACKGROUND);
  assert.deepEqual(p.said(r), [END], 'the helper hears that the page gave the grant up');
  // A control on that comes after that changes nothing.
  onAtResume(r);
  await settle();
  assert.equal(control(), 'off');
  await p.pass(r, 4100);
  assert.equal(note(), '');
});

test('hidden while asking: the ask is given up, as today', async () => {
  await p.fresh();
  const r = await p.toControllable();
  driver.onControl();
  assert.deepEqual(p.said(r), [ASK(1)]);
  hide();
  assert.equal(control(), 'off');
  assert.equal(r.ctl.sent.at(-1), PAUSE);
  assert.deepEqual(p.said(r), [], 'no ctl_end: the helper refuses an ask from a paused page');
  assert.equal(note(), BACKGROUND);
  await advance(10_000);
  unhide();
  assert.equal(model().ctlNote.until, clock.steady + 4000);
  // A grant for the ask given up changes nothing.
  r.ctl.onmessage({ data: grantText(1, 7, 500) });
  await settle();
  assert.equal(control(), 'off');
});

test('the end of the session lets go first, and the bye goes after it', async () => {
  const r = await controlOn();
  driver.onInput([LEFT_DOWN]);
  p.answerInp(r);
  let relBeforeBye = null;
  const say = r.ctl.send;
  r.ctl.send = function send(text) {
    if (text.includes('"bye"')) relBeforeBye = eventsOn(r.inp).at(-1)?.kind === 'rel';
    return say.call(this, text);
  };
  const ticks = seen.vibrations;
  els.close.fire('click');
  assert.equal(relBeforeBye, true);
  assert.equal(seen.vibrations, ticks + 1);
  p.answerInp(r);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
  has(model(), { control: 'off', grantNo: 0, epoch: 0, can: 'unknown' });
  // Nothing of the sender is left running.
  await p.fresh();
});

test('a later hello\'s size keeps the sender on the picture', async () => {
  const r = await controlOn();
  // A new size: hello, then control on at a new epoch, as the helper sends them.
  r.ctl.onmessage({ data: HELLO.replace('"w":1280,"h":720', '"w":1000,"h":500').replace('}', ',"ctl":1}') });
  r.gate.begin({ grant: 7, epoch: 2, w: 1000, h: 500, can: { ptr: true, key: true, txt: true } }, clock.steady);
  r.ctl.onmessage({ data: controlText({ on: true, g: 7, e: 2, r: 'back', keep: true }) });
  const sent = r.inp.sent.length;
  driver.onInput([{ ...LEFT_DOWN, x: 1200, y: 700 }, { ...LEFT_UP, x: 1200, y: 700 }]);
  const reads = readInp(r.inp.sent[sent], { epoch: 2, w: 1000, h: 500 }).reads;
  assert.deepEqual(reads.events[0], { kind: 'btn', button: 0, action: 1, x: 999, y: 499 }, 'kept on the new picture');
  p.answerInp(r);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
});

// ---- Full access, build step 1: the page answers a new epoch at once ----
// The pane check: the helper's quiet time (500 ms after a return, 1 s on the secure desktop) runs
// from the epoch's first good packet, so a first tap however late was refused. The page now sends
// one packet with no event when control goes on in a new epoch.

test('control on in a new epoch: one packet with no event goes at once', async () => {
  // controlOn checks the one packet, and the gate has answered it.
  const r = await controlOn();
  assert.equal(r.inp.sent.length, 1);
  assert.equal(r.inp.answered, 1);
  assert.deepEqual(r.gate.calls, [], 'nothing is pressed or moved for it');
  // Nothing goes again for it.
  await p.pass(r, 1000);
  assert.equal(r.inp.sent.length, 1);
  // Back from the app's background, in epoch 2: one more, in that epoch.
  hide();
  heldAtPause(r);
  unhide();
  let before = r.inp.sent.length;
  onAtResume(r);
  has(model(), { control: 'on', epoch: 2 });
  assert.equal(r.inp.sent.length, before + 1);
  assert.deepEqual(readInp(r.inp.sent.at(-1), { epoch: 2, w: 1280, h: 720 }).reads, EMPTY(2));
  // At the helper's own suspension and its return (a prompt, no signal): the same.
  r.gate.suspend(clock.steady);
  r.ctl.onmessage({ data: controlText({ on: false, g: 7, r: 'secure', keep: true }) });
  before = r.inp.sent.length;
  r.gate.begin({ grant: 7, epoch: 3, w: 1280, h: 720, can: { ptr: true, key: true, txt: true } }, clock.steady);
  r.ctl.onmessage({ data: controlText({ on: true, g: 7, e: 3, r: 'back', keep: true }) });
  assert.equal(r.inp.sent.length, before + 1);
  assert.deepEqual(readInp(r.inp.sent.at(-1), { epoch: 3, w: 1280, h: 720 }).reads, EMPTY(3));
  p.answerInp(r);
  assert.deepEqual(r.gate.held(), NOTHING_HELD);
});

test('the same epoch again: nothing more goes', async () => {
  const r = await controlOn();
  assert.equal(r.inp.sent.length, 1);
  // The helper's control on said again, and a hello of the same size: the same epoch.
  r.ctl.onmessage({ data: controlText({ on: true, g: 7, e: 1, r: 'back', keep: true }) });
  r.ctl.onmessage({ data: HELLO.replace('}', ',"ctl":1}') });
  await settle();
  assert.equal(control(), 'on');
  assert.equal(r.inp.sent.length, 1);
  // Input in the epoch goes on from packet 2.
  driver.onInput([LEFT_DOWN, LEFT_UP]);
  assert.equal(r.inp.sent.length, 2);
  assert.equal(readInp(r.inp.sent[1], { epoch: 1, w: 1280, h: 720 }).reads.pkt, 2);
  p.answerInp(r);
});

test('hidden, or inp closed: nothing goes', async () => {
  // inp not open yet when the helper says control on: nothing, until it opens.
  await p.fresh();
  const r = await p.toControllable();
  driver.onControl();
  const inp = p.openInp(r, 'connecting');
  r.ctl.onmessage({ data: grantText(1, 7, 500) });
  r.gate.begin({ grant: 7, epoch: 1, w: 1280, h: 720, can: { ptr: true, key: true, txt: true } }, clock.steady);
  r.ctl.onmessage({ data: controlText({ on: true, g: 7, e: 1, r: 'granted', keep: true }) });
  r.g = 7;
  assert.equal(inp.sent.length, 0);
  p.opens(inp);
  assert.equal(control(), 'on');
  assert.equal(inp.sent.length, 1);
  // Hidden: the helper's control on in a new epoch is not taken, and nothing goes.
  hide();
  heldAtPause(r);
  const sent = inp.sent.length;
  onAtResume(r, 2);
  await settle();
  assert.equal(inp.sent.length, sent);
  // Back: only the answer to the return's resume brings control, and its packet.
  unhide();
  assert.equal(inp.sent.length, sent);
  onAtResume(r, 3);
  has(model(), { control: 'on', epoch: 3 });
  assert.equal(inp.sent.length, sent + 1);
  assert.deepEqual(readInp(inp.sent.at(-1), { epoch: 3, w: 1280, h: 720 }).reads, EMPTY(3));
  // inp closed under control: control is off, and nothing more goes.
  p.closeInp(inp);
  await settle();
  assert.equal(control(), 'off');
  assert.equal(inp.sent.length, sent + 1);
});
