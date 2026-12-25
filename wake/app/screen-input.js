// RigWake Screen input logic. Pure helpers: no DOM, no timers, no network, no storage, no
// imports, and no clock of its own: every function is handed the time it needs.
// The typing part follows "Live" and "Proof 2: the phone's keyboard (as found)" in the stage 2
// design: the hidden box holds the filler, then the tail; each change to it is sent as some
// backspaces, then text. The inp part follows "The input channel": the key names, the phone's
// packet and the helper's answer, and the sender. The gesture part is "The gesture sorter", and
// the pointing part "Pad: the acceleration curve" and "Scroll".
// Tested with `node --test tests/wake/screen-input.test.mjs`.

const freeze = (value) => {
  if (value && typeof value === 'object' && !Object.isFrozen(value)) {
    Object.freeze(value);
    for (const inner of Object.values(value)) freeze(inner);
  }
  return value;
};

/** A text as its code points, so a pair is never split in two. */
const points = (text) => [...(typeof text === 'string' ? text : '')];

// ---- Typing: what changed in the box ----------------------------------------

/** The filler the box holds before the tail: the no-break space, as proof 2 found it works. */
export const FILLER = '\xA0';
/** A tail longer than this is trimmed, to its last TAIL_KEEP, when no word is being composed. */
export const TAIL_MOST = 200;
export const TAIL_KEEP = 100;

const SEGMENTER = typeof Intl === 'object' && typeof Intl.Segmenter === 'function'
  ? new Intl.Segmenter('en', { granularity: 'grapheme' })
  : null;

/** The code point places where a whole character starts, and the end; null where unknown. */
function wholeAt(text) {
  if (!SEGMENTER) return null;
  const list = points(text);
  const units = new Set([...SEGMENTER.segment(text)].map((s) => s.index));
  units.add(text.length);
  const out = new Set();
  let unit = 0;
  for (let i = 0; i <= list.length; i += 1) {
    if (units.has(unit)) out.add(i);
    if (i < list.length) unit += list[i].length;
  }
  return out;
}

/**
 * What changed in the box: the longest common start is kept; `back` is how many characters of
 * `before` come after it, `text` is what comes after it in `after`. Counted in code points, and
 * the start is moved back to where a whole character begins in both, so a pair, a joined mark or
 * an emoji is never split.
 */
export function typedDiff(before, after) {
  const a = points(before);
  const b = points(after);
  let i = 0;
  while (i < a.length && i < b.length && a[i] === b[i]) i += 1;
  const inA = wholeAt(before);
  const inB = wholeAt(after);
  if (inA && inB) while (i > 0 && !(inA.has(i) && inB.has(i))) i -= 1;
  return { back: a.length - i, text: b.slice(i).join('') };
}

/** A text as runs of text and the Enter and Tab keys. A CR and LF together are one Enter. */
export function typedParts(text) {
  const parts = [];
  const list = points(text);
  let run = '';
  const flush = () => {
    if (run) parts.push({ text: run });
    run = '';
  };
  for (let i = 0; i < list.length; i += 1) {
    const c = list[i];
    if (c === '\r' || c === '\n') {
      flush();
      parts.push({ key: 'Enter' });
      if (c === '\r' && list[i + 1] === '\n') i += 1;
    } else if (c === '\t') {
      flush();
      parts.push({ key: 'Tab' });
    } else run += c;
  }
  flush();
  return parts;
}

/**
 * The tail, trimmed when it passed TAIL_MOST and no word is being composed: to its last
 * TAIL_KEEP, cut after its first space there, and moved on to where a whole character starts.
 */
export function tailAfter(tail, composing) {
  const list = points(tail);
  if (composing || list.length <= TAIL_MOST) return tail;
  const start = list.length - TAIL_KEEP;
  const space = list.indexOf(' ', start);
  let cut = space >= 0 ? space + 1 : start;
  const whole = wholeAt(tail);
  if (whole) while (cut < list.length && !whole.has(cut)) cut += 1;
  return list.slice(cut).join('');
}

/** The box's tail: what it holds after the filler, or all of it if the filler is gone. */
export function tailOf(box) {
  const text = typeof box === 'string' ? box : '';
  return text.startsWith(FILLER) ? text.slice(FILLER.length) : text;
}

// ---- Typing: real keys, the box set, one event at a time ---------------------

/** A change that asks for more backspaces than this sends only its text. */
export const BACK_MOST = 200;
/** An Enter from beforeinput this soon after one from keydown is the same press, in ms. */
export const ENTER_JOIN_MS = 100;
/** The keys a keydown may name to be stopped and sent as a tap. */
export const REAL_KEYS = freeze(['Enter', 'Backspace', 'Tab', 'Escape', 'Delete', 'Home', 'End', 'PageUp', 'PageDown',
  'ArrowLeft', 'ArrowUp', 'ArrowRight', 'ArrowDown']);
/** What the page shows for a note typedStep gives. */
export const TYPED_NOTES = freeze({
  too_much: 'The phone\'s keyboard changed too much at once. Check the text on the PC.',
});

/**
 * The box as the page knows it: its value after the last input or set, whether a word is being
 * composed, a set that waits for the composition's end, the floor (while a set waits, the box's
 * length in code points when it was asked for: nothing before it is sent again), whether the
 * floor is soft (set by a modifier's use alone: it goes down with the word), and when the last
 * keydown Enter was taken.
 */
export const TYPED_START = freeze({ box: FILLER, composing: false, pending: null, floor: null, soft: false, enterAt: null });

const isEnterType = (type) => type === 'insertLineBreak' || type === 'insertParagraph';
/** A paste into the box, from the keyboard's own clipboard or a drop: it goes through the paste check. */
const PASTE_TYPES = freeze(['insertFromPaste', 'insertFromPasteAsQuotation', 'insertFromDrop', 'insertFromYank']);

/**
 * The real key a keydown names, or null. A key is real only when it is one of REAL_KEYS, its key
 * code is not 229 and no word is being composed. Backspace is real only on an empty tail: while
 * the tail holds text it is left to the box, whose change sends it (proof 2).
 */
export function realKey(ev, state) {
  if (!ev || !REAL_KEYS.includes(ev.key)) return null;
  if (ev.keyCode === 229 || ev.isComposing || state?.composing) return null;
  if (ev.key === 'Backspace' && tailOf(state?.box) !== '') return null;
  return ev.key;
}

/**
 * The rule for setting the box: never while a word is being composed. Then nothing is set and
 * the value waits in `pending` for compositionend. Only the filler alone is asked for this way:
 * a value made from the tail would be old by the composition's end. A set is asked for when the
 * PC's caret may have moved, so the box as it is then is behind the caret: the floor keeps every
 * change until compositionend to what comes after it. With `soft` the set is asked for after a
 * use of Ctrl, Alt or Win alone (a shortcut the PC never typed as text): that floor goes down with
 * the word, so a letter typed again in its place is sent. A floor set any other way stays firm.
 */
export function writeBox(state, value, soft = false) {
  if (state.composing) {
    const kept = soft && (state.floor === null || state.soft);
    return { state: { ...state, pending: value, floor: points(state.box).length, soft: kept }, set: null };
  }
  return { state: { ...state, box: value, pending: null, floor: null, soft: false }, set: value };
}

/** The box with its filler back and its tail trimmed, or null when it needs neither. */
function boxFixed(box, composing) {
  const tail = tailOf(box);
  const kept = tailAfter(tail, composing);
  return box.startsWith(FILLER) && kept === tail ? null : FILLER + kept;
}

const result = (state, out = [], set = null, stop = false, note = null) => ({ state, out, set, stop, note });
/** A key tap, as the sender's input vocabulary has it. */
const keyTap = (key) => ({ type: 'key', key, action: 'tap', count: 1 });

/**
 * One event of the hidden box, from the state before it, to what the page does: the state after,
 * what goes to the PC (`out`, in order, items of the sender's input vocabulary:
 * `{ type: 'text', back, text }` and `{ type: 'key', key, action: 'tap', count }`), the value to
 * set the box to now (`set`, or null), whether to stop the event (`stop`), and a note to show
 * (`note`, a key of TYPED_NOTES, or null). A paste into the box is stopped and given whole as
 * `{ type: 'paste', text }`, which is not a sender item: the page sends it through its paste
 * check, as Paste from phone.
 * Events: `keydown { key, keyCode, isComposing, at }`, `beforeinput { inputType, data, at }`
 * (`data`: a paste's text, which the page reads from the event), `input { value, isComposing }`,
 * `compositionstart`, `compositionend`, and `empty` when the page empties the tail (a key-row
 * key, a click, control off, the keyboard closed, a refusal), with `use: true` when it is for a
 * use of Ctrl, Alt or Win alone (see writeBox). `at` is the event's time in ms.
 * Any other event changes nothing.
 */
export function typedStep(state, ev) {
  switch (ev?.type) {
    case 'keydown': {
      const key = realKey(ev, state);
      if (!key) return result(state);
      const s = key === 'Enter' ? { ...state, enterAt: ev.at } : state;
      if (key === 'Backspace') return result(s, [keyTap(key)], null, true);
      const w = writeBox(s, FILLER);
      return result(w.state, [keyTap(key)], w.set, true);
    }
    case 'beforeinput': {
      if (PASTE_TYPES.includes(ev.inputType)) {
        // Never typed straight in: each line break would go as Enter with no question.
        const w = writeBox(state, FILLER);
        const text = typeof ev.data === 'string' ? ev.data : '';
        return result(w.state, text ? [{ type: 'paste', text }] : [], w.set, true);
      }
      if (!isEnterType(ev.inputType)) return result(state);
      // Only a keydown Enter opens the join, and it covers one beforeinput at most.
      if (state.enterAt !== null && ev.at - state.enterAt <= ENTER_JOIN_MS) return result({ ...state, enterAt: null }, [], null, true);
      const w = writeBox(state, FILLER);
      return result(w.state, [keyTap('Enter')], w.set, true);
    }
    case 'input': {
      const value = typeof ev.value === 'string' ? ev.value : '';
      // Each input says whether a word is being composed. One that says no ends a composition
      // the page thought was running (its compositionend never came), as compositionend would.
      const composing = Boolean(ev.isComposing);
      const past = (box) => points(box).slice(state.floor ?? 0).join('');
      const { back, text } = typedDiff(past(state.box), past(value));
      // A soft floor goes down with the word: what the keyboard takes back below it was never typed
      // on the PC as text, and what it types again in its place is sent.
      const length = points(value).length;
      const floor = composing && state.soft && state.floor !== null && length < state.floor ? length : state.floor;
      const s = { ...state, box: value, composing, floor, ...(composing ? {} : { pending: null, floor: null, soft: false }) };
      if (back > BACK_MOST) {
        const w = writeBox(s, FILLER);
        return result(w.state, text ? [{ type: 'text', back: 0, text }] : [], w.set, false, 'too_much');
      }
      const out = back || text ? [{ type: 'text', back, text }] : [];
      const fixed = composing ? null : state.pending ?? boxFixed(value, false);
      if (fixed === null) return result(s, out);
      const w = writeBox(s, fixed);
      return result(w.state, out, w.set);
    }
    case 'compositionstart':
      return result({ ...state, composing: true });
    case 'compositionend': {
      const s = { ...state, composing: false, pending: null, floor: null, soft: false };
      const want = state.pending ?? boxFixed(s.box, false);
      if (want === null) return result(s);
      const w = writeBox(s, want);
      return result(w.state, [], w.set);
    }
    case 'empty': {
      const w = writeBox(state, FILLER, ev.use === true);
      return result(w.state, [], w.set);
    }
    default:
      return result(state);
  }
}

