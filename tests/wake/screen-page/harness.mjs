// A stand-in browser for the tests of the screen page: of its UI, wake/app/screen-ui.js, by
// itself, and of its driver, wake/app/screen.js, with the UI, screen-view.js and screen-logic.js
// beside it. The page's modules run as they are, in Node. This file gives them what they ask of
// a browser: a DOM with the ids of screen.html that counts what is written to it, location,
// document and window, timers and clocks that move only when a test moves them, EventSource,
// fetch, RTCPeerConnection with data channels and getStats, navigator (wake lock, vibration,
// storage, camera), BarcodeDetector, IndexedDB and localStorage.
// WebCrypto and the compression streams are Node's own, so the sealed messages are real.
// Nothing here listens on a port and nothing touches the network: every request the page makes
// ends in the stand-in fetch or EventSource, where the test reads it and plays the other side.
// Each test file runs in its own process and sets up its own browser: browser() first, then
// load() for the driver's tests, or an import of screen-ui.js alone for the UI's.
// Stage 2's build step 3 adds the phone's keyboard: a text box's value, selection and blur, the
// visual viewport that the keyboard shrinks, and a replay of proof 2's keyboard trace.
import { readFileSync } from 'node:fs';
import { TRACE_TEXT, readTrace } from '../screen-input/trace.mjs';

/** The folder of the page's own files. */
export const APP = new URL('../../../wake/app/', import.meta.url);
const html = readFileSync(new URL('screen.html', APP), 'utf8');

const realSetImmediate = globalThis.setImmediate;
const realSetTimeout = globalThis.setTimeout;

// ---- Clocks and timers ----

export const clock = { steady: 5_000, wall: Date.UTC(2026, 11, 10, 12, 0, 0) + 250 };
export const timers = new Map();
let nextTimer = 1;

/** Lets promises and the platform's own async work (WebCrypto, the deflate streams) run. */
export async function settle(rounds = 6) {
  for (let i = 0; i < rounds; i++) await new Promise((resolve) => { realSetImmediate(resolve); });
}

/** Waits in real time, for work the test can't see the end of. The page's clocks stand still meanwhile. */
export const realWait = (ms) => new Promise((resolve) => { realSetTimeout(resolve, ms); });

/** Waits, in real time, until `cond` holds. The page's clocks stand still meanwhile. */
export async function until(cond, what = 'the condition') {
  for (let i = 0; i < 2000; i++) {
    if (cond()) { await settle(); return; }
    await new Promise((resolve) => { realSetTimeout(resolve, 1); });
  }
  throw new Error(`never happened: ${what}`);
}

/** Moves both clocks on by `ms`, running every timer that comes due, in order. */
export async function advance(ms) {
  const target = clock.steady + ms;
  for (;;) {
    let next = null;
    for (const [id, timer] of timers) {
      if (timer.at <= target && (next === null || timer.at < next.timer.at || (timer.at === next.timer.at && id < next.id))) next = { id, timer };
    }
    if (!next) break;
    const step = Math.max(0, next.timer.at - clock.steady);
    clock.steady += step;
    clock.wall += step;
    if (next.timer.every === null) timers.delete(next.id);
    else next.timer.at = clock.steady + next.timer.every;
    next.timer.fn();
    await settle();
  }
  clock.wall += target - clock.steady;
  clock.steady = target;
  await settle();
}

/** A frozen page: the clocks jump by `ms` and no timer runs meanwhile. Each overdue timer is then due once. */
export function freeze(ms, { steady = true } = {}) {
  clock.wall += ms;
  if (steady) clock.steady += ms;
  for (const timer of timers.values()) if (timer.at < clock.steady) timer.at = clock.steady;
}

/** The same time on the next UTC day: the daily count starts again, and a back-off is long over. */
export function newDay() {
  clock.wall += 86_400_000;
}

// ---- The DOM ----
//
// One element for every id in screen.html, hidden where the page's markup hides it, and one
// button for every data-test of the test panel. An element does only what the page's modules
// ask of one.

/** The size of the page's window, in CSS pixels. */
export const VIEW = { w: 800, h: 360 };
/**
 * How often the page has written to the DOM: a class put on or taken off, a style or a data
 * attribute set, and hidden, a text, a video's source or an element's children set, also to
 * the value they had. A test reads it before and after to show that nothing was written.
 */
