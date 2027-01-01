// The Timer on the wake screen: its pill beside "View screen" and its sheet, wake/app/timer-ui.js,
// run on the real markup of index.html in a small stand-in page. The link is a stand-in too: the
// test reads each message that goes out and plays the PC. Also what the page's files must hold.
// Run alone: node --test tests/wake/timer-ui.test.mjs
import { test, beforeEach, afterEach, mock } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { keptText } from '../../wake/app/timer.js';
import { wireTimer } from '../../wake/app/timer-ui.js';

const read = (name) => readFileSync(new URL(`../../wake/app/${name}`, import.meta.url), 'utf8');
const html = read('index.html');
const css = read('app.css').replace(/\/\*.*?\*\//gs, '');

// ---- A small page, made from index.html ----

const dash = (name) => name.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);
let focused = null;
/** What the page hears with the next drawn frame. */
let late = [];
const frame = () => { for (const fn of late.splice(0)) fn(); };

class El {
  constructor(tag, attrs = {}) {
    Object.assign(this, { tag, attrs: new Map(Object.entries(attrs)), nodes: [], parent: null, listeners: {}, open: false, value: '', pickers: 0 });
    this.dataset = new Proxy(this, {
      get: (el, name) => el.attrs.get(`data-${dash(name)}`),
      set: (el, name, value) => { el.attrs.set(`data-${dash(name)}`, String(value)); return true; },
      deleteProperty: (el, name) => { el.attrs.delete(`data-${dash(name)}`); return true; },
    });
  }
  get children() { return this.nodes.filter((node) => node instanceof El); }
  get id() { return this.attrs.get('id') ?? ''; }
  getAttribute(name) { return this.attrs.get(name) ?? null; }
  setAttribute(name, value) { this.attrs.set(name, String(value)); }
  removeAttribute(name) { this.attrs.delete(name); }
  hasAttribute(name) { return this.attrs.has(name); }
  toggleAttribute(name, on) { if (on) this.attrs.set(name, ''); else this.attrs.delete(name); }
  get hidden() { return this.attrs.has('hidden'); }
  set hidden(on) { this.toggleAttribute('hidden', on); }
  get textContent() { return this.nodes.map((node) => (node instanceof El ? node.textContent : node)).join(''); }
  set textContent(text) { this.nodes = [String(text)]; }
  all() { return this.children.flatMap((child) => [child, ...child.all()]); }
  querySelectorAll(selector) {
    const [, className, attr] = selector.match(/^\.([\w-]+)$|^\[([\w-]+)\]$/);
    return this.all().filter((el) => (className ? (el.getAttribute('class') ?? '').split(' ').includes(className) : el.hasAttribute(attr)));
  }
  querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
  addEventListener(type, fn) { (this.listeners[type] ??= []).push(fn); }
  fire(type, more = {}) { for (const fn of this.listeners[type] ?? []) fn({ type, target: this, clientX: 5, clientY: 5, ...more }); }
  click() { this.focus(); this.fire('click'); }
  focus() { focused = this; }
  showModal() { this.open = true; }
  /** As in Chrome: the page hears of it only with the next drawn frame. */
  close() { if (this.open) { this.open = false; late.push(() => this.fire('close')); } }
  getBoundingClientRect() { return { left: 0, right: 10, top: 0, bottom: 10 }; }
  after(el) { el.parent = this.parent; }
  showPicker() { this.pickers += 1; }
}

