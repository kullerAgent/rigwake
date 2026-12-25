// The relay, wake/app/api/relay.js: the small function on the app's own site that takes the
// Screen page's sealed message, or the wake app's signed command, and passes it to ntfy.sh.
// Its checks in order, what it sends on, what it hands back, its limit per minute, and that it
// logs nothing and names no channel.
// ntfy.sh is never reached: globalThis.fetch is a stand-in that keeps each call and answers as
// the test says. Nothing listens on a port and nothing touches the network.
// The host, the channels and the messages are made up for the tests.
// Run alone: node --test tests/wake/relay.test.mjs
import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const FILE = new URL('../../wake/app/api/relay.js', import.meta.url);
let loads = 0;
/** A fresh copy of the function: its count per minute starts at nothing. */
async function fresh() {
  loads += 1;
  return (await import(`${FILE.href}?fresh=${loads}`)).default;
}
/** Each test's own copy, so one test's messages don't count toward another's limit. */
let relay = await fresh();

const HOST = 'app.example';
const ORIGIN = `https://${HOST}`;
const URL_ = `${ORIGIN}/api/relay`;
const CHANNEL = 'rws-madeUpChannel_012345-x'; // rws- and 22
const SEALED = `rws1.AbCdEfGh01234-_z.${'Qw3_rT-9'.repeat(8)}`;

// ---- The stand-in ntfy.sh ----

/** Every request the function sent on: { url, init }. */
let sent = [];
/** How the stand-in answers the next request. */
let ntfy = () => new Response('{"id":"made-up","event":"message"}', { status: 200, headers: { 'Content-Type': 'application/json' } });
globalThis.fetch = async (url, init) => {
  sent.push({ url, init });
  return ntfy(url, init);
};

beforeEach(async () => {
  relay = await fresh();
  sent = [];
  ntfy = () => new Response('{"id":"made-up","event":"message"}', { status: 200, headers: { 'Content-Type': 'application/json' } });
});

// ---- Requests as Chrome sends the page's own ----

const bytes = (text) => new TextEncoder().encode(text);

/** ntfy.sh's address for its JSON form: the channel goes in the body, never in the path. */
const NTFY_ROOT = 'https://ntfy.sh/';

/**
 * Checks one outgoing request: the address is ntfy.sh's root, it names no channel, and the
 * body is JSON with exactly a topic and a message, equal to the channel and the sealed text.
 */
function assertSentAs(one, channel, message, what = 'the outgoing request') {
  assert.equal(one.url, NTFY_ROOT, `${what}: the address is ntfy.sh's root`);
  assert.equal(String(one.url).includes(channel), false, `${what}: the address names no channel`);
  assert.equal(String(one.url).includes(channel.slice(4)), false, `${what}: not even in part`);
  assert.equal(typeof one.init.body, 'string', `${what}: the body is text`);
  const parsed = JSON.parse(one.init.body);
  assert.deepEqual(Object.keys(parsed).sort(), ['message', 'topic'], `${what}: a topic and a message, nothing else`);
  assert.equal(parsed.topic, channel, `${what}: the topic is the channel`);
  assert.equal(parsed.message, message, `${what}: the message is the sealed text`);
  assert.equal(one.init.body, JSON.stringify({ topic: channel, message }), `${what}: byte for byte`);
}

/**
 * A request as the page sends it, with `changes` to its headers: a value of null leaves that
 * header out. `body` is text or bytes; Content-Length is its real size unless `changes` says.
 */
function post(body = SEALED, changes = {}, { method = 'POST', url = URL_ } = {}) {
  const data = typeof body === 'string' ? bytes(body) : body;
  const base = {
    host: HOST,
    origin: ORIGIN,
    'sec-fetch-site': 'same-origin',
    'content-type': 'text/plain;charset=UTF-8',
    'content-length': String(data.byteLength),
    'x-rws-channel': CHANNEL,
  };
  const headers = new Headers();
  for (const [name, value] of Object.entries({ ...base, ...changes })) {
    if (value === null) continue;
    for (const one of [value].flat()) headers.append(name, one);
  }
  const hasBody = method !== 'GET' && method !== 'HEAD';
  return new Request(url, { method, headers, body: hasBody ? data : undefined });
}

/**
 * A request that Node's own Request can't make (a line break in a header): the few members the
 * function reads, and no more.
 */
function oddRequest(body, headers) {
  const data = bytes(body);
  const all = {
    host: HOST, origin: ORIGIN, 'sec-fetch-site': 'same-origin', 'content-type': 'text/plain;charset=UTF-8',
    'content-length': String(data.byteLength), 'x-rws-channel': CHANNEL, ...headers,
  };
  return {
    method: 'POST',
    url: URL_,
    headers: { get: (name) => (Object.hasOwn(all, name.toLowerCase()) ? all[name.toLowerCase()] : null) },
    arrayBuffer: async () => data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength),
  };
}

/** The function's answer, read: status, every header, and the body as text. */
async function call(request, fn = relay) {
  const response = await fn.fetch(request);
  assert.ok(response instanceof Response, 'the answer is a web Response');
  return { status: response.status, headers: Object.fromEntries(response.headers), text: await response.text() };
}

