// RigWake Screen view logic. Pure helpers: no DOM, no timers, no network, no storage, no
// imports but the key row's rules from screen-input.js (pure too), and no clock of its own:
// every function is handed the time it needs.
// `at` and `now` are the page's steady clock in ms (performance.now()); `wall` is the wall
// clock in ms (Date.now()), used only for time spent hidden, because a frozen page's steady
// clock may stand still.
// Tested with `node --test tests/wake/screen-view.test.mjs`.
import { MOD_KEYS, MODS_OFF, modsAfter } from './screen-input.js';

// ---- What every ending says -------------------------------------------------

/**
 * Chrome's account of a link that never came up, for the card: the connection checks it sent
 * and the answers it got, how many addresses each side had, its local-network permission and
 * the link's state. `stats` is the list of Chrome's statistics, `permission` the permission's
 * state and `ice` the connection's ICE state; whatever isn't known reads as 0 or "unknown".
 * Counts and states only: no address is in it.
 */
export function linkReport({ stats, permission, ice } = {}) {
  let sent = 0;
  let answered = 0;
  let theirs = 0;
  let ours = 0;
  for (const item of stats ?? []) {
    if (item?.type === 'candidate-pair') {
      sent += item.requestsSent ?? 0;
      answered += item.responsesReceived ?? 0;
    } else if (item?.type === 'remote-candidate') theirs += 1;
    else if (item?.type === 'local-candidate') ours += 1;
  }
  return `Report: sent ${sent}, answered ${answered}, PC addresses ${theirs}, phone addresses ${ours}, `
    + `local network ${permission || 'unknown'}, link ${ice || 'unknown'}.`;
}

const outcome = (kind, button) => (words, extras = {}) =>
  Object.freeze({ kind, words, detail: '', button, wake: false, ...extras });
/** An Error offers Try again; an Ended offers View again. */
const error = outcome('error', 'try');
const ended = outcome('ended', 'again');
const NO_SERVICE = "Couldn't reach the message service. Check the internet connection.";

/**
 * Why a session is over, and what the page then shows: { kind, words, detail, button, wake }.
 * kind is 'error' or 'ended'; button is 'try', 'again' or 'scan'; wake adds a link back to the
 * wake screen. The words are the spec's, to the letter.
 */
export const OUTCOMES = Object.freeze({
  offline: error('No internet.'),
  cap: error('No more screen sessions today. The wake button still works.', { wake: true }),
  daily: error("The message service's daily limit is used up. Try again tomorrow."),
  rate: error('Too many messages just now. Try again in a minute.'),
  stream: error(NO_SERVICE),
  publish: error(NO_SERVICE),
  reply: error("No answer from the PC. It may be asleep, or the screen helper isn't running.", { wake: true }),
  no_encoder: error("The PC can't start the picture: no supported graphics card encoder."),
  no_error: error('The PC hit a problem starting the picture.'),
  too_large: error("Couldn't start: this phone's reply is too large to send."),
  link: error("Couldn't link to the PC. Is the phone on the home Wi-Fi?", {
    detail: 'RigWake Screen must be installed on the PC.',
  }),
  first: error('Linked, but no picture arrived.'),
  picture: ended('The picture stopped.'),
  silence: ended('The link dropped.'),
  paused: ended('Paused too long.'),
  stopped: ended('Stopped at the PC.'),
  quit: ended('The screen helper was closed.'),
  replaced: ended('Viewing started somewhere else.'),
  pc_error: ended('The PC hit a problem with the picture.'),
  unpaired: ended('This phone is no longer paired', { button: 'scan' }),
  // Stage 2, a bond that failed: "Failure paths" under "The one-time bond" in its design. Held
  // here with View again, as every Ended is; a session that isn't a bonded record's gets its
  // button when it ends (see cardOf).
  pairing_over: ended('Pairing ran out. Pair again at the PC.'),
  bond_old: ended("The PC's screen helper is older than this app. Update it at the PC."),
  bond_bonded: ended('This PC is already paired with a phone. Pair again at the PC.'),
  bond_again: ended("Pairing wasn't finished. Try again."),
  bond_locked: ended('Unlock the PC, then try again.'),
  bond_bad: ended("The PC couldn't check this phone. Try again; if it repeats, pair again at the PC."),
  bond_nohide: ended("The PC couldn't show the code."),
  bond_mismatch: ended('The PC said the codes differ. Pair again at the PC.'),
  bond_nobody: ended('Nobody confirmed at the PC. Try again.'),
  bond_error: ended('The PC hit a problem. Try again.'),
  bond_other: ended("Something else answered in the PC's place. Pair again at the PC."),
  bond_unfinished: ended("Pairing wasn't finished on this phone. Pair again at the PC."),
  bond_unsaved: ended("Pairing couldn't be saved on this phone. Pair again at the PC."),
  // Stage 3, build step 2 (its plan's Part P1): the link that failed, by the offer's away and
  // the kind of network (see linkWhy), and the helper's two new bye reasons.
  link_away: error("Couldn't link to the PC from this network."),
  link_unticked: error("Couldn't link to the PC. Allow away from home is not ticked at the PC."),
  away_off: ended('Away from home was switched off at the PC.'),
  idle: ended('The session ended. Nobody answered.'),
});

/** The endings of a link that never came up: Chrome's report joins their card (see link_report). */
export const LINK_WHYS = Object.freeze(['link', 'link_away', 'link_unticked']);

/**
 * Stage 3, build step 2: the why of a link that never came up. `away` is the offer's (true, false,
 * or null for a form 1 offer, which has none), `kind` the kind of network (networkKind in
 * screen-logic.js). An away offer could not link from this network; an offer that says the switch
 * is not ticked, on mobile data, could not link because of it; anything else has today's words.
 */
export function linkWhy({ away, kind } = {}) {
  if (away === true) return 'link_away';
  return away === false && kind === 'mobile' ? 'link_unticked' : 'link';
}

/**
 * The endings that leave no record on the phone: the helper said the pairing is gone or dead, or
 * the record went at bond_key and no new one was kept. Their card offers Scan code alone.
 */
export const FORGETS = Object.freeze([
  'unpaired', 'pairing_over', 'bond_bonded', 'bond_mismatch', 'bond_other', 'bond_unfinished', 'bond_unsaved',
]);

/** What a card adds in a session that isn't a bonded record's: by the record's kind, then the why. */
const MORE = {
  needed: {
    reply: 'If more than 10 minutes passed since the scan, pair again at the PC. '
      + "If you clicked Matches a moment ago and this phone still can't finish, pair again at the PC.",
    paused: "Pairing wasn't finished. Try again.",
  },
  old: { reply: "If the PC's helper was updated, pair again: RigWake Setup → Screen → Pair screen…" },
};

/**
 * An ending's card for a session of a record of kind `bond`: OUTCOMES' own for a bonded record,
 * so stage 1 is as it was. For an unbonded record ('needed', the bond's own session) the button
 * is Scan code when the ending leaves no record, else Try again, which runs the bond again; a
 * stage 1 record ('old') keeps stage 1's buttons but for Scan code. "No answer" and "Paused too
 * long." gain their lines. Returns { kind, words, detail, button, wake, forgets }.
 */
function cardOf(why, bond) {
  const card = OUTCOMES[why];
  if (bond !== 'needed' && bond !== 'old') return { ...card, forgets: why === 'unpaired' };
  const forgets = FORGETS.includes(why);
  const button = bond === 'needed' ? 'try' : card.button;
  const more = Object.hasOwn(MORE[bond], why) ? MORE[bond][why] : '';
  return { ...card, detail: more || card.detail, button: forgets ? 'scan' : button, forgets };
}

const BYE_WHYS = {
  stopped: 'stopped', quit: 'quit', replaced: 'replaced', unpaired: 'unpaired', hidden: 'paused', error: 'pc_error',
  // Stage 2: the pairing ran out or was killed at the PC.
  expired: 'pairing_over',
  // Stage 3, build step 2: away from home was switched off at the PC, and nobody answered (no
  // right code in 2 minutes, or no answer to "Still there?").
  away_off: 'away_off', idle: 'idle',
};

/** The helper's bye reason as a why. A reason the page doesn't know reads as the link dropping. */
export const whyOfBye = (r) => (typeof r === 'string' && Object.hasOwn(BYE_WHYS, r) ? BYE_WHYS[r] : 'silence');

const BOND_NO_WHYS = {
  window: 'pairing_over', tries: 'pairing_over', bonded: 'bond_bonded', busy: 'bond_again', locked: 'bond_locked',
  bad: 'bond_bad', mismatch: 'bond_mismatch', nohide: 'bond_nohide', error: 'bond_error',
};
/**
 * The helper's bond_no reason as a why. `bondStep` is the page's step when it came: timeout at
 * 'code' is the code window's 2 minutes ("Nobody confirmed at the PC"), and at any other step
 * the 20 s without bond_open. A reason the page doesn't know reads as error.
 */
export function whyOfBondNo(r, bondStep) {
  if (r === 'timeout') return bondStep === 'code' ? 'bond_nobody' : 'bond_again';
  return typeof r === 'string' && Object.hasOwn(BOND_NO_WHYS, r) ? BOND_NO_WHYS[r] : 'bond_error';
}

/** The reason in the helper's `no` as a why. */
export const whyOfNo = (r) => (r === 'no_encoder' ? 'no_encoder' : 'no_error');

// ---- Stage 2: control's notes -----------------------------------------------------
// "Error handling and wording" in the stage 2 design. A note is { text, ms, tone }: it stays ms, or
// while it lasts when ms is null. The words are the design's, to the letter. tone is 'info' for the
// few that are plain information, and 'warn' for a fault, a refusal or a warning ("Rule 10" in the
// design of the calmer controls): the colour of the light in front of the words.

/** A note stays this long, unless its row says otherwise. */
export const NOTE_MS = 4_000;
/** The rows marked "(8 s)". */
export const LONG_NOTE_MS = 8_000;

const note = (text, ms = NOTE_MS, tone = 'warn') => Object.freeze({ text, ms, tone });
const longNote = (text) => note(text, LONG_NOTE_MS);
const lastingNote = (text) => note(text, null);
const infoNote = (text, ms = NOTE_MS) => note(text, ms, 'info');

/** Each why of a refusal or an ending of control, and its note, as OUTCOMES is for endings. */
export const CTL_NOTES = Object.freeze({
  tap: infoNote('Control is off.'),
  // Set with no end when the page is hidden; it gets its 4 s when the page is seen again.
  background: lastingNote('Control turned off while the app was in the background.'),
  stopped: note('Control was stopped at the PC.'),
  unticked: note('Allow control was unticked at the PC.'),
  // Shown after the unlock (see lockedOut).
  locked: note('Control ended when the PC was locked.'),
  channel: note('Control stopped. Tap Control to carry on.'),
  no_answer: note('No answer from the PC about control.'),
  no_channel: note("Control couldn't start. Try again."),
  not_allowed: longNote("Control is switched off at the PC. Right-click the RigWake screen icon by the PC's clock and tick Allow control."),
  no_hotkey: longNote("Control can't start: another program on the PC has taken Ctrl+Alt+Backspace, the stop key."),
  old: longNote("The screen helper on the PC can't do control yet. Install the new one."),
  unbonded: longNote('Control was never set up for this pairing. Pair again: RigWake Setup → Screen → Pair screen…'),
  too_many: longNote('Too many tries. Wait a minute.'),
  elevated: longNote('The screen helper on the PC was started as administrator, so control is off. Quit it at the PC and start it normally.'),
  dpi: longNote("Control can't start: the PC's screen size doesn't add up. The PC's log says more."),
});

/** The other notes: turning control on, the mode, and while control is on. */
export const CTL_WORDS = Object.freeze({
  asking: infoNote('Asking the PC…', null),
  on: infoNote("You're in control."),
  pad: infoNote('Pad: the whole screen is a touchpad.'),
  touch: infoNote('Touch: tap where you want to click.'),
  waiting: infoNote('Waiting for the PC…', null),
  admin: note('This window runs as admin. Use it at the PC.'),
  aim: note("The click missed its place and wasn't sent. Try again."),
  nofocus: note('No window on the PC has the keyboard. Tap one first.'),
  own: note("RigWake's own windows can't be used from the phone."),
  cap: note('Too much at once. The PC dropped some input.'),
  other: note('The PC refused that input.'),
  let_go: note('The PC let go of what was held.'),
  // While the helper's stuck flag is set, and at least 8 s.
  stuck: longNote('A key may be stuck at the PC. Press and release it there.'),
});

/**
 * Full access, build step 2 (its plan's reading 16): the helper read the PC still unlocked 2 s
 * after Lock PC. The grant has ended either way. The note has no end of its own: it goes with the
 * next change of the PC's state, or when a newer note takes its place.
 */
export const NOT_LOCKED_NOTE = lastingNote('The PC did not lock.');

/**
 * Full access, build step 3: Windows' own screens, by state's `d`, and the label each shows on the
 * picture. "The page" in the full access design; the words are its own.
 */
