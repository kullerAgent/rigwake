// The Timer's rules on the phone, wake/app/timer.js: the messages, the next moment, what a tap
// changes, the sheet's steps and its words. Pure functions, no page and no network.
// Run alone: node --test tests/wake/timer.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import * as timer from '../../wake/app/timer.js';

const {
  NO_TIMES, EVERY_DAY, askText, setText, parseAnswer, keptText, readKept, pcClock, nextOf, clockText, timeText,
  MOST_MINUTES, typedMinutes, leftText, sameTimes, onceIn, oncePlus, onceAt, flipRule, flipDay, setTime, pillView,
} = timer;

const H = 3600;
const DAY = 86_400;
/** Monday 21 December 2026, 00:00 UTC, in unix seconds. */
const MON = Date.UTC(2026, 11, 21) / 1000;
const UTC = () => 0;
const rule = (on, at, days = EVERY_DAY) => ({ on, at, days });
const times = (over = {}) => ({ once: null, sleep: rule(false, 1410), wake: rule(false, 480), ...over });

// ---- The messages ----

const SID = '0123456789abcdef';
const T = 1_765_000_000;
const rust = readFileSync(new URL('../../wake/screen/src/envelope.rs', import.meta.url), 'utf8');

test('the two messages are the texts the helper reads in its own tests', () => {
  const ask = askText(SID, T);
  assert.equal(ask, '{"y":"timer_ask","sid":"0123456789abcdef","t":1765000000}');
  assert.ok(rust.includes(ask), 'envelope.rs has the ask');
  const set = setText(SID, T, 4, times({ once: T + H, sleep: rule(true, 1410, 31) }));
  assert.equal(set, '{"y":"timer_set","sid":"0123456789abcdef","t":1765000000,"n":4,"once":1765003600,' +
    '"sleep":{"on":true,"at":1410,"days":31},"wake":{"on":false,"at":480,"days":127}}');
  assert.ok(rust.includes(set), 'envelope.rs has the set');
});

const ANSWER = '{"y":"timer","sid":"0123456789abcdef","t":1765000000,"n":5,"once":null,"sleep":{"at":1410,"days":31,"on":true},' +
  '"wake":{"at":480,"days":127,"on":false},"next_sleep":1765000060,"next_wake":null,"zone":-90}';

test('the answer is read as the helper writes it in its own test', () => {
  assert.ok(rust.includes(ANSWER), 'envelope.rs has the answer');
  assert.deepEqual(parseAnswer(ANSWER), {
    sid: SID, t: T, n: 5, times: times({ sleep: rule(true, 1410, 31) }), nextSleep: T + 60, nextWake: null, zone: -90,
  });
});

test('an answer with another field, a missing one or a value out of its range is no answer', () => {
  const good = JSON.parse(ANSWER);
  const bad = [
    { ...good, more: 1 }, { ...good, y: 'timer_set' }, { ...good, sid: SID.toUpperCase() }, { ...good, sid: 7 },
    { ...good, t: 1.5 }, { ...good, t: -1 }, { ...good, n: '5' }, { ...good, n: -1 }, { ...good, once: 0.5 }, { ...good, once: '1' },
    { ...good, next_sleep: false }, { ...good, next_wake: -1 }, { ...good, zone: 0.5 }, { ...good, zone: 1441 }, { ...good, zone: '0' },
    { ...good, sleep: { on: true, at: 1440, days: 1 } }, { ...good, sleep: { on: true, at: -1, days: 1 } },
    { ...good, wake: { on: true, at: 0, days: 128 } }, { ...good, wake: { on: 1, at: 0, days: 1 } },
    { ...good, wake: { on: true, at: 0, days: 1, more: 0 } }, { ...good, wake: null }, { ...good, sleep: [] },
  ];
  for (const name of Object.keys(good)) {
    const { [name]: gone, ...rest } = good;
    bad.push(rest);
  }
  for (const value of bad) assert.equal(parseAnswer(JSON.stringify(value)), null, JSON.stringify(value));
  for (const text of [null, undefined, '', 'timer', '[]', 'null', '{"y":"offer"}']) assert.equal(parseAnswer(text), null);
});

