// The wake app's way to the Screen page: a plain "View screen" link on the main screen, above
// "Hold to force off". It is there in every state, needs no script, and takes the state's light
// only when the PC is on. Reads files only.
// Run alone: node --test tests/wake/app-screen-link.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const read = (name) => readFileSync(new URL(`../../wake/app/${name}`, import.meta.url), 'utf8');
const html = read('index.html');
const css = read('app.css').replace(/\/\*.*?\*\//gs, '');

/** Every link to screen.html: its opening tag and what is inside it. */
const links = () => [...html.matchAll(/(<a\b[^>]*\bhref="[^"]*screen\.html[^"]*"[^>]*>)(.*?)<\/a>/gs)]
  .map(([, tag, inside]) => ({ tag, inside }));
/** The one link, or a plain failure when it is not there. */
const link = () => {
  const [found] = links();
  assert.ok(found, 'a link to screen.html');
  return found;
};
/** The body of the first rule in app.css with exactly this selector. */
const rule = (selector) => {
  const found = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].find((m) => m[1].trim() === selector);
  assert.ok(found, `a ${selector} rule in app.css`);
  return found[2];
};

test('index.html has one link to the Screen page, named "View screen"', () => {
  assert.equal(html.match(/screen\.html/g)?.length ?? 0, 1, 'screen.html is named once');
  assert.equal(links().length, 1, 'one link');
  const { tag, inside } = link();
  assert.equal(tag, '<a id="viewScreen" class="view-screen" href="screen.html">');
  assert.equal(inside.replace(/<[^>]*>/g, '').trim(), 'View screen');
});

test('the link sits on the main screen, after the big button and above "Hold to force off"', () => {
  const at = html.indexOf('id="viewScreen"');
  assert.notEqual(at, -1, 'the link is there');
  const order = [
    ['main', html.indexOf('<main id="main"')],
    ['the stage', html.indexOf('<div class="stage">')],
    ['the force block', html.indexOf('<div class="force">')],
    ['the link', at],
    ['the hold button', html.indexOf('id="hold"')],
    ['the end of main', html.indexOf('</main>')],
    ['the pair section', html.indexOf('<section id="pair"')],
    ['the scanner section', html.indexOf('<section id="scanner"')],
    ['the info dialog', html.indexOf('<dialog id="info"')],
  ];
  for (const [name, index] of order) assert.notEqual(index, -1, `${name} is there`);
  for (let i = 1; i < order.length; i += 1) {
    assert.ok(order[i - 1][1] < order[i][1], `${order[i - 1][0]} comes before ${order[i][0]}`);
  }
  const between = html.slice(html.indexOf('<div class="force">'), at);
  assert.equal(between.includes('</div>'), false, 'the link is inside the force block');
});

test('the link always works, and stays in the installed app', () => {
  const { tag } = link();
  for (const name of ['hidden', 'aria-disabled', 'target', 'rel', 'download']) {
    assert.equal(new RegExp(`\\s${name}(?=[\\s=>])`).test(tag), false, `no ${name} on the link`);
  }
});

test('the link has a small picture that is not read out', () => {
  assert.match(link().inside, /<svg\b[^>]*\baria-hidden="true"[^>]*>.*<\/svg>/s);
});

test('the link is tall enough to tap, and lights only when the PC is on', () => {
  const height = rule('.view-screen').match(/(?:^|[\s;])min-height:\s*([\d.]+)rem\s*;/);
  assert.ok(height, 'a min-height in rem');
  assert.ok(Number(height[1]) >= 2.75, `at least 2.75rem, not ${height[1]}rem`);
  assert.equal(rule('.view-screen').includes('var(--c)'), false, 'quiet when the PC is not on');
  assert.match(rule("[data-state='on'] .view-screen"), /var\(--c\)/, "the state's light");
});

test('the link has no underline', () => {
  assert.match(rule('.view-screen'), /(?:^|[\s;])text-decoration:\s*none\s*;/);
});

test('on a short phone the link slims and the dial gives way, so the page does not scroll', () => {
  // At 360 x 640 with the amber banner the link pushed the page 44 px past the screen.
  const short = css.match(/@media \(max-height: 42rem\)\s*\{((?:[^{}]*\{[^{}]*\})+)\s*\}/);
  assert.ok(short, 'a rule set for screens up to 42rem tall');
  const inside = (selector) => {
    const found = [...short[1].matchAll(/([^{}]+)\{([^{}]*)\}/g)].find((m) => m[1].trim() === selector);
    assert.ok(found, `${selector} in the short-screen rules`);
    return found[2];
  };
  // The page's own height: see the note at `html` in app.css.
  assert.match(rule('.screen'), /min-height:\s*100%;/, 'by percent, not by dvh');
  const height = inside('.view-screen').match(/min-height:\s*([\d.]+)rem\s*;/);
  assert.ok(height, 'a min-height in rem');
  assert.equal(Number(height[1]), 2.75, 'still a 44 px touch target');
  const dial = inside('.stage').match(/--size:\s*min\(64vw, 16\.5rem, (\d+)dvh\)\s*;/);
  assert.ok(dial, "the dial's size, with a smaller share of the height");
  assert.ok(Number(dial[1]) <= 30, `at most 30dvh, not ${dial[1]}dvh`);
});

