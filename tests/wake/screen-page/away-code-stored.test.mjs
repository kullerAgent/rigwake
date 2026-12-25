// The screen page's driver, wake/app/screen.js, outside development mode, for stage 3's build
// step 2, Part P1: the away code and the pass are in no storage, whichever way a session goes,
// and a record kept with away 1 still loads (note 13 of step 1's review). The driver runs in
// Node on the stand-in browser of harness.mjs, with a stand-in IndexedDB and localStorage, and
// the test plays the helper (play.mjs). Nothing listens on a port and nothing touches the network:
// every request ends in the stand-in fetch. Every code and pass here is made up.
// Run alone: node --test tests/wake/screen-page/away-code-stored.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  APP, advance, browser, clock, fakeIndexedDB, fakeLocalStorage, load, makeBonded, realWait, reload, seen, settle, state, until,
} from './harness.mjs';
import { HELLO_CTL, assertOver, byeText, ctlStateText, event, player, stateText } from './play.mjs';

const logic = await import(new URL('screen-logic.js', APP).href);
const idb = fakeIndexedDB();
const keys = await makeBonded(logic, idb);
const storage = fakeLocalStorage();
const nav = browser({ hostname: 'phone.test', search: '', indexedDB: idb, localStorage: storage });
const page = await load();
const { els } = page;
const p = player(page, keys);

const HELLO_ZERO = '{"y":"hello","v":1,"w":0,"h":0,"fps":60,"src":"pattern","hdr":false,"ver":"0.5.0","ctl":1,"away":1}';
const HELLO_AWAY = HELLO_CTL.replace('}', ',"away":1}');
const STATE_CODE = '{"y":"state","s":"code"}';
const CODE_NO = '{"y":"code","ok":false}';
const CODE_OK = '{"y":"code","ok":true,"wrong":1,"at":0,"s":0,"ctl":false}';
const PASS = 'Zy-_XwVuTsRqPoNmLkJiHg';
const WRONG = '048213';
const RIGHT = '135790';
const nowS = () => Math.floor(clock.wall / 1000);
const stored = () => idb.stores.get('pairing').get('pairing');

/** Everything the page has in its two stores, as one text: the record's fields and every item. */
function storesText() {
  const records = [...idb.stores.values()].flatMap((store) => [...store.values()]);
  const plain = records.map((record) => JSON.stringify(record, (key, value) => (value?.type === 'secret' ? '[key]' : value)));
  return [...plain, ...storage.items.values()].join('\n');
}
function assertNothingStored(when) {
  const text = storesText();
  for (const secret of [WRONG, RIGHT, PASS]) assert.equal(text.includes(secret), false, `${secret} is stored ${when}`);
}

const keyFor = (k) => els.keypadKeys.children.find((b) => (b.dataset.digit ?? b.dataset.key) === k);
const typeCode = (digits) => { for (const d of digits) els.keypadKeys.fire('click', { target: keyFor(d) }); };

async function toKeypad() {
  const r = await p.toReply();
  const fetches = seen.fetches.length;
  r.source.says(event(await p.sealDown({ y: 'offer', sid: r.start.sid, t: nowS(), sdp: 'v=0\r\n', away: true })));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs.at(-1);
  await settle();
  p.linkUp(r);
  r.ctl.onmessage({ data: HELLO_ZERO });
  r.ctl.onmessage({ data: JSON.stringify({ y: 'path', k: 'direct' }) });
  r.ctl.onmessage({ data: STATE_CODE });
  await settle();
  return r;
}

async function toPicture(r) {
  r.ctl.onmessage({ data: HELLO_AWAY });
  r.ctl.onmessage({ data: ctlStateText(true) });
  r.ctl.onmessage({ data: stateText('live') });
  p.showFrame(r);
  await settle();
  assert.equal(state(), 'live');
}

test('the_code_is_in_no_storage_after_any_path', async () => {
  await p.fresh();
  let r = await toKeypad();
  assert.equal(state(), 'code');
  typeCode(WRONG);
  assertNothingStored('after a code went');
  r.ctl.onmessage({ data: CODE_NO });
  await advance(2000);
  assertNothingStored('after a wrong code');
  typeCode(RIGHT);
  r.ctl.onmessage({ data: CODE_OK });
  r.ctl.onmessage({ data: JSON.stringify({ y: 'pass', p: PASS }) });
  await toPicture(r);
  assertNothingStored('after the right code and a pass');
  // The link drops with no bye, offline, so no new session by itself: the pass lives on in memory only.
  r.ctl.readyState = 'closed';
  nav.onLine = false;
  await advance(21_200);
  nav.onLine = true;
  await assertOver(r);
  assertNothingStored('after a silence');
  r = await toKeypad();
  assert.equal(r.ctl.sent.filter((t) => t.includes('"pass"')).length, 1, 'the pass went');
  assertNothingStored('after the pass went');
  r.ctl.onmessage({ data: CODE_OK });
  await toPicture(r);
  // The helper's bye, then a keypad left half typed, then the close.
  r.ctl.onmessage({ data: byeText('stopped') });
  await assertOver(r);
  assertNothingStored('after a bye');
  r = await toKeypad();
  typeCode(RIGHT.slice(0, 3));
  els.close.fire('click');
  await assertOver(r);
  assertNothingStored('after a close');
  // A home session too.
  r = await p.toReply();
  const fetches = seen.fetches.length;
  r.source.says(event(await p.sealDown({ y: 'offer', sid: r.start.sid, t: nowS(), sdp: 'v=0\r\n', away: true })));
  await until(() => seen.fetches.length > fetches, 'the answer');
  r.pc = seen.pcs.at(-1);
  await settle();
  p.linkUp(r);
  r.ctl.onmessage({ data: JSON.stringify({ y: 'path', k: 'home' }) });
  await toPicture(r);
  els.close.fire('click');
  await assertOver(r);
  assertNothingStored('after a home session');
});

test('a_record_with_away_1_still_loads', async () => {
  // The sessions above kept "yes" with the record, as step 1 does.
  assert.equal(stored().away, 1);
  assert.equal(stored().bonded, true);
  await reload();
  await realWait(150);
  await settle();
  assert.equal(state(), 'ready');
  assert.equal(els.dial.hidden, false, 'View screen, as for any bonded record');
});
