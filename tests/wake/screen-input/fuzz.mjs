// The Node half of the fuzz: the page's real sender (inpSender in wake/app/screen-input.js) and
// the stand-in helper (helper.mjs), joined by a made-up network that loses, holds back, repeats
// and delays what goes each way, from a seed. Test data only. Design: "Fuzzed replays" in
// docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
// A seed sets, for each way: loss (0 to 30%), a hold of up to 64 ms that lets up to about 8 later
// packets pass, repeats (up to 3 more copies), late copies (0 to 5%, 200 ms to 1.5 s late, so a
// packet can come after its epoch has ended) and the latency (1 to 20 ms); and the control
// channel's delay (10 to 400 ms), in order. The phone ticks when its sender asks and at each frame
// with a move waiting; the helper ticks every 50 ms. The phone goes quiet at the recording's end,
// and the helper runs on until the silence time has passed after the last packet arrived.
// What it checks is the design's list, worked out from what the phone issued and what the sink
// got, not from the stand-in helper's own state: see `checks`.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { inpSender, SENDER_START } from '../../../wake/app/screen-input.js';
import { standInHelper, SILENCE_MS, CAPS } from './helper.mjs';
import { RECORDINGS as RECORDINGS_OF_THE_FUZZ } from './recordings/index.mjs';

/** Seeds for each recording. */
export const SEEDS = 500;
const HELPER_TICK_MS = 50;
const FRAME_MS = 16;

/** A small generator of our own, from a fixed seed: xorshift on 32 bits, its seed stirred first. Numbers in [0, 1). */
export function seeded(seed) {
  let s = (Math.imul(seed + 0x9e3779b9, 0x85ebca6b) ^ 0xc2b2ae35) >>> 0 || 1;
  const next = () => {
    s ^= s << 13;
    s >>>= 0;
    s ^= s >>> 17;
    s ^= s << 5;
    s >>>= 0;
    return s / 4294967296;
  };
  for (let i = 0; i < 8; i += 1) next();
  return next;
}

/** One way of the network, from the seed. */
function wayOf(rand) {
  const pick = (low, high) => low + Math.floor(rand() * (high - low + 1));
  return { loss: rand() * 0.3, hold: pick(0, 8) * 8, repeat: pick(0, 3), again: rand() * 0.3, late: rand() * 0.05, latency: pick(1, 20) };
}

/** A small heap of timed items, the earliest first, then the first added. */
function timeline() {
  const items = [];
  const less = (a, b) => a.time < b.time || (a.time === b.time && a.order < b.order);
  let order = 0;
  return {
    get size() { return items.length; },
    push(time, item) {
      items.push({ ...item, time, order: order++ });
      for (let i = items.length - 1; i > 0;) {
        const up = (i - 1) >> 1;
        if (!less(items[i], items[up])) break;
        [items[i], items[up]] = [items[up], items[i]];
        i = up;
      }
    },
    pop() {
      const top = items[0];
      const last = items.pop();
      if (items.length > 0) {
        items[0] = last;
        for (let i = 0; ;) {
          const [l, r] = [2 * i + 1, 2 * i + 2];
          let m = i;
          if (l < items.length && less(items[l], items[m])) m = l;
          if (r < items.length && less(items[r], items[m])) m = r;
          if (m === i) break;
          [items[i], items[m]] = [items[m], items[i]];
          i = m;
        }
      }
      return top;
    },
  };
}

const hex = (bytes) => Buffer.from(bytes).toString('hex');
const word = (bytes, at, size) => new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)[size === 2 ? 'getUint16' : 'getUint32'](at, true);
const epochOf = (bytes) => word(bytes, 2, 2);
const pktOf = (bytes) => word(bytes, 4, 4);

