// RigWake Screen page logic. Pure helpers: no DOM, no network, no storage.
// The envelope uses WebCrypto and CompressionStream, which browsers and Node 24 both have.
// Tested with `node --test tests/wake/screen-logic.test.mjs` against wake/screen-vectors.json.
// It holds the wire's half of the Screen view: the pairing code, the keys, the envelope, the
// sealed messages and the reply rule (build step 1), and the daily cap with its stop mark, the
// second between starts, the ctl messages and the fast packet (step 2). Stage 2 adds the control
// messages on ctl, the development bond, and the one-time bond: its messages, its hashes and
// code, the link's fingerprints, and the stored record's kinds. Stage 3 adds form 2 of the start
// and the offer, the page's one try of it, hello's away and the path's word; its build step 2 the
// away messages on ctl (the code, the pass, touch, the modes, the data figure) and the kind of
// network. The view's half is screen-view.js.

/**
 * Which build of the page this is: the date of the deploy, a dot, and the deploy's number on that
 * day. Changed by hand before every deploy of the page. The page shows it, since one that was open
 * during a deploy goes on with the old code.
 */
export const PAGE_BUILD = '2026-12-22.7';

export const SCREEN_PREFIX = 'rigwake-screen:';
/** A sealed body over this many bytes is refused by the sealer: a bug, not a runtime condition. */
export const MAX_BODY = 4096;
/** Opening refuses anything that would inflate past this many bytes. */
export const MAX_PLAIN = 32 * 1024;
/** Every message must be within this many seconds of the receiver's clock. */
export const FRESH_S = 60;

/**
 * The development pairing: key "rigwake-screen development key!!" (32 ASCII bytes),
 * u "rws-devUp00000000000000000", d "rws-devDown000000000000000". Public by design: only a
 * development build of the helper accepts it, and that build sends only the test pattern, to
 * loopback. The helper's pairing.rs holds the same literal; both are checked against the vectors.
 */
export const DEV_CODE =
  'rigwake-screen:eyJ2IjoxLCJrIjoiY21sbmQyRnJaUzF6WTNKbFpXNGdaR1YyWld4dmNHMWxiblFnYTJWNUlTRSIsInUiOiJyd3Mt' +
  'ZGV2VXAwMDAwMDAwMDAwMDAwMDAwMCIsImQiOiJyd3MtZGV2RG93bjAwMDAwMDAwMDAwMDAwMCJ9';

/** The development bond's secret, 32 ASCII bytes. */
const DEV_BOND_SECRET = 'rigwake-screen development bond!';

/**
 * The development bond (stage 2): the secret b, "rigwake-screen development bond!" (32 ASCII
 * bytes), whose keys are made as a pairing's are from its k, and two channel names of stage 1's
 * form, apart from the development code's. Public by design, as the development code is: only a
 * development build of the helper holds it. The helper's pairing.rs holds the same (its
 * development_bond); both are checked against the vectors' dev.bond. Each read of b gives fresh
 * bytes, so a caller that wipes its copy never wipes the bond.
 */
export const DEV_BOND = Object.freeze({
  get b() {
    return new TextEncoder().encode(DEV_BOND_SECRET);
  },
  u: 'rws-devBondUp0000000000000',
  d: 'rws-devBondDown00000000000',
});

// ---- Bytes ----------------------------------------------------------------

/** base64url (no padding) to bytes, or null if it isn't base64url. Its own copy: logic.js is the wake app's. */
export function base64urlToBytes(text) {
  if (typeof text !== 'string' || !/^[A-Za-z0-9_-]*$/.test(text) || text.length % 4 === 1) return null;
  const b64 = text.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (text.length % 4)) % 4);
  return binaryToBytes(atob(b64));
}

/**
 * Standard base64 with its padding, as the helper writes a pointer shape's pixels, to bytes;
 * null if it is malformed. Leftover bits in the last character are ignored, as atob does.
 */
export function base64ToBytes(text) {
  if (typeof text !== 'string' || text.length % 4 !== 0 || !/^[A-Za-z0-9+/]*={0,2}$/.test(text)) return null;
  return binaryToBytes(atob(text));
}

/** What atob gives, one character a byte, as bytes. */
function binaryToBytes(raw) {
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
  return bytes;
}

