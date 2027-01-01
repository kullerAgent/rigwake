// View screen in one tap, the Screen page's side: the wake app's tap left its time in the tab's
// sessionStorage (view-link.js), and the page starts the view by itself. The driver,
// wake/app/screen.js, runs in Node on the stand-in browser of harness.mjs, and the test plays the
// helper (play.mjs). Each reload() is a page load of its own on the same stand-in page. Nothing
// listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/one-tap.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  TEST_D, TEST_U, advance, browser, clock, fakeIndexedDB, fakeLocalStorage, fakeSessionStorage, load, makeBonded, makeCode,
  pageHide, pageShow, plan, realWait, reload, seen, settle, state, unhide, until,
} from './harness.mjs';
import { HELLO_CTL, OFFER_SDP, PICTURE, assertOver as sessionOver, byeText, event, player, stateText } from './play.mjs';
import { readInp } from '../../../wake/app/screen-input.js';

const phone = { hostname: 'phone.test', search: '' };
const idb = fakeIndexedDB();
/** The wake app's own record of its box: this phone has one, but for the tests that take it away. */
const BOX_KEY = 'rigwake.pairing';
const storage = fakeLocalStorage();
storage.items.set(BOX_KEY, '{"code":"made-up"}');
browser({ ...phone, indexedDB: idb, localStorage: storage });
const page = await load();
const { els, logic } = page;
const keys = await makeBonded(logic, idb);
const p = player(page, keys);
const devKeys = await logic.deriveKeys(logic.DEV_BOND.b);
const scannedKeys = await logic.deriveKeys(logic.parseScreenCode(makeCode(logic)).k);
const MARK = logic.VIEW_MARK_KEY;

/** A key store holding `record`, or none for null. */
function holding(record) {
  const store = fakeIndexedDB();
  if (record) store.stores.set('pairing', new Map([['pairing', record]]));
  return store;
}

/** The page loads with `mark` in the tab's storage (null for none), and all it does by itself is done. */
async function loadWith(mark) {
  globalThis.sessionStorage = fakeSessionStorage();
  if (mark !== null) globalThis.sessionStorage.setItem(MARK, String(mark));
  delete els.root.dataset.homeward; // The load has a document of its own.
  const driver = await reload();
  await realWait(20);
  await settle();
  return driver;
}

/** The page is on its way home: nothing of it shows but its ground. */
const homeward = () => els.root.dataset.homeward !== undefined;

/** The session is over, and the step home, if there was one, has taken the page away. */
async function assertOver(r) {
  await advance(1100);
  pageHide();
  await sessionOver(r);
}

/** The page loads right after the tap in the wake app, and its session's stream is there. */
async function byMark() {
  const sources = seen.sources.length;
  await loadWith(clock.wall - 400);
  assert.equal(seen.sources.length, sources + 1, 'the page started a session by itself');
}

/** Loads with `mark`, and asserts that nothing began: the page is at `name`. */
async function startsNone(mark, name, why) {
  const before = { sources: seen.sources.length, fetches: seen.fetches.length, asked: seen.fullScreen.asked };
  await loadWith(mark);
  assert.equal(state(), name, `${why}: the card`);
  assert.equal(globalThis.sessionStorage.items.size, 0, `${why}: the mark is gone`);
  assert.deepEqual(
    { sources: seen.sources.length, fetches: seen.fetches.length, asked: seen.fullScreen.asked }, before,
    `${why}: nothing went out`,
  );
}

const firstTouch = (target = els.stage) => els.root.fire('pointerup', { target });