export const dom = { writes: 0 };
let focused = null;

class ClassList {
  constructor() { this.set = new Set(); }
  add(...names) { for (const n of names) if (!this.set.has(n)) { dom.writes += 1; this.set.add(n); } }
  remove(...names) { for (const n of names) if (this.set.delete(n)) dom.writes += 1; }
  toggle(name, force) {
    const on = force === undefined ? !this.set.has(name) : Boolean(force);
    if (on) this.add(name); else this.remove(name);
    return on;
  }
  contains(name) { return this.set.has(name); }
}

/** An element's style or dataset: a plain object whose every set is counted. */
const counted = () => new Proxy({}, { set(target, name, value) { dom.writes += 1; target[name] = value; return true; } });

/** An element's style: custom properties are set and read by name, as in the browser. */
function styled() {
  const style = counted();
  Object.defineProperty(style, 'setProperty', { value: (name, value) => { style[name] = value; } });
  Object.defineProperty(style, 'getPropertyValue', { value: (name) => style[name] ?? '' });
  return style;
}

export class El {
  constructor(id, tag, hidden) {
    this.id = id; this.tagName = tag; this._hidden = Boolean(hidden); this._text = ''; this._src = null;
    this.classList = new ClassList();
    this.style = styled();
    this.dataset = counted();
    this.listeners = {}; this.children = []; this.open = false; this.paused = true;
    this.videoWidth = 0; this.videoHeight = 0; this.puts = 0; this.frame = null;
    // A text box's value and its selection, in UTF-16 units as the browser counts them.
    this._value = ''; this.selectionStart = 0; this.selectionEnd = 0;
  }
  /** A text box's value. Set by the page it is a write, and the caret goes to its end, as in Chrome. */
  get value() { return this._value; }
  set value(v) { dom.writes += 1; this._value = String(v); this.selectionStart = this._value.length; this.selectionEnd = this._value.length; }
  setSelectionRange(start, end) { this.selectionStart = start; this.selectionEnd = end; }
  get hidden() { return this._hidden; }
  set hidden(v) { dom.writes += 1; this._hidden = Boolean(v); }
  get textContent() { return this._text; }
  set textContent(v) { dom.writes += 1; this._text = String(v); }
  get srcObject() { return this._src; }
  set srcObject(v) { dom.writes += 1; this._src = v; if (!v) { this.videoWidth = 0; this.videoHeight = 0; } }
  get clientWidth() { return this.hidden ? 0 : VIEW.w; }
  get clientHeight() { return this.hidden ? 0 : VIEW.h; }
  get offsetWidth() { return 0; }
  addEventListener(type, fn) { (this.listeners[type] ??= []).push(fn); }
  /** Calls the element's listeners for `type`, as the browser would on that event. */
  fire(type, ev = {}) {
    for (const fn of this.listeners[type] ?? []) fn({ type, target: this, preventDefault() {}, ...ev });
  }
  focus() { focused = this; this.fire('focusin'); }
  /** Takes the focus away, if this element has it. */
  blur() {
    if (focused !== this) return;
    focused = null;
    this.fire('focusout');
  }
  closest(sel) { return sel === 'button' && this.tagName === 'button' ? this : null; }
  querySelectorAll() { return this.id === 'panel' ? keys : []; }
  setPointerCapture() {}
  getContext() { return { putImageData: () => { this.puts++; } }; }
  play() { this.paused = false; return Promise.resolve(); }
  /** The video's callback for shown frames: a test calls `frame` to show one. */
  requestVideoFrameCallback(fn) { this.frame = fn; return 7; }
  cancelVideoFrameCallback() { this.frame = null; }
  showModal() { this.open = true; }
  close() { this.open = false; this.fire('close'); }
  replaceChildren(...c) { dom.writes += 1; this.children = c; }
  append(...c) { this.children.push(...c); }
}

