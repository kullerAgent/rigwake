// RigWake app: the ntfy connection, the clock, storage and the pairing scanner.
// Decisions live in logic.js; what the user sees and touches lives in ui.js.
import {
  APP_VERSION, base64urlToBytes, bytesToHex, parsePairingCode, importKey, signCommand, verifyStatus,
  acceptStatus, rememberNonce, initialModel, reduce, screen, askDue, isIdle, checkNow,
  reconnectDelayMs, utcDay, nextUtcMidnight, countsFor, canPublish, afterPublish, kindOf429, limitUntil,
  RATE_BACKOFF_MS, TOTAL_CAP,
} from './logic.js';
import { els, HAPTIC, buzz, show, showCheck, resetView, showOnly, wirePower, wireHold, wireCheck } from './ui.js';
import { timerLink } from './timer-link.js';
import { wireTimer } from './timer-ui.js';
import './view-link.js'; // Before the page shows: a tap on View screen without it would only lead back here.

const NTFY = 'https://ntfy.sh';
/**
 * Where the app publishes: its own site's relay, which passes each command on to ntfy.sh. Since
 * 2026-12-16 ntfy.sh refuses messages published from web pages on other sites. The app still
 * listens at ntfy.sh directly.
 */
const RELAY = '/api/relay';
const STORE = { pairing: 'rigwake.pairing', counts: 'rigwake.counts', stopUntil: 'rigwake.stopUntil' };
/** A stream that stayed open this long resets the reconnect backoff. */
const STEADY_MS = 60_000;
/** A tap this soon after waking the paused screen only refreshes it. */
const WAKE_TAP_MS = 1000;

// ---- Storage ----

function load(name) {
  try {
    return JSON.parse(localStorage.getItem(name));
  } catch {
    return null;
  }
}
const save = (name, value) => localStorage.setItem(name, JSON.stringify(value));

// ---- State ----

let pairing = parsePairingCode(load(STORE.pairing)?.code ?? '');
let key = null;
let model = initialModel();
let newestT = null;
let seen = [];
let source = null;
let connected = false;
let reconnectAttempt = 0;
let reconnectTimer = null;
let openedAt = 0;
let ticker = null;
let lastAsk = null;
let lastTouch = Date.now();
let wokeAt = 0;
let rateUntil = 0;
let messages = Promise.resolve();
/** The Timer has its own link, to the helper on the PC. From here it only gets the PC's state. */
const timer = wireTimer(timerLink, { buzz: () => buzz(HAPTIC.press) });

const holdUntil = () => Math.max(rateUntil, load(STORE.stopUntil) ?? 0) || null;
const checkState = (now) => checkNow({ model, now, connected, lastAsk, holdUntil: holdUntil() });

function render() {
  if (!key || els.main.hidden) return;
  const now = Date.now();
  const view = screen(model, now, { paused: isIdle(now, lastTouch) });
  show(view);
  showCheck(checkState(now));
  timer.pcState(view.state);
}

function dispatch(ev) {
  model = reduce(model, ev);
  render();
}

// ---- ntfy: the status stream ----

function openStream() {
  if (source || document.hidden || !pairing) return;
  clearTimeout(reconnectTimer);
  source = new EventSource(`${NTFY}/${pairing.s}/sse?since=2m`);
  // ntfy also sends a named `open` event, so this can run twice; tick() asks at most once.
  source.addEventListener('open', () => {
    connected = true;
    openedAt = Date.now();
    if (model.offline) dispatch({ type: 'online' });
    tick();
  });
  source.addEventListener('message', (e) => {
    messages = messages.then(() => onMessage(e.data)).catch(() => {});
  });
  source.addEventListener('error', () => {
    // Back off afresh only after a stream that lasted, so one that drops at once waits longer each time.
    if (connected && Date.now() - openedAt >= STEADY_MS) reconnectAttempt = 0;
    closeStream();
    if (!document.hidden) reconnectTimer = setTimeout(openStream, reconnectDelayMs(reconnectAttempt++));
  });
}

function closeStream() {
  clearTimeout(reconnectTimer);
  source?.close();
  source = null;
  connected = false;
}

async function onMessage(data) {
  let event;
  try {
    event = JSON.parse(data);
  } catch {
    return;
  }
  if (event?.event !== 'message' || typeof event.message !== 'string') return;
  const st = await verifyStatus(key, event.message);
  if (!st) return;
  const decision = acceptStatus(st, { nowS: Math.floor(Date.now() / 1000), newestT, seen });
  if (decision === 'ignore') return;
  seen = rememberNonce(seen, st.n);
  if (decision === 'starting_up') {
    dispatch({ type: 'starting_up', at: Date.now() });
    return;
  }
  newestT = st.t;
  const now = Date.now();
  // Timed from when the box sent it, so a reply replayed by since=2m doesn't look fresh.
  dispatch({ type: 'status', status: st, at: Math.min(now, st.t * 1000) });
  if (st.r === 'limit') {
    const until = limitUntil(st, now);
    if (until) {
      save(STORE.stopUntil, until);
      dispatch({ type: 'daily_stop' });
    }
  }
}

