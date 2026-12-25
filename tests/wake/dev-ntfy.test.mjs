import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer, request } from 'node:http';
import { createDevNtfy } from '../../wake/tools/dev-ntfy.mjs';

/** Starts the stand-in on a free port of this PC's loopback address. */
async function start(options) {
  const dev = createDevNtfy(options);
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

/** One request. Resolves with the status and the whole body. */
function call(port, method, path, { body, headers } = {}) {
  return new Promise((resolve, reject) => {
    const req = request({ host: '127.0.0.1', port, method, path, headers }, (res) => {
      let text = '';
      res.setEncoding('utf8');
      res.on('data', (chunk) => { text += chunk; });
      res.on('end', () => resolve({ status: res.statusCode, text, headers: res.headers }));
    });
    req.on('error', reject);
    req.end(body);
  });
}

/** Opens a stream and collects its text. until(pattern) resolves once the text matches. */
function listen(port, path) {
  let text = '';
  let check = () => {};
  const req = request({ host: '127.0.0.1', port, method: 'GET', path }, (res) => {
    res.setEncoding('utf8');
    res.on('data', (chunk) => { text += chunk; check(); });
  });
  req.on('error', () => {});
  req.end();
  const until = (pattern, ms = 2000) => new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`no ${pattern} in: ${text}`)), ms);
    check = () => {
      if (!pattern.test(text)) return;
      clearTimeout(timer);
      resolve(text);
    };
    check();
  });
  return { until, close: () => req.destroy() };
}

test('a JSON subscriber gets open, then each published message', async () => {
  const { port, stop } = await start();
  try {
    const sub = listen(port, '/dev-ntfy/rws-test/json');
    await sub.until(/"event":"open"/);
    const reply = await call(port, 'POST', '/dev-ntfy/rws-test', { body: 'rws1.abc.def' });
    assert.equal(reply.status, 200);
    assert.equal(JSON.parse(reply.text).message, 'rws1.abc.def');
    const text = await sub.until(/"event":"message"/);
    const lines = text.trim().split('\n').map((line) => JSON.parse(line));
    assert.deepEqual(lines.map((line) => line.event), ['open', 'message']);
    assert.equal(lines[1].topic, 'rws-test');
    assert.equal(lines[1].message, 'rws1.abc.def');
    assert.equal(typeof lines[1].time, 'number');
    sub.close();
  } finally { await stop(); }
});

