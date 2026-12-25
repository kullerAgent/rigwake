// The screen page's calmer controls: the Quick keys (Copy, Paste, Undo, Desktop) with their buttons,
// their close watcher and the finger on the picture that closes them; where Control and Close sit;
// when the key row shows; and the ⋯ panel's groups with the F keys folded. The driver runs in Node
// on the stand-in browser of harness.mjs, with a stand-in CloseWatcher, and the test plays the
// helper (play.mjs), with the gate of tests/wake/screen-input/helper.mjs behind inp: what the PC
// would get is read from the stand-in helper's calls. Nothing listens on a port and nothing touches
// the network.
// Run alone: node --test tests/wake/screen-page/control-quick.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { APP, VIEW, browser, clock, down, keyboardTo, load, move, settle, up, winListeners } from './harness.mjs';
import { controlText, player } from './play.mjs';

/** KEYBOARD_SKIRT of screen-input.js, pinned here: the px the bars sit above the phone's keyboard. */
const SKIRT = 24;
const { KEYBOARD_SKIRT } = await import(new URL('screen-input.js', APP).href);

/** Chrome's CloseWatcher, as far as the page uses it: Android Back calls back() on the newest. */
const watchers = [];
class StandInWatcher {
  constructor() {
    this.destroyed = false;
    watchers.push(this);
  }
  destroy() { this.destroyed = true; }
  /** Back: the newest watcher that is still there closes, once. */
  back() {
    if (this.destroyed) return;
    this.destroyed = true;
    this.onclose?.({});
  }
}
const live = () => watchers.filter((w) => !w.destroyed);
/** Android Back, as Chrome gives it: to the newest watcher still there. */
const back = () => live().at(-1)?.back();

browser({ hostname: '127.0.0.1', search: '?dev' });
globalThis.CloseWatcher = StandInWatcher;
const page = await load();
const { els, logic, driver } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const model = () => driver.modelNow();
const html = readFileSync(new URL('screen.html', APP), 'utf8');

/** A live picture of 1280 x 720, fitted to the stage, control asked for and granted. */
async function controlOn() {
  keyboardTo(0);
  await p.fresh();
  const r = await p.toControllable();
  els.video.videoWidth = 1280;
  els.video.videoHeight = 720;
  els.video.fire('resize');
  els.control.fire('click');
  p.grant(r, 1);
  await settle();
  assert.equal(els.dock.hidden, false, 'control is on');
  p.said(r);
  await p.pass(r, 100);
  return r;
}

/** The opening tag of the element with this id in screen.html. */
const tagOf = (id) => html.match(new RegExp(`<[a-z]+\\b[^>]*\\bid="${id}"[^>]*>`))?.[0] ?? '';
/** What is between an element's own tags in screen.html, whatever is nested in it. */
function inside(id) {
  const open = tagOf(id);
  const name = open.match(/^<([a-z]+)/)?.[1];
  const start = html.indexOf(open) + open.length;
  if (!name) return '';
  let depth = 1;
  for (const m of html.slice(start).matchAll(new RegExp(`<(/?)${name}\\b`, 'g'))) {
    depth += m[1] ? -1 : 1;
    if (depth === 0) return html.slice(start, start + m.index);
  }
  return '';
}
/** The ids of the buttons in an element, in their order. */
const idsIn = (id) => [...inside(id).matchAll(/<button\b[^>]*\bid="([^"]+)"/g)].map((m) => m[1]);
const wordsOf = (id) => inside(id).replace(/<[^>]+>/g, '').replace(/\s+/g, ' ').trim();

const zoomNow = () => els.picture.style.transform;
/** The phone turns, or the window takes another size. */
function turn(w, h) {
  VIEW.w = w;
  VIEW.h = h;
  for (const fn of winListeners.resize ?? []) fn();
}
/** Runs `work` with the bars at the sizes the stylesheet gives them, and puts the stage back after it. */
async function sized(work) {
  const sizes = [
    [els.dock, 'offsetHeight', 56], [els.dock, 'offsetWidth', 56], [els.keyRow, 'offsetHeight', 44],
    [els.quick, 'offsetHeight', 56], [els.quick, 'offsetWidth', 56], [els.composeBar, 'offsetHeight', 50],
  ];
  for (const [el, name, value] of sizes) Object.defineProperty(el, name, { value, configurable: true });
  try {
    await work();
  } finally {
    for (const [el, name] of sizes) delete el[name];
    keyboardTo(0);
    turn(800, 360);
  }
}