/** Bytes to base64url, without padding. */
export function bytesToBase64url(bytes) {
  let raw = '';
  for (const b of bytes) raw += String.fromCharCode(b);
  return btoa(raw).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

const toHex = (bytes) => Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');

/** Strict UTF-8 to text, or null. A leading byte order mark is kept, as the helper keeps it. */
function utf8(bytes) {
  try {
    return new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    return null;
  }
}

/** JSON text to a value, or undefined. */
function readJson(text) {
  if (typeof text !== 'string') return undefined;
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

/** True for a JSON object whose field names are exactly `names`, in any order. */
function hasExactly(value, names) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return false;
  const keys = Object.keys(value);
  return keys.length === names.length && names.every((name) => Object.hasOwn(value, name));
}

// ---- Pairing --------------------------------------------------------------

const CHANNEL = /^rws-[A-Za-z0-9_-]{22}$/;
const isChannel = (name) => typeof name === 'string' && CHANNEL.test(name);

/**
 * Reads the code RigWake Setup shows as a QR code:
 * "rigwake-screen:" + base64url({"v":1,"k":"<base64url 32 bytes>","u":"<channel>","d":"<channel>"}).
 * Returns { k, u, d } with k as 32 bytes, or null.
 */
export function parseScreenCode(code) {
  if (typeof code !== 'string' || !code.startsWith(SCREEN_PREFIX)) return null;
  const json = base64urlToBytes(code.slice(SCREEN_PREFIX.length));
  const data = json && readJson(utf8(json));
  if (!hasExactly(data, ['v', 'k', 'u', 'd']) || data.v !== 1) return null;
  const k = base64urlToBytes(data.k);
  if (!k || k.length !== 32) return null;
  if (!isChannel(data.u) || !isChannel(data.d) || data.u === data.d) return null;
  return { k, u: data.u, d: data.d };
}

/** The fields every stored record has: the two direction keys and the two channel names. */
const RECORD = ['up', 'down', 'u', 'd'];

/**
 * The kind of a stored pairing record, by its exact field names: 'old' for stage 1's
 * { up, down, u, d }; 'needed' for a scanned one that is not bonded yet, { up, down, u, d,
 * scanned }; 'done' for a bonded one, { up, down, u, d, bonded: true }, also with away: 1 after
 * (stage 3) once its helper's hello said it reads form 2; null for anything else. What the fields
 * hold is the driver's to check. A 'needed' record is used only while windowOver says its window
 * is open.
 */
export function recordKind(record) {
  if (hasExactly(record, RECORD)) return 'old';
  if (hasExactly(record, [...RECORD, 'scanned'])) return 'needed';
  if (hasExactly(record, [...RECORD, 'bonded']) && record.bonded === true) return 'done';
  if (hasExactly(record, [...RECORD, 'bonded', 'away']) && record.bonded === true && record.away === 1) return 'done';
  return null;
}

/** What a stored record says of its helper (stage 3, reading 14): 'yes' when it reads form 2, else null. */
export const knownOf = (record) => (recordKind(record) === 'done' && record.away === 1 ? 'yes' : null);

/** An unbonded record can finish its pairing for this long after the scan, as at the PC: 10 minutes. */
export const PAIR_WINDOW_MS = 600_000;

/**
 * Whether an unbonded record's window is over, by the phone's own clock: true unless `scanned`
 * (the scan's Date.now()) is a time in the 10 minutes up to `wall`. A scan time that is no whole
 * number of ms, or is ahead of the clock, can't be judged, so it counts as over.
 */
export function windowOver(scanned, wall) {
  if (!Number.isSafeInteger(scanned) || !Number.isSafeInteger(wall)) return true;
  const age = wall - scanned;
  return !(age >= 0 && age < PAIR_WINDOW_MS);
}

// ---- The envelope (rws1) --------------------------------------------------

/** HKDF's info and the additional data for one way: up is phone to PC, down is PC to phone. */
function wayOf(way) {
  if (way !== 'up' && way !== 'down') throw new TypeError('way is "up" or "down"');
  const ascii = (text) => new TextEncoder().encode(text);
  return { info: ascii(`rws1 ${way}`), ad: ascii(`rws1|${way}`) };
}

/**
 * The two direction keys from the pairing key k: HKDF-SHA256 with the all-zero salt and the
 * info "rws1 up" or "rws1 down", as non-extractable AES-256-GCM keys. Page scripts can use them
 * but can't read them out.
 */
export async function deriveKeys(k) {
  const base = await crypto.subtle.importKey('raw', k, 'HKDF', false, ['deriveKey']);
  const derive = (way) =>
    crypto.subtle.deriveKey(
      { name: 'HKDF', hash: 'SHA-256', salt: new Uint8Array(32), info: wayOf(way).info },
      base,
      { name: 'AES-GCM', length: 256 },
      false,
      ['encrypt', 'decrypt'],
    );
  return { up: await derive('up'), down: await derive('down') };
}

/** Raw DEFLATE, through the platform's CompressionStream. */
async function deflate(bytes) {
  const stream = new Blob([bytes]).stream().pipeThrough(new CompressionStream('deflate-raw'));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

/** Raw INFLATE, or null if the data is broken or would grow past `most` bytes. */
async function inflate(bytes, most) {
  const reader = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('deflate-raw')).getReader();
  const out = new Uint8Array(most);
  let length = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return out.slice(0, length);
      if (length + value.length > most) {
        reader.cancel().catch(() => {});
        return null;
      }
      out.set(value, length);
      length += value.length;
    }
  } catch {
    return null;
  }
}

/**
 * Seals a plain text for one way: raw DEFLATE, then AES-256-GCM under a fresh random 12-byte
 * nonce, with "rws1|up" or "rws1|down" as the additional data. Returns
 * "rws1.<nonce>.<ciphertext and tag>", both parts base64url, or null if that would be over
 * MAX_BODY. The nonce is always made here; no caller can supply one.
 */
export async function seal(key, way, plain) {
  const { ad } = wayOf(way);
  if (typeof plain !== 'string') throw new TypeError('plain is a string');
  const packed = await deflate(new TextEncoder().encode(plain));
  const nonce = crypto.getRandomValues(new Uint8Array(12));
  const sealed = await crypto.subtle.encrypt({ name: 'AES-GCM', iv: nonce, additionalData: ad, tagLength: 128 }, key, packed);
  const body = `rws1.${bytesToBase64url(nonce)}.${bytesToBase64url(new Uint8Array(sealed))}`;
  return body.length > MAX_BODY ? null : body;
}

/**
 * Opens a sealed body for one way, or returns null. It decrypts first, so nothing sealed
 * without the key reaches the inflate; then it inflates up to MAX_PLAIN bytes and reads strict UTF-8.
 */
export async function open(key, way, body) {
  const { ad } = wayOf(way);
  const parts = typeof body === 'string' ? body.split('.') : [];
  if (parts.length !== 3 || parts[0] !== 'rws1') return null;
  const nonce = base64urlToBytes(parts[1]);
  const sealed = base64urlToBytes(parts[2]);
  if (!nonce || nonce.length !== 12 || !sealed || sealed.length < 16) return null;
  let packed;
  try {
    packed = await crypto.subtle.decrypt({ name: 'AES-GCM', iv: nonce, additionalData: ad, tagLength: 128 }, key, sealed);
  } catch {
    return null;
  }
  const plain = await inflate(new Uint8Array(packed), MAX_PLAIN);
  return plain && utf8(plain);
}