// ---- ntfy: publishing ----

/** all: every message is used up today, not just the status asks. */
function stopUntilMidnight(all) {
  save(STORE.stopUntil, nextUtcMidnight(Date.now()));
  dispatch({ type: 'daily_stop', all });
}

/**
 * Signs and posts one message. Returns true if ntfy took it. A failed status
 * ask clears the reply clock (no reply is coming); a failed on or off says why.
 */
async function publish(kind) {
  const now = Date.now();
  const counts = countsFor(load(STORE.counts), utcDay(now));
  const failed = (why) => dispatch(kind === 'status' ? { type: 'ask_failed' } : { type: 'send_failed', why, at: Date.now() });
  if (!canPublish(counts, kind)) {
    const all = counts.total >= TOTAL_CAP;
    if (kind === 'status' || all) stopUntilMidnight(all);
    failed('cap');
    return false;
  }
  // Counted before the await, so two quick publishes can't both read the old count.
  save(STORE.counts, afterPublish(counts, kind));
  const nonce = bytesToHex(crypto.getRandomValues(new Uint8Array(8)));
  const body = await signCommand(key, kind, Math.floor(now / 1000), nonce);
  let response;
  try {
    // The relay is on the app's own site, so its header needs no preflight. The channel goes in
    // the header, never in an address.
    response = await fetch(RELAY, {
      method: 'POST', body, headers: { 'X-Rws-Channel': pairing.c }, cache: 'no-store', referrerPolicy: 'no-referrer',
    });
  } catch {
    dispatch(kind === 'status' ? { type: 'offline' } : { type: 'send_failed', why: 'offline', at: Date.now() });
    return false;
  }
  if (response.status === 429) {
    // The relay's 429 is always empty, so it reads as the short-term limit: ntfy's daily limit
    // there counts strangers too, and must not stop this phone until midnight.
    const daily = kindOf429(await response.json().catch(() => null)) === 'daily';
    if (daily) stopUntilMidnight(true);
    else rateUntil = Date.now() + RATE_BACKOFF_MS;
    failed(daily ? 'cap' : 'limited');
    return false;
  }
  if (!response.ok) {
    failed('offline');
    return false;
  }
  if (model.offline) dispatch({ type: 'online' });
  return true;
}

function askStatus() {
  lastAsk = Date.now();
  dispatch({ type: 'asked', at: lastAsk });
  publish('status');
}

function send(kind) {
  dispatch({ type: 'sent', kind, at: Date.now() });
  publish(kind);
}

// ---- The clock ----

function tick() {
  const now = Date.now();
  const stopUntil = load(STORE.stopUntil);
  if (model.dailyStop && (stopUntil === null || now >= stopUntil)) dispatch({ type: 'new_day' });
  if (askDue({ now, connected, lastAsk, lastStatusAt: model.statusAt, lastTouch, holdUntil: holdUntil() })) {
    askStatus();
  }
  render();
}

function startClock() {
  clearInterval(ticker);
  ticker = setInterval(tick, 1000);
}

function stopClock() {
  clearInterval(ticker);
  ticker = null;
}

/** Any touch counts as activity; a touch after the 5-minute pause asks again at once. */
function touched() {
  const now = Date.now();
  const wasIdle = isIdle(now, lastTouch);
  lastTouch = now;
  if (wasIdle && !els.main.hidden) {
    wokeAt = now;
    lastAsk = null;
    tick();
  }
}

// ---- Info sheet ----

els.brand.addEventListener('click', () => {
  const counts = countsFor(load(STORE.counts), utcDay(Date.now()));
  els.infoSent.textContent = `${counts.total} of ${TOTAL_CAP}`;
  els.infoVersion.textContent = APP_VERSION;
  els.info.showModal();
});
els.infoClose.addEventListener('click', () => els.info.close());
els.info.addEventListener('click', (e) => {
  // Backdrop taps land on the dialog itself, and so do taps on the sheet's own padding: check where.
  const r = els.info.getBoundingClientRect();
  const outside = e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
  if (e.target === els.info && outside) els.info.close();
});
els.pairAgain.addEventListener('click', () => {
  els.info.close();
  showPairing(true);
});

// ---- Pairing ----

let camera = null;
/** Bumped on every start and stop, so a scan that was given up knows to stop. */
let scanRun = 0;
let scanStarting = false;

function showPairing(canGoBack) {
  stopCamera();
  closeStream();
  stopClock();
  els.root.dataset.state = 'pairing';
  els.pairMsg.textContent = '';
  els.pairBack.hidden = !canGoBack;
  showOnly(els.pair);
}