export const DESK_LABELS = Object.freeze({
  prompt: 'Windows asks for permission', lock: 'Lock screen', signin: 'Sign-in screen',
});
/** The screen a state names: one of DESK_LABELS' words with live, or ''. */
const deskOf = (s, d) => (s === 'live' && typeof d === 'string' && Object.hasOwn(DESK_LABELS, d) ? d : '');

/**
 * A lock ended the grant, and the lock screen shows. The note has no end of its own: it goes with
 * the next change of the PC's state or screen, or when a newer note takes its place.
 */
export const PIN_NOTE = lastingNote('Windows is locked. Tap Control to type your PIN.');

/**
 * Unlock (the design of 2026-12-22): the helper could not make Windows show its PIN box. It also
 * goes with the next tap on Unlock and the next change of the PC's state.
 */
export const NO_UNLOCK_NOTE = longNote('Could not open the lock');
/** The notes of a no to Unlock, by whyOfUnlockNo's word. */
const UNLOCK_NOTES = { not_allowed: CTL_NOTES.not_allowed, too_many: CTL_NOTES.too_many, no_unlock: NO_UNLOCK_NOTE };
/** The helper's word in its no to Unlock as a why: two have words of their own, every other reads as the one sentence. */
export const whyOfUnlockNo = (r) => (r === 'off' ? 'not_allowed' : r === 'too_many' ? 'too_many' : 'no_unlock');
/** After a tap the button waits this long for the helper's answer. The helper needs 2 s at most. */
export const UNLOCK_WAIT_MS = 4_000;

/** The line of an away session while the PC's tick "Lock the PC after away control" is off (the same design). */
export const END_LOCK_NOTE = "This PC won't lock when you leave. Tap Lock PC to lock it.";
/** The line stays this long; then only the padlock at Control says it ("Rule 11" of the calmer controls). */
export const END_LOCK_MS = 6_000;

/**
 * Why control waits on one of Windows' own screens, by the helper's word: the stop key was never
 * heard there yet, or can't be set there. With control suspended the sentence shows for as long as
 * that lasts (stopKey in the model). The 8 s are for a control off that ends the grant with it, and
 * for a ctl_no that refuses the ask with it.
 */
export const STOP_NOTES = Object.freeze({
  stop_first: longNote("Control can't go on here yet: press Ctrl+Alt+Backspace once on this screen at the PC."),
  nostop: longNote("Control can't go on here: the stop key can't be set on this screen."),
});
const isStopWhy = (why) => typeof why === 'string' && Object.hasOwn(STOP_NOTES, why);
const isStopText = (text) => Object.values(STOP_NOTES).some((stop) => stop.text === text);

/** The note for a character the PC's keyboard has no key for, with the character. */
export const noKeyNote = (char) => note(`No key for "${char}" on the PC's keyboard.`);

/**
 * The words of the helper's ctl_no as a why. locked is a lock, as the state is: stage 1's view
 * says it, and the note waits for the unlock, whichever of the two comes first. state reads as
 * "couldn't start": a page the helper holds paused can be Live to itself, and there the view says
 * nothing (the first live run). stop_first and nostop are STOP_NOTES' own (full access, build step 3).
 */
const CTL_NO_WHYS = {
  elevated: 'elevated', not_bonded: 'unbonded', off: 'not_allowed', locked: 'locked', state: 'no_channel', busy: 'no_channel',
  too_many: 'too_many', dpi: 'dpi', no_hotkey: 'no_hotkey', error: 'no_channel',
  stop_first: 'stop_first', nostop: 'nostop',
};
/** The helper's ctl_no reason as a why: every one has its words. A reason the page doesn't know reads as error. */
export const whyOfCtlNo = (r) => (typeof r === 'string' && Object.hasOwn(CTL_NO_WHYS, r) ? CTL_NO_WHYS[r] : 'no_channel');

/** The words of the helper's control off, keep false, as a why. */
const OFF_WHYS = {
  ended: 'tap', paused: 'background', hotkey: 'stopped', tray: 'stopped', allow_off: 'unticked', locked: 'locked',
  lock_pc: 'locked', dpi: 'dpi', protocol: 'channel', error: 'channel',
};
/** The helper's reason for ending control as a why. A reason the page doesn't know reads as a problem. */
export const whyOfControlOff = (r) => (typeof r === 'string' && Object.hasOwn(OFF_WHYS, r) ? OFF_WHYS[r] : 'channel');

/** The refusals that have a note of their own; every other reads as "the PC refused that input". */
const REFUSAL_WORDS = ['admin', 'aim', 'nofocus', 'own', 'cap'];

/**
 * The note for a refusal record from the helper, by its reason (screen-input.js's reasonOf), or
 * null when there is none (another desktop: stage 1's Locked view says it). `event` is the event
 * refused, when the page still knows it: a character key with no key names its character, but
 * never one typed in the password box (`secret`).
 */
export function noteOfRefusal(reason, event) {
  // owed (a release still owed) and wait (the half second after a return) are full access's: no note.
  if (reason === 'desktop' || reason === 'owed' || reason === 'wait') return null;
  if (reason === 'nokey') {
    const unit = event?.kind === 'chr' && event.secret !== true ? event.unit : null;
    return Number.isInteger(unit) ? noKeyNote(String.fromCharCode(unit)) : CTL_WORDS.other;
  }
  return REFUSAL_WORDS.includes(reason) ? CTL_WORDS[reason] : CTL_WORDS.other;
}

// ---- The view reducer -------------------------------------------------------

/** No frame for this long, while the PC is live and the page is seen, shows the Stalled mark. */
export const STALL_MS = 700;
/** Nothing at all arriving for this long is a silence; what comes next starts the picture wait again. */
export const QUIET_MS = 3_000;

/** unbonded (stage 2): the link is a bond's, and carries no picture. */
const HELPER_STATES = ['live', 'locked', 'secure', 'nosignal', 'unbonded'];
/** The events whose `at` a wait counts from, and stage 2's events that carry one. */
const TIMED = [
  'asked', 'start_sent', 'fell_back', 'answer_sent', 'linked', 'state', 'frame', 'heard', 'visible', 'seen',
  'ctl_tap', 'ctl_fresh', 'ctl_granted', 'ctl_control', 'ctl_no', 'inp_open', 'inp_closed', 'ctl_off', 'ctl_blocked',
  'ctl_note', 'note_over', 'lead', 'mode', 'back', 'mod', 'lock_failed',
  'bond_step', 'bonded',
  'code_sent', 'code_no', 'code_ok', 'pass_sent', 'go',
  'unlock_sent', 'unlock_no', 'unlock_over', 'end_lock',
];

/** Stage 2, control: "The view model and the page's files" in its design. Each at its start value. */
const CONTROL = Object.freeze({
  can: 'unknown', // from hello: 'yes' with "ctl", 'old' without
  allow: false, // from ctl_state: Allow control is ticked at the PC
  control: 'off', // 'off' | 'asking' | 'on' ('held' is worked out, not stored: controlOf)
  ctlStep: null, // while asking: 'grant' (the answer to ctl_ask is waited for), then 'channel'
  ctlSince: 0, // when the current control step's wait began
  granted: false, // the grant is in
  inpOpen: false, // the input channel is open
  grantNo: 0, // the g of the grant the page took; 0: none. A control for any other g is dropped
  epoch: 0, // from control on; 0 while the grant is suspended
  unanswered: false, // packets went out for a second and no answer came on inp
  blockedUntil: 0, // the admin-window note shows until then
  mode: 'pad', // 'pad' | 'touch'
  leadAt: 0, // when a finger last moved the pointer
  ctlNote: null, // the note line: { text, tone, until }, until null while it lasts
  lockedOut: false, // control ended because the PC was locked: the note waits for the unlock
  typing: 'live', // 'live' | 'compose': the ⋯ panel's switch, kept until the session ends
  mods: MODS_OFF, // Ctrl, Alt, Shift, Win, one character each: '-' off, 'a' armed, 'l' locked
  modAt: 0, // when a modifier was last tapped, for the lock's 300 ms
  keyboard: false, // the phone's keyboard is open
  more: false, // the ⋯ panel is open
  quick: false, // the Quick keys are open: never with the panel
  heldAway: false, // control was on when the page was hidden: held until the helper's control on (BACK_WAIT_MS)
  stopKey: '', // the grant is suspended for the stop key: 'stop_first' or 'nostop' (STOP_NOTES)
  outOfReach: false, // the grant is suspended with the reason secure: a state locked is then no lock
});

/** Every session field at its start value. */
const SESSION = Object.freeze({
  phase: 'idle', // 'idle' | 'asking' | 'linking' | 'up' | 'over'
  step: null, // asking: 'stream' | 'start' | 'reply'; linking: 'answer' | 'link'
  since: 0, // when the current step's wait began
  helper: null, // the helper's last state: 'live' | 'locked' | 'secure' | 'nosignal'
  desk: '', // with live, which of Windows' own screens shows: 'prompt' | 'lock' | 'signin', or ''
  awaitingFirst: false, // linked, and neither a frame nor a state other than live has come yet
  firstFrame: false, // a decoded frame has been shown in this session
  resuming: false, // back from hidden, no frame since
  hidden: false,
  linkedAt: 0, heardAt: 0, frameAt: 0, liveAt: 0, visibleAt: 0, pictureAt: 0,
  hiddenWall: 0, // the wall clock when the page was hidden
  end: null, // once over: { why, kind, words, detail, button, scan, wake }
  ...CONTROL,
  // Stage 2, the bond: "The view model and the page's files" in its design.
  bondStep: null, // during the bond's session: 'ask', 'code', 'confirm', 'saving'
  code: '', // the 6 digits, while the code card and the question are up
  // Stage 3, the page's one try of form 2: 'none', 'waiting' (a form 2 start is out and may fall
  // back to form 1, see fallBackDue), 'gone' (the fall back was decided)
  fallBack: 'none',
  // Stage 3, build step 2: the away session. `away` once the path reads direct or the helper asks
  // for the code; `codeDone` once the helper said the code or the pass was right. The code itself
  // is never kept here.
  away: false,
  codeDone: false,
  passTry: false, // a pass went, in place of the code, and its answer is waited for
  codeLock: 0, // the keypad is greyed until then: 2 s after a code went, or after a wrong answer
  wrongCode: false, // the last answer was a wrong code: "Wrong code." under the keypad
  // Part P2: the try of an automatic new session, 1 to TRIES (0: a session of a tap), and the
  // away mode the helper said is in force ('saver', 'normal', 'full'; '' before it said one).
  retry: 0,
  awayMode: '',
  // Unlock: hello said "lock":1; and where a tap on it is: 'idle', 'sent' (the answer is waited
  // for) or 'open' (the helper said yes, and its next state is waited for), since `unlockAt`.
  canUnlock: false,
  unlock: 'idle',
  unlockAt: 0,
  endLock: true, // the PC locks at the end of this away session, until the helper says it won't
  endLockUntil: null, // when the line that says so ends; null while its 6 s wait to be seen
  // This session began on a page that was hidden already, and it is not back yet. For the lock line
  // alone: `hidden` stays false then, since the driver says pause to the PC by it.
  unseen: false,
});

/** The kinds of a stored record: a stage 1 one, one scanned and not bonded yet, a bonded one. */
const RECORD_KINDS = ['old', 'needed', 'done'];

/**
 * A fresh model for a page that has just opened. `paired` says a pairing is stored, and `bond`
 * its record's kind: 'old', 'needed' or 'done' ('done' when it isn't said). A kind that is none
 * of the three is no record: the page is not paired. `bond` is kept beside the session's fields:
 * a close leaves it. It has a fourth value that no record has, 'fresh': a bond made in this
 * visit, with no tap since. It reads as 'done', and the next tap makes it 'done'.
 */
export function initialModel(paired, bond = 'done') {
  const known = RECORD_KINDS.includes(bond);
  return { paired: Boolean(paired) && known, bond: paired && known ? bond : 'done', ...SESSION, misses: 0 };
}

/**
 * Whether the session is a bond's own: one started with an unbonded record, from its tap until
 * it ends. 'fresh' in a session is that same session once its bond is kept: a tap makes 'fresh'
 * into 'done', so no other session has it.
 */
const bonding = (model) =>
  (model.bond === 'needed' || model.bond === 'fresh') &&
  (model.phase === 'asking' || model.phase === 'linking' || model.phase === 'up');

/**
 * Whether the record may ask for control at all: a bonded one, and no other. A stage 1 record
 * ('old') views with no Control (stage 2, "What changes for a pairing"), and an unbonded one
 * ('needed') has no picture to control. In a session 'fresh' is the bond's own, kept: no picture.
 */
const asksControl = (model) => model.bond === 'done';

/**
 * Whether Unlock is there: the PC locked (not a screen that asks for permission), a helper that
 * knows lock_open, a bonded record and Allow control ticked. Not while a grant stands: the helper
 * says locked for a screen it can't reach too, and refuses an Unlock beside a grant.
 */
const mayUnlock = (model) =>
  model.phase === 'up' && model.helper === 'locked' && model.canUnlock && model.can === 'yes' && model.allow &&
  asksControl(model) && model.control === 'off';

/** The seconds of the helper's bond_show: a whole number from 1 to 600, as parseCtl reads it. */
const isShowSeconds = (s) => Number.isInteger(s) && s >= 1 && s <= 600;
/** The code as the model keeps it: six digits, as text. */
const isCode = (code) => typeof code === 'string' && /^[0-9]{6}$/.test(code);

