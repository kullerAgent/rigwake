// RigWake Screen driver: the part of the Screen view that touches the world. The key store,
// pairing and the QR scanner, the ntfy calls, the RTCPeerConnection, the clocks, the page's
// going to the background and coming back, the wake lock, and development mode.
// It keeps one model (screen-view.js's), sends every happening through reduce, and draws with
// show(screenOf(model, now)). Beside the model it holds only handles: the pairing's keys and
// channel names, the camera, and one session object with the stream, the connection, the timers
// and the figures for the pill. Which state the page is in is never kept here a second time.
// Stage 2 adds the one-time bond (see "A session: the bond"): what a bond holds lives in its
// session object, in memory, until it has done its work.
// Nothing in this file writes to the console, and no key, code, channel name or message text is
// ever logged or put on the page. The one thing of a bond the page shows is its six-digit code,
// on the bond's own card, as the design says.
import {
  ASKS_MOST, BOND_END_TEXT, BOND_KEPT_TEXT, CTL_END_TEXT, DEV_BOND, DEV_CODE, LOCK_OPEN_TEXT, LOCK_PC_TEXT, MAX_BODY, PAUSE_TEXT,
  PUBLISH_WAIT_MS, RATE_BACKOFF_MS, RESUME_TEXT, acceptReply, afterSend, answerText, bondAskText, bondCode, bondCommitment,
  bondOpenText, bondTranscript, byeText, countsFor, ctlAskText, deriveKeys, fingerprintOf, kindOf429, knownOf, mayFallBack,
  maySend, mayStart, missedUnderYes, newSid, open, outsideModeAddress, parseCtl, parseDown, parseScreenCode, pingText, readFast, recordKind,
  seal, startDelayMs, startForm, startText, utcDay, windowOver, withDailyStop,
  codeText, networkKind, passText, TOUCH_TEXT, modeText, takeViewMark,
} from './screen-logic.js';
import {
  CTL_FRESH_MS, CTL_WORDS, EXCHANGES, LONG_NOTE_MS, NOTE_MS, backOf, bestExchange, bondExpired, controlExpired, controlOf,
  exchange, expired, fallBackDue, FORGETS, frameDelayMs, heldExpired, initialModel, keepExchange, keepSample, leads, linkReport,
  medianDelay, noteOfRefusal, onReturn, pathAfter, pillText, rates, reduce, screenOf, sheetRows, stampsApartMs, TAP_SAMPLES,
  tapDelayMs, whyOfBondNo, whyOfBye, whyOfCtlNo, whyOfUnlockNo, wirePlace,
  LINK_WHYS, codeRightNote, linkWhy,
  AWAY_NOTE_MS, FULL_ASK, MOBILE_NOTE_MB, QUIET_RETRY_MS, STILL_ASK_MS, STILL_END_MS, STILL_THERE, TOUCH_EVERY_MS, TRIES,
  TRY_EVERY_MS, mobileNote, retries,
} from './screen-view.js';
import {
  INP_KEYS, MOD_KEYS, PASTE_MOST, SENDER_START, TYPED_NOTES, chordOf, inpSender, lockMoves, pasteCheck, readInp,
  typedItems,
} from './screen-input.js';
import {
  buzz, els, emptyTail, enterFullScreen, leaveFullScreen, movePointer, onFrames, openSheet, playStep, refusedTick,
  resetInput, scanSource, setDesktop, setDoubleClickMs, setHdrNote, setLeading, setPairMessage, setPicture, setPill,
  setScanMessage, setShape, setSheet, show, showAsk, showPanel, showScanner, wire,
  answeredNo,
} from './screen-ui.js';
import * as ui from './screen-ui.js';

// Right after a deploy a slow network can bring this file with the kept screen-ui.js of before (sw.js
// decides file by file). A name missing there, imported by name, would leave the page empty.
const appIsFull = () => ui.appIsFull?.() ?? false;
const setHomeward = (on) => ui.setHomeward?.(on);

const query = new URLSearchParams(location.search);
/**
 * Development mode: only on this PC's own address, and only when the page is opened with ?dev.
 * Then the pairing is the fixed development bond with its keys in memory, ntfy is the local
 * stand-in, the message count lives in memory, and nothing is read from or written to IndexedDB
 * or localStorage. It also has test switches, a test panel and a report (see "Development
 * mode" below). On every other host all of this is off.
 */
const DEV = location.hostname === '127.0.0.1' && query.has('dev');
/**
 * Where the page listens: ntfy, or in development mode the stand-in on this PC. In development
 * mode the page also publishes there.
 */
const NTFY = DEV ? '/dev-ntfy' : 'https://ntfy.sh';
/**
 * Where the page publishes outside development mode: the app's own relay, which passes each
 * message on to ntfy. ntfy refuses messages published from web pages on other sites.
 */
const RELAY = '/api/relay';
/** Development mode's two switches: each changes one character of a fingerprint, to show that the link then fails. */
const BAD_OFFER = DEV && query.has('badoffer');
const BAD_ANSWER = DEV && query.has('badanswer');
/**
 * Development mode's ?oldform (stage 3): the page as it was before form 2, for the check of an old
 * page against a new helper. Every start is form 1, and hello's away and the path's word are not read.
 */
const OLD_FORM = DEV && query.has('oldform');
/** The stand-in's channel for the helper's test commands. */
const TEST_CHANNEL = 'rws-dev-test';
/** The report keeps this many of the helper's states, the newest. */
const STATES_KEPT = 50;
/** The record keeps this many fingers, input lists and packets, the newest of each. */
const RECORD_MOST = 5_000;
/** A script for play has at most this many steps, and waits at most this long before one. */
const PLAY_MOST = 10_000;
const PLAY_WAIT_MOST = 60_000;

/**
 * This load came from a tap on "View screen" in the wake app, just before it began: the tap's mark
 * was there and good. Read once, as the page loads, and taken away (see view-link.js). The page
 * then starts the view by itself. The time is given twice for a kept screen-logic.js of before, which
 * took the load's start first.
 */
const FROM_WAKE = takeViewMark(() => sessionStorage, Date.now(), Date.now());

/** The key store: an IndexedDB database with one object store and one record in it. */
const DB_NAME = 'rigwake-screen';
const DB_STORE = 'pairing';
const DB_RECORD = 'pairing';
/** A key store that hasn't answered in this time counts as one that can't be read. */
const STORE_WAIT_MS = 3_000;
/** Today's count of screen messages, in localStorage. Its own name: the wake app's counts are never touched. */
const COUNTS_KEY = 'rigwake.screenCounts';
/** The scanner looks at the camera's picture this often. */
const SCAN_EVERY_MS = 150;

/** The session's clock: this often it asks whether a wait has run out, and draws. */
const TICK_MS = 100;
/** A tick this long after the last one comes from a page that was frozen or throttled. */
const LATE_TICK_MS = 2_000;
const SECOND_MS = 1_000;
/** Chrome gets this long to gather its addresses before the answer goes out with what it has. */
const GATHER_WAIT_MS = 1_000;
/**
 * Applying the offer and making the answer may take this long. Not one of the spec's waits:
 * it is here so that a browser call that never returns can't leave the page in Linking.
 */
const APPLY_WAIT_MS = 10_000;
/** The page's bye gets this long to leave before the link is closed. */
const BYE_WAIT_MS = 200;
/** Clock exchanges: five at the start, 200 ms apart, then one every 2 s. */
const PINGS_AT_START = 5;
const PING_START_GAP_MS = 200;
const PING_EVERY_MS = 2_000;
/** The PC's double-click time when its grant doesn't say: "The grant", `dbl`. */
const DBL_MS = 500;

/** What the page says about a scan. The first two are the wake app's own. */
const CANT_SCAN = "This browser can't scan codes. Open RigWake in Chrome.";
const NEEDS_CAMERA = 'RigWake needs the camera to scan the code. Allow it in Chrome, then try again.';
const NOT_A_CODE = "That's not a RigWake screen code.";
const CANT_PAIR = "Couldn't pair on this phone. Try again.";
/** What the ⋯ panel says and asks: "Error handling and wording" in the stage 2 design. */
const CAD_NOTE = 'Ctrl+Alt+Del comes with stage 4.';
const CLIPBOARD_REFUSED = "Chrome didn't allow reading the clipboard.";
const CLIPBOARD_EMPTY = "The phone's clipboard has no text.";
/** True with every helper: from 0.4.0 on the phone can unlock it too (full access, build step 3). */
const LOCK_ASK = 'Lock the PC? You need its PIN or password to unlock it.';
/** A count as the design writes it: 3,412. */
const grouped = (n) => String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ',');
const tooMuchNote = (chars) => `Too much to type: ${grouped(chars)} characters. The limit is ${grouped(PASTE_MOST)}.`;
/** The question before a paste: its count, and its line breaks, each sent as Enter. */
function pasteAsk({ chars, breaks }) {
  const ask = `Type ${grouped(chars)} characters from the phone's clipboard?`;
  return breaks > 0 ? `${ask} It has ${grouped(breaks)} line breaks, and each is sent as Enter.` : ask;
}

// ---- Small helpers ----

/** The page's steady clock, in ms: every `at` the model is given comes from here. */
const now = () => performance.now();
/** The wall clock in whole seconds, as the sealed messages carry it. */
const nowS = () => Math.floor(Date.now() / 1000);
const sleep = (ms) => new Promise((resolve) => {
  setTimeout(resolve, ms);
});

/** `promise`, or a rejection after `ms`. The timer goes when the promise settles first. */
function within(promise, ms) {
  let timer;
  const late = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error('too late')), ms);
  });
  return Promise.race([promise, late]).finally(() => clearTimeout(timer));
}

// ---- The model ----

/** The one model. It changes only in dispatch and dispatchAll. */
let model = initialModel(false);
/**
 * The pairing in use: the record as the key store holds it (see "The key store"), two keys, two
 * channel names, and what tells its kind. Null when there is none.
 */
let pairing = null;
/** The running session's handles and figures (see newSession). Null between sessions. */
let session = null;

function draw() {
  const at = now();
  show(screenOf(model, at));
  leadNow(at);
}

/**
 * Tells the UI whether the phone's pointer leads: a finger moved it in the last LEAD_MS, or the
 * phone holds a button. Run with every drawing, and so with every clock tick, and before a fast
 * place is taken.
 */
function leadNow(at) {
  setLeading(leads(model, at, session !== null && session.sender.buttons !== 0));
}

/** Sends one happening through the reducer and draws. True when it changed the model. */
function dispatch(ev) {
  const before = model;
  model = reduce(model, ev);
  draw();
  return model !== before;
}

/** Sends several happenings through the reducer in a row, and draws once: what is between them is never shown. */
function dispatchAll(...evs) {
  model = evs.reduce(reduce, model);
  draw();
}

// ---- Development mode ----
//
// Only where DEV is true. Everywhere else a session has no notes, the fingerprints are left
// alone, the panel stays hidden, nothing is posted to the test channel, and window.screenDev
// doesn't exist.

/** The last session that was started, kept after its ending for the report. */
let devSession = null;

/** What development mode notes of one session, for the report. Null outside development mode. */
function newNotes(at) {
  if (!DEV) return null;
  return {
    began: at,
    // ms from the tap to each step
    times: { streamOpen: null, startSent: null, reply: null, answerSent: null, linked: null, firstFrame: null },
    // sealed bytes of each message
    sizes: { start: null, offer: null, answer: null },
    states: [], // the helper's states, in the order they came
    hello: null, // the size hello gave
    silence: 0, // the longest time with nothing arriving, once linked, in ms
    // Stage 2: the input handed to the sender, by kind; the newest answer's figures; the
    // development model's target the last click landed in.
    sent: { place: 0, button: 0, wheel: 0, key: 0, chr: 0, text: 0, rel: 0 },
    answer: null,
    target: null,
    // Stage 3: the form of each start that went, in order, and the path's word the helper said.
    forms: [],
    path: null,
  };
}

/**
 * Notes input handed to the sender: its kinds, and the model's target a click lands in. The
 * target is worked out as the helper's development model places its nine targets.
 */
function noteSent(s, items) {
  if (!s.notes) return;
  for (const item of items) {
    if (Object.hasOwn(s.notes.sent, item?.type)) s.notes.sent[item.type] += 1;
    if (item?.type !== 'button' || item.down !== true) continue;
    const at = wirePlace(item, s.size);
    const target = at ? modelTarget(at.x, at.y, s.size.w, s.size.h) : 0;
    if (target > 0) s.notes.target = target;
  }
}

/**
 * The development model's target (1 to 9, row by row) that a click at the whole pixel x, y lands
 * in, or 0 for none: the same squares as `targets` in the helper's input/model.rs, centred at a
 * sixth, a half and five sixths of each side.
 */
function modelTarget(x, y, w, h) {
  const half = Math.max(Math.floor(Math.min(w, h) / 24), 4);
  const thirds = (size) => [Math.floor(size / 6), Math.floor(size / 2), Math.floor((size * 5) / 6)];
  const [xs, ys] = [thirds(w), thirds(h)];
  for (let i = 0; i < 9; i += 1) {
    const [cx, cy] = [xs[i % 3], ys[Math.floor(i / 3)]];
    if (x >= Math.max(cx - half, 0) && x < Math.min(cx + half, w) && y >= Math.max(cy - half, 0) && y < Math.min(cy + half, h)) return i + 1;
  }
  return 0;
}

/** Notes the newest answer's figures: no key, only how many are held. */
function noteAnswer(s, answer) {
  if (!s.notes || !answer) return;
  const { pkt, done, proc, buttons, stuck, blocked } = answer;
  s.notes.answer = { pkt, done, proc, buttons, keys: answer.keys.length, refusals: answer.refusals.length, stuck, blocked };
}

// The record (stage 2): what the fingers did on the stage while control was on or held, the
// input lists the stage handed over, and the packets made from them, since it was last read.
// Typing is private: typed text and characters are kept as one · each and keys without their
// names, and a packet that holds a key, a character, text or a held key is not kept.

/** The record, or null outside development mode. */
let recorded = DEV ? newRecord() : null;

function newRecord() {
  return { began: now(), fingerAt: null, fingers: [], input: [], packets: [] };
}

/** Adds to one of the record's lists, dropping the oldest past RECORD_MOST. */
function keepNewest(list, item) {
  list.push(item);
  if (list.length > RECORD_MOST) list.shift();
}

/** A finger's step from the sorter's path, kept as play takes it: the wait since the step before. */
function recordFinger(step) {
  if (!recorded) return;
  const { at, ...rest } = step;
  const after = recorded.fingerAt === null ? 0 : Math.max(0, Math.round((at - recorded.fingerAt) * 10) / 10);
  recorded.fingerAt = at;
  keepNewest(recorded.fingers, { ...rest, after });
}

/** An input item as the record keeps it: typed text and characters as one · each, a key without its name. */
function scrubbed(item) {
  if (item?.type === 'text' || item?.type === 'paste') return { ...item, text: '·'.repeat([...String(item.text ?? '')].length) };
  if (item?.type === 'chr') return { ...item, char: '·' };
  if (item?.type === 'key') {
    const { key, ...rest } = item;
    return rest;
  }
  return { ...item };
}

/** The items typing makes. On Windows' own screens not even their number is noted or recorded. */
const TYPED_ITEMS = new Set(['text', 'paste', 'chr', 'key']);

function recordInput(given) {
  const items = model.desk ? given.filter((item) => !TYPED_ITEMS.has(item?.type)) : given;
  if (recorded && items.length > 0) keepNewest(recorded.input, { at: Math.round(now() - recorded.began), items: items.map(scrubbed) });
}

/** Whether a packet, read as the helper reads it, carries typing: a key, a character, text, or a held key. */
const typingIn = (reads) => reads.keys.length > 0 || reads.events.some((e) => e.kind === 'key' || e.kind === 'chr' || e.kind === 'txt');

function recordPacket(s, bytes) {
  if (!recorded) return;
  const b = ArrayBuffer.isView(bytes) ? new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength) : new Uint8Array(bytes);
  const reads = readInp(b, { epoch: s.sender.epoch, w: s.sender.w, h: s.sender.h }).reads;
  if (!reads || typingIn(reads)) return;
  keepNewest(recorded.packets, { at: Math.round(now() - recorded.began), hex: [...b].map((v) => v.toString(16).padStart(2, '0')).join('') });
}

/** window.screenDev.record: what was recorded since the last call, and a fresh record from now. */
function record() {
  const { fingers, input, packets } = recorded;
  recorded = newRecord();
  return { fingers, input, packets };
}

const finite = (v) => typeof v === 'number' && Number.isFinite(v);
const STEP_TYPES = ['down', 'move', 'up', 'cancel', 'wheel'];

/** One step play can take: a known type, its numbers, and a wait from 0 to PLAY_WAIT_MOST ms. */
function playable(step) {
  if (!step || typeof step !== 'object' || !STEP_TYPES.includes(step.type)) return false;
  if (step.after !== undefined && !(finite(step.after) && step.after >= 0 && step.after <= PLAY_WAIT_MOST)) return false;
  if (step.type === 'wheel') return [step.x, step.y, step.dx, step.dy].every(finite);
  if (!Number.isSafeInteger(step.id) || step.id < 0) return false;
  return step.type === 'cancel' || (finite(step.x) && finite(step.y));
}

