// RigWake Timer: the times the PC sleeps and wakes at, as the phone reads, shows and changes them.
// Pure functions: no page, no network, no storage. The PC keeps the times and works by its own
// clock (the helper's timer.rs); the phone asks for them, shows them, and sends a changed set whole.
// Moments are unix seconds. A time of day is minutes after midnight on the PC's clock, and days are
// one bit each, Monday the lowest.
// Tested with `node --test tests/wake/timer.test.mjs`.

const DAY_S = 86_400;
const DAY_MINUTES = 1_440;
/** All seven days. */
export const EVERY_DAY = 127;
export const DAY_NAMES = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];

/** Nothing set: what the helper starts with. The two times of day are only a start to pick from. */
export const NO_TIMES = Object.freeze({
  once: null,
  sleep: Object.freeze({ on: false, at: 23 * 60 + 30, days: EVERY_DAY }),
  wake: Object.freeze({ on: false, at: 8 * 60, days: EVERY_DAY }),
});

// ---- Reading ----------------------------------------------------------------

/** True for an object whose field names are exactly `names`. */
function hasExactly(value, names) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return false;
  return Object.keys(value).length === names.length && names.every((name) => Object.hasOwn(value, name));
}

function readJson(text) {
  try {
    return typeof text === 'string' ? JSON.parse(text) : null;
  } catch {
    return null;
  }
}

const isWhole = (n, most = Number.MAX_SAFE_INTEGER) => Number.isSafeInteger(n) && n >= 0 && n <= most;
const isMoment = (n) => n === null || isWhole(n);
/** A zone: whole minutes ahead of UTC, or null when Windows can't say. */
const isZone = (n) => n === null || (Number.isSafeInteger(n) && Math.abs(n) <= DAY_MINUTES);
const isRule = (rule) => hasExactly(rule, ['on', 'at', 'days']) &&
  typeof rule.on === 'boolean' && isWhole(rule.at, DAY_MINUTES - 1) && isWhole(rule.days, EVERY_DAY);

const ruleOf = ({ on, at, days }) => ({ on, at, days });
/** The three fields of the times from an object that has them, or null. */
function timesOf(from) {
  if (!isMoment(from.once) || !isRule(from.sleep) || !isRule(from.wake)) return null;
  return { once: from.once, sleep: ruleOf(from.sleep), wake: ruleOf(from.wake) };
}

// ---- The messages -----------------------------------------------------------
// Each has exactly its fields. They go sealed like the Screen page's (screen-logic.js).

export const askText = (sid, t) => JSON.stringify({ y: 'timer_ask', sid, t });
/** The whole set of times, never a part, and `n`, the count of the times it was built on. */
export const setText = (sid, t, n, times) => JSON.stringify({ y: 'timer_set', sid, t, n, ...timesOf(times) });

const ANSWER = ['y', 'sid', 't', 'n', 'once', 'sleep', 'wake', 'next_sleep', 'next_wake', 'zone'];

/** The PC's answer to both, already opened, or null. `t` is the PC's clock as it answered. */
export function parseAnswer(plain) {
  const m = readJson(plain);
  if (!hasExactly(m, ANSWER) || m.y !== 'timer') return null;
  if (typeof m.sid !== 'string' || !/^[0-9a-f]{16}$/.test(m.sid) || !isWhole(m.t) || !isWhole(m.n)) return null;
  const times = timesOf(m);
  if (!times || !isMoment(m.next_sleep) || !isMoment(m.next_wake) || !isZone(m.zone)) return null;
  return { sid: m.sid, t: m.t, n: m.n, times, nextSleep: m.next_sleep, nextWake: m.next_wake, zone: m.zone };
}

// ---- What the phone keeps ---------------------------------------------------
// The last times the PC confirmed: { p, n, t, zone, waits, times }. `p` marks the pairing they came
// over, `t` is the PC's clock then. `waits`: a sleep was due and waited; true of that moment only.

const KEPT = ['v', 'p', 'n', 't', 'zone', 'once', 'sleep', 'wake'];

