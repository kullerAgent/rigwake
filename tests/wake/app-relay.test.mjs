// The wake app's way to publish: since 2026-12-16 ntfy.sh refuses messages published from web
// pages on other sites, and the refusal reached the app as "No internet". So app.js posts each
// signed command to the app's own relay, /api/relay, with its command channel in the
// X-Rws-Channel header, and never publishes to ntfy.sh itself. It still listens at ntfy.sh.
// The relay's side is tests/wake/relay.test.mjs. Reads files only.
// Run alone: node --test tests/wake/app-relay.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const src = readFileSync(new URL('../../wake/app/app.js', import.meta.url), 'utf8');
/** Every fetch( in app.js, with what follows it up to its closing parenthesis's line. */
const fetches = () => [...src.matchAll(/\bfetch\(([^;]*?)\);/gs)].map((m) => m[1]);

test('app.js publishes through /api/relay', () => {
  assert.ok(src.match(/^const RELAY = '\/api\/relay';$/m), 'the RELAY constant');
  const toRelay = fetches().filter((args) => args.startsWith('RELAY,'));
  assert.equal(toRelay.length, 1, 'one fetch to RELAY');
  const [args] = toRelay;
  assert.match(args, /method: 'POST'/, 'a POST');
  assert.match(args, /headers: \{ 'X-Rws-Channel': pairing\.c \}/, 'the command channel in X-Rws-Channel');
  assert.match(args, /\bbody\b/, 'the signed command as the body');
  assert.match(args, /referrerPolicy: 'no-referrer'/);
  assert.match(args, /cache: 'no-store'/);
});

test('app.js never publishes to ntfy.sh itself', () => {
  for (const args of fetches()) {
    assert.equal(/NTFY|ntfy\.sh/.test(args), false, `a fetch that names ntfy: fetch(${args})`);
    assert.equal(args.includes('pairing.c}'), false, 'no address with the command channel in it');
  }
  assert.equal(src.match(/\$\{NTFY\}\/\$\{pairing\.c\}/), null, 'no ntfy address for the command channel');
});

test('app.js still listens at ntfy.sh directly', () => {
  assert.ok(src.match(/^const NTFY = 'https:\/\/ntfy\.sh';$/m), 'the NTFY constant');
  assert.ok(src.match(/new EventSource\(`\$\{NTFY\}\/\$\{pairing\.s\}\/sse\?since=2m`\)/), 'the status stream');
});