/**
 * An `input` event of nobody's typing: the browser put a password in the box itself, or an undo or
 * a redo brought something back.
 */
const FILLED_IN = freeze([undefined, null, '', 'insertReplacementText', 'historyUndo', 'historyRedo']);

/**
 * One event of the password box (full access, build step 3), which is the typing box while one of
 * Windows' own screens shows. The same events and the same result as typedStep, and `input` gives
 * its `inputType` too. Each change goes at once, and after every event the box holds the filler
 * alone, so nothing typed stays in it or in the state. The filler stays, because a Backspace with
 * key code 229 shows only as a change of the box. While a word is being composed the box can't be
 * set: its letters still go one by one, and it is emptied at the composition's end. What the
 * browser fills in by itself (a stored password) is thrown away and never sent, and so is what an
 * undo or a redo brings back.
 */
export function secretStep(state, ev) {
  if (ev?.type === 'input' && FILLED_IN.includes(ev.inputType)) {
    const w = writeBox(TYPED_START, FILLER);
    return result(w.state, [], w.set);
  }
  const r = typedStep(state, ev);
  if (r.state.composing || r.state.box === FILLER) return r;
  const w = writeBox(r.state, FILLER);
  return { ...r, state: w.state, set: w.set };
}

// ---- inp: the key names -------------------------------------------------------
//
// "The input channel" in the stage 2 design. The phone's packet is type 2 and the helper's answer
// type 3, little-endian, like the fast packet.

/**
 * The key table: each named key by its W3C `code` name, with its code on the wire, the scan code
 * (set 1) with 0x80 added for an extended key. These 32 and no others.
 */
export const INP_KEYS = freeze({
  Escape: 0x01, Backspace: 0x0e, Tab: 0x0f, Enter: 0x1c, ControlLeft: 0x1d, ShiftLeft: 0x2a, AltLeft: 0x38, Space: 0x39,
  F1: 0x3b, F2: 0x3c, F3: 0x3d, F4: 0x3e, F5: 0x3f, F6: 0x40, F7: 0x41, F8: 0x42, F9: 0x43, F10: 0x44, F11: 0x57,
  F12: 0x58, Home: 0xc7, ArrowUp: 0xc8, PageUp: 0xc9, ArrowLeft: 0xcb, ArrowRight: 0xcd, End: 0xcf, ArrowDown: 0xd0,
  PageDown: 0xd1, Insert: 0xd2, Delete: 0xd3, MetaLeft: 0xdb, ContextMenu: 0xdd,
});
/** The only keys that go down and up, and so the only ones that can be held: the four left modifiers. */
export const HELD_KEYS = freeze(['ControlLeft', 'ShiftLeft', 'AltLeft', 'MetaLeft']);
const KEY_CODES = new Set(Object.values(INP_KEYS));
const MODIFIER_CODES = new Set(HELD_KEYS.map((name) => INP_KEYS[name]));

// ---- inp: the packet and the answer ---------------------------------------------

/** The wire's numbers: types, version, sizes and limits. */
export const INP = freeze({
  PACKET: 2, ANSWER: 3, VERSION: 1, HEAD: 20, MOST: 1000, EVENTS: 64, HELD: 8, TEXT: 120, TAPS: 32, WHEEL: 1200,
  ANSWER_HEAD: 28, RECORDS: 8,
});
/** The event kinds, numbered 1 to 6 on the wire. */
const KINDS = ['btn', 'key', 'chr', 'whl', 'txt', 'rel'];
/**
 * The helper's refusal reasons by their number. 3 is kept free. 14 and 15 are full access's: a
 * release still owed (under reach full), and the half second after a return or a change of desktop.
 */
export const INP_REASONS = freeze({
  1: 'grant', 2: 'cap', 4: 'admin', 5: 'desktop', 6: 'own', 7: 'nokey', 8: 'full', 9: 'mods', 10: 'aim', 11: 'nofocus',
  12: 'lock', 13: 'failed', 14: 'owed', 15: 'wait',
});
/** A reason's name; any number the page doesn't know, 3 among them, is 'other'. */
export const reasonOf = (number) => (Object.hasOwn(INP_REASONS, number) ? INP_REASONS[number] : 'other');

const UTF8_OUT = new TextEncoder();
/** Strict UTF-8: a fault on anything that isn't, and a byte order mark kept as a character. */
const UTF8_IN = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });

/** Bytes from a Uint8Array or an ArrayBuffer, or null. */
const bytesOf = (bytes) => {
  if (bytes instanceof Uint8Array) return bytes;
  return bytes instanceof ArrayBuffer ? new Uint8Array(bytes) : null;
};
const viewOf = (b) => new DataView(b.buffer, b.byteOffset, b.byteLength);
/** A UTF-16 unit a chr event may carry: not a surrogate, not below U+0020, not U+007F to U+009F. */
const unitAllowed = (unit) => unit >= 0x20 && !(unit >= 0x7f && unit <= 0x9f) && !(unit >= 0xd800 && unit <= 0xdfff);
/** A character a txt event may carry: not below U+0020, not U+007F to U+009F. */
const charAllowed = (char) => {
  const point = char.codePointAt(0);
  return point >= 0x20 && !(point >= 0x7f && point <= 0x9f);
};
const size = (n) => (Number.isInteger(n) && n > 0 ? n : 0);

/**
 * Reads a phone's packet as the helper does, against the current epoch and the picture's size,
 * `w` by `h` desktop pixels. Gives `{ reads }`, `{ stale: true }` for another epoch, or `{ fault }`
 * with the first fault found: 'frame', 'header', 'place', 'keys', 'events' or 'length'. The order:
 * the frame; the epoch, before the shape, so an old packet is never bad; the packet number and the
 * button and flag bits; the place; the counts; `next` above `n`; the held keys; each event in
 * turn; and last, bytes left over. The page uses it to check what it builds; the page's tests use
 * it for the stand-in helper.
 */
export function readInp(bytes, { epoch, w, h } = {}) {
  const b = bytesOf(bytes);
  const bad = (fault) => ({ fault });
  if (!b || b.length < INP.HEAD || b.length > INP.MOST || b[0] !== INP.PACKET || b[1] !== INP.VERSION) return bad('frame');
  const v = viewOf(b);
  if (v.getUint16(2, true) !== epoch) return { stale: true };
  const [W, H] = [size(w), size(h)];
  const pkt = v.getUint32(4, true);
  const next = v.getUint32(8, true);
  const x = v.getUint16(12, true);
  const y = v.getUint16(14, true);
  const [buttons, flags, kn, n] = [b[16], b[17], b[18], b[19]];
  if (pkt === 0 || (buttons & ~0x07) !== 0 || (flags & ~0x01) !== 0) return bad('header');
  const pos = (flags & 0x01) !== 0;
  if (pos ? x >= W || y >= H : x !== 0 || y !== 0) return bad('place');
  if (kn > INP.HELD) return bad('keys');
  if (n > INP.EVENTS) return bad('events');
  if (next <= n) return bad('header');
  if (INP.HEAD + kn > b.length) return bad('length');
  const keys = [...b.subarray(INP.HEAD, INP.HEAD + kn)];
  if (!keys.every((code, i) => MODIFIER_CODES.has(code) && (i === 0 || code > keys[i - 1]))) return bad('keys');

  let at = INP.HEAD + kn;
  /** Where the next `count` bytes start, or -1 when fewer are left. */
  const take = (count) => {
    if (at + count > b.length) return -1;
    at += count;
    return at - count;
  };
  const onPicture = (px, py) => px < W && py < H;
  const events = [];
  for (let i = 0; i < n; i += 1) {
    const head = take(1);
    if (head < 0) return bad('length');
    const kind = KINDS[b[head] - 1];
    if (kind === 'btn') {
      const e = take(6);
      if (e < 0) return bad('length');
      const [button, action, ex, ey] = [b[e], b[e + 1], v.getUint16(e + 2, true), v.getUint16(e + 4, true)];
      if (button > 2 || action > 1) return bad('events');
      if (!onPicture(ex, ey)) return bad('place');
      events.push({ kind, button, action, x: ex, y: ey });
    } else if (kind === 'key') {
      const e = take(3);
      if (e < 0) return bad('length');
      const [code, action, count] = [b[e], b[e + 1], b[e + 2]];
      const counted = action === 2 ? count >= 1 && count <= INP.TAPS : count === 1 && MODIFIER_CODES.has(code);
      if (!KEY_CODES.has(code) || action > 2 || !counted) return bad('events');
      events.push({ kind, code, action, count });
    } else if (kind === 'chr') {
      const e = take(2);
      if (e < 0) return bad('length');
      const unit = v.getUint16(e, true);
      if (!unitAllowed(unit)) return bad('events');
      events.push({ kind, unit });
    } else if (kind === 'whl') {
      const e = take(8);
      if (e < 0) return bad('length');
      const [dx, dy, ex, ey] = [v.getInt16(e, true), v.getInt16(e + 2, true), v.getUint16(e + 4, true), v.getUint16(e + 6, true)];
      if (Math.abs(dx) > INP.WHEEL || Math.abs(dy) > INP.WHEEL || (dx === 0 && dy === 0)) return bad('events');
      if (!onPicture(ex, ey)) return bad('place');
      events.push({ kind, dx, dy, x: ex, y: ey });
    } else if (kind === 'txt') {
      const len = take(1);
      if (len < 0) return bad('length');
      if (b[len] < 1 || b[len] > INP.TEXT) return bad('events');
      const raw = take(b[len]);
      if (raw < 0) return bad('length');
      let text;
      try {
        text = UTF8_IN.decode(b.subarray(raw, raw + b[len]));
      } catch {
        return bad('events');
      }
      if (![...text].every(charAllowed)) return bad('events');
      events.push({ kind, text });
    } else if (kind === 'rel') {
      events.push({ kind });
    } else {
      return bad('events');
    }
  }
  if (at !== b.length) return bad('length');
  return { reads: { epoch, pkt, next, x, y, pos, buttons, keys, events } };
}