/**
 * window.screenDev.play: feeds a script of steps to the stage's own listeners, each after its
 * `after` ms. A script record gave plays as it was recorded. True once played; false, with no
 * step played, for a script it can't take: not a list, over PLAY_MOST steps, or any step
 * `playable` refuses.
 */
async function play(steps) {
  if (!Array.isArray(steps) || steps.length > PLAY_MOST || !steps.every(playable)) return false;
  for (const { type, id, x, y, dx, dy, after } of steps) {
    if (after > 0) await sleep(after);
    playStep({ type, id, x, y, dx, dy });
  }
  return true;
}

/** Notes when a step of the session happened, in ms from the tap. The first time counts. */
function mark(s, name) {
  if (s.notes) s.notes.times[name] ??= Math.round(now() - s.notes.began);
}

/** Notes the sealed size of one of the session's three messages. Never the message itself. */
function noteSize(s, name, body) {
  if (s.notes) s.notes.sizes[name] = body.length;
}

/** Changes one character of every DTLS fingerprint line, so it doesn't matter which one the other end reads. */
const spoil = (sdp) => sdp.replace(/(a=fingerprint:sha-256 )([0-9A-Fa-f])/g, (all, head, digit) => head + (digit === '0' ? '1' : '0'));

/**
 * Posts one of the helper's test commands (drop N, lock on, lock off, stop, quit, and stage 3's,
 * AWAY_COMMANDS in screen-ui.js: away ask, ask day, ask week, ask open, ask done, away off,
 * away end, pass late, still soon, lock read on, lock read off, phone far, phone near, knock bad,
 * form old, form new) to the stand-in's test channel, as a plain line: the development build of
 * the helper reads them unsealed. True when the stand-in took it.
 */
async function postTest(text) {
  if (!DEV) return false;
  try {
    const response = await fetch(`${NTFY}/${TEST_CHANNEL}`, { method: 'POST', body: String(text), cache: 'no-store' });
    return response.ok;
  } catch {
    return false;
  }
}

/**
 * Stage 3: sets the mode of the local stand-in for the PC's outside address (right, number,
 * address, slow, status), with a POST of no body to /dev-outside/mode/<word> on this PC. A word
 * that is no mode sends nothing. True when the stand-in took it.
 */
async function postOutsideMode(word) {
  const address = DEV ? outsideModeAddress(word) : null;
  if (!address) return false;
  try {
    const response = await fetch(address, { method: 'POST', cache: 'no-store' });
    return response.ok;
  } catch {
    return false;
  }
}

/**
 * What the live check reads, as a plain object: the view, the sealed sizes with their limit,
 * the times from the tap, the best round trip, the delay, the frame counts, the helper's states
 * and the longest silence. It holds no key, no message text and no size of the picture: only
 * whether the picture has the size hello gave. Stage 2 adds, as flags and figures only: the
 * control view, whether the mode is Touch, the grant (asks made, its number, its epoch, inp
 * open), the input handed to the sender by kind, the newest answer's figures, the development
 * model's target the last click landed in (1 to 9, row by row), and Tap to picture. No typed text
 * and no key. Stage 3 adds the forms of the starts that went, and the path's word.
 */
function report() {
  const at = now();
  const s = devSession;
  const notes = s?.notes ?? newNotes(at);
  const rounded = (value) => (Number.isFinite(value) ? Math.round(value * 100) / 100 : null);
  // A silence that is running now counts too.
  const quiet = s !== null && s === session && model.phase === 'up' && !model.hidden ? at - model.heardAt : 0;
  const control = controlOf(model, at);
  return {
    view: screenOf(model, at).name,
    sizes: { ...notes.sizes, limit: MAX_BODY },
    times: { ...notes.times },
    bestRoundTripMs: rounded(bestExchange(s?.exchanges ?? [])?.rtt),
    delayMs: rounded(medianDelay(s?.samples ?? [], at)),
    frames: {
      shown: s?.presented ?? 0, dropped: s?.figures.dropped ?? null, lost: s?.figures.lost ?? null,
      keyFrames: s?.figures.keyFrames ?? null,
    },
    states: [...notes.states],
    longestSilenceMs: Math.round(Math.max(notes.silence, quiet)),
    sameSize: Boolean(s?.frame && notes.hello) && s.frame.w === notes.hello.w && s.frame.h === notes.hello.h,
    control: { asking: control === 'asking', on: control === 'on', held: control === 'held' },
    touch: model.mode === 'touch',
    grant: { asks: s?.asks ?? 0, grant: model.grantNo, epoch: model.epoch, inp: model.inpOpen },
    sent: { ...notes.sent },
    answer: notes.answer ? { ...notes.answer } : null,
    target: notes.target,
    tapMs: rounded(s ? tapFigure(s, at) : null),
    forms: [...notes.forms],
    path: notes.path,
  };
}

// ---- The key store ----
//
// One record: the two direction keys as deriveKeys makes them, which the page can use but not
// read out, and the two channel names. The raw key is never stored. Stage 2 ("What is stored,
// and how the secret replaces the QR key") gives it three kinds, told apart by recordKind:
//   { up, down, u, d, scanned }       after a scan: the code's keys, and the scan's time in ms.
//                                     Not bonded yet: it can only finish its pairing, and only
//                                     for 10 minutes from the scan, by the phone's own clock.
//   { up, down, u, d, bonded: true }  after the bond: keys made from the bond's secret, and the
//                                     new channel names. The one kind that views with control.
//   { up, down, u, d }                stage 1's: it views against a stage 1 helper, as before.

/** A channel name is checked before it goes into an address, as the helper checks its own. */
const PATH_SAFE = /^[A-Za-z0-9_-]{1,64}$/;

/** True for a record this page stored: two keys, two different channel names, and the fields of one of the three kinds. */
function isPairing(value) {
  return Boolean(value) && value.up instanceof CryptoKey && value.down instanceof CryptoKey &&
    [value.u, value.d].every((name) => typeof name === 'string' && PATH_SAFE.test(name)) && value.u !== value.d &&
    recordKind(value) !== null;
}

/** Opens the key store, and makes it on the first visit. */
function openStore() {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(DB_NAME, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(DB_STORE);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
    request.onblocked = () => reject(new Error('blocked'));
  });
}