/** The clicks the PC got since `from`: each button's down and up, with its place. */
const clicksOf = (r, from) => r.gate.calls.slice(from).filter((c) => c.call === 'button');

// ---- The driver ----

test('Quick opens with a close watcher made in the tap; Back closes it, then control', async () => {
  const r = await controlOn();
  assert.equal(live().length, 1, 'control\'s own watcher');
  const sent = r.inp.sent.length;
  driver.onQuick(true);
  assert.equal(model().quick, true);
  assert.equal(live().length, 2, 'its watcher, made in the tap');
  assert.equal(r.inp.sent.length, sent, 'opening it sends nothing');
  back();
  assert.equal(model().quick, false, 'Back closes Quick');
  assert.equal(model().control, 'on', 'and leaves control on');
  assert.deepEqual(p.said(r), [], 'no ctl_end');
  assert.equal(live().length, 1, 'control\'s watcher is still there for the next Back');
  back();
  assert.equal(model().control, 'off');
  assert.deepEqual(p.said(r), [{ y: 'ctl_end' }]);
  assert.equal(live().length, 0);
});

test('Quick and the ⋯ panel are never open together, and one watcher serves the one that is', async () => {
  await controlOn();
  driver.onQuick(true);
  driver.onMore(true);
  assert.deepEqual([model().quick, model().more, live().length], [false, true, 2]);
  driver.onQuick(true);
  assert.deepEqual([model().quick, model().more, live().length], [true, false, 2]);
  back();
  assert.deepEqual([model().quick, model().more, model().control, live().length], [false, false, 'on', 1]);
  // Closing one that isn't open leaves the other's watcher where it is.
  driver.onMore(true);
  driver.onQuick(false);
  assert.deepEqual([model().more, live().length], [true, 2]);
  driver.onMore(false);
  assert.equal(live().length, 1);
  // Nothing but true and false is taken.
  driver.onQuick('yes');
  driver.onQuick();
  assert.deepEqual([model().quick, live().length], [false, 1]);
});

test('a suspension and control off close Quick, and its watcher goes with it', async () => {
  const r = await controlOn();
  driver.onQuick(true);
  r.gate.suspend(clock.steady);
  r.ctl.onmessage({ data: controlText({ on: false, g: r.g, r: 'paused', keep: true }) });
  await settle();
  assert.deepEqual([model().quick, live().length], [false, 1], 'control\'s watcher stays');
  r.gate.begin({ grant: r.g, epoch: 2, w: 1280, h: 720, can: { ptr: true, key: true, txt: true } }, clock.steady);
  r.ctl.onmessage({ data: controlText({ on: true, g: r.g, e: 2, r: 'resumed', keep: true }) });
  await settle();
  driver.onQuick(true);
  assert.equal(live().length, 2);
  els.dockControl.fire('click');
  assert.deepEqual([model().control, model().quick, live().length], ['off', false, 0]);
  // With control off there is nothing to open.
  driver.onQuick(true);
  assert.deepEqual([model().quick, live().length], [false, 0]);
});

test('a finger down on the picture closes Quick, and the touch does what it would have done', async () => {
  const r = await controlOn();
  driver.onQuick(true);
  let from = r.gate.calls.length;
  down(400, 180);
  assert.equal(model().quick, false, 'closed at the finger down');
  assert.equal(live().length, 1);
  stamp += 40;
  up(400, 180);
  stamp += 600;
  await p.pass(r, 100);
  assert.deepEqual(clicksOf(r, from).map((c) => c.down), [true, false], 'the tap is a click');
  // A stroke moves the pointer.
  driver.onQuick(true);
  from = r.gate.calls.length;
  down(400, 180);
  stamp += 20;
  move(420, 180);
  stamp += 8;
  move(440, 180);
  up(440, 180);
  stamp += 600;
  await p.pass(r, 100);
  assert.equal(model().quick, false);
  assert.ok(r.gate.calls.slice(from).some((c) => c.call === 'move'), 'the stroke went on');
  // The panel is not closed by a finger on the picture: only Quick is.
  driver.onMore(true);
  down(400, 180);
  stamp += 40;
  up(400, 180);
  assert.equal(model().more, true);
});

// ---- The page's markup ----

