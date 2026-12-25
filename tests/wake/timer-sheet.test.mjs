// The Timer sheet's steps, as wake/app/timer.js decides them: what happens on an opening, a tap, an
// answer and a silence, which message goes out when, and what the sheet then shows and says.
// Pure functions, no page and no network.
// Run alone: node --test tests/wake/timer-sheet.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { NO_TIMES, SETTLE_MS, ANSWER_MS, busy, initialTimer, sheetView, stepTimer } from '../../wake/app/timer.js';

const MON = Date.UTC(2026, 11, 21, 21) / 1000; // Monday 21:00 UTC
const NOW = MON * 1000;
const UTC = () => 0;
const rule = (on, at, days = 127) => ({ on, at, days });
const SET = { once: null, sleep: rule(true, 1410), wake: rule(true, 435, 31) };
const kept = (over = {}) => ({ p: 'mine', n: 4, t: MON - 3600, zone: 0, waits: false, times: SET, ...over });
/** The PC's answer: the times it keeps now. */
const says = (times, n, over = {}) => ({ sid: '0', t: MON, n, times, nextSleep: null, nextWake: null, zone: 0, ...over });

/** Takes the events one after the other, and gathers what goes out. */
function run(model, ...events) {
  const sent = [];
  let m = model;
  for (const ev of events) {
    const next = stepTimer(m, { at: NOW, ...ev });
    m = next.model;
    if (next.send) sent.push(next.send);
  }
  return { model: m, sent };
}
const see = (model, atMs = NOW, clock = UTC) => sheetView(model, Math.floor(atMs / 1000), clock);

const OPEN = [{ type: 'pc', state: 'on' }, { type: 'open' }, { type: 'paired', mark: 'mine' }];
/** The sheet open, and the PC's answer in. */
const ready = (times = SET, n = 4) => run(initialTimer(kept()), ...OPEN, { type: 'answer', message: says(times, n) }).model;
const changed = (over) => ({ ...SET, ...over });

// ---- Opening ----

test('an opening asks the PC once, and takes no tap until the answer', () => {
  const { model, sent } = run(initialTimer(kept()), ...OPEN);
  assert.deepEqual(sent, [{ y: 'ask' }]);
  const view = see(model);
  assert.equal(view.locked, true);
  assert.equal(view.sync, 'sending');
  assert.equal(view.note, null);
  assert.equal(view.sleep.time, '23:30', 'the last confirmed times show meanwhile');
  const tap = run(model, { type: 'edit', times: changed({ once: MON + 1800 }) });
  assert.deepEqual(tap.model.times, SET, 'a tap is not taken');
  assert.deepEqual(tap.sent, []);
});

test("the answer frees the sheet, with the PC's times, and is what the phone keeps", () => {
  const other = changed({ wake: rule(false, 480) });
  const { model } = run(initialTimer(kept()), ...OPEN, { type: 'answer', message: says(other, 9) });
  const view = see(model);
  assert.equal(view.locked, false);
  assert.equal(view.sync, 'kept');
  assert.equal(view.wake.on, false);
  assert.deepEqual(model.kept, { p: 'mine', n: 9, t: MON, zone: 0, waits: false, times: other });
});

test('nothing is asked before the pairing is read, nor while the PC is not on', () => {
  assert.deepEqual(run(initialTimer(null), { type: 'pc', state: 'on' }, { type: 'open' }).sent, []);
  for (const state of ['asleep', 'off', 'starting', 'sending', 'stopping', 'offline', 'checking', 'noanswer', 'cantcheck', 'waiting', 'paused', 'failed']) {
    const { sent, model } = run(initialTimer(kept()), { type: 'pc', state }, { type: 'open' }, { type: 'paired', mark: 'mine' });
    assert.deepEqual(sent, [], state);
    const view = see(model);
    assert.equal(view.locked, true, state);
    assert.ok(view.note?.text, `${state} says why`);
    assert.equal(view.sync, null, state);
    assert.equal(view.sleep.time, '23:30', 'the last confirmed times stay readable');
  }
});

test('the PC comes on with the sheet open: it asks then', () => {
  const { sent } = run(initialTimer(kept()), { type: 'pc', state: 'checking' }, { type: 'open' }, { type: 'paired', mark: 'mine' },
    { type: 'pc', state: 'checking' }, { type: 'pc', state: 'on' }, { type: 'pc', state: 'on' });
  assert.deepEqual(sent, [{ y: 'ask' }]);
});

