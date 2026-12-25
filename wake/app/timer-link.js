// RigWake Timer link: how the Timer's messages reach RigWake Screen on the PC, and its answers the
// phone. It uses the Screen page's pairing, sealing and daily count, all from screen-logic.js.
// It publishes through the app's own relay and listens at ntfy.sh, as both pages do.
// No key, channel name or message text is ever logged or put on the page.
import {
  DEV_BOND, PUBLISH_WAIT_MS, RATE_BACKOFF_MS, afterSend, countsFor, deriveKeys, kindOf429, maySend, open, recordKind, seal,
  startDelayMs, utcDay, withDailyStop,
} from './screen-logic.js';

const RELAY = '/api/relay';
/** The last times the PC confirmed. */
const KEPT_KEY = 'rigwake.timer';
/** Today's count of screen messages: one count with the Screen page. */
const COUNTS_KEY = 'rigwake.screenCounts';

/** The Screen page's key store (screen.js): one database, one object store, one record. */
const DB_NAME = 'rigwake-screen';
const DB_STORE = 'pairing';
const DB_RECORD = 'pairing';
/** A key store that hasn't answered in this time counts as one that can't be read. */
const STORE_WAIT_MS = 3_000;

const sleep = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });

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

async function readStored() {
  const db = await openStore();
  try {
    return await new Promise((resolve, reject) => {
      const tx = db.transaction(DB_STORE, 'readonly');
      const request = tx.objectStore(DB_STORE).get(DB_RECORD);
      tx.oncomplete = () => resolve(request.result);
      tx.onerror = () => reject(tx.error);
      tx.onabort = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}

const PATH_SAFE = /^[A-Za-z0-9_-]{1,64}$/;
/** True for a bonded record as the Screen page stores it. The helper hears the Timer from no other. */
const isBonded = (record) => recordKind(record) === 'done' &&
  record.up instanceof CryptoKey && record.down instanceof CryptoKey &&
  [record.u, record.d].every((name) => typeof name === 'string' && PATH_SAFE.test(name)) && record.u !== record.d;

/** The message of one event on the stream, or null. */
function bodyOf(data) {
  try {
    const { message } = JSON.parse(data);
    return typeof message === 'string' ? message : null;
  } catch {
    return null;
  }
}

/**
 * The link. `heard` gets every message the PC sends, opened. On this PC's own address with ?dev it
 * is the development one, as on the Screen page: the public development bond, the stand-in for
 * ntfy, and nothing stored.
 */
export function timerLink(heard) {
  const dev = location.hostname === '127.0.0.1' && new URLSearchParams(location.search).has('dev');
  const ntfy = dev ? '/dev-ntfy' : 'https://ntfy.sh';

  let pair = null;
  /** The stream: { source, wasOpen, opened, close }. */
  let stream = null;
  let rateUntil = 0;
  let lastT = null;
  let turn = Promise.resolve();
  let reading = Promise.resolve();
  /** The page's own copies, for where storage is off, and for development. */
  let countsHere = null;
  let keptHere = null;

  // ---- The pairing ----

  async function bond() {
    if (dev) return { ...(await deriveKeys(DEV_BOND.b)), u: DEV_BOND.u, d: DEV_BOND.d, bonded: true };
    const late = sleep(STORE_WAIT_MS).then(() => { throw new Error('late'); });
    return Promise.race([readStored(), late]);
  }

  /**
   * Reads the pairing anew: { mark, unread }. The mark tells one pairing from another, and is null
   * for none; it is a piece of a channel's name, too short to find the channel by. unread: the
   * store can't be read, so nothing is known.
   */
  async function pairing() {
    let found = null;
    let unread = false;
    try {
      found = await bond();
    } catch {
      unread = true;
    }
    const next = isBonded(found) ? found : null;
    if (pair?.d !== next?.d) hush();
    pair = next;
    return { mark: pair ? pair.u.slice(4, 12) : null, unread };
  }

  // ---- Listening ----

  /** Opens the stream if it isn't open. True once it is; false if it can't be, or was closed first. */
  function listen() {
    // One that dropped and is only connecting again would miss an answer that comes before it is back.
    if (stream?.wasOpen && stream.source.readyState !== 1) hush();
    if (stream) return stream.opened;
    const source = new EventSource(`${ntfy}/${pair.d}/sse`);
    const key = pair.down;
    let settle;
    const mine = { source, wasOpen: false, opened: new Promise((resolve) => { settle = resolve; }), close: () => { source.close(); settle(false); } };
    stream = mine;
    // ntfy also sends an event named open: the second one changes nothing.
    source.onopen = () => {
      mine.wasOpen = true;
      settle(true);
    };
    // A stream that dropped links again by itself, unless the browser has given it up (2, closed).
    source.onerror = () => {
      if (stream === mine && (!mine.wasOpen || source.readyState === 2)) hush();
    };
    source.onmessage = (event) => {
      reading = reading.then(async () => {
        const body = bodyOf(event.data);
        const plain = body === null ? null : await open(key, 'down', body);
        if (plain !== null && stream === mine) heard(plain);
      }).catch(() => {});
    };
    return mine.opened;
  }

  function hush() {
    const old = stream;
    stream = null;
    old?.close();
  }

  // ---- Sending ----

  function readCounts(wall) {
    const day = utcDay(wall);
    const here = countsFor(countsHere, day);
    if (dev) return here;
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
    if (dev) return;
    try {
      localStorage.setItem(COUNTS_KEY, JSON.stringify(counts));
    } catch {
      // Not stored: the copy above still counts until the page is closed.
    }
  }

  /**
   * Waits for a later second than the last message's. A browser's timer may end a moment early, so it
   * looks again. Not much longer than a second in all: a clock set back can't hold a message up.
   */
  async function laterSecond() {
    const until = performance.now() + 1_100;
    for (;;) {
      const wait = Math.min(startDelayMs(lastT, Date.now()), until - performance.now());
      if (!(wait > 0)) return;
      await sleep(wait);
    }
  }

  /**
   * The message's text, with a second of its own. The PC refuses a message that isn't newer than the
   * last one, and `t` is in whole seconds: so one after the other, also where two waited together.
   */
  function inTurn(make) {
    const text = turn.then(async () => {
      await laterSecond();
      const t = Math.floor(Date.now() / 1000);
      const made = make(t);
      if (made !== null) lastT = t;
      return made;
    });
    turn = text.catch(() => {});
    return text;
  }

  /**
   * Seals and posts one message, once the stream is open to hear its answer. `make` gets the
   * message's time and gives its text, or null when it isn't wanted any more. Says 'ok'; 'dropped';
   * 'cap', 'daily' or 'rate' when it was held back; 'publish' when it can't be known to have arrived.
   */
  async function send(make) {
    const { up, u } = pair ?? {};
    if (!up) return 'publish';
    const may = rateUntil > Date.now() ? 'rate' : maySend(readCounts(Date.now()), Date.now());
    if (may !== 'ok') return may;
    if (!(await listen())) return 'publish';
    const text = await inTurn(make);
    if (text === null) return 'dropped';
    const body = await seal(up, 'up', text);
    if (body === null) return 'publish';
    saveCounts(afterSend(readCounts(Date.now()))); // Counted when it is sent, whether or not it arrives.
    // keepalive: a change made as the app leaves the screen still goes out.
    const init = { method: 'POST', body, cache: 'no-store', referrerPolicy: 'no-referrer', keepalive: true, signal: AbortSignal.timeout(PUBLISH_WAIT_MS) };
    try {
      const response = await (dev ? fetch(`${ntfy}/${u}`, init) : fetch(RELAY, { ...init, headers: { 'X-Rws-Channel': u } }));
      if (response.status !== 429) return response.ok ? 'ok' : 'publish';
      const kind = kindOf429(await response.json().catch(() => null));
      if (kind === 'daily') saveCounts(withDailyStop(readCounts(Date.now()), Date.now()));
      else rateUntil = Date.now() + RATE_BACKOFF_MS;
      return kind;
    } catch {
      return 'publish';
    }
  }

  // ---- What is kept ----

  /** The text kept last, or null. */
  function kept() {
    if (dev) return keptHere;
    try {
      return localStorage.getItem(KEPT_KEY);
    } catch {
      return null;
    }
  }

  /** Keeps a text; null takes it away. */
  function keep(text) {
    keptHere = text;
    if (dev) return;
    try {
      if (text === null) localStorage.removeItem(KEPT_KEY);
      else localStorage.setItem(KEPT_KEY, text);
    } catch {
      // Not stored: the pill starts empty at the next visit, until the sheet is opened.
    }
  }

  return { pairing, hush, send, kept, keep };
}