test('Control and Close are not in the dock, and the dock is one row of five', () => {
  assert.deepEqual(idsIn('topTools'), ['dockControl', 'dockClose']);
  assert.deepEqual(idsIn('dock'), ['dockKeys', 'modePad', 'modeTouch', 'dockQuick', 'dockZoom', 'dockMore']);
  assert.match(tagOf('dockControl'), /aria-pressed="true"/, 'the chip is lit');
  assert.match(tagOf('dockClose'), /aria-label="Close"/);
});

test('Quick holds Copy, Paste, Undo and Desktop, each an icon over its word, and is shut until a tap', () => {
  assert.deepEqual(idsIn('quick'), ['chipCopy', 'chipPaste', 'chipUndo', 'chipWinD']);
  assert.match(tagOf('quick'), /\shidden[\s>]/);
  assert.match(tagOf('quick'), /role="group"/);
  assert.match(tagOf('quick'), /aria-label="Quick keys"/);
  for (const [id, word] of [['chipCopy', 'Copy'], ['chipPaste', 'Paste'], ['chipUndo', 'Undo'], ['chipWinD', 'Desktop']]) {
    assert.match(inside(id), /^\s*<svg viewBox="0 0 24 24" aria-hidden="true">/, `${id}: an icon first`);
    assert.equal(wordsOf(id), word);
  }
  for (const id of ['dockQuick', 'keyQuick']) {
    assert.match(tagOf(id), /aria-pressed="false"/, id);
    assert.match(inside(id), /<svg viewBox="0 0 24 24" aria-hidden="true">/, id);
  }
});

test('the ⋯ panel is four named groups, with the F keys folded', () => {
  const groups = [...inside('more').matchAll(/<div class="more-group" role="group" aria-label="([^"]+)">\s*<p class="more-label"[^>]*>([^<]+)<\/p>/g)];
  assert.deepEqual(groups.map((m) => [m[1], m[2]]), ['Shortcuts', 'Keys', 'Typing', 'PC'].map((name) => [name, name]));
  assert.deepEqual(idsIn('more').filter((id) => !/^moreF\d+$/.test(id)), [
    'chipWinTab', 'chipWinShiftS', 'chipTask',
    'moreHome', 'moreEnd', 'morePgUp', 'morePgDn', 'moreIns', 'moreDel', 'moreFn',
    'typingLive', 'typingCompose', 'morePaste',
    'moreLock', 'moreCad',
  ]);
  assert.deepEqual(idsIn('moreFnKeys'), Array.from({ length: 12 }, (_, i) => `moreF${i + 1}`));
  assert.match(tagOf('moreFnKeys'), /\shidden[\s>]/);
  assert.match(tagOf('moreFn'), /aria-expanded="false"/);
  assert.match(tagOf('moreFn'), /aria-controls="moreFnKeys"/);
});

// ---- What shows, and where ----

test('Quick opens and shuts from the dock and from the key row, and the ⋯ of the dock does what the key row\'s does', async () => {
  await controlOn();
  assert.deepEqual([els.quick.hidden, els.more.hidden, els.keyRow.hidden], [true, true, true]);
  els.dockQuick.fire('click');
  assert.deepEqual([els.quick.hidden, els.keyRow.hidden, els.dockQuick.ariaPressed], [false, true, 'true']);
  els.dockMore.fire('click');
  assert.deepEqual([els.quick.hidden, els.more.hidden, els.keyRow.hidden], [true, false, false]);
  assert.deepEqual([els.dockQuick.ariaPressed, els.dockMore.ariaPressed], ['false', 'true']);
  els.keyQuick.fire('click');
  assert.deepEqual([els.quick.hidden, els.more.hidden, els.keyRow.hidden], [false, true, true]);
  els.keyQuick.fire('click');
  assert.equal(els.quick.hidden, true);
  els.dockMore.fire('click');
  els.dockMore.fire('click');
  assert.equal(els.more.hidden, true);
});

