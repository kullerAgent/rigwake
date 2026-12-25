// The screen page's pure logic, wake/app/screen-logic.js, against the shared vectors in
// wake/screen-vectors.json. Run alone: node --test tests/wake/screen-logic.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  MAX_BODY, MAX_PLAIN, FRESH_S, DEV_CODE, base64urlToBytes, bytesToBase64url, parseScreenCode, deriveKeys,
  seal, open, newSid, startText, answerText, parseDown, fresh, acceptReply,
  SCREEN_CAP, START_COST, RATE_BACKOFF_MS, PUBLISH_WAIT_MS, utcDay, nextUtcMidnight, countsFor, mayStart, maySend,
  afterSend, withDailyStop, kindOf429, startDelayMs,
  CTL_MAX_TEXT, base64ToBytes, parseCtl, pingText, PAUSE_TEXT, RESUME_TEXT, byeText, readFast,
  DEV_BOND, ctlAskText, CTL_END_TEXT, LOCK_PC_TEXT,
} from '../../wake/app/screen-logic.js';
// The bond's names (build step 4) are read from the whole module, at the bond's tests below.
import * as logic from '../../wake/app/screen-logic.js';
import { createHash } from 'node:crypto';

const vectors = JSON.parse(readFileSync(new URL('../../wake/screen-vectors.json', import.meta.url), 'utf8'));
const bytes = (hex) => new Uint8Array(Buffer.from(hex, 'hex'));
const hex = (buf) => Buffer.from(buf).toString('hex');
const WAYS = ['up', 'down'];
const other = (way) => (way === 'up' ? 'down' : 'up');
const SID = '0123456789abcdef';
const T = 1_765_000_000;

/** A vector's raw direction key, imported as any AES-GCM key is. */
const importAes = (keyHex) => crypto.subtle.importKey('raw', bytes(keyHex), 'AES-GCM', false, ['encrypt', 'decrypt']);
let keysA = null;
/** Key A's direction keys, through deriveKeys. */
const vectorKeys = async () => (keysA ??= await deriveKeys(bytes(vectors.key)));

test('the_page_build_is_a_date_a_dot_and_the_deploys_number_on_that_day', () => {
  assert.match(String(logic.PAGE_BUILD), /^20\d\d-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])\.[1-9]\d*$/);
});

test('the_runtime_has_deflate_raw_and_hkdf', async () => {
  // The page needs both; a runtime without them can't run anything below (R23).
  assert.ok(new CompressionStream('deflate-raw') && new DecompressionStream('deflate-raw'));
  await crypto.subtle.importKey('raw', new Uint8Array(32), 'HKDF', false, ['deriveKey']);
});

test('base64url_round_trips_and_refuses_padding', () => {
  for (let n = 0; n <= 20; n++) {
    const b = Uint8Array.from({ length: n }, (_, i) => (i * 37 + 250) & 0xff);
    const text = bytesToBase64url(b);
    assert.equal(text, Buffer.from(b).toString('base64url'));
    assert.deepEqual(base64urlToBytes(text), b);
  }
  assert.equal(bytesToBase64url(new Uint8Array([0xfb, 0xff])), '-_8');
  // Leftover bits in the last character are ignored, as atob (and the helper) does.
  assert.deepEqual(base64urlToBytes('QR'), new Uint8Array([0x41]));
  for (const bad of ['-_8=', 'a+b/', 'abcde', 'ab cd', 'abc\n', undefined, null, 12]) {
    assert.equal(base64urlToBytes(bad), null, String(bad));
  }
});

test('reads_the_pairing_vectors', () => {
  assert.ok(vectors.pairing.length >= 3);
  for (const v of vectors.pairing) {
    assert.deepEqual(parseScreenCode(v.code), { k: bytes(v.k), u: v.u, d: v.d }, v.code);
  }
});

test('refuses_every_bad_code', () => {
  assert.ok(vectors.badPairing.length >= 20);
  for (const v of vectors.badPairing) assert.equal(parseScreenCode(v.code), null, v.why);
  for (const v of [undefined, null, 42, {}, ['rigwake-screen:']]) assert.equal(parseScreenCode(v), null);
});

test('derives_the_vector_keys', async () => {
  for (const [k, expected] of [[vectors.key, vectors.keys], [vectors.dev.k, vectors.dev.keys]]) {
    const keys = await deriveKeys(bytes(k));
    const base = await crypto.subtle.importKey('raw', bytes(k), 'HKDF', false, ['deriveBits']);
    for (const way of WAYS) {
      assert.equal(keys[way].extractable, false);
      assert.deepEqual(keys[way].algorithm, { name: 'AES-GCM', length: 256 });
      // The same HKDF as raw bits: the vectors hold these bytes.
      const info = new TextEncoder().encode(`rws1 ${way}`);
      const bits = await crypto.subtle.deriveBits({ name: 'HKDF', hash: 'SHA-256', salt: new Uint8Array(32), info }, base, 256);
      assert.equal(hex(bits), expected[way]);
      // And the derived key is that key: what one seals, the other opens.
      const vectorKey = await importAes(expected[way]);
      assert.equal(await open(vectorKey, way, await seal(keys[way], way, 'there')), 'there');
      assert.equal(await open(keys[way], way, await seal(vectorKey, way, 'back')), 'back');
    }
  }
});

test('dev_code_matches_the_vectors', () => {
  assert.equal(DEV_CODE, vectors.dev.code);
  const dev = parseScreenCode(DEV_CODE);
  assert.deepEqual(dev, { k: bytes(vectors.dev.k), u: vectors.dev.u, d: vectors.dev.d });
  assert.equal(new TextDecoder().decode(dev.k), 'rigwake-screen development key!!');
  assert.equal(dev.u, 'rws-devUp00000000000000000');
  assert.equal(dev.d, 'rws-devDown000000000000000');
});

test('dev_bond_matches_the_vectors', async () => {
  // Stage 2's fixed development bond: public by design, as the development code is. The helper's
  // pairing.rs holds the same, and both are checked against the vectors' dev.bond.
  const bond = vectors.dev.bond;
  assert.deepEqual(DEV_BOND.b, bytes(bond.b));
  assert.equal(new TextDecoder().decode(DEV_BOND.b), 'rigwake-screen development bond!');
  assert.equal(DEV_BOND.u, bond.u);
  assert.equal(DEV_BOND.d, bond.d);
  assert.equal(DEV_BOND.u, 'rws-devBondUp0000000000000');
  assert.equal(DEV_BOND.d, 'rws-devBondDown00000000000');
  // The bond's channel names are of stage 1's form, and not the development code's.
  const dev = parseScreenCode(DEV_CODE);
  for (const name of [DEV_BOND.u, DEV_BOND.d]) {
    assert.match(name, /^rws-dev[A-Za-z0-9_-]{19}$/);
    assert.ok(name !== dev.u && name !== dev.d, name);
  }
  // Its keys are the vectors' two.
  const keys = await deriveKeys(DEV_BOND.b);
  for (const way of WAYS) {
    const vectorKey = await importAes(bond.keys[way]);
    assert.equal(await open(vectorKey, way, await seal(keys[way], way, 'there')), 'there');
  }
  // Each read gives fresh bytes: the driver wipes the copy it made keys from, never the bond.
  DEV_BOND.b.fill(0);
  assert.deepEqual(DEV_BOND.b, bytes(bond.b));
  assert.notEqual(DEV_BOND.b, DEV_BOND.b);
  assert.ok(Object.isFrozen(DEV_BOND));
});

test('seal_then_open_round_trips_both_ways', async () => {
  const keys = await vectorKeys();
  const plain = answerText(SID, T, 'v=0\r\na=x:"quoted" \u{fc}\r\n');
  for (const way of WAYS) {
    const body = await seal(keys[way], way, plain);
    assert.match(body, /^rws1\.[A-Za-z0-9_-]{16}\.[A-Za-z0-9_-]{22,}$/);
    assert.equal(await open(keys[way], way, body), plain);
    assert.notEqual(await seal(keys[way], way, plain), body, 'a fresh nonce each time');
    assert.equal(await open(keys[other(way)], other(way), body), null, 'the other way');
    assert.equal(await open(keys[other(way)], way, body), null, "the other way's key");
    assert.equal(await open(keys[way], other(way), body), null, "the other way's additional data");
  }
  assert.equal(await open(keys.up, 'up', await seal(keys.up, 'up', '')), '');
  // A leading byte order mark is kept, as the helper keeps it (TextDecoder would drop it by default).
  assert.equal(await open(keys.down, 'down', await seal(keys.down, 'down', '\u{feff}{}')), '\u{feff}{}');
  await assert.rejects(seal(keys.up, 'sideways', plain));
});

test('opens_every_sealed_vector', async () => {
  const keys = await vectorKeys();
  for (const way of WAYS) assert.ok(vectors.sealed.some((v) => v.maker === 'js' && v.way === way), `a js entry, ${way}`);
  for (const v of vectors.sealed) {
    assert.ok(v.body.length <= MAX_BODY);
    assert.equal(await open(keys[v.way], v.way, v.body), v.plain, `${v.maker} ${v.way} ${v.plain.slice(0, 24)}`);
  }
});

test('refuses_every_bad_sealed_vector', async () => {
  const keys = await vectorKeys();
  assert.ok(vectors.badSealed.length >= 20);
  for (const v of vectors.badSealed) assert.equal(await open(keys[v.way], v.way, v.body), null, v.why);
  for (const v of [undefined, null, 42]) assert.equal(await open(keys.up, 'up', v), null);
});

test('refuses_to_seal_over_4096', async () => {
  const { up } = await vectorKeys();
  assert.equal(MAX_BODY, 4096);
  // Noise as base64url text hardly compresses, so the body grows with the plain text, by a
  // character or two each step. The noise is fixed (xorshift), so the test never changes.
  let x = 2463534242;
  const noise = Uint8Array.from({ length: 4800 }, () => {
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    return x & 0xff;
  });
  const text = bytesToBase64url(noise);
  let longest = 0;
  let refused = 0;
  for (let n = 3900; n <= 4200; n++) {
    const body = await seal(up, 'up', text.slice(0, n));
    if (body === null) refused++;
    else longest = Math.max(longest, body.length);
  }
  assert.ok(refused > 0, 'the longest plains are refused');
  assert.equal(longest, MAX_BODY, 'a body of exactly 4096 is sealed');
  assert.equal(await seal(up, 'up', text), null);
});

test('inflate_stops_at_32_kb', async () => {
  const { down } = await vectorKeys();
  assert.equal(MAX_PLAIN, 32 * 1024);
  // The limit counts UTF-8 bytes: 32 KB of ASCII, and the same bytes as two-byte characters.
  for (const most of ['a'.repeat(MAX_PLAIN), '\u{e9}'.repeat(MAX_PLAIN / 2)]) {
    assert.equal(await open(down, 'down', await seal(down, 'down', most)), most);
    assert.equal(await open(down, 'down', await seal(down, 'down', most + 'a')), null);
  }
  assert.equal(await open(down, 'down', await seal(down, 'down', 'a'.repeat(1 << 20))), null);
});

test('sid_is_16_lowercase_hex', () => {
  const sids = new Set();
  for (let i = 0; i < 200; i++) {
    const sid = newSid();
    assert.match(sid, /^[0-9a-f]{16}$/);
    sids.add(sid);
  }
  assert.equal(sids.size, 200);
});

test('message_texts_keep_field_order', () => {
  assert.equal(startText(SID, T), `{"y":"start","sid":"${SID}","t":${T}}`);
  assert.equal(answerText(SID, T, 'v=0\r\n"'), `{"y":"answer","sid":"${SID}","t":${T},"sdp":"v=0\\r\\n\\""}`);
});

test('parse_down_wants_exact_fields', () => {
  const offer = { y: 'offer', sid: SID, t: T, sdp: 'v=0\r\n' };
  const no = { y: 'no', sid: SID, t: T, r: 'no_encoder' };
  const text = (o) => JSON.stringify(o);
  assert.deepEqual(parseDown(text(offer)), offer);
  assert.deepEqual(parseDown(text(no)), no);
  assert.deepEqual(parseDown(text({ ...no, r: 'error' })), { ...no, r: 'error' });
  assert.deepEqual(parseDown(`{"sdp":"x","t":5,"sid":"${SID}","y":"offer"}`), { y: 'offer', sid: SID, t: 5, sdp: 'x' });
  assert.deepEqual(parseDown(` ${text(offer)}\n`), offer);
  const bad = [
    text({ ...offer, x: 1 }), text({ y: 'offer', sid: SID, t: T }), text({ ...offer, r: 'error' }),
    text({ y: 'no', sid: SID, t: T, sdp: 'v=0' }), text({ ...offer, y: 'start' }), text({ ...offer, y: 'answer' }),
    text({ y: 'start', sid: SID, t: T }), text({ ...no, r: 'busy' }), text({ ...no, r: '' }),
    text({ ...offer, sid: SID.toUpperCase() }), text({ ...offer, sid: SID.slice(1) }), text({ ...offer, sid: 12345 }),
    text({ ...offer, t: 1.5 }), text({ ...offer, t: -1 }), text({ ...offer, t: String(T) }), text({ ...offer, t: 2 ** 53 }),
    text({ ...offer, t: null }), text({ ...offer, sdp: 5 }), text({ ...offer, sdp: null }),
    '[1]', 'null', '"offer"', '42', 'not json', '', '\u{feff}' + text(offer), null, undefined,
  ];
  for (const b of bad) assert.equal(parseDown(b), null, String(b));
});

test('accept_reply_rules', () => {
  const nowS = T;
  const reply = (over = {}) => ({ y: 'offer', sid: SID, t: nowS, sdp: 'v=0', ...over });
  const at = (message, waiting = true) => acceptReply(message, { nowS, sid: SID, waiting });
  assert.equal(at(reply()), true);
  assert.equal(at(reply({ y: 'no', r: 'error' })), true);
  assert.equal(at(reply(), false), false, 'not waiting');
  assert.equal(at(reply({ sid: 'fedcba9876543210' })), false, 'another start');
  assert.equal(at(reply({ t: nowS - FRESH_S })), true);
  assert.equal(at(reply({ t: nowS + FRESH_S })), true);
  assert.equal(at(reply({ t: nowS - FRESH_S - 1 })), false, 'stale');
  assert.equal(at(reply({ t: nowS + FRESH_S + 1 })), false, 'ahead');
  assert.equal(at(null), false);
  // Junk never uses the turn: the caller stops waiting only after the first true.
  const good = reply();
  const replies = [reply({ sid: 'fedcba9876543210' }), null, reply({ t: 0 }), good, reply({ y: 'no', r: 'error' })];
  let waiting = true;
  const taken = [];
  for (const m of replies) {
    if (acceptReply(m, { nowS, sid: SID, waiting })) {
      taken.push(m);
      waiting = false;
    }
  }
  assert.deepEqual(taken, [good]);
});

test('fresh_matches_the_vectors', () => {
  assert.equal(FRESH_S, 60);
  assert.ok(vectors.fresh.length >= 8);
  for (const v of vectors.fresh) assert.equal(fresh(v.t, v.now), v.fresh, JSON.stringify(v));
});

// ---- The daily cap, its stop mark and the second between starts -------------

const DAY = '2026-12-10';
const NOON = Date.UTC(2026, 11, 10, 12, 0, 0);
const MIDNIGHT = Date.UTC(2026, 11, 11);
/** Today's counts with `sent` messages gone and no stop mark. */
const sentToday = (sent, stop = 0) => ({ day: DAY, sent, stop });

test('the_cap_numbers_are_the_specs', () => {
  assert.equal(SCREEN_CAP, 100);
  assert.equal(START_COST, 2);
  assert.equal(RATE_BACKOFF_MS, 60_000);
  assert.equal(PUBLISH_WAIT_MS, 5_000);
});

test('utc_day_and_the_next_utc_midnight', () => {
  assert.equal(utcDay(NOON), DAY);
  assert.equal(utcDay(MIDNIGHT - 1), DAY);
  assert.equal(utcDay(MIDNIGHT), '2026-12-11');
  assert.equal(utcDay(0), '1970-01-01');
  assert.equal(nextUtcMidnight(NOON), MIDNIGHT);
  assert.equal(nextUtcMidnight(MIDNIGHT - 1), MIDNIGHT);
  assert.equal(nextUtcMidnight(MIDNIGHT - 86_400_000), MIDNIGHT, 'the first millisecond of the day');
  // At midnight the day is new, so the next one is a whole day away.
  assert.equal(nextUtcMidnight(MIDNIGHT), MIDNIGHT + 86_400_000);
  // Across the end of a month, of a year, and a leap day.
  assert.equal(nextUtcMidnight(Date.UTC(2026, 11, 31, 23, 59, 59, 999)), Date.UTC(2027, 0, 1));
  assert.equal(utcDay(nextUtcMidnight(Date.UTC(2028, 1, 28, 8))), '2028-02-29');
  assert.equal(utcDay(nextUtcMidnight(Date.UTC(2028, 1, 29, 8))), '2028-03-01');
  // The next midnight is always later, in the next day, and at most a day away.
  for (const ms of [NOON, MIDNIGHT, MIDNIGHT - 1, MIDNIGHT + 1, 1_765_000_000_123]) {
    const next = nextUtcMidnight(ms);
    assert.ok(next > ms && next - ms <= 86_400_000, String(ms));
    assert.equal(next % 86_400_000, 0, String(ms));
    assert.notEqual(utcDay(next), utcDay(ms), String(ms));
    assert.equal(utcDay(next - 1), utcDay(ms), String(ms));
  }
});