/** Asks one thing of the store's record, and gives the answer once the store has finished with it. */
async function inStore(mode, ask) {
  const db = await openStore();
  try {
    return await new Promise((resolve, reject) => {
      const tx = db.transaction(DB_STORE, mode);
      const request = ask(tx.objectStore(DB_STORE));
      tx.oncomplete = () => resolve(request.result);
      tx.onerror = () => reject(tx.error);
      tx.onabort = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}

const readStored = () => inStore('readonly', (store) => store.get(DB_RECORD));
const writeStored = (record) => inStore('readwrite', (store) => store.put(record, DB_RECORD));

/**
 * True when two records are one pairing: the same kind, the same two channel names, and for a
 * scanned one the same scan. The keys can't be compared, and needn't be: each pairing and each
 * bond has channel names of its own.
 */
const sameRecord = (a, b) =>
  Boolean(a) && Boolean(b) && recordKind(a) === recordKind(b) && a.u === b.u && a.d === b.d && a.scanned === b.scanned;

/**
 * Deletes the store's record if it is `mine`, the record this page holds, or no record at all.
 * The same page open somewhere else (another tab, or the installed app) shares the store, and may
 * have stored a newer record since this one loaded its own: that one is left where it is, and is
 * the answer. Null when nothing of another's was found. The look and the delete are one
 * transaction, so nothing is stored between them.
 */
async function forgetStored(mine) {
  const db = await openStore();
  try {
    return await new Promise((resolve, reject) => {
      const tx = db.transaction(DB_STORE, 'readwrite');
      const store = tx.objectStore(DB_STORE);
      let other = null;
      const read = store.get(DB_RECORD);
      read.onsuccess = () => {
        const stored = read.result;
        if (isPairing(stored) && !sameRecord(stored, mine)) other = stored;
        else store.delete(DB_RECORD);
      };
      tx.oncomplete = () => resolve(other);
      tx.onerror = () => reject(tx.error);
      tx.onabort = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}

/**
 * Stage 3, reading 14: what this visit learnt of the helper from its hello, 'yes' (it reads form 2)
 * or 'old' (it linked with no "away"), or null. 'old' lives here only, until the page is loaded
 * again; 'yes' is also kept with a bonded record (keepYes), outside development mode.
 */
let helperKnown = null;

/**
 * True once a start under 'yes' had no reply in this visit (missedUnderYes): the next starts go
 * with the fall back again, until a hello says "away":1 once more or the page is loaded again.
 * 'yes' stays in the record.
 */
let yesMissed = false;

/**
 * Keeps "this helper reads form 2" with the bonded record `mine`: away: 1 is added to the stored
 * record if it is still `mine`. One the same page stored somewhere else since is left as it is.
 * The look and the write are one transaction. Where the store can't be written, the next visit
 * tries form 2 once again, which is how it began.
 */
async function keepYes(mine) {
  const db = await openStore();
  try {
    await new Promise((resolve, reject) => {
      const tx = db.transaction(DB_STORE, 'readwrite');
      const store = tx.objectStore(DB_STORE);
      const read = store.get(DB_RECORD);
      read.onsuccess = () => {
        const stored = read.result;
        if (isPairing(stored) && sameRecord(stored, mine) && recordKind(stored) === 'done' && knownOf(stored) !== 'yes') {
          store.put({ ...stored, away: 1 }, DB_RECORD);
        }
      };
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error);
      tx.onabort = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}

/**
 * What a session's hello says of the form its helper reads (stage 3): "away":1 is yes, none is
 * old. Only a bonded record's viewing session learns it: an unbonded record and a stage 1 one
 * always start in form 1, the bond's session reads hello for control alone, and ?oldform is a page
 * from before form 2.
 */
function learnForm(s, away) {
  if (s.bond || OLD_FORM || recordKind(s.pairing) !== 'done') return;
  helperKnown = away ? 'yes' : 'old';
  if (away) yesMissed = false;
  if (away && !DEV && knownOf(s.pairing) !== 'yes') keepYes(s.pairing).catch(() => {});
}

/**
 * The pairing a code gives: its two direction keys and its two channel names. The raw key is
 * wiped as soon as the keys are made, or couldn't be made.
 */
async function pairingFrom(code) {
  try {
    const keys = await deriveKeys(code.k);
    return { up: keys.up, down: keys.down, u: code.u, d: code.d };
  } finally {
    code.k.fill(0);
  }
}

/**
 * True from the moment the page stopped waiting for a slow key store until that store's answer
 * is in, or a scan has paired the page: so long, the late answer may still be taken up.
 */
let storeIsLate = false;

/**
 * The pairing the page starts with, or null. A store that can't be opened or read counts as
 * not paired. So does one that takes longer than STORE_WAIT_MS, for now: the page opens Not
 * paired, and takeLate looks at the answer when it comes.
 */
async function loadPairing() {
  let reading;
  try {
    // Development mode runs on the fixed development bond: its keys and its two channel names,
    // as the development helper does (see "The development pairing and bond"). A bonded record.
    if (DEV) return { ...(await pairingFrom({ k: DEV_BOND.b, u: DEV_BOND.u, d: DEV_BOND.d })), bonded: true };
    reading = readStored().then((stored) => (isPairing(stored) ? stored : null), () => null);
    return await within(reading, STORE_WAIT_MS);
  } catch {
    // Only the wait running out comes here with a reading: a store that failed has answered null.
    if (reading) {
      storeIsLate = true;
      reading.then(takeLate);
    }
    return null;
  }
}

/**
 * The slow store's answer. A pairing in it is taken up as one read at the start is, if the page
 * is still not paired and no scan is under way. Anything else changes nothing.
 */
function takeLate(found) {
  const wanted = storeIsLate && !pairing && !scanStarting && !camera;
  storeIsLate = false;
  if (wanted && takeUp(found)) homeIfReady();
}

/**
 * Takes up a record read from the key store: it is the pairing, and the model is told its kind.
 * An unbonded one whose 10 minutes are over is deleted and never used: the page shows that the
 * pairing ran out. False when there was none to take up.
 */
function takeUp(found) {
  if (!found) return false;
  const kind = recordKind(found);
  if (kind === 'needed' && windowOver(found.scanned, Date.now())) {
    pairingOver({ type: 'paired', kind }, found);
    return true;
  }
  pairing = found;
  dispatch({ type: 'paired', kind });
  return true;
}

/**
 * What a forgetting found in the store in place of this page's own record (see forgetStored). It
 * was left there, and is taken up as a record read at the start is: what a reload would do.
 * Not while the page has a pairing, a session or a scan of its own.
 */
function takeOther(found) {
  if (found && !pairing && !session && !scanStarting && !camera && takeUp(found)) homeIfReady();
}

/**
 * The unbonded record's 10 minutes are over (stage 2, "The 10-minute window"): it is deleted,
 * here and in the store, and the page shows "Pairing ran out. Pair again at the PC." with Scan
 * code. No session is made and nothing goes out. The reducer takes an ending only inside a
 * session, so `asked` comes first; `first`, if given, comes before both. `mine` is the record
 * that ran out: the page's own, or one just read from the store.
 */
function pairingOver(first, mine = pairing) {
  forgetPairing(mine).then(takeOther);
  const evs = [{ type: 'asked', at: now() }, { type: 'end', why: 'pairing_over' }];
  dispatchAll(...(first ? [first, ...evs] : evs));
}

/**
 * Keeps a new pairing for the next visit, and asks Chrome not to clear it. Where the store
 * can't be written, the pairing still works until the page is closed.
 */
async function keepPairing(made) {
  try {
    await writeStored(made);
    await navigator.storage?.persist?.();
  } catch {
    // Not stored, or not granted: Android may clear it when storage runs low.
  }
}

/**
 * Forgets the pairing, here and in the store, so the next visit opens Not paired. For the
 * helper's bye / unpaired: the keys no longer work, and the link that carried that bye was the
 * paired helper's own. Stage 2: also for an unbonded record whose 10 minutes are over. `mine`
 * is the record to forget: only that one is deleted from the store (see forgetStored). The
 * promise is kept once the store has answered, whatever it said: with a record of another's that
 * was found there and left, else with null.
 */
function forgetPairing(mine = pairing) {
  pairing = null;
  // If the store can't be written, the next visit finds the old keys and gets no answer with them.
  return DEV ? Promise.resolve(null) : forgetStored(mine).catch(() => null);
}

// ---- The daily count ----
//
// { day, sent, stop } under rigwake.screenCounts, as screen-logic.js shapes it. The page also
// keeps its own copy and counts with the larger of the two, so the cap holds where storage is
// off or full, and in development mode, which stores nothing.

let countsHere = null;

function readCounts(wall) {
  const day = utcDay(wall);
  const here = countsFor(countsHere, day);
  if (DEV) return here;
  let stored = null;
  try {
    stored = JSON.parse(localStorage.getItem(COUNTS_KEY));
  } catch {
    // Storage is off or holds something else: this visit's own count still stands.
  }
  const there = countsFor(stored, day);
  return { day, sent: Math.max(here.sent, there.sent), stop: Math.max(here.stop, there.stop) };
}

function saveCounts(counts) {
  countsHere = counts;
  if (DEV) return;
  try {
    localStorage.setItem(COUNTS_KEY, JSON.stringify(counts));
  } catch {
    // Not stored: the copy above still counts until the page is closed.
  }
}

// ---- Pairing: the scanner ----
//
// The wake app's scanner (app.js), written again here on purpose: nothing is imported from the
// app's own files.

/** The camera's stream while the scanner is up. */
let camera = null;
/** Bumped on every start and stop, so a scan that was given up knows to stop. */
let scanRun = 0;
let scanStarting = false;

/** Stops the camera and leaves the scanner's view; a scan still starting or looking gives up. */
function stopScanner() {
  scanRun += 1;
  if (!camera) return;
  for (const track of camera.getTracks()) track.stop();
  camera = null;
  showScanner(null);
}

/** True where Chrome can read QR codes. */
async function canScan() {
  try {
    return 'BarcodeDetector' in globalThis && (await BarcodeDetector.getSupportedFormats()).includes('qr_code');
  } catch {
    return false;
  }
}

/** The Scan code tap. A second tap while the camera starts or runs does nothing, and neither does one during a session. */
async function scan() {
  if (scanStarting || camera || session) return;
  scanStarting = true;
  try {
    await startScanner();
  } catch {
    // A scanner that broke is left as one that was cancelled.
    stopScanner();
  } finally {
    scanStarting = false;
  }
}

async function startScanner() {
  scanRun += 1;
  const run = scanRun;
  setPairMessage('');
  if (!(await canScan())) {
    if (run === scanRun) setPairMessage(CANT_SCAN);
    return;
  }
  if (run !== scanRun) return; // Given up in that moment: the camera isn't asked for.
  let stream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: { ideal: 'environment' } }, audio: false });
  } catch {
    if (run === scanRun) setPairMessage(NEEDS_CAMERA);
    return;
  }
  if (run !== scanRun || document.hidden) {
    // Given up while the camera was starting: let it go at once.
    for (const track of stream.getTracks()) track.stop();
    return;
  }
  camera = stream;
  const playing = showScanner(camera);
  setScanMessage('Getting the scanner ready…');
  await playing;
  if (run !== scanRun) return;
  const detector = new BarcodeDetector({ formats: ['qr_code'] });
  let ready = false;
  const look = async () => {
    if (run !== scanRun) return;
    try {
      const codes = await detector.detect(scanSource());
      if (run !== scanRun) return;
      if (!ready) {
        ready = true;
        setScanMessage('Point at the code in RigWake Setup.');
      }
      for (const code of codes) {
        const found = parseScreenCode(code.rawValue);
        if (found) {
          adopt(found);
          return;
        }
        setScanMessage(NOT_A_CODE);
      }
    } catch {
      // The camera's picture isn't ready yet: look again.
    }
    setTimeout(look, SCAN_EVERY_MS);
  };
  look();
}

/**
 * A code was read: make its keys, forget the raw key, show Ready, and keep the pairing for the
 * next visit. Stage 2: the record also holds the scan's time, and is not bonded yet, so Ready
 * offers Finish pairing, for 10 minutes from now.
 */
async function adopt(code) {
  scanRun += 1; // No more looks: this is the code.
  const run = scanRun;
  const scanned = Date.now();
  let made = null;
  try {
    made = { ...(await pairingFrom(code)), scanned };
  } catch {
    // Said below.
  }
  if (run !== scanRun) return; // Cancelled, or the page was hidden, in that moment.
  stopScanner();
  if (!made) {
    setPairMessage(CANT_PAIR);
    return;
  }
  pairing = made;
  storeIsLate = false; // The code that was scanned is the pairing now, whatever a slow store still answers.
  dispatch({ type: 'paired', kind: 'needed' });
  // Development mode keeps its keys in memory only.
  if (!DEV) keepPairing(made);
}

// ---- Talking to ntfy ----
//
// The page listens at ntfy directly. It publishes through the app's own relay, which passes the
// message on to ntfy and hands back ntfy's status with an empty body; in development mode it
// publishes to the stand-in. The relay never hands back ntfy's code for a 429: its address at
// ntfy is shared, so ntfy's daily limit there is not this phone's.

/** ntfy's short-term 429 stops every publish until this time on the wall clock. Kept in memory only. */
let rateUntil = 0;
/** The t of the last start, in whole seconds, or null before the first. */
let lastStartS = null;

/** The message body of one event on the stream, or null. */
function bodyOf(data) {
  try {
    const event = JSON.parse(data);
    return typeof event?.message === 'string' ? event.message : null;
  } catch {
    return null;
  }
}

/**
 * Publishes one sealed body on the session's up channel, through the relay (in development mode
 * to the stand-in), and gives it up after PUBLISH_WAIT_MS. The relay takes the channel's name in
 * a header, never in its address. Returns 'ok', or the why of the ending: 'cap' or 'daily' when
 * today's count forbids it (then nothing is sent), 'publish' for no reply or a failure, 'daily'
 * or 'rate' for a 429. A 429 with code 42908 is 'daily', but through the relay a 429 never
 * carries a code, so outside development mode a 429 ends as 'rate'.
 */
async function publish(s, body) {
  const wall = Date.now();
  const counts = readCounts(wall);
  const may = maySend(counts, wall);
  if (may !== 'ok') return may;
  // Counted, and the count saved, before the request leaves: a message counts when it is sent,
  // whether or not it arrives.
  saveCounts(afterSend(counts));
  let timer;
  try {
    const posting = new AbortController();
    s.posting = posting; // The ending gives up a publish that is still on its way.
    timer = setTimeout(() => posting.abort(), PUBLISH_WAIT_MS);
    // The relay is on the page's own site, so its header needs no preflight. The stand-in gets
    // the channel in its address, as ntfy would.
    const response = await (DEV
      ? fetch(`${NTFY}/${s.pairing.u}`, {
        method: 'POST', body, cache: 'no-store', referrerPolicy: 'no-referrer', signal: posting.signal,
      })
      : fetch(RELAY, {
        method: 'POST', body, headers: { 'X-Rws-Channel': s.pairing.u },
        cache: 'no-store', referrerPolicy: 'no-referrer', signal: posting.signal,
      }));
    if (response.status !== 429) return response.ok ? 'ok' : 'publish';
    // The daily limit stops every publish until UTC midnight; anything else, a missing body
    // too, is the short-term limit. Only the stand-in can send the daily code: the relay's 429
    // is always empty.
    const kind = kindOf429(await response.json().catch(() => null));
    if (kind === 'daily') saveCounts(withDailyStop(readCounts(Date.now()), Date.now()));
    else rateUntil = Date.now() + RATE_BACKOFF_MS;
    return kind;
  } catch {
    return 'publish';
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Waits until the wall clock reads a later second than the last start's: t is in whole seconds
 * and the helper refuses a start that isn't newer. Never longer than a second in all, so a
 * phone clock that was set back can't stall a start.
 */
async function laterSecond() {
  const until = now() + SECOND_MS;
  for (;;) {
    const wait = Math.min(startDelayMs(lastStartS, Date.now()), until - now());
    if (!(wait > 0)) return;
    await sleep(wait);
  }
}

// ---- A session: from the tap to the reply ----
//
// A session is one object of handles, made at the tap and dropped at the ending. Every piece of
// work that waits for something is handed its session, and asks current(s) after each await
// before it touches anything: an ended session's work stops there.

const current = (s) => s === session;

/**
 * Stage 3, build step 2, reading 11: the pass the helper gave after a right code, in memory only,
 * as { p, since }. `since` is null while the session that got it is current; once it ends with no
 * bye either way, the time the page last heard from that link. The next session's state code
 * takes it, once, inside PASS_MS of that; any other first state of it drops it, and so does every
 * bye, the close and the page's going. Never logged, never in a note, never in the report.
 */
let pass = null;
/** The page gives a pass back only this long after the old link fell silent (the helper's is 90 s). */
const PASS_MS = 80_000;

/**
 * Stage 3, build step 2, Part P2: what belongs to the chain, a session of a tap and the ones the
 * page starts by itself after it. "Still there?" counts from the last real touch, not from a new
 * session (a pass is no touch), and the 500 MB note on mobile data shows once in a chain.
 */
let touchAt = -Infinity;
let dataNoted = false;
/** Development mode: the page's own "Still there?" in 10 s and 5 s, as the helper's still soon; and its end held back. */
let stillSoon = false;
let stillHeld = false;
/** Development mode's stand-in for the kind of network: 'wifi', 'mobile', or null for Chrome's own word. */
let kindOverride = null;

/** The kind of network now, as reading 19 says: 'wifi' or 'mobile'. */
const kindNow = () => (DEV && kindOverride ? kindOverride : networkKind(navigator.connection?.type));
/** "Still there?": asked this long after the last touch, and ended this long after it was asked. */
const stillAskMs = () => (DEV && stillSoon ? 10_000 : STILL_ASK_MS);
const stillEndMs = () => (DEV && stillSoon ? 5_000 : STILL_END_MS);
/** The session is an away one, linked, with the code right: the chain's rules apply. */
const awayUp = () => model.phase === 'up' && model.away && model.codeDone;

/** Ends the session with the why of an ending (see OUTCOMES in screen-view.js). */
const end = (why) => endSession({ type: 'end', why });

/** The handles and figures of one session. `at` is the tap; `fullScreen` settles once Chrome has answered that request. */
function newSession(at, fullScreen) {
  return {
    pairing, // the keys and channel names this session talks with
    forgot: false, // its ending forgot the pairing: the helper said it is gone, or the bond left none
    sid: newSid(),
    fullScreen,
    // Full screen is owed: back from the background out of it, or begun with no tap on this page
    // (begin's `owed`). The first touch takes it.
    refull: false,
    notes: newNotes(at), // development mode only
    ticker: null, tickAt: at,
    // The start: the stream on d, the replies read from it one after the other, the publish on its way.
    source: null, replies: Promise.resolve(), posting: null,
    // The link. ctl and fast are the first of each that the helper opened, for the whole session.
    pc: null, ctl: null, fast: null, stopFrames: null, wakeLock: null,
    // Its ending, for the step back to the wake app (armBack): kept once the link is closed, and
    // once full screen is left.
    hungUp: null, leftFull: null,
    // Control (stage 2): the session's inp, the newest the helper opened, while control isn't
    // off; the count of asks and the number of the one in flight; when ctl last had something;
    // the picture's size; the PC's double-click time; the sender, its timer and its frame; the
    // close watcher that takes Android Back while control isn't off, and the ⋯ panel's or Quick's while
    // it is open; the ups of armed modifiers a click or a drag holds until its button's up.
    inp: null, asks: 0, ask: null, ctlAt: -Infinity, size: { w: 0, h: 0 }, dblMs: DBL_MS,
    sender: SENDER_START, senderTimer: null, senderFrame: null, watcher: null, moreWatcher: null,
    clickUps: null, scrollUps: null,
    // The paste whose question is up: only its own answer types it.
    paste: null,
    // Lock PC went on ctl, and the helper's word that the PC did not lock is still to come.
    lockSent: false,
    // Clock exchanges: the pings on their way (id -> t0) and the last few that came back.
    pingTimer: null, nextPing: 1, quickPings: PINGS_AT_START, pings: new Map(), exchanges: [],
    // Figures for the pill and its sheet.
    statsTimer: null, statsBusy: false, arrived: 0, reading: null, figures: {},
    presented: 0, frameCount: null, frame: null, samples: [], pcStats: null,
    // Tap to picture (stage 2): the newest tap still on its way, { at, epoch, number, t }, and the
    // samples taken, { at, ms }.
    tap: null, taps: [],
    // The bond in flight (stage 2), in the bond's own session; null in every other.
    bond: null,
    // Stage 3: a form 2 start went, so a form 2 offer may be taken; the path's word the helper said.
    form2: false, path: null,
    // Stage 3, build step 2: the offer's away (true, false, or null for a form 1 offer), for the
    // words of a link that never comes up.
    away: null,
    // Part P2: the try of a session the page started by itself (0 for a tap's), when it may go,
    // and its timer while it waits; when this session last told the helper of a touch; when
    // "Still there?" was asked (null: not asked); the helper's megabytes; and a yes to Full on
    // mobile data, asked once a session.
    retry: 0, tryAt: at, goTimer: null, touchSent: -Infinity, stillAt: null, mb: null, fullOk: false,
  };
}

/** Why a start can't be tried at all, found without spending a message; or null. */
function refusal(wall) {
  if (navigator.onLine === false) return 'offline';
  const may = mayStart(readCounts(wall), wall);
  if (may !== 'ok') return may;
  return rateUntil > wall ? 'rate' : null;
}

/** Runs one piece of a start. Whatever it throws ends the session with `why`, if it is still this session. */
function step(s, why, work) {
  new Promise((resolve) => {
    resolve(work());
  }).catch(() => {
    if (current(s)) end(why);
  });
}

/**
 * The main button, as the view named it. A tap with no record behind it can only scan. On its way
 * back to the wake app the page starts nothing.
 */
function onMain(button) {
  if (goingBack()) return;
  if (button === 'scan' || !pairing) scan();
  else if (recordKind(pairing) === 'needed') startBond();
  else startSession();
}

/**
 * The tap on View screen, View again or Try again. An unbonded record can't view: whatever the
 * button said, its tap can only finish the pairing.
 */
function startSession() {
  if (pairing && recordKind(pairing) === 'needed') startBond();
  else begin(false);
}

/**
 * The tap on Finish pairing, or on a failed bond's Try again (stage 2, "The one-time bond"): a
 * session as startSession's, with no full screen and no orientation asked, since the bond runs as a
 * card, upright. An unbonded record whose 10 minutes are over is deleted here, and no start
 * goes out.
 */
function startBond() {
  if (session || !pairing || recordKind(pairing) !== 'needed') return;
  if (windowOver(pairing.scanned, Date.now())) {
    stopScanner();
    pairingOver();
    return;
  }
  begin(true);
}

/**
 * Begins a session with the pairing in use: a viewing one, or with `bonding` the bond's own.
 * Stage 3, Part P2: `retry` 1 to TRIES is a session the page starts by itself (reading 18), which
 * waits `wait` ms for its turn before its stream opens. It asks for no full screen: it is in no
 * tap, and the one before it kept the page in full screen. `owed` is a session begun by the tap in
 * the wake app: a tap's session in all but full screen, which Chrome grants only inside a touch on
 * this page, so the first one takes it (onFirstTouch). An app that runs in full screen owes none.
 */
function begin(bonding, retry = 0, wait = 0, owed = false) {
  if (session || !pairing) return;
  stopScanner(); // A scan still waiting for its camera gives up.
  const at = now();
  // `asked` comes before every check: the reducer takes an ending only inside a session.
  // `unseen`: a try can begin while the app is away. Only the lock line waits for the return then.
  if (!dispatch({ type: 'asked', at, retry, wait: wait > 0, unseen: document.hidden })) return;
  dropBack(); // The owner stays: a step home still waiting is never taken.
  setHomeward(false);
  // A tap starts a new chain: the tap is a touch, and the 500 MB note may show again.
  if (retry === 0) {
    touchAt = at;
    dataNoted = false;
  }
  const refused = wait > 0 ? null : refusal(Date.now());
  // Chrome grants full screen only inside the tap, so it is asked for here and not waited for.
  // A start that is refused before it spends anything stays as it is: its words are on a card.
  // So does the bond's session.
  const later = owed && !appIsFull();
  const s = newSession(at, refused || bonding || retry > 0 || later ? Promise.resolve() : enterFullScreen());
  s.refull = later;
  s.retry = retry;
  s.tryAt = at + wait;
  if (bonding) s.bond = newBond();
  session = s;
  if (DEV) devSession = s;
  s.ticker = setInterval(() => tick(s), TICK_MS);
  if (refused) end(refused);
  else if (wait > 0) s.goTimer = setTimeout(() => go(s), wait);
  else step(s, 'stream', () => listen(s));
}

/** A try's turn has come: it is refused as a tap's start would be, or its stream opens. */
function go(s) {
  s.goTimer = null;
  if (!current(s) || !dispatch({ type: 'go', at: now() })) return;
  const refused = refusal(Date.now());
  if (refused) end(refused);
  else step(s, 'stream', () => listen(s));
}

/**
 * Reading 18: the page starts a new session by itself, in an away session after the code, on a
 * change of network or 5 s of silence while online. The old one ends with no bye, so its pass
 * lives on; control ends with it, and the new link asks for none.
 */
function reconnect(s) {
  if (!current(s) || s.bond || !awayUp() || model.hidden) return;
  endSession({ type: 'end', why: 'silence' }, false, true);
  begin(false, 1);
}

/**
 * Pane check fix (fault 1): the old link of a reconnect, held open with no bye and no hang-up. A
 * hang-up is an ending the helper reads as the chain's end: it voids the pass and pays the lock.
 * The helper ends the old link itself when it takes the new start (`replaced`), so the page closes
 * it only REPLACED_WAIT_MS after the new start went out, or when the session after it ends, or at a
 * newer reconnect. The held link's own handlers are a past session's: they do nothing.
 */
let heldLink = null;
const REPLACED_WAIT_MS = 2000;

/** Holds `pc`, the old link of a reconnect. One held before it goes now. */
function holdLink(pc) {
  dropHeldLink();
  if (pc) heldLink = { pc, timer: null };
}

/** The held link closes, if there is one. */
function dropHeldLink() {
  if (!heldLink) return;
  clearTimeout(heldLink.timer);
  const { pc } = heldLink;
  heldLink = null;
  try {
    pc.close();
  } catch {
    // Closed already.
  }
}

/** The new start is out: the held link closes REPLACED_WAIT_MS later. */
function startOut() {
  if (heldLink && heldLink.timer === null) heldLink.timer = setTimeout(dropHeldLink, REPLACED_WAIT_MS);
}

/** Chrome says the network changed, or the phone is online again. */
function networkChanged() {
  if (session) reconnect(session);
}

/** The session's clock: ends the session when one of the page's waits has run out, and draws. */
function tick(s) {
  if (!current(s)) return;
  const at = now();
  // A refusal of the bond is being held for the helper's bye (see bondRefused). Its moment
  // over, the session ends with the refusal's card. Nothing else is decided meanwhile.
  if (s.bond?.refused) {
    if (at - s.bond.refusedAt >= BOND_NO_WAIT_MS) end(s.bond.refused);
    return;
  }
  const late = at - s.tickAt > LATE_TICK_MS;
  s.tickAt = at;
  // A late tick comes from a page that was frozen or throttled. What arrived meanwhile is still
  // waiting to be read, so this tick only notes the time, and the next one decides.
  const why = late ? null : expired(model, at);
  if (why) {
    end(why);
    return;
  }
  // Stage 3, Part P2: an away link silent for 5 s while the phone is online: a new session by itself.
  // The return from the background starts the silence clock again (visible sets heardAt).
  if (!late && awayUp() && !model.hidden && navigator.onLine !== false && at - model.heardAt >= QUIET_RETRY_MS) {
    reconnect(s);
    return;
  }
  if (!late && stillDue(s, at)) return;
  // Stage 3: no reply 4 s after a form 2 start that may fall back. Told at once, so it goes once.
  if (!late && fallBackDue(model, at)) fallBack(s, at);
  // The bond's own waits (stage 2). 'close' is the one after the bond is kept: no failure.
  const over = late || !s.bond ? null : bondExpired(model, at, at - s.ctlAt < CTL_FRESH_MS);
  if (over) {
    endSession(over === 'close' ? { type: 'close' } : { type: 'end', why: over });
    return;
  }
  // An ask's wait that ran out gives the ask up. It never ends the session.
  const lost = late ? null : controlExpired(model, at, at - s.ctlAt < CTL_FRESH_MS);
  if (lost) dropControl(s, lost, at);
  // Control held since the app was away, and the helper didn't turn it on again in time: the page
  // gives the grant up, with today's note, and is in view only.
  if (!late && heldExpired(model, at)) dropControl(s, 'background', at);
  // Unlock is free again when no answer came in its time.
  if (!late && model.unlock !== 'idle') dispatch({ type: 'unlock_over', at });
  // A note whose time is up goes. Drawn either way: the Stalled mark comes and goes by the clock, and
  // the lock line goes by it.
  dispatch({ type: 'note_over', at });
}

/** Opens the stream on the down channel. The start is published once it is open. */
function listen(s) {
  const source = new EventSource(`${NTFY}/${s.pairing.d}/sse`);
  s.source = source;
  // ntfy also sends an event named open, and a stream that dropped opens again: the model
  // takes the first, and only that one sends the start.
  source.onopen = () => {
    if (!current(s) || !dispatch({ type: 'stream_open', at: now() })) return;
    mark(s, 'streamOpen');
    step(s, 'publish', () => sendStart(s));
  };
  // Before it has opened, an error means the service can't be reached. After that the stream
  // tries again by itself, and the page's waits decide.
  source.onerror = () => {
    if (current(s) && model.step === 'stream') end('stream');
  };
  // One at a time, in the order they came: the first reply to pass every check wins.
  source.onmessage = (event) => {
    s.replies = s.replies.then(() => onReply(s, event.data)).catch(() => {});
  };
}

async function sendStart(s) {
  await laterSecond();
  if (!current(s)) return;
  // An unbonded record is never used for a start once its 10 minutes are over, also when they
  // ended while the stream was opening. The ending forgets the record.
  if (s.bond && windowOver(s.pairing.scanned, Date.now())) {
    end('pairing_over');
    return;
  }
  const t = nowS();
  lastStartS = t;
  // Stage 3: form 2 for a bonded record, once with a fall back while the helper's form isn't known.
  const { form, fallBack: mayFall } = startForm({
    kind: recordKind(s.pairing), known: helperKnown ?? knownOf(s.pairing), oldForm: OLD_FORM, missed: yesMissed,
  });
  s.form2 = form === 2; // Before the publish: the offer can come back before its call returns.
  const body = await seal(s.pairing.up, 'up', startText(s.sid, t, form));
  if (!current(s)) return;
  if (body !== null) noteSize(s, 'start', body);
  const sent = body === null ? 'publish' : await publish(s, body);
  if (!current(s)) return;
  if (sent === 'ok') {
    startOut();
    mark(s, 'startSent');
    s.went = { form, fallBack: mayFall }; // How it went: an ending with no reply may undo a kept yes for this visit.
    if (s.notes) s.notes.forms.push(form);
    dispatch({ type: 'start_sent', at: now(), fallBack: mayFall });
  } else if (model.step === 'start') {
    end(sent);
  }
  // Otherwise a reply came back before this call returned, and has moved the model on: a
  // session with its reply in hand is not ended for what the publish says.
}

/**
 * Stage 3, reading 14: the page's one try of form 2 has had no reply in 4 s, so the helper may be
 * an older one, which drops form 2 unread. The start goes again in form 1, with the same sid and a
 * newer t, and the wait for the reply starts again. A new helper that is only slow refuses this
 * one as replayed and answers the first: whichever offer comes for the sid is taken. It costs one
 * message of the day's count, and goes only while the answer can still go after it; else the first
 * wait runs on. Nothing it meets on the way ends the session: the waits decide.
 */
function fallBack(s, at) {
  const wall = Date.now();
  const sending = mayFallBack(readCounts(wall), wall) === 'ok' && rateUntil <= wall;
  dispatch({ type: 'fell_back', at, sent: sending });
  if (sending) sendFallBack(s).catch(() => {});
}

async function sendFallBack(s) {
  await laterSecond();
  if (!current(s) || model.phase !== 'asking') return;
  const t = nowS();
  lastStartS = t;
  const body = await seal(s.pairing.up, 'up', startText(s.sid, t, 1));
  if (!current(s) || body === null || model.phase !== 'asking') return;
  const sent = await publish(s, body);
  if (current(s) && sent === 'ok' && s.notes) s.notes.forms.push(1);
}

/** One message on the stream. Junk is dropped and never uses up the turn. */
async function onReply(s, data) {
  if (!current(s)) return;
  const body = bodyOf(data);
  const plain = body === null ? null : await open(s.pairing.down, 'down', body);
  if (!current(s) || plain === null) return;
  const message = parseDown(plain);
  // The page waits for its reply from the moment the start may be out: the helper's reply can
  // come back before the publish's own call has returned.
  const waiting = model.phase === 'asking' && model.step !== 'stream';
  if (!acceptReply(message, { nowS: nowS(), sid: s.sid, waiting, form2: s.form2 })) return;
  mark(s, 'reply');
  startOut();
  dispatch({ type: 'start_sent', at: now() }); // A reply to this start shows that it went out.
  if (message.y === 'no') {
    endSession({ type: 'no', r: message.r });
    return;
  }
  noteSize(s, 'offer', body);
  s.away = typeof message.away === 'boolean' ? message.away : null;
  s.source.close(); // Nothing more is expected on the stream; left open, it would try again for ever.
  dispatch({ type: 'offer', at: now() });
  // Development mode's badoffer changes the offer after it is opened: the link must then fail.
  step(s, 'link', () => link(s, BAD_OFFER ? spoil(message.sdp) : message.sdp));
}

// ---- A session: the link ----

/** Resolves when Chrome has gathered its addresses, or after `ms`, whichever comes first. */
function gathered(pc, ms) {
  if (pc.iceGatheringState === 'complete') return Promise.resolve();
  return new Promise((resolve) => {
    const done = () => {
      pc.removeEventListener('icegatheringstatechange', check);
      resolve();
    };
    const check = () => {
      if (pc.iceGatheringState === 'complete') done();
    };
    pc.addEventListener('icegatheringstatechange', check);
    setTimeout(done, ms);
  });
}

/** Resolves once `channel` has handed everything it holds to the link, or after `ms`. */
function drained(channel, ms) {
  const until = now() + ms;
  return new Promise((resolve) => {
    const check = () => (channel.bufferedAmount === 0 || now() >= until ? resolve() : setTimeout(check, 20));
    check();
  });
}

/** Takes the helper's offer and makes the answer, with Chrome's addresses in it. It touches only its own connection. */
async function applyOffer(pc, sdp) {
  await pc.setRemoteDescription({ type: 'offer', sdp });
  await pc.setLocalDescription(await pc.createAnswer());
  await gathered(pc, GATHER_WAIT_MS);
}

/** The offer is in: build the connection, answer, and publish the answer. Anything thrown here ends with `link`. */
async function link(s, sdp) {
  // No public address server: the link is made between two addresses at home.
  const pc = new RTCPeerConnection({ iceServers: [] });
  s.pc = pc;
  // Chrome calling the link failed or disconnected never ends a session: it links again by
  // itself as soon as the path is back. Only the page's own waits end one, and its return from
  // the background (cameBack).
  pc.onconnectionstatechange = () => {
    if (current(s) && pc.connectionState === 'connected') heardFrom(s);
  };
  pc.ontrack = (event) => {
    if (!current(s) || s.bond) return; // A bond's link has no picture: none is taken from it.
    try {
      event.receiver.jitterBufferTarget = 0; // Show each frame as soon as it is whole.
    } catch {
      // An older Chrome: the picture comes with its usual buffer.
    }
    setPicture(event.streams[0] ?? new MediaStream([event.track]));
  };
  pc.ondatachannel = (event) => wireChannel(s, event.channel);
  // The first picture is a frame that Chrome showed, as onFrames reports it, and nothing else:
  // no track event, no state of the video element and no statistic stands in for it.
  if (!s.bond) s.stopFrames = onFrames((_, frame) => onFrame(s, frame));

  await within(applyOffer(pc, sdp), APPLY_WAIT_MS);
  if (!current(s)) return;
  // Development mode's badanswer changes the answer before it is sealed: the link must then fail.
  const answer = BAD_ANSWER ? spoil(pc.localDescription.sdp) : pc.localDescription.sdp;
  const body = await seal(s.pairing.up, 'up', answerText(s.sid, nowS(), answer));
  if (!current(s)) return;
  if (body === null) {
    end('too_large'); // Nothing is published.
    return;
  }
  noteSize(s, 'answer', body);
  const sent = await publish(s, body);
  if (!current(s)) return;
  if (sent === 'ok') {
    mark(s, 'answerSent');
    dispatch({ type: 'answer_sent', at: now() });
  } else if (model.phase === 'linking') {
    end(sent);
  }
  // Otherwise the helper took the answer from ntfy and linked before this call returned: a
  // session that is linked is not ended for what the publish says.
}

/**
 * Something arrived from the PC over the link. The first arrival is the link coming up: told
 * once, and before the event that showed it. Every arrival starts the silence clock again.
 * Returns the time it was noted at.
 */
function heardFrom(s) {
  const at = now();
  if (dispatch({ type: 'linked', at })) {
    mark(s, 'linked');
    s.statsTimer = setInterval(() => {
      everySecond(s).catch(() => {});
    }, SECOND_MS);
  }
  heard(s, at);
  return at;
}

/** The silence clock starts again. Development mode notes how long the silence before it was. */
function heard(s, at) {
  if (s.notes && model.phase === 'up' && !model.hidden) s.notes.silence = Math.max(s.notes.silence, at - model.heardAt);
  dispatch({ type: 'heard', at });
}

/** Sends one text on ctl, if it is open. True when the channel took it. */
function say(s, text) {
  if (s.ctl?.readyState !== 'open') return false;
  try {
    s.ctl.send(text);
    return true;
  } catch {
    return false; // The link is going; the page's waits will say so.
  }
}

/**
 * The helper opens every channel: ctl carries JSON texts, fast the pointer's place as bytes, and
 * inp (stage 2) the input, a new one for each grant. All three are pinned: ctl and fast are the
 * first of each label the helper opened, held by the channel itself (and so by its id) for the
 * whole session, and a later one with the same label is never wired. inp is taken by takeInp.
 * The page never opens a channel itself.
 */
function wireChannel(s, channel) {
  if (!current(s)) return;
  // A channel that reads open proves nothing: it still reads open after the link is gone. So
  // open only starts the pings. "Something arrived" is a message, a shown frame, or the
  // transport's counts moving.
  if (channel.label === 'ctl') {
    if (s.ctl) return;
    s.ctl = channel;
    channel.onopen = () => ctlOpened(s);
    channel.onmessage = (event) => onCtl(s, event.data);
    if (channel.readyState === 'open') ctlOpened(s);
  } else if (channel.label === 'fast') {
    if (s.fast) return;
    s.fast = channel;
    channel.binaryType = 'arraybuffer'; // readFast reads bytes, not a Blob.
    channel.onmessage = (event) => onFast(s, event.data);
  } else if (channel.label === 'inp') {
    takeInp(s, channel);
  }
}

/**
 * inp, as "Which channel is inp" says. No grant, no channel: one that comes while control is off
 * is never taken. Otherwise the newest takes the place, and an older one is forgotten: its
 * messages and its close are ignored, so the late close of a given-up ask's channel can't end a
 * newer grant, as long as it arrived before the newer one. One that arrives after it (its
 * opening lost and sent again) can't be told apart: it takes the place, and its close ends the
 * grant, which fails safe. Its open and close go to the reducer, its messages to the sender.
 */
function takeInp(s, channel) {
  if (model.control === 'off') return;
  s.inp = channel;
  channel.binaryType = 'arraybuffer'; // The answers are read as bytes, not a Blob.
  const mine = () => current(s) && s.inp === channel;
  channel.onopen = () => {
    if (mine()) controlEvent(s, { type: 'inp_open', at: now() });
  };
  channel.onclose = () => {
    if (mine()) inpClosed(s);
  };
  channel.onmessage = (event) => {
    if (!mine()) return;
    const at = heardFrom(s);
    feed(s, { type: 'answer', bytes: event.data, at });
  };
  if (channel.readyState === 'open') channel.onopen();
}

/** The session's inp closed under it: control that was on is off, and the page says so with ctl_end. */
function inpClosed(s) {
  const wasOn = model.control === 'on';
  s.inp = null;
  controlEvent(s, { type: 'inp_closed', at: now() });
  if (wasOn) say(s, CTL_END_TEXT);
}

function ctlOpened(s) {
  if (!current(s) || s.pingTimer !== null) return;
  // A page that was hidden before there was a channel to say so on says it now.
  if (model.hidden) say(s, PAUSE_TEXT);
  ping(s);
}

/** One clock exchange, and the timer for the next: five 200 ms apart, then one every 2 s. */
function ping(s) {
  if (!current(s)) return;
  const id = s.nextPing;
  s.nextPing += 1;
  if (s.quickPings > 0) s.quickPings -= 1;
  s.pingTimer = setTimeout(() => ping(s), s.quickPings > 0 ? PING_START_GAP_MS : PING_EVERY_MS);
  const t0 = now();
  if (!say(s, pingText(id, t0))) return;
  s.pings.set(id, t0); // pingText rounds t0 for the wire; the exchange is worked out with this one.
  if (s.pings.size > 2 * EXCHANGES) s.pings.delete(s.pings.keys().next().value); // Unanswered ones don't pile up.
}

function onCtl(s, data) {
  if (!current(s)) return;
  const at = heardFrom(s); // Any message is something arriving, whether or not the page can read it.
  // The first message after a gap on ctl starts an ask's wait again from zero.
  const gap = at - s.ctlAt >= CTL_FRESH_MS;
  s.ctlAt = at;
  if (gap) dispatch({ type: 'ctl_fresh', at });
  const message = parseCtl(data);
  switch (message?.y) {
    case 'hello':
      if (s.bond) {
        // A bond's link has no picture. Of hello it takes one thing: whether the helper can do
        // control. One that can't is older than the bond, and is asked for nothing.
        if (message.ctl === undefined) {
          end('bond_old');
          break;
        }
        dispatch({ type: 'can', can: 'yes' });
        bondAsk(s);
        break;
      }
      learnForm(s, message.away === 1); // Stage 3: whether this helper reads form 2.
      setHdrNote(message.hdr); // A monitor in HDR mode: the page says colours may look washed out.
      setDesktop({ w: message.w, h: message.h });
      if (s.notes) s.notes.hello = { w: message.w, h: message.h };
      // Stage 2: whether the helper can do control, and the size the sender's places are kept in.
      s.size = { w: message.w, h: message.h };
      // With it, whether the helper knows lock_open: without that there is no Unlock.
      dispatch({ type: 'can', can: message.ctl === undefined ? 'old' : 'yes', lock: message.lock === 1 });
      syncSender(s, at);
      break;
    case 'state':
      // A stage 1 record at a helper that waits for a bond: its 10 minutes are long over. The
      // session ends here, and the record is forgotten with it.
      if (message.s === 'unbonded' && model.bond === 'old') {
        end('pairing_over');
        break;
      }
      // A lock ends control: what is held is let go first. With live, d says which of Windows' own
      // screens is in the picture (full access, build step 3); a helper before 0.4.0 sends none.
      controlEvent(s, { type: 'state', s: message.s, d: message.d, at });
      if (s.notes) s.notes.states = [...s.notes.states, message.s].slice(-STATES_KEPT);
      if (s.bond) bondAsk(s);
      // Stage 3: the helper waits for the away code. A pass from the session before goes in its
      // place; a first state of any other kind is a session that needs none, and the pass goes.
      if (message.s === 'code') givePass(s);
      else if (pass && pass.since !== null) pass = null;
      break;
    case 'code':
      // Stage 3: the answer to the code or the pass, in an away session only.
      if (s.bond || !model.away) break;
      if (!message.ok) {
        dispatch({ type: 'code_no', at });
        break;
      }
      // After a code the note says what the owner should know; after a pass it was said already.
      dispatch({ type: 'code_ok', at, note: model.passTry ? '' : codeRightNote(message) });
      if (model.codeDone) chooseMode(s); // Part P2: the helper starts every away session in Saver.
      break;
    case 'mode':
      // Part P2: the mode in force, as the helper says it; the reducer takes it in an away session only.
      if (!s.bond) dispatch({ type: 'away_mode', m: message.m });
      break;
    case 'data':
      // Part P2: in an away session after the code only.
      if (!s.bond && awayUp()) onData(s, message.mb, at);
      break;
    case 'pass':
      // Stage 3: kept for the next session, in an away session after the right code only.
      if (!s.bond && model.away && model.codeDone) pass = { p: message.p, since: null };
      break;
    case 'ctl_state':
      dispatch({ type: 'ctl_state', bonded: message.bonded, allow: message.allow });
      if (s.bond?.kept) {
        // The helper has taken bond_kept and ticked Allow control: the bond's session is done.
        if (message.bonded === true) endSession({ type: 'close' });
      } else if (s.bond) {
        s.bond.unbonded = message.bonded === false;
        bondAsk(s);
      }
      break;
    // The bond's messages (stage 2), in a bond's session only; one out of its place is dropped.
    case 'bond_nonce':
      if (s.bond) bondNonce(s, message.n, at);
      break;
    case 'bond_show':
      if (s.bond) bondShow(s, message.s, at);
      break;
    case 'bond_key':
      // The secret's bytes never outlive a message that is dropped.
      if (s.bond) bondKey(s, message, at);
      else message.k.fill(0);
      break;
    case 'bond_no':
      // A refusal of a bond the page asked for. Before bond_ask there is none to refuse, and
      // after bond_key the helper has none to give.
      if (s.bond?.asked && !s.bond.keyed) bondRefused(s, whyOfBondNo(message.r, model.bondStep), at);
      break;
    case 'grant':
      // An answer to an ask the page gave up is dropped by its number, with no ctl_end: one went
      // when it gave that ask up, and a second could end the newer grant.
      if (message.a !== s.ask) break;
      s.ask = null; // Answered.
      s.dblMs = message.dbl ?? DBL_MS;
      setDoubleClickMs(s.dblMs);
      controlEvent(s, { type: 'ctl_granted', g: message.g, dblMs: s.dblMs, at });
      break;
    case 'ctl_no':
      if (message.a !== s.ask) break;
      controlEvent(s, { type: 'ctl_no', why: whyOfCtlNo(message.r), at });
      // busy: the helper holds a grant, or an ask, that this page doesn't know. ctl_end ends it.
      if (message.r === 'busy') say(s, CTL_END_TEXT);
      break;
    case 'control':
      // The reducer takes it only for the grant the page took (grantNo).
      controlEvent(s, {
        type: 'ctl_control', on: message.on, g: message.g, epoch: message.e, why: message.r, keep: message.keep, at,
      });
      break;
    case 'shape':
      setShape(message);
      break;
    case 'stats':
      s.pcStats = message;
      break;
    case 'path':
      // Stage 3: the helper's word for how the link goes, shown as its label at once. A bond's
      // link has no pill, and ?oldform is a page from before the label.
      if (s.bond || OLD_FORM) break;
      s.path = pathAfter(s.path, message.k);
      if (s.notes) s.notes.path = s.path;
      dispatch({ type: 'path', k: message.k }); // Stage 3, build step 2: direct makes the session away.
      drawPill(s, at);
      break;
    case 'lock_pc':
      // Full access, build step 2: the PC did not lock 2 s after Lock PC. Taken once, and only
      // after this session sent Lock PC; any other is dropped, as a text the page can't read.
      if (!s.lockSent) break;
      s.lockSent = false;
      dispatch({ type: 'lock_failed', at });
      break;
    case 'lock_open':
      // The answer to Unlock. The reducer takes it only while a tap waits for one; any other is
      // dropped. After a yes the page does nothing more: the helper's next state brings the picture.
      if (message.ok) dispatch({ type: 'unlock_ok' });
      else dispatch({ type: 'unlock_no', why: whyOfUnlockNo(message.r), at });
      break;
    case 'end_lock':
      // Whether the PC locks at the end; the reducer takes it in an away session after the code only.
      if (!s.bond) dispatch({ type: 'end_lock', on: message.on, at });
      break;
    case 'pong': {
      const t0 = s.pings.get(message.id);
      if (t0 === undefined) break;
      s.pings.delete(message.id);
      s.exchanges = keepExchange(s.exchanges, exchange(t0, message.t1, at));
      break;
    }
    case 'bye': {
      // The helper said bye first: the page doesn't say it back. unpaired, and stage 2's expired,
      // forget the stored pairing: endSession does that for every ending that leaves no record.
      const why = whyOfBye(message.r);
      pass = null; // Never after a bye (stage 3).
      // After a refusal that is being held (see bondRefused) only a bye that says the pairing
      // is gone changes the card. Any other is the helper going, and the refusal's card stays.
      const held = s.bond?.refused;
      endSession({ type: 'end', why: held && !FORGETS.includes(why) ? held : why }, false);
      break;
    }
    default:
      // A text the page can't read is dropped.
  }
}

/**
 * Stage 3: the helper asked for the code. A pass kept from the session before goes in its place,
 * once, inside PASS_MS of that session's end; it is gone either way. Else the keypad shows.
 */
function givePass(s) {
  if (!pass || pass.since === null) return;
  const { p, since } = pass;
  pass = null;
  const atKeypad = model.away && model.helper === 'code' && !model.codeDone && !model.passTry;
  if (!atKeypad || now() - since >= PASS_MS) return;
  const text = passText(p);
  if (text !== null && say(s, text)) dispatch({ type: 'pass_sent', at: now() });
}

/**
 * Stage 3: the keypad's six digits. They go on ctl as the code, once the model takes them (the
 * keypad not greyed), and are kept nowhere: not here, not in a note, not in the report.
 */
function onCode(digits) {
  const s = session;
  if (!s || s.bond) return;
  const text = codeText(digits);
  if (text === null || !dispatch({ type: 'code_sent', at: now() })) return;
  say(s, text);
}

// ---- Stage 3, build step 2, Part P2: the touch, "Still there?", the modes and the data ----

/**
 * Reading 15: a real touch, or a key, anywhere on the page. It starts "Still there?"'s clock again,
 * and in an away session after the code the helper is told, once in TOUCH_EVERY_MS at most.
 */
function onTouch() {
  const at = now();
  touchAt = at;
  const s = session;
  if (!s || s.bond || !awayUp() || at - s.touchSent < TOUCH_EVERY_MS) return;
  if (say(s, TOUCH_TEXT)) s.touchSent = at;
}

/**
 * "Still there?" in an away session after the code: asked once the last touch is STILL_ASK_MS
 * old, and the session ended with bye / idle STILL_END_MS after that with no answer. Yes is a
 * touch; End session closes; a question that went another way (Back, or the page closing it) is
 * asked again at the next tick. True when the session ended here.
 */
function stillDue(s, at) {
  if (s.bond || !awayUp()) return false;
  if (s.stillAt === null) {
    if (!model.hidden && at - touchAt >= stillAskMs()) askStill(s, at);
    return false;
  }
  if (at - s.stillAt < stillEndMs() || stillHeld) {
    if (!els.ask.open && !model.hidden) askStill(s, s.stillAt);
    return false;
  }
  end('idle');
  return true;
}

function askStill(s, since) {
  s.stillAt = since;
  showAsk(STILL_THERE, { yes: 'Yes', no: 'End session' }).then((yes) => {
    if (!current(s) || s.stillAt !== since) return;
    if (yes) {
      s.stillAt = null;
      onTouch();
    } else if (answeredNo()) {
      endSession({ type: 'close' });
    }
  });
}

/**
 * The ⋯ panel's switch (reading 19), in an away session after the code. Full on mobile data asks
 * first, once in a session; the helper's mode message then says the one in force.
 */
function onAwayMode(m) {
  const s = session;
  const text = modeText(m);
  if (!s || s.bond || !awayUp() || text === null) return;
  if (m !== 'full' || s.fullOk || kindNow() !== 'mobile') {
    say(s, text);
    return;
  }
  showAsk(FULL_ASK, { yes: 'Use Full', no: 'Cancel' }).then((yes) => {
    if (!yes || !current(s) || !awayUp()) return;
    s.fullOk = true;
    say(s, text);
  });
}

/** After the right code or a good pass: the mode is chosen anew for the network, Normal on Wi-Fi. */
function chooseMode(s) {
  if (kindNow() === 'wifi') say(s, modeText('normal'));
}

/** Reading 17: the chain's megabytes from the helper, in the stats line, and the note at 500 on mobile data. */
function onData(s, mb, at) {
  s.mb = mb;
  drawPill(s, at);
  if (dataNoted || mb < MOBILE_NOTE_MB || kindNow() !== 'mobile') return;
  dataNoted = true;
  dispatch({ type: 'ctl_note', text: mobileNote(MOBILE_NOTE_MB), ms: AWAY_NOTE_MS, at });
}

/** Development mode's stand-ins for the kind of network, and for "the network changed". */
function onNetwork(kind) {
  if (!DEV) return;
  if (kind === 'changed') networkChanged();
  else if (kind === 'wifi' || kind === 'mobile') kindOverride = kind;
  else if (kind === 'real') kindOverride = null;
}

/** The Test panel's command; still soon also brings the page's own "Still there?" to 10 s and 5 s. */
function onTest(text) {
  if (DEV && text === 'still soon') stillSoon = true;
  return postTest(text);
}

function onFast(s, data) {
  if (!current(s)) return;
  heardFrom(s);
  const place = readFast(data);
  if (!place) return;
  leadNow(now());
  movePointer(place);
}

/** Chrome showed a frame. `frame` is what requestVideoFrameCallback tells of it. */
function onFrame(s, frame) {
  if (!current(s)) return;
  // Chrome can call back without having shown a new frame, and then gives the count it gave
  // last time. That is no frame, and nothing that arrived. The count starts again with a new
  // source, so it is compared for being the same, not for being larger. A callback that gives
  // no count is taken as a frame.
  const count = typeof frame?.presentedFrames === 'number' ? frame.presentedFrames : null;
  if (count !== null && count === s.frameCount) return;
  s.frameCount = count;
  const at = heardFrom(s);
  const before = model.firstFrame;
  dispatch({ type: 'frame', at });
  s.presented = count ?? s.presented + 1;
  s.frame = { w: frame?.width, h: frame?.height };
  // The delay runs from the helper's capture to the phone's expected display. There is no
  // figure before the first clock exchange: frameDelayMs gives null, and keepSample drops it.
  const offset = bestExchange(s.exchanges)?.offset;
  s.samples = keepSample(s.samples, { at, ms: frameDelayMs(frame?.rtpTimestamp, frame?.expectedDisplayTime, offset) });
  tapShown(s, frame, at);
  if (!before && model.firstFrame) {
    // The picture went live.
    mark(s, 'firstFrame');
    buzz();
    stayAwake(s);
  }
}

/** Keeps the screen on while the picture is watched. Where the lock isn't there or is refused, the page carries on. */
async function stayAwake(s) {
  try {
    const lock = await navigator.wakeLock.request('screen');
    if (!current(s)) {
      letGo(lock);
      return;
    }
    letGo(s.wakeLock);
    s.wakeLock = lock;
  } catch {
    // No lock: the phone's own screen time-out applies.
  }
}

async function letGo(lock) {
  try {
    await lock?.release();
  } catch {
    // It was gone already.
  }
}

/** Once a second while linked: reads Chrome's statistics, and brings the pill and its sheet up to date. */
async function everySecond(s) {
  if (!current(s) || s.statsBusy) return;
  s.statsBusy = true;
  let stats = null;
  try {
    stats = await s.pc.getStats();
  } catch {
    // No reading this second.
  } finally {
    s.statsBusy = false;
  }
  if (!current(s)) return;
  const at = now();
  let arrived = 0; // Grows whenever anything at all arrives: video, data or a connection check.
  let video = null;
  for (const item of stats?.values() ?? []) {
    if (item.type === 'transport') arrived += item.bytesReceived ?? 0;
    else if (item.type === 'candidate-pair') arrived += (item.requestsReceived ?? 0) + (item.responsesReceived ?? 0);
    else if (item.type === 'inbound-rtp' && item.kind === 'video') video = item;
  }
  if (arrived > s.arrived) {
    s.arrived = arrived;
    heard(s, at);
  }
  // Size and frames a second come from the frames Chrome showed; the rest from its statistics.
  const reading = {
    at, frames: s.presented, bytes: video?.bytesReceived, decoded: video?.framesDecoded,
    decodeTime: video?.totalDecodeTime, bufferDelay: video?.jitterBufferDelay, bufferCount: video?.jitterBufferEmittedCount,
  };
  s.figures = {
    ...rates(s.reading, reading), dropped: video?.framesDropped, lost: video?.packetsLost, keyFrames: video?.keyFramesDecoded,
  };
  s.reading = reading;
  drawPill(s, at);
  if (els.sheet.open) setSheet(sheetOf(s));
}

/**
 * The pill, from the first picture on. Stage 3: also before it once the helper has said its path,
 * so its label shows while the picture is held back, as on an away link before the code.
 */
function drawPill(s, at) {
  if (!model.firstFrame && s.path === null) return;
  setPill(pillText({
    height: s.frame?.h, fps: s.figures.fps, delayMs: medianDelay(s.samples, at), mbps: s.figures.mbps, path: s.path,
    mb: awayUp() ? s.mb : null, // Part P2: the megabytes, in an away session after the code only.
  }));
}

/** The detail sheet's rows for a session, as it stands. */
function sheetOf(s) {
  const { decodeMs, bufferMs, dropped, lost } = s.figures;
  return sheetRows({
    decodeMs, bufferMs, dropped, lost,
    rttMs: bestExchange(s.exchanges)?.rtt, encMs: s.pcStats?.enc_ms, estBps: s.pcStats?.est, tapMs: tapFigure(s, now()),
  });
}

// ---- Tap to picture (stage 2) ----
//
// "Latency" in the stage 2 design. T0 is the lift's time stamp. The tap's up event has a number;
// the first answer whose `done` reaches it gives `t`, when the helper had injected it, in the
// frames' own unit. The first shown frame whose stamp is at or after `t` gives T2, when Chrome
// expects to show it. The sample is T2 - T0, both on the page's clock. One tap is timed at a
// time: a newer tap takes the place of one still on its way.

/**
 * A list the stage handed over with a lift's time stamp: when it holds a button's down and its
 * up, it is a tap, and its up's number is noted once the sender has issued it (numbers from
 * `from` on). Moves, drags and keys are not timed.
 */
function noteTap(s, items, liftAt, from) {
  if (!Number.isFinite(liftAt)) return;
  const downs = items.filter((item) => item?.type === 'button' && item.down === true).map((item) => item.button);
  if (!items.some((item) => item?.type === 'button' && item.down === false && downs.includes(item.button))) return;
  const up = s.sender.unconfirmed.find((u) => u.number >= from && u.event.kind === 'btn' && u.event.action === 0);
  if (up) s.tap = { at: liftAt, epoch: s.sender.epoch, number: up.number, t: null };
}

/** An answer of the tap's epoch whose `done` reaches the tap's up gives the tap its `t`. */
function tapAnswered(s, answer) {
  const tap = s.tap;
  if (!tap || tap.t !== null || !answer || answer.epoch !== tap.epoch || answer.done < tap.number) return;
  tap.t = answer.t;
}

/** A shown frame taken at or after the tap's `t` gives the sample. */
function tapShown(s, frame, at) {
  const tap = s.tap;
  if (tap?.t === null || tap?.t === undefined) return;
  const after = stampsApartMs(tap.t, frame?.rtpTimestamp);
  if (after === null || after < 0 || !Number.isFinite(frame?.expectedDisplayTime)) return;
  s.tap = null;
  s.taps = [...s.taps, { at, ms: frame.expectedDisplayTime - tap.at }].slice(-TAP_SAMPLES);
}

/** The figure: none while control is off or asking. */
const tapFigure = (s, at) => (model.control === 'on' ? tapDelayMs(s.taps, at) : null);

/** A tap on the pill opens its sheet. */
function onPill() {
  if (!session) return;
  setSheet(sheetOf(session));
  openSheet();
}

// ---- A session: control ----
//
// Stage 2's "Control on and off", "The grant" and "The page's sender". The model says what
// control is; this part does what goes with it: the ask and its number, ctl_end, inp, and the
// sender from screen-input.js on its clock, its packets out and its answers read back.

/**
 * Sends one of control's happenings through the reducer, with what goes around it: when control
 * goes from on to off, release first; after it, the haptic tick at each change between on and not
 * on, the ask and inp forgotten once control is off, the stage's input reset once the helper has
 * let go (control off, or its grant suspended), and the sender's epoch brought in line. Another
 * screen at the PC drops what was on its way to the one before (leaveDesk). True when the model
 * changed.
 */
function controlEvent(s, ev) {
  const before = model;
  const after = reduce(model, ev);
  if (after === before) return false;
  if (before.control === 'on' && after.control === 'off') release(s, ev.at ?? now());
  dispatch(ev);
  if (model.control === 'off') {
    s.ask = null;
    s.inp = null;
    s.tap = null;
    dropWatcher(s);
  }
  // The panel or Quick closed with it (control off, or its grant suspended): Back is no longer its.
  if (!model.more && !model.quick) dropMoreWatcher(s);
  if (before.epoch !== 0 && model.epoch === 0) {
    s.clickUps = null;
    s.scrollUps = null;
    resetInput();
  }
  if ((before.control === 'on') !== (model.control === 'on')) buzz();
  if (before.desk !== model.desk) leaveDesk(s, ev.at ?? now());
  syncSender(s, ev.at ?? now());
  return true;
}

/**
 * The PC went to another screen: the desktop, or one of Windows' own. Nothing meant for the one
 * before may reach this one: what still waits in the sender is dropped with a release of all, a
 * paste whose question is up is no longer asked, and a gesture half done is over. The UI empties
 * the typing boxes itself (deskChanged).
 */
function leaveDesk(s, at) {
  s.paste = null;
  s.clickUps = null;
  s.scrollUps = null;
  resetInput();
  if (s.sender.epoch !== 0) feed(s, { type: 'input', items: [{ type: 'rel' }], at });
}

/**
 * The page drops control by itself (the tool, Back, a wait that ran out): release, off with
 * `why`'s note, and ctl_end, so the helper never keeps a grant, or an ask, the page has dropped.
 */
function dropControl(s, why, at) {
  if (model.control === 'off') return;
  controlEvent(s, { type: 'ctl_off', why, at });
  say(s, CTL_END_TEXT);
}

/**
 * The Control tool and the lit chip. Off: the page asks, if the model lets it (a Live picture,
 * a helper that can, Allow control ticked; otherwise the note says why). An ask that goes also
 * asks for full screen and the orientation "any" again, and makes the close watcher that takes
 * Android Back: both only inside the tap. Asking or on: back to view only, the ask given up. A
 * session that has asked 65,535 times asks no more.
 */
export function onControl() {
  const s = session;
  if (!s) return;
  const at = now();
  if (model.control !== 'off') {
    dropControl(s, 'tap', at);
    return;
  }
  if (s.asks >= ASKS_MOST) return;
  if (!controlEvent(s, { type: 'ctl_tap', at }) || model.control !== 'asking') return;
  s.asks += 1;
  s.ask = s.asks;
  say(s, ctlAskText(s.ask));
  // The watcher first, inside the tap: Chrome's full screen request uses up the tap's activation.
  watchBack(s);
  // Back may have left full screen meanwhile, and the orientation with it. Not waited for. A
  // full screen still owed from a return is taken with it.
  s.refull = false;
  enterFullScreen();
}

/** A tool that asks for full screen itself, after its own close watcher: the first touch leaves it to its tap. */
const asksFullScreen = (target) => isIn(target, els.control, els.dockControl);

/**
 * A touch that leaves full screen owed to the next one: a ✕, where the page would take it and leave
 * it at once, and the away code's keypad, whose keys must not move under the finger.
 */
const leavesFullScreen = (target) => isIn(target, els.close, els.dockClose, els.keypad);

/** Whether `target` is one of the elements, or inside one. */
const isIn = (target, ...list) => list.some((el) => el === target || el?.contains?.(target));

/**
 * Any touch on the page, before the element under it hears it. Back from the background out of
 * full screen, or in a view the wake app's tap began, the first one takes full screen: Chrome
 * grants it only inside a touch. A touch on a ✕ or on the keypad is not it.
 */
function onFirstTouch(event) {
  const s = session;
  if (!s?.refull || asksFullScreen(event?.target) || leavesFullScreen(event?.target)) return;
  s.refull = false;
  if (document.fullscreenElement) return;
  // Kept on the session, so its ending waits for Chrome's answer before it leaves full screen.
  s.fullScreen = enterFullScreen();
}

/**
 * Makes the close watcher for Android Back while control isn't off: its close is onBack. It is
 * destroyed when control goes off, whichever way. Where Chrome has no CloseWatcher, or won't make
 * one, Back stays stage 1's.
 */
function watchBack(s) {
  dropWatcher(s);
  if (typeof globalThis.CloseWatcher !== 'function') return;
  try {
    const watcher = new globalThis.CloseWatcher();
    watcher.onclose = () => {
      if (s.watcher !== watcher) return;
      s.watcher = null;
      if (current(s)) onBack();
    };
    s.watcher = watcher;
  } catch {
    // None could be made: Back stays stage 1's.
  }
}

/** The close watcher's job is over: it is destroyed, and Back is stage 1's again. */
function dropWatcher(s) {
  const { watcher } = s;
  s.watcher = null;
  try {
    watcher?.destroy();
  } catch {
    // Already gone.
  }
}

/**
 * Android Back, from a close watcher: what backOf names. Quick or the ⋯ panel first; then control,
 * which the helper hears of with ctl_end. Stage 1's Back otherwise.
 */
export function onBack() {
  const s = session;
  const closes = s ? backOf(model) : null;
  if (closes === null) return;
  controlEvent(s, { type: 'back', at: now() });
  if (closes === 'control') say(s, CTL_END_TEXT);
}

/**
 * ⋯ in the dock or on the key row: the panel opens, while control is on (held too), or closes.
 * Opening makes its own close watcher, inside the tap, so Back closes the panel before it turns
 * control off.
 */
export function onMore(open) {
  openOver('more', open);
}

/** Quick in the dock or on the key row: as ⋯. Opening one shuts the other (the model's rule). */
export function onQuick(open) {
  openOver('quick', open);
}

/** The panel or Quick opens or closes: `type` is the model's event for it. */
function openOver(type, open) {
  const s = session;
  if (!s || typeof open !== 'boolean' || !dispatch({ type, open, at: now() })) return;
  if (model.more || model.quick) watchMore(s);
  else dropMoreWatcher(s);
}

/** The close watcher of the ⋯ panel or Quick, whichever is open: its close is onBack, which closes it. */
function watchMore(s) {
  dropMoreWatcher(s);
  if (typeof globalThis.CloseWatcher !== 'function') return;
  try {
    const watcher = new globalThis.CloseWatcher();
    watcher.onclose = () => {
      if (s.moreWatcher !== watcher) return;
      s.moreWatcher = null;
      if (current(s)) onBack();
    };
    s.moreWatcher = watcher;
  } catch {
    // None could be made: its button still closes it.
  }
}

/** The panel or Quick closed: its close watcher is destroyed. */
function dropMoreWatcher(s) {
  const watcher = s.moreWatcher;
  s.moreWatcher = null;
  try {
    watcher?.destroy();
  } catch {
    // Already gone.
  }
}

/**
 * A shortcut chip from Quick or the ⋯ panel, taken only while input is: exactly its own chord (chordOf),
 * the chip's modifiers armed for it and the locked ones left out, since they are down already.
 * The armed modifiers are dropped unused. The tail is emptied, and one tick.
 */
export function onChip(chip) {
  const s = session;
  if (!s || !Array.isArray(chip?.mods) || !chip.use) return;
  const at = now();
  const control = controlOf(model, at);
  if (control !== 'on') {
    if (control === 'held') refusedTick();
    return;
  }
  const mods = MOD_KEYS.map((m, i) => {
    if (model.mods[i] === 'l') return 'l';
    return chip.mods.includes(m) ? 'a' : '-';
  }).join('');
  const items = chordOf(mods, chip.use);
  recordInput(items);
  if (model.mods.includes('a')) dispatch({ type: 'mods_used' });
  emptyTail();
  feed(s, { type: 'input', items, at });
  buzz();
}

/** Ctrl+Alt+Del in the ⋯ panel is greyed: a tap says when it comes, and sends nothing. */
export function onCtrlAltDel() {
  if (!session) return;
  dispatch({ type: 'ctl_note', text: CAD_NOTE, ms: NOTE_MS, at: now() });
}

/** An item that only lets go of something: an up, or release all. These still go out while control is held. */
const lettingGo = (item) => item?.type === 'rel' || (item?.type === 'button' && item.down === false) ||
  (item?.type === 'key' && item.action === 'up');

/** A list from the hidden box or the key row: it holds text, a paste or a key's tap. A finger's lists hold none. */
const isTyping = (items) => items.some((item) => item?.type === 'text' || item?.type === 'paste' ||
  (item?.type === 'key' && item.action === 'tap'));

/**
 * A list of the input vocabulary, in desktop px, from the stage, the hidden box or the key row.
 * Taken while control is on. While it is held, ups and release all still go, and anything new is
 * refused with the refused tick: nothing piles up to be sent later. Off or asking: nothing.
 */
export function onInput(items, liftAt = null) {
  const s = session;
  if (!s || !Array.isArray(items)) return;
  recordInput(items);
  const at = now();
  const control = controlOf(model, at);
  if (isTyping(items)) {
    typingInput(s, items, control, at);
    return;
  }
  if (control === 'on') {
    const from = s.sender.next;
    feed(s, { type: 'input', items: withClickChord(s, items), at });
    noteTap(s, items, liftAt, from);
    return;
  }
  if (control !== 'held') return;
  const ups = items.filter(lettingGo);
  if (ups.length < items.length) refusedTick();
  if (ups.length > 0) feed(s, { type: 'input', items: withClickChord(s, ups), at });
}

/**
 * Typing, from the hidden box or the key row, while control is on: with the modifiers as they
 * are ("What goes as text and what as keys", typedItems), a use turning the armed ones off, and
 * the tail emptied where the PC may have typed other than the box holds. Held or off, nothing new
 * goes: the refused tick while held, and the tail emptied, so the box holds nothing the PC didn't
 * type. A paste into the box goes through the paste check, as Paste from phone.
 */
function typingInput(s, items, control, at) {
  if (control !== 'on') {
    if (control === 'held') refusedTick();
    emptyTail();
    return;
  }
  const out = items.filter((item) => item?.type !== 'paste');
  if (out.length > 0) {
    const typed = typedItems(out, model.mods);
    if (typed.used) dispatch({ type: 'mods_used' });
    feed(s, { type: 'input', items: typed.items, at });
    if (typed.empty) emptyTail(true);
  }
  for (const item of items) if (item?.type === 'paste') checkPaste(s, item.text);
}

/**
 * Paste from phone in the ⋯ panel, taken only while input is: the clipboard is read inside the
 * tap, since Chrome lets a page read it only then (it asks the owner once), and the text goes
 * through the paste check. Refused by Chrome, the note says so, with the refused tick. A clipboard
 * that comes when the PC shows another screen than at the tap is dropped.
 */
export function onPaste() {
  const s = session;
  if (!s) return;
  const control = controlOf(model, now());
  if (control !== 'on') {
    if (control === 'held') refusedTick();
    return;
  }
  const { desk } = model;
  let reading;
  try {
    reading = Promise.resolve(navigator.clipboard.readText());
  } catch (error) {
    reading = Promise.reject(error);
  }
  reading.then(
    (text) => {
      if (current(s) && model.desk === desk) checkPaste(s, text);
    },
    () => {
      if (!current(s)) return;
      refusedTick();
      pasteNote(CLIPBOARD_REFUSED);
    },
  );
}

/**
 * "Paste from phone" in the stage 2 design: pasteCheck's 'send' types the text at once, 'ask'
 * asks first (each line break goes as Enter), and 'too_long' is refused, with its note and the
 * refused tick. An empty clipboard says so. Only the answer to this paste's own question types it.
 */
function checkPaste(s, text) {
  if (typeof text !== 'string' || text === '') {
    pasteNote(CLIPBOARD_EMPTY);
    return;
  }
  const check = pasteCheck(text);
  if (check.verdict === 'too_long') {
    refusedTick();
    pasteNote(tooMuchNote(check.chars));
    return;
  }
  if (check.verdict === 'send') {
    sendPaste(s, text);
    return;
  }
  const paste = {};
  s.paste = paste;
  showAsk(pasteAsk(check), { yes: 'Type it', no: 'Cancel' }).then((yes) => {
    if (s.paste !== paste) return;
    s.paste = null;
    if (yes && current(s)) sendPaste(s, text);
  });
}

/** One of the paste's notes, for 4 s. */
function pasteNote(text) {
  dispatch({ type: 'ctl_note', text, ms: NOTE_MS, at: now() });
}

/**
 * A paste is typed as text, a line break as Enter, paced as the box's text is: typing, not the
 * PC's clipboard. It is no use of the armed modifiers. Taken only while input is: the tail is
 * emptied first, since the PC's caret moves with it.
 */
function sendPaste(s, text) {
  const at = now();
  const control = controlOf(model, at);
  if (control !== 'on') {
    if (control === 'held') refusedTick();
    return;
  }
  const items = [{ type: 'text', back: 0, text }];
  recordInput(items);
  emptyTail();
  feed(s, { type: 'input', items, at });
}

/**
 * Lock PC in the ⋯ panel: the question first, then control ends with why locked, release all
 * first as at every ending, and then lock_pc goes on ctl. The helper locks the PC and ends the
 * grant, so no ctl_end goes, and the note waits for the unlock, or for the helper's word that the
 * PC did not lock (full access, build step 2). Win+L itself is never sent as keys.
 */
export function onLock() {
  const s = session;
  if (!s || model.control !== 'on') return;
  showAsk(LOCK_ASK, { yes: 'Lock', no: 'Cancel' }).then((yes) => {
    if (!yes || !current(s) || model.control !== 'on') return;
    controlEvent(s, { type: 'ctl_off', why: 'locked', at: now() });
    say(s, LOCK_PC_TEXT);
    s.lockSent = true;
  });
}

/**
 * Unlock in the Locked view: lock_open goes on ctl once, when the model takes the tap (the button
 * there, and no tap waiting). It is no control: nothing of a grant is asked for or touched.
 */
function onUnlock() {
  const s = session;
  if (!s || s.bond || !dispatch({ type: 'unlock_sent', at: now() })) return;
  say(s, LOCK_OPEN_TEXT);
}

/**
 * A click or a drag is one use of the armed modifiers: they go down just before its button's
 * down and up just after its button's up, which may come in a later list (a drag's drop). A scroll
 * gesture is one use too: down just before its first wheel, up when it ends (onScrollEnd).
 */
function withClickChord(s, items) {
  const out = [];
  for (const item of items) {
    const opens = s.clickUps === null && s.scrollUps === null && model.mods.includes('a');
    if (opens && ((item?.type === 'button' && item.down === true) || item?.type === 'wheel')) {
      const chord = chordOf(model.mods, item);
      const at = chord.indexOf(item);
      out.push(...chord.slice(0, at + 1));
      if (item.type === 'wheel') s.scrollUps = chord.slice(at + 1);
      else s.clickUps = chord.slice(at + 1);
      dispatch({ type: 'mods_used' });
    } else if (item?.type === 'button' && item.down === false && s.clickUps !== null) {
      out.push(item, ...s.clickUps);
      s.clickUps = null;
    } else {
      out.push(item);
    }
  }
  return out;
}

/**
 * A scroll gesture ended: the armed modifiers it used go up. Letting go is never refused, so they
 * go while held too; with control off the helper has let go already.
 */
export function onScrollEnd() {
  const s = session;
  if (!s || s.scrollUps === null) return;
  const ups = s.scrollUps;
  s.scrollUps = null;
  const at = now();
  const control = controlOf(model, at);
  if (control === 'on' || control === 'held') feed(s, { type: 'input', items: ups, at });
}

/**
 * A tap on Ctrl, Alt, ⇧ or Win on the key row, taken only while input is. A modifier locked goes
 * down on the PC at once, and one no longer locked goes up (lockMoves); a new lock gives one tick.
 * Held, a tap that turns one off is still taken, since letting go is never refused; any other
 * gets the refused tick.
 */
export function onMod(m) {
  const s = session;
  if (!s || !MOD_KEYS.includes(m)) return;
  const at = now();
  const control = controlOf(model, at);
  if (control !== 'on' && control !== 'held') return;
  const before = model.mods;
  dispatch({ type: 'mod', m, at });
  if (model.mods === before) {
    if (control === 'held') refusedTick();
    return;
  }
  const moves = lockMoves(before, model.mods);
  // A key locked while a click or a scroll holds it down for its use stays down after that use.
  const locks = moves.filter((item) => item.action === 'down').map((item) => item.key);
  const kept = (ups) => (ups === null ? null : ups.filter((item) => !locks.includes(item.key)));
  s.clickUps = kept(s.clickUps);
  s.scrollUps = kept(s.scrollUps);
  if (moves.length > 0) feed(s, { type: 'input', items: moves, at });
  if (MOD_KEYS.some((_, i) => before[i] !== 'l' && model.mods[i] === 'l')) buzz();
}

/** The phone's keyboard opened or closed, as the visual viewport showed it. */
export function onKeyboard(open) {
  if (!session || typeof open !== 'boolean') return;
  dispatch({ type: 'keyboard', open, at: now() });
}

/** The hidden box's note: the phone's keyboard changed too much at once. */
export function onTypedNote(key) {
  if (!session || !Object.hasOwn(TYPED_NOTES, key)) return;
  dispatch({ type: 'ctl_note', text: TYPED_NOTES[key], ms: LONG_NOTE_MS, at: now() });
}

/** The ⋯ panel's Live | Compose switch. It lasts until the session ends. */
export function onTyping(typing) {
  if (!session) return;
  dispatch({ type: 'typing', typing, at: now() });
}

/**
 * The Compose line, from Send or Send ⏎: the line as text, then the Enter key with `enter`, never
 * a Backspace. It is no use of the armed modifiers; the locked ones are down anyway. Taken only
 * while input is: true when it went, so the line is emptied; held, the refused tick, and the line
 * stays. The tail is emptied, since the PC's caret moves. A line pasted into takes the paste
 * check's two guards: over PASTE_MOST it is refused with its note, and with a line break (each
 * goes as Enter) the paste's question comes first, and the answer is a promise of whether it went.
 * With no line break it goes at once, however long: the owner sees the line. On Windows' own
 * screens there is no Compose, and nothing of it goes.
 */
export function onCompose(line, enter) {
  const s = session;
  if (!s || typeof line !== 'string' || model.desk) return false;
  const items = [];
  if (line !== '') items.push({ type: 'text', back: 0, text: line });
  if (enter === true) items.push({ type: 'key', key: 'Enter', action: 'tap', count: 1 });
  if (items.length === 0) return false;
  const control = controlOf(model, now());
  if (control !== 'on') {
    if (control === 'held') refusedTick();
    return false;
  }
  const check = pasteCheck(line);
  if (check.verdict === 'too_long') {
    refusedTick();
    pasteNote(tooMuchNote(check.chars));
    return false;
  }
  if (check.breaks === 0) return sendCompose(s, items);
  const paste = {};
  s.paste = paste;
  return showAsk(pasteAsk(check), { yes: 'Type it', no: 'Cancel' }).then((yes) => {
    if (s.paste !== paste) return false;
    s.paste = null;
    return yes === true && current(s) && sendCompose(s, items);
  });
}

/** The Compose line's items go, if input is taken now. True when they went. */
function sendCompose(s, items) {
  const at = now();
  const control = controlOf(model, at);
  if (control !== 'on') {
    if (control === 'held') refusedTick();
    return false;
  }
  recordInput(items);
  emptyTail();
  feed(s, { type: 'input', items, at });
  return true;
}

/** Modifiers the helper let go of itself, as the sender found: the locked ones among them turn off. */
function letGoMods(before, after) {
  const keys = MOD_KEYS.filter((name) => before.includes(INP_KEYS[name]) && !after.includes(INP_KEYS[name]));
  if (keys.length > 0) dispatch({ type: 'mods_let_go', keys });
}

/** A finger moved the pointer: the phone leads for the next LEAD_MS (see `leads`). */
export function onLead() {
  if (!session) return;
  dispatch({ type: 'lead', at: now() });
}

/** The Pad | Touch switch. The mode lasts until the session ends. */
export function onMode(mode) {
  if (!session) return;
  dispatch({ type: 'mode', mode, at: now() });
}

/** Sends one packet on the session's inp, if it is open. */
function sendInp(s, bytes) {
  if (s.inp?.readyState !== 'open') return;
  try {
    s.inp.send(bytes);
    recordPacket(s, bytes);
  } catch {
    // The channel is going: its close says so.
  }
}

/**
 * The sender's epoch follows the model: the grant's epoch while control is on (held included),
 * 0 otherwise. A new epoch starts the sender clean; at 0 it sends nothing, and what was held is
 * forgotten without sending: the helper has released already. A new size keeps the place in it.
 * A new epoch is answered at once with one packet with no event (full access, build step 1), so
 * the helper's quiet time starts then and is over before a person can tap; never while hidden.
 */
function syncSender(s, at) {
  const epoch = model.control === 'on' ? model.epoch : 0;
  // A new epoch: the helper let go of everything, a click's modifiers too.
  if (epoch !== s.sender.epoch) {
    s.clickUps = null;
    s.scrollUps = null;
  }
  feed(s, { type: 'control', epoch, w: s.size.w, h: s.size.h, at, empty: !model.hidden });
}

/**
 * Runs the sender with one event: the packets go out, the answers are read back, its timers set.
 * Modifiers the helper let go of turn off, and a change it stopped empties the box's tail. What is
 * typed on one of Windows' own screens goes marked secret, so the sender forgets it once the PC
 * has confirmed it, and development mode doesn't count it.
 */
function feed(s, given) {
  const ev = given.type === 'input' && model.desk
    ? { ...given, items: given.items.map((item) => (TYPED_ITEMS.has(item?.type) ? { ...item, secret: true } : item)) }
    : given;
  const wasUnanswered = s.sender.unanswered;
  const heldKeys = s.sender.keys;
  const out = inpSender(s.sender, ev);
  s.sender = out.state;
  if (ev.type === 'input') noteSent(s, ev.items.filter((item) => item?.secret !== true));
  noteAnswer(s, out.answer);
  tapAnswered(s, out.answer);
  for (const bytes of out.send) sendInp(s, bytes);
  if (s.sender.unanswered !== wasUnanswered) dispatch({ type: 'inp_unanswered', on: s.sender.unanswered });
  readBack(s, out, ev.at);
  if (out.letGo) letGoMods(heldKeys, s.sender.keys);
  if (out.emptyTail) emptyTail();
  plan(s, out.due);
}

/**
 * What the sender heard or refused, on the page: the refused tick; the blocked and stuck flags of
 * the newest answer; then the notes of the refusals it told of, newest last, so they win (admin
 * is the blocked mark; another desktop has no note); and a let-go the helper made itself, unless
 * a refusal of this answer already says why something isn't held. An up the sender couldn't send
 * at epoch 0 is no refusal: the helper has let go already.
 */
function readBack(s, out, at) {
  if (out.refused.some((r) => r.why !== 'off')) refusedTick();
  if (out.answer?.blocked) dispatch({ type: 'ctl_blocked', at });
  // While the flag is set, and at least 8 s.
  if (out.answer?.stuck) dispatch({ type: 'ctl_note', text: CTL_WORDS.stuck.text, ms: CTL_WORDS.stuck.ms, at });
  for (const told of out.told) {
    refusedTick();
    if (told.reason === 'admin') {
      dispatch({ type: 'ctl_blocked', at });
      continue;
    }
    const note = noteOfRefusal(told.reason, told.event);
    if (note) dispatch({ type: 'ctl_note', text: note.text, ms: note.ms, at });
  }
  if (out.letGo && out.told.length === 0) dispatch({ type: 'ctl_note', text: CTL_WORDS.let_go.text, ms: CTL_WORDS.let_go.ms, at });
}

/**
 * The sender's clock: a timer for when it next wants to run, and a drawn frame while a move
 * waits, since a move alone goes only on a frame.
 */
function plan(s, due) {
  clearTimeout(s.senderTimer);
  s.senderTimer = due === null ? null : setTimeout(() => {
    if (!current(s)) return;
    s.senderTimer = null;
    feed(s, { type: 'tick', at: now(), frame: false });
  }, Math.max(0, due - now()));
  if (s.sender.moved && s.sender.epoch !== 0 && s.senderFrame === null) {
    s.senderFrame = requestAnimationFrame(() => {
      if (!current(s)) return;
      s.senderFrame = null;
      feed(s, { type: 'tick', at: now(), frame: true });
    });
  }
}

/** Stops the sender's clock. */
function stopSender(s) {
  clearTimeout(s.senderTimer);
  s.senderTimer = null;
  if (s.senderFrame !== null) cancelAnimationFrame(s.senderFrame);
  s.senderFrame = null;
}

/**
 * Release: before every turning off of control that was on (the page's own, the helper's, a
 * hidden page's) and first thing in endSession. rel goes if inp is open and the epoch isn't 0
 * (at epoch 0 the helper has released already). It goes now, even while the sender waits for
 * answers: the sender then starts clean at epoch 0, which forgets the held set.
 */
function release(s, at) {
  if (s.inp?.readyState === 'open' && s.sender.epoch !== 0) {
    noteSent(s, [{ type: 'rel' }]);
    const first = inpSender(s.sender, { type: 'input', items: [{ type: 'rel' }], at });
    let sends = first.send;
    if (sends.length === 0 && first.due !== null) sends = inpSender(first.state, { type: 'tick', at: first.due, frame: false }).send;
    for (const bytes of sends) sendInp(s, bytes);
  }
  s.sender = inpSender(s.sender, { type: 'control', epoch: 0, w: s.size.w, h: s.size.h, at }).state;
  s.clickUps = null;
  s.scrollUps = null;
  stopSender(s);
}

// ---- A session: the bond ----
//
// Stage 2's "The one-time bond". A session begun with an unbonded record (startBond) is the
// bond's own and nothing else: a card, upright, with no picture. Its messages travel on ctl,
// inside the link's own encryption, and none goes through ntfy. What the page holds of a bond
// it holds in memory, for as long as its session runs and no longer, and wipes when it has
// done its work. None of it is stored, and none of it goes into a note, the report or a log.

/** What a bond's session holds beside the link. */
function newBond() {
  return {
    unbonded: false, // the helper's ctl_state says the pairing is not bonded
    asking: false, // bond_ask is being made or went out: it is made once
    asked: false, // bond_ask went out
    // Until the code is made: the page's random number, the helper's, and the two certificates'
    // fingerprints, 32 bytes each.
    nP: null, nH: null, pc: null, phone: null,
    shown: false, // bond_show was taken
    // From bond_key to the owner's answer: the bond's secret, 32 bytes, and its two channel names.
    keyed: false, b: null, u: null, d: null,
    forgetting: null, // the delete of the unbonded record, begun at bond_key
    answered: false, // the phone's question has its one answer
    made: null, // the bonded record, from the moment its keys are made
    kept: false, // the bonded record is stored, and bond_kept went
    // A bond_no whose card keeps the record, held a moment for the helper's bye (see
    // bondRefused): the why of its card, and when it came.
    refused: null, refusedAt: 0,
  };
}

/** How long a refusal that keeps the record waits for the helper's bye: the two leave the PC in one go. */
const BOND_NO_WAIT_MS = 300;

/**
 * bond_no: the helper refused the bond, and `why` is that refusal's card. One that forgets the
 * record ends the session at once. One that keeps it (Try again) is held a moment first: on the
 * try that uses up the pairing the helper says bye / expired right after its bond_no. Were the
 * session ended at once, that bye would find none, and a dead pairing would show as one to try
 * again, its record still stored. The first refusal counts; the tick ends the wait.
 */
function bondRefused(s, why, at) {
  const { bond } = s;
  if (bond.refused) return;
  if (FORGETS.includes(why)) {
    end(why);
    return;
  }
  bond.refused = why;
  bond.refusedAt = at;
}

/** Wipes the bytes a bond's session holds. `names` are the fields to wipe; all of them when left out. */
function wipeBond(s, names = ['nP', 'nH', 'pc', 'phone', 'b']) {
  const { bond } = s;
  if (!bond) return;
  for (const name of names) {
    bond[name]?.fill(0);
    bond[name] = null;
  }
}

/**
 * Sends bond_ask, once: when the helper has said that it can do control (hello's ctl), that the
 * pairing is not bonded (ctl_state) and that this link is a bond's (state / unbonded), in any
 * order. The page reads both certificates' fingerprints from the link's two descriptions, draws
 * its random number, and sends only the commitment to it. Fingerprints it can't read: no bond,
 * and nothing is sent.
 */
async function bondAsk(s) {
  const { bond } = s;
  if (bond.asking || !bond.unbonded || model.phase !== 'up' || model.can !== 'yes' || model.helper !== 'unbonded') return;
  bond.asking = true;
  // A bond_ask must come inside the 10 minutes: the helper's rule, and the page keeps the same
  // window by its own clock. A link that was held up past them is asked for nothing, and the
  // ending forgets the record.
  if (windowOver(s.pairing.scanned, Date.now())) {
    end('pairing_over');
    return;
  }
  try {
    bond.pc = fingerprintOf(s.pc.remoteDescription?.sdp);
    bond.phone = fingerprintOf(s.pc.localDescription?.sdp);
    if (!bond.pc || !bond.phone) throw new Error('no fingerprints');
    bond.nP = crypto.getRandomValues(new Uint8Array(32));
    const c = await bondCommitment(bond.nP);
    if (!current(s)) return;
    if (!say(s, bondAskText(c))) throw new Error('not sent');
    bond.asked = true;
    // The wait for bond_nonce starts. A model that has moved on meanwhile has no place for it.
    if (!dispatch({ type: 'bond_step', step: 'ask', at: now() })) throw new Error('no step');
  } catch {
    if (current(s)) end('bond_again');
  }
}

/**
 * bond_nonce: the helper's random number is in, so the page shows its own with bond_open. Taken
 * once, after bond_ask and before anything else.
 */
function bondNonce(s, nH, at) {
  const { bond } = s;
  if (!bond.asked || bond.nH || bond.refused || model.bondStep !== 'ask') return;
  bond.nH = nH;
  if (!say(s, bondOpenText(bond.nP))) {
    end('bond_again');
    return;
  }
  dispatch({ type: 'bond_step', step: 'ask', at }); // The wait for bond_show is one of its own.
}

/**
 * bond_show: the code window is up at the PC, for `seconds`. The page makes the same code from
 * both fingerprints, the sid and both numbers, and shows it. Taken once, after bond_open. The
 * numbers and the fingerprints are wiped as soon as the code is made.
 */
async function bondShow(s, seconds, at) {
  const { bond } = s;
  if (!bond.nH || bond.shown || bond.refused || model.bondStep !== 'ask') return;
  bond.shown = true;
  let code = null;
  try {
    const t = await bondTranscript({ pc: bond.pc, phone: bond.phone, sid: s.sid, nP: bond.nP, nH: bond.nH });
    code = bondCode(t);
    t?.fill(0);
  } catch {
    // Said below.
  }
  if (!current(s)) return;
  wipeBond(s, ['nP', 'nH', 'pc', 'phone']);
  if (code === null) {
    end('bond_again');
    return;
  }
  // The wait for bond_key runs from the message's own arrival.
  dispatchAll({ type: 'bond_code', code }, { type: 'bond_step', step: 'code', at, s: seconds });
}

/**
 * bond_key: Matches was clicked at the PC, and this is the bond's secret with its two channel
 * names. Taken once, at the code card and nowhere else. The stored unbonded record is deleted at
 * once: the scanned code's keys are dead at the real PC from here on, and with the record gone
 * no later tap can use them. The secret and the names are held in memory only, and the card
 * becomes the phone's question. Nothing is stored before the owner's Yes, finish.
 */
function bondKey(s, message, at) {
  const { bond } = s;
  if (bond.keyed || !bond.shown || bond.refused || model.bondStep !== 'code') {
    message.k.fill(0);
    return;
  }
  bond.keyed = true;
  bond.forgetting = forgetPairing(s.pairing);
  bond.b = message.k;
  bond.u = message.u;
  bond.d = message.d;
  dispatch({ type: 'bond_step', step: 'confirm', at });
}

/**
 * The owner's answer to the phone's question, taken once. No: nothing is stored, the secret is
 * wiped with the session, and the card says something else answered in the PC's place. Yes,
 * finish: the two keys are made from the secret and its bytes wiped, the bonded record is
 * stored, and only then does bond_kept go, so the PC arms control for a phone that holds the
 * keys. A store that fails: no bond_kept, and the phone is left unpaired.
 */
export async function onBondAnswer(yes) {
  const s = session;
  const bond = s?.bond;
  if (!bond?.b || bond.answered || model.bondStep !== 'confirm') return;
  bond.answered = true;
  if (yes !== true) {
    end('bond_other');
    return;
  }
  dispatch({ type: 'bond_step', step: 'saving', at: now() });
  const { b, u, d } = bond;
  bond.b = null; // pairingFrom wipes the bytes once the keys are made.
  let record = null;
  let stored = false;
  try {
    record = { ...(await pairingFrom({ k: b, u, d })), bonded: true };
    bond.made = record;
    // Nothing is stored for a session that ended meanwhile.
    if (!current(s)) return;
    if (!DEV) {
      // The delete of the unbonded record comes first, so it can never take the new one.
      await bond.forgetting;
      if (!current(s)) return;
      await writeStored(record);
    }
    stored = true;
  } catch {
    // Said below.
  }
  if (!stored) {
    if (current(s)) end('bond_unsaved');
    return;
  }
  if (!current(s)) {
    // The session ended while the record was being written. If its ending forgot the pairing
    // (the helper said it is gone, by bye / unpaired or bye / expired), the record just written
    // works with nothing: it is deleted again and not taken up.
    if (s.forgot) {
      if (!DEV) forgetStored(record).catch(() => null).then(takeOther);
      return;
    }
    // Any other ending: the write is not undone. The phone
    // is paired, and goes home unless something else has taken the page meanwhile. No bond_kept
    // went, so Allow control stays unticked at the PC until the owner ticks it there.
    if (!pairing && !session && !camera && !scanStarting) {
      pairing = record;
      dispatch({ type: 'paired', kind: 'done' });
      homeIfReady(s);
    }
    return;
  }
  pairing = record;
  bond.kept = true;
  say(s, BOND_KEPT_TEXT);
  // The wait for the helper's ctl_state starts; the tick closes the session if it runs out.
  dispatch({ type: 'bonded', at: now() });
}

/**
 * Cancel on the bond's card, which has it until the phone's question. The helper hears bond_end
 * if a bond was asked of it, and the session ends: "Pairing wasn't finished. Try again."
 */
export function onBondCancel() {
  const s = session;
  if (!s?.bond || s.bond.keyed) return;
  // A refusal is in already (see bondRefused): the helper ended that bond itself, so there is
  // none to end, and the refusal's card is the one to show.
  if (s.bond.refused) {
    end(s.bond.refused);
    return;
  }
  if (s.bond.asked) say(s, BOND_END_TEXT);
  end('bond_again');
}

/**
 * Development mode's bond reset, the test panel's button ("The development pairing and bond").
 * The development helper is told to forget its bond, and in the same click the page puts its
 * own record back to the development code's: scanned now, not bonded yet, so Ready offers Finish
 * pairing and the real bond can run. Any session is closed first. No store is written.
 */
async function onBondReset() {
  if (!DEV) return;
  endSession({ type: 'close' });
  stopScanner();
  postTest('bond reset');
  const scanned = Date.now();
  let made = null;
  try {
    made = { ...(await pairingFrom(parseScreenCode(DEV_CODE))), scanned };
  } catch {
    return; // The page stays as it is.
  }
  // A session that began while the keys were made is not this record's.
  endSession({ type: 'close' });
  stopScanner();
  pairing = made;
  dispatch({ type: 'paired', kind: 'needed' });
}

/** The model as it is now, for the page's tests. */
export const modelNow = () => model;

// ---- A session: the background ----
//
// The helper hears pause when the page is hidden and resume when it is back, whenever there is
// an open channel to say it on. Paused, it stops encoding; 60 s later it ends the session.

function wentHidden() {
  const s = session;
  if (!s) return;
  // Control that is on is held (full access, build step 1, "The rules for H"): everything is let
  // go first, while inp is still there to let go on, and the page drops nothing itself. The helper
  // suspends the grant at pause (control off / paused, keep true); helper 0.2.0 ends it (keep false).
  if (model.control === 'on') release(s, now());
  say(s, PAUSE_TEXT);
  // Before the link is up this is all: the page's waits run on and decide. With control on, the
  // hidden event takes the epoch to 0, so the sender holds and sends nothing and the stage's input
  // starts clean. An ask is given up with it, its note waiting for the return; no ctl_end goes, as
  // the helper refuses an ask from a paused page.
  const ev = { type: 'hidden', wall: Date.now(), at: now() };
  if (model.control !== 'off') controlEvent(s, ev);
  else dispatch(ev);
}

function cameBack() {
  const s = session;
  // A session that began while the page was hidden never said pause, so it says no resume.
  if (s && model.unseen) dispatch({ type: 'seen', at: now() });
  if (!s || !model.hidden) return;
  // Chrome may have left full screen while the app was away; it grants it again only inside a
  // touch, so the page takes it again at the owner's first one (onFirstTouch). A bond's session
  // never had it.
  s.refull = !s.bond && !document.fullscreenElement;
  if (model.phase === 'up') {
    // Android may freeze a hidden page, so it can have missed the helper's bye and its own
    // clock may have stood still. It decides from the wall clock: away for over a minute, the
    // helper has ended the session. Inside the minute, Chrome saying failed means the link died
    // meanwhile. onReturn is asked with the model as it is before `visible` reaches the reducer.
    const failed = s.pc.connectionState === 'failed' || s.pc.iceConnectionState === 'failed';
    const what = onReturn(model, Date.now(), failed);
    if (what !== 'resume') {
      end(what);
      return;
    }
    // Chrome let the wake lock go when the page was hidden. It is asked for again, as it was at
    // the first frame.
    if (model.firstFrame) stayAwake(s);
  }
  // Also before the link is up: a channel can be open by then, with a ping on its way.
  pingAfresh(s);
  say(s, RESUME_TEXT);
  dispatch({ type: 'visible', at: now() });
}

/**
 * Starts the clock exchanges over, with five quick pings as at the start. A frozen page's
 * steady clock may have stood still, and then every exchange from before the return, and every
 * ping still waiting for its pong, puts the PC's clock in the wrong place: the best of the kept
 * ones would hold the delay figure out for many seconds. The ids run on, so a pong to a
 * forgotten ping finds nothing.
 */
function pingAfresh(s) {
  if (s.pingTimer === null) return; // No channel has opened yet: the pings start when one does.
  clearTimeout(s.pingTimer);
  s.exchanges = [];
  s.pings.clear();
  s.quickPings = PINGS_AT_START;
  ping(s);
}

// ---- A session: the ending ----

/**
 * Says bye / closed when the page ends a session itself, gives it a moment to leave, and closes
 * the link. `before`, if given, is settled first: Chrome is still being asked about the link. The
 * promise given is kept once the link is closed, or at once where there was none.
 */
function hangUp(s, bye, before) {
  const { pc } = s;
  if (!pc) return Promise.resolve();
  // `bye` is the bye's word, closed or Part P2's idle, or null for none.
  const said = bye !== null && say(s, byeText(bye));
  // Never a pass after a bye (stage 3): the helper voids it at the page's bye. A bye that could
  // not go on a dead link was never heard, so the pass lives on then (reading 11).
  if (said) pass = null;
  const left = said ? drained(s.ctl, BYE_WAIT_MS) : Promise.resolve();
  return left.then(() => before).then(() => pc.close()).catch(() => {});
}

/** How long Chrome gets to say what it did with a link that never came up. */
const REPORT_WAIT_MS = 1000;

/**
 * Chrome's account of a link that never came up, as linkReport words it: its statistics, its
 * local-network permission for this site and the link's state. It never rejects; what Chrome
 * doesn't say in time, or doesn't know, is left out.
 */
async function reportLink(pc) {
  const quietly = (promise) => within(promise, REPORT_WAIT_MS).catch(() => null);
  const stats = await quietly(pc.getStats());
  let permission = null;
  // Chrome's name for the permission, and the name it took over from in Chrome 145.
  for (const name of ['local-network-access', 'local-network']) {
    permission ??= (await quietly(Promise.resolve().then(() => navigator.permissions.query({ name }))))?.state ?? null;
  }
  return linkReport({ stats: stats ? [...stats.values()] : null, permission, ice: pc.iceConnectionState });
}

/**
 * Ends the session: the one way out of it, safe to call twice and from anywhere. `ev` says how
 * it ended: { type: 'end', why } for a wait that ran out, a failure or the helper's bye,
 * { type: 'no', r } for the helper's refusal, { type: 'close' } for the close button. With
 * `sayBye` false the page doesn't say bye: the helper said it first. With `hold` (a reconnect) it
 * says none either, and the link is held, not closed (see holdLink).
 */
function endSession(given, sayBye = true, hold = false) {
  const s = session;
  if (!s) return;
  session = null; // From here on, whatever this session still awaits finds it is no longer the current one.
  // Stage 3: a link that never came up has the words of its kind: the offer's away, and the kind
  // of network as Chrome says it now.
  const how = given.type === 'end' && given.why === 'link'
    ? { ...given, why: linkWhy({ away: s.away, kind: networkKind(navigator.connection?.type) }) }
    : given;
  // The pass of this session lives on only for an ending with no bye (see hangUp), from the time
  // the page last heard from this link. The close drops it.
  if (how.type === 'close') pass = null;
  else if (pass && pass.since === null) pass.since = model.phase === 'up' ? model.heardAt : now();
  // Stage 3: a start under yes that had no reply puts this visit's next starts back on the fall back.
  if (how.type === 'end' && missedUnderYes({ ...s.went, why: how.why })) yesMissed = true;
  // A bond that is kept can't fail any more: the record is stored and the phone is paired. So
  // whatever ends its session, the way out is the close, to Ready. But for the helper's own word
  // that the pairing is gone (its bye / unpaired or bye / expired): the record just stored works
  // with nothing then, and that ending stays as it is.
  const gone = !sayBye && how.type === 'end' && (how.why === 'unpaired' || how.why === 'pairing_over');
  // Part P2 (reading 18): a try of the page's own that failed in a way that may heal makes way for
  // the next, TRY_EVERY_MS after it began; the last offers View again.
  const tries = !s.bond && s.retry > 0 && how.type === 'end' && retries(how.why);
  const nextTry = tries && s.retry < TRIES ? s.retry + 1 : 0;
  const ev = s.bond?.kept && !gone ? { type: 'close' } : (tries && !nextTry ? { ...how, again: true } : how);
  // An ending that leaves no record on the phone (FORGETS) forgets it first: bye / unpaired as in
  // stage 1, and stage 2's bye / expired and the bond's endings that mean "pair again at the PC".
  // What is forgotten is the session's own record: the one it began with, or the bonded one its
  // bond made. One the same page stored somewhere else since is left in the store, and taken up
  // once this session is over.
  if (ev.type === 'end' && FORGETS.includes(ev.why)) {
    s.forgot = true; // A write of this session's that is still under way is undone when it lands (see onBondAnswer).
    forgetPairing(s.bond?.made ?? s.pairing).then(takeOther);
  }
  wipeBond(s); // What a bond held in memory goes with its session.
  // Control first: what is held is let go, and the bye goes after it.
  if (model.control === 'on') buzz();
  release(s, now());
  dropWatcher(s);
  dropMoreWatcher(s);
  // A link that never came up: Chrome is asked what it did, before the link closes.
  const report = ev.type === 'end' && LINK_WHYS.includes(ev.why) && s.pc ? reportLink(s.pc) : null;
  report?.then((text) => dispatch({ type: 'link_report', text }));
  try {
    clearInterval(s.ticker);
    clearTimeout(s.pingTimer);
    clearTimeout(s.goTimer);
    clearInterval(s.statsTimer);
    s.source?.close();
    s.posting?.abort();
    // A reconnect holds its link for the new start; any other ending closes a held one too.
    if (hold) holdLink(s.pc);
    else {
      dropHeldLink();
      s.hungUp = hangUp(s, sayBye ? (ev.type === 'end' && ev.why === 'idle' ? 'idle' : 'closed') : null, report);
    }
    s.stopFrames?.();
    setPicture(null);
    letGo(s.wakeLock);
    // Leaving waits for Chrome's answer to the request to enter, or it would find nothing to
    // leave yet. A session that began meanwhile keeps its full screen.
    s.leftFull = s.fullScreen.then(() => (session ? undefined : leaveFullScreen()));
  } finally {
    dispatch(ev);
    // Whatever the event was, the page never stays in a session that has nothing behind it.
    if (model.phase === 'asking' || model.phase === 'linking' || model.phase === 'up') dispatch({ type: 'close' });
    // Back at Ready with no record behind it: a bond's session was closed, with no card, after
    // its record went at bond_key. The page is not paired, and Ready says so.
    if (!pairing && model.phase === 'idle' && model.paired) {
      model = initialModel(false);
      draw();
    }
  }
  if (nextTry) begin(false, nextTry, Math.max(0, s.tryAt + TRY_EVERY_MS - now()));
  else homeIfReady(s);
}

// ---- The way home ----
//
// The wake app is the homepage, and its "View screen" is the only one. This page has a card for
// what needs words or a scan; Ready of a phone that can view has neither, so it is never shown:
// the page goes home instead, on its plain ground until it is gone (setHomeward).
// Without a wake box there is no such homepage: it shows Pair, with no way to the picture. This page,
// opened by its own address, is then the whole app, and its card stays.

/**
 * The step home, one for the whole page: null for none, else { timer, askedAt }. `askedAt` is null
 * while it waits, then the time it was taken.
 */
let stepBack = null;
/** The step is taken this long after the ✕ at the latest: Chrome may never answer for full screen. */
const BACK_WAIT_MS = 1_000;
/**
 * Still here this long after history.back(), the page goes home by the address. Well over the 3 s
 * sw.js gives the network before it answers with the kept homepage.
 */
const BACK_HOLD_MS = 6_000;

/** history.back() was called and the page is on its way out: its card starts nothing. */
const goingBack = () => FROM_WAKE && stepBack !== null && stepBack.askedAt !== null && now() - stepBack.askedAt < BACK_HOLD_MS;

const HOME = './';
/** Where the wake app keeps its pairing (STORE.pairing in app.js). A test holds the two equal. */
const BOX_KEY = 'rigwake.pairing';

/** A wake box is paired on this phone, so the homepage has "View screen". Not readable counts as none. */
function boxPaired() {
  try {
    return Boolean(JSON.parse(localStorage.getItem(BOX_KEY))?.code);
  } catch {
    return false;
  }
}

/**
 * Goes home once the bye of `s` is out and full screen is left, or at once with no session before
 * it. After a tap in the wake app that is one step back in the history, so the phone's Back from
 * there still leaves the app; otherwise the wake app takes this page's place. One step that waits,
 * or was just asked, is enough.
 */
function goHome(s) {
  if (stepBack?.askedAt === null || goingBack()) return;
  setHomeward(true);
  const step = { timer: null, askedAt: null };
  stepBack = step;
  const take = () => {
    if (stepBack !== step || step.askedAt !== null) return;
    clearTimeout(step.timer);
    step.askedAt = now();
    if (!FROM_WAKE) {
      location.replace(HOME);
      return;
    }
    step.timer = setTimeout(() => location.replace(HOME), BACK_HOLD_MS);
    history.back();
  };
  if (!s) {
    take();
    return;
  }
  step.timer = setTimeout(take, BACK_WAIT_MS);
  Promise.all([s.hungUp, s.leftFull]).then(take);
}

/**
 * Goes home if all the page has to show is Ready with "View screen". Opened by its own address, the
 * page keeps that card in development mode and on a phone with no wake box: the starts come from there.
 */
function homeIfReady(s = null) {
  if (session || model.phase !== 'idle' || !model.paired || model.bond === 'needed') return;
  if (!FROM_WAKE && (DEV || !boxPaired())) return;
  goHome(s);
}

/** Forgets the step home: one that waits is never taken. */
function dropBack() {
  clearTimeout(stepBack?.timer);
  stepBack = null;
}

/**
 * The ✕ on the stage: the owner's own close, with nothing to tell, so it leads home (homeIfReady).
 * The bye gets its moment to leave first (BYE_WAIT_MS at most) and full screen is left, as with any
 * close, but for BACK_WAIT_MS at most. Every other ending has words, and its card stays.
 */
function onClose() {
  endSession({ type: 'close' });
}

// ---- Start ----

wire({
  onMain,
  onScan: () => { if (!goingBack()) scan(); },
  onScanCancel: stopScanner,
  onClose,
  onPill,
  onTest, // The panel's buttons; the panel is shown in development mode only.
  // Stage 3: the panel's buttons for the stand-in's modes; nothing outside development mode.
  onOutsideMode: DEV ? postOutsideMode : undefined,
  onCode, // Stage 3, build step 2: the away code's keypad.
  onAwayMode, // Part P2: the picture sheet's Saver | Normal | Full, reached with control off too.
  onNetwork: DEV ? onNetwork : undefined, // Part P2: the panel's stand-ins for the kind of network.
  // Control (stage 2): the Control tool and the lit chip, the Pad | Touch switch, and the
  // stage's fingers, as the sorter's path hands them over. The ✕ beside the chip is onClose. The
  // hidden box and the key row hand over onInput's lists too, and the modifiers, the keyboard
  // and the box's note have their own. The ⋯ panel: ⋯ itself, its chips, Ctrl+Alt+Del, Paste
  // from phone and Lock PC; its keys are onInput's.
  onControl,
  onMode,
  onInput,
  onScrollEnd,
  onLead,
  onMod,
  onKeyboard,
  onTypedNote,
  onMore,
  onQuick, // Quick, beside ⋯; its chips are onChip's too.
  onChip,
  onCtrlAltDel,
  onPaste,
  onLock,
  onUnlock, // The Locked view's Unlock.
  // Compose: the switch, and the line's Send and Send ⏎.
  onTyping,
  onCompose,
  // The bond (stage 2): Cancel on its card, and the answer to the phone's question.
  onBondCancel,
  onBondAnswer,
  // Development mode's bond reset, from the test panel; nothing outside it.
  onBondReset: DEV ? onBondReset : undefined,
  // Development mode's record of the fingers; nothing outside it.
  onFinger: DEV ? recordFinger : undefined,
});

if (DEV) {
  showPanel();
  window.screenDev = {
    report, test: postTest, outside: postOutsideMode, play, record,
    // Part P2: the page's own "Still there?" in 10 s and 5 s, and its end held back, for the check in the pane.
    still: ({ soon = false, hold = false } = {}) => {
      stillSoon = soon === true;
      stillHeld = hold === true;
    },
  };
}

// The first touch after a return (onFirstTouch): heard on the way down, before the page's own
// listeners, so nothing they do first can keep it from Chrome's touch.
els.root.addEventListener('pointerup', onFirstTouch, true);
// Stage 3, Part P2: every real touch and key, on the way down, for "Still there?" (onTouch).
els.root.addEventListener('pointerdown', onTouch, true);
els.root.addEventListener('keydown', onTouch, true);

// Reading 18: a change of network, as Chrome tells it, starts an away session anew. Chrome also
// says change when only its estimates of speed move, so only a new kind of network counts; and
// the phone coming online again.
let networkType = navigator.connection?.type;
navigator.connection?.addEventListener?.('change', () => {
  const type = navigator.connection?.type;
  if (type === networkType) return;
  networkType = type;
  networkChanged();
});
window.addEventListener('online', networkChanged);

document.addEventListener('visibilitychange', () => {
  if (document.hidden) {
    stopScanner(); // Never leave the camera on in the background.
    wentHidden();
  } else {
    cameBack();
  }
});

// The page is going away, or into Chrome's back-forward cache. The session ends quietly, with
// a bye if it can still be said, and the page is at Ready if it is ever shown again.
// A step back still waiting is dropped: it would go one too far from a page shown again.
window.addEventListener('pagehide', () => {
  stopScanner();
  endSession({ type: 'close' });
  clearTimeout(stepBack?.timer);
  if (stepBack?.askedAt === null) dropBack();
});
// Shown again out of the back-forward cache: with nothing to tell it leads home again.
window.addEventListener('pageshow', (event) => {
  if (!event.persisted) return;
  dropBack();
  homeIfReady();
});

// The page opens on what its key store holds: the record's kind decides what Ready offers.
// After the tap in the wake app the view starts at once. Not on a hidden page, and not with a record
// that still needs its bond: its card shows then. A store that answered late (takeLate) starts
// nothing either: a card has been up for seconds by then. A phone that can view and was not sent
// here by that tap goes home.
loadPairing().then((found) => {
  if (!takeUp(found)) draw();
  else if (FROM_WAKE && !document.hidden && pairing && recordKind(pairing) !== 'needed') begin(false, 0, 0, true);
  else homeIfReady();
});