/** A refusal of the function's own: the status, an empty body, no-store, and nothing sent on. */
function assertRefused(answer, status, what) {
  assert.equal(answer.status, status, what);
  assert.equal(answer.text, '', `${what}: an empty body`);
  assert.equal(answer.headers['cache-control'], 'no-store', what);
  assert.equal(answer.headers['x-rws-by'], 'relay', what);
}

// ---- Every refusal, by the check that makes it ----

const longBody = (size) => `rws1.AbCdEfGh01234-_z.${'x'.repeat(size - 22)}`;

/** Each refusal: [what, the request, the status]. Made on demand: a request's body is read once. */
const REFUSALS = () => [
  ...['GET', 'HEAD', 'PUT', 'DELETE', 'PATCH', 'OPTIONS'].map((method) => [`method ${method}`, post(SEALED, {}, { method }), 405]),
  ['a query', post(SEALED, {}, { url: `${URL_}?x=1` }), 400],
  ['an empty query', post(SEALED, {}, { url: `${URL_}?` }), 400],
  ['origin null', post(SEALED, { origin: 'null' }), 403],
  ['no origin', post(SEALED, { origin: null }), 403],
  ['origin http', post(SEALED, { origin: `http://${HOST}` }), 403],
  ['origin a longer host', post(SEALED, { origin: `https://${HOST}.evil.example` }), 403],
  ['origin another site', post(SEALED, { origin: 'https://other.example' }), 403],
  ['origin with a path', post(SEALED, { origin: `${ORIGIN}/` }), 403],
  ['sec-fetch-site cross-site', post(SEALED, { 'sec-fetch-site': 'cross-site' }), 403],
  ['sec-fetch-site same-site', post(SEALED, { 'sec-fetch-site': 'same-site' }), 403],
  ['sec-fetch-site none', post(SEALED, { 'sec-fetch-site': 'none' }), 403],
  ['no content type', post(SEALED, { 'content-type': null }), 415],
  ['json', post(SEALED, { 'content-type': 'application/json' }), 415],
  ['a form', post(SEALED, { 'content-type': 'application/x-www-form-urlencoded' }), 415],
  ['multipart', post(SEALED, { 'content-type': 'multipart/form-data; boundary=x' }), 415],
  ['html', post(SEALED, { 'content-type': 'text/html' }), 415],
  ['no channel', post(SEALED, { 'x-rws-channel': null }), 400],
  ['a channel sent twice', post(SEALED, { 'x-rws-channel': [CHANNEL, CHANNEL] }), 400],
  ['no content length', post(SEALED, { 'content-length': null }), 411],
  ['a content length over', post(longBody(4097), {}), 413],
  ['a content length that lies', post(longBody(4097), { 'content-length': '100' }), 413],
  ['plain words', post('hello there'), 400],
  ['a short body', post('rws1.short'), 400],
  ['a body with a line break', post(`${SEALED}\n`), 400],
];

test('a_sealed_message_from_the_apps_own_page_is_passed_on', async () => {
  const answer = await call(post());
  assert.equal(answer.status, 200);
  assert.equal(answer.text, '');
  assert.equal(answer.headers['cache-control'], 'no-store');
  assert.equal(answer.headers['x-rws-by'], 'ntfy');
  assert.equal(sent.length, 1);
  assert.equal(sent[0].init.method, 'POST');
  assertSentAs(sent[0], CHANNEL, SEALED);
  // As Chrome sends it, and with no charset: both are text/plain.
  for (const type of ['text/plain;charset=UTF-8', 'text/plain']) {
    assert.equal((await call(post(SEALED, { 'content-type': type }))).status, 200, type);
  }
  // A body of exactly 4,096 bytes is taken.
  assert.equal((await call(post(longBody(4096)))).status, 200);
  assertSentAs(sent.at(-1), CHANNEL, longBody(4096), 'the 4,096-byte message');
});

test('every_passed_message_goes_to_ntfys_root_with_the_channel_in_the_body', async () => {
  const channels = [CHANNEL, 'rws-AAAAAAAAAAAAAAAAAAAAAA', `rws-${'_-'.repeat(11)}`, 'rws-z9Y8x7W6v5U4t3S2r1Q0pO'];
  const messages = [SEALED, longBody(4096), `rws1.AbCdEfGh01234-_z.${'a'.repeat(22)}`];
  for (const channel of channels) {
    for (const message of messages) {
      const what = `${channel} with ${message.length} bytes`;
      const before = sent.length;
      assert.equal((await call(post(message, { 'x-rws-channel': channel }))).status, 200, what);
      assert.equal(sent.length, before + 1, what);
      assertSentAs(sent.at(-1), channel, message, what);
    }
  }
  // The full 4,096 bytes arrive whole: no byte is lost or added.
  const full = sent.find((one) => JSON.parse(one.init.body).message.length === 4096);
  assert.ok(full, 'a 4,096-byte message was sent on');
  assert.equal(bytes(JSON.parse(full.init.body).message).byteLength, 4096);
  // No outgoing address, of any message, names any channel.
  for (const one of sent) {
    assert.equal(one.url, NTFY_ROOT);
    for (const channel of channels) assert.equal(one.url.includes(channel.slice(4)), false, channel);
  }
});

