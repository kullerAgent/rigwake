// A stand-in for ntfy.sh on this PC only, for development and the proofs. Never deployed.
// It speaks ntfy's own formats:
//   POST <prefix><channel>        publish; the body is the message (at most 4,096 bytes)
//   GET  <prefix><channel>/sse    subscribe as Server-Sent Events (the page)
//   GET  <prefix><channel>/json   subscribe as one JSON object per line (the helper)
// ?since=30s or ?since=2m replays what was published in that time, as far back as it is kept.
// Messages are kept in memory for a minute. Open streams get a keep-alive line every 45 s.
const CHANNEL = /^[-_A-Za-z0-9]{1,64}$/;
const SINCE = /^(\d{1,4})([sm])$/;
const MAX_BODY = 4096;

export function createDevNtfy({ prefix = '/dev-ntfy/', keepMs = 60_000, keepaliveMs = 45_000, now = Date.now } = {}) {
  let kept = [];              // { event, at }
  const streams = new Set();  // { channel, sse, res }
  let serial = 0;

  const event = (kind, channel, message) => {
    serial += 1;
    const made = { id: `dev${serial}`, time: Math.floor(now() / 1000), event: kind, topic: channel };
    if (message !== undefined) made.message = message;
    return made;
  };

  /** Writes one event to one stream, in that stream's format. */
  const send = (stream, made) => {
    const json = JSON.stringify(made);
    if (!stream.sse) stream.res.write(`${json}\n`);
    else stream.res.write(`${made.event === 'message' ? '' : `event: ${made.event}\n`}data: ${json}\n\n`);
  };

  const timer = setInterval(() => {
    for (const stream of streams) send(stream, event('keepalive', stream.channel));
  }, keepaliveMs);
  timer.unref();

  const refuse = (res, status, text) => {
    res.writeHead(status, { 'Content-Type': 'text/plain; charset=utf-8', 'Cache-Control': 'no-store' });
    res.end(text);
  };

  /** How far back ?since= reaches, in ms. 0 when it is absent or not understood. */
  const sinceMs = (value) => {
    const match = (value ?? '').match(SINCE);
    return match ? Number(match[1]) * (match[2] === 'm' ? 60_000 : 1000) : 0;
  };

  function publish(req, res, channel) {
    const chunks = [];
    let size = 0;
    req.on('data', (chunk) => {
      size += chunk.length;
      if (size <= MAX_BODY) chunks.push(chunk);
    });
    req.on('end', () => {
      if (size > MAX_BODY) { refuse(res, 413, 'Message too large'); return; }
      const made = event('message', channel, Buffer.concat(chunks).toString('utf8'));
      const at = now();
      kept = kept.filter((old) => at - old.at < keepMs);
      kept.push({ event: made, at });
      for (const stream of streams) if (stream.channel === channel) send(stream, made);
      res.writeHead(200, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
      res.end(`${JSON.stringify(made)}\n`);
    });
  }

  function subscribe(res, channel, sse, back) {
    res.writeHead(200, {
      'Content-Type': sse ? 'text/event-stream; charset=utf-8' : 'application/x-ndjson; charset=utf-8',
      'Cache-Control': 'no-store',
    });
    const stream = { channel, sse, res };
    send(stream, event('open', channel));
    const at = now();
    const reach = Math.min(back, keepMs);
    for (const old of kept) if (old.event.topic === channel && at - old.at < reach) send(stream, old.event);
    streams.add(stream);
    res.on('close', () => streams.delete(stream));
  }

  /** Handles the request if its path is under the prefix. Returns true when it did. */
  function handle(req, res) {
    let url;
    try {
      url = new URL(req.url, 'http://127.0.0.1');
    } catch {
      // A target that is no URL at all (say "//") belongs to no page. Answering it here
      // also keeps it away from the server's own parse.
      refuse(res, 400, 'Bad request');
      return true;
    }
    if (!url.pathname.startsWith(prefix)) return false;

    // Only this PC's own pages and programs may use it. The Host must be the loopback
    // address, and a browser request that names its Origin must come from this same server.
    const own = `127.0.0.1:${req.socket.localPort}`;
    if (req.headers.host !== own) { refuse(res, 403, 'Wrong host'); return true; }
    const origin = req.headers.origin;
    if (origin !== undefined && origin !== `http://${own}`) { refuse(res, 403, 'Wrong origin'); return true; }

    const [channel, kind, ...rest] = url.pathname.slice(prefix.length).split('/');
    if (!CHANNEL.test(channel) || rest.length > 0) { refuse(res, 404, 'Not found'); return true; }
    if (req.method === 'POST' && kind === undefined) publish(req, res, channel);
    else if (req.method === 'GET' && (kind === 'sse' || kind === 'json')) {
      subscribe(res, channel, kind === 'sse', sinceMs(url.searchParams.get('since')));
    } else refuse(res, 404, 'Not found');
    return true;
  }

  /** Stops the keep-alive timer and ends every open stream. */
  function close() {
    clearInterval(timer);
    for (const stream of streams) stream.res.end();
    streams.clear();
  }

  return { handle, close };
}
