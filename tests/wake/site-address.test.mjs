// The site's address has one place: wake/site-address.txt, a file git does not keep, read when
// RigWake Setup and the screen helper are built. This file checks the form's test table, the
// fence's reader of the form, that the three readers name the same file and the same stand-in, the
// example a stranger copies, and that no kept file under wake/ or tests/wake/ holds the address
// that is in the private file here. Nothing here builds or runs a program, and nothing is sent.
// Run alone: node --test tests/wake/site-address.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { SITE_EXAMPLE, SITE_FILE, SITE_FORM, SITE_NAME, SITE_SOURCE, SITE_STAND_IN, siteAddressHost } from '../../wake/tools/screen-fence.mjs';

const at = (path) => fileURLToPath(new URL(`../../${path}`, import.meta.url));
const read = (path) => readFileSync(at(path), 'utf8').replace(/\r\n/g, '\n');
const VECTORS = JSON.parse(readFileSync(at('wake/site-address-vectors.json'), 'utf8'));
const PRIVATE = 'wake/site-address.txt';
const EXAMPLE = 'wake/site-address.example.txt';

test('the table holds each kind of good and bad text once, at the lengths it names', () => {
  assert.ok(VECTORS.good.length >= 10 && VECTORS.bad.length >= 60);
  const texts = [...VECTORS.good, ...VECTORS.bad].map((entry) => entry.text);
  assert.equal(new Set(texts).size, texts.length, 'no text twice');
  assert.equal(new Set(VECTORS.bad.map((entry) => entry.why)).size, VECTORS.bad.length, 'no reason twice');
  // The longest that pass, and the shortest that are too long.
  assert.ok(VECTORS.good.some((entry) => entry.host.split('.')[0].length === 63));
  assert.ok(VECTORS.good.some((entry) => entry.host.length === 253));
  const bad = (why) => VECTORS.bad.find((entry) => entry.why === why).text.slice('https://'.length);
  assert.equal(bad('a label of 64 letters').split('.')[0].length, 64);
  assert.equal(bad('a host of 254 letters').length, 254);
  assert.ok(bad('a host of 254 letters').split('.').every((label) => label.length <= 63), 'only the whole is too long');
  // Every good name ends in an ending that no one can hold: nothing here is a real site.
  for (const { host } of VECTORS.good) assert.match(host, /\.(?:example|invalid|b)$/, host);
});

test("the fence's reader takes every good text and refuses every bad one", () => {
  for (const { text, host } of VECTORS.good) assert.deepEqual(siteAddressHost(text), { host }, JSON.stringify(text));
  for (const { text, why } of VECTORS.bad) {
    const got = siteAddressHost(text);
    assert.equal(got.host, undefined, why);
    assert.equal(typeof got.problem, 'string', why);
    // One fixed line, so a reason never holds the text it refuses.
    assert.equal(got.problem, "site-address.txt must hold one line like https://your-site.example and nothing else: the scan can't read the site's host", why);
  }
});