test('counts_for_keeps_todays_counts', () => {
  for (const stored of [sentToday(0), sentToday(4), sentToday(SCREEN_CAP), sentToday(4, MIDNIGHT), sentToday(0, MIDNIGHT)]) {
    assert.deepEqual(countsFor(stored, DAY), stored);
  }
  // As the driver reads it from localStorage.
  assert.deepEqual(countsFor(JSON.parse('{"day":"2026-12-10","sent":4,"stop":0}'), DAY), sentToday(4));
  // Only the three fields come back, in a new value: the stored one is never handed on or changed.
  const stored = Object.freeze({ day: DAY, sent: 7, stop: MIDNIGHT, extra: 'x' });
  const counts = countsFor(stored, DAY);
  assert.deepEqual(counts, sentToday(7, MIDNIGHT));
  assert.notEqual(counts, stored);
  assert.deepEqual(Object.keys(counts), ['day', 'sent', 'stop']);
});

test('counts_start_again_on_a_new_utc_day', () => {
  const fresh0 = { day: '2026-12-11', sent: 0, stop: 0 };
  // Yesterday's count and yesterday's stop mark both go: the mark ended at this midnight.
  assert.deepEqual(countsFor(sentToday(SCREEN_CAP, MIDNIGHT), '2026-12-11'), fresh0);
  assert.deepEqual(countsFor(sentToday(3), '2026-12-11'), fresh0);
  // Any other day counts as not today, an earlier one too (the phone's clock was set back).
  assert.deepEqual(countsFor({ day: '2026-12-11', sent: 5, stop: 0 }, DAY), sentToday(0));
  // From the driver's side: the last millisecond of the day, then the first of the next.
  const full = sentToday(SCREEN_CAP);
  assert.equal(mayStart(countsFor(full, utcDay(MIDNIGHT - 1)), MIDNIGHT - 1), 'cap');
  assert.equal(mayStart(countsFor(full, utcDay(MIDNIGHT)), MIDNIGHT), 'ok');
  const stopped = withDailyStop(sentToday(2), NOON);
  assert.equal(mayStart(countsFor(stopped, utcDay(MIDNIGHT - 1)), MIDNIGHT - 1), 'daily');
  assert.equal(mayStart(countsFor(stopped, utcDay(MIDNIGHT)), MIDNIGHT), 'ok');
});

test('a_malformed_stored_value_counts_as_nothing_sent', () => {
  const zero = sentToday(0);
  const bad = [
    // Nothing stored, or not an object.
    null, undefined, '', 'counts', 0, 4, true, [], [DAY, 4, 0], JSON.stringify(sentToday(4)),
    // A field missing.
    {}, { day: DAY }, { day: DAY, sent: 4 }, { day: DAY, stop: 0 }, { sent: 4, stop: 0 },
    // day of the wrong kind, or not today's text.
    { day: 20261210, sent: 4, stop: 0 }, { day: null, sent: 4, stop: 0 }, { day: `${DAY} `, sent: 4, stop: 0 },
    { day: '2026-12-1', sent: 4, stop: 0 },
    // sent not a whole number from 0.
    sentToday(-1), sentToday(1.5), sentToday('4'), sentToday(null), sentToday(NaN), sentToday(Infinity),
    sentToday(2 ** 53), sentToday(true), sentToday([4]),
    // stop not a whole number from 0.
    sentToday(4, -1), sentToday(4, 0.5), sentToday(4, String(MIDNIGHT)), sentToday(4, null), sentToday(4, NaN),
    sentToday(4, Infinity), sentToday(4, 2 ** 53), sentToday(4, false), { day: DAY, sent: 4, stop: undefined },
    // The wake app's own counts, should they ever land here.
    { day: DAY, status: 3, total: 9 },
  ];
  for (const stored of bad) assert.deepEqual(countsFor(stored, DAY), zero, JSON.stringify(stored) ?? String(stored));
});

test('a_start_needs_two_messages_left_and_an_answer_one', () => {
  // The edges of the cap: with 98 sent a start is allowed, with 99 it isn't, and at 99 one
  // more message (an answer) still is.
  const cases = [
    [0, 'ok', 'ok'], [1, 'ok', 'ok'], [20, 'ok', 'ok'], [97, 'ok', 'ok'], [98, 'ok', 'ok'],
    [99, 'cap', 'ok'], [100, 'cap', 'cap'], [101, 'cap', 'cap'], [500, 'cap', 'cap'],
  ];
  for (const [sent, start, send] of cases) {
    assert.equal(mayStart(sentToday(sent), NOON), start, `start at ${sent}`);
    assert.equal(maySend(sentToday(sent), NOON), send, `send at ${sent}`);
  }
  assert.equal(SCREEN_CAP - START_COST, 98);
});

test('a_day_holds_fifty_session_starts', () => {
  let counts = countsFor(null, DAY);
  let starts = 0;
  while (mayStart(counts, NOON) === 'ok') {
    counts = afterSend(counts); // start
    assert.equal(maySend(counts, NOON), 'ok', 'the answer of a start that was allowed');
    counts = afterSend(counts); // answer
    starts++;
  }
  assert.equal(starts, 50);
  assert.deepEqual(counts, sentToday(100));
  assert.equal(mayStart(counts, NOON), 'cap');
  assert.equal(maySend(counts, NOON), 'cap');
  // A start whose answer was never sent leaves an odd count: 99 is one message, not a session.
  counts = afterSend(sentToday(98));
  assert.equal(mayStart(counts, NOON), 'cap');
  assert.equal(maySend(counts, NOON), 'ok');
});

test('after_send_counts_one_more', () => {
  const before = Object.freeze(sentToday(4, MIDNIGHT));
  assert.deepEqual(afterSend(before), sentToday(5, MIDNIGHT));
  assert.deepEqual(before, sentToday(4, MIDNIGHT), 'the old value is not changed');
  assert.deepEqual(afterSend(sentToday(0)), sentToday(1));
  // Counted when sent, at the cap too: the count says what went out.
  assert.deepEqual(afterSend(sentToday(SCREEN_CAP)), sentToday(SCREEN_CAP + 1));
});

test('the_daily_stop_holds_until_utc_midnight', () => {
  const before = Object.freeze(sentToday(4));
  const stopped = withDailyStop(before, NOON);
  assert.deepEqual(stopped, sentToday(4, MIDNIGHT));
  assert.deepEqual(before, sentToday(4), 'the old value is not changed');
  assert.deepEqual(countsFor(JSON.parse(JSON.stringify(stopped)), DAY), stopped, 'it survives storage');
  // Before its time every publish is stopped; at its time and after, none is.
  for (const may of [mayStart, maySend]) {
    assert.equal(may(stopped, NOON), 'daily');
    assert.equal(may(stopped, MIDNIGHT - 1), 'daily');
    assert.equal(may(stopped, MIDNIGHT), 'ok');
    assert.equal(may(stopped, MIDNIGHT + 1), 'ok');
    assert.equal(may(sentToday(4, 0), 0), 'ok', 'no mark');
  }
  // The stop is said before the cap, and the cap shows again once the stop is over.
  const both = withDailyStop(sentToday(SCREEN_CAP), NOON);
  assert.equal(mayStart(both, MIDNIGHT - 1), 'daily');
  assert.equal(maySend(both, MIDNIGHT - 1), 'daily');
  assert.equal(mayStart(both, MIDNIGHT), 'cap');
  assert.equal(maySend(both, MIDNIGHT), 'cap');
  assert.equal(mayStart(withDailyStop(sentToday(99), NOON), MIDNIGHT), 'cap');
  assert.equal(maySend(withDailyStop(sentToday(99), NOON), MIDNIGHT), 'ok');
  // A 429 in the day's last millisecond stops for that millisecond only; one at midnight, for the new day.
  assert.equal(withDailyStop(sentToday(1), MIDNIGHT - 1).stop, MIDNIGHT);
  assert.equal(withDailyStop({ day: '2026-12-11', sent: 1, stop: 0 }, MIDNIGHT).stop, MIDNIGHT + 86_400_000);
  // Sending doesn't lift the mark, and a second daily 429 sets the same one.
  assert.deepEqual(afterSend(stopped), sentToday(5, MIDNIGHT));
  assert.deepEqual(withDailyStop(stopped, NOON + 1), stopped);
  // The mark belongs to the day the 429 came on. Counts read a moment before midnight get the
  // new day's mark, and it is still there when the new day's counts are read back.
  const late = withDailyStop(Object.freeze(sentToday(4)), MIDNIGHT + 5);
  assert.deepEqual(late, { day: '2026-12-11', sent: 0, stop: MIDNIGHT + 86_400_000 });
  assert.deepEqual(countsFor(JSON.parse(JSON.stringify(late)), utcDay(MIDNIGHT + 5)), late);
  assert.equal(mayStart(countsFor(late, '2026-12-11'), MIDNIGHT + 6), 'daily');
});

test('a_429_is_daily_only_with_ntfys_daily_code', () => {
  assert.equal(kindOf429({ code: 42908 }), 'daily');
  assert.equal(kindOf429({ code: 42908, http: 429, error: 'limit reached: daily message quota reached' }), 'daily');
  assert.equal(kindOf429(JSON.parse('{"code":42908,"http":429}')), 'daily');
  // Every other code, a body that isn't the JSON object, and no body at all: short-term.
  const rate = [
    { code: 42901 }, { code: 42909 }, { code: 429 }, { code: '42908' }, { code: 42908.5 }, { code: null }, { http: 429 }, {},
    null, undefined, '', '{"code":42908}', 42908, true, [], [42908],
  ];
  for (const body of rate) assert.equal(kindOf429(body), 'rate', JSON.stringify(body) ?? String(body));
});

test('two_starts_never_share_a_second', () => {
  const lastS = 1_765_000_000;
  const ms = lastS * 1000;
  // No earlier start: nothing to wait for.
  assert.equal(startDelayMs(null, ms), 0);
  assert.equal(startDelayMs(null, 0), 0);
  assert.equal(startDelayMs(undefined, ms), 0);
  // The same second: wait for the next one to begin.
  assert.equal(startDelayMs(lastS, ms), 1000);
  assert.equal(startDelayMs(lastS, ms + 1), 999);
  assert.equal(startDelayMs(lastS, ms + 250), 750);
  assert.equal(startDelayMs(lastS, ms + 999), 1);
  // A later second: no wait.
  assert.equal(startDelayMs(lastS, ms + 1000), 0);
  assert.equal(startDelayMs(lastS, ms + 1001), 0);
  assert.equal(startDelayMs(lastS, ms + 60_000), 0);
  // A clock that went back a little: still the next second after the last start.
  assert.equal(startDelayMs(lastS, ms - 1), 1001);
  assert.equal(startDelayMs(lastS, ms - 1500), 2500);
  // Whenever there is a wait, the start sent right after it carries the very next second as its t.
  for (let now = ms - 2000; now < ms + 2000; now += 37) {
    const wait = startDelayMs(lastS, now);
    assert.ok(Number.isInteger(wait) && wait >= 0, String(now));
    const t = Math.floor((now + wait) / 1000);
    assert.ok(t > lastS, String(now));
    if (wait > 0) {
      assert.equal(t, lastS + 1, String(now));
      assert.equal(Math.floor((now + wait - 1) / 1000), lastS, `${now}: not a millisecond longer than needed`);
    }
  }
});

// ---- The ctl messages and the fast packet -----------------------------------
// The helper's side is wake/screen/src/channel.rs and cursor.rs. The texts marked "the helper's
// own" are the ones its tests write or read, character for character.

const HELLO = '{"y":"hello","v":1,"w":1280,"h":720,"fps":60,"src":"desktop","hdr":false,"ver":"0.1.0"}';
const STATS = '{"y":"stats","mbps":23.5,"est":24000000,"enc_ms":3.14,"fps":60}';
const PONG = '{"y":"pong","id":7,"t1":1234.57}';
const SHAPE = '{"y":"shape","id":5,"w":2,"h":1,"hx":1,"hy":0,"rgba":"+//+/wAAAAA="}';
const SHAPE_BYTES = [0xfb, 0xff, 0xfe, 0xff, 0, 0, 0, 0];
const STATES = ['live', 'locked', 'secure', 'nosignal'];
const BYES = ['stopped', 'quit', 'replaced', 'unpaired', 'hidden', 'error'];

/** A helper text with some fields changed, added (any value) or left out (undefined). */
const changed = (text, over) => JSON.stringify({ ...JSON.parse(text), ...over });
/** A shape message as channel.rs writes it: the fields in its order, standard base64 with padding. */
const shapeText = (id, w, h, hx, hy, pixels) =>
  JSON.stringify({ y: 'shape', id, w, h, hx, hy, rgba: Buffer.from(pixels).toString('base64') });
/** Pixels as channel.rs's largest-shape test makes them. */
const pixelsOf = (w, h) => Uint8Array.from({ length: w * h * 4 }, (_, i) => i % 251);

test('standard_base64_reads_back', () => {
  const all = Uint8Array.from({ length: 256 }, (_, i) => i);
  for (let n = 0; n <= all.length; n++) {
    const text = Buffer.from(all.subarray(0, n)).toString('base64');
    const back = base64ToBytes(text);
    assert.ok(back instanceof Uint8Array, String(n));
    assert.deepEqual(back, all.slice(0, n), String(n));
  }
  assert.deepEqual(base64ToBytes(''), new Uint8Array(0));
  // The helper's own (base64.rs and channel.rs): the two characters that differ from base64url, and the padding.
  assert.deepEqual(base64ToBytes('+/8='), new Uint8Array([0xfb, 0xff]));
  assert.deepEqual(base64ToBytes('+//+'), new Uint8Array([0xfb, 0xff, 0xfe]));
  assert.deepEqual(base64ToBytes('+//+/wAAAAA='), new Uint8Array(SHAPE_BYTES));
  assert.deepEqual(base64ToBytes('Zg=='), new Uint8Array([0x66]));
  // Leftover bits in the last character are ignored, as atob does and as base64urlToBytes does.
  assert.deepEqual(base64ToBytes('QR=='), new Uint8Array([0x41]));
});

test('standard_base64_refuses_what_is_malformed', () => {
  const bad = [
    // Padding missing, too much, or not at the end.
    'Zg', 'Zm8', 'Zg=', 'Zm8==', 'Z===', '====', '=', '==', 'Zg==Zg==', 'Zm=8', '=Zm8', 'Zm9v=', 'Zm9v====',
    // A length no base64 has.
    'Z', 'Zm9vY',
    // The base64url alphabet, white space, and other characters.
    '-_8=', 'a-b_', 'Zm9v\n', ' Zm9v', 'Zm 9v', 'Zm9v\r\n', 'Zm9\u{e9}', 'Zm9*', 'Zm9v\u{0}',
    // Not a text.
    undefined, null, 12, {}, ['Zm9v'], new Uint8Array([90, 109, 57, 118]),
  ];
  for (const text of bad) assert.equal(base64ToBytes(text), null, JSON.stringify(text) ?? String(text));
});

test('ctl_reads_every_message_the_helper_writes', () => {
  // hello: the helper's own two, the second with no monitor yet.
  assert.deepEqual(parseCtl(HELLO), { y: 'hello', w: 1280, h: 720, fps: 60, src: 'desktop', hdr: false, ver: '0.1.0' });
  assert.deepEqual(
    parseCtl('{"y":"hello","v":1,"w":0,"h":0,"fps":60,"src":"pattern","hdr":true,"ver":"0.2.0"}'),
    { y: 'hello', w: 0, h: 0, fps: 60, src: 'pattern', hdr: true, ver: '0.2.0' },
  );
  assert.deepEqual(parseCtl(changed(HELLO, { w: 1920, h: 1080 })).h, 1080);
  // state and bye: every word the helper has.
  for (const s of STATES) assert.deepEqual(parseCtl(`{"y":"state","s":"${s}"}`), { y: 'state', s });
  for (const r of BYES) assert.deepEqual(parseCtl(`{"y":"bye","r":"${r}"}`), { y: 'bye', r });
  // stats: the helper's own three. It writes 0.0 for a whole number, and for one JSON can't hold.
  assert.deepEqual(parseCtl(STATS), { y: 'stats', mbps: 23.5, est: 24_000_000, enc_ms: 3.14, fps: 60 });
  assert.deepEqual(parseCtl('{"y":"stats","mbps":0.0,"est":0,"enc_ms":0.0,"fps":0}'), { y: 'stats', mbps: 0, est: 0, enc_ms: 0, fps: 0 });
  assert.deepEqual(parseCtl('{"y":"stats","mbps":0.0,"est":1,"enc_ms":0.0,"fps":1}'), { y: 'stats', mbps: 0, est: 1, enc_ms: 0, fps: 1 });
  // pong: the helper's own, and t1 as it writes a whole number.
  assert.deepEqual(parseCtl(PONG), { y: 'pong', id: 7, t1: 1234.57 });
  assert.deepEqual(parseCtl('{"y":"pong","id":0,"t1":0.0}'), { y: 'pong', id: 0, t1: 0 });
  // shape: the helper's own, its pixels as bytes.
  const shape = parseCtl(SHAPE);
  assert.deepEqual(shape, { y: 'shape', id: 5, w: 2, h: 1, hx: 1, hy: 0, rgba: new Uint8Array(SHAPE_BYTES) });
  assert.ok(shape.rgba instanceof Uint8Array);
  // Each result has its fields in the order the note lists them, and nothing else.
  const keys = (text) => Object.keys(parseCtl(text)).join(' ');
  assert.equal(keys(HELLO), 'y w h fps src hdr ver');
  assert.equal(keys('{"y":"state","s":"live"}'), 'y s');
  assert.equal(keys(SHAPE), 'y id w h hx hy rgba');
  assert.equal(keys(STATS), 'y mbps est enc_ms fps');
  assert.equal(keys(PONG), 'y id t1');
  assert.equal(keys('{"y":"bye","r":"quit"}'), 'y r');
});

