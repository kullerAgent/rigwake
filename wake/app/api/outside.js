// RigWake outside: tells the Screen helper the address it called from, so the helper can offer
// the home's outside address to the phone when the owner is away. It answers that one thing and
// nothing else.
// It takes only what the helper sends: a POST with no query and no Origin header, a text body of
// exactly {"n":"<32 lowercase hex>"}, at most 64 bytes. The number is fresh at every ask. The
// answer echoes it, with the caller's address: {"n":"<the same>","ip":"<IPv4 in digits>"}, or
// "ip":"v6" for a caller on IPv6, always no-store. The helper drops an answer without its own
// number, so an answer a cache kept can never pass for a new one.
// A request with an Origin header is refused: a web page always sends one with a POST, and the
// helper never does. So no page, of this site or another, can read a caller's address here.
// Where the address comes from: only the x-real-ip header, which the host writes. Vercel's own
// page on request headers (vercel.com/docs/headers/request-headers, read 2026-12-21) says that
// x-forwarded-for holds the caller's public address, that Vercel overwrites it and does not pass
// on an address a caller sent, to prevent spoofing, and that x-real-ip is identical to it. No
// other header is read. Without it, or with anything in it but one address, the answer is 500.
// Every refusal is a status with an empty body. It logs nothing, keeps nothing but a count of
// this minute's answers, and makes no request of its own.
// It deploys with the app from stage 3's sitting 1 on (its entry in vercel.json).
// Vercel runs this file as it is: it must stay self-contained, with one export, the default.

/** The one body taken: the helper's fresh number, 16 random bytes as lowercase hex. */
const BODY = /^\{"n":"([0-9a-f]{32})"\}$/;
/** The body's size cap, in bytes. The one shape is 41. */
const MAX_BODY = 64;
/** At most this many answers in one minute, by one running copy of the function. */
const PER_MINUTE = 30;
const PART = '(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])';
/** One IPv4 address in digits: four parts of 0 to 255, no leading zero, nothing else. */
const IPV4 = new RegExp(`^${PART}(?:\\.${PART}){3}$`);
/** An IPv6 address, by its letters: hex, colons, and dots for a last IPv4 part. Two colons at least. */
const IPV6 = /^(?=[^:]*:[^:]*:)[0-9A-Fa-f:.]{2,45}$/;
const TEXT_PLAIN = /^text\/plain\s*(;|$)/i;
const WHOLE = /^[0-9]+$/;

/** The minute this copy is counting, and how many it has answered in it. */
let minute = -1;
let answered = 0;

/** A refusal: a status, no-store, and an empty body. */
function refuse(status, headers = {}) {
  return new Response(null, { status, headers: { 'Cache-Control': 'no-store', ...headers } });
}

/** Counts one answer in this minute. False when the minute's answers are used up. */
function mayAnswer() {
  const now = Math.floor(Date.now() / 60_000);
  if (now !== minute) {
    minute = now;
    answered = 0;
  }
  if (answered >= PER_MINUTE) return false;
  answered += 1;
  return true;
}

export default {
  async fetch(request) {
    if (request.method !== 'POST') return refuse(405, { Allow: 'POST' });
    if (request.url.includes('?')) return refuse(400);
    if (request.headers.get('origin') !== null) return refuse(403);
    if (!TEXT_PLAIN.test(request.headers.get('content-type') ?? '')) return refuse(415);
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
    const found = body.match(BODY);
    if (found === null) return refuse(400);
    if (!mayAnswer()) return refuse(429);

    const address = request.headers.get('x-real-ip');
    let ip;
    if (address !== null && IPV4.test(address)) ip = address;
    else if (address !== null && IPV6.test(address)) ip = 'v6';
    else return refuse(500); // The host's header is missing or holds no one address.
    return new Response(`{"n":"${found[1]}","ip":"${ip}"}`, {
      status: 200,
      headers: { 'Cache-Control': 'no-store', 'Content-Type': 'application/json' },
    });
  },
};