// ---- What the phone keeps ----

test('the last confirmed times are kept as text and come back the same', () => {
  const kept = { p: 'rws-one', n: 7, t: T, zone: -300, times: times({ once: T + H, wake: rule(true, 435, 42) }) };
  assert.deepEqual(readKept(keptText({ ...kept, waits: true })), { ...kept, waits: false });
  assert.deepEqual(readKept(keptText({ ...kept, zone: null })), { ...kept, zone: null, waits: false });
});

test('anything else under that name counts as no times', () => {
  const good = JSON.parse(keptText({ p: 'rws-one', n: 7, t: T, zone: -300, times: times() }));
  const bad = [{ ...good, v: 2 }, { ...good, p: 3 }, { ...good, n: -1 }, { ...good, zone: 9999 }, { ...good, sleep: {} }, { ...good, more: 1 }];
  for (const value of bad) assert.equal(readKept(JSON.stringify(value)), null, JSON.stringify(value));
  for (const text of [null, undefined, '', '{', '[]', '5']) assert.equal(readKept(text), null);
});

// ---- The PC's clock and the next moment ----

/** Central Europe's clock around the two changes of 2026, in minutes ahead of UTC. */
const CET = (s) => (s >= Date.UTC(2026, 2, 29, 1) / 1000 && s < Date.UTC(2026, 9, 25, 1) / 1000 ? 120 : 60);
const at = (y, m, d, h = 0, min = 0) => Date.UTC(y, m - 1, d, h, min) / 1000;

test('a rule comes next on its next picked day', () => {
  const evening = rule(true, 23 * 60 + 30);
  assert.equal(nextOf(evening, MON + 12 * H, UTC), MON + 23.5 * H);
  assert.equal(nextOf(evening, MON + 23.5 * H, UTC), MON + DAY + 23.5 * H, 'its own moment is over');
  const workdays = rule(true, 7 * 60 + 15, 31);
  assert.equal(nextOf(workdays, MON + 4 * DAY + 9 * H, UTC), MON + 7 * DAY + 7.25 * H, 'Friday after the time: Monday');
  const mondays = rule(true, 8 * 60, 1);
  assert.equal(nextOf(mondays, MON + 9 * H, UTC), MON + 7 * DAY + 8 * H, 'the same day a week on');
  const sundays = rule(true, 0, 64);
  assert.equal(nextOf(sundays, MON, UTC), MON + 6 * DAY);
});

test('a rule that is off, or has no days, has no next moment', () => {
  assert.equal(nextOf(rule(false, 480), MON, UTC), null);
  assert.equal(nextOf(rule(true, 480, 0), MON, UTC), null);
});

test('the day is the PC\'s own, not the one in UTC', () => {
  // 23:30 UTC on Monday is Tuesday 01:30 two hours ahead.
  const tuesday = rule(true, 2 * 60, 2);
  assert.equal(nextOf(tuesday, MON + 23.5 * H, () => 120), MON + DAY);
});

test('around a change of the clock a rule has one moment a day, as the helper has', () => {
  const night = rule(true, 2 * 60 + 30);
  // 29 March 2026: 02:00 becomes 03:00, so 02:30 comes at the moment it would have been.
  assert.equal(nextOf(night, at(2026, 3, 28, 23), CET), at(2026, 3, 29, 1, 30));
  assert.equal(nextOf(night, at(2026, 3, 29, 1, 30), CET), at(2026, 3, 30, 0, 30));
  // 25 October 2026: 03:00 becomes 02:00, so 02:30 comes twice: the first of the two counts.
  assert.equal(nextOf(night, at(2026, 10, 24, 22), CET), at(2026, 10, 25, 0, 30));
  assert.equal(nextOf(night, at(2026, 10, 25, 0, 30), CET), at(2026, 10, 26, 1, 30));
});