test('the PC goes to sleep with the sheet open: it is read only again', () => {
  const { model } = run(ready(), { type: 'pc', state: 'asleep' });
  const view = see(model);
  assert.equal(view.locked, true);
  assert.equal(view.note.text, 'The PC is asleep. Wake it to change the timer.');
});

test('a wake box that falls silent does not lock a sheet the PC has answered', () => {
  const { model } = run(ready(), { type: 'pc', state: 'noanswer' });
  assert.equal(see(model).locked, false);
});

test('8 s with no answer: it says so, keeps the last times and offers one more try', () => {
  const asked = run(initialTimer(kept()), ...OPEN).model;
  assert.equal(see(run(asked, { type: 'tick', at: NOW + ANSWER_MS - 1 }).model).note, null);
  const { model, sent } = run(asked, { type: 'tick', at: NOW + ANSWER_MS });
  assert.equal(ANSWER_MS, 8000);
  assert.deepEqual(sent, [], 'an opening is asked once');
  const view = see(model);
  assert.equal(view.locked, true);
  assert.equal(view.sync, 'failed');
  assert.deepEqual(view.note, { text: "RigWake Screen didn't answer. It may need an update.", act: 'retry', label: 'Try again' });
  assert.equal(view.sleep.time, '23:30');
  assert.equal(model.unsure, false, 'no change was under way');
  const again = run(model, { type: 'retry' }, { type: 'paired', mark: 'mine' });
  assert.deepEqual(again.sent, [{ y: 'ask' }]);
  assert.equal(see(again.model).note, null);
});

test('not known whether the PC is on: it asks only when told to', () => {
  const idle = run(initialTimer(kept()), { type: 'pc', state: 'noanswer' }, { type: 'open' }, { type: 'paired', mark: 'mine' }).model;
  assert.deepEqual(see(idle).note, { text: "Can't tell if the PC is on.", act: 'retry', label: 'Ask it' });
  const { model, sent } = run(idle, { type: 'retry' }, { type: 'paired', mark: 'mine' });
  assert.deepEqual(sent, [{ y: 'ask' }]);
  const silent = run(model, { type: 'tick', at: NOW + ANSWER_MS }).model;
  assert.equal(see(silent).note.text, 'No answer. The PC may be off or asleep.');
  assert.equal(see(run(model, { type: 'answer', message: says(SET, 4) }).model).locked, false);
});

test('a late answer to nothing changes nothing', () => {
  const silent = run(initialTimer(kept()), ...OPEN, { type: 'tick', at: NOW + ANSWER_MS }).model;
  assert.equal(run(silent, { type: 'answer', message: says(NO_TIMES, 9) }).model, silent);
  const idle = ready();
  assert.equal(run(idle, { type: 'answer', message: says(NO_TIMES, 9) }).model, idle);
});

// ---- A phone that isn't paired with the screen ----

test('not paired with RigWake Screen: the line, and one button to its Pair card', () => {
  for (const state of ['on', 'asleep', 'noanswer']) {
    const { model, sent } = run(initialTimer(null), { type: 'pc', state }, { type: 'open' }, { type: 'paired', mark: null });
    assert.deepEqual(sent, []);
    const view = see(model);
    assert.deepEqual(view.note, { text: 'The timer needs RigWake Screen on the PC.', act: 'pair', label: 'Pair' });
    assert.equal(view.locked, true);
    assert.equal(view.sleep.on || view.wake.on, false);
  }
});

test('a pairing that could not be read is not called missing', () => {
  const { model, sent } = run(initialTimer(kept()), ...OPEN.slice(0, 2), { type: 'paired', mark: null, unread: true });
  assert.deepEqual(sent, []);
  const view = see(model);
  assert.deepEqual(view.note, { text: "The phone couldn't read its pairing.", act: 'retry', label: 'Try again' });
  assert.equal(view.locked, true);
  assert.equal(view.sleep.time, '23:30');
  const again = run(model, { type: 'retry' }, { type: 'paired', mark: 'mine', unread: false });
  assert.deepEqual(again.sent, [{ y: 'ask' }]);
  assert.equal(see(again.model).note, null);
  assert.equal(see(run(model, { type: 'retry' }, { type: 'paired', mark: null, unread: false }).model).note.act, 'pair');
});