function pageOf(text) {
  const root = new El('#root');
  let at = root;
  for (const [, close, tag, attrs, chars] of text.replace(/<!doctype[^>]*>|<!--.*?-->/gs, '').matchAll(/<(\/?)([\w]+)((?:\s+[\w-]+(?:="[^"]*")?)*)\s*>|([^<]+)/g)) {
    if (chars !== undefined) { if (chars.trim()) at.nodes.push(chars.trim()); continue; }
    if (close) { at = at.parent; continue; }
    const el = new El(tag, Object.fromEntries([...attrs.matchAll(/([\w-]+)(?:="([^"]*)")?/g)].map((m) => [m[1], m[2] ?? ''])));
    el.parent = at;
    at.nodes.push(el);
    if (!/^(meta|link|input)$/.test(tag)) at = el;
  }
  assert.equal(at, root, 'index.html closes every tag');
  return root;
}

// ---- The PC, played by the test ----

const MON = Date.UTC(2026, 11, 21, 21) / 1000; // Monday 21:00 UTC
const rule = (on, at, days = 127) => ({ on, at, days });
const SET = { once: null, sleep: rule(true, 1410), wake: rule(true, 435, 31) };
const KEPT = keptText({ p: 'mine', n: 4, t: MON - 3600, zone: 0, times: SET });
const nowS = () => Math.floor(Date.now() / 1000);

let page;
let doc;
let pc;
const $ = (id) => page.all().find((el) => el.id === id) ?? assert.fail(`#${id} is in index.html`);
const settle = async () => { for (let i = 0; i < 5; i++) await new Promise((resolve) => { setImmediate(resolve); }); };
const wait = async (ms) => { mock.timers.tick(ms); await settle(); };
/** Whether the line above the times shows. Its place stays on the page, so a screen reader hears it fill. */
const noted = () => {
  const on = $('timerNoteText').textContent !== '';
  assert.equal($('timerNote').hasAttribute('data-empty'), !on);
  return on;
};

/** The timer on the page, with what the phone keeps. `buzzes` counts the taps that were felt. */
function start({ kept = KEPT, mark = 'mine', clock = () => 0 } = {}) {
  pc = { mark, kept, sent: [], hushed: 0, buzzes: 0, pairs: 0, plan: [] };
  const makeLink = (heard) => {
    pc.heard = heard;
    return {
      pairing: async () => ({ mark: pc.mark, unread: false }),
      send: async (make) => {
        const text = make(nowS());
        if (text === null) return 'dropped';
        pc.sent.push(JSON.parse(text));
        return pc.plan.shift() ?? 'ok';
      },
      hush: () => { pc.hushed += 1; },
      kept: () => pc.kept,
      keep: (text) => { pc.kept = text; },
    };
  };
  pc.timer = wireTimer(makeLink, { buzz: () => { pc.buzzes += 1; }, goPair: () => { pc.pairs += 1; }, clock });
  return pc.timer;
}

/** The PC answers the last message: these times are the ones it keeps now. */
async function answer(times, n, over = {}) {
  const { sid } = pc.sent.at(-1);
  pc.heard(JSON.stringify({ y: 'timer', sid, t: nowS(), n, ...times, next_sleep: null, next_wake: null, zone: 0, ...over }));
  await settle();
}

/** The sheet open and answered, on a PC that is on. */
async function opened(times = SET, options) {
  start(options).pcState('on');
  $('timer').click();
  await settle();
  await answer(times, 4);
}

beforeEach(() => {
  mock.timers.enable({ apis: ['setInterval', 'setTimeout', 'Date'], now: MON * 1000 });
  page = pageOf(html);
  late = [];
  const listeners = {};
  doc = { hidden: false, getElementById: (id) => page.all().find((el) => el.id === id) ?? null, addEventListener: (type, fn) => { (listeners[type] ??= []).push(fn); }, get activeElement() { return focused; } };
  doc.look = async (hidden) => { doc.hidden = hidden; for (const fn of listeners.visibilitychange ?? []) fn(); await settle(); };
  globalThis.document = doc;
});
afterEach(() => { mock.timers.reset(); });

// ---- The pill ----

test('the pill says "Timer" with nothing set, and never speaks of a change', () => {
  start({ kept: null });
  assert.equal($('timerLabel').textContent, 'Timer');
  assert.equal($('timer').hasAttribute('data-next'), false);
  assert.equal($('timer').hasAttribute('data-sync'), false);
  assert.equal($('timer').getAttribute('aria-label'), 'Timer');
});

test('the pill shows the next time from what the phone keeps, with no message sent', async () => {
  start();
  await settle();
  assert.equal($('timerLabel').textContent, '23:30');
  assert.equal($('timer').dataset.next, 'sleep');
  assert.equal($('timer').getAttribute('aria-label'), 'Timer. Sleeps at 23:30');
  assert.equal(pc.sent.length, 0);
  // Past it, the next look of the wake screen's clock moves it on.
  mock.timers.tick(3 * 3600_000);
  pc.timer.pcState('asleep');
  assert.equal($('timerLabel').textContent, '07:15');
  assert.equal($('timer').dataset.next, 'wake');
});

test('times kept from another pairing are forgotten as the app opens', async () => {
  start({ mark: 'another' });
  await settle();
  assert.equal(pc.kept, null);
  assert.equal($('timerLabel').textContent, 'Timer');
});

// ---- Opening the sheet ----

test('a tap on the pill opens the sheet at once, asks the PC, and takes no tap until the answer', async () => {
  start().pcState('on');
  $('timer').click();
  const sheet = $('timerSheet');
  assert.equal(sheet.open, true);
  assert.equal($('sleepTime').textContent, '23:30', 'the last confirmed times');
  await settle();
  assert.deepEqual(pc.sent.map(({ y }) => y), ['timer_ask']);
  assert.match(pc.sent[0].sid, /^[0-9a-f]{16}$/);
  assert.equal(sheet.hasAttribute('data-locked'), true);
  assert.equal(sheet.dataset.sync, 'sending');
  $('sleepSwitch').click();
  assert.equal($('sleepSwitch').getAttribute('aria-checked'), 'true');
  for (const control of ['sleepSwitch', 'sleepTime', 'wakeTime', 'onceTime', 'oncePlus', 'onceCancel']) {
    assert.equal($(control).getAttribute('aria-disabled'), 'true', control);
  }
  await answer(SET, 4);
  assert.equal(sheet.hasAttribute('data-locked'), false);
  assert.equal(sheet.dataset.sync, 'kept');
  assert.equal($('sleepSwitch').getAttribute('aria-disabled'), 'false');
});

test("only this phone's own question is answered: another id, an old answer or junk changes nothing", async () => {
  start().pcState('on');
  $('timer').click();
  await settle();
  pc.heard('{"y":"offer"}');
  await answer(SET, 9, { sid: 'ffffffffffffffff' });
  await answer(SET, 9, { t: nowS() - 61 });
  assert.equal($('timerSheet').hasAttribute('data-locked'), true);
  await answer(SET, 9);
  assert.equal($('timerSheet').hasAttribute('data-locked'), false);
});

test('an older RigWake Screen says nothing: the sheet says so and nothing else changes', async () => {
  start({ kept: null }).pcState('on');
  $('timer').click();
  await settle();
  await wait(8200);
  assert.equal($('timerNoteText').textContent, "RigWake Screen didn't answer. It may need an update.");
  assert.equal(noted(), true);
  assert.equal($('timerSheet').hasAttribute('data-locked'), true);
  assert.equal(pc.sent.length, 1);
  assert.equal(pc.kept, null);
  $('timerDone').click();
  assert.equal($('timerLabel').textContent, 'Timer');
  assert.equal($('timer').hasAttribute('data-sync'), false);
  // Its one button asks once more.
  $('timer').click();
  await settle();
  await wait(8200);
  assert.equal($('timerAct').textContent, 'Try again');
  $('timerAct').click();
  await settle();
  assert.equal(pc.sent.length, 3);
  assert.equal(noted(), false);
  assert.equal(focused, $('timerDone'), 'the focus does not stay on a button that is gone');
});

test('a phone that is not paired with the screen gets one button to the Pair card', async () => {
  start({ kept: null, mark: null }).pcState('on');
  $('timer').click();
  await settle();
  assert.equal($('timerNoteText').textContent, 'The timer needs RigWake Screen on the PC.');
  assert.equal($('timerAct').hidden, false);
  $('timerAct').click();
  assert.equal(pc.pairs, 1);
  assert.equal(pc.sent.length, 0);
});

test('a sleeping PC: the last times, dimmed, one line and no message', async () => {
  start().pcState('asleep');
  $('timer').click();
  await settle();
  assert.equal($('timerNoteText').textContent, 'The PC is asleep. Wake it to change the timer.');
  assert.equal($('timerAct').hidden, true);
  assert.equal($('wakeTime').textContent, '07:15');
  assert.equal($('ruleWake').hasAttribute('data-on'), true);
  assert.equal(pc.sent.length, 0);
});

// ---- Taps ----

test('one tap on "30 min" starts the sleep, and it goes out 1.2 s later', async () => {
  await opened();
  page.querySelectorAll('[data-min]')[0].click();
  assert.equal($('onceChips').hidden, true);
  assert.equal($('onceRun').hidden, false);
  assert.equal($('onceLabel').textContent, 'Sleeps in 30 min');
  assert.equal($('onceTime').textContent, '21:30');
  assert.equal($('onceTime').getAttribute('aria-label'), 'Sleeps at 21:30. Change the time.');
  assert.equal(focused, $('onceTime'), 'the focus does not stay on a button that is gone');
  await wait(1000);
  assert.equal(pc.sent.length, 1);
  await wait(400);
  const set = pc.sent.at(-1);
  assert.deepEqual({ y: set.y, n: set.n, once: set.once }, { y: 'timer_set', n: 4, once: MON + 1800 });
  assert.deepEqual([set.sleep, set.wake], [SET.sleep, SET.wake], 'the whole set, never a part');
  assert.equal($('timerSheet').dataset.sync, 'sending');
  await answer({ ...SET, once: MON + 1800 }, 5);
  assert.equal($('timerSheet').dataset.sync, 'kept');
  assert.equal($('timerLabel').textContent, '21:30', 'the pill tells what the PC confirmed');
  assert.equal(JSON.parse(pc.kept).n, 5);
});

/** Types `text` into the minutes, as the phone's keys do. */
const typeMinutes = (text) => {
  $('onceMinutes').value = text;
  $('onceMinutes').fire('input');
};

test('"Other" takes any number of minutes, by Start or by the keyboard', async () => {
  for (const go of [() => $('onceStart').click(), () => $('oncePick').fire('submit', { preventDefault() {} })]) {
    page = pageOf(html);
    await opened();
    assert.equal($('oncePick').hidden, true);
    $('onceOther').click();
    assert.equal($('onceChips').hidden, true);
    assert.equal($('oncePick').hidden, false);
    assert.equal(focused, $('onceMinutes'), "the phone's keys open");
    assert.equal($('onceStart').getAttribute('aria-disabled'), 'true', 'nothing typed yet');
    go();
    assert.equal($('onceRun').hidden, true);
    typeMinutes('7');
    assert.equal($('onceStart').getAttribute('aria-disabled'), 'false');
    const at = nowS();
    go();
    assert.equal($('oncePick').hidden, true);
    assert.equal($('onceRun').hidden, false);
    assert.equal($('onceLabel').textContent, 'Sleeps in 7 min');
    assert.equal(focused, $('onceTime'));
    await wait(1400);
    assert.equal(pc.sent.at(-1).once, at + 420);
  }
});

test('minutes the PC would not take start nothing, and the label says which it takes', async () => {
  await opened();
  $('onceOther').click();
  for (const text of ['0', '1440']) {
    typeMinutes(text);
    assert.equal($('onceLabel').textContent, '1 to 1439 minutes', text);
    assert.equal($('onceMinutes').getAttribute('aria-invalid'), 'true');
    $('onceStart').click();
    assert.equal($('onceRun').hidden, true);
  }
  typeMinutes('4a5');
  assert.equal($('onceMinutes').value, '45', 'digits only');
  assert.equal($('onceLabel').textContent, 'Sleep in');
  assert.equal($('onceMinutes').hasAttribute('aria-invalid'), false);
  $('onceBack').click();
  assert.equal($('onceChips').hidden, false);
  assert.equal(focused, $('onceOther'));
  await wait(1400);
  assert.equal(pc.sent.length, 1, 'nothing went out');
});

test('a sheet that opens again shows the quick choices, and a locked one takes no minutes', async () => {
  await opened();
  $('onceOther').click();
  typeMinutes('45');
  pc.timer.pcState('asleep');
  assert.equal($('onceStart').getAttribute('aria-disabled'), 'true');
  $('onceStart').click();
  assert.equal($('onceRun').hidden, true);
  $('timerDone').click();
  frame();
  $('timer').click();
  assert.equal($('onceChips').hidden, false);
  assert.equal($('oncePick').hidden, true);
  $('onceOther').click();
  assert.equal($('oncePick').hidden, true, 'locked');
  await settle();
});

test('a page of the app before "Other" still works: the pill stays away', () => {
  page = pageOf(html.replace(/<form id="oncePick".*?<\/form>/s, ''));
  start().pcState('on');
  assert.equal($('timer').hidden, true);
});

test('+15 min moves it on, and the round button takes it away', async () => {
  await opened({ ...SET, once: MON + 1800 });
  $('oncePlus').click();
  assert.equal($('onceTime').textContent, '21:45');
  $('onceCancel').click();
  assert.equal($('onceRun').hidden, true);
  assert.equal($('onceLabel').textContent, 'Sleep in');
  assert.equal(focused, page.querySelectorAll('[data-min]')[0]);
  await wait(1400);
  assert.equal(pc.sent.at(-1).once, null);
  assert.equal(pc.sent.length, 2, 'both taps in one message');
});

test('the switches and the days', async () => {
  await opened();
  $('wakeSwitch').click();
  assert.equal($('wakeSwitch').getAttribute('aria-checked'), 'false');
  assert.equal($('ruleWake').hasAttribute('data-on'), false);
  const days = $('wakeDays').children;
  assert.deepEqual(days.map((day) => day.getAttribute('aria-pressed')), ['true', 'true', 'true', 'true', 'true', 'false', 'false']);
  days[6].click();
  assert.equal(days[6].getAttribute('aria-pressed'), 'true');
  await wait(1400);
  assert.deepEqual(pc.sent.at(-1).wake, rule(false, 435, 31 + 64));
  assert.deepEqual(pc.sent.at(-1).sleep, SET.sleep);
});

test("a tap on a large time opens the phone's own clock, and its pick is the time", async () => {
  await opened();
  const clock = $('timerClock');
  assert.equal(clock.getAttribute('type'), 'time');
  $('wakeTime').click();
  assert.equal(clock.pickers, 1);
  assert.equal(clock.value, '07:15');
  clock.value = '07:10';
  clock.fire('change');
  assert.equal($('wakeTime').textContent, '07:10');
  $('sleepTime').click();
  clock.value = '';
  clock.fire('change');
  assert.equal($('sleepTime').textContent, '23:30', "the clock's own Clear changes nothing");
  page.querySelectorAll('[data-min]')[1].click();
  $('onceTime').click();
  assert.equal(clock.value, '22:00');
  clock.value = '00:15';
  clock.fire('change');
  assert.equal($('onceTime').textContent, '00:15');
  await wait(1400);
  const set = pc.sent.at(-1);
  assert.equal(set.wake.at, 430);
  assert.equal(set.sleep.at, 1410);
  assert.equal(set.once, MON + 3.25 * 3600);
});

test('a browser that refuses to show its clock gets the plain way in', async () => {
  await opened();
  const clock = $('timerClock');
  let clicked = 0;
  clock.showPicker = () => { throw new Error('NotAllowedError'); };
  clock.addEventListener('click', () => { clicked += 1; });
  $('wakeTime').click();
  assert.equal(focused, clock);
  assert.equal(clicked, 1);
});

test('the PC kept its own times: the sheet shows them and says so', async () => {
  await opened();
  $('sleepSwitch').click();
  await wait(1400);
  await answer({ ...SET, wake: rule(false, 435, 31) }, 7);
  assert.equal($('timerNoteText').textContent, "The PC didn't take the change. These are its times.");
  assert.equal($('sleepSwitch').getAttribute('aria-checked'), 'true');
  assert.equal($('wakeSwitch').getAttribute('aria-checked'), 'false');
  assert.equal($('timerSheet').dataset.sync, 'failed');
});

test('no answer to a change: the PC is asked what it has, and a late answer to the change counts too', async () => {
  await opened();
  $('sleepSwitch').click();
  await wait(1400);
  const set = pc.sent.at(-1);
  await wait(8200);
  assert.deepEqual(pc.sent.map(({ y }) => y), ['timer_ask', 'timer_set', 'timer_ask']);
  await answer({ ...SET, sleep: rule(false, 1410) }, 5, { sid: set.sid });
  assert.equal($('timerSheet').dataset.sync, 'kept');
  assert.equal(noted(), false);
});

test('a message that was held back says why', async () => {
  start().pcState('on');
  pc.plan = ['cap'];
  $('timer').click();
  await settle();
  assert.equal($('timerNoteText').textContent, 'No more messages today.');
  assert.equal($('timerSheet').dataset.sync, 'failed');
});

// ---- Done, and the background ----

test('Done sends an unsent change at once, and the pill shows amber until the PC has it', async () => {
  await opened();
  page.querySelectorAll('[data-min]')[0].click();
  $('timerDone').click();
  await settle();
  assert.equal($('timerSheet').open, false);
  assert.equal(pc.sent.at(-1).once, MON + 1800);
  assert.equal($('timer').dataset.sync, 'sending');
  assert.equal($('timerLabel').textContent, '23:30', 'not claimed before the PC says it');
  const before = pc.hushed;
  await answer({ ...SET, once: MON + 1800 }, 5);
  assert.equal($('timerLabel').textContent, '21:30');
  assert.equal($('timer').hasAttribute('data-sync'), false);
  assert.ok(pc.hushed > before, 'and it stops listening');
});

test('a change with no yes after Done marks the pill, until the sheet is opened again', async () => {
  await opened();
  page.querySelectorAll('[data-min]')[0].click();
  $('timerDone').click();
  await settle();
  await wait(8200);
  await wait(8200);
  assert.equal($('timer').dataset.sync, 'failed');
  assert.equal($('timer').getAttribute('aria-label'), 'Timer. Sleeps at 23:30. The last change had no answer.');
  $('timer').click();
  await settle();
  assert.notEqual($('timer').dataset.sync, 'failed');
});

test('a tap outside the sheet closes it, and one on its own padding does not', async () => {
  await opened();
  const sheet = $('timerSheet');
  sheet.fire('click', { clientX: 5, clientY: 5 });
  assert.equal(sheet.open, true);
  $('sleepSwitch').click();
  sheet.fire('click', { clientX: 5, clientY: -5 });
  assert.equal(sheet.open, false);
  await settle();
  assert.equal(pc.sent.at(-1).y, 'timer_set', 'and a change goes out');
});

test("the phone's Back closes it too, and a change goes out", async () => {
  await opened();
  $('sleepSwitch').click();
  $('timerSheet').close();
  frame();
  await settle();
  assert.equal(pc.sent.at(-1).y, 'timer_set');
});

test('opened again before the browser told of the closing, the sheet still works', async () => {
  await opened();
  $('timerDone').click();
  $('timer').click();
  frame();
  await settle();
  await answer(SET, 4);
  assert.equal($('timerSheet').dataset.sync, 'kept');
  $('sleepSwitch').click();
  assert.equal($('sleepSwitch').getAttribute('aria-checked'), 'false');
});

test('the app leaves the screen and comes back: the change went out, and the PC is asked again', async () => {
  await opened();
  $('sleepSwitch').click();
  await doc.look(true);
  assert.equal(pc.sent.at(-1).y, 'timer_set');
  await answer({ ...SET, sleep: rule(false, 1410) }, 5);
  await doc.look(false);
  assert.equal(pc.sent.at(-1).y, 'timer_ask');
  assert.equal($('timerSheet').hasAttribute('data-locked'), true);
  await answer({ ...SET, sleep: rule(false, 1410) }, 5);
  assert.equal($('sleepSwitch').getAttribute('aria-checked'), 'false');
});

test('left with one change on its way and another tapped: both reach the PC', async () => {
  await opened();
  $('sleepSwitch').click();
  await wait(1400);
  $('wakeSwitch').click();
  await doc.look(true);
  assert.equal(pc.sent.length, 2, 'the second waits for the answer to the first');
  const one = { ...SET, sleep: rule(false, 1410) };
  await answer(one, 5);
  assert.deepEqual([pc.sent.at(-1).y, pc.sent.at(-1).n, pc.sent.at(-1).wake.on], ['timer_set', 5, false]);
  const before = pc.hushed;
  await answer({ ...one, wake: rule(false, 435, 31) }, 6);
  assert.ok(pc.hushed > before, 'then it stops listening');
});

test('the internet is back: a stream from before may be dead, so it listens anew', async () => {
  await opened();
  pc.timer.pcState('offline');
  const before = pc.hushed;
  pc.timer.pcState('on');
  assert.equal(pc.hushed, before + 1);
  await settle();
  assert.equal(pc.sent.at(-1).y, 'timer_ask');
});

test('a picked time the PC cannot take changes nothing', async () => {
  mock.timers.setTime(Date.UTC(2027, 9, 30, 12, 30));
  // A clock that goes back tonight: 14:30 now, and the next 14:20 is almost 25 hours away.
  start({ clock: (s) => (s < Date.UTC(2027, 9, 31, 1) / 1000 ? 120 : 60) }).pcState('on');
  $('timer').click();
  await settle();
  await answer({ ...SET, once: nowS() + 3600 }, 4, { zone: 120 });
  assert.equal($('onceTime').textContent, '15:30');
  $('onceTime').click();
  $('timerClock').value = '14:20';
  $('timerClock').fire('change');
  await wait(1400);
  assert.equal($('onceTime').textContent, '15:30');
  assert.equal(pc.sent.length, 1, 'and nothing goes out');
});

test('the pill shows only once it works: the new page may meet the old script once', () => {
  assert.equal($('timer').hidden, true);
  start();
  assert.equal($('timer').hidden, false);
});

test("a page without the sheet still gets its wake screen: the new script may meet the old page once", () => {
  page = pageOf(html.replace(/<dialog id="timerSheet".*?<\/dialog>/s, ''));
  start().pcState('on');
  page = pageOf('<main></main>');
  start().pcState('on');
});

test('with the sheet closed nothing runs: no message, no clock of its own', async () => {
  start().pcState('on');
  await settle();
  await doc.look(true);
  await doc.look(false);
  await wait(60_000);
  assert.equal(pc.sent.length, 0);
});

// ---- The page's files ----

test('the pill stands beside "View screen", in one row of two', () => {
  const row = page.all().find((el) => el.getAttribute('class') === 'ways');
  assert.deepEqual(row.children.map((el) => el.id), ['viewScreen', 'timer']);
  assert.equal($('timer').tag, 'button');
  assert.equal($('timer').getAttribute('aria-haspopup'), 'dialog');
  assert.match(css, /\.ways \{[^}]*grid-template-columns: 1fr 1fr;/);
});

test('every control of the sheet has a name and a kind a screen reader can tell', () => {
  const sheet = $('timerSheet');
  assert.equal(sheet.tag, 'dialog');
  assert.equal(sheet.getAttribute('aria-labelledby'), 'timerTitle');
  // What speaks is on the page from the start: a screen reader may miss one that appears with its text.
  for (const id of ['timerSync', 'timerNoteText']) {
    assert.equal($(id).getAttribute('role'), 'status');
    for (let el = $(id); el !== sheet; el = el.parent) assert.equal(el.hidden, false, id);
  }
  for (const id of ['sleepSwitch', 'wakeSwitch']) {
    assert.equal($(id).getAttribute('role'), 'switch');
    assert.ok($(id).getAttribute('aria-label'));
  }
  const names = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];
  for (const id of ['sleepDays', 'wakeDays']) assert.deepEqual($(id).children.map((day) => day.getAttribute('aria-label')), names);
  for (const button of sheet.all().filter((el) => el.tag === 'button')) {
    assert.equal(button.getAttribute('type'), 'button');
    assert.ok(button.getAttribute('aria-label') || button.textContent.trim(), `a name for #${button.id}`);
  }
});

test('the pill never takes the light of what the PC is now', () => {
  assert.match(css, /\[data-state\] \.timer-pill \{[^}]*color: var\(--ink-dim\);/);
  const pill = [...css.matchAll(/([^{}]*\.timer-pill[^{}]*)\{([^{}]*)\}/g)];
  assert.ok(pill.length > 3);
  for (const [, selector, body] of pill) assert.equal(/var\(--c\)/.test(body), false, selector.trim());
});

test('touch areas are 44 px, and with reduced motion nothing slides', () => {
  const rules = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map(([, names, body]) => ({ names: names.split(',').map((name) => name.trim()), body }));
  const px = (selector, name) => Number(rules.filter((r) => r.names.includes(selector)).map((r) => r.body.match(new RegExp(`(?:^|\\s)${name}: ([\\d.]+)rem;`))?.[1]).find(Boolean)) * 16;
  assert.ok(px('.t-done', 'min-height') >= 44);
  assert.ok(px('.chip', 'min-height') >= 44);
  assert.ok(px('.day', 'height') >= 44);
  assert.ok(px('.switch', 'height') >= 44);
  assert.ok(px('.t-act', 'min-height') >= 44);
  const reduced = css.match(/@media \(prefers-reduced-motion: reduce\) \{((?:[^{}]*\{[^{}]*\})+)\s*\}/g).join('');
  for (const name of ['.switch', '.day', '.chip', '.t-time']) assert.ok(reduced.includes(name), `${name} stands still`);
});

test('the app opens the Timer with its files kept for offline use, and says 1.2.1', () => {
  const shell = read('sw.js').match(/const SHELL = \[(.*?)\];/s)[1];
  for (const name of ['timer.js', 'timer-link.js', 'timer-ui.js']) {
    assert.ok(shell.includes(`'${name}'`), `${name} is in SHELL`);
    assert.equal(read('.vercelignore').split(/\r?\n/).includes(name), false, `${name} reaches the site`);
    assert.ok(read('README.md').includes(`\`${name}\``), `${name} is in the README`);
  }
  const app = read('app.js');
  assert.match(app, /import \{ timerLink \} from '\.\/timer-link\.js';/);
  assert.match(app, /import \{ wireTimer \} from '\.\/timer-ui\.js';/);
  assert.match(app, /timer\.pcState\(view\.state\)/);
  // A name that isn't there would be a tap that is never felt, and no error.
  const haptics = read('ui.js').match(/export const HAPTIC = \{(.*?)\};/s)[1];
  for (const [, name] of app.matchAll(/HAPTIC\.(\w+)/g)) assert.match(haptics, new RegExp(`\\b${name}:`), `HAPTIC.${name}`);
  assert.match(read('logic.js'), /APP_VERSION = '1\.2\.1'/);
});