/**
 * The bond's events, in a bond's linked session and no other. See reduce.
 * bond_step { step, at, s } sets the step, in the steps' order only, and the time its wait
 * counts from (see bondExpired):
 *   'ask'     bond_ask went out, and again when bond_open went out, so each has its own wait.
 *             The first needs a helper that said it can do control and that the pairing is unbonded.
 *   'code'    the code card, after bond_show; `s` is that message's seconds. The code comes first,
 *             with bond_code.
 *   'confirm' the phone's question, after bond_key.
 *   'saving'  Yes, finish. The code has done its work and goes.
 * bond_code { code } sets the six digits, once, while the step is 'ask'.
 * bonded { at } says the bonded record is stored: the record's kind is 'fresh', and the step is
 * over. The session stays up until the driver closes it.
 */
function reduceBond(model, ev) {
  if (model.phase !== 'up' || model.bond !== 'needed') return model;
  const from = model.bondStep;
  if (ev.type === 'bond_code') {
    return from === 'ask' && model.code === '' && isCode(ev.code) ? { ...model, code: ev.code } : model;
  }
  if (ev.type === 'bonded') {
    return from === 'saving' ? { ...model, bond: 'fresh', bondStep: null, code: '', since: ev.at } : model;
  }
  switch (ev.step) {
    case 'ask': {
      const said = model.can === 'yes' && model.helper === 'unbonded';
      return from === 'ask' || (from === null && said) ? { ...model, bondStep: 'ask', since: ev.at } : model;
    }
    case 'code':
      if (from !== 'ask' || model.code === '' || !isShowSeconds(ev.s)) return model;
      // Set `s` seconds ahead: the wait for bond_key then runs out 5 s after the code window's time.
      return { ...model, bondStep: 'code', since: ev.at + ev.s * 1000 };
    case 'confirm':
      return from === 'code' ? { ...model, bondStep: 'confirm', since: ev.at } : model;
    case 'saving':
      return from === 'confirm' ? { ...model, bondStep: 'saving', code: '', since: ev.at } : model;
    default:
      return model;
  }
}

/**
 * Whether one of the bond's 5 s waits runs: bond_nonce or bond_show is waited for, or the
 * helper's ctl_state once the bond is kept.
 */
const shortBondWait = (model) =>
  model.phase === 'up' && (model.bond === 'fresh' || (model.bond === 'needed' && model.bondStep === 'ask'));

/** The bond's own endings at the phone's question. Any other ending there is bond_unfinished. */
const AT_QUESTION = ['bond_other', 'bond_unsaved', 'bond_unfinished'];

/** Something arrived from the PC. After a silence the "picture stopped" wait starts again. */
const heard = (model, at) => ({
  ...model, heardAt: at, pictureAt: at - model.heardAt >= QUIET_MS ? at : model.pictureAt,
});

/** A note of CTL_NOTES or CTL_WORDS as the model keeps it, set at `at`. */
const noteAt = (note, at) => ({ text: note.text, tone: note.tone, until: note.ms === null ? null : at + note.ms });

/** The note of a grant ended by a lock, when the screen that followed shows; null when neither does. */
function lockNote(desk) {
  if (desk === 'lock') return PIN_NOTE;
  return desk === 'signin' ? CTL_NOTES.locked : null;
}

/**
 * Control goes off: every control field back to its start but the mode, the typing switch and
 * what the helper said of itself (`can`, `allow`), and the note of `why` (a key of CTL_NOTES, or
 * null for none). So the modifiers turn off and the keyboard and the panel close. After a lock
 * the note waits for the unlock, or comes at once when the lock screen or the sign-in screen is in
 * the picture (full access, build step 3).
 */
function offWith(model, why, at) {
  const seen = why === 'locked' ? lockNote(model.desk) : null;
  const locked = why === 'locked' && seen === null;
  let ctlNote = why === null || locked ? null : noteAt(seen ?? CTL_NOTES[why], at);
  // The background's note has no end only while the page is hidden: on a page in front (control
  // that didn't come back, or an old helper's answer read after the return) it gets its 4 s.
  if (why === 'background' && !model.hidden) ctlNote = { ...ctlNote, until: at + NOTE_MS };
  return {
    ...model, ...CONTROL, can: model.can, allow: model.allow, mode: model.mode, typing: model.typing,
    lockedOut: locked, ctlNote,
  };
}

/** Control goes off, or its ask is refused, for the stop key: `why` is one of STOP_NOTES' words. */
const offForStop = (model, why, at) => ({ ...offWith(model, null, at), ctlNote: noteAt(STOP_NOTES[why], at) });

/** The model with the modifiers after `ev` (see modsAfter), or the same model when they don't change. */
function withMods(model, ev) {
  const next = modsAfter(model, ev);
  return next.mods === model.mods && next.modAt === model.modAt ? model : { ...model, ...next };
}

/**
 * The grant suspended. For the stop key (`stopKey`, full access, build step 3) the sentence is the
 * note line for as long as it lasts, and an ask with its grant in waits for the press at the PC:
 * its 5 s start again only when the wait is of another kind. Said to a page in front it is an
 * answer to the return, so the wait of a page that was away ends.
 */
function suspended(model, stopKey, at) {
  const next = { ...withMods(model, { type: 'off' }), epoch: 0, keyboard: false, more: false, quick: false, stopKey };
  if (stopKey !== '') {
    // "Asking the PC…" and "You're in control." would say other than the sentence: they go.
    const untrue = [CTL_WORDS.asking.text, CTL_WORDS.on.text].includes(model.ctlNote?.text);
    return { ...next, ctlNote: untrue ? null : model.ctlNote, heldAway: model.heldAway && model.hidden };
  }
  return model.stopKey !== '' && model.control === 'asking' ? { ...next, ctlSince: at } : next;
}

/** The model with `name` set to `value`, or the same model when it is so already. */
const setTo = (model, name, value) => (model[name] === value ? model : { ...model, [name]: value });

/** Control is on once the grant, the channel and an epoch are all in. */
function turnedOn(model, at) {
  if (model.control !== 'asking' || !model.granted || !model.inpOpen || model.epoch === 0) return model;
  return { ...model, control: 'on', ctlStep: null, ctlSince: 0, ctlNote: noteAt(CTL_WORDS.on, at) };
}

/**
 * An ask's wait stands still while the view isn't Live, and starts again from zero when it is
 * Live once more: the frame after Stalled or Resuming, or the state after a lock of the screen.
 */
function restartsWait(before, after, at) {
  if (after.control !== 'asking' || stage1View(before, at).name === 'live' || stage1View(after, at).name !== 'live') return after;
  return { ...after, ctlSince: at };
}

const isGrantNo = (g) => Number.isSafeInteger(g) && g >= 1;
const isEpoch = (e) => Number.isInteger(e) && e >= 1 && e <= 0xffff;

/** Stage 2's events: control, its channel, its notes. See reduce. */
function reduceControl(model, ev) {
  const { phase, control } = model;
  switch (ev.type) {
    case 'can':
      // `lock` true: the same hello said this helper knows lock_open.
      return phase === 'up' && (ev.can === 'yes' || ev.can === 'old') ? { ...model, can: ev.can, canUnlock: ev.lock === true } : model;
    case 'ctl_state':
      return phase === 'up' && typeof ev.allow === 'boolean' ? { ...model, allow: ev.allow } : model;
    case 'ctl_tap':
      // Only from off, on a Live picture. What the page already knows comes first.
      if (phase !== 'up' || control !== 'off' || stage1View(model, ev.at).name !== 'live') return model;
      if (model.can === 'old') return { ...model, ctlNote: noteAt(CTL_NOTES.old, ev.at) };
      if (model.can !== 'yes') return model; // No hello yet: nothing is known, nothing is asked.
      // Only a bonded record asks. A stage 1 record views and no more, whatever its link says of
      // itself: no honest helper offers it control, so what does answers in the PC's place.
      if (!asksControl(model)) return { ...model, ctlNote: noteAt(CTL_NOTES.unbonded, ev.at) };
      if (!model.allow) return { ...model, ctlNote: noteAt(CTL_NOTES.not_allowed, ev.at) };
      return { ...model, control: 'asking', ctlStep: 'grant', ctlSince: ev.at, ctlNote: noteAt(CTL_WORDS.asking, ev.at), lockedOut: false };
    case 'ctl_fresh':
      // The first ctl message after a gap: the ask's wait starts again from zero. So does a 5 s
      // wait of the bond (no ask runs in a bond's session).
      if (shortBondWait(model)) return { ...model, since: ev.at };
      return control === 'asking' ? { ...model, ctlSince: ev.at } : model;
    case 'ctl_granted':
      // Only to the ask being waited for: a grant after the page gave up changes nothing.
      if (control !== 'asking' || model.ctlStep !== 'grant' || !isGrantNo(ev.g)) return model;
      return turnedOn({ ...model, granted: true, grantNo: ev.g, ctlStep: 'channel', ctlSince: ev.at }, ev.at);
    case 'ctl_control': {
      // Only for the grant the page took.
      if (control === 'off' || model.grantNo === 0 || ev.g !== model.grantNo || typeof ev.on !== 'boolean') return model;
      if (ev.on) {
        // Held while the app is away: only the helper's answer to the return's resume brings
        // control back, so a page still hidden takes none.
        if (!isEpoch(ev.epoch) || model.hidden) return model;
        // A new epoch while one ran (the picture's size changed): the helper let go of every key,
        // so the locked modifiers turn off on the phone. The armed ones are not down at the PC.
        const fresh = model.epoch !== 0 && ev.epoch !== model.epoch ? withMods(model, { type: 'let_go', keys: MOD_KEYS }) : model;
        return turnedOn({ ...fresh, epoch: ev.epoch, heldAway: false, stopKey: '', outOfReach: false }, ev.at);
      }
      // Suspended, held until control on / back. The helper released everything: the modifiers
      // turn off, and the keyboard and the panel close.
      if (ev.keep === true) {
        return { ...suspended(model, isStopWhy(ev.why) ? ev.why : '', ev.at), outOfReach: ev.why === 'secure' };
      }
      if (isStopWhy(ev.why)) return offForStop(model, ev.why, ev.at);
      return offWith(model, whyOfControlOff(ev.why), ev.at);
    }
    case 'ctl_no':
      if (control === 'asking' && isStopWhy(ev.why)) return offForStop(model, ev.why, ev.at);
      if (control !== 'asking' || (ev.why !== null && !Object.hasOwn(CTL_NOTES, ev.why))) return model;
      return offWith(model, ev.why, ev.at);
    case 'inp_open':
      return control === 'off' ? model : turnedOn({ ...model, inpOpen: true }, ev.at);
    case 'inp_closed':
      if (control === 'off') return model;
      return control === 'on' ? offWith(model, 'channel', ev.at) : { ...model, inpOpen: false };
    case 'ctl_off':
      return control === 'off' || !Object.hasOwn(CTL_NOTES, ev.why) ? model : offWith(model, ev.why, ev.at);
    case 'inp_unanswered': {
      if (control === 'off' || typeof ev.on !== 'boolean') return model;
      if (ev.on) return { ...model, unanswered: true, ctlNote: noteAt(CTL_WORDS.waiting, 0) };
      // The first answer ends the waiting note, and no other.
      const waiting = model.ctlNote?.text === CTL_WORDS.waiting.text;
      return { ...model, unanswered: false, ctlNote: waiting ? null : model.ctlNote };
    }
    case 'ctl_blocked':
      if (control === 'off') return model;
      return { ...model, blockedUntil: ev.at + CTL_WORDS.admin.ms, ctlNote: noteAt(CTL_WORDS.admin, ev.at) };
    case 'ctl_note': {
      const lasts = ev.ms === null || (Number.isFinite(ev.ms) && ev.ms > 0);
      if (phase !== 'up' || typeof ev.text !== 'string' || ev.text === '' || !lasts) return model;
      // None of the driver's own notes is plain information.
      return { ...model, ctlNote: noteAt({ text: ev.text, ms: ev.ms, tone: 'warn' }, ev.at) };
    }
    case 'note_over': {
      const until = model.ctlNote?.until ?? null;
      return until !== null && ev.at >= until ? { ...model, ctlNote: null } : model;
    }
    case 'lock_failed':
      // The PC did not lock: said at once, and no unlock note is waited for, as no lock came.
      return phase === 'up' ? { ...model, lockedOut: false, ctlNote: noteAt(NOT_LOCKED_NOTE, ev.at) } : model;
    case 'lead':
      return control === 'off' ? model : { ...model, leadAt: ev.at };
    case 'mode':
      if (phase !== 'up' || (ev.mode !== 'pad' && ev.mode !== 'touch')) return model;
      return { ...model, mode: ev.mode, ctlNote: noteAt(CTL_WORDS[ev.mode], ev.at) };
    case 'typing':
      // The ⋯ panel's switch. The design has no note for it.
      // On Windows' own screens there is no Compose: its line would keep what is typed.
      if (phase !== 'up' || model.desk !== '' || (ev.typing !== 'live' && ev.typing !== 'compose')) return model;
      return setTo(model, 'typing', ev.typing);
    case 'keyboard':
    case 'more':
    case 'quick': {
      // They open only while control is on, held too: their buttons are in the dock and the key row.
      if (typeof ev.open !== 'boolean' || (ev.open && control !== 'on')) return model;
      const next = setTo(model, ev.type, ev.open);
      // The panel and the Quick keys lie in the same place: opening one shuts the other.
      if (!ev.open || ev.type === 'keyboard') return next;
      return setTo(next, ev.type === 'more' ? 'quick' : 'more', false);
    }
    case 'mod': {
      // Only while input is taken, so the phone never shows a lock the PC didn't get. Held, a tap
      // that turns one off is taken: letting go is never refused, so a locked key can go up.
      const tapped = withMods(model, { type: 'tap', m: ev.m, at: ev.at });
      if (accepts(model, ev.at)) return tapped;
      const i = MOD_KEYS.indexOf(ev.m);
      const off = i >= 0 && model.mods[i] !== '-' && tapped.mods[i] === '-';
      return off && controlOf(model, ev.at) === 'held' ? tapped : model;
    }
    case 'mods_used':
      return withMods(model, { type: 'used' });
    case 'mods_let_go':
      // The build's own: the sender let go of keys the helper let go of itself.
      return withMods(model, { type: 'let_go', keys: ev.keys });
    case 'back': {
      const closes = backOf(model);
      if (closes === 'quick') return { ...model, quick: false };
      if (closes === 'more') return { ...model, more: false };
      return closes === 'control' ? offWith(model, 'tap', ev.at) : model;
    }
    default:
      return model;
  }
}