/** One event's fields, in the order readInp gives them, or null for a kind not on the wire. */
function eventFields(e) {
  switch (e?.kind) {
    case 'btn': return { kind: e.kind, button: e.button, action: e.action, x: e.x, y: e.y };
    case 'key': return { kind: e.kind, code: e.code, action: e.action, count: e.count };
    case 'chr': return { kind: e.kind, unit: e.unit };
    case 'whl': return { kind: e.kind, dx: e.dx, dy: e.dy, x: e.x, y: e.y };
    case 'txt': return { kind: e.kind, text: e.text };
    case 'rel': return { kind: e.kind };
    default: return null;
  }
}

/** One event's bytes, its fields written as given. */
function eventBytes(e) {
  const out = new Uint8Array(e.kind === 'txt' ? 0 : { btn: 7, key: 4, chr: 3, whl: 9, rel: 1 }[e.kind]);
  const v = viewOf(out);
  if (e.kind !== 'txt') out[0] = KINDS.indexOf(e.kind) + 1;
  if (e.kind === 'btn') {
    [out[1], out[2]] = [e.button, e.action];
    v.setUint16(3, e.x, true);
    v.setUint16(5, e.y, true);
  } else if (e.kind === 'key') {
    [out[1], out[2], out[3]] = [e.code, e.action, e.count];
  } else if (e.kind === 'chr') {
    v.setUint16(1, e.unit, true);
  } else if (e.kind === 'whl') {
    v.setInt16(1, e.dx, true);
    v.setInt16(3, e.dy, true);
    v.setUint16(5, e.x, true);
    v.setUint16(7, e.y, true);
  } else if (e.kind === 'txt') {
    const raw = UTF8_OUT.encode(e.text);
    const text = new Uint8Array(2 + raw.length);
    [text[0], text[1]] = [5, raw.length];
    text.set(raw, 2);
    return text;
  }
  return out;
}

/**
 * A packet's bytes from its fields (as readInp gives them), for a picture of `w` by `h` desktop
 * pixels. Null when the fields would make a packet the helper refuses, or none at all: the bytes
 * are read back with readInp and must give the same fields. So the page never sends a bad packet,
 * and eight of those would end control.
 */
export function buildInp(reads, { w, h } = {}) {
  try {
    const events = reads.events.map(eventFields);
    if (events.includes(null)) return null;
    const fields = {
      epoch: reads.epoch, pkt: reads.pkt, next: reads.next, x: reads.x, y: reads.y, pos: reads.pos,
      buttons: reads.buttons, keys: [...reads.keys], events,
    };
    const parts = events.map(eventBytes);
    const length = INP.HEAD + fields.keys.length + parts.reduce((sum, part) => sum + part.length, 0);
    if (length > INP.MOST) return null;
    const out = new Uint8Array(length);
    const v = viewOf(out);
    [out[0], out[1]] = [INP.PACKET, INP.VERSION];
    v.setUint16(2, fields.epoch, true);
    v.setUint32(4, fields.pkt, true);
    v.setUint32(8, fields.next, true);
    v.setUint16(12, fields.x, true);
    v.setUint16(14, fields.y, true);
    [out[16], out[17], out[18], out[19]] = [fields.buttons, fields.pos === true ? 1 : 0, fields.keys.length, events.length];
    out.set(fields.keys, INP.HEAD);
    let at = INP.HEAD + fields.keys.length;
    for (const part of parts) {
      out.set(part, at);
      at += part.length;
    }
    const back = readInp(out, { epoch: fields.epoch, w, h });
    return back.reads && JSON.stringify(back.reads) === JSON.stringify(fields) ? out : null;
  } catch {
    return null;
  }
}

/**
 * Reads a helper's answer leniently, so a later helper can use the free bits: flag bit 0, flag
 * bits 3 to 7 and the two zero bytes are ignored, and a reason is kept as its number. Null for a
 * bad answer: not type 3 or version 1, under 28 bytes, `kn` or `rn` over 8, or a length that
 * isn't 28 + kn + 5 rn. Gives `{ epoch, ans, pkt, done, t, proc, buttons, stuck, blocked, keys,
 * refusals: [{ event, reason }] }`.
 */
export function readInpAnswer(bytes) {
  const b = bytesOf(bytes);
  if (!b || b.length < INP.ANSWER_HEAD || b[0] !== INP.ANSWER || b[1] !== INP.VERSION) return null;
  const [kn, rn] = [b[24], b[25]];
  if (kn > INP.HELD || rn > INP.RECORDS || b.length !== INP.ANSWER_HEAD + kn + 5 * rn) return null;
  const v = viewOf(b);
  const at = INP.ANSWER_HEAD + kn;
  return {
    epoch: v.getUint16(2, true),
    ans: v.getUint32(4, true),
    pkt: v.getUint32(8, true),
    done: v.getUint32(12, true),
    t: v.getUint32(16, true),
    proc: v.getUint16(20, true),
    buttons: b[22],
    stuck: (b[23] & 0x02) !== 0,
    blocked: (b[23] & 0x04) !== 0,
    keys: [...b.subarray(INP.ANSWER_HEAD, at)],
    refusals: Array.from({ length: rn }, (_, i) => ({ event: v.getUint32(at + 5 * i, true), reason: b[at + 5 * i + 4] })),
  };
}

// ---- inp: the sender ------------------------------------------------------------
//
// "The page's sender" in the stage 2 design: the phone's sending rules as a pure reducer, with
// the time handed in, in ms. Places are whole desktop pixels.

/** An unconfirmed event goes again, in a new packet, this long after the last packet. */
export const RESEND_MS = 33;
/** While anything is held a packet goes at least this often: the held-state heartbeat. */
export const HEARTBEAT_MS = 100;
/** A packet for a move alone never goes closer than this to the last packet. */
export const MOVE_GAP_MS = 8;
/** Packets went out this long and no answer came: unanswered. */
export const UNANSWERED_MS = 1000;
/** While unanswered, one packet this often. */
export const UNANSWERED_EVERY_MS = 100;
/** The wheel goes at most this often; the steps between are added into the next event. */
export const WHEEL_EVERY_MS = 10;
/** The room for new input: the unconfirmed events and their bytes, with the new one. */
export const ROOM_EVENTS = 48;
export const ROOM_BYTES = 900;
/** Text: UNITS UTF-16 units in any EVERY_MS. */
export const TEXT_PACE = freeze({ EVERY_MS: 100, UNITS: 100 });
/** Backspaces: TAPS taps in any EVERY_MS, and at most IN_ONE in one event. */
export const BACK_PACE = freeze({ EVERY_MS: 1000, TAPS: 40, IN_ONE: 32 });
/** Numbers seen kept: refusals told and packet numbers timed, so each is taken once. */
const SEEN_KEPT = 64;
/** Confirmed events kept, so a refusal record repeated after its event was confirmed still names it. */
const RECENT_KEPT = 128;

/**
 * The sender before control: epoch 0, so it sends nothing. Its fields: the epoch and the
 * picture's size; `next`, the next event's number; `pkt`, the last packet's number; `unconfirmed`,
 * every event with no answer yet ({ number, event, change, bytes }), and `recent`, the last ones
 * confirmed (what the password box typed is taken out of them); `buttons` and `keys`, what the
 * phone holds (keys in the order pressed); `place`, the pointer's place or null; `moved` and `fresh`, a new place or new events since the last packet;
 * `lastSent`; `waiting`, when the first packet with no answer since went; `unanswered`; `newest`,
 * the highest answer number, and `told`, its held sets; `timed`, the packet numbers whose time was
 * taken, and `heard`, the refusals told, each with a floor below which all count as seen; `wheel`,
 * the steps not sent yet, and `wheelAt`; `queue`, the pieces of text changes waiting for their
 * pace; `texts` and `backs`, what the paces used and when; `changes`, the last change's number;
 * `bad`, packets buildInp refused (never expected).
 */
export const SENDER_START = freeze({
  epoch: 0, w: 0, h: 0, next: 1, pkt: 0, unconfirmed: [], recent: [], buttons: 0, keys: [], place: null, moved: false,
  fresh: false, lastSent: null, waiting: null, unanswered: false, newest: 0, told: { buttons: 0, keys: [] },
  timed: { seen: [], below: 0 }, heard: { seen: [], below: 0 }, wheel: null, wheelAt: null, queue: [], texts: [],
  backs: [], changes: 0, bad: 0,
});

const BUTTON_NUMBERS = freeze({ left: 0, right: 1, middle: 2 });
const EVENT_BYTES = freeze({ btn: 7, key: 4, chr: 3, whl: 9, rel: 1 });
const bytesIn = (event) => (event.kind === 'txt' ? 2 + UTF8_OUT.encode(event.text).length : EVENT_BYTES[event.kind]);
const keyEvent = (code, action, count = 1) => ({ kind: 'key', code, action, count });
const within = (value, most) => Math.max(-most, Math.min(most, value));
const used = (log) => log.reduce((sum, entry) => sum + entry.count, 0);
const holds = (s) => s.buttons !== 0 || s.keys.length > 0;
const isLoneSurrogate = (point) => point.length === 1 && point.charCodeAt(0) >= 0xd800 && point.charCodeAt(0) <= 0xdfff;

/** A copy the reducer may change: the lists it changes are new ones. */
const working = (s) => ({
  ...s, unconfirmed: [...s.unconfirmed], keys: [...s.keys], queue: [...s.queue], texts: [...s.texts], backs: [...s.backs],
});

/** The kept numbers with `number` added, or null when it was seen: at or below the floor, or kept. */
function firstSight(kept, number) {
  if (number <= kept.below || kept.seen.includes(number)) return null;
  const seen = [...kept.seen, number].sort((a, b) => a - b);
  return seen.length > SEEN_KEPT ? { seen: seen.slice(1), below: seen[0] } : { seen, below: kept.below };
}
const blank = () => ({ send: [], refused: [], told: [], letGo: false, emptyTail: false, answer: null, timing: null });

