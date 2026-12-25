// Demo driver for the RigWake app's look: every state, with no wake box and no ntfy.
// Served by wake/tools/serve-app.mjs at /?demo in place of app.js. Never deployed.
// The Timer's PC is played here too. /?demo&dev asks the development helper on this PC instead
// (wake\tools\screen.ps1 dev), which only pretends to sleep.
import { APP_VERSION, initialModel, reduce, screen, checkNow } from '/logic.js';
import { els, HAPTIC, buzz, show, showCheck, showOnly, wirePower, wireHold, wireCheck } from '/ui.js';
import { NO_TIMES, keptText, nextOf, phoneClock } from '/timer.js';
import { timerLink } from '/timer-link.js';
import { wireTimer } from '/timer-ui.js';

let model = initialModel();
let paused = false;
let timers = [];
let lastAsk = null;

// ---- The Timer's PC ----

const WEEKDAYS = 31;
const SOME_TIMES = { once: null, sleep: { on: true, at: 23 * 60 + 30, days: 127 }, wake: { on: true, at: 7 * 60 + 15, days: WEEKDAYS } };
const nowS = () => Math.floor(Date.now() / 1000);
/**
 * answers: 'yes'; 'no', it keeps its own times; 'never', as an older RigWake Screen; or 'held', a
 * limit holds each change back. unread: the phone can't read its pairing.
 */
const pc = { times: NO_TIMES, n: 0, zone: phoneClock(nowS()), answers: 'yes', paired: true, unread: false, waits: false };

function demoLink(heard) {
  const wait = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });
  let kept = null;
  return {
    pairing: async () => ({ mark: pc.paired && !pc.unread ? 'demo' : null, unread: pc.unread }),
    async send(make) {
      await wait(250);
      const text = make(nowS());
      if (text === null) return 'dropped';
      const message = JSON.parse(text);
      if (message.y === 'timer_set' && pc.answers === 'held') return 'rate';
      wait(650).then(() => {
        if (pc.answers === 'never') return;
        if (message.y === 'timer_set' && pc.answers === 'yes') {
          pc.times = { once: message.once, sleep: message.sleep, wake: message.wake };
          pc.n += 1;
          pc.waits = false;
        }
        const t = nowS();
        const next = (rule) => nextOf(rule, t, () => pc.zone);
        const sleeps = pc.waits ? t - 60 : pc.times.once ?? next(pc.times.sleep);
        heard(JSON.stringify({ y: 'timer', sid: message.sid, t, n: pc.n, ...pc.times, next_sleep: sleeps, next_wake: next(pc.times.wake), zone: pc.zone }));
      });
      return 'ok';
    },
    hush() {},
    kept: () => kept,
    keep: (text) => { kept = text; },
  };
}

const withHelper = new URLSearchParams(location.search).has('dev');
const timer = wireTimer(withHelper ? timerLink : demoLink, { buzz: () => buzz(HAPTIC.press) });

/** The PC on, and the Timer's PC as given; everything else as at the start. */
function setTimer(over) {
  Object.assign(pc, { times: SOME_TIMES, zone: phoneClock(nowS()), answers: 'yes', paired: true, unread: false, waits: false }, over);
  STATES.On();
}

const status = (pc, ph = 'idle', r = '') => ({ v: 1, pc, ph, r, t: 0, n: '0000000000000000', s: '' });
const fromStatus = (pc, ph, r) => reduce(initialModel(), { type: 'status', status: status(pc, ph, r), at: Date.now() });
/** The box pressed `agoMs` ago, and has said `pc, ph, r` just now. */
const afterPress = (agoMs, pc, ph, r) => reduce(
  reduce(initialModel(), { type: 'status', status: status('off', 'starting'), at: Date.now() - agoMs }),
  { type: 'status', status: status(pc, ph, r), at: Date.now() },
);

function set(next, options = {}) {
  for (const t of timers) clearTimeout(t);
  timers = [];
  model = next;
  paused = Boolean(options.paused);
  showOnly(els.main);
  render();
}

function later(ms, step) {
  timers.push(setTimeout(step, ms));
}

function render() {
  const now = Date.now();
  const view = screen(model, now, { paused });
  show(view);
  showCheck(checkNow({ model, now, connected: true, lastAsk, holdUntil: null }));
  timer.pcState(view.state);
}

