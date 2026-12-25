// The outside function, wake/app/api/outside.js: the small function on the app's own site that
// tells the helper the address it called from. Its checks in order, its one answer, where it
// reads the address, its limit per minute, that it logs nothing, and that it is part of the
// deploy from sitting 1 on.
// Nothing is sent anywhere: globalThis.fetch is a stand-in that only counts. Nothing listens on a
// port. The host, the numbers and the addresses are made up; the addresses are from the
// documentation blocks, and two public resolvers that belong to no person.
// Run alone: node --test tests/wake/outside.test.mjs
import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const FILE = new URL('../../wake/app/api/outside.js', import.meta.url);
const APP = new URL('../../wake/app/', import.meta.url);
let loads = 0;
/** A fresh copy of the function: its count per minute starts at nothing. */
async function fresh() {
  loads += 1;
  return (await import(`${FILE.href}?fresh=${loads}`)).default;
}
let outside = await fresh();

const URL_ = 'https://app.example/api/outside';
const N = '0123456789abcdef0123456789abcdef';
const BODY = `{"n":"${N}"}`;
const IP = '203.0.113.9';

/** The function must never send a request of its own. */
let fetched = 0;
globalThis.fetch = async () => {
  fetched += 1;
  throw new TypeError('no network in this test');
};

beforeEach(async () => {
  outside = await fresh();
  fetched = 0;
});

const bytes = (text) => new TextEncoder().encode(text);

/**
 * A request as the helper sends it, with the host's own address header, and `changes` to its
 * headers: a value of null leaves that header out.
 */
function post(body = BODY, changes = {}, { method = 'POST', url = URL_ } = {}) {
  const data = typeof body === 'string' ? bytes(body) : body;
  const base = {
    host: 'app.example',
    'content-type': 'text/plain',
    'content-length': String(data.byteLength),
    'x-real-ip': IP,
  };
  const headers = new Headers();
  for (const [name, value] of Object.entries({ ...base, ...changes })) {
    if (value === null) continue;
    for (const one of [value].flat()) headers.append(name, one);
  }
  const hasBody = method !== 'GET' && method !== 'HEAD';
  return new Request(url, { method, headers, body: hasBody ? data : undefined });
}

/** A request Node's own Request can't make: the few members the function reads, no more. */
function oddRequest(body, headers) {
  const data = bytes(body);
  const all = { 'content-type': 'text/plain', 'content-length': String(data.byteLength), 'x-real-ip': IP, ...headers };
  return {
    method: 'POST',
    url: URL_,
    headers: { get: (name) => (Object.hasOwn(all, name.toLowerCase()) ? all[name.toLowerCase()] : null) },
    arrayBuffer: async () => data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength),
  };
}

async function call(request, fn = outside) {
  const response = await fn.fetch(request);
  assert.ok(response instanceof Response, 'the answer is a web Response');
  return { status: response.status, headers: Object.fromEntries(response.headers), text: await response.text() };
}

/** A refusal: the status, an empty body, no type, no-store. */
function assertRefused(answer, status, what) {
  assert.equal(answer.status, status, what);
  assert.equal(answer.text, '', `${what}: an empty body`);
  assert.equal(answer.headers['content-type'], undefined, `${what}: no content type`);
  assert.equal(answer.headers['cache-control'], 'no-store', `${what}: no-store`);
}

/** The one good answer: 200, no-store, and exactly the number and the address. */
function assertAnswered(answer, n, ip, what = 'the answer') {
  assert.equal(answer.status, 200, what);
  assert.equal(answer.text, `{"n":"${n}","ip":"${ip}"}`, `${what}: byte for byte`);
  assert.equal(answer.headers['cache-control'], 'no-store', `${what}: no-store`);
  assert.equal(answer.headers['content-type'], 'application/json', `${what}: a JSON type`);
}