test('an SSE subscriber gets a named open event and messages as plain data', async () => {
  const { port, stop } = await start();
  try {
    const sub = listen(port, '/dev-ntfy/rws-test/sse');
    await sub.until(/^event: open\ndata: \{.*"event":"open".*\}\n\n/);
    await call(port, 'POST', '/dev-ntfy/rws-test', { body: 'hello' });
    const text = await sub.until(/"message":"hello"/);
    const last = text.trim().split('\n\n').at(-1);
    assert.match(last, /^data: \{/); // No "event:" line, so EventSource's onmessage gets it.
    assert.equal(JSON.parse(last.slice('data: '.length)).message, 'hello');
    sub.close();
  } finally { await stop(); }
});

test('a message goes only to its own channel', async () => {
  const { port, stop } = await start();
  try {
    const other = listen(port, '/dev-ntfy/rws-other/json');
    const mine = listen(port, '/dev-ntfy/rws-mine/json');
    await other.until(/"event":"open"/);
    await mine.until(/"event":"open"/);
    await call(port, 'POST', '/dev-ntfy/rws-mine', { body: 'one' });
    await call(port, 'POST', '/dev-ntfy/rws-other', { body: 'two' });
    const text = await other.until(/"event":"message"/);
    assert.doesNotMatch(text, /"message":"one"/);
    assert.match(text, /"message":"two"/);
    other.close();
    mine.close();
  } finally { await stop(); }
});

test('since replays kept messages, and nothing older than a minute', async () => {
  let clock = 1_000_000;
  const { port, stop } = await start({ now: () => clock });
  try {
    await call(port, 'POST', '/dev-ntfy/rws-test', { body: 'old' });
    clock += 50_000;
    await call(port, 'POST', '/dev-ntfy/rws-test', { body: 'recent' });
    clock += 5_000;

    const plain = listen(port, '/dev-ntfy/rws-test/json');
    await plain.until(/"event":"open"/);
    const short = listen(port, '/dev-ntfy/rws-test/json?since=30s');
    const shortText = await short.until(/"message":"recent"/);
    assert.doesNotMatch(shortText, /"message":"old"/);
    const long = listen(port, '/dev-ntfy/rws-test/json?since=2m');
    const longText = await long.until(/"message":"recent"/);
    assert.match(longText, /"message":"old"/); // 55 s old: still kept.

    clock += 10_000; // "old" is now 65 s old.
    const late = listen(port, '/dev-ntfy/rws-test/json?since=2m');
    const lateText = await late.until(/"message":"recent"/);
    assert.doesNotMatch(lateText, /"message":"old"/);

    // Without since, nothing is replayed.
    await call(port, 'POST', '/dev-ntfy/rws-test', { body: 'now' });
    const plainText = await plain.until(/"message":"now"/);
    assert.doesNotMatch(plainText, /"message":"recent"/);
    for (const sub of [plain, short, long, late]) sub.close();
  } finally { await stop(); }
});

test('open streams get keep-alive lines', async () => {
  const { port, stop } = await start({ keepaliveMs: 30 });
  try {
    const json = listen(port, '/dev-ntfy/rws-test/json');
    const sse = listen(port, '/dev-ntfy/rws-test/sse');
    await json.until(/"event":"keepalive"/);
    await sse.until(/event: keepalive\ndata: \{/);
    json.close();
    sse.close();
  } finally { await stop(); }
});

test('another Host or Origin is refused, and no cross-origin header is ever sent', async () => {
  const { port, stop } = await start();
  try {
    const own = `127.0.0.1:${port}`;
    const badHost = await call(port, 'POST', '/dev-ntfy/rws-test', { body: 'x', headers: { Host: `evil.example:${port}` } });
    assert.equal(badHost.status, 403);
    const localhost = await call(port, 'POST', '/dev-ntfy/rws-test', { body: 'x', headers: { Host: `localhost:${port}` } });
    assert.equal(localhost.status, 403);
    const badOrigin = await call(port, 'POST', '/dev-ntfy/rws-test', { body: 'x', headers: { Origin: 'http://evil.example' } });
    assert.equal(badOrigin.status, 403);
    const badRead = await call(port, 'GET', '/dev-ntfy/rws-test/json', { headers: { Origin: 'null' } });
    assert.equal(badRead.status, 403);
    const good = await call(port, 'POST', '/dev-ntfy/rws-test', { body: 'x', headers: { Origin: `http://${own}` } });
    assert.equal(good.status, 200);
    for (const reply of [badHost, badOrigin, good]) assert.equal(reply.headers['access-control-allow-origin'], undefined);
  } finally { await stop(); }
});

test('odd requests are refused, and other paths are left to the server', async () => {
  const { port, stop } = await start();
  try {
    assert.equal((await call(port, 'POST', '/dev-ntfy/rws-test', { body: 'a'.repeat(4096) })).status, 200);
    assert.equal((await call(port, 'POST', '/dev-ntfy/rws-test', { body: 'a'.repeat(4097) })).status, 413);
    assert.equal((await call(port, 'POST', '/dev-ntfy/bad%20name', { body: 'x' })).status, 404);
    assert.equal((await call(port, 'GET', '/dev-ntfy/rws-test')).status, 404);
    assert.equal((await call(port, 'GET', '/dev-ntfy/rws-test/json/extra')).status, 404);
    assert.equal((await call(port, 'PUT', '/dev-ntfy/rws-test/json')).status, 404);
    const other = await call(port, 'GET', '/index.html');
    assert.equal(other.text, 'not ours');
  } finally { await stop(); }
});