export const keptText = ({ p, n, t, zone, times }) => JSON.stringify({ v: 1, p, n, t, zone, ...timesOf(times) });

export function readKept(text) {
  const m = readJson(text);
  if (!hasExactly(m, KEPT) || m.v !== 1 || typeof m.p !== 'string') return null;
  if (!isWhole(m.n) || !isWhole(m.t) || !isZone(m.zone)) return null;
  const times = timesOf(m);
  return times && { p: m.p, n: m.n, t: m.t, zone: m.zone, waits: false, times };
}

// ---- The PC's clock ---------------------------------------------------------

/** The phone's own clock: how many minutes it is ahead of UTC at a moment. */
export const phoneClock = (s) => -new Date(s * 1000).getTimezoneOffset();

/**
 * The PC's clock, as minutes ahead of UTC at a moment. The PC says only its zone of now. While the
 * phone's clock agrees with it, the phone's is used, which knows the changes to come.
 */
export function pcClock(kept, phone) {
  const zone = kept?.zone ?? null;
  return zone === null || zone === phone(kept.t) ? phone : () => zone;
}

const dayAt = (s, clock) => Math.floor((s + clock(s) * 60) / DAY_S);
/** Monday 0. 1 January 1970 was a Thursday. */
const weekday = (day) => (((day + 3) % 7) + 7) % 7;

/**
 * The one moment the clock shows `at` on `day`, as the helper's `moment` finds it: the first of the
 * two where a time comes twice, and where the clock skips it, the moment it would have been.
 */
function momentOf(day, at, clock) {
  const shown = day * DAY_S + at * 60;
  const before = clock(shown - DAY_S);
  const fits = [before, clock(shown + DAY_S)].find((ahead) => clock(shown - ahead * 60) === ahead);
  return shown - (fits ?? before) * 60;
}

/** The first moment after `after` at which a rule comes due, or null. */
export function nextOf(rule, after, clock) {
  if (!rule.on) return null;
  const today = dayAt(after, clock);
  // The same day a week on is looked at too: today's time may be over.
  for (let day = today; day <= today + 7; day++) {
    if (!(rule.days & (1 << weekday(day)))) continue;
    const s = momentOf(day, rule.at, clock);
    if (s > after) return s;
  }
  return null;
}

// ---- Words for times --------------------------------------------------------

const two = (n) => String(n).padStart(2, '0');
export const timeText = (at) => `${two(Math.floor(at / 60))}:${two(at % 60)}`;
export const clockText = (s, clock) => timeText(Math.floor(((((s + clock(s) * 60) % DAY_S) + DAY_S) % DAY_S) / 60));

/** "24 min", "1 h", "1 h 30 min": rounded up, so it never says 0. */
export function leftText(seconds) {
  const minutes = Math.max(1, Math.ceil(seconds / 60));
  const hours = Math.floor(minutes / 60);
  return [hours && `${hours} h`, minutes % 60 && `${minutes % 60} min`].filter(Boolean).join(' ');
}

// ---- What a tap changes -----------------------------------------------------

/** The PC takes a sleep once from 1 minute to 24 hours ahead. These leave time for the way there. */
const ONCE_LEAST_S = 90;
const ONCE_MOST_S = DAY_S - 60;
const inReach = (s, nowS) => Math.min(Math.max(s, nowS + ONCE_LEAST_S), nowS + ONCE_MOST_S);

/** The most minutes that can be typed for a sleep once. */
export const MOST_MINUTES = Math.floor(ONCE_MOST_S / 60);
/** One minute is too near for the PC once the message has travelled: it gets the soonest the PC takes. */
export const onceIn = (minutes, nowS) => inReach(nowS + minutes * 60, nowS);
/** Typed minutes as a number, 1 to MOST_MINUTES, or null. */
export function typedMinutes(text) {
  const minutes = /^\d{1,4}$/.test(text ?? '') ? Number(text) : 0;
  return minutes >= 1 && minutes <= MOST_MINUTES ? minutes : null;
}
/** A quarter of an hour later. One that is over and waits counts from now. */
export const oncePlus = (once, nowS) => inReach(Math.max(once, nowS) + 15 * 60, nowS);

