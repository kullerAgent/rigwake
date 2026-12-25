// The Timer's link, wake/app/timer-link.js: it reads the Screen page's pairing, seals with its
// keys, posts through the app's own relay, listens for the answer, and counts each message with
// the Screen page's own. Real WebCrypto; the store, the stream and fetch are stand-ins, so nothing
// touches the network.
// Run alone: node --test tests/wake/timer-link.test.mjs
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { DEV_BOND, deriveKeys, open, parseDown, seal } from '../../wake/app/screen-logic.js';
import { timerLink } from '../../wake/app/timer-link.js';
import { fakeIndexedDB, fakeLocalStorage } from './screen-page/harness.mjs';

const read = (name) => readFileSync(new URL(`../../wake/app/${name}`, import.meta.url), 'utf8');
const U = 'rws-testUp0000000000000000';
const D = 'rws-testDown00000000000000';
const COUNTS = 'rigwake.screenCounts';
const today = () => new Date().toISOString().slice(0, 10);

const seen = { sources: [], fetches: [], opens: [] };
/** What the next fetches answer: a status, or 'fail'. 200 when empty. */
const plan = { fetch: [], sources: 'open' };

class FakeSource {
  constructor(url) {
    this.url = url;
    this.readyState = 0;
    this.closed = false;
    seen.sources.push(this);
    if (plan.sources === 'open') queueMicrotask(() => this.opens());
    if (plan.sources === 'fail') queueMicrotask(() => { this.readyState = 2; this.onerror?.({}); });
  }
  opens() { this.readyState = 1; this.onopen?.({}); }
  says(message) { this.onmessage?.({ data: JSON.stringify({ event: 'message', message }) }); }
  close() { this.closed = true; this.readyState = 2; }
}

let store;
let storage;
let keys;

beforeEach(async () => {
  Object.assign(seen, { sources: [], fetches: [], opens: [] });
  Object.assign(plan, { fetch: [], sources: 'open' });
  store = fakeIndexedDB();
  storage = fakeLocalStorage();
  storage.removeItem = (name) => { storage.items.delete(name); };
  keys = await deriveKeys(new Uint8Array(32).fill(7));
  const globals = {
    location: { hostname: 'app.example', search: '' },
    EventSource: FakeSource,
    localStorage: storage,
    indexedDB: { open: (...args) => { seen.opens.push(args); return store.open(...args); } },
    fetch: async (url, init) => {
      seen.fetches.push({ url, init });
      const how = plan.fetch.shift() ?? 200;
      if (how === 'fail') throw new TypeError('Failed to fetch');
      return { status: how, ok: how === 200, json: async () => { throw new SyntaxError('empty'); } };
    },
  };
  for (const [name, value] of Object.entries(globals)) Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
});

const bonded = (over = {}) => ({ ...keys, u: U, d: D, bonded: true, ...over });
const pairWith = (record) => store.stores.set('pairing', new Map([['pairing', record]]));
const settle = () => new Promise((resolve) => { setTimeout(resolve, 20); });
const until = async (cond) => { for (let i = 0; i < 200 && !cond(); i++) await settle(); assert.ok(cond(), 'in time'); };
const sentToday = () => JSON.parse(storage.items.get(COUNTS) ?? '{"sent":0}').sent;

// ---- The pairing ----

test("a bonded pairing is read, and marked by a piece of its channel's name only", async () => {
  for (const record of [bonded(), bonded({ away: 1 })]) {
    pairWith(record);
    assert.deepEqual(await timerLink(() => {}).pairing(), { mark: 'testUp00', unread: false });
  }
  assert.deepEqual(seen.opens[0], ['rigwake-screen', 1]);
});

test('any other record is no pairing: the helper hears a bonded one only', async () => {
  const { bonded: gone, ...old } = bonded();
  for (const record of [undefined, null, old, { ...old, scanned: Date.now() }, bonded({ more: 1 }), bonded({ up: 'key' }), bonded({ u: D }), bonded({ d: 'a/b' })]) {
    pairWith(record);
    assert.deepEqual(await timerLink(() => {}).pairing(), { mark: null, unread: false });
  }
});

