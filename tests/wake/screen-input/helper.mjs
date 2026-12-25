// The page's stand-in helper: a test-only model of the helper's gate on the recorder sink, for
// the Node half of the fuzz and the replay across the two programs. Test data only.
// Design: "Fuzzed replays" and "Build step 1: as built, the helper's half" in
// docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md. It follows the gate's steps
// 1 to 9, its release all, its caps and its answers (wake/screen/src/input/gate.rs) with the
// recorder's defaults: every move arrives, no call fails, and the window with the keyboard always
// lets a read count. So no up is ever owed and no read-back sends anything, and neither is
// modelled; a keyboard window that would need them throws. What the check at a place finds may be
// set. It gives exactly the calls and answers of the shared vectors' inp.runs, and the real gate
// must give exactly its calls and answers on every fuzzed run.
import { readInp, INP_KEYS } from '../../../wake/app/screen-input.js';

/** Something held and no good packet for this long: release all. */
export const SILENCE_MS = 500;
/** The bad packet of an epoch that ends control. */
export const BAD_MOST = 8;
/** Refusal records go out again in every answer for this long, the newest 8. */
const REFUSALS_MS = 1000;
const REFUSALS_MOST = 8;
/** Keys held at once. */
const HELD_MOST = 8;
/** The refusal reasons' numbers on the wire. */
const REASONS = Object.freeze({ grant: 1, cap: 2, admin: 4, desktop: 5, own: 6, nokey: 7, full: 8, mods: 9, aim: 10, nofocus: 11, lock: 12 });
/** "Rate caps": each a bucket that starts full, as [per second, size]. */
export const CAPS = Object.freeze({
  packets: [500, 500], moves: [240, 60], presses: [60, 60], wheel: [120, 30], text: [2000, 2000],
});
const [LEFT_CTRL, LEFT_SHIFT, LEFT_ALT, LEFT_WIN] = ['ControlLeft', 'ShiftLeft', 'AltLeft', 'MetaLeft'].map((k) => INP_KEYS[k]);
const SCALE_MOST = 65535;

/** A pixel on Windows' absolute scale, as the helper's scale.rs: null when it is not on the side. */
export function absolute(pixel, size) {
  if (pixel >= size) return null;
  return Math.min(SCALE_MOST, Math.floor((pixel * 65536 + size - 1) / size));
}

/** What a check found, and what it means: the refusal, and the blocked flag (null: no change). */
function decide(found, target) {
  if (found === 'normal') return null;
  if (found === 'admin' || found === 'unknown') return 'admin';
  if (found === 'own') return 'own';
  if (found === 'desktop') return 'desktop';
  if (found === 'nowindow') return target === 'keyboard' ? 'nofocus' : 'admin';
  throw new Error(`no check result ${found}`);
}
function blocks(found, target) {
  if (found === 'normal') return false;
  if (found === 'own' || (found === 'nowindow' && target === 'keyboard')) return null;
  return true;
}

/** A bucket in thousandths of a token, the time in whole ms: exact, as the helper's is in ns. */
function bucket([rate, size]) {
  let level = size * 1000;
  let filled = 0;
  return (count, now) => {
    if (now > filled) {
      level = Math.min(size * 1000, level + (now - filled) * rate);
      filled = now;
    }
    if (count * 1000 > level) return false;
    level -= count * 1000;
    return true;
  };
}

/** An answer's bytes, as the helper's write_answer. */
function answerBytes(a) {
  const out = new Uint8Array(28 + a.keys.length + 5 * a.refusals.length);
  const v = new DataView(out.buffer);
  [out[0], out[1]] = [3, 1];
  v.setUint16(2, a.epoch, true);
  v.setUint32(4, a.ans, true);
  v.setUint32(8, a.pkt, true);
  v.setUint32(12, a.done, true);
  v.setUint32(16, a.t, true);
  v.setUint16(20, 0, true);
  [out[22], out[23], out[24], out[25]] = [a.buttons, a.blocked ? 0x04 : 0, a.keys.length, a.refusals.length];
  out.set(a.keys, 28);
  a.refusals.forEach((r, i) => {
    v.setUint32(28 + a.keys.length + 5 * i, r.event, true);
    out[28 + a.keys.length + 5 * i + 4] = REASONS[r.reason];
  });
  return out;
}