test('state_says_which_of_windows_own_screens_shows_only_with_live_and_only_by_the_three_words', () => {
  // Full access, build step 3 (its plan's reading 9): {"y":"state","s":"live","d":"lock"}.
  const state = (over) => JSON.stringify({ y: 'state', s: 'live', ...over });
  for (const d of ['prompt', 'lock', 'signin']) {
    assert.deepEqual(parseCtl(state({ d })), { y: 'state', s: 'live', d });
    assert.deepEqual(parseCtl(`{"y":"state","s":"live","d":"${d}"}`), { y: 'state', s: 'live', d });
    // With any other state it says nothing: the state is read, and d is left out.
    for (const s of STATES.filter((word) => word !== 'live')) assert.deepEqual(parseCtl(state({ s, d })), { y: 'state', s }, `${s} ${d}`);
  }
  // Anything but the three words is left out, and the state still counts: no label, as today.
  for (const d of ['normal', 'unreachable', 'Lock', 'lock ', '', 'constructor', '__proto__', 5, null, true, ['lock'], { d: 'lock' }]) {
    assert.deepEqual(parseCtl(state({ d })), { y: 'state', s: 'live' }, JSON.stringify(d));
  }
  // Helpers 0.2.0 and 0.3.0 never send it: the result is today's, with no new field.
  assert.deepEqual(Object.keys(parseCtl('{"y":"state","s":"live"}')), ['y', 's']);
});

test('ctl_allows_fields_it_does_not_know', () => {
  // A later helper may add fields. They are let through the check and left out of the result.
  const more = { x: 1, later: { deep: [1, 2] }, note: 'text', nothing: null };
  for (const text of [HELLO, '{"y":"state","s":"locked"}', SHAPE, STATS, PONG, '{"y":"bye","r":"stopped"}']) {
    assert.deepEqual(parseCtl(changed(text, more)), parseCtl(text), text);
    assert.notEqual(parseCtl(text), null, text);
  }
  // Any order of fields, and white space round the object.
  assert.deepEqual(parseCtl('{"t1":5,"id":2,"y":"pong"}'), { y: 'pong', id: 2, t1: 5 });
  assert.deepEqual(parseCtl(' \t\r\n{ "s" : "live" , "y" : "state" }\n'), { y: 'state', s: 'live' });
  // A name given twice keeps its last value, as JSON.parse does and as the helper reads the page's.
  assert.deepEqual(parseCtl('{"y":"state","s":"locked","s":"live"}'), { y: 'state', s: 'live' });
  assert.deepEqual(parseCtl('{"y":"bye","r":"quit","y":"state","s":"live"}'), { y: 'state', s: 'live' });
  // 1280.0 where a whole number belongs is the same number to the page (the helper would refuse it).
  assert.deepEqual(parseCtl(HELLO.replace('1280', '1280.0')), parseCtl(HELLO));
  // A bye's reason is any plain word, as the helper's own rule goes: a later helper may have new ones.
  for (const r of ['closed', 'later_v2', 'a', 'a-b_9', '0', 'x'.repeat(32)]) {
    assert.deepEqual(parseCtl(JSON.stringify({ y: 'bye', r })), { y: 'bye', r });
  }
});

test('ctl_refuses_what_is_not_a_message', () => {
  const state = '{"y":"state","s":"live"}';
  const bad = [
    // Not a text.
    undefined, null, 42, true, {}, { y: 'state', s: 'live' }, [state], new TextEncoder().encode(state), new TextEncoder().encode(state).buffer,
    // Not one JSON object.
    '', ' ', 'state', 'live', '{}', '[]', 'null', '5', '"state"', `[${state}]`, `${state} ${state}`, `${state},`, state.slice(0, -1),
    "{'y':'state','s':'live'}", '{y:"state",s:"live"}', `\u{feff}${state}`,
    // No y, or one the page doesn't know.
    '{"s":"live"}', '{"y":5,"s":"live"}', '{"y":null}', '{"y":["state"],"s":"live"}', '{"y":"STATE","s":"live"}', '{"y":"State","s":"live"}',
    '{"y":"state ","s":"live"}', '{"y":"","s":"live"}', '{"y":"later","s":"live"}',
    // Names every object has must not be taken for a kind.
    '{"y":"__proto__"}', '{"y":"constructor"}', '{"y":"toString"}', '{"y":"hasOwnProperty"}',
    // The session's sealed messages, and the page's own ctl messages, which only the helper reads.
    '{"y":"start","sid":"0123456789abcdef","t":1765000000}', '{"y":"offer","sid":"0123456789abcdef","t":1765000000,"sdp":"v=0"}',
    '{"y":"no","sid":"0123456789abcdef","t":1765000000,"r":"error"}', pingText(3, 12345.678), PAUSE_TEXT, RESUME_TEXT,
  ];
  for (const text of bad) assert.equal(parseCtl(text), null, typeof text === 'string' ? text : String(text));
});

test('ctl_refuses_a_missing_wrong_or_out_of_range_field', () => {
  const refused = (text, over) => assert.equal(parseCtl(changed(text, over)), null, `${text} with ${JSON.stringify(over) ?? 'a field left out'}`);
  const kept = (text, over) => assert.notEqual(parseCtl(changed(text, over)), null, `${text} with ${JSON.stringify(over)}`);
  /** `name` left out, then each wrong value in its place. */
  const field = (text, name, wrong) => {
    refused(text, { [name]: undefined });
    for (const value of wrong) refused(text, { [name]: value });
  };
  const notWhole = [-1, 1.5, '1', null, true, [1], {}, 2 ** 53];

  // hello: v is 1; w, h and fps are whole numbers from 0 that fit 32 bits, as the helper holds them.
  field(HELLO, 'v', [0, 2, '1', 1.5, null, true]);
  for (const name of ['w', 'h', 'fps']) {
    field(HELLO, name, [...notWhole, 2 ** 32]);
    kept(HELLO, { [name]: 0 });
    kept(HELLO, { [name]: 2 ** 32 - 1 });
  }
  field(HELLO, 'src', ['window', 'Desktop', '', 5, null, ['desktop']]);
  field(HELLO, 'hdr', [0, 1, 'false', null]);
  field(HELLO, 'ver', [5, null, true, ['0.1.0']]);

  // state: one of the four words.
  field('{"y":"state","s":"live"}', 's', ['paused', 'Live', 'live ', '', 5, null, true, ['live']]);

  // stats: four finite numbers from 0.
  for (const name of ['mbps', 'est', 'enc_ms', 'fps']) {
    field(STATS, name, [-1, -0.1, '1', null, true, [1]]);
    kept(STATS, { [name]: 0 });
    kept(STATS, { [name]: 0.5 });
    // JSON has no word for infinity, but a number too large to hold reads as it.
    assert.equal(JSON.parse('1e999'), Infinity);
    assert.equal(parseCtl(STATS.replace(`"${name}":`, `"${name}":1e999,"was":`)), null, `${name} too large`);
  }

  // pong: id a whole number from 0 that the page can count to; t1 any finite number.
  field(PONG, 'id', notWhole);
  field(PONG, 't1', ['1', null, true, [1]]);
  kept(PONG, { id: 0 });
  kept(PONG, { id: Number.MAX_SAFE_INTEGER });
  kept(PONG, { t1: 0 });
  kept(PONG, { t1: -5.5 });
  assert.equal(parseCtl(PONG.replace('1234.57', '1e999')), null);
  assert.equal(parseCtl(PONG.replace('1234.57', '-1e999')), null);
  // The helper's own widest pong carries the largest id its 64 bits hold. No ping of the page's
  // has such an id (it counts up from a small number), and the page couldn't tell it from its
  // neighbours, so it isn't read.
  assert.equal(parseCtl('{"y":"pong","id":18446744073709551615,"t1":0.0}'), null);

  // bye: a reason of one plain word, as channel.rs's plain_word: a-z, 0-9, _ and -, 1 to 32 long.
  field('{"y":"bye","r":"quit"}', 'r', ['', 'Closed', 'closed now', '<b>', 'quit\n', ' quit', 'qu\u{e9}t', 'a.b', 'x'.repeat(33), 5, null, true, ['quit']]);

  // shape: id 0 to 65535, w and h from 1, a hot spot that fits the helper's signed 32 bits, and
  // rgba a base64 text.
  field(SHAPE, 'id', [...notWhole, 65_536]);
  kept(SHAPE, { id: 0 });
  kept(SHAPE, { id: 65_535 });
  field(SHAPE, 'w', [...notWhole, 0]);
  field(SHAPE, 'h', [...notWhole, 0]);
  const notI32 = [1.5, '1', null, true, [1], {}, 2 ** 31, -(2 ** 31) - 1];
  field(SHAPE, 'hx', notI32);
  field(SHAPE, 'hy', notI32);
  // Windows keeps a hot spot inside its pointer, but the helper passes on whatever it is given,
  // and a shape dropped here would leave the pointer with a number and no picture.
  for (const spot of [0, 2, -1, 2 ** 31 - 1, -(2 ** 31)]) {
    kept(SHAPE, { hx: spot });
    kept(SHAPE, { hy: spot });
  }
  field(SHAPE, 'rgba', [5, null, true, SHAPE_BYTES, '+__-_wAAAAA=', '+//+/wAAAAA', '+//+/wAAAAA=\n', ' +//+/wAAAAA=']);
});

test('ctl_refuses_a_shape_whose_bytes_do_not_match_its_size', () => {
  // The three paddings: 1 x 1 is 4 bytes (two = signs), 2 x 1 is 8 (one), 3 x 1 is 12 (none).
  for (const [w, h, pad] of [[1, 1, '=='], [2, 1, '='], [3, 1, ''], [1, 3, ''], [5, 7, '='], [7, 1, '==']]) {
    const pixels = pixelsOf(w, h);
    const text = shapeText(9, w, h, w - 1, h - 1, pixels);
    assert.ok(JSON.parse(text).rgba.endsWith(pad) && !JSON.parse(text).rgba.endsWith(`${pad}=`), `${w} x ${h}`);
    assert.deepEqual(parseCtl(text), { y: 'shape', id: 9, w, h, hx: w - 1, hy: h - 1, rgba: pixels }, `${w} x ${h}`);
    // One pixel fewer or more, or a byte fewer or more.
    for (const length of [pixels.length - 4, pixels.length + 4, pixels.length - 1, pixels.length + 1, 0]) {
      const wrong = shapeText(9, w, h, 0, 0, new Uint8Array(length));
      assert.equal(parseCtl(wrong), null, `${w} x ${h} with ${length} bytes`);
    }
  }
  // The right number of bytes for another shape: 2 x 2 pixels sent as 4 x 1, 1 x 4 or 2 x 2 are fine, as 4 x 4 not.
  const sixteen = pixelsOf(2, 2);
  for (const [w, h] of [[4, 1], [1, 4], [2, 2]]) assert.notEqual(parseCtl(shapeText(1, w, h, 0, 0, sixteen)), null, `${w} x ${h}`);
  for (const [w, h] of [[4, 4], [2, 1], [16, 1], [1, 1], [3, 2]]) assert.equal(parseCtl(shapeText(1, w, h, 0, 0, sixteen)), null, `${w} x ${h}`);
  // A size whose byte count is past any number: nothing matches it, and nothing is thrown.
  assert.equal(parseCtl(shapeText(1, 2 ** 31, 2 ** 31, 0, 0, sixteen)), null);
  assert.equal(parseCtl(shapeText(1, Number.MAX_SAFE_INTEGER, Number.MAX_SAFE_INTEGER, 0, 0, sixteen)), null);
});

test('ctl_reads_the_largest_shape_the_helper_sends', () => {
  assert.equal(CTL_MAX_TEXT, 48 * 1024);
  // As channel.rs's own test: the shapes cursor.rs makes of a 256, 128, 96, 95 and 64 pixel pointer
  // (86, 64, 48, 95 and 64 wide), with the longest numbers. Each text fits the limit and reads back.
  for (const side of [86, 64, 48, 95, 64, 1]) {
    const pixels = pixelsOf(side, side);
    const text = shapeText(65_535, side, side, side - 1, side - 1, pixels);
    assert.ok(text.length <= CTL_MAX_TEXT, `${side}: ${text.length} characters`);
    const shape = parseCtl(text);
    assert.deepEqual(shape, { y: 'shape', id: 65_535, w: side, h: side, hx: side - 1, hy: side - 1, rgba: pixels }, String(side));
    assert.equal(shape.rgba.length, side * side * 4);
  }
  // 96 x 96 is the first that doesn't fit, which is why the helper halves it.
  assert.ok(shapeText(65_535, 96, 96, 95, 95, pixelsOf(96, 96)).length > CTL_MAX_TEXT);
  assert.equal(parseCtl(shapeText(65_535, 96, 96, 95, 95, pixelsOf(96, 96))), null);
});

test('ctl_drops_a_text_over_the_limit', () => {
  // A good message padded to the limit is read; one character more and it isn't even parsed.
  const padded = (text, length) => text + ' '.repeat(length - text.length);
  const state = '{"y":"state","s":"locked"}';
  assert.deepEqual(parseCtl(padded(state, CTL_MAX_TEXT)), { y: 'state', s: 'locked' });
  assert.equal(parseCtl(padded(state, CTL_MAX_TEXT + 1)), null);
  assert.equal(parseCtl(padded(state, 1 << 20)), null);
  // The same with the length inside the object, in a field the page doesn't know.
  const filled = (length) => {
    const empty = changed(STATS, { more: '' });
    return changed(STATS, { more: 'a'.repeat(length - empty.length) });
  };
  assert.equal(filled(CTL_MAX_TEXT).length, CTL_MAX_TEXT);
  assert.deepEqual(parseCtl(filled(CTL_MAX_TEXT)), parseCtl(STATS));
  assert.equal(parseCtl(filled(CTL_MAX_TEXT + 1)), null);
  // The limit counts UTF-8 bytes, as the helper's does: two-byte characters fill it at half the length.
  const wide = (bytes) => {
    const room = bytes - changed(STATS, { more: '' }).length;
    return changed(STATS, { more: 'a'.repeat(room % 2) + '\u{e9}'.repeat(Math.floor(room / 2)) });
  };
  assert.equal(Buffer.byteLength(wide(CTL_MAX_TEXT)), CTL_MAX_TEXT);
  assert.equal(Buffer.byteLength(wide(CTL_MAX_TEXT + 1)), CTL_MAX_TEXT + 1);
  assert.ok(wide(CTL_MAX_TEXT + 1).length < CTL_MAX_TEXT * 0.6, 'far under the limit in characters');
  assert.deepEqual(parseCtl(wide(CTL_MAX_TEXT)), parseCtl(STATS));
  assert.equal(parseCtl(wide(CTL_MAX_TEXT + 1)), null);
});

/** cursor.rs's pointer_packet, byte for byte, as the ArrayBuffer a data channel hands over. */
function pointerPacket(visible, id, x, y) {
  const view = new DataView(new ArrayBuffer(8));
  view.setUint8(0, 1);
  view.setUint8(1, visible ? 1 : 0);
  view.setUint16(2, id, true);
  view.setInt16(4, x, true);
  view.setInt16(6, y, true);
  return view.buffer;
}
const bufferOf = (bytes) => new Uint8Array(bytes).buffer;

test('fast_reads_the_pointer_packet', () => {
  // The helper's own three (cursor.rs, the_fast_packet_layout): shown twice, then hidden with
  // a two-byte shape id and negative coordinates.
  assert.deepEqual(readFast(bufferOf([1, 1, 0, 0, 0x34, 0x03, 0x68, 0x01])), { visible: true, id: 0, x: 820, y: 360 });
  assert.deepEqual(readFast(bufferOf([1, 1, 0, 0, 0x80, 0x02, 0x1c, 0x02])), { visible: true, id: 0, x: 640, y: 540 });
  assert.deepEqual(readFast(bufferOf([1, 0, 0x02, 0x01, 0xff, 0xff, 0xfe, 0xff])), { visible: false, id: 0x0102, x: -1, y: -2 });
  // The test's own packet maker writes the same bytes as the helper's.
  assert.deepEqual(new Uint8Array(pointerPacket(false, 0x0102, -1, -2)), new Uint8Array([1, 0, 0x02, 0x01, 0xff, 0xff, 0xfe, 0xff]));
  // The ends of every field: the tracker keeps a place past 16 bits at their ends.
  assert.deepEqual(readFast(bufferOf([1, 1, 0xff, 0xff, 0xff, 0x7f, 0x00, 0x80])), { visible: true, id: 65_535, x: 32_767, y: -32_768 });
  assert.deepEqual(readFast(bufferOf([1, 0, 0, 0, 0, 0, 0, 0])), { visible: false, id: 0, x: 0, y: 0 });
  for (const visible of [true, false]) {
    for (const id of [0, 1, 255, 256, 65_535]) {
      for (const [x, y] of [[0, 0], [1919, 1079], [-1, -1], [-300, 200], [200, -300], [32_767, -32_768], [-32_768, 32_767]]) {
        assert.deepEqual(readFast(pointerPacket(visible, id, x, y)), { visible, id, x, y });
      }
    }
  }
  assert.equal(Object.keys(readFast(pointerPacket(true, 1, 2, 3))).join(' '), 'visible id x y');
  // A view of the bytes is read as the bytes are, also when it sits inside a larger buffer.
  const packet = new Uint8Array(pointerPacket(true, 7, -5, 12));
  const inside = new Uint8Array(24);
  inside.set(packet, 8);
  for (const view of [packet, inside.subarray(8, 16), new DataView(inside.buffer, 8, 8), Buffer.from(packet)]) {
    assert.deepEqual(readFast(view), { visible: true, id: 7, x: -5, y: 12 });
  }
});

