// RigWake UI: what the user sees and touches. No network and no storage.
// app.js feeds it views from logic.screen(); the scratch demo page feeds it the same views.
import { forceOffHint, holdable } from './logic.js';

const $ = (id) => document.getElementById(id);

export const els = {
  root: document.documentElement,
  main: $('main'), pair: $('pair'), scanner: $('scanner'),
  brand: $('brand'), refresh: $('refresh'), refreshLabel: $('refreshLabel'),
  status: $('title').parentElement, title: $('title'), detail: $('detail'), banner: $('banner'),
  power: $('power'), ripple: $('ripple'), hold: $('hold'), holdLabel: $('holdLabel'), holdHint: $('holdHint'),
  announce: $('announce'), scanButton: $('scanButton'), pairMsg: $('pairMsg'), pairBack: $('pairBack'),
  video: $('video'), scanMsg: $('scanMsg'), scanCancel: $('scanCancel'),
  info: $('info'), infoSent: $('infoSent'), infoVersion: $('infoVersion'), pairAgain: $('pairAgain'), infoClose: $('infoClose'),
};

const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
const HOLD_MS = 2000;
const HOLD_TICK_MS = 400;
const OUT_QUART = 'cubic-bezier(0.25, 1, 0.5, 1)';
const OUT_EXPO = 'cubic-bezier(0.16, 1, 0.3, 1)';

/** Vibration patterns in ms. Every pulse stays at 30 ms or less (Android's guidance). */
export const HAPTIC = {
  press: 10,
  refuse: [12, 70, 12],
  on: [10, 50, 20],
  holdTick: 8,
  holdDone: [20, 40, 30],
};

export function buzz(pattern) {
  if (navigator.vibrate) navigator.vibrate(pattern);
}

/** Restarts a one-shot CSS animation class. */
function play(el, className) {
  el.classList.remove(className);
  void el.offsetWidth;
  el.classList.add(className);
}

for (const el of [els.power, els.hold, els.ripple]) {
  el.addEventListener('animationend', () => el.classList.remove('no', 'go', 'done'));
}

function refuse(el) {
  play(el, 'no');
  buzz(HAPTIC.refuse);
}

export function showOnly(section) {
  for (const el of [els.main, els.pair, els.scanner]) el.hidden = el !== section;
}

// ---- The status view ----

let shown = null;
let swap = 0;
let fading = false;

export const currentView = () => shown;

/** Forget the last view, so the next one shows without animation. */
export function resetView() {
  shown = null;
}

function setText(view) {
  els.title.textContent = view.title;
  els.title.classList.toggle('long', view.title.length > 6);
  els.detail.textContent = view.detail;
  els.banner.textContent = view.banner;
  els.banner.hidden = !view.banner;
}

/** Fades the status text out, swaps it, and fades it back in. The colors change at once underneath. */
function crossfade(view) {
  const id = ++swap;
  if (reducedMotion.matches || typeof els.status.animate !== 'function') {
    fading = false; // Reduced motion may have been switched on mid-fade.
    setText(view);
    return;
  }
  for (const a of els.status.getAnimations()) a.cancel();
  fading = true;
  const out = els.status.animate(
    [{ opacity: 1, translate: '0 0' }, { opacity: 0, translate: '0 -6px' }],
    { duration: 140, easing: OUT_QUART, fill: 'forwards' },
  );
  out.finished.then(() => {
    if (id !== swap) return;
    fading = false;
    setText(shown);
    els.status.animate(
      [{ opacity: 0, translate: '0 10px' }, { opacity: 1, translate: '0 0' }],
      { duration: 460, easing: OUT_EXPO },
    );
    out.cancel();
  }, () => {});
}