test('a good mark starts one session, with no full screen asked and with full screen owed', async () => {
  await loadWith(null);
  assert.equal(state(), 'ready');
  await p.fresh();
  const sources = seen.sources.length;
  const was = { ...seen.fullScreen };
  const r = await p.toLive(byMark);
  assert.equal(seen.sources.length, sources + 1, 'one session');
  assert.equal(globalThis.sessionStorage.items.size, 0, 'the mark is gone');
  assert.deepEqual(seen.fullScreen, was, 'no full screen and no orientation asked for');
  assert.equal(globalThis.document.fullscreenElement, null);
  // The first touch takes both, once.
  firstTouch();
  await settle();
  assert.equal(seen.fullScreen.asked, was.asked + 1);
  assert.equal(seen.fullScreen.locked, was.locked + 1);
  assert.equal(seen.orientations.at(-1), 'any');
  assert.equal(globalThis.document.fullscreenElement, els.root);
  firstTouch();
  await settle();
  assert.equal(seen.fullScreen.asked, was.asked + 1, 'once is enough');
  assert.equal(state(), 'live');
  els.close.fire('click');
  await assertOver(r);
});

test("the session a mark starts sends the PC what a tap's session sends", async () => {
  /** What went out: each message's fields but for the ones that are new every time. */
  const sent = (r) => ({
    start: { ...r.start, sid: 'sid', t: 't' },
    answer: { ...r.answer, sid: 'sid', t: 't' },
    ctl: r.ctl.sent.map((text) => JSON.parse(text)).filter((m) => m.y !== 'ping'),
  });
  await loadWith(null);
  await p.fresh();
  const tapped = await p.toLive();
  await p.pass(tapped, 1000);
  els.close.fire('click');
  await assertOver(tapped);
  await p.fresh();
  const marked = await p.toLive(byMark);
  await p.pass(marked, 1000);
  els.close.fire('click');
  await assertOver(marked);
  assert.deepEqual(sent(marked), sent(tapped));
});

test('an old, a future, a broken or a missing mark starts none, is taken away, and leads home', async () => {
  await p.fresh();
  for (const [mark, why] of [
    [clock.wall - 60_001, 'old'], [clock.wall + 1_001, 'in the future'], ['soon', 'broken'], [null, 'missing'],
  ]) {
    const home = seen.replaced.length;
    await startsNone(mark, 'ready', why);
    assert.deepEqual(seen.replaced.slice(home), ['./'], `${why}: the homepage takes the page's place`);
    assert.equal(homeward(), true, `${why}: the card with the round button never shows`);
  }
});

test('a slow load starts, and so does one on a phone that has slept: timeOrigin is hours behind there', async () => {
  await loadWith(null);
  await p.fresh();
  globalThis.performance.timeOrigin = clock.wall - 8 * 3_600_000;
  try {
    const sources = seen.sources.length;
    await loadWith(clock.wall - 24_000);
    assert.equal(seen.sources.length, sources + 1);
  } finally {
    delete globalThis.performance.timeOrigin;
  }
  assert.equal(state(), 'asking');
  assert.equal(homeward(), false);
  els.close.fire('click');
  await assertOver({ source: seen.sources.at(-1) });
});

test('a tab storage that throws starts none, and the page opens as ever', async () => {
  const had = globalThis.sessionStorage;
  Object.defineProperty(globalThis, 'sessionStorage', { get() { throw new Error('storage is off'); }, configurable: true });
  const sources = seen.sources.length;
  try {
    await reload();
    await realWait(20);
    await settle();
  } finally {
    Object.defineProperty(globalThis, 'sessionStorage', { value: had, configurable: true, writable: true });
  }
  assert.equal(state(), 'ready');
  assert.equal(seen.sources.length, sources);
});

test('a second load finds no mark and goes home', async () => {
  await p.fresh();
  const r = await p.toReply(byMark);
  els.close.fire('click');
  await assertOver(r);
  const sources = seen.sources.length;
  await reload(); // The tab's storage is as the first load left it.
  await realWait(20);
  await settle();
  assert.equal(state(), 'ready');
  assert.equal(seen.sources.length, sources);
});

test('a record that needs its bond starts none: its card offers Finish pairing', async () => {
  await p.fresh();
  globalThis.indexedDB = holding({ ...scannedKeys, u: TEST_U, d: TEST_D, scanned: clock.wall - 5_000 });
  await startsNone(clock.wall, 'ready', 'needs its bond');
  assert.equal(els.mainButton.textContent, 'Finish pairing');
  assert.equal(homeward(), false, 'its card stays');
  globalThis.indexedDB = idb;
});