// ---- Messages -------------------------------------------------------------

/** A session id: 8 random bytes as 16 lowercase hex characters, chosen by the phone. */
export function newSid() {
  return toHex(crypto.getRandomValues(new Uint8Array(8)));
}

/**
 * The phone's two messages, with the fields in the spec's order. A start has two forms (stage 3,
 * "The session start, form 2"): form 1 is today's {"y":"start","sid","t"}, form 2 adds "v":2 last.
 */
export const startText = (sid, t, form = 1) => JSON.stringify(form === 2 ? { y: 'start', sid, t, v: 2 } : { y: 'start', sid, t });
export const answerText = (sid, t, sdp) => JSON.stringify({ y: 'answer', sid, t, sdp });

const SID = /^[0-9a-f]{16}$/;
const OFFER = ['y', 'sid', 't', 'sdp'];
/** The form 2 offer: today's fields and "away", whether Allow away from home is ticked at the PC. */
const OFFER_2 = [...OFFER, 'away'];
const NO = ['y', 'sid', 't', 'r'];
const NO_REASONS = ['no_encoder', 'error'];

/**
 * The helper's reply, already opened: {y:'offer',sid,t,sdp}, the form 2 offer
 * {y:'offer',sid,t,sdp,away} with away true or false, or {y:'no',sid,t,r}, with exactly those
 * fields, else null. sid is 16 lowercase hex characters and t whole seconds.
 */
export function parseDown(plain) {
  const m = readJson(plain);
  const form2 = m?.y === 'offer' && hasExactly(m, OFFER_2);
  const fields = form2 ? OFFER_2 : m?.y === 'offer' ? OFFER : m?.y === 'no' ? NO : null;
  if (!fields || !hasExactly(m, fields)) return null;
  if (typeof m.sid !== 'string' || !SID.test(m.sid) || !Number.isSafeInteger(m.t) || m.t < 0) return null;
  if (m.y === 'offer') {
    if (typeof m.sdp !== 'string' || (form2 && typeof m.away !== 'boolean')) return null;
    const offer = { y: 'offer', sid: m.sid, t: m.t, sdp: m.sdp };
    return form2 ? { ...offer, away: m.away } : offer;
  }
  return NO_REASONS.includes(m.r) ? { y: 'no', sid: m.sid, t: m.t, r: m.r } : null;
}

/**
 * How a session's start goes out: { form, fallBack }. Only a bonded record ('done') speaks form 2:
 * an unbonded one, a stage 1 one, and a start under the QR key always send form 1. `known` is what
 * the page knows of the helper: 'yes' (its hello said "away":1, kept with the record), 'old' (it
 * linked with no "away", kept in memory until a reload) or null. With null the page tries form 2
 * once and falls back after 4 s (screen-view.js, FALL_BACK_MS); with 'yes' form 2 has no fall back. `oldForm` is
 * development mode's ?oldform, a page as before stage 3: form 1 only. `missed` says a start under
 * 'yes' had no reply in this visit (missedUnderYes): the helper may have gone back to an older one,
 * so form 2 goes with the fall back again. 'yes' stays in the record.
 */
export function startForm({ kind, known = null, oldForm = false, missed = false } = {}) {
  if (kind !== 'done' || oldForm || known === 'old') return { form: 1, fallBack: false };
  return { form: 2, fallBack: known !== 'yes' || missed === true };
}

/**
 * Whether a session's ending is a start under 'yes' that had no reply: it went in form 2 with no
 * fall back, and the reply's wait ran out. `went` is { form, fallBack } of the start that went,
 * with the ending's `why`; with no start gone, false.
 */
export const missedUnderYes = (went) => went?.form === 2 && went.fallBack === false && went.why === 'reply';

/**
 * Whether the fall back's form 1 start may go out now: 'ok' while two messages are left today (it
 * and the answer), else 'daily' or 'cap'. It costs one message of the day's count, as any publish.
 */
export const mayFallBack = (counts, nowMs) => mayPublish(counts, nowMs, START_COST);

/** |now - t| <= 60 s, both in whole seconds, by the receiver's clock. */
export function fresh(t, nowS) {
  return Number.isSafeInteger(t) && Number.isSafeInteger(nowS) && Math.abs(nowS - t) <= FRESH_S;
}

/**
 * Whether the page acts on a parsed reply: it is still waiting, the reply is for the start it
 * just sent, and the reply is fresh. A form 2 offer (one with `away`) is taken only when `form2`
 * says a form 2 start went: a helper sends it only in answer to one. The caller stops waiting
 * after the first true, so a message that fails a check never uses up the turn.
 */
export function acceptReply(message, { nowS, sid, waiting, form2 = false }) {
  if (!Boolean(waiting) || message === null || typeof message !== 'object') return false;
  if (Object.hasOwn(message, 'away') && !form2) return false;
  return message.sid === sid && fresh(message.t, nowS);
}

// ---- The daily cap --------------------------------------------------------

/** Screen messages this phone publishes in one UTC day, at most: fifty session starts. */
export const SCREEN_CAP = 100;
/** A session costs the phone two of them: its start and its answer. */
export const START_COST = 2;
/** After ntfy's short-term 429 the page publishes nothing for this long. */
export const RATE_BACKOFF_MS = 60_000;
/** A publish with no reply from ntfy in this time has failed. */
export const PUBLISH_WAIT_MS = 5_000;

/** The UTC day of a time in ms, as 'YYYY-MM-DD'. Its own copy, like the others here: logic.js is the wake app's. */
export const utcDay = (ms) => new Date(ms).toISOString().slice(0, 10);

/** The first UTC midnight after a time, in ms. */
export function nextUtcMidnight(ms) {
  const d = new Date(ms);
  return Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate() + 1);
}