test('fast_refuses_every_other_packet', () => {
  const good = [1, 1, 0x02, 0x01, 0x34, 0x03, 0x68, 0x01];
  assert.notEqual(readFast(bufferOf(good)), null);
  // The wrong length: empty, a byte short, a byte long, two packets end to end.
  for (const bytes of [[], [1], good.slice(0, 7), [...good, 0], [...good, ...good]]) {
    assert.equal(readFast(bufferOf(bytes)), null, `${bytes.length} bytes`);
    assert.equal(readFast(new Uint8Array(bytes)), null, `a view of ${bytes.length} bytes`);
  }
  assert.equal(readFast(new Uint8Array([...good, 0]).subarray(0, 8).buffer), null, 'the whole buffer counts, not a part');
  // The wrong type: stage 1 has only type 1.
  for (const type of [0, 2, 3, 0x81, 255]) assert.equal(readFast(bufferOf([type, ...good.slice(1)])), null, `type ${type}`);
  // A visible flag that is neither 0 nor 1.
  for (const flag of [2, 3, 0x80, 255]) assert.equal(readFast(bufferOf([1, flag, ...good.slice(2)])), null, `visible ${flag}`);
  // Not bytes: a text (what ctl carries), a plain array, a Blob (a channel left at its default type).
  for (const data of [undefined, null, '', '\u{1}\u{1}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}', HELLO, good, 8, {}, { byteLength: 8 }, new Blob([new Uint8Array(good)])]) {
    assert.equal(readFast(data), null, String(data));
  }
});

/**
 * channel.rs's parse_phone, rule for rule: at most 1 KB, one JSON object, exactly the kind's
 * fields, id a whole number from 0 written as one, t0 a number, a reason of one plain word.
 * The test can't run the helper, so it reads the page's texts with this, after proving it on
 * the texts the helper's own tests accept and refuse.
 */
function helperReads(text) {
  if (Buffer.byteLength(text) > 1024) return null;
  let m;
  try {
    m = JSON.parse(text);
  } catch {
    return null;
  }
  if (m === null || typeof m !== 'object' || Array.isArray(m)) return null;
  const exactly = (names) => Object.keys(m).length === names.length && names.every((name) => Object.hasOwn(m, name));
  switch (m.y) {
    case 'ping': {
      // serde's as_u64 takes 3, and not 3.0, 3e0 or -0: the number must be written as a whole one.
      const written = /"id"\s*:\s*(?:0|[1-9][0-9]*)\s*[,}]/.test(text);
      if (!exactly(['y', 'id', 't0']) || !written || !Number.isInteger(m.id) || typeof m.t0 !== 'number') return null;
      return { y: 'ping', id: m.id, t0: m.t0 };
    }
    case 'pause':
    case 'resume':
      return exactly(['y']) ? { y: m.y } : null;
    case 'bye':
      return exactly(['y', 'r']) && typeof m.r === 'string' && /^[a-z0-9_-]{1,32}$/.test(m.r) ? { y: 'bye', r: m.r } : null;
    default:
      return null;
  }
}

test('the_helper_reader_in_this_test_agrees_with_the_helpers_own_tests', () => {
  // channel.rs, phone_messages_need_exact_fields and unknown_phone_messages_are_none: what parse_phone accepts.
  assert.deepEqual(helperReads('{"y":"ping","id":3,"t0":12345.678}'), { y: 'ping', id: 3, t0: 12345.678 });
  assert.deepEqual(helperReads('{"t0":5,"y":"ping","id":0}'), { y: 'ping', id: 0, t0: 5 });
  assert.deepEqual(helperReads('{"y":"pause"}'), { y: 'pause' });
  assert.deepEqual(helperReads('{"y":"resume"}'), { y: 'resume' });
  assert.deepEqual(helperReads('{"y":"bye","r":"closed"}'), { y: 'bye', r: 'closed' });
  assert.deepEqual(helperReads('{"r":"later_v2","y":"bye"}'), { y: 'bye', r: 'later_v2' });
  assert.deepEqual(helperReads(`{"y":"pause"${' '.repeat(100)}}`), { y: 'pause' });
  // And what it refuses, in the order of those two tests.
  const refused = [
    '{"y":"ping","id":3}', '{"y":"ping","t0":3}', '{"y":"ping","id":3,"t0":1,"x":1}', '{"y":"pause","x":1}',
    '{"y":"resume","r":"closed"}', '{"y":"bye"}', '{"y":"bye","r":"closed","x":1}',
    '{"y":"ping","id":-1,"t0":1}', '{"y":"ping","id":1.5,"t0":1}', '{"y":"ping","id":"3","t0":1}',
    '{"y":"ping","id":3,"t0":"1"}', '{"y":"ping","id":3,"t0":null}', '{"y":"bye","r":5}',
    '{"y":"bye","r":""}', '{"y":"bye","r":"Closed"}', '{"y":"bye","r":"closed now"}', '{"y":"bye","r":"<b>"}',
    `{"y":"bye","r":"${'a'.repeat(33)}"}`,
    '', 'ping', '{}', '[]', 'null', '5', '"pause"', '{"y":5}', '{"y":null}', '{"y":"PAUSE"}', '{"y":"hello","v":1}',
    '{"y":"state","s":"live"}', '{"y":"pong","id":1,"t1":1}', '{"y":"stats","mbps":1,"est":1,"enc_ms":1,"fps":1}',
    '{"y":"pause"} {"y":"resume"}', '{"y":"pause"', `{"y":"pause"${' '.repeat(1100)}}`,
  ];
  for (const text of refused) assert.equal(helperReads(text), null, text);
  // The helper reads numbers strictly: 3.0 where a whole number belongs is refused.
  assert.equal(helperReads('{"y":"ping","id":3.0,"t0":1}'), null);
  assert.equal(helperReads('{"y":"ping","id":3e0,"t0":1}'), null);
});

test('the_page_writes_what_the_helper_reads', () => {
  // Character for character the texts channel.rs's parse_phone test accepts.
  assert.equal(PAUSE_TEXT, '{"y":"pause"}');
  assert.equal(RESUME_TEXT, '{"y":"resume"}');
  assert.equal(byeText('closed'), '{"y":"bye","r":"closed"}');
  // The helper's ping text is {"y":"ping","id":3,"t0":12345.678}. The page writes the same
  // text but for t0's third decimal: it sends two.
  assert.equal(pingText(3, 12345.678), '{"y":"ping","id":3,"t0":12345.68}');
  assert.equal(pingText(3, 12345.68), '{"y":"ping","id":3,"t0":12345.68}');
  // A whole number of ms is written as one, which the helper takes ({"t0":5,"y":"ping","id":0} in its test).
  assert.equal(pingText(0, 5), '{"y":"ping","id":0,"t0":5}');
  assert.equal(pingText(1, 0), '{"y":"ping","id":1,"t0":0}');
  // t0 to two decimals, whatever the clock gives.
  assert.equal(pingText(7, 1234.5678), '{"y":"ping","id":7,"t0":1234.57}');
  assert.equal(pingText(7, 1234.5), '{"y":"ping","id":7,"t0":1234.5}');
  assert.equal(pingText(7, 0.004), '{"y":"ping","id":7,"t0":0}');
  assert.equal(pingText(7, 86_400_000.126), '{"y":"ping","id":7,"t0":86400000.13}');
  assert.equal(pingText(7, 1_765_000_000_123.4567), '{"y":"ping","id":7,"t0":1765000000123.46}');
  assert.equal(pingText(4_000_000, 10.1 + 10.2), '{"y":"ping","id":4000000,"t0":20.3}');

  // Read as the helper reads them: every text the page can write is taken, with the same values.
  assert.deepEqual(helperReads(PAUSE_TEXT), { y: 'pause' });
  assert.deepEqual(helperReads(RESUME_TEXT), { y: 'resume' });
  assert.deepEqual(helperReads(byeText('closed')), { y: 'bye', r: 'closed' });
  let clock = 0.123456;
  for (let id = 0; id < 500; id++) {
    clock += id * 17.31337;
    const text = pingText(id, clock);
    const read = helperReads(text);
    assert.deepEqual(read, { y: 'ping', id, t0: Math.round(clock * 100) / 100 }, text);
    assert.match(text, /^\{"y":"ping","id":[0-9]+,"t0":[0-9]+(\.[0-9]{1,2})?\}$/);
    assert.ok(Math.abs(read.t0 - clock) <= 0.005 + 1e-9, text);
  }
  // The texts are far under the helper's 1 KB, also with the largest id and a clock of many years.
  assert.ok(pingText(Number.MAX_SAFE_INTEGER, 1e12 + 0.25).length < 64);
  assert.notEqual(helperReads(pingText(Number.MAX_SAFE_INTEGER, 1e12 + 0.25)), null);
  // A bye from the page is read by the page's own reader too: bye goes either way.
  assert.deepEqual(parseCtl(byeText('closed')), { y: 'bye', r: 'closed' });
  // A reason with a quote in it would still be one JSON text (the driver only ever says "closed").
  assert.equal(byeText('a"b'), '{"y":"bye","r":"a\\"b"}');
});

// ---- Stage 2: the control messages on ctl ------------------------------------
// "The grant" and "`hello`, `ctl_state` and who can do control" in the stage 2 design. The
// helper's side is channel.rs; the texts marked "the helper's own" are its tests', to the letter.

const HELLO_CTL = '{"y":"hello","v":1,"w":1280,"h":720,"fps":60,"src":"pattern","hdr":false,"ver":"0.1.0","ctl":1}';
const GRANT = '{"y":"grant","a":3,"g":7,"can":["ptr","key","txt"],"dbl":500}';
const CTL_ON = '{"y":"control","on":true,"g":7,"e":1,"r":"granted","keep":true}';
const CTL_NO_WORDS = ['elevated', 'not_bonded', 'off', 'locked', 'state', 'busy', 'too_many', 'dpi', 'no_hotkey', 'error'];
const OFF_WORDS = [
  ['secure', true], ['nosignal', true], ['ended', false], ['paused', false], ['locked', false], ['lock_pc', false],
  ['hotkey', false], ['tray', false], ['allow_off', false], ['dpi', false], ['protocol', false], ['error', false],
];

test('ctl_reads_the_control_messages_the_helper_writes', () => {
  // hello from a build that can do control: one more field, ctl, last (the helper's own).
  assert.deepEqual(parseCtl(HELLO_CTL), { y: 'hello', w: 1280, h: 720, fps: 60, src: 'pattern', hdr: false, ver: '0.1.0', ctl: 1 });
  assert.equal(Object.keys(parseCtl(HELLO_CTL)).join(' '), 'y w h fps src hdr ver ctl');
  // Without it, as stage 1 reads it: no ctl field at all.
  assert.equal(Object.keys(parseCtl(HELLO)).join(' '), 'y w h fps src hdr ver');
  // ctl_state, each way (the helper's own three).
  for (const [bonded, allow] of [[true, false], [false, false], [true, true], [false, true]]) {
    const text = `{"y":"ctl_state","bonded":${bonded},"allow":${allow}}`;
    assert.deepEqual(parseCtl(text), { y: 'ctl_state', bonded, allow }, text);
  }
  // grant, with the PC's double-click time and without it (the helper's own two).
  assert.deepEqual(parseCtl(GRANT), { y: 'grant', a: 3, g: 7, can: ['ptr', 'key', 'txt'], dbl: 500 });
  assert.deepEqual(parseCtl('{"y":"grant","a":65535,"g":1,"can":["ptr","txt"]}'), { y: 'grant', a: 65_535, g: 1, can: ['ptr', 'txt'], dbl: null });
  assert.deepEqual(parseCtl('{"y":"grant","a":1,"g":2,"can":["key"],"dbl":0}').dbl, 0);
  // ctl_no, with each of its ten words, and full access's two of the stop key.
  for (const r of [...CTL_NO_WORDS, 'stop_first', 'nostop']) assert.deepEqual(parseCtl(`{"y":"ctl_no","a":3,"r":"${r}"}`), { y: 'ctl_no', a: 3, r }, r);
  // control on (the helper's own two), and off with each word and its keep.
  assert.deepEqual(parseCtl(CTL_ON), { y: 'control', on: true, g: 7, e: 1, r: 'granted', keep: true });
  assert.deepEqual(
    parseCtl('{"y":"control","on":true,"g":7,"e":65535,"r":"back","keep":true}'),
    { y: 'control', on: true, g: 7, e: 65_535, r: 'back', keep: true },
  );
  for (const [r, keep] of OFF_WORDS) {
    const text = `{"y":"control","on":false,"g":9,"r":"${r}","keep":${keep}}`;
    assert.deepEqual(parseCtl(text), { y: 'control', on: false, g: 9, e: null, r, keep }, text);
  }
  // Each result has its fields in this order, and nothing else.
  const keys = (text) => Object.keys(parseCtl(text)).join(' ');
  assert.equal(keys('{"y":"ctl_state","bonded":true,"allow":true}'), 'y bonded allow');
  assert.equal(keys(GRANT), 'y a g can dbl');
  assert.equal(keys('{"y":"ctl_no","a":3,"r":"off"}'), 'y a r');
  assert.equal(keys(CTL_ON), 'y on g e r keep');
});

test('ctl_allows_fields_it_does_not_know_in_the_control_messages', () => {
  const more = { x: 1, later: { deep: [1, 2] }, note: 'text', nothing: null };
  for (const text of [HELLO_CTL, '{"y":"ctl_state","bonded":true,"allow":false}', GRANT, '{"y":"ctl_no","a":3,"r":"busy"}', CTL_ON]) {
    assert.notEqual(parseCtl(text), null, text);
    assert.deepEqual(parseCtl(changed(text, more)), parseCtl(text), text);
  }
  // A reason the page doesn't know is still read: the view maps it to its catch-all.
  assert.deepEqual(parseCtl('{"y":"ctl_no","a":3,"r":"later_v2"}'), { y: 'ctl_no', a: 3, r: 'later_v2' });
  assert.equal(parseCtl('{"y":"control","on":false,"g":9,"r":"later_v2","keep":false}').r, 'later_v2');
  // An epoch on an off is no field of an off: it is left out.
  assert.equal(parseCtl('{"y":"control","on":false,"g":9,"e":4,"r":"ended","keep":false}').e, null);
});

test('ctl_refuses_a_control_message_with_a_missing_wrong_or_out_of_range_field', () => {
  const refused = (text, over) => assert.equal(parseCtl(changed(text, over)), null, `${text} with ${JSON.stringify(over) ?? 'a field left out'}`);
  const field = (text, name, wrong) => {
    refused(text, { [name]: undefined });
    for (const value of wrong) refused(text, { [name]: value });
  };
  const notWhole = [-1, 1.5, '1', null, true, [1], {}];
  // ctl_state: two booleans.
  for (const name of ['bonded', 'allow']) field('{"y":"ctl_state","bonded":true,"allow":true}', name, [0, 1, 'true', null, [true]]);
  // grant: a, the page's ask, 1 to 65535; g, the helper's grant, a whole number from 1 the page can
  // count to; can, one to three of the three words, each once; dbl, when there, a whole number.
  field(GRANT, 'a', [...notWhole, 0, 65_536]);
  field(GRANT, 'g', [...notWhole, 0, 2 ** 53]);
  field(GRANT, 'can', [[], ['ptr', 'ptr'], ['ptr', 'key', 'txt', 'ptr'], ['mouse'], ['PTR'], [1], 'ptr', null]);
  for (const dbl of [...notWhole, 2 ** 32]) refused(GRANT, { dbl });
  // The helper's own widest grant number is past what the page can tell apart: not read.
  assert.equal(parseCtl('{"y":"grant","a":1,"g":18446744073709551615,"can":["key"]}'), null);
  // ctl_no: a as above, a reason of one plain word.
  field('{"y":"ctl_no","a":3,"r":"off"}', 'a', [...notWhole, 0, 65_536]);
  field('{"y":"ctl_no","a":3,"r":"off"}', 'r', ['', 'Off', 'not bonded', 'x'.repeat(33), 5, null, ['off']]);
  // control: on a boolean; g as grant's; e, on an on, 1 to 65535; r one plain word; keep a boolean.
  field(CTL_ON, 'on', [1, 'true', null]);
  field(CTL_ON, 'g', [...notWhole, 0, 2 ** 53]);
  field(CTL_ON, 'e', [...notWhole, 0, 65_536]);
  field(CTL_ON, 'r', ['', 'Granted', 'x'.repeat(33), 5, null]);
  field(CTL_ON, 'keep', [1, 'true', null]);
  field('{"y":"control","on":false,"g":9,"r":"ended","keep":false}', 'keep', [0, 'false', null]);
});