const STATES = {
  Off: () => set(fromStatus('off')),
  Asleep: () => set(fromStatus('asleep')),
  On: () => set(fromStatus('on')),
  'Checking…': () => set(reduce(initialModel(), { type: 'asked', at: Date.now() })),
  'Starting…': () => set(fromStatus('off', 'starting')),
  'Turning off…': () => set(fromStatus('on', 'stopping')),
  "Didn't start": () => set(fromStatus('off', 'failed', 'didnt_start')),
  "Didn't start, wait": () => set(afterPress(120_000, 'off', 'failed', 'didnt_start')),
  'Wait after a press': () => set(afterPress(130_000, 'off', 'idle', 'cooldown')),
  "Can't check": () => set(fromStatus('unknown', 'idle', 'cant_check')),
  'Not answering': () => set(reduce(initialModel(), { type: 'asked', at: Date.now() - 16_000 })),
  'No internet': () => set(reduce(fromStatus('off'), { type: 'offline' })),
  Paused: () => set(fromStatus('asleep'), { paused: true }),
  'Daily limit': () => set(reduce(fromStatus('off'), { type: 'daily_stop' })),
  'Not checked': () => set(reduce(initialModel(), { type: 'daily_stop' })),
  'Out of messages': () => set(reduce(fromStatus('off'), { type: 'daily_stop', all: true })),
  'Already on': () => set(fromStatus('on', 'idle', 'already_on')),
  Pairing: () => {
    els.root.dataset.state = 'pairing';
    showOnly(els.pair);
  },
  'Info sheet': () => {
    els.infoSent.textContent = '12 of 100';
    els.infoVersion.textContent = APP_VERSION;
    els.info.showModal();
  },
  // The Timer's: open its sheet after the pick.
  'Timer: times set': () => setTimer({}),
  'Timer: sleep waits': () => setTimer({ times: { ...SOME_TIMES, once: nowS() - 60 }, waits: true }),
  'Timer: other zone': () => setTimer({ zone: pc.zone + 60 }),
  'Timer: PC says no': () => setTimer({ answers: 'no' }),
  'Timer: no answer': () => setTimer({ answers: 'never' }),
  'Timer: change held back': () => setTimer({ answers: 'held' }),
  'Timer: not paired': () => setTimer({ paired: false }),
  'Timer: pairing unread': () => setTimer({ unread: true }),
};

// Turn on: the box checks (2.5 s), presses, and Windows comes up (4 s).
wirePower(() => {
  set(reduce(model, { type: 'sent', kind: 'on', at: Date.now() }));
  later(2500, () => {
    model = reduce(model, { type: 'status', status: status('off', 'starting'), at: Date.now() });
    render();
  });
  later(6500, () => {
    model = reduce(model, { type: 'status', status: status('on'), at: Date.now() });
    render();
  });
});

// Force off: the box holds the button (1.5 s), and the PC goes off (3 s later).
wireHold(() => {
  set(reduce(model, { type: 'sent', kind: 'off', at: Date.now() }));
  later(1500, () => {
    model = reduce(model, { type: 'status', status: status('on', 'stopping'), at: Date.now() });
    render();
  });
  later(4500, () => {
    model = reduce(model, { type: 'status', status: status('off'), at: Date.now() });
    render();
  });
});

// Check now: the box answers in 1.5 s with what it already said.
wireCheck(() => {
  lastAsk = Date.now();
  model = reduce(model, { type: 'asked', at: lastAsk });
  render();
  later(1500, () => {
    const st = model.status ?? status('off');
    model = reduce(model, { type: 'status', status: { ...st, r: '' }, at: Date.now() });
    render();
  });
});

els.infoClose.addEventListener('click', () => els.info.close());
els.pairBack.addEventListener('click', () => STATES.Off());
els.scanButton.addEventListener('click', () => {
  els.pairMsg.textContent = 'The demo has no scanner.';
});

// The state picker.
const toggle = document.createElement('button');
toggle.type = 'button';
toggle.className = 'demo-toggle';
toggle.textContent = 'States';
const panel = document.createElement('div');
panel.className = 'demo-panel';
panel.hidden = true;
for (const [name, go] of Object.entries(STATES)) {
  const b = document.createElement('button');
  b.type = 'button';
  b.textContent = name;
  b.addEventListener('click', () => {
    panel.hidden = true;
    go();
  });
  panel.append(b);
}
toggle.addEventListener('click', () => {
  panel.hidden = !panel.hidden;
});
document.body.append(toggle, panel);

setInterval(render, 1000);
// For a picture, with no picker in it: &look=on shows the PC on, &look=timer the Timer's sheet too.
const look = new URLSearchParams(location.search).get('look');
if (look === 'on' || look === 'timer') {
  toggle.hidden = true;
  setTimer({ times: { ...SOME_TIMES, once: nowS() + 45 * 60 } });
  document.getElementById('timer').click();
  if (look === 'on') setTimeout(() => document.getElementById('timerDone').click(), 1500);
} else {
  STATES.Off();
}