/** True for a whole number from 0 to `most`. */
const isCount = (n, most = Number.MAX_SAFE_INTEGER) => Number.isSafeInteger(n) && n >= 0 && n <= most;

/**
 * Today's counts, from what is stored under rigwake.screenCounts: { day, sent, stop }. `sent`
 * is the screen messages published today; `stop` is the time in ms until which ntfy's daily
 * limit stops every publish, 0 when there is none. Another day's value, or one that isn't
 * shaped like this, gives a fresh { day, sent: 0, stop: 0 }.
 */
export function countsFor(stored, day) {
  const todays = stored !== null && typeof stored === 'object' && stored.day === day && isCount(stored.sent) && isCount(stored.stop);
  return todays ? { day, sent: stored.sent, stop: stored.stop } : { day, sent: 0, stop: 0 };
}

/** 'daily' while the stop mark holds, 'cap' when `cost` more messages would pass the cap, else 'ok'. */
function mayPublish(counts, nowMs, cost) {
  if (counts.stop > nowMs) return 'daily';
  return counts.sent + cost > SCREEN_CAP ? 'cap' : 'ok';
}

/** Whether a session may start now: 'ok' when its two messages are left today, else 'daily' or 'cap'. */
export const mayStart = (counts, nowMs) => mayPublish(counts, nowMs, START_COST);

/** Whether one message may be published now: 'ok', 'daily' or 'cap'. */
export const maySend = (counts, nowMs) => mayPublish(counts, nowMs, 1);

/** The counts after one publish. It is counted when it is sent, whether or not it succeeds. */
export const afterSend = (counts) => ({ ...counts, sent: counts.sent + 1 });

/**
 * The counts after ntfy's daily 429: nothing more is published until the next UTC midnight.
 * The mark belongs to the day the 429 came on. Counts of another day (read a moment before
 * midnight) become that day's fresh ones with the mark, so that countsFor keeps it.
 */
export function withDailyStop(counts, nowMs) {
  const day = utcDay(nowMs);
  const todays = counts.day === day ? counts : { day, sent: 0, stop: 0 };
  return { ...todays, stop: nextUtcMidnight(nowMs) };
}

/** Which limit a 429 from ntfy means, from its JSON body: 'daily' for code 42908, else 'rate'. */
export const kindOf429 = (body) => (body?.code === 42908 ? 'daily' : 'rate');

/**
 * How long to wait, in ms, before sending a start, so that its t is a later second than the
 * last start's: the helper refuses a start that isn't newer, and t is in whole seconds.
 * `lastStartS` is the last start's t, or null when there was none.
 */
export function startDelayMs(lastStartS, nowMs) {
  if (lastStartS === null || lastStartS === undefined || Math.floor(nowMs / 1000) > lastStartS) return 0;
  return (lastStartS + 1) * 1000 - nowMs;
}

// ---- View screen in one tap ------------------------------------------------
// The tap on the wake app's link leaves the time in the tab's sessionStorage (view-link.js), and
// the Screen page starts the view by it.

/** The mark's name, as view-link.js writes it (MARK_KEY there). A test holds the two equal. */
export const VIEW_MARK_KEY = 'rigwake.viewScreen';
/** A mark this much older than the start of the load is dead: its tap led nowhere. */
export const VIEW_MARK_MS = 10_000;
/** A mark may be this much younger than the start of the load: the phone's clock was set in between. */
const VIEW_MARK_AHEAD_MS = 1_000;
/** However slow the load was, a mark this old as it is read is dead. */
const VIEW_MARK_MOST_MS = 60_000;

/**
 * Reads the mark and takes it away, whatever it says. True for a good one: a whole number of ms,
 * at most VIEW_MARK_MS before `began`, the wall time this load began, and at most
 * VIEW_MARK_AHEAD_MS after it. On a slow network the page's scripts come late, so the age does not
 * count to the reading; but at `wall`, Date.now() as it is read, it is VIEW_MARK_MOST_MS at most.
 * `storageOf` gives the storage: a browser that refuses storage throws as it is asked for. A
 * storage that throws anywhere gives no mark, also one that keeps it, or every reload would start
 * a view.
 */
export function takeViewMark(storageOf, began, wall) {
  let text;
  try {
    const storage = storageOf();
    text = storage.getItem(VIEW_MARK_KEY);
    storage.removeItem(VIEW_MARK_KEY);
  } catch {
    return false;
  }
  if (typeof text !== 'string' || !/^\d+$/.test(text)) return false;
  const at = Number(text);
  if (![at, began, wall].every(Number.isSafeInteger)) return false;
  const age = began - at;
  return age >= -VIEW_MARK_AHEAD_MS && age <= VIEW_MARK_MS && wall - at <= VIEW_MARK_MOST_MS;
}

// ---- The ctl messages -----------------------------------------------------
// The helper's side is wake/screen/src/channel.rs: this mirrors the texts it writes and reads.

/** The most a ctl text holds, in UTF-8 bytes, as the helper's MAX_TEXT (cursor.rs): a longer text is dropped. */
export const CTL_MAX_TEXT = 48 * 1024;

const U16_MOST = 0xffff;
const U32_MOST = 0xffff_ffff;
/** A whole number that fits the helper's signed 32 bits. */
const isI32 = (n) => Number.isSafeInteger(n) && n >= -0x8000_0000 && n <= 0x7fff_ffff;
/** What the helper says the PC shows. `unbonded` (stage 2): the link of a pairing with no bond yet, which carries no picture. */
const SHOWING = ['live', 'locked', 'secure', 'nosignal', 'unbonded'];
const SOURCES = ['desktop', 'pattern'];
/** A bye's reason is one plain word, as the helper's own rule for the page's (channel.rs, plain_word). */
const REASON = /^[a-z0-9_-]{1,32}$/;

/** True for a finite number from 0. */
const isAmount = (n) => Number.isFinite(n) && n >= 0;