/** A linked away session with the code right. */
const pastCode = (model) => model.phase === 'up' && model.away && model.codeDone;

/** Whether this away session won't end with a lock: the line for its 6 s, and the padlock all along. */
const staysOpen = (model) => pastCode(model) && !model.endLock;

/**
 * When the lock line that starts at `at` ends. null when there is nothing to say, and on a hidden
 * page: there the 6 s start once it is seen (`visible`, or `seen` in a session that began hidden).
 */
const lockLineEnd = (model, at) => (staysOpen(model) && !model.hidden && !model.unseen ? at + END_LOCK_MS : null);

/** The note line with a no to Unlock gone from it. */
const withoutUnlockNo = (note) => (Object.values(UNLOCK_NOTES).some((no) => no.text === note?.text) ? null : note);

/**
 * Unlock's events:
 *   unlock_sent { at }     the tap: taken only where the button is there and nothing is waited for.
 *   unlock_ok              the helper opened the lock. Its next state brings the picture and ends the wait.
 *   unlock_no { why, at }  it did not: the note of `why` (see whyOfUnlockNo), and the button is free.
 *   unlock_over { at }     free again once UNLOCK_WAIT_MS have gone since the tap.
 * An answer with no tap waiting for one changes nothing.
 */
function reduceUnlock(model, ev) {
  switch (ev.type) {
    case 'unlock_sent':
      if (!mayUnlock(model) || model.unlock !== 'idle') return model;
      return { ...model, unlock: 'sent', unlockAt: ev.at, ctlNote: withoutUnlockNo(model.ctlNote) };
    case 'unlock_ok':
      return model.unlock === 'sent' ? { ...model, unlock: 'open' } : model;
    case 'unlock_no':
      if (model.unlock !== 'sent' || !Object.hasOwn(UNLOCK_NOTES, ev.why)) return model;
      return { ...model, unlock: 'idle', ctlNote: noteAt(UNLOCK_NOTES[ev.why], ev.at) };
    default:
      return model.unlock !== 'idle' && ev.at - model.unlockAt >= UNLOCK_WAIT_MS ? { ...model, unlock: 'idle' } : model;
  }
}

/**
 * Events: paired, asked, stream_open, start_sent (with fallBack), fell_back (stage 3, with sent),
 * no, offer, answer_sent, linked, state, frame,
 * heard, hidden, visible, seen (the page back in a session that began hidden, see `unseen`), end,
 * close; and stage 2's: can, ctl_state, ctl_tap, ctl_fresh,
 * ctl_granted, ctl_control, ctl_no, inp_open, inp_closed, ctl_off, inp_unanswered, ctl_blocked,
 * ctl_note, note_over, lead, mode, back, typing, keyboard, more, quick, mod, mods_used and mods_let_go
 * { keys } (the build's own: the sender let go of keys the helper let go of, so those locked turn
 * off); full access's lock_failed (the PC did not lock after Lock PC); the bond's:
 * bond_step, bond_code and bonded (see reduceBond); Unlock's: unlock_sent, unlock_ok, unlock_no
 * and unlock_over (see reduceUnlock); and end_lock { on, at }. paired takes the record's kind as `kind`.
 * Returns a new model and never writes to the one it is given. An event that doesn't fit the
 * phase, or that the reducer doesn't know, changes nothing: the same model comes back. So does
 * one whose `at` a wait would count from and is no number: taken, it would switch that wait off.
 */
export function reduce(model, ev) {
  const { phase, step } = model;
  const inSession = phase === 'asking' || phase === 'linking' || phase === 'up';
  if (TIMED.includes(ev?.type) && !Number.isFinite(ev.at)) return model;
  switch (ev?.type) {
    case 'paired': {
      // A new record, of the kind the driver read from it; 'done' when none is said. A kind that
      // is none of the three doesn't fit.
      const kind = ev.kind === undefined ? 'done' : ev.kind;
      return RECORD_KINDS.includes(kind) ? initialModel(true, kind) : model;
    }
    case 'asked':
      // A fresh session. Only the count of unanswered starts is carried over, and the record's
      // kind: with an unbonded record the session is the bond's. A bond made in this visit is no
      // longer news.
      if (!model.paired || (phase !== 'idle' && phase !== 'over')) return model;
      {
        // Stage 3, Part P2: an automatic try has its number, and may wait for its turn (see go).
        const retry = isTry(ev.retry) ? ev.retry : 0;
        return {
          ...model, ...SESSION, bond: model.bond === 'fresh' ? 'done' : model.bond, phase: 'asking',
          step: retry > 0 && ev.wait === true ? 'wait' : 'stream', since: ev.at, retry,
          unseen: ev.unseen === true,
        };
      }
    case 'go':
      // The try's turn came: its stream opens now, and the stream's wait counts from here.
      return phase === 'asking' && step === 'wait' ? { ...model, step: 'stream', since: ev.at } : model;
    case 'stream_open':
      // No page wait runs while the start is being published.
      return phase === 'asking' && step === 'stream' ? { ...model, step: 'start' } : model;
    case 'start_sent':
      // With fallBack true the start was form 2, and it may fall back to form 1 (stage 3).
      if (phase !== 'asking' || step !== 'start') return model;
      return { ...model, step: 'reply', since: ev.at, fallBack: ev.fallBack === true ? 'waiting' : 'none' };
    case 'fell_back':
      // Stage 3: the fall back was decided. With `sent` it went, and the wait for the reply starts
      // again from it; without (the day's count refused it) the first wait runs on.
      if (phase !== 'asking' || step !== 'reply' || model.fallBack !== 'waiting') return model;
      return { ...model, fallBack: 'gone', since: ev.sent === true ? ev.at : model.since };
    case 'no':
      if (phase !== 'asking' || step !== 'reply') return model;
      return reduce({ ...model, misses: 0 }, { type: 'end', why: whyOfNo(ev.r) });
    case 'offer':
      return phase === 'asking' && step === 'reply' ? { ...model, phase: 'linking', step: 'answer', misses: 0 } : model;
    case 'answer_sent':
      return phase === 'linking' && step === 'answer' ? { ...model, step: 'link', since: ev.at } : model;
    case 'linked':
      // The helper can link before the page's own publish of the answer returns, so either step will do.
      if (phase !== 'linking') return model;
      return {
        ...model, phase: 'up', step: null, awaitingFirst: true,
        linkedAt: ev.at, heardAt: ev.at, visibleAt: ev.at, pictureAt: ev.at,
      };
    case 'state': {
      if (ev.s === 'code') return codeAsked(model, ev.at);
      if (phase !== 'up' || !HELPER_STATES.includes(ev.s)) return model;
      // Which of Windows' own screens shows (full access, build step 3). Helpers 0.2.0 and 0.3.0
      // never say it, and then everything here is as it was.
      const desk = deskOf(ev.s, ev.d);
      const changed = ev.s !== model.helper || desk !== model.desk;
      // The notes that last until the next change of the PC's state or screen.
      const lasting = changed && [NOT_LOCKED_NOTE.text, PIN_NOTE.text, NO_UNLOCK_NOTE.text].includes(model.ctlNote?.text);
      // The stop key's sentence is about the screen it came on. It can come before the state that
      // first names that screen: that state keeps it.
      const named = model.desk === '' && desk !== '';
      const over = lasting || (changed && !named && isStopText(model.ctlNote?.text));
      // Another screen: a modifier armed or locked for the one before would make a shortcut of the
      // first character typed here.
      const next = {
        ...(desk === model.desk ? model : withMods(model, { type: 'off' })),
        ctlNote: over ? null : model.ctlNote,
        helper: ev.s,
        desk,
        awaitingFirst: model.awaitingFirst && ev.s === 'live',
        liveAt: ev.s === 'live' && model.helper !== 'live' ? ev.at : model.liveAt,
        // The PC is locked no more, or shows its lock screen: a tap on Unlock has nothing to wait for.
        unlock: ev.s === 'locked' ? model.unlock : 'idle',
      };
      // A stage 1 record can't finish a pairing: its 10 minutes are long over (stage 2, "What
      // changes for a pairing"). The session ends, and the record is forgotten.
      if (ev.s === 'unbonded' && model.bond === 'old') return reduce(next, { type: 'end', why: 'pairing_over' });
      // The PC locked ends control; its note waits for the unlock. (A permission prompt or no
      // signal only suspends the grant: the helper says so with control off, keep true.) Under full
      // access the helper also says locked for a screen it can't reach, right after it suspended
      // the grant with the reason secure: that grant is held, and comes back with the screen. If
      // the PC does lock, every helper since 0.2.0 ends a suspended grant too, with control off
      // locked, keep false, so that word ends it here.
      if (ev.s === 'locked' && model.control !== 'off' && !model.outOfReach) return offWith(next, 'locked', ev.at);
      // The lock screen and the sign-in screen end control that is on, as a lock does, whichever of
      // the state and the helper's control off comes first. An ask is left to the helper, which
      // may take it there.
      if (changed && lockNote(desk) !== null && model.control === 'on') return offWith(next, 'locked', ev.at);
      // The unlock, or the lock screen itself. A prompt is neither: a lock can read as one first.
      if (ev.s === 'live' && desk !== 'prompt' && model.lockedOut) {
        return { ...next, lockedOut: false, ctlNote: noteAt(lockNote(desk) ?? CTL_NOTES.locked, ev.at) };
      }
      // The lock screen that a tap on Unlock brought says what to do next, also when no grant of
      // this session ended with the lock (the PC was locked before the phone linked).
      if (desk === 'lock' && model.unlock !== 'idle') return { ...next, ctlNote: noteAt(PIN_NOTE, ev.at) };
      return restartsWait(model, next, ev.at);
    }
    case 'frame':
      if (phase !== 'up') return model;
      return restartsWait(model, heard({ ...model, firstFrame: true, awaitingFirst: false, resuming: false, frameAt: ev.at }, ev.at), ev.at);
    case 'heard':
      return phase === 'up' ? heard(model, ev.at) : model;
    case 'hidden': {
      // Hidden twice keeps the first time: the time away counts from there.
      if (!inSession || model.hidden) return model;
      // Only time in sight counts for the lock line's 6 s: not over by `at`, they start again at the
      // return, all 6. Over, their end stays, and nothing starts again.
      const lineOver = model.endLockUntil !== null && ev.at >= model.endLockUntil;
      const next = { ...model, hidden: true, hiddenWall: ev.wall, endLockUntil: lineOver ? model.endLockUntil : null };
      // Control that is on is held (full access, build step 1, "The rules for H"): the driver lets
      // go and says pause, and the helper keeps the grant. As at a suspension the modifiers turn
      // off and the keyboard, the panel and the Quick keys close, and there is no note.
      if (model.control === 'on') {
        return { ...withMods(next, { type: 'off' }), epoch: 0, keyboard: false, more: false, quick: false, heldAway: true };
      }
      // An ask ends: its note has no end until the page is seen again.
      return model.control === 'off' ? next : offWith(next, 'background', null);
    }
    case 'visible': {
      if (!inSession || !model.hidden) return model;
      if (phase !== 'up') return { ...model, hidden: false };
      // The silence and "picture stopped" clocks start again on the return, and the note of
      // control ended in the background gets its time.
      const away = model.ctlNote?.text === CTL_NOTES.background.text && model.ctlNote.until === null;
      return {
        ...model, hidden: false, resuming: model.firstFrame,
        visibleAt: ev.at, heardAt: ev.at, pictureAt: ev.at,
        ctlNote: away ? { ...model.ctlNote, until: ev.at + NOTE_MS } : model.ctlNote,
        // The lock line's 6 s, when they waited for the page to be seen, or were cut short.
        endLockUntil: model.endLockUntil ?? lockLineEnd({ ...model, hidden: false }, ev.at),
      };
    }
    case 'seen': {
      // The page is back, in a session that began while it was hidden: only the lock line waited.
      if (!inSession || !model.unseen) return model;
      const next = { ...model, unseen: false };
      return { ...next, endLockUntil: model.endLockUntil ?? lockLineEnd(next, ev.at) };
    }
    case 'end': {
      if (!inSession || !Object.hasOwn(OUTCOMES, ev.why)) return model;
      // At the phone's question the unbonded record is gone already (it went at bond_key), and
      // no new one is kept. So however the session ends there, the phone is left unpaired.
      const asked = model.bondStep === 'confirm' || model.bondStep === 'saving';
      const why = asked && !AT_QUESTION.includes(ev.why) ? 'bond_unfinished' : ev.why;
      const misses = model.misses + (why === 'reply' ? 1 : 0);
      const { forgets, ...found } = cardOf(why, model.bond);
      // Stage 3, Part P2: the last try of a chain that found no way back offers View again.
      const card = ev.again === true ? { ...found, button: 'again' } : found;
      // A stage 1 record offers Scan code at the first start with no answer: its helper may
      // have been updated, and then only a new scan pairs.
      const scan = forgets || (why === 'reply' && (misses >= 2 || model.bond === 'old'));
      // Control goes back with the session: the card is stage 1's. So do the bond's step and code.
      return { ...model, ...CONTROL, phase: 'over', step: null, desk: '', bondStep: null, code: '', misses, end: { why, ...card, scan } };
    }
    case 'link_report': {
      // Chrome's account of a link that never came up joins that card's hint, once. Stage 3: the
      // away link cards have no hint, and the report is their detail.
      const { end } = model;
      if (phase !== 'over' || !LINK_WHYS.includes(end?.why) || end.detail !== OUTCOMES[end.why].detail) return model;
      if (typeof ev.text !== 'string' || ev.text === '') return model;
      return { ...model, end: { ...end, detail: end.detail === '' ? ev.text : `${end.detail} ${ev.text}` } };
    }
    case 'path':
      // Stage 3: the helper's word for the path. Direct makes the session an away one.
      return phase === 'up' && ev.k === 'direct' && !model.away ? { ...model, away: true } : model;
    case 'code_sent':
    case 'code_no':
    case 'code_ok':
    case 'pass_sent':
      return reduceCode(model, ev);
    case 'away_mode':
      // The helper's word for the mode in force, in an away session only.
      if (phase !== 'up' || !model.away || !AWAY_MODES.includes(ev.m)) return model;
      return setTo(model, 'awayMode', ev.m);
    case 'end_lock': {
      // Whether the PC locks at the end, in an away session after the code only. The same word
      // again changes nothing, so it doesn't start the line's 6 s again.
      if (!pastCode(model) || typeof ev.on !== 'boolean' || ev.on === model.endLock) return model;
      const next = { ...model, endLock: ev.on };
      return { ...next, endLockUntil: lockLineEnd(next, ev.at) };
    }
    case 'close':
      // Back to Ready. The session's fields go back to their start values with it.
      return phase === 'idle' ? model : { ...model, ...SESSION };
    case 'bond_step':
    case 'bond_code':
    case 'bonded':
      return reduceBond(model, ev);
    case 'unlock_sent':
    case 'unlock_ok':
    case 'unlock_no':
    case 'unlock_over':
      return reduceUnlock(model, ev);
    default:
      return typeof ev?.type === 'string' ? reduceControl(model, ev) : model;
  }
}

