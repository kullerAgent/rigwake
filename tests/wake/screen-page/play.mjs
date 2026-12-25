// The helper's part in the tests of the screen page's driver, and the steps of a session.
// The test plays the helper: it opens the page's sealed start with the pairing's keys and seals
// an offer or a no back, and then it is the helper's end of the link: the two data channels,
// the video's track, hello, state, stats, pongs and shown frames. Stage 2 adds control: hello's
// ctl, ctl_state, the grant and its refusals, control on and off, and inp with the gate of
// tests/wake/screen-input/helper.mjs behind it. All of it goes through the stand-in browser of
// harness.mjs: nothing listens on a port and nothing touches the network.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { advance, channel, clock, plan, seen, settle, state, timers, until } from './harness.mjs';
import { standInHelper } from '../screen-input/helper.mjs';

export const OFFER_SDP = 'v=0\r\no=- 3 4 IN IP4 127.0.0.1\r\na=fingerprint:sha-256 01:23:45:67\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n';
export const HELLO = '{"y":"hello","v":1,"w":1280,"h":720,"fps":60,"src":"pattern","hdr":false,"ver":"0.1.0"}';
/** The hello of a PC whose monitor is in HDR mode. */
export const HELLO_HDR = HELLO.replace('"hdr":false', '"hdr":true');
export const STATS ='{"y":"stats","mbps":24.0,"est":24000000,"enc_ms":5.30,"fps":60}';
export const BYE_CLOSED = '{"y":"bye","r":"closed"}';
/** `d` is full access's, with live: which of Windows' own screens is in the picture. */
export const stateText = (s, d) => JSON.stringify({ y: 'state', s, ...(d ? { d } : {}) });
export const byeText = (r) => JSON.stringify({ y: 'bye', r });

// Stage 2: the helper's control messages, as channel.rs writes them.
/** The hello of a helper that can do control. */
export const HELLO_CTL = HELLO.replace('}', ',"ctl":1}');
export const ctlStateText = (allow) => JSON.stringify({ y: 'ctl_state', bonded: true, allow });
export const grantText = (a, g, dbl) => JSON.stringify({ y: 'grant', a, g, can: ['ptr', 'key', 'txt'], ...(dbl === undefined ? {} : { dbl }) });
export const ctlNoText = (a, r) => JSON.stringify({ y: 'ctl_no', a, r });
/** control on carries the epoch; control off has none. */
export const controlText = ({ on, g, e, r, keep }) => JSON.stringify(on ? { y: 'control', on, g, e, r, keep } : { y: 'control', on, g, r, keep });
/** The picture's size in HELLO: the helper's grants are on it. */
export const PICTURE = { w: 1280, h: 720 };

// Stage 2, build step 4: the helper's bond messages, as channel.rs writes them, and the helper's
// own maths for the commitment and the code, through Node's hash and not the page's way to it.
// Every value here is made up for the tests.
/** The hello of an unbonded link: a helper that can do control, and a picture of no size. */
export const HELLO_BOND = '{"y":"hello","v":1,"w":0,"h":0,"fps":60,"src":"pattern","hdr":false,"ver":"0.2.0","ctl":1}';
/** The once-a-second stats of a link with no picture: all zeros but the estimate. */
export const STATS_IDLE = '{"y":"stats","mbps":0,"est":24000000,"enc_ms":0,"fps":0}';
export const ctlStateOf = (bonded, allow) => JSON.stringify({ y: 'ctl_state', bonded, allow });
const b64url = (bytes) => Buffer.from(bytes).toString('base64url');
export const bondNonceText = (nH) => JSON.stringify({ y: 'bond_nonce', n: b64url(nH) });
export const bondShowText = (s) => JSON.stringify({ y: 'bond_show', s });
export const bondKeyText = ({ b, u, d }) => JSON.stringify({ y: 'bond_key', k: b64url(b), u, d });
export const bondNoText = (r) => JSON.stringify({ y: 'bond_no', r });
/** 32 made-up bytes, other ones for each seed. */
export const made32 = (seed) => Uint8Array.from({ length: 32 }, (_, i) => (i * 29 + seed * 53 + 7) & 0xff);
/** The two certificates' fingerprints, the helper's random number, and the secret and names its bond_key carries. */
export const PC_PRINT = made32(1);
export const PHONE_PRINT = made32(2);
export const NH = made32(3);
export const BOND_B = made32(4);
export const BOND_U = 'rws-bondUp'.padEnd(26, '0');
export const BOND_D = 'rws-bondDown'.padEnd(26, '0');
/** A description that names one certificate's fingerprint as Chrome writes it: 32 pairs of capital hex. */
export const sdpWith = (print) => [
  'v=0', 'o=- 5 6 IN IP4 127.0.0.1', 's=-', 't=0 0', 'm=application 9 UDP/DTLS/SCTP webrtc-datachannel',
  `a=fingerprint:sha-256 ${Array.from(print, (b) => b.toString(16).padStart(2, '0').toUpperCase()).join(':')}`,
  'a=setup:actpass', 'a=mid:0', '',
].join('\r\n');
const sha256 = (...parts) => new Uint8Array(createHash('sha256').update(Buffer.concat(parts.map((part) => Buffer.from(part)))).digest());
/** c as the helper checks it: SHA-256 of "rws-bond c1" then nP. */
export const helperCommitment = (nP) => sha256(Buffer.from('rws-bond c1'), nP);
/** The six digits as the helper makes them, from both fingerprints, the sid's 8 bytes and both numbers. */
export function helperCode({ pc, phone, sid, nP, nH }) {
  const t = sha256(Buffer.from('rws-bond t1'), pc, phone, Buffer.from(sid, 'hex'), nP, nH);
  return String(Buffer.from(t).readUInt32BE(0) % 1_000_000).padStart(6, '0');
}
const ALL = { ptr: true, key: true, txt: true };
/** One event of the stream, as ntfy and its stand-in write it. */
export const event = (message) => JSON.stringify({ id: 'dev1', time: 1, event: 'message', topic: 't', message });
const nowS = () => Math.floor(clock.wall / 1000);
/** The helper's clock runs this far ahead of the page's. */
const AHEAD = 1000;