test('no record starts none, and neither does one whose time to bond ran out', async () => {
  await p.fresh();
  globalThis.indexedDB = holding(null);
  await startsNone(clock.wall, 'unpaired', 'no record');
  globalThis.indexedDB = holding({ ...scannedKeys, u: TEST_U, d: TEST_D, scanned: clock.wall - 600_000 });
  const sources = seen.sources.length;
  await loadWith(clock.wall);
  assert.equal(seen.sources.length, sources, 'ran out');
  globalThis.indexedDB = idb;
});

test("a record of the time before the bond can view, so a mark starts it as its tap would", async () => {
  await loadWith(null);
  await p.fresh();
  globalThis.indexedDB = holding({ up: keys.up, down: keys.down, u: TEST_U, d: TEST_D });
  const r = await p.toReply(byMark);
  els.close.fire('click');
  await assertOver(r);
  globalThis.indexedDB = idb;
});

test('a hidden page starts none, and none later when it comes into sight', async () => {
  await loadWith(null);
  await p.fresh();
  globalThis.document.hidden = true;
  await startsNone(clock.wall, 'ready', 'hidden');
  const sources = seen.sources.length;
  unhide();
  await settle();
  assert.equal(state(), 'ready');
  assert.equal(seen.sources.length, sources);
  assert.equal(homeward(), true);
  await assertOver();
});

test('a start that is refused shows the card of a refused tap', async () => {
  await loadWith(null);
  await p.fresh();
  globalThis.navigator.onLine = false;
  const sources = seen.sources.length;
  try {
    await loadWith(clock.wall);
    const byItself = { state: state(), words: els.words.textContent };
    assert.notEqual(byItself.state, 'ready');
    assert.equal(seen.sources.length, sources, 'nothing is opened');
    p.tap();
    assert.deepEqual({ state: state(), words: els.words.textContent }, byItself);
  } finally {
    globalThis.navigator.onLine = true;
  }
});

test('a key store that answers late starts none: the card is up by then', async () => {
  await loadWith(null);
  await p.fresh();
  const slow = fakeIndexedDB({ slow: true });
  slow.stores.set('pairing', idb.stores.get('pairing'));
  globalThis.indexedDB = slow;
  await loadWith(clock.wall);
  await advance(3000);
  assert.equal(state(), 'unpaired');
  const sources = seen.sources.length;
  slow.answer();
  await settle();
  assert.equal(state(), 'ready', 'the late record is taken up');
  assert.equal(seen.sources.length, sources);
  assert.equal(homeward(), true);
  await assertOver();
  globalThis.indexedDB = idb;
});

// ---- Close ----

test('Close after a marked load goes one step back, once full screen is left', async () => {
  await loadWith(null);
  await p.fresh();
  const r = await p.toLive(byMark);
  firstTouch();
  await settle();
  assert.equal(globalThis.document.fullscreenElement, els.root);
  const backs = seen.backs;
  const left = seen.fullScreen.left;
  const then = [];
  plan.onBack = () => then.push({ full: globalThis.document.fullscreenElement, left: seen.fullScreen.left, link: r.pc.closed });
  els.close.fire('click');
  assert.equal(JSON.parse(r.ctl.sent.at(-1)).y, 'bye', 'the PC hears the bye');
  await settle(); // Nothing here takes time, so the step comes well before its 1 s limit.
  assert.equal(seen.backs, backs + 1, 'at once');
  await assertOver(r);
  plan.onBack = null;
  assert.equal(seen.backs, backs + 1, 'one step');
  assert.deepEqual(then, [{ full: null, left: left + 1, link: true }], 'out of full screen and the link closed first');
});