test('a store that is off or never answers is not read as no pairing', async () => {
  for (const how of [{ broken: true }, { hangs: true }]) {
    store = fakeIndexedDB(how);
    assert.deepEqual(await timerLink(() => {}).pairing(), { mark: null, unread: true });
  }
});

test('the first to open the database makes the store the Screen page makes', async () => {
  assert.deepEqual(await timerLink(() => {}).pairing(), { mark: null, unread: false });
  assert.deepEqual([...store.stores.keys()], ['pairing']);
  // The two files say the same database, store and record, and make it in the same way.
  const part = (name) => {
    const text = read(name).replace(/\r\n/g, '\n');
    const names = [...text.matchAll(/^const (DB_NAME|DB_STORE|DB_RECORD) = '([^']+)';$/gm)].map(([, key, value]) => `${key}=${value}`);
    const made = text.match(/^function openStore\(\) \{\n.*?\n\}$/ms);
    assert.ok(made, `openStore in ${name}`);
    return { names, made: made[0] };
  };
  assert.equal(part('screen.js').names.length, 3);
  assert.deepEqual(part('timer-link.js'), part('screen.js'));
});

// ---- Sending ----

test('a message goes sealed to the relay, with the channel in the header and nowhere else', async () => {
  pairWith(bonded());
  const link = timerLink(() => {});
  await link.pairing();
  const from = Math.floor(Date.now() / 1000);
  assert.equal(await link.send((t) => `{"t":${t}}`), 'ok');
  assert.equal(seen.sources.length, 1);
  assert.equal(seen.sources[0].url, `https://ntfy.sh/${D}/sse`, 'it listens first, at ntfy itself');
  const [{ url, init }] = seen.fetches;
  assert.equal(url, '/api/relay');
  assert.equal(init.method, 'POST');
  assert.deepEqual(init.headers, { 'X-Rws-Channel': U });
  assert.equal(init.cache, 'no-store');
  assert.equal(init.referrerPolicy, 'no-referrer');
  assert.equal(init.keepalive, true, 'it still goes when the app leaves the screen');
  const { t } = JSON.parse(await open(keys.up, 'up', init.body));
  assert.ok(t >= from && t <= Date.now() / 1000 + 1);
  assert.equal(sentToday(), 1);
});

test('two messages never carry the same second: the PC refuses one that is not newer', async () => {
  pairWith(bonded());
  const link = timerLink(() => {});
  await link.pairing();
  const said = [];
  for (let i = 0; i < 2; i++) await link.send((t) => { said.push(t); return 'x'; });
  assert.ok(said[1] > said[0], `${said}`);
  assert.equal(seen.sources.length, 1, 'one stream for both');
});

test("nor when the browser's timer ends a moment early", async (t) => {
  const real = globalThis.setTimeout;
  t.mock.method(globalThis, 'setTimeout', (fn, ms, ...rest) => real(fn, ms > 10 ? ms - 10 : ms, ...rest));
  pairWith(bonded());
  const link = timerLink(() => {});
  await link.pairing();
  const said = [];
  for (let i = 0; i < 2; i++) await link.send((s) => { said.push(s); return 'x'; });
  assert.ok(said[1] > said[0], `${said}`);
});

test('two messages that waited for the same stream do not carry the same second either', async () => {
  plan.sources = 'wait';
  pairWith(bonded());
  const link = timerLink(() => {});
  await link.pairing();
  const said = [];
  const both = ['a', 'b'].map((name) => link.send((t) => { said.push([name, t]); return name; }));
  await settle();
  seen.sources[0].opens();
  assert.deepEqual(await Promise.all(both), ['ok', 'ok']);
  assert.deepEqual(said.map(([name]) => name), ['a', 'b'], 'in the order they came');
  assert.ok(said[1][1] > said[0][1], `${said}`);
});