test('times of another pairing are dropped', () => {
  const { model } = run(initialTimer(kept()), { type: 'paired', mark: 'another' });
  assert.equal(model.kept, null);
  assert.deepEqual(model.times, NO_TIMES);
  assert.equal(run(initialTimer(kept()), { type: 'paired', mark: null }).model.kept, null, 'and of one that is gone');
  assert.notEqual(run(initialTimer(kept()), { type: 'paired', mark: 'mine' }).model.kept, null);
  assert.notEqual(run(initialTimer(kept()), { type: 'paired', mark: null, unread: true }).model.kept, null, 'not when it could not be read');
});

// ---- A change ----

test('a change shows at once and goes out 1.2 s after the last tap, as one message', () => {
  const one = changed({ sleep: rule(false, 1410) });
  const two = changed({ sleep: rule(false, 1410), once: MON + 1800 });
  const first = run(ready(), { type: 'edit', times: one, at: NOW }, { type: 'tick', at: NOW + SETTLE_MS - 1 });
  assert.equal(SETTLE_MS, 1200);
  assert.deepEqual(first.sent, []);
  assert.equal(see(first.model).sleep.on, false);
  assert.equal(see(first.model).sync, 'sending');
  const second = run(first.model, { type: 'edit', times: two, at: NOW + 1199 }, { type: 'tick', at: NOW + 1300 });
  assert.deepEqual(second.sent, [], 'the wait starts again');
  const out = run(second.model, { type: 'tick', at: NOW + 1199 + SETTLE_MS }, { type: 'tick', at: NOW + 1199 + SETTLE_MS + 200 });
  assert.deepEqual(out.sent, [{ y: 'set', n: 4, times: two }]);
  assert.equal(see(out.model).locked, false, 'more taps are taken meanwhile');
});

test('a change taken back before it went out sends nothing', () => {
  const { model, sent } = run(ready(), { type: 'edit', times: changed({ once: MON + 1800 }) }, { type: 'edit', times: { ...SET } }, { type: 'tick', at: NOW + 5000 });
  assert.deepEqual(sent, []);
  assert.equal(see(model).sync, 'kept');
});

/** One change under way: sent at NOW + 1200. */
const going = (times) => run(ready(), { type: 'edit', times }, { type: 'tick', at: NOW + SETTLE_MS }).model;

test('the PC has taken it: green, and kept', () => {
  const next = changed({ once: MON + 1800 });
  const { model, sent } = run(going(next), { type: 'answer', message: says(next, 5) });
  assert.deepEqual(sent, []);
  assert.equal(see(model).sync, 'kept');
  assert.equal(model.kept.n, 5);
  assert.deepEqual(model.kept.times, next);
  assert.equal(model.unsure, false);
});

test('taps while a change is on its way go out after it, on the new count', () => {
  const one = changed({ once: MON + 1800 });
  const two = changed({ once: MON + 2700 });
  const tapped = run(going(one), { type: 'edit', times: two, at: NOW + 1500 }, { type: 'tick', at: NOW + 3000 });
  assert.deepEqual(tapped.sent, [], 'one at a time');
  const { sent, model } = run(tapped.model, { type: 'answer', message: says(one, 5), at: NOW + 3100 }, { type: 'tick', at: NOW + 3200 });
  assert.deepEqual(sent, [{ y: 'set', n: 5, times: two }]);
  assert.deepEqual(model.times, two);
});

test("the PC kept its own times: the sheet shows those and says so, and the next tap is on their count", () => {
  const cleared = { ...SET, sleep: rule(false, 1410), wake: rule(false, 435, 31) };
  const { model } = run(going(changed({ once: MON + 1800 })), { type: 'answer', message: says(cleared, 6) });
  const view = see(model);
  assert.deepEqual(model.times, cleared);
  assert.equal(view.locked, false);
  assert.equal(view.sync, 'failed');
  assert.equal(view.note.text, "The PC didn't take the change. These are its times.");
  assert.equal(model.unsure, true);
  const next = { ...cleared, once: MON + 3600 };
  const { sent, model: after } = run(model, { type: 'edit', times: next }, { type: 'tick', at: NOW + SETTLE_MS });
  assert.deepEqual(sent, [{ y: 'set', n: 6, times: next }]);
  assert.equal(see(after).note, null);
});