/** Each refusal: [what, the request, the status]. Made on demand: a body is read once. */
const REFUSALS = () => [
  ...['GET', 'HEAD', 'PUT', 'DELETE', 'PATCH', 'OPTIONS'].map((method) => [`method ${method}`, post(BODY, {}, { method }), 405]),
  ['a query', post(BODY, {}, { url: `${URL_}?x=1` }), 400],
  ['an empty query', post(BODY, {}, { url: `${URL_}?` }), 400],
  ['an origin', post(BODY, { origin: 'https://app.example' }), 403],
  ['origin null', post(BODY, { origin: 'null' }), 403],
  ['no content type', post(BODY, { 'content-type': null }), 415],
  ['json', post(BODY, { 'content-type': 'application/json' }), 415],
  ['no content length', post(BODY, { 'content-length': null }), 411],
  ['a body over 64', post(`{"n":"${'a'.repeat(60)}"}`), 413],
  ['plain words', post('hello there'), 400],
  ['an empty body', post(''), 400],
];

// ---- Part of the deploy, from sitting 1 on (reading 18, turned round) ----

test('the_function_deploys', () => {
  const ignore = readFileSync(new URL('.vercelignore', APP), 'utf8').split(/\r?\n/).map((line) => line.trim());
  assert.equal(ignore.some((line) => line.includes('outside')), false, '.vercelignore no longer holds the function back');
  const vercel = JSON.parse(readFileSync(new URL('vercel.json', APP), 'utf8'));
  assert.deepEqual(vercel.functions['api/outside.js'], { maxDuration: 10 }, 'vercel.json gives the function its entry');
  // The relay stays deployed as today.
  assert.equal(ignore.some((line) => line.includes('relay')), false, 'the relay is not ignored');
  assert.deepEqual(vercel.functions['api/relay.js'], { maxDuration: 10 }, 'the relay keeps its entry');
});

// ---- The checks, in order ----

test('only_post_is_taken', async () => {
  for (const method of ['GET', 'HEAD', 'PUT', 'DELETE', 'PATCH', 'OPTIONS']) {
    const answer = await call(post(BODY, {}, { method }));
    assertRefused(answer, 405, method);
    assert.equal(answer.headers.allow, 'POST', method);
  }
});

test('a_query_is_refused', async () => {
  for (const url of [`${URL_}?x=1`, `${URL_}?`, `${URL_}?n=${N}`]) assertRefused(await call(post(BODY, {}, { url })), 400, url);
});

test('an_origin_header_is_refused', async () => {
  // A web page always sends Origin with a POST: no page, of this site or another, gets an answer.
  for (const origin of ['https://app.example', 'https://other.example', 'null', 'http://127.0.0.1:5178', '']) {
    assertRefused(await call(post(BODY, { origin })), 403, `origin ${JSON.stringify(origin)}`);
  }
  assertRefused(await call(post(BODY, { origin: ['https://app.example', 'https://app.example'] })), 403, 'origin twice');
});

test('only_text_plain_is_taken', async () => {
  for (const type of [null, 'application/json', 'application/x-www-form-urlencoded', 'multipart/form-data; boundary=x', 'text/html', '']) {
    assertRefused(await call(post(BODY, { 'content-type': type })), 415, `content type ${type}`);
  }
  for (const type of ['text/plain', 'text/plain;charset=UTF-8', 'text/plain; charset=utf-8']) {
    assertAnswered(await call(post(BODY, { 'content-type': type })), N, IP, type);
  }
});