/**
 * hello: version 1, the picture's size (0 x 0 with no monitor yet), its rate, its source, HDR, the
 * helper's version, and (stage 2) `ctl`, the version of the control messages a helper that can do
 * control speaks. A ctl that is no version from 1 is left out, as a stage 1 helper's hello has
 * none: viewing doesn't stop for a field of control's.
 */
function helloOf(m) {
  const numbers = isCount(m.w, U32_MOST) && isCount(m.h, U32_MOST) && isCount(m.fps, U32_MOST);
  if (m.v !== 1 || !numbers || !SOURCES.includes(m.src) || typeof m.hdr !== 'boolean' || typeof m.ver !== 'string') return null;
  const hello = { y: 'hello', w: m.w, h: m.h, fps: m.fps, src: m.src, hdr: m.hdr, ver: m.ver };
  const withCtl = isCount(m.ctl, U32_MOST) && m.ctl >= 1 ? { ...hello, ctl: m.ctl } : hello;
  // Stage 3: "away":1, this helper reads form 2. Any other value is left out, as no away is.
  const withAway = m.away === 1 ? { ...withCtl, away: 1 } : withCtl;
  // "lock":1, this helper knows lock_open. Left out in the same way: then there is no Unlock.
  return m.lock === 1 ? { ...withAway, lock: 1 } : withAway;
}

/** The path's words the helper says (stage 3, reading 8): its own word for how the link goes. */
const PATHS = ['home', 'direct'];

/** An ask's number, 1 to 65535. */
const isAsk = (n) => isCount(n, U16_MOST) && n >= 1;
/** A grant's number: a whole number from 1 that the page can count to, and so tell from its neighbours. */
const isGrant = (n) => Number.isSafeInteger(n) && n >= 1;
const CAN_WORDS = ['ptr', 'key', 'txt'];
/** One to three of "ptr", "key" and "txt", each once. */
const isCan = (list) => Array.isArray(list) && list.length >= 1 && list.length <= CAN_WORDS.length &&
  list.every((word) => CAN_WORDS.includes(word)) && new Set(list).size === list.length;

/** grant: the answer to ask `a`, grant `g`, what it allows, and the PC's double-click time in ms (null when not said). */
function grantOf(m) {
  const said = Object.hasOwn(m, 'dbl');
  if (!isAsk(m.a) || !isGrant(m.g) || !isCan(m.can) || (said && !isCount(m.dbl, U32_MOST))) return null;
  return { y: 'grant', a: m.a, g: m.g, can: [...m.can], dbl: said ? m.dbl : null };
}

/** control: on or off for grant `g`; `e`, the epoch, on an on only (null on an off); why; and whether the grant is kept. */
function controlOf(m) {
  if (typeof m.on !== 'boolean' || !isGrant(m.g) || typeof m.r !== 'string' || !REASON.test(m.r) || typeof m.keep !== 'boolean') return null;
  if (m.on && !(isCount(m.e, U16_MOST) && m.e >= 1)) return null;
  return { y: 'control', on: m.on, g: m.g, e: m.on ? m.e : null, r: m.r, keep: m.keep };
}

/** shape: a pointer's picture, w x h pixels of R, G, B and alpha, with its hot spot. */
function shapeOf(m) {
  if (!isCount(m.id, U16_MOST) || !isCount(m.w, U32_MOST) || !isCount(m.h, U32_MOST) || m.w < 1 || m.h < 1) return null;
  // Windows keeps a hot spot inside its pointer. The helper passes on whatever it is given, so
  // the page takes any hot spot the helper's 32 bits hold: a shape that was dropped here would
  // leave the pointer with a number and no picture.
  if (!isI32(m.hx) || !isI32(m.hy)) return null;
  const rgba = base64ToBytes(m.rgba);
  if (!rgba || rgba.length !== m.w * m.h * 4) return null;
  return { y: 'shape', id: m.id, w: m.w, h: m.h, hx: m.hx, hy: m.hy, rgba };
}

/** Full access, build step 3: Windows' own screens, as state's `d` names them. */
const DESKS = ['prompt', 'lock', 'signin'];

/**
 * state: one of SHOWING, and with live alone `d`, when one of Windows' own screens is in the
 * picture: a permission prompt, the lock screen or the sign-in screen. A `d` that is none of the
 * three words, or that comes with another state, is left out and the state still counts. Helpers
 * 0.2.0 and 0.3.0 never send it.
 */
function stateOf(m) {
  // Stage 3, build step 2: an away session waits for the code. A new message, read by its exact fields.
  if (m.s === 'code') return hasExactly(m, ['y', 's']) ? { y: 'state', s: 'code' } : null;
  if (!SHOWING.includes(m.s)) return null;
  return m.s === 'live' && DESKS.includes(m.d) ? { y: 'state', s: m.s, d: m.d } : { y: 'state', s: m.s };
}

/** stats: the last second's megabits sent, the estimate in bits a second, the mean encode time in ms, the frames sent. */
function statsOf(m) {
  if (![m.mbps, m.est, m.enc_ms, m.fps].every(isAmount)) return null;
  return { y: 'stats', mbps: m.mbps, est: m.est, enc_ms: m.enc_ms, fps: m.fps };
}

/**
 * A 32-byte value of the bond's messages: exactly 43 base64url characters, in the one form that
 * writes back as itself, as the helper's bond.rs reads one (read32). 43 characters hold two bits
 * more than 32 bytes, and those must be 0: the last character is one of 16.
 */
const VALUE_32 = /^[A-Za-z0-9_-]{42}[AEIMQUYcgkosw048]$/;

/** A bond value as its 32 bytes, each read a copy of its own; null for anything else. */
function read32(text) {
  if (typeof text !== 'string' || !VALUE_32.test(text)) return null;
  // Every character was checked first, so the decoding can't stop half way through a secret.
  const bytes = base64urlToBytes(text);
  return bytes !== null && bytes.length === 32 ? bytes : null;
}

