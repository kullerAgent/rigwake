import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  base64urlToBytes, bytesToHex, hexToBytes, parsePairingCode, importKey, signCommand,
  parseStatus, verifyStatus, acceptStatus, rememberNonce, initialModel, reduce, screen,
  checkedAgo, forceOffHint, holdable, askDue, reconnectDelayMs, utcDay, nextUtcMidnight, countsFor,
  canPublish, afterPublish, kindOf429, limitUntil, STATUS_CAP, TOTAL_CAP,
  formatWait, waitLeftMs, checkNow,
} from '../../wake/app/logic.js';

const vectors = JSON.parse(readFileSync(new URL('../../wake/test-vectors.json', import.meta.url), 'utf8'));
const KEY_A = hexToBytes(vectors.pairing[0].key);
const KEY_B = hexToBytes('1f1e1d1c1b1a191817161514131211100f0e0d0c0b0a09080706050403020100');
const T0 = 1_731_530_000;
const NOW = T0 * 1000;

const pairingCode = (json) => 'rigwake:' + Buffer.from(json).toString('base64url');
const fields = (over = {}) => JSON.stringify({
  v: 1, k: Buffer.from(KEY_A).toString('base64url'), c: vectors.pairing[0].c, s: vectors.pairing[0].s, ...over,
});
const status = (over = {}) => ({ pc: 'off', ph: 'idle', r: '', t: T0, n: '0123456789abcdef', ...over });

// ---- Bytes and pairing ----

test('hex and base64url helpers', () => {
  assert.equal(bytesToHex(new Uint8Array([0, 15, 255])), '000fff');
  assert.deepEqual(hexToBytes('000fff'), new Uint8Array([0, 15, 255]));
  assert.equal(hexToBytes('ABCD'), null);
  assert.equal(hexToBytes('abc'), null);
  assert.deepEqual(base64urlToBytes('-_8'), new Uint8Array([0xfb, 0xff]));
  assert.equal(base64urlToBytes('a+b/'), null);
  assert.equal(base64urlToBytes('abcde'), null);
});

test('parsePairingCode reads the shared vector', () => {
  const p = parsePairingCode(vectors.pairing[0].code);
  assert.deepEqual(p, { k: Buffer.from(KEY_A).toString('base64url'), c: vectors.pairing[0].c, s: vectors.pairing[0].s });
  assert.equal(pairingCode(fields()), vectors.pairing[0].code);
});

test('parsePairingCode refuses anything else', () => {
  const bad = [
    'eyJ2IjoxfQ',
    'rigwake:***',
    pairingCode('not json'),
    pairingCode('[1,2,3,4]'),
    pairingCode(fields({ v: 2 })),
    pairingCode(fields({ v: '1' })),
    pairingCode(fields({ k: Buffer.from(KEY_A.slice(0, 31)).toString('base64url') })),
    pairingCode(fields({ c: 'rw-short' })),
    pairingCode(fields({ s: 'xx-UFFSU1RVVldYWVpbXF1eXw' })),
    pairingCode(fields({ s: vectors.pairing[0].c })),
    pairingCode(fields({ extra: 1 })),
    undefined,
  ];
  for (const code of bad) assert.equal(parsePairingCode(code), null, String(code));
});

// ---- Signing ----