test('F keys folds F1 to F12 out and in, and is folded again when the panel opens', async () => {
  await controlOn();
  els.dockMore.fire('click');
  assert.deepEqual([els.moreFnKeys.hidden, els.moreFn.ariaExpanded ?? 'false'], [true, 'false']);
  els.moreFn.fire('click');
  assert.deepEqual([els.moreFnKeys.hidden, els.moreFn.ariaExpanded], [false, 'true']);
  // A redraw with the panel open leaves them out.
  driver.onMode('touch');
  assert.equal(els.moreFnKeys.hidden, false);
  driver.onMode('pad');
  els.moreFn.fire('click');
  assert.deepEqual([els.moreFnKeys.hidden, els.moreFn.ariaExpanded], [true, 'false']);
  els.moreFn.fire('click');
  els.dockMore.fire('click');
  els.dockMore.fire('click');
  assert.deepEqual([els.more.hidden, els.moreFnKeys.hidden, els.moreFn.ariaExpanded], [false, true, 'false']);
});

test('the chip and the ✕ stay while the keyboard is open, upright and on its side', async () => {
  await sized(async () => {
    for (const [w, h] of [[360, 800], [800, 360]]) {
      turn(w, h);
      await controlOn();
      assert.equal(els.topTools.hidden, false);
      els.dockKeys.fire('click');
      keyboardTo(150);
      assert.equal(els.dock.hidden, h > w, 'only upright the dock gives way');
      assert.equal(els.topTools.hidden, false, 'Control and Close are always in reach');
      keyboardTo(0);
    }
  });
});

test('Quick sits above the dock, or above the key row with the keyboard open, and the picture and the note keep clear of it', async () => {
  await sized(async () => {
    // Upright, 360 x 800: the picture is 360 x 202.5 at 0, 298.75.
    turn(360, 800);
    await controlOn();
    assert.equal(zoomNow(), 'translate(0px, -28px) scale(1)', 'above the dock');
    els.dockQuick.fire('click');
    // 800 - 56 - 56 = 688 px are left.
    assert.equal(zoomNow(), 'translate(0px, -56px) scale(1)');
    assert.deepEqual([els.quick.style.bottom ?? '', els.noteStack.style.marginBottom], ['', '56px'], 'the note line rises above it');
    // With the keyboard open: 800 - 300 - 24 - 44 - 56 = 376 px are left.
    els.dockKeys.fire('click');
    keyboardTo(300);
    assert.deepEqual([els.dock.hidden, els.keyRow.hidden, els.quick.hidden], [true, false, false]);
    assert.equal(els.quick.style.bottom, 'calc(324px + 2.75rem)');
    assert.equal(els.noteStack.style.marginBottom, '56px');
    assert.equal(zoomNow(), 'translate(0px, -212px) scale(1)');
    keyboardTo(0);
    els.dockQuick.fire('click');
    assert.equal(zoomNow(), 'translate(0px, -28px) scale(1)');
    assert.equal(els.noteStack.style.marginBottom, '');
    // On its side, 800 x 360: the picture is 640 x 360 at 80, 0. Quick is a column left of the dock.
    turn(800, 360);
    assert.equal(zoomNow(), 'translate(-28px, 0px) scale(1)');
    els.dockQuick.fire('click');
    assert.equal(zoomNow(), 'translate(-56px, 0px) scale(1)');
    assert.equal(els.noteStack.style.marginBottom, '', 'a column at the side lifts nothing');
    // There with the keyboard open the column has no room: it is a row above the key row.
    els.dockKeys.fire('click');
    keyboardTo(150);
    assert.equal(els.quick.style.bottom, 'calc(174px + 2.75rem)');
    assert.equal(els.noteStack.style.marginBottom, '56px');
    keyboardTo(0);
  });
});