test('no script touches the link', () => {
  for (const name of ['app.js', 'ui.js']) {
    assert.equal(/viewScreen|view-screen/.test(read(name)), false, `${name} does not name the link`);
  }
});

// ---- View screen in one tap: the mark ----
// The tap leaves the time in the tab's sessionStorage, and the Screen page starts the view by it
// (tests/wake/screen-page/one-tap.test.mjs has that side). The link works the same without it.

/** view-link.js, run as index.html runs it, once more for each `run`. */
const viewLink = (run) => import(new URL(`../../wake/app/view-link.js?run=${run}`, import.meta.url).href);
/** A sessionStorage of one tab. */
function tabStorage() {
  const items = new Map();
  return { items, setItem: (name, value) => { items.set(name, String(value)); } };
}

test('the mark is the time, under one key', async () => {
  const { MARK_KEY, writeMark } = await viewLink('pure');
  assert.match(MARK_KEY, /^rigwake\./, "a name of the app's own");
  const storage = tabStorage();
  writeMark(() => storage, 1_797_940_800_123);
  assert.deepEqual([...storage.items], [[MARK_KEY, '1797940800123']]);
  // The next tap writes over it.
  writeMark(() => storage, 1_797_940_800_999);
  assert.deepEqual([...storage.items], [[MARK_KEY, '1797940800999']]);
});

test('a storage that refuses changes nothing', async () => {
  const { writeMark } = await viewLink('pure');
  assert.doesNotThrow(() => writeMark(() => { throw new Error('storage is off'); }, 1));
  assert.doesNotThrow(() => writeMark(() => ({ setItem() { throw new Error('full'); } }), 1));
});

test('a tap on the link writes the mark, and the link goes on as a plain link', async () => {
  const storage = tabStorage();
  const listeners = [];
  const asked = [];
  const before = Object.getOwnPropertyDescriptor(globalThis, 'sessionStorage');
  Object.defineProperty(globalThis, 'sessionStorage', { value: storage, configurable: true });
  globalThis.document = {
    getElementById: (id) => {
      asked.push(id);
      return { addEventListener: (type, fn) => { listeners.push({ type, fn }); } };
    },
  };
  try {
    const { MARK_KEY } = await viewLink('tap');
    assert.deepEqual(asked, ['viewScreen']);
    assert.deepEqual(listeners.map(({ type }) => type), ['click']);
    assert.equal(storage.items.size, 0, 'nothing is written before the tap');
    const from = Date.now();
    let stopped = false;
    const gave = listeners[0].fn({ type: 'click', preventDefault() { stopped = true; }, stopPropagation() { stopped = true; } });
    assert.equal(stopped, false, 'the link is not stopped');
    assert.notEqual(gave, false);
    const mark = Number(storage.items.get(MARK_KEY));
    assert.ok(mark >= from && mark <= Date.now(), 'the time of the tap');
  } finally {
    delete globalThis.document;
    delete globalThis.sessionStorage;
    if (before) Object.defineProperty(globalThis, 'sessionStorage', before);
  }
});

test('index.html loads view-link.js, right after app.js, and the module stands alone', () => {
  const scripts = [...html.matchAll(/<script\b[^>]*>/g)].map(([tag]) => tag);
  assert.deepEqual(scripts, ['<script type="module" src="app.js">', '<script type="module" src="view-link.js">']);
  assert.equal(/^\s*import\b|\bimport\(/m.test(read('view-link.js')), false, 'it imports nothing');
});

test('the Screen page is kept for offline use', () => {
  const shell = read('sw.js').match(/const SHELL = \[(.*?)\];/s);
  assert.ok(shell, 'the SHELL list');
  assert.ok(shell[1].includes("'screen.html'"), 'screen.html is in it');
  assert.ok(shell[1].includes("'view-link.js'"), 'view-link.js is in it');
});

test('view-link.js reaches the site, and the site lets the page run it', () => {
  assert.equal(read('.vercelignore').split(/\r?\n/).includes('view-link.js'), false, '.vercelignore does not hold it back');
  const csp = JSON.parse(read('vercel.json')).headers[0].headers.find((h) => h.key === 'Content-Security-Policy').value;
  assert.match(csp, /(?:^|; )script-src 'self'(?:;|$)/);
});