test('HMAC matches the shared vectors', async () => {
  for (const v of vectors.hmac) {
    const key = await crypto.subtle.importKey('raw', hexToBytes(v.key), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
    const mac = await crypto.subtle.sign('HMAC', key, new TextEncoder().encode(v.text));
    assert.equal(bytesToHex(new Uint8Array(mac)), v.mac, v.name);
  }
});

test('signCommand builds the vectors byte for byte', async () => {
  const key = await importKey(KEY_A);
  for (const v of vectors.commands) {
    const { c, t, n } = JSON.parse(v.json);
    const json = await signCommand(key, c, t, n);
    assert.equal(json === v.json, v.valid, v.name);
  }
});

test('verifyStatus accepts the vectors and nothing tampered', async () => {
  const keyA = await importKey(KEY_A);
  const keyB = await importKey(KEY_B);
  for (const v of vectors.statuses) {
    assert.deepEqual(await verifyStatus(keyA, v.json), { pc: v.pc, ph: v.ph, r: v.r, t: v.t, n: v.n, s: v.sig }, v.name);
    assert.equal(await verifyStatus(keyB, v.json), null, `${v.name} with key B`);
    assert.equal(await verifyStatus(keyA, v.json.replace(`"t":${v.t}`, `"t":${v.t + 1}`)), null, `${v.name} tampered`);
  }
});

test('parseStatus refuses malformed messages', () => {
  const good = JSON.parse(vectors.statuses[0].json);
  assert.ok(parseStatus(JSON.stringify(good)));
  const bad = [
    { ...good, v: 2 },
    { ...good, pc: 'maybe' },
    { ...good, ph: 'later' },
    { ...good, r: 'nope' },
    { ...good, t: 1.5 },
    { ...good, n: '0123456789ABCDEF' },
    { ...good, s: 'ab' },
  ];
  for (const st of bad) assert.equal(parseStatus(JSON.stringify(st)), null, JSON.stringify(st));
  assert.equal(parseStatus('not json'), null);
  assert.equal(parseStatus('null'), null);
});

// ---- Which statuses to show ----

test('acceptStatus: fresh and newest only, no repeats', () => {
  const opts = { nowS: T0, newestT: null, seen: [] };
  assert.equal(acceptStatus(status(), opts), 'show');
  assert.equal(acceptStatus(status({ t: T0 - 300 }), opts), 'show');
  assert.equal(acceptStatus(status({ t: T0 - 301 }), opts), 'ignore');
  assert.equal(acceptStatus(status({ t: T0 + 301 }), opts), 'ignore');
  assert.equal(acceptStatus(status({ t: T0 - 1 }), { ...opts, newestT: T0 }), 'ignore');
  assert.equal(acceptStatus(status({ t: T0 }), { ...opts, newestT: T0 }), 'show');
  assert.equal(acceptStatus(status(), { ...opts, seen: ['0123456789abcdef'] }), 'ignore');
});

test('acceptStatus: no_clock is shown whatever its time', () => {
  assert.equal(acceptStatus(status({ pc: 'unknown', r: 'no_clock', t: 12 }), { nowS: T0, newestT: T0, seen: [] }), 'starting_up');
});

test('rememberNonce keeps the last 32', () => {
  let seen = [];
  for (let i = 0; i < 40; i++) seen = rememberNonce(seen, String(i));
  assert.equal(seen.length, 32);
  assert.equal(seen[0], '8');
  assert.equal(seen[31], '39');
});

// ---- The screen ----

const shown = (model, st, at = NOW) => reduce(model, { type: 'status', status: status(st), at });

test('opening: Checking…, then not answering after 15 s', () => {
  let m = reduce(initialModel(), { type: 'asked', at: NOW });
  assert.equal(screen(m, NOW + 14_999).state, 'checking');
  const v = screen(m, NOW + 15_000);
  assert.equal(v.state, 'noanswer');
  assert.equal(v.live, true);
  m = shown(m, { pc: 'asleep' }, NOW + 16_000);
  assert.equal(screen(m, NOW + 16_000).state, 'asleep');
});

test('Off and Asleep are live and say when they were checked', () => {
  const m = shown(initialModel(), { pc: 'asleep' });
  assert.deepEqual(screen(m, NOW + 8_000), {
    state: 'asleep', title: 'Asleep', detail: 'Checked 8 s ago', live: true, banner: '',
  });
  assert.equal(screen(shown(initialModel(), { pc: 'off' }), NOW).detail, 'Checked just now');
  assert.equal(screen(m, NOW, { paused: true }).detail, 'Paused. Tap to refresh.');
});

test('a PC the box cannot see reads Off or asleep: a sleeping PC can be silent on Wi-Fi', () => {
  const v = screen(shown(initialModel(), { pc: 'off' }), NOW);
  assert.equal(v.state, 'off');
  assert.equal(v.title, 'Off or asleep');
  assert.equal(v.live, true);
});

// ---- The box's wait after a press ----

const started = () => shown(initialModel(), { pc: 'off', ph: 'starting', n: 'a000000000000001' });

test('formatWait: m:ss, rounded up', () => {
  assert.equal(formatWait(240_000), '4:00');
  assert.equal(formatWait(61_000), '1:01');
  assert.equal(formatWait(60_001), '1:01');
  assert.equal(formatWait(500), '0:01');
  assert.equal(formatWait(0), '0:00');
  assert.equal(formatWait(-5), '0:00');
});

test('the wait counts 4 minutes from the first starting the app sees', () => {
  let m = started();
  assert.equal(waitLeftMs(m, NOW), 240_000);
  m = shown(m, { pc: 'off', ph: 'starting', t: T0 + 10, n: 'a000000000000002' }, NOW + 10_000);
  assert.equal(waitLeftMs(m, NOW + 10_000), 230_000);  // a later starting doesn't move it
  assert.equal(waitLeftMs(m, NOW + 240_000), 0);
  assert.equal(waitLeftMs(initialModel(), NOW), 0);
});

test('seeing the PC on ends the wait, as the box does', () => {
  let m = shown(started(), { pc: 'on', t: T0 + 20, n: 'a000000000000003' }, NOW + 20_000);
  assert.equal(waitLeftMs(m, NOW + 20_000), 0);
  m = shown(m, { pc: 'off', t: T0 + 60, n: 'a000000000000004' }, NOW + 60_000);
  assert.equal(screen(m, NOW + 60_000).detail, 'Checked just now');
});

test("Didn't start counts down to the next try", () => {
  let m = shown(started(), { pc: 'off', ph: 'failed', r: 'didnt_start', t: T0 + 120, n: 'a000000000000005' }, NOW + 120_000);
  assert.equal(screen(m, NOW + 120_000).detail, 'Check the wake box. Retry in 2:00');
  assert.equal(screen(m, NOW + 239_500).detail, 'Check the wake box. Retry in 0:01');
  assert.equal(screen(m, NOW + 240_000).detail, 'Check the wake box.');
  // Then Off counts down too, and a refused tap shows the countdown, not the generic words.
  m = shown(m, { pc: 'off', r: 'cooldown', t: T0 + 130, n: 'a000000000000006' }, NOW + 130_000);
  const v = screen(m, NOW + 130_000);
  assert.equal(v.detail, 'Turn on again in 1:50');
  assert.equal(v.live, true);  // the box still decides
  assert.equal(screen(m, NOW + 240_000).detail, 'Checked 1 min ago');
});

test('a refusal with no press seen keeps the plain words', () => {
  const m = shown(initialModel(), { pc: 'off', r: 'cooldown' });
  assert.equal(screen(m, NOW).detail, 'The PC was just started. Give it a few minutes.');
});

// ---- Check now ----

test('checkNow: asks at once, but not while a reply is awaited or within 15 s of the last ask', () => {
  const idle = shown(initialModel(), { pc: 'off' });
  const base = { model: idle, now: NOW + 20_000, connected: true, lastAsk: NOW, holdUntil: null };
  assert.deepEqual(checkNow(base), { enabled: true, label: 'Check now' });
  assert.deepEqual(checkNow({ ...base, lastAsk: null }), { enabled: true, label: 'Check now' });
  assert.deepEqual(checkNow({ ...base, lastAsk: NOW + 5_001 }), { enabled: false, label: 'Check now' });
  const asking = reduce(idle, { type: 'asked', at: NOW + 10_000 });
  assert.deepEqual(checkNow({ ...base, model: asking, lastAsk: NOW + 10_000 }), { enabled: false, label: 'Checking…' });
  // No answer within 15 s: a retry is allowed.
  assert.deepEqual(checkNow({ ...base, model: asking, now: NOW + 25_000, lastAsk: NOW + 10_000 }), { enabled: true, label: 'Check now' });
});

test('checkNow is off when the ask could not be sent or heard', () => {
  const idle = shown(initialModel(), { pc: 'off' });
  const base = { model: idle, now: NOW + 20_000, connected: true, lastAsk: null, holdUntil: null };
  assert.equal(checkNow({ ...base, connected: false }).enabled, false);
  assert.equal(checkNow({ ...base, holdUntil: NOW + 30_000 }).enabled, false);
  assert.equal(checkNow({ ...base, holdUntil: NOW + 20_000 }).enabled, true);
  assert.equal(checkNow({ ...base, model: reduce(idle, { type: 'offline' }) }).enabled, false);
  assert.equal(checkNow({ ...base, model: reduce(idle, { type: 'daily_stop' }) }).enabled, false);
  assert.equal(checkNow({ ...base, model: reduce(idle, { type: 'sent', kind: 'on', at: NOW + 19_000 }) }).enabled, false);
  assert.equal(checkNow({ ...base, model: reduce(idle, { type: 'starting_up', at: NOW }) }).enabled, false);
});

test('On is not live', () => {
  const v = screen(shown(initialModel(), { pc: 'on' }), NOW);
  assert.equal(v.state, 'on');
  assert.equal(v.live, false);
});

test('Turn on waits for a real answer, not a routine idle reply', () => {
  let m = shown(initialModel(), { pc: 'off' });
  m = reduce(m, { type: 'sent', kind: 'on', at: NOW });
  assert.equal(screen(m, NOW).state, 'sending');
  assert.equal(screen(m, NOW).live, false);
  m = shown(m, { pc: 'off', t: T0 + 2, n: '1111111111111111' }, NOW + 2_000);
  assert.equal(screen(m, NOW + 2_000).state, 'sending');
  m = shown(m, { pc: 'off', ph: 'starting', t: T0 + 9, n: '2222222222222222' }, NOW + 9_000);
  assert.equal(screen(m, NOW + 9_000).state, 'starting');
  m = shown(m, { pc: 'on', t: T0 + 60, n: '3333333333333333' }, NOW + 60_000);
  assert.equal(screen(m, NOW + 60_000).state, 'on');
});

test('Turn on with no answer for 30 s allows another tap', () => {
  const m = reduce(shown(initialModel(), { pc: 'off' }), { type: 'sent', kind: 'on', at: NOW });
  const v = screen(m, NOW + 30_000);
  assert.equal(v.state, 'noanswer');
  assert.equal(v.live, true);
  const capped = reduce(m, { type: 'daily_stop' });
  assert.equal(screen(capped, NOW + 30_000).detail, "The wake box couldn't confirm it.");
});

test('reasons show in plain words for 8 s', () => {
  let m = reduce(shown(initialModel(), { pc: 'off' }), { type: 'sent', kind: 'on', at: NOW });
  m = shown(m, { pc: 'on', r: 'already_on', n: '4444444444444444' }, NOW + 3_000);
  assert.equal(screen(m, NOW + 3_000).detail, 'Your PC is already on.');
  assert.equal(screen(m, NOW + 11_000).detail, 'Checked 8 s ago');
  m = shown(initialModel(), { pc: 'off', r: 'busy' });
  assert.equal(screen(m, NOW).detail, 'Wake box is busy. Try again in a few seconds.');
  m = shown(initialModel(), { pc: 'off', r: 'cooldown' });
  assert.equal(screen(m, NOW).detail, 'The PC was just started. Give it a few minutes.');
});

test('a refused send says why; offline says No internet', () => {
  const sent = reduce(shown(initialModel(), { pc: 'off' }), { type: 'sent', kind: 'on', at: NOW });
  let v = screen(reduce(sent, { type: 'send_failed', why: 'limited', at: NOW }), NOW);
  assert.equal(v.state, 'off');
  assert.equal(v.detail, 'ntfy is limiting messages. Try again in a minute.');
  v = screen(reduce(sent, { type: 'send_failed', why: 'cap', at: NOW }), NOW);
  assert.equal(v.detail, "Today's message limit is used up. Try again tomorrow.");
  v = screen(reduce(sent, { type: 'send_failed', why: 'offline', at: NOW }), NOW);
  assert.equal(v.state, 'offline');
  const online = reduce(reduce(sent, { type: 'send_failed', why: 'offline', at: NOW }), { type: 'online' });
  assert.equal(screen(online, NOW).state, 'off');
});

test('force off shows Turning off… at once', () => {
  const m = reduce(shown(initialModel(), { pc: 'on' }), { type: 'sent', kind: 'off', at: NOW });
  assert.equal(screen(m, NOW).state, 'stopping');
});

test('failed, can not check, starting up, offline and the daily stop', () => {
  assert.equal(screen(shown(initialModel(), { ph: 'failed', r: 'didnt_start' }), NOW).live, true);
  assert.equal(screen(shown(initialModel(), { pc: 'on', ph: 'failed', r: 'still_on' }), NOW).title, 'Still on');
  assert.equal(screen(shown(initialModel(), { pc: 'unknown' }), NOW).state, 'cantcheck');
  assert.equal(screen(shown(initialModel(), { r: 'cant_check' }), NOW).state, 'cantcheck');
  let m = reduce(shown(initialModel(), { pc: 'off' }), { type: 'starting_up', at: NOW });
  assert.equal(screen(m, NOW).state, 'waiting');
  m = shown(m, { pc: 'off', n: '5555555555555555' });
  assert.equal(screen(m, NOW).state, 'off');
  assert.equal(screen(reduce(m, { type: 'offline' }), NOW).state, 'offline');
  m = reduce(shown(m, { pc: 'off', r: 'limit', n: '6666666666666666' }), { type: 'daily_stop' });
  assert.equal(screen(m, NOW).banner, 'Status paused until tomorrow. The buttons still work.');
  assert.equal(screen(reduce(m, { type: 'new_day' }), NOW).banner, '');
  m = reduce(m, { type: 'daily_stop', all: true });
  assert.equal(screen(m, NOW).banner, 'Message limit reached. Back tomorrow.');
  assert.equal(screen(reduce(m, { type: 'new_day' }), NOW).banner, '');
});

test('opened with no reply at all: not answering after 15 s', () => {
  const m = reduce(initialModel(), { type: 'opened', at: NOW });
  assert.equal(screen(m, NOW + 14_999).state, 'checking');
  assert.equal(screen(m, NOW + 15_000).state, 'noanswer');
});

test('coming back restarts the reply clock', () => {
  let m = reduce(initialModel(), { type: 'asked', at: NOW });
  m = reduce(m, { type: 'opened', at: NOW + 180_000 });
  assert.equal(screen(m, NOW + 181_000).state, 'checking');
});

test('an ask that never went out is not waited on', () => {
  const asked = reduce(shown(initialModel(), { pc: 'off' }), { type: 'asked', at: NOW + 60_000 });
  assert.equal(screen(reduce(asked, { type: 'ask_failed' }), NOW + 90_000).state, 'off');
  assert.equal(screen(reduce(asked, { type: 'daily_stop' }), NOW + 90_000).state, 'off');
});

test('the daily stop with nothing checked yet keeps the button live', () => {
  const m = reduce(reduce(initialModel(), { type: 'opened', at: NOW }), { type: 'daily_stop' });
  const v = screen(m, NOW + 20_000);
  assert.equal(v.title, 'Not checked');
  assert.equal(v.live, true);
});

test('an unanswered press stops waiting once the box answers again', () => {
  let m = reduce(shown(initialModel(), { pc: 'off' }), { type: 'sent', kind: 'on', at: NOW });
  m = shown(m, { pc: 'off', t: T0 + 31, n: '7777777777777777' }, NOW + 31_000);
  assert.equal(screen(m, NOW + 31_000).state, 'off');
});

test('a limit reply does not end the wait for a press', () => {
  let m = reduce(shown(initialModel(), { pc: 'off' }), { type: 'sent', kind: 'on', at: NOW });
  m = shown(m, { pc: 'off', r: 'limit', t: T0 + 2, n: '8888888888888888' }, NOW + 2_000);
  assert.equal(screen(m, NOW + 2_000).state, 'sending');
});

test('under the daily stop a press gives up after 15 s', () => {
  const m = reduce(reduce(shown(initialModel(), { pc: 'off' }), { type: 'daily_stop' }), { type: 'sent', kind: 'on', at: NOW });
  assert.equal(screen(m, NOW + 14_999).state, 'sending');
  assert.equal(screen(m, NOW + 15_000).detail, "The wake box couldn't confirm it.");
});

test('limitUntil: the UTC midnight after the limit was sent, unless it has passed', () => {
  const late = Date.UTC(2026, 11, 6, 23, 59, 50);
  assert.equal(limitUntil({ t: late / 1000 }, late + 5_000), Date.UTC(2026, 11, 7));
  assert.equal(limitUntil({ t: late / 1000 }, late + 15_000), null);
});

test('checkedAgo and forceOffHint', () => {
  assert.equal(checkedAgo(4_999), 'Checked just now');
  assert.equal(checkedAgo(59_000), 'Checked 59 s ago');
  assert.equal(checkedAgo(180_000), 'Checked 3 min ago');
  assert.equal(forceOffHint('asleep'), 'This loses the sleeping session.');
  assert.equal(forceOffHint('off'), 'If the PC is asleep, its session is lost.');
  assert.equal(forceOffHint('on'), '');
});

test('holdable: force off whatever the status, except offline or while one is under way', () => {
  for (const state of ['on', 'off', 'asleep', 'checking', 'noanswer', 'cantcheck', 'failed', 'waiting', 'sending', 'starting', 'paused']) {
    assert.equal(holdable(state), true, state);
  }
  for (const state of ['offline', 'stopping']) assert.equal(holdable(state), false, state);
});

// ---- When to ask ----

test('askDue: on open, then every 60 s while visible and touched', () => {
  const base = { now: NOW, connected: true, lastAsk: null, lastStatusAt: null, lastTouch: NOW, holdUntil: null };
  assert.equal(askDue(base), true);
  assert.equal(askDue({ ...base, lastStatusAt: NOW - 29_000 }), false);
  assert.equal(askDue({ ...base, lastStatusAt: NOW - 30_000 }), true);
  assert.equal(askDue({ ...base, lastAsk: NOW - 59_000 }), false);
  assert.equal(askDue({ ...base, lastAsk: NOW - 60_000 }), true);
  assert.equal(askDue({ ...base, connected: false }), false);
  assert.equal(askDue({ ...base, lastTouch: NOW - 5 * 60_000 }), false);
  assert.equal(askDue({ ...base, holdUntil: NOW + 1 }), false);
  assert.equal(askDue({ ...base, holdUntil: NOW }), true);
});

test('reconnectDelayMs doubles from 2 s up to 60 s', () => {
  assert.deepEqual([0, 1, 2, 3, 4, 5, 9].map(reconnectDelayMs), [2000, 4000, 8000, 16000, 32000, 60000, 60000]);
});

// ---- Daily cap ----

test('daily cap: 70 status asks, 100 messages, per UTC day', () => {
  const day = utcDay(NOW);
  let c = countsFor(null, day);
  assert.deepEqual(c, { day, status: 0, total: 0 });
  for (let i = 0; i < STATUS_CAP; i++) c = afterPublish(c, 'status');
  assert.equal(canPublish(c, 'status'), false);
  assert.equal(canPublish(c, 'on'), true);
  for (let i = STATUS_CAP; i < TOTAL_CAP; i++) c = afterPublish(c, 'off');
  assert.equal(c.total, TOTAL_CAP);
  assert.equal(canPublish(c, 'on'), false);
  assert.deepEqual(countsFor(c, '2099-01-01'), { day: '2099-01-01', status: 0, total: 0 });
  assert.deepEqual(countsFor({ day, status: 'x', total: 1 }, day), { day, status: 0, total: 0 });
});

test('UTC day and midnight', () => {
  const ms = Date.UTC(2026, 11, 6, 23, 59, 59);
  assert.equal(utcDay(ms), '2026-12-06');
  assert.equal(nextUtcMidnight(ms), Date.UTC(2026, 11, 7));
});

test('kindOf429 tells the daily quota from the rate limit', () => {
  assert.equal(kindOf429({ code: 42908, http: 429 }), 'daily');
  assert.equal(kindOf429({ code: 42901, http: 429 }), 'rate');
  assert.equal(kindOf429(null), 'rate');
});