/** The declarations of every rule in screen.css with exactly this selector, comments left out. */
const css = readFileSync(new URL('screen.css', APP), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
const declared = (selector) => Object.fromEntries([...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
  .filter((m) => m[1].trim() === selector)
  .flatMap((m) => m[2].split(';').map((d) => d.trim()).filter(Boolean))
  .map((d) => [d.slice(0, d.indexOf(':')).trim(), d.slice(d.indexOf(':') + 1).trim()]));

/** A stylesheet length in px on a stage `h` px high, with no safe insets: calc, min, max and var. */
function pxIn(value, vars, h) {
  let text = value;
  for (let i = 0; i < 9 && text.includes('var('); i += 1) {
    text = text.replace(/var\((--[\w-]+)(?:, ([^()]*))?\)/g, (_, name, other) => `(${vars[name] || other})`);
  }
  text = text.replace(/env\([^()]*\)/g, '0').replace(/\bcalc\b/g, '').replace(/\b(min|max)\(/g, 'Math.$1(')
    .replace(/([\d.]+)(rem|px|dvh|%)/g, (_, n, unit) => `(${n}*${{ rem: 16, px: 1, dvh: h / 100, '%': h / 100 }[unit]})`);
  assert.match(text, /^(?:Math\.(?:min|max)|[\d.\s()*+,-])+$/, `${value} is a length this test can read`);
  return Function(`return ${text}`)();
}

test('the ⋯ panel stops below Control and Close, whatever the keyboard and the Compose bar leave of the stage', async () => {
  const tools = declared('.top-tools');
  const button = declared('.top-tools button');
  await sized(async () => {
    for (const [w, h, kb, compose] of [[812, 375, 210], [800, 360, 0], [360, 560, 260], [360, 560, 260, true], [360, 480, 0, true], [360, 800, 300]]) {
      const name = `${w} x ${h}, keyboard ${kb}${compose ? ', Compose' : ''}`;
      turn(w, h);
      await controlOn();
      if (compose) driver.onTyping('compose');
      if (kb > 0) {
        els.dockKeys.fire('click');
        keyboardTo(kb);
      }
      driver.onMore(true);
      assert.deepEqual([els.more.hidden, els.topTools.hidden], [false, false], name);
      const upright = h >= w;
      const rule = { ...declared('.more'), ...(upright && !els.dock.hidden ? declared('.stage:has(.dock:not([hidden])) .more') : {}), ...els.more.style };
      const px = (value) => pxIn(value, rule, h);
      // Its foot sits on the key row, over the Compose bar and the keyboard or the dock.
      const skirt = kb > 0 ? SKIRT : 0;
      const foot = kb + skirt + (compose ? 50 : 0) + 44 + (upright && kb === 0 ? 56 : 0);
      assert.equal(px(rule.bottom), foot, `${name}: its foot`);
      const top = h - foot - px(rule['max-height']);
      const toolsEnd = pxIn(tools.top, {}, h) + pxIn(button.height, {}, h);
      assert.ok(top >= toolsEnd + 4, `${name}: its top at ${top}, Control and Close end at ${toolsEnd}`);
      // One row of keys still fits in it. On its side with the keyboard open the skirt comes out of
      // that row: what is left scrolls.
      const least = 44 + 16 - (upright ? 0 : skirt);
      assert.ok(px(rule['max-height']) >= least, `${name}: ${px(rule['max-height'])} px high`);
      driver.onMore(false);
      driver.onTyping('live');
      keyboardTo(0);
    }
  });
});

// ---- The skirt: the bars sit 24 px above where the phone says its keyboard ends ----

/** Where everything that is placed by the keyboard's height is, as the page sets it. */
const placed = () => ({
  keyRow: els.keyRow.style.bottom ?? '', compose: els.composeBar.style.bottom ?? '', quick: els.quick.style.bottom ?? '',
  panel: els.more.style.getPropertyValue('--keyboard'), notes: els.noteStack.style.bottom ?? '',
});
const NOT_PLACED = { keyRow: '', compose: '', quick: '', panel: '', notes: '' };
const skirted = () => els.stage.classList.contains('on-keyboard');

test('with a keyboard of N px everything on it sits at N + 24 px, upright and on its side', async () => {
  await sized(async () => {
    for (const [w, h, kb] of [[360, 800, 300], [360, 800, 341], [800, 360, 150]]) {
      turn(w, h);
      await controlOn();
      driver.onTyping('compose');
      driver.onQuick(true);
      els.dockKeys.fire('click');
      keyboardTo(kb);
      const at = kb + 24;
      const all = { keyRow: `${at}px`, compose: `${at}px`, quick: `calc(${at}px + 2.75rem)`, panel: `${at}px`, notes: `calc(${at}px + 3.25rem)` };
      assert.deepEqual(placed(), all, `${w} x ${h}, keyboard ${kb}`);
      driver.onQuick(false);
      driver.onMore(true);
      assert.deepEqual(placed(), all, `${w} x ${h}, keyboard ${kb}, the panel open`);
      driver.onMore(false);
      driver.onTyping('live');
      keyboardTo(0);
    }
  });
});

test('with the keyboard shut nothing is placed by it and there is no skirt: with ⋯, Quick and Compose too', async () => {
  await sized(async () => {
    for (const [w, h] of [[360, 800], [800, 360]]) {
      turn(w, h);
      await controlOn();
      const shut = (what) => {
        assert.deepEqual(placed(), NOT_PLACED, `${w} x ${h}, ${what}`);
        assert.equal(skirted(), false, `${w} x ${h}, ${what}`);
      };
      shut('the dock alone');
      driver.onMore(true);
      assert.equal(els.keyRow.hidden, false);
      shut('⋯ open');
      driver.onTyping('compose');
      shut('⋯ open in Compose');
      driver.onMore(false);
      driver.onQuick(true);
      shut('Quick in Compose');
      driver.onQuick(false);
      driver.onTyping('live');
      // A bar of the browser's that takes less than a keyboard would is no keyboard.
      keyboardTo(119);
      shut('119 px gone');
      // Open and shut again: everything goes back.
      els.dockKeys.fire('click');
      keyboardTo(150);
      assert.equal(skirted(), true);
      keyboardTo(0);
      shut('after the keyboard');
    }
  });
});

test('the usable area is 24 px shorter with the keyboard open, and as before with it shut', async () => {
  await sized(async () => {
    // Upright, 360 x 800, the picture's middle at 400: it is drawn in the middle of the usable area.
    turn(360, 800);
    await controlOn();
    const areaHeight = () => 2 * (400 + Number(zoomNow().match(/, (-?[\d.]+)px\)/)[1]));
    assert.equal(areaHeight(), 800 - 56, 'shut: less the dock');
    driver.onMore(true);
    assert.equal(areaHeight(), 800 - 56 - 44, 'shut, ⋯ open: less the key row');
    driver.onMore(false);
    els.dockKeys.fire('click');
    keyboardTo(300);
    assert.equal(areaHeight(), 800 - 300 - 24 - 44);
    driver.onTyping('compose');
    assert.equal(areaHeight(), 800 - 300 - 24 - 44 - 50, 'and the Compose bar');
    driver.onTyping('live');
    keyboardTo(0);
    assert.equal(areaHeight(), 800 - 56);
  });
});

test('the skirt is on the stage only while the keyboard\'s height is in use, and goes with control', async () => {
  await sized(async () => {
    turn(360, 800);
    await controlOn();
    assert.equal(skirted(), false);
    els.dockKeys.fire('click');
    assert.equal(skirted(), false, 'asked for, not there yet');
    keyboardTo(300);
    assert.equal(skirted(), true);
    driver.onMore(true);
    assert.equal(skirted(), true, 'the panel open too');
    driver.onMore(false);
    turn(800, 360);
    assert.equal(skirted(), true, 'on its side too');
    turn(360, 800);
    // Control goes off with the keyboard still up: no bar is left, so no skirt.
    els.dockControl.fire('click');
    assert.equal(els.keyRow.hidden, true, 'control is off');
    assert.equal(skirted(), false);
  });
});

test('the stylesheet paints the skirt in the bars\' ground under the Compose bar, or under the key row when that is not there', () => {
  assert.equal(KEYBOARD_SKIRT, SKIRT, 'the script\'s number is the stylesheet\'s');
  const rules = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].filter((m) => m[1].includes('on-keyboard'));
  assert.equal(rules.length, 1, 'one rule, and nothing else hangs on the class');
  const [, selectors, body] = rules[0];
  assert.deepEqual(selectors.split(',').map((s) => s.trim()), [
    '.stage.on-keyboard .compose-bar::after',
    '.stage.on-keyboard:has(.compose-bar[hidden]) .key-row::after',
  ]);
  // It hangs below the bar, out of its layout. As a part of the bar it takes the presses on it, so
  // none of them goes to the picture and to the PC.
  assert.deepEqual(Object.fromEntries(body.split(';').map((d) => d.trim()).filter(Boolean).map((d) => d.split(/:\s*/))), {
    content: "''", position: 'absolute', top: '100%', left: '0', right: '0', height: `${SKIRT}px`, background: 'var(--ground)',
  });
  for (const bar of ['.key-row', '.compose-bar']) assert.equal(declared(bar).background, 'var(--ground)', bar);
});

test('in Compose the bar stays above the dock with the keyboard shut, so ⌨ finds its line, and Quick sits above it', async () => {
  await sized(async () => {
    turn(360, 800);
    await controlOn();
    driver.onTyping('compose');
    assert.deepEqual([els.composeBar.hidden, els.keyRow.hidden], [false, true]);
    els.dockQuick.fire('click');
    assert.equal(els.quick.style.marginBottom, '50px');
    assert.equal(els.noteStack.style.marginBottom, '106px');
    driver.onTyping('live');
    // On its side it comes with the key row, as before.
    turn(800, 360);
    driver.onTyping('compose');
    assert.equal(els.composeBar.hidden, true);
    driver.onTyping('live');
  });
});

test('Touch: the finger that closes Quick clicks where it saw the desktop, and so does a second tap; the picture moves after', async () => {
  await sized(async () => {
    turn(360, 800);
    const r = await controlOn();
    driver.onMode('touch');
    els.dockQuick.fire('click');
    assert.equal(zoomNow(), 'translate(0px, -56px) scale(1)');
    // The desktop's middle is seen at 180, 344.
    stamp = clock.steady;
    const from = r.gate.calls.length;
    down(180, 344);
    assert.equal(els.quick.hidden, true, 'Quick is gone at once');
    assert.equal(zoomNow(), 'translate(0px, -56px) scale(1)', 'the picture stays under the finger');
    stamp += 40;
    up(180, 344);
    await p.pass(r, 200);
    assert.equal(zoomNow(), 'translate(0px, -56px) scale(1)', 'a second tap may come');
    stamp = clock.steady;
    down(180, 344);
    stamp += 40;
    up(180, 344);
    await p.pass(r, 100);
    const places = clicksOf(r, from).map((c) => [Math.floor((c.nx * 1280) / 65536), Math.floor((c.ny * 720) / 65536)]);
    assert.deepEqual(places, [[640, 360], [640, 360], [640, 360], [640, 360]], 'a double-click at one place');
    await p.pass(r, 600);
    assert.equal(zoomNow(), 'translate(0px, -28px) scale(1)', 'then it takes the room Quick left');
    driver.onMode('pad');
  });
});

test('a new size of the video in the middle of that wait does not move the picture either; a turn of the phone ends it', async () => {
  await sized(async () => {
    turn(360, 800);
    const r = await controlOn();
    driver.onMode('touch');
    els.dockQuick.fire('click');
    stamp = clock.steady;
    const from = r.gate.calls.length;
    // The PC sends a larger picture of the same shape: under the finger, then before the second tap.
    const newSize = (w, h) => {
      els.video.videoWidth = w;
      els.video.videoHeight = h;
      els.video.fire('resize');
    };
    down(180, 344);
    newSize(1920, 1080);
    assert.equal(zoomNow(), 'translate(0px, -56px) scale(1)', 'the finger is down');
    stamp += 40;
    up(180, 344);
    await p.pass(r, 200);
    newSize(1280, 720);
    assert.equal(zoomNow(), 'translate(0px, -56px) scale(1)', 'a second tap may come');
    stamp = clock.steady;
    down(180, 344);
    stamp += 40;
    up(180, 344);
    await p.pass(r, 100);
    const places = clicksOf(r, from).map((c) => [Math.floor((c.nx * 1280) / 65536), Math.floor((c.ny * 720) / 65536)]);
    assert.deepEqual(places, [[640, 360], [640, 360], [640, 360], [640, 360]], 'both clicks at one place');
    await p.pass(r, 600);
    assert.equal(zoomNow(), 'translate(0px, -28px) scale(1)', 'then it takes the room Quick left');
    // A turn in the wait: everything has a new place, and nothing of Quick is counted any more.
    els.dockQuick.fire('click');
    stamp = clock.steady;
    down(180, 344);
    turn(800, 360);
    assert.equal(zoomNow(), 'translate(-28px, 0px) scale(1)');
    up(180, 344);
    await p.pass(r, 1000);
    assert.equal(zoomNow(), 'translate(-28px, 0px) scale(1)');
    driver.onMode('pad');
  });
});

test('control going off in the middle of that wait leaves no timer that moves the picture', async () => {
  await sized(async () => {
    turn(360, 800);
    const r = await controlOn();
    els.dockQuick.fire('click');
    stamp = clock.steady;
    down(180, 344);
    stamp += 40;
    up(180, 344);
    els.dockControl.fire('click');
    assert.equal(model().control, 'off');
    const seen = zoomNow();
    await p.pass(r, 1000);
    assert.equal(zoomNow(), seen);
  });
});
