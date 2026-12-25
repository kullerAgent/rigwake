// The screen page's view logic, wake/app/screen-view.js: the view reducer, which state wins,
// and the wording, checked against the spec's own text; then the page's waits and the return
// from the background, walked on a fake clock; then zoom, pan and the pointer's place; then
// the delay figure, the stats maths and the pill's text.
// Run alone: node --test tests/wake/screen-view.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { designWords } from './design-words.mjs';
import {
  initialModel, reduce, screenOf, OUTCOMES, linkReport, whyOfBye, whyOfNo, STALL_MS, QUIET_MS,
  STREAM_WAIT_MS, REPLY_WAIT_MS, LINK_WAIT_MS, FIRST_WAIT_MS, PICTURE_WAIT_MS, SILENCE_MS, AWAY_MS,
  expired, onReturn,
  ZOOM_MIN, ZOOM_MAX, ZOOM_TAP, UNZOOMED, fitBox, clampView, zoomAt, panBy, doubleTap, pointerBox,
  toDesktop, toView, wirePlace, EDGE_PX, GLIDE_OVER_PX, areaOf, follow, reframe,
  CTL_NOTES, CTL_WORDS, NOTE_MS, LONG_NOTE_MS, noKeyNote, whyOfCtlNo, whyOfControlOff, noteOfRefusal,
  CTL_WAIT_MS, CTL_FRESH_MS, controlOf, accepts, controlExpired, backOf, CTL_PLAIN, LEAD_MS, leads, POINTER_LEAST,
  EXCHANGES, exchange, keepExchange, bestExchange, frameDelayMs, keepSample, medianDelay, rates, pillText, sheetRows,
  TAP_SAMPLES, TAP_WINDOW_MS, tapDelayMs, stampsApartMs,
} from '../../wake/app/screen-view.js';
// Build step 4's new names are read off the whole module at the bond's section, so a name that
// isn't there fails its own tests and no other.
import * as view from '../../wake/app/screen-view.js';
import { INP_REASONS, reasonOf } from '../../wake/app/screen-input.js';

/**
 * The spec's own words, from design-words.md, without their code marks, so a quoted wording can be
 * looked up as it is written.
 */
const SPEC = designWords('Stage 1').replaceAll('`', '');
/** The stage 2 design, read the same way: the bond's endings have their words there. */
const SPEC2 = designWords('Stage 2').replaceAll('`', '');
/**
 * Stage 3: the away design, and its build step 2's plan, which words the page's away texts in
 * quotes (its Part P1). Read the same way.
 */
const SPEC3 = designWords('Stage 3').replaceAll('`', '');
const PLAN3 = designWords('Stage 3, step 2').replaceAll('`', '');
const specSays = (words) => [SPEC, SPEC2, SPEC3, PLAN3].some((text) => text.includes(`"${words}"`));

// ---- Models to test with ----------------------------------------------------

/** Frozen all the way down: a reducer that writes to the model it was given throws. */
function frozen(model) {
  if (model.end) Object.freeze(model.end);
  return Object.freeze(model);
}
/** Feeds events to the reducer, freezing every model on the way. */
const run = (model, ...events) => events.reduce((m, ev) => frozen(reduce(m, ev)), frozen(model));
/** Checks the named fields only. */
function has(model, fields) {
  for (const [name, value] of Object.entries(fields)) assert.deepEqual(model[name], value, name);
}

/**
 * Every session field at its start value. And `bond`, the one field kept beside them, as a
 * bonded record has it: stage 1's models are bonded ones.
 */
const SESSION_START = {
  bond: 'done',
  phase: 'idle', step: null, since: 0, helper: null, awaitingFirst: false, firstFrame: false,
  resuming: false, hidden: false, linkedAt: 0, heardAt: 0, frameAt: 0, liveAt: 0, visibleAt: 0,
  pictureAt: 0, hiddenWall: 0, end: null,
  can: 'unknown', allow: false, control: 'off', ctlStep: null, ctlSince: 0, granted: false, inpOpen: false, grantNo: 0,
  epoch: 0, unanswered: false, blockedUntil: 0, mode: 'pad', leadAt: 0, ctlNote: null, lockedOut: false,
  typing: 'live', mods: '----', modAt: 0, keyboard: false, more: false, quick: false, heldAway: false,
  stopKey: '', outOfReach: false, desk: '',
  bondStep: null, code: '',
  fallBack: 'none',
  // Stage 3, build step 2: the away session, its code and its pass.
  away: false, codeDone: false, passTry: false, codeLock: 0, wrongCode: false,
  // Part P2: the try of an automatic new session, and the away mode the helper said.
  retry: 0, awayMode: '',
  // Unlock from the phone: the helper knows lock_open, and where a tap on Unlock is.
  canUnlock: false, unlock: 'idle', unlockAt: 0,
  // The lock at the end of an away session, on until the helper says off.
  // And when the line that says so ends: null while its 6 s don't run. A try that began on a hidden
  // page is unseen until the page is back.
  endLock: true, endLockUntil: null, unseen: false,
};

const T = 100_000; // the tap, on the page's steady clock
const L = T + 1500; // the link came up
const F = L + 50; // the first frame
const W = 1_765_000_000_000; // a wall clock time

const unpaired = () => frozen(initialModel(false));
const idle = () => frozen(initialModel(true));
const askingStream = () => run(idle(), { type: 'asked', at: T });
const askingStart = () => run(askingStream(), { type: 'stream_open', at: T + 200 });
const askingReply = () => run(askingStart(), { type: 'start_sent', at: T + 300 });
const linkingAnswer = () => run(askingReply(), { type: 'offer', at: T + 900 });
const linkingLink = () => run(linkingAnswer(), { type: 'answer_sent', at: T + 1200 });
const up = () => run(linkingLink(), { type: 'linked', at: L });
const live = () => run(up(), { type: 'state', s: 'live', at: L + 10 }, { type: 'frame', at: F });
const over = () => run(askingStream(), { type: 'end', why: 'stream' });

const PLACES = {
  'not paired': unpaired, idle, 'asking/stream': askingStream, 'asking/start': askingStart,
  'asking/reply': askingReply, 'linking/answer': linkingAnswer, 'linking/link': linkingLink, up, over,
};
const IN_SESSION = ['asking/stream', 'asking/start', 'asking/reply', 'linking/answer', 'linking/link', 'up'];

/** What screenOf returns, with everything not named at its plain value. */
const shows = (name, text, more = {}) => ({
  name, text, detail: '', button: null, scan: false, wake: false, picture: false, dim: false, close: false, ...CTL_PLAIN, ...more,
});

// ---- The model and its start ------------------------------------------------

test('initial_model_has_every_field', () => {
  assert.deepEqual(initialModel(true), { paired: true, ...SESSION_START, misses: 0 });
  assert.deepEqual(initialModel(false), { paired: false, ...SESSION_START, misses: 0 });
  // Two calls share nothing.
  assert.notEqual(initialModel(true), initialModel(true));
});

test('not_paired_and_ready_screens', () => {
  assert.deepEqual(
    screenOf(unpaired(), 0),
    shows('unpaired', "Pair this phone with your PC's screen", { detail: 'RigWake Setup → Screen → Pair screen…', button: 'scan' }),
  );
  assert.deepEqual(screenOf(idle(), 0), shows('ready', '', { button: 'view' }));
});

test('paired_gives_a_ready_page_from_anywhere', () => {
  for (const [name, place] of Object.entries(PLACES)) {
    assert.deepEqual(reduce(place(), { type: 'paired' }), initialModel(true), name);
  }
  // It also forgets the count of unanswered starts: a new pairing starts clean.
  const missed = run(askingReply(), { type: 'end', why: 'reply' });
  assert.equal(missed.misses, 1);
  assert.equal(reduce(missed, { type: 'paired' }).misses, 0);
});

// ---- The walk to a picture ---------------------------------------------------

test('a_session_walks_from_the_tap_to_the_picture', () => {
  let m = askingStream();
  assert.deepEqual(m, { paired: true, ...SESSION_START, phase: 'asking', step: 'stream', since: T, misses: 0 });
  assert.deepEqual(screenOf(m, T), shows('asking', 'Asking the PC…', { close: true }));

  m = run(m, { type: 'stream_open', at: T + 200 });
  has(m, { phase: 'asking', step: 'start' });
  m = run(m, { type: 'start_sent', at: T + 300 });
  has(m, { phase: 'asking', step: 'reply', since: T + 300 });
  assert.equal(screenOf(m, T + 300).name, 'asking');

  m = run(m, { type: 'offer', at: T + 900 });
  has(m, { phase: 'linking', step: 'answer' });
  assert.deepEqual(screenOf(m, T + 900), shows('linking', 'Linking…', { close: true }));
  m = run(m, { type: 'answer_sent', at: T + 1200 });
  has(m, { phase: 'linking', step: 'link', since: T + 1200 });
  assert.equal(screenOf(m, T + 1200).name, 'linking');

  m = run(m, { type: 'linked', at: L });
  has(m, {
    phase: 'up', step: null, awaitingFirst: true, firstFrame: false, helper: null,
    linkedAt: L, heardAt: L, visibleAt: L, pictureAt: L, frameAt: 0, liveAt: 0,
  });
  // Linked is not yet a picture: "Linking…" stays until the first frame is shown.
  assert.deepEqual(screenOf(m, L), shows('linking', 'Linking…', { close: true }));

  m = run(m, { type: 'state', s: 'live', at: L + 10 });
  has(m, { helper: 'live', liveAt: L + 10, awaitingFirst: true });
  assert.equal(screenOf(m, L + 10).name, 'linking');

  m = run(m, { type: 'frame', at: F });
  has(m, { firstFrame: true, awaitingFirst: false, resuming: false, frameAt: F, heardAt: F });
  assert.deepEqual(screenOf(m, F), shows('live', '', { picture: true, close: true }));
});

test('asked_starts_a_fresh_session_and_keeps_the_misses', () => {
  // A session that was up, hidden and then ended without an answer leaves many fields set.
  const used = run(live(), { type: 'hidden', wall: W }, { type: 'end', why: 'reply' });
  has(used, { phase: 'over', hidden: true, firstFrame: true, hiddenWall: W, misses: 1 });
  assert.deepEqual(
    reduce(used, { type: 'asked', at: T + 90_000 }),
    { paired: true, ...SESSION_START, phase: 'asking', step: 'stream', since: T + 90_000, misses: 1 },
  );
  // A page with no pairing has nothing to ask with.
  const lone = unpaired();
  assert.equal(reduce(lone, { type: 'asked', at: T }), lone);
});

test('linked_may_arrive_while_the_answer_is_still_being_published', () => {
  const m = run(linkingAnswer(), { type: 'linked', at: L });
  has(m, { phase: 'up', step: null, awaitingFirst: true, linkedAt: L, heardAt: L, visibleAt: L, pictureAt: L });
  assert.equal(screenOf(m, L).name, 'linking');
  // The publish call returns afterwards: nothing moves.
  assert.equal(reduce(m, { type: 'answer_sent', at: L + 40 }), m);
  // And the session goes on as any other.
  assert.equal(screenOf(run(m, { type: 'frame', at: L + 60 }), L + 60).name, 'live');
});

// ---- Events outside their phases --------------------------------------------

test('every_event_is_ignored_outside_its_phases', () => {
  const events = [
    [{ type: 'asked', at: T + 9000 }, ['idle', 'over']],
    [{ type: 'stream_open', at: T + 9000 }, ['asking/stream']],
    [{ type: 'start_sent', at: T + 9000 }, ['asking/start']],
    [{ type: 'no', r: 'error' }, ['asking/reply']],
    [{ type: 'offer', at: T + 9000 }, ['asking/reply']],
    [{ type: 'answer_sent', at: T + 9000 }, ['linking/answer']],
    [{ type: 'linked', at: T + 9000 }, ['linking/answer', 'linking/link']],
    [{ type: 'state', s: 'locked', at: T + 9000 }, ['up']],
    [{ type: 'frame', at: T + 9000 }, ['up']],
    [{ type: 'heard', at: T + 9000 }, ['up']],
    [{ type: 'hidden', wall: W }, IN_SESSION],
    [{ type: 'visible', at: T + 9000 }, IN_SESSION],
    [{ type: 'end', why: 'silence' }, IN_SESSION],
    [{ type: 'close' }, [...IN_SESSION, 'over']],
  ];
  for (const [ev, places] of events) {
    for (const [name, place] of Object.entries(PLACES)) {
      // A page can only come back if it was away; outside a session the hiding is itself ignored.
      const model = ev.type === 'visible' ? run(place(), { type: 'hidden', wall: W }) : place();
      const next = reduce(model, ev);
      if (places.includes(name)) assert.notDeepEqual(next, model, `${ev.type} in ${name}`);
      else assert.equal(next, model, `${ev.type} in ${name}`);
    }
  }
});

test('an_unknown_event_changes_nothing', () => {
  for (const [name, place] of Object.entries(PLACES)) {
    const model = place();
    for (const ev of [{ type: 'nonsense' }, { type: 'constructor' }, {}, { type: null }, null, undefined]) {
      assert.equal(reduce(model, ev), model, name);
    }
  }
});

test('an_event_without_its_time_changes_nothing', () => {
  // Every wait counts from a time an event brought. An event that brings none, or no number,
  // would switch its wait off without a word, so the reducer doesn't take it.
  const timed = [
    ['idle', 'asked'], ['asking/start', 'start_sent'], ['linking/answer', 'answer_sent'], ['linking/link', 'linked'],
    ['up', 'state'], ['up', 'frame'], ['up', 'heard'],
  ];
  for (const [name, type] of timed) {
    const model = PLACES[name]();
    for (const at of [undefined, null, Number.NaN, Infinity, '5']) {
      assert.equal(reduce(model, { type, s: 'live', at }), model, `${type} at ${at}`);
    }
    assert.notEqual(reduce(model, { type, s: 'live', at: T + 9000 }), model, type);
  }
  // The same for a return: the clocks it starts again need its time.
  const away = run(up(), { type: 'hidden', wall: W });
  assert.equal(reduce(away, { type: 'visible' }), away);
  assert.notEqual(reduce(away, { type: 'visible', at: T + 9000 }), away);
  // Hiding keeps no steady time, only the wall clock, and is taken whatever that says.
  assert.equal(reduce(up(), { type: 'hidden' }).hidden, true);
});

// ---- The PC's answer ---------------------------------------------------------

test('a_no_ends_with_the_reason_and_clears_the_misses', () => {
  const missed = run(askingReply(), { type: 'end', why: 'reply' }, { type: 'asked', at: T + 20_000 },
    { type: 'stream_open', at: T + 20_100 }, { type: 'start_sent', at: T + 20_200 });
  assert.equal(missed.misses, 1);
  const refused = run(missed, { type: 'no', r: 'no_encoder' });
  has(refused, { phase: 'over', misses: 0 });
  assert.deepEqual(refused.end, { why: 'no_encoder', ...OUTCOMES.no_encoder, scan: false });
  const failed = run(missed, { type: 'no', r: 'error' });
  assert.equal(failed.end.why, 'no_error');
  assert.equal(failed.misses, 0);
  // An offer is an answer too.
  assert.equal(run(missed, { type: 'offer', at: T + 20_500 }).misses, 0);
});

test('why_of_no', () => {
  assert.equal(whyOfNo('no_encoder'), 'no_encoder');
  for (const r of ['error', 'something_new', '', undefined, null, 7]) assert.equal(whyOfNo(r), 'no_error', String(r));
});

// ---- The helper's state, frames and silence ----------------------------------

test('a_state_other_than_live_ends_the_wait_for_a_first_frame', () => {
  for (const s of ['locked', 'secure', 'nosignal']) {
    const m = run(up(), { type: 'state', s, at: L + 10 });
    has(m, { helper: s, awaitingFirst: false, liveAt: 0, firstFrame: false });
  }
  has(run(up(), { type: 'state', s: 'live', at: L + 10 }), { helper: 'live', awaitingFirst: true, liveAt: L + 10 });
});

test('live_at_moves_only_when_the_state_changes_to_live', () => {
  let m = run(up(), { type: 'state', s: 'live', at: L + 10 });
  assert.equal(m.liveAt, L + 10); // from "not known yet"
  m = run(m, { type: 'state', s: 'live', at: L + 500 });
  assert.equal(m.liveAt, L + 10); // said again: no change
  m = run(m, { type: 'state', s: 'locked', at: L + 2000 });
  assert.equal(m.liveAt, L + 10);
  m = run(m, { type: 'state', s: 'live', at: L + 9000 });
  assert.equal(m.liveAt, L + 9000); // the unlock
  m = run(m, { type: 'state', s: 'nosignal', at: L + 9500 }, { type: 'state', s: 'live', at: L + 9900 });
  assert.equal(m.liveAt, L + 9900);
});

test('a_state_the_page_does_not_know_is_ignored', () => {
  const m = up();
  for (const s of ['asleep', '', undefined, null, 3]) assert.equal(reduce(m, { type: 'state', s, at: L + 10 }), m, String(s));
});

test('a_frame_counts_as_something_heard', () => {
  const m = run(up(), { type: 'state', s: 'locked', at: L + 10 }, { type: 'state', s: 'live', at: L + 4000 },
    { type: 'frame', at: L + 4100 });
  has(m, { firstFrame: true, awaitingFirst: false, frameAt: L + 4100, heardAt: L + 4100, liveAt: L + 4000 });
  assert.equal(screenOf(m, L + 4100).name, 'live');
});

test('heard_after_a_silence_starts_the_picture_wait_again', () => {
  const m = live(); // heardAt is F
  const soon = run(m, { type: 'heard', at: F + QUIET_MS - 1 });
  has(soon, { heardAt: F + QUIET_MS - 1, pictureAt: L }); // not a silence: the picture clock stays
  const late = run(m, { type: 'heard', at: F + QUIET_MS });
  has(late, { heardAt: F + QUIET_MS, pictureAt: F + QUIET_MS }); // back from a silence
  // A frame is the same, since it is heard too.
  has(run(m, { type: 'frame', at: F + 19_000 }), { heardAt: F + 19_000, pictureAt: F + 19_000, frameAt: F + 19_000 });
  // Heard changes nothing else.
  assert.deepEqual({ ...soon, heardAt: m.heardAt }, m);
});

// ---- Hidden and back ----------------------------------------------------------

test('hidden_and_visible_before_the_link_only_set_the_flag', () => {
  for (const place of [askingStream, askingStart, askingReply, linkingAnswer, linkingLink]) {
    const m = place();
    const away = run(m, { type: 'hidden', wall: W });
    assert.deepEqual(away, { ...m, hidden: true, hiddenWall: W });
    assert.deepEqual(run(away, { type: 'visible', at: T + 5000 }), { ...m, hiddenWall: W });
  }
});

test('a_return_while_up_starts_the_clocks_again_and_resumes', () => {
  const away = run(live(), { type: 'hidden', wall: W });
  has(away, { hidden: true, hiddenWall: W, resuming: false });
  const back = run(away, { type: 'visible', at: F + 30_000 });
  has(back, { hidden: false, resuming: true, visibleAt: F + 30_000, heardAt: F + 30_000, pictureAt: F + 30_000, frameAt: F });
  assert.deepEqual(screenOf(back, F + 30_000), shows('resuming', 'Resuming…', { picture: true, dim: true, close: true }));
  const again = run(back, { type: 'frame', at: F + 30_200 });
  has(again, { resuming: false, frameAt: F + 30_200 });
  assert.equal(screenOf(again, F + 30_200).name, 'live');
});

test('a_return_before_any_frame_has_nothing_to_resume', () => {
  const back = run(up(), { type: 'hidden', wall: W }, { type: 'visible', at: L + 3000 });
  has(back, { hidden: false, resuming: false, awaitingFirst: true, visibleAt: L + 3000, heardAt: L + 3000, pictureAt: L + 3000 });
  assert.equal(screenOf(back, L + 3000).name, 'linking');
});

test('hidden_twice_keeps_the_first_time_and_visible_needs_a_hidden_page', () => {
  const away = run(live(), { type: 'hidden', wall: W });
  assert.equal(reduce(away, { type: 'hidden', wall: W + 50_000 }), away);
  const here = live();
  assert.equal(reduce(here, { type: 'visible', at: F + 100 }), here);
});

// ---- Endings ------------------------------------------------------------------

/** kind, the words to the letter, the button. */
const WORDS = {
  offline: ['error', 'No internet.', 'try'],
  cap: ['error', 'No more screen sessions today. The wake button still works.', 'try'],
  daily: ['error', "The message service's daily limit is used up. Try again tomorrow.", 'try'],
  rate: ['error', 'Too many messages just now. Try again in a minute.', 'try'],
  stream: ['error', "Couldn't reach the message service. Check the internet connection.", 'try'],
  publish: ['error', "Couldn't reach the message service. Check the internet connection.", 'try'],
  reply: ['error', "No answer from the PC. It may be asleep, or the screen helper isn't running.", 'try'],
  no_encoder: ['error', "The PC can't start the picture: no supported graphics card encoder.", 'try'],
  no_error: ['error', 'The PC hit a problem starting the picture.', 'try'],
  too_large: ['error', "Couldn't start: this phone's reply is too large to send.", 'try'],
  link: ['error', "Couldn't link to the PC. Is the phone on the home Wi-Fi?", 'try'],
  first: ['error', 'Linked, but no picture arrived.', 'try'],
  picture: ['ended', 'The picture stopped.', 'again'],
  silence: ['ended', 'The link dropped.', 'again'],
  paused: ['ended', 'Paused too long.', 'again'],
  stopped: ['ended', 'Stopped at the PC.', 'again'],
  quit: ['ended', 'The screen helper was closed.', 'again'],
  replaced: ['ended', 'Viewing started somewhere else.', 'again'],
  pc_error: ['ended', 'The PC hit a problem with the picture.', 'again'],
  unpaired: ['ended', 'This phone is no longer paired', 'scan'],
  // Build step 4: the bond's endings, as OUTCOMES holds them. In a bond's own session the card's
  // button is Try again or Scan code, set when the session ends (see the bond's tests below).
  pairing_over: ['ended', 'Pairing ran out. Pair again at the PC.', 'again'],
  bond_old: ['ended', "The PC's screen helper is older than this app. Update it at the PC.", 'again'],
  bond_bonded: ['ended', 'This PC is already paired with a phone. Pair again at the PC.', 'again'],
  bond_again: ['ended', "Pairing wasn't finished. Try again.", 'again'],
  bond_locked: ['ended', 'Unlock the PC, then try again.', 'again'],
  bond_bad: ['ended', "The PC couldn't check this phone. Try again; if it repeats, pair again at the PC.", 'again'],
  bond_nohide: ['ended', "The PC couldn't show the code.", 'again'],
  bond_mismatch: ['ended', 'The PC said the codes differ. Pair again at the PC.', 'again'],
  bond_nobody: ['ended', 'Nobody confirmed at the PC. Try again.', 'again'],
  bond_error: ['ended', 'The PC hit a problem. Try again.', 'again'],
  bond_other: ['ended', "Something else answered in the PC's place. Pair again at the PC.", 'again'],
  bond_unfinished: ['ended', "Pairing wasn't finished on this phone. Pair again at the PC.", 'again'],
  bond_unsaved: ['ended', "Pairing couldn't be saved on this phone. Pair again at the PC.", 'again'],
  // Stage 3, build step 2: the words for away, by its plan's Part P1.
  link_away: ['error', "Couldn't link to the PC from this network.", 'try'],
  link_unticked: ['error', "Couldn't link to the PC. Allow away from home is not ticked at the PC.", 'try'],
  away_off: ['ended', 'Away from home was switched off at the PC.', 'again'],
  idle: ['ended', 'The session ended. Nobody answered.', 'again'],
};
const LINK_HINT = 'RigWake Screen must be installed on the PC.';

test('every_outcome_says_what_the_spec_says', () => {
  assert.deepEqual(Object.keys(OUTCOMES).sort(), Object.keys(WORDS).sort());
  for (const [why, [kind, words, button]] of Object.entries(WORDS)) {
    assert.deepEqual(
      OUTCOMES[why],
      { kind, words, detail: why === 'link' ? LINK_HINT : '', button, wake: why === 'cap' || why === 'reply' },
      why,
    );
    assert.ok(specSays(words), `the spec has no "${words}"`);
  }
  // The stage 1 design's hint names allow-screen.ps1, which full access, build step 2 folded into
  // install; since step 2's security review the page names the install in its place.
  assert.ok(SPEC.includes('Hint: allow-screen.ps1 must have been run once on the PC.'));
  // Error is paired with Try again and Ended with View again, but for the lost pairing.
  for (const [why, o] of Object.entries(OUTCOMES)) {
    assert.equal(o.button, why === 'unpaired' ? 'scan' : o.kind === 'error' ? 'try' : 'again', why);
  }
});

test('the_link_report_counts_what_chrome_did_and_holds_no_address', () => {
  const stats = [
    { type: 'candidate-pair', requestsSent: 20, responsesReceived: 0 },
    { type: 'candidate-pair', requestsSent: 11, responsesReceived: 2 },
    { type: 'remote-candidate', address: '192.0.2.7' },
    { type: 'local-candidate' }, { type: 'local-candidate' },
    { type: 'transport', bytesReceived: 9 },
  ];
  assert.equal(
    linkReport({ stats, permission: 'prompt', ice: 'checking' }),
    'Report: sent 31, answered 2, PC addresses 1, phone addresses 2, local network prompt, link checking.',
  );
  // Nothing known: Chrome gave no statistics and has no such permission.
  assert.equal(
    linkReport({ stats: null, permission: null, ice: undefined }),
    'Report: sent 0, answered 0, PC addresses 0, phone addresses 0, local network unknown, link unknown.',
  );
  assert.equal(linkReport(), linkReport({ stats: null, permission: null, ice: undefined }));
});

test('a_link_report_joins_the_link_cards_hint_once_and_no_other_card', () => {
  const linking = run(initialModel(true), { type: 'asked', at: T }, { type: 'stream_open' },
    { type: 'start_sent', at: T + 200 }, { type: 'offer', at: T + 700 }, { type: 'answer_sent', at: T + 1200 });
  const failed = reduce(linking, { type: 'end', why: 'link' });
  const told = reduce(failed, { type: 'link_report', text: 'Report: sent 3.' });
  assert.equal(told.end.detail, `${LINK_HINT} Report: sent 3.`);
  assert.deepEqual({ ...told.end, detail: LINK_HINT }, failed.end);
  assert.equal(screenOf(told, T + 9000).detail, `${LINK_HINT} Report: sent 3.`);
  // A second report, an empty one, and a report for another ending or no ending change nothing.
  assert.equal(reduce(told, { type: 'link_report', text: 'Report: again.' }), told);
  assert.equal(reduce(failed, { type: 'link_report', text: '' }), failed);
  assert.equal(reduce(failed, { type: 'link_report' }), failed);
  const dropped = reduce(linking, { type: 'end', why: 'too_large' });
  assert.equal(reduce(dropped, { type: 'link_report', text: 'Report: sent 3.' }), dropped);
  assert.equal(reduce(linking, { type: 'link_report', text: 'Report: sent 3.' }), linking);
});

test('the_state_words_are_the_specs', () => {
  for (const words of [
    "Pair this phone with your PC's screen", 'Asking the PC…', 'Linking…', 'Reconnecting…', 'The PC is locked',
    'Windows is asking for permission at the PC', 'No picture from the PC right now.', 'Resuming…',
  ]) assert.ok(specSays(words), words);
  assert.ok(SPEC.includes('where to find the code: RigWake Setup → Screen → Pair screen…'));
});

test('outcomes_cannot_be_changed_by_a_caller', () => {
  assert.ok(Object.isFrozen(OUTCOMES));
  for (const o of Object.values(OUTCOMES)) assert.ok(Object.isFrozen(o));
});

test('every_bye_reason_in_the_spec_shows_the_specs_words', () => {
  // The rows of the spec's "bye reasons" table that the helper sends: | r | helper | when | "words" … |
  const rows = [...SPEC.matchAll(/^\| (\w+) \| helper \| [^|]+ \| "([^"]+)"/gm)].map(([, r, words]) => [r, words]);
  // `expired` joined the table in the spec's rev 9: stage 2's reason, from helper 0.2.0.
  assert.deepEqual(rows.map(([r]) => r), ['stopped', 'quit', 'replaced', 'unpaired', 'hidden', 'error', 'expired']);
  for (const [r, words] of rows) assert.equal(OUTCOMES[whyOfBye(r)].words, words, r);
});

test('why_of_bye', () => {
  assert.equal(whyOfBye('stopped'), 'stopped');
  assert.equal(whyOfBye('quit'), 'quit');
  assert.equal(whyOfBye('replaced'), 'replaced');
  assert.equal(whyOfBye('unpaired'), 'unpaired');
  assert.equal(whyOfBye('hidden'), 'paused');
  assert.equal(whyOfBye('error'), 'pc_error');
  // The page's own reason, a new one, and things that are not reasons at all.
  for (const r of ['closed', 'later', 'paused', 'pc_error', 'constructor', 'toString', '__proto__', '', undefined, null, 4, {}]) {
    assert.equal(whyOfBye(r), 'silence', String(r));
  }
  for (const why of [whyOfBye('x'), whyOfNo('x')]) assert.ok(Object.hasOwn(OUTCOMES, why));
});

test('end_works_in_every_session_phase_with_every_why', () => {
  for (const name of IN_SESSION) {
    for (const why of Object.keys(OUTCOMES)) {
      const m = run(PLACES[name](), { type: 'end', why });
      has(m, { phase: 'over', step: null });
      assert.equal(m.end.why, why);
      const { kind, words, detail, button, wake } = OUTCOMES[why];
      assert.deepEqual(
        screenOf(m, T + 50_000),
        // A lost pairing has Scan code as its one button, so nothing is added beside it.
        shows(kind, words, { detail, button, wake, scan: false }),
        `${why} in ${name}`,
      );
      assert.ok(['ended', 'error'].includes(screenOf(m, 0).name));
    }
  }
});

test('an_end_with_no_known_why_changes_nothing', () => {
  const m = live();
  for (const why of ['nonsense', 'closed', 'constructor', 'toString', undefined, null, 0]) {
    assert.equal(reduce(m, { type: 'end', why }), m, String(why));
  }
});

test('the_end_is_a_copy_and_says_whether_to_scan', () => {
  const m = run(live(), { type: 'end', why: 'unpaired' });
  assert.deepEqual(m.end, { why: 'unpaired', kind: 'ended', words: 'This phone is no longer paired', detail: '', button: 'scan', scan: true, wake: false });
  assert.notEqual(m.end, OUTCOMES.unpaired);
  assert.deepEqual(run(live(), { type: 'end', why: 'silence' }).end, { why: 'silence', ...OUTCOMES.silence, scan: false });
});

/** One start that the PC never answers. */
const unanswered = (model, at) => run(model, { type: 'asked', at }, { type: 'stream_open', at: at + 100 },
  { type: 'start_sent', at: at + 200 }, { type: 'end', why: 'reply' });

test('scan_code_is_offered_after_two_unanswered_starts_in_a_row', () => {
  const once = unanswered(idle(), T);
  has(once, { phase: 'over', misses: 1 });
  assert.equal(once.end.scan, false);
  const words = "No answer from the PC. It may be asleep, or the screen helper isn't running.";
  assert.deepEqual(screenOf(once, T + 9000), shows('error', words, { button: 'try', wake: true }));

  const twice = unanswered(once, T + 20_000);
  has(twice, { misses: 2 });
  assert.equal(twice.end.scan, true);
  assert.deepEqual(screenOf(twice, T + 29_000), shows('error', words, { button: 'try', wake: true, scan: true }));

  // It stays on offer for a third and a fourth.
  const thrice = unanswered(twice, T + 40_000);
  has(thrice, { misses: 3 });
  assert.equal(screenOf(thrice, T + 49_000).scan, true);
});

test('an_answer_from_the_pc_starts_the_count_again', () => {
  const once = unanswered(idle(), T);
  // The PC answers the second start, and that session ends some other way.
  const answered = run(once, { type: 'asked', at: T + 20_000 }, { type: 'stream_open', at: T + 20_100 },
    { type: 'start_sent', at: T + 20_200 }, { type: 'offer', at: T + 20_700 }, { type: 'end', why: 'link' });
  has(answered, { misses: 0 });
  assert.equal(answered.end.scan, false);
  const next = unanswered(answered, T + 60_000);
  has(next, { misses: 1 });
  assert.equal(screenOf(next, T + 69_000).scan, false);
});

test('only_an_answer_or_a_new_pairing_clears_the_count', () => {
  const once = unanswered(idle(), T);
  // Closing the error, or a start that never got as far as the PC, is no answer from it.
  const closed = run(once, { type: 'close' });
  has(closed, { phase: 'idle', end: null, misses: 1 });
  const noStream = run(closed, { type: 'asked', at: T + 20_000 }, { type: 'end', why: 'stream' });
  has(noStream, { misses: 1 });
  assert.equal(noStream.end.scan, false); // "in a row" is about reply; this ending has no Scan code
  assert.equal(unanswered(noStream, T + 40_000).end.scan, true);
  // Any other ending never counts.
  for (const why of Object.keys(OUTCOMES)) {
    if (why !== 'reply') assert.equal(run(askingReply(), { type: 'end', why }).misses, 0, why);
  }
});

test('close_goes_back_to_ready', () => {
  for (const name of [...IN_SESSION, 'over']) {
    const m = run(PLACES[name](), { type: 'close' });
    assert.deepEqual(m, initialModel(true), name);
    assert.deepEqual(screenOf(m, T + 50_000), shows('ready', '', { button: 'view' }));
  }
  // Even from a session with much behind it.
  const used = run(live(), { type: 'hidden', wall: W }, { type: 'close' });
  assert.deepEqual(used, initialModel(true));
});

// ---- Which state wins ---------------------------------------------------------

test('each_up_state_shows_its_words', () => {
  const m = live();
  assert.deepEqual(screenOf(m, F + 100), shows('live', '', { picture: true, close: true }));
  assert.deepEqual(screenOf(m, F + 5000), shows('stalled', 'Reconnecting…', { picture: true, dim: true, close: true }));
  assert.deepEqual(
    screenOf(run(m, { type: 'state', s: 'locked', at: F + 100 }), F + 100),
    shows('locked', 'The PC is locked', { close: true }),
  );
  assert.deepEqual(
    screenOf(run(m, { type: 'state', s: 'secure', at: F + 100 }), F + 100),
    shows('locked', 'Windows is asking for permission at the PC', { close: true }),
  );
  assert.deepEqual(
    screenOf(run(m, { type: 'state', s: 'nosignal', at: F + 100 }), F + 100),
    shows('nosignal', 'No picture from the PC right now.', { close: true }),
  );
});

test('the_first_state_that_applies_wins', () => {
  const now = F + 60_000;
  // Live with its last frame long ago: Stalled applies.
  const stale = live();
  assert.equal(screenOf(stale, now).name, 'stalled');
  // Back from hidden a second ago, no frame since: Resuming applies as well, and wins.
  const back = run(stale, { type: 'hidden', wall: W }, { type: 'visible', at: now - 1000 });
  assert.equal(now - back.visibleAt >= STALL_MS, true);
  assert.equal(screenOf(back, now).name, 'resuming');
  // No signal and Locked win over Resuming and Stalled.
  for (const [s, name] of [['nosignal', 'nosignal'], ['locked', 'locked'], ['secure', 'locked']]) {
    const held = run(back, { type: 'state', s, at: now - 500 });
    assert.equal(held.resuming, true);
    assert.equal(screenOf(held, now).name, name, s);
    // Ended and Error win over everything.
    assert.equal(screenOf(run(held, { type: 'end', why: 'stopped' }), now).name, 'ended', s);
    assert.equal(screenOf(run(held, { type: 'end', why: 'first' }), now).name, 'error', s);
  }
  // When the PC is live again, Resuming is back until the next frame.
  const unlocked = run(back, { type: 'state', s: 'locked', at: now - 500 }, { type: 'state', s: 'live', at: now - 100 });
  assert.equal(screenOf(unlocked, now).name, 'resuming');
  assert.equal(screenOf(run(unlocked, { type: 'frame', at: now }), now).name, 'live');
});

test('linking_stays_until_a_frame_but_gives_way_to_locked_and_no_signal', () => {
  const now = L + 60_000;
  const waiting = run(up(), { type: 'state', s: 'live', at: L + 10 });
  assert.equal(screenOf(waiting, now).name, 'linking'); // never Stalled: there is no last frame to dim
  assert.equal(screenOf(run(waiting, { type: 'state', s: 'locked', at: L + 20 }), now).name, 'locked');
  assert.equal(screenOf(run(waiting, { type: 'state', s: 'nosignal', at: L + 20 }), now).name, 'nosignal');
  // Locked first, then live, and still no frame: Linking again.
  const unlocked = run(up(), { type: 'state', s: 'locked', at: L + 10 }, { type: 'state', s: 'live', at: L + 9000 });
  assert.deepEqual(screenOf(unlocked, now), shows('linking', 'Linking…', { close: true }));
  // Linking wins over Resuming and Stalled for a model made by hand, too.
  assert.equal(screenOf({ ...waiting, resuming: true }, now).name, 'linking');
});

test('stalled_counts_700_ms_from_the_newest_of_frame_live_and_return', () => {
  assert.equal(STALL_MS, 700);
  const m = live();
  assert.equal(screenOf(m, F + STALL_MS - 1).name, 'live');
  assert.equal(screenOf(m, F + STALL_MS).name, 'stalled');
  // Frames keep it live.
  const fed = run(m, { type: 'frame', at: F + 600 });
  assert.equal(screenOf(fed, F + 600 + STALL_MS - 1).name, 'live');
  // After an unlock the mark waits for 700 ms from the new "live", not from the old frame.
  const unlocked = run(m, { type: 'state', s: 'locked', at: F + 5000 }, { type: 'state', s: 'live', at: F + 9000 });
  assert.equal(screenOf(unlocked, F + 9000).name, 'live');
  assert.equal(screenOf(unlocked, F + 9000 + STALL_MS - 1).name, 'live');
  assert.equal(screenOf(unlocked, F + 9000 + STALL_MS).name, 'stalled');
  // And from the return, when that is the newest of the three.
  const returned = { ...m, visibleAt: F + 20_000 };
  assert.equal(screenOf(returned, F + 20_000 + STALL_MS - 1).name, 'live');
  assert.equal(screenOf(returned, F + 20_000 + STALL_MS).name, 'stalled');
});

