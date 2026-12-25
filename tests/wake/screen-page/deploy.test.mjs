// The screen page's place in the deploy: its seven files are published (.vercelignore doesn't
// hold them back) and the service worker keeps them, with everything the page loads, so the
// page opens offline like the wake screen does. The phone test pages stay off the site.
// Reads files only.
// Run alone: node --test tests/wake/screen-page/deploy.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const app = new URL('../../../wake/app/', import.meta.url);
const read = (name) => readFileSync(new URL(name, app), 'utf8');
const inApp = (name) => existsSync(fileURLToPath(new URL(name, app)));
// screen-input.js is an import of screen.js, so no tag in screen.html names it: this list is
// what holds it in the kept shell.
const SCREEN_FILES = [
  'screen.html', 'screen.css', 'screen.js', 'screen-logic.js', 'screen-view.js', 'screen-ui.js',
  'screen-input.js',
];
// Stage 2's phone test page: removed from the folder at the stage 2 deploy.
const CONTROL_PROBE = ['control-probe.html', 'control-probe.js', 'control-probe.css'];
// Stage 1's phone test page: off the site from the stage 2 deploy on. Its files are not this
// step's to delete, so .vercelignore may hold them back instead.
const STAGE1_PROBE = ['probe.html', 'probe.js', 'probe.css'];

const shell = () => {
  const list = read('sw.js').match(/const SHELL = \[([^\]]*)\]/);
  assert.ok(list, 'sw.js has a SHELL list');
  return [...list[1].matchAll(/'([^']+)'/g)].map((m) => m[1]);
};
const ignored = () => read('.vercelignore').split(/\r?\n/).map((line) => line.trim());

test('the service worker keeps the seven screen files', () => {
  const kept = shell();
  for (const name of SCREEN_FILES) assert.ok(kept.includes(name), `${name} is in SHELL`);
  assert.equal(new Set(kept).size, kept.length, 'no file is listed twice');
});

test('every file in the kept shell is in the app folder', () => {
  for (const name of shell()) {
    if (name === './') continue;
    assert.ok(inApp(name), `${name} exists`);
  }
});

test('everything screen.html loads is kept', () => {
  const kept = shell();
  const loaded = [...read('screen.html').matchAll(/<(?:link|script)\b[^>]*\b(?:href|src)="([^"]+)"/g)].map((m) => m[1]);
  assert.ok(loaded.includes('screen.js') && loaded.includes('screen.css'), 'the page loads its script and style');
  for (const name of loaded) assert.ok(kept.includes(name), `${name} is in SHELL`);
});

test('.vercelignore holds no screen file back', () => {
  const lines = ignored();
  for (const name of SCREEN_FILES) assert.ok(!lines.includes(name), `${name} is not ignored`);
  assert.ok(lines.includes('README.md'), 'the README still stays off the site');
});

test('the control probe page is gone, and nothing links to it', () => {
  for (const name of CONTROL_PROBE) assert.ok(!inApp(name), `${name} is not in the app folder`);
  assert.ok(!/control[- ]probe/i.test(read('index.html')), 'index.html has no Control probe entry');
});

// The relay step: the page publishes through a function on the app's own site, api/relay.js,
// and still listens at ntfy.sh directly.

test('the relay and the outside function are in the app folder and deploy', () => {
  assert.ok(inApp('api/relay.js'), 'api/relay.js exists');
  // Stage 3's outside function deploys from sitting 1 on (outside.test.mjs,
  // the_function_deploys). Nothing under api is held back.
  assert.ok(inApp('api/outside.js'), 'api/outside.js exists');
  const held = ignored().filter((line) => line.match(/(^|\/)api(\/|$)/) || line.includes('*'));
  assert.deepEqual(held, [], '.vercelignore holds back nothing under api');
});

test('the service worker leaves the relay alone', () => {
  for (const name of shell()) assert.equal(name.startsWith('api/'), false, `${name} is not under api`);
  // Every request that is not a GET goes straight to the network, the relay's POST among them.
  assert.ok(read('sw.js').match(/^\s*if \(request\.method !== 'GET' \|\| [^\n]*\) return;$/m), "sw.js leaves a request that isn't a GET alone");
});

test("vercel.json gives the two functions their time, and the page may still connect to its own site and to ntfy.sh", () => {
  const vercel = JSON.parse(read('vercel.json'));
  assert.equal(Object.keys(vercel)[0], 'headers', "the headers stay first: serve-app.mjs reads the first rule's");
  assert.deepEqual(vercel.functions, { 'api/relay.js': { maxDuration: 10 }, 'api/outside.js': { maxDuration: 10 } });
  const csp = vercel.headers[0].headers.find((h) => h.key === 'Content-Security-Policy').value;
  const connect = csp.split(';').map((part) => part.trim().split(/\s+/)).find(([name]) => name === 'connect-src');
  assert.ok(connect, 'the CSP has connect-src');
  assert.ok(connect.includes("'self'"), "connect-src allows 'self'");
  assert.ok(connect.includes('https://ntfy.sh'), 'connect-src allows https://ntfy.sh');
});

test('screen.js publishes through /api/relay and never fetches ntfy.sh itself', () => {
  const src = read('screen.js');
  assert.ok(src.match(/^const RELAY = '\/api\/relay';$/m), 'the RELAY constant');
  assert.ok(src.match(/\bfetch\(RELAY, \{/), 'a fetch to RELAY');
  assert.equal(src.match(/\bfetch\(\s*['"`]https:\/\/ntfy\.sh/), null, 'no fetch to https://ntfy.sh');
});

test('no phone test page reaches the site or the kept shell', () => {
  const lines = ignored();
  const kept = shell();
  for (const name of STAGE1_PROBE) {
    assert.ok(!inApp(name) || lines.includes(name), `${name} is gone or held back by .vercelignore`);
  }
  for (const name of [...CONTROL_PROBE, ...STAGE1_PROBE]) assert.ok(!kept.includes(name), `${name} is not in SHELL`);
});