/**
 * The next moment the PC's clock shows `at`. This minute, or one too near for the PC: the soonest it
 * takes. Null: too far for it, as a few times are on the day of 25 hours.
 */
export function onceAt(at, nowS, clock) {
  const minute = nowS - (nowS % 60);
  const next = nextOf({ on: true, at, days: EVERY_DAY }, minute - 1, clock);
  return next > nowS + ONCE_MOST_S ? null : inReach(next, nowS);
}

/** The switch. A rule that goes on with no days gets all of them: without one it would do nothing. */
export const flipRule = (rule) => ({ ...rule, on: !rule.on, days: !rule.on && rule.days === 0 ? EVERY_DAY : rule.days });

/** One day (Monday 0) on or off. Without its last day the rule is off. */
export function flipDay(rule, day) {
  const days = rule.days ^ (1 << day);
  return { ...rule, on: rule.on && days !== 0, days };
}

/** "07:15" as minutes after midnight, or null. */
export function minutesOf(text) {
  const match = (text ?? '').match(/^([01]\d|2[0-3]):([0-5]\d)$/);
  return match ? Number(match[1]) * 60 + Number(match[2]) : null;
}

/** A rule at the time a time input gives, "HH:MM". An empty one changes nothing. */
export function setTime(rule, text) {
  const at = minutesOf(text);
  return at === null ? rule : { ...rule, at };
}

const sameRule = (a, b) => a.on === b.on && a.at === b.at && a.days === b.days;
export const sameTimes = (a, b) => a.once === b.once && sameRule(a.sleep, b.sleep) && sameRule(a.wake, b.wake);

// ---- The pill ---------------------------------------------------------------

/**
 * What the pill on the wake screen shows, from the last confirmed times alone:
 * { next: 'sleep', 'wake' or null, label, says }.
 */
export function pillView(kept, nowS, phone) {
  const quiet = { next: null, label: 'Timer', says: 'Timer' };
  if (!kept) return quiet;
  const clock = pcClock(kept, phone);
  const { once, sleep, wake } = kept.times;
  const ahead = [['sleep', once], ['sleep', nextOf(sleep, nowS, clock)], ['wake', nextOf(wake, nowS, clock)]]
    .filter(([, s]) => s !== null && s > nowS)
    .sort((a, b) => a[1] - b[1]);
  if (ahead.length === 0) return quiet;
  const [next, s] = ahead[0];
  const time = clockText(s, clock);
  // Without its day a time on Monday would read as tomorrow morning.
  const day = s - nowS >= DAY_S ? DAY_NAMES[weekday(dayAt(s, clock))] : '';
  return {
    next,
    label: day ? `${day.slice(0, 3)} ${time}` : time,
    says: `Timer. ${next === 'sleep' ? 'Sleeps' : 'Wakes'} ${day ? `on ${day} ` : ''}at ${time}`,
  };
}

// ---- The sheet's steps ------------------------------------------------------
//
//   idle      nothing under way
//   asking    asked as the sheet opened: no tap is taken yet
//   ready     the PC has answered: taps are taken
//   sending   a change is on its way: taps are taken, and go out after it
//   checking  it had no answer: the PC is asked what it has, and no tap is taken
//   stuck     no way through: `trouble` says why, and the last confirmed times show

/** A change goes out this long after the last tap. */
export const SETTLE_MS = 1_200;
/** The PC gets this long to answer. */
export const ANSWER_MS = 8_000;
/** This long after the PC came on, RigWake Screen may still be starting there. */
const START_MS = 60_000;

/** The wake screen's states in which the PC can't hear the phone. In any other but 'on' it isn't known. */
const DEAF = ['asleep', 'off', 'sending', 'starting', 'stopping', 'offline'];

