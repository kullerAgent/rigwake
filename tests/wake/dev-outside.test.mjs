// The stand-in for the outside function, wake/tools/dev-outside.mjs: only its own path, the real
// function behind it with the caller's loopback address, and its modes.
// Each test starts it on a free port of 127.0.0.1 and stops it at the end. Nothing else is reached.
// Run alone: node --test tests/wake/dev-outside.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer, request } from 'node:http';
import { createDevOutside } from '../../wake/tools/dev-outside.mjs';

const N = '0123456789abcdef0123456789abcdef';
const BODY = `{"n":"${N}"}`;

/** Starts the stand-in on a free port of this PC's loopback address. */
async function start(options) {
  const dev = createDevOutside(options);
  const server = createServer((req, res) => {
    if (!dev.handle(req, res)) { res.writeHead(404); res.end('not ours'); }
  });
  await new Promise((resolve) => { server.listen(0, '127.0.0.1', resolve); });
  const stop = () => {
    dev.close();
    server.closeAllConnections();
    return new Promise((resolve) => { server.close(resolve); });
  };
  return { port: server.address().port, stop };
}

/** One request. Resolves with the status, the headers and the whole body. */
function call(port, method, path, { body, headers } = {}) {
  return new Promise((resolve, reject) => {
    const all = { ...(body === undefined ? {} : { 'Content-Type': 'text/plain', 'Content-Length': Buffer.byteLength(body) }), ...headers };
    for (const [name, value] of Object.entries(all)) if (value === null) delete all[name];
    const req = request({ host: '127.0.0.1', port, method, path, headers: all }, (res) => {
      let text = '';
      res.setEncoding('utf8');
      res.on('data', (chunk) => { text += chunk; });
      res.on('end', () => resolve({ status: res.statusCode, text, headers: res.headers }));
    });
    req.on('error', reject);
    req.end(body);
  });
}

const ask = (port, headers) => call(port, 'POST', '/dev-outside', { body: BODY, headers });
const mode = (port, word, headers) => call(port, 'POST', `/dev-outside/mode/${word}`, { headers });

test('it_serves_only_its_own_path', async () => {
  const { port, stop } = await start();
  try {
    for (const path of ['/', '/index.html', '/dev-outsidex', '/dev-outside.js', '/api/outside', '/dev-ntfy/rws-test']) {
      assert.equal((await call(port, 'POST', path, { body: BODY })).text, 'not ours', path);
    }
    for (const path of ['/dev-outside/', '/dev-outside/x', '/dev-outside/mode', '/dev-outside/mode/', '/dev-outside/mode/right/x']) {
      const reply = await call(port, 'POST', path, { body: BODY });
      assert.equal(reply.status, 404, path);
      assert.notEqual(reply.text, 'not ours', path);
    }
  } finally { await stop(); }
});

test('a_loopback_caller_gets_127_0_0_1_through_the_real_function', async () => {
  const { port, stop } = await start();
  try {
    const reply = await ask(port);
    assert.equal(reply.status, 200);
    assert.equal(reply.text, `{"n":"${N}","ip":"127.0.0.1"}`);
    assert.equal(reply.headers['cache-control'], 'no-store');
    assert.equal(reply.headers['content-type'], 'application/json');
    // A caller's own address header is put aside: the stand-in writes the one it saw.
    const forged = await ask(port, { 'X-Real-IP': '9.9.9.9', 'X-Forwarded-For': '1.1.1.1' });
    assert.equal(forged.text, `{"n":"${N}","ip":"127.0.0.1"}`);
    // The real function's own refusals come through as they are.
    const get = await call(port, 'GET', '/dev-outside');
    assert.equal(get.status, 405);
    assert.equal(get.headers.allow, 'POST');
    assert.equal(get.text, '');
    assert.equal((await call(port, 'POST', '/dev-outside?x=1', { body: BODY })).status, 400);
    assert.equal((await ask(port, { Origin: `http://127.0.0.1:${port}` })).status, 403);
    assert.equal((await call(port, 'POST', '/dev-outside', { body: '{"n":"short"}' })).status, 400);
    assert.equal((await call(port, 'POST', '/dev-outside', { body: BODY, headers: { 'Content-Type': 'application/json' } })).status, 415);
    assert.equal((await call(port, 'POST', '/dev-outside', { body: 'x'.repeat(65) })).status, 413);
  } finally { await stop(); }
});