/** bond_show: the code window is up at the PC, for `s` seconds: a whole number from 1 to 600 (the helper sends 120). */
const SHOWN_S_MOST = 600;

/**
 * bond_key: the bond's secret b as its 32 bytes, and the two new channel names, two different
 * ones of stage 1's form. The names are checked first, so no copy of b is made for a message
 * that is refused. The caller wipes `k` when it is done with it.
 */
function bondKeyOf(m) {
  if (!isChannel(m.u) || !isChannel(m.d) || m.u === m.d) return null;
  const k = read32(m.k);
  return k ? { y: 'bond_key', k, u: m.u, d: m.d } : null;
}

// Stage 3, build step 2: the away messages, by "The wire: new on ctl" in its plan. Unlike the
// older messages on ctl, each new one is read by its exact fields: one with a field too many or
// too few is dropped. A home session gets none of them.

/** A pass: 22 letters of base64url, as the helper writes its 16 random bytes. The page never reads it, only gives it back. */
const PASS = /^[A-Za-z0-9_-]{22}$/;
/** The away modes, as the helper and the page both say them. */
export const AWAY_MODES = Object.freeze(['saver', 'normal', 'full']);

/**
 * code: {"y":"code","ok":false} for a wrong code or pass, and nothing else ever; or the right
 * one's {"y":"code","ok":true,"wrong":N,"at":T,"s":S,"ctl":B}: the wrong codes since the last
 * right one, and the last away session's start in unix seconds (0 for none), its length in
 * seconds, and whether it had control.
 */
function codeOf(m) {
  if (m.ok === false) return hasExactly(m, ['y', 'ok']) ? { y: 'code', ok: false } : null;
  if (m.ok !== true || !hasExactly(m, ['y', 'ok', 'wrong', 'at', 's', 'ctl'])) return null;
  if (!isCount(m.wrong, U32_MOST) || !isCount(m.at) || !isCount(m.s, U32_MOST) || typeof m.ctl !== 'boolean') return null;
  return { y: 'code', ok: true, wrong: m.wrong, at: m.at, s: m.s, ctl: m.ctl };
}

/** The new messages but code and state, each with exactly its fields. */
function awayOf(m) {
  switch (m.y) {
    case 'pass':
      return hasExactly(m, ['y', 'p']) && typeof m.p === 'string' && PASS.test(m.p) ? { y: 'pass', p: m.p } : null;
    case 'mode':
      return hasExactly(m, ['y', 'm']) && AWAY_MODES.includes(m.m) ? { y: 'mode', m: m.m } : null;
    case 'data':
      return hasExactly(m, ['y', 'mb']) && isAmount(m.mb) ? { y: 'data', mb: m.mb } : null;
    default:
      return null;
  }
}

/** The two keys the helper may have opened the lock with, as its yes to lock_open names them. */
const LOCK_KEYS = ['ctrl', 'space'];

/**
 * lock_open: the helper's answer to Unlock, by its exact fields: ok true with the key that opened
 * the lock, or ok false with a plain word that says why not. A no with a word the page doesn't know
 * is still a no.
 */
function lockOpenOf(m) {
  if (!hasExactly(m, ['y', 'ok', 'r']) || typeof m.ok !== 'boolean' || typeof m.r !== 'string') return null;
  return (m.ok ? LOCK_KEYS.includes(m.r) : REASON.test(m.r)) ? { y: 'lock_open', ok: m.ok, r: m.r } : null;
}

/**
 * Reads a text the helper sent on ctl. Returns one of
 * { y: 'hello', w, h, fps, src, hdr, ver } (with `ctl` after ver from a helper that can do
 * control, `away: 1` from one that reads form 2, and `lock: 1` last from one that knows
 * lock_open), stage 3's { y: 'path', k } with k
 * 'home' or 'direct', { y: 'state', s } (with `d` after s when s is live and one of Windows' own screens
 * shows), { y: 'shape', id, w, h, hx, hy, rgba } (rgba as w * h * 4 bytes),
 * { y: 'stats', mbps, est, enc_ms, fps }, { y: 'pong', id, t1 } or { y: 'bye', r }; or, stage 2's,
 * { y: 'ctl_state', bonded, allow }, { y: 'grant', a, g, can, dbl }, { y: 'ctl_no', a, r } or
 * { y: 'control', on, g, e, r, keep }; or the bond's, { y: 'bond_nonce', n } and
 * { y: 'bond_key', k, u, d } (n and k as 32 bytes), { y: 'bond_show', s } or { y: 'bond_no', r };
 * or full access's { y: 'lock_pc', ok: false }; or { y: 'lock_open', ok, r }, the answer to Unlock,
 * or { y: 'end_lock', on }; holding only those fields; or null for anything else. Fields it doesn't
 * know are allowed, unlike in the sealed messages (a later helper may add some), but for the
 * messages read by hasExactly.
 */