test('the card with the round button never shows from Close on, and the page goes home where the history does not', async () => {
  const r = await markedLive();
  const { backs } = seen;
  const home = seen.replaced.length;
  let at = null;
  plan.onBack = () => { at ??= clock.steady; };
  assert.equal(homeward(), false);
  els.close.fire('click');
  assert.equal(homeward(), true, 'at once');
  await advance(1100);
  plan.onBack = null;
  assert.equal(seen.backs, backs + 1);
  await advance(at + 5999 - clock.steady);
  assert.equal(seen.replaced.length, home, 'the step back gets its time');
  await advance(1);
  assert.deepEqual(seen.replaced.slice(home), ['./']);
  assert.equal(homeward(), true);
  await assertOver(r);
});

test('the step back waits for the bye to leave, and no longer than the link does', async () => {
  await loadWith(null);
  await p.fresh();
  const r = await p.toLive(byMark);
  const backs = seen.backs;
  r.ctl.bufferedAmount = 40;
  els.close.fire('click');
  await advance(100);
  assert.equal(seen.backs, backs, 'the bye is still on its way');
  await advance(150);
  assert.equal(seen.backs, backs + 1);
  await assertOver(r);
});

test('Close before the picture goes back too', async () => {
  await loadWith(null);
  await p.fresh();
  const backs = seen.backs;
  const r = await p.toReply(byMark);
  els.close.fire('click');
  await assertOver(r);
  assert.equal(seen.backs, backs + 1);
});

test('Close without a mark goes home too, by the address', async () => {
  await loadWith(null);
  await p.fresh();
  const backs = seen.backs;
  const r = await p.toLive();
  assert.equal(homeward(), false);
  const home = seen.replaced.length;
  els.close.fire('click');
  await assertOver(r);
  assert.equal(seen.backs, backs);
  assert.deepEqual(seen.replaced.slice(home), ['./']);
  assert.equal(homeward(), true);
});

test('a phone with no wake box keeps the card: its homepage has no View screen', async () => {
  assert.match(readFileSync(new URL('../../../wake/app/app.js', import.meta.url), 'utf8'), new RegExp(`pairing: '${BOX_KEY}'`));
  const box = storage.items.get(BOX_KEY);
  const { backs } = seen;
  const home = seen.replaced.length;
  try {
    for (const kept of [null, 'null', '{}', 'not JSON']) {
      if (kept === null) storage.items.delete(BOX_KEY);
      else storage.items.set(BOX_KEY, kept);
      await loadWith(null);
      assert.equal(state(), 'ready');
      assert.equal(homeward(), false, 'opened by its address');
      await p.fresh();
      const r = await p.toLive(); // By the card's button.
      els.close.fire('click');
      await assertOver(r);
      assert.equal(state(), 'ready');
      assert.equal(homeward(), false, 'after Close');
    }
  } finally {
    storage.items.set(BOX_KEY, box);
  }
  assert.equal(seen.backs, backs);
  assert.equal(seen.replaced.length, home);
});

test('an ending with words shows its card, with a mark and without one', async () => {
  const backs = seen.backs;
  for (const begin of [byMark, undefined]) {
    await loadWith(null);
    await p.fresh();
    // The PC doesn't answer.
    let r = await p.toReply(begin);
    await advance(13_000);
    await assertOver(r);
    assert.equal(state(), 'error');
    assert.notEqual(els.words.textContent, '');
    // The PC ends a session that is up. The page is the same load as before, begun by the card's button.
    r = await p.toLive();
    r.ctl.onmessage({ data: byeText('idle') });
    await assertOver(r);
    assert.notEqual(state(), 'ready');
    assert.notEqual(els.words.textContent, '');
    assert.equal(homeward(), false, 'its words are seen');
  }
  assert.equal(seen.backs, backs);
});

test("Close goes back in a later session of a marked load, begun by the card's button", async () => {
  await loadWith(null);
  await p.fresh();
  let r = await p.toReply(byMark);
  await advance(13_000); // The PC doesn't answer.
  await assertOver(r);
  const backs = seen.backs;
  r = await p.toLive();
  els.close.fire('click');
  await assertOver(r);
  assert.equal(seen.backs, backs + 1);
});

test('a page that goes away by itself takes no step back', async () => {
  await loadWith(null);
  await p.fresh();
  const backs = seen.backs;
  const r = await p.toLive(byMark);
  pageHide();
  await assertOver(r);
  assert.equal(seen.backs, backs);
});