test('the three readers name the same file, the same stand-in and the same form', () => {
  assert.equal(SITE_FILE, 'src/signal/ask.rs');
  assert.equal(SITE_SOURCE, '../site-address.txt');
  assert.equal(SITE_NAME, 'site-address.txt');
  assert.equal(SITE_STAND_IN, 'rigwake.invalid');
  // The stand-in is a good address at a name no one can hold (RFC 2606's .invalid).
  assert.deepEqual(siteAddressHost(`https://${SITE_STAND_IN}`), { host: SITE_STAND_IN });
  // The helper: the installed build reads the file, every other build has the stand-in.
  const ask = read(`wake/screen/${SITE_FILE}`);
  assert.equal(ask.split('#[cfg(feature = "inject")]\nconst SITE_TEXT: &str = include_str!("../../../site-address.txt");\n').length, 2);
  assert.equal(ask.split(`#[cfg(not(feature = "inject"))]\nconst SITE_TEXT: &str = "https://${SITE_STAND_IN}";\n`).length, 2);
  // Setup: the same file, two folders up from its own, and the same stand-in.
  const targets = read('wake/tools/RigWakeSetup/SiteAddress.targets');
  assert.equal(targets.split('<SiteAddressFile>$(MSBuildThisFileDirectory)..\\..\\site-address.txt</SiteAddressFile>').length, 2);
  assert.equal(targets.split(`<SiteAddressStandIn>https://${SITE_STAND_IN}</SiteAddressStandIn>`).length, 2);
  assert.equal(targets.split('site-address.txt<').length, 2, 'one file');
  // And the same example, which Setup refuses as the fence does (step 2's review, finding 3).
  assert.equal(targets.split(`<SiteAddressExample>https://${SITE_EXAMPLE}</SiteAddressExample>`).length, 2);
  // Every one of them is set as the read starts, inside its target, so nothing a build reads in
  // after this file can set one first (finding 4).
  const target = targets.indexOf('<Target Name="ReadSiteAddress" BeforeTargets="CoreCompile">');
  assert.ok(target > 0);
  assert.doesNotMatch(targets.slice(0, target).replace(/<!--[\s\S]*?-->/g, ''), /<SiteAddress|<PropertyGroup/);
  assert.equal(targets.split('<Target ').length, 2, 'one target');
  // Setup's form is the fence's, with .NET's own marks for the start and the end of the text.
  const form = targets.match(/<SiteAddressForm>([^<]*)<\/SiteAddressForm>/)[1];
  assert.equal(SITE_FORM.flags, '');
  assert.ok(SITE_FORM.source.startsWith('^') && SITE_FORM.source.endsWith('$'));
  const own = SITE_FORM.source.replace(/\\\//g, '/');
  assert.equal(form, `\\A${own.slice(1, -1).replace(/\$/g, '\\z')}\\z`);
  // Setup's project takes it in, and no build setting from outside can stand in for one of its own.
  const project = read('wake/tools/RigWakeSetup/RigWakeSetup.csproj');
  assert.equal(project.split('<Import Project="SiteAddress.targets" />').length, 2);
  const local = project.match(/<Project Sdk="Microsoft\.NET\.Sdk" TreatAsLocalProperty="([^"]*)">/)[1].split(';');
  const named = [...new Set([...targets.matchAll(/<(SiteAddress\w*)[ >]/g)].map((m) => m[1]))];
  assert.ok(named.length >= 5, 'the names the targets set');
  assert.deepEqual(local.sort(), named.sort(), 'every name the targets set');
  // The address is written in neither of Setup's kept files.
  assert.doesNotMatch(read('wake/tools/RigWakeSetup/AppAddress.cs'), /https?:/);
  assert.match(read('wake/tools/RigWakeSetup/AppAddress.cs'), /internal static partial class AppAddress\n\{\n    public const string Url = Site \+ "\/";\n\}/);
});

test('the example a stranger copies is a good address at a name no one can hold', () => {
  const example = readFileSync(at(EXAMPLE), 'utf8');
  assert.deepEqual(siteAddressHost(example), { host: 'your-site.example' });
  // It is of the form, and no build takes it as it is: the fence and Setup's build both refuse it.
  assert.equal(SITE_EXAMPLE, 'your-site.example');
});

test('git does not keep the private file', (t) => {
  const lines = read('.gitignore').split('\n');
  assert.ok(lines.includes('wake/site-address.txt'), '.gitignore names it');
  // Nor a build tool's own log, which would hold the address the build read (finding 6).
  assert.ok(lines.includes('*.binlog'), '.gitignore names the build logs');
  const git = spawnSync('git', ['ls-files', '--', PRIVATE, EXAMPLE], { cwd: at('.'), encoding: 'utf8' });
  if (git.status !== 0) return t.skip('not a git folder here');
  assert.deepEqual(git.stdout.split('\n').filter(Boolean), [EXAMPLE], 'the example is kept, the private file is not');
});

test("no kept file under wake/ or tests/wake/ holds the address in this folder's private file", (t) => {
  if (!existsSync(at(PRIVATE))) return t.skip(`no ${PRIVATE} here`);
  const own = siteAddressHost(readFileSync(at(PRIVATE), 'utf8'));
  assert.equal(typeof own.host, 'string', 'the private file is a good address');
  const git = spawnSync('git', ['ls-files', '-z', '--', 'wake', 'tests/wake'], { cwd: at('.'), encoding: 'utf8' });
  if (git.status !== 0) return t.skip('not a git folder here');
  const kept = git.stdout.split('\0').filter(Boolean);
  assert.ok(kept.length > 100, 'the kept files were listed');
  // The host whole, and its first label alone (a hosting project's name), in any case, as bytes.
  const words = [own.host, own.host.split('.')[0]].filter((word) => word.length >= 6);
  assert.ok(words.length > 0);
  const holders = [];
  for (const path of kept) {
    if (!existsSync(at(path))) continue;
    const text = readFileSync(at(path), 'latin1').toLowerCase();
    if (words.some((word) => text.includes(word))) holders.push(path);
  }
  // The paths alone: a failure never prints the address.
  assert.deepEqual(holders, []);
});