export function parseCtl(text) {
  if (typeof text !== 'string' || text.length > CTL_MAX_TEXT || new TextEncoder().encode(text).length > CTL_MAX_TEXT) return null;
  const m = readJson(text);
  if (m === null || typeof m !== 'object' || Array.isArray(m)) return null;
  switch (m.y) {
    case 'hello':
      return helloOf(m);
    case 'state':
      return stateOf(m);
    case 'shape':
      return shapeOf(m);
    case 'stats':
      return statsOf(m);
    case 'pong':
      return isCount(m.id) && Number.isFinite(m.t1) ? { y: 'pong', id: m.id, t1: m.t1 } : null;
    case 'bye':
      return typeof m.r === 'string' && REASON.test(m.r) ? { y: 'bye', r: m.r } : null;
    case 'ctl_state':
      return typeof m.bonded === 'boolean' && typeof m.allow === 'boolean' ? { y: 'ctl_state', bonded: m.bonded, allow: m.allow } : null;
    case 'grant':
      return grantOf(m);
    case 'ctl_no':
      return isAsk(m.a) && typeof m.r === 'string' && REASON.test(m.r) ? { y: 'ctl_no', a: m.a, r: m.r } : null;
    case 'control':
      return controlOf(m);
    case 'bond_nonce': {
      const n = read32(m.n);
      return n ? { y: 'bond_nonce', n } : null;
    }
    case 'bond_show':
      return isCount(m.s, SHOWN_S_MOST) && m.s >= 1 ? { y: 'bond_show', s: m.s } : null;
    case 'bond_key':
      return bondKeyOf(m);
    case 'bond_no':
      return typeof m.r === 'string' && REASON.test(m.r) ? { y: 'bond_no', r: m.r } : null;
    case 'lock_pc':
      // Full access, build step 2: the PC was still unlocked 2 s after Lock PC. Only ok false is
      // said; any other shape is dropped. Helper 0.2.0 never sends it.
      return m.ok === false ? { y: 'lock_pc', ok: false } : null;
    case 'lock_open':
      return lockOpenOf(m);
    case 'end_lock':
      // Whether the PC locks at the end of an away session that had control, as its tray's tick
      // says. The helper says it; the page has no text that asks for it or changes it.
      return hasExactly(m, ['y', 'on']) && typeof m.on === 'boolean' ? { y: 'end_lock', on: m.on } : null;
    case 'path':
      // Stage 3: home or direct, and no other word. Helpers before stage 3 never send it.
      return PATHS.includes(m.k) ? { y: 'path', k: m.k } : null;
    case 'code':
      return codeOf(m);
    case 'pass':
    case 'mode':
    case 'data':
      return awayOf(m);
    default:
      return null;
  }
}

/** The page's away code, from its own keypad: {"y":"code","c":"<6 digits>"}. Null for anything but six digits. */
export const codeText = (c) => (typeof c === 'string' && /^[0-9]{6}$/.test(c) ? JSON.stringify({ y: 'code', c }) : null);
/** The page gives a pass back, in place of the code: {"y":"pass","p":"<22 letters>"}. Null for anything else. */
export const passText = (p) => (typeof p === 'string' && PASS.test(p) ? JSON.stringify({ y: 'pass', p }) : null);
/** A real touch, in an away session after the code: "Still there?" counts from it. */
export const TOUCH_TEXT = '{"y":"touch"}';
/** The page asks for an away mode: {"y":"mode","m":"normal"}. Null for a word that is no mode. */
export const modeText = (m) => (AWAY_MODES.includes(m) ? JSON.stringify({ y: 'mode', m }) : null);

/**
 * The kind of network, from Chrome's navigator.connection.type (stage 3, reading 19): 'wifi' for
 * wifi and ethernet, 'mobile' for cellular and for anything else or no answer.
 */
export const networkKind = (type) => (type === 'wifi' || type === 'ethernet' ? 'wifi' : 'mobile');

/**
 * Stage 3's development stand-in for the PC's outside address: its modes, each set by a POST to
 * /dev-outside/mode/<word>. right answers rightly; the others each give the wrong answer they name.
 */
export const OUTSIDE_MODES = Object.freeze(['right', 'number', 'address', 'slow', 'status']);
/** The address a mode is set at, or null for a word that is no mode. */
export const outsideModeAddress = (word) => (OUTSIDE_MODES.includes(word) ? `/dev-outside/mode/${word}` : null);

/** The page's clock exchange, {"y":"ping","id":3,"t0":12345.68}: t0 is the page's clock in ms, sent to two decimals. */
export const pingText = (id, t0) => JSON.stringify({ y: 'ping', id, t0: Math.round(t0 * 100) / 100 });
/** The page went to the background. */
export const PAUSE_TEXT = '{"y":"pause"}';
/** The page came back. */
export const RESUME_TEXT = '{"y":"resume"}';
/** The page ends the session, {"y":"bye","r":"closed"}: the reason is one plain word. */
export const byeText = (r) => JSON.stringify({ y: 'bye', r });

/** The most asks a session may make: `a` is 1 to 65535, and the page asks no more after that. */
export const ASKS_MOST = U16_MOST;
/** What the page asks for: in stage 2 always all three. */
const WANT = Object.freeze(['ptr', 'key', 'txt']);

/**
 * The page asks for control, {"y":"ctl_ask","a":3,"want":["ptr","key","txt"]}: `a` is the
 * session's count of asks, from 1. Null for a number the helper would refuse.
 */
export function ctlAskText(a) {
  return Number.isInteger(a) && a >= 1 && a <= ASKS_MOST ? JSON.stringify({ y: 'ctl_ask', a, want: WANT }) : null;
}
/**
 * The page holds no grant: back to view only, an ask given up, or "I hold none, so you must not
 * either". It ends the link's live grant, whichever it is, and drops an ask being set up.
 */
export const CTL_END_TEXT = '{"y":"ctl_end"}';
/**
 * Lock PC in the ⋯ panel, once the owner said Lock: the helper locks the PC and ends the grant.
 * It reads exactly the field y. Win+L itself is never sent as keys.
 */
export const LOCK_PC_TEXT = '{"y":"lock_pc"}';
/**
 * Unlock in the Locked view: the helper makes Windows show its PIN box. The text carries nothing,
 * since the key is fixed in the helper, which reads exactly the field y.
 */
export const LOCK_OPEN_TEXT = '{"y":"lock_open"}';

// ---- The one-time bond ----------------------------------------------------
// "The one-time bond" in the stage 2 design. The helper's side is bond.rs and channel.rs. The
// bond's values (c, nP, nH, T, the code, b, the fingerprints) go into no error text here: a
// function that is handed the wrong thing gives null, and says nothing of what it was handed.