test('only_the_body_a_json_type_and_firebase_no_go_to_ntfy', async () => {
  const extra = {
    'x-title': 'A title', 'x-email': 'someone@example.com', 'x-call': 'yes', 'x-attach': 'https://other.example/a',
    'x-delay': '10m', authorization: 'Bearer made-up', cookie: 'a=b', 'x-forwarded-for': '192.0.2.1',
    firebase: 'yes', 'x-firebase': 'yes',
  };
  const answer = await call(post(SEALED, extra));
  assert.equal(answer.status, 200);
  assert.equal(sent.length, 1);
  const { url, init } = sent[0];
  assertSentAs(sent[0], CHANNEL, SEALED);
  assert.deepEqual(Object.keys(init).sort(), ['body', 'headers', 'method', 'redirect', 'signal']);
  // The function's own fixed headers, and no others: a JSON type, and ntfy.sh is told not to
  // pass the message on to Firebase, whatever the caller sent.
  assert.deepEqual(init.headers, { 'Content-Type': 'application/json', Firebase: 'no' });
  for (const value of Object.values(extra)) {
    assert.equal(JSON.stringify(init.headers).includes(value), false, value);
    assert.equal(url.includes(value), false, value);
    assert.equal(init.body.includes(value), false, value);
  }
});

test('the_outgoing_request_follows_no_redirect_and_has_a_time_limit', async () => {
  const real = AbortSignal.timeout;
  const asked = [];
  const made = [];
  AbortSignal.timeout = (ms) => {
    asked.push(ms);
    const signal = real.call(AbortSignal, ms);
    made.push(signal);
    return signal;
  };
  try {
    await call(post());
  } finally {
    AbortSignal.timeout = real;
  }
  assert.equal(sent[0].init.redirect, 'manual');
  assert.ok(sent[0].init.signal instanceof AbortSignal);
  assert.deepEqual(asked, [4000], 'at most 4 s: the page waits 5');
  assert.equal(made.length, 1);
  assert.ok(sent[0].init.signal === made[0], 'the very signal the time limit made');
});

test('every_method_but_post_is_405', async () => {
  for (const method of ['GET', 'HEAD', 'PUT', 'DELETE', 'PATCH', 'OPTIONS']) {
    const answer = await call(post(SEALED, {}, { method }));
    assertRefused(answer, 405, method);
    assert.equal(answer.headers.allow, 'POST', method);
  }
  assert.equal(sent.length, 0);
});

test('a_query_is_refused', async () => {
  for (const url of [`${URL_}?x=1`, `${URL_}?`, `${URL_}?${CHANNEL}`]) assertRefused(await call(post(SEALED, {}, { url })), 400, url);
  assert.equal(sent.length, 0);
});

test('another_sites_origin_is_refused', async () => {
  const origins = [
    'null', `http://${HOST}`, `https://${HOST}.evil.example`, `https://${HOST}evil.example`, `https://evil.${HOST}`,
    'https://other.example', `${ORIGIN}/`, `${ORIGIN}/api`, `${ORIGIN}:8443`, 'https://', '',
    // The own origin in upper case, and with the default port while Host has none.
    'HTTPS://APP.EXAMPLE', `${ORIGIN}:443`,
  ];
  for (const origin of origins) assertRefused(await call(post(SEALED, { origin })), 403, `origin ${origin}`);
  assertRefused(await call(post(SEALED, { origin: null })), 403, 'no origin');
  // The own origin sent twice: the joined value matches nothing.
  assertRefused(await call(post(SEALED, { origin: [ORIGIN, ORIGIN] })), 403, 'origin sent twice');
  // A foreign origin, with forwarding headers that name the own host or the foreign one: they
  // are not read.
  for (const forwarded of [
    { 'x-forwarded-host': HOST }, { forwarded: `host=${HOST}` },
    { 'x-forwarded-host': 'other.example' }, { forwarded: 'host=other.example' },
  ]) {
    const what = `a foreign origin with ${JSON.stringify(forwarded)}`;
    assertRefused(await call(post(SEALED, { origin: 'https://other.example', ...forwarded })), 403, what);
  }
  // The Host header names another site, and so does the address: no match either way.
  assertRefused(await call(post(SEALED, { host: 'other.example' }, { url: 'https://other2.example/api/relay' })), 403, 'neither host');
  assert.equal(sent.length, 0);
  // Either match passes: the Host header's, or the address's own host.
  assert.equal((await call(post(SEALED, { host: null }))).status, 200, "the address's host, no Host header");
  assert.equal((await call(post(SEALED, { host: 'inner.example' }))).status, 200, "the address's host, another Host header");
  assert.equal((await call(post(SEALED, {}, { url: 'https://inner.example/api/relay' }))).status, 200, "the Host header's");
});

test('sec_fetch_site_other_than_same_origin_is_refused', async () => {
  for (const site of ['cross-site', 'same-site', 'none', 'same-origin, cross-site', 'SAME-ORIGIN', '']) {
    assertRefused(await call(post(SEALED, { 'sec-fetch-site': site })), 403, `sec-fetch-site ${site}`);
  }
  assert.equal(sent.length, 0);
});

