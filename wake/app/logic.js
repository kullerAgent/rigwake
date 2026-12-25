// RigWake app logic. Pure helpers: no DOM, no network, no storage.
// Signing uses WebCrypto, which browsers and Node both have.
// Tested with `node --test tests/wake` against wake/test-vectors.json.

export const APP_VERSION = '1.2.0';

// ---- Bytes ----------------------------------------------------------------

/** base64url (no padding) to bytes, or null if it isn't base64url. */
export function base64urlToBytes(text) {
  if (typeof text !== 'string' || !/^[A-Za-z0-9_-]*$/.test(text) || text.length % 4 === 1) return null;
  const b64 = text.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (text.length % 4)) % 4);
  const raw = atob(b64);
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
  return bytes;
}

export function bytesToHex(bytes) {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

/** Lowercase hex to bytes, or null. */
export function hexToBytes(hex) {
  if (typeof hex !== 'string' || hex.length % 2 !== 0 || !/^[0-9a-f]*$/.test(hex)) return null;
  const bytes = new Uint8Array(hex.length / 2);
  for (let i = 0; i < bytes.length; i++) bytes[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return bytes;
}

// ---- Pairing --------------------------------------------------------------

const CHANNEL = /^rw-[A-Za-z0-9_-]{22}$/;

/**
 * Reads the code RigWake Setup shows as a QR code:
 * "rigwake:" + base64url({"v":1,"k":"<base64url 32 bytes>","c":"<channel>","s":"<channel>"}).
 * Returns { k, c, s } (k still base64url), or null.
 */
export function parsePairingCode(code) {
  if (typeof code !== 'string' || !code.startsWith('rigwake:')) return null;
  const json = base64urlToBytes(code.slice('rigwake:'.length));
  if (!json) return null;
  let data;
  try {
    data = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(json));
  } catch {
    return null;
  }
  if (data === null || typeof data !== 'object' || Array.isArray(data)) return null;
  if (Object.keys(data).sort().join() !== 'c,k,s,v' || data.v !== 1) return null;
  const key = base64urlToBytes(data.k);
  if (!key || key.length !== 32) return null;
  if (!CHANNEL.test(data.c) || !CHANNEL.test(data.s) || data.c === data.s) return null;
  return { k: data.k, c: data.c, s: data.s };
}

// ---- Signing --------------------------------------------------------------

export const commandText = (c, t, n) => `rw1|cmd|${c}|${t}|${n}`;
export const statusText = (st) => `rw1|st|${st.pc}|${st.ph}|${st.r}|${st.t}|${st.n}`;

export function importKey(keyBytes) {
  return crypto.subtle.importKey('raw', keyBytes, { name: 'HMAC', hash: 'SHA-256' }, false, ['sign', 'verify']);
}

/** The command message: {"v":1,"c":…,"t":…,"n":…,"s":…}. n is 16 lowercase hex characters. */
export async function signCommand(key, c, t, n) {
  const mac = await crypto.subtle.sign('HMAC', key, new TextEncoder().encode(commandText(c, t, n)));
  return JSON.stringify({ v: 1, c, t, n, s: bytesToHex(new Uint8Array(mac)) });
}

const PCS = ['on', 'asleep', 'off', 'unknown'];
const PHASES = ['idle', 'starting', 'stopping', 'failed'];
const REASONS = ['', 'already_on', 'cant_check', 'no_clock', 'busy', 'cooldown', 'didnt_start', 'still_on', 'limit'];

/** A well-formed status message, or null. The signature isn't checked here. */
export function parseStatus(json) {
  let st;
  try {
    st = JSON.parse(json);
  } catch {
    return null;
  }
  if (st === null || typeof st !== 'object' || st.v !== 1) return null;
  if (!PCS.includes(st.pc) || !PHASES.includes(st.ph) || !REASONS.includes(st.r)) return null;
  if (!Number.isSafeInteger(st.t) || !/^[0-9a-f]{16}$/.test(st.n) || !/^[0-9a-f]{64}$/.test(st.s)) return null;
  return { pc: st.pc, ph: st.ph, r: st.r, t: st.t, n: st.n, s: st.s };
}

/** The status if its signature matches, else null. crypto.subtle.verify compares in constant time. */
export async function verifyStatus(key, json) {
  const st = parseStatus(json);
  if (!st) return null;
  const ok = await crypto.subtle.verify('HMAC', key, hexToBytes(st.s), new TextEncoder().encode(statusText(st)));
  return ok ? st : null;
}

// ---- Which statuses to show ----------------------------------------------

export const STATUS_WINDOW_S = 300;
export const SEEN_NONCES = 32;

/**
 * 'show', 'starting_up' (a no_clock status: shown whatever its t, and never
 * the newest mark), or 'ignore' (seen before, too far from the phone's clock,
 * or older than the newest shown).
 */
export function acceptStatus(st, { nowS, newestT, seen }) {
  if (seen.includes(st.n)) return 'ignore';
  if (st.r === 'no_clock') return 'starting_up';
  if (Math.abs(nowS - st.t) > STATUS_WINDOW_S) return 'ignore';
  if (newestT !== null && st.t < newestT) return 'ignore';
  return 'show';
}

export function rememberNonce(seen, n) {
  return [...seen, n].slice(-SEEN_NONCES);
}

// ---- The screen -----------------------------------------------------------

export const REPLY_WAIT_MS = 15_000;
export const COMMAND_WAIT_MS = 30_000;
export const NOTICE_MS = 8_000;
/** The box's wait after a Turn on press. It ends early once the box sees the PC on. */
export const COOLDOWN_MS = 240_000;
/** Check now asks at most this often. */
export const CHECK_GAP_MS = 15_000;

const NOTICES = {
  busy: 'Wake box is busy. Try again in a few seconds.',
  cooldown: 'The PC was just started. Give it a few minutes.',
  already_on: 'Your PC is already on.',
};

/** Why an on or off didn't go out (besides being offline). */
const SEND_FAILED = {
  limited: 'ntfy is limiting messages. Try again in a minute.',
  cap: "Today's message limit is used up. Try again tomorrow.",
};

/** A fresh model for a paired app that has just opened. */
export function initialModel() {
  return {
    status: null, statusAt: null, startingUp: false, askAt: null, pending: null, notice: null,
    offline: false, dailyStop: false, noMessages: false, pressAt: null,
  };
}

/**
 * Does this status answer the on or off we're waiting for? A routine idle reply
 * doesn't, and neither does `limit`, which is about the box's own budget.
 */
function answers(pending, st) {
  return st.ph !== 'idle' || (st.r !== '' && st.r !== 'limit') || (pending.kind === 'on' && st.pc === 'on');
}

/**
 * Events: opened (the reply clock starts: the app opened, came back or came
 * online), asked, ask_failed (the ask never went out), status, starting_up,
 * sent, send_failed (an on or off didn't go out), offline, online,
 * daily_stop (all: every message is used up, not just status), new_day.
 */
export function reduce(model, ev) {
  switch (ev.type) {
    case 'opened':
      return { ...model, askAt: ev.at };
    case 'asked':
      return { ...model, askAt: model.askAt ?? ev.at };
    case 'ask_failed':
      return { ...model, askAt: null };
    case 'status': {
      const st = ev.status;
      const next = { ...model, status: st, statusAt: ev.at, startingUp: false, askAt: null, offline: false };
      // A press that has waited its full time stops waiting once the box answers anything.
      if (model.pending && (answers(model.pending, st) || ev.at - model.pending.at >= COMMAND_WAIT_MS)) next.pending = null;
      if (NOTICES[st.r]) next.notice = { text: NOTICES[st.r], at: ev.at };
      // The box's wait after a press: from the first `starting` seen, until the box sees the PC on.
      if (st.pc === 'on') next.pressAt = null;
      else if (st.ph === 'starting' && model.status?.ph !== 'starting') next.pressAt = ev.at;
      return next;
    }
    case 'starting_up':
      return { ...model, startingUp: true, askAt: null, offline: false };
    case 'sent':
      return { ...model, pending: { kind: ev.kind, at: ev.at }, notice: null, offline: false };
    case 'send_failed':
      return ev.why === 'offline'
        ? { ...model, pending: null, offline: true }
        : { ...model, pending: null, notice: { text: SEND_FAILED[ev.why], at: ev.at } };
    case 'offline':
      return { ...model, offline: true };
    case 'online':
      return { ...model, offline: false };
    case 'daily_stop':
      return { ...model, dailyStop: true, noMessages: model.noMessages || Boolean(ev.all), askAt: null };
    case 'new_day':
      return { ...model, dailyStop: false, noMessages: false };
    default:
      return model;
  }
}

/** "Checked just now", "Checked 8 s ago", "Checked 3 min ago". */
export function checkedAgo(ms) {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 5) return 'Checked just now';
  if (s < 60) return `Checked ${s} s ago`;
  return `Checked ${Math.floor(s / 60)} min ago`;
}

