// Checks wake/screen-vectors.json with Node's own crypto and zlib: a third implementation of
// the rws1 envelope and the pairing code, beside wake/app/screen-logic.js (WebCrypto) and the
// helper's envelope.rs and pairing.rs (Windows CNG). And of stage 2's input channel, inp: its
// packets, its answers, the key table and the scale, beside the helper's input/wire.rs,
// input/keys.rs and input/scale.rs (and, from the page's half of build step 1, screen-input.js).
// And of stage 2's one-time bond: its commitment, its transcript hash and its 6-digit code,
// beside the helper's bond.rs (and, from the page's half of build step 4, screen-logic.js).
//
//   node wake/tools/screen-vectors.mjs --check   check the file; exit 1 on any mismatch
//   node wake/tools/screen-vectors.mjs --make    print a new file on stdout, checked the same way:
//                                                the "js" entries sealed anew by screen-logic.js,
//                                                the bad entries made with node:crypto, the
//                                                "rust" entries kept from the file as it is, and
//                                                the inp and bond entries made by this tool, the
//                                                runs' good packets by screen-input.js's buildInp
//
// --make never writes a file: its output replaces wake/screen-vectors.json by hand. The tool
// only reads that file, and never uses the network.
import { isUtf8 } from 'node:buffer';
import { createCipheriv, createDecipheriv, createHash, hkdfSync } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import { deflateRawSync, deflateSync, inflateRawSync } from 'node:zlib';

const jsonPath = join(dirname(fileURLToPath(import.meta.url)), '..', 'screen-vectors.json');

const PREFIX = 'rigwake-screen:';
const MAX_BODY = 4096;
const MAX_PLAIN = 32 * 1024;
const FRESH_S = 60;
const WAYS = ['up', 'down'];
const AD = { up: 'rws1|up', down: 'rws1|down' };
const CHANNEL = /^rws-[A-Za-z0-9_-]{22}$/;
const URL64 = /^[A-Za-z0-9_-]*$/;
const BODY = /^rws1\.[A-Za-z0-9_-]{16}\.[A-Za-z0-9_-]+$/;

const other = (way) => (way === 'up' ? 'down' : 'up');
const hex = (bytes) => Buffer.from(bytes).toString('hex');
const b64 = (bytes) => Buffer.from(bytes).toString('base64url');
/** `count` bytes from `start`, each `step` from the last, wrapping at 256. */
const run = (start, count, step = 1) => Buffer.from(Array.from({ length: count }, (_, i) => (start + i * step) & 0xff));

const KEY_A = run(0x00, 32); // 00..1f
const KEY_B = run(0x1f, 32, -1); // 1f..00
const channel = (start) => 'rws-' + b64(run(start, 16));
const DEV = {
  key: Buffer.from('rigwake-screen development key!!', 'ascii'),
  u: 'rws-devUp00000000000000000',
  d: 'rws-devDown000000000000000',
};
/** The development bond (stage 2, build step 2): its secret b and its two channel names. */
const DEV_BOND = {
  b: Buffer.from('rigwake-screen development bond!', 'ascii'),
  u: 'rws-devBondUp0000000000000',
  d: 'rws-devBondDown00000000000',
};

/** K_up or K_down: HKDF-SHA256 with the all-zero salt, info "rws1 up" or "rws1 down", 32 bytes. */
const directionKey = (k, way) => Buffer.from(hkdfSync('sha256', k, Buffer.alloc(32), `rws1 ${way}`, 32));
const pairingJson = (k, u, d) => JSON.stringify({ v: 1, k: b64(k), u, d });
const codeOf = (json) => PREFIX + b64(Buffer.from(json));

// ---- Reading, the checker's own way ----------------------------------------

/** A pairing code as { k (hex), u, d }, or null. */
function readCode(code) {
  if (typeof code !== 'string' || !code.startsWith(PREFIX)) return null;
  const payload = code.slice(PREFIX.length);
  if (!URL64.test(payload) || payload.length % 4 === 1) return null;
  const raw = Buffer.from(payload, 'base64url');
  if (!isUtf8(raw)) return null;
  let data;
  try {
    data = JSON.parse(raw.toString('utf8'));
  } catch {
    return null;
  }
  if (data === null || typeof data !== 'object' || Array.isArray(data)) return null;
  if (Object.keys(data).sort().join() !== 'd,k,u,v' || data.v !== 1) return null;
  if (typeof data.k !== 'string' || !URL64.test(data.k) || data.k.length % 4 === 1) return null;
  const k = Buffer.from(data.k, 'base64url');
  if (k.length !== 32) return null;
  if (![data.u, data.d].every((name) => typeof name === 'string' && CHANNEL.test(name)) || data.u === data.d) return null;
  return { k: hex(k), u: data.u, d: data.d };
}

/** Opens a body as the spec says (decrypt, then inflate up to 32 KB, then strict UTF-8), or null. */
function openNode(key, way, body) {
  if (typeof body !== 'string') return null;
  const parts = body.split('.');
  if (parts.length !== 3 || parts[0] !== 'rws1') return null;
  if (!parts.slice(1).every((part) => URL64.test(part) && part.length % 4 !== 1)) return null;
  const nonce = Buffer.from(parts[1], 'base64url');
  const sealed = Buffer.from(parts[2], 'base64url');
  if (nonce.length !== 12 || sealed.length < 16) return null;
  try {
    const decipher = createDecipheriv('aes-256-gcm', key, nonce, { authTagLength: 16 });
    decipher.setAAD(Buffer.from(AD[way], 'ascii'));
    decipher.setAuthTag(sealed.subarray(sealed.length - 16));
    const packed = Buffer.concat([decipher.update(sealed.subarray(0, sealed.length - 16)), decipher.final()]);
    const plain = inflateRawSync(packed, { maxOutputLength: MAX_PLAIN });
    return isUtf8(plain) ? plain.toString('utf8') : null;
  } catch {
    return null;
  }
}

// ---- inp, the input channel, the checker's own way -------------------------
//
// The design's "The input channel" (docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md).
// Little-endian, like the fast packet. The phone's packet is type 2; the helper's answer is type 3.

const INP_PACKET = 2;
const INP_ANSWER = 3;
const INP_VERSION = 1;
/** The phone's packet's fixed part, before the held keys. */
const INP_HEAD = 20;
/** The largest packet: one datagram. */
const INP_MOST = 1000;
const INP_EVENTS = 64;
const INP_HELD = 8;
const INP_TEXT = 120;
const INP_TAPS = 32;
const INP_WHEEL = 1200;
/** The answer's fixed part, and the most refusal records it carries. */
const ANSWER_HEAD = 28;
const ANSWER_RECORDS = 8;
/** The event kinds, numbered 1 to 6 on the wire. */
const KINDS = ['btn', 'key', 'chr', 'whl', 'txt', 'rel'];
/** What the helper's reader names as the first fault of a bad packet. */
const FAULTS = ['frame', 'header', 'place', 'keys', 'events', 'length'];
/** Left Ctrl, Left Shift, Left Alt and Left Win: the only keys that can be held. */
const MODIFIERS = [0x1d, 0x2a, 0x38, 0xdb];

/** The key table, by wire code: the scan code (set 1), with 0x80 added for an extended key. */
const KEY_TABLE = [
  ['Escape', 0x01], ['Backspace', 0x0e], ['Tab', 0x0f], ['Enter', 0x1c], ['ControlLeft', 0x1d], ['ShiftLeft', 0x2a],
  ['AltLeft', 0x38], ['Space', 0x39], ...Array.from({ length: 10 }, (_, i) => [`F${i + 1}`, 0x3b + i]), ['F11', 0x57],
  ['F12', 0x58], ['Home', 0xc7], ['ArrowUp', 0xc8], ['PageUp', 0xc9], ['ArrowLeft', 0xcb], ['ArrowRight', 0xcd],
  ['End', 0xcf], ['ArrowDown', 0xd0], ['PageDown', 0xd1], ['Insert', 0xd2], ['Delete', 0xd3], ['MetaLeft', 0xdb],
  ['ContextMenu', 0xdd],
].map(([name, code]) => ({ name, code, scan: code & 0x7f, extended: code >= 0x80 }));
const KEY_CODES = new Set(KEY_TABLE.map((key) => key.code));

/** A UTF-16 unit a chr event may carry: not a surrogate, not below U+0020, not U+007F to U+009F. */
const unitAllowed = (unit) => unit >= 0x20 && !(unit >= 0x7f && unit <= 0x9f) && !(unit >= 0xd800 && unit <= 0xdfff);
/** A character a txt event may carry: not below U+0020, not U+007F to U+009F. */
const charAllowed = (char) => {
  const point = char.codePointAt(0);
  return point >= 0x20 && !(point >= 0x7f && point <= 0x9f);
};

/**
 * Reads a phone's packet as the helper's wire.rs does, against the current epoch and the picture's
 * size `w` by `h`. Gives { reads }, or { stale: true } for another epoch, or { fault } with the first
 * fault found. The order: the frame (length, type, version); the epoch, before the shape, so an old
 * packet is never bad; the packet number, the button bits and the flag bits; the place; the count of
 * held keys; the count of events; `next` above `n`; the held keys; then each event in turn (its
 * bytes, its fields, its place); and last, bytes left over.
 */
