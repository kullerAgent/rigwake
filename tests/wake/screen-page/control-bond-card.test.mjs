// The screen page's UI, wake/app/screen-ui.js, with the bond (stage 2, build step 4): the card.
// Ready's Finish pairing, the 'pairing' view with each step's words, the code and Cancel, the
// phone's question, a failed bond's card, and the Test panel's three bond commands. The module
// runs on the stand-in browser of harness.mjs, as in ui.test.mjs, and the test stands where the
// driver does: it hands over the views screen-view.js's screenOf gives, and reads what the UI
// tells it through wire. The driver, screen.js, is not loaded. The code is the design's own
// example. Nothing listens on a port and nothing touches the network.
// Run alone: node --test tests/wake/screen-page/control-bond-card.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { APP, browser, dom, focusedEl, keys as stage1Keys, root, seen } from './harness.mjs';

browser();
const ui = await import(new URL('screen-ui.js', APP).href);
const sv = await import(new URL('screen-view.js', APP).href);
const { els } = ui;
const html = readFileSync(new URL('screen.html', APP), 'utf8');
const css = readFileSync(new URL('screen.css', APP), 'utf8');

/** The opening tag of the element with this id in screen.html. */
const tagOf = (id) => html.match(new RegExp(`<[a-z0-9]+\\b[^>]*\\bid="${id}"[^>]*>`))?.[0] ?? '';
/** The text between an element's tags in screen.html. */
const textOf = (id) => html.match(new RegExp(`id="${id}"[^>]*>([^<]*)<`))?.[1] ?? '';

// ---- The views, as the driver gets them ----

const run = (model, ...events) => events.reduce((m, ev) => sv.reduce(m, ev), model);
/** A page whose stored record is scanned and not bonded yet. */
const NEEDED = sv.initialModel(true, 'needed');
const TAP = { type: 'asked', at: 0 };
const TO_REPLY = [TAP, { type: 'stream_open', at: 0 }, { type: 'start_sent', at: 0 }];
const TO_UP = [...TO_REPLY, { type: 'offer', at: 0 }, { type: 'answer_sent', at: 0 }, { type: 'linked', at: 0 }];
/** The helper has said it can do control and that the pairing is unbonded. */
const SAID = [{ type: 'can', can: 'yes' }, { type: 'ctl_state', bonded: false, allow: false }, { type: 'state', s: 'unbonded', at: 20 }];
/** bond_ask is out, then bond_open. */
const TO_ASK = [...TO_UP, ...SAID, { type: 'bond_step', step: 'ask', at: 100 }, { type: 'bond_step', step: 'ask', at: 300 }];
const CODE = '482913'; // the design's own example, shown as "482 913"
const toCode = (code = CODE) => [...TO_ASK, { type: 'bond_code', code }, { type: 'bond_step', step: 'code', at: 500, s: 120 }];
const TO_CONFIRM = [...toCode(), { type: 'bond_step', step: 'confirm', at: 30_000 }];
const TO_SAVING = [...TO_CONFIRM, { type: 'bond_step', step: 'saving', at: 40_000 }];
const TO_KEPT = [...TO_SAVING, { type: 'bonded', at: 40_050 }];

const READY_FINISH = sv.screenOf(NEEDED, 0);
const STARTING = sv.screenOf(run(NEEDED, TAP), 0);
const LINKED = sv.screenOf(run(NEEDED, ...TO_UP), 0);
const ASK = sv.screenOf(run(NEEDED, ...TO_ASK), 300);
const CODE_CARD = sv.screenOf(run(NEEDED, ...toCode()), 500);
const QUESTION = sv.screenOf(run(NEEDED, ...TO_CONFIRM), 30_000);
const SAVING = sv.screenOf(run(NEEDED, ...TO_SAVING), 40_000);
const KEPT = sv.screenOf(run(NEEDED, ...TO_KEPT), 40_050);
/** The bond is kept and its session closed: Ready, until the next tap. */
const READY_FRESH = sv.screenOf(run(NEEDED, ...TO_KEPT, { type: 'close' }), 41_000);
/** A bonded record, as stage 1 has it; and no record at all. */
const READY = sv.screenOf(sv.initialModel(true), 0);
const UNPAIRED = sv.screenOf(sv.initialModel(false), 0);