const byId = new Map();
for (const m of html.matchAll(/<([a-z0-9]+)\b([^>]*\bid="([^"]+)"[^>]*)>/g)) {
  byId.set(m[3], new El(m[3], m[1], /\shidden(\s|$|>)/.test(`${m[2]} `)));
}
/** The test panel's buttons. */
export const keys = [...html.matchAll(/data-test="([^"]+)"/g)].map((m) => {
  const key = new El('', 'button', false);
  key.dataset.test = m[1];
  return key;
});
export const root = new El('', 'html', false);
export const docListeners = {};
export const winListeners = {};

// ---- Fingers ----
//
// The finger helpers, moved here from ui.test.mjs in stage 2's build step 2 with their bodies as
// they were. They fire pointer events on the stage. Their time stamp, `stamp`, is a global of the
// stand-in browser, so a test moves it on as before, with `stamp += ms`. Stage 2 adds a move with
// coalesced samples and the scripted moves of two and three fingers.

/** The time stamp of the stand-in's next pointer event, in ms. */
globalThis.stamp = 1000;
/** The elements the finger helpers fire on. */
const els = { stage: byId.get('stage') };
export const finger = (x, y, id = 1, more = {}) => ({
  pointerId: id, clientX: x, clientY: y, pointerType: 'touch', button: 0, timeStamp: stamp, target: els.stage, ...more,
});
export const down = (x, y, id, more) => els.stage.fire('pointerdown', finger(x, y, id, more));
export const move = (x, y, id) => els.stage.fire('pointermove', finger(x, y, id));
export const up = (x, y, id, more) => els.stage.fire('pointerup', finger(x, y, id, more));
/** A tap: a finger down and up at one place, 40 ms apart. The next event is 60 ms later. */
export function tap(x, y) {
  down(x, y);
  stamp += 40;
  up(x, y);
  stamp += 60;
}
/** Long enough that the next tap is not the second of a double-tap. */
export const wait = () => { stamp += 1000; };

/**
 * One pointermove of finger `id` through `samples`, each [x, y, ms after the one before], as
 * Chrome gives a touch screen's samples between two drawn frames: the event is the last sample,
 * and its getCoalescedEvents() gives every one, in order.
 */
export function moveThrough(id, samples) {
  const events = samples.map(([x, y, ms]) => {
    stamp += ms;
    return finger(x, y, id);
  });
  const last = events.at(-1);
  els.stage.fire('pointermove', { ...last, getCoalescedEvents: () => events });
}

/**
 * Fingers moving together, in `steps` equal steps `ms` apart: `paths` is a list of
 * { id, from: [x, y], to: [x, y] }. In each step every finger moves once, in the order given.
 * Two fingers going the same way scroll, apart or together pinch, three pan.
 */
export function moveTogether(paths, steps, ms = 8) {
  for (let k = 1; k <= steps; k += 1) {
    stamp += ms;
    for (const { id, from, to } of paths) move(from[0] + ((to[0] - from[0]) * k) / steps, from[1] + ((to[1] - from[1]) * k) / steps, id);
  }
}

// ---- The phone's keyboard ----
//
// Stage 2, build step 3. Chrome on Android lays the keyboard over the page: the layout keeps its
// size and only the visual viewport gets shorter, and its top may move. A test opens the keyboard
// with keyboardTo, types on the hidden box as keyboard A does (typeOn), or replays one of proof 2's
// Live steps through the box's own listeners (keyboard). The sizes are the test's own.

/** The phone's keyboard: how tall it is, and the visual viewport's top, in CSS px. 0 tall is shut. */
export const phoneKeyboard = { tall: 0, top: 0 };
const viewportListeners = {};
/** The visual viewport: the window less the keyboard, at no zoom. */
const visualViewport = {
  get width() { return VIEW.w; },
  get height() { return VIEW.h - phoneKeyboard.tall; },
  get offsetTop() { return phoneKeyboard.top; },
  get offsetLeft() { return 0; },
  scale: 1,
  addEventListener: (type, fn) => { (viewportListeners[type] ??= []).push(fn); },
};

/** Whether a word is being composed on the hidden box: between its compositionstart and compositionend. */
let composing = false;

/**
 * The keyboard opens `tall` px, or shuts with 0, the visual viewport's top at `top`; the page is
 * told. A keyboard that shuts while a word is being composed keeps the word, and the composition
 * ends first.
 */