test('taps made meanwhile go with a change the PC did not take', () => {
  const { model, sent } = run(going(changed({ once: MON + 1800 })), { type: 'edit', times: changed({ once: MON + 2700 }), at: NOW + 1300 },
    { type: 'answer', message: says(SET, 6), at: NOW + 1400 }, { type: 'tick', at: NOW + 9000 });
  assert.deepEqual(sent, []);
  assert.deepEqual(model.times, SET);
});

// ---- A change with no answer ----

test('8 s after a change with no answer the PC is asked once more, and the sheet takes no tap', () => {
  const { model, sent } = run(going(changed({ once: MON + 1800 })), { type: 'tick', at: NOW + SETTLE_MS + ANSWER_MS });
  assert.deepEqual(sent, [{ y: 'ask' }]);
  const view = see(model);
  assert.equal(view.locked, true);
  assert.equal(view.sync, 'sending');
  assert.equal(view.once.running, true, 'it does not claim either way yet');
});

const checking = (times) => run(going(times), { type: 'tick', at: NOW + SETTLE_MS + ANSWER_MS }).model;

test('the PC says it has the change after all', () => {
  const next = changed({ once: MON + 1800 });
  const { model } = run(checking(next), { type: 'answer', message: says(next, 5) });
  assert.equal(see(model).sync, 'kept');
  assert.equal(see(model).note, null);
});

test('silent twice: the last confirmed times, and no claim', () => {
  const { model, sent } = run(checking(changed({ once: MON + 1800 })), { type: 'tick', at: NOW + SETTLE_MS + 2 * ANSWER_MS });
  assert.deepEqual(sent, []);
  const view = see(model);
  assert.deepEqual(model.times, SET);
  assert.equal(view.locked, true);
  assert.equal(view.sync, 'failed');
  assert.deepEqual(view.note, { text: 'No answer from the PC. These are the last times it confirmed.', act: 'retry', label: 'Try again' });
  assert.equal(model.unsure, true);
});

const TAKEN_BACK = "The PC didn't take the change. These are its times.";

test('one more try that the PC answers says what became of the change that had no yes', () => {
  const next = changed({ once: MON + 1800 });
  const lost = run(checking(next), { type: 'tick', at: NOW + SETTLE_MS + 2 * ANSWER_MS }).model;
  const again = [{ type: 'retry' }, { type: 'paired', mark: 'mine' }];
  const no = run(lost, ...again, { type: 'answer', message: says(SET, 4) }).model;
  assert.equal(no.unsure, false, 'it is told, so the pill has nothing left to mark');
  assert.equal(see(no).note.text, TAKEN_BACK);
  assert.equal(see(no).locked, false);
  const yes = run(lost, ...again, { type: 'answer', message: says(next, 5) }).model;
  assert.equal(yes.unsure, false);
  assert.equal(see(yes).sync, 'kept');
  assert.equal(see(yes).note, null);
});

// ---- The PC only just came on ----

test('a PC that only just came on is asked twice before it counts as silent', () => {
  const on = [{ type: 'pc', state: 'starting' }, { type: 'open' }, { type: 'paired', mark: 'mine' }, { type: 'pc', state: 'on' }];
  const { model, sent } = run(initialTimer(kept()), ...on, { type: 'tick', at: NOW + ANSWER_MS });
  assert.deepEqual(sent, [{ y: 'ask' }, { y: 'ask' }]);
  assert.equal(see(model).sync, 'sending');
  assert.equal(see(model).note, null);
  const silent = run(model, { type: 'tick', at: NOW + 2 * ANSWER_MS });
  assert.deepEqual(silent.sent, []);
  assert.equal(see(silent.model).note.act, 'retry');
});

test('once it has answered, a PC that only just came on is asked once again', () => {
  const { sent } = run(initialTimer(kept()), { type: 'pc', state: 'starting' }, ...OPEN, { type: 'answer', message: says(SET, 4) },
    { type: 'close' }, { type: 'open' }, { type: 'paired', mark: 'mine' }, { type: 'tick', at: NOW + ANSWER_MS });
  assert.deepEqual(sent, [{ y: 'ask' }, { y: 'ask' }], 'one for each opening');
});

test('a PC that has been on for a minute is asked once', () => {
  const late = NOW + 60_000;
  const { sent } = run(initialTimer(kept()), { type: 'pc', state: 'asleep' }, { type: 'pc', state: 'on' }, { type: 'open', at: late },
    { type: 'paired', mark: 'mine', at: late }, { type: 'tick', at: late + ANSWER_MS });
  assert.deepEqual(sent, [{ y: 'ask' }]);
});