/** `kept`: the last confirmed times, as readKept gives them, or null. */
export function initialTimer(kept) {
  return {
    open: false,
    away: false, // The app is in the background.
    pc: 'checking', // The wake screen's state.
    cameOn: null, // When the PC was seen to come on, in ms, until it has answered or been asked twice.
    paired: null, // Whether the phone is paired with RigWake Screen. null: not read yet. 'unread': it couldn't be read.
    mark: null, // The pairing's mark, for what is kept.
    kept,
    times: kept?.times ?? NO_TIMES, // What the sheet shows.
    step: 'idle',
    since: 0, // When the step's message was asked for, in ms.
    editedAt: null, // The last tap that has not gone out yet, in ms.
    sent: null, // The times under way.
    trouble: null,
    unsent: false, // With a trouble of 'cap', 'daily' or 'rate': it held a change back, not a question.
    told: false, // Told to ask a PC that isn't known to be on.
    unsure: false, // The last change ended with no yes from the PC: the pill's mark.
    missed: null, // The times of that change, until the sheet has told what became of it.
  };
}

/** A change is on its way, or not known to have arrived: its answer is wanted also with the sheet closed. */
export const busy = (m) => m.step === 'sending' || m.step === 'checking';

const back = (m, over = {}) => ({ ...m, times: m.kept?.times ?? NO_TIMES, editedAt: null, sent: null, ...over });
const still = (model) => ({ model, send: null });

/** Asks the PC for its times, if the sheet is open and nothing stands in the way. */
function begin(m, at) {
  if (!m.open || m.paired !== true || m.step !== 'idle' || !(m.pc === 'on' || m.told)) return still(m);
  return { model: { ...m, step: 'asking', since: at }, send: { y: 'ask' } };
}

/** Sends the changed times now, if there are any and nothing else is on its way. */
function flush(m, at) {
  if (m.step !== 'ready' || m.editedAt === null) return still(m);
  return { model: { ...m, step: 'sending', since: at, editedAt: null, sent: m.times }, send: { y: 'set', n: m.kept.n, times: m.times } };
}

const check = (m, at) => ({ model: { ...m, step: 'checking', since: at }, send: { y: 'ask' } });

/** No way through. A change that was under way has had no yes, so the sheet goes back to the last confirmed times. */
const stuck = (m, trouble) => still(back(m, {
  step: m.open ? 'stuck' : 'idle', trouble, unsent: false, unsure: m.unsure || busy(m), missed: busy(m) ? m.times : m.missed,
}));

/** The change never left the phone. Told at once if someone looks, otherwise with the next answer. */
function heldBack(m, trouble) {
  const { model } = stuck(m, trouble);
  return still(m.open && !m.away ? { ...model, unsent: true, missed: null } : model);
}

/** Whether the PC's times, as of `t`, hold a change. A sleep once that is over by then says neither yes nor no. */
const holds = (times, change, t) =>
  sameTimes(times, change.once !== null && change.once <= t ? { ...change, once: times.once } : change);

function answered(from, message, at) {
  const m = { ...from, cameOn: null }; // RigWake Screen runs there now.
  const asked = m.step === 'asking';
  if (!asked && !busy(m)) return still(from);
  const { n, t, times, nextSleep, zone } = message;
  const kept = { p: m.mark, n, t, zone, waits: nextSleep !== null && nextSleep <= t, times };
  const step = m.open ? 'ready' : 'idle';
  const seen = m.open && !m.away;
  const change = asked ? m.missed : m.sent;
  if (change !== null && !holds(times, change, t)) {
    // With nobody looking it stays missed, and is told with the next answer.
    const missed = asked ? m.missed : m.times;
    return still(back({ ...m, kept }, { step, trouble: 'refused', unsure: !asked || !seen, missed: seen ? null : missed }));
  }
  const settled = { ...m, kept, unsure: false, missed: null };
  if (m.editedAt === null) return still(back(settled, { step, trouble: null }));
  // Taps made meanwhile are on the new count now. With nobody looking they go out at once.
  const next = { ...settled, step: 'ready', sent: null };
  return seen ? still(next) : flush(next, at);
}

