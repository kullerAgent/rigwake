// A stand-in for the app site's outside function on this PC only, for the development build and
// the check in the pane. Never deployed.
//   POST <prefix>               runs the real function, wake/app/api/outside.js, with the
//                               caller's loopback address as the host's own header
//   POST <prefix>/mode/<word>   sets how the next answers go wrong, until it is set again
// The modes: right (the real answer), number (another number), address (an address that is not
// the caller's), slow (the real answer, after the helper has stopped waiting), status (a 503 with
// no body). A mode changes only a 200: the real function's refusals always come through as they
// are. Only this PC's own programs may use it: the Host must be this server's loopback address,
// the caller must be on the loopback, and a mode may be set only with no Origin or this server's.
import outside from '../app/api/outside.js';

const MODES = new Set(['right', 'number', 'address', 'slow', 'status']);
/** The most of a request body it reads. The real function takes at most 64 bytes. */
const MAX_BODY = 1024;
/** The address the address mode answers with: from a documentation block, so it is nobody's. */
const WRONG_ADDRESS = '192.0.2.1';
/** Headers of the caller's that are not passed to the function. x-real-ip is the host's own. */
const SKIP = new Set(['host', 'connection', 'keep-alive', 'transfer-encoding', 'x-real-ip']);
const HEX = '0123456789abcdef';

export function createDevOutside({ prefix = '/dev-outside', slowMs = 3000, fn = outside } = {}) {
  let mode = 'right';
  const waiting = new Set(); // { timer, res }

  const refuse = (res, status, text) => {
    res.writeHead(status, { 'Content-Type': 'text/plain; charset=utf-8', 'Cache-Control': 'no-store' });
    res.end(text);
  };

  /** The real function's 200 answer, changed as the mode says. */
  function wrong(status, headers, text) {
    if (status !== 200) return { status, headers, text };
    const { n, ip } = JSON.parse(text);
    if (mode === 'number') {
      const other = n.replace(/[0-9a-f]/g, (d) => HEX[(HEX.indexOf(d) + 1) % 16]);
      return { status, headers, text: `{"n":"${other}","ip":"${ip}"}` };
    }
    if (mode === 'address') return { status, headers, text: `{"n":"${n}","ip":"${WRONG_ADDRESS}"}` };
    if (mode === 'status') return { status: 503, headers: { 'cache-control': 'no-store' }, text: '' };
    return { status, headers, text };
  }

  function send(res, { status, headers, text }) {
    if (res.destroyed) return;
    res.writeHead(status, headers);
    res.end(text);
  }

  /** Runs the real function on the caller's request, with the caller's loopback address. */
  function ask(req, res) {
    const chunks = [];
    let size = 0;
    req.on('data', (chunk) => {
      size += chunk.length;
      if (size <= MAX_BODY) chunks.push(chunk);
    });
    req.on('end', async () => {
      if (size > MAX_BODY) { refuse(res, 413, 'Too large'); return; }
      const headers = new Headers();
      for (const [name, value] of Object.entries(req.headers)) {
        if (SKIP.has(name)) continue;
        headers.set(name, Array.isArray(value) ? value.join(', ') : value);
      }
      headers.set('x-real-ip', '127.0.0.1');
      const hasBody = req.method !== 'GET' && req.method !== 'HEAD';
      let answer;
      try {
        const request = new Request(`http://127.0.0.1:${req.socket.localPort}${req.url}`, {
          method: req.method, headers, body: hasBody ? Buffer.concat(chunks) : undefined,
        });
        const response = await fn.fetch(request);
        answer = wrong(response.status, Object.fromEntries(response.headers), await response.text());
      } catch {
        refuse(res, 500, 'The function failed');
        return;
      }
      if (mode !== 'slow' || answer.status !== 200) { send(res, answer); return; }
      const one = { res };
      one.timer = setTimeout(() => { waiting.delete(one); send(res, answer); }, slowMs);
      waiting.add(one);
      res.on('close', () => { clearTimeout(one.timer); waiting.delete(one); });
    });
  }

  /** Handles the request if its path is the prefix or under it. Returns true when it did. */
  function handle(req, res) {
    let url;
    try {
      url = new URL(req.url, 'http://127.0.0.1');
    } catch {
      return false; // No URL at all: not this stand-in's.
    }
    const path = url.pathname;
    if (path !== prefix && !path.startsWith(`${prefix}/`)) return false;

    const own = `127.0.0.1:${req.socket.localPort}`;
    if (req.headers.host !== own) { refuse(res, 403, 'Wrong host'); return true; }
    const from = req.socket.remoteAddress;
    if (from !== '127.0.0.1' && from !== '::ffff:127.0.0.1') { refuse(res, 403, 'Not this PC'); return true; }

    if (path === prefix) { ask(req, res); return true; }
    const rest = path.slice(prefix.length + 1).split('/');
    if (req.method !== 'POST' || rest.length !== 2 || rest[0] !== 'mode' || !MODES.has(rest[1])) {
      refuse(res, 404, 'Not found');
      return true;
    }
    const origin = req.headers.origin;
    if (origin !== undefined && origin !== `http://${own}`) { refuse(res, 403, 'Wrong origin'); return true; }
    mode = rest[1];
    res.writeHead(204, { 'Cache-Control': 'no-store' });
    res.end();
    return true;
  }

  /** Ends every answer that still waits in the slow mode. */
  function close() {
    for (const one of waiting) {
      clearTimeout(one.timer);
      one.res.destroy();
    }
    waiting.clear();
  }

  return { handle, close, slowMs };
}
