// RigWake Timer UI: the pill beside "View screen" and its sheet. It holds the model of timer.js,
// tells it what happens, sends what it says through the link, and draws what it shows.
// app.js gives it the real link; the demo page gives it one that plays the PC.
import { fresh, newSid } from './screen-logic.js';
import {
  askText, busy, flipDay, flipRule, initialTimer, keptText, minutesOf, onceAt, onceIn, oncePlus, parseAnswer, pcClock,
  phoneClock, pillView, readKept, setText, setTime, sheetView, stepTimer, timeText,
} from './timer.js';
import * as rulesNow from './timer.js';

// New in 1.2.1. Imported by name they would stop the whole app where this file meets the kept timer.js
// of before, once, on a slow network right after a deploy.
const { MOST_MINUTES, typedMinutes } = rulesNow;

/** The sheet's own clock: how often it asks whether a wait is over. */
const TICK_MS = 200;
/** What a screen reader hears of the sheet's light. Where it is red, the note speaks. */
const SYNC_WORDS = { sending: 'Talking to the PC', kept: 'The PC has these times', failed: '' };

const nowS = () => Math.floor(Date.now() / 1000);

/** Writes only what changed: the sheet is drawn five times a second. */
function put(el, name, value) {
  if (value === null || value === false) {
    if (el.hasAttribute(name)) el.removeAttribute(name);
  } else if (el.getAttribute(name) !== String(value)) el.setAttribute(name, value);
}
const say = (el, text) => {
  if (el.textContent !== text) el.textContent = text;
};
const show = (el, on) => {
  if (el.hidden === on) el.hidden = !on;
};

/**
 * Wires the Timer. `makeLink` is timer-link.js's timerLink; `buzz` is the felt tap; `goPair` opens
 * the Screen page, which shows its Pair card to a phone that isn't paired.
 */