test('a_hello_with_a_ctl_that_is_not_a_version_is_read_without_it', () => {
  // Viewing must not stop for a field of control's: a hello whose ctl isn't a version from 1 is
  // read as a stage 1 helper's, so the page offers no control.
  for (const ctl of [0, -1, 1.5, '1', null, true, [1], {}, 2 ** 32]) {
    const read = parseCtl(changed(HELLO_CTL, { ctl }));
    assert.deepEqual(read, { y: 'hello', w: 1280, h: 720, fps: 60, src: 'pattern', hdr: false, ver: '0.1.0' }, String(ctl));
  }
  // A later version is read as it is: the view decides what it can do with it.
  assert.equal(parseCtl(changed(HELLO_CTL, { ctl: 2 })).ctl, 2);
});

/**
 * channel.rs's parse_phone for the page's control messages, rule for rule: at most 1 KB, one
 * JSON object, exactly the kind's fields; a, 1 to 65535 written as a whole number; want, one to
 * three of "ptr", "key" and "txt", each once.
 */
function helperReadsControl(text) {
  if (Buffer.byteLength(text) > 1024) return null;
  let m;
  try {
    m = JSON.parse(text);
  } catch {
    return null;
  }
  if (m === null || typeof m !== 'object' || Array.isArray(m)) return null;
  const exactly = (names) => Object.keys(m).length === names.length && names.every((name) => Object.hasOwn(m, name));
  switch (m.y) {
    case 'ctl_ask': {
      const written = /"a"\s*:\s*[1-9][0-9]*\s*[,}]/.test(text);
      const words = Array.isArray(m.want) && m.want.length >= 1 && m.want.length <= 3 &&
        m.want.every((w) => ['ptr', 'key', 'txt'].includes(w)) && new Set(m.want).size === m.want.length;
      if (!exactly(['y', 'a', 'want']) || !written || !Number.isInteger(m.a) || m.a < 1 || m.a > 65_535 || !words) return null;
      return { y: 'ctl_ask', a: m.a, want: m.want };
    }
    case 'ctl_end':
    case 'lock_pc':
    case 'lock_open':
      return exactly(['y']) ? { y: m.y } : null;
    default:
      return null;
  }
}

test('the_control_reader_in_this_test_agrees_with_the_helpers_own_tests', () => {
  // channel.rs, its control tests: what parse_phone accepts.
  assert.deepEqual(helperReadsControl('{"y":"ctl_ask","a":3,"want":["ptr","key","txt"]}'), { y: 'ctl_ask', a: 3, want: ['ptr', 'key', 'txt'] });
  assert.deepEqual(helperReadsControl('{"want":["txt","ptr"],"a":1,"y":"ctl_ask"}'), { y: 'ctl_ask', a: 1, want: ['txt', 'ptr'] });
  assert.deepEqual(helperReadsControl('{"y":"ctl_ask","a":65535,"want":["key"]}'), { y: 'ctl_ask', a: 65_535, want: ['key'] });
  assert.deepEqual(helperReadsControl('{"y":"ctl_end"}'), { y: 'ctl_end' });
  assert.deepEqual(helperReadsControl('{"y":"lock_pc"}'), { y: 'lock_pc' });
  // And what it refuses, in its test's order.
  const refused = [
    '{"y":"ctl_ask","a":0,"want":["ptr"]}', '{"y":"ctl_ask","a":65536,"want":["ptr"]}', '{"y":"ctl_ask","a":-1,"want":["ptr"]}',
    '{"y":"ctl_ask","a":1.5,"want":["ptr"]}', '{"y":"ctl_ask","a":"3","want":["ptr"]}', '{"y":"ctl_ask","a":null,"want":["ptr"]}',
    '{"y":"ctl_ask","a":3,"want":[]}', '{"y":"ctl_ask","a":3,"want":["ptr","ptr"]}', '{"y":"ctl_ask","a":3,"want":["ptr","key","txt","ptr"]}',
    '{"y":"ctl_ask","a":3,"want":["mouse"]}', '{"y":"ctl_ask","a":3,"want":["PTR"]}', '{"y":"ctl_ask","a":3,"want":[1]}',
    '{"y":"ctl_ask","a":3,"want":"ptr"}', '{"y":"ctl_ask","a":3,"want":null}', '{"y":"ctl_ask","a":3}', '{"y":"ctl_ask","want":["ptr"]}',
    '{"y":"ctl_ask","a":3,"want":["ptr"],"g":1}', '{"y":"ctl_end","g":1}', '{"y":"lock_pc","now":true}',
    '{"y":"grant","a":3,"g":7,"can":["ptr"]}', '{"y":"ctl_no","a":3,"r":"off"}', '{"y":"ctl_state","bonded":true,"allow":true}',
    '{"y":"control","on":true,"g":7,"e":1,"r":"granted","keep":true}', `{"y":"ctl_end"${' '.repeat(1100)}}`,
  ];
  for (const text of refused) assert.equal(helperReadsControl(text), null, text);
});

test('the_page_writes_the_control_texts_the_helper_reads', () => {
  // Character for character the helper's own: the ask is 48 bytes, the end 15.
  assert.equal(ctlAskText(3), '{"y":"ctl_ask","a":3,"want":["ptr","key","txt"]}');
  assert.equal(Buffer.byteLength(ctlAskText(3)), 48);
  assert.equal(CTL_END_TEXT, '{"y":"ctl_end"}');
  assert.equal(Buffer.byteLength(CTL_END_TEXT), 15);
  // Every ask number the page may use is read back as itself; none outside them is written.
  for (const a of [1, 2, 9, 10, 255, 256, 65_534, 65_535]) {
    assert.deepEqual(helperReadsControl(ctlAskText(a)), { y: 'ctl_ask', a, want: ['ptr', 'key', 'txt'] }, String(a));
  }
  for (const a of [0, -1, 65_536, 1.5, '3', null, undefined, Number.NaN]) assert.equal(ctlAskText(a), null, String(a));
  assert.deepEqual(helperReadsControl(CTL_END_TEXT), { y: 'ctl_end' });
  // The page's own control texts are the helper's to read, not the page's.
  assert.equal(parseCtl(ctlAskText(3)), null);
  assert.equal(parseCtl(CTL_END_TEXT), null);
});

test('the_page_writes_lock_pc_as_the_helper_reads_it', () => {
  // Lock PC in the ⋯ panel: the helper reads exactly the field y, so the text is that and no more.
  assert.equal(LOCK_PC_TEXT, '{"y":"lock_pc"}');
  assert.equal(Buffer.byteLength(LOCK_PC_TEXT), 15);
  assert.deepEqual(helperReadsControl(LOCK_PC_TEXT), { y: 'lock_pc' });
  assert.equal(parseCtl(LOCK_PC_TEXT), null);
});

test('the_page_reads_the_helpers_lock_pc_that_did_not_lock_and_drops_any_other_shape', () => {
  // Full access, build step 2 (the plan's reading 16): 2 s after Lock PC the helper reads the
  // lock state, and if the PC is not locked it says so once on ctl, with ok false.
  assert.deepEqual(parseCtl('{"y":"lock_pc","ok":false}'), { y: 'lock_pc', ok: false });
  assert.deepEqual(parseCtl('{"ok":false,"y":"lock_pc"}'), { y: 'lock_pc', ok: false });
  // Fields it doesn't know are allowed, as in every ctl message: a later helper may add some.
  assert.deepEqual(parseCtl('{"y":"lock_pc","ok":false,"later":1}'), { y: 'lock_pc', ok: false });
  // Any other shape is dropped, as a message the page doesn't know is. So is the page's own text.
  const dropped = [
    LOCK_PC_TEXT, '{"y":"lock_pc","ok":true}', '{"y":"lock_pc","ok":"false"}', '{"y":"lock_pc","ok":0}',
    '{"y":"lock_pc","ok":null}', '{"y":"lock_pc","ok":[]}', '{"y":"lock_pc","ok":{}}', '{"y":"lock_pc","locked":false}',
    '{"y":"LOCK_PC","ok":false}', '{"y":"lock","ok":false}', '[{"y":"lock_pc","ok":false}]', '{"y":"lock_pc","ok":false',
  ];
  for (const text of dropped) assert.equal(parseCtl(text), null, text);
});

// ---- Unlock from the phone ----
// "Change 1: Unlock" in the design of 2026-12-22, and its plan's part P1.

test('the_page_writes_lock_open_as_the_helper_reads_it', () => {
  // The message carries nothing: the key is fixed in the helper, and a field more is refused there.
  assert.equal(logic.LOCK_OPEN_TEXT, '{"y":"lock_open"}');
  assert.deepEqual(helperReadsControl(logic.LOCK_OPEN_TEXT), { y: 'lock_open' });
  assert.equal(helperReadsControl('{"y":"lock_open","key":"space"}'), null);
  assert.equal(parseCtl(logic.LOCK_OPEN_TEXT), null, 'the page\'s own text is not the page\'s to read');
});

test("hello's lock: 1 says this helper knows lock_open, last, and nothing else does", () => {
  const hello = '{"y":"hello","v":1,"w":1280,"h":720,"fps":60,"src":"desktop","hdr":false,"ver":"0.6.0","ctl":1,"away":1,"lock":1}';
  const read = parseCtl(hello);
  assert.deepEqual(read, { y: 'hello', w: 1280, h: 720, fps: 60, src: 'desktop', hdr: false, ver: '0.6.0', ctl: 1, away: 1, lock: 1 });
  assert.equal(Object.keys(read).at(-1), 'lock');
  assert.equal(parseCtl(hello.replace(',"away":1', '')).lock, 1, 'without away too');
  for (const lock of ['0', '2', 'true', '"1"', 'null', '[1]']) {
    const other = parseCtl(hello.replace('"lock":1', `"lock":${lock}`));
    assert.equal(other.y, 'hello', lock);
    assert.equal(Object.hasOwn(other, 'lock'), false, lock);
  }
  // The installed 0.5.0 sends none, and its hello reads as it did.
  assert.equal(Object.hasOwn(parseCtl(hello.replace(',"lock":1', '')), 'lock'), false);
});

test('the answer to lock_open is read by its exact fields', () => {
  for (const r of ['ctrl', 'space']) {
    assert.deepEqual(parseCtl(`{"y":"lock_open","ok":true,"r":"${r}"}`), { y: 'lock_open', ok: true, r });
  }
  for (const r of ['elevated', 'not_bonded', 'off', 'busy', 'state', 'stop_first', 'nostop', 'too_many', 'none', 'error', 'later_v2']) {
    assert.deepEqual(parseCtl(`{"y":"lock_open","ok":false,"r":"${r}"}`), { y: 'lock_open', ok: false, r });
  }
  assert.deepEqual(parseCtl('{"r":"none","ok":false,"y":"lock_open"}'), { y: 'lock_open', ok: false, r: 'none' }, 'in any order');
  const dropped = [
    '{"y":"lock_open","ok":true}', '{"y":"lock_open","ok":false}', '{"y":"lock_open","r":"none"}',
    '{"y":"lock_open","ok":true,"r":"ctrl","g":1}', '{"y":"lock_open","ok":false,"r":"none","later":1}',
    '{"y":"lock_open","ok":"true","r":"ctrl"}', '{"y":"lock_open","ok":1,"r":"ctrl"}', '{"y":"lock_open","ok":null,"r":"none"}',
    '{"y":"lock_open","ok":true,"r":"none"}', '{"y":"lock_open","ok":true,"r":"enter"}', '{"y":"lock_open","ok":true,"r":["ctrl"]}',
    '{"y":"lock_open","ok":false,"r":""}', '{"y":"lock_open","ok":false,"r":"Not A Word"}', '{"y":"lock_open","ok":false,"r":5}',
    '{"y":"lock_open","ok":false,"r":null}', '{"y":"LOCK_OPEN","ok":true,"r":"ctrl"}', '[{"y":"lock_open","ok":true,"r":"ctrl"}]',
  ];
  for (const text of dropped) assert.equal(parseCtl(text), null, text);
});

test('end_lock is read by its exact fields, and the page has no text that names it', () => {
  // "Change 2" in the same design: the tick is the PC's alone, and the helper says where it stands.
  assert.deepEqual(parseCtl('{"y":"end_lock","on":false}'), { y: 'end_lock', on: false });
  assert.deepEqual(parseCtl('{"on":true,"y":"end_lock"}'), { y: 'end_lock', on: true });
  const dropped = [
    '{"y":"end_lock"}', '{"y":"end_lock","on":0}', '{"y":"end_lock","on":"false"}', '{"y":"end_lock","on":null}',
    '{"y":"end_lock","on":[]}', '{"y":"end_lock","on":false,"by":"ask"}', '{"y":"end_lock","ok":false}',
    '{"y":"END_LOCK","on":false}', '[{"y":"end_lock","on":false}]',
  ];
  for (const text of dropped) assert.equal(parseCtl(text), null, text);
  for (const [name, value] of Object.entries(logic)) {
    if (typeof value === 'string') assert.equal(value.includes('end_lock'), false, name);
  }
});

// ---- Stage 2, build step 4: the bond ------------------------------------------
// "What changes for a pairing" and "The one-time bond" in the stage 2 design. The helper's side
// is bond.rs and channel.rs; the texts marked "the helper's own" are its tests', to the letter.
// A bond value (c, nP, nH, T, the code, a secret, a fingerprint) is compared as true or false
// and named by its place in a list, so a failed check prints none of it. That holds for the
// made-up values here too.

const {
  PAIR_WINDOW_MS, BOND_KEPT_TEXT, BOND_END_TEXT, bondAskText, bondOpenText, bondCommitment, bondTranscript, bondCode, bondShown,
  fingerprintOf, recordKind, windowOver,
} = logic;

/** True when both are bytes, and the same ones. */
const sameBytes = (a, b) => a instanceof Uint8Array && b instanceof Uint8Array && a.length === b.length && a.every((x, i) => x === b[i]);
/** 32 made-up bytes, other ones for each seed. */
const made32 = (seed) => Uint8Array.from({ length: 32 }, (_, i) => (i * 37 + seed * 101 + 11) & 0xff);
const b64url = (buf) => Buffer.from(buf).toString('base64url');
/** A channel name as bond.rs's channel_name makes one: "rws-" and 16 bytes as 22 characters. */
const channelOf = (byte) => `rws-${b64url(new Uint8Array(16).fill(byte))}`;
/** SHA-256 of the parts in a row, through Node's own hash: not the page's way to it. */
const sha256 = (...parts) => new Uint8Array(createHash('sha256').update(Buffer.concat(parts.map((part) => Buffer.from(part)))).digest());
/** Things that are not 32 bytes. */
const NOT_32 = [undefined, null, 'x'.repeat(32), Array(32).fill(1), new Uint8Array(0), new Uint8Array(31), new Uint8Array(33), new Uint16Array(32), new Uint8Array(32).buffer];