/** A value in whole pixels, kept on the picture, as `wirePlace` does; null when it isn't a number. */
function pixel(value, extent) {
  if (!Number.isFinite(value)) return null;
  return Math.min(Math.max(Math.floor(value), 0), Math.max(extent - 1, 0));
}
function placeOf(s, item) {
  const x = pixel(item.x, s.w);
  const y = pixel(item.y, s.h);
  return x === null || y === null ? null : { x, y };
}
function point(s, p) {
  if (s.place?.x !== p.x || s.place?.y !== p.y) {
    s.place = p;
    s.moved = true;
  }
}

function issue(s, event, change = 0) {
  s.unconfirmed.push({ number: s.next, event, change, bytes: bytesIn(event) });
  s.next += 1;
  s.fresh = true;
}

/**
 * An item typed in the password box is marked `secret`, and so is the event it makes. The mark
 * stays on the phone: the packet's bytes are any text's.
 */
const marked = (event, item) => (item?.secret === true ? { ...event, secret: true } : event);
/** A confirmed event as it is kept: one of the password box with nothing of what was typed. */
const confirmed = (u) => (u.event.secret === true ? { ...u, event: { kind: u.event.kind, secret: true } } : u);

/** A new down, tap, character, wheel step or text: only with an answer in the last second and room. */
function issueNew(s, event, change, item, out) {
  const room = s.unconfirmed.length < ROOM_EVENTS && used(s.unconfirmed.map((u) => ({ count: u.bytes }))) + bytesIn(event) <= ROOM_BYTES;
  const why = s.unanswered ? 'unanswered' : room ? null : 'room';
  if (why) {
    out.refused.push({ item, why });
    // The box holds the character the PC never typed: a later Backspace would count it.
    if (item?.type === 'chr') out.emptyTail = true;
    return false;
  }
  issue(s, marked(event, item), change);
  return true;
}

/** The whole characters of a text, or its code points where the page can't tell. */
const characters = (text) => (SEGMENTER ? [...SEGMENTER.segment(text)].map((s) => s.segment) : points(text));

/**
 * A text as the pieces it goes in: what the wire can't carry left out, each piece at most 120
 * bytes and 100 UTF-16 units, cut between whole characters, or between code points for a single
 * character too long for one piece.
 */
/** A text with what the wire can't carry left out. */
const wireText = (text) => points(text).filter((c) => charAllowed(c) && !isLoneSurrogate(c)).join('');

function textPieces(text) {
  const clean = wireText(text);
  const pieces = [];
  let piece = '';
  let bytes = 0;
  const put = (more, moreBytes) => {
    if (piece && (piece.length + more.length > TEXT_PACE.UNITS || bytes + moreBytes > INP.TEXT)) {
      pieces.push(piece);
      [piece, bytes] = ['', 0];
    }
    piece += more;
    bytes += moreBytes;
  };
  for (const whole of characters(clean)) {
    const wholeBytes = UTF8_OUT.encode(whole).length;
    if (whole.length <= TEXT_PACE.UNITS && wholeBytes <= INP.TEXT) put(whole, wholeBytes);
    else for (const p of points(whole)) put(p, UTF8_OUT.encode(p).length);
  }
  if (piece) pieces.push(piece);
  return pieces;
}

/**
 * A change of the text: its Backspaces, then its text, Enter and Tab as taps, queued for the
 * paces. When the wire can't carry some of its characters, they are left out and the tail is
 * emptied: the box still holds them, and a later Backspace would count them.
 */
function queueChange(s, item, out) {
  s.changes += 1;
  const change = s.changes;
  const push = (piece) => s.queue.push({ piece, change, item });
  for (let back = item.back; back > 0; back -= BACK_PACE.IN_ONE) push({ back: Math.min(back, BACK_PACE.IN_ONE) });
  for (const part of typedParts(item.text)) {
    if (part.key) push({ key: part.key });
    else for (const text of textPieces(part.text)) push({ text });
    if (part.text !== undefined && wireText(part.text) !== part.text) out.emptyTail = true;
  }
}

const dropChange = (s, change) => {
  s.queue = s.queue.filter((q) => q.change !== change);
};

const unitOf = (item) => (typeof item.char === 'string' && item.char.length === 1 ? item.char.charCodeAt(0) : -1);

/** Whether an item can't be sent at all, and is refused as 'bad' as soon as it comes. */
function badItem(s, item) {
  switch (item?.type) {
    case 'place':
      return !placeOf(s, item);
    case 'button':
      return !Object.hasOwn(BUTTON_NUMBERS, item.button) || !placeOf(s, item) || typeof item.down !== 'boolean';
    case 'wheel':
      return !placeOf(s, item) || !Number.isInteger(item.dx) || !Number.isInteger(item.dy) ||
        Math.abs(item.dx) > INP.WHEEL || Math.abs(item.dy) > INP.WHEEL;
    case 'key': {
      if (!Object.hasOwn(INP_KEYS, item.key)) return true;
      if (item.action === 'tap') {
        const count = item.count ?? 1;
        return !Number.isInteger(count) || count < 1 || count > INP.TAPS;
      }
      return !MODIFIER_CODES.has(INP_KEYS[item.key]) || (item.action !== 'down' && item.action !== 'up');
    }
    case 'chr':
      return !unitAllowed(unitOf(item));
    case 'text':
      return !Number.isInteger(item.back) || item.back < 0 || item.back > BACK_MOST || typeof item.text !== 'string';
    case 'rel':
      return false;
    default:
      return true;
  }
}

/**
 * Adds a wheel item's steps to those not sent yet, kept within one event's 1,200 each way: more
 * than that in 10 ms is past what the wire carries, and the PC must not scroll on after the
 * fingers stopped.
 */
function addWheel(s, item) {
  const p = placeOf(s, item);
  const sum = (was, more) => within((was ?? 0) + more, INP.WHEEL);
  s.wheel = { dx: sum(s.wheel?.dx, item.dx), dy: sum(s.wheel?.dy, item.dy), x: p.x, y: p.y };
}

/** A button, a key or a character key issued now, by the room's rules; an up of what isn't held does nothing. */
function issueNow(s, item, out) {
  if (item.type === 'button') {
    const button = BUTTON_NUMBERS[item.button];
    const { x, y } = placeOf(s, item);
    const bit = 1 << button;
    if (item.down) {
      if ((s.buttons & bit) === 0 && issueNew(s, { kind: 'btn', button, action: 1, x, y }, 0, item, out)) s.buttons |= bit;
    } else if ((s.buttons & bit) !== 0) {
      issue(s, { kind: 'btn', button, action: 0, x, y });
      s.buttons &= ~bit;
    }
  } else if (item.type === 'key') {
    const code = INP_KEYS[item.key];
    if (item.action === 'tap') {
      issueNew(s, keyEvent(code, 2, item.count ?? 1), 0, item, out);
    } else if (item.action === 'down') {
      if (!s.keys.includes(code) && issueNew(s, keyEvent(code, 1), 0, item, out)) s.keys.push(code);
    } else if (s.keys.includes(code)) {
      issue(s, keyEvent(code, 0));
      s.keys = s.keys.filter((held) => held !== code);
    }
  } else if (item.type === 'chr') {
    issueNew(s, { kind: 'chr', unit: unitOf(item) }, 0, item, out);
  }
}

/**
 * One item of the input vocabulary: refused, or issued in the order it came. A place is the
 * pointer's state and goes at once. Anything else that comes while a change or a wheel step is
 * waiting for its pace waits behind it, so the event numbers keep the order: nothing passes the
 * Backspaces or the text of a change.
 */
function issueItem(s, item, out) {
  if (badItem(s, item)) {
    out.refused.push({ item, why: 'bad' });
    if (item?.type === 'chr') out.emptyTail = true;
    return;
  }
  if (item.type === 'button' || item.type === 'wheel' || item.type === 'place') point(s, placeOf(s, item));
  if (item.type === 'place') return;
  if (item.type === 'rel') {
    // Release all is a stop: nothing still waiting goes after it, and a change cut short
    // empties the tail.
    if (s.queue.some((q) => q.piece)) out.emptyTail = true;
    s.queue = [];
    s.wheel = null;
    // One in flight is enough: nothing was pressed after it, since nothing was issued after it.
    if (s.unconfirmed.at(-1)?.event.kind !== 'rel') issue(s, { kind: 'rel' });
    s.buttons = 0;
    s.keys = [];
  } else if (item.type === 'text') {
    queueChange(s, item, out);
  } else if (s.queue.length > 0 || (s.wheel && item.type !== 'wheel')) {
    s.queue.push({ item });
  } else if (item.type === 'wheel') {
    addWheel(s, item);
  } else {
    issueNow(s, item, out);
  }
}

/** Issues the wheel's step if it is due. Gives whether a step still waits. */
function paceWheel(s, at, out) {
  if (s.wheel && (s.wheelAt === null || at >= s.wheelAt + WHEEL_EVERY_MS)) {
    const { dx, dy, x, y } = s.wheel;
    s.wheel = null;
    if ((dx !== 0 || dy !== 0) && issueNew(s, { kind: 'whl', dx, dy, x, y }, 0, { type: 'wheel', dx, dy, x, y }, out)) s.wheelAt = at;
  }
  return s.wheel !== null;
}

/**
 * Issues, in order, what the paces allow now: the wheel's step, then what waits behind it, the
 * pieces of changes and the items that came after them, until one must wait.
 */
function pace(s, at, out) {
  s.texts = s.texts.filter((entry) => at < entry.at + TEXT_PACE.EVERY_MS);
  s.backs = s.backs.filter((entry) => at < entry.at + BACK_PACE.EVERY_MS);
  while (!paceWheel(s, at, out) && s.queue.length > 0) {
    const { piece, change, item } = s.queue[0];
    if (!piece) {
      s.queue.shift();
      if (item.type === 'wheel') addWheel(s, item);
      else issueNow(s, item, out);
      continue;
    }
    let paced = true;
    if (piece.back !== undefined) paced = used(s.backs) + piece.back <= BACK_PACE.TAPS;
    else if (piece.text !== undefined) paced = used(s.texts) + piece.text.length <= TEXT_PACE.UNITS;
    if (!paced) break;
    s.queue.shift();
    let event = keyEvent(INP_KEYS[piece.key], 2);
    if (piece.back !== undefined) event = keyEvent(INP_KEYS.Backspace, 2, piece.back);
    else if (piece.text !== undefined) event = { kind: 'txt', text: piece.text };
    if (!issueNew(s, event, change, item, out)) {
      // One change, all or stop.
      dropChange(s, change);
      out.emptyTail = true;
    } else if (piece.back !== undefined) {
      s.backs.push({ at, count: piece.back });
    } else if (piece.text !== undefined) {
      s.texts.push({ at, count: piece.text.length });
    }
  }
}

