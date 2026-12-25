// The screen page's driver in development mode, with the bond (stage 2, build step 4): the test
// panel's bond reset, a bond made in memory with no store written, and what the report and the
// record say of a bond: nothing. The driver runs in Node on the stand-in browser of harness.mjs,
// whose storage throws when touched here, and the test plays the helper (play.mjs). Nothing
// listens on a port and nothing touches the network: the panel's post goes to the stand-in's
// fetch.
// Every secret, number and fingerprint here is made up for the tests, or is one of the fixed
// development ones. A bond value is compared as true or false, so a failing test prints none.
// Run alone: node --test tests/wake/screen-page/control-bond-dev.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { advance, browser, load, pageHide, reload, seen, settle, state, timers, until } from './harness.mjs';
import { BOND_B, BOND_D, BOND_U, NH, PC_PRINT, PHONE_PRINT, assertOver, ctlStateOf, made32, player } from './play.mjs';

browser({ hostname: '127.0.0.1', search: '?dev' });
const page = await load();
const { els, logic } = page;
/** The development code's pairing, the fixed development bond, and the bond the stand-in helper makes. */
const code = logic.parseScreenCode(logic.DEV_CODE);
const qr = player(page, await logic.deriveKeys(code.k));
const fixed = player(page, await logic.deriveKeys(logic.DEV_BOND.b));
const made = player(page, await logic.deriveKeys(Uint8Array.from(BOND_B)));
const dev = () => globalThis.window.screenDev;

const detail = () => (els.detail.hidden ? '' : els.detail.textContent);
const kinds = (r) => qr.bondSaid(r).map((m) => (m.y === 'bye' ? `bye/${m.r}` : m.y));
const finishShown = () => state() === 'ready' && !els.mainButton.hidden && els.mainButton.textContent === 'Finish pairing';
const viewShown = () => state() === 'ready' && !els.dial.hidden && els.mainButton.hidden;

/** The driver of the newest load. */
let { driver } = page;
/** A click on the test panel's bond reset, as the browser hands the click to the row that holds it. */
function clickReset() {
  const button = { tagName: 'button', dataset: { command: 'bond reset' } };
  button.closest = (sel) => (sel === 'button' ? button : null);
  els.panelControl.fire('click', { target: button });
}
/**
 * A press on bond reset, and the page's new record being in: its keys are made by Web Crypto, so
 * the record is waited for, by the model it brings, and not assumed.
 */
async function pressReset() {
  const was = driver.modelNow();
  clickReset();
  await until(() => driver.modelNow() !== was && finishShown(), 'Finish pairing');
}
/**
 * The page loaded again, on a new day: development mode's record is the fixed bond once more.
 * The load is waited for too.
 */
async function loadAgain() {
  pageHide();
  await fixed.fresh();
  driver = await reload();
  await until(() => driver.modelNow().paired, 'the load');
}
/** A new day with nothing running, and the page put on the development code by bond reset. */
async function reset() {
  await loadAgain();
  await pressReset();
}
/** Every string, and every number, anywhere in a value. */
function leaves(value) {
  if (typeof value === 'string' || typeof value === 'number') return [value];
  if (value && typeof value === 'object') return Object.values(value).flatMap(leaves);
  return [];
}

test('bond reset: the command is posted, and the page is on the development code with Finish pairing', async () => {
  // Development mode opens on the fixed development bond: View screen.
  await until(viewShown, 'the load');
  await fixed.fresh();
  const fetches = seen.fetches.length;
  await pressReset();
  assert.equal(detail(), 'One more step at the PC: compare a 6-digit code.');
  assert.equal(seen.fetches.length, fetches + 1, 'one post');
  const post = seen.fetches[fetches];
  assert.equal(post.url, '/dev-ntfy/rws-dev-test');
  assert.equal(post.init.method, 'POST');
  assert.equal(post.init.body, 'bond reset');

  // Finish pairing: no full screen, and the start goes out under the development code's keys.
  const asked = seen.fullScreen.asked;
  const r = await qr.bondToReply();
  assert.equal(seen.fullScreen.asked, asked);
  assert.equal(r.source.url, `/dev-ntfy/${code.d}/sse`);
  assert.equal(r.startCall.url, `/dev-ntfy/${code.u}`);
  assert.equal(r.start.y, 'start');
  els.bondCancel.fire('click');
  await assertOver(r);
  assert.equal(seen.storageTouched, 0, 'development mode touches no storage');
});

test('bond reset closes a session first, starts the 10 minutes afresh, and brings a card back to Finish pairing', async () => {
  // In a viewing session on the fixed development bond.
  await loadAgain();
  assert.equal(viewShown(), true);
  const view = await fixed.toLive();
  await pressReset();
  await assertOver(view);
  assert.equal(view.ctl.sent.some((text) => text === '{"y":"bye","r":"closed"}'), true, 'the session said bye');

  // Pressed again 9 minutes later, the record's time starts again: the tap 9 minutes after that still asks.
  await advance(540_000);
  await pressReset();
  await advance(540_000);
  assert.equal(finishShown(), true);
  let r = await qr.bondToReply();
  els.bondCancel.fire('click');
  await assertOver(r);

  // Left alone past the 10 minutes, the record is over at the tap, as a scanned one is.
  await advance(120_000);
  const sources = seen.sources.length;
  els.mainButton.fire('click');
  assert.equal(els.words.textContent, 'Pairing ran out. Pair again at the PC.');
  assert.equal(seen.sources.length, sources, 'no start goes out');
  // bond reset is development mode's way back from there.
  await pressReset();

  // In a bond's own session: it is closed, and the page is back at Finish pairing.
  r = await qr.toBondCode();
  clickReset();
  await settle();
  await assertOver(r);
  assert.equal(finishShown(), true);
  assert.equal(els.bondCode.hidden, true);
  assert.equal(seen.storageTouched, 0);
});