test('the views are what the test means them to be', () => {
  assert.deepEqual([READY_FINISH.name, READY_FINISH.button, READY_FINISH.bondStep], ['ready', 'finish', '']);
  assert.deepEqual(
    [STARTING, LINKED, ASK, CODE_CARD, QUESTION, SAVING, KEPT].map((view) => [view.name, view.bondStep, view.code]),
    [
      ['pairing', '', ''], ['pairing', '', ''], ['pairing', 'ask', ''], ['pairing', 'code', CODE],
      ['pairing', 'confirm', CODE], ['pairing', 'saving', ''], ['pairing', 'saving', ''],
    ],
  );
  assert.deepEqual([READY_FRESH.name, READY_FRESH.button, READY_FRESH.detail], ['ready', 'view', 'Pairing is finished.']);
  assert.deepEqual([READY.name, READY.button, READY.detail], ['ready', 'view', '']);
});

// ---- Ready ----

test("Ready with an unbonded record says Finish pairing and its detail, and the tap gives onMain 'finish'", () => {
  const pressed = [];
  ui.wire({ onMain: (kind) => pressed.push(kind) });
  // As after a scan: the not-paired card, then Ready.
  ui.show(UNPAIRED);
  ui.show(READY_FINISH);
  assert.equal(root.dataset.state, 'ready');
  assert.equal(els.card.hidden, false);
  assert.equal(els.stage.hidden, true);
  assert.equal(els.title.textContent, 'Ready');
  assert.equal(els.words.hidden, true);
  // "Labels on the phone": the button, and the line under the title.
  assert.equal(els.detail.textContent, 'One more step at the PC: compare a 6-digit code.');
  assert.equal(els.detail.hidden, false);
  // The plain main button. The dial stays View screen's.
  assert.equal(els.mainButton.textContent, 'Finish pairing');
  assert.equal(els.mainButton.hidden, false);
  assert.equal(els.dial.hidden, true);
  assert.deepEqual([els.steps.hidden, els.scanButton.hidden, els.wakeLink.hidden], [true, true, true]);
  assert.equal(els.announce.textContent, 'Ready. One more step at the PC: compare a 6-digit code.');
  els.mainButton.fire('click');
  assert.deepEqual(pressed, ['finish']);

  // Right after a bond: the dial with View screen, and the line that says so.
  ui.show(READY_FRESH);
  assert.equal(root.dataset.state, 'ready');
  assert.equal(els.dial.hidden, false);
  assert.equal(els.mainButton.hidden, true);
  assert.equal(els.detail.textContent, 'Pairing is finished.');
  assert.equal(els.detail.hidden, false);
  els.view.fire('click');
  assert.deepEqual(pressed, ['finish', 'view']);

  // A bonded record's Ready is stage 1's: the dial, and no line.
  ui.show(READY);
  assert.deepEqual([els.dial.hidden, els.mainButton.hidden, els.detail.hidden, els.detail.textContent], [false, true, true, '']);
  ui.wire({});
});

// ---- The bond's part of the card ----

/** The ids of the bond's part: the code line, and the group of its three buttons. */
const BOND_IDS = ['bondCode', 'bond', 'bondYes', 'bondNo', 'bondCancel'];
/** Whether one of the bond's buttons can be pressed: it and its group are shown. */
const offered = (button) => !els.bond.hidden && !button.hidden;

