// Serves wake/app on this PC only (127.0.0.1), with the same headers as vercel.json,
// so the CSP is tested before a deploy. /?demo swaps app.js for the demo driver in
// wake/tools/app-demo, which clicks through every state with no wake box and no ntfy.
// It also serves pages that are never deployed:
//   /h264-check/   the decode page for files the screen helper recorded into wake/screen/out
//   /dev-ntfy/     a stand-in for ntfy.sh (see dev-ntfy.mjs)
//   /dev-outside   the outside function, with the caller's loopback address (see dev-outside.mjs)
//   node wake/tools/serve-app.mjs [port]
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { extname, join, normalize, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createDevNtfy } from './dev-ntfy.mjs';
import { createDevOutside } from './dev-outside.mjs';

const here = fileURLToPath(new URL('.', import.meta.url));
const APP = normalize(join(here, '..', 'app'));
const PORT = Number(process.argv[2] ?? 5178);
// URL prefix to folder, the longest prefix first. Everything else is the app.
const ROUTES = [
  ['/h264-check/out/', normalize(join(here, '..', 'screen', 'out'))],
  ['/h264-check/', normalize(join(here, 'h264-check'))],
  ['/demo/', normalize(join(here, 'app-demo'))],
];
const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.json': 'application/json',
  '.webmanifest': 'application/manifest+json',
  '.png': 'image/png',
  '.woff2': 'font/woff2',
};

const vercel = JSON.parse(await readFile(join(APP, 'vercel.json'), 'utf8'));
const HEADERS = Object.fromEntries(vercel.headers[0].headers.map((h) => [h.key, h.value]));
const devNtfy = createDevNtfy();
const devOutside = createDevOutside();

/** Maps a URL path into root, or null if it escapes it. */
function inside(root, path) {
  const full = normalize(join(root, decodeURIComponent(path)));
  return full === root || full.startsWith(root + sep) ? full : null;
}

createServer(async (req, res) => {
  if (devNtfy.handle(req, res)) return;
  if (devOutside.handle(req, res)) return;
  const url = new URL(req.url, 'http://127.0.0.1');
  const route = ROUTES.find(([prefix]) => url.pathname.startsWith(prefix));
  const root = route ? route[1] : APP;
  let path = route ? url.pathname.slice(route[0].length - 1) : url.pathname;
  if (path.endsWith('/')) path += 'index.html';
  const demo = root === APP && path === '/index.html' && url.searchParams.has('demo');
  let file = null;
  try {
    file = inside(root, path); // A bad %-escape throws here and gets a 404.
    if (!file) throw new Error('outside');
    let body = await readFile(file);
    if (demo) {
      body = body.toString('utf8')
        .replace('src="app.js"', 'src="demo/demo.js"')
        .replace('</head>', '  <link rel="stylesheet" href="demo/demo.css">\n</head>');
    }
    res.writeHead(200, { ...HEADERS, 'Content-Type': TYPES[extname(file)] ?? 'application/octet-stream', 'Cache-Control': 'no-store' });
    res.end(body);
  } catch {
    res.writeHead(404, HEADERS);
    res.end('Not found');
  }
}).listen(PORT, '127.0.0.1', () => console.log(`RigWake app on http://127.0.0.1:${PORT}/  (demo: /?demo)`));