/** True for 32 bytes. */
const is32 = (bytes) => bytes instanceof Uint8Array && bytes.length === 32;

/**
 * The page begins a bond, {"y":"bond_ask","c":"<43>"}: `c` is the commitment, 32 bytes, sent as
 * base64url. 66 bytes, with exactly the fields the helper reads. Null for anything but 32 bytes.
 */
export function bondAskText(c) {
  return is32(c) ? JSON.stringify({ y: 'bond_ask', c: bytesToBase64url(c) }) : null;
}

/**
 * The page shows its random number after the helper's came, {"y":"bond_open","n":"<43>"}: `nP`
 * is 32 bytes, sent as base64url. 67 bytes. Null for anything but 32 bytes.
 */
export function bondOpenText(nP) {
  return is32(nP) ? JSON.stringify({ y: 'bond_open', n: bytesToBase64url(nP) }) : null;
}

/** The owner said "Yes, finish" and the bonded record is stored: the helper then ticks Allow control. */
export const BOND_KEPT_TEXT = '{"y":"bond_kept"}';
/** The page gives the bond up: the owner tapped Cancel. */
export const BOND_END_TEXT = '{"y":"bond_end"}';

/** SHA-256 of the parts in a row, through Web Crypto. The joined copy is wiped: a part may be a secret. */
async function sha256(parts) {
  const joined = new Uint8Array(parts.reduce((length, part) => length + part.length, 0));
  let at = 0;
  for (const part of parts) {
    joined.set(part, at);
    at += part.length;
  }
  try {
    return new Uint8Array(await crypto.subtle.digest('SHA-256', joined));
  } finally {
    joined.fill(0);
  }
}

const BOND_C = new TextEncoder().encode('rws-bond c1');
const BOND_T = new TextEncoder().encode('rws-bond t1');

/**
 * The commitment the page sends first: c = SHA-256("rws-bond c1" then nP), as 32 bytes. It fixes
 * the page's random number without showing it. Null for anything but 32 bytes.
 */
export async function bondCommitment(nP) {
  return is32(nP) ? sha256([BOND_C, nP]) : null;
}

/**
 * The transcript hash both ends make: T = SHA-256("rws-bond t1" then the helper's certificate
 * fingerprint, the page's, the sid as its 8 bytes, nP, nH), as 32 bytes. `pc`, `phone`, `nP` and
 * `nH` are 32 bytes each; `sid` is the session's 16 lowercase hex characters. Null if any isn't.
 */
export async function bondTranscript(parts) {
  const { pc, phone, sid, nP, nH } = parts ?? {};
  if (![pc, phone, nP, nH].every(is32) || typeof sid !== 'string' || !SID.test(sid)) return null;
  const sidBytes = Uint8Array.from(sid.match(/../g), (pair) => parseInt(pair, 16));
  return sha256([BOND_T, pc, phone, sidBytes, nP, nH]);
}

/**
 * The code both screens show, from the transcript hash: its first 4 bytes as a big-endian
 * number, mod 1,000,000, as six digits with leading zeros. Null for anything but 32 bytes.
 * It is no secret, but it is stored nowhere and goes into no log line.
 */
export function bondCode(t) {
  if (!is32(t)) return null;
  const number = new DataView(t.buffer, t.byteOffset, 4).getUint32(0, false);
  return String(number % 1_000_000).padStart(6, '0');
}

/** The code as the screens show it, two groups of three: "048 213". An empty text for anything but six digits. */
export function bondShown(code) {
  return typeof code === 'string' && /^[0-9]{6}$/.test(code) ? `${code.slice(0, 3)} ${code.slice(3)}` : '';
}

/** A fingerprint line the bond takes: SHA-256, as 32 pairs of hex with colons between. */
const FINGERPRINT = /^a=fingerprint:[Ss][Hh][Aa]-256 ([0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){31})$/;

/**
 * The certificate fingerprint a description names, as its 32 bytes: the helper's from
 * pc.remoteDescription.sdp, the page's own from pc.localDescription.sdp. Every fingerprint line
 * in the description must be SHA-256 of 32 bytes, and all must hold the same value; else null,
 * and there is no bond. A line that only starts like a fingerprint's counts as one that can't be
 * read: it is never passed over.
 */
export function fingerprintOf(sdp) {
  if (typeof sdp !== 'string') return null;
  let found = null;
  for (const line of sdp.split(/\r\n|\r|\n/)) {
    if (!line.trimStart().toLowerCase().startsWith('a=fingerprint')) continue;
    const value = line.match(FINGERPRINT)?.[1].toLowerCase();
    if (value === undefined || (found !== null && value !== found)) return null;
    found = value;
  }
  return found === null ? null : Uint8Array.from(found.split(':'), (pair) => parseInt(pair, 16));
}

// ---- The fast packet ------------------------------------------------------

/** The fast packet's type for a pointer position, the only one in stage 1. */
const POINTER_PACKET = 1;

/**
 * Reads the pointer packet the helper sends on fast (cursor.rs, pointer_packet): exactly 8
 * bytes, little-endian: type 1, visible 0 or 1, the shape's id (u16), x and y (i16), where the
 * pointer points in desktop pixels. Takes the ArrayBuffer the channel hands over, or a view of
 * the bytes. Returns { visible, id, x, y }, or null for anything else.
 */
export function readFast(data) {
  let view = null;
  if (data instanceof ArrayBuffer) view = new DataView(data);
  else if (ArrayBuffer.isView(data)) view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  if (!view || view.byteLength !== 8 || view.getUint8(0) !== POINTER_PACKET || view.getUint8(1) > 1) return null;
  return { visible: view.getUint8(1) === 1, id: view.getUint16(2, true), x: view.getInt16(4, true), y: view.getInt16(6, true) };
}