export function keyboardTo(tall, top = 0) {
  if (tall === 0 && composing) boxEvent('compositionend', { data: '' });
  phoneKeyboard.tall = tall;
  phoneKeyboard.top = top;
  for (const fn of viewportListeners.resize ?? []) fn({ type: 'resize' });
}

/**
 * An event on the hidden box, with a preventDefault that says whether the page called it. `box` is
 * the hidden box, or another one the keyboard types in (the password box).
 */
export function boxEvent(type, ev = {}, box = byId.get('typed')) {
  if (type === 'compositionstart') composing = true;
  if (type === 'compositionend') composing = false;
  let stopped = false;
  box.fire(type, { timeStamp: stamp, ...ev, preventDefault: () => { stopped = true; } });
  return stopped;
}

/**
 * Types `text` on the hidden box one character at a time, as keyboard A sends a space, a digit or
 * a mark: keydown with key code 229, beforeinput insertText, the box's new value, input, keyup.
 * A beforeinput the page stops changes nothing in the box. The time stamps move on 80 ms a key.
 * `box` is another box to type in: the password box.
 */
export function typeOn(text, box = byId.get('typed')) {
  for (const c of text) {
    const key = { key: 'Unidentified', code: '', keyCode: 229, isComposing: false };
    boxEvent('keydown', key, box);
    if (!boxEvent('beforeinput', { inputType: 'insertText', data: c, isComposing: false }, box)) {
      box._value = box.value.slice(0, box.selectionStart) + c + box.value.slice(box.selectionEnd);
      box.selectionStart = box.selectionStart + c.length;
      box.selectionEnd = box.selectionStart;
      boxEvent('input', { inputType: 'insertText', data: c, isComposing: false }, box);
    }
    boxEvent('keyup', key, box);
    stamp += 80;
  }
}

/**
 * Replays the Live step `id` of proof 2's keyboard trace (tests/wake/screen-input/recordings/
 * keyboard-A.txt) on the hidden box, through the page's own listeners: each key, beforeinput,
 * composition and input in turn, the box's value set to the trace's before each input, as the
 * phone's keyboard set it. "keyboard open" and "keyboard closed" open the keyboard `tall` px and
 * shut it; "tap keyboard" taps the dock's ⌨; "tap picture" is a tap on the stage's middle. The
 * probe's own lines (its sets, Done, focus, its Empty button, full screen, the turns) are its own
 * and are left out. Between two events `wait(ms)` is awaited, with the trace's time between them.
 * Gives each event fired with whether the page stopped it.
 */
export async function keyboard(id, { wait = null, tall = 150 } = {}) {
  const step = readTrace(TRACE_TEXT).steps.find((s) => s.id === id && s.mode === 'live');
  if (!step) throw new Error(`no Live step ${id} in the trace`);
  const box = byId.get('typed');
  const start = stamp;
  const fired = [];
  let last = null;
  for (const e of step.events) {
    if (e.box === 'line') continue;
    if (wait && last !== null && e.at > last) await wait(e.at - last);
    last = e.at;
    stamp = start + e.at;
    const fire = (type, ev) => fired.push({ at: e.at, type, stopped: boxEvent(type, ev) });
    if (e.kind === 'keydown' || e.kind === 'keyup') {
      fire(e.kind, { key: e.key, code: '', keyCode: e.keyCode, isComposing: e.isComposing });
    } else if (e.kind === 'composition') {
      fire(`composition${e.what}`, { data: '' });
    } else if (e.kind === 'beforeinput') {
      fire('beforeinput', { inputType: e.inputType, data: null, isComposing: e.isComposing });
    } else if (e.kind === 'input') {
      box._value = e.value;
      [box.selectionStart, box.selectionEnd] = e.caret;
      fire('input', { inputType: e.inputType, isComposing: e.isComposing });
    } else if (e.kind === 'keyboard') {
      keyboardTo(e.open ? tall : 0);
    } else if (e.kind === 'tap' && e.what === 'keyboard') {
      byId.get('dockKeys').fire('click');
    } else if (e.kind === 'tap' && e.what === 'picture') {
      down(VIEW.w / 2, VIEW.h / 2, 9);
      stamp += 40;
      up(VIEW.w / 2, VIEW.h / 2, 9);
    }
  }
  return fired;
}