/** When a log has room for `more`: when the oldest entries that must go are gone; 0 when it has now. */
function whenRoom(log, every, most, more) {
  let left = used(log);
  if (left + more <= most) return 0;
  for (const entry of log) {
    left -= entry.count;
    if (left + more <= most) return entry.at + every;
  }
  return 0;
}

/** When the next packet goes, by "When it sends", but for a move alone, which waits for a frame. */
function sendDue(s, at) {
  if (s.epoch === 0) return null;
  let wants = [];
  if (s.lastSent === null) {
    if (s.fresh || holds(s)) wants.push(at);
  } else {
    if (s.fresh) wants.push(at);
    if (s.unconfirmed.length > 0) wants.push(s.lastSent + RESEND_MS);
    if (holds(s)) wants.push(s.lastSent + HEARTBEAT_MS);
  }
  if (s.waiting !== null) {
    // Unanswered after a second: one packet every 100 ms, whatever else wants to go.
    const slow = s.waiting + UNANSWERED_MS;
    wants = wants.filter((when) => when < slow);
    wants.push(Math.max(slow, s.lastSent + UNANSWERED_EVERY_MS));
  }
  return wants.length > 0 ? Math.max(Math.min(...wants), at) : null;
}

/** When the wheel's step, or what is first in the queue, may be issued. What is behind the wheel waits for it. */
function paceDue(s, at) {
  let want = null;
  const front = s.queue[0];
  if (s.wheel) want = s.wheelAt === null ? at : s.wheelAt + WHEEL_EVERY_MS;
  else if (front?.piece?.back !== undefined) want = whenRoom(s.backs, BACK_PACE.EVERY_MS, BACK_PACE.TAPS, front.piece.back);
  else if (front?.piece?.text !== undefined) want = whenRoom(s.texts, TEXT_PACE.EVERY_MS, TEXT_PACE.UNITS, front.piece.text.length);
  else if (front) want = at;
  return want === null ? null : Math.max(want, at);
}

function dueOf(s, at) {
  if (s.epoch === 0) return null;
  const wants = [sendDue(s, at), paceDue(s, at)].filter((when) => when !== null);
  return wants.length > 0 ? Math.min(...wants) : null;
}

/** The packet now: every unconfirmed event, the held sets and the place. */
function sendPacket(s, at, out) {
  s.pkt += 1;
  const reads = {
    epoch: s.epoch, pkt: s.pkt, next: s.next, x: s.place?.x ?? 0, y: s.place?.y ?? 0, pos: s.place !== null,
    buttons: s.buttons, keys: [...s.keys].sort((a, b) => a - b), events: s.unconfirmed.map((u) => u.event),
  };
  const bytes = buildInp(reads, { w: s.w, h: s.h });
  if (bytes) out.send.push(bytes);
  else s.bad += 1;
  s.moved = false;
  s.fresh = false;
  s.lastSent = at;
  // The second of "unanswered" runs only while packets keep going: while something is unconfirmed
  // or held. A last packet with nothing after it to send waits for no answer.
  if (s.unconfirmed.length === 0 && !holds(s)) s.waiting = null;
  else if (s.waiting === null) s.waiting = at;
}

function sendIfDue(s, at, frame, out) {
  const due = sendDue(s, at);
  if (due !== null && due <= at) sendPacket(s, at, out);
  else if (frame && s.moved && !s.unanswered && (s.lastSent === null || at >= s.lastSent + MOVE_GAP_MS)) sendPacket(s, at, out);
}

/** An answer: what it confirms forgotten, refusals told once, the newest held sets kept. */
function hear(state, ev) {
  const reads = readInpAnswer(ev.bytes);
  if (!reads || state.epoch === 0 || reads.epoch !== state.epoch) return { state, ...blank(), due: dueOf(state, ev.at) };
  const s = working(state);
  const out = blank();
  s.waiting = null;
  s.unanswered = false;
  for (const record of reads.refusals) {
    const heard = record.event < s.next ? firstSight(s.heard, record.event) : null;
    if (!heard) continue;
    s.heard = heard;
    const u = s.unconfirmed.find((entry) => entry.number === record.event)
      ?? s.recent.find((entry) => entry.number === record.event);
    out.told.push({ number: record.event, reason: reasonOf(record.reason), event: u ? u.event : null });
    if (u && u.change !== 0) {
      // One change, all or stop.
      dropChange(s, u.change);
      out.emptyTail = true;
    } else if (u?.event.kind === 'chr') {
      // A character key the PC never typed: the box still holds it.
      out.emptyTail = true;
    }
  }
  s.recent = [...s.recent, ...s.unconfirmed.filter((u) => u.number <= reads.done).map(confirmed)].slice(-RECENT_KEPT);
  s.unconfirmed = s.unconfirmed.filter((u) => u.number > reads.done);
  if (reads.ans > s.newest) {
    s.newest = reads.ans;
    s.told = { buttons: reads.buttons, keys: [...reads.keys] };
    out.answer = reads;
  }
  const timed = reads.pkt > 0 ? firstSight(s.timed, reads.pkt) : null;
  if (timed) {
    s.timed = timed;
    out.timing = { pkt: reads.pkt, t: reads.t, proc: reads.proc };
  }
  if (s.unconfirmed.length === 0) {
    // The helper let go itself: the phone lets go too, with no up sent.
    const buttons = s.buttons & s.told.buttons;
    const keys = s.keys.filter((code) => s.told.keys.includes(code));
    if (buttons !== s.buttons || keys.length !== s.keys.length) {
      out.letGo = true;
      s.buttons = buttons;
      s.keys = keys;
    }
  }
  return { state: s, ...out, due: dueOf(s, ev.at) };
}

/**
 * The sender, one event at a time, from the state before it. Events, each with `at` in ms:
 * `control { epoch, w, h, empty }` from the helper's word on control (a new epoch starts clean,
 * and with `empty` sends one packet with no event at once; at epoch 0 nothing is sent);
 * `input { items }` with a list of the input vocabulary (`place`, `button`, `wheel`, `key`,
 * `chr`, `text`, `rel`), all issued at once; `answer { bytes }` from inp; and
 * `tick { frame }`, the timers, with `frame` true on a drawn frame, when a move alone may go.
 * Gives `{ state, send, refused, told, letGo, emptyTail, answer, timing, due }`: the packets to
 * send now, in order; input the phone refused itself (`{ item, why }`, why 'bad', 'room',
 * 'unanswered' or 'off'); refusals the helper told of for the first time (`{ number, reason,
 * event }`); whether the phone let go of something the helper let go of; whether the hidden box's
 * tail should be emptied (a change was stopped); the newest answer's reads; the first `t` and
 * `proc` of a packet number; and when the next tick is wanted, or null.
 */
export function inpSender(state, ev) {
  const at = ev?.at;
  switch (ev?.type) {
    case 'control': {
      const { epoch, w, h } = ev;
      if (!Number.isInteger(epoch) || epoch < 0 || epoch > 0xffff) return { state, ...blank(), due: dueOf(state, at) };
      if (epoch === state.epoch) {
        // The same epoch goes on: its numbers too. The helper starts a new one for a new size,
        // so a size alone changes only where the place is kept.
        if (size(w) === state.w && size(h) === state.h) return { state, ...blank(), due: dueOf(state, at) };
        const s = { ...working(state), w: size(w), h: size(h) };
        if (s.place) s.place = { x: pixel(s.place.x, s.w), y: pixel(s.place.y, s.h) };
        return { state: s, ...blank(), due: dueOf(s, at) };
      }
      const s = { ...SENDER_START, epoch, w: size(w), h: size(h), changes: state.changes, bad: state.bad };
      const out = blank();
      // With `empty`, a new epoch is answered at once with one packet that holds no event and no
      // place: the helper's quiet time after a return runs from the epoch's first good packet, so it
      // starts now and is over before a person can tap. It waits for no answer.
      if (ev.empty === true && epoch !== 0) sendPacket(s, at, out);
      return { state: s, ...out, due: dueOf(s, at) };
    }
    case 'input': {
      const items = Array.isArray(ev.items) ? ev.items : [];
      const out = blank();
      if (state.epoch === 0) {
        out.refused = items.map((item) => ({ item, why: 'off' }));
        return { state, ...out, due: null };
      }
      const s = working(state);
      if (s.waiting !== null && at >= s.waiting + UNANSWERED_MS) s.unanswered = true;
      for (const item of items) issueItem(s, item, out);
      pace(s, at, out);
      sendIfDue(s, at, false, out);
      return { state: s, ...out, due: dueOf(s, at) };
    }
    case 'answer':
      return hear(state, ev);
    case 'tick': {
      if (state.epoch === 0) return { state, ...blank(), due: null };
      const s = working(state);
      const out = blank();
      if (s.waiting !== null && at >= s.waiting + UNANSWERED_MS) s.unanswered = true;
      pace(s, at, out);
      sendIfDue(s, at, ev.frame === true, out);
      return { state: s, ...out, due: dueOf(s, at) };
    }
    default:
      return { state, ...blank(), due: dueOf(state, at) };
  }
}

// ---- Typing: the key row's modifiers and their chords ---------------------------
// "The key row" and "What goes as text and what as keys" in the stage 2 design. The modifiers
// are kept as `mods`: Ctrl, Alt, Shift, Win, one character each, '-' off, 'a' armed, 'l' locked.

/** A second tap on an armed modifier this soon after the last tap locks it, in ms. */
export const LOCK_MS = 300;
/** A key-row key held this long starts to repeat: the page sends a tap every KEY_REPEAT_EVERY_MS. */
export const KEY_REPEAT_AFTER_MS = 400;
export const KEY_REPEAT_EVERY_MS = 50;
/** The phone's keyboard is open while the visual viewport is at least this many px shorter than the layout. */
export const KEYBOARD_LEAST = 120;
/**
 * How far above the phone's keyboard the bars sit while it is open, in px. On the owner's phone
 * (Android, Chrome in full screen, upright) the keyboard reached 17 px higher than the visual
 * viewport says, and hid the lower third of the key row (measured on 2026-12-22). The likely cause:
 * Chrome leaves the phone's navigation bar out of the keyboard's height, 16 to 24 px. A page can't
 * measure that, so the bars keep this much clear. The stylesheet paints the gap (.on-keyboard) and
 * has the same number.
 */