test('a stream that dropped and is only connecting again is not listened to: a new one opens first', async () => {
  pairWith(bonded());
  const link = timerLink(() => {});
  await link.pairing();
  assert.equal(await link.send(() => 'x'), 'ok');
  const [old] = seen.sources;
  // The phone lost its network: the browser tries again by itself, and hears nothing meanwhile.
  old.readyState = 0;
  old.onerror?.({});
  assert.equal(old.closed, false, 'left to itself while nothing is sent');
  assert.equal(await link.send(() => 'x'), 'ok');
  assert.equal(old.closed, true);
  assert.equal(seen.sources.length, 2);
  assert.equal(seen.sources[1].readyState, 1, 'open before the message went out');
});

test('nothing goes out before the stream is open, and none at all once it is not wanted any more', async () => {
  plan.sources = 'wait';
  pairWith(bonded());
  const link = timerLink(() => {});
  await link.pairing();
  let wanted = true;
  const going = link.send(() => (wanted ? 'x' : null));
  await settle();
  assert.equal(seen.fetches.length, 0);
  wanted = false;
  seen.sources[0].opens();
  assert.equal(await going, 'dropped');
  assert.equal(seen.fetches.length, 0);
  assert.equal(sentToday(), 0, 'and it is not counted');
});

test('a stream that does not open, or is closed meanwhile, sends nothing', async () => {
  pairWith(bonded());
  const link = timerLink(() => {});
  await link.pairing();
  plan.sources = 'fail';
  assert.equal(await link.send(() => 'x'), 'publish');
  plan.sources = 'wait';
  const going = link.send(() => 'x');
  await settle();
  link.hush();
  assert.equal(await going, 'publish');
  assert.equal(seen.fetches.length, 0);
  assert.ok(seen.sources.every((source) => source.closed));
  plan.sources = 'open';
  assert.equal(await link.send(() => 'x'), 'ok', 'the next one opens a new stream');
});

test('with no pairing nothing opens and nothing goes out', async () => {
  const link = timerLink(() => {});
  assert.equal(await link.send(() => 'x'), 'publish');
  await link.pairing();
  assert.equal(await link.send(() => 'x'), 'publish');
  assert.equal(seen.sources.length + seen.fetches.length, 0);
});

test("the messages count with the Screen page's 100 a day, and stop there", async () => {
  pairWith(bonded());
  storage.items.set(COUNTS, JSON.stringify({ day: today(), sent: 99, stop: 0 }));
  const link = timerLink(() => {});
  await link.pairing();
  assert.equal(await link.send(() => 'x'), 'ok');
  assert.deepEqual(JSON.parse(storage.items.get(COUNTS)), { day: today(), sent: 100, stop: 0 });
  assert.equal(await link.send(() => 'x'), 'cap');
  storage.items.set(COUNTS, JSON.stringify({ day: today(), sent: 3, stop: Date.now() + 60_000 }));
  const other = timerLink(() => {});
  await other.pairing();
  assert.equal(await other.send(() => 'x'), 'daily');
  assert.equal(seen.fetches.length, 1);
});

test('the count holds also where storage is off', async () => {
  pairWith(bonded());
  const link = timerLink(() => {});
  await link.pairing();
  globalThis.localStorage = fakeLocalStorage({ broken: true });
  assert.equal(await link.send(() => 'x'), 'ok');
  assert.equal(link.kept(), null);
  assert.doesNotThrow(() => link.keep('x'));
});

test('a 429 stops the next ones for a minute; another refusal or no network is no answer', async () => {
  pairWith(bonded());
  const link = timerLink(() => {});
  await link.pairing();
  plan.fetch = [502, 'fail', 429];
  assert.equal(await link.send(() => 'x'), 'publish');
  assert.equal(await link.send(() => 'x'), 'publish');
  assert.equal(await link.send(() => 'x'), 'rate');
  assert.equal(await link.send(() => 'x'), 'rate');
  assert.equal(seen.fetches.length, 3);
  assert.equal(sentToday(), 3, 'one that failed counts too');
});