// ---- Stage 3, build step 2: the away code -------------------------------------------
// Part P1 of its plan. The helper asks with state code; the page's keypad sends six digits, or
// the page gives a pass back in their place; the helper answers code with ok false, or ok true.

/** After a code went, and after a wrong answer, the keypad is greyed this long. */
export const CODE_GAP_MS = 2_000;
/** Under the keypad after a wrong code. */
export const WRONG_CODE = 'Wrong code.';
/** The note after a right code (the wrong codes tried and the last away session) stays this long. */
export const AWAY_NOTE_MS = 10_000;

/** The keypad is up: an away session, the helper waiting for the code, and nothing sent in its place. */
const atKeypad = (model) => model.phase === 'up' && model.away && model.helper === 'code' && !model.codeDone;

/**
 * state code: an away session waits for the code. Only a bonded record's session: a bond's own,
 * and a stage 1 record's, never get one. Control ends with no note, Allow control is unknown
 * again (the helper says ctl_state only after the code), and no picture wait runs until the code
 * was right.
 */
function codeAsked(model, at) {
  if (model.phase !== 'up' || model.bond !== 'done') return model;
  const next = model.control === 'off' ? model : offWith(withMods(model, { type: 'off' }), null, at);
  return { ...next, allow: false, helper: 'code', desk: '', away: true, codeDone: false, awaitingFirst: false, unlock: 'idle' };
}

/**
 * The code's events, while the keypad is up (see atKeypad):
 *   code_sent { at }  the keypad's six digits went; taken only when the keypad is not greyed.
 *   pass_sent { at }  a pass went in place of the code: "Reconnecting…" until the answer.
 *   code_no { at }    a wrong code, or a pass the helper did not take: the keypad, greyed for
 *                     CODE_GAP_MS, with "Wrong code." after a code.
 *   code_ok { at, note } the code or the pass was right: the first picture is waited for as
 *                     after a link. `note`, when there is one, is the note line for AWAY_NOTE_MS.
 */
function reduceCode(model, ev) {
  if (!atKeypad(model)) return model;
  const { at } = ev;
  switch (ev.type) {
    case 'code_sent':
      if (model.passTry || at < model.codeLock) return model;
      return { ...model, codeLock: at + CODE_GAP_MS, wrongCode: false };
    case 'pass_sent':
      return model.passTry ? model : { ...model, passTry: true };
    case 'code_no':
      return { ...model, passTry: false, wrongCode: !model.passTry, codeLock: at + CODE_GAP_MS };
    default: {
      const said = typeof ev.note === 'string' && ev.note !== '';
      const next = {
        ...model, codeDone: true, passTry: false, wrongCode: false, codeLock: 0,
        awaitingFirst: true, linkedAt: at, pictureAt: at,
        ctlNote: said ? noteAt({ text: ev.note, ms: AWAY_NOTE_MS, tone: 'warn' }, at) : model.ctlNote,
      };
      // Asked for the code twice in one session, the PC may have said before that it won't lock.
      return { ...next, endLockUntil: lockLineEnd(next, at) };
    }
  }
}

// ---- Stage 3, build step 2, Part P2: the new session by itself, the modes, the data, "Still there?" ----

/** "Still there?": asked after this long with no real touch, in an away session after the code. */
export const STILL_ASK_MS = 600_000;
/** With no answer this long after the question, the page ends the session (bye idle). */
export const STILL_END_MS = 60_000;
/** The page tells the helper of a real touch once in this long at most. */
export const TOUCH_EVERY_MS = 5_000;
/** The link silent this long while the phone is online: the page starts a new session by itself. */
export const QUIET_RETRY_MS = 5_000;
/** How many automatic tries, and how far apart they start: three in about a minute. */
export const TRIES = 3;
export const TRY_EVERY_MS = 20_000;
/** At this many megabytes in a session on mobile data, the page says so once. */
export const MOBILE_NOTE_MB = 500;
export const STILL_THERE = 'Still there?';
export const FULL_ASK = 'Full quality can use up to 18 GB an hour on mobile data.';
/** The away modes, as the wire says them (screen-logic.js has the same list). */
const AWAY_MODES = ['saver', 'normal', 'full'];

const isTry = (n) => Number.isInteger(n) && n >= 1 && n <= TRIES;

/** The endings an automatic try goes on after: the link, the message service and no internet. */
const RETRIED = ['stream', 'publish', 'reply', 'link', 'link_away', 'link_unticked', 'first', 'silence', 'picture', 'offline'];
/** Whether an automatic new session tries again after an ending of this why. */
export const retries = (why) => RETRIED.includes(why);

/** The note at MOBILE_NOTE_MB on mobile data. */
export const mobileNote = (mb) => `This session has used ${mb} MB of mobile data.`;

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const two = (n) => String(n).padStart(2, '0');
const plural = (n, one) => `${n} ${one}${n === 1 ? '' : 's'}`;

/** How long a session lasted, from its seconds: "under a minute", "12 minutes", "2 hours 1 minute". */
function lengthText(s) {
  const minutes = Math.floor(s / 60);
  if (minutes < 1) return 'under a minute';
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  if (hours === 0) return plural(minutes, 'minute');
  return rest === 0 ? plural(hours, 'hour') : `${plural(hours, 'hour')} ${plural(rest, 'minute')}`;
}

/** The wrong codes tried since the last right one, as a sentence; '' for none. */
export const wrongCodesText = (wrong) =>
  wrong === 1 ? '1 wrong code was tried since you last connected.'
    : wrong > 1 ? `${wrong} wrong codes were tried since you last connected.` : '';

/**
 * The last away session, from the right code's at (unix seconds, 0 for none), s (its length in
 * seconds) and ctl (it had control). The time is the phone's own: day, month, hour and minute.
 */
export function lastAwayText({ at, s, ctl }) {
  if (at === 0) return 'No away session before this one.';
  const d = new Date(at * 1000);
  const when = `${d.getDate()} ${MONTHS[d.getMonth()]}, ${two(d.getHours())}:${two(d.getMinutes())}`;
  return `Last away session: ${when}, ${lengthText(s)}, ${ctl ? 'with control' : 'view only'}.`;
}

/** The note after a right code: the wrong codes tried, if any, then the last away session. */
export const codeRightNote = (code) => [wrongCodesText(code.wrong), lastAwayText(code)].filter(Boolean).join(' ');

// ---- Stage 2: what control is now ----------------------------------------------------

/** "The page's waits" under "Control on and off": each step of an ask has this long. */
export const CTL_WAIT_MS = 5_000;
/** ctl is fresh while something arrived on it this recently; the helper's stats come once a second. */
export const CTL_FRESH_MS = 2_000;

/**
 * 'off', 'asking', 'on' or 'held'. Held: control is on, but input isn't taken right now, because
 * the view isn't Live (Stalled, Resuming, a lock of the screen), the grant is suspended (epoch 0),
 * or the PC doesn't answer on inp (`unanswered`).
 */
export function controlOf(model, now) {
  if (model.control !== 'on') return model.control;
  const held = model.epoch === 0 || model.unanswered || stage1View(model, now).name !== 'live';
  return held ? 'held' : 'on';
}

/** Whether the page takes input now: only while control is on and not held. */
export const accepts = (model, now) => controlOf(model, now) === 'on';

/**
 * Back from the background with control held, the page waits this long for the helper's control
 * on (full access, build step 1; the 3 s are the plan's reading). An old helper ended the grant at
 * pause and says so; a new one that doesn't turn control on again in time leaves it held.
 */
export const BACK_WAIT_MS = 3_000;

/**
 * Whether that wait has run out: control held since the page was hidden, the page in front again
 * and BACK_WAIT_MS gone since the return with no control on. The driver then drops control with
 * the background's note and ctl_end, and the page is in view only.
 */
export function heldExpired(model, now) {
  if (model.phase !== 'up' || model.control !== 'on' || !model.heldAway || model.hidden || model.epoch !== 0) return false;
  return now - model.visibleAt >= BACK_WAIT_MS;
}

/**
 * The why of an ask's wait that ran out, or null: 'no_answer' (no grant and no ctl_no) or
 * 'no_channel' (no control on and inp, after the grant). A wait counts only while the view is
 * Live and ctl is fresh (`ctlFresh`); it starts again from zero after either (ctl_fresh, and the
 * frame or state that makes the view Live again). It never ends the session: the driver sends
 * ctl_off with it. None runs while the grant waits for the stop key (full access, build step 3):
 * that takes a press at the PC, and a tap on Control gives the ask up.
 */
export function controlExpired(model, now, ctlFresh) {
  if (model.control !== 'asking' || model.stopKey !== '' || ctlFresh !== true || stage1View(model, now).name !== 'live') return null;
  if (now - model.ctlSince < CTL_WAIT_MS) return null;
  return model.ctlStep === 'grant' ? 'no_answer' : 'no_channel';
}

/** "The page's waits during the bond": each of its short waits has this long, */
export const BOND_WAIT_MS = 5_000;
/** and the owner this long to answer the phone's question. */
export const BOND_ANSWER_MS = 60_000;

/**
 * What a bond's wait that ran out asks for, or null. The driver's tick asks it beside expired.
 *   'bond_again'   5 s with no bond_nonce after bond_ask, or no bond_show after bond_open
 *   'bond_unsaved' the helper's seconds at the code window and 5 more, with no bond_key
 *   'bond_other'   60 s at the phone's question with no answer
 *   'close'        5 s with no ctl_state once the bond is kept. No ending, and no key of
 *                  OUTCOMES: the phone is paired, and the driver closes the session as stage 1's
 *                  close does.
 * The three 5 s waits count only while ctl is fresh (`ctlFresh`), and start again from zero
 * after a gap (ctl_fresh), as an ask's do. The two long ones run on the page's clock. A hidden
 * page ends nothing by its clock, as in expired: the return decides.
 */