test("the bond's commitment, transcript and code match the vectors", async () => {
  const cases = vectors.bond.cases;
  assert.equal(cases.length, 7);
  for (const [i, v] of cases.entries()) {
    const name = `bond case ${i}`;
    const input = { pc: bytes(v.pc), phone: bytes(v.phone), sid: v.sid, nP: bytes(v.nP), nH: bytes(v.nH) };
    const c = await bondCommitment(input.nP);
    assert.ok(sameBytes(c, bytes(v.c)), `${name}: c is not SHA-256 of "rws-bond c1" then nP`);
    const t = await bondTranscript(input);
    assert.ok(sameBytes(t, bytes(v.t)), `${name}: T is not SHA-256 of "rws-bond t1", pc, phone, the sid's 8 bytes, nP, nH`);
    const code = bondCode(t);
    assert.ok(typeof code === 'string' && /^[0-9]{6}$/.test(code), `${name}: the code is not six digits`);
    assert.ok(code === v.code, `${name}: the code is not T's first 4 bytes, big-endian, mod 1,000,000`);
    // Shown as two groups of three, leading zeros kept.
    assert.ok(bondShown(code) === v.shown, `${name}: shown is not the vectors'`);
    assert.ok(bondShown(code) === `${code.slice(0, 3)} ${code.slice(3)}`, `${name}: shown is not two groups of three`);
    // Hashing leaves what it was given as it was.
    const kept = sameBytes(input.pc, bytes(v.pc)) && sameBytes(input.phone, bytes(v.phone)) && sameBytes(input.nP, bytes(v.nP)) && sameBytes(input.nH, bytes(v.nH));
    assert.ok(kept, `${name}: an input was changed`);
  }
  // The vectors hold what the design asks of them: a leading zero, a code under 1,000, a T from 0x80.
  assert.ok(cases.some((v) => /^0[1-9]/.test(v.code)) && cases.some((v) => v.code.startsWith('000')) && cases.some((v) => parseInt(v.t.slice(0, 2), 16) >= 0x80));

  // The same through another SHA-256, on values the vectors don't hold: 43 bytes hashed for c,
  // 147 for T, the sid as its 8 bytes.
  const ascii = (text) => Buffer.from(text, 'ascii');
  for (let seed = 1; seed <= 6; seed++) {
    const input = { pc: made32(seed), phone: made32(seed + 10), sid: hex(made32(seed + 20).subarray(0, 8)), nP: made32(seed + 30), nH: made32(seed + 40) };
    const c = sha256(ascii('rws-bond c1'), input.nP);
    const t = sha256(ascii('rws-bond t1'), input.pc, input.phone, bytes(input.sid), input.nP, input.nH);
    assert.ok(sameBytes(await bondCommitment(input.nP), c), `made-up case ${seed}: c`);
    assert.ok(sameBytes(await bondTranscript(input), t), `made-up case ${seed}: T`);
    assert.ok(bondCode(t) === String(Buffer.from(t).readUInt32BE(0) % 1_000_000).padStart(6, '0'), `made-up case ${seed}: the code`);
    // Each result is a new 32 bytes of its own.
    const [once, again] = [await bondCommitment(input.nP), await bondCommitment(input.nP)];
    assert.ok(once instanceof Uint8Array && once.length === 32 && once !== again && once.buffer !== again.buffer, `made-up case ${seed}: not its own bytes`);
    // The fingerprints have their places, and so have the two random numbers.
    assert.ok(!sameBytes(await bondTranscript({ ...input, pc: input.phone, phone: input.pc }), t), `made-up case ${seed}: the fingerprints swapped`);
    assert.ok(!sameBytes(await bondTranscript({ ...input, nP: input.nH, nH: input.nP }), t), `made-up case ${seed}: the numbers swapped`);
  }
  // The code's edges: 0 as six zeros, the largest number, and a first byte from 0x80 read as no minus.
  const tOf = (first4) => Uint8Array.from({ length: 32 }, (_, i) => (i < 4 ? first4[i] : 0xee));
  assert.ok(bondCode(tOf([0, 0, 0, 0])) === '000000');
  assert.ok(bondCode(tOf([0, 0x0f, 0x42, 0x40])) === '000000'); // 1,000,000
  assert.ok(bondCode(tOf([0, 0x0f, 0x42, 0x3f])) === '999999');
  assert.ok(bondCode(tOf([0xff, 0xff, 0xff, 0xff])) === '967295'); // 4,294,967,295
  assert.ok(bondCode(tOf([0x80, 0, 0, 0])) === '483648'); // 2,147,483,648

  // Anything that isn't the right shape gives nothing: no hash is made, and nothing is thrown.
  const good = { pc: made32(1), phone: made32(2), sid: SID, nP: made32(3), nH: made32(4) };
  assert.ok((await bondTranscript(good)) instanceof Uint8Array);
  for (const [i, bad] of NOT_32.entries()) {
    assert.equal(await bondCommitment(bad), null, `not 32 bytes, ${i}`);
    assert.equal(bondCode(bad), null, `not 32 bytes, ${i}`);
    for (const name of ['pc', 'phone', 'nP', 'nH']) assert.equal(await bondTranscript({ ...good, [name]: bad }), null, `${name} not 32 bytes, ${i}`);
  }
  const notSids = [undefined, null, '', '0123456789abcde', '0123456789abcdef0', '0123456789ABCDEF', '0123456789abcdeg', '0123456789abcdef\n', 81_985_529_216_486_895, bytes(SID)];
  for (const [i, sid] of notSids.entries()) assert.equal(await bondTranscript({ ...good, sid }), null, `not a sid, ${i}`);
  for (const nothing of [undefined, null, 5, 'x', []]) assert.equal(await bondTranscript(nothing), null);
  for (const [i, bad] of [undefined, null, '', '12345', '1234567', '12345a', ' 12345', '123 456', 123_456, ['123456']].entries()) {
    assert.equal(bondShown(bad), '', `not six digits, ${i}`);
  }
});

test("keys made from the vectors' bond secret open what its raw keys sealed", async () => {
  // The bond's keys are made from b as a pairing's are from k: deriveKeys with b in k's place.
  const { b, keys: raw } = vectors.bond.secret;
  assert.equal(bytes(b).length, 32);
  const keys = await deriveKeys(bytes(b));
  for (const way of WAYS) {
    assert.equal(keys[way].extractable, false);
    assert.deepEqual(keys[way].algorithm, { name: 'AES-GCM', length: 256 });
    const vectorKey = await importAes(raw[way]);
    assert.equal(await open(keys[way], way, await seal(vectorKey, way, 'there')), 'there');
    assert.equal(await open(vectorKey, way, await seal(keys[way], way, 'back')), 'back');
    // One way's key opens nothing of the other way.
    assert.equal(await open(keys[other(way)], way, await seal(vectorKey, way, 'there')), null);
  }
  // They are no other key set of the vectors: not key A's, not the development code's or bond's.
  for (const k of [vectors.key, vectors.dev.k, vectors.dev.bond.b]) {
    const others = await deriveKeys(bytes(k));
    for (const way of WAYS) assert.equal(await open(others[way], way, await seal(keys[way], way, 'mine')), null);
  }
});

/** A fingerprint line's value as Chrome writes one: 32 pairs of capital hex, colons between. */
const pairs = (buf) => Array.from(buf, (b) => b.toString(16).padStart(2, '0').toUpperCase()).join(':');
/** A description with these lines before the first media section and these inside it. */
const sdpWith = ({ session = [], media = [] }, end = '\r\n') =>
  [
    'v=0', 'o=- 4611731400430051336 2 IN IP4 127.0.0.1', 's=-', 't=0 0', 'a=group:BUNDLE 0', ...session,
    'm=application 9 UDP/DTLS/SCTP webrtc-datachannel', 'c=IN IP4 127.0.0.1', 'a=ice-ufrag:made', 'a=ice-pwd:madeupmadeupmadeupmadeup',
    ...media, 'a=setup:actpass', 'a=mid:0', 'a=sctp-port:5000', '',
  ].join(end);

test('fingerprintOf: every fingerprint line must be sha-256, 32 bytes and the same value', () => {
  const [one, two] = [made32(51), made32(52)];
  const line = (value, name = 'sha-256') => `a=fingerprint:${name} ${value}`;
  const reads = (sdp, why) => assert.ok(sameBytes(fingerprintOf(sdp), one), `not read: ${why}`);
  const refused = (sdp, why) => assert.equal(fingerprintOf(sdp), null, `read: ${why}`);

  // One line, where Chrome puts it (in the media section) or where the helper may (before it).
  reads(sdpWith({ media: [line(pairs(one))] }), 'one line in the media section');
  reads(sdpWith({ session: [line(pairs(one))] }), 'one line before the media section');
  // Several lines, all the same value.
  reads(sdpWith({ session: [line(pairs(one))], media: [line(pairs(one))] }), 'the same line twice');
  reads(sdpWith({ session: [line(pairs(one))], media: [line(pairs(one).toLowerCase()), line(pairs(one), 'SHA-256')] }), 'the same value three ways');
  // Small hex, the name in capitals (the helper compares the name the same way), line ends of one character.
  reads(sdpWith({ media: [line(pairs(one).toLowerCase())] }), 'small hex');
  reads(sdpWith({ media: [line(pairs(one), 'SHA-256')] }), 'the name in capitals');
  reads(sdpWith({ media: [line(pairs(one))] }, '\n'), 'line feeds only');
  reads(sdpWith({ media: [line(pairs(one))] }, '\r'), 'carriage returns only');
  reads(line(pairs(one)), 'the line alone');
  // The result is 32 bytes of its own.
  const read = fingerprintOf(sdpWith({ media: [line(pairs(one))] }));
  assert.ok(read instanceof Uint8Array && read.length === 32 && read !== fingerprintOf(sdpWith({ media: [line(pairs(one))] })));

  // No line at all.
  refused(sdpWith({}), 'no fingerprint line');
  refused('', 'an empty text');
  // Two values in one description.
  refused(sdpWith({ session: [line(pairs(one))], media: [line(pairs(two))] }), 'two values');
  refused(sdpWith({ media: [line(pairs(one)), line(pairs(one)), line(pairs(two))] }), 'a third line with another value');
  // Another hash, alone or beside a good line: every line must be SHA-256.
  const sha1 = pairs(one.subarray(0, 20));
  const sha512 = pairs([...one, ...two]);
  refused(sdpWith({ media: [line(sha1, 'sha-1')] }), 'sha-1');
  refused(sdpWith({ media: [line(pairs(one), 'sha-1')] }), 'sha-1 with 32 bytes');
  refused(sdpWith({ media: [line(sha512, 'sha-512')] }), 'sha-512');
  refused(sdpWith({ media: [line(pairs(one), 'sha-384')] }), 'sha-384 with 32 bytes');
  refused(sdpWith({ media: [line(pairs(one)), line(sha1, 'sha-1')] }), 'a sha-1 line beside a good one');
  refused(sdpWith({ session: [line(sha512, 'sha-512')], media: [line(pairs(one))] }), 'a sha-512 line before a good one');
  // Not 32 bytes.
  refused(sdpWith({ media: [line(pairs(one.subarray(0, 31)))] }), '31 bytes');
  refused(sdpWith({ media: [line(`${pairs(one)}:00`)] }), '33 bytes');
  refused(sdpWith({ media: [line(sha512)] }), '64 bytes named sha-256');
  refused(sdpWith({ media: [line('')] }), 'no value');
  // Not the line's form. Each is refused alone, and it also spoils a good line beside it: a line
  // that starts like a fingerprint's is never passed over.
  const value = pairs(one);
  const odd = [
    ['no colons', line(value.replaceAll(':', ''))],
    ['spaces for colons', line(value.replaceAll(':', ' '))],
    ['a colon too many', line(value.replace(':', '::'))],
    ['a colon at the end', line(`${value}:`)],
    ['a letter that is no hex', line(`G${value.slice(1)}`)],
    ['one digit for a pair', line(value.slice(1))],
    ['a space at the end', `${line(value)} `],
    ['two spaces after the name', `a=fingerprint:sha-256  ${value}`],
    ['no space after the name', `a=fingerprint:sha-256${value}`],
    ['a tab after the name', `a=fingerprint:sha-256\t${value}`],
    ['no name', `a=fingerprint:${value}`],
    ['no colon after the word', `a=fingerprint sha-256 ${value}`],
    ['a space before the line', ` ${line(value)}`],
    ['the word in capitals', `a=FINGERPRINT:sha-256 ${value}`],
    ['the line type in capitals', `A=fingerprint:sha-256 ${value}`],
    ['a longer word', `a=fingerprints:sha-256 ${value}`],
    ['more after the value', `${line(value)} ${value}`],
  ];
  for (const [why, text] of odd) {
    refused(sdpWith({ media: [text] }), why);
    refused(sdpWith({ session: [line(value)], media: [text] }), `${why}, beside a good line`);
    refused(sdpWith({ media: [text, line(value)] }), `${why}, before a good line`);
  }
  // A line of another kind that only holds the words is no fingerprint line.
  reads(sdpWith({ session: ['a=msid-semantic: a=fingerprint:sha-256'], media: [line(value)] }), 'the words inside another line');
  // Not a text.
  for (const [i, bad] of [undefined, null, 5, {}, [line(value)], { sdp: line(value) }, new TextEncoder().encode(line(value))].entries()) {
    assert.equal(fingerprintOf(bad), null, `not a text, ${i}`);
  }
});

// The helper's own bond messages (channel.rs, the_bonds_messages_from_the_helper_are_the_designs).
const NONCE_BYTES = new Uint8Array(32).fill(0xff);
const BOND_NONCE = `{"y":"bond_nonce","n":"${b64url(NONCE_BYTES)}"}`;
const BOND_SHOW = '{"y":"bond_show","s":120}';
const KEY_BYTES = new Uint8Array(32).fill(7);
const BOND_KEY = `{"y":"bond_key","k":"${b64url(KEY_BYTES)}","u":"${channelOf(1)}","d":"${channelOf(2)}"}`;
const BOND_NO = '{"y":"bond_no","r":"busy"}';
const BOND_NO_WORDS = ['window', 'bonded', 'tries', 'locked', 'busy', 'bad', 'timeout', 'mismatch', 'nohide', 'error'];

test('parseCtl reads bond_nonce, bond_show, bond_key and bond_no, and state / unbonded', () => {
  // The helper's own texts have the design's sizes: 68, 25 and 132 bytes.
  assert.deepEqual([BOND_NONCE, BOND_SHOW, BOND_KEY].map((text) => Buffer.byteLength(text)), [68, 25, 132]);

  // bond_nonce: nH as its 32 bytes.
  const nonce = parseCtl(BOND_NONCE);
  assert.ok(nonce !== null && nonce.y === 'bond_nonce' && sameBytes(nonce.n, NONCE_BYTES), 'bond_nonce is not read');
  assert.equal(Object.keys(nonce).join(' '), 'y n');
  // bond_show: the code window is up for s seconds, a whole number from 1 to 600.
  assert.deepEqual(parseCtl(BOND_SHOW), { y: 'bond_show', s: 120 });
  for (const s of [1, 2, 60, 599, 600]) assert.deepEqual(parseCtl(`{"y":"bond_show","s":${s}}`), { y: 'bond_show', s });
  // bond_key: b as its 32 bytes, and the two new channel names.
  const key = parseCtl(BOND_KEY);
  assert.ok(key !== null && key.y === 'bond_key' && sameBytes(key.k, KEY_BYTES), 'bond_key is not read');
  assert.equal(key.u, channelOf(1));
  assert.equal(key.d, channelOf(2));
  assert.equal(Object.keys(key).join(' '), 'y k u d');
  // The helper's two channel-name examples (bond.rs, a_new_channel_name_is_of_stage_1s_form).
  const edge = parseCtl(changed(BOND_KEY, { u: 'rws-_____________________w', d: 'rws-AAAAAAAAAAAAAAAAAAAAAA' }));
  assert.ok(edge !== null && edge.u === 'rws-_____________________w' && edge.d === 'rws-AAAAAAAAAAAAAAAAAAAAAA');
  // Each read gives bytes of its own, so wiping one copy wipes no other.
  const again = parseCtl(BOND_KEY);
  key.k.fill(0);
  assert.ok(sameBytes(again.k, KEY_BYTES) && key.k !== again.k, 'two reads share their bytes');
  // bond_no: each of the helper's ten words, and a word a later helper may have.
  for (const r of [...BOND_NO_WORDS, 'later_v2']) assert.deepEqual(parseCtl(`{"y":"bond_no","r":"${r}"}`), { y: 'bond_no', r });
  assert.equal(BOND_NO_WORDS.length, 10);
  // state / unbonded, the helper's own, and bye / expired.
  assert.deepEqual(parseCtl('{"y":"state","s":"unbonded"}'), { y: 'state', s: 'unbonded' });
  assert.deepEqual(parseCtl('{"y":"bye","r":"expired"}'), { y: 'bye', r: 'expired' });

  // Fields the page doesn't know are let through and left out, as in every ctl message.
  const more = { x: 1, later: { deep: [1, 2] }, note: 'text', nothing: null };
  assert.ok(sameBytes(parseCtl(changed(BOND_NONCE, more)).n, NONCE_BYTES));
  assert.equal(Object.keys(parseCtl(changed(BOND_NONCE, more))).join(' '), 'y n');
  assert.deepEqual(parseCtl(changed(BOND_SHOW, more)), { y: 'bond_show', s: 120 });
  assert.equal(Object.keys(parseCtl(changed(BOND_KEY, more))).join(' '), 'y k u d');
  assert.deepEqual(parseCtl(changed('{"y":"bond_no","r":"busy"}', more)), { y: 'bond_no', r: 'busy' });

  // A missing, wrong or out-of-range field: not read.
  const refused = (text, over, why) => assert.equal(parseCtl(changed(text, over)), null, why);
  const field = (text, name, wrong) => {
    refused(text, { [name]: undefined }, `${name} left out`);
    for (const [i, value] of wrong.entries()) refused(text, { [name]: value }, `${name} wrong, ${i}`);
  };
  field(BOND_SHOW, 's', [0, -1, 601, 1.5, 120.5, '120', null, true, [120], {}, 2 ** 32, 2 ** 53]);
  field(BOND_NO, 'r', ['', 'Busy', 'not bonded', '<b>', 'busy\n', 'x'.repeat(33), 5, null, true, ['busy']]);
  // bond_key's two names: two different ones of stage 1's form, "rws-" and 22 characters.
  const names = ['', 'rws-', 'rws-a', channelOf(1).slice(0, -1), `${channelOf(1)}A`, `RWS-${channelOf(1).slice(4)}`, `rws_${channelOf(1).slice(4)}`,
    `${channelOf(1).slice(0, -1)}.`, `${channelOf(1).slice(0, -1)}/`, `${channelOf(1).slice(0, -1)} `, `${channelOf(1)}\n`, 5, null, true, [channelOf(1)]];
  field(BOND_KEY, 'u', names);
  field(BOND_KEY, 'd', names);
  refused(BOND_KEY, { u: channelOf(1), d: channelOf(1) }, 'the two names the same');
  refused(BOND_KEY, { u: channelOf(2) }, 'u the same as d');
  // The helper's own refused example (channel.rs): names too short.
  refused(BOND_KEY, { u: 'rws-a', d: 'rws-b' }, 'the names too short');
  // n and k left out. What they may hold is the next test's.
  refused(BOND_NONCE, { n: undefined }, 'n left out');
  refused(BOND_KEY, { k: undefined }, 'k left out');
  // A bond message is not another one: each has its own fields.
  refused(BOND_NONCE, { y: 'bond_key' }, 'a nonce named a key');
  refused(BOND_KEY, { y: 'bond_nonce' }, 'a key named a nonce');
  refused(BOND_SHOW, { y: 'bond_no' }, 'a show named a no');
  for (const y of ['bond', 'bond_', 'bond_yes', 'bond_made', 'BOND_SHOW', 'bond_show ']) refused(BOND_SHOW, { y }, y);
});