// ---- Done, the background and the way back ----

test('Done with a change not sent yet sends it at once, and its answer still counts', () => {
  const next = changed({ once: MON + 1800 });
  const { model, sent } = run(ready(), { type: 'edit', times: next }, { type: 'close', at: NOW + 100 });
  assert.deepEqual(sent, [{ y: 'set', n: 4, times: next }]);
  assert.equal(busy(model), true);
  const done = run(model, { type: 'answer', message: says(next, 5), at: NOW + 600 }).model;
  assert.deepEqual(done.kept.times, next);
  assert.equal(busy(done), false);
});

test('Done while one change is on its way: the taps after it go out as its answer comes', () => {
  const one = changed({ once: MON + 1800 });
  const two = changed({ once: MON + 2700 });
  const { sent } = run(going(one), { type: 'edit', times: two, at: NOW + 1300 }, { type: 'close', at: NOW + 1400 },
    { type: 'answer', message: says(one, 5), at: NOW + 1500 });
  assert.deepEqual(sent, [{ y: 'set', n: 5, times: two }]);
});

test('a change that failed after Done stays marked until the sheet is opened again', () => {
  const { model } = run(checking(changed({ once: MON + 1800 })), { type: 'close' }, { type: 'tick', at: NOW + SETTLE_MS + 2 * ANSWER_MS });
  assert.equal(model.unsure, true);
  assert.equal(busy(model), false);
  assert.deepEqual(model.times, SET);
  assert.equal(run(model, { type: 'open' }).model.unsure, false);
});

test('opened again while a change is on its way: it goes on, and nothing is asked', () => {
  const next = changed({ once: MON + 1800 });
  const { model, sent } = run(going(next), { type: 'close' }, { type: 'open' }, { type: 'paired', mark: 'mine' });
  assert.deepEqual(sent, []);
  assert.deepEqual(model.times, next);
  assert.equal(see(model).locked, false);
});

test('Done with nothing changed sends nothing, and leaves nothing waiting', () => {
  for (const model of [ready(), run(initialTimer(kept()), ...OPEN).model]) {
    const closed = run(model, { type: 'close' });
    assert.deepEqual(closed.sent, []);
    assert.equal(busy(closed.model), false);
  }
});

test('the app goes to the background: an unsent change goes out at once', () => {
  const next = changed({ once: MON + 1800 });
  assert.deepEqual(run(ready(), { type: 'edit', times: next }, { type: 'hide', at: NOW + 100 }).sent, [{ y: 'set', n: 4, times: next }]);
  assert.deepEqual(run(ready(), { type: 'hide' }).sent, []);
});

test('back from the background: the PC is asked again, and a change under way is checked', () => {
  const back = run(ready(), { type: 'hide' }, { type: 'back' }, { type: 'paired', mark: 'mine' });
  assert.deepEqual(back.sent, [{ y: 'ask' }]);
  assert.equal(see(back.model).locked, true);
  const next = changed({ once: MON + 1800 });
  const under = run(going(next), { type: 'hide' }, { type: 'back' });
  assert.deepEqual(under.sent, [{ y: 'ask' }]);
  assert.equal(run(under.model, { type: 'answer', message: says(next, 5) }).model.unsure, false);
  assert.equal(run(under.model, { type: 'answer', message: says(SET, 4) }).model.unsure, true);
  const closed = run(initialTimer(kept()), { type: 'pc', state: 'on' }, { type: 'hide' }, { type: 'back' }, { type: 'paired', mark: 'mine' });
  assert.deepEqual(closed.sent, [], 'nothing is asked with the sheet closed');
});

test('left while one change is on its way: the taps after it go out as its answer comes', () => {
  const one = changed({ sleep: rule(false, 1410) });
  const two = { ...one, wake: rule(false, 435, 31) };
  const away = run(going(one), { type: 'edit', times: two, at: NOW + 1300 }, { type: 'hide', at: NOW + 1400 },
    { type: 'answer', message: says(one, 5), at: NOW + 1500 });
  assert.deepEqual(away.sent, [{ y: 'set', n: 5, times: two }]);
  const { model, sent } = run(away.model, { type: 'answer', message: says(two, 6) }, { type: 'back' }, { type: 'paired', mark: 'mine' },
    { type: 'answer', message: says(two, 6) });
  assert.deepEqual(sent, [{ y: 'ask' }]);
  assert.equal(see(model).note, null);
  // Back on the screen, a tap waits its 1.2 s again.
  assert.deepEqual(run(model, { type: 'edit', times: SET }, { type: 'answer', message: says(two, 6) }).sent, []);
});