test('a tap on View screen before the step back keeps the page', async () => {
  await loadWith(null);
  await p.fresh();
  const r = await p.toLive(byMark);
  const backs = seen.backs;
  r.ctl.bufferedAmount = 40;
  els.close.fire('click');
  p.tap();
  const source = seen.sources.at(-1);
  await advance(300);
  assert.equal(r.pc.closed, true);
  assert.equal(state(), 'asking');
  assert.equal(seen.backs, backs, 'the new session is not taken away');
  els.close.fire('click');
  await assertOver({ source });
  assert.equal(seen.backs, backs + 1);
});

// ---- One step back, never two, and never a hung Close ----

/** A live session begun by the mark. */
async function markedLive() {
  pageHide(); // A session that a failed test left up ends here.
  await loadWith(null);
  await p.fresh();
  return p.toLive(byMark);
}

/** Runs `work` while Chrome leaves each request for full screen unanswered, then grants what is left. */
async function unanswered(work) {
  const asks = [];
  plan.fullScreenAsks = asks;
  try {
    await work(asks);
  } finally {
    plan.fullScreenAsks = null;
    for (const grant of asks.splice(0)) grant();
    await settle();
  }
}

test('Close, View screen in that moment and Close again: one step back', async () => {
  const r = await markedLive();
  const backs = seen.backs;
  r.ctl.bufferedAmount = 40; // The first bye takes its 200 ms.
  els.close.fire('click');
  await advance(60);
  p.tap();
  assert.equal(state(), 'asking');
  els.close.fire('click');
  await assertOver(r);
  assert.equal(seen.backs, backs + 1);
});

test('after the step back the page starts nothing', async () => {
  const r = await markedLive();
  const backs = seen.backs;
  els.close.fire('click');
  await advance(300);
  assert.equal(seen.backs, backs + 1);
  const sources = seen.sources.length;
  const asked = seen.fullScreen.asked;
  p.tap();
  assert.equal(state(), 'ready', 'the page is on its way out');
  assert.equal(seen.sources.length, sources);
  assert.equal(seen.fullScreen.asked, asked);
  els.close.fire('click');
  await assertOver(r);
  assert.equal(seen.backs, backs + 1, 'no second step');
});

test('a request for full screen that Chrome never answers holds the step back 1 s at most', async () => {
  const r = await markedLive();
  const backs = seen.backs;
  await unanswered(async (asks) => {
    firstTouch();
    assert.equal(asks.length, 1);
    els.close.fire('click');
    await advance(999);
    assert.equal(seen.backs, backs);
    await advance(1);
    assert.equal(seen.backs, backs + 1);
    // Chrome answers after all: full screen is left, and no second step is taken.
    const left = seen.fullScreen.left;
    asks.shift()();
    await settle();
    assert.equal(seen.fullScreen.left, left + 1);
  });
  await assertOver(r);
  assert.equal(seen.backs, backs + 1);
});

test("Chrome's late answer to the first session's request takes no step of its own", async () => {
  await markedLive();
  const backs = seen.backs;
  await unanswered(async (asks) => {
    firstTouch();
    els.close.fire('click');
    await advance(300);
    assert.equal(seen.backs, backs);
    plan.fullScreenAsks = null; // The next request is answered at once.
    p.tap();
    assert.equal(state(), 'asking');
    els.close.fire('click');
    await advance(1100);
    assert.equal(seen.backs, backs + 1);
    asks.shift()();
    await settle();
  });
  await advance(1100);
  assert.equal(seen.backs, backs + 1);
});

test('a session begun before the step cancels it for good, also once that session has ended with words', async () => {
  await markedLive();
  const backs = seen.backs;
  await unanswered(async () => {
    firstTouch();
    els.close.fire('click');
    await advance(300);
    globalThis.navigator.onLine = false;
    try {
      p.tap();
    } finally {
      globalThis.navigator.onLine = true;
    }
    assert.notEqual(els.words.textContent, '', 'refused, with its words');
    await advance(1100);
    assert.equal(seen.backs, backs);
  });
  await advance(1100);
  assert.equal(seen.backs, backs, 'its card stays');
});