/** The steps of a session on the loaded page, with the helper's side played with `keys`. */
export function player({ els, logic }, keys) {
  const tap = () => (els.dial.hidden ? els.mainButton : els.view).fire('click');
  const readUp = async (call) => JSON.parse(await logic.open(keys.up, 'up', call.init.body));
  const sealDown = (message) => logic.seal(keys.down, 'down', JSON.stringify(message));

  /** Leaves any session, on a new day with nothing counted, a full second after the last start. */
  async function fresh() {
    if (!els.stage.hidden) els.close.fire('click');
    await advance(1500);
    clock.wall += 86_400_000;
    assert.equal(timers.size, 0, 'no timer is left from the test before');
  }

  /**
   * The tap, the stream opening and the start going out. `begin` is another way the session can
   * begin, in place of the tap; it may take its time.
   */
  async function toReply(begin = tap) {
    const sources = seen.sources.length;
    const fetches = seen.fetches.length;
    const begun = begin();
    if (begun) await begun;
    assert.equal(state(), 'asking');
    const source = seen.sources[sources];
    assert.ok(source, 'a stream was opened');
    source.opens();
    await until(() => seen.fetches.length > fetches, 'the start');
    const startCall = seen.fetches[fetches];
    const start = await readUp(startCall);
    await settle();
    return { source, start, startCall };
  }

  const offerFor = (start, sdp = OFFER_SDP) => sealDown({ y: 'offer', sid: start.sid, t: nowS(), sdp });
  const noFor = (start, r) => sealDown({ y: 'no', sid: start.sid, t: nowS(), r });

  /** As far as the answer going out. */
  async function toLinking(begin) {
    const r = await toReply(begin);
    const pcs = seen.pcs.length;
    const fetches = seen.fetches.length;
    r.source.says(event(await offerFor(r.start)));
    await until(() => seen.fetches.length > fetches, 'the answer');
    r.pc = seen.pcs[pcs];
    r.answerCall = seen.fetches[fetches];
    r.answer = await readUp(r.answerCall);
    await settle();
    return r;
  }

  /** The helper's side of a link that came up: both channels, and the video's track. */
  function linkUp(r) {
    r.ctl = channel('ctl');
    r.fast = channel('fast');
    r.stream = { id: 'the PC stream' };
    r.receiver = {};
    r.pinged = 0;
    r.frames = 0;
    r.beatAt = clock.steady + 950;
    r.pc.stats = new Map([
      ['T', { type: 'transport', bytesReceived: 1000 }],
      ['P', { type: 'candidate-pair', requestsReceived: 1, responsesReceived: 1 }],
      ['V', {
        type: 'inbound-rtp', kind: 'video', bytesReceived: 0, framesDecoded: 0, totalDecodeTime: 0, jitterBufferDelay: 0,
        jitterBufferEmittedCount: 0, framesDropped: 0, packetsLost: 0, keyFramesDecoded: 1,
      }],
    ]);
    r.pc.connectionState = 'connected';
    r.pc.iceConnectionState = 'connected';
    r.pc.onconnectionstatechange();
    r.pc.ondatachannel({ channel: r.ctl });
    r.pc.ondatachannel({ channel: r.fast });
    r.pc.ontrack({ receiver: r.receiver, streams: [r.stream], track: {} });
  }

  async function toLinked(begin) {
    const r = await toLinking(begin);
    linkUp(r);
    await settle();
    return r;
  }

  /** How far the helper's clock is ahead of the page's on this link: `r.ahead`, where a test has set it. */
  const ahead = (r) => r.ahead ?? AHEAD;

  /** Calls the video's frame callback with the count of frames shown so far. */
  function callFrame(r) {
    const shownAt = clock.steady + 5;
    els.video.frame(clock.steady, {
      presentedFrames: r.frames, width: 1280, height: 720, expectedDisplayTime: shownAt,
      rtpTimestamp: Math.round((shownAt + ahead(r) - 35) * 90) % 2 ** 32,
    });
  }

  /** One callback for shown frames: three since the last one, captured 35 ms before they are shown. */
  function showFrame(r) {
    r.frames += 3;
    callFrame(r);
  }

  /** A callback with no new frame: the count is the one the last callback gave. */
  function repeatFrame(r) {
    callFrame(r);
  }

  /** Answers every ping the page has sent since the last call, at once. */
  function answerPings(r) {
    for (; r.pinged < r.ctl.sent.length; r.pinged++) {
      const m = JSON.parse(r.ctl.sent[r.pinged]);
      if (m.y === 'ping') r.ctl.onmessage({ data: JSON.stringify({ y: 'pong', id: m.id, t1: clock.steady + ahead(r) }) });
    }
  }

  /** A second of the PC's sending, as Chrome's statistics count it: 60 frames, 24 megabits. */
  function countSecond(r) {
    r.pc.stats.get('T').bytesReceived += 3_000_000;
    const v = r.pc.stats.get('V');
    v.bytesReceived += 3_000_000;
    v.framesDecoded += 60;
    v.totalDecodeTime += 60 * 0.0002;
    v.jitterBufferDelay += 60 * 0.009;
    v.jitterBufferEmittedCount += 60;
  }

  /** As far as the first shown frame. */
  async function toLive(begin) {
    const r = await toLinked(begin);
    r.ctl.onmessage({ data: HELLO });
    r.ctl.onmessage({ data: stateText('live') });
    showFrame(r);
    await settle();
    assert.equal(state(), 'live');
    return r;
  }

  // ---- Stage 2: the helper's side of control ----
  // The grant's flow as the helper runs it (see "The grant" in the stage 2 design), with the gate
  // of tests/wake/screen-input/helper.mjs behind inp: every packet the page sends goes through it,
  // and its answers come back on inp.

  /**
   * As far as a live picture from a helper that can do control, with Allow control ticked or not.
   * `begin` is another way the session can begin, as for toReply.
   */
  async function toControllable({ allow = true, begin } = {}) {
    const r = await toLinked(begin);
    r.ctl.onmessage({ data: HELLO_CTL });
    r.ctl.onmessage({ data: ctlStateText(allow) });
    r.ctl.onmessage({ data: stateText('live') });
    showFrame(r);
    await settle();
    assert.equal(state(), 'live');
    r.said = 0;
    r.gate = standInHelper();
    r.inps = [];
    return r;
  }

  /** What the page said about control on ctl since the last call: its asks and ends, as parsed texts. */
  function said(r) {
    const texts = r.ctl.sent.slice(r.said);
    r.said = r.ctl.sent.length;
    return texts.map((text) => JSON.parse(text)).filter((m) => m.y === 'ctl_ask' || m.y === 'ctl_end' || m.y === 'lock_pc');
  }

  /** The helper adds a new inp for a grant: open at once, or still connecting. */
  function openInp(r, readyState = 'open') {
    const inp = channel('inp', readyState);
    inp.answered = 0;
    r.pc.ondatachannel({ channel: inp });
    r.inp = inp;
    r.inps.push(inp);
    return inp;
  }

  /** A channel of the helper's opens. */
  function opens(inp) {
    inp.readyState = 'open';
    inp.onopen?.({});
  }

  /** The helper closes an inp, as it does when a grant ends. */
  function closeInp(inp) {
    inp.readyState = 'closed';
    inp.onclose?.({});
  }

  /**
   * The helper grants ask `a`, steps 5 to 7 of the grant's flow: inp added, then grant, then
   * the gate opened for grant `g` at epoch `e` and control on. `inp: false` leaves inp out.
   */
  function grant(r, a, { g = 7, e = 1, dbl = 500, inp = true } = {}) {
    if (inp) openInp(r);
    r.ctl.onmessage({ data: grantText(a, g, dbl) });
    r.gate.begin({ grant: g, epoch: e, w: PICTURE.w, h: PICTURE.h, can: ALL }, clock.steady);
    r.ctl.onmessage({ data: controlText({ on: true, g, e, r: 'granted', keep: true }) });
    r.g = g;
    r.e = e;
  }

  /** The helper ends the grant: release all, control off with its reason, then inp closed. */
  function endGrant(r, why) {
    r.gate.end(clock.steady);
    r.ctl.onmessage({ data: controlText({ on: false, g: r.g, r: why, keep: false }) });
    closeInp(r.inp);
  }

  /**
   * The page's packets on inp since the last call go through the gate, each answered on that inp.
   * Gives what the gate made of each: 'answer', 'stale', 'off' and so on.
   */
  function answerInp(r, inp = r.inp) {
    const gave = [];
    if (!inp) return gave;
    for (; inp.answered < inp.sent.length; inp.answered++) {
      const out = r.gate.handle(inp.sent[inp.answered], clock.steady);
      gave.push(out.gives);
      if (out.answer && inp.readyState === 'open') inp.onmessage?.({ data: out.answer.buffer });
    }
    return gave;
  }

  /**
   * Lets `ms` pass on a link that is up, in steps of 50 ms. With `frames` the PC's picture keeps
   * coming; with `heartbeat` its stats message and Chrome's counts do; with `pongs` its pongs.
   * With `repeats` the frame callback is called in every step with no new frame. Where control
   * has an inp, the gate answers what the page sent on it, unless `answers` is false.
   */
  async function pass(r, ms, { frames = true, heartbeat = true, pongs = true, repeats = false, answers = true } = {}) {
    for (let t = 0; t < ms; t += 50) {
      await advance(50);
      if (!els.video.frame) return; // the session is over
      if (frames) showFrame(r);
      if (repeats) repeatFrame(r);
      if (pongs) answerPings(r);
      if (answers && r.gate) answerInp(r);
      // Once a second, just before the page reads Chrome's statistics.
      if (heartbeat && clock.steady >= r.beatAt) {
        countSecond(r);
        r.ctl.onmessage({ data: STATS });
      }
      while (clock.steady >= r.beatAt) r.beatAt += 1000;
    }
  }

  // ---- Stage 2, build step 4: the helper's side of the bond ----
  // The bond's session has steps of its own: its card is 'pairing' from the tap on, never Asking,
  // and its link has ctl alone, with no picture. The steps follow "The one-time bond" in the
  // stage 2 design: hello with ctl, ctl_state not bonded and state / unbonded; bond_nonce after the
  // page's bond_ask; bond_show after its bond_open; bond_key after the click at the PC.

  /** The tap on Finish pairing, or on a failed bond's Try again, the stream opening and the start going out. */
  async function bondToReply() {
    const sources = seen.sources.length;
    const fetches = seen.fetches.length;
    els.mainButton.fire('click');
    assert.equal(state(), 'pairing');
    const source = seen.sources[sources];
    assert.ok(source, 'a stream was opened');
    source.opens();
    await until(() => seen.fetches.length > fetches, 'the start');
    const startCall = seen.fetches[fetches];
    const start = await readUp(startCall);
    await settle();
    return { source, start, startCall };
  }

  /**
   * As far as the bond's link being up: the offer names the helper's certificate and the page's
   * answer its own (`pcPrint` and `phonePrint`, 32 bytes each; or whole descriptions as `offerSdp`
   * and `answerSdp`). The helper opens ctl, and there is no track.
   */
  async function bondToLinked({ pcPrint = PC_PRINT, phonePrint = PHONE_PRINT, offerSdp = sdpWith(pcPrint), answerSdp = sdpWith(phonePrint) } = {}) {
    const r = await bondToReply();
    const pcs = seen.pcs.length;
    const fetches = seen.fetches.length;
    plan.answerSdp = answerSdp;
    try {
      r.source.says(event(await offerFor(r.start, offerSdp)));
      await until(() => seen.fetches.length > fetches, 'the answer');
    } finally {
      plan.answerSdp = null;
    }
    r.pc = seen.pcs[pcs];
    r.answerCall = seen.fetches[fetches];
    r.answer = await readUp(r.answerCall);
    r.prints = { pc: pcPrint, phone: phonePrint };
    await settle();
    r.ctl = channel('ctl');
    r.pinged = 0;
    r.beatAt = clock.steady + 950;
    r.pc.stats = new Map([
      ['T', { type: 'transport', bytesReceived: 1000 }],
      ['P', { type: 'candidate-pair', requestsReceived: 1, responsesReceived: 1 }],
    ]);
    r.pc.connectionState = 'connected';
    r.pc.iceConnectionState = 'connected';
    r.pc.onconnectionstatechange();
    r.pc.ondatachannel({ channel: r.ctl });
    await settle();
    return r;
  }

  /** What an unbonded link's helper says first. */
  function sayUnbonded(r) {
    r.ctl.onmessage({ data: HELLO_BOND });
    r.ctl.onmessage({ data: ctlStateOf(false, false) });
    r.ctl.onmessage({ data: stateText('unbonded') });
  }

  /** The page's texts on ctl about the bond and its bye, in the order they went, as parsed texts. Pings are left out. */
  const bondSaid = (r) => r.ctl.sent.map((text) => JSON.parse(text)).filter((m) => m.y.startsWith('bond_') || m.y === 'bye');

  /** As far as the page's bond_ask: `r.ask` is that message. */
  async function toBondAsk(options) {
    const r = await bondToLinked(options);
    sayUnbonded(r);
    await until(() => bondSaid(r).length > 0, 'bond_ask');
    [r.ask] = bondSaid(r);
    return r;
  }

  /**
   * The helper's bond_nonce with its number: the page's bond_open comes back at once. `r.open` is
   * that message, and `r.code` the six digits as the helper makes them from what it holds.
   */
  function bondNonce(r, nH = NH) {
    r.ctl.onmessage({ data: bondNonceText(nH) });
    r.open = bondSaid(r).find((m) => m.y === 'bond_open');
    assert.ok(r.open, 'bond_open went out');
    const nP = new Uint8Array(Buffer.from(r.open.n, 'base64url'));
    r.code = helperCode({ ...r.prints, sid: r.start.sid, nP, nH });
  }

  /** The helper's bond_show: the code window is up for `s` seconds. The code card comes up. */
  async function bondShow(r, s = 120) {
    r.ctl.onmessage({ data: bondShowText(s) });
    await until(() => !els.bondCode.hidden, 'the code card');
  }

  /** As far as the code card. */
  async function toBondCode({ nH, s, ...options } = {}) {
    const r = await toBondAsk(options);
    bondNonce(r, nH);
    await bondShow(r, s);
    return r;
  }

  /** As far as the phone's question: the helper's bond_key, as after Matches at the PC. */
  async function toBondQuestion({ b = BOND_B, u = BOND_U, d = BOND_D, ...options } = {}) {
    const r = await toBondCode(options);
    r.ctl.onmessage({ data: bondKeyText({ b, u, d }) });
    await settle();
    assert.equal(els.bondYes.hidden, false, 'the question is up');
    return r;
  }

  /**
   * Lets `ms` pass on a bond's link, in steps of 50 ms, until the link is closed. With `heartbeat`
   * the helper's stats come once a second and Chrome's counts move; with `pongs` its pongs come.
   */
  async function bondPass(r, ms, { heartbeat = true, pongs = true } = {}) {
    for (let t = 0; t < ms; t += 50) {
      await advance(50);
      if (r.pc.closed) return;
      if (pongs) answerPings(r);
      if (heartbeat && clock.steady >= r.beatAt) {
        r.pc.stats.get('T').bytesReceived += 1000;
        r.ctl.onmessage({ data: STATS_IDLE });
      }
      while (clock.steady >= r.beatAt) r.beatAt += 1000;
    }
  }

  return {
    tap, readUp, sealDown, fresh, toReply, toLinking, toLinked, toLive, linkUp, offerFor, noFor, showFrame, repeatFrame,
    answerPings, countSecond, pass,
    toControllable, said, openInp, opens, closeInp, grant, endGrant, answerInp,
    bondToReply, bondToLinked, sayUnbonded, bondSaid, toBondAsk, bondNonce, bondShow, toBondCode, toBondQuestion, bondPass,
  };
}

/** The page is back on a card with nothing left running. */
export async function assertOver(r) {
  await advance(1100);
  assert.equal(timers.size, 0, 'a timer is left running');
  if (r?.source) assert.equal(r.source.closed, true, 'the stream is closed');
  if (r?.pc) assert.equal(r.pc.closed, true, 'the link is closed');
}