export const KEYBOARD_SKIRT = 24;
/**
 * How long the phone's keyboard must stay shut before the box gives the focus up, in ms. At a turn
 * of the phone the keyboard reads as shut for about 115 to 145 ms and opens again by itself (proof
 * 2's trace, tests/wake/screen-input/recordings/keyboard-A.txt, the full screen step): the focus
 * must outlast that.
 */
export const KEYBOARD_GONE_MS = 400;
/**
 * How long after a tap on ⌨ the phone's keyboard may still be on its way up, in ms: until then a
 * finger on the picture doesn't take the focus from the box, though the keyboard reads as shut.
 */
export const KEYBOARD_COMES_MS = 1000;
/** The four modifiers, in the order they go down: Ctrl, Alt, Shift, Win. `mods` names them in this order. */
export const MOD_KEYS = freeze(['ControlLeft', 'AltLeft', 'ShiftLeft', 'MetaLeft']);
/** No modifier armed or locked. */
export const MODS_OFF = '----';

const MOD_STATES = ['-', 'a', 'l'];
/** A `mods` value as given, or all off when it is none. */
const modsOf = (mods) => (typeof mods === 'string' && mods.length === MOD_KEYS.length &&
  [...mods].every((c) => MOD_STATES.includes(c)) ? mods : MODS_OFF);
const modDown = (key) => ({ type: 'key', key, action: 'down' });
const modUp = (key) => ({ type: 'key', key, action: 'up' });
/** A letter lower-cased, so the phone keyboard's own capitals never add a Shift; anything else as it is. */
const lowered = (char) => {
  const low = char.toLowerCase();
  return low.length === 1 ? low : char;
};

/**
 * The modifiers after one event, from `{ mods, modAt }` (a model will do: only these two are
 * read). `modAt` is when a modifier was last tapped. Events:
 * - `tap { m, at }`, `m` one of MOD_KEYS: off becomes armed; armed becomes locked when tapped
 *   again within LOCK_MS of the last tap, and off after that; locked becomes off.
 * - `used`: a use (a key, a typed character, a click or a drag, a scroll): armed ones turn off.
 * - `let_go { keys }`: the PC let go of these keys (a new epoch, the helper's silence rule): the
 *   locked ones among them turn off. An armed one is not down at the PC and stays.
 * - `off`: all off.
 * Gives `{ mods, modAt }`, a new object; an event it can't read gives them as they were. The lock's
 * 300 ms count from the last tap of any modifier, since `modAt` is one number.
 */
export function modsAfter(state, ev) {
  const mods = modsOf(state?.mods);
  const modAt = Number.isFinite(state?.modAt) ? state.modAt : 0;
  const each = (change) => ({ mods: [...mods].map(change).join(''), modAt });
  switch (ev?.type) {
    case 'tap': {
      const i = MOD_KEYS.indexOf(ev.m);
      if (i < 0 || !Number.isFinite(ev.at)) return { mods, modAt };
      let now = '-';
      if (mods[i] === '-') now = 'a';
      else if (mods[i] === 'a' && ev.at - modAt <= LOCK_MS) now = 'l';
      return { mods: mods.slice(0, i) + now + mods.slice(i + 1), modAt: ev.at };
    }
    case 'used':
      return each((c) => (c === 'a' ? '-' : c));
    case 'let_go': {
      const keys = Array.isArray(ev.keys) ? ev.keys : [];
      return each((c, i) => (c === 'l' && keys.includes(MOD_KEYS[i]) ? '-' : c));
    }
    case 'off':
      return { mods: MODS_OFF, modAt };
    default:
      return { mods, modAt };
  }
}

/**
 * One use with the modifiers as they are: the armed ones' downs, in the order Ctrl, Alt, Shift,
 * Win, then the use (a key tap, or a character key with its letter lower-cased), then their ups
 * in reverse. Locked ones are down already and stay down, so they are left out. Items of the
 * sender's input vocabulary; given to it in one list, they go in one packet.
 */
export function chordOf(mods, use) {
  const m = modsOf(mods);
  const armed = MOD_KEYS.filter((_, i) => m[i] === 'a');
  const item = use?.type === 'chr' && typeof use.char === 'string' ? { type: 'chr', char: lowered(use.char) } : use;
  return [...armed.map(modDown), item, ...[...armed].reverse().map(modUp)];
}

/**
 * What a tap on the key row sends: a modifier locked goes down at once and stays down; one no
 * longer locked goes up. An armed one is not down at the PC. Ups first, in the order Win, Shift,
 * Alt, Ctrl, then downs in the order Ctrl, Alt, Shift, Win.
 */
export function lockMoves(before, after) {
  const [was, now] = [modsOf(before), modsOf(after)];
  const ups = MOD_KEYS.filter((_, i) => was[i] === 'l' && now[i] !== 'l').reverse().map(modUp);
  const downs = MOD_KEYS.filter((_, i) => was[i] !== 'l' && now[i] === 'l').map(modDown);
  return [...ups, ...downs];
}

// ---- Typing: what goes as text and what as keys -------------------------------------

/**
 * A whole character that can go as a character key: one UTF-16 unit the wire allows in a chr. A
 * whole character of several code points (a joined mark, an emoji joined with U+200D, a keycap)
 * never can: it is never split.
 */
const asChr = (c) => typeof c === 'string' && c.length === 1 && unitAllowed(c.charCodeAt(0));

/** Ctrl, Alt and Win, by their place in `mods`: with one of them a key is a shortcut, not typing. */
const SHORTCUT_MODS = Object.freeze([0, 1, 3]);

/** An item that, with Shift alone, does on the PC what it did in the box: the tail can stay. */
const keepsTail = (item) => item?.type === 'chr' || item?.type === 'text' || item?.type === 'paste'
  || (item?.type === 'key' && (item.key === 'Backspace' || (item.action !== 'tap' && MOD_KEYS.includes(item.key))));

/**
 * The rest of a change, after any use of an armed modifier. With none locked: as text. With one
 * locked: its Backspaces as they are, then each whole character as a character key (lower-cased),
 * Enter and Tab as keys, and what can't be a character key as text between them.
 */
function restOf(mods, back, text) {
  if (!mods.includes('l')) return back > 0 || text ? [{ type: 'text', back, text }] : [];
  const items = back > 0 ? [{ type: 'text', back, text: '' }] : [];
  for (const part of typedParts(text)) {
    if (part.key) {
      items.push(keyTap(part.key));
      continue;
    }
    let run = '';
    for (const c of characters(part.text)) {
      if (!asChr(c)) {
        run += c;
        continue;
      }
      if (run) items.push({ type: 'text', back: 0, text: run });
      run = '';
      items.push({ type: 'chr', char: lowered(c) });
    }
    if (run) items.push({ type: 'text', back: 0, text: run });
  }
  return items;
}

/**
 * typedStep's items (`out`) with the modifiers (`mods`) as the sender's items, by "What goes as
 * text and what as keys":
 * - With none armed or locked, each goes as it is.
 * - With one armed, the first thing the box gives is the use: a character as a character key, a
 *   Backspace, an Enter or a Tab as that key, a real key as itself, each inside the chord
 *   (chordOf). The armed ones are then used. The rest goes as it would without them.
 * - With one locked, every character goes as a character key, and Backspace, Enter and Tab as
 *   keys: the locked ones are down already.
 * - A character that can't be a character key (outside the basic plane, one the wire refuses, or
 *   a whole character of several code points, which is never split) goes as text and uses
 *   nothing. The box's text is walked by whole characters.
 * - A paste is handed on as it is, for the paste check.
 * Gives `{ items, used, empty }`: `used` when armed modifiers were used (they turn off), and
 * `empty` when the tail must be emptied because the PC may have done other than type what the box
 * holds: anything sent with Ctrl, Alt or Win armed or locked, or a key other than Backspace sent
 * with Shift. With Shift alone a character or a Backspace does on the PC what it did in the box,
 * so the tail stays, and a Backspace in a word still reaches the PC.
 */
export function typedItems(out, mods) {
  let m = modsOf(mods);
  const locked = m.includes('l');
  const shortcutLocked = SHORTCUT_MODS.some((i) => m[i] === 'l');
  const items = [];
  let used = false;
  let emptied = false;
  const use = (item) => {
    if (SHORTCUT_MODS.some((i) => m[i] !== '-') || !keepsTail(item)) emptied = true;
    items.push(...chordOf(m, item));
    m = modsAfter({ mods: m }, { type: 'used' }).mods;
    used = true;
  };
  for (const item of Array.isArray(out) ? out : []) {
    const armed = m.includes('a');
    if (m === MODS_OFF || (item?.type !== 'text' && !(item?.type === 'key' && item.action === 'tap'))) {
      items.push(item);
    } else if (item.type === 'key') {
      if (armed) use(item);
      else items.push(item);
    } else {
      let { back } = item;
      let rest = characters(typeof item.text === 'string' ? item.text : '');
      if (armed && back > 0) {
        use(keyTap('Backspace'));
        back -= 1;
      } else if (armed && (rest[0]?.startsWith('\r') || rest[0] === '\n')) {
        // A CR and LF together are one whole character, or two code points where the page can't tell.
        use(keyTap('Enter'));
        rest = rest.slice(rest[0] === '\r' && rest[1] === '\n' ? 2 : 1);
      } else if (armed && rest[0] === '\t') {
        use(keyTap('Tab'));
        rest = rest.slice(1);
      } else if (armed && asChr(rest[0])) {
        use({ type: 'chr', char: rest[0] });
        rest = rest.slice(1);
      }
      items.push(...restOf(m, back, rest.join('')));
    }
  }
  const empty = emptied || (locked && items.some((item) => item?.type !== 'paste' && (shortcutLocked || !keepsTail(item))));
  return { items, used, empty };
}

// ---- Typing: the paste check ------------------------------------------------------

/** A paste of up to this many characters with no line break is typed at once. */
export const PASTE_AT_ONCE = 200;
/** A paste of more than this many characters is refused. */
export const PASTE_MOST = 10_000;

/**
 * Paste from phone, and a paste into the box: 'send' (typed at once) for up to PASTE_AT_ONCE
 * characters with no line break; 'ask' past that, or with any line break, since each is sent as
 * Enter; 'too_long' past PASTE_MOST. Characters are code points; a CR and LF together are one
 * line break, as typedParts sends them. Gives `{ verdict, chars, breaks }`.
 */