export function bondExpired(model, now, ctlFresh) {
  if (model.phase !== 'up' || model.hidden) return null;
  const waited = now - model.since;
  if (shortBondWait(model)) {
    if (ctlFresh !== true || waited < BOND_WAIT_MS) return null;
    return model.bond === 'fresh' ? 'close' : 'bond_again';
  }
  if (model.bond !== 'needed') return null;
  // At 'code', `since` is the end of the helper's seconds (see reduceBond).
  if (model.bondStep === 'code') return waited >= BOND_WAIT_MS ? 'bond_unsaved' : null;
  if (model.bondStep === 'confirm') return waited >= BOND_ANSWER_MS ? 'bond_other' : null;
  return null;
}

/**
 * What Back closes next: 'quick' (the Quick keys), then 'more' (the ⋯ panel), then 'control'
 * (control off, or the ask given up), or null (stage 1's Back).
 */
export function backOf(model) {
  if (model.control === 'off') return null;
  if (model.quick) return 'quick';
  return model.more ? 'more' : 'control';
}

/** "The pointer": the phone leads this long after a finger last moved the pointer. */
export const LEAD_MS = 300;

/**
 * Whether the phone's pointer leads: control is on (held included), and a finger moved the
 * pointer in the last LEAD_MS, or the phone holds a button (`holding`). While it leads, the page
 * draws its own aim and takes no place from fast; otherwise the PC's place wins.
 */
export function leads(model, now, holding) {
  if (model.control !== 'on') return false;
  return holding === true || (model.leadAt > 0 && now - model.leadAt < LEAD_MS);
}

// ---- What the page shows ----------------------------------------------------

const view = (name, text, more = {}) => ({
  name, text, detail: '', button: null, scan: false, wake: false, picture: false, dim: false, close: false, ...more,
});

/** Live on the PC's side (or not said yet), seen on the phone's, and no frame for STALL_MS. */
const stalled = (model, now) =>
  !model.hidden &&
  (model.helper === 'live' || model.helper === null) &&
  now - Math.max(model.frameAt, model.liveAt, model.visibleAt) >= STALL_MS;

const RECONNECTING = 'Reconnecting…';
/** Stage 3, Part P2: an automatic try says Reconnecting… where a tap's session says Asking the PC… or Linking…. */
const askingText = (model) => (model.retry > 0 ? RECONNECTING : 'Asking the PC…');
const linkingText = (model) => (model.retry > 0 ? RECONNECTING : 'Linking…');

/** A linked session: the first of these that applies wins. */
function upView(model, now) {
  const { helper } = model;
  // Stage 3: the keypad while the helper waits for the code; "Reconnecting…" while a pass is
  // tried in its place; and once the code was right, Linking… until the helper's new state.
  if (atKeypad(model)) return model.passTry ? view('linking', RECONNECTING, { close: true }) : view('code', '', { close: true });
  if (helper === 'code') return view('linking', linkingText(model), { close: true });
  if (helper === 'locked') return view('locked', 'The PC is locked', { close: true });
  if (helper === 'secure') return view('locked', 'Windows is asking for permission at the PC', { close: true });
  if (helper === 'nosignal') return view('nosignal', 'No picture from the PC right now.', { close: true });
  if (!model.firstFrame) return view('linking', linkingText(model), { close: true });
  if (model.resuming) return view('resuming', 'Resuming…', { picture: true, dim: true, close: true });
  if (stalled(model, now)) return view('stalled', RECONNECTING, { picture: true, dim: true, close: true });
  return view('live', '', { picture: true, close: true });
}

/**
 * Stage 2's fields of the view at their plain values: control off, the Pad, no frame, no dock, no
 * key row, Live typing, no modifier, the ⋯ panel, the Quick keys and the keyboard closed, the Control tool greyed
 * and no note; full access's: none of Windows' own screens and no label; and the bond's: no code
 * and no step. screen-ui.js routes the stage's fingers by
 * `control` and `mode`, and draws the rest.
 */
export const CTL_PLAIN = Object.freeze({
  control: 'off', mode: 'pad', frame: 'none', dock: false, keys: false, typing: 'live', mods: MODS_OFF, more: false,
  quick: false, keyboard: false, canAsk: false, ctlNote: '', ctlTone: '', desk: '', deskLabel: '', code: '', bondStep: '',
  keypad: '', keypadNote: '', awayMode: '', unlock: '', endLockNote: '', endLockMark: false,
});

/** Ready's detail under Finish pairing: "Labels on the phone" in the stage 2 design. */
const READY_FINISH = 'One more step at the PC: compare a 6-digit code.';
/** Ready's detail right after a bond, until the next tap. */
const READY_FRESH = 'Pairing is finished.';

/**
 * The 'pairing' view, for the whole of a bond's session: a card, upright, with no picture and no
 * close button of stage 1's. Its words follow the step ("Finishing a pairing" in the stage 2
 * design). A bond that is kept shows as saving until the driver closes the session.
 */
function pairingView(model) {
  const step = model.bond === 'fresh' ? 'saving' : model.bondStep;
  if (step === 'code') {
    return view('pairing', 'Check this code at the PC', { detail: 'If the PC shows the same code, click Matches there.' });
  }
  if (step === 'confirm') {
    // The code in two groups of three, as the card and the PC's window show it.
    const shown = `${model.code.slice(0, 3)} ${model.code.slice(3)}`;
    return view('pairing', `Did the PC show ${shown}, and did you click Matches there?`);
  }
  return view('pairing', step === 'saving' ? 'Saving…' : 'Finishing pairing…');
}

const NO_NOTE = Object.freeze({ text: '', tone: '' });

/** The note line at `now`, { text, tone }: the note while it lasts, else the stop key's sentence, else nothing. */
function noteNow({ ctlNote, stopKey }, now) {
  if (ctlNote && (ctlNote.until === null || now < ctlNote.until)) return ctlNote;
  return stopKey === '' ? NO_NOTE : STOP_NOTES[stopKey];
}

/**
 * What the page shows right now: { name, text, detail, button, scan, wake, picture, dim, close },
 * and stage 2's fields (CTL_PLAIN's names). name is 'unpaired', 'ready', 'asking', 'linking',
 * 'live', 'stalled', 'locked', 'nosignal', 'resuming', 'ended' or 'error'. button is the main
 * button: 'view', 'finish' (Finish pairing, with an unbonded record), 'again', 'try', 'scan' or
 * null. scan adds a Scan code button beside the main
 * one, wake a link back to the wake screen. picture says the video is seen, dim that it is
 * dimmed, close that the close button is there. control is 'off', 'asking', 'on' or 'held', and
 * mode 'pad' or 'touch'. frame is 'none', 'on' (amber) or 'held' (grey); dock says the dock is
 * there, with control on or held, and then stage 1's close button isn't: the ✕ beside the lit
 * Control chip stands in for it. keys says the key row can be there, with the dock (the page shows
 * it only while the keyboard or the panel is open). typing is 'live' or 'compose'; mods the
 * modifiers, as the model keeps them; more, quick and keyboard say the ⋯ panel, the Quick keys and
 * the phone's keyboard are open.
 * canAsk says the Control tool is live and not greyed: on a Live picture, while asking, or from
 * off with a helper that can and Allow control ticked. ctlNote is the note line's text: the note
 * while it lasts, else the sentence of a grant that waits for the stop key. ctlTone is its light:
 * 'info', 'warn', or '' with no note.
 * desk is 'prompt', 'lock' or 'signin' while one of Windows' own screens shows, else '': there the
 * typing box is the password box and typing is always 'live'. deskLabel is its label, '' while no
 * picture is seen.
 * The bond adds a name, 'pairing': the card of a bond's session, from the Finish pairing tap to
 * its end, whatever the link's state. bondStep is its step, '' (the session is starting), 'ask',
 * 'code', 'confirm' or 'saving', and '' in every other view. Only a bonded record asks for
 * control: with any other, canAsk is false, and unlock, the Locked view's Unlock button ('on', 'wait'
 * after a tap, or ''), is ''. endLockMark says that an away session won't end with a lock, for as
 * long as that holds; endLockNote is END_LOCK_NOTE for the first END_LOCK_MS of it in sight, and
 * while it holds with neither picture nor dock (no Control button to carry the padlock), else
 * ''. code is the six digits at 'code'
 * and 'confirm', else ''. At 'code' text and detail are the lines above and below the code; at
 * 'confirm' text is the phone's question. Ready's detail says a bond was just made, until the
 * next tap.
 */
export function screenOf(model, now) {
  const seen = stage1View(model, now);
  const control = controlOf(model, now);
  const dock = control === 'on' || control === 'held';
  const may = control === 'asking' || (control === 'off' && model.can === 'yes' && model.allow && asksControl(model));
  const pairing = seen.name === 'pairing';
  const step = model.bond === 'fresh' ? 'saving' : model.bondStep;
  const { desk } = model;
  const line = noteNow(model, now);
  const endLockMark = staysOpen(model);
  // The plain Control button needs a picture and the lit chip the dock (drawControl): with neither
  // on the screen no padlock is seen, so the words stand in for it.
  const lockWords = (!seen.picture && !dock) || (model.endLockUntil !== null && now < model.endLockUntil);
  return {
    ...seen,
    close: seen.close && !dock,
    control,
    mode: model.mode,
    frame: dock ? control : 'none',
    dock,
    keys: dock,
    typing: desk === '' ? model.typing : 'live',
    mods: model.mods,
    more: model.more,
    quick: model.quick,
    keyboard: model.keyboard,
    canAsk: seen.name === 'live' && may,
    ctlNote: line.text,
    ctlTone: line.tone,
    desk,
    deskLabel: desk !== '' && seen.picture ? DESK_LABELS[desk] : '',
    code: pairing && (step === 'code' || step === 'confirm') ? model.code : '',
    bondStep: pairing ? step ?? '' : '',
    // Stage 3: the keypad, 'on' or 'grey', in the 'code' view only, and "Wrong code." under it.
    keypad: seen.name === 'code' ? (now < model.codeLock ? 'grey' : 'on') : '',
    keypadNote: seen.name === 'code' && model.wrongCode ? WRONG_CODE : '',
    // Part P2: the mode in force, for the ⋯ panel's switch, in an away session after the code.
    awayMode: pastCode(model) ? model.awayMode : '',
    // Unlock in the Locked view: 'on', or 'wait' after a tap. '' is no button.
    unlock: seen.name === 'locked' && mayUnlock(model) ? (model.unlock === 'idle' ? 'on' : 'wait') : '',
    endLockNote: endLockMark && lockWords ? END_LOCK_NOTE : '',
    endLockMark,
  };
}

/**
 * Stage 1's view, and the bond's card in its place for a bond's session: screenOf without
 * stage 2's fields. Control looks here for Live, so a bond's session never has control.
 */
function stage1View(model, now) {
  if (!model.paired) {
    return view('unpaired', "Pair this phone with your PC's screen", {
      detail: 'RigWake Setup → Screen → Pair screen…', button: 'scan',
    });
  }
  // A bond's session shows as one card, in the place of Asking, Linking and every stage view.
  if (bonding(model)) return pairingView(model);
  switch (model.phase) {
    case 'idle':
      // An unbonded record can't view: its one tap finishes the pairing.
      if (model.bond === 'needed') return view('ready', '', { button: 'finish', detail: READY_FINISH });
      return view('ready', '', { button: 'view', detail: model.bond === 'fresh' ? READY_FRESH : '' });
    case 'asking':
      return view('asking', askingText(model), { close: true });
    case 'linking':
      return view('linking', linkingText(model), { close: true });
    case 'over': {
      const { kind, words, detail, button, scan, wake } = model.end;
      // When Scan code is the main button, there is no second one beside it.
      return view(kind, words, { detail, button, wake, scan: scan && button !== 'scan' });
    }
    default:
      return upView(model, now);
  }
}

// ---- The page's waits -------------------------------------------------------

/** The page's rows of the spec's "Waits" table: one number per wait. */
export const STREAM_WAIT_MS = 5_000; // its ntfy stream to open
export const REPLY_WAIT_MS = 8_000; // the offer or the no, after the start is out
export const LINK_WAIT_MS = 10_000; // the link, after the answer is out
export const FIRST_WAIT_MS = 5_000; // once linked: the first frame, or a state other than live
export const PICTURE_WAIT_MS = 20_000; // a frame, while the PC is live, the page seen and the link not silent
export const SILENCE_MS = 20_000; // anything at all from the PC, once linked, whatever the PC shows
/** Hidden for longer than this, and the helper has ended the session. */
export const AWAY_MS = 60_000;
/**
 * Stage 3, the page's one try of form 2: with no reply this long after a form 2 start that may
 * fall back, the page sends form 1 with the same sid, and the reply wait starts again.
 */
export const FALL_BACK_MS = 4_000;

/** Whether the fall back to form 1 is due now: the driver asks with every tick, and tells fell_back at once. */
export function fallBackDue(model, now) {
  return model.phase === 'asking' && model.step === 'reply' && model.fallBack === 'waiting' && now - model.since >= FALL_BACK_MS;
}