test("the phone's own clock is used while it agrees with the PC's, else the PC's zone as it was said", () => {
  const phone = CET;
  const summer = at(2026, 10, 24, 12);
  const same = pcClock({ zone: 120, t: summer }, phone);
  assert.equal(same(summer), 120);
  assert.equal(same(summer + DAY), 60, 'it knows the change that comes');
  const other = pcClock({ zone: -300, t: summer }, phone);
  assert.equal(other(summer + DAY), -300);
  assert.equal(pcClock({ zone: null, t: summer }, phone)(summer), 120, "a PC that can't say: the phone's");
  assert.equal(pcClock(null, phone)(summer), 120);
});

// ---- Words for times ----

test('times read as a clock shows them', () => {
  assert.equal(timeText(0), '00:00');
  assert.equal(timeText(435), '07:15');
  assert.equal(timeText(1439), '23:59');
  assert.equal(clockText(MON + 23 * H + 54 * 60 + 59, UTC), '23:54');
  assert.equal(clockText(MON + 23.5 * H, () => 60), '00:30');
});

test('what is left is said in hours and minutes, and never less than one minute', () => {
  const said = [[1, '1 min'], [60, '1 min'], [61, '2 min'], [24 * 60, '24 min'], [H, '1 h'], [H + 1, '1 h 1 min'], [2 * H, '2 h'], [23.5 * H, '23 h 30 min']];
  for (const [seconds, text] of said) assert.equal(leftText(seconds), text);
});

// ---- What a tap changes ----

test('a sleep in a while counts from the tap', () => {
  assert.equal(onceIn(30, MON), MON + 1800);
  assert.equal(onceIn(7, MON), MON + 420);
  assert.equal(onceIn(1, MON), MON + 90, 'the soonest the PC takes, with time for the way there');
  assert.equal(onceIn(MOST_MINUTES, MON), MON + DAY - 60, 'the longest it takes');
});

test('any whole number of minutes can be typed, from 1 to a day', () => {
  for (const [text, minutes] of [['1', 1], ['7', 7], ['07', 7], ['45', 45], ['1439', 1439]]) assert.equal(typedMinutes(text), minutes, text);
  for (const text of ['', '0', '000', '1440', '9999', '12345', '-5', '1.5', ' 5', '5 min', null, undefined]) {
    assert.equal(typedMinutes(text), null, String(text));
  }
});

test('+15 min moves the sleep on, and never past what the PC takes', () => {
  assert.equal(oncePlus(MON + 1800, MON), MON + 2700);
  assert.equal(oncePlus(MON - 60, MON), MON + 900, 'one that waits: from now');
  assert.ok(oncePlus(MON + DAY - 300, MON) <= MON + DAY - 30, 'the PC takes at most 24 hours');
});

test('a time picked for the sleep once is its next moment, near enough and far enough for the PC', () => {
  assert.equal(onceAt(23 * 60 + 54, MON + 23 * H, UTC), MON + 23 * H + 54 * 60);
  assert.equal(onceAt(30, MON + 23 * H, UTC), MON + DAY + 30 * 60, 'after midnight');
  const now = MON + 23 * H + 20;
  for (const minutes of [23 * 60, 23 * 60 + 1]) {
    const once = onceAt(minutes, now, UTC);
    assert.ok(once >= now + 75 && once <= now + 120, `the soonest the PC takes, not ${once - now} s`);
  }
  assert.equal(onceAt(22 * 60 + 59, now, UTC), MON + DAY + 22 * H + 59 * 60, 'just over: tomorrow');
  // The night the clock goes back a day has 25 hours, and the PC takes a time up to 24 ahead. One
  // that is further is no time at all, not another one than was picked.
  const before = at(2026, 10, 24, 8);
  assert.equal(onceAt(9 * 60 + 55, before, CET), null);
  assert.equal(onceAt(8 * 60 + 55, before, CET), at(2026, 10, 25, 7, 55));
});

