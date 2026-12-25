// The H.264 check page. It decodes a recorded file with WebCodecs and measures it.
//   /h264-check/?file=pattern.h264   a file the helper recorded into wake/screen/out/
//   /h264-check/?selftest            the page first makes a stream of its own, to check the checker
// The result is printed as JSON in the page, so it can be read as text.
import { accessUnits, codecString } from './annexb.js';

const TOLERANCE = 3;   // How far a colour may be from its expected value, per channel.
// The first picture is a key frame squeezed into one frame's share of the bitrate, so it
// gets a wider tolerance. It is still graded: a black or wrong first picture must fail.
const FIRST_TOLERANCE = 8;
const FRAME_SLACK = 3; // "About" the expected number of frames.
const TIME_LIMIT_MS = 20_000;
const out = document.getElementById('out');
const canvas = document.getElementById('frame');

const BARS = [
  ['white', [255, 255, 255]], ['yellow', [255, 255, 0]], ['cyan', [0, 255, 255]], ['green', [0, 255, 0]],
  ['magenta', [255, 0, 255]], ['red', [255, 0, 0]], ['blue', [0, 0, 255]], ['black', [0, 0, 0]],
  ['grey', [128, 128, 128]], ['orange', [200, 100, 50]], ['steel', [50, 100, 200]],
];

/** Makes a short stream with the browser's own encoder, with the same side file the helper writes. */
async function selfTest() {
  const width = 1280;
  const height = 720;
  const fps = 30;
  const count = 30;
  const source = new OffscreenCanvas(width, height);
  const ctx = source.getContext('2d');
  const barWidth = Math.floor(width / BARS.length);
  const side = {
    v: 1, width, height, fps, seconds: count / fps, frames: [],
    bars: BARS.map(([name, rgb], i) => ({ name, rgb, x: i * barWidth + Math.floor(barWidth / 2), y: Math.floor(height / 4) })),
  };
  const chunks = [];
  let failure = null;
  const encoder = new VideoEncoder({
    output(chunk) {
      const data = new Uint8Array(chunk.byteLength);
      chunk.copyTo(data);
      chunks.push(data);
      side.frames.push({ us: chunk.timestamp, bytes: data.length, key: chunk.type === 'key' });
    },
    error(e) { failure = e; },
  });
  try {
    encoder.configure({ codec: 'avc1.640033', width, height, framerate: fps, bitrate: 20_000_000, latencyMode: 'realtime', avc: { format: 'annexb' } });
    for (let n = 0; n < count; n += 1) {
      BARS.forEach(([, rgb], i) => {
        ctx.fillStyle = `rgb(${rgb.join(',')})`;
        ctx.fillRect(i * barWidth, 0, barWidth, height / 2);
      });
      ctx.fillStyle = 'rgb(32,32,32)';
      ctx.fillRect(0, height / 2, width, height / 2);
      ctx.fillStyle = 'rgb(255,255,255)';
      ctx.fillRect((n * 16) % width, height / 2 + 20, 40, 40);
      const frame = new VideoFrame(source, { timestamp: Math.round((n * 1_000_000) / fps) });
      encoder.encode(frame, { keyFrame: n === 0 });
      frame.close();
    }
    await encoder.flush();
  } finally {
    if (encoder.state !== 'closed') encoder.close();
  }
  if (failure) throw failure;
  const bytes = new Uint8Array(chunks.reduce((sum, chunk) => sum + chunk.length, 0));
  let at = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, at);
    at += chunk.length;
  }
  return { bytes, side };
}

/** The mean colour of the 8x8 block around each bar's sample point. */
function sampleBars(ctx, frame, bars) {
  canvas.width = frame.displayWidth;
  canvas.height = frame.displayHeight;
  ctx.drawImage(frame, 0, 0);
  return bars.map((bar) => {
    const pixels = ctx.getImageData(bar.x - 4, bar.y - 4, 8, 8).data;
    const sum = [0, 0, 0];
    for (let i = 0; i < pixels.length; i += 4) {
      sum[0] += pixels[i];
      sum[1] += pixels[i + 1];
      sum[2] += pixels[i + 2];
    }
    return sum.map((value) => Math.round(value / 64));
  });
}

