// The screen page, wake/app/screen.js with its UI, with control (stage 2, build step 2), pressed
// as the owner presses it: the Control tool, the dock's chip, its switch and its close, and
// Android Back through a close watcher. What shows is read from the page's own elements: the note
// line, the frame, the dock. The driver runs in Node on the stand-in browser of harness.mjs, and
// the test plays the helper (play.mjs), with the gate of tests/wake/screen-input/helper.mjs behind
// inp. A stand-in CloseWatcher is put in place here: the test calls its back(). Nothing listens on
// a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/control-page.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { advance, browser, clock, hide, load, seen, settle, state, unhide } from './harness.mjs';
import { controlText, ctlNoText, player, stateText } from './play.mjs';
import { readInp } from '../../../wake/app/screen-input.js';

/** Chrome's CloseWatcher, as far as the page uses it: Android Back calls back() on the newest. */
const watchers = [];
class StandInWatcher {
  constructor() {
    this.destroyed = false;
    // How many full screen requests had been made when it was made: Chrome's full screen request
    // uses up the tap's activation, which the watcher needs to take Back.
    this.fullScreensBefore = seen.fullScreen.asked;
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

browser({ hostname: '127.0.0.1', search: '?dev' });
globalThis.CloseWatcher = StandInWatcher;
const page = await load();
const { els, logic, driver } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);

const ASK = (a) => ({ y: 'ctl_ask', a, want: ['ptr', 'key', 'txt'] });
const END = { y: 'ctl_end' };
const LEFT_DOWN = { type: 'button', button: 'left', down: true, x: 100, y: 200 };
/** The note line as the owner sees it. */
const noteLine = () => els.ctlNote.textContent;
const shown = () => ({ frame: !els.ctlFrame.hidden, dock: !els.dock.hidden, tool: !els.control.hidden, close: !els.close.hidden });
const eventsOn = (sent) => sent.flatMap((bytes) => readInp(bytes, { epoch: 1, w: 1280, h: 720 }).reads?.events ?? []);

/** A live picture from a helper that can, the Control tool tapped and granted. */
async function controlOn() {
  await p.fresh();
  const r = await p.toControllable();
  els.control.fire('click');
  assert.deepEqual(p.said(r), [ASK(1)]);
  p.grant(r, 1);
  await settle();
  assert.equal(noteLine(), "You're in control.");
  return r;
}

test('a tap on Control asks, with full screen and the orientation any asked again, and makes the Back watcher', async () => {
  await p.fresh();
  const r = await p.toControllable();
  assert.deepEqual(shown(), { frame: false, dock: false, tool: true, close: true });
  assert.equal(els.control.ariaDisabled, 'false');
  // Back has left full screen meanwhile, and Chrome let the orientation go with it.
  globalThis.document.fullscreenElement = null;
  const asked = { ...seen.fullScreen };
  const kinds = seen.orientations.length;
  const made = watchers.length;
  els.control.fire('click');
  await settle();
  assert.deepEqual(p.said(r), [ASK(1)]);
  assert.equal(seen.fullScreen.asked, asked.asked + 1, 'full screen again, inside the tap');
  assert.deepEqual(seen.orientations.slice(kinds), ['any'], 'and any again, so the view still follows the phone');
  assert.equal(watchers.length, made + 1, 'one Back watcher');
  assert.equal(watchers.at(-1).fullScreensBefore, asked.asked, 'made before full screen is asked');
  assert.equal(noteLine(), 'Asking the PC…');
  assert.equal(els.control.classList.contains('asking'), true);
  p.grant(r, 1);
  await settle();
  assert.deepEqual(shown(), { frame: true, dock: true, tool: false, close: false });
  assert.equal(els.ctlFrame.classList.contains('held'), false);
  assert.equal(noteLine(), "You're in control.");
  assert.equal(live().length, 1, 'the watcher stays while control is on');
  // Its note goes after 4 s; the frame and the dock stay.
  await p.pass(r, 4100);
  assert.equal(noteLine(), '');
  assert.deepEqual(shown(), { frame: true, dock: true, tool: false, close: false });
});

test('no step of a session asks for landscape: View screen and each Control tap ask for any', async () => {
  const from = seen.orientations.length;
  const kinds = () => seen.orientations.slice(from);
  const r = await controlOn();
  assert.deepEqual(kinds(), ['any', 'any'], 'View screen, then the Control tap');
  // Off and on again in the same session: the phone still turns, and only any is asked.
  els.dockControl.fire('click');
  await p.pass(r, 300);
  els.control.fire('click');
  p.grant(r, 2, { g: 8 });
  await settle();
  assert.equal(driver.modelNow().control, 'on');
  assert.deepEqual(kinds(), ['any', 'any', 'any']);
  // Control off, view only, for a while: nothing more is asked.
  els.dockControl.fire('click');
  await p.pass(r, 5000);
  assert.equal(driver.modelNow().control, 'off');
  assert.deepEqual(kinds(), ['any', 'any', 'any']);
  // The next session asks for any at its View screen and its Control tap, as this one did.
  await controlOn();
  assert.deepEqual(kinds(), ['any', 'any', 'any', 'any', 'any']);
  assert.equal(kinds().includes('landscape'), false);
});

test('each refusal shows its own words on the note line, and makes no Back watcher stay', async () => {
  await p.fresh();
  const r = await p.toControllable();
  const notes = {
    elevated: 'The screen helper on the PC was started as administrator, so control is off. Quit it at the PC and start it normally.',
    not_bonded: 'Control was never set up for this pairing. Pair again: RigWake Setup → Screen → Pair screen…',
    off: "Control is switched off at the PC. Right-click the RigWake screen icon by the PC's clock and tick Allow control.",
    busy: "Control couldn't start. Try again.",
    too_many: 'Too many tries. Wait a minute.',
    dpi: "Control can't start: the PC's screen size doesn't add up. The PC's log says more.",
    no_hotkey: "Control can't start: another program on the PC has taken Ctrl+Alt+Backspace, the stop key.",
    error: "Control couldn't start. Try again.",
    later_word: "Control couldn't start. Try again.",
  };
  let a = 0;
  for (const [why, words] of Object.entries(notes)) {
    await p.pass(r, 300);
    els.control.fire('click');
    a += 1;
    assert.deepEqual(p.said(r), [ASK(a)], why);
    r.ctl.onmessage({ data: ctlNoText(a, why) });
    p.said(r);
    assert.equal(noteLine(), words, why);
    assert.deepEqual(shown(), { frame: false, dock: false, tool: true, close: true }, why);
    assert.equal(live().length, 0, `${why}: no watcher is left`);
  }
  // The long ones stay 8 s, the others 4.
  await p.pass(r, 4100);
  assert.equal(noteLine(), '', 'error: 4 s');
  els.control.fire('click');
  a += 1;
  r.ctl.onmessage({ data: ctlNoText(a, 'too_many') });
  await p.pass(r, 4100);
  assert.equal(noteLine(), 'Too many tries. Wait a minute.', 'too_many: 8 s');
  await p.pass(r, 4000);
  assert.equal(noteLine(), '');
  // No answer at all: the page's own words after 5 s.
  els.control.fire('click');
  await p.pass(r, 5500);
  assert.equal(noteLine(), 'No answer from the PC about control.');
  assert.equal(live().length, 0, 'the ask that ran out leaves no watcher');
  // What the page knows already: an Allow control unticked at the PC.
  r.ctl.onmessage({ data: '{"y":"ctl_state","bonded":true,"allow":false}' });
  await settle();
  assert.equal(els.control.ariaDisabled, 'true', 'greyed');
  els.control.fire('click');
  assert.equal(noteLine(), "Control is switched off at the PC. Right-click the RigWake screen icon by the PC's clock and tick Allow control.");
});

test('the dock\'s chip turns control off, with its note, and the tools come back', async () => {
  const r = await controlOn();
  driver.onInput([LEFT_DOWN]);
  p.answerInp(r);
  const sent = r.inp.sent.length;
  els.dockControl.fire('click');
  assert.equal(noteLine(), 'Control is off.');
  assert.deepEqual(p.said(r), [END]);
  assert.deepEqual(eventsOn(r.inp.sent.slice(sent)).at(-1), { kind: 'rel' }, 'what was held is let go first');
  assert.deepEqual(shown(), { frame: false, dock: false, tool: true, close: true });
  assert.equal(live().length, 0, 'the watcher is done with');
  // The tools fade 3 s later, as always.
  await p.pass(r, 3100);
  assert.equal(els.stage.classList.contains('quiet'), true);
});

test('Back turns control off, or gives the ask up; with control off it is stage 1\'s', async () => {
  const r = await controlOn();
  const [watcher] = live();
  watcher.back();
  assert.equal(noteLine(), 'Control is off.');
  assert.deepEqual(p.said(r), [END]);
  assert.deepEqual(shown(), { frame: false, dock: false, tool: true, close: true });
  assert.equal(state(), 'live', 'the session stays');
  // An ask given up by Back.
  await p.pass(r, 300);
  els.control.fire('click');
  assert.deepEqual(p.said(r), [ASK(2)]);
  live()[0].back();
  assert.deepEqual(p.said(r), [END]);
  assert.equal(els.control.classList.contains('asking'), false);
  // With control off no watcher is there to take Back: it is Chrome's, as in stage 1.
  assert.equal(live().length, 0);
  assert.equal(state(), 'live');
});

test('the helper\'s ways of ending control each show their words on the note line', async () => {
  const ways = {
    tray: 'Control was stopped at the PC.',
    hotkey: 'Control was stopped at the PC.',
    allow_off: 'Allow control was unticked at the PC.',
    error: 'Control stopped. Tap Control to carry on.',
    protocol: 'Control stopped. Tap Control to carry on.',
  };
  for (const [why, words] of Object.entries(ways)) {
    const r = await controlOn();
    p.endGrant(r, why);
    await settle();
    assert.equal(noteLine(), words, why);
    assert.deepEqual(shown(), { frame: false, dock: false, tool: true, close: true }, why);
    assert.equal(live().length, 0, `${why}: the watcher is done with`);
  }
  // inp closing under it, with no word.
  let r = await controlOn();
  p.closeInp(r.inp);
  assert.equal(noteLine(), 'Control stopped. Tap Control to carry on.');
  assert.deepEqual(p.said(r), [END]);
  // The PC locked: stage 1's Locked, no dock; the note after the unlock.
  r = await controlOn();
  r.ctl.onmessage({ data: stateText('locked') });
  r.ctl.onmessage({ data: controlText({ on: false, g: 7, r: 'locked', keep: false }) });
  await settle();
  assert.equal(state(), 'locked');
  assert.deepEqual([els.dock.hidden, els.ctlFrame.hidden, noteLine()], [true, true, '']);
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  assert.equal(noteLine(), 'Control ended when the PC was locked.');
  // A suspension: the grey frame, the dock stays, no note.
  r = await controlOn();
  r.ctl.onmessage({ data: controlText({ on: false, g: 7, r: 'nosignal', keep: true }) });
  await settle();
  assert.deepEqual(shown(), { frame: true, dock: true, tool: false, close: false });
  assert.equal(els.ctlFrame.classList.contains('held'), true);
});

test('the switch: Touch and Pad with their notes, kept while control goes off and on', async () => {
  const r = await controlOn();
  els.modeTouch.fire('click');
  assert.equal(noteLine(), 'Touch: tap where you want to click.');
  assert.deepEqual([els.modePad.ariaPressed, els.modeTouch.ariaPressed], ['false', 'true']);
  els.dockControl.fire('click');
  await p.pass(r, 300);
  els.control.fire('click');
  p.grant(r, 2, { g: 8 });
  await settle();
  assert.equal(els.modeTouch.ariaPressed, 'true', 'the mode lasts the session');
  els.modePad.fire('click');
  assert.equal(noteLine(), 'Pad: the whole screen is a touchpad.');
});

test('the dock\'s ✕ ends the session as stage 1\'s close: let go first, then the bye, back to Ready', async () => {
  const r = await controlOn();
  driver.onInput([LEFT_DOWN]);
  p.answerInp(r);
  const sent = r.inp.sent.length;
  els.dockClose.fire('click');
  assert.equal(state(), 'ready');
  assert.deepEqual(eventsOn(r.inp.sent.slice(sent)).at(-1), { kind: 'rel' });
  assert.equal(r.ctl.sent.at(-1), '{"y":"bye","r":"closed"}');
  assert.equal(live().length, 0);
  await p.fresh();
});

const BACKGROUND = 'Control turned off while the app was in the background.';

test('the app in the background with an old helper: on return the note says so, and the tool asks afresh once Live', async () => {
  // Helper 0.2.0 ends the grant at pause (control off / paused, keep false). The page itself no
  // longer turns control off when hidden (full access, build step 1).
  const r = await controlOn();
  hide();
  p.endGrant(r, 'paused');
  await settle();
  assert.equal(live().length, 0);
  // Chrome left full screen while the app was away.
  globalThis.document.fullscreenElement = null;
  await advance(2000);
  unhide();
  assert.equal(noteLine(), BACKGROUND);
  assert.equal(els.control.ariaDisabled, 'true', 'greyed while Resuming');
  p.showFrame(r);
  await settle();
  assert.equal(els.control.ariaDisabled, 'false');
  // The first touch is the Control tool: its own tap makes the watcher before full screen is asked for.
  const asked = seen.fullScreen.asked;
  els.root.fire('pointerup', { target: els.control });
  assert.equal(seen.fullScreen.asked, asked, 'the tool asks for full screen itself');
  els.control.fire('click');
  assert.equal(live().length, 1);
  assert.equal(live()[0].fullScreensBefore, asked, 'the watcher first, inside the tap');
  assert.equal(seen.fullScreen.asked, asked + 1);
  els.dockControl.fire('click');
  await p.pass(r, 4100);
  assert.equal(noteLine(), '');
});

test('off paused with keep true shows held, with no note', async () => {
  const r = await controlOn();
  hide();
  r.gate.suspend(clock.steady);
  r.ctl.onmessage({ data: controlText({ on: false, g: 7, r: 'paused', keep: true }) });
  await settle();
  // The grey frame, the dock stays, and control's watcher with it.
  assert.deepEqual(shown(), { frame: true, dock: true, tool: false, close: false });
  assert.equal(els.ctlFrame.classList.contains('held'), true);
  assert.equal(live().length, 1);
  assert.notEqual(noteLine(), BACKGROUND);
  await advance(2000);
  unhide();
  p.showFrame(r);
  await settle();
  assert.equal(els.ctlFrame.classList.contains('held'), true);
  assert.notEqual(noteLine(), BACKGROUND);
  // The helper's control on: the frame of control on.
  r.gate.begin({ grant: 7, epoch: 2, w: 1280, h: 720, can: { ptr: true, key: true, txt: true } }, clock.steady);
  r.ctl.onmessage({ data: controlText({ on: true, g: 7, e: 2, r: 'resumed', keep: true }) });
  await settle();
  assert.equal(els.ctlFrame.classList.contains('held'), false);
  assert.deepEqual(shown(), { frame: true, dock: true, tool: false, close: false });
  // A missing tray part at the PC: control off / face, keep true. Held the same way, no note.
  r.gate.suspend(clock.steady);
  r.ctl.onmessage({ data: controlText({ on: false, g: 7, r: 'face', keep: true }) });
  await settle();
  assert.equal(els.ctlFrame.classList.contains('held'), true);
  assert.equal(els.dock.hidden, false);
  assert.notEqual(noteLine(), BACKGROUND);
  assert.deepEqual(p.said(r), []);
});