/**
 * A stand-in helper with no grant, nothing held and every cap full, its clock at 0 ms. `stop`, if
 * given ({ afterCalls, mark }), raises the stopped mark from the first read after that many calls.
 * Times are whole ms. Its sink's calls are kept in `calls`, in the runs' form, with the time of
 * each in `callsAt`; every event handled is kept in `handled` as { epoch, number, event, at }, and
 * the refusals are counted by reason in `refused`. `fault`, for the fuzz's own test only, puts in
 * a fault: 'repeat' handles a repeated event again, 'silence' never lets go for silence.
 * `noKey`, empty unless a test gives it, lists the units the PC's layout has no key for: the sink
 * refuses each with nokey, as the gate's sink does, and makes no call. `lacks(units)` sets it later.
 */
export function standInHelper({ stop = null, fault = null, noKey = [] } = {}) {
  let missing = [...noKey];
  const caps = Object.fromEntries(Object.entries(CAPS).map(([name, cap]) => [name, bucket(cap)]));
  const g = {
    grant: 0, can: { ptr: false, key: false, txt: false }, live: false, on: false, open: false, epoch: 0, w: 0, h: 0,
    pkt: 0, done: 0, ans: 0, bad: 0, heard: 0, place: null, buttons: 0, keys: [], refusals: [], blocked: false,
    at: 'normal', keyboard: 'normal', now: 0,
  };
  const calls = [];
  const callsAt = [];
  const handled = [];
  const refused = {};
  const call = (c) => {
    calls.push(c);
    callsAt.push(g.now);
  };
  const holds = () => g.buttons !== 0 || g.keys.length > 0;
  const stopped = () => (stop && calls.length >= stop.afterCalls ? stop.mark : 0);
  const HALT = Symbol('halted');
  const mayGo = () => {
    if (!(g.open && stopped() < g.grant)) throw HALT;
  };

  function releaseAll() {
    g.open = false;
    if (!holds()) return false;
    call({ call: 'release', buttons: g.buttons, keys: [...g.keys].reverse() });
    g.buttons = 0;
    g.keys = [];
    return true;
  }
  function grantEnded() {
    g.live = false;
    g.on = false;
    g.open = false;
  }
  function answer() {
    g.ans += 1;
    g.refusals = g.refusals.filter((r) => g.now - r.at <= REFUSALS_MS);
    return answerBytes({
      epoch: g.epoch, ans: g.ans, pkt: g.pkt, done: g.done, t: (g.now * 90) % 2 ** 32, buttons: g.buttons,
      blocked: g.blocked, keys: [...g.keys].sort((a, b) => a - b), refusals: g.refusals.slice(-REFUSALS_MOST),
    });
  }
  function refuse(number, reason) {
    refused[reason] = (refused[reason] ?? 0) + 1;
    g.refusals = g.refusals.filter((r) => g.now - r.at <= REFUSALS_MS);
    g.refusals.push({ at: g.now, event: number, reason });
    if (g.refusals.length > REFUSALS_MOST) g.refusals.shift();
  }
  function checked(number, target) {
    const found = target === 'keyboard' ? g.keyboard : g.at;
    const blocked = blocks(found, target);
    if (blocked !== null) g.blocked = blocked;
    const reason = decide(found, target);
    if (reason) refuse(number, reason);
    return !reason;
  }
  function capped(number, cap, cost) {
    if (caps[cap](cost, g.now)) return false;
    refuse(number, 'cap');
    return true;
  }
  /** The pointer to a click's or a wheel step's place: the move call, then its place on the scale. */
  function aim(x, y) {
    const [nx, ny] = [absolute(x, g.w), absolute(y, g.h)];
    mayGo();
    g.place = { x, y };
    call({ call: 'move', nx, ny });
    return { nx, ny };
  }

  function event(number, e) {
    mayGo();
    const bit = e.kind === 'btn' ? 1 << e.button : 0;
    if (e.kind === 'rel') {
      releaseAll();
      g.open = true;
    } else if (e.kind === 'btn' && e.action === 0) {
      if ((g.buttons & bit) === 0) return;
      call({ call: 'button', button: e.button, down: false, nx: absolute(e.x, g.w), ny: absolute(e.y, g.h) });
      g.place = { x: e.x, y: e.y };
      g.buttons &= ~bit;
    } else if (e.kind === 'key' && e.action === 0) {
      if (!g.keys.includes(e.code)) return;
      call({ call: 'key', code: e.code, down: false });
      g.keys = g.keys.filter((k) => k !== e.code);
    } else if (e.kind === 'btn') {
      if ((g.buttons & bit) !== 0) return;
      if (!g.can.ptr) return refuse(number, 'grant');
      if (!checked(number, 'at') || capped(number, 'presses', 1)) return;
      const { nx, ny } = aim(e.x, e.y);
      mayGo();
      call({ call: 'button', button: e.button, down: true, nx, ny });
      g.buttons |= bit;
    } else if (e.kind === 'whl') {
      if (!g.can.ptr) return refuse(number, 'grant');
      if (!checked(number, 'at') || capped(number, 'wheel', 1)) return;
      const { nx, ny } = aim(e.x, e.y);
      mayGo();
      call({ call: 'wheel', dx: e.dx, dy: e.dy, nx, ny });
    } else if (e.kind === 'key' && e.action === 1) {
      if (g.keys.includes(e.code)) return;
      if (!g.can.key) return refuse(number, 'grant');
      if (g.keys.length >= HELD_MOST) return refuse(number, 'full');
      if (!checked(number, 'keyboard') || capped(number, 'presses', 1)) return;
      mayGo();
      call({ call: 'key', code: e.code, down: true });
      g.keys.push(e.code);
    } else if (e.kind === 'key') {
      if (!g.can.key) return refuse(number, 'grant');
      if (!checked(number, 'keyboard') || capped(number, 'presses', e.count)) return;
      mayGo();
      call({ call: 'taps', code: e.code, count: e.count });
      g.keys = g.keys.filter((k) => k !== e.code);
    } else if (e.kind === 'chr') {
      if (!g.can.key) return refuse(number, 'grant');
      if (g.keys.includes(LEFT_WIN) && (e.unit === 0x6c || e.unit === 0x4c)) return refuse(number, 'lock');
      if (!checked(number, 'keyboard') || capped(number, 'presses', 1)) return;
      mayGo();
      if (missing.includes(e.unit)) return refuse(number, 'nokey');
      call({ call: 'char', unit: e.unit, shift: g.keys.includes(LEFT_SHIFT) });
    } else if (e.kind === 'txt') {
      if (!g.can.txt) return refuse(number, 'grant');
      if ([LEFT_CTRL, LEFT_ALT, LEFT_WIN].some((k) => g.keys.includes(k))) return refuse(number, 'mods');
      if (!checked(number, 'keyboard') || capped(number, 'text', e.text.length)) return;
      mayGo();
      call({ call: 'text', text: e.text });
    }
  }

  /** Step 8: the held sets matched one way, newest press first, then the pointer. */
  function state(p) {
    const buttons = g.buttons & ~p.buttons;
    const keys = [...g.keys].reverse().filter((k) => !p.keys.includes(k));
    if (buttons !== 0 || keys.length > 0) {
      call({ call: 'release', buttons, keys });
      g.buttons &= ~buttons;
      g.keys = g.keys.filter((k) => !keys.includes(k));
    }
    if (!p.pos || !g.can.ptr || (g.place?.x === p.x && g.place?.y === p.y)) return;
    if (!caps.moves(1, g.now)) return;
    mayGo();
    g.place = { x: p.x, y: p.y };
    call({ call: 'move', nx: absolute(p.x, g.w), ny: absolute(p.y, g.h) });
  }

  function stoppedDuring() {
    releaseAll();
    grantEnded();
    return { gives: 'stopped', answer: answer() };
  }

  return {
    calls, callsAt, handled, refused,
    held: () => ({ buttons: g.buttons, keys: [...g.keys] }),
    epoch: () => g.epoch,
    /** The units the PC's layout has no key for, from now on. */
    lacks(units) {
      missing = [...units];
    },
    /** Starts an epoch: release all first. Numbers that could bring old events back throw. */
    begin({ grant, epoch, w, h, can }, at) {
      g.now = at;
      releaseAll();
      const same = grant === g.grant;
      if (grant === 0 || epoch === 0 || grant < g.grant || (same && epoch <= g.epoch)) throw new Error('numbers that could bring old events back');
      if (!same) g.blocked = false;
      Object.assign(g, { grant, can: { ...can }, epoch, w, h, pkt: 0, done: 0, ans: 0, bad: 0, place: null, refusals: [] });
      g.heard = at;
      g.live = true;
      g.on = true;
      g.open = true;
    },
    /** What the checks find from now on: at a place, and at the window with the keyboard. */
    checks({ at, keyboard }) {
      if (keyboard !== 'normal' && keyboard !== 'own') throw new Error(`a keyboard window that is ${keyboard} is not modelled`);
      decide(at, 'at');
      Object.assign(g, { at, keyboard });
    },
    suspend(at) {
      g.now = at;
      if (!g.live) return null;
      releaseAll();
      g.on = false;
      return answer();
    },
    end(at) {
      g.now = at;
      releaseAll();
      if (!g.live) return null;
      grantEnded();
      return answer();
    },
    /** One packet that arrived now: what became of it, and the answer's bytes or null. */
    handle(bytes, at) {
      g.now = at;
      if (!caps.packets(1, at)) return { gives: 'flood', answer: null };
      const read = readInp(bytes, { epoch: g.epoch, w: g.w, h: g.h });
      if (read.stale) return { gives: 'stale', answer: null };
      if (read.fault) {
        g.bad += 1;
        if (!g.live || g.bad < BAD_MOST) return { gives: 'bad', answer: null };
        releaseAll();
        grantEnded();
        return { gives: 'protocol', answer: answer() };
      }
      if (!g.on) return { gives: 'off', answer: null };
      const p = read.reads;
      g.heard = at;
      const newest = p.pkt > g.pkt;
      g.pkt = Math.max(g.pkt, p.pkt);
      let whole = true;
      try {
        for (const [i, e] of p.events.entries()) {
          const number = p.next - p.events.length + i;
          if (number <= g.done && fault === 'repeat') {
            event(number, e);
            handled.push({ epoch: g.epoch, number, event: e, at });
          }
          if (number <= g.done) continue;
          if (number !== g.done + 1) {
            whole = false;
            break;
          }
          event(number, e);
          handled.push({ epoch: g.epoch, number, event: e, at });
          g.done = number;
        }
        if (whole && newest && g.done + 1 === p.next) state(p);
      } catch (halted) {
        if (halted !== HALT) throw halted;
        return stoppedDuring();
      }
      return { gives: 'answer', answer: answer() };
    },
    /** The timers: the stopped mark while control is on, then silence. */
    tick(at) {
      g.now = at;
      if (g.on && stopped() >= g.grant) {
        releaseAll();
        grantEnded();
        return { gives: 'stopped', answer: answer() };
      }
      let sent = false;
      if (g.on && holds() && at - g.heard >= SILENCE_MS && fault !== 'silence') {
        sent = releaseAll();
        g.open = true;
      }
      return { gives: 'ticked', answer: g.live && sent ? answer() : null };
    },
  };
}

const hex = (bytes) => Buffer.from(bytes).toString('hex');
const fromHex = (text) => Uint8Array.from(Buffer.from(text, 'hex'));

/**
 * Plays a run of the shared vectors' form into a stand-in helper, as the helper's runs.rs plays
 * it into the gate. Gives what each step gave: { gives, calls, answer } with the answer in hex.
 */
export function playRun(run) {
  const helper = standInHelper({ stop: run.stop ?? null });
  return run.steps.map((step) => {
    const before = helper.calls.length;
    let gave = { gives: null, answer: null };
    if (step.begin) helper.begin(step.begin, step.at);
    else if (step.packet !== undefined) gave = helper.handle(fromHex(step.packet), step.at);
    else if (step.tick) gave = helper.tick(step.at);
    else if (step.checks) helper.checks(step.checks);
    else if (step.suspend) gave.answer = helper.suspend(step.at);
    else if (step.end) gave.answer = helper.end(step.at);
    else throw new Error(`a step of no known kind: ${JSON.stringify(step)}`);
    return { gives: gave.gives, calls: helper.calls.slice(before), answer: gave.answer ? hex(gave.answer) : null };
  });
}