/** The first window of `entries` ({ at, cost }, in time order) that takes more than the bucket could give. */
function overCap(entries, [rate, size]) {
  for (let i = 0; i < entries.length; i += 1) {
    let sum = 0;
    for (let j = i; j < entries.length; j += 1) {
      sum += entries[j].cost;
      if (sum * 1000 > size * 1000 + rate * (entries[j].at - entries[i].at)) return `${sum} from ${entries[i].at} to ${entries[j].at} ms`;
    }
  }
  return null;
}

/**
 * The design's list, for one seed: nothing stuck at the end, in the helper or in the sink;
 * nothing doubled (each epoch's events handled 1, 2, 3 and on, once each, and no down of what is
 * down nor up of what is up); nothing made up or old (each handled event is the one the phone
 * issued with that number in that epoch); every event once in an epoch whose last packet came;
 * and no window of time with more presses, wheel steps, text or moves than the caps could give.
 */
function checks({ helper, issued, lastSent, answered }) {
  const faults = [];
  const held = helper.held();
  if (held.buttons !== 0 || held.keys.length > 0) faults.push(`stuck: the helper holds ${JSON.stringify(held)} at the end`);

  let buttons = 0;
  const keys = new Set();
  const press = [];
  const wheel = [];
  const text = [];
  const moves = [];
  for (const [i, c] of helper.calls.entries()) {
    const at = helper.callsAt[i];
    if (c.call === 'button') {
      const bit = 1 << c.button;
      if (c.down === ((buttons & bit) !== 0)) faults.push(`doubled: button ${c.button} ${c.down ? 'down' : 'up'} twice, call ${i}`);
      buttons = c.down ? buttons | bit : buttons & ~bit;
      if (c.down) press.push({ at, cost: 1 });
    } else if (c.call === 'key') {
      if (c.down === keys.has(c.code)) faults.push(`doubled: key ${c.code} ${c.down ? 'down' : 'up'} twice, call ${i}`);
      if (c.down) keys.add(c.code);
      else keys.delete(c.code);
      if (c.down) press.push({ at, cost: 1 });
    } else if (c.call === 'release') {
      if ((c.buttons & ~buttons) !== 0 || c.keys.some((k) => !keys.has(k))) faults.push(`doubled: a release of what is not held, call ${i}`);
      buttons &= ~c.buttons;
      for (const k of c.keys) keys.delete(k);
    } else if (c.call === 'taps') {
      keys.delete(c.code);
      press.push({ at, cost: c.count });
    } else if (c.call === 'char') {
      press.push({ at, cost: 1 });
    } else if (c.call === 'wheel') {
      wheel.push({ at, cost: 1 });
    } else if (c.call === 'text') {
      text.push({ at, cost: c.text.length });
    } else if (c.call === 'move') {
      moves.push({ at, cost: 1 });
    }
  }
  if (buttons !== 0 || keys.size > 0) faults.push(`stuck: the sink holds buttons ${buttons} and keys ${[...keys]} at the end`);

  const byEpoch = new Map();
  for (const h of helper.handled) byEpoch.set(h.epoch, [...(byEpoch.get(h.epoch) ?? []), h]);
  for (const [epoch, list] of byEpoch) {
    for (const [i, h] of list.entries()) {
      if (h.number !== i + 1) faults.push(`doubled or out of order: event ${h.number} of epoch ${epoch} handled as number ${i + 1}`);
      const mine = issued.get(epoch)?.get(h.number);
      if (!mine || !isDeepStrictEqual(mine, h.event)) faults.push(`made up or old: event ${h.number} of epoch ${epoch} is not the phone's`);
    }
  }
  const once = [];
  for (const [epoch, pkt] of lastSent) {
    if (!answered.has(`${epoch}:${pkt}`)) continue;
    once.push(epoch);
    const [want, got] = [issued.get(epoch)?.size ?? 0, byEpoch.get(epoch)?.length ?? 0];
    if (got !== want) faults.push(`lost: epoch ${epoch}'s last packet came, yet ${got} of its ${want} events were handled`);
  }

  const caps = [
    ['presses', press, CAPS.presses],
    ['wheel steps', wheel, CAPS.wheel],
    ['text', text, CAPS.text],
    // A click's and a wheel step's own move count against their caps, the rest against the moves'.
    ['moves', moves, [CAPS.moves[0] + CAPS.presses[0] + CAPS.wheel[0], CAPS.moves[1] + CAPS.presses[1] + CAPS.wheel[1]]],
  ];
  for (const [name, entries, cap] of caps) {
    const over = overCap(entries, cap);
    if (over) faults.push(`over the cap: ${name}, ${over}`);
  }
  return { faults, once };
}