// ---- Listening ----

test('what the PC says comes opened and in order; anything else is dropped', async () => {
  pairWith(bonded());
  const heard = [];
  const link = timerLink((plain) => heard.push(plain));
  await link.pairing();
  await link.send(() => 'x');
  const [source] = seen.sources;
  source.says('junk');
  source.says(await seal(keys.up, 'down', 'the wrong key'));
  source.onmessage({ data: 'no json' });
  source.onmessage({ data: '{"event":"keepalive"}' });
  source.says(await seal(keys.down, 'down', 'first'));
  source.says(await seal(keys.down, 'down', 'second'));
  await until(() => heard.length === 2);
  assert.deepEqual(heard, ['first', 'second']);
});

test('after hush the stream is closed, and nothing late is told', async () => {
  pairWith(bonded());
  const heard = [];
  const link = timerLink((plain) => heard.push(plain));
  await link.pairing();
  await link.send(() => 'x');
  const [source] = seen.sources;
  link.hush();
  assert.equal(source.closed, true);
  source.says(await seal(keys.down, 'down', 'late'));
  await settle();
  assert.deepEqual(heard, []);
});

test('a new pairing closes the stream of the old one', async () => {
  pairWith(bonded());
  const link = timerLink(() => {});
  await link.pairing();
  await link.send(() => 'x');
  pairWith(bonded({ u: 'rws-Another', d: 'rws-AnotherDown' }));
  assert.deepEqual(await link.pairing(), { mark: 'Another', unread: false });
  assert.equal(seen.sources[0].closed, true);
  await link.send(() => 'x');
  assert.equal(seen.sources[1].url, 'https://ntfy.sh/rws-AnotherDown/sse');
});

test("the Screen page drops the Timer's answer, so it never takes a session's turn", () => {
  assert.equal(parseDown('{"y":"timer","sid":"0123456789abcdef","t":1765000000,"n":5}'), null);
});

// ---- What is kept ----

test('the last confirmed times live under rigwake.timer', () => {
  const link = timerLink(() => {});
  assert.equal(link.kept(), null);
  link.keep('some text');
  assert.equal(storage.items.get('rigwake.timer'), 'some text');
  assert.equal(link.kept(), 'some text');
  link.keep(null);
  assert.equal(storage.items.has('rigwake.timer'), false);
});

// ---- Development ----

test("on this PC's own address with ?dev it takes the development bond, the stand-in, and stores nothing", async () => {
  globalThis.location = { hostname: '127.0.0.1', search: '?demo&dev' };
  const link = timerLink(() => {});
  assert.deepEqual(await link.pairing(), { mark: 'devBondU', unread: false });
  assert.equal(await link.send(() => 'hello'), 'ok');
  link.keep('some text');
  assert.equal(link.kept(), 'some text');
  assert.equal(seen.sources[0].url, `/dev-ntfy/${DEV_BOND.d}/sse`);
  const [{ url, init }] = seen.fetches;
  assert.equal(url, `/dev-ntfy/${DEV_BOND.u}`);
  assert.equal(init.headers, undefined);
  assert.equal(await open((await deriveKeys(DEV_BOND.b)).up, 'up', init.body), 'hello');
  assert.equal(seen.opens.length, 0);
  assert.equal(storage.items.size, 0);
});

test('anywhere else ?dev does nothing', async () => {
  for (const place of [{ hostname: 'app.example', search: '?dev' }, { hostname: 'localhost', search: '?dev' }, { hostname: '127.0.0.1', search: '' }]) {
    globalThis.location = place;
    assert.deepEqual(await timerLink(() => {}).pairing(), { mark: null, unread: false });
  }
});