export function pasteCheck(text) {
  const chars = points(text).length;
  const breaks = typedParts(text).filter((part) => part.key === 'Enter').length;
  let verdict = 'send';
  if (chars > PASTE_MOST) verdict = 'too_long';
  else if (chars > PASTE_AT_ONCE || breaks > 0) verdict = 'ask';
  return { verdict, chars, breaks };
}

// ---- Gestures: the sorter -----------------------------------------------------
// "The gesture sorter": fingers in, actions out, used only while control is on or held. It
// knows nothing of zoom, the desktop or the PC. Its points are viewport px; the page maps them.

/** "Thresholds": the design's starting values, to be tuned by feel on the phone. */
export const HOLD_MS = 450;
/** A finger within this many px of its landing hasn't moved. */
export const CTL_SLOP = 8;
/** Touch: a tap this soon and this near the last tap uses the last tap's point. */
export const SNAP_MS = 500;
export const SNAP_SLOP = 40;
/** A two-finger tap: from the second finger's landing to the first lift. */
export const TWO_TAP_MS = 450;
/** Two fingers: the gap changed by the larger of these is a zoom. */
export const ZOOM_RATIO = 0.12;
export const ZOOM_LEAST = 12;
/** Two fingers: the midpoint moved this far is a scroll. */
export const SCROLL_START = 16;
/** The long press's dots start to light at this age of the touch, so a click shows none, and are all lit at HOLD_MS. */
export const RING_FROM_MS = 300;
/** Touch: a finger landing farther than this outside the picture is far. The page reads it. */
export const BAR_REACH = 24;
/** Momentum starts at FLING_MIN px/s or more and is capped at FLING_MOST, from the midpoint's travel in the last FLING_WINDOW_MS. */
export const FLING_MIN = 300;
export const FLING_MOST = 4000;
export const FLING_WINDOW_MS = 100;
/** Momentum's speed falls as e^(-t/tau) and stops under FLING_STOP px/s. The page runs it. */
export const FLING_TAU_MS = 325;
export const FLING_STOP = 30;

/**
 * No finger down. `fingers`: the touch's fingers down now, the first one first. `ignored`:
 * fingers still down from before a reset, dropped until they lift. `f`: the first finger's
 * landing, its time and whether it is dead ('refused' or 'far'). `held`: the button this touch
 * holds. `refused`: the touch has said so once. Then the two- and three-finger figures, the
 * scroll's recent steps, and the last Touch tap.
 */
export const SORT_START = freeze({
  st: 'none', fingers: [], ignored: [], f: null, due: null, held: null, refused: false,
  d0: 0, m0: null, t2: 0, lastD: 0, lastM: null, lastC: null, steps: [], lastTap: null,
});

const SORT_TYPES = freeze(['down', 'move', 'up', 'cancel', 'tick', 'reset']);

const unringAct = () => ({ a: 'unring' });
const buttonAct = (a, b) => ({ a, b });
const placeAct = (p) => ({ a: 'place', x: p.x, y: p.y });
const distance = (p, q) => Math.hypot(p.x - q.x, p.y - q.y);
const midpointOf = (p, q) => ({ x: (p.x + q.x) / 2, y: (p.y + q.y) / 2 });
const centreOf = (list) => ({
  x: list.reduce((n, p) => n + p.x, 0) / list.length,
  y: list.reduce((n, p) => n + p.y, 0) / list.length,
});
const landingOf = (f) => ({ x: f.x0, y: f.y0 });

/** A refused touch says so once. */
function refuseOnce(s, out) {
  if (!s.refused) out.push({ a: 'refused' });
  s.refused = true;
}

/** Where a dead first finger would have acted: a refused one says so once, a far one says nothing. */
function deadActed(s, out) {
  if (s.f.dead === 'refused') refuseOnce(s, out);
}

/** The up of the button this touch holds, if any. */
function letGoHeld(s, out) {
  if (s.held) out.push(buttonAct('up', s.held));
  s.held = null;
}

/** Fewer fingers left: spent while any is down, none when all have lifted. */
function endTouch(s) {
  s.st = s.fingers.length ? 'spent' : 'none';
}

/** The tick: in `one`, at or after the due time, the long press takes. */
function sortTick(s, at, pad, out) {
  if (s.st !== 'one' || s.due === null || !(at >= s.due)) return;
  s.due = null;
  if (s.f.dead) {
    s.st = 'spent';
    deadActed(s, out);
  } else if (pad) {
    s.st = 'dragging';
    s.held = 'left';
    out.push({ a: 'armed', what: 'drag' }, buttonAct('down', 'left'));
  } else {
    s.st = 'rightArmed';
    out.push({ a: 'armed', what: 'right' });
  }
}

function sortDown(s, ev, pad, accepts, out) {
  if (s.fingers.some((p) => p.id === ev.id) || s.ignored.includes(ev.id)) return;
  if (!Number.isFinite(ev.x) || !Number.isFinite(ev.y) || !Number.isFinite(ev.at)) return;
  const finger = { id: ev.id, x: ev.x, y: ev.y };
  if (s.st === 'none') {
    const dead = !accepts ? 'refused' : !pad && ev.near === false ? 'far' : null;
    Object.assign(s, { st: 'one', fingers: [finger], held: null, refused: false, due: ev.at + HOLD_MS });
    s.f = { id: ev.id, x0: ev.x, y0: ev.y, t0: ev.at, dead };
    if (!dead) out.push({ a: 'ring', x: pad ? null : ev.x, y: pad ? null : ev.y, from: ev.at + RING_FROM_MS, to: s.due });
    return;
  }
  s.fingers.push(finger);
  if (s.st === 'one' || s.st === 'moving') {
    const [p, q] = s.fingers;
    s.st = 'two';
    s.d0 = distance(p, q);
    s.m0 = midpointOf(p, q);
    s.t2 = ev.at;
    s.lastD = s.d0;
    s.lastM = s.m0;
    s.due = null;
    out.push(unringAct());
  } else if (s.st === 'two' || s.st === 'scroll' || s.st === 'zoom') {
    s.st = 'pan';
    s.lastC = centreOf(s.fingers);
    s.steps = [];
  } else if (s.st === 'pan') {
    // A fourth finger is counted, and the centre starts again from here, so the view doesn't jump.
    s.lastC = centreOf(s.fingers);
  }
}

function sortMove(s, ev, pad, accepts, out) {
  const p = s.fingers.find((q) => q.id === ev.id);
  if (!p || !Number.isFinite(ev.x) || !Number.isFinite(ev.y)) return;
  const dx = ev.x - p.x;
  const dy = ev.y - p.y;
  p.x = ev.x;
  p.y = ev.y;
  const isF = ev.id === s.f.id;
  const past = isF && distance(p, landingOf(s.f)) > CTL_SLOP;
  switch (s.st) {
    case 'one':
      if (!past) return;
      s.due = null;
      if (s.f.dead) {
        s.st = 'spent';
        deadActed(s, out);
      } else if (pad) {
        // The page's pointer starts from where it is: the first 8 px are dropped, not caught up.
        s.st = 'moving';
        out.push(unringAct());
      } else {
        s.st = 'dragging';
        s.held = 'left';
        out.push(unringAct(), placeAct(landingOf(s.f)), buttonAct('down', 'left'), placeAct(p));
      }
      return;
    case 'moving':
      if (isF) out.push({ a: 'move', dx, dy, at: ev.at });
      return;
    case 'dragging':
      if (isF) out.push(pad ? { a: 'move', dx, dy, at: ev.at } : placeAct(p));
      return;
    case 'rightArmed':
      if (past) {
        s.st = 'hover';
        out.push(unringAct(), placeAct(p));
      }
      return;
    case 'hover':
      if (isF) out.push(placeAct(p));
      return;
    case 'two': {
      const [a, b] = s.fingers;
      const d = distance(a, b);
      const m = midpointOf(a, b);
      // The step that decides sends nothing: the gesture starts from here, so nothing jumps.
      if (Math.abs(d - s.d0) >= Math.max(ZOOM_RATIO * s.d0, ZOOM_LEAST)) {
        Object.assign(s, { st: 'zoom', lastD: d, lastM: m });
      } else if (distance(m, s.m0) >= SCROLL_START) {
        if (!accepts) {
          s.st = 'spent';
          refuseOnce(s, out);
        } else Object.assign(s, { st: 'scroll', lastM: m, steps: [] });
      }
      return;
    }
    case 'zoom': {
      const [a, b] = s.fingers;
      const d = distance(a, b);
      const m = midpointOf(a, b);
      const factor = d < ZOOM_LEAST || s.lastD < ZOOM_LEAST ? 1 : d / s.lastD;
      out.push({ a: 'zoom', factor, x: s.lastM.x, y: s.lastM.y, dx: m.x - s.lastM.x, dy: m.y - s.lastM.y });
      s.lastD = d;
      s.lastM = m;
      return;
    }
    case 'scroll': {
      const [a, b] = s.fingers;
      const m = midpointOf(a, b);
      const step = { at: ev.at, dx: m.x - s.lastM.x, dy: m.y - s.lastM.y };
      out.push({ a: 'scroll', dx: step.dx, dy: step.dy });
      s.steps = [...s.steps, step].filter((x) => x.at > ev.at - FLING_WINDOW_MS);
      s.lastM = m;
      return;
    }
    case 'pan': {
      const c = centreOf(s.fingers);
      out.push({ a: 'pan', dx: c.x - s.lastC.x, dy: c.y - s.lastC.y });
      s.lastC = c;
      return;
    }
    default:
  }
}

/** The midpoint's travel over the last FLING_WINDOW_MS, as px/s, capped; null under FLING_MIN. */
function flingAt(steps, at) {
  const recent = steps.filter((x) => x.at > at - FLING_WINDOW_MS);
  let vx = (recent.reduce((n, x) => n + x.dx, 0) * 1000) / FLING_WINDOW_MS;
  let vy = (recent.reduce((n, x) => n + x.dy, 0) * 1000) / FLING_WINDOW_MS;
  const speed = Math.hypot(vx, vy);
  if (!(speed >= FLING_MIN)) return null;
  if (speed > FLING_MOST) {
    vx *= FLING_MOST / speed;
    vy *= FLING_MOST / speed;
  }
  return { a: 'fling', vx, vy };
}

