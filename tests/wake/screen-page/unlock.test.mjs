// The screen page with the PC locked (the design of 2026-12-22, its plan's part P1): the Unlock
// button in the Locked view, its one text on ctl, the helper's answers, and the page with a helper
// that knows nothing of it. The driver runs in Node on the stand-in browser of harness.mjs and the
// test plays the helper (play.mjs). Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/unlock.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { APP, browser, load, settle, state } from './harness.mjs';
import { HELLO_CTL, assertOver, ctlStateText, player, stateText } from './play.mjs';

browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic } = page;
const keys = await logic.deriveKeys(logic.DEV_BOND.b);
const p = player(page, keys);
const html = readFileSync(new URL('screen.html', APP), 'utf8');
const css = readFileSync(new URL('screen.css', APP), 'utf8');
const tagOf = (id) => html.match(new RegExp(`<[a-z]+\\b[^>]*\\bid="${id}"[^>]*>`))?.[0] ?? '';

/** The hello of the installed 0.5.0, and of a helper that knows lock_open. */
const HELLO_AWAY = HELLO_CTL.replace('}', ',"away":1}');
const HELLO_LOCK = HELLO_CTL.replace('}', ',"away":1,"lock":1}');
const OPEN_YES = '{"y":"lock_open","ok":true,"r":"ctrl"}';
const openNo = (r) => JSON.stringify({ y: 'lock_open', ok: false, r });
const PIN_NOTE = 'Windows is locked. Tap Control to type your PIN.';

/** The texts about the lock the page sent, as they went. */
const asked = (r) => r.ctl.sent.filter((text) => text.includes('lock'));
const says = async (r, ...texts) => {
  for (const data of texts) r.ctl.onmessage({ data });
  await settle();
};

/** A link to a PC that is locked already, from a helper that says `hello`. */
async function toLocked({ hello = HELLO_LOCK, allow = true, s = 'locked' } = {}) {
  await p.fresh();
  const r = await p.toLinked();
  await says(r, hello, ctlStateText(allow), stateText(s));
  assert.equal(state(), 'locked');
  return r;
}

async function closed(r) {
  els.close.fire('click');
  await assertOver(r);
  assert.equal(els.unlock.hidden, true, 'gone with the session');
}

test('the button is under the words of the Locked view, in the page\'s own look and big enough to tap', () => {
  const tag = tagOf('unlock');
  assert.match(tag, /^<button\b/);
  assert.match(tag, /type="button"/);
  assert.match(tag, /\shidden[\s>]/);
  assert.match(tag, /class="cta unlock"/);
  assert.ok(html.includes('>Unlock</button>'));
  const at = html.indexOf('id="unlock"');
  assert.ok(at > html.indexOf('id="stageWords"') && at < html.indexOf('id="pill"'));
  // The words' layer takes no touches; the button in it does.
  assert.match(css, /\.unlock \{[^}]*pointer-events: auto;/);
  assert.match(css, /\.cta,\s*\.ghost \{[^}]*min-height: 3\.5rem;/);
});

test('a tap on Unlock sends the one text once, and the lock screen says to tap Control', async () => {
  const r = await toLocked();
  assert.equal(els.stageWords.textContent, 'The PC is locked');
  assert.equal(els.unlock.hidden, false);
  assert.equal(Boolean(els.unlock.disabled), false);
  assert.deepEqual(asked(r), [], 'nothing goes by itself');
  els.unlock.fire('click');
  els.unlock.fire('click');
  await settle();
  assert.deepEqual(asked(r), ['{"y":"lock_open"}']);
  assert.equal(els.unlock.disabled, true, 'it waits');
  await says(r, OPEN_YES);
  els.unlock.fire('click');
  assert.deepEqual(asked(r), ['{"y":"lock_open"}'], 'nothing more after the yes');
  assert.equal(els.ctlNote.textContent, '');
  await says(r, stateText('live', 'lock'));
  p.showFrame(r);
  await settle();
  assert.equal(state(), 'live');
  assert.equal(els.unlock.hidden, true);
  assert.equal(els.deskLabel.textContent, 'Lock screen');
  assert.equal(els.ctlNote.textContent, PIN_NOTE);
  await closed(r);
});

test('an old helper\'s hello shows no button, and neither do Allow control unticked and a permission prompt', async () => {
  for (const given of [{ hello: HELLO_CTL }, { hello: HELLO_AWAY }, { allow: false }, { s: 'secure' }]) {
    const r = await toLocked(given);
    assert.equal(els.unlock.hidden, true, JSON.stringify(given));
    els.unlock.fire('click');
    await settle();
    assert.deepEqual(asked(r), [], JSON.stringify(given));
    await closed(r);
  }
});

test('a no says why, and the button is free again', async () => {
  const r = await toLocked();
  const words = [
    ['none', 'Could not open the lock'], ['state', 'Could not open the lock'],
    ['too_many', 'Too many tries. Wait a minute.'],
    ['off', "Control is switched off at the PC. Right-click the RigWake screen icon by the PC's clock and tick Allow control."],
  ];
  for (const [i, [why, text]] of words.entries()) {
    els.unlock.fire('click');
    await says(r, openNo(why));
    assert.equal(els.ctlNote.textContent, text, why);
    assert.equal(els.unlock.disabled, false, why);
    assert.equal(asked(r).length, i + 1);
  }
  assert.equal(state(), 'locked');
  await closed(r);
});

test('with no answer in 4 s the button is free again, and an answer not asked for is dropped', async () => {
  const r = await toLocked();
  await says(r, openNo('none'));
  assert.equal(els.ctlNote.textContent, '', 'never asked for');
  els.unlock.fire('click');
  await p.pass(r, 3800, { frames: false });
  assert.equal(els.unlock.disabled, true);
  // Another shape is no answer.
  await says(r, '{"y":"lock_open","ok":false,"r":"none","x":1}', '{"y":"lock_open","ok":false}');
  assert.equal(els.unlock.disabled, true);
  await p.pass(r, 400, { frames: false });
  assert.equal(els.unlock.disabled, false);
  assert.equal(els.ctlNote.textContent, '');
  await says(r, openNo('none'));
  assert.equal(els.ctlNote.textContent, '', 'too late');
  els.unlock.fire('click');
  assert.equal(asked(r).length, 2);
  await closed(r);
});
