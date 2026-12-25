// RigWake relay: the one way the app's two pages publish. Since 2026-12-16 ntfy.sh refuses
// messages published from web pages on other sites, so each page posts its message here, on the
// app's own site, and this function passes it on to ntfy.sh. Both pages still listen at ntfy.sh
// directly.
// It takes only what the pages send: a POST from the app's own origin, a channel name in the
// X-Rws-Channel header, and a text body of that channel's kind. A Screen channel takes a sealed
// message from the Screen page; a wake channel takes a signed command from the wake app, of the
// one shape the wake box reads. Anything else is refused with a status and an empty body, and
// nothing is passed on. What goes to ntfy.sh is its JSON form: a POST to ntfy.sh's root whose
// body holds only the channel, as the topic, and the page's text, as the message, unchanged.
// The minute's limit counts both kinds together. The host keeps a record of each outgoing
// address, so the channel name must never be in the path. Two fixed headers of the function's
// own go with it: a JSON type, and Firebase: no, so ntfy.sh does not pass the message on to
// Google's Firebase. No header of the phone's request goes along.
// Every answer has an empty body. ntfy.sh's 429 comes back without its code: the function reaches
// ntfy.sh from addresses shared with strangers, so ntfy's daily limit there is not this phone's.
// It logs nothing and keeps nothing but a count of this minute's messages. The channel name is
// only in the incoming header and in the outgoing body, never in an address or an answer.
// Vercel runs this file as it is: it must stay self-contained, with one export, the default.

/** Where messages go: ntfy.sh's root, for its JSON form. Never with a channel added. */
const NTFY = 'https://ntfy.sh/';
/**
 * The Screen page's own limit on a sealed body (MAX_BODY in screen-logic.js), in bytes. A
 * command is far shorter; its shape bounds it.
 */
const MAX_BODY = 4096;
/** At most this many messages are passed on in one minute, by one running copy of the function. */
const PER_MINUTE = 30;
/** ntfy.sh gets this long to answer. The page waits 5 s for this function. */
const WAIT_MS = 4000;
/** A sealed message: rws1, a 16-character nonce and the rest, base64url. */
const SEALED = /^rws1\.[A-Za-z0-9_-]{16}\.[A-Za-z0-9_-]{22,}$/;
/**
 * A signed command, exactly as signCommand in logic.js writes it and the box's parseCommand
 * reads it: the kind, whole seconds above 0 (at most 12 digits), a 16-hex nonce and a 64-hex
 * signature, in this order, with no space.
 */
const COMMAND = /^\{"v":1,"c":"(?:status|on|off)","t":[1-9][0-9]{0,11},"n":"[0-9a-f]{16}","s":"[0-9a-f]{64}"\}$/;
/**
 * Each kind of channel, and the one kind of message it takes: a Screen channel (rws- and 22) a
 * sealed message, a wake channel (rw- and 22, CHANNEL in logic.js) a signed command.
 */
const KINDS = [
  { channel: /^rws-[A-Za-z0-9_-]{22}$/, body: SEALED },
  { channel: /^rw-[A-Za-z0-9_-]{22}$/, body: COMMAND },
];
const TEXT_PLAIN = /^text\/plain\s*(;|$)/i;
const WHOLE = /^[0-9]+$/;

/** The minute this copy is counting, and how many it has passed on in it. */
let minute = -1;
let passed = 0;

/** An answer: a status, no-store, who said it, and an empty body. */
function answer(status, by, headers = {}) {
  return new Response(null, { status, headers: { 'Cache-Control': 'no-store', 'X-Rws-By': by, ...headers } });
}
const refuse = (status, headers) => answer(status, 'relay', headers);

/** True when the request comes from a page of this same site. */
function sameSite(request) {
  const origin = request.headers.get('origin');
  if (origin === null) return false;
  const host = request.headers.get('host');
  const own = new URL(request.url).host;
  const matches = (name) => typeof name === 'string' && name !== '' && origin === `https://${name}`;
  if (!matches(host) && !matches(own)) return false;
  const site = request.headers.get('sec-fetch-site');
  return site === null || site === 'same-origin';
}

/** Counts one message in this minute. False when the minute's messages are used up. */
function mayPass() {
  const now = Math.floor(Date.now() / 60_000);
  if (now !== minute) {
    minute = now;
    passed = 0;
  }
  if (passed >= PER_MINUTE) return false;
  passed += 1;
  return true;
}

export default {
  async fetch(request) {
    if (request.method !== 'POST') return refuse(405, { Allow: 'POST' });
    if (request.url.includes('?')) return refuse(400);
    if (!sameSite(request)) return refuse(403);
    if (!TEXT_PLAIN.test(request.headers.get('content-type') ?? '')) return refuse(415);
    const channel = request.headers.get('x-rws-channel');
    const kind = channel === null ? undefined : KINDS.find((one) => one.channel.test(channel));
    if (kind === undefined) return refuse(400);
    const length = request.headers.get('content-length');
    if (length === null || !WHOLE.test(length)) return refuse(411);
    if (Number(length) > MAX_BODY) return refuse(413);
    let bytes;
    try {
      bytes = new Uint8Array(await request.arrayBuffer());
    } catch {
      return refuse(400);
    }
    if (bytes.byteLength > MAX_BODY) return refuse(413);
    // Any byte that isn't ASCII becomes a character the shape refuses. A leading byte-order mark
    // is kept in the text, so it is refused too.
    const body = new TextDecoder('utf-8', { ignoreBOM: true }).decode(bytes);
    if (!kind.body.test(body)) return refuse(400);
    if (!mayPass()) return refuse(429);

    let reply;
    try {
      reply = await fetch(NTFY, {
        method: 'POST',
        // The topic and the message, and nothing else.
        body: JSON.stringify({ topic: channel, message: body }),
        headers: { 'Content-Type': 'application/json', Firebase: 'no' },
        redirect: 'manual',
        signal: AbortSignal.timeout(WAIT_MS),
      });
    } catch {
      return refuse(502); // Not reached, or too slow.
    }
    const status = reply.status;
    // Nothing of ntfy.sh's body is read, not even a 429's code.
    try {
      reply.body?.cancel().catch(() => {});
    } catch {
      // Already read or let go.
    }
    if (status >= 200 && status < 300) return answer(200, 'ntfy');
    if (status >= 400 && status < 600) return answer(status, 'ntfy');
    return refuse(502); // A redirect, or something else.
  },
};