/** Stops the camera, and makes any scan still starting or looking give up. */
function stopCamera() {
  scanRun++;
  for (const track of camera?.getTracks() ?? []) track.stop();
  camera = null;
  els.video.srcObject = null;
}

/** A second tap while the camera starts or runs does nothing. */
async function scan() {
  if (scanStarting || camera) return;
  scanStarting = true;
  try {
    await startScanner();
  } finally {
    scanStarting = false;
  }
}

async function startScanner() {
  const run = ++scanRun;
  if (!('BarcodeDetector' in window) || !(await BarcodeDetector.getSupportedFormats()).includes('qr_code')) {
    els.pairMsg.textContent = "This browser can't scan codes. Open RigWake in Chrome.";
    return;
  }
  let stream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: { ideal: 'environment' } }, audio: false });
  } catch {
    els.pairMsg.textContent = 'RigWake needs the camera to scan the code. Allow it in Chrome, then try again.';
    return;
  }
  if (run !== scanRun || document.hidden) {
    // Given up while the camera was starting: let it go at once.
    for (const track of stream.getTracks()) track.stop();
    return;
  }
  camera = stream;
  showOnly(els.scanner);
  els.root.dataset.state = 'scanning';
  els.scanMsg.textContent = 'Getting the scanner ready…';
  els.scanCancel.focus();
  els.video.srcObject = camera;
  await els.video.play().catch(() => {});
  const detector = new BarcodeDetector({ formats: ['qr_code'] });
  let ready = false;
  const look = async () => {
    if (run !== scanRun) return;
    try {
      const codes = await detector.detect(els.video);
      if (run !== scanRun) return;
      if (!ready) {
        ready = true;
        els.scanMsg.textContent = 'Point at the code in RigWake Setup.';
      }
      for (const code of codes) {
        const found = parsePairingCode(code.rawValue);
        if (found) {
          paired(code.rawValue, found);
          return;
        }
        els.scanMsg.textContent = "That's not a RigWake pairing code.";
      }
    } catch {
      // The video isn't ready yet: look again.
    }
    setTimeout(look, 150);
  };
  look();
}

async function paired(code, found) {
  stopCamera();
  save(STORE.pairing, { code });
  pairing = found;
  buzz(HAPTIC.on);
  try {
    await navigator.storage?.persist?.();
  } catch {
    // Not granted: the pairing still works, but Android may clear it when storage runs low.
  }
  showMain();
}

els.scanButton.addEventListener('click', scan);
els.scanCancel.addEventListener('click', () => {
  stopCamera();
  showPairing(Boolean(pairing));
});
els.pairBack.addEventListener('click', showMain);

// ---- Start ----

async function showMain() {
  if (!pairing) {
    showPairing(false);
    return;
  }
  stopCamera();
  closeStream(); // A stream left from an earlier pairing would listen on the old channel.
  key = await importKey(base64urlToBytes(pairing.k));
  const now = Date.now();
  model = reduce(initialModel(), { type: 'opened', at: now });
  if (!navigator.onLine) model = reduce(model, { type: 'offline' });
  if ((load(STORE.stopUntil) ?? 0) > now) {
    model = reduce(model, { type: 'daily_stop', all: countsFor(load(STORE.counts), utcDay(now)).total >= TOTAL_CAP });
  }
  newestT = null;
  seen = [];
  lastAsk = null;
  lastTouch = now;
  reconnectAttempt = 0;
  resetView();
  showOnly(els.main);
  render();
  openStream();
  startClock();
}

wirePower(() => send('on'), () => Date.now() - wokeAt < WAKE_TAP_MS);
wireHold(() => send('off'));
// Checked again at the tap: the button shows the state of up to a second ago.
// A tap that wakes the paused screen has already asked, so it's disabled by then.
wireCheck(() => {
  if (checkState(Date.now()).enabled) askStatus();
  else render();
});

document.addEventListener('visibilitychange', () => {
  if (document.hidden && (camera || scanStarting)) {
    // Never leave the camera on in the background.
    stopCamera();
    if (!els.scanner.hidden) showPairing(Boolean(pairing));
  }
  if (!key || els.main.hidden) return;
  if (document.hidden) {
    closeStream();
    stopClock();
  } else {
    const now = Date.now();
    lastAsk = null;
    lastTouch = now;
    reconnectAttempt = 0;
    dispatch({ type: 'opened', at: now });
    openStream();
    startClock();
    tick();
  }
});
document.addEventListener('pointerdown', touched, { capture: true });
addEventListener('offline', () => dispatch({ type: 'offline' }));
addEventListener('online', () => {
  dispatch({ type: 'online' });
  if (!key || els.main.hidden) return; // The pair screens open their own stream later.
  dispatch({ type: 'opened', at: Date.now() });
  closeStream();
  reconnectAttempt = 0;
  openStream();
});

if ('serviceWorker' in navigator) navigator.serviceWorker.register('sw.js').catch(() => {});
showMain();