export function wireTimer(makeLink, { buzz = () => {}, goPair = () => location.assign('screen.html'), clock = phoneClock } = {}) {
  const $ = (id) => document.getElementById(id);
  const pill = $('timer');
  const sheet = $('timerSheet');
  // On a slow network this script can meet the kept files of an older app, once. That page must work.
  if (!pill || !sheet || !$('oncePick') || !typedMinutes) return { pcState() {} };
  const picker = $('timerClock');
  /** The note's one button. */
  const act = $('timerAct');
  const chips = [...sheet.querySelectorAll('[data-min]')];
  const once = { block: $('onceBlock'), label: $('onceLabel'), chips: $('onceChips'), run: $('onceRun'), time: $('onceTime'), plus: $('oncePlus'), cancel: $('onceCancel') };
  /** Any number of minutes, typed: the row that stands in for the quick choices. */
  const typed = { open: $('onceOther'), row: $('oncePick'), box: $('onceMinutes'), start: $('onceStart'), back: $('onceBack') };
  let typing = false;
  const rules = {
    sleep: { block: $('ruleSleep'), time: $('sleepTime'), toggle: $('sleepSwitch'), days: [...$('sleepDays').children] },
    wake: { block: $('ruleWake'), time: $('wakeTime'), toggle: $('wakeSwitch'), days: [...$('wakeDays').children] },
  };
  const controls = [...chips, typed.open, once.time, once.plus, once.cancel, ...Object.values(rules).flatMap((r) => [r.time, r.toggle, ...r.days])];

  const link = makeLink(heard);
  let model = initialTimer(readKept(link.kept()));
  /** The ids of the messages whose answer counts now. */
  let wanted = [];
  let ticker = null;
  let reads = 0;

  // ---- What happens ----

  function happen(ev) {
    const before = model.kept;
    const { model: next, send } = stepTimer(model, { at: Date.now(), ...ev });
    model = next;
    if (model.kept !== before) link.keep(model.kept && keptText(model.kept));
    if (send) post(send);
    if (model.step !== 'asking' && !busy(model)) wanted = [];
    const live = busy(model) || (model.open && !document.hidden);
    if (!live) link.hush();
    if (live && ticker === null) ticker = setInterval(() => happen({ type: 'tick' }), TICK_MS);
    if (!live && ticker !== null) {
      clearInterval(ticker);
      ticker = null;
    }
    draw();
  }

  async function post(send) {
    const sid = newSid();
    // A question may follow a change or a question with no answer: a late answer to that says it as well.
    wanted = send.y === 'ask' ? [...wanted, sid] : [sid];
    const why = await link.send((t) => {
      if (!wanted.includes(sid)) return null;
      return send.y === 'ask' ? askText(sid, t) : setText(sid, t, send.n, send.times);
    });
    if (why !== 'ok' && why !== 'dropped' && wanted.at(-1) === sid) happen({ type: 'unsent', why });
  }

  function heard(plain) {
    const message = parseAnswer(plain);
    if (!message || !wanted.includes(message.sid) || !fresh(message.t, nowS())) return;
    wanted = [];
    happen({ type: 'answer', message });
  }

  /** The Screen page may have paired anew since the last look, so it is read at every opening. */
  async function readPairing() {
    const mine = ++reads;
    const found = await link.pairing();
    if (mine === reads) happen({ type: 'paired', ...found });
  }

  // ---- Drawing ----

  function drawPill() {
    const { next, label, says } = pillView(model.kept, nowS(), clock);
    const sync = busy(model) ? 'sending' : model.unsure ? 'failed' : null;
    put(pill, 'data-next', next);
    put(pill, 'data-sync', sync);
    put(pill, 'aria-label', sync === 'failed' ? `${says}. The last change had no answer.` : says);
    say($('timerLabel'), label);
  }

  function drawTime(button, view) {
    const [hours, minutes] = view.time.split(':');
    say(button.children[0], hours);
    say(button.children[2], minutes);
    put(button, 'aria-label', view.says);
  }

  function drawRule({ block, time, toggle, days }, view) {
    put(block, 'data-on', view.on && '');
    drawTime(time, view);
    put(toggle, 'aria-checked', String(view.on));
    days.forEach((day, i) => put(day, 'aria-pressed', String(view.days[i])));
  }

  function draw() {
    drawPill();
    if (!sheet.open) return;
    const view = sheetView(model, nowS(), clock);
    put(sheet, 'data-locked', view.locked && '');
    put(sheet, 'data-sync', view.sync);
    say($('timerSync'), SYNC_WORDS[view.sync] ?? '');
    // Its place stays on the page: a screen reader may miss a line that appears together with it.
    put($('timerNote'), 'data-empty', view.note === null && '');
    say($('timerNoteText'), view.note?.text ?? '');
    say(act, view.note?.label ?? '');
    if (!view.note?.act && document.activeElement === act) $('timerDone').focus();
    show(act, Boolean(view.note?.act));
    for (const control of controls) put(control, 'aria-disabled', String(view.locked));
    put(once.block, 'data-on', view.once.running && '');
    const minutes = typedMinutes(typed.box.value);
    const wrong = typing && !view.once.running && typed.box.value !== '' && minutes === null;
    say(once.label, wrong ? `1 to ${MOST_MINUTES} minutes` : view.once.label);
    put(typed.box, 'aria-invalid', wrong && 'true');
    put(typed.start, 'aria-disabled', String(view.locked || minutes === null));
    show(once.chips, !view.once.running && !typing);
    show(typed.row, !view.once.running && typing);
    show(once.run, view.once.running);
    if (view.once.running) drawTime(once.time, view.once);
    drawRule(rules.sleep, view.sleep);
    drawRule(rules.wake, view.wake);
  }

  // ---- Taps ----

  const locked = () => sheetView(model, nowS(), clock).locked;

  /** A tap that changes the times. While the sheet is locked it does nothing. */
  function change(make) {
    if (locked()) return false;
    buzz();
    happen({ type: 'edit', times: make(model.times) });
    return true;
  }
  const changeRule = (kind, make) => change((times) => ({ ...times, [kind]: make(times[kind]) }));
  const changeOnce = (make) => change((times) => ({ ...times, once: make(times.once) }));

  /** What the phone's clock is open for: 'once', 'sleep' or 'wake'. */
  let picking = null;
  function pick(what, button) {
    if (locked()) return;
    picking = what;
    // Beside the time it is for: a wide screen opens its clock there.
    button.after(picker);
    picker.value = what === 'once' ? sheetView(model, nowS(), clock).once.time : timeText(model.times[what].at);
    try {
      picker.showPicker();
    } catch {
      // An older browser, or one that refuses: its own way in.
      picker.focus();
      picker.click();
    }
  }
  picker.addEventListener('change', () => {
    if (minutesOf(picker.value) === null) return; // The clock's own Clear.
    if (picking === 'once') {
      const at = onceAt(minutesOf(picker.value), nowS(), pcClock(model.kept, clock));
      if (at !== null) changeOnce(() => at);
    } else if (picking) changeRule(picking, (rule) => setTime(rule, picker.value));
  });

  // The button that was tapped goes with its row: the focus goes to the first of the row that comes.
  for (const chip of chips) {
    chip.addEventListener('click', () => {
      if (changeOnce(() => onceIn(Number(chip.dataset.min), nowS()))) once.time.focus();
    });
  }
  function type(on) {
    typing = on;
    typed.box.value = '';
    draw();
  }
  typed.open.addEventListener('click', () => {
    if (locked()) return;
    buzz();
    type(true);
    typed.box.focus(); // Inside the tap, so the phone opens its number keys.
  });
  typed.box.addEventListener('input', () => {
    const digits = typed.box.value.replace(/\D/g, '');
    if (digits !== typed.box.value) typed.box.value = digits;
    draw();
  });
  function startTyped() {
    const minutes = typedMinutes(typed.box.value);
    if (minutes === null || !changeOnce(() => onceIn(minutes, nowS()))) return;
    type(false);
    once.time.focus({ focusVisible: false }); // After a text box the browser would draw its ring.
  }
  typed.start.addEventListener('click', startTyped);
  // Go on the phone's keys. The page itself is never sent anywhere.
  typed.row.addEventListener('submit', (e) => {
    e.preventDefault();
    startTyped();
  });
  typed.back.addEventListener('click', () => {
    type(false);
    typed.open.focus();
  });
  once.plus.addEventListener('click', () => changeOnce((at) => oncePlus(at, nowS())));
  once.cancel.addEventListener('click', () => {
    if (changeOnce(() => null)) chips[0].focus();
  });
  once.time.addEventListener('click', () => pick('once', once.time));
  for (const [kind, { time, toggle, days }] of Object.entries(rules)) {
    time.addEventListener('click', () => pick(kind, time));
    toggle.addEventListener('click', () => changeRule(kind, flipRule));
    days.forEach((day, i) => day.addEventListener('click', () => changeRule(kind, (rule) => flipDay(rule, i))));
  }

  // ---- Opening and closing ----

  pill.addEventListener('click', () => {
    buzz();
    type(false); // Minutes typed and left the last time are gone.
    sheet.showModal();
    happen({ type: 'open' });
    readPairing();
  });
  function shut() {
    sheet.close();
    happen({ type: 'close' });
  }
  $('timerDone').addEventListener('click', shut);
  // The phone's Back. The browser tells it with the next drawn frame, when the sheet may be open again.
  sheet.addEventListener('close', () => {
    if (!sheet.open && model.open) happen({ type: 'close' });
  });
  sheet.addEventListener('click', (e) => {
    // Taps outside land on the dialog itself, and so do those on its own padding: check where.
    const r = sheet.getBoundingClientRect();
    const outside = e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
    if (e.target === sheet && outside) shut();
  });
  act.addEventListener('click', () => {
    const does = sheetView(model, nowS(), clock).note?.act;
    if (!does) return;
    buzz();
    if (does === 'pair') {
      goPair();
      return;
    }
    happen({ type: 'retry' });
    readPairing();
  });

  document.addEventListener('visibilitychange', () => {
    if (document.hidden) {
      happen({ type: 'hide' });
      return;
    }
    link.hush(); // A stream from before may be dead without saying so.
    happen({ type: 'back' });
    if (model.open && !busy(model)) readPairing();
  });

  draw();
  // Hidden in the page until here: with the kept script of an older app, once, no tap would do anything.
  pill.hidden = false;
  // Times of a pairing that is gone say nothing about this PC.
  if (model.kept) readPairing();

  return {
    /** The wake screen's state, at every look of its clock. The pill and the countdown move with it. */
    pcState(state) {
      // The phone is on the internet again: a stream from before may be dead without saying so.
      if (model.pc === 'offline' && state !== 'offline') link.hush();
      happen({ type: 'pc', state });
    },
  };
}