test('a bond value that is not 43 base64url characters for 32 bytes is refused', () => {
  const good = b64url(made32(3));
  assert.equal(good.length, 43);
  /** What parseCtl reads the value as, in bond_nonce's n and in bond_key's k. */
  const asN = (value) => parseCtl(changed(BOND_NONCE, { n: value }));
  const asK = (value) => parseCtl(changed(BOND_KEY, { k: value }));
  // The good one is read, as its 32 bytes.
  assert.ok(sameBytes(asN(good)?.n, made32(3)), 'a good n is not read');
  assert.ok(sameBytes(asK(good)?.k, made32(3)), 'a good k is not read');
  // All zeros and all ones, the edges of the alphabet.
  for (const fill of [0, 0xff]) {
    const edge = new Uint8Array(32).fill(fill);
    assert.ok(sameBytes(asN(b64url(edge))?.n, edge) && sameBytes(asK(b64url(edge))?.k, edge), `the edge value ${fill} is not read`);
  }

  const wrong = [
    // bond.rs's own five (values_that_arent_32_bytes_of_base64url_are_refused_before_anything_is_hashed).
    ['empty', ''],
    ['42 characters', good.slice(0, 42)],
    ['padded', `${good}=`],
    ['a + of standard base64', `+${good.slice(1)}`],
    ['33 bytes', b64url(new Uint8Array(33).fill(0x3c))],
    // And more of the kind.
    ['31 bytes', b64url(new Uint8Array(31).fill(0x3c))],
    ['44 characters', `${good.slice(0, 42)}AA`],
    ['64 bytes', b64url(new Uint8Array(64).fill(0x3c))],
    ['a / of standard base64', `/${good.slice(1)}`],
    ['standard base64 with its padding', Buffer.from(made32(3)).toString('base64')],
    ['hex', hex(made32(3))],
    ['a space first', ` ${good.slice(1)}`],
    ['a space in the middle', `${good.slice(0, 20)} ${good.slice(21)}`],
    ['a space after', `${good} `],
    ['a line end after', `${good}\n`],
    ['a line end for the last character', `${good.slice(0, 42)}\n`],
    ['a dot', `${good.slice(0, 20)}.${good.slice(21)}`],
    ['a letter outside ASCII', `\u{e9}${good.slice(1)}`],
    ['a wide character that counts as two', `\u{1f511}${good.slice(2)}`],
    ['a number', 5],
    ['null', null],
    ['true', true],
    ['a list of one', [good]],
    ['the bytes as a list', Array.from(made32(3))],
    ['an object', { n: good }],
  ];
  for (const [why, value] of wrong) {
    assert.equal(asN(value), null, `n: ${why}`);
    assert.equal(asK(value), null, `k: ${why}`);
  }

  // 43 characters hold 258 bits, two more than 32 bytes. Only the one form that writes back is
  // taken, as bond.rs's read32: the last character's two spare bits must be 0. 16 of 64 are.
  const ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_';
  let taken = 0;
  for (const [i, last] of Array.from(ALPHABET).entries()) {
    const text = good.slice(0, 42) + last;
    const writesBack = Buffer.from(text, 'base64url').toString('base64url') === text;
    assert.equal(asN(text) !== null, writesBack, `n: last character ${i}`);
    assert.equal(asK(text) !== null, writesBack, `k: last character ${i}`);
    if (writesBack) {
      taken += 1;
      assert.ok(sameBytes(asN(text).n, new Uint8Array(Buffer.from(text, 'base64url'))), `n: last character ${i} reads as other bytes`);
    }
  }
  assert.equal(taken, 16);
});

/**
 * channel.rs's parse_phone for the page's bond messages, rule for rule: at most 1 KB, one JSON
 * object, exactly the kind's fields, c and n any text. bond.rs's read32 then reads the text as
 * 32 bytes: exactly 43 base64url characters, in the one form that writes back.
 */
function helperReadsBond(text) {
  if (Buffer.byteLength(text) > 1024) return null;
  let m;
  try {
    m = JSON.parse(text);
  } catch {
    return null;
  }
  if (m === null || typeof m !== 'object' || Array.isArray(m)) return null;
  const exactly = (names) => Object.keys(m).length === names.length && names.every((name) => Object.hasOwn(m, name));
  switch (m.y) {
    case 'bond_ask':
      return exactly(['y', 'c']) && typeof m.c === 'string' ? { y: 'bond_ask', c: m.c } : null;
    case 'bond_open':
      return exactly(['y', 'n']) && typeof m.n === 'string' ? { y: 'bond_open', n: m.n } : null;
    case 'bond_kept':
    case 'bond_end':
      return exactly(['y']) ? { y: m.y } : null;
    default:
      return null;
  }
}
function helperRead32(text) {
  if (text.length !== 43 || !/^[A-Za-z0-9_-]*$/.test(text)) return null;
  const value = Buffer.from(text, 'base64url');
  return value.length === 32 && value.toString('base64url') === text ? new Uint8Array(value) : null;
}

test("the page's four bond texts are the helper's, byte for byte", () => {
  // First the reader in this test, on what the helper's own test accepts and refuses
  // (channel.rs, the_bonds_messages_from_the_page_need_exact_fields).
  const value = b64url(new Uint8Array(32).fill(0x3c));
  const ask = `{"y":"bond_ask","c":"${value}"}`;
  const openText = `{"y":"bond_open","n":"${value}"}`;
  assert.ok(helperReadsBond(ask)?.c === value && helperReadsBond(`{"n":"${value}","y":"bond_open"}`)?.n === value);
  assert.deepEqual(helperReadsBond('{"y":"bond_kept"}'), { y: 'bond_kept' });
  assert.deepEqual(helperReadsBond('{"y":"bond_end"}'), { y: 'bond_end' });
  assert.deepEqual(helperReadsBond('{"y":"bond_ask","c":"short"}'), { y: 'bond_ask', c: 'short' });
  assert.deepEqual(helperReadsBond('{"y":"bond_open","n":""}'), { y: 'bond_open', n: '' });
  const helperRefuses = [
    '{"y":"bond_ask"}', `{"y":"bond_ask","c":"${value}","n":"${value}"}`, `{"y":"bond_ask","n":"${value}"}`, '{"y":"bond_ask","c":5}',
    '{"y":"bond_ask","c":null}', '{"y":"bond_ask","c":["a"]}', '{"y":"bond_open"}', `{"y":"bond_open","c":"${value}"}`, '{"y":"bond_open","n":1}',
    '{"y":"bond_kept","ok":true}', '{"y":"bond_end","r":"cancel"}', `{"y":"bond_nonce","n":"${value}"}`, '{"y":"bond_show","s":120}',
    '{"y":"bond_no","r":"busy"}', `{"y":"bond_key","k":"${value}","u":"rws-a","d":"rws-b"}`, `{"y":"bond_ask","c":"${'A'.repeat(1100)}"}`,
  ];
  for (const [i, text] of helperRefuses.entries()) assert.equal(helperReadsBond(text), null, `the helper's refused text ${i}`);
  assert.ok(sameBytes(helperRead32(value), new Uint8Array(32).fill(0x3c)));
  for (const bad of ['', value.slice(0, 42), `${value}=`, `+${value.slice(1)}`, b64url(new Uint8Array(33).fill(0x3c)), `${value.slice(0, 42)}9`]) {
    assert.equal(helperRead32(bad), null);
  }

  // Character for character the design's texts: 66, 67, 17 and 16 bytes.
  const filled = new Uint8Array(32).fill(0x3c);
  assert.ok(bondAskText(filled) === ask, "bond_ask is not the helper's text");
  assert.ok(bondOpenText(filled) === openText, "bond_open is not the helper's text");
  assert.equal(BOND_KEPT_TEXT, '{"y":"bond_kept"}');
  assert.equal(BOND_END_TEXT, '{"y":"bond_end"}');
  assert.deepEqual([bondAskText(filled), bondOpenText(filled), BOND_KEPT_TEXT, BOND_END_TEXT].map((text) => Buffer.byteLength(text)), [66, 67, 17, 16]);

  // Read as the helper reads them: exactly the fields, and the value back as the same 32 bytes.
  assert.deepEqual(helperReadsBond(BOND_KEPT_TEXT), { y: 'bond_kept' });
  assert.deepEqual(helperReadsBond(BOND_END_TEXT), { y: 'bond_end' });
  const values = [new Uint8Array(32), new Uint8Array(32).fill(0xff), ...Array.from({ length: 40 }, (_, seed) => made32(seed))];
  for (const [i, bytes32] of values.entries()) {
    const [asked, opened] = [bondAskText(bytes32), bondOpenText(bytes32)];
    assert.ok(/^\{"y":"bond_ask","c":"[A-Za-z0-9_-]{43}"\}$/.test(asked) && Buffer.byteLength(asked) === 66, `value ${i}: bond_ask's form`);
    assert.ok(/^\{"y":"bond_open","n":"[A-Za-z0-9_-]{43}"\}$/.test(opened) && Buffer.byteLength(opened) === 67, `value ${i}: bond_open's form`);
    assert.ok(sameBytes(helperRead32(helperReadsBond(asked)?.c ?? ''), bytes32), `value ${i}: the helper reads another c`);
    assert.ok(sameBytes(helperRead32(helperReadsBond(opened)?.n ?? ''), bytes32), `value ${i}: the helper reads another nP`);
  }
  // A Node buffer is bytes too.
  assert.ok(bondAskText(Buffer.from(filled)) === ask);

  // Nothing but 32 bytes is written: the helper would answer anything else with bond_no / bad.
  for (const [i, bad] of NOT_32.entries()) {
    assert.equal(bondAskText(bad), null, `bond_ask, not 32 bytes, ${i}`);
    assert.equal(bondOpenText(bad), null, `bond_open, not 32 bytes, ${i}`);
  }
  // The page's own bond texts are the helper's to read, not the page's.
  for (const text of [ask, openText, BOND_KEPT_TEXT, BOND_END_TEXT]) assert.equal(parseCtl(text), null);
});

test('recordKind tells an old, an unbonded and a bonded record apart, and nothing else is a record', () => {
  // The kind is told by the record's exact field names. What the fields hold is the driver's to
  // check (two keys the page can't read out, two channel names), so made-up values stand in here.
  const [up, down] = [{ made: 'up' }, { made: 'down' }];
  const old = { up, down, u: channelOf(1), d: channelOf(2) };
  const scanned = Date.UTC(2026, 11, 18, 12, 0, 0);
  assert.equal(recordKind(old), 'old'); // Stage 1's record.
  assert.equal(recordKind({ ...old, scanned }), 'needed'); // Scanned, not bonded yet.
  assert.equal(recordKind({ ...old, bonded: true }), 'done');
  // Any order of the fields.
  assert.equal(recordKind({ d: channelOf(2), u: channelOf(1), down, up }), 'old');
  assert.equal(recordKind({ scanned, d: channelOf(2), u: channelOf(1), down, up }), 'needed');
  assert.equal(recordKind({ bonded: true, d: channelOf(2), u: channelOf(1), down, up }), 'done');
  // An unbonded record whose scan time is no time is still an unbonded one: its window is over
  // (the next test), so it is deleted, and never used.
  for (const odd of [undefined, null, 'yesterday', Number.NaN, -1, scanned + 86_400_000]) {
    assert.equal(recordKind({ ...old, scanned: odd }), 'needed', String(odd));
    assert.equal(windowOver(odd, scanned), true, String(odd));
  }

  // bonded must be true itself.
  for (const bonded of [false, 1, 'true', null, undefined, [true], {}]) assert.equal(recordKind({ ...old, bonded }), null, String(bonded));
  // Never both, and no field more.
  assert.equal(recordKind({ ...old, scanned, bonded: true }), null);
  assert.equal(recordKind({ ...old, bonded: true, scanned: undefined }), null);
  assert.equal(recordKind({ ...old, k: 'x' }), null);
  assert.equal(recordKind({ ...old, scanned, b: 'x' }), null);
  assert.equal(recordKind({ ...old, bonded: true, b: 'x' }), null);
  assert.equal(recordKind({ ...old, bond: 'done' }), null);
  // A field missing, in each kind.
  for (const name of ['up', 'down', 'u', 'd']) {
    const { [name]: _gone, ...rest } = old;
    assert.equal(recordKind(rest), null, name);
    assert.equal(recordKind({ ...rest, scanned }), null, name);
    assert.equal(recordKind({ ...rest, bonded: true }), null, name);
    // Another field in its place doesn't make up for it.
    assert.equal(recordKind({ ...rest, other: 1 }), null, name);
  }
  // Not a record at all.
  for (const nothing of [undefined, null, 0, 5, '', 'pairing', true, [], [up, down, 'u', 'd'], {}, { scanned }, { bonded: true }]) {
    assert.equal(recordKind(nothing), null, JSON.stringify(nothing) ?? String(nothing));
  }
});

test("the page's 10 minutes", () => {
  assert.equal(PAIR_WINDOW_MS, 600_000);
  const scanned = Date.UTC(2026, 11, 18, 12, 0, 0);
  // Inside the window: from the scan up to, and not at, 10 minutes after it. The helper's own
  // window ends the same way: nothing is left of it at 600 s.
  for (const after of [0, 1, 1000, 60_000, 599_000, 599_999]) assert.equal(windowOver(scanned, scanned + after), false, String(after));
  for (const after of [600_000, 600_001, 601_000, 3_600_000, 86_400_000, 365 * 86_400_000]) assert.equal(windowOver(scanned, scanned + after), true, String(after));
  // A scan time ahead of the phone's clock can't be judged: over.
  for (const ahead of [1, 1000, 600_000, 86_400_000]) assert.equal(windowOver(scanned + ahead, scanned), true, String(ahead));
  // A scan time that is no whole number of ms: over.
  for (const odd of [undefined, null, '', String(scanned), Number.NaN, Infinity, -Infinity, scanned + 0.5, true, [scanned], {}, new Date(scanned), 2 ** 53]) {
    assert.equal(windowOver(odd, scanned), true, String(odd));
  }
  // And so is a clock that gives none.
  for (const odd of [undefined, null, String(scanned), Number.NaN, Infinity, scanned + 0.5, 2 ** 53]) {
    assert.equal(windowOver(scanned, odd), true, String(odd));
    assert.equal(windowOver(odd, odd), true, String(odd));
  }
  assert.equal(windowOver(), true);
});

// ---- Stage 3, build step 1: form 2, the one try, hello's away and the path ----

test('start text with the form: form 1 is exactly today, form 2 adds v 2 last', () => {
  assert.equal(startText(SID, T), `{"y":"start","sid":"${SID}","t":${T}}`);
  assert.equal(startText(SID, T, 1), `{"y":"start","sid":"${SID}","t":${T}}`);
  assert.equal(startText(SID, T, 2), `{"y":"start","sid":"${SID}","t":${T},"v":2}`);
});

test('parse down takes both offers and nothing else', () => {
  const offer = { y: 'offer', sid: SID, t: T, sdp: 'v=0\r\n' };
  const text = (o) => JSON.stringify(o);
  assert.deepEqual(parseDown(text(offer)), offer);
  assert.deepEqual(parseDown(text({ ...offer, away: true })), { ...offer, away: true });
  assert.deepEqual(parseDown(text({ ...offer, away: false })), { ...offer, away: false });
  assert.deepEqual(parseDown(`{"away":false,"sdp":"x","t":5,"sid":"${SID}","y":"offer"}`), { y: 'offer', sid: SID, t: 5, sdp: 'x', away: false });
  // away is true or false only; the no has no form 2.
  for (const away of [1, 0, 'true', null, [], {}]) assert.equal(parseDown(text({ ...offer, away })), null, String(away));
  assert.equal(parseDown(text({ y: 'no', sid: SID, t: T, r: 'error', away: false })), null);
  // The design's relay field is not this way's: form 2 here has no relay.
  assert.equal(parseDown(text({ ...offer, away: false, relay: [] })), null);
});

test('an offer with away and a sixth field is dropped', () => {
  const offer = { y: 'offer', sid: SID, t: T, sdp: 'v=0', away: true };
  for (const extra of [{ x: 1 }, { relay: [] }, { v: 2 }, { r: 'error' }, { kind: 'direct' }]) {
    assert.equal(parseDown(JSON.stringify({ ...offer, ...extra })), null, JSON.stringify(extra));
  }
  // Form 2's own checks still hold.
  assert.equal(parseDown(JSON.stringify({ ...offer, sid: SID.toUpperCase() })), null);
  assert.equal(parseDown(JSON.stringify({ ...offer, t: 1.5 })), null);
  assert.equal(parseDown(JSON.stringify({ ...offer, sdp: 5 })), null);
});

test('a form 2 offer is taken only after a form 2 start', () => {
  const nowS = T;
  const offer = { y: 'offer', sid: SID, t: T, sdp: 'v=0' };
  assert.equal(acceptReply(offer, { nowS, sid: SID, waiting: true }), true);
  assert.equal(acceptReply(offer, { nowS, sid: SID, waiting: true, form2: true }), true, 'the fall back is answered in form 1');
  assert.equal(acceptReply({ ...offer, away: false }, { nowS, sid: SID, waiting: true, form2: true }), true);
  assert.equal(acceptReply({ ...offer, away: true }, { nowS, sid: SID, waiting: true }), false, 'no form 2 start went');
  assert.equal(acceptReply({ ...offer, away: true }, { nowS, sid: SID, waiting: false, form2: true }), false);
  assert.equal(acceptReply({ ...offer, away: true }, { nowS, sid: 'fedcba9876543210', waiting: true, form2: true }), false);
});