/** Decodes the stream and measures it against its side file. */
async function measure(bytes, side) {
  const units = accessUnits(bytes);
  const codec = codecString(bytes);
  if (!codec || units.length === 0) throw new Error('No H.264 pictures found in the file.');
  if (!(await VideoDecoder.isConfigSupported({ codec })).supported) throw new Error(`This browser can't decode ${codec}.`);

  const ctx = canvas.getContext('2d', { willReadFrequently: true });
  const sizes = new Set();
  let decoded = 0;
  let first = null;
  let last = null;
  let colorSpace = null;
  let failure = null;
  const decoder = new VideoDecoder({
    output(frame) {
      decoded += 1;
      sizes.add(`${frame.displayWidth}x${frame.displayHeight}`);
      if (decoded === 1) {
        first = sampleBars(ctx, frame, side.bars);
        colorSpace = frame.colorSpace.toJSON();
      }
      if (decoded === units.length) last = sampleBars(ctx, frame, side.bars);
      frame.close();
    },
    error(e) { failure = e; },
  });
  try {
    decoder.configure({ codec, optimizeForLatency: true });
    units.forEach((unit, i) => {
      const timestamp = side.frames[i]?.us ?? Math.round((i * 1_000_000) / side.fps);
      decoder.decode(new EncodedVideoChunk({ type: unit.key ? 'key' : 'delta', timestamp, data: unit.data }));
    });
    await decoder.flush();
  } finally {
    if (decoder.state !== 'closed') decoder.close();
  }
  if (failure) throw failure;

  const worst = (got) => (got
    ? Math.max(...got.flatMap((rgb, i) => rgb.map((value, c) => Math.abs(value - side.bars[i].rgb[c]))))
    : null);
  const gaps = side.frames.slice(1).map((frame, i) => (frame.us - side.frames[i].us) / 1000);
  const expected = Math.round(side.seconds * side.fps);
  // The page's own split of the file must agree with what the recorder wrote, picture by
  // picture: the same sizes and the same key flags. Otherwise the counts prove nothing.
  const sizesMatch = units.every((unit, i) => side.frames[i] && side.frames[i].bytes === unit.data.length);
  const keysMatch = units.every((unit, i) => side.frames[i] && side.frames[i].key === unit.key);
  return {
    codec,
    size: [...sizes],
    wantSize: `${side.width}x${side.height}`,
    frames: { recorded: side.frames.length, found: units.length, decoded, expected, key: units.filter((unit) => unit.key).length, sizesMatch, keysMatch },
    bytes: bytes.length,
    mbps: Number(((bytes.length * 8) / side.seconds / 1_000_000).toFixed(2)),
    gapMs: gaps.length
      ? { mean: Number((gaps.reduce((a, b) => a + b, 0) / gaps.length).toFixed(3)), min: Math.min(...gaps), max: Math.max(...gaps) }
      : null,
    colorSpace,
    colours: {
      worstFirst: worst(first),
      worstLast: worst(last),
      bars: side.bars.map((bar, i) => ({ name: bar.name, want: bar.rgb, first: first?.[i], last: last?.[i] })),
    },
    pass: {
      size: sizes.size === 1 && sizes.has(`${side.width}x${side.height}`),
      frames: decoded === side.frames.length && units.length === side.frames.length && Math.abs(decoded - expected) <= FRAME_SLACK
        && sizesMatch && keysMatch,
      colours: first !== null && worst(first) <= FIRST_TOLERANCE && last !== null && worst(last) <= TOLERANCE,
    },
  };
}

async function run() {
  const query = new URLSearchParams(location.search);
  let bytes;
  let side;
  let source;
  if (query.has('selftest')) {
    source = 'selftest';
    ({ bytes, side } = await selfTest());
  } else {
    source = query.get('file') ?? 'pattern.h264';
    if (!/^[-_.A-Za-z0-9]+$/.test(source)) throw new Error('Bad file name.');
    const [video, json] = await Promise.all([fetch(`out/${source}`), fetch(`out/${source}.json`)]);
    if (!video.ok || !json.ok) throw new Error(`Couldn't read out/${source} and its .json side file.`);
    bytes = new Uint8Array(await video.arrayBuffer());
    side = await json.json();
  }
  const result = { source, ...(await measure(bytes, side)) };
  result.ok = Object.values(result.pass).every(Boolean);
  return result;
}

// A decoder that never answers must not leave the page on "Checking…" for ever.
const timeLimit = new Promise((_, reject) => {
  setTimeout(() => reject(new Error(`No result after ${TIME_LIMIT_MS / 1000} s.`)), TIME_LIMIT_MS);
});

Promise.race([run(), timeLimit])
  .then((result) => {
    document.title = result.ok ? 'PASS' : 'FAIL';
    out.textContent = JSON.stringify(result, null, 2);
  })
  .catch((e) => {
    document.title = 'ERROR';
    out.textContent = JSON.stringify({ ok: false, error: String(e?.message ?? e) }, null, 2);
  });