test('a bond made in development mode lives in memory: no store is touched, and a reload is back on the fixed bond', async () => {
  await reset();
  const r = await qr.toBondQuestion();
  els.bondYes.fire('click');
  await until(() => kinds(r).includes('bond_kept'), 'bond_kept');
  r.ctl.onmessage({ data: ctlStateOf(true, true) });
  await assertOver(r);
  assert.equal(viewShown(), true);
  assert.equal(detail(), 'Pairing is finished.');
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bond_kept', 'bye/closed']);
  assert.equal(seen.storageTouched, 0, 'nothing was stored, and nothing was deleted');

  // The next start goes out on the made bond's channel, under its keys.
  const view = await made.toReply();
  assert.equal(view.source.url, `/dev-ntfy/${BOND_D}/sse`);
  assert.equal(view.startCall.url, `/dev-ntfy/${BOND_U}`);
  assert.equal(view.start.y, 'start');
  els.close.fire('click');
  await assertOver(view);

  // A reload: the fixed development bond again.
  await loadAgain();
  assert.equal(viewShown(), true);
  assert.equal(detail(), '');
  const next = await fixed.toReply();
  assert.equal(next.source.url, `/dev-ntfy/${logic.DEV_BOND.d}/sse`);
  assert.equal(next.start.y, 'start');
  els.close.fire('click');
  await assertOver(next);
  assert.equal(seen.storageTouched, 0);
});

test('No at the question in development mode: nothing is kept, and bond reset is the way back', async () => {
  await reset();
  const r = await qr.toBondQuestion();
  els.bondNo.fire('click');
  await assertOver(r);
  assert.equal(els.words.textContent, "Something else answered in the PC's place. Pair again at the PC.");
  assert.equal(els.mainButton.textContent, 'Scan code');
  assert.deepEqual(kinds(r), ['bond_ask', 'bond_open', 'bye/closed']);
  await pressReset();
  assert.equal(seen.storageTouched, 0);
  assert.equal(timers.size, 0);
});

test('the report and the record hold no code and no bond value', async () => {
  await reset();
  dev().record(); // What came before is not this test's.
  const before = dev().report();
  // The page's two random draws are pinned to made-up values for this bond, so its code is the
  // same in every run. Drawn anew each run, the code would once in a long while be one of the
  // report's own counts, and the check of numbers below would fail with nothing wrong.
  const real = crypto.getRandomValues;
  crypto.getRandomValues = (into) => {
    if (into.length === 8) into.set(made32(23).subarray(0, 8));
    else if (into.length === 32) into.set(made32(24));
    else real.call(crypto, into);
    return into;
  };
  let r;
  try {
    r = await qr.toBondQuestion();
  } finally {
    crypto.getRandomValues = real;
  }
  assert.equal(Buffer.from(r.open.n, 'base64url').equals(Buffer.from(made32(24))), true, 'the bond ran on the pinned number');
  assert.equal(Number(r.code) >= 100_000, true, 'a code that is no small count');
  const b64 = (bytes) => Buffer.from(bytes).toString('base64url');
  const hex = (bytes) => Buffer.from(bytes).toString('hex');
  const nP = Buffer.from(r.open.n, 'base64url');
  const secrets = [
    r.code, `${r.code.slice(0, 3)} ${r.code.slice(3)}`, r.ask.c, r.open.n, b64(NH), b64(BOND_B), BOND_U, BOND_D,
    hex(nP), hex(NH), hex(BOND_B), hex(PC_PRINT), hex(PHONE_PRINT),
  ];
  /** True when nothing of the bond is in `value`: no text holds a part of it, and no number is the code. */
  const clean = (value) => leaves(value).every((leaf) => (
    typeof leaf === 'number' ? leaf !== Number(r.code) : secrets.every((secret) => !leaf.includes(secret))
  ));
  const check = (what) => {
    const report = dev().report();
    assert.deepEqual(Object.keys(report), Object.keys(before), `${what}: the report gains nothing`);
    assert.equal(clean(report), true, `${what}: the report`);
    assert.equal(clean(dev().record()), true, `${what}: the record`);
    assert.equal(clean(JSON.parse(JSON.stringify(qr.bondSaid(r).filter((m) => m.y === 'bye')))), true);
  };
  check('at the question');
  assert.equal(dev().report().view, 'pairing');
  els.bondYes.fire('click');
  await until(() => kinds(r).includes('bond_kept'), 'bond_kept');
  check('after Yes, finish');
  r.ctl.onmessage({ data: ctlStateOf(true, true) });
  await assertOver(r);
  check('after the bond');
  // Nothing of it reaches the page's own words either, once the bond is made.
  for (const el of [els.title, els.words, els.detail, els.bondCode]) {
    assert.equal(secrets.every((secret) => !el.textContent.includes(secret)), true);
  }
  assert.equal(seen.storageTouched, 0);
});