test('stalled_needs_a_visible_page_and_a_live_pc', () => {
  const now = F + 60_000;
  // A hidden page gets no frames on purpose.
  assert.equal(screenOf(run(live(), { type: 'hidden', wall: W }), now).name, 'live');
  // A frame can come before the helper's first state: not known yet counts as live.
  const early = run(up(), { type: 'frame', at: F });
  assert.equal(early.helper, null);
  assert.equal(screenOf(early, F + STALL_MS - 1).name, 'live');
  assert.equal(screenOf(early, F + STALL_MS).name, 'stalled');
});

test('every_session_state_can_be_closed_and_no_other', () => {
  const now = F + 100;
  const sessions = [askingStream(), askingStart(), askingReply(), linkingAnswer(), linkingLink(), up(), live(),
    run(live(), { type: 'state', s: 'locked', at: F + 10 }), run(live(), { type: 'state', s: 'nosignal', at: F + 10 }),
    run(live(), { type: 'hidden', wall: W }, { type: 'visible', at: F + 50 })];
  for (const m of sessions) assert.equal(screenOf(m, now).close, true, screenOf(m, now).name);
  for (const m of [unpaired(), idle(), over()]) assert.equal(screenOf(m, now).close, false, screenOf(m, now).name);
  // The picture is seen in Live, Stalled and Resuming only.
  const seen = sessions.map((m) => [screenOf(m, now + 5000).name, screenOf(m, now + 5000).picture]);
  for (const [name, picture] of seen) assert.equal(picture, ['live', 'stalled', 'resuming'].includes(name), name);
});

// ---- Pure ---------------------------------------------------------------------

test('reduce_and_screen_of_never_change_the_model_they_are_given', () => {
  const models = [
    ...Object.values(PLACES).map((place) => place()), live(),
    run(live(), { type: 'hidden', wall: W }), run(live(), { type: 'state', s: 'locked', at: F + 10 }),
    run(askingReply(), { type: 'end', why: 'reply' }), run(live(), { type: 'end', why: 'unpaired' }),
  ];
  const events = [
    { type: 'paired' }, { type: 'asked', at: T + 9000 }, { type: 'stream_open', at: T + 9000 },
    { type: 'start_sent', at: T + 9000 }, { type: 'no', r: 'no_encoder' }, { type: 'offer', at: T + 9000 },
    { type: 'answer_sent', at: T + 9000 }, { type: 'linked', at: T + 9000 }, { type: 'state', s: 'live', at: T + 9000 },
    { type: 'state', s: 'secure', at: T + 9000 }, { type: 'frame', at: T + 9000 }, { type: 'heard', at: T + 9000 },
    { type: 'hidden', wall: W + 5 }, { type: 'visible', at: T + 9000 }, { type: 'close' }, { type: 'nonsense' },
    ...Object.keys(OUTCOMES).map((why) => ({ type: 'end', why })),
  ];
  for (const model of models) {
    assert.ok(Object.isFrozen(model));
    const before = structuredClone(model);
    for (const ev of events) {
      const sent = structuredClone(ev);
      reduce(model, ev); // a write to the frozen model would throw here
      assert.deepEqual(model, before, ev.type);
      assert.deepEqual(ev, sent, ev.type);
    }
    screenOf(model, T + 99_000);
    expired(model, T + 99_000);
    onReturn(model, W + 99_000, true);
    assert.deepEqual(model, before);
  }
});

// ---- The page's waits, on a fake clock ---------------------------------------

const TICK = 100; // the driver asks about ten times a second

/**
 * Walks the fake clock from `from` to `to` as the driver does: at every tick it hands in what
 * arrived (`arrives(now)` gives the events), then asks whether a wait has run out. It stops at
 * the first why. Returns { why, at, model }.
 */
function walk(model, from, to, arrives = () => []) {
  let m = model;
  for (let now = from; now <= to; now += TICK) {
    m = run(m, ...arrives(now));
    const why = expired(m, now);
    if (why) return { why, at: now, model: m };
  }
  return { why: null, at: to, model: m };
}
/** The helper's stats, once a second: while the link is up something always arrives. */
const stats = (now) => (now % 1000 === 0 ? [{ type: 'heard', at: now }] : []);
/** A frame at every tick, and the stats. */
const frames = (now) => [{ type: 'frame', at: now }, ...stats(now)];
const MINUTES = 60_000;

test('the_waits_are_the_specs_numbers', () => {
  // The page's rows of the spec's "Waits" table, each named there by its message's first words.
  const rows = [
    ['its ntfy stream to open, before publishing start', STREAM_WAIT_MS, 'stream'],
    ['the offer or no, after publishing start', REPLY_WAIT_MS, 'reply'],
    ['the link, after publishing answer', LINK_WAIT_MS, 'link'],
    ['once linked: the first frame, or a state other than live', FIRST_WAIT_MS, 'first'],
    ["a frame, while the helper's state is live, the page is visible and the link is not silent", PICTURE_WAIT_MS, 'picture'],
  ];
  for (const [what, ms, why] of rows) {
    const firstWords = OUTCOMES[why].words.split('.')[0];
    assert.ok(SPEC.includes(`| Page | ${what} | ${ms / 1000} s | "${firstWords}" |`), what);
  }
  assert.ok(SPEC.includes(`| Both | anything at all from the other side, once linked, in every state | ${SILENCE_MS / 1000} s |`));
  assert.ok(SPEC.includes(`| Helper | resume, after pause | ${AWAY_MS / 1000} s |`));
  assert.ok(SPEC.includes(`no frame has arrived for ${STALL_MS} ms`));
  assert.deepEqual(
    [STREAM_WAIT_MS, REPLY_WAIT_MS, LINK_WAIT_MS, FIRST_WAIT_MS, PICTURE_WAIT_MS, SILENCE_MS, AWAY_MS, QUIET_MS],
    [5000, 8000, 10_000, 5000, 20_000, 20_000, 60_000, 3000],
  );
});

test('no_wait_runs_outside_a_session', () => {
  for (const place of [unpaired, idle, over]) {
    assert.equal(walk(place(), 0, 10 * MINUTES).why, null);
  }
});

test('the_stream_has_5_s_to_open', () => {
  const m = askingStream(); // asked at T
  assert.equal(expired(m, T), null);
  assert.equal(expired(m, T + STREAM_WAIT_MS - 1), null);
  assert.equal(expired(m, T + STREAM_WAIT_MS), 'stream');
  assert.deepEqual(walk(m, T, T + MINUTES), { why: 'stream', at: T + 5000, model: m });
});

test('publishing_the_start_has_no_page_wait', () => {
  // The publish call has its own limit, and the driver ends the session if that fails.
  assert.equal(walk(askingStart(), T + 200, T + 10 * MINUTES).why, null);
});

test('the_pc_has_8_s_to_answer_from_the_moment_the_start_is_out', () => {
  const m = askingReply(); // asked at T, start sent at T + 300
  assert.equal(expired(m, T + REPLY_WAIT_MS), null); // not from the tap
  assert.equal(expired(m, T + 300 + REPLY_WAIT_MS - 1), null);
  assert.equal(expired(m, T + 300 + REPLY_WAIT_MS), 'reply');
  assert.equal(walk(m, T + 300, T + MINUTES).at, T + 8300);
  // The why is one the reducer can end with, as every why from here is.
  assert.equal(run(m, { type: 'end', why: expired(m, T + 9000) }).end.words, OUTCOMES.reply.words);
});

test('publishing_the_answer_has_no_page_wait', () => {
  assert.equal(walk(linkingAnswer(), T + 900, T + 10 * MINUTES).why, null);
});

test('the_link_has_10_s_from_the_moment_the_answer_is_out', () => {
  const m = linkingLink(); // offer at T + 900, answer sent at T + 1200
  assert.equal(expired(m, T + 900 + LINK_WAIT_MS), null); // not from the offer
  assert.equal(expired(m, T + 1200 + LINK_WAIT_MS - 1), null);
  assert.equal(expired(m, T + 1200 + LINK_WAIT_MS), 'link');
  assert.deepEqual(walk(m, T + 1200, T + MINUTES), { why: 'link', at: T + 11_200, model: m });
});

test('the_waits_before_the_link_run_on_a_hidden_page_too', () => {
  // Only a linked session stands still while hidden. Before the link nothing stops on purpose,
  // and a page left at "Asking the PC…" must still give up.
  const waits = [
    [askingStream(), T + STREAM_WAIT_MS, 'stream'],
    [askingReply(), T + 300 + REPLY_WAIT_MS, 'reply'],
    [linkingLink(), T + 1200 + LINK_WAIT_MS, 'link'],
  ];
  for (const [model, due, why] of waits) {
    const away = run(model, { type: 'hidden', wall: W });
    assert.equal(away.hidden, true, why);
    assert.equal(expired(away, due - 1), null, why);
    assert.equal(expired(away, due), why);
  }
});

test('a_linked_session_has_5_s_to_show_a_first_frame', () => {
  const m = up(); // linked at L
  assert.equal(expired(m, L + FIRST_WAIT_MS - 1), null);
  assert.equal(expired(m, L + FIRST_WAIT_MS), 'first');
  // The helper's stats and its "live" are neither a frame nor another state.
  const told = run(m, { type: 'state', s: 'live', at: L + 100 });
  assert.equal(walk(told, L + 100, L + MINUTES, stats).at, L + 5000);
  assert.equal(walk(told, L + 100, L + MINUTES, stats).why, 'first');
  // A link that came up while the answer was still being published waits the same.
  const early = run(linkingAnswer(), { type: 'linked', at: L });
  assert.equal(expired(early, L + FIRST_WAIT_MS - 1), null);
  assert.equal(expired(early, L + FIRST_WAIT_MS), 'first');
});

test('a_frame_or_another_state_ends_the_first_wait', () => {
  const framed = run(up(), { type: 'frame', at: L + 4900 });
  assert.equal(expired(framed, L + FIRST_WAIT_MS), null);
  for (const s of ['locked', 'secure', 'nosignal']) {
    const held = run(up(), { type: 'state', s, at: L + 4900 });
    assert.equal(walk(held, L + 4900, L + 10 * MINUTES, stats).why, null, s);
  }
});

test('the_first_wait_stands_still_while_hidden_and_starts_again_on_the_return', () => {
  const away = run(up(), { type: 'hidden', wall: W });
  const gone = walk(away, L, L + 15_000, stats);
  assert.equal(gone.why, null);
  const back = run(gone.model, { type: 'visible', at: L + 15_000 });
  assert.equal(back.awaitingFirst, true);
  assert.equal(expired(back, L + 15_000 + FIRST_WAIT_MS - 1), null);
  assert.equal(expired(back, L + 15_000 + FIRST_WAIT_MS), 'first');
});

test('a_link_that_comes_up_under_a_hidden_page_waits_for_the_return', () => {
  const away = run(linkingLink(), { type: 'hidden', wall: W }, { type: 'linked', at: L });
  has(away, { phase: 'up', hidden: true, awaitingFirst: true });
  assert.equal(expired(away, L + FIRST_WAIT_MS), null);
  assert.equal(walk(away, L, L + 10 * MINUTES).why, null);
  const V = L + 30_000;
  const back = run(away, { type: 'visible', at: V });
  assert.equal(expired(back, V + FIRST_WAIT_MS - 1), null);
  assert.equal(expired(back, V + FIRST_WAIT_MS), 'first');
  // A frame that came while the page was hidden is not the one the return waits for.
  const framed = run(up(), { type: 'hidden', wall: W }, { type: 'frame', at: L + 200 }, { type: 'visible', at: V });
  has(framed, { hidden: false, firstFrame: true, resuming: true });
  assert.equal(screenOf(framed, V).name, 'resuming');
});

test('a_frame_that_comes_after_a_non_live_first_state', () => {
  // The session starts while the PC is locked: Locked first, no frames, and no "no picture arrived".
  const locked = run(up(), { type: 'state', s: 'locked', at: L + 100 });
  const waited = walk(locked, L + 100, L + 5 * MINUTES, stats);
  assert.equal(waited.why, null);
  assert.equal(screenOf(waited.model, L + 5 * MINUTES).name, 'locked');
  // The unlock, and then the first frame of the session.
  const U = L + 5 * MINUTES;
  const unlocked = run(waited.model, { type: 'state', s: 'live', at: U });
  assert.equal(screenOf(unlocked, U + 50).name, 'linking');
  assert.equal(expired(unlocked, U + FIRST_WAIT_MS), null); // the 5 s wait ended with the first state
  const shown = run(unlocked, { type: 'frame', at: U + 100 });
  has(shown, { firstFrame: true, awaitingFirst: false, frameAt: U + 100 });
  assert.equal(screenOf(shown, U + 100).name, 'live');
  assert.equal(walk(shown, U + 100, U + 5 * MINUTES, frames).why, null);
  // Had no frame followed the unlock, the 20 s picture wait would have ended it, counted from the unlock.
  assert.deepEqual(walk(unlocked, U + 100, U + MINUTES, stats).why, 'picture');
  assert.equal(walk(unlocked, U + 100, U + MINUTES, stats).at, U + PICTURE_WAIT_MS);
});

test('the_picture_may_stop_for_20_s_while_the_link_is_up', () => {
  // Frames until P, then only the stats.
  const P = L + 10_500;
  const m = walk(up(), L, P, frames).model;
  assert.equal(m.frameAt, P);
  const told = walk(m, P + TICK, P + 19_900, stats).model;
  has(told, { frameAt: P, heardAt: P + 19_000, pictureAt: L });
  assert.equal(expired(told, P + PICTURE_WAIT_MS - 1), null);
  assert.equal(expired(told, P + PICTURE_WAIT_MS), 'picture');
  const stopped = walk(m, P + TICK, P + MINUTES, stats);
  assert.equal(stopped.why, 'picture');
  assert.equal(stopped.at, P + 20_000);
  // On the way there the page shows the last frame dimmed, from 700 ms on.
  assert.equal(screenOf(m, P + 600).name, 'live');
  assert.equal(screenOf(m, P + 700).name, 'stalled');
  // A single frame starts the wait again.
  const blip = run(told, { type: 'frame', at: P + 19_900 });
  assert.equal(expired(blip, P + 20_000), null);
  const later = walk(blip, P + 20_000, P + MINUTES, stats);
  assert.equal(later.why, 'picture');
  assert.equal(later.at, P + 19_900 + PICTURE_WAIT_MS);
});

test('a_running_picture_never_ends', () => {
  assert.equal(walk(up(), L, L + 30 * MINUTES, frames).why, null);
});

test('20_s_of_nothing_at_all_ends_any_linked_session', () => {
  const P = L + 10_500;
  const m = walk(up(), L, P, frames).model; // last heard at P
  assert.equal(expired(m, P + SILENCE_MS - 1), null);
  assert.equal(expired(m, P + SILENCE_MS), 'silence');
  // Through the silence the picture wait is not running, so "The link dropped." is what it ends with.
  assert.deepEqual(walk(m, P + TICK, P + MINUTES), { why: 'silence', at: P + 20_000, model: m });
  // Whatever the PC shows.
  const states = {
    locked: run(m, { type: 'state', s: 'locked', at: P }),
    secure: run(m, { type: 'state', s: 'secure', at: P }),
    nosignal: run(m, { type: 'state', s: 'nosignal', at: P }),
  };
  for (const [name, model] of Object.entries(states)) {
    assert.equal(expired(model, P + SILENCE_MS - 1), null, name);
    assert.equal(expired(model, P + SILENCE_MS), 'silence', name);
  }
  // Before the first frame the 5 s wait comes first, and a silence that has run its 20 s wins over it.
  const fresh = up();
  assert.equal(walk(fresh, L, L + MINUTES).why, 'first');
  assert.equal(expired(fresh, L + SILENCE_MS), 'silence');
});

test('a_hidden_page_ends_nothing_by_its_clock', () => {
  // A hidden page may be frozen. When it thaws its clock can be far ahead while the packets that
  // came meanwhile are still waiting to be read, so no wait runs out until the return, where the
  // clocks start again and onReturn deals with a link that died.
  const P = L + 10_500;
  const m = walk(up(), L, P, frames).model; // last heard at P
  const away = {
    hidden: run(m, { type: 'hidden', wall: W }),
    'hidden and locked': run(m, { type: 'state', s: 'locked', at: P }, { type: 'hidden', wall: W }),
    'hidden before the first frame': run(up(), { type: 'heard', at: P }, { type: 'hidden', wall: W }),
  };
  for (const [name, model] of Object.entries(away)) {
    for (const later of [SILENCE_MS - 1, SILENCE_MS, 10 * MINUTES]) assert.equal(expired(model, P + later), null, `${name}, ${later} ms on`);
    assert.equal(walk(model, P + TICK, P + 30 * MINUTES).why, null, name);
  }
  // Back after 30 s with nothing arriving since: the silence has its whole 20 s from the return.
  const V = P + 30_000;
  const back = run(away.hidden, { type: 'visible', at: V });
  assert.equal(expired(back, V + SILENCE_MS - 1), null);
  assert.equal(expired(back, V + SILENCE_MS), 'silence');
});

test('frames_stopping_on_purpose_never_ends_a_session', () => {
  // Locked, an admin prompt, no signal, or the page hidden: no frames, but the stats keep coming.
  const P = L + 10_500;
  const m = walk(up(), L, P, frames).model;
  const quiet = {
    locked: run(m, { type: 'state', s: 'locked', at: P }),
    secure: run(m, { type: 'state', s: 'secure', at: P }),
    nosignal: run(m, { type: 'state', s: 'nosignal', at: P }),
    hidden: run(m, { type: 'hidden', wall: W }),
  };
  for (const [name, model] of Object.entries(quiet)) {
    assert.equal(walk(model, P + TICK, P + 30 * MINUTES, stats).why, null, name);
  }
});

test('after_an_unlock_the_picture_wait_counts_from_the_unlock', () => {
  const P = L + 10_500;
  const m = walk(up(), L, P, frames).model;
  const U = P + 5 * MINUTES;
  const locked = walk(run(m, { type: 'state', s: 'locked', at: P }), P + TICK, U, stats).model;
  const unlocked = run(locked, { type: 'state', s: 'live', at: U });
  assert.equal(expired(unlocked, U + 100), null); // the last frame is five minutes old, and that is fine
  const stopped = walk(unlocked, U + TICK, U + MINUTES, stats);
  assert.equal(stopped.why, 'picture');
  assert.equal(stopped.at, U + PICTURE_WAIT_MS);
  assert.equal(walk(unlocked, U + TICK, U + 5 * MINUTES, frames).why, null);
});

test('a_19_s_silence_followed_by_packets_does_not_end_with_the_picture_stopped', () => {
  // Frames and stats until P, then nothing at all for 19 s, then packets again.
  const P = L + 10_500;
  const m = walk(up(), L, P, frames).model;
  const gap = walk(m, P + TICK, P + 18_900);
  assert.equal(gap.why, null);
  // Only the stats come back at first (they are due every second from P + 19 s on).
  const B = P + 19_000;
  const returns = (now) => ((now - B) % 1000 === 0 ? [{ type: 'heard', at: now }] : []);
  const back = run(gap.model, { type: 'heard', at: B });
  has(back, { heardAt: B, pictureAt: B, frameAt: P });
  // One second later the last frame is 20 s old. The wait started again when the link returned.
  assert.equal(expired(back, P + 20_000), null);
  assert.equal(screenOf(back, P + 20_000).name, 'stalled');
  // The picture gets a whole new 20 s to return in.
  const waited = walk(back, B + TICK, B + MINUTES, returns);
  assert.equal(waited.why, 'picture');
  assert.equal(waited.at, B + PICTURE_WAIT_MS);
  // And when it does return, the session goes on.
  const healed = walk(back, B + TICK, B + 5000, returns).model;
  assert.equal(walk(healed, B + 5000 + TICK, B + 10 * MINUTES, frames).why, null);
});

test('a_short_gap_in_the_packets_does_not_start_the_picture_wait_again', () => {
  // Frames stop at P. The stats go on, but for one gap of 2.9 s: that is not a silence.
  const P = L + 10_500;
  const m = walk(up(), L, P, frames).model;
  const times = [P + 1000, P + 3900];
  for (let at = P + 4900; at < P + 20_000; at += 1000) times.push(at);
  const told = run(m, ...times.map((at) => ({ type: 'heard', at })));
  has(told, { pictureAt: L, heardAt: P + 19_900 });
  assert.equal(expired(told, P + PICTURE_WAIT_MS - 1), null);
  assert.equal(expired(told, P + PICTURE_WAIT_MS), 'picture');
  // A gap of 3 s is one, and the wait counts from the first packet after it.
  const after = [P + 1000];
  for (let at = P + 4000; at < P + 24_000; at += 1000) after.push(at);
  const silent = run(m, ...after.map((at) => ({ type: 'heard', at })));
  has(silent, { pictureAt: P + 4000, heardAt: P + 23_000 });
  assert.equal(expired(silent, P + 4000 + PICTURE_WAIT_MS - 1), null);
  assert.equal(expired(silent, P + 4000 + PICTURE_WAIT_MS), 'picture');
});

test('while_the_link_is_silent_the_picture_wait_does_not_run', () => {
  // Frames stop at P. The stats go on until P + 18 s: at 20 s the link is up, and the picture has stopped.
  const P = L + 10_500;
  const m = walk(up(), L, P, frames).model;
  const told = walk(m, P + TICK, P + 18_000, stats).model;
  assert.equal(told.heardAt, P + 18_000);
  assert.equal(expired(told, P + PICTURE_WAIT_MS), 'picture');
  // The stats go on until P + 17 s only: at 20 s the link has been silent for 3 s, which is not
  // the picture stopping. The session then lasts until the silence has run its own 20 s.
  const quiet = walk(m, P + TICK, P + 17_000, stats).model;
  assert.equal(quiet.heardAt, P + 17_000);
  assert.equal(expired(quiet, P + 17_000 + QUIET_MS - 1), null); // the frames are 1 ms short of 20 s
  assert.equal(expired(quiet, P + 17_000 + QUIET_MS), null);
  assert.deepEqual(walk(quiet, P + 17_000 + TICK, P + 2 * MINUTES), { why: 'silence', at: P + 37_000, model: quiet });
  // If packets return at P + 25 s, the picture gets 20 s from then.
  const B = P + 25_000;
  const back = walk(quiet, B, B + MINUTES, (now) => ((now - B) % 1000 === 0 ? [{ type: 'heard', at: now }] : []));
  assert.equal(back.why, 'picture');
  assert.equal(back.at, B + PICTURE_WAIT_MS);
});

// ---- The return from the background -------------------------------------------

test('hidden_for_59_s_resumes_and_for_61_s_has_paused_too_long', () => {
  const away = run(live(), { type: 'hidden', wall: W });
  assert.equal(onReturn(away, W + 59_000, false), 'resume');
  assert.equal(onReturn(away, W + AWAY_MS, false), 'resume'); // "more than 60 s"
  assert.equal(onReturn(away, W + AWAY_MS + 1, false), 'paused');
  assert.equal(onReturn(away, W + 61_000, false), 'paused');
  assert.equal(onReturn(away, W + 60 * MINUTES, false), 'paused');
  // The helper ended the session then, whatever Chrome says of the link.
  assert.equal(onReturn(away, W + 61_000, true), 'paused');
  assert.equal(run(away, { type: 'end', why: onReturn(away, W + 61_000, false) }).end.words, 'Paused too long.');
});

test('the_return_is_decided_by_the_wall_clock_alone', () => {
  // Android froze the page: its steady clock stood still, no event arrived, and no wait ran out.
  const away = run(live(), { type: 'hidden', wall: W });
  assert.equal(expired(away, F + 100), null);
  assert.equal(onReturn(away, W + 5 * MINUTES, false), 'paused');
  // A wall clock that went backwards counts as no time away.
  assert.equal(onReturn(away, W - 10 * MINUTES, false), 'resume');
  assert.equal(onReturn(away, W - 10 * MINUTES, true), 'silence');
  assert.equal(onReturn(away, Number.NaN, false), 'resume');
});

test('a_link_that_died_while_hidden_ends_with_the_link_dropped', () => {
  const away = run(live(), { type: 'hidden', wall: W });
  // Chrome already says failed: at once.
  assert.equal(onReturn(away, W + 40_000, true), 'silence');
  assert.equal(run(away, { type: 'end', why: 'silence' }).end.words, 'The link dropped.');
  // Chrome doesn't say so yet: the page resumes, and the usual 20 s with nothing arriving end it.
  // (The page was frozen, so its steady clock barely moved in those 40 s.)
  assert.equal(onReturn(away, W + 40_000, false), 'resume');
  const V = F + 200;
  const back = run(away, { type: 'visible', at: V });
  assert.equal(screenOf(back, V + 1000).name, 'resuming');
  assert.equal(expired(back, V + SILENCE_MS - 1), null);
  assert.deepEqual(walk(back, V, V + MINUTES), { why: 'silence', at: V + 20_000, model: back });
});

test('a_return_inside_the_minute_picks_the_picture_up_again', () => {
  const P = L + 10_500;
  const m = walk(up(), L, P, frames).model;
  // Hidden for 40 s. The helper stops encoding and keeps its stats coming.
  const away = walk(run(m, { type: 'hidden', wall: W }), P + TICK, P + 40_000, stats).model;
  assert.equal(onReturn(away, W + 40_000, false), 'resume');
  const V = P + 40_000;
  const back = run(away, { type: 'visible', at: V });
  assert.equal(screenOf(back, V).name, 'resuming');
  // The key frame comes, and the session is live again without the Stalled mark in between.
  const shown = run(back, { type: 'frame', at: V + 300 });
  assert.equal(screenOf(shown, V + 300).name, 'live');
  assert.equal(walk(shown, V + 400, V + 10 * MINUTES, frames).why, null);
  // If no frame comes though packets do, the picture has its 20 s from the return.
  const stopped = walk(back, V + TICK, V + MINUTES, stats);
  assert.equal(stopped.why, 'picture');
  assert.equal(stopped.at, V + PICTURE_WAIT_MS);
});

test('a_page_that_was_not_hidden_has_not_been_away', () => {
  // hiddenWall is 0 until the page is first hidden; that must not read as "away since 1970".
  assert.equal(onReturn(live(), W, false), 'resume');
  assert.equal(onReturn(live(), W, true), 'silence');
  // Nor does an old hiding count once the page is back.
  const back = run(live(), { type: 'hidden', wall: W }, { type: 'visible', at: F + 5000 });
  assert.equal(onReturn(back, W + 5 * MINUTES, false), 'resume');
});

test('what_expired_and_on_return_say_can_end_a_session', () => {
  for (const why of ['stream', 'reply', 'link', 'silence', 'first', 'picture', 'paused']) {
    assert.ok(Object.hasOwn(OUTCOMES, why), why);
  }
});

// ---- Zoom, pan and the pointer -------------------------------------------------

// Three made-up cases. The picture is always 1280 x 720 (or the same shape).
/** The same shape as the picture: it fills the view. */
const WIDE = { view: { w: 800, h: 450 }, box: { x: 0, y: 0, w: 800, h: 450 } };
/** A view wider than the picture: bars on the sides. */
const SIDES = { view: { w: 900, h: 450 }, box: { x: 50, y: 0, w: 800, h: 450 } };
/** A view taller than the picture (a phone held upright): bars above and below. */
const TALL = { view: { w: 400, h: 800 }, box: { x: 0, y: 287.5, w: 400, h: 225 } };
const CASES = { WIDE, SIDES, TALL };
const PICTURE = { w: 1280, h: 720 };

/** Where a point of the unzoomed picture is seen: box + t + p * z, as the CSS transform does it. */
const seenAt = (p, t, box) => ({ x: box.x + t.x + p.x * t.z, y: box.y + t.y + p.y * t.z });
/** The point of the unzoomed picture that is under a point of the view. */
const under = (point, t, box) => ({ x: (point.x - box.x - t.x) / t.z, y: (point.y - box.y - t.y) / t.z });
const near = (a, b, what) => assert.ok(Math.abs(a - b) < 1e-9, `${what}: ${a} is not ${b}`);
const nearPoint = (a, b, what) => { near(a.x, b.x, `${what} x`); near(a.y, b.y, `${what} y`); };
/** Every number in a value is a finite one, and none is a negative zero. */
function plainNumbers(value, what) {
  for (const [name, v] of Object.entries(value)) {
    assert.ok(Number.isFinite(v) && !Object.is(v, -0), `${what} ${name} is ${Object.is(v, -0) ? '-0' : v}`);
  }
}
/** Sizes that are no size at all. */
const EMPTY = [{ w: 0, h: 0 }, { w: 0, h: 720 }, { w: 1280, h: 0 }, { w: -5, h: 10 }, { w: Number.NaN, h: 10 },
  { w: Infinity, h: 10 }, {}, null, undefined];

test('zoom_limits_are_the_specs', () => {
  assert.deepEqual([ZOOM_MIN, ZOOM_MAX, ZOOM_TAP], [1, 4, 2]);
  assert.ok(SPEC.includes('Pinch from 1× to 4× around the fingers'));
  assert.ok(SPEC.includes('Double-tap switches between the whole desktop and 2× at that point'));
  assert.deepEqual(UNZOOMED, { z: 1, x: 0, y: 0 });
  assert.ok(Object.isFrozen(UNZOOMED));
});

test('the_picture_fits_whole_and_centred', () => {
  for (const [name, { view, box }] of Object.entries(CASES)) assert.deepEqual(fitBox(view, PICTURE), box, name);
  // The shape matters, not the size: a small picture is scaled up, a large one down.
  assert.deepEqual(fitBox(WIDE.view, { w: 320, h: 180 }), WIDE.box);
  assert.deepEqual(fitBox(WIDE.view, { w: 1920, h: 1080 }), WIDE.box);
  assert.deepEqual(fitBox(SIDES.view, { w: 1920, h: 1080 }), SIDES.box);
  assert.deepEqual(fitBox(TALL.view, { w: 1920, h: 1080 }), TALL.box);
  // A picture taller than wide, in a wide view.
  assert.deepEqual(fitBox({ w: 800, h: 450 }, { w: 720, h: 1280 }), { x: 273.4375, y: 0, w: 253.125, h: 450 });
});

test('the_fitted_picture_is_inside_the_view_and_keeps_its_shape', () => {
  const views = [{ w: 800, h: 450 }, { w: 900, h: 450 }, { w: 400, h: 800 }, { w: 380, h: 820 }, { w: 820, h: 380 }, { w: 1, h: 1 }];
  const pictures = [{ w: 1280, h: 720 }, { w: 1920, h: 1080 }, { w: 1024, h: 768 }, { w: 720, h: 1280 }, { w: 1, h: 1 }];
  for (const view of views) {
    for (const picture of pictures) {
      const box = fitBox(view, picture);
      const what = `${picture.w}x${picture.h} in ${view.w}x${view.h}`;
      plainNumbers(box, what);
      assert.ok(box.x >= 0 && box.y >= 0 && box.w <= view.w && box.h <= view.h, what);
      near(box.w * picture.h, box.h * picture.w, `${what} shape`);
      // It touches two sides exactly, and the bars on the other two are equal.
      assert.ok(box.w === view.w || box.h === view.h, what);
      near(box.x * 2 + box.w, view.w, `${what} centred across`);
      near(box.y * 2 + box.h, view.h, `${what} centred down`);
    }
  }
});

test('an_empty_view_or_picture_gives_an_empty_box', () => {
  for (const empty of EMPTY) {
    assert.deepEqual(fitBox(empty, PICTURE), { x: 0, y: 0, w: 0, h: 0 });
    assert.deepEqual(fitBox(WIDE.view, empty), { x: 0, y: 0, w: 0, h: 0 });
    assert.deepEqual(fitBox(empty, empty), { x: 0, y: 0, w: 0, h: 0 });
  }
});

test('at_1x_the_picture_sits_where_it_fits', () => {
  for (const [name, { view, box }] of Object.entries(CASES)) {
    for (const t of [UNZOOMED, { z: 1, x: 300, y: -200 }, { z: 1, x: -1e6, y: 1e6 }]) {
      assert.deepEqual(clampView(t, view, box), { z: 1, x: 0, y: 0 }, name);
    }
  }
  // clampView hands back a new value, never the one it was given.
  assert.notEqual(clampView(UNZOOMED, WIDE.view, WIDE.box), UNZOOMED);
});

test('the_zoom_is_kept_between_1x_and_4x', () => {
  const { view, box } = WIDE;
  assert.equal(clampView({ z: 0.2, x: 0, y: 0 }, view, box).z, 1);
  assert.equal(clampView({ z: 9, x: 0, y: 0 }, view, box).z, 4);
  assert.equal(clampView({ z: 2.5, x: 0, y: 0 }, view, box).z, 2.5);
  for (const z of [Number.NaN, undefined, Infinity, -3]) {
    assert.deepEqual(clampView({ z, x: 5, y: 5 }, view, box), { z: 1, x: 0, y: 0 }, String(z));
  }
  // Pinching in at 1x and out at 4x changes nothing.
  assert.deepEqual(zoomAt(UNZOOMED, 0.5, { x: 300, y: 200 }, view, box), { z: 1, x: 0, y: 0 });
  const most = { z: 4, x: -1000, y: -600 };
  assert.deepEqual(zoomAt(most, 1.5, { x: 300, y: 200 }, view, box), most);
  // A pinch that would pass 4x stops there, and still keeps its point.
  const far = zoomAt(UNZOOMED, 10, { x: 300, y: 200 }, view, box);
  assert.deepEqual(far, { z: 4, x: -900, y: -600 });
  // And one that would pass 1x on the way out ends on the whole desktop.
  assert.deepEqual(zoomAt({ z: 2, x: -500, y: -100 }, 0.1, { x: 700, y: 50 }, view, box), { z: 1, x: 0, y: 0 });
});

test('a_pinch_keeps_the_picture_point_under_the_fingers', () => {
  for (const [name, { view, box }] of Object.entries(CASES)) {
    // Fingers on the picture, away from its edges.
    const point = { x: box.x + box.w * 0.4, y: box.y + box.h * 0.6 };
    let t = UNZOOMED;
    for (const factor of [1.3, 1.5, 1.2, 0.9, 1.6]) {
      const before = under(point, t, box);
      const next = zoomAt(t, factor, point, view, box);
      near(next.z, t.z * factor, `${name} zoom`);
      const kept = under(point, next, box);
      // Along a side where the zoomed picture is still short of the view it is centred instead.
      const across = box.w * next.z > view.w;
      const down = box.h * next.z > view.h;
      if (across) near(kept.x, before.x, `${name} x${factor} across`);
      if (down) near(kept.y, before.y, `${name} x${factor} down`);
      assert.ok(across || down, name);
      assert.equal(across && down, name !== 'TALL', name);
      t = next;
    }
    assert.ok(t.z > 3 && t.z < 4);
  }
  // With the picture covering the view both ways, the point is kept exactly where the fingers are.
  const pinched = zoomAt({ z: 1.5, x: -100, y: -50 }, 1.7, { x: 333, y: 111 }, WIDE.view, WIDE.box);
  nearPoint(seenAt(under({ x: 333, y: 111 }, { z: 1.5, x: -100, y: -50 }, WIDE.box), pinched, WIDE.box), { x: 333, y: 111 }, 'seen');
  // Exact numbers for one of them.
  assert.deepEqual(zoomAt(UNZOOMED, 2, { x: 300, y: 200 }, WIDE.view, WIDE.box), { z: 2, x: -300, y: -200 });
  assert.deepEqual(zoomAt({ z: 2, x: -300, y: -200 }, 1.5, { x: 300, y: 200 }, WIDE.view, WIDE.box), { z: 3, x: -600, y: -400 });
});

test('zooming_at_a_corner_keeps_the_corner', () => {
  const { view, box } = WIDE;
  const corners = [
    [{ x: 0, y: 0 }, { z: 2, x: 0, y: 0 }],
    [{ x: 800, y: 0 }, { z: 2, x: -800, y: 0 }],
    [{ x: 0, y: 450 }, { z: 2, x: 0, y: -450 }],
    [{ x: 800, y: 450 }, { z: 2, x: -800, y: -450 }],
  ];
  for (const [point, expected] of corners) {
    const t = zoomAt(UNZOOMED, 2, point, view, box);
    assert.deepEqual(t, expected);
    // The picture's own corner is still in the view's corner.
    assert.deepEqual(seenAt(point, t, box), point);
    // All the way in, and it is there yet.
    const most = zoomAt(t, 2, point, view, box);
    assert.equal(most.z, 4);
    assert.deepEqual(seenAt(point, most, box), point);
  }
  // Zooming out about the opposite corner would pull the picture's edge into the view: it is held.
  const inCorner = { z: 4, x: -2400, y: -1350 }; // looking at the bottom right
  assert.deepEqual(zoomAt(inCorner, 0.5, { x: 0, y: 0 }, view, box), { z: 2, x: -800, y: -450 });
  assert.deepEqual(zoomAt(inCorner, 0.25, { x: 0, y: 0 }, view, box), { z: 1, x: 0, y: 0 });
});

test('a_zoomed_picture_with_bars_on_the_sides', () => {
  const { view, box } = SIDES; // 800 wide in 900, and exactly as high as the view
  // Still narrower than the view: centred across, whatever the drag; down it covers the view.
  // (At 1.0625x it is 850 wide and 478.125 high.)
  assert.deepEqual(clampView({ z: 1.0625, x: 999, y: -20 }, view, box), { z: 1.0625, x: (900 - 850) / 2 - 50, y: -20 });
  assert.deepEqual(clampView({ z: 1.0625, x: -999, y: -999 }, view, box), { z: 1.0625, x: -25, y: 450 - 478.125 });
  assert.deepEqual(clampView({ z: 1.0625, x: 0, y: 999 }, view, box), { z: 1.0625, x: -25, y: 0 });
  // Exactly as wide as the view: no room to move across.
  assert.deepEqual(clampView({ z: 1.125, x: 70, y: -10 }, view, box), { z: 1.125, x: -50, y: -10 });
  // Wider than the view: it covers it from edge to edge.
  assert.deepEqual(clampView({ z: 2, x: 0, y: 0 }, view, box), { z: 2, x: -50, y: 0 });
  assert.deepEqual(clampView({ z: 2, x: -5000, y: -5000 }, view, box), { z: 2, x: -750, y: -450 });
  assert.deepEqual(clampView({ z: 2, x: -300, y: -100 }, view, box), { z: 2, x: -300, y: -100 });
  // A double-tap on the bar itself zooms to the picture's nearest edge.
  assert.deepEqual(doubleTap(UNZOOMED, { x: 10, y: 200 }, view, box), { z: 2, x: -50, y: -200 });
  assert.deepEqual(doubleTap(UNZOOMED, { x: 895, y: 200 }, view, box), { z: 2, x: -750, y: -200 });
});