function readPacket(bytes, epoch, w, h) {
  const b = Buffer.from(bytes);
  const bad = (fault) => ({ fault });
  if (b.length < INP_HEAD || b.length > INP_MOST || b[0] !== INP_PACKET || b[1] !== INP_VERSION) return bad('frame');
  if (b.readUInt16LE(2) !== epoch) return { stale: true };
  const pkt = b.readUInt32LE(4);
  const next = b.readUInt32LE(8);
  const x = b.readUInt16LE(12);
  const y = b.readUInt16LE(14);
  const [buttons, flags, kn, n] = [b[16], b[17], b[18], b[19]];
  if (pkt === 0 || (buttons & ~0x07) !== 0 || (flags & ~0x01) !== 0) return bad('header');
  const pos = (flags & 0x01) !== 0;
  if (pos ? x >= w || y >= h : x !== 0 || y !== 0) return bad('place');
  if (kn > INP_HELD) return bad('keys');
  if (n > INP_EVENTS) return bad('events');
  if (next <= n) return bad('header');
  if (INP_HEAD + kn > b.length) return bad('length');
  const keys = [...b.subarray(INP_HEAD, INP_HEAD + kn)];
  if (!keys.every((code, i) => MODIFIERS.includes(code) && (i === 0 || code > keys[i - 1]))) return bad('keys');

  let at = INP_HEAD + kn;
  /** The next `count` bytes, or null when fewer are left. */
  const take = (count) => {
    if (at + count > b.length) return null;
    at += count;
    return b.subarray(at - count, at);
  };
  const onPicture = (px, py) => px < w && py < h;
  const events = [];
  for (let i = 0; i < n; i++) {
    const head = take(1);
    if (!head) return bad('length');
    const kind = KINDS[head[0] - 1];
    if (kind === 'btn') {
      const e = take(6);
      if (!e) return bad('length');
      const [button, action, ex, ey] = [e[0], e[1], e.readUInt16LE(2), e.readUInt16LE(4)];
      if (button > 2 || action > 1) return bad('events');
      if (!onPicture(ex, ey)) return bad('place');
      events.push({ kind, button, action, x: ex, y: ey });
    } else if (kind === 'key') {
      const e = take(3);
      if (!e) return bad('length');
      const [code, action, count] = e;
      const tap = action === 2;
      const counted = tap ? count >= 1 && count <= INP_TAPS : count === 1 && MODIFIERS.includes(code);
      if (!KEY_CODES.has(code) || action > 2 || !counted) return bad('events');
      events.push({ kind, code, action, count });
    } else if (kind === 'chr') {
      const e = take(2);
      if (!e) return bad('length');
      const unit = e.readUInt16LE(0);
      if (!unitAllowed(unit)) return bad('events');
      events.push({ kind, unit });
    } else if (kind === 'whl') {
      const e = take(8);
      if (!e) return bad('length');
      const [dx, dy, ex, ey] = [e.readInt16LE(0), e.readInt16LE(2), e.readUInt16LE(4), e.readUInt16LE(6)];
      if (Math.abs(dx) > INP_WHEEL || Math.abs(dy) > INP_WHEEL || (dx === 0 && dy === 0)) return bad('events');
      if (!onPicture(ex, ey)) return bad('place');
      events.push({ kind, dx, dy, x: ex, y: ey });
    } else if (kind === 'txt') {
      const len = take(1);
      if (!len) return bad('length');
      if (len[0] < 1 || len[0] > INP_TEXT) return bad('events');
      const raw = take(len[0]);
      if (!raw) return bad('length');
      if (!isUtf8(raw)) return bad('events');
      const text = raw.toString('utf8');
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

/** One event's bytes. Fields are written as given, so the bad entries are made with it too. */
function writeEvent(e) {
  const at = (size, kind) => {
    const b = Buffer.alloc(size);
    b[0] = kind;
    return b;
  };
  if (e.kind === 'btn') {
    const b = at(7, 1);
    [b[1], b[2]] = [e.button, e.action];
    b.writeUInt16LE(e.x, 3);
    b.writeUInt16LE(e.y, 5);
    return b;
  }
  if (e.kind === 'key') return Buffer.from([2, e.code, e.action, e.count]);
  if (e.kind === 'chr') {
    const b = at(3, 3);
    b.writeUInt16LE(e.unit, 1);
    return b;
  }
  if (e.kind === 'whl') {
    const b = at(9, 4);
    b.writeInt16LE(e.dx, 1);
    b.writeInt16LE(e.dy, 3);
    b.writeUInt16LE(e.x, 5);
    b.writeUInt16LE(e.y, 7);
    return b;
  }
  if (e.kind === 'txt') {
    // `raw` and `len` make text that isn't UTF-8, or a length that lies: bad entries only.
    const raw = e.raw ?? Buffer.from(e.text, 'utf8');
    return Buffer.concat([Buffer.from([5, e.len ?? raw.length]), raw]);
  }
  if (e.kind === 'rel') return Buffer.from([6]);
  return Buffer.from([e.kind]); // a kind by number, for the bad entries
}

/** A phone's packet from its reads, byte for byte as the page's buildInp must make it. */
function writePacket(r) {
  const head = Buffer.alloc(INP_HEAD);
  [head[0], head[1]] = [INP_PACKET, INP_VERSION];
  head.writeUInt16LE(r.epoch, 2);
  head.writeUInt32LE(r.pkt, 4);
  head.writeUInt32LE(r.next, 8);
  head.writeUInt16LE(r.x, 12);
  head.writeUInt16LE(r.y, 14);
  [head[16], head[17], head[18], head[19]] = [r.buttons, r.pos ? 1 : 0, r.keys.length, r.events.length];
  return Buffer.concat([head, Buffer.from(r.keys), ...r.events.map(writeEvent)]);
}

/**
 * Reads a helper's answer as the page will: leniently, so a later helper can use the free bits.
 * Flag bit 0, flag bits 3 to 7 and the two zero bytes are ignored; a reason is kept as its number.
 * Null for a bad answer: not type 3 or version 1, under 28 bytes, kn or rn over 8, or a length
 * that isn't 28 + kn + 5 rn.
 */
function readAnswer(bytes) {
  const b = Buffer.from(bytes);
  if (b.length < ANSWER_HEAD || b[0] !== INP_ANSWER || b[1] !== INP_VERSION) return null;
  const [kn, rn] = [b[24], b[25]];
  if (kn > INP_HELD || rn > ANSWER_RECORDS || b.length !== ANSWER_HEAD + kn + 5 * rn) return null;
  const at = ANSWER_HEAD + kn;
  return {
    epoch: b.readUInt16LE(2),
    ans: b.readUInt32LE(4),
    pkt: b.readUInt32LE(8),
    done: b.readUInt32LE(12),
    t: b.readUInt32LE(16),
    proc: b.readUInt16LE(20),
    buttons: b[22],
    stuck: (b[23] & 0x02) !== 0,
    blocked: (b[23] & 0x04) !== 0,
    keys: [...b.subarray(ANSWER_HEAD, at)],
    refusals: Array.from({ length: rn }, (_, i) => ({ event: b.readUInt32LE(at + 5 * i), reason: b[at + 5 * i + 4] })),
  };
}

/** An answer from its reads, byte for byte as the helper's wire.rs writes it. */
function writeAnswer(r) {
  const head = Buffer.alloc(ANSWER_HEAD);
  [head[0], head[1]] = [INP_ANSWER, INP_VERSION];
  head.writeUInt16LE(r.epoch, 2);
  head.writeUInt32LE(r.ans, 4);
  head.writeUInt32LE(r.pkt, 8);
  head.writeUInt32LE(r.done, 12);
  head.writeUInt32LE(r.t, 16);
  head.writeUInt16LE(r.proc, 20);
  [head[22], head[23], head[24], head[25]] = [r.buttons, (r.stuck ? 0x02 : 0) | (r.blocked ? 0x04 : 0), r.keys.length, r.refusals.length];
  const records = r.refusals.map(({ event, reason }) => {
    const record = Buffer.alloc(5);
    record.writeUInt32LE(event, 0);
    record[4] = reason;
    return record;
  });
  return Buffer.concat([head, Buffer.from(r.keys), ...records]);
}

// ---- A view's point to a desktop pixel, in exact fractions ------------------------
//
// The design's "Coordinates", on the page: fitBox, toDesktop and wirePlace, worked out here in
// exact fractions of whole numbers (BigInt), from the numbers as the file holds them. The page
// works in floating point; a case is kept only where floating point can't land on another pixel.

const gcd = (a, b) => {
  let [x, y] = [a < 0n ? -a : a, b < 0n ? -b : b];
  while (y !== 0n) [x, y] = [y, x % y];
  return x;
};
/** An exact fraction [n, d]: d above 0, nothing in common. */
function fr(n, d = 1n) {
  const [top, bottom] = d < 0n ? [-n, -d] : [n, d];
  const g = gcd(top, bottom) || 1n;
  return [top / g, bottom / g];
}
const plus = (a, b) => fr(a[0] * b[1] + b[0] * a[1], a[1] * b[1]);
const minus = (a, b) => fr(a[0] * b[1] - b[0] * a[1], a[1] * b[1]);
const times = (a, b) => fr(a[0] * b[0], a[1] * b[1]);
const over = (a, b) => fr(a[0] * b[1], a[1] * b[0]);
const lessThan = (a, b) => a[0] * b[1] < b[0] * a[1];
const sameFraction = (a, b) => a[0] === b[0] && a[1] === b[1];
const floorOf = (a) => {
  const q = a[0] / a[1];
  return a[0] < 0n && q * a[1] !== a[0] ? q - 1n : q;
};
/** A finite double as the exact fraction it is: a double is a whole number over a power of 2. */
function exactOf(x) {
  let [v, d] = [x, 1n];
  while (!Number.isInteger(v)) [v, d] = [v * 2, d * 2n];
  return fr(BigInt(v), d);
}
/** The nearest 1/64 to a fraction, as a double: exact in the file and in floating point. */
const to64 = (a) => Number(floorOf(plus(times(a, fr(64n)), fr(1n, 2n)))) / 64;

/** fitBox in fractions: the picture whole in the view, centred. */
function fitExact(view, picture) {
  const [vw, vh, pw, ph] = [view.w, view.h, picture.w, picture.h].map((n) => fr(BigInt(n)));
  const widthFills = view.w * picture.h <= view.h * picture.w;
  const w = widthFills ? vw : over(times(pw, vh), ph);
  const h = widthFills ? over(times(ph, vw), pw) : vh;
  return { x: over(minus(vw, w), fr(2n)), y: over(minus(vh, h), fr(2n)), w, h };
}

/** The page's own floating point, in its order: fitBox, then toDesktop. */
function desktopFloat({ view, picture, t, point }) {
  const widthFills = view.w * picture.h <= view.h * picture.w;
  const w = widthFills ? view.w : (picture.w * view.h) / picture.h;
  const h = widthFills ? (picture.h * view.w) / picture.w : view.h;
  const box = { x: (view.w - w) / 2, y: (view.h - h) / 2, w, h };
  return {
    x: (((point.x - box.x - t.x) / t.z) * picture.w) / box.w,
    y: (((point.y - box.y - t.y) / t.z) * picture.h) / box.h,
  };
}

/**
 * A case worked out exactly: the desktop place under the point, the pixel for the wire, whether
 * the point is on the picture, and whether floating point is sure to give the same pixel (it
 * gives the exact place itself, or the place is at least 1/1000 of a pixel from an edge).
 */
function desktopExact(c) {
  const box = fitExact(c.view, c.picture);
  const t = { z: exactOf(c.t.z), x: exactOf(c.t.x), y: exactOf(c.t.y) };
  const side = (p, start, offset, size, boxSize) =>
    over(times(over(minus(minus(exactOf(p), start), offset), t.z), fr(BigInt(size))), boxSize);
  const x = side(c.point.x, box.x, t.x, c.picture.w, box.w);
  const y = side(c.point.y, box.y, t.y, c.picture.h, box.h);
  const float = desktopFloat(c);
  const sure = (exact, f) => {
    if (Number.isFinite(f) && sameFraction(exactOf(f), exact)) return true;
    const edge = minus(exact, fr(floorOf(exact)));
    const least = fr(1n, 1000n);
    return !lessThan(edge, least) && !lessThan(minus(fr(1n), edge), least);
  };
  const keep = (v, size) => Number(floorOf(v) < 0n ? 0n : floorOf(v) > BigInt(size - 1) ? BigInt(size - 1) : floorOf(v));
  const within = (v, size) => !lessThan(v, fr(0n)) && lessThan(v, fr(BigInt(size)));
  return {
    pixel: { x: keep(x, c.picture.w), y: keep(y, c.picture.h) },
    inside: within(x, c.picture.w) && within(y, c.picture.h),
    sure: sure(x, float.x) && sure(y, float.y),
  };
}

/** wirePlace on a fast place: whole numbers, kept on the desktop. */
const aimOf = (place, desktop) => ({
  x: Math.min(desktop.w - 1, Math.max(0, place.x)),
  y: Math.min(desktop.h - 1, Math.max(0, place.y)),
});

/** A desktop pixel on Windows' absolute scale, in whole numbers: ceil(pixel * 65536 / size), at most 65535. */
function absolute(pixel, size) {
  const n = (BigInt(pixel) * 65536n + BigInt(size) - 1n) / BigInt(size);
  return Number(n > 65535n ? 65535n : n);
}
/** The pixel Windows would name from `n` if it cut off, and if it rounded to the nearest. */
const pixelCut = (n, size) => Number((BigInt(n) * BigInt(size)) / 65536n);
const pixelNearest = (n, size) => Number((2n * BigInt(n) * BigInt(size) + 65536n) / 131072n);

/** The design's four worked examples, as it prints them. */
const WORKED = {
  1: ['02 01 01 00  07 00 00 00  03 00 00 00  C0 03 1C 02  00 01 00 02', '01 00 01 C0 03 1C 02', '01 00 00 C0 03 1C 02'],
  2: ['02 01 03 00  01 01 00 00  0D 00 00 00  7F 07 37 04  01 01 01 00', '2A'],
  3: [
    '02 01 03 00  2C 01 00 00  11 00 00 00  64 00 C8 00  00 01 00 04', '02 1D 01 01', '03 76 00', '02 1D 00 01',
    '05 03 6E C3 A9',
  ],
  4: ['03 01 01 00  07 00 00 00  07 00 00 00  02 00 00 00  40 E2 01 00  12 00', '00 04 00 01 00 00', '01 00 00 00 04'],
};
const workedHex = (n) => WORKED[n].join(' ').replace(/\s+/g, '').toLowerCase();

// ---- The bond, the checker's own way ---------------------------------------
//
// The design's "How the code is made": c = SHA-256("rws-bond c1" ‖ nP); T = SHA-256("rws-bond t1"
// ‖ fp_pc ‖ fp_phone ‖ sid ‖ nP ‖ nH); the code is T's first 4 bytes as a big-endian number, mod
// 1,000,000. The labels are ASCII with no end mark; the sid is its 8 bytes.

const BOND_C = 'rws-bond c1';
const BOND_T = 'rws-bond t1';

/** SHA-256 of the parts, joined. */
const sha256 = (...parts) => createHash('sha256').update(Buffer.concat(parts.map((part) => Buffer.from(part)))).digest();
const bondCommitment = (nP) => sha256(Buffer.from(BOND_C, 'ascii'), nP);
const bondTranscript = ({ pc, phone, sid, nP, nH }) => sha256(Buffer.from(BOND_T, 'ascii'), pc, phone, sid, nP, nH);
/** The code as six digits, leading zeros kept. */
const bondCode = (t) => String(Buffer.from(t).readUInt32BE(0) % 1_000_000).padStart(6, '0');
/** The code as both screens show it: two groups of three. */
const bondShown = (code) => `${code.slice(0, 3)} ${code.slice(3)}`;

// ---- The check ------------------------------------------------------------

/** Everything wrong with a vectors object, as lines; none when it is right. */
function check(v) {
  const problems = [];
  const expect = (ok, what) => {
    if (!ok) problems.push(what);
  };
  const isHex = (s, chars) => typeof s === 'string' && s.length === chars && /^[0-9a-f]*$/.test(s);
  const list = (name) => {
    if (Array.isArray(v[name])) return v[name];
    problems.push(`${name} is not a list`);
    return [];
  };

  expect(typeof v.about === 'string' && v.about.length > 0, 'about is missing');
  if (!isHex(v.key, 64)) return [...problems, 'key is not 32 bytes of hex'];
  const key = Buffer.from(v.key, 'hex');
  const keys = { up: directionKey(key, 'up'), down: directionKey(key, 'down') };
  for (const way of WAYS) expect(v.keys?.[way] === hex(keys[way]), `keys.${way} is not HKDF(key, "rws1 ${way}")`);

  const pairing = list('pairing');
  expect(pairing.length > 0, 'no pairing vectors');
  for (const [i, p] of pairing.entries()) {
    const read = readCode(p.code);
    const same = read !== null && read.k === p.k && read.u === p.u && read.d === p.d;
    expect(same, `pairing ${i}: the code doesn't read as its k, u and d`);
  }
  for (const b of list('badPairing')) {
    expect(typeof b.why === 'string' && b.why.length > 0, 'a bad pairing code has no "why"');
    expect(readCode(b.code) === null, `bad pairing code "${b.why}": it reads`);
  }

  const dev = v.dev ?? {};
  expect(dev.k === hex(DEV.key) && dev.u === DEV.u && dev.d === DEV.d, 'dev: not the development pairing');
  expect(dev.code === codeOf(pairingJson(DEV.key, DEV.u, DEV.d)), 'dev: the code is not made from k, u and d');
  for (const way of WAYS) expect(dev.keys?.[way] === hex(directionKey(DEV.key, way)), `dev.keys.${way} is wrong`);
  const bond = dev.bond ?? {};
  expect(bond.b === hex(DEV_BOND.b) && bond.u === DEV_BOND.u && bond.d === DEV_BOND.d, 'dev.bond: not the development bond');
  const named = DEV_BOND.b.length === 32 && DEV_BOND.b.toString('ascii').includes('development bond');
  expect(named, 'dev.bond: b is not 32 bytes that say "development bond"');
  const names = [DEV_BOND.u, DEV_BOND.d];
  const fresh = names.every((name) => CHANNEL.test(name) && name.startsWith('rws-dev') && name !== DEV.u && name !== DEV.d);
  expect(fresh && DEV_BOND.u !== DEV_BOND.d, "dev.bond: its channel names are not two of stage 1's form, rws-dev, apart from the code's");
  for (const way of WAYS) expect(bond.keys?.[way] === hex(directionKey(DEV_BOND.b, way)), `dev.bond.keys.${way} is wrong`);

  const sealed = list('sealed');
  const nonces = new Set();
  for (const [i, s] of sealed.entries()) {
    const name = `sealed ${i} (${s.maker} ${s.way})`;
    expect(s.maker === 'js' || s.maker === 'rust', `${name}: the maker is "js" or "rust"`);
    expect(typeof s.plain === 'string', `${name}: plain is not text`);
    expect(WAYS.includes(s.way), `${name}: the way is "up" or "down"`);
    const shaped = typeof s.body === 'string' && s.body.length <= MAX_BODY && BODY.test(s.body);
    expect(shaped, `${name}: not a body of at most ${MAX_BODY}`);
    if (!WAYS.includes(s.way) || typeof s.body !== 'string') continue;
    expect(openNode(keys[s.way], s.way, s.body) === s.plain, `${name}: it doesn't open to its plain text`);
    expect(openNode(keys[other(s.way)], other(s.way), s.body) === null, `${name}: it opens the other way too`);
    const nonce = s.body.split('.')[1];
    expect(!nonces.has(nonce), `${name}: a nonce used twice`);
    nonces.add(nonce);
  }
  for (const way of WAYS) expect(sealed.some((s) => s.maker === 'js' && s.way === way), `no "js" entry for ${way}`);

  for (const b of list('badSealed')) {
    expect(typeof b.why === 'string' && b.why.length > 0, 'a bad sealed entry has no "why"');
    expect(WAYS.includes(b.way), `bad sealed "${b.why}": the way is "up" or "down"`);
    if (WAYS.includes(b.way)) expect(openNode(keys[b.way], b.way, b.body) === null, `bad sealed "${b.why}": it opens`);
  }

  for (const f of list('fresh')) {
    const whole = (n) => Number.isSafeInteger(n) && n >= 0;
    const shaped = whole(f.t) && whole(f.now) && typeof f.fresh === 'boolean';
    expect(shaped, `fresh ${JSON.stringify(f)}: not two whole numbers and a yes or no`);
    expect((Math.abs(f.now - f.t) <= FRESH_S) === f.fresh, `fresh ${JSON.stringify(f)}: the answer is wrong`);
  }
  checkInp(v.inp, expect);
  checkBond(v.bond, expect);
  return problems;
}

/** The bond entry: every case's c, t and code worked out again from its inputs, and the secret's keys. */
function checkBond(bond, expect) {
  if (bond === null || typeof bond !== 'object' || Array.isArray(bond)) {
    expect(false, 'bond is missing');
    return;
  }
  const named = (why) => typeof why === 'string' && why.length > 0;
  /** Bytes from lower-case hex of exactly `length` bytes, or null. */
  const exactly = (text, length) => {
    const bytes = bytesOf(text);
    return bytes !== null && bytes.length === length ? bytes : null;
  };
  expect(named(bond.about), 'bond.about is missing');
  const cases = Array.isArray(bond.cases) ? bond.cases : [];
  expect(Array.isArray(bond.cases), 'bond.cases is not a list');
  expect(cases.length >= 6, 'bond.cases: fewer than 6');
  for (const [i, b] of cases.entries()) {
    const name = `bond.cases ${i} (${b.why})`;
    expect(named(b.why), `bond.cases ${i} has no "why"`);
    const inputs = {
      pc: exactly(b.pc, 32),
      phone: exactly(b.phone, 32),
      sid: exactly(b.sid, 8),
      nP: exactly(b.nP, 32),
      nH: exactly(b.nH, 32),
    };
    if (Object.values(inputs).includes(null)) {
      expect(false, `${name}: pc, phone, nP and nH are not 32 bytes of hex each, or the sid is not 8`);
      continue;
    }
    const t = bondTranscript(inputs);
    expect(b.c === hex(bondCommitment(inputs.nP)), `${name}: c is not SHA-256("${BOND_C}" ‖ nP)`);
    expect(b.t === hex(t), `${name}: t is not SHA-256("${BOND_T}" ‖ pc ‖ phone ‖ sid ‖ nP ‖ nH)`);
    expect(b.code === bondCode(t), `${name}: the code is not t's first 4 bytes, big-endian, mod 1,000,000, as six digits`);
    expect(b.shown === bondShown(bondCode(t)), `${name}: shown is not the code as two groups of three`);
  }
  const codes = cases.map((b) => b.code).filter((code) => typeof code === 'string');
  expect(codes.some((code) => /^0[1-9]/.test(code)), 'bond.cases: no code with one leading zero');
  expect(codes.some((code) => code.startsWith('000')), 'bond.cases: no code under 1,000');
  expect(cases.some((b) => exactly(b.t, 32)?.[0] >= 0x80), "bond.cases: no t whose first byte is 0x80 or more");
  expect(new Set(codes).size === codes.length, 'bond.cases: two cases with the same code');

  const b = exactly(bond.secret?.b, 32);
  expect(b !== null, 'bond.secret.b is not 32 bytes of hex');
  if (b !== null) {
    for (const way of WAYS) expect(bond.secret.keys?.[way] === hex(directionKey(b, way)), `bond.secret.keys.${way} is not HKDF(b, "rws1 ${way}")`);
  }
}

/**
 * inp.toDesktop: every point worked out again in exact fractions (its pixel, whether it is on
 * the picture, and that floating point is sure to agree), every fast place's aim, and each
 * pixel and aim on Windows' scale.
 */
function checkToDesktop(td, expect) {
  if (td === null || typeof td !== 'object' || !Array.isArray(td.points) || !Array.isArray(td.fast)) {
    expect(false, 'inp.toDesktop is not { points, fast }');
    return;
  }
  const named = (why) => typeof why === 'string' && why.length > 0;
  const size = (s) => [s?.w, s?.h].every((n) => Number.isSafeInteger(n) && n >= 1 && n <= 32767);
  const onScale = (c, place, desktop) => c.n?.x === absolute(place.x, desktop.w) && c.n?.y === absolute(place.y, desktop.h);
  expect(td.points.length >= 20, 'inp.toDesktop.points: fewer than 20');
  for (const [i, c] of td.points.entries()) {
    const what = `inp.toDesktop.points ${i} (${c?.why})`;
    const numbers = [c?.t?.z, c?.t?.x, c?.t?.y, c?.point?.x, c?.point?.y];
    const shaped = named(c?.why) && size(c.view) && size(c.picture) && numbers.every(Number.isFinite) &&
      c.t.z >= 1 && c.t.z <= 4 && typeof c.inside === 'boolean';
    expect(shaped, `${what}: not a view, a picture, a zoom and pan, a point and inside`);
    if (!shaped) continue;
    const got = desktopExact(c);
    expect(isDeepStrictEqual(c.pixel, got.pixel), `${what}: the pixel is ${JSON.stringify(got.pixel)}`);
    expect(c.inside === got.inside, `${what}: inside is ${got.inside}`);
    expect(got.sure, `${what}: too near a pixel's edge for floating point to be sure of it`);
    expect(onScale(c, got.pixel, c.picture), `${what}: n is not the pixel on Windows' scale`);
  }
  const portrait = td.points.filter((c) => c?.view?.h > c?.view?.w);
  expect(portrait.length > 0 && portrait.length < td.points.length, 'inp.toDesktop.points: not both orientations');
  expect(td.points.some((c) => c?.t?.z === 1) && td.points.some((c) => c?.t?.z === 4), 'inp.toDesktop.points: no zoom of 1, or of 4');
  expect(td.points.some((c) => c?.inside === false), 'inp.toDesktop.points: none off the picture');

  const i16 = (n) => Number.isSafeInteger(n) && n >= -32768 && n <= 32767;
  expect(td.fast.length >= 8, 'inp.toDesktop.fast: fewer than 8');
  for (const [i, c] of td.fast.entries()) {
    const what = `inp.toDesktop.fast ${i} (${c?.why})`;
    const shaped = named(c?.why) && size(c.desktop) && i16(c.place?.x) && i16(c.place?.y);
    expect(shaped, `${what}: not a desktop and a signed 16-bit place`);
    if (!shaped) continue;
    const aim = aimOf(c.place, c.desktop);
    expect(isDeepStrictEqual(c.aim, aim), `${what}: the aim is ${JSON.stringify(aim)}`);
    expect(onScale(c, aim, c.desktop), `${what}: n is not the aim on Windows' scale`);
  }
  const places = td.fast.flatMap((c) => [c?.place?.x, c?.place?.y]);
  expect([-1, -2, -32768, 32767].every((n) => places.includes(n)), 'inp.toDesktop.fast: not -1, -2, -32768 and 32767');
}

/** Bytes from an entry's hex, or null when it isn't lower-case hex of whole bytes. */
const bytesOf = (text) => (typeof text === 'string' && /^(?:[0-9a-f]{2})*$/.test(text) ? Buffer.from(text, 'hex') : null);

/** The inp entry: its key table, packets, answers and scale, each read and written again. */
function checkInp(inp, expect) {
  if (inp === null || typeof inp !== 'object' || Array.isArray(inp)) {
    expect(false, 'inp is missing');
    return;
  }
  const list = (name) => {
    if (Array.isArray(inp[name])) return inp[name];
    expect(false, `inp.${name} is not a list`);
    return [];
  };
  const named = (why) => typeof why === 'string' && why.length > 0;
  expect(named(inp.about), 'inp.about is missing');
  expect(isDeepStrictEqual(inp.keys, KEY_TABLE), 'inp.keys is not the key table: name, code, scan and extended, by code');

  const packets = list('packets');
  expect(packets.length >= 20, 'inp.packets: fewer than 20 good packets');
  const allReads = [];
  for (const [i, p] of packets.entries()) {
    const name = `inp.packets ${i} (${p.why})`;
    expect(named(p.why), `inp.packets ${i} has no "why"`);
    const bytes = bytesOf(p.hex);
    if (bytes === null || p.reads === null || typeof p.reads !== 'object') {
      expect(false, `${name}: no hex, or no reads`);
      continue;
    }
    allReads.push(p.reads);
    const read = readPacket(bytes, p.reads.epoch, p.w, p.h);
    expect(isDeepStrictEqual(read.reads, p.reads), `${name}: the hex doesn't read as its reads (${read.fault ?? 'stale or other fields'})`);
    let written = null;
    try {
      written = writePacket(p.reads);
    } catch {
      // A field the writer can't put in its bytes: the line below says so.
    }
    expect(written !== null && written.equals(bytes), `${name}: its reads don't write its hex`);
  }
  const hexes = new Set(packets.map((p) => p.hex));
  for (const n of [1, 2, 3]) expect(hexes.has(workedHex(n)), `inp.packets lacks the design's worked example ${n}`);
  const events = allReads.flatMap((r) => (Array.isArray(r.events) ? r.events : []));
  for (const kind of KINDS) expect(events.some((e) => e.kind === kind), `inp.packets: no good packet holds a ${kind} event`);
  expect(packets.some((p) => bytesOf(p.hex)?.length === INP_MOST), 'inp.packets: none is exactly 1,000 bytes');
  expect(allReads.some((r) => isDeepStrictEqual(r.keys, MODIFIERS)), 'inp.packets: none holds all four modifiers');
  expect(allReads.some((r) => r.events?.length === INP_EVENTS), 'inp.packets: none holds 64 events');
  const widths = new Set(events.filter((e) => e.kind === 'txt').flatMap((e) => [...e.text].map((c) => Buffer.byteLength(c))));
  for (const width of [1, 2, 3, 4]) expect(widths.has(width), `inp.packets: no text with a character of ${width} bytes`);

  const badPackets = list('badPackets');
  expect(badPackets.length >= 40, 'inp.badPackets: fewer than 40');
  for (const [i, p] of badPackets.entries()) {
    const name = `inp.badPackets ${i} (${p.why})`;
    expect(named(p.why), `inp.badPackets ${i} has no "why"`);
    expect(FAULTS.includes(p.fault), `${name}: the fault is not one of ${FAULTS.join(', ')}`);
    const bytes = bytesOf(p.hex);
    if (bytes === null) {
      expect(false, `${name}: the hex is not hex`);
      continue;
    }
    // Read with its own epoch as the current one, so only its fault can refuse it.
    const read = readPacket(bytes, bytes.length >= 4 ? bytes.readUInt16LE(2) : 1, p.w, p.h);
    expect(read.fault === p.fault, `${name}: read as ${read.fault ?? 'good'}, not as a ${p.fault} fault`);
  }
  for (const fault of FAULTS) expect(badPackets.some((p) => p.fault === fault), `inp.badPackets: none has the fault ${fault}`);

  const answers = list('answers');
  for (const [i, a] of answers.entries()) {
    const name = `inp.answers ${i} (${a.why})`;
    expect(named(a.why), `inp.answers ${i} has no "why"`);
    expect(a.maker === 'helper' || a.maker === 'hand', `${name}: the maker is "helper" or "hand"`);
    const bytes = bytesOf(a.hex);
    if (bytes === null || a.reads === null || typeof a.reads !== 'object') {
      expect(false, `${name}: no hex, or no reads`);
      continue;
    }
    expect(isDeepStrictEqual(readAnswer(bytes), a.reads), `${name}: the hex doesn't read as its reads`);
    if (a.maker !== 'helper') continue;
    // The helper's own: the bytes it writes from these reads, keys lowest first.
    let written = null;
    try {
      written = writeAnswer(a.reads);
    } catch {
      // As for the packets.
    }
    expect(written !== null && written.equals(bytes), `${name}: its reads don't write its hex`);
    expect(a.reads.keys.every((code, k) => k === 0 || code > a.reads.keys[k - 1]), `${name}: the keys are not lowest first`);
    expect(a.reads.refusals.every((r) => r.reason !== 3), `${name}: the helper never sends reason 3`);
  }
  expect(answers.some((a) => a.maker === 'helper' && a.hex === workedHex(4)), 'inp.answers lacks the design\'s worked example 4');
  expect(answers.some((a) => a.maker === 'hand' && (bytesOf(a.hex)?.[23] & 0x01) === 1), 'inp.answers: no hand-made one with flag bit 0');
  expect(answers.some((a) => a.maker === 'hand' && a.reads?.refusals?.some((r) => r.reason === 3)), 'inp.answers: no hand-made one with reason 3');

  for (const [i, a] of list('badAnswers').entries()) {
    expect(named(a.why), `inp.badAnswers ${i} has no "why"`);
    const bytes = bytesOf(a.hex);
    expect(bytes !== null && readAnswer(bytes) === null, `inp.badAnswers ${i} (${a.why}): it reads`);
  }

  const scale = list('scale');
  expect(scale.length >= 20, 'inp.scale: fewer than 20 cases');
  for (const s of scale) {
    const what = `inp.scale ${JSON.stringify(s)}`;
    const shaped = [s.pixel, s.size, s.n].every(Number.isSafeInteger) && s.size >= 1 && s.size <= 65535 && s.pixel >= 0 && s.pixel < s.size;
    expect(shaped, `${what}: not a pixel on a picture of 1 to 65,535 pixels`);
    if (!shaped) continue;
    expect(absolute(s.pixel, s.size) === s.n, `${what}: n is not ceil(pixel * 65536 / size)`);
    // Up to 32,767 both rules Windows might use give the pixel back.
    if (s.size <= 32767) expect(pixelCut(s.n, s.size) === s.pixel && pixelNearest(s.n, s.size) === s.pixel, `${what}: it doesn't come back`);
  }
  expect(scale.some((s) => s.pixel === 0) && scale.some((s) => s.size >= 1920 && s.pixel === s.size - 1), 'inp.scale: no corners');

  checkToDesktop(inp.toDesktop, expect);

  const runs = list('runs');
  expect(runs.length >= 16, 'inp.runs: fewer than 16');
  for (const [i, r] of runs.entries()) checkRun(r ?? {}, `inp.runs ${i} (${r?.why})`, expect);
}

// ---- Making ---------------------------------------------------------------

const ABOUT =
  'Shared test vectors for the RigWake Screen envelope (rws1) and pairing code. Every key here is a test key. ' +
  "Key A ('key') is the bytes 00..1f, and 'keys' are its direction keys: HKDF-SHA256 with the all-zero salt and " +
  "the info 'rws1 up' or 'rws1 down'. Every sealed and badSealed body is under key A's key for its 'way', except " +
  "where a badSealed 'why' says otherwise ('another pairing key' is key B, the bytes 1f..00). 'sealed' entries " +
  "are tagged by maker: 'js' were sealed by wake/app/screen-logic.js, 'rust' by the helper's envelope.rs (its " +
  "ignored test print_sealed_vectors). Compressed bytes differ between makers, so sealing is checked by round " +
  'trip: each side opens every entry, whoever made it. badSealed entries are made with node:crypto and ' +
  'node:zlib, with fixed nonces. Pairing vector 1 is key A with channel names made from the bytes 40..4f (u) and ' +
  '50..5f (d); vector 2 is key B with names from e0..ef and f0..ff; vector 3 is vector 1 with spaces and its ' +
  "fields in another order. 'dev' is the development pairing: public by design, and accepted only by a " +
  "development build. 'dev.bond' is the development bond, public by design too: its secret 'b', its two " +
  "channel names, and the keys made from 'b' as from a pairing's 'k'. " +
  'The SDP texts are made up, with loopback addresses and made-up fingerprints. ' +
  'wake/tools/screen-vectors.mjs checks this file (--check) and prints a new one (--make).';

const sdp = (lines) => lines.join('\r\n') + '\r\n';
const EXTMAPS = [
  'a=extmap:1 urn:ietf:params:rtp-hdrext:sdes:mid',
  'a=extmap:3 http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time',
  'a=extmap:4 http://www.ietf.org/id/draft-holmer-rmcat-transport-wide-cc-extensions-01',
];
const feedback = (pt) => ['transport-cc', 'ccm fir', 'nack', 'nack pli'].map((kind) => `a=rtcp-fb:${pt} ${kind}`);
const h264 = (pt, profile) => [
  `a=rtpmap:${pt} H264/90000`,
  ...feedback(pt),
  `a=fmtp:${pt} level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=${profile}`,
  `a=rtpmap:${pt + 1} rtx/90000`,
  `a=fmtp:${pt + 1} apt=${pt}`,
];
const PRINT_A = '00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF';
const PRINT_B = 'FF:EE:DD:CC:BB:AA:99:88:77:66:55:44:33:22:11:00:FF:EE:DD:CC:BB:AA:99:88:77:66:55:44:33:22:11:00';
const HELPER_ICE = ['a=ice-ufrag:MadeUpUfrag1', 'a=ice-pwd:MadeUpIcePasswordForTheVectors0'];
const HELPER_CANDIDATE = ['a=candidate:1 1 udp 2130706431 127.0.0.1 50000 typ host', 'a=end-of-candidates'];
const PAGE_ICE = ['a=ice-ufrag:MadeUpUfrag2', 'a=ice-pwd:AnotherMadeUpIcePasswordForTests', 'a=ice-options:trickle'];
const PAGE_CANDIDATE = 'a=candidate:1000000001 1 udp 2113937151 127.0.0.1 60000 typ host generation 0 network-cost 999';

/** An offer shaped like the helper's: one video stream, two H.264 profiles, the data channel. */
const OFFER_SDP = sdp([
  'v=0', 'o=- 1234567890123456789 2 IN IP4 0.0.0.0', 's=-', 't=0 0', 'a=group:BUNDLE 0 1',
  `a=fingerprint:sha-256 ${PRINT_A}`, 'a=ice-options:trickle', 'a=ice-lite',
  'm=video 9 UDP/TLS/RTP/SAVPF 96 97 98 99', 'c=IN IP4 0.0.0.0', 'a=rtcp:9 IN IP4 0.0.0.0', ...HELPER_ICE,
  'a=setup:actpass', 'a=mid:0', ...EXTMAPS, 'a=sendonly', 'a=msid:screen video0', 'a=rtcp-mux', 'a=rtcp-rsize',
  ...h264(96, '640c1f'), ...h264(98, '42e01f'),
  'a=ssrc-group:FID 1111111111 2222222222', 'a=ssrc:1111111111 cname:madeUpCname', 'a=ssrc:2222222222 cname:madeUpCname',
  ...HELPER_CANDIDATE,
  'm=application 9 UDP/DTLS/SCTP webrtc-datachannel', 'c=IN IP4 0.0.0.0', ...HELPER_ICE, 'a=setup:actpass', 'a=mid:1',
  'a=sctp-port:5000', 'a=max-message-size:262144', ...HELPER_CANDIDATE,
]);

/** An answer shaped like Chrome's: High picked, receive only, its one loopback candidate. */
const ANSWER_SDP = sdp([
  'v=0', 'o=- 9876543210987654321 2 IN IP4 127.0.0.1', 's=-', 't=0 0', 'a=group:BUNDLE 0 1', 'a=extmap-allow-mixed',
  'a=msid-semantic: WMS',
  'm=video 9 UDP/TLS/RTP/SAVPF 96 97', 'c=IN IP4 0.0.0.0', 'a=rtcp:9 IN IP4 0.0.0.0', PAGE_CANDIDATE, ...PAGE_ICE,
  `a=fingerprint:sha-256 ${PRINT_B}`, 'a=setup:active', 'a=mid:0', ...EXTMAPS, 'a=recvonly', 'a=rtcp-mux', 'a=rtcp-rsize',
  'a=rtcp-fb:96 goog-remb', ...h264(96, '640c1f'),
  'm=application 9 UDP/DTLS/SCTP webrtc-datachannel', 'c=IN IP4 0.0.0.0', PAGE_CANDIDATE, ...PAGE_ICE,
  `a=fingerprint:sha-256 ${PRINT_B}`, 'a=setup:active', 'a=mid:1', 'a=sctp-port:5000', 'a=max-message-size:262144',
]);

const SID_A = '0123456789abcdef';
const SID_B = '89abcdef01234567';
const T0 = 1_765_000_000;

/** The plain texts screen-logic.js seals for the "js" entries. */
const PLAINS = [
  { way: 'up', plain: JSON.stringify({ y: 'start', sid: SID_A, t: T0 }) },
  { way: 'down', plain: JSON.stringify({ y: 'offer', sid: SID_A, t: T0 + 1, sdp: OFFER_SDP }) },
  { way: 'up', plain: JSON.stringify({ y: 'answer', sid: SID_A, t: T0 + 2, sdp: ANSWER_SDP }) },
  { way: 'down', plain: JSON.stringify({ y: 'no', sid: SID_B, t: T0 + 60, r: 'no_encoder' }) },
  { way: 'down', plain: JSON.stringify({ y: 'no', sid: SID_B, t: T0 + 61, r: 'error' }) },
  // Not messages: UTF-8 of two, three and four bytes, and nothing at all.
  { way: 'up', plain: '{"y":"note","text":"Gr\u{fc}\u{df}e, \u{753b}\u{9762} \u{2713} \u{1f5a5}"}' },
  { way: 'down', plain: '' },
];

function makePairing() {
  const good = [
    { k: KEY_A, u: channel(0x40), d: channel(0x50) },
    { k: KEY_B, u: channel(0xe0), d: channel(0xf0) },
  ].map(({ k, u, d }) => ({ code: codeOf(pairingJson(k, u, d)), k: hex(k), u, d }));
  const first = good[0];
  const reordered = `{ "d": "${first.d}", "u": "${first.u}", "k": "${b64(KEY_A)}", "v": 1 }`;
  return [...good, { ...first, code: codeOf(reordered) }];
}

function makeBadPairing() {
  const p = { v: 1, k: b64(KEY_A), u: channel(0x40), d: channel(0x50) };
  const fields = (over) => JSON.stringify({ ...p, ...over });
  const good = codeOf(fields());
  const payload = good.slice(PREFIX.length);
  const padded = Buffer.from(fields()).toString('base64').replace(/\+/g, '-').replace(/\//g, '_');
  const notUtf8 = Buffer.from(fields({ u: 'rws-' + 'x'.repeat(22) }));
  notUtf8[notUtf8.indexOf('xxxx')] = 0xff;
  const bad = (why, code) => ({ why, code });
  return [
    bad("the wake app's prefix", 'rigwake:' + payload),
    bad('no prefix', payload),
    bad('the prefix in capitals', 'RIGWAKE-SCREEN:' + payload),
    bad('a space before', ' ' + good),
    bad('a trailing newline', good + '\n'),
    bad('nothing after the prefix', PREFIX),
    bad('not base64url', PREFIX + '***'),
    bad('padding', PREFIX + (padded.endsWith('=') ? padded : padded + '=')),
    bad('one character over a whole group', PREFIX + payload.slice(0, Math.floor((payload.length - 1) / 4) * 4 + 1)),
    bad('not UTF-8', PREFIX + b64(notUtf8)),
    bad('not JSON', codeOf('not json')),
    bad('a JSON list', codeOf('[1,2,3,4]')),
    bad('JSON null', codeOf('null')),
    bad('v is 2', codeOf(fields({ v: 2 }))),
    bad('v is a string', codeOf(fields({ v: '1' }))),
    bad('v is true', codeOf(fields({ v: true }))),
    bad('the key is 31 bytes', codeOf(fields({ k: b64(KEY_A.subarray(0, 31)) }))),
    bad('the key is 33 bytes', codeOf(fields({ k: b64(Buffer.concat([KEY_A, Buffer.from([0x20])])) }))),
    bad('the key has padding', codeOf(fields({ k: b64(KEY_A) + '=' }))),
    bad('the key in the standard alphabet', codeOf(fields({ k: Buffer.alloc(32, 0xfb).toString('base64').replace(/=+$/, '') }))),
    bad('the key is a number', codeOf(fields({ k: 12 }))),
    bad('u is too short', codeOf(fields({ u: 'rws-short' }))),
    bad('u is too long', codeOf(fields({ u: p.u + 'A' }))),
    bad("u has the wake channel's prefix", codeOf(fields({ u: 'rw-' + p.u.slice(4) }))),
    bad('d has a dot', codeOf(fields({ d: p.d.slice(0, -1) + '.' }))),
    bad('u is a list', codeOf(fields({ u: [p.u] }))),
    bad('u and d are the same', codeOf(fields({ d: p.u }))),
    bad('an extra field', codeOf(fields({ x: 1 }))),
    bad('d is missing', codeOf(JSON.stringify({ v: 1, k: p.k, u: p.u }))),
  ];
}

/** Seals with node:crypto, every part chosen by the caller. Only the bad entries are made so. */
function sealNode({ key, ad, nonce, packed, tagLength = 16 }) {
  const cipher = createCipheriv('aes-256-gcm', key, nonce, { authTagLength: tagLength });
  cipher.setAAD(Buffer.from(ad, 'ascii'));
  const ciphertext = Buffer.concat([cipher.update(packed), cipher.final()]);
  return Buffer.concat([ciphertext, cipher.getAuthTag()]);
}

function makeBadSealed() {
  const keys = { up: directionKey(KEY_A, 'up'), down: directionKey(KEY_A, 'down') };
  const start = JSON.stringify({ y: 'start', sid: SID_A, t: T0 });
  const packed = deflateRawSync(Buffer.from(start));
  // Fixed nonces, one per entry, so --make gives the same bad entries every time. The bytes
  // fb ff bf put '-' and '_' into the nonce's text.
  let count = 0;
  const nonce = (length = 12) => {
    count += 1;
    return Buffer.from(Array.from({ length }, (_, i) => (i === length - 1 ? count : [0xfb, 0xff, 0xbf][i % 3])));
  };
  const make = (over = {}) => {
    const n = over.nonce ?? nonce();
    return { nonce: n, sealed: sealNode({ key: keys.up, ad: AD.up, nonce: n, packed, ...over }) };
  };
  const text = (n, sealed) => `rws1.${b64(n)}.${b64(sealed)}`;
  const body = (over) => {
    const made = make(over);
    return text(made.nonce, made.sealed);
  };
  const flip = (bytes, at) => {
    const copy = Buffer.from(bytes);
    copy[(at + copy.length) % copy.length] ^= 1;
    return copy;
  };
  const sure = (ok, what) => {
    if (!ok) throw new Error(`making the bad entries: ${what}`);
  };
  const good = make();
  sure(openNode(keys.up, 'up', text(good.nonce, good.sealed)) === start, 'the base entry should open');

  // Padding needs a sealed part whose length isn't a multiple of 3: add spaces to the plain text.
  let spaced = packed;
  for (let extra = 1; (spaced.length + 16) % 3 === 0; extra++) spaced = deflateRawSync(Buffer.from(start + ' '.repeat(extra)));
  const forPadding = make({ packed: spaced });
  const padded = `rws1.${b64(forPadding.nonce)}.${forPadding.sealed.toString('base64').replace(/\+/g, '-').replace(/\//g, '_')}`;
  sure(padded.endsWith('=') && openNode(keys.up, 'up', padded.replace(/=+$/, '')) !== null, 'padding is the only fault');
  const standard = body().replace(/^rws1\.([^.]*)/, (_, n) => `rws1.${n.replace(/-/g, '+').replace(/_/g, '/')}`);
  const urlAlphabet = standard.replace(/\+/g, '-').replace(/\//g, '_');
  sure(/[+/]/.test(standard) && openNode(keys.up, 'up', urlAlphabet) !== null, 'the alphabet is the only fault');

  const surrogate = Buffer.from([0x22, 0xed, 0xa0, 0x80, 0x22]); // a JSON string holding U+D800, written as UTF-8
  const bad = (why, way, text) => ({ why, way, body: text });
  return [
    bad('sealed for up, opened as down', 'down', body()),
    bad("the other way's key", 'down', body({ ad: AD.down })),
    bad("the other way's additional data", 'down', body({ key: keys.down, ad: AD.up })),
    bad('another pairing key', 'up', body({ key: directionKey(KEY_B, 'up') })),
    bad('tag changed', 'up', text(good.nonce, flip(good.sealed, -1))),
    bad('ciphertext changed', 'up', text(good.nonce, flip(good.sealed, 0))),
    bad('nonce changed', 'up', text(flip(good.nonce, 0), good.sealed)),
    bad('a 12-byte tag', 'up', body({ tagLength: 12 })),
    bad('shorter than a tag', 'up', text(good.nonce, good.sealed.subarray(good.sealed.length - 15))),
    bad('nothing after the nonce', 'up', `rws1.${b64(good.nonce)}.`),
    bad('nonce 11 bytes', 'up', body({ nonce: nonce(11) })),
    bad('nonce 13 bytes', 'up', body({ nonce: nonce(13) })),
    bad('not rws1', 'up', 'rws2' + body().slice(4)),
    bad('rws1 in capitals', 'up', 'RWS1' + body().slice(4)),
    bad('padding', 'up', padded),
    bad('the standard base64 alphabet', 'up', standard),
    bad('a part missing', 'up', `rws1.${b64(good.sealed)}`),
    bad('an extra part', 'up', `${text(good.nonce, good.sealed)}.AAAA`),
    bad('a trailing newline', 'up', `${text(good.nonce, good.sealed)}\n`),
    bad('empty', 'up', ''),
    bad('inflates past 32 KB', 'up', body({ packed: deflateRawSync(Buffer.alloc(MAX_PLAIN + 1, 'a')) })),
    bad('inflates far past 32 KB', 'up', body({ packed: deflateRawSync(Buffer.alloc(1 << 20, 'a')) })),
    bad('authentic, but not DEFLATE', 'up', body({ packed: Buffer.from([0xff, 0xff, 0xff]) })),
    bad('authentic, but empty', 'up', body({ packed: Buffer.alloc(0) })),
    bad('authentic, but the DEFLATE is cut short', 'up', body({ packed: packed.subarray(0, packed.length - 1) })),
    bad('authentic, but a zlib wrapper, not raw DEFLATE', 'up', body({ packed: deflateSync(Buffer.from(start)) })),
    bad('authentic, but not UTF-8', 'up', body({ packed: deflateRawSync(Buffer.from([0x7b, 0xff, 0x7d])) })),
    bad('authentic, but a surrogate written as UTF-8', 'up', body({ packed: deflateRawSync(surrogate) })),
  ];
}

const FRESH = [
  [T0, T0, true],
  [T0, T0 + 60, true],
  [T0, T0 + 61, false],
  [T0 + 60, T0, true],
  [T0 + 61, T0, false],
  [0, 0, true],
  [0, 60, true],
  [0, 61, false],
  [61, 0, false],
  [Number.MAX_SAFE_INTEGER, Number.MAX_SAFE_INTEGER - 60, true],
  [Number.MAX_SAFE_INTEGER - 61, Number.MAX_SAFE_INTEGER, false],
].map(([t, now, fresh]) => ({ t, now, fresh }));

const INP_ABOUT =
  "Stage 2's input channel, inp (docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md, 'The input " +
  "channel' and 'Coordinates'). Little-endian. 'keys' is the key table: the W3C code name, the wire code (the scan " +
  "code of set 1, plus 0x80 for an extended key), the scan code, and whether the key is extended. 'packets' are the " +
  "phone's packets, each read against a picture of 'w' by 'h' with its own epoch as the current one: 'reads' holds " +
  "every field as the wire has it ('pos' is flag bit 0, 'buttons' the held-button bits; event kinds by name, btn 1, " +
  "key 2, chr 3, whl 4, txt 5, rel 6; event numbers run from next - n to next - 1). 'badPackets' are refused by the " +
  "helper's reader, read the same way; 'fault' is the first fault its reader finds: frame, header, place, keys, " +
  "events or length. 'answers' are the helper's answers, with what the page reads from them: 'helper' ones are the " +
  "bytes the helper's writer makes from 'reads'; 'hand' ones are made by hand, as the helper never sends them, to " +
  "show that the page ignores the free flag bits and the zero bytes and keeps reason 3 as any other refusal. " +
  "'badAnswers' are refused by the page's reader. 'scale' is a desktop pixel on Windows' absolute scale: n = " +
  "ceil(pixel * 65536 / size), kept at or below 65535. 'toDesktop' holds 'points': a view of 'view' CSS px with " +
  "a picture of 'picture' pixels fitted whole and centred, zoomed and panned by 't' (the CSS transform's scale and " +
  "translation), a 'point' of the view, the 'pixel' under it as the wire has it (floored, then kept on the " +
  "picture), whether the point is 'inside' the picture, and the pixel on Windows' scale ('n'); and 'fast': a " +
  "fast packet's signed pointer 'place', the 'aim' it becomes (kept on the desktop), and the aim's 'n'. Worked " +
  "out in exact fractions. Floating point gives each point's pixel too: exactly, or at least 1/1000 of a pixel " +
  "from an edge. " +
  "'runs' are whole scripts for the helper's gate with its " +
  "recorder: a grant's start ('begin'), then steps at times in ms from a clock that starts at 0 (a 'packet' in hex, " +
  "a 'tick', what the 'checks' find at the place and at the keyboard, a 'suspend' or an 'end' with its trigger), " +
  "each with what it must give: 'gives' for a packet or a tick, the sink's 'calls' in order (places on Windows' " +
  "scale), and the 'answer' in hex or null. An answer's t is its time in ms times 90, and proc is 0. A run's " +
  "'stop' raises the stopped mark, to the value 'mark', from the first read after the sink's 'afterCalls'-th " +
  "call. The good packets were made by the page's buildInp, the bad ones by this tool, and the outputs were worked " +
  "out from the design's rules. The design's four worked examples are among the packets and answers. Every size, " +
  'place and text here is made up. Made by wake/tools/screen-vectors.mjs.';

/** The picture the packets are read against, unless an entry says otherwise. */
const W = 1920;
const H = 1080;
const btn = (button, action, x, y) => ({ kind: 'btn', button, action, x, y });
const key = (code, action, count = 1) => ({ kind: 'key', code, action, count });
const chr = (unit) => ({ kind: 'chr', unit });
const whl = (dx, dy, x, y) => ({ kind: 'whl', dx, dy, x, y });
const txt = (text) => ({ kind: 'txt', text });
const rel = () => ({ kind: 'rel' });
/** Text as raw bytes, with a length that may lie: bad entries only. */
const rawTxt = (bytes, len) => ({ kind: 'txt', raw: Buffer.from(bytes), len });
/** A packet's reads: epoch 1, packet 1, nothing held, no place and no events, unless `over` says. */
const packet = (over = {}) => ({
  epoch: 1, pkt: 1, next: (over.events?.length ?? 0) + 1, x: 0, y: 0, pos: false, buttons: 0, keys: [], events: [], ...over,
});
/** The design's worked example 1: a tap at (960, 540). */
const TAP = packet({ pkt: 7, next: 3, x: 960, y: 540, pos: true, events: [btn(0, 1, 960, 540), btn(0, 0, 960, 540)] });
/** 1,000 bytes: 8 texts of 120 bytes and an Enter tap. */
const THOUSAND = packet({ pkt: 16, events: [...Array(8).fill(txt('a'.repeat(INP_TEXT))), key(0x1c, 2)] });

/** Stops --make when a made entry isn't what it says. */
const sure = (ok, what) => {
  if (!ok) throw new Error(`making the inp entries: ${what}`);
};

function makeInpPackets() {
  const good = (why, reads, w = W, h = H) => {
    const hex = writePacket(reads).toString('hex');
    sure(isDeepStrictEqual(readPacket(Buffer.from(hex, 'hex'), reads.epoch, w, h).reads, reads), `"${why}" should read back`);
    return { why, w, h, hex, reads };
  };
  const sixteenTimes = Array.from({ length: 16 }, () => [btn(0, 1, 1, 2), btn(0, 0, 1, 2), chr(0x61), whl(0, -120, 1, 2)]).flat();
  const made = [
    good('worked example 1: a tap at (960, 540)', TAP),
    good(
      'worked example 2: a heartbeat in the middle of a drag, with Shift locked',
      packet({ epoch: 3, pkt: 257, next: 13, x: 1919, y: 1079, pos: true, buttons: 1, keys: [0x2a] }),
    ),
    good(
      'worked example 3: the Paste chip, then "n\u{e9}" typed before an answer came',
      packet({ epoch: 3, pkt: 300, next: 17, x: 100, y: 200, pos: true, events: [key(0x1d, 1), chr(0x76), key(0x1d, 0), txt('n\u{e9}')] }),
    ),
    good('the smallest packet: no place, nothing held, no events', packet()),
    good('a move only, to the top left pixel', packet({ pkt: 2, pos: true })),
    good(
      'the secondary and middle buttons, each down and up, at two corners',
      packet({ pkt: 3, x: 1919, y: 0, pos: true, events: [btn(1, 1, 0, 1079), btn(1, 0, 0, 1079), btn(2, 1, 1919, 0), btn(2, 0, 1919, 0)] }),
    ),
    good('all three buttons held', packet({ pkt: 4, x: 5, y: 6, pos: true, buttons: 7, events: [btn(0, 1, 5, 6), btn(1, 1, 5, 6), btn(2, 1, 5, 6)] })),
    good('a tap of each of the 32 named keys', packet({ pkt: 5, events: KEY_TABLE.map((k) => key(k.code, 2)) })),
    good('a tap of 32, the most, then a tap of 1', packet({ pkt: 6, events: [key(0x0e, 2, INP_TAPS), key(0x0f, 2, 1)] })),
    good('all four modifiers pressed and held', packet({ pkt: 7, keys: MODIFIERS, events: MODIFIERS.map((code) => key(code, 1)) })),
    good(
      'the four modifiers let go, newest first, then a release all',
      packet({ pkt: 8, next: 9, events: [...[...MODIFIERS].reverse().map((code) => key(code, 0)), rel()] }),
    ),
    good('character keys at the edges of what is allowed', packet({ pkt: 9, events: [0x20, 0x7e, 0xa0, 0xd7ff, 0xe000, 0xffff].map((u) => chr(u)) })),
    good(
      'the wheel at its limits both ways, and one fine step',
      packet({ pkt: 10, events: [whl(-1200, 1200, 0, 0), whl(1200, -1200, 1919, 1079), whl(0, 120, 960, 540), whl(-1, 0, 5, 5)] }),
    ),
    good(
      'text of 1, 2, 3 and 4 bytes a character',
      packet({ pkt: 11, events: [txt('a'), txt('\u{e9}'), txt('\u{753b}'), txt('\u{1f5a5}'), txt('a\u{e9}\u{753b}\u{1f5a5}')] }),
    ),
    good('text of 120 bytes, the most in one event', packet({ pkt: 12, events: [txt('\u{753b}'.repeat(40))] })),
    good('text of a space, a tilde and an inverted exclamation mark, next to the control ranges', packet({ pkt: 13, events: [txt(' ~\u{a1}')] })),
    good('a release all alone, with the pointer in place', packet({ pkt: 14, x: 960, y: 540, pos: true, events: [rel()] })),
    good('64 events, the most', packet({ pkt: 15, x: 1, y: 2, pos: true, events: sixteenTimes })),
    good('exactly 1,000 bytes', THOUSAND),
    good(
      'the largest numbers, on a picture of 7680 by 4320',
      packet({ epoch: 0xffff, pkt: 0xffffffff, next: 0xffffffff, x: 7679, y: 4319, pos: true, buttons: 1, events: [btn(0, 1, 7679, 4319)] }),
      7680,
      4320,
    ),
  ];
  for (const n of [1, 2, 3]) sure(made[n - 1].hex === workedHex(n), `worked example ${n} should be the design's bytes`);
  sure(made.find((p) => p.why === 'exactly 1,000 bytes').hex.length === 2 * INP_MOST, 'the 1,000-byte packet');
  return made;
}

function makeBadInpPackets() {
  const set = (bytes, at, value) => {
    const copy = Buffer.from(bytes);
    copy[at] = value;
    return copy;
  };
  const tap = writePacket(TAP);
  const smallest = writePacket(packet());
  const one = (event) => writePacket(packet({ events: [event] }));
  const bad = (why, fault, bytes, w = W, h = H) => {
    const read = readPacket(bytes, bytes.length >= 4 ? bytes.readUInt16LE(2) : 1, w, h);
    sure(read.fault === fault, `"${why}" should be a ${fault} fault, not ${read.fault ?? 'good'}`);
    return { why, fault, w, h, hex: Buffer.from(bytes).toString('hex') };
  };
  return [
    bad("a fast pointer packet's type, 1", 'frame', set(tap, 0, 1)),
    bad("the answer's type, 3", 'frame', set(tap, 0, 3)),
    bad('version 0', 'frame', set(tap, 1, 0)),
    bad('version 2', 'frame', set(tap, 1, 2)),
    bad('nothing at all', 'frame', Buffer.alloc(0)),
    bad('19 bytes, one short of the fixed part', 'frame', smallest.subarray(0, 19)),
    bad('1,001 bytes, one past the most', 'frame', Buffer.concat([writePacket(THOUSAND), Buffer.from([6])])),
    bad('packet number 0', 'header', writePacket(packet({ pkt: 0 }))),
    bad('button bit 3', 'header', writePacket(packet({ buttons: 0x08 }))),
    bad('button bit 7', 'header', writePacket(packet({ buttons: 0x80 }))),
    bad('flag bit 1', 'header', set(smallest, 17, 0x02)),
    bad('flag bit 7, with pos', 'header', set(tap, 17, 0x81)),
    bad('next equal to n', 'header', writePacket({ ...TAP, next: 2 })),
    bad('next 0', 'header', writePacket(packet({ next: 0 }))),
    bad('x equal to w', 'place', writePacket(packet({ x: 1920, pos: true }))),
    bad('y equal to h', 'place', writePacket(packet({ y: 1080, pos: true }))),
    bad('the largest place', 'place', writePacket(packet({ x: 0xffff, y: 0xffff, pos: true }))),
    bad('a place without pos', 'place', writePacket(packet({ x: 5 }))),
    bad('a place on a picture of 0 by 0', 'place', tap, 0, 0),
    bad('a click past the right edge', 'place', one(btn(0, 1, 1920, 0))),
    bad('a wheel step below the bottom', 'place', one(whl(0, 120, 0, 1080))),
    bad('9 held keys', 'keys', writePacket(packet({ keys: [0x01, 0x0e, 0x0f, 0x1c, 0x1d, 0x2a, 0x38, 0x39, 0xdb] }))),
    bad('held keys out of order', 'keys', writePacket(packet({ keys: [0x2a, 0x1d] }))),
    bad('a held key twice', 'keys', writePacket(packet({ keys: [0x1d, 0x1d] }))),
    bad('a held key not in the table', 'keys', writePacket(packet({ keys: [0x02] }))),
    bad('a held key in the table that is not a modifier: Backspace', 'keys', writePacket(packet({ keys: [0x0e] }))),
    bad('a held right Ctrl, which is not in the table', 'keys', writePacket(packet({ keys: [0x9d] }))),
    bad('65 events', 'events', writePacket(packet({ events: Array(65).fill(rel()) }))),
    bad('kind 0', 'events', one({ kind: 0 })),
    bad('kind 7', 'events', one({ kind: 7 })),
    bad('button 3', 'events', one(btn(3, 1, 0, 0))),
    bad('a button action of 2', 'events', one(btn(0, 2, 0, 0))),
    bad('a key down of Backspace', 'events', one(key(0x0e, 1))),
    bad('a key up of Backspace', 'events', one(key(0x0e, 0))),
    bad('a key tap of a code not in the table', 'events', one(key(0x02, 2))),
    bad('a key tap of the power key, E0 5E', 'events', one(key(0xde, 2))),
    bad('a key action of 3', 'events', one(key(0x1d, 3))),
    bad('a tap of 0', 'events', one(key(0x1c, 2, 0))),
    bad('a tap of 33', 'events', one(key(0x1c, 2, 33))),
    bad('a key down with a count of 2', 'events', one(key(0x1d, 1, 2))),
    bad('a key up with a count of 0', 'events', one(key(0x1d, 0, 0))),
    bad('a character key that is a high surrogate', 'events', one(chr(0xd800))),
    bad('a character key that is a low surrogate', 'events', one(chr(0xdfff))),
    bad('a character key below U+0020, a carriage return', 'events', one(chr(0x0d))),
    bad('a character key U+007F', 'events', one(chr(0x7f))),
    bad('a character key U+009F', 'events', one(chr(0x9f))),
    bad('a wheel step of 0 and 0', 'events', one(whl(0, 0, 0, 0))),
    bad('a wheel step of 1,201 up', 'events', one(whl(0, 1201, 0, 0))),
    bad('a wheel step of 1,201 left', 'events', one(whl(-1201, 0, 0, 0))),
    bad('text of 0 bytes', 'events', one(txt(''))),
    bad('text of 121 bytes', 'events', one(txt('a'.repeat(INP_TEXT + 1)))),
    bad('text that is not UTF-8', 'events', one(rawTxt([0x61, 0xff]))),
    bad('over-long UTF-8: a slash in two bytes', 'events', one(rawTxt([0xc0, 0xaf]))),
    bad('a surrogate written as UTF-8', 'events', one(rawTxt([0xed, 0xa0, 0x80]))),
    bad('text that ends inside a character', 'events', one(rawTxt([0x61, 0xc3]))),
    bad('text with a tab', 'events', one(txt('a\tb'))),
    bad('text with a line feed', 'events', one(txt('a\nb'))),
    bad('text with U+007F', 'events', one(txt('a\u{7f}'))),
    bad('text with U+0085, from the second control range', 'events', one(txt('a\u{85}'))),
    bad('fewer events than n says', 'length', set(writePacket({ ...TAP, next: 4 }), 19, 3)),
    bad('a byte left over', 'length', Buffer.concat([tap, Buffer.from([0])])),
    bad('a click cut short', 'length', tap.subarray(0, tap.length - 1)),
    bad('text cut short by the end of the packet', 'length', one(rawTxt([0x61, 0x62, 0x63], 5))),
    bad('held keys past the end', 'length', set(smallest, 18, 4)),
  ];
}

/** An answer's reads: epoch 1, answer 1, nothing handled or held, unless `over` says. */
const answer = (over = {}) => ({
  epoch: 1, ans: 1, pkt: 0, done: 0, t: 0, proc: 0, buttons: 0, stuck: false, blocked: false, keys: [], refusals: [], ...over,
});
const refused = (event, reason) => ({ event, reason });
/** The design's worked example 4: the answer to example 1, when the tap was on an admin window. */
const ADMIN_TAP = answer({ ans: 7, pkt: 7, done: 2, t: 123456, proc: 18, blocked: true, refusals: [refused(1, 4)] });

function makeInpAnswers() {
  const helper = (why, reads) => ({ why, maker: 'helper', hex: writeAnswer(reads).toString('hex'), reads });
  const hand = (why, bytes, reads) => {
    sure(isDeepStrictEqual(readAnswer(bytes), reads), `"${why}" should read as its reads`);
    return { why, maker: 'hand', hex: bytes.toString('hex'), reads };
  };
  const set = (bytes, changes) => {
    const copy = Buffer.from(bytes);
    for (const [at, value] of changes) copy[at] = value;
    return copy;
  };
  const plain = answer({ ans: 3, pkt: 3, done: 3 });
  const three = answer({ ans: 2, pkt: 2, done: 5, refusals: [refused(5, 3)] });
  const made = [
    helper('worked example 4: the answer to example 1, the tap on an admin window', ADMIN_TAP),
    helper('the first answer of an epoch, before any packet', answer()),
    helper(
      'a drag with Shift: the primary button and Left Shift held, a release owed, the handling slow',
      answer({ epoch: 3, ans: 300, pkt: 257, done: 12, t: 4000000000, proc: 0xffff, buttons: 1, stuck: true, keys: [0x2a] }),
    ),
    helper(
      'eight refusals, the most, each of another reason',
      answer({ ans: 9, pkt: 9, done: 16, t: 90000, proc: 250, refusals: [1, 2, 4, 5, 6, 7, 8, 9].map((reason, i) => refused(9 + i, reason)) }),
    ),
    helper(
      'the other four reasons',
      answer({ ans: 10, pkt: 10, done: 20, t: 180000, proc: 3, refusals: [10, 11, 12, 13].map((reason, i) => refused(17 + i, reason)) }),
    ),
    helper(
      'the largest numbers, everything held, stuck and blocked',
      answer({
        epoch: 0xffff, ans: 0xffffffff, pkt: 0xffffffff, done: 0xffffffff, t: 0xffffffff, proc: 0xffff, buttons: 7, stuck: true,
        blocked: true, keys: MODIFIERS, refusals: [refused(0xffffffff, 13)],
      }),
    ),
    hand('flag bit 0 set: reserved, and ignored', set(writeAnswer(ADMIN_TAP), [[23, 0x05]]), ADMIN_TAP),
    hand('flag bits 0 and 3 to 7 and the two zero bytes set: all ignored', set(writeAnswer(plain), [[23, 0xf9], [26, 0xff], [27, 0xff]]), plain),
    hand('a refusal of reason 3: reserved, and read as any other refusal', writeAnswer(three), three),
  ];
  sure(made[0].hex === workedHex(4), "worked example 4 should be the design's bytes");
  return made;
}

function makeBadInpAnswers() {
  const base = writeAnswer(answer({ ans: 4, pkt: 4, done: 6, buttons: 1, keys: [0x1d], refusals: [refused(6, 2)] }));
  const set = (bytes, at, value) => {
    const copy = Buffer.from(bytes);
    copy[at] = value;
    return copy;
  };
  const bad = (why, bytes) => {
    sure(readAnswer(bytes) === null, `"${why}" should be refused`);
    return { why, hex: Buffer.from(bytes).toString('hex') };
  };
  return [
    bad("type 2, a phone's packet", set(base, 0, 2)),
    bad('version 2', set(base, 1, 2)),
    bad('nothing at all', Buffer.alloc(0)),
    bad('27 bytes', writeAnswer(answer()).subarray(0, 27)),
    bad('kn 9', writeAnswer(answer({ keys: [0x01, 0x0e, 0x0f, 0x1c, 0x1d, 0x2a, 0x38, 0x39, 0xdb] }))),
    bad('rn 9', writeAnswer(answer({ refusals: Array.from({ length: 9 }, (_, i) => refused(i + 1, 2)) }))),
    bad('a byte too many for its kn and rn', Buffer.concat([base, Buffer.from([0])])),
    bad('a byte too few for its kn and rn', base.subarray(0, base.length - 1)),
  ];
}

/** Corners and spot values: the first pixels, the middle one and the last, on sizes from 1 to 32,767. */
function makeScale() {
  const sizes = [1, 2, 640, 1080, 1366, 1920, 2160, 3840, 7680, 32767];
  return sizes.flatMap((size) =>
    [...new Set([0, 1, Math.floor(size / 2), size - 1])].filter((pixel) => pixel < size).map((pixel) => ({ pixel, size, n: absolute(pixel, size) })),
  );
}

/** Made-up views, in CSS px. */
const UPRIGHT = { w: 401, h: 869 };
const LYING = { w: 869, h: 401 };
const SQUARE = { w: 640, h: 640 };
/** A view whose numbers make every step exact: 1,920 x 1,080 fits it 480 x 270, a quarter. */
const QUARTER = { w: 480, h: 900 };

/**
 * A zoom and pan the page may show, as 1/64 px: z, and the pan at `along` of its room on each
 * side, from 0 (the picture's far edge on the view's far edge) to 1 (its near edge on the near
 * edge). A side with no room is centred.
 */
function panAt(view, picture, z, along) {
  const box = fitExact(view, picture);
  const side = (viewSize, start, size, at) => {
    const zoomed = times(size, exactOf(z));
    const room = fr(BigInt(viewSize));
    if (!lessThan(room, zoomed)) return to64(minus(over(minus(room, zoomed), fr(2n)), start));
    const least = minus(minus(room, zoomed), start);
    return to64(plus(least, times(exactOf(at), minus(fr(0n), plus(least, start)))));
  };
  return { z, x: side(view.w, box.x, box.w, along[0]), y: side(view.h, box.y, box.h, along[1]) };
}

/** Where the middle of a pixel is seen in the view, as 1/64 px. */
function middleSeen(pixel, t, view, picture) {
  const box = fitExact(view, picture);
  const seen = (p, start, offset, boxSize, size) =>
    to64(plus(plus(start, exactOf(offset)), times(over(times(fr(BigInt(2 * p + 1), 2n), boxSize), fr(BigInt(size))), exactOf(t.z))));
  return { x: seen(pixel.x, box.x, t.x, box.w, picture.w), y: seen(pixel.y, box.y, t.y, box.h, picture.h) };
}

/** A point case, its pixel, inside and n worked out exactly. Throws if floating point could disagree. */
function pointCase(why, view, picture, t, point) {
  const c = { why, view, picture, t, point };
  const got = desktopExact(c);
  if (!got.sure) throw new Error(`inp.toDesktop: ${why}: too near a pixel's edge`);
  return { ...c, pixel: got.pixel, inside: got.inside, n: { x: absolute(got.pixel.x, picture.w), y: absolute(got.pixel.y, picture.h) } };
}

/** A pixel's middle as the page shows it, zoomed and panned. */
const pixelCase = (why, view, picture, z, along, pixel) => {
  const t = panAt(view, picture, z, along);
  return pointCase(why, view, picture, t, middleSeen(pixel, t, view, picture));
};

/** The middle of the pixel the page shows under a point of the view. */
const underCase = (why, view, picture, z, along, under) => {
  const t = panAt(view, picture, z, along);
  const { pixel } = desktopExact({ view, picture, t, point: under });
  return pointCase(why, view, picture, t, middleSeen(pixel, t, view, picture));
};

const FULL_HD = { w: 1920, h: 1080 };
const EIGHT_K = { w: 7680, h: 4320 };

function makeToDesktop() {
  const flat = { z: 1, x: 0, y: 0 };
  const points = [
    pixelCase('the first pixel at 1x, upright', UPRIGHT, FULL_HD, 1, [0, 0], { x: 0, y: 0 }),
    pixelCase('the last pixel at 1x, upright', UPRIGHT, FULL_HD, 1, [0, 0], { x: 1919, y: 1079 }),
    pixelCase('the middle pixel at 1x, lying', LYING, FULL_HD, 1, [0, 0], { x: 960, y: 540 }),
    pixelCase('the last pixel of 7680 x 4320 at 1x, lying', LYING, EIGHT_K, 1, [0, 0], { x: 7679, y: 4319 }),
    pixelCase('the first pixel of 640 x 480 at 1x, lying, with bars at the sides', LYING, { w: 640, h: 480 }, 1, [0, 0], { x: 0, y: 0 }),
    pixelCase('the last pixel at 2x, panned to the far corner, upright', UPRIGHT, { w: 2560, h: 1440 }, 2, [0, 0], { x: 2559, y: 1439 }),
    pixelCase('a pixel at 4x, panned to the near corner, lying', LYING, { w: 3840, h: 2160 }, 4, [1, 1], { x: 10, y: 7 }),
    underCase('a pixel at 2.5x, panned part way, upright', UPRIGHT, { w: 3440, h: 1440 }, 2.5, [0.3, 0.5], { x: 123, y: 456 }),
    underCase('a pixel at 3.75x, panned part way, lying', LYING, { w: 1366, h: 768 }, 3.75, [0.7, 0.2], { x: 600, y: 150 }),
    pixelCase('a desktop taller than wide at 1.5x, lying', LYING, { w: 1080, h: 1920 }, 1.5, [0.5, 0.5], { x: 540, y: 960 }),
    pixelCase('a pixel at 1.25x in a square view', SQUARE, { w: 2560, h: 1440 }, 1.25, [0.5, 0.5], { x: 1280, y: 720 }),
    pixelCase('the last pixel of 7680 x 4320 at 4x, panned to the far corner, lying', LYING, EIGHT_K, 4, [0, 0], { x: 7679, y: 4319 }),
    pixelCase('the last pixel of a small picture scaled up, 640 x 480 at 4x, upright', UPRIGHT, { w: 640, h: 480 }, 4, [0, 0], { x: 639, y: 479 }),
    pointCase('on the line between two pixels: the one right of it and below it', QUARTER, FULL_HD, flat, { x: 240, y: 450 }),
    pointCase("on the picture's left and top edges: the first pixel, on the picture", QUARTER, FULL_HD, flat, { x: 0, y: 315 }),
    pointCase("on the picture's right edge: past the last pixel, off the picture", QUARTER, FULL_HD, flat, { x: 480, y: 450 }),
    pointCase('in the bar above the picture, upright', UPRIGHT, FULL_HD, flat, { x: 200.5, y: 10 }),
    pointCase('in the bar below the picture, upright', UPRIGHT, FULL_HD, flat, { x: 200.5, y: 860 }),
    pointCase('in the bar left of a 4:3 picture, lying', LYING, { w: 1024, h: 768 }, flat, { x: 20, y: 200 }),
    pointCase('in the bar right of a 4:3 picture, lying', LYING, { w: 1024, h: 768 }, flat, { x: 860, y: 200 }),
    pointCase('far off the view: the corner it is nearest', UPRIGHT, FULL_HD, flat, { x: -5000, y: 9000 }),
    pointCase('zoomed 2x: a point off the screen is still on the picture', UPRIGHT, { w: 2560, h: 1440 }, panAt(UPRIGHT, { w: 2560, h: 1440 }, 2, [1, 1]), { x: 700, y: 400 }),
  ];
  const fastCase = (why, desktop, place) => {
    const aim = aimOf(place, desktop);
    return { why, desktop, place, aim, n: { x: absolute(aim.x, desktop.w), y: absolute(aim.y, desktop.h) } };
  };
  const fast = [
    fastCase('one left of the picture', FULL_HD, { x: -1, y: 5 }),
    fastCase('two up and two left', FULL_HD, { x: -2, y: -2 }),
    fastCase('the far ends of 16 bits, left and down', FULL_HD, { x: -32768, y: 32767 }),
    fastCase('the far ends of 16 bits, right and up', FULL_HD, { x: 32767, y: -32768 }),
    fastCase('just past the last pixel', FULL_HD, { x: 1920, y: 1080 }),
    fastCase('the last pixel', FULL_HD, { x: 1919, y: 1079 }),
    fastCase('on the picture', FULL_HD, { x: 100, y: 200 }),
    fastCase('the far ends of 16 bits on 7680 x 4320', EIGHT_K, { x: 32767, y: 32767 }),
    fastCase('one left, and just below, on 7680 x 4320', EIGHT_K, { x: -1, y: 4320 }),
    fastCase('the near ends of 16 bits on 640 x 480', { w: 640, h: 480 }, { x: -32768, y: -32768 }),
  ];
  return { points, fast };
}

// ---- inp.runs: whole scripts for the gate ------------------------------------
//
// Each run is a grant's start, then steps at times in ms, and what each step must give: the sink's
// calls, in order, and the helper's answer in hex, or none. The page makes the packets, with its
// own buildInp; this tool writes the same bytes and must agree. The outputs are worked out here,
// by hand, from the design's "How the helper handles a packet", "Release all" and "Rate caps":
// the clock starts at 0 ms, so each answer's t is its time in ms times 90, and the handling takes
// no time, so proc is 0. The helper's gate must give exactly them (input/runs.rs), and so must the
// page's stand-in helper. A run's `stop` raises the stopped mark, with the value `mark`, from the
// first read of it after the sink's `afterCalls`-th call.

const CAN_ALL = { ptr: true, key: true, txt: true };
const [ESCAPE, BACKSPACE, ENTER, CTRL, SHIFT, ALT] = [0x01, 0x0e, 0x1c, 0x1d, 0x2a, 0x38];
const RUN_GIVES = ['answer', 'stale', 'off', 'bad', 'protocol', 'stopped', 'flood'];
const RUN_CALLS = {
  move: ['nx', 'ny'],
  button: ['button', 'down', 'nx', 'ny'],
  wheel: ['dx', 'dy', 'nx', 'ny'],
  key: ['code', 'down'],
  taps: ['code', 'count'],
  char: ['unit', 'shift'],
  text: ['text'],
  release: ['buttons', 'keys'],
};
const RUN_TRIGGERS = ['silence', 'rel', 'epoch', 'ended', 'not_live', 'pause', 'link', 'quit', 'failure'];
const RUN_FOUND = ['normal', 'admin', 'unknown', 'own', 'desktop', 'nowindow'];
/** The answer's clock: 90 ticks a ms, the low 32 bits. */
const ticksAt = (at) => (at * 90) >>> 0;

/** The sink's calls as the runs give them, at desktop pixels on a `w` by `h` picture. */
const sink = {
  move: (x, y, w = W, h = H) => ({ call: 'move', nx: absolute(x, w), ny: absolute(y, h) }),
  button: (button, down, x, y, w = W, h = H) => ({ call: 'button', button, down, nx: absolute(x, w), ny: absolute(y, h) }),
  key: (code, down) => ({ call: 'key', code, down }),
  taps: (code, count = 1) => ({ call: 'taps', code, count }),
  char: (unit, shift = false) => ({ call: 'char', unit, shift }),
  release: (buttons, keys = []) => ({ call: 'release', buttons, keys }),
};

/** The steps of a run. Each has its calls and its answer; a packet and a tick say what they gave. */
const step = {
  begin: (at, grant, epoch, { w = W, h = H, can = CAN_ALL, calls = [] } = {}) => ({ at, begin: { grant, epoch, w, h, can }, calls, answer: null }),
  packet: (at, hex, gives, calls = [], answer = null) => ({ at, packet: hex, gives, calls, answer }),
  tick: (at, calls = [], answer = null, gives = 'ticked') => ({ at, tick: true, gives, calls, answer }),
  checks: (at, place, keyboard = 'normal') => ({ at, checks: { at: place, keyboard }, calls: [], answer: null }),
  suspend: (at, trigger, calls, answer) => ({ at, suspend: trigger, calls, answer }),
  end: (at, trigger, calls, answer) => ({ at, end: trigger, calls, answer }),
};

/**
 * The runs. `build` is the page's buildInp. One run for each row of "Why nothing sticks", and the
 * other cases "Shared test vectors" lists.
 */
function makeInpRuns(build) {
  /** A packet the page made, on a `w` by `h` picture. This tool's writer must make the same bytes. */
  const sent = (reads, w = W, h = H) => {
    const bytes = build(reads, { w, h });
    sure(bytes !== null, `the page should build ${JSON.stringify(reads)}`);
    const made = Buffer.from(bytes).toString('hex');
    sure(made === writePacket(reads).toString('hex'), `the page and this tool should write ${JSON.stringify(reads)} alike`);
    return made;
  };
  /** A bad packet, made by this tool's writer: the page never builds one. */
  const broken = (reads, change = (bytes) => bytes) => change(writePacket(reads)).toString('hex');
  const poke = (at, value) => (bytes) => {
    bytes[at] = value;
    return bytes;
  };
  /** The helper's answer at `at` ms. */
  const said = (at, over) => writeAnswer(answer({ t: ticksAt(at), ...over })).toString('hex');
  const run = (why, steps, stop = null) => ({ why, stop, steps });
  const at = (x, y) => ({ x, y, pos: true });
  const drag = (pkt, next, x, y, over = {}) => packet({ pkt, next, ...at(x, y), buttons: 1, ...over });

  const shiftHeld = packet({ pkt: 1, next: 2, keys: [SHIFT], events: [key(SHIFT, 1)] });
  const pressed = drag(1, 2, 500, 500, { events: [btn(0, 1, 500, 500)] });
  const shiftDown = step.packet(10, sent(shiftHeld), 'answer', [sink.key(SHIFT, true)], said(10, { ans: 1, pkt: 1, done: 1, keys: [SHIFT] }));
  const pressedAt10 = step.packet(10, sent(pressed), 'answer', [sink.move(500, 500), sink.button(0, true, 500, 500)], said(10, { ans: 1, pkt: 1, done: 1, buttons: 1 }));
  const resized = { w: 1280, h: 720 };

  return [
    run('the packet with the up is lost (packet 2, at 20 ms): the phone sends it again 33 ms later as packet 3, the up goes once, and a repeat of packet 4 changes nothing', [
      step.begin(0, 1, 1),
      step.packet(10, sent(drag(1, 2, 100, 200, { events: [btn(0, 1, 100, 200)] })), 'answer',
        [sink.move(100, 200), sink.button(0, true, 100, 200)], said(10, { ans: 1, pkt: 1, done: 1, buttons: 1 })),
      step.packet(53, sent(packet({ pkt: 3, next: 3, ...at(100, 200), events: [btn(0, 0, 100, 200)] })), 'answer',
        [sink.button(0, false, 100, 200)], said(53, { ans: 2, pkt: 3, done: 2 })),
      step.packet(86, sent(packet({ pkt: 4, next: 3, ...at(100, 200), events: [btn(0, 0, 100, 200)] })), 'answer', [], said(86, { ans: 3, pkt: 4, done: 2 })),
      step.tick(200),
    ]),
    run('packets out of order and twice (2, 1, 3, 3, 2): each event is applied once, in order, and the held sets come only from the newest packet', [
      step.begin(0, 1, 1),
      step.packet(25, sent(packet({ pkt: 2, next: 3, keys: [SHIFT], events: [key(SHIFT, 1), chr(0x61)] })), 'answer',
        [sink.key(SHIFT, true), sink.char(0x61, true)], said(25, { ans: 1, pkt: 2, done: 2, keys: [SHIFT] })),
      step.packet(26, sent(shiftHeld), 'answer', [], said(26, { ans: 2, pkt: 2, done: 2, keys: [SHIFT] })),
      step.packet(35, sent(packet({ pkt: 3, next: 4, events: [key(SHIFT, 1), chr(0x61), key(SHIFT, 0)] })), 'answer',
        [sink.key(SHIFT, false)], said(35, { ans: 3, pkt: 3, done: 3 })),
      step.packet(36, sent(packet({ pkt: 3, next: 4, events: [key(SHIFT, 1), chr(0x61), key(SHIFT, 0)] })), 'answer', [], said(36, { ans: 4, pkt: 3, done: 3 })),
      step.packet(40, sent(packet({ pkt: 2, next: 3, keys: [SHIFT], events: [key(SHIFT, 1), chr(0x61)] })), 'answer', [], said(40, { ans: 5, pkt: 3, done: 3 })),
      step.tick(100),
    ]),
    run('the phone goes quiet with the button held: release all 500 ms after the last packet, with an answer of its own; nothing is pressed again from the next packet\'s state', [
      step.begin(0, 1, 1),
      pressedAt10,
      step.tick(509),
      step.tick(510, [sink.release(1)], said(510, { ans: 2, pkt: 1, done: 1 })),
      step.tick(600),
      step.packet(700, sent(drag(2, 2, 520, 500)), 'answer', [sink.move(520, 500)], said(700, { ans: 3, pkt: 2, done: 1 })),
    ]),
    run('the phone forgets it holds Left Alt, then Left Ctrl: each next packet\'s state lacks it, and the helper releases it', [
      step.begin(0, 1, 1),
      step.packet(10, sent(packet({ pkt: 1, next: 3, keys: [CTRL, ALT], events: [key(CTRL, 1), key(ALT, 1)] })), 'answer',
        [sink.key(CTRL, true), sink.key(ALT, true)], said(10, { ans: 1, pkt: 1, done: 2, keys: [CTRL, ALT] })),
      step.packet(20, sent(packet({ pkt: 2, next: 3, keys: [CTRL] })), 'answer', [sink.release(0, [ALT])], said(20, { ans: 2, pkt: 2, done: 2, keys: [CTRL] })),
      step.packet(30, sent(packet({ pkt: 3, next: 3 })), 'answer', [sink.release(0, [CTRL])], said(30, { ans: 3, pkt: 3, done: 2 })),
      step.tick(100),
    ]),
    run('the helper refused a down on an admin window: the pointer still goes to the state\'s place, the phone\'s state names the button and nothing presses it, the record goes out for a second', [
      step.begin(0, 1, 1),
      step.checks(5, 'admin'),
      step.packet(10, sent(pressed), 'answer', [sink.move(500, 500)], said(10, { ans: 1, pkt: 1, done: 1, blocked: true, refusals: [refused(1, 4)] })),
      step.packet(110, sent(drag(2, 2, 500, 500)), 'answer', [], said(110, { ans: 2, pkt: 2, done: 1, blocked: true, refusals: [refused(1, 4)] })),
      step.checks(300, 'normal'),
      step.packet(310, sent(drag(3, 3, 500, 500, { events: [btn(0, 1, 500, 500)] })), 'answer',
        [sink.move(500, 500), sink.button(0, true, 500, 500)], said(310, { ans: 3, pkt: 3, done: 2, buttons: 1, refusals: [refused(1, 4)] })),
      step.packet(320, sent(packet({ pkt: 4, next: 4, ...at(500, 500), events: [btn(0, 0, 500, 500)] })), 'answer',
        [sink.button(0, false, 500, 500)], said(320, { ans: 4, pkt: 4, done: 3, refusals: [refused(1, 4)] })),
      step.packet(1020, sent(packet({ pkt: 5, next: 4, ...at(500, 500) })), 'answer', [], said(1020, { ans: 5, pkt: 5, done: 3 })),
    ]),
    run('late packets from before a suspension and before a new grant: off while suspended, then stale once the new epoch runs, whatever they hold', [
      step.begin(0, 1, 1),
      shiftDown,
      step.suspend(20, 'not_live', [sink.release(0, [SHIFT])], said(20, { ans: 2, pkt: 1, done: 1 })),
      step.packet(30, sent(packet({ pkt: 2, next: 3, keys: [SHIFT], events: [key(SHIFT, 1), chr(0x78)] })), 'off'),
      step.begin(40, 1, 2),
      step.packet(50, sent(packet({ pkt: 2, next: 3, keys: [SHIFT], events: [key(SHIFT, 1), chr(0x78)] })), 'stale'),
      step.packet(60, sent(packet({ epoch: 2, pkt: 1, next: 2, events: [key(ENTER, 2)] })), 'answer', [sink.taps(ENTER)], said(60, { epoch: 2, ans: 1, pkt: 1, done: 1 })),
      step.end(70, 'ended', [], said(70, { epoch: 2, ans: 2, pkt: 1, done: 1 })),
      step.begin(80, 2, 3),
      step.packet(90, sent(packet({ epoch: 2, pkt: 2, next: 3, events: [key(ESCAPE, 2)] })), 'stale'),
      step.packet(100, sent(packet({ pkt: 3, next: 3, keys: [SHIFT], events: [key(SHIFT, 1), chr(0x78)] })), 'stale'),
      step.packet(110, sent(packet({ epoch: 3, pkt: 1, next: 2, events: [chr(0x71)] })), 'answer', [sink.char(0x71)], said(110, { epoch: 3, ans: 1, pkt: 1, done: 1 })),
    ]),
    run('silence at 500 ms: a heartbeat at 300 ms starts the time again, nothing at 499 ms after it, release all at 500 ms, and control stays on', [
      step.begin(0, 1, 1),
      step.packet(10, sent(packet({ pkt: 1, next: 2, keys: [CTRL], events: [key(CTRL, 1)] })), 'answer', [sink.key(CTRL, true)], said(10, { ans: 1, pkt: 1, done: 1, keys: [CTRL] })),
      step.packet(300, sent(packet({ pkt: 2, next: 2, keys: [CTRL] })), 'answer', [], said(300, { ans: 2, pkt: 2, done: 1, keys: [CTRL] })),
      step.tick(510),
      step.tick(799),
      step.tick(800, [sink.release(0, [CTRL])], said(800, { ans: 3, pkt: 2, done: 1 })),
      step.packet(810, sent(packet({ pkt: 3, next: 3, events: [key(ENTER, 2)] })), 'answer', [sink.taps(ENTER)], said(810, { ans: 4, pkt: 3, done: 2 })),
    ]),
    run('a down over the cap: 60 presses at once use the bucket up, the button down 1 ms later is refused (cap), and the up of Left Ctrl still goes', [
      step.begin(0, 1, 1),
      step.packet(10, sent(packet({ pkt: 1, next: 4, keys: [CTRL], events: [key(CTRL, 1), key(BACKSPACE, 2, 32), key(BACKSPACE, 2, 27)] })), 'answer',
        [sink.key(CTRL, true), sink.taps(BACKSPACE, 32), sink.taps(BACKSPACE, 27)], said(10, { ans: 1, pkt: 1, done: 3, keys: [CTRL] })),
      step.packet(11, sent(drag(2, 5, 500, 500, { keys: [CTRL], events: [btn(0, 1, 500, 500)] })), 'answer',
        [sink.move(500, 500)], said(11, { ans: 2, pkt: 2, done: 4, keys: [CTRL], refusals: [refused(4, 2)] })),
      step.packet(12, sent(drag(3, 6, 500, 500, { events: [btn(0, 1, 500, 500), key(CTRL, 0)] })), 'answer',
        [sink.key(CTRL, false)], said(12, { ans: 3, pkt: 3, done: 5, refusals: [refused(4, 2)] })),
    ]),
    run('text without the text permission: both texts are refused (grant), and the Enter tap between them goes', [
      step.begin(0, 1, 1, { can: { ptr: true, key: true, txt: false } }),
      step.packet(10, sent(packet({ pkt: 1, next: 4, events: [txt('hi'), key(ENTER, 2), txt('you')] })), 'answer',
        [sink.taps(ENTER)], said(10, { ans: 1, pkt: 1, done: 3, refusals: [refused(1, 1), refused(3, 1)] })),
    ]),
    run('a new epoch mid-drag: the helper lets go first, the old epoch\'s packet is stale, and the new epoch starts with nothing held and no place', [
      step.begin(0, 1, 1),
      step.packet(10, sent(drag(1, 2, 100, 200, { events: [btn(0, 1, 100, 200)] })), 'answer',
        [sink.move(100, 200), sink.button(0, true, 100, 200)], said(10, { ans: 1, pkt: 1, done: 1, buttons: 1 })),
      step.packet(26, sent(drag(2, 2, 300, 400)), 'answer', [sink.move(300, 400)], said(26, { ans: 2, pkt: 2, done: 1, buttons: 1 })),
      step.begin(30, 1, 2, { calls: [sink.release(1)] }),
      step.packet(40, sent(drag(3, 2, 350, 400)), 'stale'),
      step.packet(50, sent(packet({ epoch: 2, pkt: 1, next: 1, ...at(350, 400) })), 'answer', [sink.move(350, 400)], said(50, { epoch: 2, ans: 1, pkt: 1 })),
      step.tick(100),
    ]),
    run('a size change mid-drag to 1280 by 720: 20 old-epoch packets with x at or past the new width are stale, not bad, and control stays on', [
      step.begin(0, 1, 1),
      step.packet(10, sent(drag(1, 2, 1500, 600, { events: [btn(0, 1, 1500, 600)] })), 'answer',
        [sink.move(1500, 600), sink.button(0, true, 1500, 600)], said(10, { ans: 1, pkt: 1, done: 1, buttons: 1 })),
      step.begin(20, 1, 2, { ...resized, calls: [sink.release(1)] }),
      ...Array.from({ length: 20 }, (_, i) => step.packet(21 + i, sent(drag(2 + i, 2, 1280 + 10 * i, 600)), 'stale')),
      step.packet(50, sent(packet({ epoch: 2, pkt: 1, next: 2, ...at(640, 360), events: [key(ESCAPE, 2)] }), resized.w, resized.h), 'answer',
        [sink.taps(ESCAPE), sink.move(640, 360, resized.w, resized.h)], said(50, { epoch: 2, ans: 1, pkt: 1, done: 1 })),
    ]),
    run('a stop read at the tick that would release for silence: the release is the stop\'s, control ends with an answer, and nothing goes after it', [
      step.begin(0, 1, 1),
      shiftDown,
      step.tick(510, [sink.release(0, [SHIFT])], said(510, { ans: 2, pkt: 1, done: 1 }), 'stopped'),
      step.packet(520, sent(packet({ pkt: 2, next: 3, keys: [SHIFT], events: [chr(0x7a)] })), 'off'),
      step.tick(600),
    ], { afterCalls: 1, mark: 1 }),
    run('a stop raised just after a silence release: the next packet\'s first event finds it, control ends, and nothing is injected after it', [
      step.begin(0, 1, 1),
      pressedAt10,
      step.tick(510, [sink.release(1)], said(510, { ans: 2, pkt: 1, done: 1 })),
      step.packet(520, sent(drag(2, 3, 500, 500, { events: [btn(0, 1, 500, 500)] })), 'stopped', [], said(520, { ans: 3, pkt: 2, done: 1 })),
      step.tick(600),
      step.packet(610, sent(drag(3, 3, 500, 500, { events: [btn(0, 1, 500, 500)] })), 'off'),
    ], { afterCalls: 3, mark: 1 }),
    run('a stop between two events of one packet, with Left Shift held: the Enter tap went, the Escape tap never goes, and only the release follows', [
      step.begin(0, 1, 1),
      shiftDown,
      step.packet(20, sent(packet({ pkt: 2, next: 4, keys: [SHIFT], events: [key(ENTER, 2), key(ESCAPE, 2)] })), 'stopped',
        [sink.taps(ENTER), sink.release(0, [SHIFT])], said(20, { ans: 2, pkt: 2, done: 2 })),
      step.packet(30, sent(packet({ pkt: 3, next: 4, keys: [SHIFT], events: [key(ESCAPE, 2)] })), 'off'),
    ], { afterCalls: 2, mark: 1 }),
    run('a stop between the move and the button of one click, with Left Shift held: the button never goes, and only the release follows', [
      step.begin(0, 1, 1),
      shiftDown,
      step.packet(20, sent(drag(2, 3, 960, 540, { keys: [SHIFT], events: [btn(0, 1, 960, 540)] })), 'stopped',
        [sink.move(960, 540), sink.release(0, [SHIFT])], said(20, { ans: 2, pkt: 2, done: 1 })),
    ], { afterCalls: 2, mark: 1 }),
    run('the 8th bad packet of an epoch ends control (protocol) after a release all; a stale packet between them is not counted, and later ones are bad or off', [
      step.begin(0, 1, 1),
      pressedAt10,
      step.packet(20, broken(drag(2, 2, 500, 500), poke(17, 0x03)), 'bad'),
      step.packet(21, broken(drag(2, 2, 500, 500), poke(1, 2)), 'bad'),
      step.packet(22, broken(drag(2, 2, W, 500)), 'bad'),
      step.packet(23, sent(drag(2, 2, 500, 500, { epoch: 2 })), 'stale'),
      step.packet(24, broken(drag(2, 2, 500, 500, { keys: [BACKSPACE] })), 'bad'),
      step.packet(25, broken(drag(2, 3, 500, 500, { events: [key(ESCAPE, 1)] })), 'bad'),
      step.packet(26, broken(drag(2, 2, 500, 500), (bytes) => Buffer.concat([bytes, Buffer.from([0])])), 'bad'),
      step.packet(27, broken(drag(2, 2, 500, 500, { buttons: 9 })), 'bad'),
      step.packet(28, broken(drag(2, 3, 500, 500, { events: [{ kind: 7 }] })), 'protocol', [sink.release(1)], said(28, { ans: 2, pkt: 1, done: 1 })),
      step.packet(29, broken(drag(2, 1, 500, 500, { events: [chr(0x61)] })), 'bad'),
      step.packet(30, sent(drag(2, 2, 500, 500)), 'off'),
    ]),
  ];
}

/** Everything wrong with one run, through `expect`: its shape, and its bytes against this tool's reader and writer. */
function checkRun(r, name, expect) {
  const whole = (n, least = 0, most = Number.MAX_SAFE_INTEGER) => Number.isSafeInteger(n) && n >= least && n <= most;
  expect(typeof r.why === 'string' && r.why.length > 0, `${name}: no "why"`);
  const stopped = r.stop === null || (whole(r.stop?.afterCalls) && whole(r.stop?.mark, 1));
  expect(stopped, `${name}: the stop is not null or { afterCalls, mark }`);
  const steps = Array.isArray(r.steps) ? r.steps : [];
  expect(steps.length > 0 && steps[0].begin !== undefined, `${name}: it doesn't start with a grant`);
  let picture = null;
  let ans = 0;
  let last = 0;
  for (const [i, s] of steps.entries()) {
    const where = `${name} step ${i}`;
    const kinds = ['begin', 'packet', 'tick', 'checks', 'suspend', 'end'].filter((kind) => s[kind] !== undefined);
    expect(kinds.length === 1, `${where}: not exactly one of begin, packet, tick, checks, suspend or end`);
    expect(whole(s.at, last), `${where}: its time is not a whole ms at or after the step before`);
    last = whole(s.at) ? s.at : last;
    const calls = Array.isArray(s.calls) ? s.calls : null;
    expect(calls !== null, `${where}: calls is not a list`);
    for (const c of calls ?? []) {
      const fields = RUN_CALLS[c?.call];
      const shaped = fields !== undefined && isDeepStrictEqual(Object.keys(c), ['call', ...fields]);
      expect(shaped, `${where}: the call ${JSON.stringify(c)} is not one the recorder makes`);
    }
    if (s.begin !== undefined) {
      const b = s.begin;
      const can = b.can ?? {};
      const shaped = whole(b.grant, 1) && whole(b.epoch, 1, 0xffff) && whole(b.w, 1, 0xffff) && whole(b.h, 1, 0xffff);
      expect(shaped && ['ptr', 'key', 'txt'].every((k) => typeof can[k] === 'boolean'), `${where}: not a grant, an epoch, a size and three permissions`);
      picture = b;
      ans = 0;
    }
    if (s.checks !== undefined) expect(RUN_FOUND.includes(s.checks.at) && RUN_FOUND.includes(s.checks.keyboard), `${where}: not what a check finds`);
    for (const kind of ['suspend', 'end']) if (s[kind] !== undefined) expect(RUN_TRIGGERS.includes(s[kind]), `${where}: no trigger ${s[kind]}`);
    if (s.tick !== undefined) expect(s.tick === true && (s.gives === 'ticked' || s.gives === 'stopped'), `${where}: a tick gives "ticked" or "stopped"`);
    if (s.packet !== undefined) {
      expect(RUN_GIVES.includes(s.gives), `${where}: it gives ${s.gives}`);
      const bytes = bytesOf(s.packet);
      if (bytes === null || picture === null) {
        expect(false, `${where}: the packet is not hex`);
      } else {
        const read = readPacket(bytes, picture.epoch, picture.w, picture.h);
        if (s.gives === 'stale') expect(read.stale === true, `${where}: not another epoch's`);
        else if (s.gives === 'bad' || s.gives === 'protocol') expect(read.fault !== undefined, `${where}: it reads`);
        else expect(read.reads !== undefined && writePacket(read.reads).equals(bytes), `${where}: it doesn't read and write back (${read.fault ?? 'stale'})`);
      }
      const answered = ['answer', 'protocol', 'stopped'].includes(s.gives);
      expect(answered === (s.answer !== null), `${where}: a packet that gives ${s.gives} ${answered ? 'has' : 'has no'} answer`);
    } else if (s.gives !== undefined && s.tick === undefined) {
      expect(false, `${where}: only a packet or a tick says what it gave`);
    }
    if (s.answer === null || picture === null) continue;
    const bytes = bytesOf(s.answer);
    const a = bytes === null ? null : readAnswer(bytes);
    if (a === null) {
      expect(false, `${where}: the answer doesn't read`);
      continue;
    }
    expect(writeAnswer(a).equals(bytes), `${where}: the answer is not as the helper writes it`);
    expect(a.epoch === picture.epoch && a.ans === ans + 1, `${where}: the answer is not the next of its epoch`);
    expect(a.t === ticksAt(s.at) && a.proc === 0, `${where}: t is not the time in ms times 90, or proc is not 0`);
    expect(a.refusals.every((record) => record.reason !== 3), `${where}: the helper never sends reason 3`);
    ans = a.ans;
  }
}

const makeInp = (build) => ({
  about: INP_ABOUT,
  keys: KEY_TABLE,
  packets: makeInpPackets(),
  badPackets: makeBadInpPackets(),
  answers: makeInpAnswers(),
  badAnswers: makeBadInpAnswers(),
  scale: makeScale(),
  toDesktop: makeToDesktop(),
  runs: makeInpRuns(build),
});

const BOND_ABOUT =
  "The one-time bond (stage 2). Each case's c is SHA-256 of the ASCII label 'rws-bond c1' then nP; its t is " +
  "SHA-256 of 'rws-bond t1' then the helper's certificate fingerprint (pc), the page's (phone), the sid's 8 " +
  "bytes, nP and nH; its code is t's first 4 bytes as a big-endian number, mod 1,000,000, as six digits with " +
  "leading zeros, and 'shown' is the code as both screens show it. Every value is made up. Where a 'why' says " +
  "the case was searched for, nH's last 4 bytes were counted up from 0 until the property held. 'secret' is a " +
  "made-up bond secret b, with the keys made from it as from a pairing's k. Made by " +
  'wake/tools/screen-vectors.mjs with node:crypto.';

/** A bond case from its inputs, with its commitment, transcript hash and code worked out. */
function bondCase(why, { pc, phone, sid, nP, nH }) {
  const t = bondTranscript({ pc, phone, sid: Buffer.from(sid, 'hex'), nP, nH });
  const code = bondCode(t);
  return { why, pc: hex(pc), phone: hex(phone), sid, nP: hex(nP), nH: hex(nH), c: hex(bondCommitment(nP)), t: hex(t), code, shown: bondShown(code) };
}

/** The first case, counting up from 0 in nH's last 4 bytes, whose result is `wanted`. */
function bondSearch(why, inputs, wanted) {
  for (let i = 0; i < 1_000_000; i++) {
    const nH = Buffer.from(inputs.nH);
    nH.writeUInt32BE(i, 28);
    const made = bondCase(why, { ...inputs, nH });
    if (wanted(made)) return made;
  }
  throw new Error(`no bond case found: ${why}`);
}

function makeBond() {
  const counting = { pc: run(0x00, 32), phone: run(0x20, 32), sid: SID_A, nP: run(0x40, 32), nH: run(0x60, 32) };
  const down = { pc: run(0xff, 32, -1), phone: run(0xdf, 32, -1), sid: SID_B, nP: run(0xbf, 32, -1), nH: run(0x9f, 32, -1) };
  const secret = run(0xa0, 32);
  return {
    about: BOND_ABOUT,
    cases: [
      bondCase('counting up: pc 00..1f, phone 20..3f, nP 40..5f, nH 60..7f', counting),
      bondCase('counting down from ff, 7f, bf and 9f, another sid', down),
      bondCase('the first case with the two fingerprints swapped', { ...counting, pc: counting.phone, phone: counting.pc }),
      bondCase('the first case with nP and nH swapped', { ...counting, nP: counting.nH, nH: counting.nP }),
      bondSearch('searched for: a code with one leading zero', counting, (made) => /^0[1-9]/.test(made.code)),
      bondSearch('searched for: a code under 1,000', down, (made) => made.code.startsWith('000')),
      bondSearch("searched for: t's first byte at 0x80 or more", { ...counting, sid: SID_B }, (made) => parseInt(made.t.slice(0, 2), 16) >= 0x80),
    ],
    secret: { b: hex(secret), keys: { up: hex(directionKey(secret, 'up')), down: hex(directionKey(secret, 'down')) } },
  };
}

/** Lines the inp entry is laid out in: an object or a list goes on one line when it fits. */
const WIDTH = 140;

/** JSON for `value`, starting at column `start` on a line indented by `indent`. */
function layout(value, indent, start) {
  const flat = JSON.stringify(value, null, 1).replace(/\n */g, ' ');
  if (value === null || typeof value !== 'object' || start + flat.length <= WIDTH) return flat;
  const inner = ' '.repeat(indent + 2);
  const lines = Array.isArray(value)
    ? value.map((item) => inner + layout(item, indent + 2, indent + 2))
    : Object.entries(value).map(([name, item]) => {
        const lead = `${inner}${JSON.stringify(name)}: `;
        return lead + layout(item, indent + 2, lead.length);
      });
  const [open, close] = Array.isArray(value) ? ['[', ']'] : ['{', '}'];
  return `${open}\n${lines.join(',\n')}\n${' '.repeat(indent)}${close}`;
}

/** The file's text: stage 1's entries as JSON.stringify lays them out, then inp, closer. */
function fileText(vectors) {
  const { inp, ...rest } = vectors;
  const text = JSON.stringify(rest, null, 2);
  return inp === undefined ? `${text}\n` : `${text.slice(0, -2)},\n  "inp": ${layout(inp, 2, 9)}\n}\n`;
}

async function make() {
  const logic = await import('../app/screen-logic.js');
  const input = await import('../app/screen-input.js');
  const keys = await logic.deriveKeys(KEY_A);
  const old = existsSync(jsonPath) ? JSON.parse(readFileSync(jsonPath, 'utf8')) : {};
  const rust = (Array.isArray(old.sealed) ? old.sealed : []).filter((s) => s.maker === 'rust');
  const js = [];
  for (const { way, plain } of PLAINS) {
    const body = await logic.seal(keys[way], way, plain);
    if (body === null) throw new Error(`a plain text sealed over ${MAX_BODY} bytes`);
    js.push({ maker: 'js', way, plain, body });
  }
  return {
    about: ABOUT,
    key: hex(KEY_A),
    keys: { up: hex(directionKey(KEY_A, 'up')), down: hex(directionKey(KEY_A, 'down')) },
    pairing: makePairing(),
    badPairing: makeBadPairing(),
    dev: {
      code: codeOf(pairingJson(DEV.key, DEV.u, DEV.d)),
      k: hex(DEV.key),
      u: DEV.u,
      d: DEV.d,
      keys: { up: hex(directionKey(DEV.key, 'up')), down: hex(directionKey(DEV.key, 'down')) },
      bond: {
        b: hex(DEV_BOND.b),
        u: DEV_BOND.u,
        d: DEV_BOND.d,
        keys: { up: hex(directionKey(DEV_BOND.b, 'up')), down: hex(directionKey(DEV_BOND.b, 'down')) },
      },
    },
    sealed: [...js, ...rust],
    badSealed: makeBadSealed(),
    fresh: FRESH,
    bond: makeBond(),
    inp: makeInp(input.buildInp),
  };
}

const mode = process.argv.slice(2).join(' ');
if (mode !== '--check' && mode !== '--make') {
  console.error('usage: node wake/tools/screen-vectors.mjs --check | --make');
  process.exit(2);
}
// The file is UTF-8 JSON. Text beyond ASCII stays as it is, never as \u escapes: the file is
// written with an editor tool that would turn such escapes into the characters anyway.
const vectors = mode === '--make' ? await make() : JSON.parse(readFileSync(jsonPath, 'utf8'));
const problems = check(vectors);
if (problems.length > 0) {
  for (const p of problems) console.error(`screen-vectors.json: ${p}`);
  process.exit(1);
}
if (mode === '--make') {
  process.stdout.write(fileText(vectors));
} else {
  const count = (maker) => vectors.sealed.filter((s) => s.maker === maker).length;
  const inp = vectors.inp;
  console.log(
    `screen-vectors.json is right: ${vectors.pairing.length} pairing codes, ${vectors.badPairing.length} bad, ` +
      `${count('js')} sealed by js and ${count('rust')} by rust, ${vectors.badSealed.length} bad, ` +
      `${vectors.fresh.length} freshness cases; inp: ${inp.keys.length} keys, ${inp.packets.length} packets, ` +
      `${inp.badPackets.length} bad, ${inp.answers.length} answers, ${inp.badAnswers.length} bad, ` +
      `${inp.scale.length} scale cases, ${inp.toDesktop.points.length} view points and ` +
      `${inp.toDesktop.fast.length} fast places, ${inp.runs.length} runs of ${inp.runs.reduce((sum, r) => sum + r.steps.length, 0)} steps; ` +
      `bond: ${vectors.bond.cases.length} cases`,
  );
}