test('another_host_is_refused', async () => {
  const { port, stop } = await start();
  try {
    for (const host of [`evil.example:${port}`, `localhost:${port}`, '127.0.0.1']) {
      assert.equal((await ask(port, { Host: host })).status, 403, host);
      assert.equal((await mode(port, 'number', { Host: host })).status, 403, host);
    }
    // The mode was not changed by any of them.
    assert.equal((await ask(port)).text, `{"n":"${N}","ip":"127.0.0.1"}`);
  } finally { await stop(); }
});

test('a_mode_is_set_by_a_post_from_this_server_only', async () => {
  const { port, stop } = await start();
  try {
    const own = `http://127.0.0.1:${port}`;
    for (const word of ['right', 'number', 'address', 'slow', 'status']) {
      assert.equal((await mode(port, word)).status, 204, word);
      assert.equal((await mode(port, word, { Origin: own })).status, 204, `${word} from the own page`);
    }
    assert.equal((await mode(port, 'right')).status, 204);
    for (const word of ['wrong', 'RIGHT', 'slow2', '%20', '']) {
      assert.equal((await mode(port, word)).status, 404, `mode ${word}`);
    }
    assert.equal((await call(port, 'GET', '/dev-outside/mode/number')).status, 404, 'a GET sets nothing');
    assert.equal((await mode(port, 'number', { Origin: 'http://evil.example' })).status, 403, 'another origin');
    assert.equal((await mode(port, 'number', { Origin: 'null' })).status, 403, 'origin null');
    // Still right.
    assert.equal((await ask(port)).text, `{"n":"${N}","ip":"127.0.0.1"}`);
  } finally { await stop(); }
});

test('each_mode_gives_the_wrong_answer_it_names', async () => {
  const { port, stop } = await start({ slowMs: 300 });
  try {
    // number: the right shape, the right address, another number.
    await mode(port, 'number');
    const number = await ask(port);
    assert.equal(number.status, 200);
    const read = JSON.parse(number.text);
    assert.deepEqual(Object.keys(read), ['n', 'ip']);
    assert.match(read.n, /^[0-9a-f]{32}$/);
    assert.notEqual(read.n, N);
    assert.equal(read.ip, '127.0.0.1');
    assert.equal(number.headers['cache-control'], 'no-store');

    // address: the right number, an address that is not the caller's.
    await mode(port, 'address');
    const address = await ask(port);
    assert.equal(address.status, 200);
    const wrong = JSON.parse(address.text);
    assert.deepEqual(Object.keys(wrong), ['n', 'ip']);
    assert.equal(wrong.n, N);
    assert.match(wrong.ip, /^\d+\.\d+\.\d+\.\d+$/);
    assert.notEqual(wrong.ip, '127.0.0.1');

    // slow: the right answer, after the wait.
    await mode(port, 'slow');
    const began = Date.now();
    const slow = await ask(port);
    assert.ok(Date.now() - began >= 290, 'it waited');
    assert.equal(slow.text, `{"n":"${N}","ip":"127.0.0.1"}`);

    // status: no answer but a status that is not 200, and an empty body.
    await mode(port, 'status');
    const status = await ask(port);
    assert.notEqual(status.status, 200);
    assert.equal(status.text, '');
    assert.equal(status.headers['cache-control'], 'no-store');

    // right: back to the real answer.
    await mode(port, 'right');
    assert.equal((await ask(port)).text, `{"n":"${N}","ip":"127.0.0.1"}`);
  } finally { await stop(); }
});

test('a_mode_never_turns_a_refusal_into_an_answer', async () => {
  const { port, stop } = await start({ slowMs: 50 });
  try {
    for (const word of ['number', 'address', 'slow', 'status']) {
      await mode(port, word);
      assert.equal((await ask(port, { Origin: `http://127.0.0.1:${port}` })).status, 403, word);
      assert.equal((await call(port, 'POST', '/dev-outside', { body: 'nonsense' })).status, 400, word);
    }
  } finally { await stop(); }
});

test('the_default_slow_wait_is_past_the_helpers_2_s', async () => {
  const { slowMs } = createDevOutside();
  assert.ok(slowMs > 2000, `${slowMs} ms`);
});

test('close_ends_a_slow_answer_that_still_waits', async () => {
  const { port, stop } = await start({ slowMs: 60_000 });
  await mode(port, 'slow');
  const pending = ask(port).then(() => 'answered', () => 'ended');
  await new Promise((resolve) => { setTimeout(resolve, 50); });
  await stop();
  assert.ok(['answered', 'ended'].includes(await pending));
});
