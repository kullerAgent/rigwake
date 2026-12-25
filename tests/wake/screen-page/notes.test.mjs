// The notes of the screen page ("Rules 10 and 11" in the design of the calmer controls): one slim
// line with a light, the lock line above it in one stack, and the padlock at Control that stays when
// the lock line has gone. The UI runs on the stand-in browser of harness.mjs and the test hands it
// the views, as the driver does. What only a browser can draw is read from screen.html and
// screen.css themselves. Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/notes.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { APP, browser, dom } from './harness.mjs';

browser();
const ui = await import(new URL('screen-ui.js', APP).href);
const sv = await import(new URL('screen-view.js', APP).href);
const { els } = ui;
const html = readFileSync(new URL('screen.html', APP), 'utf8').replaceAll('\r\n', '\n');
const css = readFileSync(new URL('screen.css', APP), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');

/** A live picture with control off, and with control on; `more` is what the view has besides. */
const off = (more = {}) => ({
  name: 'live', text: '', detail: '', button: null, scan: false, wake: false, picture: true, dim: false, close: true,
  ...sv.CTL_PLAIN, ...more,
});
const on = (more = {}) => off({ control: 'on', frame: 'on', dock: true, keys: true, close: false, ...more });

const MARK_WORDS = "This PC won't lock when you leave";
const tagOf = (id) => html.match(new RegExp(`<[a-z]+\\b[^>]*\\bid="${id}"[^>]*>`))?.[0] ?? '';
const inside = (id) => html.match(new RegExp(`<([a-z]+)\\b[^>]*\\bid="${id}"[^>]*>([\\s\\S]*?)</\\1>`))?.[2] ?? '';

/** Every rule of the stylesheet as [its selectors, its declarations]. Those inside an @media are here too. */
const rules = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => [
  m[1].split(',').map((s) => s.trim()),
  Object.fromEntries(m[2].split(';').map((d) => d.trim()).filter(Boolean)
    .map((d) => [d.slice(0, d.indexOf(':')).trim(), d.slice(d.indexOf(':') + 1).trim()])),
]);
/** What the stylesheet sets for exactly this selector, alone or in a list. */
const declared = (selector) => Object.assign({}, ...rules.filter(([names]) => names.includes(selector)).map(([, set]) => set));
/** A length in rem, as px. */
const px = (value) => {
  assert.match(value ?? '', /^[\d.]+rem$/, `${value} is a length in rem`);
  return Number.parseFloat(value) * 16;
};

// ---- Rule 10: the line ----