test('the_body_is_exactly_one_32_hex_number_and_at_most_64_bytes', async () => {
  // The length first: missing or odd is 411, over 64 is 413, by the header or by the real size.
  assertRefused(await call(post(BODY, { 'content-length': null })), 411, 'no content length');
  for (const length of ['', 'abc', '-1', '1.5', '0x10', ' ', '+12']) {
    assertRefused(await call(oddRequest(BODY, { 'content-length': length })), 411, `content length ${length}`);
  }
  assertRefused(await call(post(BODY, { 'content-length': '65' })), 413, 'a header over');
  assertRefused(await call(post(BODY, { 'content-length': '99999999999999999999' })), 413, 'a header far over');
  assertRefused(await call(oddRequest(`${BODY}${' '.repeat(40)}`, { 'content-length': '41' })), 413, 'the header lies');
  assertRefused(await call(post(`${BODY}${BODY}`)), 413, 'two numbers: 82 bytes');
  // The shape: exactly {"n":"<32 lowercase hex>"}, nothing more, nothing less.
  const bodies = [
    '', 'hello there', '{}', 'null', `"${N}"`, N,
    `{"n":"${N.slice(1)}"}`, // 31
    `{"n":"${N}0"}`, // 33
    `{"n":"${N.toUpperCase()}"}`,
    `{"n":"${N.slice(0, -1)}g"}`,
    `{"n":"${N}","x":1}`,
    `{"x":"${N}"}`,
    `{"N":"${N}"}`,
    `{ "n":"${N}"}`,
    `{"n": "${N}"}`,
    `{"n":"${N}" }`,
    `${BODY}\n`,
    `\n${BODY}`,
    ` ${BODY}`,
    `[${BODY}]`,
    `{"n":"${N.slice(0, -1)}\\u0066"}`, // the same letter, written another way
    `{"n":"${N.slice(0, -1)}é"}`, // non-ASCII
  ];
  for (const body of bodies) assertRefused(await call(post(body)), 400, `body ${JSON.stringify(body)}`);
  assertRefused(await call(post(Uint8Array.from([0xef, 0xbb, 0xbf, ...bytes(BODY)]))), 400, 'a byte-order mark first');
  assertRefused(await call(post(Uint8Array.from([...bytes(BODY).slice(0, -2), 0xff, 0x7d]))), 400, 'bytes that are not text');
  // The one shape is taken.
  assertAnswered(await call(post(BODY)), N, IP);
  assert.equal(bytes(BODY).byteLength <= 64, true);
});

// ---- The answer ----

test('the_answer_is_exact_no_store_and_echoes_the_number', async () => {
  const numbers = [N, '0'.repeat(32), 'f'.repeat(32), 'deadbeef'.repeat(4)];
  for (const n of numbers) {
    const answer = await call(post(`{"n":"${n}"}`));
    assertAnswered(answer, n, IP, n);
    // Nothing but the type and no-store: no cookie, no cross-origin header.
    for (const name of Object.keys(answer.headers)) {
      assert.ok(['cache-control', 'content-type'].includes(name), `no header ${name}`);
    }
  }
});

test('the_address_comes_from_x_real_ip_alone', async () => {
  const others = {
    'x-forwarded-for': '198.51.100.4', 'x-vercel-forwarded-for': '198.51.100.5', forwarded: 'for=198.51.100.6',
    'cf-connecting-ip': '198.51.100.7', 'true-client-ip': '198.51.100.8', 'x-client-ip': '198.51.100.9',
  };
  assertAnswered(await call(post(BODY, others)), N, IP, 'the other headers are not read');
  for (const ip of ['1.1.1.1', '9.9.9.9', '192.0.2.7', '0.0.0.0', '255.255.255.255', '10.0.0.1', '127.0.0.1']) {
    assertAnswered(await call(post(BODY, { ...others, 'x-real-ip': ip })), N, ip, ip);
  }
  // With x-real-ip gone, the others don't stand in for it.
  assertRefused(await call(post(BODY, { ...others, 'x-real-ip': null })), 500, 'only the other headers');
});

test('only_one_ipv4_in_digits_is_answered', async () => {
  const bad = [
    '', ' ', 'unknown', '203.0.113', '203.0.113.9.1', '203.0.113.256', '203.0.113.09', '0203.0.113.9',
    '203.0.113.-1', '203.0.113.9:443', ' 203.0.113.9', '203.0.113.9 ', '203.0.113.9,198.51.100.4',
    '203.0.113.9, 198.51.100.4', '0xcb.0.113.9', '3405803785', '203.0.113.9\t', '203.0.113.９',
    'app.example',
  ];
  for (const ip of bad) assertRefused(await call(oddRequest(BODY, { 'x-real-ip': ip })), 500, `x-real-ip ${JSON.stringify(ip)}`);
  // The header sent twice comes joined: two addresses, refused.
  assertRefused(await call(post(BODY, { 'x-real-ip': [IP, '198.51.100.4'] })), 500, 'two headers');
});

test('ipv6_gives_v6', async () => {
  for (const ip of ['2001:db8::1', '2001:DB8:0:0:0:0:0:1', '::1', '::', '2001:db8::ffff:192.0.2.1', '::ffff:203.0.113.9', 'fe80::1']) {
    assertAnswered(await call(post(BODY, { 'x-real-ip': ip })), N, 'v6', ip);
  }
});