test('a change that had no yes while the app was away is told on the way back, once', () => {
  const next = changed({ sleep: rule(false, 1410) });
  const ways = {
    refused: [{ type: 'answer', message: says(SET, 6) }],
    limited: [{ type: 'unsent', why: 'rate' }],
    silent: [{ type: 'tick', at: NOW + ANSWER_MS }, { type: 'tick', at: NOW + 2 * ANSWER_MS }],
  };
  const back = [{ type: 'back' }, { type: 'paired', mark: 'mine' }];
  for (const [name, events] of Object.entries(ways)) {
    const away = run(ready(), { type: 'edit', times: next }, { type: 'hide' }, ...events).model;
    assert.equal(away.unsure, true, name);
    const { model } = run(away, ...back, { type: 'answer', message: says(SET, 6) });
    assert.equal(see(model).note?.text, TAKEN_BACK, name);
    assert.equal(see(model).sync, 'failed', name);
    assert.equal(see(model).locked, false, name);
    const after = run(model, { type: 'close' }, { type: 'open' }, { type: 'paired', mark: 'mine' }, { type: 'answer', message: says(SET, 6) }).model;
    assert.equal(see(after).note, null, `${name}: told once`);
    // The PC has it after all: nothing to tell.
    assert.equal(see(run(away, ...back, { type: 'answer', message: says(next, 7) }).model).note, null, name);
  }
});

test('a change that failed after Done is told at the next opening', () => {
  const { model } = run(going(changed({ once: MON + 1800 })), { type: 'close' }, { type: 'answer', message: says(SET, 6) },
    { type: 'open' }, { type: 'paired', mark: 'mine' }, { type: 'answer', message: says(SET, 6) });
  assert.equal(see(model).note.text, TAKEN_BACK);
  assert.equal(model.unsure, false);
});

test('a tap that had not gone out as the PC got out of reach is told too', () => {
  const lost = run(ready(), { type: 'edit', times: changed({ sleep: rule(false, 1410) }) }, { type: 'pc', state: 'offline' });
  assert.deepEqual(lost.sent, []);
  assert.deepEqual(lost.model.times, SET);
  assert.equal(lost.model.unsure, true);
  const { model } = run(lost.model, { type: 'pc', state: 'on' }, { type: 'answer', message: says(SET, 4) });
  assert.equal(see(model).note.text, TAKEN_BACK);
  assert.equal(run(ready(), { type: 'pc', state: 'offline' }).model.unsure, false, 'with no tap there is nothing to mark');
});

test('a sleep once that came and went meanwhile is not a change the PC refused', () => {
  const away = run(ready(), { type: 'edit', times: changed({ once: MON + 1800 }) }, { type: 'hide' },
    { type: 'tick', at: NOW + ANSWER_MS }, { type: 'tick', at: NOW + 2 * ANSWER_MS }).model;
  const back = (t) => run(away, { type: 'back' }, { type: 'paired', mark: 'mine' }, { type: 'answer', message: says(SET, 6, { t }) }).model;
  assert.equal(see(back(MON + 1900)).note, null);
  assert.equal(see(back(MON + 1700)).note.text, TAKEN_BACK);
});

// ---- A message that did not go out ----

test("an ask that couldn't go out says why, each in its words", () => {
  const asked = run(initialTimer(kept()), ...OPEN).model;
  const said = (why) => see(run(asked, { type: 'unsent', why }).model).note;
  assert.deepEqual(said('cap'), { text: 'No more messages today.', act: null, label: '' });
  assert.deepEqual(said('daily'), said('cap'));
  assert.deepEqual(said('rate'), { text: 'ntfy is limiting messages. Try again in a minute.', act: 'retry', label: 'Try again' });
  assert.deepEqual(said('publish'), { text: 'No internet. Check your connection.', act: 'retry', label: 'Try again' });
});