test('an unbonded record always sends form 1; a bonded one tries form 2 once, or keeps to what it knows', () => {
  const { startForm } = logic;
  for (const kind of ['needed', 'old', null, undefined, 'fresh']) {
    for (const known of [null, 'yes', 'old']) assert.deepEqual(startForm({ kind, known }), { form: 1, fallBack: false }, `${kind} ${known}`);
  }
  assert.deepEqual(startForm({ kind: 'done' }), { form: 2, fallBack: true });
  assert.deepEqual(startForm({ kind: 'done', known: null }), { form: 2, fallBack: true });
  assert.deepEqual(startForm({ kind: 'done', known: 'yes' }), { form: 2, fallBack: false });
  assert.deepEqual(startForm({ kind: 'done', known: 'old' }), { form: 1, fallBack: false });
  // ?dev&oldform: the page as before stage 3.
  for (const known of [null, 'yes', 'old']) assert.deepEqual(startForm({ kind: 'done', known, oldForm: true }), { form: 1, fallBack: false });
  assert.deepEqual(startForm(), { form: 1, fallBack: false });
});

test('a start under yes that had no reply puts the next starts of the visit back on the fall back', () => {
  const { startForm, missedUnderYes } = logic;
  // The review's finding 2: a helper gone back to one that drops form 2 unread must still be reached.
  assert.deepEqual(startForm({ kind: 'done', known: 'yes', missed: true }), { form: 2, fallBack: true });
  assert.deepEqual(startForm({ kind: 'done', known: 'yes', missed: false }), { form: 2, fallBack: false });
  assert.deepEqual(startForm({ kind: 'done', known: null, missed: true }), { form: 2, fallBack: true });
  // It never makes a start form 2 that was form 1.
  assert.deepEqual(startForm({ kind: 'done', known: 'old', missed: true }), { form: 1, fallBack: false });
  assert.deepEqual(startForm({ kind: 'done', known: 'yes', oldForm: true, missed: true }), { form: 1, fallBack: false });
  for (const kind of ['needed', 'old', null]) assert.deepEqual(startForm({ kind, known: 'yes', missed: true }), { form: 1, fallBack: false });
  // Only a form 2 start with no fall back, ended by the reply's wait, is a miss under yes.
  assert.equal(missedUnderYes({ form: 2, fallBack: false, why: 'reply' }), true);
  assert.equal(missedUnderYes({ form: 2, fallBack: true, why: 'reply' }), false, 'the fall back went already');
  assert.equal(missedUnderYes({ form: 1, fallBack: false, why: 'reply' }), false);
  for (const why of ['stream', 'publish', 'link', 'first', 'silence', 'unpaired', undefined]) {
    assert.equal(missedUnderYes({ form: 2, fallBack: false, why }), false, why);
  }
  assert.equal(missedUnderYes(undefined), false, 'no start went');
  assert.equal(missedUnderYes(null), false);
});

test('only yes is kept with the record: a bonded record with away 1 is still done', () => {
  const { recordKind, knownOf } = logic;
  const base = { up: {}, down: {}, u: 'rws-a', d: 'rws-b' };
  assert.equal(recordKind({ ...base, bonded: true, away: 1 }), 'done');
  assert.equal(knownOf({ ...base, bonded: true, away: 1 }), 'yes');
  assert.equal(knownOf({ ...base, bonded: true }), null);
  for (const away of [0, 2, true, '1', null, 'old']) assert.equal(recordKind({ ...base, bonded: true, away }), null, String(away));
  // Only a bonded record holds it.
  assert.equal(recordKind({ ...base, away: 1 }), null);
  assert.equal(recordKind({ ...base, scanned: 1, away: 1 }), null);
  assert.equal(knownOf({ ...base, away: 1 }), null);
  assert.equal(knownOf(null), null);
});

test('the fall back costs one message of the days count', () => {
  const { mayFallBack } = logic;
  const day = utcDay(T * 1000);
  const wall = T * 1000;
  // A start and its answer, then the fall back: three messages.
  let counts = countsFor(null, day);
  assert.equal(mayStart(counts, wall), 'ok');
  counts = afterSend(counts);
  assert.equal(mayFallBack(counts, wall), 'ok');
  counts = afterSend(counts);
  counts = afterSend(counts);
  assert.equal(counts.sent, 3);
  // It goes only while the answer can still go after it.
  assert.equal(mayFallBack({ day, sent: SCREEN_CAP - 2, stop: 0 }, wall), 'ok');
  assert.equal(mayFallBack({ day, sent: SCREEN_CAP - 1, stop: 0 }, wall), 'cap');
  assert.equal(mayFallBack({ day, sent: 0, stop: wall + 1 }, wall), 'daily');
});

test("hello's away: 1 says this helper reads form 2, last, and nothing else does", () => {
  const hello = '{"y":"hello","v":1,"w":1280,"h":720,"fps":60,"src":"desktop","hdr":false,"ver":"0.4.0","ctl":1,"away":1}';
  const read = parseCtl(hello);
  assert.deepEqual(read, { y: 'hello', w: 1280, h: 720, fps: 60, src: 'desktop', hdr: false, ver: '0.4.0', ctl: 1, away: 1 });
  assert.deepEqual(Object.keys(read).at(-1), 'away');
  assert.equal(parseCtl(hello.replace(',"ctl":1', '')).away, 1, 'without ctl too');
  for (const away of ['0', '2', 'true', '"1"', 'null', '[1]']) {
    const other = parseCtl(hello.replace('"away":1', `"away":${away}`));
    assert.equal(other.y, 'hello', away);
    assert.equal(Object.hasOwn(other, 'away'), false, away);
  }
  assert.equal(Object.hasOwn(parseCtl(hello.replace(',"away":1', '')), 'away'), false);
});

test('path is read as home or direct only', () => {
  assert.deepEqual(parseCtl('{"y":"path","k":"home"}'), { y: 'path', k: 'home' });
  assert.deepEqual(parseCtl('{"y":"path","k":"direct"}'), { y: 'path', k: 'direct' });
  assert.deepEqual(parseCtl('{"y":"path","k":"direct","x":1}'), { y: 'path', k: 'direct' }, 'a field it does not know is allowed on ctl');
});

test('a path word the page does not know is dropped by the reader', () => {
  for (const k of ['relay', 'Home', 'DIRECT', '', 'away', 'home ', 1, null, true, ['home']]) {
    assert.equal(parseCtl(JSON.stringify({ y: 'path', k })), null, JSON.stringify(k));
  }
  assert.equal(parseCtl('{"y":"path"}'), null);
});

test("the stand-in's modes and their address", () => {
  const { OUTSIDE_MODES, outsideModeAddress } = logic;
  assert.deepEqual([...OUTSIDE_MODES], ['right', 'number', 'address', 'slow', 'status']);
  for (const word of OUTSIDE_MODES) assert.equal(outsideModeAddress(word), `/dev-outside/mode/${word}`);
  for (const word of ['', 'Right', '../x', 'right/x', 'ok', null, undefined, 1]) assert.equal(outsideModeAddress(word), null, String(word));
});

// ---- Stage 3, build step 2: the new messages on ctl, by "The wire: new on ctl" ----
// Every value here is made up for the tests: no code, no pass of a real PC.

/** A made-up pass: 22 letters of base64url, as the helper writes 16 random bytes. */
const PASS = 'AbCdEfGhIjKlMnOpQr-_0w';

test('the wire: each new helper message is read by its exact fields', () => {
  assert.deepEqual(parseCtl('{"y":"state","s":"code"}'), { y: 'state', s: 'code' });
  assert.deepEqual(parseCtl('{"y":"code","ok":false}'), { y: 'code', ok: false });
  assert.deepEqual(
    parseCtl('{"y":"code","ok":true,"wrong":3,"at":1766300000,"s":754,"ctl":true}'),
    { y: 'code', ok: true, wrong: 3, at: 1766300000, s: 754, ctl: true },
  );
  assert.deepEqual(parseCtl('{"y":"code","ok":true,"wrong":0,"at":0,"s":0,"ctl":false}'), {
    y: 'code', ok: true, wrong: 0, at: 0, s: 0, ctl: false,
  }, 'at 0: no away session before');
  assert.deepEqual(parseCtl(JSON.stringify({ y: 'pass', p: PASS })), { y: 'pass', p: PASS });
  for (const m of ['saver', 'normal', 'full']) assert.deepEqual(parseCtl(JSON.stringify({ y: 'mode', m })), { y: 'mode', m });
  assert.deepEqual(parseCtl('{"y":"data","mb":12.5}'), { y: 'data', mb: 12.5 });
  assert.deepEqual(parseCtl('{"y":"data","mb":0}'), { y: 'data', mb: 0 });
  for (const r of ['away_off', 'idle']) assert.deepEqual(parseCtl(JSON.stringify({ y: 'bye', r })), { y: 'bye', r });
});

test('a_message_with_a_field_too_many_is_dropped', () => {
  for (const text of [
    '{"y":"state","s":"code","d":"lock"}',
    '{"y":"code","ok":false,"wrong":1}',
    '{"y":"code","ok":false,"left":9}',
    '{"y":"code","ok":true,"wrong":3,"at":1,"s":2,"ctl":true,"left":7}',
    JSON.stringify({ y: 'pass', p: PASS, t: 1 }),
    '{"y":"mode","m":"saver","cap":2}',
    '{"y":"data","mb":1,"s":1}',
  ]) assert.equal(parseCtl(text), null, text);
  // And one too few.
  for (const text of [
    '{"y":"state"}', '{"y":"code"}', '{"y":"code","ok":true}', '{"y":"code","ok":true,"wrong":3,"at":1,"s":2}',
    '{"y":"pass"}', '{"y":"mode"}', '{"y":"data"}',
  ]) assert.equal(parseCtl(text), null, text);
});

test('the new messages hold only what the wire says', () => {
  const bad = [
    // ok is a true or false, and nothing else
    '{"y":"code","ok":1}', '{"y":"code","ok":"false"}', '{"y":"code","ok":null}',
    // the counts and the times are whole numbers from 0, ctl a true or false
    '{"y":"code","ok":true,"wrong":-1,"at":0,"s":0,"ctl":false}',
    '{"y":"code","ok":true,"wrong":1.5,"at":0,"s":0,"ctl":false}',
    '{"y":"code","ok":true,"wrong":"3","at":0,"s":0,"ctl":false}',
    '{"y":"code","ok":true,"wrong":0,"at":-5,"s":0,"ctl":false}',
    '{"y":"code","ok":true,"wrong":0,"at":0,"s":1e400,"ctl":false}',
    '{"y":"code","ok":true,"wrong":0,"at":0,"s":0,"ctl":1}',
    // a pass is 22 letters of base64url
    JSON.stringify({ y: 'pass', p: PASS.slice(1) }), JSON.stringify({ y: 'pass', p: `${PASS}A` }),
    JSON.stringify({ y: 'pass', p: `${PASS.slice(1)}=` }), JSON.stringify({ y: 'pass', p: `${PASS.slice(1)}+` }),
    '{"y":"pass","p":22}', '{"y":"pass","p":null}',
    // three mode words, no other
    '{"y":"mode","m":"Saver"}', '{"y":"mode","m":"max"}', '{"y":"mode","m":""}', '{"y":"mode","m":2}',
    // the megabytes are a number from 0
    '{"y":"data","mb":-1}', '{"y":"data","mb":"5"}', '{"y":"data","mb":null}',
    // a state of the code is only "code"
    '{"y":"state","s":"Code"}',
  ];
  for (const text of bad) assert.equal(parseCtl(text), null, text);
});

test("the page's new texts are exactly the wire's, and refuse what the wire would not hold", () => {
  const { codeText, passText, TOUCH_TEXT, modeText } = logic;
  assert.equal(codeText('048213'), '{"y":"code","c":"048213"}');
  for (const c of ['48213', '0482130', '04821a', ' 48213', 482130, null, undefined, '０４８２１３']) {
    assert.equal(codeText(c), null, String(c));
  }
  assert.equal(passText(PASS), `{"y":"pass","p":"${PASS}"}`);
  for (const p of [PASS.slice(1), `${PASS}A`, `${PASS.slice(1)}=`, '', null, 7]) assert.equal(passText(p), null, String(p));
  assert.equal(TOUCH_TEXT, '{"y":"touch"}');
  for (const m of ['saver', 'normal', 'full']) assert.equal(modeText(m), `{"y":"mode","m":"${m}"}`);
  for (const m of ['Saver', 'max', '', null, undefined]) assert.equal(modeText(m), null, String(m));
  assert.deepEqual([...logic.AWAY_MODES], ['saver', 'normal', 'full']);
  assert.ok(Object.isFrozen(logic.AWAY_MODES));
});

test('the kind of network: wifi and ethernet are Wi-Fi, anything else is mobile data', () => {
  const { networkKind } = logic;
  assert.equal(networkKind('wifi'), 'wifi');
  assert.equal(networkKind('ethernet'), 'wifi');
  assert.equal(networkKind('cellular'), 'mobile');
});

test('no_connection_type_counts_as_mobile_data', () => {
  const { networkKind } = logic;
  for (const type of [undefined, null, '', 'unknown', 'none', 'other', 'bluetooth', 'wimax', 'mixed', 'WIFI', 1, {}]) {
    assert.equal(networkKind(type), 'mobile', String(type));
  }
});

// ---- View screen in one tap: the mark ----

/** A sessionStorage holding `text` as the mark, or nothing for null. */
function marked(text) {
  const items = new Map([['other', 'stays']]);
  if (text !== null) items.set(logic.VIEW_MARK_KEY, text);
  return {
    items,
    getItem: (name) => (items.has(name) ? items.get(name) : null),
    removeItem: (name) => { items.delete(name); },
  };
}
const WALL = 1_797_940_800_000;

test('the mark has the same name on both pages', async () => {
  const { MARK_KEY } = await import('../../wake/app/view-link.js');
  assert.equal(typeof logic.VIEW_MARK_KEY, 'string');
  assert.equal(logic.VIEW_MARK_KEY, MARK_KEY);
});

test('a mark up to 10 s old is good, and every mark is taken away as it is read', () => {
  const { takeViewMark } = logic;
  for (const [text, good] of [
    [String(WALL), true], [String(WALL - 1), true], [String(WALL - 10_000), true],
    [String(WALL - 10_001), false], ['0', false], // old
    [String(WALL + 1), true], [String(WALL + 1_000), true], // the clock was set in between
    [String(WALL + 1_001), false], [String(WALL + 60_000), false], // in the future
    ['', false], ['yes', false], ['NaN', false], ['null', false], [`${WALL}.5`, false], [`-${WALL}`, false],
    [` ${WALL}`, false], [`${WALL}ms`, false], ['1.797940800e12', false], ['9'.repeat(40), false], // no whole number of ms
    [null, false], // no mark
  ]) {
    const storage = marked(text);
    assert.equal(takeViewMark(() => storage, WALL, WALL), good, String(text));
    assert.deepEqual([...storage.items], [['other', 'stays']], `${text}: the mark is gone, and nothing else`);
    assert.equal(takeViewMark(() => storage, WALL, WALL), false, `${text}: a second look finds none`);
  }
});

test("the mark's age counts to the start of the load, however long the load took", () => {
  // [the mark, the load's start, the reading], in ms from WALL.
  for (const [what, at, began, read, good] of [
    ['4 s before a load that took 20 s', -24_000, -20_000, 0, true],
    ['10 s before the start', -30_000, -20_000, 0, true],
    ['11 s before the start', -31_000, -20_000, 0, false],
    ['11 s before the start, read at once', -11_000, 0, 0, false],
    ['1 s after the start', -19_000, -20_000, 0, true],
    ['2 s after the start', -18_000, -20_000, 0, false],
    ['60 s old at the reading', -60_000, -59_500, 0, true],
    ['61 s old at the reading', -61_000, -60_500, 0, false],
  ]) {
    const storage = marked(String(WALL + at));
    assert.equal(logic.takeViewMark(() => storage, WALL + began, WALL + read), good, what);
    assert.deepEqual([...storage.items], [['other', 'stays']], `${what}: the mark is gone`);
  }
});

test('a clock that gives no whole number makes no mark good', () => {
  for (const odd of [NaN, Infinity, WALL + 0.5, undefined]) {
    assert.equal(logic.takeViewMark(() => marked(String(WALL)), odd, WALL), false, `the start ${odd}`);
    assert.equal(logic.takeViewMark(() => marked(String(WALL)), WALL, odd), false, `the reading ${odd}`);
  }
});

test('a storage that throws gives no mark', () => {
  const { takeViewMark } = logic;
  const refuse = () => { throw new Error('storage is off'); };
  assert.equal(takeViewMark(refuse, WALL, WALL), false, 'asking for the storage throws');
  assert.equal(takeViewMark(() => ({ getItem: refuse, removeItem() {} }), WALL, WALL), false, 'reading throws');
  // A mark that can't be taken away would start a view at every reload.
  assert.equal(takeViewMark(() => ({ ...marked(String(WALL)), removeItem: refuse }), WALL, WALL), false, 'removing throws');
});

test('a_record_with_away_1_still_loads', () => {
  // Note 13 of step 1's review: a record that a page of step 1 or later kept with away: 1 is a
  // bonded record to this page, with its helper known as one that reads form 2.
  const { recordKind, knownOf } = logic;
  const record = { up: {}, down: {}, u: 'rws-a', d: 'rws-b', bonded: true, away: 1 };
  assert.equal(recordKind(record), 'done');
  assert.equal(knownOf(record), 'yes');
});