test('a page that goes away before the step takes it only when it is shown again', async () => {
  const r = await markedLive();
  const backs = seen.backs;
  r.ctl.bufferedAmount = 40;
  els.close.fire('click');
  pageHide();
  await advance(1100);
  assert.equal(seen.backs, backs);
  assert.equal(homeward(), true, 'no card flashes up as it is shown again');
  pageShow(); // Every load of this file hears it, so the steps are not counted.
  assert.ok(seen.backs > backs);
  await assertOver(r);
});

// ---- An app that runs in full screen itself ----

test("in an app that runs in full screen nothing asks Chrome for it, so its message never comes, and the view still turns", async () => {
  const { display } = JSON.parse(readFileSync(new URL('../../../wake/app/manifest.webmanifest', import.meta.url), 'utf8'));
  assert.equal(display, 'fullscreen');
  await loadWith(null);
  await p.fresh();
  globalThis.window.matchMedia = (query) => ({ matches: query === '(display-mode: fullscreen)' });
  try {
    for (const begin of [byMark, undefined]) {
      const was = { ...seen.fullScreen };
      const r = await p.toLive(begin);
      assert.equal(seen.fullScreen.locked, was.locked + 1, 'it turns from the start, with no touch');
      assert.equal(seen.orientations.at(-1), 'any');
      firstTouch();
      await settle();
      els.close.fire('click');
      await assertOver(r);
      assert.equal(seen.fullScreen.asked, was.asked);
      assert.ok(seen.fullScreen.unlocked > was.unlocked, 'upright again');
      await loadWith(null);
      await p.fresh();
    }
  } finally {
    delete globalThis.window.matchMedia;
  }
});

// ---- The first touch that is not on the picture ----

/** A session from outside the home, begun by `begin`, as far as the away code's keypad. */
async function toKeypad(begin) {
  const r = await p.toReply(begin);
  const fetches = seen.fetches.length;
  const offer = { y: 'offer', sid: r.start.sid, t: Math.floor(clock.wall / 1000), sdp: OFFER_SDP, away: true };
  r.source.says(event(await p.sealDown(offer)));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs.at(-1);
  r.answer = await p.readUp(seen.fetches[fetches]);
  await settle();
  p.linkUp(r);
  r.ctl.onmessage({ data: HELLO_CTL.replace('"w":1280,"h":720', '"w":0,"h":0').replace('}', ',"away":1}') });
  r.ctl.onmessage({ data: '{"y":"path","k":"direct"}' });
  r.ctl.onmessage({ data: '{"y":"state","s":"code"}' });
  await settle();
  assert.equal(state(), 'code');
  return r;
}
const bonded = () => holding({ up: keys.up, down: keys.down, u: TEST_U, d: TEST_D, bonded: true });
const digit = (d) => els.keypadKeys.children.find((b) => b.dataset.digit === d);