test('a_request_with_no_sec_fetch_site_and_the_right_origin_passes', async () => {
  const answer = await call(post(SEALED, { 'sec-fetch-site': null }));
  assert.equal(answer.status, 200);
  assert.equal(sent.length, 1);
});

test('only_text_plain_is_taken', async () => {
  for (const type of [null, 'application/json', 'application/x-www-form-urlencoded', 'multipart/form-data; boundary=x', 'text/html', 'application/octet-stream', '']) {
    assertRefused(await call(post(SEALED, { 'content-type': type })), 415, `content type ${type}`);
  }
  assert.equal(sent.length, 0);
});

test('only_a_screen_channel_name_is_taken', async () => {
  const names = [
    CHANNEL.slice(0, -1), // too short
    `${CHANNEL}x`, // too long
    `rwx-${CHANNEL.slice(4)}`, // another prefix
    `RWS-${CHANNEL.slice(4)}`,
    `${CHANNEL.slice(0, -1)}/`, // a slash
    `${CHANNEL.slice(0, -1)}.`, // a dot
    `${CHANNEL.slice(0, -3)}%2F`,
    `${CHANNEL.slice(0, 10)} ${CHANNEL.slice(11)}`, // a space
    `${CHANNEL.slice(0, -2)}?x`,
    `${CHANNEL.slice(0, -2)}#x`,
    'rws-dev-test',
    `../${CHANNEL.slice(3)}`,
  ];
  for (const name of names) assertRefused(await call(post(SEALED, { 'x-rws-channel': name })), 400, `channel ${name}`);
  assertRefused(await call(post(SEALED, { 'x-rws-channel': null })), 400, 'no channel');
  assertRefused(await call(post(SEALED, { 'x-rws-channel': [CHANNEL, CHANNEL] })), 400, 'a channel sent twice');
  // A line break, at the end and in the middle: Node's Request refuses to carry one, so these
  // come in a stand-in request.
  for (const name of [`${CHANNEL}\n`, `${CHANNEL.slice(0, 10)}\n${CHANNEL.slice(11)}`]) {
    assertRefused(await call(oddRequest(SEALED, { 'x-rws-channel': name })), 400, 'a line break');
  }
  assert.equal(sent.length, 0);
  // The stand-in request passes when nothing in it is odd.
  assert.equal((await call(oddRequest(SEALED, {}))).status, 200);
});

test('a_body_over_4096_is_413', async () => {
  // By its Content-Length, before the body is read.
  assertRefused(await call(post(longBody(4097))), 413, 'over by the header');
  assertRefused(await call(post(SEALED, { 'content-length': '4097' })), 413, 'a header over');
  assertRefused(await call(post(SEALED, { 'content-length': '99999999999999999999' })), 413, 'a header far over');
  // By its real size, when the header lies.
  assertRefused(await call(post(longBody(4097), { 'content-length': '100' })), 413, 'the header lies');
  assertRefused(await call(oddRequest(longBody(5000), { 'content-length': '4096' })), 413, 'the header lies by a little');
  assert.equal(sent.length, 0);
});

test('no_content_length_is_411', async () => {
  assertRefused(await call(post(SEALED, { 'content-length': null })), 411, 'no content length');
  for (const length of ['', 'abc', '-1', '1.5', '0x10', ' ', '+12']) {
    assertRefused(await call(oddRequest(SEALED, { 'content-length': length })), 411, `content length ${length}`);
  }
  assert.equal(sent.length, 0);
});

test('a_body_that_is_not_a_sealed_message_is_refused', async () => {
  const tail = 'Qw3_rT-9'.repeat(4);
  const bodies = [
    'hello there', // plain words
    '{"y":"start","sid":"x"}', // JSON
    '', // an empty body
    `rws2.AbCdEfGh01234-_z.${tail}`, // a wrong prefix
    `RWS1.AbCdEfGh01234-_z.${tail}`,
    `rws1.AbCdEfGh01234-_.${tail}`, // a short nonce
    `rws1.AbCdEfGh01234-_zz.${tail}`, // a long nonce
    `rws1.AbCdEfGh01234-_z.${'a'.repeat(21)}`, // a short tail
    `rws1.AbCdEfGh01234-_z.${tail}\n`, // a line break at the end
    `rws1.AbCdEfGh01234-_z.${tail.slice(0, 16)}\n${tail.slice(16)}`, // and in the middle
    `\nrws1.AbCdEfGh01234-_z.${tail}`,
    `rws1.AbCdEfGh01234-_z.${tail}é`, // non-ASCII
    `rws1.AbCdEfGh01234-_z.${tail}+/=`, // base64, not base64url
    `rws1.AbCdEfGh01234-_z.${tail}.more`,
    ` ${SEALED}`,
    `${SEALED} `,
  ];
  for (const body of bodies) assertRefused(await call(post(body)), 400, `body ${JSON.stringify(body)}`);
  // Bytes that are not UTF-8 at all.
  const broken = Uint8Array.from([...bytes(SEALED), 0xff, 0xfe]);
  assertRefused(await call(post(broken)), 400, 'bytes that are not text');
  // A UTF-8 byte-order mark before a good sealed message: it stays in the text, and the shape
  // refuses it.
  const marked = Uint8Array.from([0xef, 0xbb, 0xbf, ...bytes(SEALED)]);
  assertRefused(await call(post(marked)), 400, 'a byte-order mark first');
  assert.equal(sent.length, 0);
});