/**
 * One happening: the model after it, and the message to send, if there is one: { y: 'ask' } or
 * { y: 'set', n, times }. Each has `at`, in ms.
 *
 *   pc { state }            the wake screen's state
 *   open, close             the sheet
 *   paired { mark, unread } the pairing as it was read: its mark, or null for none. unread: it could not be read
 *   retry                   the note's button
 *   edit { times }          a tap changed the times
 *   answer { message }      the PC's answer to a message of this model's
 *   unsent { why }          the message did not go out: 'cap', 'daily', 'rate' or 'publish'
 *   hide, back              the app goes to the background and comes back
 *   tick                    time went by
 */
export function stepTimer(m, ev) {
  switch (ev.type) {
    case 'pc': {
      if (ev.state === m.pc) return still(m);
      const next = { ...m, pc: ev.state, cameOn: ev.state === 'on' && DEAF.includes(m.pc) ? ev.at : m.cameOn };
      if (DEAF.includes(ev.state) && !busy(m)) {
        const lost = m.editedAt === null ? {} : { unsure: true, missed: m.times };
        return still(back(next, { step: 'idle', trouble: null, told: false, ...lost }));
      }
      return begin(next, ev.at);
    }
    case 'open': {
      const next = { ...m, open: true, trouble: null, told: false, unsure: false };
      return still(busy(m) ? next : back(next, { step: 'idle', paired: null }));
    }
    case 'paired': {
      // Unread is not unpaired: what the phone keeps stands, and it may be read at the next try.
      if (ev.unread) return still({ ...m, paired: 'unread' });
      const next = { ...m, paired: ev.mark !== null, mark: ev.mark };
      const foreign = m.kept !== null && m.kept.p !== ev.mark;
      if (foreign) return begin(back({ ...next, kept: null }, { step: 'idle', missed: null }), ev.at);
      return begin(next, ev.at);
    }
    case 'retry':
      return still(back(m, { step: 'idle', paired: null, trouble: null, told: true }));
    case 'edit': {
      if (!m.open || (m.step !== 'ready' && m.step !== 'sending')) return still(m);
      const same = sameTimes(ev.times, m.step === 'ready' ? m.kept.times : m.sent);
      return still({ ...m, times: ev.times, editedAt: same ? null : ev.at, trouble: null, missed: null });
    }
    case 'answer':
      return answered(m, ev.message, ev.at);
    case 'unsent':
      if (m.step === 'asking') return stuck(m, ev.why === 'publish' ? 'offline' : ev.why);
      // It may have gone out all the same, so the PC is asked. The others are certain: nothing went.
      if (m.step === 'sending') return ev.why === 'publish' ? check(m, ev.at) : heldBack(m, ev.why);
      return m.step === 'checking' ? stuck(m, 'silent') : still(m);
    case 'close': {
      const { model, send } = flush({ ...m, open: false }, ev.at);
      return busy(model) ? { model, send } : still(back(model, { step: 'idle', trouble: null }));
    }
    case 'hide':
      return flush({ ...m, away: true }, ev.at);
    case 'back': {
      const here = { ...m, away: false };
      if (busy(m)) return check(here, ev.at);
      return still(m.open ? back(here, { step: 'idle', paired: null, trouble: null }) : here);
    }
    case 'tick': {
      if (m.step === 'ready') return m.editedAt !== null && ev.at - m.editedAt >= SETTLE_MS ? flush(m, ev.at) : still(m);
      if (ev.at - m.since < ANSWER_MS) return still(m);
      if (m.step === 'sending') return check(m, ev.at);
      if (m.step === 'asking' && m.cameOn !== null && m.since - m.cameOn < START_MS) {
        return { model: { ...m, cameOn: null, since: ev.at }, send: { y: 'ask' } };
      }
      return m.step === 'asking' || m.step === 'checking' ? stuck(m, 'silent') : still(m);
    }
    default:
      return still(m);
  }
}