test("with the away code entered and with a Control tap a mark's session sends what a tap's sends too", async () => {
  /** What went out: the start, the answer, all on ctl but the pings, and each packet on inp. */
  const sent = (r) => ({
    start: { ...r.start, sid: 'sid', t: 't' },
    answer: r.answer && { ...r.answer, sid: 'sid', t: 't' },
    ctl: r.ctl.sent.map((text) => JSON.parse(text)).filter((m) => m.y !== 'ping'),
    inp: (r.inp?.sent ?? []).map((bytes) => readInp(bytes, { epoch: 1, ...PICTURE }).reads),
  });
  /** One session begun by `begin`, on a page and a stored pairing of its own, played by `play`. */
  const run = async (play, begin) => {
    pageHide();
    globalThis.indexedDB = bonded();
    await loadWith(null);
    await p.fresh();
    const r = await play(begin);
    await p.pass(r, 1000);
    els.close.fire('click');
    await assertOver(r);
    return sent(r);
  };
  const awayCode = async (begin) => {
    const r = await toKeypad(begin);
    for (const d of '482915') els.keypadKeys.fire('click', { target: digit(d) });
    r.ctl.onmessage({ data: '{"y":"code","ok":true,"wrong":0,"at":0,"s":0,"ctl":false}' });
    r.ctl.onmessage({ data: HELLO_CTL.replace('}', ',"away":1}') });
    r.ctl.onmessage({ data: stateText('live') });
    p.showFrame(r);
    await settle();
    assert.equal(state(), 'live');
    return r;
  };
  const control = async (begin) => {
    const r = await p.toControllable({ begin });
    els.control.fire('click');
    p.grant(r, 1);
    await settle();
    return r;
  };
  try {
    for (const [play, says] of [[awayCode, 'code'], [control, 'ctl_ask']]) {
      const tapped = await run(play);
      const marked = await run(play, byMark);
      assert.equal(tapped.ctl.filter((m) => m.y === says).length, 1, `${says} went once`);
      assert.deepEqual(marked, tapped, says);
      assert.equal(tapped.inp.length > 0, play === control, `${says}: packets on inp`);
      assert.ok(tapped.inp.every(Boolean), 'the helper can read each');
    }
  } finally {
    globalThis.indexedDB = idb;
  }
});

for (const name of ['close', 'dockClose']) {
  test(`a first touch on #${name} takes no full screen, and the next one on the picture does`, async () => {
    const r = await markedLive();
    const { asked } = seen.fullScreen;
    firstTouch(els[name]);
    await settle();
    assert.equal(seen.fullScreen.asked, asked, 'the page is about to go');
    firstTouch();
    await settle();
    assert.equal(seen.fullScreen.asked, asked + 1, 'still owed until then');
    els.close.fire('click');
    await assertOver(r);
  });
}

test("a touch on the away code's keypad takes no full screen, and the next one on the picture does", async () => {
  pageHide();
  globalThis.indexedDB = bonded();
  await loadWith(null);
  await p.fresh();
  const r = await toKeypad(byMark);
  const { asked } = seen.fullScreen;
  // The keys are inside the keypad, as in screen.html.
  els.keypad.contains = (el) => el === els.keypad || el === els.keypadKeys || els.keypadKeys.children.includes(el);
  try {
    for (const target of [digit('1'), digit('2'), els.keypad]) firstTouch(target);
    await settle();
    assert.equal(seen.fullScreen.asked, asked, 'the keys stay where they are');
    firstTouch();
    await settle();
    assert.equal(seen.fullScreen.asked, asked + 1, 'still owed until then');
  } finally {
    delete els.keypad.contains;
    globalThis.indexedDB = idb;
  }
  els.close.fire('click');
  await assertOver(r);
});

test('no vibration is asked for before the first touch, where the browser tells of one', async () => {
  const nav = globalThis.navigator;
  /** The vibrations of one session begun by the mark, up to its picture. */
  const buzzed = async () => {
    const before = seen.vibrations;
    const r = await markedLive();
    const count = seen.vibrations - before;
    els.close.fire('click');
    await assertOver(r);
    return count;
  };
  try {
    nav.userActivation = { hasBeenActive: false, isActive: false };
    assert.equal(await buzzed(), 0, 'no touch yet');
    nav.userActivation = { hasBeenActive: true, isActive: false };
    assert.equal(await buzzed(), 1, 'touched before');
  } finally {
    delete nav.userActivation;
  }
  assert.equal(await buzzed(), 1, 'a browser that does not tell');
});

test('the development build starts by the mark too', async () => {
  await loadWith(null);
  await p.fresh();
  globalThis.location = { hostname: '127.0.0.1', search: '?dev' };
  const dev = player(page, devKeys);
  const asked = seen.fullScreen.asked;
  const r = await dev.toLive(byMark);
  assert.equal(seen.fullScreen.asked, asked);
  const backs = seen.backs;
  els.close.fire('click');
  await assertOver(r);
  assert.equal(seen.backs, backs + 1, 'and Close goes back');
  globalThis.location = { ...phone };
});