// ---- What the test looks at afterwards ----

export const seen = {
  sources: [],      // every EventSource made
  fetches: [],      // every fetch call: { url, init, how, aborted }
  pcs: [],          // every RTCPeerConnection made
  locks: [],        // every wake lock handed out
  fullScreen: { asked: 0, left: 0, locked: 0, unlocked: 0 },
  orientations: [], // the kind of every orientation lock asked for, in order
  vibrations: 0,
  buzzes: [],       // the pattern of each vibration, in order
  cameras: [],      // every camera stream handed out: { stopped }
  storageTouched: 0,
  backs: 0,         // every step back in the history the page asked for
  replaced: [],     // every address that was to take the page's place
};
/**
 * How the next fetch calls answer: 'ok' (the default), 'hold', 'fail', or { status, json }. And
 * what else is to go wrong, or to take its time: with `gatheringHeld` a new connection has not
 * gathered its addresses until the test calls its gathers(); with `formatsHold` or `cameraHolds`
 * true, the barcode reader's formats or the camera wait, and the plan's field becomes the
 * function that lets them go on. With `fullScreenAsks` a list, each request for full screen waits,
 * and the list gets the function that grants it.
 */
export const plan = {
  fetch: [], sourceThrows: false, offerThrows: false, answerSdp: null, wakeLockRefused: false, statsThrow: false,
  gatheringHeld: false, formatsHold: false, cameraHolds: false, cameraRefused: false, fullScreenAsks: null,
};

export const response = (status, json) => ({
  status,
  ok: status >= 200 && status < 300,
  json: async () => { if (json === undefined) throw new Error('no body'); return json; },
});

// ---- The message service and the link ----

/** A stream that does nothing by itself: the test opens it, fails it, and says what comes on it. */
class FakeEventSource {
  constructor(url) {
    if (plan.sourceThrows) throw new Error('no EventSource here');
    this.url = url; this.closed = false;
    seen.sources.push(this);
  }
  close() { this.closed = true; }
  opens() { this.onopen?.({}); }
  fails() { this.onerror?.({}); }
  says(data) { this.onmessage?.({ data }); }
}

/** The answer the stand-in connection makes, unless plan.answerSdp gives another. */
export const ANSWER_SDP = 'v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\na=fingerprint:sha-256 AB:CD:EF:01\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n';

/** A connection that never links by itself: the test sets its states and calls its handlers. */
class FakePc {
  constructor(config) {
    this.config = config; this.connectionState = 'new'; this.iceConnectionState = 'new';
    this.iceGatheringState = plan.gatheringHeld ? 'new' : 'complete';
    this.closed = false; this.localDescription = null; this.remote = null; this.stats = new Map();
    this.listeners = {};
    seen.pcs.push(this);
  }
  async setRemoteDescription(d) {
    if (this.closed) throw new Error('closed');
    if (plan.offerThrows) throw new Error('a bad offer');
    this.remote = d;
  }
  /** The offer the page applied, as Chrome names it: the bond reads the helper's fingerprint from it. */
  get remoteDescription() { return this.remote; }
  async createAnswer() { return { type: 'answer', sdp: plan.answerSdp ?? ANSWER_SDP }; }
  async setLocalDescription(d) {
    this.localDescription = d;
    if (this.iceGatheringState === 'new') this.iceGatheringState = 'gathering';
  }
  addEventListener(type, fn) { (this.listeners[type] ??= new Set()).add(fn); }
  removeEventListener(type, fn) { this.listeners[type]?.delete(fn); }
  /** The addresses are gathered: the local description has `lines` more, and the state reads complete. */
  gathers(lines = '') {
    this.localDescription = { ...this.localDescription, sdp: this.localDescription.sdp + lines };
    this.iceGatheringState = 'complete';
    for (const fn of [...(this.listeners.icegatheringstatechange ?? [])]) fn();
  }
  async getStats() {
    if (plan.statsThrow) throw new Error('no statistics');
    return this.stats;
  }
  close() { this.closed = true; this.connectionState = 'closed'; }
}