test("the page has the bond's part of the card, in the design's words, hidden until its view", () => {
  const card = html.slice(html.indexOf('id="card"'), html.indexOf('id="stage"'));
  for (const id of BOND_IDS) {
    assert.ok(els[id], `els.${id} is missing`);
    assert.match(tagOf(id), /\shidden[\s>]/, `${id} starts hidden`);
    assert.ok(card.includes(`id="${id}"`), `${id} is inside the card`);
  }
  // "Finishing a pairing": the three buttons' words.
  assert.deepEqual(['bondCancel', 'bondYes', 'bondNo'].map(textOf), ['Cancel', 'Yes, finish', 'No']);
  for (const id of ['bondCancel', 'bondYes', 'bondNo']) assert.match(tagOf(id), /^<button\b[^>]*\stype="button"/, id);
  // The card reads in the design's order: the words, the code, the line under it; the buttons last.
  const at = (id) => html.indexOf(`id="${id}"`);
  assert.ok(at('words') < at('bondCode') && at('bondCode') < at('detail') && at('detail') < at('bond'));
  // Yes, finish never comes up where Cancel was. The group is one column at the card's foot, and
  // the buttons shown stack in the page's order: Cancel has the last row alone until the
  // question; at the question No has that same row, and Yes, finish a row of its own above it.
  // So a tap meant for Cancel that lands just as the question comes up says No, which stores
  // nothing. (The far end picks the moment the question appears.)
  assert.ok(at('bond') < at('bondYes') && at('bondYes') < at('bondNo') && at('bondNo') < at('bondCancel'));
  const ruleOf = (selector) => css.slice(css.indexOf(`${selector} {`)).match(/\{([^}]*)\}/)?.[1] ?? '';
  assert.match(ruleOf('.bond-buttons'), /grid-template-columns:\s*minmax\(0, 1fr\);/, 'one column');
  assert.equal([...ruleOf('.bond-buttons').matchAll(/grid-template-columns/g)].length, 1);
  // No rule moves one of the three out of that order, or beside another.
  assert.doesNotMatch(css, /\.bond-[a-z-]+[^{}]*\{[^}]*\b(grid-column|grid-row|grid-area|order|float|position)\s*:/);
  assert.doesNotMatch(css, /#bond(Yes|No|Cancel)\b/);
  // The group is the last thing in the card's actions, which sit at the card's foot.
  assert.ok(at('wakeLink') < at('bond') && html.indexOf('</main>') > at('bondCancel'));
  // In the page's other question No comes first, and nothing in the page takes the focus by itself.
  assert.ok(at('askNo') < at('askYes'));
  assert.doesNotMatch(html, /\sautofocus\b/);
  // No inline script and no inline style.
  assert.doesNotMatch(html, /<style\b|\sstyle=|\son[a-z]+=/);
  for (const [tag] of html.matchAll(/<script\b[^>]*>/g)) assert.match(tag, /\ssrc="/, tag);
  // Their looks are in the stylesheet, and the card's light has a colour.
  for (const rule of ['.bond-code {', '.bond-buttons {', "[data-state='pairing']"]) assert.ok(css.includes(rule), `no rule for ${rule}`);
});

test("the pairing view is a card with the title Finish pairing: each step's words, the code as two groups, Cancel at every step but the last two", () => {
  const cancelled = [];
  ui.wire({ onBondCancel: (...args) => cancelled.push(args) });
  const fullScreen = { ...seen.fullScreen };
  ui.show(READY_FINISH);
  els.mainButton.focus(); // The tap on Finish pairing.
  const steps = [
    // The view, its words, the code line, the line under it, whether Cancel is there.
    [STARTING, 'Finishing pairing…', '', '', true],
    [LINKED, 'Finishing pairing…', '', '', true],
    [ASK, 'Finishing pairing…', '', '', true],
    [CODE_CARD, 'Check this code at the PC', '482 913', 'If the PC shows the same code, click Matches there.', true],
    [QUESTION, 'Did the PC show 482 913, and did you click Matches there?', '', '', false],
    [SAVING, 'Saving…', '', '', false],
    [KEPT, 'Saving…', '', '', false],
  ];
  for (const [view, words, code, detail, cancel] of steps) {
    const at = `at ${view.bondStep || 'the start'}`;
    ui.show(view);
    assert.equal(root.dataset.state, 'pairing', at);
    // A card, upright: the stage, with its picture and its tools, stays away.
    assert.deepEqual([els.card.hidden, els.stage.hidden], [false, true], at);
    assert.equal(els.title.textContent, 'Finish pairing', at);
    assert.equal(els.title.classList.contains('long'), true, 'a long title is set smaller');
    assert.deepEqual([els.words.textContent, els.words.hidden], [words, false], at);
    assert.deepEqual([els.bondCode.textContent, els.bondCode.hidden], [code, !code], at);
    assert.deepEqual([els.detail.textContent, els.detail.hidden], [detail, !detail], at);
    assert.equal(offered(els.bondCancel), cancel, `Cancel ${at}`);
    // None of stage 1's buttons, and not the steps of the not-paired card.
    assert.deepEqual(
      [els.mainButton.hidden, els.dial.hidden, els.scanButton.hidden, els.wakeLink.hidden, els.steps.hidden],
      [true, true, true, true, true], at,
    );
    // The focus is never left on a button this card hides.
    assert.notEqual(focusedEl()?.hidden, true, `the focus ${at}`);
    // Cancel says so, where it is there; a press that still reaches it elsewhere says nothing.
    els.bondCancel.fire('click');
    assert.deepEqual(cancelled.splice(0), cancel ? [[]] : [], `Cancel pressed ${at}`);
  }
  // Nothing here asks for full screen.
  assert.deepEqual(seen.fullScreen, fullScreen);
  ui.wire({});
});

test('the code line: leading zeros, said to a screen reader, drawn once, and only ever six digits', () => {
  ui.show(READY_FINISH);
  ui.show(ASK);
  assert.equal(els.announce.textContent, 'Finishing pairing…');
  ui.show(sv.screenOf(run(NEEDED, ...toCode('048213')), 500));
  assert.deepEqual([els.bondCode.textContent, els.bondCode.hidden], ['048 213', false]);
  // The code is said with the lines above and below it.
  assert.equal(els.announce.textContent, 'Check this code at the PC 048 213 If the PC shows the same code, click Matches there.');
  // A view that differs in its code only is drawn; the same view again writes nothing.
  ui.show(CODE_CARD);
  assert.equal(els.bondCode.textContent, '482 913');
  const before = dom.writes;
  for (let i = 0; i < 10; i++) ui.show({ ...CODE_CARD });
  assert.equal(dom.writes, before, 'ten clock ticks on the code card write nothing');
  // The next steps are said as they come.
  ui.show(QUESTION);
  assert.equal(els.announce.textContent, 'Did the PC show 482 913, and did you click Matches there?');
  ui.show(SAVING);
  assert.equal(els.announce.textContent, 'Saving…');
  ui.show(READY_FRESH);
  assert.equal(els.announce.textContent, 'Ready. Pairing is finished.');
  // Anything that is not six digits draws no code at all.
  for (const code of ['12345', '1234567', '48291a', ' 482913', '', null, undefined, 482913, ['482913']]) {
    ui.show(CODE_CARD);
    ui.show({ ...CODE_CARD, code });
    assert.deepEqual([els.bondCode.textContent, els.bondCode.hidden], ['', true], String(code));
  }
  // The code line belongs to its step: another view with a code in it shows none.
  for (const view of [{ ...ASK, code: CODE }, { ...SAVING, code: CODE }, { ...READY, code: CODE, bondStep: 'code' }]) {
    ui.show(CODE_CARD);
    ui.show(view);
    assert.deepEqual([els.bondCode.textContent, els.bondCode.hidden], ['', true], view.name + view.bondStep);
  }
});

// ---- The phone's question ----

test('the question: its words with the code, Yes, finish and No, each told once, and the focus never put on Yes, finish', () => {
  const told = [];
  ui.wire({ onBondAnswer: (...args) => told.push(args), onBondCancel: () => told.push('cancel') });
  // The two buttons belong to the question: at no other step, and on no other card.
  ui.show(UNPAIRED);
  for (const view of [READY_FINISH, STARTING, LINKED, ASK, CODE_CARD, SAVING, KEPT, READY_FRESH, failed(toCode(), 'bond_nobody')]) {
    ui.show(view);
    const at = `${view.name} ${view.bondStep}`;
    assert.deepEqual([offered(els.bondYes), offered(els.bondNo)], [false, false], at);
    // A press that still reaches one of them says nothing.
    els.bondYes.fire('click');
    els.bondNo.fire('click');
    assert.deepEqual(told.filter((t) => t !== 'cancel'), [], at);
  }

  ui.show(CODE_CARD);
  ui.show(QUESTION);
  assert.equal(els.title.textContent, 'Finish pairing');
  // "Finishing a pairing": the question, with the real code in it.
  assert.equal(els.words.textContent, 'Did the PC show 482 913, and did you click Matches there?');
  assert.deepEqual([offered(els.bondYes), offered(els.bondNo), offered(els.bondCancel)], [true, true, false]);
  assert.deepEqual([els.bondCode.hidden, els.detail.hidden, els.mainButton.hidden, els.dial.hidden], [true, true, true, true]);
  // Yes, finish is told once, and the question takes no second answer.
  told.length = 0;
  els.bondYes.fire('click');
  assert.deepEqual(told.splice(0), [[true]]);
  els.bondYes.fire('click');
  els.bondNo.fire('click');
  assert.deepEqual(told.splice(0), [], 'one question, one answer');
  // The same question drawn again for another reason is not a new one.
  ui.show({ ...QUESTION, ctlNote: 'drawn again' });
  ui.show(QUESTION);
  els.bondNo.fire('click');
  els.bondYes.fire('click');
  assert.deepEqual(told.splice(0), []);

  // The question of another try is a new one. No is told once, too.
  ui.show(failed(toCode(), 'bond_nobody'));
  for (const view of [STARTING, ASK, CODE_CARD, QUESTION]) ui.show(view);
  els.bondNo.fire('click');
  assert.deepEqual(told.splice(0), [[false]]);
  els.bondNo.fire('click');
  els.bondYes.fire('click');
  assert.deepEqual(told.splice(0), []);

  // The focus: wherever it was when the question came, it is put on neither answer, and it is
  // not left on a button the card hid. On something still shown it stays.
  for (const held of [null, els.bondCancel, els.mainButton, els.brand]) {
    ui.show(READY_FINISH);
    ui.show(CODE_CARD);
    focusedEl()?.blur();
    held?.focus();
    ui.show(QUESTION);
    assert.notEqual(focusedEl(), els.bondYes, 'never on Yes, finish');
    assert.notEqual(focusedEl(), els.bondNo, 'nor on No: either answer is final');
    assert.equal(focusedEl(), held === els.brand ? els.brand : null);
    // Nor when the card goes on to Saving and to Ready with the answer's button in the focus.
    els.bondYes.focus();
    ui.show(SAVING);
    assert.equal(focusedEl(), null, 'the hidden Yes, finish keeps no focus');
    ui.show(READY_FRESH);
    assert.notEqual(focusedEl(), els.bondYes);
  }

  // A handler that is left out is simply not called.
  ui.wire({});
  ui.show(CODE_CARD);
  ui.show(QUESTION);
  els.bondYes.fire('click');
  els.bondCancel.fire('click');
  assert.deepEqual(told, []);
});

// ---- A bond that failed ----

/** The card of a bond's session that ended for this reason, after these events. */
const failed = (events, why) => sv.screenOf(run(NEEDED, ...events, { type: 'end', why }), 50_000);
const NO_ANSWER_MORE = 'If more than 10 minutes passed since the scan, pair again at the PC. '
  + "If you clicked Matches a moment ago and this phone still can't finish, pair again at the PC.";

test("a failed bond's card: its words, its added line, Try again or Scan code alone", () => {
  const pressed = [];
  ui.wire({
    onMain: (kind) => pressed.push(kind),
    onScan: () => pressed.push('the second Scan code'),
    onBondCancel: () => pressed.push('cancel'),
    onBondAnswer: (yes) => pressed.push(`answer ${yes}`),
  });
  const TRY = ['Try again', 'try'];
  const SCAN = ['Scan code', 'scan'];
  const cards = [
    // The view, its state and title, its words, the line under them, its one button, the wake link.
    [failed(toCode(), 'bond_nobody'), 'ended', 'Ended', 'Nobody confirmed at the PC. Try again.', '', TRY, false],
    [failed(TO_ASK, 'bond_again'), 'ended', 'Ended', "Pairing wasn't finished. Try again.", '', TRY, false],
    [failed(TO_UP, 'bond_old'), 'ended', 'Ended', "The PC's screen helper is older than this app. Update it at the PC.", '', TRY, false],
    [failed(TO_ASK, 'bond_locked'), 'ended', 'Ended', 'Unlock the PC, then try again.', '', TRY, false],
    [failed(toCode(), 'paused'), 'ended', 'Ended', 'Paused too long.', "Pairing wasn't finished. Try again.", TRY, false],
    [
      failed(TO_REPLY, 'reply'), 'error', 'No picture',
      "No answer from the PC. It may be asleep, or the screen helper isn't running.", NO_ANSWER_MORE, TRY, true,
    ],
    [failed([TAP], 'pairing_over'), 'ended', 'Ended', 'Pairing ran out. Pair again at the PC.', '', SCAN, false],
    [failed(TO_ASK, 'bond_bonded'), 'ended', 'Ended', 'This PC is already paired with a phone. Pair again at the PC.', '', SCAN, false],
    [failed(toCode(), 'bond_mismatch'), 'ended', 'Ended', 'The PC said the codes differ. Pair again at the PC.', '', SCAN, false],
    [failed(toCode(), 'bond_unsaved'), 'ended', 'Ended', "Pairing couldn't be saved on this phone. Pair again at the PC.", '', SCAN, false],
    [failed(TO_CONFIRM, 'bond_other'), 'ended', 'Ended', "Something else answered in the PC's place. Pair again at the PC.", '', SCAN, false],
    // The link dropped at the phone's question.
    [failed(TO_CONFIRM, 'silence'), 'ended', 'Ended', "Pairing wasn't finished on this phone. Pair again at the PC.", '', SCAN, false],
  ];
  for (const [view, state, title, words, detail, [label, kind], wake] of cards) {
    // It comes over the code card, with the focus on Cancel.
    ui.show(CODE_CARD);
    els.bondCancel.focus();
    ui.show(view);
    assert.equal(root.dataset.state, state, words);
    assert.equal(els.title.textContent, title, words);
    assert.deepEqual([els.words.textContent, els.words.hidden], [words, false]);
    assert.deepEqual([els.detail.textContent, els.detail.hidden], [detail, !detail], words);
    // Its one button, alone: no second Scan code beside it, and no dial.
    assert.deepEqual([els.mainButton.textContent, els.mainButton.hidden], [label, false], words);
    assert.deepEqual([els.scanButton.hidden, els.dial.hidden, els.wakeLink.hidden], [true, true, !wake], words);
    // Nothing of the bond's part is left on it: no code, no button.
    assert.deepEqual([els.bondCode.textContent, els.bondCode.hidden, els.bond.hidden], ['', true, true], words);
    assert.equal(focusedEl(), els.mainButton, 'the focus goes from the hidden Cancel to the button shown');
    // The main button says its kind; a press that still reaches one of the bond's says nothing.
    els.mainButton.fire('click');
    for (const button of [els.bondCancel, els.bondYes, els.bondNo]) button.fire('click');
    assert.deepEqual(pressed.splice(0), [kind], words);
  }
  ui.wire({});
});

// ---- The Test panel ----

/** "The development pairing and bond": step 4's three test commands. */
const BOND_COMMANDS = ['bond reset', 'bond matches', 'bond no'];
/** A press on one of the row's buttons, as the browser hands the click to the row that holds them. */
const pressCommand = (command) => {
  const button = { tagName: 'button', dataset: { command } };
  button.closest = (sel) => (sel === 'button' ? button : null);
  els.panelControl.fire('click', { target: button });
};

test('the Test panel: bond reset gives onBondReset, bond matches and bond no go to onTest', () => {
  // The three join stage 2's row, after step 2's twelve, each saying its command.
  const row = html.slice(html.indexOf('id="panelControl"'), html.indexOf('</details>'));
  const found = [...row.matchAll(/<button type="button" data-command="([^"]+)">([^<]+)<\/button>/g)];
  // Full access's build step 1 adds its thirteen after them, and its build step 3 seven more
  // (control-dev.test.mjs names them).
  assert.equal(found.length, 35);
  assert.deepEqual(found.slice(12, 15).map((m) => m[1]), BOND_COMMANDS);
  for (const m of found) assert.equal(m[2], m[1], 'the button says its command');
  // Not as data-test: that list is stage 1's, and a stage 1 test reads it.
  assert.deepEqual(stage1Keys.map((key) => key.dataset.test), ['drop 5', 'drop 19', 'drop 25', 'lock on', 'lock off', 'stop', 'quit']);
  assert.doesNotMatch(html, /data-test="bond/);

  const pressed = [];
  ui.wire({ onTest: (...args) => pressed.push(['test', ...args]), onBondReset: (...args) => pressed.push(['reset', ...args]) });
  // bond reset is the page's own to carry out: it changes the page's record too, so it is not
  // handed over as a text to post.
  pressCommand('bond reset');
  assert.deepEqual(pressed.splice(0), [['reset']]);
  pressCommand('bond matches');
  pressCommand('bond no');
  assert.deepEqual(pressed.splice(0), [['test', 'bond matches'], ['test', 'bond no']]);
  // The row's other commands go as before, and a click between its buttons says nothing.
  pressCommand('allow on');
  els.panelControl.fire('click');
  assert.deepEqual(pressed.splice(0), [['test', 'allow on']]);
  // With no onBondReset, bond reset is never posted as a plain command in its place.
  ui.wire({ onTest: (...args) => pressed.push(['test', ...args]) });
  pressCommand('bond reset');
  assert.deepEqual(pressed.splice(0), []);
  // Only the exact command is the reset.
  for (const near of ['bond  reset', 'Bond reset', 'bond reset ', 'bond']) pressCommand(near);
  assert.deepEqual(pressed.splice(0).map(([kind]) => kind), ['test', 'test', 'test', 'test']);
  ui.wire({});
});

test("with a bonded record nothing of the bond shows: stage 1's cards and the stage draw as before", () => {
  const bonded = (...events) => sv.screenOf(run(sv.initialModel(true), ...events), 0);
  const views = [
    UNPAIRED, READY, bonded(TAP), bonded(...TO_UP, { type: 'state', s: 'live', at: 0 }, { type: 'frame', at: 0 }),
    bonded(TAP, { type: 'end', why: 'picture' }), bonded(TAP, { type: 'end', why: 'link' }), bonded(TAP, { type: 'end', why: 'unpaired' }),
  ];
  assert.deepEqual(views.map((view) => view.name), ['unpaired', 'ready', 'asking', 'live', 'ended', 'error', 'ended']);
  for (const view of views) {
    assert.deepEqual([view.code, view.bondStep], ['', ''], view.name);
    ui.show(view);
    assert.deepEqual([els.bondCode.textContent, els.bondCode.hidden, els.bond.hidden], ['', true, true], view.name);
    assert.equal(root.dataset.state, view.name);
  }
});