/** Shows a view from logic.screen(). Animates and announces only when the state changes. */
export function show(view) {
  const changed = !shown || shown.state !== view.state || shown.title !== view.title;
  const first = !shown;
  const was = shown;
  shown = view;
  els.root.dataset.state = view.state;
  els.power.setAttribute('aria-disabled', String(!view.live));
  els.power.setAttribute('aria-label', view.live ? 'Turn on' : `${view.title}. Turn on isn't available now.`);
  els.hold.setAttribute('aria-disabled', String(!holdable(view.state)));
  els.holdHint.textContent = forceOffHint(view.state);
  if (!changed) {
    if (!fading) setText(view);
    return;
  }
  if (first) setText(view);
  else crossfade(view);
  els.announce.textContent = `${view.title}. ${view.detail}`;
  // The ripple marks the PC coming on after a press, not opening the app on a PC already on.
  if (was && view.state === 'on' && (was.state === 'sending' || was.state === 'starting')) {
    play(els.ripple, 'go');
    buzz(HAPTIC.on);
  }
}

// ---- Check now ----

/** Shows logic.checkNow()'s { enabled, label }. */
export function showCheck(check) {
  els.refreshLabel.textContent = check.label;
  els.refresh.setAttribute('aria-disabled', String(!check.enabled));
  els.refresh.classList.toggle('busy', check.label !== 'Check now');
}

/** onCheck runs only while the button is enabled; other taps do nothing. */
export function wireCheck(onCheck) {
  els.refresh.addEventListener('click', () => {
    if (els.refresh.getAttribute('aria-disabled') === 'true') return;
    buzz(HAPTIC.press);
    onCheck();
  });
}

// ---- The big button ----

/**
 * onTurnOn runs only when the shown view is live; otherwise the button shakes.
 * A tap that isWaking() says woke the paused screen only refreshes it.
 */
export function wirePower(onTurnOn, isWaking = () => false) {
  const release = () => els.power.classList.remove('pressed');
  els.power.addEventListener('pointerdown', () => els.power.classList.add('pressed'));
  for (const type of ['pointerup', 'pointercancel', 'pointerleave']) els.power.addEventListener(type, release);
  els.power.addEventListener('click', () => {
    if (isWaking()) return;
    if (!shown?.live) {
      refuse(els.power);
      return;
    }
    buzz(HAPTIC.press);
    onTurnOn();
  });
}

// ---- Hold to force off ----

/** onForceOff runs after a full 2 s hold. Letting go early springs the bar back. */
export function wireHold(onForceOff) {
  let timer = null;
  let ticks = null;

  const stop = () => {
    clearTimeout(timer);
    clearInterval(ticks);
    timer = ticks = null;
    els.hold.classList.remove('holding');
    els.holdLabel.textContent = 'Hold to force off';
  };

  const start = () => {
    if (timer) return;
    if (!shown || !holdable(shown.state)) {
      refuse(els.hold);
      return;
    }
    els.hold.classList.add('holding');
    els.holdLabel.textContent = 'Keep holding…';
    buzz(HAPTIC.holdTick);
    ticks = setInterval(() => buzz(HAPTIC.holdTick), HOLD_TICK_MS);
    timer = setTimeout(() => {
      stop();
      // Checked again: the screen may have gone offline or into a force off during the hold.
      if (!shown || !holdable(shown.state)) {
        refuse(els.hold);
        return;
      }
      play(els.hold, 'done');
      buzz(HAPTIC.holdDone);
      onForceOff();
    }, HOLD_MS);
  };

  els.hold.addEventListener('pointerdown', (e) => {
    els.hold.setPointerCapture(e.pointerId);
    start();
  });
  // blur: a key hold ends if focus moves away, since its keyup then lands elsewhere.
  for (const type of ['pointerup', 'pointercancel', 'lostpointercapture', 'blur']) els.hold.addEventListener(type, stop);
  els.hold.addEventListener('keydown', (e) => {
    if ((e.key === ' ' || e.key === 'Enter') && !e.repeat) {
      e.preventDefault();
      start();
    }
  });
  els.hold.addEventListener('keyup', (e) => {
    if (e.key === ' ' || e.key === 'Enter') stop();
  });
  els.hold.addEventListener('contextmenu', (e) => e.preventDefault());
}