/** A data channel as the helper opens it. What the page sends on it is kept in `sent`. */
export function channel(label, readyState = 'open') {
  return {
    label, readyState, bufferedAmount: 0, sent: [], binaryType: 'blob',
    send(text) { if (this.readyState !== 'open') throw new Error('not open'); this.sent.push(text); },
  };
}

/** Keeps the call for the test to read, and answers it as plan.fetch says. A held call is settled by the test. */
function fakeFetch(url, init = {}) {
  const how = plan.fetch.shift() ?? 'ok';
  const call = { url, init, how, aborted: false };
  seen.fetches.push(call);
  plan.onFetch?.(call);
  return new Promise((resolve, reject) => {
    call.resolve = resolve;
    call.reject = reject;
    init.signal?.addEventListener('abort', () => { call.aborted = true; reject(new DOMException('Aborted', 'AbortError')); });
    if (how === 'ok') resolve(response(200));
    else if (how === 'fail') reject(new TypeError('Failed to fetch'));
    else if (how !== 'hold') resolve(response(how.status, how.json));
  });
}

// ---- Storage ----

/**
 * A small IndexedDB: one database, object stores as Maps. `broken` makes open throw,
 * `failWrites` makes put fail, `hangs` makes open never answer, and `slow` makes every open
 * wait until the test calls answer().
 */
export function fakeIndexedDB({ broken = false, failWrites = false, hangs = false, slow = false } = {}) {
  const stores = new Map();
  const waiting = [];
  let made = false;
  return {
    stores,
    opened: 0,
    /** Lets a slow store answer every open that is waiting. */
    answer() { for (const go of waiting.splice(0)) go(); },
    open() {
      seen.storageTouched += 1;
      this.opened += 1;
      if (broken) throw new Error('no storage here');
      const request = {};
      if (hangs) return request;
      const later = slow ? (go) => { waiting.push(go); } : queueMicrotask;
      later(() => {
        request.result = {
          createObjectStore: (name) => { stores.set(name, new Map()); },
          transaction: (name) => {
            const store = stores.get(name);
            if (!store) throw new Error('NotFoundError');
            const tx = {};
            const done = (work) => {
              const r = {};
              r.result = work();
              // A request tells its success before its transaction completes, as in a browser,
              // so what its answer asks of the store next is part of the same transaction.
              queueMicrotask(() => r.onsuccess?.());
              queueMicrotask(() => tx.oncomplete?.());
              return r;
            };
            tx.objectStore = () => ({
              get: (key) => done(() => store.get(key)),
              put: (value, key) => {
                if (!failWrites) return done(() => { store.set(key, value); });
                queueMicrotask(() => { tx.error = new Error('QuotaExceededError'); tx.onerror?.(); });
                return {};
              },
              delete: (key) => done(() => { store.delete(key); }),
            });
            return tx;
          },
          close() {},
        };
        // A database the test filled beforehand was made on an earlier visit.
        if (!made && stores.size === 0) request.onupgradeneeded?.();
        made = true;
        request.onsuccess?.();
      });
      return request;
    },
  };
}

/** A localStorage. `broken` makes every call throw. */
export function fakeLocalStorage({ broken = false } = {}) {
  const items = new Map();
  const touch = () => { seen.storageTouched += 1; if (broken) throw new Error('storage is off'); };
  return {
    items,
    getItem: (name) => { touch(); return items.has(name) ? items.get(name) : null; },
    setItem: (name, value) => { touch(); items.set(name, String(value)); },
  };
}

/**
 * The tab's sessionStorage, which has only the wake app's mark (View screen in one tap). It is not
 * the page's own storage, so a look at it does not count in seen.storageTouched.
 */
export function fakeSessionStorage() {
  const items = new Map();
  return {
    items,
    getItem: (name) => (items.has(name) ? items.get(name) : null),
    setItem: (name, value) => { items.set(name, String(value)); },
    removeItem: (name) => { items.delete(name); },
  };
}

// ---- The browser ----

/** What the barcode reader finds at its next looks: each entry is a list of raw values. */
export const codesToFind = [];