/**
 * Plays a recording under one seed's network. Gives `faults` (empty when every check held),
 * `seen` (what the network and the helper did, counted, so a test can tell the fuzz did its
 * work) and `run`: the seed's steps in the shared vectors' run form (each grant's start, each
 * packet as it arrived, each tick that did something, each suspension and end) with every sink
 * call and every answer the stand-in helper gave, for the replay in the helper's own gate.
 * `fault` puts a fault into the stand-in helper, to show the checks catch it.
 */
export function playSeed(recording, seed, { fault = null } = {}) {
  const rand = seeded(seed);
  const net = { up: wayOf(rand), down: wayOf(rand), ctl: 10 + Math.floor(rand() * 391) };
  const helper = standInHelper({ fault });
  const queue = timeline();
  const steps = [];
  const answers = [];
  const issued = new Map();
  const lastSent = new Map();
  const answered = new Set();
  const seen = { lost: 0, repeated: 0, late: 0, stale: 0, released: 0, once: 0, refusedByCap: 0, applied: 0 };
  let sender = SENDER_START;
  let phoneOn = true;
  let token = 0;
  let frameAt = null;
  let lastArrival = 0;
  let ctlAt = 0;
  let sameTime = { at: -1, count: 0 };

  /** Something sent one way: each copy lost, held back, late or on time. */
  const send = (way, time, item) => {
    const extra = way.repeat > 0 && rand() < way.again ? 1 + Math.floor(rand() * way.repeat) : 0;
    let arrived = 0;
    for (let copy = 0; copy <= extra; copy += 1) {
      if (rand() < way.loss) {
        seen.lost += 1;
        continue;
      }
      let when = time + way.latency + Math.floor(rand() * (way.hold + 1));
      if (rand() < way.late) {
        when += 200 + Math.floor(rand() * 1301);
        seen.late += 1;
      }
      arrived += 1;
      queue.push(when, item);
      if (item.kind === 'packet') lastArrival = Math.max(lastArrival, when);
    }
    if (arrived > 1) seen.repeated += 1;
  };
  const answerOut = (bytes, time) => {
    if (!bytes) return;
    answers.push(hex(bytes));
    send(net.down, time, { kind: 'answer', bytes });
  };
  const controlOut = (time, epoch, w, h) => {
    ctlAt = Math.max(ctlAt, time + net.ctl);
    queue.push(ctlAt, { kind: 'control', epoch, w, h });
  };

  const phone = (ev) => {
    if (!phoneOn) return;
    if (ev.at === sameTime.at && (sameTime.count += 1) > 200) throw new Error(`the sender keeps asking for ${ev.at} ms`);
    if (ev.at !== sameTime.at) sameTime = { at: ev.at, count: 0 };
    const r = inpSender(sender, ev);
    sender = r.state;
    if (sender.epoch !== 0) {
      const mine = issued.get(sender.epoch) ?? new Map();
      for (const u of sender.unconfirmed) if (!mine.has(u.number)) mine.set(u.number, u.event);
      issued.set(sender.epoch, mine);
    }
    for (const bytes of r.send) {
      lastSent.set(epochOf(bytes), pktOf(bytes));
      send(net.up, ev.at, { kind: 'packet', bytes });
    }
    if (r.due !== null) queue.push(r.due, { kind: 'phone', token: (token += 1) });
    if (sender.moved && frameAt === null) {
      frameAt = (Math.floor(ev.at / FRAME_MS) + 1) * FRAME_MS;
      queue.push(frameAt, { kind: 'frame' });
    }
  };

  for (const step of recording.steps) queue.push(step.at, { kind: 'script', step });
  queue.push(recording.end, { kind: 'quiet' });
  queue.push(HELPER_TICK_MS, { kind: 'tick' });

  while (queue.size > 0) {
    const item = queue.pop();
    const at = item.time;
    if (item.kind === 'script' && item.step.input) {
      phone({ type: 'input', at, items: item.step.input });
    } else if (item.kind === 'script') {
      const { begin, suspend, end } = item.step.helper;
      if (begin) {
        helper.begin(begin, at);
        steps.push({ at, begin });
        controlOut(at, begin.epoch, begin.w, begin.h);
      } else {
        answerOut(suspend ? helper.suspend(at) : helper.end(at), at);
        steps.push(suspend ? { at, suspend } : { at, end });
        controlOut(at, 0, 0, 0);
      }
    } else if (item.kind === 'packet') {
      const r = helper.handle(item.bytes, at);
      steps.push({ at, packet: hex(item.bytes) });
      if (r.gives === 'stale') seen.stale += 1;
      if (r.gives === 'answer') answered.add(`${epochOf(item.bytes)}:${pktOf(item.bytes)}`);
      answerOut(r.answer, at);
    } else if (item.kind === 'tick') {
      const before = helper.calls.length;
      const r = helper.tick(at);
      if (r.answer || helper.calls.length > before) steps.push({ at, tick: true });
      if (helper.calls.length > before) seen.released += 1;
      answerOut(r.answer, at);
      if (at + HELPER_TICK_MS <= Math.max(recording.end, lastArrival) + SILENCE_MS + 2 * HELPER_TICK_MS) queue.push(at + HELPER_TICK_MS, { kind: 'tick' });
    } else if (item.kind === 'quiet') {
      phoneOn = false;
    } else if (item.kind === 'answer') {
      phone({ type: 'answer', at, bytes: item.bytes });
    } else if (item.kind === 'control') {
      phone({ type: 'control', at, epoch: item.epoch, w: item.w, h: item.h });
    } else if (item.kind === 'frame') {
      frameAt = null;
      phone({ type: 'tick', at, frame: true });
    } else if (item.kind === 'phone' && item.token === token) {
      phone({ type: 'tick', at, frame: false });
    }
  }

  const { faults, once } = checks({ helper, issued, lastSent, answered });
  const lastEpoch = Math.max(0, ...lastSent.keys());
  seen.once = once.includes(lastEpoch) ? 1 : 0;
  seen.refusedByCap = helper.refused.cap ?? 0;
  seen.applied = helper.handled.length;
  return { faults, seen, run: { seed, steps, calls: helper.calls, answers } };
}

/** A recording's replay file: each seed's run, for the helper's own gate. A seed with a fault throws. */
export function replayFile(recording, seeds) {
  const runs = seeds.map((seed) => {
    const played = playSeed(recording, seed);
    if (played.faults.length > 0) throw new Error(`${recording.name}, seed ${seed}: ${played.faults.join('; ')}`);
    return played.run;
  });
  return { recording: recording.name, about: recording.about, runs };
}

/**
 * The page's half of the replay across the two programs: every seed of every recording, one file
 * a recording, into `folder` (screen.ps1 test makes it, names it in RIGWAKE_SCREEN_REPLAY_DIR, and
 * removes it after the helper's half). Gives each recording's name and its number of runs.
 */
export function writeReplays(folder, recordings = RECORDINGS_OF_THE_FUZZ) {
  const seeds = Array.from({ length: SEEDS }, (_, i) => i + 1);
  return recordings.map((recording) => {
    const file = replayFile(recording, seeds);
    writeFileSync(join(folder, `${recording.name}.json`), JSON.stringify(file));
    return { name: recording.name, runs: file.runs.length };
  });
}