/** m:ss, rounded up to the next second. */
export function formatWait(ms) {
  const s = Math.ceil(Math.max(0, ms) / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

/** How much of the box's wait after a press is left, as far as the app saw; 0 if none. */
export function waitLeftMs(model, now) {
  return model.pressAt === null ? 0 : Math.max(0, model.pressAt + COOLDOWN_MS - now);
}

// `off` means the box can't find the PC on Wi-Fi. A sleeping PC whose Wi-Fi card
// isn't allowed to wake it goes silent too, so `off` can't promise it's off.
const PC_VIEWS = {
  on: { state: 'on', title: 'On', live: false },
  asleep: { state: 'asleep', title: 'Asleep', live: true },
  off: { state: 'off', title: 'Off or asleep', live: true },
};

/**
 * What the screen shows: { state, title, detail, live, banner }.
 * state names the look (CSS keys off it); live says the power button works.
 */
export function screen(model, now, { paused = false } = {}) {
  let banner = '';
  if (model.noMessages) banner = 'Message limit reached. Back tomorrow.';
  else if (model.dailyStop) banner = 'Status paused until tomorrow. The buttons still work.';
  const v = (state, title, detail, live) => ({ state, title, detail, live, banner });
  const pending = model.pending;
  // Under the daily stop the box sends no replies, so there's no point waiting the full 30 s.
  const commandWait = model.dailyStop ? REPLY_WAIT_MS : COMMAND_WAIT_MS;

  if (model.offline) return v('offline', 'No internet', 'Check your connection.', false);
  if (pending && now - pending.at < commandWait) {
    return pending.kind === 'on'
      ? v('sending', 'Checking the PC…', 'The wake box checks before it presses.', false)
      : v('stopping', 'Turning off…', 'Holding the power button.', false);
  }
  if (pending) {
    return model.dailyStop
      ? v('noanswer', 'Sent', "The wake box couldn't confirm it.", true)
      : v('noanswer', 'Wake box not answering', 'Check it has power and Wi-Fi.', true);
  }
  if (model.startingUp) return v('waiting', 'Wake box starting', 'Try again in a minute.', false);
  if (model.askAt !== null && now - model.askAt >= REPLY_WAIT_MS) {
    return v('noanswer', 'Wake box not answering', 'Check it has power and Wi-Fi.', true);
  }
  const notice = model.notice && now - model.notice.at < NOTICE_MS ? model.notice.text : '';
  const st = model.status;
  if (!st) return model.dailyStop ? v('paused', 'Not checked', notice, true) : v('checking', 'Checking…', notice, false);

  const ago = paused ? 'Paused. Tap to refresh.' : checkedAgo(now - model.statusAt);
  const wait = waitLeftMs(model, now);
  if (st.ph === 'starting') return v('starting', 'Starting…', 'Waiting for Windows.', false);
  if (st.ph === 'stopping') return v('stopping', 'Turning off…', 'Holding the power button.', false);
  if (st.ph === 'failed') {
    if (st.r === 'still_on') return v('failed', 'Still on', 'Try force off again.', false);
    return v('failed', "Didn't start", wait > 0 ? `Check the wake box. Retry in ${formatWait(wait)}` : 'Check the wake box.', true);
  }
  if (st.pc === 'unknown' || st.r === 'cant_check') return v('cantcheck', "Can't check the PC", 'Try again in a minute.', false);
  const pc = PC_VIEWS[st.pc];
  // The countdown stands in for the notice too: it's the answer to a refused tap.
  const waitText = pc.live && wait > 0 ? `Turn on again in ${formatWait(wait)}` : '';
  return v(pc.state, pc.title, waitText || notice || ago, pc.live);
}

/** The force-off bar's warning for the state shown. */
export function forceOffHint(state) {
  if (state === 'asleep') return 'This loses the sleeping session.';
  if (state === 'off') return 'If the PC is asleep, its session is lost.';
  return '';
}

/**
 * The Check now button: { enabled, label }. It asks for status at once, but not
 * while a reply is awaited, nor within 15 s of the last ask, so taps can't use
 * up the day's status messages. Off whenever an ask couldn't be sent or heard.
 */
export function checkNow({ model, now, connected, lastAsk, holdUntil }) {
  const waiting = model.askAt !== null && now - model.askAt < REPLY_WAIT_MS;
  const enabled = connected && !waiting && !model.offline && !model.dailyStop && !model.pending && !model.startingUp
    && (holdUntil === null || now >= holdUntil)
    && (lastAsk === null || now - lastAsk >= CHECK_GAP_MS);
  return { enabled, label: waiting ? 'Checking…' : 'Check now' };
}

/**
 * Whether the force-off hold may start. The spec allows it whatever the status
 * shows, since a frozen PC often stops answering; only not offline (it can't
 * be sent), and not while a force off is already under way.
 */
const NO_HOLD = ['offline', 'stopping'];
export const holdable = (state) => !NO_HOLD.includes(state);

// ---- When to ask for status ----------------------------------------------

export const FIRST_ASK_FRESH_MS = 30_000;
export const ASK_EVERY_MS = 60_000;
export const IDLE_PAUSE_MS = 5 * 60_000;

export const isIdle = (now, lastTouch) => now - lastTouch >= IDLE_PAUSE_MS;

/**
 * Whether to post a `status` ask now. lastAsk is null right after the app
 * opens or becomes visible; then a reply under 30 s old is enough. After that,
 * every 60 s while visible, connected and not idle.
 */
export function askDue({ now, connected, lastAsk, lastStatusAt, lastTouch, holdUntil }) {
  if (!connected || isIdle(now, lastTouch) || (holdUntil !== null && now < holdUntil)) return false;
  if (lastAsk === null) return lastStatusAt === null || now - lastStatusAt >= FIRST_ASK_FRESH_MS;
  return now - lastAsk >= ASK_EVERY_MS;
}

/** EventSource reconnects: 2, 4, 8 … 60 s. */
export const reconnectDelayMs = (attempt) => Math.min(60_000, 2000 * 2 ** attempt);

// ---- Daily cap ------------------------------------------------------------

export const STATUS_CAP = 70;
export const TOTAL_CAP = 100;

export const utcDay = (ms) => new Date(ms).toISOString().slice(0, 10);

export function nextUtcMidnight(ms) {
  const d = new Date(ms);
  return Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate() + 1);
}

/**
 * When a `limit` reply's pause ends: the UTC midnight after the box sent it,
 * or null if that midnight has passed (the box's budget has already reset).
 */
export function limitUntil(st, nowMs) {
  const until = nextUtcMidnight(st.t * 1000);
  return until > nowMs ? until : null;
}

/** Today's counts, starting fresh on a new UTC day. */
export function countsFor(stored, day) {
  return stored && stored.day === day && Number.isInteger(stored.status) && Number.isInteger(stored.total)
    ? stored
    : { day, status: 0, total: 0 };
}

export function canPublish(counts, kind) {
  return kind === 'status' ? counts.status < STATUS_CAP && counts.total < TOTAL_CAP : counts.total < TOTAL_CAP;
}

export function afterPublish(counts, kind) {
  return { ...counts, status: counts.status + (kind === 'status' ? 1 : 0), total: counts.total + 1 };
}

/** ntfy's 429 body: code 42908 is the daily message quota; anything else is the short-term rate. */
export function kindOf429(body) {
  return body && body.code === 42908 ? 'daily' : 'rate';
}

export const RATE_BACKOFF_MS = 60_000;