/**
 * The why of the wait that has run out, or null. The driver asks about ten times a second and
 * ends the session with what comes back. Publishing the start and the answer have no wait here:
 * each publish has its own limit.
 */
export function expired(model, now) {
  const { phase, step } = model;
  const waited = now - model.since;
  if (phase === 'asking') {
    if (step === 'stream' && waited >= STREAM_WAIT_MS) return 'stream';
    return step === 'reply' && waited >= REPLY_WAIT_MS ? 'reply' : null;
  }
  if (phase === 'linking') return step === 'link' && waited >= LINK_WAIT_MS ? 'link' : null;
  if (phase !== 'up') return null;

  // A hidden page ends nothing by its clock. Frames stop on purpose, and the page may be frozen:
  // a clock that jumps when it thaws would end a session whose packets are still waiting to be
  // read. Its clocks start again on the return (`visible`), and onReturn deals with a link that
  // died meanwhile.
  if (model.hidden) return null;
  const quiet = now - model.heardAt;
  if (quiet >= SILENCE_MS) return 'silence';
  if (model.awaitingFirst) {
    return now - Math.max(model.linkedAt, model.visibleAt) >= FIRST_WAIT_MS ? 'first' : null;
  }
  // The picture has stopped only if the PC says it is live and the link itself is not silent.
  // pictureAt moves when the link returns from a silence, so a recovery gets the whole wait.
  const pcLive = model.helper === 'live' || model.helper === null;
  const last = Math.max(model.frameAt, model.liveAt, model.visibleAt, model.pictureAt);
  return pcLive && quiet < QUIET_MS && now - last >= PICTURE_WAIT_MS ? 'picture' : null;
}

/**
 * What a page that comes back while a session is up does: 'paused' (away for more than AWAY_MS
 * by the wall clock: the helper has ended the session, and a frozen page may have missed its
 * bye), 'silence' (Chrome says the link failed meanwhile) or 'resume'. Ask it with the model
 * as it is before `visible` is sent to the reducer. A wall clock that went backwards counts as
 * no time away, and so does a model that isn't hidden.
 */
export function onReturn(model, wall, chromeFailed) {
  const away = model.hidden ? Math.max(0, wall - model.hiddenWall) : 0;
  if (away > AWAY_MS) return 'paused';
  return chromeFailed ? 'silence' : 'resume';
}

// ---- Zoom and pan -----------------------------------------------------------
//
// `view` is { w, h } of the page's viewport in CSS px, and `point` is { x, y } in it. The
// picture element has the CSS box fitBox gives, and carries
// `transform: translate(t.x px, t.y px) scale(t.z)` with its origin at its top left. So a point
// p of the unzoomed picture is seen at box.x + t.x + p.x * t.z, and the same down.

export const ZOOM_MIN = 1;
export const ZOOM_MAX = 4;
/** A double-tap on the whole desktop zooms to this. */
export const ZOOM_TAP = 2;
/** The whole desktop, as it fits. */
export const UNZOOMED = Object.freeze({ z: 1, x: 0, y: 0 });

/** True for a { w, h } with a real size. */
const sized = (s) => Boolean(s) && Number.isFinite(s.w) && Number.isFinite(s.h) && s.w > 0 && s.h > 0;
const numberOr0 = (v) => (Number.isFinite(v) ? v : 0);
const zoomOf = (z) => (Number.isFinite(z) ? Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, z)) : ZOOM_MIN);

/**
 * The picture whole inside the view, centred, with bars where the shapes differ: { x, y, w, h }
 * in CSS px. `picture` is { w, h } in the PC's pixels. An empty view or picture gives an empty box.
 */
export function fitBox(view, picture) {
  if (!sized(view) || !sized(picture)) return { x: 0, y: 0, w: 0, h: 0 };
  // The side that touches is exact; the other is multiplied before it is divided.
  const widthFills = view.w * picture.h <= view.h * picture.w;
  const w = widthFills ? view.w : (picture.w * view.h) / picture.h;
  const h = widthFills ? (picture.h * view.w) / picture.w : view.h;
  return { x: (view.w - w) / 2, y: (view.h - h) / 2, w, h };
}

/**
 * One side of clampView. A zoomed picture no larger than the view is centred; a larger one
 * must cover the view from edge to edge. The `+ 0` turns a negative zero into a plain one.
 */
function clampSide(offset, z, viewSize, boxStart, boxSize) {
  const zoomed = boxSize * z;
  if (zoomed <= viewSize) return (viewSize - zoomed) / 2 - boxStart + 0;
  const least = viewSize - zoomed - boxStart; // its far edge on the view's far edge
  const most = -boxStart; // its near edge on the view's near edge
  return Math.min(most, Math.max(least, offset)) + 0;
}

/**
 * One side of the clamp against the usable area (stage 2): stage 1's rule with the area in
 * place of the view. A zoomed picture no larger than the area is centred in it; a larger one
 * must cover it from edge to edge.
 */
function clampSideIn(offset, z, areaStart, areaSize, boxStart, boxSize) {
  const zoomed = boxSize * z;
  if (zoomed <= areaSize) return areaStart + (areaSize - zoomed) / 2 - boxStart + 0;
  const least = areaStart + areaSize - zoomed - boxStart; // its far edge on the area's far edge
  const most = areaStart - boxStart; // its near edge on the area's near edge
  return Math.min(most, Math.max(least, offset)) + 0;
}

/** An area { x, y, w, h } with every number and a real size, or null. */
const usableArea = (area) => (sized(area) && Number.isFinite(area.x) && Number.isFinite(area.y) ? area : null);

/** The clamp against a usable area, for a box with a size. */
const clampIn = (t, area, box) => {
  const z = zoomOf(t?.z);
  return {
    z,
    x: clampSideIn(numberOr0(t?.x), z, area.x, area.w, numberOr0(box.x), box.w),
    y: clampSideIn(numberOr0(t?.y), z, area.y, area.h, numberOr0(box.y), box.h),
  };
};

/**
 * A zoom and pan the page may show: z between ZOOM_MIN and ZOOM_MAX, and the picture not
 * dragged off the screen. With no area, at z = 1 this is always { z: 1, x: 0, y: 0 }. With a usable
 * `area` ({ x, y, w, h } in view px), each side follows the same rule against the area instead
 * of the whole view. An area left out, or with a number or its size missing, changes nothing.
 */
export function clampView(t, view, box, area) {
  const z = zoomOf(t?.z);
  if (!sized(view) || !sized(box)) return { z, x: 0, y: 0 };
  if (usableArea(area)) return clampIn(t, area, box);
  return {
    z,
    x: clampSide(numberOr0(t?.x), z, view.w, numberOr0(box.x), box.w),
    y: clampSide(numberOr0(t?.y), z, view.h, numberOr0(box.y), box.h),
  };
}

/**
 * A pinch: multiplies the zoom by `factor`, within its limits, and keeps the picture point
 * that is under `point` where it is. A factor that is no positive number changes nothing. A
 * point that is missing, or no number, holds the picture's own corner on that side instead.
 * `area`, if given, is clampView's.
 */
export function zoomAt(t, factor, point, view, box, area) {
  const from = zoomOf(t?.z);
  const z = zoomOf(from * (Number.isFinite(factor) && factor > 0 ? factor : 1));
  if (!sized(view) || !sized(box)) return { z, x: 0, y: 0 };
  // point = box + t + p * z for the same p before and after.
  const grow = z / from;
  const side = (at, boxStart, offset) => {
    const held = Number.isFinite(at) ? at - boxStart : numberOr0(offset);
    return held - (held - numberOr0(offset)) * grow;
  };
  return clampView({ z, x: side(point?.x, numberOr0(box.x), t?.x), y: side(point?.y, numberOr0(box.y), t?.y) }, view, box, area);
}

/**
 * A one-finger drag by dx, dy CSS px. It moves nothing while the whole desktop is seen (with no
 * area). `area`, if given, is clampView's.
 */
export function panBy(t, dx, dy, view, box, area) {
  return clampView({ z: t?.z, x: numberOr0(t?.x) + numberOr0(dx), y: numberOr0(t?.y) + numberOr0(dy) }, view, box, area);
}

/**
 * A double-tap: from the whole desktop to ZOOM_TAP at the point, from any zoom back to the whole
 * desktop. With a usable `area`, the whole desktop is clamped in it, as clampView does.
 */
export function doubleTap(t, point, view, box, area) {
  if (zoomOf(t?.z) > ZOOM_MIN) return usableArea(area) ? clampView(UNZOOMED, view, box, area) : { ...UNZOOMED };
  return zoomAt(UNZOOMED, ZOOM_TAP, point, view, box, area);
}

/**
 * Where the pointer's shape is drawn: { left, top, width, height } in CSS px inside the picture
 * element, or null when there is nothing to draw it on. The pointer layer is a child of the
 * picture element, so it moves and scales with the zoom by itself. `pos` is { x, y } from the
 * fast packet and `desktop` is { w, h } from hello, both in the PC's pixels; `shape` is
 * { w, h, hx, hy }. The shape's hot spot lands on the place the pointer points at. A place or
 * a shape with a number missing is not drawn.
 * Stage 2: with control on the page also gives `least` (POINTER_LEAST) and the zoom `z`. The
 * shape is then drawn at least `least` px tall on the screen, grown about its hot spot, so the
 * hot spot stays on the place. Left out, the box is stage 1's.
 */
export function pointerBox(pos, shape, desktop, box, least, z) {
  if (!pos || !shape || !sized(desktop) || !sized(box)) return null;
  if (![pos.x, pos.y, shape.w, shape.h, shape.hx, shape.hy].every(Number.isFinite)) return null;
  const k = box.w / desktop.w;
  const zoom = Number.isFinite(z) && z > 0 ? z : 1;
  const onScreen = shape.h * k * zoom;
  if (!Number.isFinite(least) || !(onScreen > 0) || onScreen >= least) {
    return { left: (pos.x - shape.hx) * k, top: (pos.y - shape.hy) * k, width: shape.w * k, height: shape.h * k };
  }
  const grown = k * (least / onScreen);
  return { left: pos.x * k - shape.hx * grown, top: pos.y * k - shape.hy * grown, width: shape.w * grown, height: shape.h * grown };
}

/** With control on, the pointer is drawn at least this many px tall on the screen. */
export const POINTER_LEAST = 14;

// ---- Stage 2: the view's point and the desktop's pixel ----------------------------
//
// "Coordinates" in the stage 2 design. A point is { x, y } in the view's CSS px; a place is
// { x, y } on the desktop, in the PC's pixels, as fractions. The arguments are in pointerBox's
// order: the point or place, then t, then desktop ({ w, h } from hello), then box (from fitBox).

/** True for a { x, y } of two finite numbers. */
const placed = (p) => Boolean(p) && Number.isFinite(p.x) && Number.isFinite(p.y);
/** True for a zoom and pan with every number, and a zoom above 0. */
const usableT = (t) => placed(t) && Number.isFinite(t.z) && t.z > 0;

/**
 * The desktop place under a point of the view: { x, y, inside }. Fractions, neither rounded nor
 * kept within the desktop: the aim needs both left alone. `inside` is true when the point is on
 * the picture. Null when a size or a number is missing.
 */
export function toDesktop(point, t, desktop, box) {
  if (!placed(point) || !usableT(t) || !sized(desktop) || !sized(box) || !placed(box)) return null;
  const x = (((point.x - box.x - t.x) / t.z) * desktop.w) / box.w;
  const y = (((point.y - box.y - t.y) / t.z) * desktop.h) / box.h;
  return { x, y, inside: x >= 0 && x < desktop.w && y >= 0 && y < desktop.h };
}

/** Where a desktop place is seen in the view: toDesktop's exact inverse. Null when a size or a number is missing. */
export function toView(place, t, desktop, box) {
  if (!placed(place) || !usableT(t) || !sized(desktop) || !sized(box) || !placed(box)) return null;
  return {
    x: box.x + t.x + ((place.x * box.w) / desktop.w) * t.z,
    y: box.y + t.y + ((place.y * box.h) / desktop.h) * t.z,
  };
}

/**
 * The whole pixel for the wire: floor, then kept within 0 and w - 1, 0 and h - 1. A pixel covers
 * a small square of the glass, and every point in that square is that pixel. Null when a size
 * or a number is missing.
 */
export function wirePlace(place, desktop) {
  if (!placed(place) || !sized(desktop)) return null;
  const keep = (v, size) => Math.min(Math.ceil(size) - 1, Math.max(0, Math.floor(v))) + 0;
  return { x: keep(place.x, desktop.w), y: keep(place.y, desktop.h) };
}

// ---- Stage 2: the usable area, following and turning ----------------------------------
//
// "Zoom, pan and following" in the stage 2 design. The usable area is the stage less what
// covers it (the dock, the key row, the Compose bar, the keyboard), { x, y, w, h } in view px.

/** Pad: the drawn pointer is kept this far inside the usable area. */
export const EDGE_PX = 48;
/** A following pan longer than this glides; a shorter one doesn't. The page reads it. */
export const GLIDE_OVER_PX = 100;