test('the two lines are read out, in one stack on the stage, the lock line above', () => {
  assert.match(tagOf('noteStack'), /class="note-stack"/);
  const stack = html.match(/<div id="noteStack"[^>]*>([\s\S]*?)<\/div>/)?.[1] ?? '';
  assert.deepEqual([...stack.matchAll(/id="([^"]+)"/g)].map((m) => m[1]), ['endLockNote', 'ctlNote']);
  for (const id of ['endLockNote', 'ctlNote']) {
    assert.match(tagOf(id), /class="ctl-note"/, id);
    assert.match(tagOf(id), /role="status"/, id);
    // There all the time, so a screen reader reads what comes into it.
    assert.doesNotMatch(tagOf(id), /\shidden[\s>]/, id);
  }
  assert.match(tagOf('endLockNote'), /data-tone="warn"/, 'an amber light');
  const at = html.indexOf('id="noteStack"');
  assert.ok(at > html.indexOf('id="stage"') && at < html.indexOf('id="scanner"'));
  // A touch goes through it to the picture.
  assert.equal(declared('.note-stack')['pointer-events'], 'none');
  assert.equal(declared('.ctl-note')['pointer-events'], 'none');
});

test('the note has its tone on the line, and the same view again writes nothing', () => {
  ui.show(on({ ctlNote: 'x', ctlTone: 'warn' }));
  assert.deepEqual([els.ctlNote.textContent, els.ctlNote.dataset.tone], ['x', 'warn']);
  ui.show(on({ ctlNote: 'x', ctlTone: 'info' }));
  assert.equal(els.ctlNote.dataset.tone, 'info', 'the tone alone is a change too');
  const { writes } = dom;
  ui.show(on({ ctlNote: 'x', ctlTone: 'info' }));
  assert.equal(dom.writes, writes);
  ui.show(on());
  assert.deepEqual([els.ctlNote.textContent, els.ctlNote.dataset.tone], ['', '']);
});

test('the light is amber, and dim for plain information and for the HDR note', () => {
  assert.equal(declared('.ctl-note::before').background, 'var(--amber)');
  assert.equal(declared(".ctl-note[data-tone='info']::before").background, 'var(--ink-dim)');
  assert.equal(declared('.hdr-note::before').background, 'var(--ink-dim)');
  for (const light of ['.ctl-note::before', '.hdr-note::before']) {
    const set = declared(light);
    assert.deepEqual([set.content, set.width, set.height, set['border-radius']], ["''", '0.375rem', '0.375rem', '50%'], light);
  }
});

test('the line goes across the phone, at most 32rem and centred, its words on the left; an empty one is not seen', () => {
  const stack = declared('.note-stack');
  assert.equal(stack.left, 'max(env(safe-area-inset-left), 0.75rem)');
  assert.equal(stack.right, 'max(env(safe-area-inset-right), 0.75rem)');
  assert.equal(stack.bottom, 'max(env(safe-area-inset-bottom), 0.75rem)', 'with no dock, where the note was');
  assert.deepEqual([stack['max-width'], stack['margin-inline']], ['32rem', 'auto']);
  assert.equal(declared('.ctl-note')['text-align'], 'left');
  assert.equal(declared('.hdr-note')['text-align'], 'left');
  // Out of the stack's flow, so it takes neither room nor the gap.
  assert.deepEqual(declared('.ctl-note:empty'), { position: 'absolute', opacity: '0' });
});

test('on its side the line stays clear of the dock\'s column and of Quick\'s', () => {
  const dock = '3.5rem + env(safe-area-inset-right)';
  assert.equal(declared('.dock').width, `calc(${dock})`);
  assert.equal(declared('.stage:has(.key-row[hidden]) .quick').width, '3.5rem');
  assert.equal(declared('.stage:has(.dock:not([hidden])) .note-stack').right, `calc(${dock} + 0.75rem)`);
  assert.equal(declared('.stage:has(.key-row[hidden]):has(.quick:not([hidden])) .note-stack').right, `calc(${dock} + 3.5rem + 0.75rem)`);
});

test('no note of the tables is more than three lines on a phone 360 px wide', () => {
  const note = declared('.ctl-note');
  const light = declared('.ctl-note::before');
  const side = px(note.padding.split(' ')[1]);
  const size = px(note['font-size']);
  assert.match(note['letter-spacing'], /^-?[\d.]+em$/);
  // Every character of Martian Mono is 0.7em wide.
  const step = size * (0.7 + Number.parseFloat(note['letter-spacing']));
  const room = 360 - 2 * 12 - 2 * side - px(light.width) - px(note.gap);
  const perLine = Math.floor(room / step);
  const linesOf = (text) => {
    let lines = 1;
    let used = 0;
    for (const word of text.split(' ')) {
      const next = used === 0 ? word.length : used + 1 + word.length;
      if (next > perLine) lines += 1;
      used = next > perLine ? word.length : next;
    }
    return lines;
  };
  const tables = [sv.CTL_NOTES, sv.CTL_WORDS, sv.STOP_NOTES].flatMap((table) => Object.values(table));
  const texts = [...tables, sv.NOT_LOCKED_NOTE, sv.PIN_NOTE, sv.NO_UNLOCK_NOTE].map((n) => n.text).concat(sv.END_LOCK_NOTE);
  assert.equal(Math.max(...texts.map((text) => text.length)), 117);
  for (const text of texts) assert.ok(linesOf(text) <= 3, `${linesOf(text)} lines of ${perLine}: ${text}`);
  assert.ok(linesOf(sv.END_LOCK_NOTE) <= 2);
});

test('the HDR note keeps its place under the pill', () => {
  const note = declared('.hdr-note');
  assert.equal(note.top, 'calc(max(env(safe-area-inset-top), 0.5rem) + 2.75rem)');
  assert.equal(note.left, 'max(env(safe-area-inset-left), 0.75rem)');
});

// ---- Rule 11: the lock line and the padlock ----

test('the lock line is a line of its own beside a note, and its old place under the top row is gone', () => {
  ui.show(on({ endLockNote: 'lock words', endLockMark: true, ctlNote: 'x', ctlTone: 'info' }));
  assert.deepEqual([els.endLockNote.textContent, els.ctlNote.textContent], ['lock words', 'x']);
  ui.show(on({ endLockMark: true, ctlNote: 'x', ctlTone: 'info' }));
  assert.deepEqual([els.endLockNote.textContent, els.ctlNote.textContent], ['', 'x']);
  ui.show(on());
  assert.equal(css.includes('end-lock-note'), false);
});

test('the padlock is at Control for as long as the PC stays open, with control on and off', () => {
  const marked = () => els.stage.classList.contains('stays-open');
  for (const view of [on, off]) {
    ui.show(view({ endLockNote: 'lock words', endLockMark: true }));
    assert.equal(marked(), true);
    ui.show(view({ endLockMark: true }));
    assert.equal(marked(), true, 'the line has gone, the padlock stays');
    ui.show(view());
    assert.equal(marked(), false);
  }
});

test('the padlock is a drawing with hidden words in both buttons, unseen until the stage says so', () => {
  for (const id of ['dockControl', 'control']) {
    const button = inside(id);
    assert.match(button, /<svg class="lock-mark" viewBox="0 0 24 24" aria-hidden="true">/, id);
    assert.ok(button.includes(`Control <span class="sr lock-words">${MARK_WORDS}</span>`), `${id}: its own name first`);
  }
  // Not there at all without the mark: no place, and nothing to read out.
  for (const part of ['.lock-mark', '.lock-words']) {
    assert.equal(declared(part).display, 'none', part);
    assert.equal(declared(`.stage.stays-open ${part}`).display, 'block', part);
  }
  assert.equal(declared('.lock-mark').stroke, 'var(--amber)');
  assert.equal(declared('.lock-mark').fill, 'none');
  // In the lit chip it stands in the light's place.
  assert.equal(declared('.stage.stays-open .chip-light').display, 'none');
});