test('a_refusal_sends_nothing_to_ntfy', async () => {
  for (const [what, request, status] of REFUSALS()) {
    const before = sent.length;
    assertRefused(await call(request), status, what);
    assert.equal(sent.length, before, `${what}: nothing is sent on`);
  }
  assert.equal(sent.length, 0);
});

// The relay's address at ntfy.sh is shared with strangers, so ntfy's daily limit there is not
// this phone's: a 429 comes back with no code, and the page waits a minute, never a day.
test('ntfys_429_comes_back_empty_whatever_its_code', async () => {
  const bodies = [
    '{"code":42908}',
    '{"code":42901}',
    JSON.stringify({ code: 42908, http: 429, error: 'limit reached', link: 'https://docs.example/limits' }),
    JSON.stringify({ code: 42901, http: 429, error: 'limit reached', link: 'https://docs.example/limits' }),
    'Too many requests', '', '{"code":"42908"}', '{"code":1.5}', '[42908]', 'null', '{"error":"x"}',
  ];
  for (const body of bodies) {
    ntfy = () => new Response(body, {
      status: 429, headers: { 'Content-Type': 'application/json', 'Access-Control-Allow-Origin': '*', 'Set-Cookie': 'a=b' },
    });
    const answer = await call(post());
    assert.equal(answer.status, 429, body);
    assert.equal(answer.text, '', body);
    assert.equal(answer.headers['content-type'], undefined, body);
    assert.equal(answer.headers['x-rws-by'], 'ntfy', body);
    assert.equal(answer.headers['cache-control'], 'no-store', body);
    assert.equal(answer.headers['set-cookie'], undefined, body);
    assert.equal(answer.headers['access-control-allow-origin'], undefined, body);
  }
});

test('a_429_whose_body_never_ends_is_answered_at_once', async () => {
  let pulls = 0;
  let cancelled = false;
  ntfy = () => new Response(new ReadableStream({
    // Nothing is ever given and the stream never closes: whoever reads it waits for ever.
    pull() {
      pulls += 1;
      return new Promise(() => {});
    },
    cancel() {
      cancelled = true;
    },
  }, { highWaterMark: 0 }), { status: 429 });
  // A guard against a hang: it fires only when the function reads the body, and is cleared at
  // once when it answers.
  let guard;
  const hung = new Promise((resolve) => { guard = setTimeout(resolve, 2000, 'hung'); });
  let response;
  try {
    response = await Promise.race([relay.fetch(post()), hung]);
  } finally {
    clearTimeout(guard);
  }
  assert.notEqual(response, 'hung', 'the function answered without reading the body');
  assert.equal(response.status, 429);
  assert.equal(await response.text(), '');
  assert.equal(response.headers.get('x-rws-by'), 'ntfy');
  assert.equal(pulls, 0, "ntfy's body is not read");
  assert.equal(cancelled, true, "ntfy's body is let go");
});

test('ntfys_other_statuses_come_back_with_an_empty_body', async () => {
  for (const status of [400, 403, 413, 500, 507]) {
    ntfy = () => new Response(`{"code":${status}01,"error":"made up"}`, {
      status, headers: { 'Content-Type': 'application/json', 'Access-Control-Allow-Origin': '*' },
    });
    const answer = await call(post());
    assert.equal(answer.status, status);
    assert.equal(answer.text, '', String(status));
    assert.equal(answer.headers['x-rws-by'], 'ntfy', String(status));
    assert.equal(answer.headers['cache-control'], 'no-store', String(status));
    assert.equal(answer.headers['access-control-allow-origin'], undefined, String(status));
  }
  // Any 2xx is a 200.
  for (const status of [201, 202, 204]) {
    ntfy = () => new Response(null, { status });
    const answer = await call(post());
    assert.equal(answer.status, 200, String(status));
    assert.equal(answer.headers['x-rws-by'], 'ntfy');
  }
});

test('a_3xx_a_throw_and_a_timeout_are_502', async () => {
  const failures = {
    'a 302': () => new Response(null, { status: 302, headers: { Location: 'https://other.example/' } }),
    'a 301': () => new Response(null, { status: 301, headers: { Location: 'https://other.example/' } }),
    'a 304': () => new Response(null, { status: 304 }),
    'an opaque answer': () => Response.error(),
    'a throw': () => { throw new TypeError('fetch failed'); },
    'a timeout': () => { throw new DOMException('The operation was aborted due to timeout', 'TimeoutError'); },
    'an abort': () => { throw new DOMException('This operation was aborted', 'AbortError'); },
  };
  for (const [what, answerWith] of Object.entries(failures)) {
    ntfy = answerWith;
    const answer = await call(post());
    assertRefused(answer, 502, what);
  }
  assert.equal(sent.length, Object.keys(failures).length);
});