// ---- What the sheet shows ---------------------------------------------------

const PC_LINES = {
  asleep: 'The PC is asleep. Wake it to change the timer.',
  off: 'The PC is off or asleep. Turn it on to change the timer.',
  sending: 'The PC is starting. The timer opens once it is on.',
  starting: 'The PC is starting. The timer opens once it is on.',
  stopping: 'The PC is turning off.',
  offline: 'No internet. Check your connection.',
  checking: 'Checking the PC…',
};

const NOT_SENT = 'The change was not sent.';
const TROUBLE = {
  offline: PC_LINES.offline,
  refused: "The PC didn't take the change. These are its times.",
};

const line = (text, act = null, label = '') => ({ text, act, label });
const again = (text) => line(text, 'retry', 'Try again');

/** The one line above the times, or null: { text, act, label }. `act` is its button's: 'pair', 'retry' or null. */
function noteOf(m, phoneAgrees) {
  if (m.paired === 'unread') return again("The phone couldn't read its pairing.");
  if (m.paired === false) return line('The timer needs RigWake Screen on the PC.', 'pair', 'Pair');
  if (m.step === 'idle' && m.pc !== 'on') {
    return PC_LINES[m.pc] ? line(PC_LINES[m.pc]) : line("Can't tell if the PC is on.", 'retry', 'Ask it');
  }
  if (m.step === 'stuck') {
    const said = (...parts) => parts.filter(Boolean).join(' ');
    const lost = m.unsent && NOT_SENT;
    if (m.trouble === 'cap' || m.trouble === 'daily') return line(said('No more messages today.', lost));
    if (m.trouble === 'rate') return again(said('ntfy is limiting messages.', lost, 'Try again in a minute.'));
    if (m.trouble !== 'silent') return again(TROUBLE[m.trouble]);
    if (m.unsure) return again('No answer from the PC. These are the last times it confirmed.');
    return again(m.pc === 'on' ? "RigWake Screen didn't answer. It may need an update." : 'No answer. The PC may be off or asleep.');
  }
  if (m.trouble === 'refused') return line(TROUBLE.refused);
  if (m.kept?.waits && m.step === 'ready') return line('The sleep waits until the screen session is over.');
  return phoneAgrees ? null : line("Times are the PC's clock.");
}

/** The sheet's light: 'sending' while something is on its way, 'kept', 'failed', or null. */
function syncOf(m) {
  if (m.step === 'asking' || busy(m) || m.editedAt !== null) return 'sending';
  if (m.step === 'idle') return null;
  return m.step === 'stuck' || m.trouble ? 'failed' : 'kept';
}

const NOTHING_ONCE = { running: false, label: 'Sleep in', time: null, says: '' };

function onceView(m, nowS, clock) {
  const { once } = m.times;
  const waits = once !== null && once <= nowS && Boolean(m.kept?.waits) && once === m.kept.times.once;
  if (once === null || (once <= nowS && !waits)) return NOTHING_ONCE;
  const time = clockText(once, clock);
  return { running: true, label: waits ? 'Sleep waits' : `Sleeps in ${leftText(once - nowS)}`, time, says: `Sleeps at ${time}. Change the time.` };
}

function ruleView(rule, word) {
  const time = timeText(rule.at);
  return { on: rule.on, time, days: DAY_NAMES.map((_, day) => Boolean(rule.days & (1 << day))), says: `${word} at ${time}. Change the time.` };
}

/** All the sheet shows: { locked, sync, note, once, sleep, wake }. `phone` is the phone's clock (phoneClock). */
export function sheetView(m, nowS, phone) {
  const zone = m.kept?.zone ?? null;
  return {
    locked: m.step !== 'ready' && m.step !== 'sending',
    sync: syncOf(m),
    note: noteOf(m, zone === null || zone === phone(m.kept.t)),
    once: onceView(m, nowS, pcClock(m.kept, phone)),
    sleep: ruleView(m.times.sleep, 'Sleep'),
    wake: ruleView(m.times.wake, 'Wake'),
  };
}