test('no_header_gives_500_and_no_body', async () => {
  assertRefused(await call(post(BODY, { 'x-real-ip': null })), 500, 'no x-real-ip');
});

// ---- The limit ----

test('the_31st_in_a_minute_is_429_and_the_next_minute_is_free', async () => {
  const fn = await fresh();
  const realNow = Date.now;
  let t = Date.UTC(2026, 11, 21, 12, 0, 10);
  Date.now = () => t;
  try {
    for (let i = 0; i < 30; i++) {
      assertAnswered(await call(post(), fn), N, IP, `request ${i + 1}`);
      t += 1000;
    }
    assertRefused(await call(post(), fn), 429, 'the 31st');
    t += 60_000;
    assertAnswered(await call(post(), fn), N, IP, 'the next minute');
  } finally {
    Date.now = realNow;
  }
});

test('refused_requests_do_not_count_toward_the_limit', async () => {
  const fn = await fresh();
  const realNow = Date.now;
  Date.now = () => Date.UTC(2026, 11, 21, 12, 0, 10);
  try {
    for (let round = 0; round < 3; round++) {
      for (const [what, request, status] of REFUSALS()) assertRefused(await call(request, fn), status, what);
    }
    for (let i = 0; i < 30; i++) assertAnswered(await call(post(), fn), N, IP, `request ${i + 1}`);
    assertRefused(await call(post(), fn), 429, 'the 31st');
  } finally {
    Date.now = realNow;
  }
});

// ---- Nothing kept, nothing told, nothing sent ----

test('every_refusal_has_an_empty_body_and_no_store', async () => {
  for (const [what, request, status] of REFUSALS()) assertRefused(await call(request), status, what);
});

test('nothing_is_logged_and_nothing_is_sent', async () => {
  const fn = await fresh();
  const real = {};
  let calls = 0;
  for (const name of Object.keys(console)) {
    if (typeof console[name] !== 'function') continue;
    real[name] = console[name];
    console[name] = () => { calls += 1; };
  }
  try {
    await call(post(), fn);
    await call(post(BODY, { 'x-real-ip': '2001:db8::1' }), fn);
    await call(post(BODY, { 'x-real-ip': null }), fn);
    await call(oddRequest(BODY, { 'x-real-ip': 'unknown' }), fn);
    for (const [, request] of REFUSALS()) await call(request, fn);
  } finally {
    Object.assign(console, real);
  }
  assert.equal(calls, 0, 'nothing is logged');
  assert.equal(fetched, 0, 'no request is made');
});

test('the_file_imports_nothing_and_exports_only_default', async () => {
  const source = readFileSync(FILE, 'utf8');
  assert.equal(source.match(/^\s*import[\s{*'"]/m), null, 'no import statement');
  assert.equal(source.match(/\bimport\s*\(/), null, 'no import()');
  assert.equal(source.match(/import\.meta/), null, 'no import.meta');
  assert.equal(source.match(/\brequire\s*\(/), null, 'no require');
  assert.equal(source.match(/\bconsole\b/), null, 'no console');
  assert.equal(source.match(/(?<!async )\bfetch\s*\(/), null, 'no fetch but its own method');
  assert.equal(source.match(/^await\b/m), null, 'no top-level await');
  // The host's header is read in one place, and no other address header is named.
  assert.equal(source.match(/headers\.get\('x-real-ip'\)/g)?.length, 1, 'x-real-ip read once');
  for (const other of ['x-forwarded-for', 'x-vercel-forwarded-for', 'forwarded']) {
    assert.equal(source.includes(`get('${other}')`), false, `does not read ${other}`);
  }
  const exports = [...source.matchAll(/^\s*export\b.*$/gm)].map((m) => m[0].trim());
  assert.equal(exports.length, 1, 'one export');
  assert.match(exports[0], /^export default \{$/);
  const module = await import(`${FILE.href}?keys=1`);
  assert.deepEqual(Object.keys(module), ['default']);
  assert.deepEqual(Object.keys(module.default), ['fetch']);
});