test("a change the phone's own count or ntfy held back is taken back: it went nowhere", () => {
  for (const why of ['cap', 'daily', 'rate']) {
    const { model, sent } = run(going(changed({ once: MON + 1800 })), { type: 'unsent', why });
    assert.deepEqual(sent, []);
    assert.deepEqual(model.times, SET);
    assert.equal(model.unsure, true);
    assert.equal(see(model).locked, true);
    // Told at once, so the PC's answer has nothing left to tell.
    const text = why === 'rate' ? 'ntfy is limiting messages. The change was not sent. Try again in a minute.' : 'No more messages today. The change was not sent.';
    assert.equal(see(model).note.text, text);
    const after = run(model, { type: 'retry' }, { type: 'paired', mark: 'mine' }, { type: 'answer', message: says(SET, 4) }).model;
    assert.equal(see(after).note, null);
    // An ask held back after that says nothing of a change.
    assert.ok(!see(run(model, { type: 'retry' }, { type: 'paired', mark: 'mine' }, { type: 'unsent', why }).model).note.text.includes('change'));
    // Held back with nobody looking: told by the next answer.
    const away = run(going(changed({ once: MON + 1800 })), { type: 'hide' }, { type: 'unsent', why }, { type: 'back' },
      { type: 'paired', mark: 'mine' }, { type: 'answer', message: says(SET, 4) }).model;
    assert.equal(see(away).note.text, TAKEN_BACK);
  }
});

test("a change that may or may not have gone out is checked at once, and left open if that can't be", () => {
  const { model, sent } = run(going(changed({ once: MON + 1800 })), { type: 'unsent', why: 'publish' });
  assert.deepEqual(sent, [{ y: 'ask' }]);
  const lost = run(model, { type: 'unsent', why: 'publish' });
  assert.deepEqual(lost.sent, []);
  assert.equal(see(lost.model).note.text, 'No answer from the PC. These are the last times it confirmed.');
});

// ---- What the sheet shows ----

test('Sleep in: the three taps while nothing runs, then what is left, the clock time and more', () => {
  assert.deepEqual(see(ready()).once, { running: false, label: 'Sleep in', time: null, says: '' });
  const running = run(ready(), { type: 'edit', times: changed({ once: MON + 24 * 60 }) }).model;
  assert.deepEqual(see(running).once, { running: true, label: 'Sleeps in 24 min', time: '21:24', says: 'Sleeps at 21:24. Change the time.' });
  assert.equal(see(running, NOW + 25 * 60_000).once.running, false, 'over');
});

test('a sleep that waits for the screen session says so', () => {
  const waiting = changed({ once: MON - 60 });
  const { model } = run(initialTimer(kept()), ...OPEN, { type: 'answer', message: says(waiting, 4, { nextSleep: MON - 60 }) });
  const view = see(model);
  assert.equal(view.once.running, true);
  assert.equal(view.once.label, 'Sleep waits');
  assert.equal(view.note.text, 'The sleep waits until the screen session is over.');
  assert.equal(view.locked, false);
});

test('a rule: its time, its switch and its seven days, Monday first', () => {
  const { wake } = see(ready());
  assert.deepEqual(wake, { on: true, time: '07:15', days: [true, true, true, true, true, false, false], says: 'Wake at 07:15. Change the time.' });
});

test("the PC's clock in another zone: its own times, and a line that says whose clock it is", () => {
  const { model } = run(initialTimer(kept()), ...OPEN, { type: 'answer', message: says(changed({ once: MON + 3600 }), 4, { zone: 60 }) });
  const view = see(model);
  assert.equal(view.note.text, "Times are the PC's clock.");
  assert.equal(view.once.time, '23:00');
  assert.equal(view.locked, false);
});

test('one line at a time, and the lines that say why the sheet is locked', () => {
  const line = (state) => see(run(initialTimer(kept()), { type: 'pc', state }, { type: 'open' }, { type: 'paired', mark: 'mine' }).model).note.text;
  assert.equal(line('asleep'), 'The PC is asleep. Wake it to change the timer.');
  assert.equal(line('off'), 'The PC is off or asleep. Turn it on to change the timer.');
  assert.equal(line('starting'), 'The PC is starting. The timer opens once it is on.');
  assert.equal(line('sending'), line('starting'));
  assert.equal(line('stopping'), 'The PC is turning off.');
  assert.equal(line('offline'), 'No internet. Check your connection.');
  assert.equal(line('checking'), 'Checking the PC…');
});