test('a switch turns a rule on and off, and on with no days means every day', () => {
  assert.deepEqual(flipRule(rule(false, 480, 31)), rule(true, 480, 31));
  assert.deepEqual(flipRule(rule(true, 480, 31)), rule(false, 480, 31));
  assert.deepEqual(flipRule(rule(false, 480, 0)), rule(true, 480, EVERY_DAY));
});

test('a day goes on and off, Monday the lowest, and without its last day the rule is off', () => {
  assert.deepEqual(flipDay(rule(true, 480, 31), 5), rule(true, 480, 63));
  assert.deepEqual(flipDay(rule(true, 480, 31), 0), rule(true, 480, 30));
  assert.deepEqual(flipDay(rule(true, 480, 64), 6), rule(false, 480, 0));
  assert.deepEqual(flipDay(rule(false, 480, 0), 6), rule(false, 480, 64), 'a day alone switches nothing on');
});

test("a time from the phone's clock is taken as minutes, and an empty one changes nothing", () => {
  assert.deepEqual(setTime(rule(true, 480, 31), '07:15'), rule(true, 435, 31));
  assert.deepEqual(setTime(rule(false, 480), '00:00'), rule(false, 0));
  for (const text of ['', '7:15', '24:00', '07:60', '07:15:10', null, undefined]) {
    assert.deepEqual(setTime(rule(true, 480), text), rule(true, 480), String(text));
  }
});

test('two sets of times are the same by what they hold', () => {
  assert.equal(sameTimes(times(), times()), true);
  assert.equal(sameTimes(times(), JSON.parse('{"wake":{"days":127,"at":480,"on":false},"sleep":{"at":1410,"days":127,"on":false},"once":null}')), true);
  for (const other of [times({ once: 1 }), times({ sleep: rule(true, 1410) }), times({ wake: rule(false, 481) }), times({ wake: rule(false, 480, 1) })]) {
    assert.equal(sameTimes(times(), other), false);
  }
});

test('with nothing known the sheet has the times the helper starts with, all off', () => {
  assert.deepEqual(NO_TIMES, times());
  assert.match(rustTimer(), /sleep: Rule \{ on: false, at: 23 \* 60 \+ 30, days: EVERY_DAY \},\s+wake: Rule \{ on: false, at: 8 \* 60, days: EVERY_DAY \}/);
});
const rustTimer = () => readFileSync(new URL('../../wake/screen/src/timer.rs', import.meta.url), 'utf8');

// ---- The pill ----

const kept = (over = {}, more = {}) => ({ p: 'rws-one', n: 1, t: MON, zone: 0, waits: false, times: times(over), ...more });

test('the pill says "Timer" while nothing is ahead', () => {
  const quiet = { next: null, label: 'Timer', says: 'Timer' };
  assert.deepEqual(pillView(null, MON, UTC), quiet);
  assert.deepEqual(pillView(kept(), MON, UTC), quiet);
  assert.deepEqual(pillView(kept({ once: MON - 1 }), MON, UTC), quiet, 'a sleep once that is over');
});

test('the pill tells the nearest time, and which kind it is', () => {
  const both = { sleep: rule(true, 1410), wake: rule(true, 435) };
  assert.deepEqual(pillView(kept(both), MON + 12 * H, UTC), { next: 'sleep', label: '23:30', says: 'Timer. Sleeps at 23:30' });
  assert.deepEqual(pillView(kept(both), MON + 23.6 * H, UTC), { next: 'wake', label: '07:15', says: 'Timer. Wakes at 07:15' });
  const once = pillView(kept({ ...both, once: MON + 13 * H }), MON + 12 * H, UTC);
  assert.deepEqual(once, { next: 'sleep', label: '13:00', says: 'Timer. Sleeps at 13:00' });
});

test('a time a day or more ahead carries its day, so it is not read as the next morning', () => {
  const pill = pillView(kept({ wake: rule(true, 435, 1) }), MON + 9 * H, UTC);
  assert.deepEqual(pill, { next: 'wake', label: 'Mon 07:15', says: 'Timer. Wakes on Monday at 07:15' });
});