/**
 * Puts the stand-in browser in place. Call it before the page's modules are imported.
 * `indexedDB` and `localStorage` take a stand-in store (fakeIndexedDB, fakeLocalStorage); left
 * out, any touch of that storage throws and is counted. `scanner` false leaves BarcodeDetector
 * out; `camera` false refuses the camera. The tab's sessionStorage is an empty one unless
 * `sessionStorage` gives another. Returns the navigator, for a test to change.
 */
export function browser({
  hostname = '127.0.0.1', search = '?dev', indexedDB = null, localStorage = null, sessionStorage = fakeSessionStorage(),
  scanner = true, camera = true,
} = {}) {
  globalThis.setTimeout = (fn, ms = 0, ...args) => {
    const id = nextTimer++;
    timers.set(id, { at: clock.steady + Math.max(0, Number(ms) || 0), fn: () => fn(...args), every: null });
    return id;
  };
  globalThis.setInterval = (fn, ms = 0, ...args) => {
    const id = nextTimer++;
    const every = Math.max(1, Number(ms) || 0);
    timers.set(id, { at: clock.steady + every, fn: () => fn(...args), every });
    return id;
  };
  globalThis.clearTimeout = (id) => { timers.delete(id); };
  globalThis.clearInterval = globalThis.clearTimeout;
  // The frame clock (stage 2): the next drawn frame is a timer 16 ms on, so advance steps it, and
  // a frame still asked for at the end of a test shows up as a timer left running.
  globalThis.requestAnimationFrame = (fn) => globalThis.setTimeout(() => fn(clock.steady), 16);
  globalThis.cancelAnimationFrame = globalThis.clearTimeout;
  Object.defineProperty(globalThis, 'performance', { value: { now: () => clock.steady }, configurable: true });
  Date.now = () => clock.wall;

  // The way home by the address is only noted, and the page stays.
  globalThis.location = { hostname, search, replace: (url) => { seen.replaced.push(url); } };
  globalThis.document = {
    documentElement: root,
    hidden: false,
    get activeElement() { return focused; },
    fullscreenElement: null,
    getElementById: (id) => byId.get(id) ?? null,
    createElement: (tag) => new El('', tag, false),
    addEventListener: (type, fn) => { (docListeners[type] ??= []).push(fn); },
    exitFullscreen: async () => { seen.fullScreen.left += 1; globalThis.document.fullscreenElement = null; },
  };
  root.requestFullscreen = async () => {
    seen.fullScreen.asked += 1;
    if (plan.fullScreenAsks) await new Promise((resolve) => { plan.fullScreenAsks.push(resolve); });
    globalThis.document.fullscreenElement = root;
  };
  globalThis.window = {
    addEventListener: (type, fn) => { (winListeners[type] ??= []).push(fn); },
    screen: {
      orientation: {
        lock: async (kind) => { seen.fullScreen.locked += 1; seen.orientations.push(kind); },
        unlock: () => { seen.fullScreen.unlocked += 1; },
      },
    },
    visualViewport,
  };
  const navigator = {
    onLine: true,
    vibrate: (pattern) => { seen.vibrations += 1; seen.buzzes.push(pattern); return true; },
    wakeLock: {
      request: async () => {
        if (plan.wakeLockRefused) throw new DOMException('Not allowed', 'NotAllowedError');
        const lock = { released: false, release: async () => { lock.released = true; } };
        seen.locks.push(lock);
        return lock;
      },
    },
    storage: { persist: async () => { seen.persistAsked = (seen.persistAsked ?? 0) + 1; return true; } },
    mediaDevices: {
      getUserMedia: async () => {
        seen.cameraAsked = (seen.cameraAsked ?? 0) + 1;
        if (plan.cameraHolds) await new Promise((resolve) => { plan.cameraHolds = resolve; });
        if (!camera || plan.cameraRefused) throw new DOMException('Not allowed', 'NotAllowedError');
        const stream = { stopped: false, getTracks: () => [{ stop: () => { stream.stopped = true; } }] };
        seen.cameras.push(stream);
        return stream;
      },
    },
  };
  Object.defineProperty(globalThis, 'navigator', { value: navigator, configurable: true });
  globalThis.ImageData = class {
    constructor(data, w, h) {
      if (data.length !== w * h * 4) throw new Error('size');
      this.data = data; this.width = w; this.height = h;
    }
  };
  globalThis.MediaStream = class { constructor(tracks) { this.tracks = tracks; } };
  globalThis.EventSource = FakeEventSource;
  globalThis.RTCPeerConnection = FakePc;
  globalThis.fetch = fakeFetch;
  if (scanner) {
    globalThis.BarcodeDetector = class {
      static getSupportedFormats = async () => {
        if (plan.formatsHold) await new Promise((resolve) => { plan.formatsHold = resolve; });
        return ['qr_code'];
      };
      detect = async () => (codesToFind.shift() ?? []).map((rawValue) => ({ rawValue }));
    };
  }
  // Storage that must not be touched says so when it is.
  const untouchable = (name) => new Proxy({}, { get() { seen.storageTouched += 1; throw new Error(`${name} was touched`); } });
  globalThis.indexedDB = indexedDB ?? untouchable('indexedDB');
  globalThis.localStorage = localStorage ?? untouchable('localStorage');
  Object.defineProperty(globalThis, 'sessionStorage', { value: sessionStorage, configurable: true, writable: true });
  // The tab's history: a step back is only noted, and the page stays. A test may look at that moment.
  globalThis.history = { back: () => { seen.backs += 1; plan.onBack?.(); } };
  return navigator;
}