function sortUp(s, ev, pad, accepts, snapMs, out) {
  const waiting = s.ignored.indexOf(ev.id);
  if (waiting >= 0) {
    s.ignored.splice(waiting, 1);
    return;
  }
  const p = s.fingers.find((q) => q.id === ev.id);
  if (!p) return;
  if (Number.isFinite(ev.x) && Number.isFinite(ev.y)) {
    p.x = ev.x;
    p.y = ev.y;
  }
  const isF = ev.id === s.f.id;
  s.fingers = s.fingers.filter((q) => q !== p);
  switch (s.st) {
    case 'one': {
      // Before HOLD_MS: a tap.
      s.due = null;
      if (s.f.dead) deadActed(s, out);
      else if (pad) out.push(buttonAct('down', 'left'), buttonAct('up', 'left'));
      else {
        let point = landingOf(s.f);
        const last = s.lastTap;
        if (last && ev.at - last.at <= snapMs && distance(last, point) <= SNAP_SLOP) point = { x: last.x, y: last.y };
        out.push(placeAct(point), buttonAct('down', 'left'), buttonAct('up', 'left'));
        // A third tap snaps too: a triple click.
        s.lastTap = { x: point.x, y: point.y, at: ev.at };
      }
      out.push(unringAct());
      endTouch(s);
      return;
    }
    case 'moving':
    case 'hover':
      // With another finger still down, spent, as for a drag.
      if (isF) endTouch(s);
      return;
    case 'dragging':
      if (!isF) return;
      if (!pad) out.push(placeAct(p));
      letGoHeld(s, out);
      out.push(unringAct());
      endTouch(s);
      return;
    case 'rightArmed':
      if (!isF) return;
      out.push(placeAct(landingOf(s.f)), buttonAct('down', 'right'), buttonAct('up', 'right'), unringAct());
      endTouch(s);
      return;
    case 'two':
      if (ev.at - s.t2 <= TWO_TAP_MS) {
        if (!accepts || s.f.dead === 'refused') refuseOnce(s, out);
        else if (s.f.dead !== 'far') {
          if (!pad) out.push(placeAct(landingOf(s.f)));
          out.push(buttonAct('down', 'right'), buttonAct('up', 'right'));
        }
      }
      endTouch(s);
      return;
    case 'scroll':
      if (s.fingers.length < 2) {
        const fling = flingAt(s.steps, ev.at);
        if (fling) out.push(fling);
        endTouch(s);
      }
      return;
    case 'zoom':
      if (s.fingers.length < 2) endTouch(s);
      return;
    case 'pan':
      // Three or more left: the centre starts again from here.
      if (s.fingers.length < 3) endTouch(s);
      else s.lastC = centreOf(s.fingers);
      return;
    case 'spent':
      if (!s.fingers.length) s.st = 'none';
      return;
    default:
  }
}

/** The browser took a finger away: the held button's up, the ring away, and no click ever. */
function sortCancel(s, ev, out) {
  const waiting = s.ignored.indexOf(ev.id);
  if (waiting >= 0) {
    s.ignored.splice(waiting, 1);
    return;
  }
  if (!s.fingers.some((q) => q.id === ev.id)) return;
  s.fingers = s.fingers.filter((q) => q.id !== ev.id);
  letGoHeld(s, out);
  out.push(unringAct());
  s.due = null;
  endTouch(s);
}

/**
 * "The gesture sorter": one finger event, the clock, or a reset in; the actions it makes, in
 * order, out, and when it wants its next tick (or null). `cfg` is { mode: 'pad' | 'touch',
 * accepts, snapMs }: `snapMs` is the PC's double-click time from the grant, and SNAP_MS where it
 * is no count of ms. It never writes to the state it is given.
 */
export function sortTouch(state, ev, cfg) {
  const s = structuredClone(state ?? SORT_START);
  const out = [];
  const pad = cfg?.mode !== 'touch';
  const accepts = cfg?.accepts !== false;
  const snapMs = Number.isFinite(cfg?.snapMs) && cfg.snapMs >= 0 ? cfg.snapMs : SNAP_MS;
  if (!ev || typeof ev !== 'object' || !SORT_TYPES.includes(ev.type)) return { state: s, out, due: s.due };
  if (ev.type === 'reset') {
    // Control left on, the mode changed, or the page left the stage. Fingers still down are
    // dropped until they lift.
    letGoHeld(s, out);
    out.push(unringAct());
    const fresh = structuredClone(SORT_START);
    fresh.ignored = [...s.ignored, ...s.fingers.map((p) => p.id)];
    return { state: fresh, out, due: null };
  }
  // Rule 0: an event at or past the due time runs that tick first, so a late timer can't turn
  // a long press into a tap.
  if (ev.type !== 'tick' && s.due !== null && Number.isFinite(ev.at) && ev.at >= s.due) sortTick(s, s.due, pad, out);
  if (ev.type === 'tick') sortTick(s, ev.at, pad, out);
  else if (ev.type === 'down') sortDown(s, ev, pad, accepts, out);
  else if (ev.type === 'move') sortMove(s, ev, pad, accepts, out);
  else if (ev.type === 'up') sortUp(s, ev, pad, accepts, snapMs, out);
  else sortCancel(s, ev, out);
  return { state: s, out, due: s.due };
}

// ---- Pointing: the Pad curve, the scroll and the slide after a fling --------------
// "Pad: the acceleration curve" and "Scroll" in the stage 2 design. The page applies these to
// the sorter's `move`, `scroll` and `fling`. The figures are the design's starting values, to be
// tuned by feel on the phone.

/** Gain against the finger's speed in px/s: straight lines between these points, flat beyond the last. */
export const PAD_CURVE = freeze({ speeds: [0, 60, 300, 1200], gains: [0.6, 0.6, 1.0, 3.0] });
/** The finger's speed is its path over this long, divided by the time those samples span. */
export const PAD_SPEED_WINDOW_MS = 50;
/** The span is at least this long, so a step alone is timed too. */
export const PAD_SPAN_LEAST_MS = 8;
/** A pad with no samples and nothing carried. The page starts one with each touch. */
export const PAD_START = freeze({ samples: [], lastAt: null, rx: 0, ry: 0 });
/** One wheel notch scrolls this many desktop px, and is this many wheel units on the wire. */
export const NOTCH_PX = 100;
export const NOTCH_UNITS = 120;

const finiteOr0 = (v) => (Number.isFinite(v) ? v : 0);

/** The Pad's gain at a finger's speed, in px/s. A speed that is no number is the slowest. */
export function gainAt(speed) {
  const { speeds, gains } = PAD_CURVE;
  if (!(speed > speeds[0])) return gains[0];
  for (let i = 1; i < speeds.length; i += 1) {
    if (speed <= speeds[i]) return gains[i - 1] + ((speed - speeds[i - 1]) / (speeds[i] - speeds[i - 1])) * (gains[i] - gains[i - 1]);
  }
  return gains[gains.length - 1];
}

/**
 * One finger step in Pad: `dx`, `dy` in screen px at `at` ms, and `scale`, the picture's screen
 * px per desktop px (the fit's scale times the zoom). The step on the screen is the finger's
 * times the gain at its speed; on the desktop, that divided by the scale. It comes out in whole
 * desktop px, `x` and `y`, and the fractions are carried in `pad`, so none is lost. The speed is
 * the path of the samples in the last PAD_SPEED_WINDOW_MS over the time they span; a step with
 * none before it in the window is timed over PAD_SPAN_LEAST_MS. With no scale the pointer doesn't
 * move. Gives { pad, x, y } and never writes to the pad it is given.
 */
export function padStep(pad, dx, dy, at, scale) {
  const was = pad ?? PAD_START;
  if (!(Number.isFinite(scale) && scale > 0) || !Number.isFinite(at)) return { pad: was, x: 0, y: 0 };
  const sx = finiteOr0(dx);
  const sy = finiteOr0(dy);
  const from = Number.isFinite(was.lastAt) && at - was.lastAt <= PAD_SPEED_WINDOW_MS ? was.lastAt : at - PAD_SPAN_LEAST_MS;
  const samples = [...was.samples, { at, from, d: Math.hypot(sx, sy) }].filter((s) => s.at > at - PAD_SPEED_WINDOW_MS);
  const path = samples.reduce((sum, s) => sum + s.d, 0);
  const span = Math.max(at - Math.min(...samples.map((s) => s.from)), PAD_SPAN_LEAST_MS);
  const gain = gainAt((path * 1000) / span);
  const fx = (sx * gain) / scale + was.rx;
  const fy = (sy * gain) / scale + was.ry;
  const x = Math.trunc(fx) + 0;
  const y = Math.trunc(fy) + 0;
  return { pad: { samples, lastAt: at, rx: fx - x, ry: fy - y }, x, y };
}

/**
 * Finger px of a scroll as wheel units, so the picture's content moves as far as the fingers:
 * px / scale / NOTCH_PX * NOTCH_UNITS, plus what was carried. Whole units go now and the
 * fraction is carried to the next step, its sign kept. The sign is the finger's: the page turns
 * it the way the wire wants. With no scale, or px that is no number, nothing goes and the carry
 * stays. Gives { units, carry }.
 */
export function wheelUnits(px, scale, carry) {
  const kept = finiteOr0(carry);
  if (!Number.isFinite(px) || !(Number.isFinite(scale) && scale > 0)) return { units: 0, carry: kept };
  const exact = (px / scale / NOTCH_PX) * NOTCH_UNITS + kept;
  // A sum a float's last bit short of a whole unit is that unit: five steps of 1.2 make 6.
  const units = Math.trunc(exact + Math.sign(exact) * 1e-9) + 0;
  return { units, carry: exact - units };
}

/**
 * One frame of the slide after a fling: the speed `v` ({ vx, vy }, px/s) falls as e^(-t/tau)
 * over `dtMs`, and `dx`, `dy` are the px it covers meanwhile. `done` once the speed is under
 * FLING_STOP, or is no number. Gives { vx, vy, dx, dy, done }.
 */
export function flingStep(v, dtMs) {
  const vx0 = v?.vx;
  const vy0 = v?.vy;
  if (!Number.isFinite(vx0) || !Number.isFinite(vy0)) return { vx: 0, vy: 0, dx: 0, dy: 0, done: true };
  const dt = Number.isFinite(dtMs) && dtMs > 0 ? dtMs : 0;
  const k = Math.exp(-dt / FLING_TAU_MS);
  const travel = (FLING_TAU_MS / 1000) * (1 - k);
  const vx = vx0 * k;
  const vy = vy0 * k;
  return { vx, vy, dx: vx0 * travel, dy: vy0 * travel, done: Math.hypot(vx, vy) < FLING_STOP };
}