test('the_31st_message_in_a_minute_is_429_and_the_next_minute_is_free', async () => {
  const fn = await fresh();
  const realNow = Date.now;
  let t = Date.UTC(2026, 11, 18, 12, 0, 10);
  Date.now = () => t;
  try {
    for (let i = 0; i < 30; i++) {
      assert.equal((await call(post(), fn)).status, 200, `message ${i + 1}`);
      t += 1000;
    }
    const over = await call(post(), fn);
    assertRefused(over, 429, 'the 31st');
    assert.equal(sent.length, 30, 'the 31st is not sent on');
    // The next minute is free.
    t += 60_000;
    assert.equal((await call(post(), fn)).status, 200, 'the next minute');
    assert.equal(sent.length, 31);
  } finally {
    Date.now = realNow;
  }
});

test('refused_requests_do_not_count_toward_the_limit', async () => {
  const fn = await fresh();
  const realNow = Date.now;
  const t = Date.UTC(2026, 11, 18, 12, 0, 10);
  Date.now = () => t;
  try {
    for (let round = 0; round < 3; round++) {
      for (const [what, request, status] of REFUSALS()) assertRefused(await call(request, fn), status, what);
    }
    for (let i = 0; i < 30; i++) assert.equal((await call(post(), fn)).status, 200, `message ${i + 1}`);
    assertRefused(await call(post(), fn), 429, 'the 31st');
  } finally {
    Date.now = realNow;
  }
});

test('nothing_is_logged', async () => {
  const fn = await fresh();
  const real = {};
  let calls = 0;
  for (const name of Object.keys(console)) {
    if (typeof console[name] !== 'function') continue;
    real[name] = console[name];
    console[name] = () => { calls += 1; };
  }
  try {
    await call(post(), fn); // a pass
    for (const [, request] of REFUSALS()) await call(request, fn); // every refusal
    await call(oddRequest(SEALED, { 'x-rws-channel': `${CHANNEL}\n` }), fn);
    ntfy = () => { throw new TypeError('fetch failed'); }; // ntfy can't be reached
    await call(post(), fn);
    ntfy = () => new Response('{"code":42908}', { status: 429 }); // and its limits
    await call(post(), fn);
    ntfy = () => new Response('', { status: 500 });
    await call(post(), fn);
    ntfy = () => new Response(null, { status: 302 });
    await call(post(), fn);
  } finally {
    Object.assign(console, real);
  }
  assert.equal(calls, 0);
});

test('no_answer_has_a_body_a_cors_header_or_names_the_channel', async () => {
  const answers = [];
  const keep = async (request) => answers.push(await call(request));
  await keep(post());
  for (const [, request] of REFUSALS()) await keep(request);
  for (const status of [200, 201, 302, 400, 403, 413, 429, 500, 507]) {
    ntfy = () => new Response(`{"code":42908,"topic":"${CHANNEL}"}`, {
      status, headers: { 'Content-Type': 'application/json', 'Access-Control-Allow-Origin': '*', 'X-Topic': CHANNEL },
    });
    await keep(post());
  }
  ntfy = () => { throw new TypeError(`fetch failed for ${CHANNEL}`); };
  await keep(post());
  for (const answer of answers) {
    // Every status, refusals and passes alike: an empty body, and no type for one.
    assert.equal(answer.text, '', `${answer.status}: no body`);
    assert.equal(answer.headers['content-type'], undefined, `${answer.status}: no content type`);
    for (const [name, value] of Object.entries(answer.headers)) {
      assert.equal(name.startsWith('access-control-'), false, name);
      assert.equal(value.includes(CHANNEL), false, name);
      assert.equal(value.includes(CHANNEL.slice(4)), false, name);
    }
    assert.equal(answer.text.includes(CHANNEL.slice(4)), false, 'the body names no channel');
  }
});