/**
 * Imports the page's modules, the driver last, and waits for the page's first drawing. `driver`
 * is screen.js itself: stage 2's tests call its control handlers, as the UI will.
 */
export async function load() {
  const ui = await import(new URL('screen-ui.js', APP).href);
  const logic = await import(new URL('screen-logic.js', APP).href);
  const view = await import(new URL('screen-view.js', APP).href);
  const driver = await import(new URL('screen.js', APP).href);
  await until(() => root.dataset.state !== undefined || timers.size > 0, 'the first drawing');
  return { ui, logic, view, els: ui.els, driver };
}

let loads = 1;
/**
 * A second page load of the driver alone: the DOM and the other modules stay as they are. Gives
 * that load's driver, for a test that calls its handlers as the UI does.
 */
export async function reload() {
  loads += 1;
  const driver = await import(`${new URL('screen.js', APP).href}?load=${loads}`);
  await settle();
  return driver;
}

// ---- A pairing to test with, and the page as a test sees it ----

export const TEST_U = 'rws-testUp0000000000000000';
export const TEST_D = 'rws-testDown00000000000000';
/** A made-up pairing code, as RigWake Setup would show it. */
export function makeCode(logic, { u = TEST_U, d = TEST_D } = {}) {
  const k = Uint8Array.from({ length: 32 }, (_, i) => i + 1);
  const json = JSON.stringify({ v: 1, k: logic.bytesToBase64url(k), u, d });
  return logic.SCREEN_PREFIX + logic.bytesToBase64url(new TextEncoder().encode(json));
}

/** A made-up bond secret, for makeBonded: 32 bytes that are not makeCode's key. */
export const TEST_BOND = Uint8Array.from({ length: 32 }, (_, i) => 200 - i);
/**
 * Stores a bonded record in `idb`, as the page stores one once a bond is made (stage 2, build
 * step 4): { up, down, u, d, bonded: true }, the two keys made from a secret as a pairing's are
 * from its key. Gives the keys, for the test to play the helper with. Each call reads `b` only.
 */
export async function makeBonded(logic, idb, { b = TEST_BOND, u = TEST_U, d = TEST_D } = {}) {
  const keys = await logic.deriveKeys(Uint8Array.from(b));
  idb.stores.set('pairing', new Map([['pairing', { up: keys.up, down: keys.down, u, d, bonded: true }]]));
  return keys;
}

/** The name of the view the page shows, as it writes it on the root element. */
export const state = () => root.dataset.state;
export const hide = () => { globalThis.document.hidden = true; for (const fn of docListeners.visibilitychange ?? []) fn(); };
export const unhide = () => { globalThis.document.hidden = false; for (const fn of docListeners.visibilitychange ?? []) fn(); };
export const pageHide = () => { for (const fn of winListeners.pagehide ?? []) fn(); };
export const pageShow = () => { for (const fn of winListeners.pageshow ?? []) fn({ type: 'pageshow', persisted: true }); };
export const focusedEl =() => focused;