/**
 * The usable area: the view less what covers each side, `covered` being { top, right, bottom,
 * left } in px (a side left out, or no number above 0, covers nothing). Null when the view has
 * no size or nothing is left; the clamp then uses the whole view.
 */
export function areaOf(view, covered) {
  if (!sized(view)) return null;
  const side = (name) => (Number.isFinite(covered?.[name]) && covered[name] > 0 ? covered[name] : 0);
  const area = { x: side('left'), y: side('top'), w: view.w - side('left') - side('right'), h: view.h - side('top') - side('bottom') };
  return area.w > 0 && area.h > 0 ? area : null;
}

/**
 * Pad's following: if the drawn pointer (`point`, in view px) is within EDGE_PX of an edge of
 * the usable area, or outside it, the view pans by the least that puts it EDGE_PX inside, as far
 * as the clamp allows. An area too small for that keeps the pointer at its middle. The result is
 * always a view the clamp allows. With something missing, the view stays as it is.
 */
export function follow(t, point, area, box) {
  const z = zoomOf(t?.z);
  const now = { z, x: numberOr0(t?.x), y: numberOr0(t?.y) };
  if (!placed(point) || !usableArea(area) || !sized(box) || !placed(box)) return now;
  const pull = (at, start, size) => {
    const [near, far] = size >= 2 * EDGE_PX ? [start + EDGE_PX, start + size - EDGE_PX] : [start + size / 2, start + size / 2];
    if (at < near) return near - at;
    return at > far ? far - at : 0;
  };
  return clampIn({ z, x: now.x + pull(point.x, area.x, area.w), y: now.y + pull(point.y, area.y, area.h) }, area, box);
}

/**
 * The stage changed size (the phone turned, or the area changed): keeps the zoom, and keeps the
 * desktop point that was at the usable area's centre at the new area's centre, then clamps. With
 * nothing known of before it only clamps; with nothing known of now it keeps the zoom alone.
 */
export function reframe(t, areaBefore, boxBefore, areaNow, boxNow) {
  const z = zoomOf(t?.z);
  if (!usableArea(areaNow) || !sized(boxNow) || !placed(boxNow)) return { z, x: 0, y: 0 };
  const now = { z, x: numberOr0(t?.x), y: numberOr0(t?.y) };
  if (!usableArea(areaBefore) || !sized(boxBefore) || !placed(boxBefore)) return clampIn(now, areaNow, boxNow);
  // The share of the picture under the old centre, then where that share must go now.
  const side = (start, size, boxStart, boxSize, offset, nowStart, nowSize, nowBoxStart, nowBoxSize) => {
    const share = (start + size / 2 - boxStart - offset) / z / boxSize;
    return nowStart + nowSize / 2 - nowBoxStart - share * nowBoxSize * z;
  };
  return clampIn({
    z,
    x: side(areaBefore.x, areaBefore.w, boxBefore.x, boxBefore.w, now.x, areaNow.x, areaNow.w, boxNow.x, boxNow.w),
    y: side(areaBefore.y, areaBefore.h, boxBefore.y, boxBefore.h, now.y, areaNow.y, areaNow.h, boxNow.y, boxNow.h),
  }, areaNow, boxNow);
}

// ---- The delay figure -------------------------------------------------------
//
// Delay runs from the moment the helper captured a frame to the moment the phone expects to
// show it. The helper stamps each frame with its capture time on its own clock, in 1/90,000 s;
// ping and pong tell the page how far that clock is from its own.

/** Of this many clock exchanges, the one with the shortest round trip is trusted. */
export const EXCHANGES = 10;
/** The frame's time stamp on the wire is the low 32 bits of the helper's 90 kHz count. */
const STAMP_WRAP = 2 ** 32;
const TICKS_PER_MS = 90;
/** Delay samples count for this long. */
const DELAY_WINDOW_MS = 1_000;

/**
 * One clock exchange: the page sent ping at t0 and read pong at t2, both on its steady clock,
 * and t1 is the helper's clock in between. Returns { rtt, offset }, where offset is the
 * helper's clock minus the page's, in ms, taking the two trips as equally long.
 */
export function exchange(t0, t1, t2) {
  const rtt = t2 - t0;
  return { rtt, offset: t1 - (t0 + rtt / 2) };
}

/** The last EXCHANGES of them, newest last. One that can't be right (no number, a negative round trip) is not kept. */
export function keepExchange(list, ex) {
  const right = Boolean(ex) && Number.isFinite(ex.rtt) && ex.rtt >= 0 && Number.isFinite(ex.offset);
  return right ? [...list, ex].slice(-EXCHANGES) : list;
}

/** The exchange with the shortest round trip, the newer of two equally short ones, or null. */
export function bestExchange(list) {
  let best = null;
  for (const ex of list) if (best === null || ex.rtt <= best.rtt) best = ex;
  return best;
}

/**
 * A frame's delay in ms, from its capture to its expected display. `rtp` is the frame's 32-bit
 * time stamp and `shownAt` its expected display time on the page's steady clock (both from
 * requestVideoFrameCallback); `offset` is the best exchange's. The difference is taken modulo
 * 2^32 and read as a signed number, so it is right across the stamp's wrap-around. Null when
 * one of the three is no number, as before the first exchange.
 */
export function frameDelayMs(rtp, shownAt, offset) {
  if (![rtp, shownAt, offset].every(Number.isFinite)) return null;
  const shown = (shownAt + offset) * TICKS_PER_MS; // the display time on the helper's clock, in its ticks
  const ticks = (((shown - rtp) % STAMP_WRAP) + STAMP_WRAP) % STAMP_WRAP;
  return (ticks >= STAMP_WRAP / 2 ? ticks - STAMP_WRAP : ticks) / TICKS_PER_MS;
}

/**
 * Adds a delay sample { at, ms } and drops what is more than a second older than it. A sample
 * that isn't plausible (under -50 ms, over 10 s, or no number) is not kept.
 */
export function keepSample(samples, sample) {
  const plausible = Boolean(sample) && Number.isFinite(sample.at) && Number.isFinite(sample.ms) &&
    sample.ms >= -50 && sample.ms <= 10_000;
  return plausible ? [...samples.filter((s) => sample.at - s.at <= DELAY_WINDOW_MS), sample] : samples;
}

/** The median delay over the last second, or null with no sample in it. */
export function medianDelay(samples, now) {
  const recent = samples.filter((s) => now - s.at <= DELAY_WINDOW_MS).map((s) => s.ms).sort((a, b) => a - b);
  if (recent.length === 0) return null;
  const mid = Math.floor(recent.length / 2);
  return recent.length % 2 === 1 ? recent[mid] : (recent[mid - 1] + recent[mid]) / 2;
}

// ---- Tap to picture (stage 2) -----------------------------------------------
// "Latency" in the stage 2 design: from a tap's lift to the expected display of the first frame
// the helper captured after it injected the click. Both ends are on the page's clock.

/** The sheet's row is the median of at most this many taps, */
export const TAP_SAMPLES = 5;
/** from no longer ago than this. */
export const TAP_WINDOW_MS = 60_000;

/**
 * How far the 32-bit stamp `to` is after `from`, in ms: the difference modulo 2^32 read as a
 * signed number, as `frameDelayMs` reads it, so it is right across the wrap. Under 0 when `to`
 * is before `from`. Null when either is no number.
 */
export function stampsApartMs(from, to) {
  if (!Number.isFinite(from) || !Number.isFinite(to)) return null;
  const ticks = (((to - from) % STAMP_WRAP) + STAMP_WRAP) % STAMP_WRAP;
  return (ticks >= STAMP_WRAP / 2 ? ticks - STAMP_WRAP : ticks) / TICKS_PER_MS;
}

/**
 * The "Tap to picture" figure: the median of the newest TAP_SAMPLES samples { at, ms } that are
 * at most TAP_WINDOW_MS old at `now`, or null with none. A sample with no number, under 0 or over
 * 10 s doesn't count.
 */
export function tapDelayMs(samples, now) {
  if (!Array.isArray(samples)) return null;
  const counted = samples.filter((s) => Boolean(s) && Number.isFinite(s.at) && Number.isFinite(s.ms) &&
    s.ms >= 0 && s.ms <= 10_000 && now - s.at <= TAP_WINDOW_MS);
  const recent = counted.slice(-TAP_SAMPLES).map((s) => s.ms).sort((a, b) => a - b);
  if (recent.length === 0) return null;
  const mid = Math.floor(recent.length / 2);
  return recent.length % 2 === 1 ? recent[mid] : (recent[mid - 1] + recent[mid]) / 2;
}

// ---- The stats and the pill -------------------------------------------------

/** How far a count moved between two readings, or NaN when either is no number. */
const moved = (prev, next) => (Number.isFinite(prev) && Number.isFinite(next) ? next - prev : Number.NaN);

/**
 * Per-second figures from two readings of the receiver's statistics, { at, frames, bytes,
 * decoded, decodeTime, bufferDelay, bufferCount }: `at` in ms, the rest as Chrome counts them
 * (frames shown or decoded, bytesReceived, framesDecoded, totalDecodeTime,
 * jitterBufferDelay, jitterBufferEmittedCount). Returns { fps, mbps, decodeMs, bufferMs }:
 * frames and megabits a second, and the mean decode and buffer time of a frame in ms. A figure
 * is null when its count didn't move forward or no time passed.
 */
export function rates(prev, next) {
  const of = (name) => moved(prev?.[name], next?.[name]);
  const seconds = of('at') / 1000;
  const timed = seconds > 0;
  /** A count as a rate per second. */
  const rate = (count) => (timed && count > 0 ? count / seconds : null);
  /** A total in seconds as a mean per item, in ms. The total may stand still, but not go back. */
  const mean = (total, count) => (timed && count > 0 && total >= 0 ? (total / count) * 1000 : null);
  return {
    fps: rate(of('frames')),
    mbps: rate((of('bytes') * 8) / 1e6),
    decodeMs: mean(of('decodeTime'), of('decoded')),
    bufferMs: mean(of('bufferDelay'), of('bufferCount')),
  };
}

const DASH = '–';
const known = (v) => typeof v === 'number' && Number.isFinite(v);
/** A whole number, never under zero. */
const whole = (v) => String(Math.max(0, Math.round(v)));
const oneDecimal = (v) => Math.max(0, v).toFixed(1);

/**
 * Stage 3: the path's label, the helper's own word for how the link goes (reading 8). A word that
 * isn't one of these shows nothing.
 */
const PATH_LABELS = Object.freeze({ home: 'Home', direct: 'Direct' });
const labelOf = (path) => (typeof path === 'string' && Object.hasOwn(PATH_LABELS, path) ? PATH_LABELS[path] : '');

/**
 * The path after the helper's word `word`: 'home' or 'direct'. A home session may turn away, and
 * the helper says direct again; once direct it stays direct for the session, as the helper's away
 * sticks. A word that is neither changes nothing.
 */
export function pathAfter(path, word) {
  if (word !== 'home' && word !== 'direct') return path ?? null;
  return path === 'direct' ? 'direct' : word;
}

/**
 * The stats pill, as '1080p · 60 fps · 38 ms · 24 Mb/s'. A part that isn't known shows as a dash.
 * Stage 3: with the helper's path, its label stands beside the delay figure, as
 * '1080p · 60 fps · 38 ms · Home · 24 Mb/s'. With no path, or one it doesn't know, nothing.
 */
export function pillText(figures) {
  const { height, fps, delayMs, mbps, path, mb } = figures ?? {};
  const label = labelOf(path);
  return [
    known(height) ? `${whole(height)}p` : DASH,
    known(fps) ? `${whole(fps)} fps` : DASH,
    known(delayMs) ? `${whole(delayMs)} ms` : DASH,
    ...(label ? [label] : []),
    known(mbps) ? `${whole(mbps)} Mb/s` : DASH,
    // Stage 3, build step 2: the away session's megabytes, both ways at the PC; none at home.
    ...(known(mb) && mb >= 0 ? [amountText(mb)] : []),
  ].join(' · ');
}

/** Megabytes as the stats line shows them: whole up to 1000, then gigabytes with one decimal. */
const amountText = (mb) => (Math.round(mb) < 1000 ? `${whole(mb)} MB` : `${(mb / 1000).toFixed(1)} GB`);

/**
 * The detail sheet's rows, [[label, value], …], in their order. A figure that isn't known shows as
 * a dash. Stage 2 adds Tap to picture, last; the page gives it no figure while control is off.
 */
export function sheetRows(figures) {
  const { decodeMs, bufferMs, dropped, lost, rttMs, encMs, estBps, tapMs } = figures ?? {};
  const row = (label, v, text) => [label, known(v) ? text(v) : DASH];
  return [
    row('Decode time', decodeMs, (v) => `${oneDecimal(v)} ms`),
    row('Buffer time', bufferMs, (v) => `${whole(v)} ms`),
    row('Dropped frames', dropped, whole),
    row('Lost packets', lost, whole),
    row('Round trip', rttMs, (v) => `${whole(v)} ms`),
    row('PC encode time', encMs, (v) => `${oneDecimal(v)} ms`),
    row('PC bitrate estimate', estBps, (v) => `${whole(v / 1e6)} Mb/s`),
    row('Tap to picture', tapMs, (v) => `${whole(v)} ms`),
  ];
}