test('the_file_imports_nothing_and_exports_only_default', async () => {
  const source = readFileSync(FILE, 'utf8');
  assert.equal(source.match(/^\s*import[\s{*'"]/m), null, 'no import statement');
  assert.equal(source.match(/\bimport\s*\(/), null, 'no import()');
  assert.equal(source.match(/import\.meta/), null, 'no import.meta');
  assert.equal(source.match(/\brequire\s*\(/), null, 'no require');
  assert.equal(source.match(/\bconsole\b/), null, 'no console');
  assert.equal(source.match(/^await\b/m), null, 'no top-level await');
  const exports = [...source.matchAll(/^\s*export\b.*$/gm)].map((m) => m[0].trim());
  assert.equal(exports.length, 1, 'one export');
  assert.match(exports[0], /^export default \{$/);
  const module = await import(`${FILE.href}?keys=1`);
  assert.deepEqual(Object.keys(module), ['default']);
  assert.equal(typeof module.default.fetch, 'function');
  assert.deepEqual(Object.keys(module.default), ['fetch']);
});

// ---- The wake app's signed commands ----

// Since 2026-12-19 the wake app publishes here too: a wake channel, rw- and 22, with a signed
// command of the one shape the box reads. Each kind of channel takes only its own kind of message.

const WAKE = 'rw-madeUpWakeChannel_0123'; // rw- and 22
/** The box's own test vectors (TestVectors.h): status, on and off, as the app signs them. */
const COMMANDS = [
  '{"v":1,"c":"status","t":1731530000,"n":"9f2c4e1a0b7d3c58","s":"52e30aaf56f0f38c54eaf8b43e068deac4c110c919d2d8e02bf1f7d29a034a12"}',
  '{"v":1,"c":"on","t":1731530060,"n":"0011223344556677","s":"b9d405c124e20af32366bed24cbbac3343afaf3d5557deedb9dcbc8b1c2bcaff"}',
  '{"v":1,"c":"off","t":1731530120,"n":"8899aabbccddeeff","s":"e23ec0b4a5abc8b85007e316dbf3e46aab5689c92fe6b2dcd0808b6f38b98d3a"}',
];
const COMMAND = COMMANDS[1];
/** A request as the wake app sends it: its command channel in the header. */
const wake = (body = COMMAND, changes = {}) => post(body, { 'x-rws-channel': WAKE, ...changes });

test('a_signed_command_from_the_wake_app_is_passed_on', async () => {
  for (const command of COMMANDS) {
    const answer = await call(wake(command));
    assert.equal(answer.status, 200, command);
    assert.equal(answer.text, '', command);
    assert.equal(answer.headers['cache-control'], 'no-store', command);
    assert.equal(answer.headers['x-rws-by'], 'ntfy', command);
    const one = sent.at(-1);
    assertSentAs(one, WAKE, command, command);
    assert.equal(one.init.method, 'POST');
    assert.deepEqual(one.init.headers, { 'Content-Type': 'application/json', Firebase: 'no' });
    assert.equal(one.init.redirect, 'manual');
  }
  assert.equal(sent.length, 3);
});

test('what_the_wake_apps_signCommand_writes_is_passed_on', async () => {
  const { importKey, signCommand } = await import(new URL('../../wake/app/logic.js', import.meta.url).href);
  const key = await importKey(Uint8Array.from({ length: 32 }, (_, i) => i));
  const times = [1, 9, 10, 1731530000, Math.floor(Date.now() / 1000), 999_999_999_999];
  for (const kind of ['status', 'on', 'off']) {
    for (const t of times) {
      const body = await signCommand(key, kind, t, '0123456789abcdef');
      const before = sent.length;
      assert.equal((await call(wake(body))).status, 200, body);
      assert.equal(sent.length, before + 1, body);
      assertSentAs(sent.at(-1), WAKE, body, body);
    }
  }
});

test('only_a_wake_channel_name_is_taken_for_a_command', async () => {
  const names = [
    WAKE.slice(0, -1), // too short
    `${WAKE}x`, // too long
    `RW-${WAKE.slice(3)}`,
    `rw_${WAKE.slice(3)}`,
    `rwx${WAKE.slice(3)}`,
    `${WAKE.slice(0, -1)}/`, // a slash
    `${WAKE.slice(0, -1)}.`, // a dot
    `${WAKE.slice(0, -3)}%2F`,
    `${WAKE.slice(0, 10)} ${WAKE.slice(11)}`, // a space
    `${WAKE.slice(0, -2)}?x`,
    `${WAKE.slice(0, -2)}#x`,
    'rw-dev-test',
    `../${WAKE.slice(3)}`,
    `rw-${'a'.repeat(21)}é`,
  ];
  for (const name of names) assertRefused(await call(wake(COMMAND, { 'x-rws-channel': name })), 400, `channel ${name}`);
  assertRefused(await call(wake(COMMAND, { 'x-rws-channel': [WAKE, WAKE] })), 400, 'a channel sent twice');
  assertRefused(await call(wake(COMMAND, { 'x-rws-channel': null })), 400, 'no channel');
  for (const name of [`${WAKE}\n`, `${WAKE.slice(0, 10)}\n${WAKE.slice(11)}`]) {
    assertRefused(await call(oddRequest(COMMAND, { 'x-rws-channel': name })), 400, 'a line break');
  }
  assert.equal(sent.length, 0);
  assert.equal((await call(oddRequest(COMMAND, { 'x-rws-channel': WAKE }))).status, 200);
});

test('each_kind_of_channel_takes_only_its_own_kind_of_message', async () => {
  assertRefused(await call(wake(SEALED)), 400, 'a sealed message on a wake channel');
  assertRefused(await call(wake(longBody(4096))), 400, 'a long sealed message on a wake channel');
  for (const command of COMMANDS) assertRefused(await call(post(command)), 400, `a command on a Screen channel: ${command}`);
  assertRefused(await call(post(COMMAND, { 'x-rws-channel': `rws-${WAKE.slice(3)}` })), 400, 'a Screen channel with the same tail');
  assert.equal(sent.length, 0);
  // Each passes on its own kind of channel.
  assert.equal((await call(post())).status, 200);
  assert.equal((await call(wake())).status, 200);
  assertSentAs(sent[0], CHANNEL, SEALED, 'the sealed message');
  assertSentAs(sent[1], WAKE, COMMAND, 'the command');
});

test('a_body_that_is_not_a_signed_command_is_refused', async () => {
  const T = '"t":1731530060';
  const N = '0011223344556677';
  const S = 'b9d405c124e20af32366bed24cbbac3343afaf3d5557deedb9dcbc8b1c2bcaff';
  const swap = (from, to) => COMMAND.replace(from, to);
  const bodies = [
    'hello there', '', '{}', 'null', '[]', '{"v":1}',
    swap('"c":"on"', '"c":"reboot"'), // a kind the box doesn't know
    swap('"c":"on"', '"c":"ON"'),
    swap('"c":"on"', '"c":""'),
    swap('"c":"on"', '"c":"o\\u006e"'), // the same word, written another way
    swap('"c":"on"', '"c":"ön"'), // non-ASCII
    swap('"v":1', '"v":2'),
    swap('"v":1', '"v":"1"'),
    swap('"v":1', '"v":1.0'),
    swap(T, '"t":"1731530060"'),
    swap(T, '"t":0'),
    swap(T, '"t":-1731530060'),
    swap(T, '"t":01731530060'),
    swap(T, '"t":1731530060.5'),
    swap(T, '"t":1.73153006e9'),
    swap(T, '"t":1731530060000'), // milliseconds, 13 digits
    swap(N, N.slice(1)), // a short nonce
    swap(N, `${N}0`), // a long nonce
    swap(N, '00112233445566AA'), // upper case
    swap(N, '001122334455667g'),
    swap(S, S.slice(1)), // a short signature
    swap(S, `${S}0`), // a long signature
    swap(S, S.toUpperCase()),
    swap('}', ',"x":1}'), // a field more
    swap('}', ',"c":"off"}'), // a field twice
    `{"v":1,"c":"on",${T},"n":"${N}"}`, // a field less
    `{"c":"on","v":1,${T},"n":"${N}","s":"${S}"}`, // another order
    JSON.stringify(JSON.parse(COMMAND), null, 1), // spaces and line breaks
    COMMAND.replaceAll(',', ', '),
    swap('{', '{ '), // one space, at one spot each
    swap('"v":1,', '"v":1, '),
    swap('"c":', '"c" :'),
    swap(T, '"t": 1731530060'),
    swap('"}', '" }'),
    swap(T, '"t":+1731530060'),
    `${COMMAND}\n`, // a line break at the end
    `\n${COMMAND}`,
    ` ${COMMAND}`,
    `${COMMAND} `,
    `${COMMAND}${COMMAND}`, // two
    `[${COMMAND}]`,
  ];
  for (const body of bodies) assertRefused(await call(wake(body)), 400, `body ${JSON.stringify(body)}`);
  const marked = Uint8Array.from([0xef, 0xbb, 0xbf, ...bytes(COMMAND)]);
  assertRefused(await call(wake(marked)), 400, 'a byte-order mark first');
  const broken = Uint8Array.from([...bytes(COMMAND), 0xff, 0xfe]);
  assertRefused(await call(wake(broken)), 400, 'bytes that are not text');
  assert.equal(sent.length, 0);
});

test('the_same_checks_guard_a_command', async () => {
  const refusals = [
    ['method GET', post(COMMAND, { 'x-rws-channel': WAKE }, { method: 'GET' }), 405],
    ['a query', post(COMMAND, { 'x-rws-channel': WAKE }, { url: `${URL_}?x=1` }), 400],
    ['no origin', wake(COMMAND, { origin: null }), 403],
    ['origin another site', wake(COMMAND, { origin: 'https://other.example' }), 403],
    ['sec-fetch-site cross-site', wake(COMMAND, { 'sec-fetch-site': 'cross-site' }), 403],
    ['json', wake(COMMAND, { 'content-type': 'application/json' }), 415],
    ['no content length', wake(COMMAND, { 'content-length': null }), 411],
    ['a content length over', wake(COMMAND, { 'content-length': '4097' }), 413],
  ];
  for (const [what, request, status] of refusals) assertRefused(await call(request), status, what);
  assert.equal(sent.length, 0);
});

test('the_minutes_limit_counts_both_kinds_together', async () => {
  const fn = await fresh();
  const realNow = Date.now;
  const t = Date.UTC(2026, 11, 19, 12, 0, 10);
  Date.now = () => t;
  try {
    for (let i = 0; i < 15; i++) {
      assert.equal((await call(post(), fn)).status, 200, `sealed message ${i + 1}`);
      assert.equal((await call(wake(), fn)).status, 200, `command ${i + 1}`);
    }
    assertRefused(await call(wake(), fn), 429, 'the 31st, a command');
    assertRefused(await call(post(), fn), 429, 'the 32nd, a sealed message');
    assert.equal(sent.length, 30);
  } finally {
    Date.now = realNow;
  }
});

test('a_commands_answer_is_empty_has_no_cors_header_and_names_no_channel', async () => {
  const answers = [];
  for (const status of [200, 403, 429, 500]) {
    ntfy = () => new Response(`{"code":42908,"topic":"${WAKE}"}`, {
      status, headers: { 'Content-Type': 'application/json', 'Access-Control-Allow-Origin': '*', 'X-Topic': WAKE },
    });
    const answer = await call(wake());
    assert.equal(answer.status, status);
    answers.push(answer);
  }
  answers.push(await call(wake('nonsense')));
  for (const answer of answers) {
    assert.equal(answer.text, '', `${answer.status}: no body`);
    assert.equal(answer.headers['content-type'], undefined, `${answer.status}: no content type`);
    for (const [name, value] of Object.entries(answer.headers)) {
      assert.equal(name.startsWith('access-control-'), false, name);
      assert.equal(value.includes(WAKE.slice(3)), false, name);
    }
  }
});