test('a_zoomed_picture_with_bars_above_and_below', () => {
  const { view, box } = TALL; // 400 wide as the view, 225 high in 800
  // At 2x it is 450 high: still short of the view, so centred down; across it covers the view.
  assert.deepEqual(clampView({ z: 2, x: -100, y: 500 }, view, box), { z: 2, x: -100, y: (800 - 450) / 2 - 287.5 });
  assert.deepEqual(clampView({ z: 2, x: 50, y: 0 }, view, box), { z: 2, x: 0, y: -112.5 });
  assert.deepEqual(clampView({ z: 2, x: -900, y: 0 }, view, box), { z: 2, x: -400, y: -112.5 });
  // At 4x it is 900 high: now it covers the view down as well.
  assert.deepEqual(clampView({ z: 4, x: 0, y: 0 }, view, box), { z: 4, x: 0, y: -287.5 });
  assert.deepEqual(clampView({ z: 4, x: -9000, y: -9000 }, view, box), { z: 4, x: -1200, y: 800 - 900 - 287.5 });
  // The bars stay equal while it is short of the view.
  for (const z of [1, 1.5, 2, 3, 3.5]) {
    const t = clampView({ z, x: 0, y: 77 }, view, box);
    const top = seenAt({ x: 0, y: 0 }, t, box).y;
    const bottom = seenAt({ x: 0, y: box.h }, t, box).y;
    near(top, view.h - bottom, `bars at ${z}x`);
    assert.ok(top >= 0);
  }
});

test('the_picture_cannot_be_dragged_off_the_screen', () => {
  // Wherever the picture is put, afterwards it either covers the view or sits centred in it.
  const offsets = [-5000, -801, -800, -400, -1, 0, 1, 37.5, 400, 5000];
  for (const [name, { view, box }] of Object.entries(CASES)) {
    for (const z of [1, 1.01, 1.125, 1.5, 2, 3.3, 4]) {
      for (const x of offsets) {
        for (const y of offsets) {
          const t = clampView({ z, x, y }, view, box);
          const what = `${name} ${z}x from ${x},${y}`;
          plainNumbers(t, what);
          const a = seenAt({ x: 0, y: 0 }, t, box);
          const b = seenAt({ x: box.w, y: box.h }, t, box);
          for (const [lo, hi, size, axis] of [[a.x, b.x, view.w, 'across'], [a.y, b.y, view.h, 'down']]) {
            if (hi - lo > size + 1e-9) assert.ok(lo <= 1e-9 && hi >= size - 1e-9, `${what} covers ${axis}`);
            else near(lo, size - hi, `${what} centred ${axis}`);
          }
          // Clamping again changes nothing.
          assert.deepEqual(clampView(t, view, box), t, what);
        }
      }
    }
  }
});

test('panning_moves_the_picture_and_stops_at_each_edge', () => {
  const { view, box } = WIDE;
  const t = { z: 2, x: -400, y: -225 }; // 2x, looking at the middle
  assert.deepEqual(panBy(t, 30, -20, view, box), { z: 2, x: -370, y: -245 });
  // Past the left, right, top and bottom edges.
  assert.deepEqual(panBy(t, 10_000, 0, view, box), { z: 2, x: 0, y: -225 });
  assert.deepEqual(panBy(t, -10_000, 0, view, box), { z: 2, x: -800, y: -225 });
  assert.deepEqual(panBy(t, 0, 10_000, view, box), { z: 2, x: -400, y: 0 });
  assert.deepEqual(panBy(t, 0, -10_000, view, box), { z: 2, x: -400, y: -450 });
  // One pixel short of an edge, and one past it.
  assert.deepEqual(panBy(t, 399, 224, view, box), { z: 2, x: -1, y: -1 });
  assert.deepEqual(panBy(t, 401, 226, view, box), { z: 2, x: 0, y: 0 });
  assert.deepEqual(panBy(t, -401, -226, view, box), { z: 2, x: -800, y: -450 });
  // A drag in small steps ends where one long drag does.
  let stepped = t;
  for (let i = 0; i < 100; i++) stepped = panBy(stepped, 9, 7, view, box);
  assert.deepEqual(stepped, panBy(t, 900, 700, view, box));
  // The value handed in is not written to.
  assert.deepEqual(t, { z: 2, x: -400, y: -225 });
});

test('panning_does_nothing_while_the_whole_desktop_is_seen', () => {
  for (const [name, { view, box }] of Object.entries(CASES)) {
    assert.deepEqual(panBy(UNZOOMED, 120, -80, view, box), { z: 1, x: 0, y: 0 }, name);
  }
  // With bars on the sides at 1.0625x there is room down but none across.
  assert.deepEqual(panBy({ z: 1.0625, x: -25, y: -20 }, 25, -5, SIDES.view, SIDES.box), { z: 1.0625, x: -25, y: -25 });
});

test('a_double_tap_goes_to_2x_at_the_point_and_back_to_the_whole_desktop', () => {
  const { view, box } = WIDE;
  const point = { x: 600, y: 100 };
  const zoomed = doubleTap(UNZOOMED, point, view, box);
  assert.deepEqual(zoomed, { z: 2, x: -600, y: -100 });
  // What was under the finger still is.
  assert.deepEqual(seenAt(under(point, UNZOOMED, box), zoomed, box), point);
  assert.deepEqual(doubleTap(zoomed, { x: 30, y: 400 }, view, box), { z: 1, x: 0, y: 0 });
  // Out from any zoom, wherever the tap.
  for (const t of [{ z: 1.2, x: -10, y: -10 }, { z: 3.3, x: -900, y: -500 }, { z: 4, x: -2400, y: -1350 }]) {
    assert.deepEqual(doubleTap(t, point, view, box), { z: 1, x: 0, y: 0 });
  }
  // At a corner, and in the other two cases.
  assert.deepEqual(doubleTap(UNZOOMED, { x: 800, y: 450 }, view, box), { z: 2, x: -800, y: -450 });
  assert.deepEqual(doubleTap(UNZOOMED, { x: 450, y: 225 }, SIDES.view, SIDES.box), { z: 2, x: -400, y: -225 });
  assert.deepEqual(doubleTap(UNZOOMED, { x: 200, y: 400 }, TALL.view, TALL.box), { z: 2, x: -200, y: -112.5 });
  // The result is the caller's own, not the shared constant.
  assert.notEqual(doubleTap(zoomed, point, view, box), UNZOOMED);
});

test('empty_sizes_never_give_nan', () => {
  const point = { x: 10, y: 10 };
  for (const empty of EMPTY) {
    const noBox = fitBox(empty, PICTURE);
    const pairs = [[empty, WIDE.box], [WIDE.view, noBox], [empty, noBox], [WIDE.view, empty]];
    for (const [view, box] of pairs) {
      for (const t of [UNZOOMED, { z: 3, x: -40, y: 12 }, { z: Number.NaN, x: Number.NaN, y: undefined }]) {
        const results = [clampView(t, view, box), zoomAt(t, 2, point, view, box), zoomAt(t, 0, point, view, box),
          panBy(t, 5, 5, view, box), doubleTap(t, point, view, box)];
        for (const r of results) {
          plainNumbers(r, 'empty');
          assert.deepEqual([r.x, r.y], [0, 0]);
          assert.ok(r.z >= ZOOM_MIN && r.z <= ZOOM_MAX);
        }
      }
    }
  }
  // A factor or a drag that is no number changes nothing.
  for (const bad of [0, -2, Number.NaN, Infinity, undefined]) {
    assert.deepEqual(zoomAt({ z: 2, x: -300, y: -200 }, bad, point, WIDE.view, WIDE.box), { z: 2, x: -300, y: -200 }, String(bad));
  }
  assert.deepEqual(panBy({ z: 2, x: -300, y: -200 }, Number.NaN, undefined, WIDE.view, WIDE.box), { z: 2, x: -300, y: -200 });
});

test('a_missing_zoom_or_point_never_throws', () => {
  const point = { x: 400, y: 225 };
  // No zoom at all reads as the whole desktop.
  for (const t of [null, undefined, {}]) {
    assert.deepEqual(clampView(t, WIDE.view, WIDE.box), { ...UNZOOMED });
    assert.deepEqual(panBy(t, 5, 5, WIDE.view, WIDE.box), { ...UNZOOMED });
    assert.deepEqual(zoomAt(t, 2, point, WIDE.view, WIDE.box), zoomAt(UNZOOMED, 2, point, WIDE.view, WIDE.box));
    assert.deepEqual(doubleTap(t, point, WIDE.view, WIDE.box), doubleTap(UNZOOMED, point, WIDE.view, WIDE.box));
  }
  // With no point to hold on to, the zoom still happens, and the result is one the page may show.
  for (const none of [null, undefined, {}, { x: Number.NaN, y: 5 }]) {
    for (const { view, box } of Object.values(CASES)) {
      const zoomed = zoomAt({ z: 1.5, x: -20, y: -10 }, 2, none, view, box);
      plainNumbers(zoomed, 'no point');
      assert.equal(zoomed.z, 3);
      assert.deepEqual(clampView(zoomed, view, box), zoomed);
      const tapped = doubleTap(UNZOOMED, none, view, box);
      plainNumbers(tapped, 'no point');
      assert.equal(tapped.z, ZOOM_TAP);
    }
  }
});

test('the_pointer_is_drawn_at_its_place_less_the_hot_spot', () => {
  // A 1920 x 1080 desktop shown 960 wide: half size.
  const desktop = { w: 1920, h: 1080 };
  const box = { x: 0, y: 0, w: 960, h: 540 };
  const arrow = { w: 32, h: 32, hx: 0, hy: 0 };
  const cross = { w: 32, h: 24, hx: 16, hy: 12 };
  assert.deepEqual(pointerBox({ x: 100, y: 200 }, arrow, desktop, box), { left: 50, top: 100, width: 16, height: 16 });
  assert.deepEqual(pointerBox({ x: 100, y: 200 }, cross, desktop, box), { left: 42, top: 94, width: 16, height: 12 });
  // The pixel pointed at is the same for both shapes: the place, scaled.
  for (const shape of [arrow, cross]) {
    const b = pointerBox({ x: 100, y: 200 }, shape, desktop, box);
    assert.deepEqual([b.left + shape.hx * 0.5, b.top + shape.hy * 0.5], [50, 100]);
  }
  // The desktop's corners land on the picture's corners.
  assert.deepEqual(pointerBox({ x: 0, y: 0 }, arrow, desktop, box), { left: 0, top: 0, width: 16, height: 16 });
  const corner = pointerBox({ x: 1920, y: 1080 }, arrow, desktop, box);
  assert.deepEqual([corner.left, corner.top], [box.w, box.h]);
  // A hot spot at the left edge puts part of the shape outside the picture: that is where it belongs.
  assert.deepEqual(pointerBox({ x: 0, y: 0 }, cross, desktop, box), { left: -8, top: -6, width: 16, height: 12 });
  assert.deepEqual(pointerBox({ x: -20, y: -10 }, arrow, desktop, box), { left: -10, top: -5, width: 16, height: 16 });
});

test('the_pointer_is_placed_inside_the_picture_whatever_the_bars', () => {
  // The layer is a child of the picture element: its bars and its zoom are not part of the sum.
  const desktop = { w: 1280, h: 720 };
  const shape = { w: 16, h: 16, hx: 8, hy: 8 };
  const expected = { left: (640 - 8) * 0.625, top: (360 - 8) * 0.625, width: 10, height: 10 };
  assert.deepEqual(pointerBox({ x: 640, y: 360 }, shape, desktop, WIDE.box), expected);
  assert.deepEqual(pointerBox({ x: 640, y: 360 }, shape, desktop, SIDES.box), expected);
  assert.deepEqual(pointerBox({ x: 640, y: 360 }, shape, desktop, TALL.box), { left: 197.5, top: 110, width: 5, height: 5 });
  // Shown one to one.
  assert.deepEqual(
    pointerBox({ x: 300, y: 40 }, { w: 48, h: 48, hx: 3, hy: 5 }, desktop, { x: 0, y: 0, w: 1280, h: 720 }),
    { left: 297, top: 35, width: 48, height: 48 },
  );
});

test('no_pointer_without_a_desktop_a_picture_a_place_or_a_shape', () => {
  const pos = { x: 10, y: 10 };
  const shape = { w: 32, h: 32, hx: 0, hy: 0 };
  const desktop = { w: 1280, h: 720 };
  for (const empty of EMPTY) {
    assert.equal(pointerBox(pos, shape, empty, WIDE.box), null); // "hello" says 0 x 0 when there is no monitor
    assert.equal(pointerBox(pos, shape, desktop, empty), null);
    assert.equal(pointerBox(pos, shape, desktop, fitBox(empty, PICTURE)), null);
  }
  assert.equal(pointerBox(null, shape, desktop, WIDE.box), null);
  assert.equal(pointerBox(undefined, shape, desktop, WIDE.box), null);
  assert.equal(pointerBox(pos, null, desktop, WIDE.box), null);
  assert.equal(pointerBox(pos, undefined, desktop, WIDE.box), null);
  // A place or a shape with a number missing is not drawn, rather than drawn at no place.
  for (const bad of [undefined, null, Number.NaN, Infinity, '3']) {
    assert.equal(pointerBox({ x: bad, y: 10 }, shape, desktop, WIDE.box), null, `x ${bad}`);
    assert.equal(pointerBox({ x: 10, y: bad }, shape, desktop, WIDE.box), null, `y ${bad}`);
    for (const field of ['w', 'h', 'hx', 'hy']) {
      assert.equal(pointerBox(pos, { ...shape, [field]: bad }, desktop, WIDE.box), null, `${field} ${bad}`);
    }
  }
});

test('with control on the pointer is never drawn under 14 px tall on the screen, its hot spot still on its place', () => {
  assert.equal(POINTER_LEAST, 14);
  // A 1920 x 1080 desktop shown 640 wide: a third. A 32 px shape is 10.67 px tall there.
  const desktop = { w: 1920, h: 1080 };
  const box = { x: 80, y: 0, w: 640, h: 360 };
  const shape = { w: 24, h: 32, hx: 4, hy: 2 };
  const pos = { x: 960, y: 540 };
  for (const z of [1, 1.2, 2, 4]) {
    const b = pointerBox(pos, shape, desktop, box, POINTER_LEAST, z);
    // On the screen the layer is scaled by the zoom: at least 14 px tall, never smaller than stage 1 draws it.
    const tall = b.height * z;
    assert.ok(Math.abs(tall - Math.max(POINTER_LEAST, (32 / 3) * z)) < 1e-9, `${z}: ${tall} px tall`);
    assert.ok(Math.abs(b.width / b.height - 24 / 32) < 1e-12, 'the shape keeps its shape');
    // The hot spot is still on the place.
    const k = b.width / shape.w;
    assert.ok(Math.abs(b.left + shape.hx * k - 320) < 1e-9 && Math.abs(b.top + shape.hy * k - 180) < 1e-9, `${z}: the hot spot`);
  }
  // Big enough already: stage 1's box, exactly.
  assert.deepEqual(pointerBox(pos, shape, desktop, box, POINTER_LEAST, 2), pointerBox(pos, shape, desktop, box));
  // Left out, either, it is stage 1's; a zoom that is no number counts as 1.
  assert.deepEqual(pointerBox(pos, shape, desktop, box, undefined, 4), pointerBox(pos, shape, desktop, box));
  assert.deepEqual(pointerBox(pos, shape, desktop, box, POINTER_LEAST, Number.NaN), pointerBox(pos, shape, desktop, box, POINTER_LEAST, 1));
  // A shape with no height is drawn as stage 1 draws it, and missing numbers are still nothing.
  assert.deepEqual(pointerBox(pos, { ...shape, h: 0 }, desktop, box, POINTER_LEAST, 1), pointerBox(pos, { ...shape, h: 0 }, desktop, box));
  assert.equal(pointerBox(pos, shape, { w: 0, h: 0 }, box, POINTER_LEAST, 1), null);
});

// ---- The delay figure -----------------------------------------------------------

// A made-up pair of clocks: the helper's reads AHEAD ms more than the page's steady clock.
const AHEAD = 500_000;
const WRAP = 2 ** 32; // the time stamp on the wire is the low 32 bits of a 90 kHz count
/** The 32-bit stamp of a frame captured at `ms` on the helper's clock. */
const stampOf = (ms) => Math.round(ms * 90) % WRAP;
const nearMs = (a, b, what) => assert.ok(a !== null && Math.abs(a - b) < 1e-4, `${what}: ${a} is not ${b}`);
/** An exchange with a given round trip and a given error in its offset. */
const ex = (rtt, error = 0) => ({ rtt, offset: AHEAD + error });

test('a_clock_exchange_gives_the_round_trip_and_the_offset', () => {
  // Out in 4 ms, back in 4 ms: ping at 1000, the helper stamps it at 1004 on the page's clock, pong read at 1008.
  assert.deepEqual(exchange(1000, 1004 + AHEAD, 1008), { rtt: 8, offset: AHEAD });
  // No trip time at all.
  assert.deepEqual(exchange(1000, 1000 + AHEAD, 1000), { rtt: 0, offset: AHEAD });
  // The helper's clock can be the smaller one: it counts from its own start.
  assert.deepEqual(exchange(90_000, 12.5, 90_003), { rtt: 3, offset: 12.5 - 90_001.5 });
  // Fractions of a ms, as both clocks have them.
  const fine = exchange(2000.25, 2000.35 + AHEAD, 2000.45);
  nearMs(fine.rtt, 0.2, 'rtt');
  nearMs(fine.offset, AHEAD, 'offset');
  // A lopsided trip (1 ms out, 7 ms back) is off by 3 ms: never more than half the round trip.
  const lopsided = exchange(1000, 1001 + AHEAD, 1008);
  assert.deepEqual(lopsided, { rtt: 8, offset: AHEAD - 3 });
  assert.ok(Math.abs(lopsided.offset - AHEAD) <= lopsided.rtt / 2);
});

test('the_last_ten_exchanges_are_kept_newest_last', () => {
  assert.equal(EXCHANGES, 10);
  assert.ok(SPEC.includes('Of the last ten exchanges it trusts the one with the shortest round trip.'));
  let list = Object.freeze([]);
  for (let i = 1; i <= 13; i++) {
    const next = keepExchange(list, ex(i));
    assert.notEqual(next, list);
    assert.equal(next.length, Math.min(i, 10));
    assert.deepEqual(next.at(-1), ex(i));
    list = Object.freeze(next); // the next call must not write to it
  }
  assert.deepEqual(list.map((e) => e.rtt), [4, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
});

test('an_exchange_that_cannot_be_right_is_not_kept', () => {
  const list = Object.freeze([ex(5)]);
  for (const bad of [
    { rtt: Number.NaN, offset: 1 }, { rtt: 5, offset: Number.NaN }, { rtt: -1, offset: 1 }, { rtt: Infinity, offset: 1 },
    { rtt: 5, offset: Infinity }, { rtt: 5 }, {}, null, undefined, exchange(1000, undefined, 1008), exchange(1008, AHEAD, 1000),
  ]) assert.equal(keepExchange(list, bad), list);
  assert.deepEqual(keepExchange(list, ex(0)), [ex(5), ex(0)]);
});

test('the_best_exchange_is_the_one_with_the_shortest_round_trip', () => {
  assert.equal(bestExchange([]), null);
  assert.deepEqual(bestExchange([ex(7, 2)]), ex(7, 2));
  const list = [ex(9, 4), ex(4, -1.5), ex(7, 3), ex(1.5, 0.5), ex(8, -3), ex(4, 2)];
  assert.deepEqual(bestExchange(list), ex(1.5, 0.5));
  // Of two equally short ones the newer is trusted: clocks drift.
  assert.deepEqual(bestExchange([ex(3, 1), ex(6, 0), ex(3, -1)]), ex(3, -1));
  assert.deepEqual(bestExchange([ex(6, 0), ex(3, 1), ex(3, -1), ex(6, 5)]), ex(3, -1));
  assert.deepEqual(list.length, 6); // not sorted in place, not shortened
  assert.deepEqual(list[0], ex(9, 4));
});

test('best_of_ten_a_short_one_counts_until_ten_newer_have_come', () => {
  // Five quick pings at the start, one of them lucky, then one every 2 s over a slower path.
  let list = [];
  for (const e of [ex(6, 2), ex(0.2, 0.05), ex(5, -2), ex(7, 3), ex(6, 1)]) list = keepExchange(list, e);
  assert.deepEqual(bestExchange(list), ex(0.2, 0.05));
  for (let i = 0; i < 6; i++) {
    list = keepExchange(list, ex(4 + i, i));
    assert.deepEqual(bestExchange(list), ex(0.2, 0.05), `after ${i + 1} more`);
  }
  // Now the lucky one is the oldest of the ten...
  assert.equal(list.length, 10);
  assert.deepEqual(list[0], ex(0.2, 0.05));
  // ...and the next exchange pushes it out. The best of the ten that are left takes over.
  list = keepExchange(list, ex(12, 6));
  assert.equal(list.length, 10);
  assert.deepEqual(bestExchange(list), ex(4, 0));
});

test('frame_delay_runs_from_capture_to_the_expected_display', () => {
  // Captured at 600 000 ms on the helper's clock, to be shown 38 ms later on the page's.
  const rtp = stampOf(600_000);
  assert.equal(rtp, 54_000_000);
  assert.equal(frameDelayMs(rtp, 600_038 - AHEAD, AHEAD), 38);
  assert.equal(frameDelayMs(rtp, 600_000 - AHEAD, AHEAD), 0);
  nearMs(frameDelayMs(rtp, 600_016.7 - AHEAD, AHEAD), 16.7, 'one frame');
  // A clock offset that is a little off can put the display before the capture: a small negative.
  assert.equal(frameDelayMs(rtp, 599_995 - AHEAD, AHEAD), -5);
  // The offset may be negative, and the page's clock the larger one.
  assert.equal(frameDelayMs(stampOf(2000), 902_040, -900_000), 40);
  // With the offset an exchange gives.
  const { offset } = exchange(100_000, 100_002 + AHEAD, 100_004);
  assert.equal(frameDelayMs(stampOf(100_010 + AHEAD), 100_048, offset), 38);
});

test('frame_delay_crosses_the_32_bit_wrap_both_ways', () => {
  const wrapMs = WRAP / 90; // about 13 hours and 15 minutes after the helper's time base
  // Captured 10 ms before the stamp wraps, shown 30 ms after it has.
  const before = WRAP - 900;
  nearMs(frameDelayMs(before, wrapMs + 30 - AHEAD, AHEAD), 40, 'capture before the wrap');
  // The stamp wrapped, but the display time worked out a little before the wrap: still a small negative.
  nearMs(frameDelayMs(450, wrapMs - 5 - AHEAD, AHEAD), -10, 'display before the wrap');
  // Right at the edges.
  nearMs(frameDelayMs(WRAP - 1, wrapMs - AHEAD, AHEAD), 1 / 90, 'last stamp');
  nearMs(frameDelayMs(0, wrapMs - AHEAD, AHEAD), 0, 'first stamp after the wrap');
  nearMs(frameDelayMs(0, wrapMs + 38 - AHEAD, AHEAD), 38, 'first stamp, shown later');
  // Long after: the helper has been up for days, and the stamp has wrapped several times.
  for (const wraps of [1, 2, 5, 40]) {
    for (const delay of [-40, 0, 16.7, 38, 250, 9000]) {
      for (const into of [0.5, 12_345, wrapMs - 20, wrapMs - 0.1]) {
        const captured = wraps * wrapMs + into;
        nearMs(frameDelayMs(stampOf(captured), captured + delay - AHEAD, AHEAD), delay, `${wraps} wraps, ${into} in, ${delay}`);
      }
    }
  }
});

test('no_delay_without_a_clock_exchange_or_a_stamp', () => {
  // Until the first exchange completes there is no offset, and the pill shows a dash.
  for (const offset of [null, undefined, Number.NaN, Infinity]) assert.equal(frameDelayMs(54_000_000, 100_038, offset), null);
  for (const rtp of [null, undefined, Number.NaN, '54000000']) assert.equal(frameDelayMs(rtp, 100_038, AHEAD), null);
  for (const shownAt of [null, undefined, Number.NaN]) assert.equal(frameDelayMs(54_000_000, shownAt, AHEAD), null);
  assert.equal(pillText({ height: 1080, fps: 60, delayMs: medianDelay([], 1000), mbps: 24 }), '1080p · 60 fps · – · 24 Mb/s');
});

test('delay_samples_are_kept_for_a_second_and_only_when_plausible', () => {
  let samples = Object.freeze([]);
  const add = (at, ms) => { samples = Object.freeze(keepSample(samples, { at, ms })); };
  add(1000, 38);
  add(1500, 40);
  add(2000, 36);
  assert.deepEqual(samples, [{ at: 1000, ms: 38 }, { at: 1500, ms: 40 }, { at: 2000, ms: 36 }]); // exactly a second old stays
  add(2001, 39);
  assert.deepEqual(samples.map((s) => s.at), [1500, 2000, 2001]); // older than a second goes
  add(9000, 41);
  assert.deepEqual(samples, [{ at: 9000, ms: 41 }]);
  // The limits of "plausible": 50 ms early to 10 s late.
  for (const ms of [-50, 0, 10_000]) assert.deepEqual(keepSample(samples, { at: 9100, ms }).at(-1), { at: 9100, ms }, String(ms));
  for (const ms of [-50.01, -4000, 10_000.01, 1e9, Number.NaN, Infinity, null, undefined]) {
    assert.equal(keepSample(samples, { at: 9100, ms }), samples, String(ms));
  }
  // What frameDelayMs gives before the first exchange is simply not kept.
  assert.equal(keepSample(samples, { at: 9100, ms: frameDelayMs(54_000_000, 100_038, null) }), samples);
  for (const bad of [null, undefined, {}, { ms: 38 }, { at: Number.NaN, ms: 38 }]) assert.equal(keepSample(samples, bad), samples);
});

test('the_delay_shown_is_the_median_of_the_last_second', () => {
  const at = (ms, i) => ({ at: 5000 + i * 100, ms });
  assert.equal(medianDelay([], 5000), null);
  assert.equal(medianDelay([at(38, 0)], 5000), 38);
  assert.equal(medianDelay([40, 36, 38].map(at), 5200), 38); // odd: the middle one, whatever the order
  assert.equal(medianDelay([40, 36, 38, 44].map(at), 5300), 39); // even: between the middle two
  // One late frame doesn't move it, as it would a mean.
  assert.equal(medianDelay([38, 37, 400, 39, 38].map(at), 5400), 38);
  // It can be negative here. The pill shows that as 0.
  assert.equal(medianDelay([-20, -10, -30].map(at), 5200), -20);
  assert.equal(pillText({ height: 1080, fps: 60, delayMs: -20, mbps: 24 }), '1080p · 60 fps · 0 ms · 24 Mb/s');
  // Only the last second counts, though older samples may still be in the list.
  const samples = [{ at: 1000, ms: 900 }, { at: 3999, ms: 900 }, { at: 4000, ms: 30 }, { at: 4500, ms: 50 }, { at: 5000, ms: 40 }];
  assert.equal(medianDelay(samples, 5000), 40);
  assert.equal(medianDelay(samples, 5001), 45);
  assert.equal(medianDelay(samples, 6000), 40);
  assert.equal(medianDelay(samples, 6001), null); // frames stopped: a dash, not an old figure
  assert.deepEqual(samples.map((s) => s.ms), [900, 900, 30, 50, 40]); // not sorted in place
});

test('from_pings_and_frames_to_the_figure_in_the_pill', () => {
  // Ten exchanges with trips of 1 to 10 ms, each lopsided by a quarter of its round trip.
  let list = [];
  for (const rtt of [6, 3, 9, 1, 10, 4, 8, 2, 7, 5]) {
    const t0 = 1000 + rtt * 200;
    list = keepExchange(list, exchange(t0, t0 + rtt / 4 + AHEAD, t0 + rtt));
  }
  const best = bestExchange(list);
  assert.equal(best.rtt, 1);
  assert.equal(best.offset, AHEAD - 0.25);
  // A second of frames at 60 a second, each shown 38 ms after its capture, give or take 2 ms.
  let samples = [];
  for (let i = 0; i < 60; i++) {
    const captured = 700_000 + (i * 1000) / 60;
    const shownAt = captured + 38 + ((i % 5) - 2) - AHEAD;
    samples = keepSample(samples, { at: shownAt, ms: frameDelayMs(stampOf(captured), shownAt, best.offset) });
  }
  assert.equal(samples.length, 60);
  const median = medianDelay(samples, samples.at(-1).at);
  nearMs(median, 38 - 0.25, 'median'); // off by the offset's error, under half the best round trip
  assert.equal(pillText({ height: 1080, fps: 60, delayMs: median, mbps: 24 }), '1080p · 60 fps · 38 ms · 24 Mb/s');
});

// ---- The stats and the pill ------------------------------------------------------

/** Two readings of the receiver's statistics, a second apart: 60 frames, 24 Mb. */
const READ_1 = { at: 10_000, frames: 600, bytes: 30_000_000, decoded: 600, decodeTime: 0.138, bufferDelay: 5.4, bufferCount: 600 };
const READ_2 = { at: 11_000, frames: 660, bytes: 33_000_000, decoded: 660, decodeTime: 0.1518, bufferDelay: 5.94, bufferCount: 660 };

test('rates_from_two_readings', () => {
  const r = rates(READ_1, READ_2);
  assert.deepEqual(Object.keys(r), ['fps', 'mbps', 'decodeMs', 'bufferMs']);
  assert.equal(r.fps, 60);
  assert.equal(r.mbps, 24);
  nearMs(r.decodeMs, 0.23, 'decode'); // 13.8 ms for 60 frames
  nearMs(r.bufferMs, 9, 'buffer');
  // Per second, whatever the time between the readings.
  const half = { ...READ_2, at: 10_500 };
  assert.equal(rates(READ_1, half).fps, 120);
  assert.equal(rates(READ_1, half).mbps, 48);
  nearMs(rates(READ_1, half).decodeMs, 0.23, 'decode'); // a time per frame is no rate
  const two = { ...READ_2, at: 12_000 };
  assert.equal(rates(READ_1, two).fps, 30);
  assert.equal(rates(READ_1, two).mbps, 12);
  // A decode that took no measurable time is 0, not unknown.
  assert.equal(rates(READ_1, { ...READ_2, decodeTime: READ_1.decodeTime }).decodeMs, 0);
});

test('a_figure_is_unknown_when_its_count_did_not_move_or_no_time_passed', () => {
  const none = { fps: null, mbps: null, decodeMs: null, bufferMs: null };
  // The first reading has nothing before it.
  assert.deepEqual(rates(null, READ_2), none);
  assert.deepEqual(rates(undefined, READ_2), none);
  assert.deepEqual(rates(READ_1, null), none);
  // No time passed, or the clock went back.
  assert.deepEqual(rates(READ_1, { ...READ_2, at: READ_1.at }), none);
  assert.deepEqual(rates(READ_1, { ...READ_2, at: READ_1.at - 1 }), none);
  assert.deepEqual(rates(READ_1, { ...READ_2, at: Number.NaN }), none);
  // The same reading twice.
  assert.deepEqual(rates(READ_1, READ_1), none);
  // One count stands still (frames stop on purpose while the PC is locked): only its figures go.
  const stopped = rates(READ_1, { ...READ_2, frames: 600, decoded: 600, bufferCount: 600 });
  assert.deepEqual(stopped, { fps: null, mbps: 24, decodeMs: null, bufferMs: null });
  assert.equal(rates(READ_1, { ...READ_2, bytes: READ_1.bytes }).mbps, null);
  assert.equal(rates(READ_1, { ...READ_2, bytes: READ_1.bytes }).fps, 60);
  // A count that went back (a new receiver) or is missing gives no figure, and no NaN.
  const reset = rates(READ_1, { at: 11_000, frames: 12, bytes: 4000, decoded: 12, decodeTime: 0.003, bufferDelay: 0.1, bufferCount: 12 });
  assert.deepEqual(reset, none);
  assert.deepEqual(rates(READ_1, { at: 11_000, frames: 660 }), { fps: 60, mbps: null, decodeMs: null, bufferMs: null });
  assert.deepEqual(rates({ at: 10_000 }, { at: 11_000 }), none);
  assert.deepEqual(rates(READ_1, { ...READ_2, decodeTime: Number.NaN, bufferDelay: 5.0 }), { fps: 60, mbps: 24, decodeMs: null, bufferMs: null });
});

test('the_pill_reads_as_the_spec_shows_it', () => {
  const text = pillText({ height: 1080, fps: 60, delayMs: 38, mbps: 24 });
  assert.equal(text, '1080p · 60 fps · 38 ms · 24 Mb/s');
  assert.ok(SPEC.includes(`For example ${text}.`));
  assert.equal(pillText({ height: 720, fps: 30, delayMs: 5, mbps: 3 }), '720p · 30 fps · 5 ms · 3 Mb/s');
  // Whole numbers.
  assert.equal(pillText({ height: 1080, fps: 59.6, delayMs: 37.5, mbps: 23.49 }), '1080p · 60 fps · 38 ms · 23 Mb/s');
  assert.equal(pillText({ height: 1080, fps: 0.2, delayMs: 0.4, mbps: 0.04 }), '1080p · 0 fps · 0 ms · 0 Mb/s');
  // Never a minus sign.
  assert.equal(pillText({ height: 1080, fps: 60, delayMs: -0.2, mbps: 24 }), '1080p · 60 fps · 0 ms · 24 Mb/s');
  assert.equal(pillText({ height: 1080, fps: 60, delayMs: -45, mbps: 24 }), '1080p · 60 fps · 0 ms · 24 Mb/s');
});

test('a_part_the_pill_does_not_know_is_a_dash', () => {
  assert.equal(pillText({ height: null, fps: null, delayMs: null, mbps: null }), '– · – · – · –');
  assert.equal(pillText({}), '– · – · – · –');
  assert.equal(pillText(), '– · – · – · –');
  assert.equal(pillText(null), '– · – · – · –');
  assert.equal(pillText({ height: 1080, fps: 60, delayMs: null, mbps: 24 }), '1080p · 60 fps · – · 24 Mb/s');
  assert.equal(pillText({ height: 1080, fps: null, delayMs: 38, mbps: null }), '1080p · – · 38 ms · –');
  assert.equal(pillText({ height: undefined, fps: Number.NaN, delayMs: Infinity, mbps: -Infinity }), '– · – · – · –');
  assert.equal(pillText({ height: '1080', fps: '60', delayMs: true, mbps: {} }), '– · – · – · –');
  // What rates gives for a first reading goes straight in.
  const { fps, mbps } = rates(null, READ_2);
  assert.equal(pillText({ height: 1080, fps, delayMs: 38, mbps }), '1080p · – · 38 ms · –');
});

test('the_detail_sheet_has_its_eight_rows_in_order', () => {
  const rows = sheetRows({ decodeMs: 0.23, bufferMs: 9.4, dropped: 0, lost: 2, rttMs: 3.2, encMs: 5.31, estBps: 24_300_000, tapMs: 62.6 });
  assert.deepEqual(rows, [
    ['Decode time', '0.2 ms'],
    ['Buffer time', '9 ms'],
    ['Dropped frames', '0'],
    ['Lost packets', '2'],
    ['Round trip', '3 ms'],
    ['PC encode time', '5.3 ms'],
    ['PC bitrate estimate', '24 Mb/s'],
    ['Tap to picture', '63 ms'],
  ]);
  // Straight from the page's own figures.
  const { decodeMs, bufferMs } = rates(READ_1, READ_2);
  const live = sheetRows({ decodeMs, bufferMs, dropped: 0, lost: 0, rttMs: bestExchange([ex(0.2)]).rtt, encMs: 9.68, estBps: 15_000_000 });
  assert.deepEqual(live.map(([, value]) => value), ['0.2 ms', '9 ms', '0', '0', '0 ms', '9.7 ms', '15 Mb/s', '–']);
});

test('a_row_the_sheet_does_not_know_is_a_dash', () => {
  const labels = ['Decode time', 'Buffer time', 'Dropped frames', 'Lost packets', 'Round trip', 'PC encode time', 'PC bitrate estimate', 'Tap to picture'];
  for (const figures of [undefined, null, {}, { decodeMs: null, bufferMs: null, dropped: null, lost: null, rttMs: null, encMs: null, estBps: null },
    { decodeMs: Number.NaN, bufferMs: Infinity, dropped: undefined, lost: '3', rttMs: Number.NaN, encMs: -Infinity, estBps: Number.NaN }]) {
    assert.deepEqual(sheetRows(figures), labels.map((label) => [label, '–']));
  }
  // One known figure among unknown ones.
  assert.deepEqual(sheetRows({ lost: 7 })[3], ['Lost packets', '7']);
  assert.deepEqual(sheetRows({ lost: 7 })[2], ['Dropped frames', '–']);
  // Nothing reads as less than nothing: Chrome can count lost packets below zero.
  const low = sheetRows({ decodeMs: -0.01, bufferMs: -1, dropped: -0, lost: -3, rttMs: -0.4, encMs: 0, estBps: 0, tapMs: -1 });
  assert.deepEqual(low.map(([, value]) => value), ['0.0 ms', '0 ms', '0', '0', '0 ms', '0.0 ms', '0 Mb/s', '0 ms']);
});

// ---- Stage 2: the view's point and the desktop's pixel ------------------------------

/** A small seeded generator of our own, so a failing case can be run again exactly. */
function seeded(seed) {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6D2B79F5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const whole = (rand, low, high) => low + Math.floor(rand() * (high - low + 1));

test('toDesktop and toView map a point of the view and a desktop place, with no rounding and no keeping within', () => {
  const { view, box } = WIDE;
  assert.deepEqual(toDesktop({ x: 400, y: 225 }, UNZOOMED, PICTURE, box), { x: 640, y: 360, inside: true });
  assert.deepEqual(toDesktop({ x: 0, y: 0 }, UNZOOMED, PICTURE, box), { x: 0, y: 0, inside: true });
  // The picture's far edge is past its last pixel.
  assert.deepEqual(toDesktop({ x: 800, y: 450 }, UNZOOMED, PICTURE, box), { x: 1280, y: 720, inside: false });
  // Zoomed 2x around (300, 200): the point stays on the same place of the desktop.
  const t = zoomAt(UNZOOMED, 2, { x: 300, y: 200 }, view, box);
  assert.deepEqual(toDesktop({ x: 300, y: 200 }, t, PICTURE, box), { x: 480, y: 320, inside: true });
  assert.deepEqual(toView({ x: 480, y: 320 }, t, PICTURE, box), { x: 300, y: 200 });
  // In a bar beside the picture: a place off the desktop, kept as it is.
  assert.deepEqual(toDesktop({ x: 25, y: 100 }, UNZOOMED, PICTURE, SIDES.box), { x: -40, y: 160, inside: false });
  assert.deepEqual(toView({ x: -40, y: 160 }, UNZOOMED, PICTURE, SIDES.box), { x: 25, y: 100 });
  // Fractions stay fractions.
  assert.deepEqual(toDesktop({ x: 100.25, y: 0.5 }, UNZOOMED, PICTURE, box), { x: 160.4, y: 0.8, inside: true });
});

test('wirePlace gives the whole pixel: floor, then kept within 0 to w - 1 and 0 to h - 1', () => {
  const desktop = { w: 1920, h: 1080 };
  assert.deepEqual(wirePlace({ x: 959.999, y: 0.2 }, desktop), { x: 959, y: 0 });
  assert.deepEqual(wirePlace({ x: 960, y: 540 }, desktop), { x: 960, y: 540 });
  assert.deepEqual(wirePlace({ x: -0.5, y: 1080 }, desktop), { x: 0, y: 1079 });
  assert.deepEqual(wirePlace({ x: 1920, y: -1e9 }, desktop), { x: 1919, y: 0 });
  assert.deepEqual(wirePlace({ x: -0, y: 1e12 }, desktop), { x: 0, y: 1079 });
  assert.ok(!Object.is(wirePlace({ x: -0, y: 0 }, desktop).x, -0));
  // The page's fast places, signed 16-bit and maybe off the picture, become an aim on it.
  assert.deepEqual(wirePlace({ x: -32768, y: 32767 }, desktop), { x: 0, y: 1079 });
});

test('a missing size or number gives null, as pointerBox does', () => {
  const { box } = WIDE;
  for (const empty of EMPTY) {
    assert.equal(toDesktop({ x: 1, y: 1 }, UNZOOMED, empty, box), null);
    assert.equal(toDesktop({ x: 1, y: 1 }, UNZOOMED, PICTURE, empty), null);
    assert.equal(toView({ x: 1, y: 1 }, UNZOOMED, empty, box), null);
    assert.equal(toView({ x: 1, y: 1 }, UNZOOMED, PICTURE, empty), null);
    assert.equal(wirePlace({ x: 1, y: 1 }, empty), null);
  }
  for (const point of [null, undefined, {}, { x: 1 }, { x: Number.NaN, y: 1 }, { x: 1, y: Infinity }]) {
    assert.equal(toDesktop(point, UNZOOMED, PICTURE, box), null);
    assert.equal(toView(point, UNZOOMED, PICTURE, box), null);
    assert.equal(wirePlace(point, PICTURE), null);
  }
  for (const t of [null, undefined, {}, { z: 1, x: 0 }, { z: 0, x: 0, y: 0 }, { z: -1, x: 0, y: 0 }, { z: Number.NaN, x: 0, y: 0 }]) {
    assert.equal(toDesktop({ x: 1, y: 1 }, t, PICTURE, box), null);
    assert.equal(toView({ x: 1, y: 1 }, t, PICTURE, box), null);
  }
});

test('property: toDesktop and toView undo each other, and every pixel tried comes back through its middle', () => {
  const rand = seeded(20261212);
  for (let i = 0; i < 400; i += 1) {
    const picture = { w: whole(rand, 640, 7680), h: whole(rand, 480, 4320) };
    const long = whole(rand, 560, 1100);
    const short = whole(rand, 300, 540);
    const view = rand() < 0.5 ? { w: short, h: long } : { w: long, h: short };
    const box = fitBox(view, picture);
    const z = [1, 4][i % 5] ?? 1 + rand() * 3;
    // Any allowed pan: a pan from anywhere, kept as the page keeps it.
    const t = clampView({ z, x: (rand() - 0.5) * 8 * view.w, y: (rand() - 0.5) * 8 * view.h }, view, box);
    const what = `${picture.w}x${picture.h} in ${view.w}x${view.h} at ${JSON.stringify(t)}`;
    const pixels = [
      { x: 0, y: 0 }, { x: picture.w - 1, y: 0 }, { x: 0, y: picture.h - 1 }, { x: picture.w - 1, y: picture.h - 1 },
      ...Array.from({ length: 12 }, () => ({ x: whole(rand, 0, picture.w - 1), y: whole(rand, 0, picture.h - 1) })),
    ];
    for (const pixel of pixels) {
      const middle = { x: pixel.x + 0.5, y: pixel.y + 0.5 };
      const back = toDesktop(toView(middle, t, picture, box), t, picture, box);
      assert.deepEqual(wirePlace(back, picture), pixel, `${what}: pixel ${pixel.x}, ${pixel.y}`);
      assert.ok(back.inside && Math.abs(back.x - middle.x) <= 0.5 && Math.abs(back.y - middle.y) <= 0.5, what);
    }
    for (let j = 0; j < 12; j += 1) {
      // Points across the whole view and past it: on the picture, in a bar, or off the screen.
      const point = { x: (rand() * 1.4 - 0.2) * view.w, y: (rand() * 1.4 - 0.2) * view.h };
      const d = toDesktop(point, t, picture, box);
      const seen = toView(d, t, picture, box);
      assert.ok(Math.abs(seen.x - point.x) <= 0.5 && Math.abs(seen.y - point.y) <= 0.5, `${what}: point ${point.x}, ${point.y}`);
      assert.equal(d.inside, d.x >= 0 && d.x < picture.w && d.y >= 0 && d.y < picture.h, what);
      const wire = wirePlace(d, picture);
      assert.ok(Number.isInteger(wire.x) && wire.x >= 0 && wire.x < picture.w && Number.isInteger(wire.y) && wire.y >= 0 && wire.y < picture.h, what);
    }
    // Points off the picture on each side: kept within, and never inside.
    const corner = toView({ x: 0, y: 0 }, t, picture, box);
    const far = toView({ x: picture.w, y: picture.h }, t, picture, box);
    for (const [point, pixel] of [
      [{ x: corner.x - 3, y: corner.y + 1 }, { x: 0 }], [{ x: far.x + 3, y: corner.y + 1 }, { x: picture.w - 1 }],
      [{ x: corner.x + 1, y: corner.y - 3 }, { y: 0 }], [{ x: corner.x + 1, y: far.y + 3 }, { y: picture.h - 1 }],
    ]) {
      const d = toDesktop(point, t, picture, box);
      assert.equal(d.inside, false, what);
      const wire = wirePlace(d, picture);
      for (const [side, value] of Object.entries(pixel)) assert.equal(wire[side], value, `${what}: ${side}`);
    }
  }
});

test('the shared vectors: each point of a view comes to its pixel, and each fast place becomes its aim', () => {
  // The same file the helper's tests and wake/tools/screen-vectors.mjs read.
  const vectors = JSON.parse(readFileSync(new URL('../../wake/screen-vectors.json', import.meta.url), 'utf8'));
  const { points, fast } = vectors.inp.toDesktop;
  assert.ok(points.length >= 20 && fast.length >= 8);
  for (const c of points) {
    const d = toDesktop(c.point, c.t, c.picture, fitBox(c.view, c.picture));
    assert.equal(d.inside, c.inside, c.why);
    assert.deepEqual(wirePlace(d, c.picture), c.pixel, c.why);
  }
  for (const c of fast) assert.deepEqual(wirePlace(c.place, c.desktop), c.aim, c.why);
});

// ---- Stage 2: the usable area, following and turning --------------------------------

const wholeView = (view) => ({ x: 0, y: 0, w: view.w, h: view.h });

test('property: given the whole view as the area, the clamp, zoom, pan and double tap are stage 1\'s exactly', () => {
  const rand = seeded(440);
  for (let i = 0; i < 2000; i += 1) {
    const view = { w: whole(rand, 200, 1200), h: whole(rand, 200, 1200) };
    const box = fitBox(view, { w: whole(rand, 320, 7680), h: whole(rand, 240, 4320) });
    const area = wholeView(view);
    const t = { z: 0.5 + rand() * 4, x: (rand() - 0.5) * 6 * view.w, y: (rand() - 0.5) * 6 * view.h };
    const point = { x: rand() * view.w, y: rand() * view.h };
    const factor = 0.5 + rand() * 2;
    const [dx, dy] = [(rand() - 0.5) * view.w, (rand() - 0.5) * view.h];
    const what = JSON.stringify({ view, box, t, point, factor, dx, dy });
    assert.deepEqual(clampView(t, view, box, area), clampView(t, view, box), what);
    assert.deepEqual(zoomAt(t, factor, point, view, box, area), zoomAt(t, factor, point, view, box), what);
    assert.deepEqual(panBy(t, dx, dy, view, box, area), panBy(t, dx, dy, view, box), what);
    assert.deepEqual(doubleTap(t, point, view, box, area), doubleTap(t, point, view, box), what);
  }
});

test('an area given with a number missing, or no size, is the same as none', () => {
  const { view, box } = TALL;
  const t = { z: 2, x: -100, y: -300 };
  for (const area of [null, undefined, {}, { x: 0, y: 0, w: 400 }, { x: 0, y: 0, w: 0, h: 400 }, { x: Number.NaN, y: 0, w: 400, h: 400 }]) {
    assert.deepEqual(clampView(t, view, box, area), clampView(t, view, box), JSON.stringify(area));
    assert.deepEqual(doubleTap(t, { x: 5, y: 5 }, view, box, area), { ...UNZOOMED }, JSON.stringify(area));
  }
});

test('upright with the keyboard open, the picture sits centred in what is left, at its own size', () => {
  const { view, box } = TALL; // the picture is 225 px tall, at y 287.5
  const area = areaOf(view, { bottom: 400 });
  assert.deepEqual(area, { x: 0, y: 0, w: 400, h: 400 });
  // Centred in the area's 400 px: its top at 87.5, so 200 px up.
  assert.deepEqual(clampView(UNZOOMED, view, box, area), { z: 1, x: 0, y: -200 });
  // Zoomed past the area's height, it covers the area edge to edge, and no further.
  assert.deepEqual(clampView({ z: 2, x: 0, y: 500 }, view, box, area), { z: 2, x: 0, y: -287.5 });
  assert.deepEqual(clampView({ z: 2, x: 0, y: -900 }, view, box, area), { z: 2, x: 0, y: -337.5 });
  // Back from 2x: the whole desktop, centred in the area.
  assert.deepEqual(doubleTap({ z: 2, x: -100, y: -300 }, { x: 5, y: 5 }, view, box, area), { z: 1, x: 0, y: -200 });
});

test('lying with the keyboard open, the picture stays where it is and may pan until its bottom meets the key row', () => {
  const { view, box } = WIDE; // the picture fills the view
  const area = areaOf(view, { bottom: 250 });
  assert.deepEqual(clampView(UNZOOMED, view, box, area), { z: 1, x: 0, y: 0 });
  assert.deepEqual(panBy(UNZOOMED, 0, -1000, view, box, area), { z: 1, x: 0, y: -250 });
  assert.deepEqual(panBy(UNZOOMED, 0, -100, view, box, area), { z: 1, x: 0, y: -100 });
  // The dock down the right edge: the picture may slide 56 px sideways at 1x.
  const docked = areaOf(view, { right: 56 });
  assert.deepEqual(docked, { x: 0, y: 0, w: 744, h: 450 });
  assert.deepEqual(panBy(UNZOOMED, -500, 0, view, box, docked), { z: 1, x: -56, y: 0 });
  // A pinch keeps the point under the fingers where the clamp allows it.
  const t = zoomAt(UNZOOMED, 2, { x: 300, y: 100 }, view, box, area);
  assert.deepEqual(t, { z: 2, x: -300, y: -100 });
  assert.deepEqual(zoomAt(t, 2, { x: 300, y: 100 }, view, box, area), { z: 4, x: -900, y: -300 });
});

test('areaOf: the stage less what covers each side', () => {
  const view = { w: 800, h: 450 };
  assert.deepEqual(areaOf(view, { top: 10, right: 56, bottom: 44, left: 0 }), { x: 0, y: 10, w: 744, h: 396 });
  assert.deepEqual(areaOf(view, {}), wholeView(view));
  assert.deepEqual(areaOf(view), wholeView(view));
  assert.deepEqual(areaOf(view, { top: -5, left: Number.NaN, right: Infinity }), wholeView(view));
  assert.equal(areaOf(view, { top: 300, bottom: 150 }), null);
  assert.equal(areaOf(view, { left: 900 }), null);
  for (const empty of EMPTY) assert.equal(areaOf(empty, { top: 1 }), null);
});

test('following: the view pans by the least that puts the pointer 48 px inside the area, as far as the clamp allows', () => {
  assert.deepEqual([EDGE_PX, GLIDE_OVER_PX], [48, 100]);
  const { view, box } = WIDE;
  const area = areaOf(view, { bottom: 250 }); // 800 x 200 left
  // Inside by more than 48 px: nothing moves.
  assert.deepEqual(follow(UNZOOMED, { x: 400, y: 100 }, area, box), UNZOOMED);
  // Under the keyboard: the picture goes up until the pointer is 48 px above the area's bottom.
  assert.deepEqual(follow(UNZOOMED, { x: 400, y: 375 }, area, box), { z: 1, x: 0, y: -223 });
  // Lower still: as far as the clamp allows.
  assert.deepEqual(follow(UNZOOMED, { x: 400, y: 440 }, area, box), { z: 1, x: 0, y: -250 });
  // Zoomed, near the left edge: the least pan to the right.
  const t = { z: 2, x: -400, y: -100 };
  assert.deepEqual(follow(t, { x: 30, y: 100 }, area, box), { z: 2, x: -382, y: -100 });
  // Near the left edge with the picture's own edge there already: nothing to pan.
  assert.deepEqual(follow({ z: 2, x: 0, y: -100 }, { x: 10, y: 100 }, area, box), { z: 2, x: 0, y: -100 });
  // Near two edges at once: both.
  assert.deepEqual(follow(t, { x: 790, y: 190 }, area, box), { z: 2, x: -438, y: -138 });
  // Something missing: the view stays as it is.
  for (const [point, a, b] of [[null, area, box], [{ x: 1, y: 1 }, null, box], [{ x: 1, y: 1 }, area, {}]]) {
    assert.deepEqual(follow(t, point, a, b), t);
  }
});

test('property: after following, the pointer is 48 px inside the area on each side, or the view is at its clamp there', () => {
  const rand = seeded(443);
  for (let i = 0; i < 2000; i += 1) {
    const view = rand() < 0.5 ? { w: whole(rand, 300, 500), h: whole(rand, 600, 1000) } : { w: whole(rand, 600, 1000), h: whole(rand, 300, 500) };
    const box = fitBox(view, { w: whole(rand, 640, 7680), h: whole(rand, 480, 4320) });
    const area = areaOf(view, { bottom: whole(rand, 0, Math.floor(view.h / 2)), right: whole(rand, 0, 60) });
    const t = clampView({ z: 1 + rand() * 3, x: (rand() - 0.5) * 4 * view.w, y: (rand() - 0.5) * 4 * view.h }, view, box, area);
    const point = { x: (rand() * 1.2 - 0.1) * view.w, y: (rand() * 1.2 - 0.1) * view.h };
    const next = follow(t, point, area, box);
    const what = JSON.stringify({ view, box, area, t, point, next });
    assert.equal(next.z, t.z, what);
    assert.deepEqual(clampView(next, view, box, area), next, `${what}: a view the clamp allows`);
    // The pointer is drawn where the same desktop place is now.
    const moved = { x: point.x + next.x - t.x, y: point.y + next.y - t.y };
    const ok = (p, start, size, offset) => {
      const inside = p >= start + EDGE_PX - 1e-9 && p <= start + size - EDGE_PX + 1e-9;
      const clamped = clampView({ ...next, [offset]: next[offset] + (p < start + EDGE_PX ? 1 : -1) }, view, box, area)[offset] === next[offset];
      return inside || clamped || (p === start + size / 2);
    };
    assert.ok(ok(moved.x, area.x, area.w, 'x') && ok(moved.y, area.y, area.h, 'y'), what);
    // Never further than needed: a pointer already inside doesn't move the view on that side.
    if (point.x >= area.x + EDGE_PX && point.x <= area.x + area.w - EDGE_PX) assert.equal(next.x, t.x, what);
    if (point.y >= area.y + EDGE_PX && point.y <= area.y + area.h - EDGE_PX) assert.equal(next.y, t.y, what);
  }
});

test('turning the phone keeps the zoom and the desktop point at the area\'s centre, then clamps', () => {
  const picture = { w: 1920, h: 1080 };
  const upright = { w: 400, h: 800 };
  const lying = { w: 800, h: 400 };
  const [boxUp, boxLying] = [fitBox(upright, picture), fitBox(lying, picture)];
  const [areaUp, areaLying] = [wholeView(upright), areaOf(lying, { right: 56 })];
  const t = clampView({ z: 3, x: -500, y: -600 }, upright, boxUp);
  const centre = (a) => ({ x: a.x + a.w / 2, y: a.y + a.h / 2 });
  const before = toDesktop(centre(areaUp), t, picture, boxUp);
  const turned = reframe(t, areaUp, boxUp, areaLying, boxLying);
  assert.equal(turned.z, 3);
  const after = toDesktop(centre(areaLying), turned, picture, boxLying);
  nearPoint(after, before, 'the same desktop point at the centre');
  assert.deepEqual(clampView(turned, lying, boxLying, areaLying), turned);
  // And back again.
  const back = reframe(turned, areaLying, boxLying, areaUp, boxUp);
  nearPoint(back, t, 'back where it was');
  // At 1x the clamp has the last word: the whole desktop, as it fits.
  assert.deepEqual(reframe(UNZOOMED, areaUp, boxUp, wholeView(lying), boxLying), clampView(UNZOOMED, lying, boxLying));
  // A point near the edge can't stay at the centre: clamped.
  const edge = clampView({ z: 2, x: 0, y: -100 }, upright, boxUp);
  const clamped = reframe(edge, areaUp, boxUp, areaLying, boxLying);
  assert.deepEqual(clampView(clamped, lying, boxLying, areaLying), clamped);
  // Nothing known of before: only clamped. Nothing known of now: the zoom alone.
  assert.deepEqual(reframe(t, null, boxUp, areaLying, boxLying), clampView(t, lying, boxLying, areaLying));
  assert.deepEqual(reframe(t, areaUp, boxUp, null, boxLying), { z: 3, x: 0, y: 0 });
  assert.deepEqual(reframe(t, areaUp, boxUp, areaLying, {}), { z: 3, x: 0, y: 0 });
});

// ---- Stage 2: control's notes ------------------------------------------------------------
// "Error handling and wording" in the stage 2 design: the words to the letter, and how long each
// stays: 4 s unless the row says 8 s, or "while it lasts" (null).

/** A quoted wording, looked up in the stage 2 design (SPEC2, read at the top) as it is written. */
const spec2Says = (words) => SPEC2.includes(`"${words}"`);

/** CTL_NOTES: each why of a refusal or an ending of control, its words and how long they stay. */
const WHY_WORDS = {
  tap: ['Control is off.', 4000],
  background: ['Control turned off while the app was in the background.', null],
  stopped: ['Control was stopped at the PC.', 4000],
  unticked: ['Allow control was unticked at the PC.', 4000],
  locked: ['Control ended when the PC was locked.', 4000],
  channel: ['Control stopped. Tap Control to carry on.', 4000],
  no_answer: ['No answer from the PC about control.', 4000],
  no_channel: ["Control couldn't start. Try again.", 4000],
  not_allowed: ["Control is switched off at the PC. Right-click the RigWake screen icon by the PC's clock and tick Allow control.", 8000],
  no_hotkey: ["Control can't start: another program on the PC has taken Ctrl+Alt+Backspace, the stop key.", 8000],
  old: ["The screen helper on the PC can't do control yet. Install the new one.", 8000],
  unbonded: ['Control was never set up for this pairing. Pair again: RigWake Setup → Screen → Pair screen…', 8000],
  too_many: ['Too many tries. Wait a minute.', 8000],
  elevated: ['The screen helper on the PC was started as administrator, so control is off. Quit it at the PC and start it normally.', 8000],
  dpi: ["Control can't start: the PC's screen size doesn't add up. The PC's log says more.", 8000],
};

/** CTL_WORDS: the other notes of "Turning control on" and "While control is on". */
const OTHER_WORDS = {
  asking: ['Asking the PC…', null],
  on: ["You're in control.", 4000],
  pad: ['Pad: the whole screen is a touchpad.', 4000],
  touch: ['Touch: tap where you want to click.', 4000],
  waiting: ['Waiting for the PC…', null],
  admin: ['This window runs as admin. Use it at the PC.', 4000],
  aim: ["The click missed its place and wasn't sent. Try again.", 4000],
  nofocus: ['No window on the PC has the keyboard. Tap one first.', 4000],
  own: ["RigWake's own windows can't be used from the phone.", 4000],
  cap: ['Too much at once. The PC dropped some input.', 4000],
  other: ['The PC refused that input.', 4000],
  let_go: ['The PC let go of what was held.', 4000],
  stuck: ['A key may be stuck at the PC. Press and release it there.', 8000],
};

/** The notes that are plain information ("Rule 10" of the calmer controls); every other is a warning. */
const PLAIN_INFO = [
  'Asking the PC…', "You're in control.", 'Pad: the whole screen is a touchpad.', 'Touch: tap where you want to click.',
  'Waiting for the PC…', 'Control is off.',
];
const toneOf = (text) => (PLAIN_INFO.includes(text) ? 'info' : 'warn');

test('control_notes_say_what_the_design_says', () => {
  assert.deepEqual(Object.keys(CTL_NOTES).sort(), Object.keys(WHY_WORDS).sort());
  for (const [why, [text, ms]] of Object.entries(WHY_WORDS)) {
    assert.deepEqual(CTL_NOTES[why], { text, ms, tone: toneOf(text) }, why);
    assert.ok(spec2Says(text), `the design has no "${text}"`);
  }
  assert.deepEqual(Object.keys(CTL_WORDS).sort(), Object.keys(OTHER_WORDS).sort());
  for (const [name, [text, ms]] of Object.entries(OTHER_WORDS)) {
    assert.deepEqual(CTL_WORDS[name], { text, ms, tone: toneOf(text) }, name);
    assert.ok(spec2Says(text), `the design has no "${text}"`);
  }
  // The note for a character with no key holds the character typed.
  assert.deepEqual(noKeyNote('é'), { text: 'No key for "é" on the PC\'s keyboard.', ms: 4000, tone: 'warn' });
  assert.ok(spec2Says(noKeyNote('é').text));
  // The notes' times are the design's.
  assert.equal(NOTE_MS, 4000);
  assert.equal(LONG_NOTE_MS, 8000);
  for (const table of [CTL_NOTES, CTL_WORDS]) {
    assert.ok(Object.isFrozen(table));
    for (const note of Object.values(table)) assert.ok(Object.isFrozen(note));
  }
});

test('the_helpers_refusals_map_onto_the_pages_whys', () => {
  // "Refusals when asking": the ten words of ctl_no. locked is a lock, as the state is: stage 1's
  // view says it, and the note waits for the unlock. state reads as "couldn't start": the first
  // live run showed a Live page refused with it, where the view says nothing. busy, error and any
  // word the page doesn't know read the same.
  const cases = {
    elevated: 'elevated', not_bonded: 'unbonded', off: 'not_allowed', locked: 'locked', state: 'no_channel', busy: 'no_channel',
    too_many: 'too_many', dpi: 'dpi', no_hotkey: 'no_hotkey', error: 'no_channel',
  };
  for (const [r, why] of Object.entries(cases)) assert.equal(whyOfCtlNo(r), why, r);
  for (const r of ['later_v2', '', 'constructor', '__proto__', undefined, null, 5]) assert.equal(whyOfCtlNo(r), 'no_channel', String(r));
});

test('the_helpers_offs_map_onto_the_pages_whys', () => {
  // "Turning control off": control off with keep false.
  const cases = {
    ended: 'tap', paused: 'background', hotkey: 'stopped', tray: 'stopped', allow_off: 'unticked', locked: 'locked',
    lock_pc: 'locked', error: 'channel', protocol: 'channel', dpi: 'dpi',
  };
  for (const [r, why] of Object.entries(cases)) assert.equal(whyOfControlOff(r), why, r);
  for (const r of ['later_v2', 'secure', 'nosignal', '', 'toString', undefined, null]) assert.equal(whyOfControlOff(r), 'channel', String(r));
});

test('a_refusal_record_becomes_its_note', () => {
  // "While control is on": a refusal from the helper, by its reason. admin is the blocked note;
  // desktop has none (stage 1's Locked view says it); a character with no key names it.
  const cases = {
    admin: CTL_WORDS.admin, aim: CTL_WORDS.aim, nofocus: CTL_WORDS.nofocus, own: CTL_WORDS.own, cap: CTL_WORDS.cap,
    grant: CTL_WORDS.other, full: CTL_WORDS.other, mods: CTL_WORDS.other, lock: CTL_WORDS.other, failed: CTL_WORDS.other,
    other: CTL_WORDS.other, desktop: null,
  };
  for (const [reason, note] of Object.entries(cases)) assert.deepEqual(noteOfRefusal(reason, null), note, reason);
  assert.deepEqual(noteOfRefusal('nokey', { kind: 'chr', unit: 0xe9 }), noKeyNote('é'));
  // A character the page can't name, or no event at all, still gets a note.
  assert.deepEqual(noteOfRefusal('nokey', null), CTL_WORDS.other);
  assert.deepEqual(noteOfRefusal('nokey', { kind: 'key', code: 0x1c }), CTL_WORDS.other);
  for (const reason of ['', 'constructor', undefined, 7]) assert.deepEqual(noteOfRefusal(reason, null), CTL_WORDS.other, String(reason));
});

// ---- Stage 2: control in the reducer ----------------------------------------------------
// "Control on and off", "The view model and the page's files" and "State changes" in the stage 2
// design. Control is a layer on a live picture: off, asking or on, with held worked out.

const C = F + 100; // the tap on Control
/** The note as the model keeps it, from a note of the tables and when it was set. */
const noteAt = (note, at) => ({ text: note.text, tone: note.tone, until: note.ms === null ? null : at + note.ms });
/** The control fields at their start values. */
const CONTROL_START = Object.fromEntries(Object.entries(SESSION_START).filter(([name]) => name in {
  can: 1, allow: 1, control: 1, ctlStep: 1, ctlSince: 1, granted: 1, inpOpen: 1, grantNo: 1, epoch: 1, unanswered: 1,
  blockedUntil: 1, mode: 1, leadAt: 1, ctlNote: 1, lockedOut: 1, typing: 1, mods: 1, modAt: 1, keyboard: 1, more: 1,
  quick: 1, heldAway: 1, stopKey: 1, outOfReach: 1,
}));

/** A live picture from a helper that can do control, with Allow control ticked. */
const canAsk = () => run(live(), { type: 'can', can: 'yes' }, { type: 'ctl_state', bonded: true, allow: true });
const asking = () => run(canAsk(), { type: 'ctl_tap', at: C });
const granted = () => run(asking(), { type: 'ctl_granted', g: 7, at: C + 100 });
const controlOn = (at = C + 120) => ({ type: 'ctl_control', on: true, g: 7, epoch: 1, why: 'granted', keep: true, at });
const controlOff = (why, keep, at = C + 900) => ({ type: 'ctl_control', on: false, g: 7, epoch: null, why, keep, at });
/** Control on: the grant, inp open, control on. */
const on = () => run(granted(), { type: 'inp_open', at: C + 110 }, controlOn());
/** Frames keep coming up to `at`, so the view stays Live. */
const framesTo = (model, at) => {
  let m = model;
  for (let t = m.frameAt + 200; t <= at; t += 200) m = run(m, { type: 'frame', at: t });
  return m;
};

test('a_tap_on_a_live_picture_asks_and_a_grant_with_its_channel_turns_control_on', () => {
  let m = canAsk();
  has(m, { can: 'yes', allow: true, control: 'off' });
  assert.equal(controlOf(m, C), 'off');
  m = run(m, { type: 'ctl_tap', at: C });
  has(m, { control: 'asking', ctlStep: 'grant', ctlSince: C, ctlNote: noteAt(CTL_WORDS.asking, C) });
  assert.equal(controlOf(m, C), 'asking');
  assert.equal(accepts(m, C), false);
  // The grant: step two, its own wait from now.
  m = run(m, { type: 'ctl_granted', g: 7, at: C + 100 });
  has(m, { control: 'asking', ctlStep: 'channel', ctlSince: C + 100, granted: true, grantNo: 7, epoch: 0 });
  // The channel and control on, in either order: on only once both are in.
  const channelFirst = run(m, { type: 'inp_open', at: C + 110 });
  has(channelFirst, { control: 'asking', inpOpen: true });
  const onFirst = run(m, controlOn(C + 110));
  has(onFirst, { control: 'asking', epoch: 1, inpOpen: false });
  for (const both of [run(channelFirst, controlOn()), run(onFirst, { type: 'inp_open', at: C + 120 })]) {
    has(both, {
      control: 'on', ctlStep: null, granted: true, inpOpen: true, grantNo: 7, epoch: 1,
      ctlNote: noteAt(CTL_WORDS.on, C + 120),
    });
    assert.equal(controlOf(both, C + 120), 'on');
    assert.equal(accepts(both, C + 120), true);
  }
  // Viewing is untouched by it all: only control's own fields of the view differ, and stage 1's
  // close button, which the dock's ✕ stands in for.
  assert.deepEqual({ ...screenOf(on(), C + 120), ...CTL_PLAIN, close: true }, screenOf(live(), C + 120));
});

test('the_view_shows_control_as_controlOf_gives_it_and_the_mode', () => {
  assert.deepEqual(CTL_PLAIN, {
    control: 'off', mode: 'pad', frame: 'none', dock: false, keys: false, typing: 'live', mods: '----', more: false,
    quick: false, keyboard: false, canAsk: false, ctlNote: '', ctlTone: '', desk: '', deskLabel: '', code: '', bondStep: '',
    keypad: '', keypadNote: '', awayMode: '', unlock: '', endLockNote: '', endLockMark: false,
  });
  assert.ok(Object.isFrozen(CTL_PLAIN));
  const t = C + 120;
  for (const model of [idle(), live(), over()]) has(screenOf(model, t), CTL_PLAIN);
  has(screenOf(asking(), C), { name: 'live', control: 'asking', mode: 'pad' });
  has(screenOf(on(), t), { name: 'live', control: 'on', mode: 'pad' });
  has(screenOf(run(on(), { type: 'mode', mode: 'touch', at: t }), t), { control: 'on', mode: 'touch' });
  // Held is shown as held: Stalled, and a grant the helper has suspended.
  has(screenOf(on(), F + STALL_MS), { name: 'stalled', control: 'held' });
  has(screenOf(run(on(), controlOff('nosignal', true)), t), { name: 'live', control: 'held' });
  // Every field is a string, a number, a boolean or null, so the page can compare them with ===.
  for (const [name, value] of Object.entries(screenOf(on(), t))) {
    assert.ok(value === null || ['string', 'number', 'boolean'].includes(typeof value), name);
  }
});

test('the_view_shows_the_frame_the_dock_the_tool_and_the_note', () => {
  // "Layout" and "Control on and off": the frame and the dock come with control on or held; the
  // Control tool is live only on a Live picture from a helper that can, with Allow control ticked.
  // Greyed, it is still there to say why (the reducer's ctl_tap gives the note).
  const t = C + 120;
  has(screenOf(live(), t), { frame: 'none', dock: false, canAsk: false, ctlNote: '', close: true });
  has(screenOf(canAsk(), t), { frame: 'none', dock: false, canAsk: true, ctlNote: '', close: true });
  has(screenOf(run(live(), { type: 'can', can: 'old' }), t), { canAsk: false });
  has(screenOf(run(live(), { type: 'can', can: 'yes' }, { type: 'ctl_state', bonded: true, allow: false }), t), { canAsk: false });
  // Greyed in Stalled and Resuming, and the same in a lock of the screen.
  has(screenOf(canAsk(), F + STALL_MS), { name: 'stalled', canAsk: false, close: true });
  has(screenOf(run(canAsk(), { type: 'hidden', wall: W }, { type: 'visible', at: C }), C), { name: 'resuming', canAsk: false });
  has(screenOf(run(canAsk(), { type: 'state', s: 'locked', at: C }), C), { name: 'locked', canAsk: false });
  // Asking: the tool shows the wait and gives the ask up; the note says what is waited for, while it lasts.
  has(screenOf(framesTo(asking(), C + 60_000), C + 60_000), { control: 'asking', frame: 'none', dock: false, canAsk: true, ctlNote: 'Asking the PC…', close: true });
  // On: the amber frame and the dock, whose ✕ stands in for stage 1's close; the tool isn't there.
  has(screenOf(on(), t), { control: 'on', frame: 'on', dock: true, canAsk: false, ctlNote: "You're in control.", close: false });
  // A note goes when its time is up, also before the driver's clock has cleared it.
  has(screenOf(on(), C + 120 + NOTE_MS - 1), { ctlNote: "You're in control." });
  has(screenOf(on(), C + 120 + NOTE_MS), { ctlNote: '' });
  // Held: the grey frame, and the dock stays.
  has(screenOf(on(), F + STALL_MS), { control: 'held', frame: 'held', dock: true, close: false });
  has(screenOf(run(on(), controlOff('nosignal', true)), t), { control: 'held', frame: 'held', dock: true });
  // Off again: stage 1's tools, and the note of the way it went off.
  const off = run(on(), { type: 'ctl_off', why: 'tap', at: C + 500 });
  has(screenOf(off, C + 500), { control: 'off', frame: 'none', dock: false, canAsk: true, ctlNote: 'Control is off.', close: true });
});

test('the_page_asks_only_when_it_may', () => {
  // A helper older than control, and Allow control unticked: a note, and no ask.
  const old = run(live(), { type: 'can', can: 'old' }, { type: 'ctl_tap', at: C });
  has(old, { control: 'off', ctlNote: noteAt(CTL_NOTES.old, C) });
  assert.equal(old.ctlNote.until, C + 8000);
  const unticked = run(live(), { type: 'can', can: 'yes' }, { type: 'ctl_state', bonded: true, allow: false }, { type: 'ctl_tap', at: C });
  has(unticked, { control: 'off', ctlNote: noteAt(CTL_NOTES.not_allowed, C) });
  // Ticked again at the PC: the next tap asks.
  has(run(unticked, { type: 'ctl_state', bonded: true, allow: true }, { type: 'ctl_tap', at: C + 50 }), { control: 'asking' });
  // No hello yet: the page doesn't know, and doesn't ask.
  const unknown = run(live(), { type: 'ctl_state', bonded: true, allow: true });
  assert.equal(reduce(unknown, { type: 'ctl_tap', at: C }), unknown);
  // A picture that isn't Live: nothing at all.
  const ready = canAsk();
  const notLive = {
    stalled: [ready, F + STALL_MS],
    resuming: [run(ready, { type: 'hidden', wall: W }, { type: 'visible', at: C })],
    locked: [run(ready, { type: 'state', s: 'locked', at: C - 10 })],
    secure: [run(ready, { type: 'state', s: 'secure', at: C - 10 })],
    nosignal: [run(ready, { type: 'state', s: 'nosignal', at: C - 10 })],
  };
  for (const [name, [model, at = C]] of Object.entries(notLive)) {
    assert.notEqual(screenOf(model, at).name, 'live', name);
    assert.equal(reduce(model, { type: 'ctl_tap', at }), model, name);
  }
  // Not in a session's other phases either, and not while asking or on.
  for (const model of [up(), linkingLink(), over(), idle(), asking(), on()]) {
    assert.equal(reduce(model, { type: 'ctl_tap', at: C + 300 }), model);
  }
});

test('hello_and_ctl_state_are_taken_only_on_a_link', () => {
  for (const model of [idle(), askingReply(), linkingLink(), over()]) {
    assert.equal(reduce(model, { type: 'can', can: 'yes' }), model);
    assert.equal(reduce(model, { type: 'ctl_state', bonded: true, allow: true }), model);
  }
  const m = up();
  for (const can of ['maybe', '', null, undefined, true]) assert.equal(reduce(m, { type: 'can', can }), m, String(can));
  for (const allow of ['true', 1, null, undefined]) assert.equal(reduce(m, { type: 'ctl_state', bonded: true, allow }), m, String(allow));
  // Allow control unticked during a grant changes nothing by itself: the helper's control off says it.
  has(run(on(), { type: 'ctl_state', bonded: true, allow: false }), { control: 'on', allow: false });
});

test('an_answer_for_a_given_up_ask_or_another_grant_changes_nothing', () => {
  // The page gave up (a wait, Back): the grant that comes late is dropped.
  const gaveUp = run(asking(), { type: 'ctl_off', why: 'no_answer', at: C + 5000 });
  for (const ev of [
    { type: 'ctl_granted', g: 7, at: C + 5100 }, controlOn(C + 5200), controlOff('ended', false, C + 5300),
    { type: 'ctl_no', why: 'no_channel', at: C + 5100 }, { type: 'inp_closed', at: C + 5300 },
  ]) {
    assert.equal(reduce(gaveUp, ev), gaveUp, ev.type);
  }
  // A second grant while one is in: dropped.
  const g = granted();
  assert.equal(reduce(g, { type: 'ctl_granted', g: 8, at: C + 150 }), g);
  // A control for any grant but the one taken: dropped, on and off.
  const m = on();
  for (const ev of [{ ...controlOn(), g: 8, epoch: 2 }, { ...controlOff('tray', false), g: 6 }, { ...controlOff('nosignal', true), g: 8 }]) {
    assert.equal(reduce(m, ev), m, JSON.stringify(ev));
  }
  // A grant number or an epoch that is no number: dropped.
  for (const bad of [0, -1, 1.5, '7', null]) {
    assert.equal(reduce(asking(), { type: 'ctl_granted', g: bad, at: C + 100 }).ctlStep, 'grant', String(bad));
    assert.equal(reduce(granted(), { ...controlOn(), epoch: bad }).epoch, 0, String(bad));
  }
});

test('each_refusal_when_asking_ends_the_ask_with_its_note', () => {
  const words = ['elevated', 'not_bonded', 'off', 'locked', 'state', 'busy', 'too_many', 'dpi', 'no_hotkey', 'error', 'later_v2'];
  for (const r of words) {
    const why = whyOfCtlNo(r);
    const m = run(asking(), { type: 'ctl_no', why, at: C + 200 });
    // A lock's note waits for the unlock.
    const note = why === 'locked' ? null : noteAt(CTL_NOTES[why], C + 200);
    has(m, { ...CONTROL_START, can: 'yes', allow: true, ctlNote: note, lockedOut: why === 'locked' });
    assert.equal(controlOf(m, C + 200), 'off', r);
  }
  // The 8 s ones, as the table marks them.
  for (const why of ['not_allowed', 'unbonded', 'too_many', 'elevated', 'dpi', 'no_hotkey']) {
    assert.equal(run(asking(), { type: 'ctl_no', why, at: C }).ctlNote.until, C + 8000, why);
  }
  // A refusal comes only to an ask: on, off or with a why the page doesn't know, it changes nothing.
  for (const model of [canAsk(), on()]) assert.equal(reduce(model, { type: 'ctl_no', why: 'no_channel', at: C }), model);
  for (const why of ['busy', 'later_v2', undefined, 'constructor']) {
    const m = asking();
    assert.equal(reduce(m, { type: 'ctl_no', why, at: C }), m, String(why));
  }
});

test('each_way_control_ends_leaves_its_note_and_clears_the_rest', () => {
  const ends = {
    ended: 'tap', paused: 'background', hotkey: 'stopped', tray: 'stopped', allow_off: 'unticked', locked: 'locked',
    lock_pc: 'locked', error: 'channel', protocol: 'channel', dpi: 'dpi', later_v2: 'channel',
  };
  const used = run(on(), { type: 'mode', mode: 'touch', at: C + 300 }, { type: 'lead', at: C + 400 }, { type: 'ctl_blocked', at: C + 500 });
  for (const [r, why] of Object.entries(ends)) {
    const m = run(used, controlOff(r, false));
    // Every control field back, but the mode and what the helper said it can do. The note of the
    // background, with no end only while the page is hidden, gets its 4 s on a page in front.
    let note = why === 'locked' ? null : noteAt(CTL_NOTES[why], C + 900);
    if (why === 'background') note = { text: CTL_NOTES.background.text, tone: 'warn', until: C + 900 + NOTE_MS };
    has(m, { ...CONTROL_START, can: 'yes', allow: true, mode: 'touch', ctlNote: note, lockedOut: why === 'locked' });
    assert.equal(controlOf(m, C + 900), 'off', r);
    // And the session goes on.
    has(m, { phase: 'up', firstFrame: true });
  }
  // The page's own: the chip, Back, a wait, inp closing.
  for (const why of ['tap', 'no_answer', 'no_channel', 'channel']) {
    has(run(on(), { type: 'ctl_off', why, at: C + 900 }), { control: 'off', ctlNote: noteAt(CTL_NOTES[why], C + 900) });
  }
  // A ctl_off with no known why, or with control already off, changes nothing.
  const m = on();
  for (const why of ['later', undefined, 'constructor']) assert.equal(reduce(m, { type: 'ctl_off', why, at: C }), m);
  const off = canAsk();
  assert.equal(reduce(off, { type: 'ctl_off', why: 'tap', at: C }), off);
});

test('control_off_with_keep_holds_and_control_on_brings_it_back', () => {
  // No signal or a permission prompt: suspended, the epoch 0, so held.
  const m = run(on(), controlOff('nosignal', true));
  has(m, { control: 'on', epoch: 0, granted: true, inpOpen: true, grantNo: 7 });
  assert.equal(controlOf(m, C + 900), 'held');
  assert.equal(accepts(m, C + 900), false);
  // Back, with a new epoch.
  const back = run(m, { type: 'frame', at: C + 940 }, { ...controlOn(C + 950), epoch: 2, why: 'back' });
  has(back, { control: 'on', epoch: 2 });
  assert.equal(controlOf(back, C + 950), 'on');
  // A new picture size: a new epoch with no suspension between.
  has(run(on(), { ...controlOn(C + 300), epoch: 2, why: 'back' }), { control: 'on', epoch: 2 });
  // Suspended while still asking: the grant waits for control on as before.
  const early = run(granted(), { type: 'inp_open', at: C + 110 }, controlOff('secure', true, C + 115));
  has(early, { control: 'asking', epoch: 0 });
  has(run(early, { ...controlOn(C + 400), epoch: 2, why: 'back' }), { control: 'on', epoch: 2 });
});

test('held_while_the_view_is_not_live_or_the_pc_does_not_answer', () => {
  const m = on();
  const t = C + 120;
  // Stalled, then the next frame: on again.
  assert.equal(controlOf(m, F + STALL_MS), 'held');
  assert.equal(accepts(m, F + STALL_MS), false);
  assert.equal(controlOf(run(m, { type: 'frame', at: F + 800 }), F + 800), 'on');
  // Resuming. (Set up by hand: a page hidden with control on comes back at epoch 0.)
  assert.equal(controlOf({ ...m, resuming: true }, t), 'held');
  assert.equal(controlOf(run({ ...m, resuming: true }, { type: 'frame', at: t }), t), 'on');
  // Locked by a permission prompt, or no signal: held until the helper says it is back.
  for (const s of ['secure', 'nosignal']) assert.equal(controlOf(run(m, { type: 'state', s, at: t }), t), 'held', s);
  // No answers on inp: held, with the note while it lasts, until the first answer.
  const waiting = run(m, { type: 'inp_unanswered', on: true });
  has(waiting, { unanswered: true, ctlNote: { text: CTL_WORDS.waiting.text, tone: 'info', until: null } });
  assert.equal(controlOf(waiting, t), 'held');
  const answered = run(waiting, { type: 'inp_unanswered', on: false });
  has(answered, { unanswered: false, ctlNote: null });
  assert.equal(controlOf(answered, t), 'on');
  // The first answer leaves another note where it is.
  const noted = run(waiting, { type: 'ctl_blocked', at: t }, { type: 'inp_unanswered', on: false });
  has(noted, { ctlNote: noteAt(CTL_WORDS.admin, t) });
  // With control off it means nothing.
  const off = canAsk();
  assert.equal(reduce(off, { type: 'inp_unanswered', on: true }), off);
});

test('inp_closing_ends_control_that_is_on_and_waits_out_an_ask', () => {
  has(run(on(), { type: 'inp_closed', at: C + 900 }), { control: 'off', inpOpen: false, ctlNote: noteAt(CTL_NOTES.channel, C + 900) });
  // Held is on too.
  has(run(on(), controlOff('nosignal', true), { type: 'inp_closed', at: C + 900 }), { control: 'off' });
  // While asking it is only not open: the ask's wait says the rest.
  const m = run(granted(), { type: 'inp_open', at: C + 110 }, { type: 'inp_closed', at: C + 130 });
  has(m, { control: 'asking', ctlStep: 'channel', inpOpen: false });
  // With control off there is no channel to open or close.
  const off = canAsk();
  assert.equal(reduce(off, { type: 'inp_open', at: C }), off);
  assert.equal(reduce(off, { type: 'inp_closed', at: C }), off);
});

test('the_asks_waits_are_5_s_each_and_count_only_on_a_live_view_with_ctl_fresh', () => {
  assert.equal(CTL_WAIT_MS, 5_000);
  assert.equal(CTL_FRESH_MS, 2_000);
  // The grant: 5 s from the tap.
  const a = framesTo(asking(), C + 5000);
  assert.equal(controlExpired(a, C + 4999, true), null);
  assert.equal(controlExpired(a, C + 5000, true), 'no_answer');
  // Control on and the channel: 5 s from the grant.
  const g = framesTo(granted(), C + 5100);
  assert.equal(controlExpired(g, C + 5099, true), null);
  assert.equal(controlExpired(g, C + 5100, true), 'no_channel');
  // ctl not fresh: the wait stands still. The first ctl message after the gap starts it again.
  assert.equal(controlExpired(a, C + 9000, false), null);
  const fresh = run(a, { type: 'ctl_fresh', at: C + 4900 });
  has(fresh, { ctlSince: C + 4900 });
  assert.equal(controlExpired(framesTo(fresh, C + 9800), C + 9800, true), null);
  assert.equal(controlExpired(framesTo(fresh, C + 9900), C + 9900, true), 'no_answer');
  // Stalled: the wait stands still, and the frame that ends it starts the wait again.
  const stalled = asking();
  const at = F + 3000;
  assert.equal(screenOf(stalled, at).name, 'stalled');
  assert.equal(controlExpired(stalled, C + 6000, true), null);
  has(run(stalled, { type: 'frame', at }), { ctlSince: at });
  // A frame on a live view leaves the wait as it is.
  has(run(asking(), { type: 'frame', at: C + 50 }), { ctlSince: C });
  // Resuming too: the frame that ends it starts the wait again.
  // (An ask doesn't outlive a hidden page, so it is set up here by hand.)
  const resuming = { ...asking(), resuming: true };
  assert.equal(screenOf(resuming, C).name, 'resuming');
  has(run(resuming, { type: 'frame', at: C + 30 }), { ctlSince: C + 30, resuming: false });
  // Only an ask has waits; ctl_fresh means nothing to the others.
  for (const model of [canAsk(), framesTo(on(), C + 9000)]) {
    assert.equal(controlExpired(model, C + 9000, true), null);
    assert.equal(reduce(model, { type: 'ctl_fresh', at: C }), model);
  }
});

test('a_hidden_page_gives_an_ask_up_and_the_note_waits_for_the_return', () => {
  // Control that is on is held instead (full access, build step 1): see "hidden with control on".
  for (const model of [asking(), granted()]) {
    const m = run(model, { type: 'hidden', wall: W });
    has(m, { ...CONTROL_START, can: 'yes', allow: true, hidden: true, ctlNote: noteAt(CTL_NOTES.background, C) });
    assert.equal(m.ctlNote.until, null);
    // Back on the page: the note gets its 4 s from the return.
    has(run(m, { type: 'visible', at: C + 20_000 }), { ctlNote: { text: CTL_NOTES.background.text, tone: 'warn', until: C + 24_000 } });
  }
  // With control off there is no note.
  has(run(canAsk(), { type: 'hidden', wall: W }), { control: 'off', ctlNote: null });
  // A note of another kind on a return is left as it is.
  const old = run(live(), { type: 'can', can: 'old' }, { type: 'ctl_tap', at: C }, { type: 'hidden', wall: W }, { type: 'visible', at: C + 50 });
  has(old, { ctlNote: noteAt(CTL_NOTES.old, C) });
});

test('a_lock_ends_control_and_its_note_waits_for_the_unlock', () => {
  for (const model of [on(), asking()]) {
    const m = run(model, { type: 'state', s: 'locked', at: C + 900 });
    has(m, { control: 'off', lockedOut: true, ctlNote: null, helper: 'locked' });
    // The helper's own control off / locked after it: nothing more.
    assert.equal(reduce(m, controlOff('locked', false, C + 905)), m);
    // The unlock: the note, once.
    const unlocked = run(m, { type: 'state', s: 'live', at: C + 60_000 });
    has(unlocked, { lockedOut: false, ctlNote: noteAt(CTL_NOTES.locked, C + 60_000) });
    has(run(unlocked, { type: 'state', s: 'live', at: C + 61_000 }), { ctlNote: noteAt(CTL_NOTES.locked, C + 60_000) });
  }
  // An ask refused for a lock, before the state or after it: the same note after the unlock.
  const refused = { type: 'ctl_no', why: whyOfCtlNo('locked'), at: C + 900 };
  const locks = { type: 'state', s: 'locked', at: C + 905 };
  for (const order of [[refused, locks], [locks, refused]]) {
    const m = run(asking(), ...order);
    has(m, { control: 'off', lockedOut: true, ctlNote: null, helper: 'locked' });
    has(run(m, { type: 'state', s: 'live', at: C + 60_000 }), { lockedOut: false, ctlNote: noteAt(CTL_NOTES.locked, C + 60_000) });
  }
  // A permission prompt or no signal is no lock: the helper suspends instead.
  for (const s of ['secure', 'nosignal']) has(run(on(), { type: 'state', s, at: C + 900 }), { control: 'on', lockedOut: false });
  // Locked with control off: no note after the unlock.
  has(run(canAsk(), { type: 'state', s: 'locked', at: C }, { type: 'state', s: 'live', at: C + 50 }), { ctlNote: null, lockedOut: false });
});

// ---- Full access, build step 2: the page's one note ----------------------------------------
// The plan's reading 16: 2 s after Lock PC the helper reads the lock state, and if the PC is not
// locked it sends lock_pc with ok false, once. The grant has ended either way.

/** The step's plan, read as the designs are: the note's words are quoted there. */
const PLAN_STEP2 = designWords('Full access, step 2').replaceAll('`', '');

/** Lock PC from control on: control off with why locked, and the helper's own control off after it. */
const lockAsked = () => run(on(), { type: 'ctl_off', why: 'locked', at: C + 900 }, controlOff('lock_pc', false, C + 905));
const NOT_LOCKED_AT = C + 2900;

test('the_note_that_the_pc_did_not_lock_has_the_plans_words_and_lasts', () => {
  assert.deepEqual(view.NOT_LOCKED_NOTE, { text: 'The PC did not lock.', ms: null, tone: 'warn' });
  assert.ok(Object.isFrozen(view.NOT_LOCKED_NOTE));
  assert.ok(PLAN_STEP2.includes(`"${view.NOT_LOCKED_NOTE.text}"`), 'the plan has the words');
  // It is no why of an ending and no note of the stage 2 design's tables.
  for (const table of [CTL_NOTES, CTL_WORDS]) {
    assert.equal(Object.values(table).some((note) => note.text === view.NOT_LOCKED_NOTE.text), false);
  }
});

test('a_pc_that_did_not_lock_is_said_at_once_and_the_unlock_note_is_not_waited_for', () => {
  const m = lockAsked();
  has(m, { control: 'off', lockedOut: true, ctlNote: null, helper: 'live' });
  const told = run(m, { type: 'lock_failed', at: NOT_LOCKED_AT });
  has(told, { control: 'off', lockedOut: false, ctlNote: noteAt(view.NOT_LOCKED_NOTE, NOT_LOCKED_AT) });
  assert.equal(told.ctlNote.until, null);
  assert.equal(screenOf(told, NOT_LOCKED_AT).ctlNote, 'The PC did not lock.');
  // It has no end of its own: its time never comes up.
  assert.equal(reduce(told, { type: 'note_over', at: NOT_LOCKED_AT + 600_000 }), told);
  assert.equal(screenOf(framesTo(told, NOT_LOCKED_AT + 20_000), NOT_LOCKED_AT + 20_000).ctlNote, 'The PC did not lock.');
  // The PC still live, said again, is no change: the note stays, and no unlock note comes.
  has(run(told, { type: 'state', s: 'live', at: NOT_LOCKED_AT + 50 }), { ctlNote: noteAt(view.NOT_LOCKED_NOTE, NOT_LOCKED_AT) });
  // Told with control off and no Lock PC before it, the same words.
  has(run(canAsk(), { type: 'lock_failed', at: C }), { control: 'off', lockedOut: false, ctlNote: noteAt(view.NOT_LOCKED_NOTE, C) });
});

test('the_note_that_the_pc_did_not_lock_goes_with_the_next_change_of_state', () => {
  const told = run(lockAsked(), { type: 'lock_failed', at: NOT_LOCKED_AT });
  for (const s of ['locked', 'secure', 'nosignal']) {
    const m = run(told, { type: 'state', s, at: NOT_LOCKED_AT + 3000 });
    has(m, { helper: s, ctlNote: null, lockedOut: false, control: 'off' });
    // The unlock after a late lock brings no note: control had ended before it.
    if (s === 'locked') has(run(m, { type: 'state', s: 'live', at: NOT_LOCKED_AT + 60_000 }), { ctlNote: null, lockedOut: false });
  }
  // A newer note takes its place, as any note does.
  has(run(framesTo(told, NOT_LOCKED_AT + 100), { type: 'ctl_tap', at: NOT_LOCKED_AT + 100 }), { control: 'asking', ctlNote: noteAt(CTL_WORDS.asking, NOT_LOCKED_AT + 100) });
  // Any other note on a change of state is left as it is.
  const tapped = run(canAsk(), { type: 'ctl_note', text: CTL_WORDS.cap.text, ms: null, at: C });
  has(run(tapped, { type: 'state', s: 'nosignal', at: C + 10 }), { ctlNote: { text: CTL_WORDS.cap.text, tone: 'warn', until: null } });
});

test('a_pc_that_did_not_lock_changes_nothing_outside_a_live_link_or_with_no_time', () => {
  for (const make of [idle, askingReply, linkingLink, over]) {
    const m = make();
    assert.equal(reduce(m, { type: 'lock_failed', at: C }), m, make.name);
  }
  const m = lockAsked();
  for (const at of [Number.NaN, undefined, '5']) assert.equal(reduce(m, { type: 'lock_failed', at }), m, String(at));
});

test('notes_come_and_go_by_their_time', () => {
  const m = on();
  const t = C + 1000;
  // The admin window: the note and the mark, 4 s from the last one.
  const blocked = run(m, { type: 'ctl_blocked', at: t });
  has(blocked, { blockedUntil: t + 4000, ctlNote: noteAt(CTL_WORDS.admin, t), control: 'on' });
  has(run(blocked, { type: 'ctl_blocked', at: t + 1000 }), { blockedUntil: t + 5000 });
  // A note the driver sets.
  const noted = run(m, { type: 'ctl_note', text: CTL_WORDS.cap.text, ms: 4000, at: t });
  has(noted, { ctlNote: { text: CTL_WORDS.cap.text, tone: 'warn', until: t + 4000 } });
  has(run(m, { type: 'ctl_note', text: 'x', ms: null, at: t }), { ctlNote: { text: 'x', tone: 'warn', until: null } });
  for (const bad of [{ text: '', ms: 4000 }, { text: 5, ms: 4000 }, { text: 'x', ms: -1 }, { text: 'x', ms: '4' }, { text: 'x' }]) {
    assert.equal(reduce(m, { type: 'ctl_note', at: t, ...bad }), m, JSON.stringify(bad));
  }
  // Its time up: cleared. Not a moment before, and never one that lasts.
  assert.equal(reduce(noted, { type: 'note_over', at: t + 3999 }), noted);
  has(run(noted, { type: 'note_over', at: t + 4000 }), { ctlNote: null });
  const lasting = run(m, { type: 'inp_unanswered', on: true });
  assert.equal(reduce(lasting, { type: 'note_over', at: t + 99_000 }), lasting);
  // A note outside a link, or an admin mark with control off: nothing.
  const off = canAsk();
  assert.equal(reduce(off, { type: 'ctl_blocked', at: t }), off);
  assert.equal(reduce(idle(), { type: 'ctl_note', text: 'x', ms: 4000, at: t }).ctlNote, null);
});

test('the_phone_leads_while_a_finger_moved_the_pointer_in_the_last_300_ms_or_it_holds_a_button', () => {
  assert.equal(LEAD_MS, 300);
  const m = run(on(), { type: 'lead', at: C + 500 });
  assert.equal(leads(m, C + 500, false), true);
  assert.equal(leads(m, C + 799, false), true);
  assert.equal(leads(m, C + 800, false), false, '300 ms on, the PC\'s place wins again');
  assert.equal(leads(m, C + 9000, true), true, 'a button held keeps the lead');
  // Held is on too; with control off or asking the phone never leads.
  assert.equal(leads(run(m, controlOff('nosignal', true)), C + 500, false), true);
  assert.equal(leads(on(), C + 120, false), false, 'no finger has moved it yet');
  for (const model of [canAsk(), asking()]) {
    assert.equal(leads(model, C, true), false);
    assert.equal(leads({ ...model, leadAt: C }, C, false), false);
  }
});

test('the_mode_and_the_lead_are_kept', () => {
  const m = on();
  has(run(m, { type: 'mode', mode: 'touch', at: C + 300 }), { mode: 'touch', ctlNote: noteAt(CTL_WORDS.touch, C + 300) });
  has(run(m, { type: 'mode', mode: 'touch', at: C + 300 }, { type: 'mode', mode: 'pad', at: C + 400 }), { mode: 'pad', ctlNote: noteAt(CTL_WORDS.pad, C + 400) });
  for (const mode of ['fly', null, undefined]) assert.equal(reduce(m, { type: 'mode', mode, at: C }), m);
  has(run(m, { type: 'lead', at: C + 500 }), { leadAt: C + 500 });
  const off = canAsk();
  assert.equal(reduce(off, { type: 'lead', at: C }), off);
});

test('back_turns_control_off_or_gives_the_ask_up_and_is_stage_1s_otherwise', () => {
  assert.equal(backOf(canAsk()), null);
  for (const model of [asking(), granted(), on(), run(on(), controlOff('nosignal', true))]) {
    assert.equal(backOf(model), 'control');
    has(run(model, { type: 'back', at: C + 900 }), { control: 'off', ctlNote: noteAt(CTL_NOTES.tap, C + 900) });
  }
  const off = canAsk();
  assert.equal(reduce(off, { type: 'back', at: C }), off);
});

test('the_end_of_the_session_puts_control_back', () => {
  for (const model of [on(), asking()]) {
    const ended = run(model, { type: 'end', why: 'silence' });
    has(ended, { ...CONTROL_START, phase: 'over' });
    has(run(model, { type: 'close' }), { ...CONTROL_START, phase: 'idle' });
  }
});

test('every note has its tone in the view, and with none there is none', () => {
  const t = C + 900;
  has(screenOf(canAsk(), t), { ctlNote: '', ctlTone: '' });
  has(screenOf(asking(), C), { ctlNote: 'Asking the PC…', ctlTone: 'info' });
  has(screenOf(on(), C + 130), { ctlNote: "You're in control.", ctlTone: 'info' });
  for (const mode of ['pad', 'touch']) has(screenOf(run(on(), { type: 'mode', mode, at: t }), t), { ctlNote: CTL_WORDS[mode].text, ctlTone: 'info' });
  has(screenOf(run(on(), { type: 'inp_unanswered', on: true }), t), { ctlNote: 'Waiting for the PC…', ctlTone: 'info' });
  has(screenOf(run(on(), { type: 'ctl_off', why: 'tap', at: t }), t), { ctlNote: 'Control is off.', ctlTone: 'info' });
  // A fault, a refusal, and any words that come with the event.
  has(screenOf(run(on(), { type: 'inp_closed', at: t }), t), { ctlNote: CTL_NOTES.channel.text, ctlTone: 'warn' });
  has(screenOf(run(on(), { type: 'ctl_blocked', at: t }), t), { ctlNote: CTL_WORDS.admin.text, ctlTone: 'warn' });
  const said = run(on(), { type: 'ctl_note', text: 'x', ms: 4000, at: t });
  has(screenOf(said, t), { ctlNote: 'x', ctlTone: 'warn' });
  // Its time is up: no words and no tone, also before note_over comes.
  has(screenOf(said, t + 4000), { ctlNote: '', ctlTone: '' });
  // The stop key's sentence stands behind the other notes, as a warning.
  const waits = run(on(), controlOff('nostop', true, C + 5000), { type: 'mode', mode: 'touch', at: C + 5000 });
  has(screenOf(waits, C + 5000), { ctlNote: CTL_WORDS.touch.text, ctlTone: 'info' });
  has(screenOf(waits, C + 9000), { ctlNote: view.STOP_NOTES.nostop.text, ctlTone: 'warn' });
  // The note that comes with a right code.
  has(screenOf(run(atCode(), { type: 'code_ok', at: K + 300, note: 'Two lines.' }), K + 310), { ctlNote: 'Two lines.', ctlTone: 'warn' });
});

test('the_control_events_need_their_time', () => {
  const at = Number.NaN;
  const cases = [
    [canAsk(), { type: 'ctl_tap', at }], [asking(), { type: 'ctl_granted', g: 7, at }], [granted(), { ...controlOn(), at }],
    [asking(), { type: 'ctl_no', why: 'no_channel', at }], [asking(), { type: 'inp_open', at }], [on(), { type: 'inp_closed', at }],
    [on(), { type: 'ctl_off', why: 'tap', at }], [on(), { type: 'ctl_blocked', at }], [on(), { type: 'ctl_note', text: 'x', ms: 1, at }],
    [on(), { type: 'lead', at }], [on(), { type: 'back', at }], [asking(), { type: 'ctl_fresh', at }],
    [on(), { type: 'mode', mode: 'touch', at }], [run(on(), { type: 'ctl_blocked', at: C }), { type: 'note_over' }],
    [on(), { type: 'mod', m: 'ControlLeft', at }], [on(), { type: 'mod', m: 'ControlLeft' }],
    [pastTheCode(), { type: 'end_lock', on: false, at }], [pastTheCode(), { type: 'end_lock', on: false }],
  ];
  for (const [model, ev] of cases) assert.equal(reduce(model, ev), model, ev.type);
});

// ---- Stage 2: the keyboard, the modifiers and the ⋯ panel in the reducer -------------------
// "The keyboard", "The view model and the page's files" and "State changes" in the stage 2
// design. The page reads the phone's keyboard and opens the panel; the key row's modifiers are
// kept as `mods` (Ctrl, Alt, Shift, Win: '-' off, 'a' armed, 'l' locked).

const K = C + 400; // a moment while the picture of on() is still Live
const tapMod = (m, at) => ({ type: 'mod', m, at });
/** Control on, with the keyboard and the panel open, Ctrl armed and Shift locked. */
const keyed = () => run(on(), { type: 'keyboard', open: true }, { type: 'more', open: true },
  tapMod('ControlLeft', K), tapMod('ShiftLeft', K + 10), tapMod('ShiftLeft', K + 20));

test('typing_the_keyboard_and_the_panel_are_set_by_the_page', () => {
  const m = on();
  has(run(m, { type: 'typing', typing: 'compose' }), { typing: 'compose', ctlNote: m.ctlNote });
  has(run(m, { type: 'typing', typing: 'compose' }, { type: 'typing', typing: 'live' }), { typing: 'live' });
  has(run(m, { type: 'keyboard', open: true }), { keyboard: true });
  has(run(m, { type: 'keyboard', open: true }, { type: 'keyboard', open: false }), { keyboard: false });
  has(run(m, { type: 'more', open: true }), { more: true });
  has(run(m, { type: 'more', open: true }, { type: 'more', open: false }), { more: false });
  for (const typing of ['voice', 'Live', null, undefined]) assert.equal(reduce(m, { type: 'typing', typing }), m, String(typing));
  for (const open of ['yes', 1, null, undefined]) {
    assert.equal(reduce(m, { type: 'keyboard', open }), m, String(open));
    assert.equal(reduce(m, { type: 'more', open }), m, String(open));
  }
  // What is already so changes nothing.
  assert.equal(reduce(m, { type: 'keyboard', open: false }), m);
  assert.equal(reduce(m, { type: 'more', open: false }), m);
  assert.equal(reduce(m, { type: 'typing', typing: 'live' }), m);
  // Held, the dock and the key row stay: the keyboard and the panel still open.
  has(run(m, controlOff('nosignal', true), { type: 'keyboard', open: true }, { type: 'more', open: true }), { keyboard: true, more: true });
  // With control off or asking there is no ⌨ and no ⋯: nothing opens.
  for (const model of [canAsk(), asking(), granted()]) {
    assert.equal(reduce(model, { type: 'keyboard', open: true }), model);
    assert.equal(reduce(model, { type: 'more', open: true }), model);
  }
  // The switch is the session's, as the mode is: taken on a link only.
  for (const model of [idle(), askingReply(), over()]) assert.equal(reduce(model, { type: 'typing', typing: 'compose' }), model);
});

test('a_modifier_tap_arms_locks_and_turns_off_and_only_while_control_takes_input', () => {
  const going = framesTo(on(), K + 400); // frames keep the picture Live
  let m = run(going, tapMod('ShiftLeft', K));
  has(m, { mods: '--a-', modAt: K });
  m = run(m, tapMod('ShiftLeft', K + 300));
  has(m, { mods: '--l-', modAt: K + 300 });
  has(run(m, tapMod('ShiftLeft', K + 350)), { mods: '----', modAt: K + 350 });
  has(run(going, tapMod('AltLeft', K), tapMod('AltLeft', K + 301)), { mods: '----' });
  has(run(going, tapMod('MetaLeft', K), tapMod('ControlLeft', K + 50)), { mods: 'a--a' });
  // Held: refused, so the phone never shows a lock the PC didn't get. Stalled, suspended, no answers.
  const stalled = on();
  assert.equal(reduce(stalled, tapMod('ShiftLeft', F + STALL_MS)), stalled);
  for (const held of [run(on(), controlOff('nosignal', true)), run(on(), { type: 'inp_unanswered', on: true })]) {
    assert.equal(reduce(held, tapMod('ShiftLeft', K)), held);
  }
  // Off or asking: nothing to hold.
  for (const model of [canAsk(), asking(), granted()]) assert.equal(reduce(model, tapMod('ShiftLeft', K)), model);
  // A modifier the page doesn't know: nothing.
  for (const name of ['KeyA', 'Shift', '', undefined]) assert.equal(reduce(on(), tapMod(name, K)).mods, '----', String(name));
});

test('held_a_modifier_tap_that_turns_one_off_is_taken_and_one_that_arms_or_locks_is_refused', () => {
  const locked = run(framesTo(on(), K + 400), tapMod('ShiftLeft', K), tapMod('ShiftLeft', K + 100), tapMod('ControlLeft', K + 200));
  has(locked, { mods: 'a-l-' });
  const stalledAt = locked.frameAt + STALL_MS + 10;
  const cases = [[locked, stalledAt], [run(locked, { type: 'inp_unanswered', on: true }), K + 1000]];
  for (const [held, at] of cases) {
    // Letting go is never refused: the locked one unlocks, the armed one turns off.
    has(run(held, tapMod('ShiftLeft', at)), { mods: 'a---', modAt: at });
    has(run(held, tapMod('ControlLeft', at)), { mods: '--l-', modAt: at });
    // A tap that arms one, or locks an armed one, is new input: refused.
    assert.equal(reduce(held, tapMod('AltLeft', at)), held);
  }
  const unanswered = run(locked, { type: 'inp_unanswered', on: true });
  assert.equal(reduce(unanswered, tapMod('ControlLeft', K + 250)), unanswered, 'a second tap within 300 ms would lock it');
});

test('a_use_turns_the_armed_modifiers_off_and_the_pc_letting_go_the_locked_ones', () => {
  const m = keyed();
  has(m, { mods: 'a-l-' });
  has(run(m, { type: 'mods_used' }), { mods: '--l-' });
  // The PC let go of what was held (the helper's silence rule): those locked turn off on the phone.
  has(run(m, { type: 'mods_let_go', keys: ['ShiftLeft'] }), { mods: 'a---' });
  // Nothing to change: the same model.
  assert.equal(reduce(m, { type: 'mods_let_go', keys: ['ControlLeft'] }), m, 'an armed one is not down at the PC');
  const plain = on();
  assert.equal(reduce(plain, { type: 'mods_used' }), plain);
  assert.equal(reduce(plain, { type: 'mods_let_go', keys: ['ShiftLeft'] }), plain);
  assert.equal(reduce(plain, { type: 'mods_let_go' }), plain);
  const off = canAsk();
  assert.equal(reduce(off, { type: 'mods_used' }), off);
});

test('a_suspension_turns_the_modifiers_off_and_closes_the_keyboard_and_the_panel_and_a_new_epoch_lets_go_of_the_locked_ones', () => {
  const m = keyed();
  has(m, { mods: 'a-l-', keyboard: true, more: true });
  // No signal or a permission prompt: the epoch 0, and all of it put back.
  has(run(m, controlOff('nosignal', true, K + 50)), { epoch: 0, mods: '----', keyboard: false, more: false });
  // The picture's size changed: a new epoch with no suspension between. The helper let go of
  // everything, so the locked ones turn off; the armed ones are not down at the PC and stay.
  has(run(m, { ...controlOn(K + 50), epoch: 2, why: 'back' }), { epoch: 2, mods: 'a---', keyboard: true, more: true });
  // The same epoch again changes nothing.
  assert.deepEqual(reduce(m, controlOn(K + 50)), m);
});

test('back_closes_the_panel_first_then_turns_control_off', () => {
  const m = run(on(), { type: 'more', open: true });
  assert.equal(backOf(m), 'more');
  const closed = run(m, { type: 'back', at: K });
  has(closed, { more: false, control: 'on', ctlNote: m.ctlNote });
  assert.equal(backOf(closed), 'control');
  has(run(closed, { type: 'back', at: K + 10 }), { control: 'off', ctlNote: noteAt(CTL_NOTES.tap, K + 10) });
  // Held too.
  assert.equal(backOf(run(m, { type: 'inp_unanswered', on: true })), 'more');
  assert.equal(backOf(canAsk()), null);
});

// ---- The calmer controls: the Quick keys beside the ⋯ panel --------------------------------

/** Control on, with the keyboard and the Quick keys open. */
const quicked = () => run(on(), { type: 'keyboard', open: true }, { type: 'quick', open: true });

test('quick_opens_and_closes_beside_the_panel_and_never_with_it', () => {
  const m = on();
  has(run(m, { type: 'quick', open: true }), { quick: true, more: false });
  has(run(m, { type: 'quick', open: true }, { type: 'quick', open: false }), { quick: false });
  for (const open of ['yes', 1, null, undefined]) assert.equal(reduce(m, { type: 'quick', open }), m, String(open));
  // What is already so changes nothing.
  assert.equal(reduce(m, { type: 'quick', open: false }), m);
  const open = quicked();
  assert.equal(reduce(open, { type: 'quick', open: true }), open);
  // Opening one shuts the other; closing one leaves the other as it is.
  has(run(open, { type: 'more', open: true }), { quick: false, more: true, keyboard: true });
  has(run(keyed(), { type: 'quick', open: true }), { quick: true, more: false, keyboard: true, mods: 'a-l-' });
  assert.equal(reduce(open, { type: 'more', open: false }), open);
  const panel = keyed();
  assert.equal(reduce(panel, { type: 'quick', open: false }), panel);
  // The keyboard opens and shuts under it.
  has(run(open, { type: 'keyboard', open: false }), { quick: true, keyboard: false });
  // Held, it still opens, as the panel does; off or asking, nothing does.
  has(run(m, controlOff('nosignal', true), { type: 'quick', open: true }), { quick: true });
  for (const model of [canAsk(), asking(), granted()]) assert.equal(reduce(model, { type: 'quick', open: true }), model);
});

test('quick_closes_wherever_the_panel_does', () => {
  const m = quicked();
  has(m, { quick: true, keyboard: true });
  // A suspension, the page hidden, and every way control goes off.
  has(run(m, controlOff('nosignal', true, K + 50)), { control: 'on', quick: false, more: false });
  has(run(m, { type: 'hidden', wall: W }), { control: 'on', quick: false, more: false });
  for (const ev of [
    { type: 'ctl_off', why: 'tap', at: K + 50 }, controlOff('tray', false, K + 50), { type: 'inp_closed', at: K + 50 },
    { type: 'state', s: 'locked', at: K + 50 },
  ]) has(run(m, ev), { control: 'off', quick: false });
  has(run(m, { type: 'end', why: 'silence' }), { quick: false });
  // A new epoch with no suspension between leaves it open, as it leaves the panel.
  has(run(m, { ...controlOn(K + 50), epoch: 2, why: 'back' }), { epoch: 2, quick: true });
});

test('back_closes_quick_first_then_control', () => {
  const m = run(on(), { type: 'quick', open: true });
  assert.equal(backOf(m), 'quick');
  // Quick before the panel, whatever a model would hold.
  assert.equal(backOf({ ...m, more: true }), 'quick');
  has(run({ ...m, more: true }, { type: 'back', at: K }), { quick: false, more: true, control: 'on' });
  const closed = run(m, { type: 'back', at: K });
  has(closed, { quick: false, control: 'on', ctlNote: m.ctlNote });
  assert.equal(backOf(closed), 'control');
  has(run(closed, { type: 'back', at: K + 10 }), { control: 'off' });
  // Held too.
  assert.equal(backOf(run(m, { type: 'inp_unanswered', on: true })), 'quick');
});

test('the_view_says_whether_quick_is_open', () => {
  has(screenOf(on(), K), { quick: false });
  has(screenOf(quicked(), K), { quick: true, more: false, keyboard: true });
  has(screenOf(run(quicked(), { type: 'ctl_off', why: 'tap', at: K }), K), { quick: false });
});

test('control_going_off_keeps_typing_and_puts_the_keyboard_the_panel_and_the_modifiers_back', () => {
  const m = run(keyed(), { type: 'typing', typing: 'compose' });
  const back = { typing: 'compose', mods: '----', modAt: 0, keyboard: false, more: false };
  for (const ev of [
    { type: 'ctl_off', why: 'tap', at: K + 50 }, controlOff('tray', false, K + 50), { type: 'inp_closed', at: K + 50 },
    { type: 'state', s: 'locked', at: K + 50 },
  ]) {
    has(run(m, ev), { control: 'off', ...back });
  }
  // Hidden, control is held and not off (full access, build step 1): put back as at a suspension.
  has(run(m, { type: 'hidden', wall: W }), { control: 'on', typing: 'compose', mods: '----', keyboard: false, more: false });
  // The Live | Compose switch lasts until the session ends.
  has(run(m, { type: 'end', why: 'silence' }), { typing: 'live' });
  has(run(m, { type: 'close' }), { typing: 'live' });
});

test('the_view_shows_the_key_row_typing_the_modifiers_the_panel_and_the_keyboard', () => {
  // "Layout": the key row comes with control on or held. (In landscape the page shows it only
  // while the keyboard or the panel is open: that is the page's, by its orientation.)
  has(screenOf(on(), K), { keys: true, typing: 'live', mods: '----', more: false, keyboard: false });
  has(screenOf(run(keyed(), { type: 'typing', typing: 'compose' }), K + 30), { keys: true, typing: 'compose', mods: 'a-l-', more: true, keyboard: true });
  has(screenOf(on(), F + STALL_MS), { control: 'held', keys: true });
  has(screenOf(run(on(), controlOff('nosignal', true)), K), { control: 'held', keys: true });
  // Off and asking: no key row.
  for (const model of [idle(), live(), canAsk(), asking(), granted(), over()]) has(screenOf(model, K), { keys: false });
  // Off again, the switch stays as the owner left it.
  has(screenOf(run(on(), { type: 'typing', typing: 'compose' }, { type: 'ctl_off', why: 'tap', at: K }), K), { keys: false, typing: 'compose' });
});

// ---- Full access, build step 1: control held while the app is away -----------------------
// "Control comes back after the app was away" in the full access design, "The rules for H",
// the page's half: hidden, control is held; back, the helper's control on brings it back.

const { BACK_WAIT_MS, heldExpired } = view;
/** The page hidden with control on. */
const away = () => run(on(), { type: 'hidden', wall: W });
/** The page seen again at `at`. */
const back = (model, at) => run(model, { type: 'visible', at });

test('hidden with control on: everything is let go, pause is said, and no ctl_off goes', () => {
  // The reducer's part: control stays on, held at epoch 0, as at a suspension. The modifiers
  // turn off and the keyboard and the panel close (the helper lets go of all); no note.
  const m = run(keyed(), { type: 'hidden', wall: W });
  has(m, {
    control: 'on', granted: true, inpOpen: true, grantNo: 7, epoch: 0, hidden: true, heldAway: true,
    mods: '----', keyboard: false, more: false,
  });
  assert.notEqual(m.ctlNote?.text, CTL_NOTES.background.text);
  assert.equal(controlOf(m, K), 'held');
  assert.equal(accepts(m, K), false);
  // Hidden twice keeps it as it is.
  assert.equal(reduce(m, { type: 'hidden', wall: W + 5 }), m);
  // The control on of no return is not the answer: a page still hidden takes none.
  assert.equal(reduce(m, { ...controlOn(K + 10), epoch: 2, why: 'resumed' }), m);
});

test('off paused with keep true shows held, with no note', () => {
  for (const r of ['paused', 'face']) {
    const m = run(away(), controlOff(r, true, C + 950));
    has(m, { control: 'on', epoch: 0, heldAway: true, ctlNote: away().ctlNote });
    assert.equal(controlOf(m, C + 950), 'held', r);
    has(screenOf(m, C + 950), { control: 'held', frame: 'held', dock: true });
    // Back: still held, and still no note.
    const seen = back(m, C + 5000);
    assert.equal(controlOf(seen, C + 5000), 'held', r);
    assert.notEqual(seen.ctlNote?.text, CTL_NOTES.background.text);
  }
  // A missing tray part (`face`) is held the same way with the page in front.
  const face = run(on(), controlOff('face', true));
  has(face, { control: 'on', epoch: 0, heldAway: false });
  assert.equal(controlOf(face, C + 900), 'held');
});

test('back inside a minute: resume, then control on at the helper\'s word, with no ask and no tap', () => {
  const seen = back(run(away(), controlOff('paused', true, C + 950)), C + 5000);
  has(seen, { hidden: false, control: 'on', epoch: 0, heldAway: true, ctlStep: null });
  // The helper's control on, in a new epoch: on once the picture is Live again.
  const resumed = run(seen, { ...controlOn(C + 5100), epoch: 2, why: 'resumed' });
  has(resumed, { control: 'on', epoch: 2, heldAway: false, grantNo: 7 });
  assert.equal(controlOf(resumed, C + 5100), 'held', 'Resuming until the first frame');
  const live2 = run(resumed, { type: 'frame', at: C + 5150 });
  assert.equal(controlOf(live2, C + 5150), 'on');
  assert.equal(accepts(live2, C + 5150), true);
  // No wait runs out once it is on.
  assert.equal(heldExpired(live2, C + 5000 + BACK_WAIT_MS + 1), false);
  // Another grant's control on is not this one's.
  assert.equal(reduce(seen, { ...controlOn(C + 5100), g: 8, epoch: 2 }), seen);
});

test('an old helper\'s keep false: today\'s note, and view only', () => {
  // Helper 0.2.0 ends the grant at pause: control off / paused, keep false. The note waits for the return.
  const ended = run(away(), controlOff('paused', false, C + 950));
  has(ended, { ...CONTROL_START, can: 'yes', allow: true, hidden: true, heldAway: false, ctlNote: noteAt(CTL_NOTES.background, C + 950) });
  assert.equal(ended.ctlNote.until, null);
  assert.equal(controlOf(ended, C + 950), 'off');
  has(back(ended, C + 20_000), { ctlNote: { text: CTL_NOTES.background.text, tone: 'warn', until: C + 24_000 } });
  // A frozen page reads the answer only after its return: the note still gets its 4 s.
  const late = run(back(away(), C + 20_000), controlOff('paused', false, C + 20_050));
  has(late, { control: 'off', ctlNote: { text: CTL_NOTES.background.text, tone: 'warn', until: C + 24_050 } });
});

test('held, and control does not come back in 3 s: the note', () => {
  assert.equal(BACK_WAIT_MS, 3000);
  const seen = back(run(away(), controlOff('paused', true, C + 950)), C + 5000);
  assert.equal(heldExpired(seen, C + 5000 + BACK_WAIT_MS - 1), false);
  assert.equal(heldExpired(seen, C + 5000 + BACK_WAIT_MS), true);
  // The driver then drops control with the note of today's way, which gets its 4 s.
  const dropped = run(seen, { type: 'ctl_off', why: 'background', at: C + 8000 });
  has(dropped, { ...CONTROL_START, can: 'yes', allow: true, heldAway: false, ctlNote: { text: CTL_NOTES.background.text, tone: 'warn', until: C + 12_000 } });
  // While hidden no wait runs, and a hold of another kind (a prompt, no signal) has none.
  assert.equal(heldExpired(away(), C + 60_000), false);
  assert.equal(heldExpired(run(on(), controlOff('nosignal', true)), C + 60_000), false);
  for (const model of [canAsk(), asking(), granted(), on(), idle(), over()]) assert.equal(heldExpired(model, C + 60_000), false);
});

test('hidden while asking: the ask is given up, as today', () => {
  for (const model of [asking(), granted()]) {
    const m = run(model, { type: 'hidden', wall: W });
    has(m, { ...CONTROL_START, can: 'yes', allow: true, hidden: true, heldAway: false, ctlNote: noteAt(CTL_NOTES.background, C) });
    assert.equal(m.ctlNote.until, null);
    has(back(m, C + 20_000), { ctlNote: { text: CTL_NOTES.background.text, tone: 'warn', until: C + 24_000 } });
  }
});

test('reasons 14 and 15 have names and show no note', () => {
  assert.equal(INP_REASONS[14], 'owed');
  assert.equal(INP_REASONS[15], 'wait');
  assert.equal(reasonOf(14), 'owed');
  assert.equal(reasonOf(15), 'wait');
  for (const reason of ['owed', 'wait']) assert.equal(noteOfRefusal(reason, null), null, reason);
  // The others are as they were.
  assert.deepEqual(noteOfRefusal('admin', null), CTL_WORDS.admin);
  assert.deepEqual(noteOfRefusal('other', null), CTL_WORDS.other);
});

// ---- Full access, build step 3: Windows' own screens ------------------------------------
// `state` carries `d` with live while the picture shows a permission prompt, the lock screen or
// the sign-in screen. "The page" in the full access design; Part P of the step's plan.

/** The full access design, read as the others are: the labels and the sentences are quoted there. */
const FULL_SPEC = designWords('Full access').replaceAll('`', '');
const PLAN_STEP3 = designWords('Full access, step 3').replaceAll('`', '');
const PIN_TEXT = 'Windows is locked. Tap Control to type your PIN.';
const STOP_TEXTS = {
  stop_first: "Control can't go on here yet: press Ctrl+Alt+Backspace once on this screen at the PC.",
  nostop: "Control can't go on here: the stop key can't be set on this screen.",
};
const LABELS = { prompt: 'Windows asks for permission', lock: 'Lock screen', signin: 'Sign-in screen' };
const shown = (d, at) => ({ type: 'state', s: 'live', at, ...(d ? { d } : {}) });
const S = C + 900;

test('each of Windows own screens shows its label, and with no d the page is as today', () => {
  assert.deepEqual(view.DESK_LABELS, LABELS);
  assert.ok(Object.isFrozen(view.DESK_LABELS));
  for (const [d, label] of Object.entries(LABELS)) {
    assert.ok(FULL_SPEC.includes(`"${label}"`), 'the design has the words');
    const m = run(live(), shown(d, S));
    has(m, { helper: 'live', desk: d, ctlNote: null });
    has(screenOf(m, F), { name: 'live', desk: d, deskLabel: label });
    // While the picture is dimmed it is still that screen.
    has(screenOf(m, S + STALL_MS), { name: 'stalled', desk: d, deskLabel: label });
    // Gone with the next state that doesn't say it.
    has(run(m, shown('', S + 50)), { desk: '' });
    for (const s of ['locked', 'secure', 'nosignal']) {
      const other = run(m, { type: 'state', s, d, at: S + 50 });
      has(other, { helper: s, desk: '' });
      has(screenOf(other, S + 50), { desk: '', deskLabel: '' });
    }
    // And with the session, however it goes.
    has(run(m, { type: 'end', why: 'stopped' }), { desk: '' });
    has(run(m, { type: 'close' }), { desk: '' });
  }
  // No d, or one the page doesn't know: the model and the view are today's.
  for (const d of [undefined, '', 'normal', 'Lock', 'constructor', null, 5]) {
    has(reduce(live(), { type: 'state', s: 'live', d, at: S }), { desk: '' });
  }
  has(screenOf(live(), F), { desk: '', deskLabel: '' });
  // Before the first picture there is nothing to label.
  has(screenOf(run(up(), shown('lock', L + 5)), L + 5), { name: 'linking', desk: 'lock', deskLabel: '' });
});

test('after a lock ended the grant the note says to tap Control, in either order of the two messages', () => {
  assert.deepEqual(view.PIN_NOTE, { text: PIN_TEXT, ms: null, tone: 'warn' });
  assert.ok(FULL_SPEC.includes(`"${PIN_TEXT}"`) && PLAN_STEP3.includes(`"${PIN_TEXT}"`));
  const ended = (why) => controlOff(why, false, S);
  for (const order of [
    [ended('locked'), shown('lock', S + 5)],
    [shown('lock', S), ended('locked')],
    // Lock PC from the phone.
    [{ type: 'ctl_off', why: 'locked', at: S }, ended('lock_pc'), shown('lock', S + 5)],
    // A lock that first reads as a prompt (the plan's reading 2).
    [shown('prompt', S), ended('locked'), shown('lock', S + 5)],
    [ended('locked'), shown('prompt', S + 2), shown('lock', S + 5)],
    [shown('prompt', S), shown('lock', S + 5), ended('locked')],
  ]) {
    const m = run(on(), ...order);
    has(m, { control: 'off', desk: 'lock', lockedOut: false, ctlNote: noteAt(view.PIN_NOTE, 0) });
    // It lasts, and Control can be tapped there.
    const t = S + 30_000;
    has(screenOf(framesTo(m, t), t), { ctlNote: PIN_TEXT, canAsk: true, deskLabel: 'Lock screen' });
    // The unlock takes it away, with no second note about the same lock.
    has(run(m, shown('', S + 60_000)), { ctlNote: null, lockedOut: false, desk: '' });
    // The tap asks, and the grant on the lock screen is not ended by the screen it began on.
    const again = run(framesTo(m, S + 100), { type: 'ctl_tap', at: S + 100 });
    has(again, { control: 'asking', ctlNote: noteAt(CTL_WORDS.asking, S + 100) });
    const back2 = run(again, { type: 'ctl_granted', g: 8, at: S + 110 }, { type: 'inp_open', at: S + 120 }, { ...controlOn(S + 130), g: 8 });
    has(back2, { control: 'on', desk: 'lock' });
    has(run(back2, shown('lock', S + 140)), { control: 'on' });
    // Nor by the unlock.
    has(run(back2, shown('', S + 150)), { control: 'on', desk: '' });
  }
});

test('a lock with no grant says nothing but its label, and an ask waits for the helpers own word', () => {
  has(run(canAsk(), shown('lock', S)), { control: 'off', ctlNote: null, lockedOut: false });
  // An ask on its way at the lock: the helper answers it. Refused for the lock, or given there.
  const m = run(asking(), shown('lock', S));
  has(m, { control: 'asking', ctlStep: 'grant' });
  has(run(m, { type: 'ctl_no', why: whyOfCtlNo('locked'), at: S + 5 }), { control: 'off', ctlNote: noteAt(view.PIN_NOTE, 0) });
  has(run(m, { type: 'ctl_granted', g: 7, at: S + 5 }), { control: 'asking', ctlStep: 'channel' });
});

test('the sign-in screen ends the grant with todays note of a lock, at once', () => {
  for (const order of [[controlOff('locked', false, S), shown('signin', S + 5)], [shown('signin', S + 5), controlOff('locked', false, S + 6)]]) {
    has(run(on(), ...order), { control: 'off', desk: 'signin', lockedOut: false, ctlNote: noteAt(CTL_NOTES.locked, S + 5) });
  }
});

test('control goes on across a permission prompt and back', () => {
  const m = run(on(), shown('prompt', S), { ...controlOn(S + 5), epoch: 2, why: 'back' });
  has(m, { control: 'on', epoch: 2, desk: 'prompt' });
  has(run(m, shown('', S + 900), { ...controlOn(S + 905), epoch: 3, why: 'back' }), { control: 'on', epoch: 3, desk: '' });
});

test('the PC not locking is taken back by a lock screen that shows after all', () => {
  const told = run(on(), { type: 'ctl_off', why: 'locked', at: S }, { type: 'lock_failed', at: S + 2000 });
  has(run(told, shown('lock', S + 2500)), { ctlNote: null, desk: 'lock' });
});

// ---- A screen the helper can't reach ----
// The helper suspends the grant (control off / secure, keep true) and then says state locked, for
// stage 1's Locked view. It is no lock: the grant comes back when the screen does. A real lock is
// the helper's control off / locked, keep false, for a suspended grant too (0.2.0 and later).

const LOCKED = (at) => ({ type: 'state', s: 'locked', at });
/** Control on, then held for a screen out of reach: the two messages as the helper sends them. */
const outOfReach = (model = on()) => run(model, controlOff('secure', true, S), LOCKED(S + 5));

test('a screen the helper cannot reach holds control under the Locked view, and control on brings it back', () => {
  const m = outOfReach(run(on(), { type: 'note_over', at: C + 4120 })); // "You're in control." is over
  has(m, { control: 'on', epoch: 0, helper: 'locked', lockedOut: false, ctlNote: null });
  has(screenOf(m, S + 5), { name: 'locked', text: 'The PC is locked', control: 'held', dock: true, ctlNote: '' });
  assert.equal(accepts(m, S + 5), false);
  // Said again, and a minute on: still held.
  has(run(m, LOCKED(S + 60_000)), { control: 'on', epoch: 0, lockedOut: false });
  // The screen is back: the state first, then control on, with no word of a lock.
  const back = run(m, shown('', S + 900), { type: 'frame', at: S + 901 }, { ...controlOn(S + 905), epoch: 2, why: 'back' });
  has(back, { control: 'on', epoch: 2, lockedOut: false, ctlNote: null });
  assert.equal(accepts(back, S + 905), true);
  // It held that once. The next state locked with no word before it ends control, as ever.
  has(run(back, LOCKED(S + 2000)), { control: 'off', lockedOut: true });
  // A grant still being set up is held too, and turns on with its epoch.
  const early = outOfReach(run(granted(), { type: 'inp_open', at: C + 110 }));
  has(early, { control: 'asking', granted: true, lockedOut: false });
  assert.equal(controlExpired(early, S + 60_000, true), null, 'its wait stands still');
  const on2 = run(early, shown('', S + 900), { type: 'frame', at: S + 901 }, { ...controlOn(S + 905), why: 'back' });
  has(on2, { control: 'on', ctlNote: noteAt(CTL_WORDS.on, S + 905) });
});

test('a real lock ends control from every state of it, in either order of the two messages', () => {
  const states = {
    on: on(),
    'the grant in, its channel not': granted(),
    'held for the face': run(on(), controlOff('face', true, S - 100)),
    'held for the stop key': run(on(), controlOff('stop_first', true, S - 100)),
    'held for no picture': run(on(), controlOff('nosignal', true, S - 100)),
    'held for a prompt': run(on(), controlOff('secure', true, S - 100), { type: 'state', s: 'secure', at: S - 95 }),
    'held for a screen out of reach': outOfReach(run(on(), controlOff('face', true, S - 200), { ...controlOn(S - 100), epoch: 2 })),
  };
  for (const [name, model] of Object.entries(states)) {
    const word = controlOff('locked', false, S + 10);
    for (const order of [[word, LOCKED(S + 15)], [LOCKED(S + 5), word]]) {
      const m = run(model, ...order);
      has(m, { ...CONTROL_START, can: 'yes', allow: true, lockedOut: true, ctlNote: null, helper: 'locked' });
      has(run(m, shown('', S + 60_000)), { control: 'off', lockedOut: false, ctlNote: noteAt(CTL_NOTES.locked, S + 60_000) });
      // A control on that comes late is of a grant that is gone.
      has(run(m, { ...controlOn(S + 60_000), epoch: 9, why: 'back' }), { control: 'off', epoch: 0 });
    }
    // Only the reason secure holds at a state locked: any other ends control with no more words.
    if (!name.includes('prompt') && !name.includes('reach')) has(run(model, LOCKED(S + 5)), { control: 'off', lockedOut: true });
  }
  // Held for a screen out of reach, and the lock screen itself shows: ended with the PIN sentence.
  const reached = outOfReach();
  for (const order of [[controlOff('locked', false, S + 10), shown('lock', S + 15)], [shown('lock', S + 10), controlOff('locked', false, S + 15)]]) {
    const m = run(reached, ...order);
    has(m, { control: 'off', lockedOut: false, desk: 'lock' });
    assert.equal(m.ctlNote.text, view.PIN_NOTE.text);
  }
  // The last word on the hold counts: another reason after secure, then a state locked.
  has(run(on(), controlOff('secure', true, S), controlOff('face', true, S + 5), LOCKED(S + 10)), { control: 'off', lockedOut: true });
});

test('held for a screen out of reach, a tap on Control, the end of the link and the app going away do as ever', () => {
  const m = outOfReach();
  const tapped = run(m, { type: 'ctl_off', why: 'tap', at: S + 100 });
  has(tapped, { ...CONTROL_START, can: 'yes', allow: true, lockedOut: false, ctlNote: noteAt(CTL_NOTES.tap, S + 100) });
  has(run(tapped, shown('', S + 900), { ...controlOn(S + 905), epoch: 2, why: 'back' }), { control: 'off', epoch: 0 });
  const ended = run(m, { type: 'end', why: 'silence' });
  has(ended, { ...CONTROL_START, phase: 'over' });
  // Away and back: no control on within 3 s, and the page's own wait has run out.
  const seen = run(m, { type: 'hidden', wall: W }, { type: 'visible', at: S + 10_000 });
  has(seen, { control: 'on', heldAway: true });
  assert.equal(view.heldExpired(seen, S + 10_000 + view.BACK_WAIT_MS), true);
});

test('stop_first and nostop show their sentences for as long as control waits there', () => {
  assert.deepEqual(view.STOP_NOTES, {
    stop_first: { text: STOP_TEXTS.stop_first, ms: 8000, tone: 'warn' }, nostop: { text: STOP_TEXTS.nostop, ms: 8000, tone: 'warn' },
  });
  assert.ok(FULL_SPEC.includes(`"${STOP_TEXTS.nostop}"`) && PLAN_STEP3.includes(STOP_TEXTS.stop_first));
  for (const [why, text] of Object.entries(STOP_TEXTS)) {
    // In either order with the state.
    for (const order of [[shown('prompt', S), controlOff(why, true, S + 5)], [controlOff(why, true, S), shown('prompt', S + 5)]]) {
      const m = run(on(), ...order);
      has(m, { control: 'on', epoch: 0, stopKey: why });
      const t = S + 60_000;
      has(screenOf(framesTo(m, t), t), { control: 'held', ctlNote: text });
      // Another note has its time, and the sentence comes back after it.
      const noted = run(framesTo(m, t), { type: 'mode', mode: 'touch', at: t });
      has(screenOf(noted, t), { ctlNote: CTL_WORDS.touch.text });
      has(screenOf(run(framesTo(noted, t + 4000), { type: 'note_over', at: t + 4000 }), t + 4000), { ctlNote: text });
      // Control on again: it goes. So with another reason to wait, and with control off.
      has(run(m, { ...controlOn(S + 100), epoch: 2, why: 'back' }), { control: 'on', epoch: 2, stopKey: '' });
      has(run(m, controlOff('secure', true, S + 100)), { stopKey: '' });
      has(run(m, { type: 'ctl_off', why: 'tap', at: S + 100 }), { control: 'off', stopKey: '', ctlNote: noteAt(CTL_NOTES.tap, S + 100) });
    }
    // Right after control came on its own note goes: it would say other than the sentence.
    has(screenOf(run(on(), shown('prompt', C + 201), controlOff(why, true, C + 202)), C + 203), { ctlNote: text });
    // Keep false ends control, with the same sentence.
    has(run(on(), controlOff(why, false, S)), { control: 'off', stopKey: '', ctlNote: { text, tone: 'warn', until: S + 8000 } });
  }
});

test('an ask refused for the stop key: the same sentence, control off, and the tool asks again', () => {
  for (const [why, text] of Object.entries(STOP_TEXTS)) {
    assert.equal(whyOfCtlNo(why), why);
    const there = run(framesTo(canAsk(), S), shown('lock', S), { type: 'ctl_tap', at: S + 10 });
    const m = run(there, { type: 'ctl_no', why, at: S + 20 });
    // Off, as after any other refusal: no grant waits, and nothing is left of the ask.
    has(m, { ...CONTROL_START, can: 'yes', allow: true, desk: 'lock', ctlNote: { text, tone: 'warn', until: S + 8020 } });
    has(screenOf(framesTo(m, S + 30), S + 30), { control: 'off', canAsk: true, ctlNote: text });
    // The next tap asks at once.
    const again = run(framesTo(m, S + 40), { type: 'ctl_tap', at: S + 40 });
    has(again, { control: 'asking', ctlStep: 'grant', ctlNote: noteAt(CTL_WORDS.asking, S + 40) });
    // Control on: its own note, and no sentence after it.
    const given = run(again, { type: 'ctl_granted', g: 8, at: S + 50 }, { type: 'inp_open', at: S + 55 }, { ...controlOn(S + 60), g: 8 });
    has(given, { control: 'on', stopKey: '', ctlNote: noteAt(CTL_WORDS.on, S + 60) });
    has(screenOf(run(framesTo(given, S + 5000), { type: 'note_over', at: S + 5000 }), S + 5000), { ctlNote: '' });
    // Another refusal says its own.
    has(run(again, { type: 'ctl_no', why: 'too_many', at: S + 50 }), { ctlNote: noteAt(CTL_NOTES.too_many, S + 50) });
    // A refusal comes only to an ask.
    for (const model of [canAsk(), on()]) assert.equal(reduce(model, { type: 'ctl_no', why, at: C }), model);
  }
});

test('the sentence of the stop key goes when its screen does', () => {
  for (const [why, text] of Object.entries(STOP_TEXTS)) {
    const refused = (d) => run(framesTo(canAsk(), S), shown(d, S), { type: 'ctl_tap', at: S + 10 }, { type: 'ctl_no', why, at: S + 20 });
    for (const [from, to] of [['lock', 'signin'], ['signin', 'lock'], ['lock', 'prompt'], ['lock', '']]) {
      has(run(refused(from), shown(to, S + 30)), { desk: to, ctlNote: null });
    }
    for (const s of ['locked', 'nosignal']) has(run(refused('lock'), { type: 'state', s, at: S + 30 }), { helper: s, ctlNote: null });
    // The same screen said again is no change.
    has(run(refused('lock'), shown('lock', S + 30)), { ctlNote: { text, tone: 'warn', until: S + 8020 } });
    // A control off that ends the grant can come before the state that names its screen: that state
    // keeps the sentence, and the next one takes it.
    const early = run(on(), controlOff(why, false, S), shown('lock', S + 5));
    has(early, { control: 'off', desk: 'lock', ctlNote: { text, tone: 'warn', until: S + 8000 } });
    has(run(early, shown('', S + 10)), { desk: '', ctlNote: null });
  }
});

test('a grant that waits for the stop key is not given up by the pages own wait', () => {
  for (const why of Object.keys(STOP_TEXTS)) {
    const m = run(granted(), { type: 'inp_open', at: C + 110 }, controlOff(why, true, C + 115));
    has(m, { control: 'asking', ctlStep: 'channel', stopKey: why, epoch: 0 });
    const t = C + 60_000;
    has(screenOf(framesTo(m, t), t), { control: 'asking', ctlNote: STOP_TEXTS[why] });
    assert.equal(controlExpired(framesTo(m, t), t, true), null);
    // The press at the PC: control on.
    has(run(m, { ...controlOn(C + 400), why: 'back' }), { control: 'on', stopKey: '', ctlNote: noteAt(CTL_WORDS.on, C + 400) });
    // A wait of another kind runs out as it did, from its own start.
    const other = framesTo(run(m, controlOff('secure', true, t)), t + 5000);
    assert.equal(controlExpired(other, t + 4999, true), null);
    assert.equal(controlExpired(other, t + 5000, true), 'no_channel');
  }
});

test('back from the background to a screen with no stop key: the sentence, and control is not dropped', () => {
  // Said while the page is hidden it is no answer to the return: the 3 s still run.
  const hidden = run(away(), controlOff('stop_first', true, C + 950));
  has(hidden, { heldAway: true, stopKey: 'stop_first' });
  assert.equal(heldExpired(back(hidden, C + 5000), C + 5000 + BACK_WAIT_MS), true);
  // Said after the return it is.
  const m = run(back(away(), C + 5000), controlOff('stop_first', true, C + 5100));
  has(m, { heldAway: false, stopKey: 'stop_first' });
  assert.equal(heldExpired(m, C + 60_000), false);
});

test('on the three screens typing is Live, and the switch to Compose is not taken', () => {
  const composing = run(on(), { type: 'typing', typing: 'compose', at: S });
  for (const d of Object.keys(LABELS)) {
    const m = run(composing, shown(d, S));
    has(screenOf(m, S), { typing: 'live' });
    assert.equal(reduce(run(on(), shown(d, S)), { type: 'typing', typing: 'compose', at: S + 1 }).typing, 'live');
    // The owner's choice is back with the desktop.
    has(screenOf(run(m, shown('', S + 5)), S + 5), { typing: 'compose' });
  }
});

test('a change of screen turns the modifiers off, armed and locked: the first character there is typed, not a shortcut', () => {
  const armed = run(keyed(), { type: 'mod', m: 'ControlLeft', at: K });
  assert.notEqual(armed.mods, '----');
  const m = run(armed, shown('prompt', K + 5));
  has(m, { mods: '----', keyboard: true, control: 'on' });
  const there = run(m, { type: 'mod', m: 'ShiftLeft', at: K + 6 });
  assert.notEqual(there.mods, '----');
  has(run(there, shown('', K + 8)), { mods: '----' });
  // The same screen said again, or a desktop that stays one, changes nothing.
  has(run(there, shown('prompt', K + 7)), { mods: there.mods });
  has(run(armed, shown('', K + 5)), { mods: armed.mods });
});

test('a refused character of the password box is never named', () => {
  assert.deepEqual(noteOfRefusal('nokey', { kind: 'chr', unit: 0xe9, secret: true }), CTL_WORDS.other);
  assert.deepEqual(noteOfRefusal('nokey', { kind: 'chr', unit: 0xe9 }), noKeyNote('é'));
});

// ---- Stage 2: tap to picture ---------------------------------------------------------

test('tap_to_picture_is_the_median_of_the_newest_five_taps_of_the_last_minute', () => {
  assert.deepEqual([TAP_SAMPLES, TAP_WINDOW_MS], [5, 60_000]);
  for (const none of [[], undefined, null, 'taps']) assert.equal(tapDelayMs(none, 0), null);
  assert.equal(tapDelayMs([{ at: 1000, ms: 63 }], 2000), 63);
  // Two in the middle are averaged.
  assert.equal(tapDelayMs([{ at: 1, ms: 70 }, { at: 2, ms: 50 }], 10), 60);
  // Only the newest five count: 10, 20, 30, 40 and 50.
  assert.equal(tapDelayMs([90, 10, 20, 30, 40, 50].map((ms, i) => ({ at: 1000 + i, ms })), 2000), 30);
  // Only the last 60 s: one just older is gone, one exactly 60 s old still counts.
  assert.equal(tapDelayMs([{ at: 0, ms: 200 }, { at: 30_000, ms: 40 }], 60_001), 40);
  assert.equal(tapDelayMs([{ at: 0, ms: 200 }], 60_000), 200);
  // A sample with a number missing, under 0 or over 10 s doesn't count.
  const bad = [{ at: 1, ms: Number.NaN }, { at: 2, ms: -5 }, { at: 'x', ms: 3 }, { at: 3, ms: 10_001 }, null];
  assert.equal(tapDelayMs(bad, 10), null);
});

test('a_frames_stamp_is_compared_with_the_helpers_time_across_the_wrap', () => {
  assert.equal(stampsApartMs(900, 1800), 10);
  assert.equal(stampsApartMs(1800, 900), -10);
  assert.equal(stampsApartMs(5, 5), 0);
  assert.equal(stampsApartMs(2 ** 32 - 90, 90), 2, 'after, across the wrap');
  assert.equal(stampsApartMs(90, 2 ** 32 - 90), -2, 'before, across the wrap');
  for (const [from, to] of [[Number.NaN, 5], [5, undefined], ['5', 5]]) assert.equal(stampsApartMs(from, to), null);
});

// ---- Stage 2: pairing and the bond (build step 4) ------------------------------------------
// "What changes for a pairing", "The one-time bond" and "Finishing a pairing" in the stage 2
// design. `bond` is the stored record's kind, kept beside the session's fields. A session started
// with an unbonded record is the bond's own: it shows as the 'pairing' view from its tap to its end.

/** The three kinds of a stored record. */
const KINDS = ['old', 'needed', 'done'];
/** Ready with a record of each kind that isn't a bonded one. */
const needed = () => frozen(initialModel(true, 'needed'));
const oldRecord = () => frozen(initialModel(true, 'old'));
const READY_FINISH = 'One more step at the PC: compare a 6-digit code.';

test("paired takes the record's kind, and Ready offers Finish pairing for an unbonded record", () => {
  // The start: the kind as given, and 'done' when none is said.
  for (const kind of KINDS) assert.deepEqual(initialModel(true, kind), { ...initialModel(true), bond: kind }, kind);
  assert.equal(initialModel(true).bond, 'done');
  assert.equal(initialModel(true, undefined).bond, 'done');
  // A kind that is none of the three is no record: the page is not paired.
  for (const kind of ['fresh', 'bonded', '', null, 0, true, {}]) {
    assert.deepEqual(initialModel(true, kind), initialModel(false), String(kind));
  }
  // Not paired is not paired, whatever is said of a kind.
  for (const kind of KINDS) assert.deepEqual(initialModel(false, kind), initialModel(false), kind);

  // The event, from anywhere: a fresh model of that kind.
  for (const [name, place] of Object.entries(PLACES)) {
    for (const kind of KINDS) {
      assert.deepEqual(reduce(place(), { type: 'paired', kind }), initialModel(true, kind), `${kind} from ${name}`);
    }
    // A kind that is none of the three doesn't fit: nothing changes.
    const m = place();
    for (const kind of ['fresh', 'bonded', '', null, 7]) assert.equal(reduce(m, { type: 'paired', kind }), m, `${kind} from ${name}`);
  }

  // Ready: Finish pairing with its detail for an unbonded record, View screen for the two others.
  assert.deepEqual(screenOf(needed(), 0), shows('ready', '', { button: 'finish', detail: READY_FINISH }));
  assert.deepEqual(screenOf(oldRecord(), 0), shows('ready', '', { button: 'view' }));
  assert.deepEqual(screenOf(initialModel(true, 'done'), 0), shows('ready', '', { button: 'view' }));
  assert.ok(spec2Says(READY_FINISH));

  // bond is not a session field: a tap and a close leave it.
  for (const kind of KINDS) {
    const asked = run(initialModel(true, kind), { type: 'asked', at: T });
    has(asked, { bond: kind, phase: 'asking', bondStep: null, code: '' });
    has(run(asked, { type: 'close' }), { bond: kind, phase: 'idle' });
  }
});

test('a bonded record with control off: every stage 1 view as before', () => {
  // The view's two new fields are plain in every stage 1 view, through shows() and CTL_PLAIN.
  assert.deepEqual({ code: CTL_PLAIN.code, bondStep: CTL_PLAIN.bondStep }, { code: '', bondStep: '' });
  const asking = shows('asking', 'Asking the PC…', { close: true });
  const linking = shows('linking', 'Linking…', { close: true });
  const picture = shows('live', '', { picture: true, close: true });
  // One session of a bonded record, event by event: what the page shows after each, at its time.
  const steps = [
    [{ type: 'asked', at: T }, T, asking],
    [{ type: 'stream_open', at: T + 200 }, T + 200, asking],
    [{ type: 'start_sent', at: T + 300 }, T + 300, asking],
    [{ type: 'offer', at: T + 900 }, T + 900, linking],
    [{ type: 'answer_sent', at: T + 1200 }, T + 1200, linking],
    [{ type: 'linked', at: L }, L, linking],
    [{ type: 'state', s: 'live', at: L + 10 }, L + 10, linking],
    [{ type: 'frame', at: F }, F, picture],
    [{ type: 'heard', at: F + 100 }, F + STALL_MS, shows('stalled', 'Reconnecting…', { picture: true, dim: true, close: true })],
    [{ type: 'state', s: 'locked', at: F + 800 }, F + 800, shows('locked', 'The PC is locked', { close: true })],
    [{ type: 'state', s: 'secure', at: F + 900 }, F + 900, shows('locked', 'Windows is asking for permission at the PC', { close: true })],
    [{ type: 'state', s: 'nosignal', at: F + 1000 }, F + 1000, shows('nosignal', 'No picture from the PC right now.', { close: true })],
    [{ type: 'state', s: 'live', at: F + 1100 }, F + 1100, picture],
    [{ type: 'hidden', wall: W }, F + 1200, picture],
    [{ type: 'visible', at: F + 1300 }, F + 1300, shows('resuming', 'Resuming…', { picture: true, dim: true, close: true })],
    [{ type: 'frame', at: F + 1400 }, F + 1400, picture],
    [{ type: 'end', why: 'silence' }, F + 1500, shows('ended', 'The link dropped.', { button: 'again' })],
    [{ type: 'close' }, F + 1600, shows('ready', '', { button: 'view' })],
  ];
  for (const start of [() => initialModel(true), () => initialModel(true, 'done')]) {
    let m = frozen(start());
    assert.deepEqual(screenOf(m, 0), shows('ready', '', { button: 'view' }));
    for (const [ev, now, view] of steps) {
      m = run(m, ev);
      assert.deepEqual(screenOf(m, now), view, `after ${ev.type} at ${now}`);
      // The record's kind and the bond's two session fields never move in such a session.
      has(m, { bond: 'done', bondStep: null, code: '' });
    }
  }
});

// ---- Stage 2: the bond's endings ---------------------------------------------------------
// "Failure paths" under "The one-time bond". OUTCOMES holds each ending's words; what the card
// offers depends on the record the session began with.

const { FORGETS, whyOfBondNo, bondExpired, BOND_WAIT_MS, BOND_ANSWER_MS } = view;

/** The events from the tap to each place of IN_SESSION, in their order. */
const WALK = [
  ['asking/stream', { type: 'asked', at: T }],
  ['asking/start', { type: 'stream_open', at: T + 200 }],
  ['asking/reply', { type: 'start_sent', at: T + 300 }],
  ['linking/answer', { type: 'offer', at: T + 900 }],
  ['linking/link', { type: 'answer_sent', at: T + 1200 }],
  ['up', { type: 'linked', at: L }],
];
/** A session of `start()`'s record at each place of IN_SESSION: [[name, model], …]. */
function sessionsOf(start) {
  let m = start();
  return WALK.map(([name, ev]) => {
    m = run(m, ev);
    return [name, m];
  });
}

/** The lines a card gains in a session that isn't a bonded record's. */
const MORE_REPLY = [
  'If more than 10 minutes passed since the scan, pair again at the PC.',
  "If you clicked Matches a moment ago and this phone still can't finish, pair again at the PC.",
];
const MORE_PAUSED = "Pairing wasn't finished. Try again.";
const MORE_OLD = "If the PC's helper was updated, pair again: RigWake Setup → Screen → Pair screen…";

test('whyOfBondNo: ten words, timeout told apart by the step, an unknown word as error', () => {
  const words = {
    window: 'pairing_over', tries: 'pairing_over', bonded: 'bond_bonded', busy: 'bond_again', locked: 'bond_locked',
    bad: 'bond_bad', mismatch: 'bond_mismatch', nohide: 'bond_nohide', error: 'bond_error',
  };
  for (const step of [null, 'ask', 'code', 'confirm', 'saving', undefined]) {
    for (const [r, why] of Object.entries(words)) assert.equal(whyOfBondNo(r, step), why, `${r} at ${step}`);
    // A word the page doesn't know, and things that are no words at all.
    for (const r of ['later_v2', '', 'constructor', 'toString', '__proto__', 'timeout ', undefined, null, 5, {}]) {
      assert.equal(whyOfBondNo(r, step), 'bond_error', `${String(r)} at ${step}`);
    }
  }
  // timeout: 20 s with no bond_open while the page asks, 2 minutes at the code window.
  assert.equal(whyOfBondNo('timeout', 'ask'), 'bond_again');
  assert.equal(whyOfBondNo('timeout', 'code'), 'bond_nobody');
  // At any other step no code was up, so nobody could have confirmed one.
  for (const step of [null, undefined, '', 'confirm', 'saving', 'later']) assert.equal(whyOfBondNo('timeout', step), 'bond_again', String(step));
  // They are the design's ten, and each why has its card.
  const [, list] = SPEC2.match(/^- bond_no reasons, ten: (.+?)\. Each has/m);
  const ten = list.replaceAll(/\([^)]*\)/g, '').split(',').map((word) => word.trim());
  assert.deepEqual(ten.sort(), [...Object.keys(words), 'timeout'].sort());
  for (const r of ten) for (const step of ['ask', 'code']) assert.ok(Object.hasOwn(OUTCOMES, whyOfBondNo(r, step)), r);
});

test('bye / expired is pairing_over', () => {
  assert.equal(whyOfBye('expired'), 'pairing_over');
  const words = 'Pairing ran out. Pair again at the PC.';
  assert.equal(OUTCOMES.pairing_over.words, words);
  // In a bond's session and in a stage 1 record's: the card, with Scan code alone.
  for (const start of [needed, oldRecord]) {
    for (const [name, session] of sessionsOf(start)) {
      const m = run(session, { type: 'end', why: whyOfBye('expired') });
      assert.equal(m.end.scan, true, name);
      assert.deepEqual(screenOf(m, T + 50_000), shows('ended', words, { button: 'scan' }), name);
    }
  }
});

test("every ending of a bond's session: its card, its added line, Try again or Scan code", () => {
  // The endings that leave no record on the phone: their card offers Scan code alone.
  assert.deepEqual([...FORGETS].sort(), [
    'bond_bonded', 'bond_mismatch', 'bond_other', 'bond_unfinished', 'bond_unsaved', 'pairing_over', 'unpaired',
  ]);
  assert.ok(Object.isFrozen(FORGETS));
  for (const line of [...MORE_REPLY, MORE_PAUSED, MORE_OLD]) assert.ok(spec2Says(line), line);

  // A bond's session (an unbonded record): Scan code alone when no record is left, else Try
  // again, also where stage 1 says View again. "No answer" and "Paused too long." gain their lines.
  for (const [name, session] of sessionsOf(needed)) {
    for (const why of Object.keys(OUTCOMES)) {
      const m = run(session, { type: 'end', why });
      const { kind, words, wake } = OUTCOMES[why];
      const forgets = FORGETS.includes(why);
      const button = forgets ? 'scan' : 'try';
      const detail = { reply: MORE_REPLY.join(' '), paused: MORE_PAUSED }[why] ?? OUTCOMES[why].detail;
      has(m, { phase: 'over', step: null, bond: 'needed', bondStep: null, code: '' });
      assert.deepEqual(m.end, { why, kind, words, detail, button, scan: forgets, wake }, `${why} in ${name}`);
      assert.deepEqual(screenOf(m, T + 50_000), shows(kind, words, { detail, button, wake }), `${why} in ${name}`);
    }
  }

  // A stage 1 record's session: stage 1's own buttons, but Scan code alone when no record is
  // left. "No answer" gains the line about an updated helper, and Scan code beside Try again at
  // once (the relay step).
  for (const [name, session] of sessionsOf(oldRecord)) {
    for (const why of Object.keys(OUTCOMES)) {
      const m = run(session, { type: 'end', why });
      const { kind, words, wake } = OUTCOMES[why];
      const button = FORGETS.includes(why) ? 'scan' : OUTCOMES[why].button;
      const detail = why === 'reply' ? MORE_OLD : OUTCOMES[why].detail;
      const scan = FORGETS.includes(why) || why === 'reply';
      has(m, { phase: 'over', bond: 'old' });
      assert.equal(m.end.scan, scan, `${why} in ${name}`);
      // Where Scan code is the one button, no second one shows beside it.
      const beside = scan && button !== 'scan';
      assert.deepEqual(screenOf(m, T + 50_000), shows(kind, words, { detail, button, wake, scan: beside }), `${why} in ${name}`);
    }
  }

  // A bonded record's session gains nothing: OUTCOMES as it is (stage 1's tests walk every why).
  for (const why of ['reply', 'paused', 'pairing_over', 'bond_again']) {
    assert.deepEqual(run(up(), { type: 'end', why }).end, { why, ...OUTCOMES[why], scan: false }, why);
  }

  // Stage 1's rules still hold in a bond's session. Two unanswered starts in a row: Scan code
  // beside Try again.
  const twice = unanswered(unanswered(needed(), T), T + 20_000);
  assert.deepEqual(
    screenOf(twice, T + 29_000),
    shows('error', OUTCOMES.reply.words, { detail: MORE_REPLY.join(' '), button: 'try', wake: true, scan: true }),
  );
  // And the link's report joins its card's hint.
  const [, linking] = sessionsOf(needed).find(([name]) => name === 'linking/link');
  const told = run(linking, { type: 'end', why: 'link' }, { type: 'link_report', text: 'Report: sent 3.' });
  assert.equal(screenOf(told, T + 9000).detail, `${LINK_HINT} Report: sent 3.`);
  assert.equal(screenOf(told, T + 9000).button, 'try');
});

test('a_stage_1_records_first_unanswered_start_offers_scan_code', () => {
  // A stage 1 record: one start with no answer shows Try again and Scan code, with the line about
  // an updated helper. Its helper may have been updated, and then only a new scan pairs.
  const once = unanswered(oldRecord(), T);
  has(once, { phase: 'over', bond: 'old', misses: 1 });
  assert.equal(once.end.scan, true);
  assert.deepEqual(
    screenOf(once, T + 9000),
    shows('error', OUTCOMES.reply.words, { detail: MORE_OLD, button: 'try', wake: true, scan: true }),
  );
  // And the next one too.
  assert.equal(unanswered(once, T + 20_000).end.scan, true);

  // A bonded record and an unbonded one still get it only after two in a row.
  for (const [name, start] of [['bonded', idle], ['unbonded', needed]]) {
    const first = unanswered(start(), T);
    has(first, { misses: 1 });
    assert.equal(first.end.scan, false, `${name}, once`);
    assert.equal(screenOf(first, T + 9000).scan, false, `${name}, once`);
    const second = unanswered(first, T + 20_000);
    assert.equal(second.end.scan, true, `${name}, twice`);
    assert.equal(screenOf(second, T + 29_000).scan, true, `${name}, twice`);
  }
  // Any other ending of a stage 1 record's session is as it was: Scan code only where no record is left.
  for (const why of Object.keys(OUTCOMES)) {
    if (why === 'reply') continue;
    const m = run(oldRecord(), { type: 'asked', at: T }, { type: 'end', why });
    assert.equal(m.end.scan, FORGETS.includes(why), why);
  }
});

// ---- Stage 2: the bond's session, step by step ----------------------------------------------
// "Steps" under "The one-time bond", and "Finishing a pairing". The driver says each step with
// bond_step; the code comes with bond_code before its step; bonded says the new record is stored.

const CODE = '482913'; // the design's own example, shown as "482 913"
const B = L + 100; // the helper has said all it says of itself: bond_ask goes out

/** A session of each kind of record, linked. */
const linkedOf = (start) => sessionsOf(start).at(-1)[1];
/** A bond's link whose helper has said it can do control and that the pairing is unbonded. */
const bondUp = () => run(linkedOf(needed), { type: 'can', can: 'yes' }, { type: 'ctl_state', bonded: false, allow: false },
  { type: 'state', s: 'unbonded', at: L + 20 });
/** bond_ask is out; then bond_open is out; then the code is worked out. */
const bondAsk = () => run(bondUp(), { type: 'bond_step', step: 'ask', at: B });
const bondOpen = () => run(bondAsk(), { type: 'bond_step', step: 'ask', at: B + 200 });
const bondCoded = () => run(bondOpen(), { type: 'bond_code', code: CODE });
/** The code card, for the helper's 120 s; the phone's question; Yes, finish; the record stored. */
const bondCode = () => run(bondCoded(), { type: 'bond_step', step: 'code', at: B + 400, s: 120 });
const bondConfirm = () => run(bondCode(), { type: 'bond_step', step: 'confirm', at: B + 30_000 });
const bondSaving = () => run(bondConfirm(), { type: 'bond_step', step: 'saving', at: B + 40_000 });
const bondKept = () => run(bondSaving(), { type: 'bonded', at: B + 40_050 });
const BOND_PLACES = {
  up: bondUp, ask: bondAsk, coded: bondCoded, code: bondCode, confirm: bondConfirm, saving: bondSaving, kept: bondKept,
};

test("a bond's session is the pairing view whatever the link's state, with each step's words", () => {
  const starting = shows('pairing', 'Finishing pairing…');
  // From the tap on: stage 1's Asking and Linking don't show.
  for (const [name, session] of sessionsOf(needed)) assert.deepEqual(screenOf(session, L), starting, name);
  // Linked: whatever the helper says its state is, with a frame or without, hidden and back.
  for (const s of ['unbonded', 'live', 'locked', 'secure', 'nosignal']) {
    const m = run(linkedOf(needed), { type: 'state', s, at: L + 20 });
    assert.deepEqual(screenOf(m, L + 20), starting, s);
    const framed = run(m, { type: 'frame', at: L + 30 });
    assert.deepEqual(screenOf(framed, L + 30), starting, `${s}, a frame`);
    assert.deepEqual(screenOf(framed, L + 30 + STALL_MS), starting, `${s}, a frame, later`);
    const back = run(framed, { type: 'hidden', wall: W }, { type: 'visible', at: L + 900 });
    assert.deepEqual(screenOf(back, L + 900), starting, `${s}, back`);
  }

  // Each step's words. The code is on the code card and in the question, and nowhere else.
  assert.deepEqual(screenOf(bondAsk(), B), shows('pairing', 'Finishing pairing…', { bondStep: 'ask' }));
  assert.deepEqual(screenOf(bondCoded(), B + 300), shows('pairing', 'Finishing pairing…', { bondStep: 'ask' }));
  assert.deepEqual(screenOf(bondCode(), B + 400), shows('pairing', 'Check this code at the PC', {
    detail: 'If the PC shows the same code, click Matches there.', code: CODE, bondStep: 'code',
  }));
  assert.deepEqual(screenOf(bondConfirm(), B + 30_000), shows('pairing', 'Did the PC show 482 913, and did you click Matches there?', {
    code: CODE, bondStep: 'confirm',
  }));
  assert.deepEqual(screenOf(bondSaving(), B + 40_000), shows('pairing', 'Saving…', { bondStep: 'saving' }));
  // The record is stored and the session not closed yet: still the card, still as saving.
  assert.deepEqual(screenOf(bondKept(), B + 40_050), shows('pairing', 'Saving…', { bondStep: 'saving' }));
  for (const words of [
    'Finishing pairing…', 'Check this code at the PC', 'If the PC shows the same code, click Matches there.',
    'Did the PC show 482 913, and did you click Matches there?', 'Saving…',
  ]) assert.ok(spec2Says(words), words);
  // A code keeps its leading zeros, in two groups.
  const zeros = run(bondOpen(), { type: 'bond_code', code: '048213' }, { type: 'bond_step', step: 'code', at: B + 400, s: 120 },
    { type: 'bond_step', step: 'confirm', at: B + 500 });
  assert.equal(screenOf(zeros, B + 500).text, 'Did the PC show 048 213, and did you click Matches there?');

  // The card is no stage view: no picture, no close button, and no control, whatever arrives.
  const armed = run(bondAsk(), { type: 'ctl_state', bonded: false, allow: true }, { type: 'state', s: 'live', at: B + 10 },
    { type: 'frame', at: B + 20 });
  has(screenOf(armed, B + 30), { name: 'pairing', picture: false, dim: false, close: false, button: null, control: 'off', canAsk: false, dock: false });
  assert.equal(reduce(armed, { type: 'ctl_tap', at: B + 30 }), armed);
  // Every field is a string, a number, a boolean or null, so the page can compare them with ===.
  for (const place of Object.values(BOND_PLACES)) {
    for (const [name, value] of Object.entries(screenOf(place(), B))) {
      assert.ok(value === null || ['string', 'number', 'boolean'].includes(typeof value), name);
    }
  }

  // A session of a stage 1 record or of a bonded one is never the pairing view.
  for (const start of [oldRecord, idle]) {
    for (const [name, session] of sessionsOf(start)) assert.notEqual(screenOf(session, L).name, 'pairing', name);
  }
  // Nor is a bond's own session once it is over: its card is stage 1's by kind.
  assert.equal(screenOf(run(bondCode(), { type: 'end', why: 'bond_nobody' }), B + 500).name, 'ended');
  assert.equal(screenOf(run(bondAsk(), { type: 'end', why: 'first' }), B + 500).name, 'error');
});

test('unbonded ends no first-picture wait, and with an old record it ends as pairing_over', () => {
  // On a bond's link the state is taken, and it is "a state other than live" for stage 1's 5 s.
  const linked = linkedOf(needed);
  assert.equal(linked.awaitingFirst, true);
  const m = run(linked, { type: 'state', s: 'unbonded', at: L + 20 });
  has(m, { phase: 'up', helper: 'unbonded', awaitingFirst: false, liveAt: 0, firstFrame: false });
  // With the helper's stats once a second the link is still up after 6 s, and after 10 minutes.
  assert.equal(walk(m, L + 100, L + 6000, stats).why, null);
  assert.equal(walk(m, L + 100, L + 10 * MINUTES, stats).why, null);
  // Without the state the 5 s run out as in stage 1, and a silent link still ends.
  assert.equal(walk(linked, L, L + 6000, stats).why, 'first');
  assert.equal(walk(m, L + 100, L + MINUTES).why, 'silence');

  // A stage 1 record can't finish a pairing: the session ends, and no record is left.
  const old = run(linkedOf(oldRecord), { type: 'state', s: 'unbonded', at: L + 20 });
  has(old, { phase: 'over', bond: 'old', helper: 'unbonded' });
  assert.equal(old.end.why, 'pairing_over');
  assert.ok(FORGETS.includes(old.end.why));
  assert.deepEqual(screenOf(old, L + 20), shows('ended', 'Pairing ran out. Pair again at the PC.', { button: 'scan' }));
  // Its other states are stage 1's.
  has(run(linkedOf(oldRecord), { type: 'state', s: 'locked', at: L + 20 }), { phase: 'up', helper: 'locked' });

  // A bonded record: the state is taken and ends nothing. No picture is promised, so no wait runs.
  const done = run(up(), { type: 'state', s: 'unbonded', at: L + 20 });
  has(done, { phase: 'up', helper: 'unbonded', awaitingFirst: false });
  assert.deepEqual(screenOf(done, L + 20), shows('linking', 'Linking…', { close: true }));
  assert.equal(walk(done, L + 100, L + 10 * MINUTES, stats).why, null);

  // Before the link is up the state changes nothing, as any state.
  for (const [name, session] of sessionsOf(needed).slice(0, -1)) {
    assert.equal(reduce(session, { type: 'state', s: 'unbonded', at: L }), session, name);
  }
});

test('bond_step, bond_code and bonded', () => {
  // The steps in their order. Each wait counts from `since`.
  let m = bondUp();
  has(m, { bond: 'needed', bondStep: null, code: '', can: 'yes', helper: 'unbonded' });
  m = run(m, { type: 'bond_step', step: 'ask', at: B });
  has(m, { bondStep: 'ask', since: B });
  // bond_open went out: the same step, and its wait from zero.
  m = run(m, { type: 'bond_step', step: 'ask', at: B + 200 });
  has(m, { bondStep: 'ask', since: B + 200 });
  // The code first, then its step. The wait for bond_key counts from the end of the helper's s seconds.
  m = run(m, { type: 'bond_code', code: CODE });
  has(m, { bondStep: 'ask', code: CODE, since: B + 200 });
  m = run(m, { type: 'bond_step', step: 'code', at: B + 400, s: 120 });
  has(m, { bondStep: 'code', code: CODE, since: B + 400 + 120_000 });
  m = run(m, { type: 'bond_step', step: 'confirm', at: B + 30_000 });
  has(m, { bondStep: 'confirm', code: CODE, since: B + 30_000 });
  // Yes, finish: the code has done its work.
  m = run(m, { type: 'bond_step', step: 'saving', at: B + 40_000 });
  has(m, { bond: 'needed', bondStep: 'saving', code: '', since: B + 40_000 });
  // The bonded record is stored. 'fresh': a bond made in this visit, with no tap since.
  m = run(m, { type: 'bonded', at: B + 40_050 });
  has(m, { paired: true, bond: 'fresh', bondStep: null, code: '', since: B + 40_050, phase: 'up' });

  // The close: Ready with View screen and "Pairing is finished.", until the next tap.
  const ready = run(m, { type: 'close' });
  assert.deepEqual(ready, { ...initialModel(true), bond: 'fresh' });
  assert.deepEqual(screenOf(ready, 0), shows('ready', '', { button: 'view', detail: 'Pairing is finished.' }));
  assert.ok(spec2Says('Pairing is finished.'));
  const viewing = run(ready, { type: 'asked', at: T + 90_000 });
  assert.deepEqual(viewing, { ...initialModel(true), phase: 'asking', step: 'stream', since: T + 90_000 });
  assert.deepEqual(screenOf(viewing, T + 90_000), shows('asking', 'Asking the PC…', { close: true }));
  assert.deepEqual(screenOf(run(viewing, { type: 'close' }), 0), shows('ready', '', { button: 'view' }));

  // A step out of its order changes nothing. 'code' needs the code first.
  const fits = { ask: ['up', 'ask', 'coded'], code: ['coded'], confirm: ['code'], saving: ['confirm'] };
  for (const [step, from] of Object.entries(fits)) {
    for (const [name, place] of Object.entries(BOND_PLACES)) {
      const model = place();
      const next = reduce(model, { type: 'bond_step', step, at: B + 50_000, s: 120 });
      if (from.includes(name)) assert.equal(next.bondStep, step, `${step} from ${name}`);
      else assert.equal(next, model, `${step} from ${name}`);
    }
  }
  // Nor does a step that is none, or one without its time.
  const linked = bondUp();
  for (const step of ['done', 'fresh', 'bonded', '', null, undefined, 3]) {
    assert.equal(reduce(linked, { type: 'bond_step', step, at: B }), linked, String(step));
  }
  const saving = bondSaving();
  for (const at of [undefined, null, Number.NaN, Infinity, '5']) {
    assert.equal(reduce(linked, { type: 'bond_step', step: 'ask', at }), linked, `ask at ${at}`);
    assert.equal(reduce(saving, { type: 'bonded', at }), saving, `bonded at ${at}`);
  }
  // The code's step needs the helper's seconds: a whole number from 1 to 600.
  const coded = bondCoded();
  for (const s of [undefined, null, 0, -1, 0.5, 601, '120', Number.NaN, Infinity]) {
    assert.equal(reduce(coded, { type: 'bond_step', step: 'code', at: B + 400, s }), coded, `s ${s}`);
  }
  has(run(coded, { type: 'bond_step', step: 'code', at: B + 400, s: 1 }), { bondStep: 'code', since: B + 1400 });
  has(run(coded, { type: 'bond_step', step: 'code', at: B + 400, s: 600 }), { bondStep: 'code', since: B + 600_400 });

  // The code: six digits as text, once, and only while the page asks.
  const open = bondOpen();
  for (const code of ['48291', '4829130', '48291a', ' 482913', '482 913', '４８２９１３', 482913, '', null, undefined, ['482913']]) {
    assert.equal(reduce(open, { type: 'bond_code', code }), open, String(code));
  }
  assert.equal(reduce(coded, { type: 'bond_code', code: '111111' }), coded);
  for (const name of ['up', 'code', 'confirm', 'saving', 'kept']) {
    const model = BOND_PLACES[name]();
    assert.equal(reduce(model, { type: 'bond_code', code: '111111' }), model, name);
  }
  // bonded: only after Yes, finish.
  for (const [name, place] of Object.entries(BOND_PLACES)) {
    const model = place();
    if (name !== 'saving') assert.equal(reduce(model, { type: 'bonded', at: B + 50_000 }), model, name);
  }

  // The first step needs a helper that said it can do control and that the pairing is unbonded.
  const bare = linkedOf(needed);
  const unsaid = [
    bare,
    run(bare, { type: 'can', can: 'yes' }),
    run(bare, { type: 'state', s: 'unbonded', at: L + 20 }),
    run(bare, { type: 'can', can: 'old' }, { type: 'state', s: 'unbonded', at: L + 20 }),
    run(bare, { type: 'can', can: 'yes' }, { type: 'state', s: 'live', at: L + 20 }),
  ];
  for (const [i, model] of unsaid.entries()) assert.equal(reduce(model, { type: 'bond_step', step: 'ask', at: B }), model, `unsaid ${i}`);
  // And a link: before it, at Ready and on a card nothing is taken.
  const elsewhere = [needed(), ...sessionsOf(needed).slice(0, -1).map(([, session]) => session), run(bondAsk(), { type: 'end', why: 'silence' })];
  for (const model of elsewhere) {
    for (const ev of [{ type: 'bond_step', step: 'ask', at: B }, { type: 'bond_code', code: CODE }, { type: 'bonded', at: B }]) {
      assert.equal(reduce(model, ev), model, `${ev.type} in ${model.phase}`);
    }
  }
  // In a session that isn't a bond's, the three change nothing, whatever the helper said.
  const others = [
    run(up(), { type: 'can', can: 'yes' }, { type: 'state', s: 'unbonded', at: L + 20 }),
    run(linkedOf(oldRecord), { type: 'can', can: 'yes' }),
    canAsk(),
    on(),
  ];
  for (const [i, model] of others.entries()) {
    for (const ev of [
      { type: 'bond_step', step: 'ask', at: B }, { type: 'bond_step', step: 'saving', at: B }, { type: 'bond_code', code: CODE },
      { type: 'bonded', at: B },
    ]) assert.equal(reduce(model, ev), model, `${ev.type} in other ${i}`);
  }
  // A new record starts clean, also in the middle of a bond.
  assert.deepEqual(reduce(bondConfirm(), { type: 'paired', kind: 'needed' }), initialModel(true, 'needed'));
});

test('an ending at the question, however it comes, is "Pairing wasn\'t finished on this phone."', () => {
  const words = "Pairing wasn't finished on this phone. Pair again at the PC.";
  assert.equal(OUTCOMES.bond_unfinished.words, words);
  // The bond's own endings there: No or the 60 s, a save that failed, and this one.
  const own = ['bond_other', 'bond_unsaved', 'bond_unfinished'];
  for (const [name, place] of [['confirm', bondConfirm], ['saving', bondSaving]]) {
    for (const why of Object.keys(OUTCOMES)) {
      const m = run(place(), { type: 'end', why });
      const shown = own.includes(why) ? why : 'bond_unfinished';
      has(m, { phase: 'over', bond: 'needed', bondStep: null, code: '', misses: 0 });
      assert.deepEqual(m.end, { why: shown, ...OUTCOMES[shown], button: 'scan', scan: true }, `${why} at ${name}`);
      // The record went at bond_key: Scan code alone, whatever stage 1's card would offer.
      assert.deepEqual(screenOf(m, B + 60_000), shows('ended', OUTCOMES[shown].words, { button: 'scan' }), `${why} at ${name}`);
    }
  }
  // Before the question an ending is its own, and the unbonded record is still good.
  for (const name of ['up', 'ask', 'coded', 'code']) {
    const dropped = run(BOND_PLACES[name](), { type: 'end', why: 'silence' });
    has(dropped, { bondStep: null, code: '' });
    assert.deepEqual(dropped.end, { why: 'silence', ...OUTCOMES.silence, button: 'try', scan: false }, name);
    const paused = run(BOND_PLACES[name](), { type: 'end', why: 'paused' });
    assert.deepEqual(paused.end, { why: 'paused', ...OUTCOMES.paused, detail: MORE_PAUSED, button: 'try', scan: false }, name);
  }
  // Once the bond is kept the phone is paired: an ending is stage 1's, and its button views.
  const kept = run(bondKept(), { type: 'end', why: 'silence' });
  has(kept, { bond: 'fresh', phase: 'over' });
  assert.deepEqual(kept.end, { why: 'silence', ...OUTCOMES.silence, scan: false });
  assert.deepEqual(screenOf(kept, B + 60_000), shows('ended', 'The link dropped.', { button: 'again' }));
  assert.deepEqual(screenOf(run(kept, { type: 'close' }), 0), shows('ready', '', { button: 'view', detail: 'Pairing is finished.' }));
  has(run(kept, { type: 'asked', at: B + 70_000 }), { bond: 'done', phase: 'asking' });
});

test("the bond's waits: 5 s, 5 s, s + 5, 60 s and 5 s, the 5 s ones standing still while ctl isn't fresh", () => {
  // "The page's waits during the bond". The driver's tick asks bondExpired beside expired.
  assert.deepEqual([BOND_WAIT_MS, BOND_ANSWER_MS], [5_000, 60_000]);
  // bond_nonce, after bond_ask: 5 s.
  const ask = bondAsk(); // bond_ask went out at B
  assert.equal(bondExpired(ask, B + 4999, true), null);
  assert.equal(bondExpired(ask, B + 5000, true), 'bond_again');
  // bond_show, after bond_open: 5 s of its own. Working the code out doesn't move it.
  for (const open of [bondOpen(), bondCoded()]) { // bond_open went out at B + 200
    assert.equal(bondExpired(open, B + 5199, true), null);
    assert.equal(bondExpired(open, B + 5200, true), 'bond_again');
  }
  // bond_key: the helper's s seconds and 5 more, on the page's clock, ctl fresh or not.
  const code = bondCode(); // the card came up at B + 400, for 120 s
  const confirm = bondConfirm(); // the question came up at B + 30 000
  for (const fresh of [true, false]) {
    assert.equal(bondExpired(code, B + 400 + 124_999, fresh), null);
    assert.equal(bondExpired(code, B + 400 + 125_000, fresh), 'bond_unsaved');
    // The phone's question: 60 s, the same way.
    assert.equal(bondExpired(confirm, B + 30_000 + 59_999, fresh), null);
    assert.equal(bondExpired(confirm, B + 30_000 + 60_000, fresh), 'bond_other');
  }
  // Saving has no wait: the store's own answer ends it.
  assert.equal(bondExpired(bondSaving(), B + 10 * MINUTES, true), null);
  // ctl_state, after bond_kept: 5 s, and then the close. That is no ending: the phone is paired.
  const kept = bondKept(); // the record was stored at B + 40 050
  assert.equal(bondExpired(kept, B + 40_050 + 4999, true), null);
  assert.equal(bondExpired(kept, B + 40_050 + 5000, true), 'close');
  assert.ok(!Object.hasOwn(OUTCOMES, 'close'));
  for (const why of ['bond_again', 'bond_unsaved', 'bond_other']) assert.ok(Object.hasOwn(OUTCOMES, why), why);

  // The three 5 s waits stand still while ctl isn't fresh. The first ctl message after the gap
  // starts them again from zero.
  for (const [model, since, why] of [[ask, B, 'bond_again'], [bondOpen(), B + 200, 'bond_again'], [kept, B + 40_050, 'close']]) {
    for (const fresh of [false, undefined, null, 1]) assert.equal(bondExpired(model, since + 9000, fresh), null, `${why}, ${fresh}`);
    const again = run(model, { type: 'ctl_fresh', at: since + 9000 });
    assert.deepEqual(again, { ...model, since: since + 9000 });
    assert.equal(bondExpired(again, since + 13_999, true), null);
    assert.equal(bondExpired(again, since + 14_000, true), why);
  }
  // ctl_fresh leaves the two long waits alone, and everything outside a bond's short wait.
  for (const model of [needed(), bondUp(), code, confirm, bondSaving(), run(ask, { type: 'end', why: 'silence' }), run(kept, { type: 'close' })]) {
    assert.equal(reduce(model, { type: 'ctl_fresh', at: B + 50_000 }), model);
  }

  // A hidden page ends nothing by its clock: the return decides, as in stage 1.
  for (const model of [ask, code, confirm, kept]) {
    const away = run(model, { type: 'hidden', wall: W });
    assert.equal(bondExpired(away, B + 10 * MINUTES, true), null);
    assert.equal(onReturn(away, W + AWAY_MS, false), 'resume');
    assert.equal(onReturn(away, W + AWAY_MS + 1, false), 'paused');
  }
  // Back inside the minute, a wait that ran out meanwhile ends at once.
  const back = run(confirm, { type: 'hidden', wall: W }, { type: 'visible', at: B + 95_000 });
  assert.equal(bondExpired(back, B + 95_000, true), 'bond_other');

  // No bond wait runs before the first step, at Ready, on a card, or in a session that isn't a bond's.
  const none = [
    needed(), ...sessionsOf(needed).map(([, session]) => session), bondUp(), run(ask, { type: 'end', why: 'silence' }),
    run(kept, { type: 'close' }), run(kept, { type: 'end', why: 'silence' }), idle(), up(), live(), canAsk(), on(), linkedOf(oldRecord),
  ];
  for (const [i, model] of none.entries()) assert.equal(bondExpired(model, B + 10 * MINUTES, true), null, `none ${i}`);

  // Stage 1's waits go on beside them. Before the link they are the session's only ones.
  const [[, asking]] = sessionsOf(needed);
  assert.equal(expired(asking, T + STREAM_WAIT_MS), 'stream');
  assert.equal(bondExpired(asking, T + STREAM_WAIT_MS, true), null);
  // On the link, with the helper's stats once a second, none of them ends a bond that is waited for:
  // the code card stays up for its whole time, though `since` is set ahead of the clock meanwhile.
  assert.equal(walk(code, B + 500, B + 400 + 125_000, stats).why, null);
  assert.equal(walk(code, B + 500, B + 400 + 125_000).why, 'silence');
});

test('only a bonded record asks for control: a stage 1 record keeps the tool greyed, and its tap says to pair again', () => {
  // "What changes for a pairing": a stage 1 record views, with no Control. No honest helper says
  // it can do control on such a link: a stage 1 helper has none, and a stage 2 helper gives that
  // record no answer, or says unbonded. What says it all the same holds a copy of the scanned
  // key and answers in the PC's place, and must get no ask, no grant and no typed key.
  const says = [
    { type: 'can', can: 'yes' }, { type: 'ctl_state', bonded: true, allow: true },
    { type: 'state', s: 'live', at: L + 10 }, { type: 'frame', at: F },
  ];
  const old = run(linkedOf(oldRecord), ...says);
  has(old, { bond: 'old', can: 'yes', allow: true, control: 'off' });
  has(screenOf(old, C), { name: 'live', control: 'off', canAsk: false, ctlNote: '' });
  const tapped = run(old, { type: 'ctl_tap', at: C });
  has(tapped, { control: 'off', ctlStep: null, ctlNote: noteAt(CTL_NOTES.unbonded, C) });
  has(screenOf(tapped, C + 100), {
    control: 'off', canAsk: false, dock: false,
    ctlNote: 'Control was never set up for this pairing. Pair again: RigWake Setup → Screen → Pair screen…',
  });
  // What the far end sends all the same turns nothing on: there is no ask for it to answer.
  const pushed = run(
    tapped, { type: 'ctl_granted', g: 7, at: C + 10 }, { type: 'inp_open', at: C + 20 },
    { type: 'ctl_control', on: true, g: 7, epoch: 1, why: 'granted', keep: true, at: C + 30 },
  );
  has(pushed, { control: 'off', granted: false, inpOpen: false, grantNo: 0, epoch: 0 });
  assert.equal(accepts(pushed, C + 40), false);
  // The old helper's note comes first where the helper is one, and an unticked Allow control
  // doesn't hide that this pairing has none.
  has(run(linkedOf(oldRecord), { type: 'can', can: 'old' }, ...says.slice(2), { type: 'ctl_tap', at: C }), { ctlNote: noteAt(CTL_NOTES.old, C) });
  const unticked = run(linkedOf(oldRecord), says[0], { type: 'ctl_state', bonded: true, allow: false }, ...says.slice(2), { type: 'ctl_tap', at: C });
  has(unticked, { control: 'off', ctlNote: noteAt(CTL_NOTES.unbonded, C) });
  // A bond's own session never shows a picture, so it has no tool to tap at all.
  const bonding = run(linkedOf(needed), ...says);
  has(screenOf(bonding, C), { name: 'pairing', canAsk: false });
  assert.equal(reduce(bonding, { type: 'ctl_tap', at: C }), bonding);
  // The same link with a bonded record asks, as before.
  const bonded = run(linkedOf(idle), ...says);
  has(screenOf(bonded, C), { name: 'live', canAsk: true });
  has(run(bonded, { type: 'ctl_tap', at: C }), { control: 'asking', ctlStep: 'grant' });
});

// ---- Stage 3, build step 1: the page's one try of form 2, and the path's label -----------

test('the one try: 4 s after a form 2 start that may fall back, the fall back is due once, and the reply wait starts again', () => {
  const { FALL_BACK_MS, fallBackDue } = view;
  assert.equal(FALL_BACK_MS, 4_000);
  const sent = T + 300;
  const trying = run(askingStart(), { type: 'start_sent', at: sent, fallBack: true });
  has(trying, { step: 'reply', since: sent, fallBack: 'waiting' });
  assert.equal(fallBackDue(trying, sent + FALL_BACK_MS - 1), false);
  assert.equal(fallBackDue(trying, sent + FALL_BACK_MS), true);
  // Before the reply's own wait, which is longer.
  assert.ok(FALL_BACK_MS < REPLY_WAIT_MS);
  assert.equal(expired(trying, sent + FALL_BACK_MS), null);
  // It went: the reply wait starts again from the fall back, and it is never due again.
  const gone = run(trying, { type: 'fell_back', at: sent + FALL_BACK_MS, sent: true });
  has(gone, { phase: 'asking', step: 'reply', since: sent + FALL_BACK_MS, fallBack: 'gone' });
  assert.equal(fallBackDue(gone, sent + 60_000), false);
  assert.equal(expired(gone, sent + FALL_BACK_MS + REPLY_WAIT_MS - 1), null);
  assert.equal(expired(gone, sent + FALL_BACK_MS + REPLY_WAIT_MS), 'reply');
  // One the count refused did not go: the first wait runs on.
  const refused = run(trying, { type: 'fell_back', at: sent + FALL_BACK_MS, sent: false });
  has(refused, { since: sent, fallBack: 'gone' });
  assert.equal(expired(refused, sent + REPLY_WAIT_MS), 'reply');
  assert.equal(fallBackDue(refused, sent + REPLY_WAIT_MS), false);
  // A start that may not fall back (form 1, or form 2 to a helper that reads it) never is due.
  const plain = run(askingStart(), { type: 'start_sent', at: sent });
  has(plain, { fallBack: 'none' });
  assert.equal(fallBackDue(plain, sent + 60_000), false);
  assert.equal(reduce(plain, { type: 'fell_back', at: sent + 5000, sent: true }), plain);
  // Out of its place the event changes nothing; without its time neither.
  for (const name of ['idle', 'asking/stream', 'asking/start', 'linking/answer', 'linking/link', 'up', 'over']) {
    const model = PLACES[name]();
    assert.equal(reduce(model, { type: 'fell_back', at: T + 9000, sent: true }), model, name);
    assert.equal(fallBackDue(model, T + 60_000), false, name);
  }
  for (const at of [undefined, null, Number.NaN, '5']) assert.equal(reduce(trying, { type: 'fell_back', at, sent: true }), trying, String(at));
  // The offer after the fall back is taken as any.
  has(run(gone, { type: 'offer', at: sent + 5000 }), { phase: 'linking', step: 'answer' });
  // A fresh session starts with no try.
  has(run(gone, { type: 'end', why: 'reply' }, { type: 'asked', at: T + 99_000 }), { fallBack: 'none' });
});

test('path shown as Home or Direct beside the delay figure, nothing with no word', () => {
  assert.equal(pillText({ height: 1080, fps: 60, delayMs: 38, mbps: 24, path: 'home' }), '1080p · 60 fps · 38 ms · Home · 24 Mb/s');
  assert.equal(pillText({ height: 1080, fps: 60, delayMs: 38, mbps: 24, path: 'direct' }), '1080p · 60 fps · 38 ms · Direct · 24 Mb/s');
  assert.equal(pillText({ height: 1080, fps: 60, delayMs: 38, mbps: 24 }), '1080p · 60 fps · 38 ms · 24 Mb/s');
  assert.equal(pillText({ height: 1080, fps: 60, delayMs: 38, mbps: 24, path: null }), '1080p · 60 fps · 38 ms · 24 Mb/s');
  assert.equal(pillText({ path: 'direct' }), '– · – · – · Direct · –');
});

test('a path word the page does not know shows nothing', () => {
  for (const path of ['relay', 'Home', 'away', '', 1, true, {}, ['home']]) {
    assert.equal(pillText({ height: 1080, fps: 60, delayMs: 38, mbps: 24, path }), '1080p · 60 fps · 38 ms · 24 Mb/s', String(path));
  }
});

test('the path is the helper\'s word, and once direct it stays direct', () => {
  const { pathAfter } = view;
  assert.equal(pathAfter(null, 'home'), 'home');
  assert.equal(pathAfter(null, 'direct'), 'direct');
  assert.equal(pathAfter('home', 'direct'), 'direct', 'a home session that turns away');
  assert.equal(pathAfter('home', 'home'), 'home');
  assert.equal(pathAfter('direct', 'home'), 'direct', 'never back');
  for (const word of ['relay', '', null, undefined, 5]) {
    assert.equal(pathAfter(null, word), null, String(word));
    assert.equal(pathAfter('home', word), 'home', String(word));
  }
});

// ---- Stage 3, build step 2: the code, the keypad and the words for away (Part P1) ----

// K, from control's tests above, is 550 ms after the link came up: here an away link's state code came then.
/** An away link waiting for the code: hello 0 by 0 is the driver's; the path direct, then state code. */
const atCode = () => run(up(), { type: 'path', k: 'direct' }, { type: 'state', s: 'code', at: K });

test('the_keypad_shows_only_at_state_code', () => {
  const m = atCode();
  has(m, { away: true, helper: 'code', codeDone: false, awaitingFirst: false });
  assert.deepEqual(screenOf(m, K + 10), shows('code', '', { close: true, keypad: 'on' }));
  // Before it, and in every other state of the PC, there is none.
  for (const s of ['live', 'locked', 'secure', 'nosignal']) {
    assert.equal(screenOf(run(up(), { type: 'state', s, at: K }), K + 10).keypad, '', s);
  }
  for (const model of [idle(), askingReply(), linkingLink(), up(), live(), over()]) assert.equal(screenOf(model, K).keypad, '');
  // A path direct alone is no keypad: the helper's state asks for the code.
  assert.equal(screenOf(run(up(), { type: 'path', k: 'direct' }), K).keypad, '');
  // After the right code it goes, also while the PC's state still says code.
  const right = run(m, { type: 'code_sent', at: K + 100 }, { type: 'code_ok', at: K + 300 });
  has(right, { codeDone: true, helper: 'code' });
  assert.equal(screenOf(right, K + 310).keypad, '');
  assert.equal(screenOf(right, K + 310).name, 'linking');
  // The picture comes as after any link: Live once a frame is shown.
  const seen = run(right, { type: 'state', s: 'live', at: K + 400 }, { type: 'frame', at: K + 500 });
  assert.equal(screenOf(seen, K + 510).name, 'live');
});

test('state code is read only in a bonded session, and makes it away', () => {
  // A bond's own session and a stage 1 record's never wait for an away code.
  for (const bond of ['needed', 'old']) {
    const m = run(initialModel(true, bond), { type: 'asked', at: T }, { type: 'stream_open', at: T }, { type: 'start_sent', at: T },
      { type: 'offer', at: T }, { type: 'answer_sent', at: T }, { type: 'linked', at: L });
    assert.equal(reduce(m, { type: 'state', s: 'code', at: K }), m, bond);
  }
  // Out of a linked session it changes nothing.
  for (const model of [idle(), askingReply(), linkingLink(), over()]) assert.equal(reduce(model, { type: 'state', s: 'code', at: K }), model);
  // The path direct makes the session away too; home does not.
  has(run(up(), { type: 'path', k: 'direct' }), { away: true });
  has(run(up(), { type: 'path', k: 'home' }), { away: false });
  const away = run(up(), { type: 'path', k: 'direct' });
  assert.equal(reduce(away, { type: 'path', k: 'direct' }), away, 'no change, the same model');
});

test('a home session that turns away loses its grant and shows the keypad', () => {
  // A live picture with control on, then the helper says the path turned away and asks the code.
  const m = run(live(), { type: 'can', can: 'yes' }, { type: 'ctl_state', allow: true }, { type: 'ctl_tap', at: F + 10 },
    { type: 'ctl_granted', g: 3, at: F + 20 }, { type: 'inp_open', at: F + 30 }, { type: 'ctl_control', on: true, g: 3, epoch: 1, at: F + 40 });
  assert.equal(m.control, 'on');
  const turned = run(m, { type: 'path', k: 'direct' }, { type: 'state', s: 'code', at: F + 100 });
  has(turned, { control: 'off', grantNo: 0, helper: 'code', away: true });
  assert.equal(screenOf(turned, F + 110).keypad, 'on');
  assert.equal(screenOf(turned, F + 110).dock, false);
});

test('a code that went greys the keypad for 2 s; a wrong one says Wrong code. and greys it 2 s from the answer', () => {
  const { CODE_GAP_MS, WRONG_CODE } = view;
  assert.equal(CODE_GAP_MS, 2_000);
  assert.equal(WRONG_CODE, 'Wrong code.');
  assert.ok(specSays(WRONG_CODE));
  const sent = run(atCode(), { type: 'code_sent', at: K + 100 });
  has(sent, { codeLock: K + 100 + CODE_GAP_MS, wrongCode: false });
  assert.equal(screenOf(sent, K + 101).keypad, 'grey');
  assert.equal(screenOf(sent, K + 100 + CODE_GAP_MS).keypad, 'on', 'the answer was slow: the keypad is back after 2 s');
  const wrong = run(sent, { type: 'code_no', at: K + 600 });
  has(wrong, { wrongCode: true, codeLock: K + 600 + CODE_GAP_MS, codeDone: false });
  assert.deepEqual(screenOf(wrong, K + 700), shows('code', '', { close: true, keypad: 'grey', keypadNote: WRONG_CODE }));
  assert.equal(screenOf(wrong, K + 600 + CODE_GAP_MS - 1).keypad, 'grey');
  assert.deepEqual(screenOf(wrong, K + 600 + CODE_GAP_MS), shows('code', '', { close: true, keypad: 'on', keypadNote: WRONG_CODE }));
  // A code typed while greyed is not taken: the helper drops a try inside 2 s of the last unread.
  assert.equal(reduce(wrong, { type: 'code_sent', at: K + 700 }), wrong);
  // The next code that goes takes the words away.
  const again = run(wrong, { type: 'code_sent', at: K + 600 + CODE_GAP_MS });
  has(again, { wrongCode: false });
  assert.equal(screenOf(again, K + 3000).keypadNote, '');
});

test('the code events change nothing out of their place', () => {
  const evs = [{ type: 'code_sent', at: K }, { type: 'code_no', at: K }, { type: 'code_ok', at: K }, { type: 'pass_sent', at: K }];
  for (const model of [idle(), askingReply(), linkingLink(), up(), live(), over()]) {
    for (const ev of evs) assert.equal(reduce(model, ev), model, `${ev.type} in ${model.phase}`);
  }
  // After the right code, the keypad's events are done with.
  const right = run(atCode(), { type: 'code_sent', at: K + 100 }, { type: 'code_ok', at: K + 300 });
  for (const ev of evs) assert.equal(reduce(right, { ...ev, at: K + 5000 }), right, ev.type);
  // Without their time they change nothing either.
  const m = atCode();
  for (const at of [undefined, null, Number.NaN, '5']) {
    for (const ev of evs) assert.equal(reduce(m, { ...ev, at }), m, `${ev.type} at ${String(at)}`);
  }
});

test('the right code waits for the first picture as a fresh link does, and shows its note', () => {
  const { AWAY_NOTE_MS } = view;
  const right = run(atCode(), { type: 'code_sent', at: K + 100 }, { type: 'code_ok', at: K + 300, note: 'Two lines.' });
  has(right, { codeDone: true, awaitingFirst: true, linkedAt: K + 300, wrongCode: false });
  assert.equal(screenOf(right, K + 310).ctlNote, 'Two lines.');
  assert.equal(screenOf(right, K + 300 + AWAY_NOTE_MS).ctlNote, '');
  assert.equal(expired(right, K + 300 + FIRST_WAIT_MS - 1), null);
  assert.equal(expired(right, K + 300 + FIRST_WAIT_MS), 'first');
  // While the keypad waits, no picture wait runs: only the silence.
  const m = atCode();
  assert.equal(expired(m, K + 15_000), null);
  assert.equal(expired(m, L + SILENCE_MS), 'silence');
});

test('a pass that went shows Reconnecting…, and a wrong answer to it brings the keypad with no words', () => {
  const tried = run(atCode(), { type: 'pass_sent', at: K + 50 });
  has(tried, { passTry: true });
  assert.deepEqual(screenOf(tried, K + 60), shows('linking', 'Reconnecting…', { close: true }));
  const refused = run(tried, { type: 'code_no', at: K + 400 });
  has(refused, { passTry: false, wrongCode: false, codeLock: K + 400 + view.CODE_GAP_MS });
  assert.deepEqual(screenOf(refused, K + 500), shows('code', '', { close: true, keypad: 'grey' }));
  // A good pass: the helper's code_ok, as after a right code, with no note.
  const good = run(tried, { type: 'code_ok', at: K + 400 });
  has(good, { codeDone: true, passTry: false });
  assert.equal(screenOf(good, K + 410).ctlNote, '');
  // One pass a session: a second does not go.
  assert.equal(reduce(tried, { type: 'pass_sent', at: K + 60 }), tried);
});

test('after a right code: the wrong codes since the last right one, and the last away session', () => {
  const { wrongCodesText, lastAwayText, codeRightNote } = view;
  assert.equal(wrongCodesText(0), '');
  assert.equal(wrongCodesText(1), '1 wrong code was tried since you last connected.');
  assert.equal(wrongCodesText(3), '3 wrong codes were tried since you last connected.');
  assert.ok(PLAN3.includes('"3 wrong codes were tried since you last connected."'));
  assert.equal(lastAwayText({ at: 0, s: 0, ctl: false }), 'No away session before this one.');
  // The time on the phone's own clock, as its day, month and hour show it.
  const at = Math.floor(Date.UTC(2026, 11, 20, 18, 4, 0) / 1000);
  const d = new Date(at * 1000);
  const when = `${d.getDate()} ${['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'][d.getMonth()]}, `
    + `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  assert.equal(lastAwayText({ at, s: 754, ctl: true }), `Last away session: ${when}, 12 minutes, with control.`);
  assert.equal(lastAwayText({ at, s: 30, ctl: false }), `Last away session: ${when}, under a minute, view only.`);
  assert.equal(lastAwayText({ at, s: 60, ctl: false }), `Last away session: ${when}, 1 minute, view only.`);
  assert.equal(lastAwayText({ at, s: 3600, ctl: false }), `Last away session: ${when}, 1 hour, view only.`);
  assert.equal(lastAwayText({ at, s: 2 * 3600 + 65, ctl: true }), `Last away session: ${when}, 2 hours 1 minute, with control.`);
  assert.equal(
    codeRightNote({ wrong: 3, at: 0, s: 0, ctl: false }),
    '3 wrong codes were tried since you last connected. No away session before this one.',
  );
  assert.equal(codeRightNote({ wrong: 0, at, s: 754, ctl: true }), `Last away session: ${when}, 12 minutes, with control.`);
});

test('the words for away: from this network, not ticked on mobile data, and today\'s', () => {
  const { linkWhy } = view;
  assert.equal(linkWhy({ away: true, kind: 'mobile' }), 'link_away');
  assert.equal(linkWhy({ away: true, kind: 'wifi' }), 'link_away');
  assert.equal(linkWhy({ away: false, kind: 'mobile' }), 'link_unticked');
  // On Wi-Fi with the switch unticked, and with a form 1 offer (no away), today's words.
  assert.equal(linkWhy({ away: false, kind: 'wifi' }), 'link');
  assert.equal(linkWhy({ away: null, kind: 'mobile' }), 'link');
  assert.equal(linkWhy({ away: null, kind: 'wifi' }), 'link');
  assert.equal(linkWhy({}), 'link');
  assert.equal(OUTCOMES.link_away.words, "Couldn't link to the PC from this network.");
  assert.equal(OUTCOMES.link_unticked.words, "Couldn't link to the PC. Allow away from home is not ticked at the PC.");
  assert.equal(OUTCOMES.link.words, "Couldn't link to the PC. Is the phone on the home Wi-Fi?");
});

test('away_off and idle: the helper\'s two new bye words have their own words', () => {
  assert.equal(whyOfBye('away_off'), 'away_off');
  assert.equal(whyOfBye('idle'), 'idle');
  assert.equal(OUTCOMES.away_off.words, 'Away from home was switched off at the PC.');
  assert.equal(OUTCOMES.idle.words, 'The session ended. Nobody answered.');
  for (const why of ['away_off', 'idle']) {
    assert.deepEqual(screenOf(run(live(), { type: 'end', why }), F + 100), shows('ended', OUTCOMES[why].words, { button: 'again' }));
  }
});

test('a link report joins the away link cards too', () => {
  for (const why of ['link_away', 'link_unticked']) {
    const failed = run(linkingLink(), { type: 'end', why });
    const told = reduce(failed, { type: 'link_report', text: 'Report: sent 3.' });
    assert.equal(told.end.detail, 'Report: sent 3.', why);
    assert.equal(reduce(told, { type: 'link_report', text: 'Report: again.' }), told, 'once');
  }
});

test('a_home_session_shows_nothing_new', () => {
  // A home session with the path home: no keypad, no note of the code, nothing of away.
  const m = run(live(), { type: 'path', k: 'home' });
  has(m, { away: false, codeDone: false });
  assert.deepEqual(screenOf(m, F + 100), screenOf(live(), F + 100));
  // The code's events change nothing in it.
  for (const ev of [{ type: 'code_sent', at: F }, { type: 'code_no', at: F }, { type: 'code_ok', at: F, note: 'x' }, { type: 'pass_sent', at: F }]) {
    assert.equal(reduce(m, ev), m, ev.type);
  }
  // Nor does the helper's mode: a home session has none.
  assert.equal(screenOf(run(m, { type: 'away_mode', m: 'full' }), F + 100).awayMode, '');
  assert.equal(pillText({ height: 1080, fps: 60, delayMs: 38, mbps: 24, path: 'home' }), '1080p · 60 fps · 38 ms · Home · 24 Mb/s');
});

// ---- Stage 3, build step 2, Part P2: the new session by itself, the modes, the data, "Still there?" ----

test('the waits and the numbers of P2', () => {
  assert.equal(view.STILL_ASK_MS, 600_000, '10 minutes with no touch');
  assert.equal(view.STILL_END_MS, 60_000, 'then 60 s more');
  assert.equal(view.TOUCH_EVERY_MS, 5_000, 'one touch in 5 s at most');
  assert.equal(view.QUIET_RETRY_MS, 5_000, '5 s of silence while online');
  assert.equal(view.TRIES, 3);
  assert.equal(view.TRY_EVERY_MS, 20_000, 'three tries in about a minute');
  assert.equal(view.MOBILE_NOTE_MB, 500);
  assert.equal(view.STILL_THERE, 'Still there?');
  assert.equal(view.FULL_ASK, 'Full quality can use up to 18 GB an hour on mobile data.');
  for (const words of [view.STILL_THERE, view.FULL_ASK]) assert.ok(specSays(words), words);
});

test('an automatic try shows Reconnecting… from the start to the first picture', () => {
  const tried = run(idle(), { type: 'asked', at: T, retry: 2 });
  has(tried, { phase: 'asking', step: 'stream', retry: 2 });
  assert.deepEqual(screenOf(tried, T), shows('asking', 'Reconnecting…', { close: true }));
  const linking = run(tried, { type: 'stream_open', at: T }, { type: 'start_sent', at: T }, { type: 'offer', at: T });
  assert.equal(screenOf(linking, T).text, 'Reconnecting…');
  const linked = run(linking, { type: 'answer_sent', at: T }, { type: 'linked', at: L });
  assert.equal(screenOf(linked, L).text, 'Reconnecting…');
  assert.equal(screenOf(run(linked, { type: 'state', s: 'live', at: L }, { type: 'frame', at: F }), F).name, 'live');
  // A tap's session is as today, and a try number that is none is no try.
  assert.equal(screenOf(askingStream(), T).text, 'Asking the PC…');
  for (const retry of [0, -1, 4, 1.5, '2', null]) {
    assert.equal(run(idle(), { type: 'asked', at: T, retry }).retry, 0, String(retry));
  }
});

test('a try that waits for its turn has no wait of its own until it goes', () => {
  const waiting = run(over(), { type: 'asked', at: T, retry: 2, wait: true });
  has(waiting, { phase: 'asking', step: 'wait', since: T, retry: 2 });
  assert.equal(screenOf(waiting, T).text, 'Reconnecting…');
  assert.equal(expired(waiting, T + 600_000), null);
  // go: the stream's wait starts from it.
  const going = run(waiting, { type: 'go', at: T + 15_000 });
  has(going, { step: 'stream', since: T + 15_000 });
  assert.equal(expired(going, T + 15_000 + STREAM_WAIT_MS), 'stream');
  // go out of its place changes nothing; nor does wait for a tap's session.
  for (const model of [idle(), askingStream(), up(), over(), going]) assert.equal(reduce(model, { type: 'go', at: T }), model);
  has(run(idle(), { type: 'asked', at: T, wait: true }), { step: 'stream' });
});

test('the end of a chain of tries offers View again, with the last try\'s words', () => {
  const last = run(askingReply(), { type: 'end', why: 'reply', again: true });
  has(last.end, { why: 'reply', words: OUTCOMES.reply.words, button: 'again', kind: 'error' });
  assert.equal(screenOf(last, T + 9000).button, 'again');
  // Without it, as ever.
  assert.equal(run(askingReply(), { type: 'end', why: 'reply' }).end.button, 'try');
});

test('which endings an automatic new session tries again after', () => {
  const { retries } = view;
  for (const why of ['stream', 'publish', 'reply', 'link', 'link_away', 'link_unticked', 'first', 'silence', 'picture', 'offline']) {
    assert.equal(retries(why), true, why);
  }
  // The helper's and the owner's own words end the chain at once, and so does anything of the day's count or the pairing.
  for (const why of Object.keys(OUTCOMES).filter((w) => !retries(w))) {
    assert.ok(['cap', 'daily', 'rate', 'no_encoder', 'no_error', 'too_large', 'paused', 'stopped', 'quit', 'replaced', 'pc_error', 'unpaired',
      'away_off', 'idle'].includes(why) || why.startsWith('pairing') || why.startsWith('bond_'), why);
  }
  for (const why of ['', 'nonsense', undefined, null]) assert.equal(retries(why), false, String(why));
});

test('the away mode the helper said shows only in an away session after the code', () => {
  const right = run(atCode(), { type: 'code_sent', at: K + 100 }, { type: 'code_ok', at: K + 300 });
  assert.equal(screenOf(atCode(), K + 10).awayMode, '', 'not before the code');
  const saver = run(right, { type: 'away_mode', m: 'saver' });
  has(saver, { awayMode: 'saver' });
  assert.equal(screenOf(saver, K + 400).awayMode, 'saver');
  assert.equal(screenOf(run(saver, { type: 'away_mode', m: 'full' }), K + 400).awayMode, 'full');
  for (const m of ['max', '', null, 'Saver']) assert.equal(reduce(saver, { type: 'away_mode', m }), saver, String(m));
  // Before the code the helper says none; a word then is kept, and shown after the code.
  has(run(atCode(), { type: 'away_mode', m: 'saver' }), { awayMode: 'saver' });
  for (const model of [idle(), over(), askingReply()]) assert.equal(reduce(model, { type: 'away_mode', m: 'saver' }), model);
});

test('the megabytes in the stats line, in an away session only', () => {
  const figures = { height: 1080, fps: 30, delayMs: 38, mbps: 1.8, path: 'direct' };
  assert.equal(pillText({ ...figures, mb: 12.4 }), '1080p · 30 fps · 38 ms · Direct · 2 Mb/s · 12 MB');
  assert.equal(pillText({ ...figures, mb: 0 }), '1080p · 30 fps · 38 ms · Direct · 2 Mb/s · 0 MB');
  assert.equal(pillText({ ...figures, mb: 999.4 }), '1080p · 30 fps · 38 ms · Direct · 2 Mb/s · 999 MB');
  assert.equal(pillText({ ...figures, mb: 999.6 }), '1080p · 30 fps · 38 ms · Direct · 2 Mb/s · 1.0 GB');
  assert.equal(pillText({ ...figures, mb: 1234.5 }), '1080p · 30 fps · 38 ms · Direct · 2 Mb/s · 1.2 GB');
  for (const mb of [undefined, null, -1, Number.NaN, '12']) {
    assert.equal(pillText({ ...figures, mb }), '1080p · 30 fps · 38 ms · Direct · 2 Mb/s', String(mb));
  }
  assert.equal(view.mobileNote(500), 'This session has used 500 MB of mobile data.');
});

// ---- Unlock from the phone ------------------------------------------------------------------
// "Change 1: Unlock" in the design of 2026-12-22, and its plan's part P1. The button is in the
// Locked view alone. A tap asks the helper once; the helper's next state brings the lock screen.

/** The design, read as the others are: the page's words are quoted there. */
const SPEC_UNLOCK = designWords('Unlock and the end lock').replaceAll('`', '');

const U = C + 1000; // the tap on Unlock
const NO_UNLOCK_TEXT = 'Could not open the lock';
/** A live picture from a helper that knows lock_open, Allow control as given. */
const knowsUnlock = ({ allow = true, lock = true, model = live() } = {}) =>
  run(model, { type: 'can', can: 'yes', lock }, { type: 'ctl_state', bonded: true, allow });
/** That PC locked, seen from the phone. */
const lockedPc = (given) => run(knowsUnlock(given), { type: 'state', s: 'locked', at: C });
const unlockSent = () => run(lockedPc(), { type: 'unlock_sent', at: U });

test('no_unlock_without_lock_1', () => {
  has(lockedPc(), { canUnlock: true, unlock: 'idle' });
  assert.deepEqual(screenOf(lockedPc(), C + 10), shows('locked', 'The PC is locked', { close: true, unlock: 'on' }));
  // The installed 0.5.0 says none: the view is today's to the last field.
  for (const lock of [false, undefined, null, 1, 'yes']) {
    const m = run(live(), { type: 'can', can: 'yes', lock }, { type: 'ctl_state', bonded: true, allow: true }, { type: 'state', s: 'locked', at: C });
    has(m, { canUnlock: false });
    assert.deepEqual(screenOf(m, C + 10), shows('locked', 'The PC is locked', { close: true }), String(lock));
    assert.equal(reduce(m, { type: 'unlock_sent', at: U }), m, 'and no tap is taken');
  }
  // The last hello counts, and a new session starts with none.
  has(run(lockedPc(), { type: 'can', can: 'yes' }), { canUnlock: false });
  has(run(lockedPc(), { type: 'end', why: 'stopped' }, { type: 'asked', at: U }), { canUnlock: false, unlock: 'idle' });
  has(run(unlockSent(), { type: 'close' }), { canUnlock: false, unlock: 'idle', unlockAt: 0 });
});

test('unlock_only_in_the_locked_view', () => {
  for (const [s, d] of [['live'], ['live', 'lock'], ['live', 'signin'], ['live', 'prompt'], ['secure'], ['nosignal']]) {
    const m = run(knowsUnlock(), { type: 'state', s, d, at: C });
    assert.equal(screenOf(m, C).unlock, '', `${s} ${d}`);
    assert.equal(reduce(m, { type: 'unlock_sent', at: U }), m, `${s} ${d}`);
  }
  for (const m of [idle(), askingReply(), linkingLink(), up(), over()]) {
    assert.equal(screenOf(m, U).unlock, '');
    assert.equal(reduce(m, { type: 'unlock_sent', at: U }), m);
  }
  // A screen out of the helper's reach holds the grant under the Locked view: it is no lock, and
  // no Unlock goes while a grant stands.
  const held = run(on(), { type: 'can', can: 'yes', lock: true }, controlOff('secure', true, C + 900), { type: 'state', s: 'locked', at: C + 905 });
  has(screenOf(held, C + 910), { name: 'locked', control: 'held', unlock: '' });
  assert.equal(reduce(held, { type: 'unlock_sent', at: U }), held);
});

test('unlock_needs_allow_and_a_bonded_record', () => {
  assert.equal(screenOf(lockedPc({ allow: false }), C).unlock, '');
  const m = lockedPc();
  assert.equal(screenOf(run(m, { type: 'ctl_state', bonded: true, allow: false }), C).unlock, '', 'unticked while it shows');
  // A stage 1 record views and no more.
  assert.equal(screenOf({ ...m, bond: 'old' }, C).unlock, '');
  assert.equal(reduce(frozen({ ...m, bond: 'old' }), { type: 'unlock_sent', at: U }).unlock, 'idle');
  assert.equal(screenOf({ ...m, can: 'old' }, C).unlock, '');
});

test('a tap on Unlock waits: no second one is taken until an answer or 4 s', () => {
  const m = unlockSent();
  has(m, { unlock: 'sent', unlockAt: U });
  assert.equal(screenOf(m, U).unlock, 'wait');
  assert.equal(reduce(m, { type: 'unlock_sent', at: U + 100 }), m, 'a second tap');
  assert.equal(view.UNLOCK_WAIT_MS, 4000);
  assert.equal(reduce(m, { type: 'unlock_over', at: U + 3999 }), m);
  const free = run(m, { type: 'unlock_over', at: U + 4000 });
  has(free, { unlock: 'idle', ctlNote: null });
  assert.equal(screenOf(free, U + 4000).unlock, 'on');
  // A late answer is to nothing any more, and one that was never asked for as well.
  for (const model of [free, lockedPc(), live(), idle(), over()]) {
    assert.equal(reduce(model, { type: 'unlock_no', why: 'no_unlock', at: U + 4100 }), model);
    assert.equal(reduce(model, { type: 'unlock_ok' }), model);
    assert.equal(reduce(model, { type: 'unlock_over', at: U + 9000 }), model);
  }
  for (const at of [Number.NaN, undefined, '5']) {
    for (const type of ['unlock_sent', 'unlock_no', 'unlock_over']) {
      const from = type === 'unlock_sent' ? lockedPc() : m;
      assert.equal(reduce(from, { type, why: 'no_unlock', at }), from, `${type} ${at}`);
    }
  }
});

test('could_not_open_the_lock', () => {
  assert.deepEqual(view.NO_UNLOCK_NOTE, { text: NO_UNLOCK_TEXT, ms: 8000, tone: 'warn' });
  assert.ok(SPEC_UNLOCK.includes(`"${NO_UNLOCK_TEXT}"`), 'the design has the words');
  const words = {
    off: CTL_NOTES.not_allowed, too_many: CTL_NOTES.too_many,
    ...Object.fromEntries(['elevated', 'not_bonded', 'busy', 'state', 'stop_first', 'nostop', 'none', 'error', 'later_v2', 'constructor', '', undefined]
      .map((r) => [String(r), view.NO_UNLOCK_NOTE])),
  };
  for (const [r, note] of Object.entries(words)) {
    const m = run(unlockSent(), { type: 'unlock_no', why: view.whyOfUnlockNo(r), at: U + 50 });
    has(m, { unlock: 'idle', ctlNote: noteAt(note, U + 50) });
    has(screenOf(m, U + 60), { name: 'locked', text: 'The PC is locked', unlock: 'on', ctlNote: note.text });
    // It goes by its time, with the next tap, and with the next state of the PC.
    has(run(m, { type: 'note_over', at: U + 8050 }), { ctlNote: null });
    has(run(m, { type: 'unlock_sent', at: U + 3000 }), { ctlNote: null, unlock: 'sent' });
  }
  const m = run(unlockSent(), { type: 'unlock_no', why: 'no_unlock', at: U + 50 });
  has(run(m, { type: 'state', s: 'live', at: U + 900 }), { ctlNote: null });
  has(run(m, { type: 'state', s: 'locked', at: U + 900 }), { ctlNote: noteAt(view.NO_UNLOCK_NOTE, U + 50) });
});

test('the lock screen that Unlock brought says to tap Control, whichever of the answer and the state comes first', () => {
  const lockScreen = (at) => ({ type: 'state', s: 'live', d: 'lock', at });
  for (const order of [[{ type: 'unlock_ok' }, lockScreen(U + 300)], [lockScreen(U + 300), { type: 'unlock_ok' }]]) {
    const m = run(unlockSent(), ...order);
    has(m, { unlock: 'idle', desk: 'lock', control: 'off', ctlNote: noteAt(view.PIN_NOTE, 0) });
    const shown = framesTo(m, U + 400);
    has(screenOf(shown, U + 400), { name: 'live', unlock: '', canAsk: true, ctlNote: view.PIN_NOTE.text });
    has(run(shown, { type: 'ctl_tap', at: U + 400 }), { control: 'asking' });
  }
  // Between the yes and the state the button still waits, with nothing more said.
  const yes = run(unlockSent(), { type: 'unlock_ok' });
  has(screenOf(yes, U + 200), { name: 'locked', unlock: 'wait', ctlNote: '' });
  has(run(yes, { type: 'unlock_over', at: U + 4000 }), { unlock: 'idle' });
  // An unlock at the PC meanwhile: the desktop, no such note, and the no that follows says nothing.
  const atPc = run(unlockSent(), { type: 'state', s: 'live', at: U + 300 });
  has(atPc, { unlock: 'idle', ctlNote: null });
  assert.equal(reduce(atPc, { type: 'unlock_no', why: 'no_unlock', at: U + 310 }), atPc);
  // With no tap on Unlock the lock screen has its label and no note, as before.
  has(run(lockedPc(), lockScreen(U)), { ctlNote: null });
});

// ---- The lock at the end, as a setting --------------------------------------------------------
// "Change 2" in the same design: with the PC's tick off, the page says so in an away session.

const END_LOCK_TEXT = "This PC won't lock when you leave. Tap Lock PC to lock it.";

/** An away session just after the right code. A declaration, so the tests above can use it. */
function pastTheCode() {
  return run(atCode(), { type: 'code_sent', at: K + 100 }, { type: 'code_ok', at: K + 300 });
}
const endLockSays = (on, at) => ({ type: 'end_lock', on, at });
/** What the view says of it: the line, or '', and the padlock. */
const lockShown = (m, now) => {
  const { endLockNote, endLockMark } = screenOf(m, now);
  return [endLockNote, endLockMark];
};
const E = K + 305; // the helper says the PC won't lock
const LINE_AND_MARK = [END_LOCK_TEXT, true];
const MARK_ONLY = ['', true];
const NEITHER = ['', false];

test('end_lock_note_only_away_after_the_code', () => {
  assert.equal(view.END_LOCK_NOTE, END_LOCK_TEXT);
  assert.ok(SPEC_UNLOCK.replace(/\s+/g, ' ').includes(`"${END_LOCK_TEXT}"`), 'the design has the words');
  const right = pastTheCode();
  assert.deepEqual(lockShown(right, K + 310), NEITHER, 'the helper has not said it is off');
  const told = run(right, endLockSays(false, E));
  has(told, { endLock: false });
  assert.deepEqual(lockShown(told, K + 310), LINE_AND_MARK);
  // It has its own place, over a live picture with control asked for and another note there.
  const seen = run(told, { type: 'can', can: 'yes' }, { type: 'ctl_state', bonded: true, allow: true },
    { type: 'state', s: 'live', at: K + 400 }, { type: 'frame', at: K + 410 }, { type: 'ctl_tap', at: K + 420 });
  has(screenOf(seen, K + 430), { name: 'live', control: 'asking', ctlNote: CTL_WORDS.asking.text, endLockNote: END_LOCK_TEXT });
  // Ticked again at the PC: both gone.
  assert.deepEqual(lockShown(run(seen, endLockSays(true, K + 425)), K + 430), NEITHER);
  for (const on of [undefined, null, 0, 'false']) assert.equal(reduce(right, endLockSays(on, E)), right, String(on));
  // Before the code, in a home session and with no link it changes nothing.
  for (const m of [atCode(), live(), up(), idle(), askingReply(), linkingLink(), over()]) {
    assert.equal(reduce(m, endLockSays(false, E)), m);
    assert.deepEqual(lockShown(m, K + 310), NEITHER);
  }
  // It goes with the session, and the next one starts with the lock on.
  const ended = run(seen, { type: 'end', why: 'stopped' });
  assert.deepEqual(lockShown(ended, K + 500), NEITHER);
  has(run(ended, { type: 'asked', at: K + 600 }), { endLock: true, endLockUntil: null });
  has(run(seen, { type: 'close' }), { endLock: true, endLockUntil: null });
});

test('the lock line leaves after 6 s, by the clock alone, and the padlock stays for the whole session', () => {
  assert.equal(view.END_LOCK_MS, 6000);
  const told = run(pastTheCode(), endLockSays(false, E), { type: 'state', s: 'live', at: E + 10 }, { type: 'frame', at: E + 20 });
  assert.deepEqual(lockShown(told, E + 5999), LINE_AND_MARK);
  assert.deepEqual(lockShown(told, E + 6000), MARK_ONLY);
  assert.deepEqual(lockShown(framesTo(told, E + 60_000), E + 60_000), MARK_ONLY);
  // The same word again starts nothing, during the 6 s or after them.
  for (const at of [E + 3000, E + 30_000]) assert.equal(reduce(told, endLockSays(false, at)), told);
  // Another note neither cuts it short nor hides behind it.
  const noted = run(told, { type: 'ctl_note', text: 'x', ms: 1000, at: E + 100 }, { type: 'note_over', at: E + 1100 });
  assert.deepEqual(lockShown(noted, E + 5999), LINE_AND_MARK);
  // The state over and on again: 6 s again.
  const again = run(told, endLockSays(true, E + 20_000), endLockSays(false, E + 21_000));
  assert.deepEqual(lockShown(again, E + 26_999), LINE_AND_MARK);
  assert.deepEqual(lockShown(again, E + 27_000), MARK_ONLY);
  // The helper asks for the code once more: neither shows meanwhile, and after it the 6 s run again.
  const asked = run(told, { type: 'state', s: 'code', at: E + 20_000 });
  assert.deepEqual(lockShown(asked, E + 20_010), NEITHER);
  const right = run(asked, { type: 'code_ok', at: E + 30_000 }, { type: 'state', s: 'live', at: E + 30_010 }, { type: 'frame', at: E + 30_020 });
  assert.deepEqual(lockShown(right, E + 35_999), LINE_AND_MARK);
  assert.deepEqual(lockShown(right, E + 36_000), MARK_ONLY);
});

/** Past the code with the PC's picture on, seen since `at`. */
const seenPastTheCode = (at = K + 302) => run(pastTheCode(), { type: 'can', can: 'yes' }, { type: 'ctl_state', bonded: true, allow: true },
  { type: 'state', s: 'live', at: at - 1 }, { type: 'frame', at });

test('where neither Control button shows, the words of the lock line stay for as long as the state holds', () => {
  // No picture and control off: no state said yet, and the three states without one.
  const late = E + 10_000;
  const told = run(pastTheCode(), endLockSays(false, E));
  assert.deepEqual(lockShown(told, late), LINE_AND_MARK, 'no state yet');
  for (const s of ['nosignal', 'secure', 'locked']) {
    const bare = run(told, { type: 'state', s, at: E + 10 });
    has(screenOf(bare, late), { picture: false, dock: false });
    assert.deepEqual(lockShown(bare, late), LINE_AND_MARK, s);
    assert.deepEqual(lockShown(run(bare, endLockSays(true, late)), late), NEITHER, `${s}, ticked again`);
    // The picture comes and the plain button with it: the words go, their 6 s are over.
    const back = run(bare, { type: 'state', s: 'live', at: late }, { type: 'frame', at: late + 10 });
    has(screenOf(back, late + 10), { picture: true, dock: false });
    assert.deepEqual(lockShown(back, late + 10), MARK_ONLY, `${s}, then a picture`);
    // And when it goes again the words are back.
    assert.deepEqual(lockShown(run(back, { type: 'state', s, at: late + 500 }), late + 510), LINE_AND_MARK, `${s} again`);
  }
  // Control held with no picture has the lit chip, so the padlock is enough.
  const held = run(seenPastTheCode(), endLockSays(false, E), { type: 'ctl_tap', at: E + 10 }, { type: 'ctl_granted', g: 7, at: E + 20 },
    { type: 'inp_open', at: E + 30 }, controlOn(E + 40), { type: 'state', s: 'nosignal', at: E + 50 });
  has(screenOf(held, late), { picture: false, dock: true, control: 'held' });
  assert.deepEqual(lockShown(held, late), MARK_ONLY);
});

test('on a hidden page the 6 s of the lock line wait until it is seen, and only time in sight counts', () => {
  const hidden = run(seenPastTheCode(), { type: 'hidden', wall: W }, endLockSays(false, E));
  has(hidden, { endLock: false, endLockUntil: null });
  assert.equal(screenOf(hidden, E + 60_000).endLockMark, true);
  const back = run(hidden, { type: 'visible', at: E + 40_000 });
  assert.deepEqual(lockShown(back, E + 45_999), LINE_AND_MARK);
  assert.deepEqual(lockShown(back, E + 46_000), MARK_ONLY);
  // Hidden before they are over, they start again when the page is seen: a full 6 s, each time.
  let cut = run(seenPastTheCode(), endLockSays(false, E));
  for (const from of [E, E + 40_000, E + 80_000]) {
    cut = run(cut, { type: 'hidden', wall: W, at: from + 5999 }, { type: 'visible', at: from + 40_000 });
    assert.deepEqual(lockShown(cut, from + 45_999), LINE_AND_MARK);
    assert.deepEqual(lockShown(cut, from + 46_000), MARK_ONLY);
  }
  // Over before the page was hidden, nothing starts again.
  const wasOver = run(seenPastTheCode(), endLockSays(false, E), { type: 'hidden', wall: W, at: E + 6000 }, { type: 'visible', at: E + 10_000 });
  assert.deepEqual(lockShown(wasOver, E + 10_000), MARK_ONLY);
  // With control on, held while the page is away, it is the same.
  const inControl = run(seenPastTheCode(), endLockSays(false, E), { type: 'ctl_tap', at: E + 10 }, { type: 'ctl_granted', g: 7, at: E + 20 },
    { type: 'inp_open', at: E + 30 }, controlOn(E + 40), { type: 'hidden', wall: W, at: E + 3000 }, { type: 'visible', at: E + 10_000 });
  has(inControl, { heldAway: true });
  assert.deepEqual(lockShown(inControl, E + 15_999), LINE_AND_MARK);
  assert.deepEqual(lockShown(inControl, E + 16_000), MARK_ONLY);
  // Ticked again while the page was hidden: nothing to say on the return.
  const ticked = run(hidden, endLockSays(true, E + 100), { type: 'visible', at: E + 40_000 });
  assert.deepEqual(lockShown(ticked, E + 40_000), NEITHER);
  // Before the code there is nothing to start.
  has(run(atCode(), { type: 'hidden', wall: W }, { type: 'visible', at: K + 100 }), { endLockUntil: null });
});

test('in a try that began on a hidden page the 6 s of the lock line wait for `seen`, and nothing else does', () => {
  // The way of a session to a picture, from an `asked` that has `more`.
  const session = (more) => run(over(), { type: 'asked', at: T, retry: 2, ...more }, { type: 'stream_open', at: T + 200 },
    { type: 'start_sent', at: T + 300 }, { type: 'offer', at: T + 900 }, { type: 'answer_sent', at: T + 1200 }, { type: 'linked', at: L },
    { type: 'path', k: 'direct' }, { type: 'state', s: 'code', at: K }, { type: 'code_ok', at: K + 300 },
    { type: 'state', s: 'live', at: K + 301 }, { type: 'frame', at: K + 302 });
  const unseen = session({ unseen: true });
  // Only the lock line knows: the page's waits, control and pause go by `hidden`, as before.
  assert.deepEqual(unseen, { ...session({}), unseen: true });
  const told = run(unseen, endLockSays(false, E));
  has(told, { endLock: false, endLockUntil: null });
  const seen = run(told, { type: 'seen', at: E + 40_000 });
  has(seen, { unseen: false });
  assert.deepEqual(lockShown(seen, E + 45_999), LINE_AND_MARK);
  assert.deepEqual(lockShown(seen, E + 46_000), MARK_ONLY);
  assert.equal(reduce(seen, { type: 'seen', at: E + 50_000 }), seen, 'once');
  // Seen before the helper says it: from the word on. So in a try whose page was in sight.
  for (const m of [run(unseen, { type: 'seen', at: K + 303 }), session({ unseen: false }), session({})]) {
    has(run(m, endLockSays(false, E)), { unseen: false, endLockUntil: E + 6000 });
  }
  // It needs its time and a session, and the next try starts from its own `asked`.
  for (const at of [undefined, Number.NaN]) assert.equal(reduce(told, { type: 'seen', at }), told);
  const ended = run(told, { type: 'end', why: 'silence' });
  assert.equal(reduce(ended, { type: 'seen', at: E + 10 }), ended);
  has(run(ended, { type: 'asked', at: E + 20 }), { unseen: false });
});
