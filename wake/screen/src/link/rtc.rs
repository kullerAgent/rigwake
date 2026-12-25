//! The link unit: one thread that owns str0m's `Rtc`, and a reader thread for each of its
//! UDP sockets.
//!
//! There is one socket per address offered: 127.0.0.1 in development, the PC's local
//! network addresses in the installed helper. The address rule says where packets may come
//! from and go to; the link takes no packet from elsewhere and sends none there. Of what
//! arrives, only the linked peer's datagrams reach str0m and count as heard from it.
//!
//! The link name and password are the helper's own, made from the system's generator for each
//! link (stage 3, rule S5). A link may also have a forwarded socket (stage 3, the silent port way;
//! in the installed build from step 2): its reader runs the gate on every packet from a sender that
//! has not knocked, before anything is copied or queued, and only a knocked sender is read on it.
//! With the switch ticked each home socket keeps to the home of its own adapter (rule 3).

use std::any::Any;
#[cfg(feature = "dev")]
use std::collections::VecDeque;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Once};
use std::thread;
use std::time::{Duration, Instant};

use str0m::bwe::{Bitrate, BweKind};
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::channel::{ChannelConfig, ChannelId, Reliability};
use str0m::crypto::Fingerprint;
use str0m::format::Codec;
use str0m::media::{Direction, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::rtp::Extension;
use str0m::{Candidate, Event, IceCreds, Input, Output, Rtc};

use crate::base64;
use crate::bond::Prints;
use crate::crypto::{self, CryptoError};
use crate::input::thread::InpPort;
use crate::input::wire::PACKET_MOST;
use crate::link::addresses::MOST;
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::link::forward;
use crate::link::gate::{Gate, Knocked, Shared, Stage, Verdict};
use crate::log;
use crate::link::policy::{
    AWAY_START_ESTIMATE, AddressRule, AwayMode, CHECK_GAP, CHECK_RESENDS, Cap, DESIRED_ESTIMATE, Door, Doors, GateMove,
    HomeNet, KnockFrom, KnockWatch, Leave, PacketClass, START_ESTIMATE, away_search, candidate_lines_kept_where, class_of, forward_bind_allowed, forward_lines_kept, gate_move,
    home_allows, profile_of, video_payload_types,
};
use crate::video::nvenc::Profile;

/// What a link is started with.
pub struct LinkOptions {
    /// The addresses to offer, one socket each: one or two (`MOST`), each allowed by
    /// `rule`. One that won't bind is left out. Development passes 127.0.0.1 alone.
    pub addresses: Vec<Ipv4Addr>,
    /// Where packets may come from and go to.
    pub rule: AddressRule,
    /// Rule 3, with the switch ticked in the installed build: the home of each address's adapter,
    /// in the order of `addresses`, one each. A home socket then sends to and takes from its own
    /// home only, beside `rule`. Empty: `rule` alone, as today (rule 1).
    pub homes: Vec<HomeNet>,
    /// Once the answer is in, the link ends itself after this long with nothing from the peer.
    /// The session passes `SILENCE_LIMIT`.
    pub silence: Duration,
    /// The link's numbers, shared with the session that reads them.
    pub counters: Arc<LinkCounters>,
    /// The link name and password, the helper's own (S5): `LinkCredentials::fresh()` for each link.
    pub credentials: LinkCredentials,
    /// A forwarded socket beside the home sockets, or none.
    pub forward: Option<Forward>,
}

/// The helper's own link name and password for one link (stage 3, rule S5), never the library's:
/// 12 and 24 bytes from the system's generator, as 16 and 32 letters of standard base64. They
/// appear only in the offer, which the session seals, and in memory.
pub struct LinkCredentials {
    ufrag: String,
    password: String,
}

impl LinkCredentials {
    /// The random bytes of the name and of the password.
    pub const NAME_BYTES: usize = 12;
    pub const PASSWORD_BYTES: usize = 24;

    /// A new name and password, from the system's generator.
    pub fn fresh() -> Result<LinkCredentials, CryptoError> {
        let mut name = [0u8; LinkCredentials::NAME_BYTES];
        let mut password = [0u8; LinkCredentials::PASSWORD_BYTES];
        let made = crypto::random(&mut name).and_then(|()| crypto::random(&mut password)).map(|()| LinkCredentials {
            ufrag: base64::encode_std(&name),
            password: base64::encode_std(&password),
        });
        crypto::wipe(&mut name);
        crypto::wipe(&mut password);
        made
    }

    /// Given ones, for the tests.
    #[cfg(test)]
    pub fn given(ufrag: &str, password: &str) -> LinkCredentials {
        LinkCredentials { ufrag: ufrag.into(), password: password.into() }
    }

    #[cfg(test)]
    pub fn ufrag(&self) -> &str {
        &self.ufrag
    }

    #[cfg(test)]
    pub fn password(&self) -> &str {
        &self.password
    }

    fn ice_creds(&self) -> IceCreds {
        IceCreds { ufrag: self.ufrag.clone(), pass: self.password.clone() }
    }
}

/// Stage 3, step 1's review, note 7 (the step 2 plan's reading 21): the link password's text is
/// wiped when the link ends, here and in the gate's copy. The library's own copy is its own.
impl Drop for LinkCredentials {
    fn drop(&mut self) {
        drop(wiped(std::mem::take(&mut self.password)));
        drop(wiped(std::mem::take(&mut self.ufrag)));
    }
}

/// A text's own bytes, zeroed in place: the same memory, handed back so a test can see it.
fn wiped(text: String) -> Vec<u8> {
    let mut bytes = text.into_bytes();
    crypto::wipe(&mut bytes);
    bytes
}

/// The forwarded socket (stage 3, the silent port way).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    /// Where it is bound, with exclusive use: on one of the link's own home addresses only
    /// (`forward_bind_allowed`), else no forwarded socket is made and Windows is never asked. Port 0
    /// lets Windows pick, for the tests.
    pub bind: SocketAddrV4,
    /// The home's outside address. The offer names it with the forwarded socket's port, in place
    /// of the socket's own address (reading 19).
    pub outside: Ipv4Addr,
    /// Who may knock (reading 3).
    pub knock_from: KnockFrom,
}

/// What the link did, counted as it happens. The session reads them once a second.
#[derive(Default)]
pub struct LinkCounters {
    /// Bytes of the pictures str0m took, once the link was up.
    pub video_bytes: AtomicU64,
    /// The pictures str0m took, once the link was up.
    pub frames: AtomicU64,
    /// Datagrams the reader dropped because the inbox was full.
    pub datagrams_dropped: AtomicU64,
    /// `ctl` messages that weren't sent: the channel wasn't open, its buffer was full, or
    /// the write failed. A `fast` packet that isn't sent isn't counted: the next replaces it.
    pub ctl_dropped: AtomicU64,
    /// How many of this PC's addresses the offer named. A count: the log holds no address.
    pub addresses: AtomicU64,
    /// Datagrams the link took from its sockets, whoever sent them. Zero on a link that
    /// never came up means nothing reached this PC: the firewall, the network or the phone.
    pub datagrams_in: AtomicU64,
    /// The ones among them that came from the peer: str0m knew them by the credentials in
    /// its connection checks, or by its address once linked.
    pub datagrams_heard: AtomicU64,
    /// Messages from the phone that were not read: text on `inp`, binary on `ctl`, anything on
    /// `fast` or on an `inp` that is no longer the grant's.
    pub data_dropped: AtomicU64,
    /// Channels the phone opened. Each was closed: only the helper's own three are used.
    pub channels_refused: AtomicU64,
    /// Stage 3, step 2, Part H (reading 17): every byte the link's sockets took in, whoever sent
    /// it, and every byte they sent out. The away figure is the two together.
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
    /// Packets the away cap dropped (reading 16): pictures, resends and filler over a second's cap.
    pub capped: AtomicU64,
    /// Development only: how long pictures took to leave, in microseconds, added up: from a
    /// picture handed to str0m to its last packet sent. str0m's pacer sets most of it.
    #[cfg(feature = "dev")]
    pub pace_us_total: AtomicU64,
    /// Development only: the longest of those times. The reader may swap in 0 to start afresh.
    #[cfg(feature = "dev")]
    pub pace_us_max: AtomicU64,
}

/// A message for the link.
pub enum ToLink {
    /// The peer's answer, as SDP text.
    Answer(String),
    /// One encoded picture: one access unit in Annex B form. `stamp` is in 90 kHz units.
    Frame { data: Vec<u8>, stamp: u64, captured: Instant },
    /// A text message for the `ctl` channel.
    Ctl(String),
    /// A packet for the `fast` channel.
    Fast([u8; 8]),
    /// Open grant `g`'s `inp`, with no new offer, and hand what arrives on it to `port`. Any older
    /// `inp` is closed first. Told as `InpAdded`.
    AddInp { g: u64, port: InpPort },
    /// Close grant `g`'s `inp`, if it is the one open.
    CloseInp { g: u64 },
    /// An answer for grant `g`'s `inp`. Lost if that `inp` isn't the one open.
    Inp { g: u64, bytes: Vec<u8> },
    /// Development only: send nothing and take nothing in for this long.
    #[cfg(feature = "dev")]
    Drop(Duration),
    /// Development only: a bad network for `inp` alone (loss, reordering, repeats, each in
    /// percent), or none.
    #[cfg(feature = "dev")]
    Chaos(Option<(u8, u8, u8)>),
    /// Stage 3: the right code, or a good pass, for this session (the session's `Action::CodeOk`).
    /// From now on the picture goes out on an away path too.
    CodeOk,
    /// Stage 3, step 2, Part H (reading 16): the away mode, after the code. The first one sets the
    /// estimator to the away start; each sets its search for room and the cap to the mode's.
    Mode(AwayMode),
    /// Development only: `phone far` (true) and `phone near`. While far, the home sockets take
    /// nothing in, as for a phone away from home.
    #[cfg(feature = "dev")]
    PhoneFar(bool),
    /// Development only: `knock bad`. Three made-up knocks go from a socket on 127.0.0.1 to the
    /// forwarded socket on 127.0.0.1: junk, a wrong name, and the right name with a wrong signature.
    #[cfg(feature = "dev")]
    KnockBad,
    /// For the tests: the link name and password the library holds now.
    #[cfg(test)]
    AskCredentials(Sender<IceCreds>),
    /// Ends the link. A link that was up tells the peer first.
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CloseReason {
    /// `Close` was sent, or the handle was dropped.
    Asked,
    /// Nothing arrived from the peer for the silence limit.
    Silent,
    /// The other side hung up: the peer closed the link, or str0m lost the data channels'
    /// association (str0m's `Event::Closed`).
    HungUp,
    /// The link failed. The text says how.
    Failed(String),
}

#[derive(Debug, PartialEq)]
pub enum FromLink {
    /// The offer, as SDP text. The first event, unless the link fails before it has one.
    Offer(String),
    /// The connection check's state changed. The text is str0m's name for the state.
    Ice(String),
    /// The two fingerprints the handshake checked, for the bond: the helper's and the peer's.
    /// None when either isn't SHA-256's 32 bytes, or the peer's is missing. Told just before
    /// `Connected`.
    Prints(Option<Prints>),
    /// The link is up. The encoder must use this profile.
    Connected { profile: Profile },
    /// One of the helper's own first two channels opened: "ctl" or "fast".
    ChannelOpen(String),
    /// A text message from the peer on `ctl`.
    Ctl(String),
    /// Grant `g`'s `inp` was added (`added`), or not: adding it would have needed a new offer,
    /// and the offer was dropped.
    InpAdded { g: u64, added: bool },
    /// The phone opened a channel of its own, and it was closed: the count so far.
    ChannelRefused(u64),
    /// The peer asked for a key frame.
    KeyframeWanted,
    /// The estimator's new estimate, in bits per second.
    Estimate(u64),
    /// A packet to or from an address the rule refuses was dropped. Reported once.
    OutOfRange,
    /// The forwarded socket was bound (`Ok`), or not, with Windows' number (0 when the link refused
    /// the address before Windows was asked); then the offer names home addresses only and no other
    /// port is tried (S9). Told right after the offer, for a link with a forward only.
    Forward(Result<(), i32>),
    /// A right knock put a sender on the knocked list, as address `n` (1 or 2). At most
    /// `KNOCK_NEWS_MOST` a link. No address.
    Knock { n: u8 },
    /// The door of the link's first packet that is no link check, and again if a home link turns
    /// away; never back (reading 8). The session logs it and tells the page.
    Path(Door),
    /// The forwarded socket closed, because the link went by the home socket (reading 16) or the
    /// link ended.
    ForwardClosed(ForwardEnd),
    /// The gate's counts at the link's end, and the packets held before the code (reading 17).
    /// Told just before `Closed`, for a link whose forwarded socket was bound.
    Knocks(KnockCounts),
    /// The link is over. Always the last event.
    Closed(CloseReason),
}

/// Why the forwarded socket closed, for the `forward_closed` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardEnd {
    /// The link's first packet that is no link check left by the home socket (reading 16).
    Home,
    /// The link ended.
    End,
}

impl ForwardEnd {
    pub fn word(self) -> &'static str {
        match self {
            ForwardEnd::Home => "home",
            ForwardEnd::End => "end",
        }
    }
}

/// The `knocks` line's numbers (reading 17). No address, no number of a knock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KnockCounts {
    pub right: u32,
    pub wrong: u32,
    pub early: u32,
    pub capped: u32,
    /// Pictures and reports held in an away session before the code (rule 4).
    pub held: u32,
}

/// The most `Knock` news a link tells.
const KNOCK_NEWS_MOST: u8 = 8;

/// The link thread's one inbox: datagrams from the reader, and messages.
enum Inbox {
    /// A datagram, with the address of the socket it came in on and when it arrived. `knock` is
    /// the knocked number when the forwarded socket's gate has just taken it as a right knock.
    Datagram { local: SocketAddr, from: SocketAddr, at: Instant, data: Vec<u8>, knock: Option<u8> },
    Message(ToLink),
}

/// Development only: the most pictures being timed at once. Past it the oldest is let go.
#[cfg(feature = "dev")]
const TIMED_MOST: usize = 64;

/// The most datagrams that may wait in the inbox. The reader drops the ones past it, so
/// a flood can't grow the queue. Frames and messages are never dropped; they wait behind
/// at most this many datagrams.
const INBOX_DATAGRAMS: usize = 512;

/// The id of the playout-delay header extension. str0m's standard map leaves it free.
const PLAYOUT_DELAY_ID: u8 = 5;
/// The longest the link thread waits for a message before it runs str0m's clock.
const LONGEST_WAIT: Duration = Duration::from_millis(50);
/// The longest a closing link spends sending str0m's goodbye.
const CLOSE_DRAIN: Duration = Duration::from_millis(300);
/// How long the reader waits for a datagram before it looks at the stop flag again.
const READ_WAIT: Duration = Duration::from_millis(500);
/// How long the reader waits after a read error that may pass before it reads again, so
/// it doesn't spin while the error lasts.
const ERROR_PAUSE: Duration = Duration::from_millis(50);
/// The largest datagram the reader takes, in bytes.
const READ_BUFFER: usize = 2_000;
/// Windows' error for a datagram longer than the buffer (WSAEMSGSIZE). The datagram is lost.
const MESSAGE_TOO_LONG: i32 = 10040;

/// The bond's fingerprints from the two the handshake checked: the helper's (`pc`) and the
/// peer's (`phone`). Each must name SHA-256 and hold its 32 bytes, and the peer's must be there;
/// else None, and there is no bond.
pub fn prints_of(pc: &Fingerprint, phone: Option<&Fingerprint>) -> Option<Prints> {
    let bytes = |print: &Fingerprint| {
        let named = print.hash_func.eq_ignore_ascii_case("sha-256");
        named.then(|| <[u8; 32]>::try_from(print.bytes.as_slice()).ok()).flatten()
    };
    Some(Prints { pc: bytes(pc)?, phone: bytes(phone?)? })
}

/// Installs str0m's crypto (Windows' own) for the whole process, once.
pub(crate) fn install_crypto() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| str0m::crypto::from_feature_flags().install_process_default());
}

/// Counts the datagrams waiting in the inbox.
#[derive(Clone, Default)]
struct Waiting(Arc<AtomicUsize>);

impl Waiting {
    /// Counts one more datagram in, unless `INBOX_DATAGRAMS` are waiting already.
    fn admit(&self) -> bool {
        let mut waiting = self.0.load(Ordering::SeqCst);
        while waiting < INBOX_DATAGRAMS {
            match self.0.compare_exchange_weak(waiting, waiting + 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return true,
                // Another reader or the link thread changed the count; look again.
                Err(now) => waiting = now,
            }
        }
        false
    }

    /// Counts one datagram out: the link thread took it.
    fn taken(&self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Where the reader puts a datagram.
#[derive(Clone)]
struct Mailbox {
    inbox: Sender<Inbox>,
    waiting: Waiting,
    counters: Arc<LinkCounters>,
}

impl Mailbox {
    /// Puts a datagram in the inbox, or drops and counts it when the inbox is full.
    /// False once the link thread is gone.
    fn deliver(&self, local: SocketAddr, from: SocketAddr, at: Instant, data: Vec<u8>, knock: Option<u8>) -> bool {
        if !self.waiting.admit() {
            self.counters.datagrams_dropped.fetch_add(1, Ordering::Relaxed);
            return true;
        }
        self.inbox.send(Inbox::Datagram { local, from, at, data, knock }).is_ok()
    }
}

/// The session's hold on a link. Dropping it closes the link, so no link outlives its
/// session.
pub struct LinkHandle {
    inbox: Sender<Inbox>,
    /// For `inject`: the reader's way in, and its socket's address.
    #[cfg(test)]
    mailbox: Mailbox,
    #[cfg(test)]
    local: SocketAddr,
    /// For the tests: the forwarded socket's address and the gate's shared state, once bound.
    #[cfg(all(test, feature = "dev"))]
    forward: Option<(SocketAddr, Arc<Shared>)>,
}

impl LinkHandle {
    /// Hands the link a message. A link that has ended takes nothing, and that is no error:
    /// its `Closed` has been reported or is on its way.
    pub fn send(&self, message: ToLink) {
        let _ = self.inbox.send(Inbox::Message(message));
    }

    /// A sender for the video thread: pictures and pointer packets.
    pub fn sender(&self) -> LinkSender {
        LinkSender { inbox: self.inbox.clone() }
    }

    /// Hands the link a datagram as if its reader had taken it from the socket.
    #[cfg(test)]
    pub fn inject(&self, from: SocketAddr, data: Vec<u8>) {
        let _ = self.mailbox.deliver(self.local, from, Instant::now(), data, None);
    }

    /// Hands the link a datagram as if the reader of the socket at `local` had taken it.
    #[cfg(test)]
    pub fn inject_at(&self, local: SocketAddr, from: SocketAddr, data: Vec<u8>) {
        let _ = self.mailbox.deliver(local, from, Instant::now(), data, None);
    }
}

impl Drop for LinkHandle {
    /// The reader and the video thread hold senders too, so the inbox doesn't close by
    /// itself: the handle says `Close`.
    fn drop(&mut self) {
        self.send(ToLink::Close);
    }
}

/// The video thread's way to the link.
#[derive(Clone)]
pub struct LinkSender {
    inbox: Sender<Inbox>,
}

impl LinkSender {
    /// Hands the link a picture. False once the link has ended.
    pub fn frame(&self, data: Vec<u8>, stamp: u64, captured: Instant) -> bool {
        self.inbox.send(Inbox::Message(ToLink::Frame { data, stamp, captured })).is_ok()
    }

    /// Hands the link a `fast` packet. False once the link has ended.
    pub fn fast(&self, packet: [u8; 8]) -> bool {
        self.inbox.send(Inbox::Message(ToLink::Fast(packet))).is_ok()
    }

    /// Hands the link an answer for grant `g`'s `inp`. False once the link has ended.
    pub fn inp(&self, g: u64, bytes: Vec<u8>) -> bool {
        self.inbox.send(Inbox::Message(ToLink::Inp { g, bytes })).is_ok()
    }

    /// Asks the link to close grant `g`'s `inp`. False once the link has ended.
    pub fn close_inp(&self, g: u64) -> bool {
        self.inbox.send(Inbox::Message(ToLink::CloseInp { g })).is_ok()
    }
}

/// The `inp` channel of the grant that stands: its id, as the helper's own call returned it, and
/// where what arrives on it goes.
struct Inp {
    id: ChannelId,
    port: InpPort,
}

/// Development only: a bad network for one direction of `inp`. Each message may be lost, held
/// back to go after the next one, or sent twice, each by its own percentage, 0 to 50. Its numbers
/// come from a fixed seed, so a run can be told again.
#[cfg(feature = "dev")]
pub struct Chaos {
    loss: u32,
    reorder: u32,
    repeat: u32,
    state: u32,
    held: Option<Vec<u8>>,
}

#[cfg(feature = "dev")]
impl Chaos {
    /// The most of each, in percent.
    pub const MOST: u8 = 50;

    /// None when a percentage is above `MOST`.
    pub fn new(loss: u8, reorder: u8, repeat: u8) -> Option<Chaos> {
        if loss > Chaos::MOST || reorder > Chaos::MOST || repeat > Chaos::MOST {
            return None;
        }
        let state = 0x2545_f491;
        Some(Chaos { loss: loss.into(), reorder: reorder.into(), repeat: repeat.into(), state, held: None })
    }

    /// A number from 0 to 99 (xorshift32).
    fn roll(&mut self) -> u32 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 17;
        self.state ^= self.state << 5;
        self.state % 100
    }

    /// What goes on in place of `message`, in order: nothing, it, it twice, or it with the one held
    /// back before it after it.
    pub fn pass(&mut self, message: Vec<u8>) -> Vec<Vec<u8>> {
        if self.roll() < self.loss {
            return Vec::new();
        }
        if self.held.is_none() && self.roll() < self.reorder {
            self.held = Some(message);
            return Vec::new();
        }
        let mut out = vec![message];
        if self.roll() < self.repeat {
            out.push(out[0].clone());
        }
        out.extend(self.held.take());
        out
    }
}

/// A `LinkSender` with no link behind it, and the end that gets what it hands over: the
/// video thread's tests read its pictures and pointer packets there.
#[cfg(test)]
pub(crate) fn detached_sender() -> (LinkSender, Handed) {
    let (inbox, handed) = mpsc::channel();
    (LinkSender { inbox }, Handed(handed))
}

/// What a detached `LinkSender` handed over. Dropping it is the link ending: the sender's
/// calls return false from then on.
#[cfg(test)]
pub(crate) struct Handed(Receiver<Inbox>);

#[cfg(test)]
impl Handed {
    /// The next message handed over, waiting at most `wait`.
    pub(crate) fn next(&self, wait: Duration) -> Option<ToLink> {
        match self.0.recv_timeout(wait) {
            Ok(Inbox::Message(message)) => Some(message),
            // A sender hands over messages only.
            Ok(Inbox::Datagram { .. }) | Err(_) => None,
        }
    }
}

/// A socket of the link's, with the address it is bound to and its door: a home socket, or the
/// forwarded one.
struct Bound {
    socket: UdpSocket,
    local: SocketAddr,
    door: Door,
    /// Rule 3: a home socket's own home, with the switch ticked in the installed build. None: the
    /// address rule alone.
    home: Option<HomeNet>,
    /// The forwarded socket's mark that its port is held (see `PortHold`). After `socket`, so it
    /// goes once the socket has closed.
    hold: Option<Arc<PortHold>>,
}

/// The forwarded ports this helper holds open, one entry for each forwarded socket, until both of
/// its handles (the link thread's and its reader's) are closed. A new link's forwarded socket on a
/// port still held here waits for it (pane check, fault 2: the old link's reader lets go of the port
/// up to `READ_WAIT` after its link ends, and the bind came first).
static PORTS_HELD: Mutex<Vec<SocketAddrV4>> = Mutex::new(Vec::new());

/// How long a new forwarded socket waits for its port to be let go by an older link, at most.
const FORWARD_FREE_WAIT: Duration = Duration::from_secs(1);

/// How often it looks.
const FORWARD_FREE_POLL: Duration = Duration::from_millis(10);

/// One forwarded socket's entry in `PORTS_HELD`, shared by its two handles' owners: the last of
/// them to go takes the entry away, after its handle has closed.
struct PortHold {
    address: SocketAddrV4,
}

impl PortHold {
    /// Marks `address` as held.
    fn new(address: SocketAddrV4) -> Arc<PortHold> {
        held_ports().push(address);
        Arc::new(PortHold { address })
    }
}

impl Drop for PortHold {
    fn drop(&mut self) {
        let mut held = held_ports();
        if let Some(at) = held.iter().position(|&address| address == self.address) {
            held.swap_remove(at);
        }
    }
}

/// The list of held ports. A thread that panicked while holding it left a list that is still whole.
fn held_ports() -> std::sync::MutexGuard<'static, Vec<SocketAddrV4>> {
    PORTS_HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Waits until no forwarded socket of this helper holds `address`, `FORWARD_FREE_WAIT` at most.
/// Port 0 (Windows picks) waits for nothing.
fn wait_for_port(address: SocketAddrV4) {
    if address.port() == 0 {
        return;
    }
    let began = Instant::now();
    while held_ports().contains(&address) && began.elapsed() < FORWARD_FREE_WAIT {
        thread::sleep(FORWARD_FREE_POLL);
    }
}

/// What the link knows of its forwarded socket at its start: none for a link with no forward.
#[derive(Default)]
struct ForwardStart {
    started: Option<Forwarded>,
}

/// A forwarded socket asked for. `bound` is its own address, or Windows' number when the bind
/// failed.
struct Forwarded {
    bound: Result<SocketAddrV4, i32>,
    outside: Ipv4Addr,
    knock_from: KnockFrom,
    shared: Arc<Shared>,
    /// The link's start: the gate's times are milliseconds since it.
    epoch: Instant,
    /// Its reader's own stop, for a forwarded socket that closes before the link ends.
    let_go: Arc<AtomicBool>,
}

/// Milliseconds of the link at `at`, from its start. The gate's reader and the link thread count
/// the same way, saturating.
fn link_ms(epoch: Instant, at: Instant) -> u64 {
    u64::try_from(at.saturating_duration_since(epoch).as_millis()).unwrap_or(u64::MAX)
}

/// Starts a link: binds a UDP socket on each address, makes the offer, and runs until it
/// closes. `events` is called on the link's thread and must not block.
///
/// Options the link can't keep to are refused with `InvalidInput` before any socket is
/// bound: no address, more than `MOST`, one the rule refuses, homes that are not one for each
/// address and its own, and a forward anywhere but on one of the link's addresses. An address that
/// won't bind is left out of the offer; the link fails to start only when none binds. A forwarded
/// socket that won't bind is left out too, and told as `Forward`.
///
/// The silence limit counts only once the answer is in. Until then the link waits for
/// as long as it takes: the session gives the wait for the answer its own limit.
pub fn spawn(options: LinkOptions, events: impl Fn(FromLink) + Send + 'static) -> io::Result<LinkHandle> {
    check_options(&options)?;
    // `bind_each` asks once for each address, in order, so each takes its own home.
    let mut homes = options.homes.iter();
    let mut sockets = bind_each(&options.addresses, |address| bind_socket(address, homes.next().cloned()))?;
    let mut forward = ForwardStart::default();
    // After the home sockets, so the standard library has started Winsock.
    if let Some(asked) = &options.forward {
        forward.started = Some(bind_forward(asked, &mut sockets));
    }

    let stop = Arc::new(AtomicBool::new(false));
    let (sender, inbox) = mpsc::channel();
    let waiting = Waiting::default();
    let mailbox = Mailbox { inbox: sender.clone(), waiting: waiting.clone(), counters: Arc::clone(&options.counters) };
    // The readers' own handles on the sockets, all made before any thread starts.
    let mut readers = Vec::with_capacity(sockets.len());
    for bound in &sockets {
        let socket = bound.socket.try_clone()?;
        socket.set_read_timeout(Some(READ_WAIT))?;
        readers.push(Reader {
            socket,
            local: bound.local,
            mailbox: mailbox.clone(),
            stop: Arc::clone(&stop),
            gate: reader_gate(bound, &forward),
            _hold: bound.hold.clone(),
        });
    }
    #[cfg(test)]
    let first_local = sockets[0].local;
    #[cfg(all(test, feature = "dev"))]
    let forward_for_tests = forward.started.as_ref().and_then(|started| {
        started.bound.ok().map(|local| (SocketAddr::V4(local), Arc::clone(&started.shared)))
    });

    let mut started = Ok(());
    for reader in readers {
        if let Err(problem) = thread::Builder::new().name("link-reader".into()).spawn(move || reader.run()) {
            started = Err(problem);
            break;
        }
    }
    let link_stop = Arc::clone(&stop);
    let started = started.and_then(|()| {
        thread::Builder::new()
            .name("link".into())
            .spawn(move || link_thread(sockets, forward, inbox, waiting, options, events, link_stop))
            .map(drop)
    });
    if let Err(problem) = started {
        // No reader may outlive a link that never started.
        stop.store(true, Ordering::SeqCst);
        return Err(problem);
    }
    Ok(LinkHandle {
        inbox: sender,
        #[cfg(test)]
        mailbox,
        #[cfg(test)]
        local: first_local,
        #[cfg(all(test, feature = "dev"))]
        forward: forward_for_tests,
    })
}

/// Every refusal `spawn` makes before any socket is bound, for a plan to be read against with no
/// socket at all.
pub fn check_options(options: &LinkOptions) -> io::Result<()> {
    check_addresses(options)?;
    check_forward(options)
}

/// Refuses a forward anywhere but on one of the link's own home addresses (readings 2 and 5),
/// before any socket is bound.
fn check_forward(options: &LinkOptions) -> io::Result<()> {
    match &options.forward {
        Some(forward) if !forward_bind_allowed(forward.bind, &options.addresses) => {
            Err(io::Error::new(ErrorKind::InvalidInput, "the forwarded socket binds on a home address of the link only"))
        }
        _ => Ok(()),
    }
}

/// The forwarded socket's exclusive bind, in the two programs that run.
#[cfg(any(feature = "dev", feature = "inject"))]
fn bind_exclusive(address: SocketAddrV4) -> io::Result<UdpSocket> {
    forward::bind_exclusive(address)
}

/// A build with neither feature has no forwarded socket: the bind fails, as Windows' would.
#[cfg(not(any(feature = "dev", feature = "inject")))]
fn bind_exclusive(_address: SocketAddrV4) -> io::Result<UdpSocket> {
    Err(io::Error::from(ErrorKind::Unsupported))
}

/// Binds the forwarded socket with exclusive use, once, on the address and port asked, and adds it
/// to the link's sockets. A failed bind is kept as Windows' number, and no other port is tried (S9).
/// An older link's forwarded socket still on that port is waited for first, 1 s at most.
fn bind_forward(asked: &Forward, sockets: &mut Vec<Bound>) -> Forwarded {
    wait_for_port(asked.bind);
    let bound = bind_exclusive(asked.bind).and_then(|socket| match socket.local_addr()? {
        SocketAddr::V4(local) => Ok((socket, local)),
        SocketAddr::V6(_) => Err(io::Error::new(ErrorKind::InvalidData, "the forwarded socket has no IPv4 address")),
    });
    let bound = match bound {
        Ok((socket, local)) => {
            let hold = Some(PortHold::new(local));
            sockets.push(Bound { socket, local: SocketAddr::V4(local), door: Door::Forwarded, home: None, hold });
            Ok(local)
        }
        Err(error) => Err(error.raw_os_error().unwrap_or(0)),
    };
    Forwarded {
        bound,
        outside: asked.outside,
        knock_from: asked.knock_from,
        shared: Arc::new(Shared::new()),
        epoch: Instant::now(),
        let_go: Arc::new(AtomicBool::new(false)),
    }
}

/// The gate for a socket's reader. The forwarded socket's reader has one; a home socket's has none.
fn reader_gate(bound: &Bound, forward: &ForwardStart) -> Option<ReaderGate> {
    let started = forward.started.as_ref()?;
    (bound.door == Door::Forwarded).then(|| ReaderGate {
        gate: Gate::new(),
        shared: Arc::clone(&started.shared),
        knock_from: started.knock_from,
        epoch: started.epoch,
        let_go: Arc::clone(&started.let_go),
    })
}

/// Refuses options the link can't keep to: no address, more than `MOST`, one the rule refuses, or
/// homes that are neither none nor one for each address that holds it.
fn check_addresses(options: &LinkOptions) -> io::Result<()> {
    let count = options.addresses.len();
    if count == 0 || count > MOST {
        let text = format!("a link takes 1 to {MOST} addresses, not {count}");
        return Err(io::Error::new(ErrorKind::InvalidInput, text));
    }
    if options.addresses.iter().any(|&address| !options.rule.allows(IpAddr::V4(address))) {
        return Err(io::Error::new(ErrorKind::InvalidInput, "an address the rule refuses"));
    }
    let homes_fit = options.homes.is_empty()
        || (options.homes.len() == count
            && options.addresses.iter().zip(&options.homes).all(|(&address, home)| home.allows(IpAddr::V4(address))));
    if !homes_fit {
        return Err(io::Error::new(ErrorKind::InvalidInput, "a home that is not its address's own"));
    }
    Ok(())
}

/// Binds a socket on each address it can, in order. An address that fails is left out:
/// it may have gone since it was looked up, and the other can still carry the link. Fails
/// only when none binds, with the last error. The error says nothing of the address.
fn bind_each<S>(addresses: &[Ipv4Addr], mut bind: impl FnMut(Ipv4Addr) -> io::Result<S>) -> io::Result<Vec<S>> {
    let mut bound = Vec::with_capacity(addresses.len());
    let mut last_error = None;
    for &address in addresses {
        match bind(address) {
            Ok(socket) => bound.push(socket),
            Err(error) => last_error = Some(error),
        }
    }
    if bound.is_empty() {
        return Err(last_error.unwrap_or_else(|| io::Error::new(ErrorKind::InvalidInput, "no address to bind")));
    }
    Ok(bound)
}

/// A UDP socket on the address, on a port Windows picks, keeping to `home` if it has one.
fn bind_socket(address: Ipv4Addr, home: Option<HomeNet>) -> io::Result<Bound> {
    let socket = UdpSocket::bind((address, 0))?;
    let local = socket.local_addr()?;
    Ok(Bound { socket, local, door: Door::Home, home, hold: None })
}

/// The reader thread's state: its socket, and where its datagrams go.
struct Reader {
    socket: UdpSocket,
    local: SocketAddr,
    mailbox: Mailbox,
    stop: Arc<AtomicBool>,
    /// The gate, on the forwarded socket's reader alone.
    gate: Option<ReaderGate>,
    /// The forwarded socket's port mark, its reader's share, kept only to be dropped. After
    /// `socket`: it goes once this handle has closed.
    _hold: Option<Arc<PortHold>>,
}

/// The forwarded socket's reader's part of the gate (reading 5): the gate itself (its ring, its
/// cap's count, its scratch), the state it shares with the link thread, the sender rule and the
/// link's start.
struct ReaderGate {
    gate: Gate,
    shared: Arc<Shared>,
    knock_from: KnockFrom,
    epoch: Instant,
    /// Set when the forwarded socket closes before the link ends (reading 16): the reader ends.
    let_go: Arc<AtomicBool>,
}

/// What the reader does with a datagram.
enum Entry {
    /// Into the inbox, as today.
    Queue,
    /// A right knock: into the inbox, with the knocked number.
    Knocked(u8),
    /// Not copied, not queued, not answered.
    Dropped,
}

// The reader's buffer is larger than the largest packet the gate reads, so a longer datagram is
// seen as longer and dropped by the gate.
const _: () = assert!(READ_BUFFER > crate::link::gate::LARGEST);

impl Reader {
    /// Every datagram goes to the link thread, stamped with its arrival time, until the
    /// stop flag is set, the link thread is gone, or, on the forwarded socket, the socket closed
    /// before the link (reading 16). A failed read never ends it (see
    /// `after_read_error`). The socket goes with the thread, at most `READ_WAIT` after the
    /// stop flag is set.
    ///
    /// On the forwarded socket, a datagram from a sender that has not knocked goes to the gate
    /// first, on this buffer, and only a right knock is copied and queued (S2, S3). Nothing on
    /// this path can panic: every read is a `get`, and the gate can't.
    fn run(mut self) {
        let mut buffer = [0u8; READ_BUFFER];
        while !self.stop.load(Ordering::SeqCst) && !self.let_go() {
            match self.socket.recv_from(&mut buffer) {
                Ok((size, from)) => {
                    let at = Instant::now();
                    let Some(packet) = buffer.get(..size) else {
                        continue;
                    };
                    let knock = match self.entry(packet, from) {
                        Entry::Queue => None,
                        Entry::Knocked(n) => Some(n),
                        Entry::Dropped => continue,
                    };
                    if !self.mailbox.deliver(self.local, from, at, packet.to_vec(), knock) {
                        return;
                    }
                }
                Err(error) => match after_read_error(&error) {
                    AfterReadError::ReadAgain => {}
                    // The loop looks at the stop flag right after, so a close waits at
                    // most this pause, well inside `READ_WAIT`.
                    AfterReadError::PauseFirst => thread::sleep(ERROR_PAUSE),
                },
            }
        }
    }

    /// A home socket queues every datagram. On the forwarded socket a knocked sender's datagram is
    /// queued, and any other is judged by the gate, which takes it as a knock or drops it.
    fn entry(&mut self, packet: &[u8], from: SocketAddr) -> Entry {
        let Some(reader_gate) = &mut self.gate else {
            return Entry::Queue;
        };
        let ReaderGate { gate, shared, knock_from, epoch, let_go: _ } = reader_gate;
        if shared.is_knocked(from) {
            return Entry::Queue;
        }
        let now_ms = link_ms(*epoch, Instant::now());
        let rule = *knock_from;
        let hash = |key: &[u8], data: &[u8]| crypto::hmac_sha1(key, data).ok();
        match gate.judge(packet, from, now_ms, shared, |sender| rule.allows(sender), hash) {
            Verdict::Taken { n } => Entry::Knocked(n),
            Verdict::Dropped(_) => Entry::Dropped,
        }
    }

    /// Whether this is the forwarded socket's reader and its socket has closed.
    fn let_go(&self) -> bool {
        self.gate.as_ref().is_some_and(|gate| gate.let_go.load(Ordering::SeqCst))
    }
}

/// What the reader does after a read fails.
#[derive(Debug, PartialEq)]
enum AfterReadError {
    /// Read again at once.
    ReadAgain,
    /// Wait `ERROR_PAUSE`, then read again.
    PauseFirst,
}

/// The reader's rule for a failed read. No error ends the reader, only the stop flag:
/// Windows reports passing trouble on the socket, such as a route lost on the way
/// (WSAENETRESET) or the adapter going down and up (WSAENETDOWN). A socket that stays
/// broken hears nothing, so the silence rule ends the link.
fn after_read_error(error: &io::Error) -> AfterReadError {
    match error.kind() {
        // Nothing came in time; look at the stop flag again.
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted => AfterReadError::ReadAgain,
        // Windows says this after a send to a port that has closed.
        ErrorKind::ConnectionReset => AfterReadError::ReadAgain,
        // A datagram too long for the buffer is lost.
        _ if error.raw_os_error() == Some(MESSAGE_TOO_LONG) => AfterReadError::ReadAgain,
        // Anything else may pass, and reading again at once would spin while it lasts.
        _ => AfterReadError::PauseFirst,
    }
}

/// The link thread. Whatever way it ends, it sets the stop flag, stops taking messages,
/// and then reports `Closed`, once, as its last event.
fn link_thread(
    sockets: Vec<Bound>,
    forward: ForwardStart,
    inbox: Receiver<Inbox>,
    waiting: Waiting,
    options: LinkOptions,
    events: impl Fn(FromLink),
    stop: Arc<AtomicBool>,
) {
    let outcome = log::catching(AssertUnwindSafe(|| match Link::start(sockets, forward, waiting, options, &events) {
        Ok(link) => link.run(&inbox),
        Err(reason) => reason,
    }));
    let panicked = outcome.is_err();
    let reason = outcome.unwrap_or_else(|panic| CloseReason::Failed(panic_text(&*panic)));
    stop.store(true, Ordering::SeqCst);
    // From here a sender learns at once that the link is over.
    drop(inbox);
    if panicked {
        // In the core's mode the program ends here, the link's own end done.
        log::caught("link");
    }
    events(FromLink::Closed(reason));
}

/// The `Failed` text for a panic on the link's thread. It may come from str0m or from
/// the caller's `events`.
fn panic_text(panic: &(dyn Any + Send)) -> String {
    let message = panic.downcast_ref::<&str>().copied().or(panic.downcast_ref::<String>().map(String::as_str));
    match message {
        Some(message) => format!("the link's thread panicked: {message}"),
        None => "the link's thread panicked".into(),
    }
}

/// Development only: the RTP time stamp of a datagram that is the last packet of a picture
/// on `payload_type`: an RTP packet with the marker bit set. None for anything else,
/// resends included (they go on their own payload type). SRTP leaves the header in the clear.
#[cfg(feature = "dev")]
fn last_packet_stamp(datagram: &[u8], payload_type: u8) -> Option<u32> {
    let header = datagram.get(..12)?;
    // Version 2. RTCP has it too, but its packet types read as 72 to 79 here, never ours.
    let rtp = header[0] >> 6 == 2;
    let marker = header[1] & 0x80 != 0;
    if !rtp || !marker || header[1] & 0x7f != payload_type {
        return None;
    }
    Some(u32::from_be_bytes([header[4], header[5], header[6], header[7]]))
}

/// An unordered channel with no resends: `fast` and `inp`. A lost message is not sent again, and
/// none waits behind a lost one.
fn unordered(label: &str) -> ChannelConfig {
    ChannelConfig {
        label: label.into(),
        ordered: false,
        reliability: Reliability::MaxRetransmits { retransmits: 0 },
        negotiated: None,
        protocol: String::new(),
    }
}

/// A message on `inp`, as it waits in the input thread's inbox: one past the wire's longest packet
/// is cut to one byte past it, and the rest let go. The gate still drops it as a bad frame and
/// counts it, and the inbox's 64 never hold more than that each.
fn cut_for_input(mut data: Vec<u8>) -> Vec<u8> {
    if data.len() > PACKET_MOST + 1 {
        data.truncate(PACKET_MOST + 1);
        data.shrink_to_fit();
    }
    data
}

/// The `Failed` reason for an error from a str0m call.
fn str0m_failed(error: impl std::fmt::Display) -> CloseReason {
    CloseReason::Failed(format!("str0m: {error}"))
}

/// The link's state, owned by the link thread. In its methods, `Err` means the link
/// ends for that reason.
struct Link<'a> {
    rtc: Rtc,
    sockets: Vec<Bound>,
    rule: AddressRule,
    events: &'a dyn Fn(FromLink),
    silence: Duration,
    counters: Arc<LinkCounters>,
    waiting: Waiting,
    /// Our video line. No event names our own media, so it is kept here.
    mid: Mid,
    /// The offer's other half, until the answer comes.
    pending: Option<SdpPendingOffer>,
    /// The answer's video payload types, in the order the peer prefers them.
    answer_types: Vec<u8>,
    /// The payload type pictures go out with. Set when the link is up.
    payload_type: Option<Pt>,
    /// The three channels, each pinned by the id the helper's own call returned. A channel is
    /// never taken by its label: the phone could open one with any label.
    ctl: ChannelId,
    fast: ChannelId,
    /// The grant's `inp`, while one is open.
    inp: Option<Inp>,
    /// Every channel id the helper's own calls returned, older `inp`s included. A channel that
    /// opens with any other id is the phone's.
    ours: Vec<ChannelId>,
    /// Development only: the bad network for `inp`, the phone's way and the answers' way.
    #[cfg(feature = "dev")]
    chaos: Option<(Chaos, Chaos)>,
    /// When something last arrived from the peer, or when the answer was taken if
    /// nothing has arrived since. The silence rule counts from here once the answer is in.
    last_arrival: Instant,
    told_out_of_range: bool,
    /// Set once the link is ending: str0m's events are no longer reported.
    finishing: bool,
    /// Development only: the end of a forced silence.
    #[cfg(feature = "dev")]
    quiet_until: Option<Instant>,
    /// Development only: the pictures str0m took whose last packet hasn't gone yet, as
    /// (RTP time stamp, when it was handed to str0m), oldest first.
    #[cfg(feature = "dev")]
    timed: VecDeque<(u32, Instant)>,
    /// The forwarded socket's gate, when the socket was bound.
    forward: Option<ForwardLink>,
    /// Development only: `phone far`. The home sockets take nothing in.
    #[cfg(feature = "dev")]
    phone_far: bool,
    /// The rules for what leaves, by door (S6, rule 4), and the path.
    doors: Doors,
    /// Stage 3, step 2, Part H (reading 16): the away mode's cap, once the session set a mode. A
    /// home link has none.
    cap: Option<Cap>,
}

/// What the link thread keeps of the forwarded socket's gate. The helper's half of the name and its
/// password open the gate when the answer is in; both are wiped when it goes (note 7). The link
/// thread runs the closing rules (S4) on its own clock, at every turn: at most `LONGEST_WAIT`
/// apart, with or without packets.
struct ForwardLink {
    shared: Arc<Shared>,
    ufrag: String,
    password: String,
    /// The `Knock` news told so far.
    knocks_told: u8,
    /// The link's start, as the gate's reader counts it.
    epoch: Instant,
    /// The reader's own stop.
    let_go: Arc<AtomicBool>,
    /// The two addresses the library holds for the socket (reading 19), taken from it when the
    /// socket closes.
    candidates: Vec<Candidate>,
    /// The knocked list's times, for the 5 s rule.
    watch: KnockWatch<Knocked>,
    /// Where the last packet that is no link check went from the forwarded socket: the path's far
    /// end. Once the link is up, the knocked address it names has finished.
    path_to: Option<SocketAddr>,
    /// When the path's far end was last heard on the forwarded socket, in milliseconds of the link.
    path_heard_ms: u64,
    /// Pictures and reports held before the code (rule 4).
    held: u32,
    /// Why the socket closed, once it has.
    closed: Option<ForwardEnd>,
    /// The phone's half of the name, once the answer is in. `knock bad` names it.
    theirs: Option<String>,
}

impl Drop for ForwardLink {
    fn drop(&mut self) {
        drop(wiped(std::mem::take(&mut self.password)));
        drop(wiped(std::mem::take(&mut self.ufrag)));
    }
}

/// Development only: the phone's half of the name in `knock bad`'s knocks before the answer.
#[cfg(feature = "dev")]
const MADE_UP_HALF: &str = "MadeUpHalf";

/// Development only: `knock bad`'s three made-up knocks for a link named `ours:theirs`, each with a
/// fresh transaction number. Junk of a knock's size; a binding request with a made-up name; and a
/// binding request with the right name and check sum but signed with a made-up password.
#[cfg(feature = "dev")]
fn bad_knocks(ours: &str, theirs: &str) -> [Vec<u8>; 3] {
    let wrong_name = signed_knock("MadeUpName:MadeUpHalf", b"made-up password");
    let right_name = signed_knock(&format!("{ours}:{theirs}"), b"made-up password");
    let junk = vec![0x6a; right_name.len().max(SMALLEST_KNOCK)];
    [junk, wrong_name, right_name]
}

/// The size of the smallest packet the gate reads.
#[cfg(feature = "dev")]
const SMALLEST_KNOCK: usize = crate::link::gate::SMALLEST;

/// Development only: a binding request named `name`, signed with `password` and closed by its
/// check sum, as the library writes one.
#[cfg(feature = "dev")]
fn signed_knock(name: &str, password: &[u8]) -> Vec<u8> {
    let message = str0m::ice::StunMessage::binding_request(name, str0m::ice::TransId::new(), true, 0, 1, false);
    let hash = |key: &[u8], parts: &[&[u8]]| crypto::hmac_sha1(key, &parts.concat()).unwrap_or([0; 20]);
    let mut buffer = [0u8; crate::link::gate::LARGEST];
    match message.to_bytes(Some(password), &mut buffer, hash) {
        Ok(length) => buffer.get(..length).unwrap_or_default().to_vec(),
        Err(_) => Vec::new(),
    }
}

/// The phone's half of the link name, from the parsed answer that then goes to the library (Stop 1):
/// the media lines first, then the session, as the library reads it. None when there is none, or
/// when two places give two different halves: then no gate opens.
fn phones_half(answer: &SdpAnswer) -> Option<String> {
    let media = answer.media_lines.iter().filter_map(|line| line.ice_creds());
    let mut halves = media.chain(answer.session.ice_creds()).map(|creds| creds.ufrag);
    let first = halves.next()?;
    halves.all(|half| half == first).then_some(first)
}

impl<'a> Link<'a> {
    /// Builds the `Rtc`, makes the offer and reports it.
    fn start(
        sockets: Vec<Bound>,
        forward: ForwardStart,
        waiting: Waiting,
        options: LinkOptions,
        events: &'a dyn Fn(FromLink),
    ) -> Result<Link<'a>, CloseReason> {
        install_crypto();
        let mut config = Rtc::builder()
            .set_local_ice_credentials(options.credentials.ice_creds())
            .clear_codecs()
            .enable_bwe(Some(Bitrate::bps(START_ESTIMATE)))
            .set_extension(PLAYOUT_DELAY_ID, Extension::PlayoutDelay);
        config.codec_config().add_h264(Pt::from(96), Some(Pt::from(97)), true, 0x64001f);
        config.codec_config().add_h264(Pt::from(98), Some(Pt::from(99)), true, 0x42e01f);
        // A check goes out every `CHECK_GAP`, and for 30.5 s when none is answered (str0m's own
        // settings give 3 s and 21.5 s). Then str0m calls the path dead and reports ICE
        // `Disconnected`, which can recover. It never ends the `Rtc`; the silence rule does.
        config.set_max_stun_rto(CHECK_GAP);
        config.set_max_stun_retransmits(CHECK_RESENDS);
        let mut rtc = config.build(Instant::now());

        // Every socket's own address, the forwarded one's too: the library takes a link check only
        // on a host address equal to the packet's destination (reading 19).
        let mut forward_candidates = Vec::new();
        for bound in &sockets {
            let candidate = Candidate::host(bound.local, Protocol::Udp).map_err(str0m_failed)?;
            if bound.door == Door::Forwarded {
                forward_candidates.push(candidate.clone());
            }
            if rtc.add_local_candidate(candidate).is_none() {
                return Err(str0m_failed("a host candidate was refused"));
            }
        }
        let home = sockets.iter().filter(|bound| bound.door == Door::Home).count();
        options.counters.addresses.store(home as u64, Ordering::Relaxed);
        // The forwarded socket as seen from outside: the outside address with its port, sent from
        // the socket itself. On loopback it is the socket's own address, and the library keeps the
        // host one alone.
        let outside_line = forward.started.as_ref().and_then(|started| {
            started.bound.ok().map(|own| (own, SocketAddrV4::new(started.outside, own.port())))
        });
        if let Some((own, outside)) = outside_line {
            let candidate = Candidate::server_reflexive(SocketAddr::V4(outside), SocketAddr::V4(own), Protocol::Udp)
                .map_err(str0m_failed)?;
            forward_candidates.push(candidate.clone());
            let _kept = rtc.add_local_candidate(candidate);
        }

        let mut api = rtc.sdp_api();
        let mid = api.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
        let ctl = api.add_channel("ctl".into());
        let fast = api.add_channel_with_config(unordered("fast"));
        let Some((offer, pending)) = api.apply() else {
            return Err(CloseReason::Failed("no offer".into()));
        };
        let mut text = offer.to_sdp_string();
        if let Some((own, outside)) = outside_line {
            text = forward_lines_kept(&text, own, outside);
        }
        events(FromLink::Offer(text));
        if let Some(started) = &forward.started {
            events(FromLink::Forward(started.bound.map(drop)));
        }
        let forward = forward.started.filter(|started| started.bound.is_ok()).map(|started| ForwardLink {
            shared: started.shared,
            ufrag: options.credentials.ufrag.clone(),
            password: options.credentials.password.clone(),
            knocks_told: 0,
            epoch: started.epoch,
            let_go: started.let_go,
            candidates: forward_candidates,
            watch: KnockWatch::new(),
            path_to: None,
            path_heard_ms: 0,
            held: 0,
            closed: None,
            theirs: None,
        });

        // The estimator looks for capacity up to the estimate that gives the highest target.
        // Its first number is a floor: whenever the pictures need less, a still screen
        // included, str0m would fill the link up to it with padding, for as long as the
        // link lives. This link wants no such filling, so the floor is zero; str0m keeps
        // a small one of its own, 50 kbit/s. It has no call for "what is sent now".
        rtc.bwe().set_bitrate(Bitrate::ZERO, Bitrate::bps(DESIRED_ESTIMATE));

        Ok(Link {
            rtc,
            sockets,
            rule: options.rule,
            events,
            silence: options.silence,
            counters: options.counters,
            waiting,
            mid,
            pending: Some(pending),
            answer_types: Vec::new(),
            payload_type: None,
            ctl,
            fast,
            inp: None,
            ours: vec![ctl, fast],
            #[cfg(feature = "dev")]
            chaos: None,
            last_arrival: Instant::now(),
            told_out_of_range: false,
            finishing: false,
            #[cfg(feature = "dev")]
            quiet_until: None,
            #[cfg(feature = "dev")]
            timed: VecDeque::new(),
            forward,
            #[cfg(feature = "dev")]
            phone_far: false,
            doors: Doors::new(),
            cap: None,
        })
    }

    /// The loop. Returns why the link ended, once it has ended str0m.
    fn run(mut self, inbox: &Receiver<Inbox>) -> CloseReason {
        let reason = loop {
            if let Err(reason) = self.turn(inbox) {
                break reason;
            }
        };
        self.finish(&reason, inbox);
        self.tell_forward_end();
        reason
    }

    /// Ends str0m. A link that was up says goodbye: str0m's `close` queues its DTLS
    /// close_notify and RTCP BYE, and they are sent for at most `CLOSE_DRAIN`, so the
    /// peer hears of the end at once. Nothing that arrives meanwhile is taken in, and no
    /// event is reported. A failed link, or one that never came up, is dropped as it is.
    fn finish(&mut self, reason: &CloseReason, inbox: &Receiver<Inbox>) {
        self.finishing = true;
        let was_up = self.payload_type.is_some();
        if matches!(reason, CloseReason::Failed(_)) || !was_up || self.rtc.close().is_err() {
            self.rtc.disconnect();
            return;
        }
        let deadline = Instant::now() + CLOSE_DRAIN;
        loop {
            // An error only cuts the goodbye short.
            let Ok(next) = self.drain() else {
                return;
            };
            let now = Instant::now();
            if !self.rtc.is_alive() || now >= deadline {
                return;
            }
            let wait = next.min(deadline).saturating_duration_since(now);
            match inbox.recv_timeout(wait) {
                Ok(Inbox::Datagram { .. }) => self.waiting.taken(),
                Ok(Inbox::Message(_)) | Err(RecvTimeoutError::Timeout) => {}
                // No sender left to wake this thread: wait out the time-out here.
                Err(RecvTimeoutError::Disconnected) => thread::sleep(wait),
            }
            if self.rtc.handle_input(Input::Timeout(Instant::now())).is_err() {
                return;
            }
        }
    }

    /// One turn: drain str0m, run its clock if it is due, check that the link still
    /// lives, then wait for a message.
    fn turn(&mut self, inbox: &Receiver<Inbox>) -> Result<(), CloseReason> {
        let mut next = self.drain()?;
        let now = Instant::now();
        if next <= now {
            // str0m's time-out is due. It goes before the next message, so a busy inbox
            // can't hold str0m's clock back, and what it puts out goes out first too.
            self.rtc.handle_input(Input::Timeout(now)).map_err(str0m_failed)?;
            next = self.drain()?;
        }
        if !self.rtc.is_alive() {
            return Err(CloseReason::Failed("str0m gave up".into()));
        }
        // The forwarded socket's closing rules, on this thread's clock: no packet is needed.
        self.watch_forward();
        // Once the answer is in, the link must hear from the peer, even if its checks never
        // succeed: str0m doesn't end the `Rtc` when they fail. Before the answer, the session
        // keeps the time.
        if self.pending.is_none() && now.duration_since(self.last_arrival) >= self.silence {
            return Err(CloseReason::Silent);
        }
        let wait = next.saturating_duration_since(now).min(LONGEST_WAIT);
        match inbox.recv_timeout(wait) {
            Ok(Inbox::Datagram { local, from, at, data, knock }) => {
                self.waiting.taken();
                if let Some(n) = knock {
                    self.tell_knock(n);
                }
                self.on_datagram(local, from, at, &data)
            }
            Ok(Inbox::Message(message)) => self.on_message(message),
            Err(RecvTimeoutError::Timeout) => {
                self.rtc.handle_input(Input::Timeout(Instant::now())).map_err(str0m_failed)
            }
            // Every sender is gone, so no one can ask any more: as good as `Close`.
            Err(RecvTimeoutError::Disconnected) => self.on_message(ToLink::Close),
        }
    }

    /// Takes str0m's output until it gives a time-out, and returns that time.
    fn drain(&mut self) -> Result<Instant, CloseReason> {
        loop {
            match self.rtc.poll_output().map_err(str0m_failed)? {
                Output::Timeout(at) => return Ok(at),
                Output::Transmit(transmit) => self.send(transmit.source, transmit.destination, &transmit.contents),
                Output::Event(event) => self.on_event(event)?,
            }
        }
    }

    /// Sends a datagram from the socket bound to `from`, unless a forced silence is on or the
    /// door's rules refuse it (stage 3, rules S6 and 4): from a home socket only to an address the
    /// rule allows, from the forwarded socket only to a knocked one, and in an away session before
    /// the code only link checks and the encrypted channel. A refused packet is dropped, never sent
    /// another way. The path is read here, from the first packet that is no link check, because
    /// the library changes where it sends by itself and the next packets go there in the same turn.
    fn send(&mut self, from: SocketAddr, to: SocketAddr, bytes: &[u8]) {
        if self.quiet(Instant::now()) {
            return;
        }
        // str0m sends from the candidate the path uses, and it knows only the candidates the link
        // gave it, so there is a socket for each but a forwarded one that has closed: its packets
        // are dropped. An answer from another socket would come from an address the peer never
        // sent to.
        let Some(bound) = self.sockets.iter().find(|bound| bound.local == from) else {
            return;
        };
        let door = bound.door;
        let reachable = match door {
            Door::Home => home_allows(self.rule, bound.home.as_ref(), to.ip()),
            Door::Forwarded => self.knocked(to),
        };
        let class = class_of(bytes);
        let leaving = self.doors.leave(door, reachable, class);
        if let Some(path) = leaving.path {
            (self.events)(FromLink::Path(path));
        }
        if leaving.close_forward {
            self.close_forward();
        }
        match leaving.leave {
            Leave::Send => {}
            Leave::Refused => {
                // A home socket's refusal is today's; the forwarded socket's are the library's own
                // checks to addresses that did not knock, and say nothing.
                if door == Door::Home {
                    self.out_of_range();
                }
                return;
            }
            Leave::Held => {
                self.count_held();
                return;
            }
        }
        // Part H (reading 16): away, over the second's cap, a picture, a resend or filler is dropped.
        if let Some(cap) = self.cap.as_mut()
            && !cap.goes(class, bytes.len(), Instant::now())
        {
            self.counters.capped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.note_path_to(door, to, class);
        // Timed just before it goes, so the counters are up to date once the peer has it.
        #[cfg(feature = "dev")]
        self.time_sent(bytes);
        if let Some(bound) = self.sockets.iter().find(|bound| bound.local == from) {
            // An error is ignored: the peer's port may have closed. What went is counted (reading 17).
            if let Ok(sent) = bound.socket.send_to(bytes, to) {
                self.counters.bytes_out.fetch_add(sent as u64, Ordering::Relaxed);
            }
        }
    }

    /// Part H (reading 16): the away mode. The first one starts the estimator again from the away
    /// start, so the first pictures fit a mobile link; each sets its search for room and the cap.
    fn set_mode(&mut self, mode: AwayMode) {
        match self.cap.as_mut() {
            Some(cap) => cap.set(mode),
            None => {
                self.rtc.bwe().reset(Bitrate::bps(AWAY_START_ESTIMATE));
                self.cap = Some(Cap::new(mode));
            }
        }
        self.rtc.bwe().set_bitrate(Bitrate::ZERO, Bitrate::bps(away_search(mode)));
    }

    /// The forwarded socket closes at once, because the session's first packet that is no link check
    /// left by the home socket (reading 16). The gate shuts, the reader lets go of the socket, the
    /// library loses both of its addresses, and the link keeps no handle.
    fn close_forward(&mut self) {
        let Some(forward) = self.forward.as_mut().filter(|forward| forward.closed.is_none()) else {
            return;
        };
        forward.closed = Some(ForwardEnd::Home);
        forward.shared.shut();
        forward.let_go.store(true, Ordering::SeqCst);
        let candidates = std::mem::take(&mut forward.candidates);
        let mut api = self.rtc.direct_api();
        for candidate in &candidates {
            let _taken = api.invalidate_candidate(candidate);
        }
        self.sockets.retain(|bound| bound.door != Door::Forwarded);
        (self.events)(FromLink::ForwardClosed(ForwardEnd::Home));
    }

    /// One more packet held before the code.
    fn count_held(&mut self) {
        if let Some(forward) = &mut self.forward {
            forward.held = forward.held.saturating_add(1);
        }
    }

    /// A packet that is no link check, sent by the forwarded socket, names the path's far end.
    fn note_path_to(&mut self, door: Door, to: SocketAddr, class: PacketClass) {
        if door == Door::Forwarded
            && class != PacketClass::LinkCheck
            && let Some(forward) = &mut self.forward
        {
            forward.path_to = Some(to);
        }
    }

    /// The closing rules (S4), at every turn. A knocked address that has not finished in 5 s is
    /// taken off; the one the link is up over has finished. While the link is up the gate is shut,
    /// and opens again after 5 s of silence on its path.
    fn watch_forward(&mut self) {
        let up = self.payload_type.is_some();
        let Some(forward) = self.forward.as_mut().filter(|forward| forward.closed.is_none()) else {
            return;
        };
        // The places are read before the time, so no stamp is later than it.
        let places = forward.shared.knocked();
        let now_ms = link_ms(forward.epoch, Instant::now());
        let slots = places.map(|place| place.map(|knocked| (knocked, knocked.age_ms(now_ms))));
        let path_to = forward.path_to;
        let finished = |knocked: Knocked| up && path_to == Some(SocketAddr::V4(knocked.address()));
        for knocked in forward.watch.look(now_ms, slots, finished).into_iter().flatten() {
            let _taken = forward.shared.take_off(knocked);
        }
        match gate_move(up, forward.shared.stage() == Stage::Shut, now_ms, forward.path_heard_ms) {
            GateMove::Shut => forward.shared.shut(),
            GateMove::OpenAgain => {
                let _opened = forward.shared.open_again();
            }
            GateMove::Stay => {}
        }
    }

    /// The link is up. The gate shuts (reading 16), and the path counts as heard.
    fn forward_up(&mut self) {
        if let Some(forward) = self.forward.as_mut().filter(|forward| forward.closed.is_none()) {
            forward.shared.shut();
            forward.path_heard_ms = link_ms(forward.epoch, Instant::now());
        }
    }

    /// A datagram the library took on the forwarded socket. From the path's far end, it keeps the
    /// gate shut.
    fn heard_on(&mut self, door: Door, from: SocketAddr, at: Instant) {
        if door != Door::Forwarded {
            return;
        }
        if let Some(forward) = &mut self.forward
            && forward.path_to == Some(from)
        {
            forward.path_heard_ms = link_ms(forward.epoch, at);
        }
    }

    /// At the link's end, after `finish`: the forwarded socket closes if it is still open, then the
    /// gate's counts and the held packets are told (reading 17).
    fn tell_forward_end(&mut self) {
        let events = self.events;
        let Some(forward) = &mut self.forward else {
            return;
        };
        if forward.closed.is_none() {
            // The reader ends with the link: the gate is left as it was.
            forward.closed = Some(ForwardEnd::End);
            forward.let_go.store(true, Ordering::SeqCst);
            events(FromLink::ForwardClosed(ForwardEnd::End));
        }
        let counts = forward.shared.counts();
        events(FromLink::Knocks(KnockCounts {
            right: counts.right,
            wrong: counts.wrong,
            early: counts.early,
            capped: counts.capped,
            held: forward.held,
        }));
    }

    fn out_of_range(&mut self) {
        if !self.told_out_of_range {
            self.told_out_of_range = true;
            (self.events)(FromLink::OutOfRange);
        }
    }

    /// Development only: starts timing a picture str0m has just taken. Its packets carry
    /// the 90 kHz stamp, cut to 32 bits, as their RTP time stamp.
    #[cfg(feature = "dev")]
    fn time_picture(&mut self, stamp: u64, handed: Instant) {
        if self.timed.len() == TIMED_MOST {
            self.timed.pop_front();
        }
        self.timed.push_back((stamp as u32, handed));
    }

    /// Development only: if the datagram is the last packet of a picture being timed, adds
    /// the time since the picture was handed to str0m to the pace counters. Pictures leave
    /// in order, so any timed before it are let go: their last packet wasn't sent.
    #[cfg(feature = "dev")]
    fn time_sent(&mut self, bytes: &[u8]) {
        let Some(payload_type) = self.payload_type else {
            return;
        };
        let Some(stamp) = last_packet_stamp(bytes, *payload_type) else {
            return;
        };
        let Some(position) = self.timed.iter().position(|&(timed, _)| timed == stamp) else {
            return;
        };
        let Some((_, handed)) = self.timed.drain(..=position).last() else {
            return;
        };
        let pace = u64::try_from(handed.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.counters.pace_us_total.fetch_add(pace, Ordering::Relaxed);
        self.counters.pace_us_max.fetch_max(pace, Ordering::Relaxed);
    }

    /// True while a forced silence is on.
    #[cfg(feature = "dev")]
    fn quiet(&self, now: Instant) -> bool {
        self.quiet_until.is_some_and(|until| now < until)
    }

    /// The installed build has no forced silence.
    #[cfg(not(feature = "dev"))]
    fn quiet(&self, _now: Instant) -> bool {
        false
    }

    fn on_message(&mut self, message: ToLink) -> Result<(), CloseReason> {
        match message {
            ToLink::Answer(text) => self.on_answer(&text),
            ToLink::Frame { data, stamp, captured } => self.on_frame(data, stamp, captured),
            ToLink::Ctl(text) => {
                let mut bytes = text.into_bytes();
                if !self.write_channel(Some(self.ctl), false, &bytes) {
                    self.counters.ctl_dropped.fetch_add(1, Ordering::Relaxed);
                }
                // A `ctl` text may hold a secret (`bond_key` holds b): wiped once handed on.
                crypto::wipe(&mut bytes);
                Ok(())
            }
            ToLink::Fast(bytes) => {
                let _sent = self.write_channel(Some(self.fast), true, &bytes);
                Ok(())
            }
            ToLink::AddInp { g, port } => {
                self.add_inp(g, port);
                Ok(())
            }
            ToLink::CloseInp { g } => {
                if self.inp.as_ref().is_some_and(|inp| inp.port.grant() == g) {
                    self.close_inp();
                }
                Ok(())
            }
            ToLink::Inp { g, bytes } => {
                let Some(id) = self.inp.as_ref().filter(|inp| inp.port.grant() == g).map(|inp| inp.id) else {
                    return Ok(());
                };
                #[cfg(feature = "dev")]
                if let Some((_, answers)) = &mut self.chaos {
                    for bytes in answers.pass(bytes) {
                        let _sent = self.write_channel(Some(id), true, &bytes);
                    }
                    return Ok(());
                }
                // An answer that isn't sent is like a lost packet: the next one says it all again.
                let _sent = self.write_channel(Some(id), true, &bytes);
                Ok(())
            }
            #[cfg(feature = "dev")]
            ToLink::Drop(length) => {
                self.quiet_until = Some(Instant::now() + length);
                Ok(())
            }
            #[cfg(feature = "dev")]
            ToLink::Chaos(settings) => {
                self.chaos = settings.and_then(|(loss, reorder, repeat)| {
                    Some((Chaos::new(loss, reorder, repeat)?, Chaos::new(loss, reorder, repeat)?))
                });
                Ok(())
            }
            ToLink::CodeOk => {
                self.doors.code_ok();
                Ok(())
            }
            ToLink::Mode(mode) => {
                self.set_mode(mode);
                Ok(())
            }
            #[cfg(feature = "dev")]
            ToLink::PhoneFar(far) => {
                self.phone_far = far;
                Ok(())
            }
            #[cfg(feature = "dev")]
            ToLink::KnockBad => {
                self.knock_bad();
                Ok(())
            }
            #[cfg(test)]
            ToLink::AskCredentials(reply) => {
                let _ = reply.send(self.rtc.direct_api().local_ice_credentials());
                Ok(())
            }
            // `finish` says goodbye.
            ToLink::Close => Err(CloseReason::Asked),
        }
    }

    /// Tells a right knock, at most `KNOCK_NEWS_MOST` times a link.
    fn tell_knock(&mut self, n: u8) {
        let Some(forward) = &mut self.forward else {
            return;
        };
        if forward.knocks_told < KNOCK_NEWS_MOST {
            forward.knocks_told += 1;
            (self.events)(FromLink::Knock { n });
        }
    }

    /// Development only: `knock bad`. While the forwarded socket is open on 127.0.0.1, its three
    /// made-up knocks go to it from a new socket on 127.0.0.1, and nowhere else. The gate reads them
    /// as any knock: wrong while it is open, early before the answer, unread once it is shut.
    #[cfg(feature = "dev")]
    fn knock_bad(&self) {
        let Some(forward) = self.forward.as_ref().filter(|forward| forward.closed.is_none()) else {
            return;
        };
        let to = self.sockets.iter().find(|bound| bound.door == Door::Forwarded).map(|bound| bound.local);
        let Some(SocketAddr::V4(to)) = to.filter(|to| to.ip() == IpAddr::V4(Ipv4Addr::LOCALHOST)) else {
            return;
        };
        let theirs = forward.theirs.as_deref().unwrap_or(MADE_UP_HALF);
        let Ok(socket) = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)) else {
            return;
        };
        for packet in bad_knocks(&forward.ufrag, theirs) {
            // A knock that does not go is like one lost on the way.
            let _ = socket.send_to(&packet, to);
        }
    }

    /// Whether `from` knocked on the forwarded socket.
    fn knocked(&self, from: SocketAddr) -> bool {
        self.forward.as_ref().is_some_and(|forward| forward.shared.is_knocked(from))
    }

    /// Rule 3's part of the answer: whether a candidate's address may stay, by the address rule and,
    /// with homes, by the home of at least one home socket. Each socket keeps to its own home at
    /// every send and every read.
    fn answer_allows(&self, address: IpAddr) -> bool {
        let mut homes = self.sockets.iter().filter(|bound| bound.door == Door::Home).map(|bound| bound.home.as_ref());
        homes.any(|home| home_allows(self.rule, home, address))
    }

    fn on_datagram(&mut self, local: SocketAddr, from: SocketAddr, at: Instant, data: &[u8]) -> Result<(), CloseReason> {
        // Not counted as arrived: the silence is meant to look like a lost link.
        if self.quiet(at) {
            return Ok(());
        }
        // `phone far`: the home sockets take nothing, and nothing they drop counts as arrived.
        #[cfg(feature = "dev")]
        if self.phone_far && self.sockets.iter().any(|bound| bound.local == local && bound.door == Door::Home) {
            return Ok(());
        }
        self.counters.datagrams_in.fetch_add(1, Ordering::Relaxed);
        self.counters.bytes_in.fetch_add(data.len() as u64, Ordering::Relaxed);
        // The door decides how a datagram is read, not what its sender claims (S2): on a home
        // socket the address rule, on the forwarded socket only a sender that knocked.
        // A datagram the forwarded socket's reader queued before the socket closed has no socket
        // now, and is dropped.
        let door = match self.sockets.iter().find(|bound| bound.local == local).map(|bound| (bound.door, bound.home.as_ref())) {
            Some((Door::Home, home)) => {
                if !home_allows(self.rule, home, from.ip()) {
                    self.out_of_range();
                    return Ok(());
                }
                Door::Home
            }
            Some((Door::Forwarded, _)) => {
                if !self.knocked(from) {
                    return Ok(());
                }
                Door::Forwarded
            }
            None => return Ok(()),
        };
        let Ok(receive) = Receive::new(Protocol::Udp, from, local, data) else {
            return Ok(());
        };
        let input = Input::Receive(at, receive);
        // Only the linked peer's datagrams reach str0m and count as heard from it, so
        // another program on this PC can neither end the link with junk nor keep a silent
        // one alive. str0m knows the peer by its address once linked, and before that by
        // the credentials in its connection checks.
        if !self.rtc.accepts(&input) {
            return Ok(());
        }
        self.counters.datagrams_heard.fetch_add(1, Ordering::Relaxed);
        self.last_arrival = at;
        self.heard_on(door, from, at);
        self.rtc.handle_input(input).map_err(str0m_failed)
    }

    fn on_answer(&mut self, text: &str) -> Result<(), CloseReason> {
        // A second answer is ignored.
        let Some(pending) = self.pending.take() else {
            return Ok(());
        };
        self.answer_types = video_payload_types(text);
        let refused = |error: &dyn std::fmt::Display| CloseReason::Failed(format!("the answer was refused: {error}"));
        let kept = candidate_lines_kept_where(text, |address| self.answer_allows(address));
        let answer = SdpAnswer::from_sdp_string(&kept).map_err(|e| refused(&e))?;
        // The phone's half of the name, from the same parsed answer the library takes.
        let theirs = phones_half(&answer);
        self.rtc.sdp_api().accept_answer(pending, answer).map_err(|e| refused(&e))?;
        // The answer is in: the gate opens, with the whole name and our password. With no half,
        // or one the gate can't hold, it stays shut to every knock.
        if let (Some(forward), Some(theirs)) = (&mut self.forward, theirs) {
            let _opened = forward.shared.answer_in(forward.ufrag.as_bytes(), theirs.as_bytes(), forward.password.as_bytes());
            forward.theirs = Some(theirs);
        }
        // The silence clock starts now, so a slow answer doesn't end the link at once.
        self.last_arrival = Instant::now();
        Ok(())
    }

    fn on_frame(&mut self, data: Vec<u8>, stamp: u64, captured: Instant) -> Result<(), CloseReason> {
        // Before the link is up, a picture has nowhere to go.
        let Some(payload_type) = self.payload_type else {
            return Ok(());
        };
        if let Some(writer) = self.rtc.writer(self.mid) {
            let length = data.len() as u64;
            #[cfg(feature = "dev")]
            let handed = Instant::now();
            writer
                .playout_delay(MediaTime::ZERO, MediaTime::ZERO)
                .write(payload_type, captured, MediaTime::from_90khz(stamp), data)
                .map_err(str0m_failed)?;
            self.counters.video_bytes.fetch_add(length, Ordering::Relaxed);
            self.counters.frames.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "dev")]
            self.time_picture(stamp, handed);
        }
        // Put the picture on the wire now, not at the next turn.
        self.rtc.handle_input(Input::Timeout(Instant::now())).map_err(str0m_failed)?;
        self.drain().map(|_| ())
    }

    /// Opens grant `g`'s `inp`, after closing any older one, and tells whether it was added. The
    /// helper never negotiates again: if str0m wants a new offer for it, the offer is dropped.
    ///
    /// Today an older `inp` is closed and a new one is opened for each grant. Not built: the
    /// fallback, if proof 1 shows that closing and reopening is unsafe. Then `inp` would open at
    /// the first grant and stay to the session's end: a later grant would only change its port to
    /// the new grant's, and `ToLink::CloseInp` would leave the channel open. What arrived between
    /// grants would go to the old grant's port, and the input thread drops a packet from any port
    /// but the grant's whose counts it keeps.
    fn add_inp(&mut self, g: u64, port: InpPort) {
        if self.inp.is_some() {
            self.close_inp();
        }
        let mut api = self.rtc.sdp_api();
        let id = api.add_channel_with_config(unordered("inp"));
        let added = api.apply().is_none();
        if added {
            self.ours.push(id);
            self.inp = Some(Inp { id, port });
        }
        (self.events)(FromLink::InpAdded { g, added });
    }

    /// Closes the grant's `inp`. A reopened `inp` gets a new id; what still arrives on the old
    /// one is dropped. str0m can only close a channel once its stream is given out: one that
    /// opens after this is closed when it opens.
    fn close_inp(&mut self) {
        if let Some(inp) = self.inp.take() {
            self.rtc.direct_api().close_data_channel(inp.id);
        }
        #[cfg(feature = "dev")]
        if let Some((phone, answers)) = &mut self.chaos {
            phone.held = None;
            answers.held = None;
        }
    }

    /// A channel opened. Only the helper's own three are used. One the phone opened is closed and
    /// counted; an older `inp` that opens only now is closed.
    fn channel_open(&mut self, id: ChannelId) {
        if id == self.ctl {
            (self.events)(FromLink::ChannelOpen("ctl".into()));
        } else if id == self.fast {
            (self.events)(FromLink::ChannelOpen("fast".into()));
        } else if self.inp.as_ref().is_some_and(|inp| inp.id == id) {
            // The grant's own: the phone may send once `control` on has come too.
        } else if self.ours.contains(&id) {
            self.rtc.direct_api().close_data_channel(id);
        } else {
            self.rtc.direct_api().close_data_channel(id);
            let count = self.counters.channels_refused.fetch_add(1, Ordering::Relaxed) + 1;
            (self.events)(FromLink::ChannelRefused(count));
        }
    }

    /// A message from the phone. Text on `ctl` goes to the session; binary on the grant's `inp`
    /// goes straight to the input thread, with when its datagram arrived. Anything else is
    /// dropped and counted.
    fn channel_data(&mut self, id: ChannelId, binary: bool, data: Vec<u8>) {
        if id == self.ctl && !binary {
            (self.events)(FromLink::Ctl(String::from_utf8_lossy(&data).into_owned()));
            return;
        }
        let Some(inp) = self.inp.as_ref().filter(|inp| inp.id == id && binary) else {
            self.counters.data_dropped.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let data = cut_for_input(data);
        let at = self.last_arrival;
        #[cfg(feature = "dev")]
        if let Some((phone, _)) = &mut self.chaos {
            for data in phone.pass(data) {
                inp.port.deliver(data, at);
            }
            return;
        }
        inp.port.deliver(data, at);
    }

    /// A channel closed. The grant's `inp`, closed by the phone, is told to the input thread.
    fn channel_close(&mut self, id: ChannelId) {
        if self.inp.as_ref().is_some_and(|inp| inp.id == id)
            && let Some(inp) = self.inp.take()
        {
            inp.port.closed();
        }
    }

    /// Writes a message on a data channel. True if str0m took it. A message the channel
    /// can't take, because it isn't open, its buffer is full or the write fails, is lost
    /// like a lost packet, and the link goes on.
    fn write_channel(&mut self, id: Option<ChannelId>, binary: bool, bytes: &[u8]) -> bool {
        let Some(mut channel) = id.and_then(|id| self.rtc.channel(id)) else {
            return false;
        };
        matches!(channel.write(binary, bytes), Ok(true))
    }

    fn on_event(&mut self, event: Event) -> Result<(), CloseReason> {
        if self.finishing {
            return Ok(());
        }
        let events = self.events;
        match event {
            // str0m has begun its side of the close; `finish` lets it send its goodbye.
            Event::Closed => return Err(CloseReason::HungUp),
            Event::IceConnectionStateChange(state) => events(FromLink::Ice(format!("{state:?}"))),
            Event::Connected => {
                let (payload_type, profile_level_id) = self.pick_payload_type()?;
                self.payload_type = Some(payload_type);
                // The handshake checked the fingerprint from the sealed answer: the gate shuts.
                self.forward_up();
                let api = self.rtc.direct_api();
                events(FromLink::Prints(prints_of(api.local_dtls_fingerprint(), api.remote_dtls_fingerprint())));
                events(FromLink::Connected { profile: profile_of(profile_level_id) });
            }
            Event::ChannelOpen(id, _label) => self.channel_open(id),
            Event::ChannelData(data) => self.channel_data(data.id, data.binary, data.data),
            Event::ChannelClose(id) => self.channel_close(id),
            Event::KeyframeRequest(_) => events(FromLink::KeyframeWanted),
            Event::EgressBitrateEstimate(BweKind::Twcc { estimate, .. } | BweKind::Remb { estimate, .. }) => {
                events(FromLink::Estimate(estimate.as_u64()));
            }
            _ => {}
        }
        Ok(())
    }

    /// The first of the answer's video payload types that our writer holds as H.264
    /// with a `profile-level-id`, and that id.
    fn pick_payload_type(&mut self) -> Result<(Pt, u32), CloseReason> {
        let no_h264 = || CloseReason::Failed("the answer has no H.264".into());
        let answer_types = &self.answer_types;
        let writer = self.rtc.writer(self.mid).ok_or_else(no_h264)?;
        answer_types
            .iter()
            .find_map(|&wanted| {
                writer.payload_params().find_map(|params| {
                    let spec = params.spec();
                    match spec.format.profile_level_id {
                        Some(id) if *params.pt() == wanted && spec.codec == Codec::H264 => Some((params.pt(), id)),
                        _ => None,
                    }
                })
            })
            .ok_or_else(no_h264)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::thread::ToInput;
    use crate::link::policy::SILENCE_LIMIT;
    use std::os::windows::io::AsRawSocket;
    use std::sync::Mutex;
    use str0m::change::SdpOffer;
    use str0m::channel::ChannelData;
    use windows::Win32::Networking::WinSock::{
        SD_RECEIVE, SOCKET, WSAEADDRNOTAVAIL, WSAECONNRESET, WSAEMSGSIZE, WSAENETDOWN, WSAENETRESET, WSAENETUNREACH,
        WSAESHUTDOWN, WSAETIMEDOUT, WSAEWOULDBLOCK, shutdown,
    };

    /// Options for one socket on 127.0.0.1 under the loopback rule, with the silence limit
    /// given, and the counters to read back.
    fn options(silence: Duration) -> (LinkOptions, Arc<LinkCounters>) {
        let counters = Arc::new(LinkCounters::default());
        let options = LinkOptions {
            addresses: vec![Ipv4Addr::LOCALHOST],
            rule: AddressRule::Loopback,
            homes: Vec::new(),
            silence,
            counters: Arc::clone(&counters),
            credentials: LinkCredentials::fresh().expect("a name and a password"),
            forward: None,
        };
        (options, counters)
    }

    /// The addresses of the offer's candidates: where the link's sockets listen.
    fn candidate_addresses(offer: &str) -> Vec<SocketAddr> {
        offer
            .lines()
            .filter(|line| line.starts_with("a=candidate:"))
            .map(|line| {
                let fields: Vec<&str> = line.split(' ').collect();
                format!("{}:{}", fields[4], fields[5]).parse().expect("the candidate has an address")
            })
            .collect()
    }

    /// The address of the offer's first candidate.
    fn link_address(offer: &str) -> SocketAddr {
        *candidate_addresses(offer).first().expect("the offer has a candidate")
    }

    /// Leaves an answer as it is.
    fn as_it_is(answer: String) -> String {
        answer
    }

    /// The two ends: the link under test, and a plain `Rtc` that stands in for the phone.
    struct Ends {
        link: LinkHandle,
        counters: Arc<LinkCounters>,
        events: Receiver<FromLink>,
        /// Everything the link reported so far.
        seen: Vec<FromLink>,
        /// Where the link's socket listens, read from its offer.
        link_address: Option<SocketAddr>,
        peer: Rtc,
        socket: UdpSocket,
        local: SocketAddr,
        /// Changes the peer's answer before the link gets it.
        edit_answer: fn(String) -> String,
        /// Another program's socket on 127.0.0.1. While it is here, it sends `junk` to the
        /// link right after the answer and at every turn.
        stranger: Option<UdpSocket>,
        answered: bool,
        peer_connected: bool,
        /// The peer's str0m said `Event::Closed`: it heard the link close.
        peer_closed: bool,
        peer_ctl: Option<ChannelId>,
        peer_fast: Option<ChannelId>,
        /// The peer's `inp` channels, as each opened, oldest first.
        peer_inp: Vec<ChannelId>,
        /// The peer's channels that closed, in order.
        peer_closes: Vec<ChannelId>,
        /// What arrived on the peer's channels.
        peer_data: Vec<ChannelData>,
        /// The pictures the peer took in, as str0m put them back together.
        peer_pictures: Vec<Vec<u8>>,
        /// Every address the peer's socket took a datagram from, once each.
        heard_from: Vec<SocketAddr>,
        /// Which of the link's sockets the peer is told of.
        sees: PeerSees,
        /// The link's sockets the peer is not told of: what comes from them it drops unread.
        deaf_to: Vec<SocketAddr>,
        /// How long the peer's answer waits before the link gets it. The peer checks meanwhile.
        hold: Duration,
        held_answer: Option<(Instant, String)>,
        /// The datagrams the link had taken in when the held answer went to it.
        in_before_answer: Option<u64>,
    }

    /// Which of the link's sockets the peer is told of.
    #[derive(Clone, Copy, PartialEq)]
    enum PeerSees {
        /// All the offer names.
        All,
        /// The forwarded socket alone, at the outside address the offer names, as a router passes
        /// it on: the line's address becomes 127.0.0.1. The home sockets stay unknown.
        #[cfg(feature = "dev")]
        ForwardOnly,
        /// The home sockets alone.
        #[cfg(feature = "dev")]
        HomeOnly,
    }

    /// A candidate line's address and port.
    fn candidate_address_of(line: &str) -> Option<SocketAddr> {
        let fields: Vec<&str> = line.trim_end().strip_prefix("a=candidate:")?.split(' ').collect();
        format!("{}:{}", fields.get(4)?, fields.get(5)?).parse().ok()
    }

    impl Ends {
        /// The offer as the peer is told it, and the link's addresses the peer is deaf to.
        fn for_peer(&self, text: &str) -> (String, Vec<SocketAddr>) {
            if self.sees == PeerSees::All {
                return (text.to_string(), Vec::new());
            }
            #[cfg(feature = "dev")]
            {
                let forwarded = self.link.forward.as_ref().expect("a forwarded socket").0;
                let (mut kept, mut deaf) = (String::new(), Vec::new());
                for line in text.split_inclusive('\n') {
                    let Some(address) = candidate_address_of(line) else {
                        kept.push_str(line);
                        continue;
                    };
                    let is_forwarded = address.port() == forwarded.port();
                    if is_forwarded != (self.sees == PeerSees::ForwardOnly) {
                        deaf.push(if is_forwarded { forwarded } else { address });
                        continue;
                    }
                    let mut fields: Vec<&str> = line.trim_end().split(' ').collect();
                    fields[4] = "127.0.0.1";
                    kept.push_str(&fields.join(" "));
                    kept.push_str("\r\n");
                }
                (kept, deaf)
            }
            #[cfg(not(feature = "dev"))]
            unreachable!("only All is built")
        }

        /// Takes the link's events; answers the offer when it comes.
        fn take_events(&mut self) {
            while let Ok(event) = self.events.try_recv() {
                if let FromLink::Offer(text) = &event
                    && !self.answered
                {
                    let (text, deaf) = self.for_peer(text);
                    self.deaf_to = deaf;
                    self.link_address = Some(link_address(&text));
                    let offer = SdpOffer::from_sdp_string(&text).expect("the offer reads");
                    let answer = self.peer.sdp_api().accept_offer(offer).expect("the peer answers");
                    let answer = (self.edit_answer)(answer.to_sdp_string());
                    if self.hold.is_zero() {
                        self.link.send(ToLink::Answer(answer));
                    } else {
                        self.held_answer = Some((Instant::now() + self.hold, answer));
                    }
                    self.answered = true;
                    // Lands while the link's DTLS waits for the peer's handshake.
                    self.spray();
                }
                self.seen.push(event);
            }
        }

        /// Hands the link a held answer once its time has come.
        fn release_answer(&mut self) {
            if self.held_answer.as_ref().is_some_and(|(at, _)| Instant::now() >= *at)
                && let Some((_, answer)) = self.held_answer.take()
            {
                self.in_before_answer = Some(self.counters.datagrams_in.load(Ordering::SeqCst));
                self.link.send(ToLink::Answer(answer));
            }
        }

        /// The stranger, if there is one, sends its junk to the link.
        fn spray(&self) {
            if let (Some(stranger), Some(to)) = (&self.stranger, self.link_address) {
                for datagram in junk() {
                    let _ = stranger.send_to(&datagram, to);
                }
            }
        }

        /// One turn of the peer: its output, then one datagram or a time-out.
        fn drive_peer(&mut self) {
            loop {
                match self.peer.poll_output().expect("the peer polls") {
                    Output::Timeout(_) => break,
                    Output::Transmit(transmit) => {
                        let _ = self.socket.send_to(&transmit.contents, transmit.destination);
                    }
                    Output::Event(Event::Connected) => self.peer_connected = true,
                    Output::Event(Event::Closed) => self.peer_closed = true,
                    Output::Event(Event::ChannelOpen(id, label)) => match label.as_str() {
                        "ctl" => self.peer_ctl = Some(id),
                        "fast" => self.peer_fast = Some(id),
                        "inp" => self.peer_inp.push(id),
                        _ => {}
                    },
                    Output::Event(Event::ChannelClose(id)) => self.peer_closes.push(id),
                    Output::Event(Event::ChannelData(data)) => self.peer_data.push(data),
                    Output::Event(Event::MediaData(media)) => self.peer_pictures.push(media.data.to_vec()),
                    Output::Event(_) => {}
                }
            }
            let mut buffer = [0u8; READ_BUFFER];
            let now = Instant::now();
            match self.socket.recv_from(&mut buffer) {
                // A socket the peer was not told of: it is not read, as if it never came.
                Ok((_, from)) if self.deaf_to.contains(&from) => {
                    self.peer.handle_input(Input::Timeout(now)).expect("the peer's clock runs");
                }
                Ok((size, from)) => {
                    if !self.heard_from.contains(&from) {
                        self.heard_from.push(from);
                    }
                    if let Ok(receive) = Receive::new(Protocol::Udp, from, self.local, &buffer[..size]) {
                        self.peer.handle_input(Input::Receive(now, receive)).expect("the peer takes a datagram");
                    }
                }
                Err(e) if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionReset
                ) =>
                {
                    self.peer.handle_input(Input::Timeout(now)).expect("the peer's clock runs");
                }
                Err(e) => panic!("the peer's socket failed: {e}"),
            }
        }

        fn turn(&mut self) {
            self.take_events();
            self.release_answer();
            self.spray();
            self.drive_peer();
        }

        fn has_seen(&self, event: &FromLink) -> bool {
            self.seen.contains(event)
        }

        /// Drives both ends for this long.
        fn drive_for(&mut self, length: Duration) {
            let until = Instant::now() + length;
            while Instant::now() < until {
                self.turn();
            }
        }

        /// True once the peer has these bytes, binary, on this channel.
        fn peer_got(&self, id: ChannelId, bytes: &[u8]) -> bool {
            self.peer_data.iter().any(|data| data.id == id && data.binary && data.data == bytes)
        }

        /// The phone writes on one of its channels. A write the channel refuses is lost.
        fn phone_writes(&mut self, id: ChannelId, binary: bool, bytes: &[u8]) {
            if let Some(mut channel) = self.peer.channel(id) {
                let _ = channel.write(binary, bytes);
            }
        }

        fn closed(&self) -> bool {
            self.seen.iter().any(|event| matches!(event, FromLink::Closed(_)))
        }

        /// Drives both ends until `done` holds; fails the test after `limit`.
        fn drive_until(&mut self, limit: Duration, what: &str, done: impl Fn(&Ends) -> bool) {
            let deadline = Instant::now() + limit;
            while !done(self) {
                assert!(Instant::now() < deadline, "{what}; the link said {:?}", self.seen);
                self.turn();
            }
        }

        /// True once the peer has the text on its `ctl` channel.
        fn peer_got_ctl(&self, text: &str) -> bool {
            self.peer_data
                .iter()
                .any(|data| Some(data.id) == self.peer_ctl && !data.binary && data.data == text.as_bytes())
        }

        /// After `Closed`, the link thread has ended: nothing more comes, and its end of the
        /// event channel is gone.
        fn assert_closed_last(&mut self, reason: CloseReason) {
            assert_eq!(self.seen.last(), Some(&FromLink::Closed(reason)), "{:?}", self.seen);
            assert_eq!(self.seen.iter().filter(|event| matches!(event, FromLink::Closed(_))).count(), 1);
            assert_eq!(
                self.events.recv_timeout(Duration::from_secs(2)),
                Err(RecvTimeoutError::Disconnected),
                "the link thread ended after Closed"
            );
        }
    }

    /// A plain `Rtc` with the link's two H.264 payload types, to stand in for the phone.
    fn peer_rtc() -> Rtc {
        install_crypto();
        let mut config = Rtc::builder().clear_codecs();
        config.codec_config().add_h264(Pt::from(96), Some(Pt::from(97)), true, 0x64001f);
        config.codec_config().add_h264(Pt::from(98), Some(Pt::from(99)), true, 0x42e01f);
        config.build(Instant::now())
    }

    /// Starts a link with no other end, and takes its offer and its first ICE state.
    /// str0m's first clock tick moves ICE from New to Checking, with or without an answer,
    /// and the link runs that clock every 50 ms at most. Taking that event here keeps it
    /// from landing before or after a test's next message by chance.
    fn lone_link(silence: Duration) -> (LinkHandle, Arc<LinkCounters>, Receiver<FromLink>, String) {
        let (sender, events) = mpsc::channel();
        let (options, counters) = options(silence);
        let link = spawn(options, move |event| {
            let _ = sender.send(event);
        })
        .expect("the link starts");
        let offer = match events.recv_timeout(Duration::from_secs(5)) {
            Ok(FromLink::Offer(offer)) => offer,
            other => panic!("the first event was not the offer: {other:?}"),
        };
        match events.recv_timeout(Duration::from_secs(5)) {
            Ok(FromLink::Ice(state)) if state == "Checking" => (link, counters, events, offer),
            other => panic!("the second event was not Ice(Checking): {other:?}"),
        }
    }

    /// Starts a link whose thread is held at its offer, before its first turn, until the
    /// test sends on the returned sender. Whatever the test hands the link meanwhile waits
    /// in its inbox.
    fn held_link() -> (LinkHandle, Arc<LinkCounters>, Receiver<FromLink>, Sender<()>) {
        let (sender, events) = mpsc::channel();
        let (release, held) = mpsc::channel::<()>();
        let held = Mutex::new(held);
        let (options, counters) = options(SILENCE_LIMIT);
        let link = spawn(options, move |event| {
            let offer = matches!(event, FromLink::Offer(_));
            let _ = sender.send(event);
            if offer {
                let _ = held.lock().expect("the hold").recv();
            }
        })
        .expect("the link starts");
        match events.recv_timeout(Duration::from_secs(5)) {
            Ok(FromLink::Offer(_)) => (link, counters, events, release),
            other => panic!("the first event was not the offer: {other:?}"),
        }
    }

    /// The events after the ones a test took already, up to `Closed`, within `limit`.
    /// Checks that the link thread then ends with nothing more said.
    fn events_until_closed(events: &Receiver<FromLink>, limit: Duration) -> Vec<FromLink> {
        let deadline = Instant::now() + limit;
        let mut seen = Vec::new();
        while !seen.iter().any(|event| matches!(event, FromLink::Closed(_))) {
            match events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(event) => seen.push(event),
                Err(_) => panic!("no Closed within {limit:?}; the link said {seen:?}"),
            }
        }
        assert_eq!(events.recv_timeout(Duration::from_secs(2)), Err(RecvTimeoutError::Disconnected), "{seen:?}");
        seen
    }

    /// A made-up access unit in Annex B form: an SPS, a PPS and an IDR picture, each
    /// with filler bytes. str0m only splits it on the start codes; nothing decodes it.
    const IDR: [u8; 9] = [0x65, 0x88, 0x84, 0x21, 0x43, 0x65, 0x87, 0xa9, 0xcb];
    fn made_up_picture() -> Vec<u8> {
        let mut picture = vec![0, 0, 0, 1, 0x67, 0x64, 0x00, 0x1f, 0xac, 0xd9, 0x40];
        picture.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xeb, 0xe3, 0xcb]);
        picture.extend_from_slice(&[0, 0, 0, 1]);
        picture.extend_from_slice(&IDR);
        picture
    }

    /// Datagrams another program on this PC might send to the link's port, each shaped
    /// like one of the kinds str0m tells apart: a connection check with no credentials,
    /// a DTLS fatal alert in the clear, a DTLS handshake record that is cut short, an RTP
    /// packet and an RTCP report. None comes from the linked peer.
    fn junk() -> Vec<Vec<u8>> {
        vec![
            vec![0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xa4, 0x42, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
            vec![21, 0xfe, 0xfd, 0, 0, 0, 0, 0, 0, 0, 7, 0, 2, 2, 10],
            vec![22, 0xfe, 0xfd, 0, 0, 0, 0, 0, 0, 0, 8, 0, 40, 1, 0, 0, 36],
            vec![0x80, 96, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21],
            vec![0x80, 200, 0, 6, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ]
    }

    /// A stranger's socket on 127.0.0.1.
    fn stranger() -> UdpSocket {
        UdpSocket::bind("127.0.0.1:0").expect("the stranger's socket binds")
    }

    /// Starts a link and links a plain `Rtc` to it over loopback.
    fn link_two_ends(silence: Duration) -> Ends {
        link_two_ends_with(silence, as_it_is, None)
    }

    /// `link_two_ends`, with the peer's answer changed by `edit_answer` on its way, and a
    /// stranger sending junk to the link throughout if one is given.
    fn link_two_ends_with(silence: Duration, edit_answer: fn(String) -> String, stranger: Option<UdpSocket>) -> Ends {
        let (options, counters) = options(silence);
        link_ends(options, counters, edit_answer, stranger)
    }

    /// Starts a link with the options given and links a plain `Rtc` to it over loopback.
    fn link_ends(
        options: LinkOptions,
        counters: Arc<LinkCounters>,
        edit_answer: fn(String) -> String,
        stranger: Option<UdpSocket>,
    ) -> Ends {
        link_ends_seeing(options, counters, edit_answer, stranger, PeerSees::All, Duration::ZERO)
    }

    /// `link_ends`, with the peer told only of the sockets `sees` names, and its answer held back
    /// for `hold` while it checks.
    fn link_ends_seeing(
        options: LinkOptions,
        counters: Arc<LinkCounters>,
        edit_answer: fn(String) -> String,
        stranger: Option<UdpSocket>,
        sees: PeerSees,
        hold: Duration,
    ) -> Ends {
        link_ends_told(options, counters, edit_answer, stranger, sees, hold, Vec::new())
    }

    /// `link_ends_seeing`, with the link told `first` before anything else reaches it.
    fn link_ends_told(
        options: LinkOptions,
        counters: Arc<LinkCounters>,
        edit_answer: fn(String) -> String,
        stranger: Option<UdpSocket>,
        sees: PeerSees,
        hold: Duration,
        first: Vec<ToLink>,
    ) -> Ends {
        let (sender, events) = mpsc::channel();
        let link = spawn(options, move |event| {
            let _ = sender.send(event);
        })
        .expect("the link starts");
        for message in first {
            link.send(message);
        }

        let mut peer = peer_rtc();
        let socket = UdpSocket::bind("127.0.0.1:0").expect("the peer's socket binds");
        socket.set_read_timeout(Some(Duration::from_millis(20))).expect("the peer's socket waits");
        let local = socket.local_addr().expect("the peer's socket has an address");
        peer.add_local_candidate(Candidate::host(local, "udp").expect("a host candidate"))
            .expect("the peer takes its candidate");

        let mut ends = Ends {
            link,
            counters,
            events,
            seen: Vec::new(),
            link_address: None,
            peer,
            socket,
            local,
            edit_answer,
            stranger,
            answered: false,
            peer_connected: false,
            peer_closed: false,
            peer_ctl: None,
            peer_fast: None,
            peer_inp: Vec::new(),
            peer_closes: Vec::new(),
            peer_data: Vec::new(),
            peer_pictures: Vec::new(),
            heard_from: Vec::new(),
            sees,
            deaf_to: Vec::new(),
            hold,
            held_answer: None,
            in_before_answer: None,
        };
        let deadline = Instant::now() + Duration::from_secs(10) + hold;
        loop {
            ends.turn();
            if ends.has_seen(&FromLink::Connected { profile: Profile::High })
                && ends.has_seen(&FromLink::ChannelOpen("ctl".into()))
                && ends.has_seen(&FromLink::ChannelOpen("fast".into()))
                && ends.peer_connected
            {
                return ends;
            }
            if Instant::now() > deadline {
                panic!("the two ends did not link in 10 s; the link said {:?}", ends.seen);
            }
        }
    }

    /// The bond's two fingerprints: those the link checked in its handshake, the helper's and the
    /// peer's, told before `Connected`.
    #[test]
    fn the_link_tells_both_fingerprints_before_it_says_connected() {
        let ends = link_two_ends(SILENCE_LIMIT);
        let prints = ends.seen.iter().position(|event| matches!(event, FromLink::Prints(_)));
        let connected = ends.seen.iter().position(|event| matches!(event, FromLink::Connected { .. }));
        assert!(prints.is_some() && prints < connected, "{:?}", ends.seen);
        let Some(FromLink::Prints(Some(told))) = prints.map(|at| &ends.seen[at]) else {
            panic!("no fingerprints: {:?}", ends.seen);
        };
        let mut peer = ends.peer;
        let api = peer.direct_api();
        assert_eq!(told.phone.as_slice(), api.local_dtls_fingerprint().bytes.as_slice());
        let pc = api.remote_dtls_fingerprint().expect("the peer checked the helper's");
        assert_eq!(told.pc.as_slice(), pc.bytes.as_slice());
        assert_ne!(told.pc, told.phone);
    }

    #[test]
    fn a_fingerprint_must_be_sha_256_of_32_bytes_and_the_peers_must_be_there() {
        let print = |hash_func: &str, bytes: Vec<u8>| Fingerprint { hash_func: hash_func.into(), bytes };
        let pc = print("sha-256", vec![1; 32]);
        let phone = print("sha-256", vec![2; 32]);
        assert_eq!(prints_of(&pc, Some(&phone)), Some(Prints { pc: [1; 32], phone: [2; 32] }));
        // The name of the hash is read in any case, as SDP's are.
        assert_eq!(prints_of(&print("SHA-256", vec![1; 32]), Some(&phone)), Some(Prints { pc: [1; 32], phone: [2; 32] }));
        assert_eq!(prints_of(&pc, None), None);
        for bad in [print("sha-1", vec![1; 32]), print("sha-512", vec![1; 32]), print("sha-256", vec![1; 31]), print("sha-256", vec![1; 64])] {
            assert_eq!(prints_of(&bad, Some(&phone)), None, "{bad:?}");
            assert_eq!(prints_of(&pc, Some(&bad)), None, "{bad:?}");
        }
    }

    #[test]
    fn two_ends_link_over_loopback() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        let fast = [1, 2, 3, 4, 5, 6, 7, 8];
        ends.link.send(ToLink::Ctl("hello".into()));
        assert!(ends.link.sender().fast(fast), "the link takes fast");

        let deadline = Instant::now() + Duration::from_secs(5);
        let (mut got_ctl, mut got_fast) = (false, false);
        while !(got_ctl && got_fast) {
            assert!(Instant::now() < deadline, "the peer got ctl {got_ctl}, fast {got_fast}");
            ends.turn();
            got_ctl = ends.peer_got_ctl("hello");
            got_fast = ends
                .peer_data
                .iter()
                .any(|data| Some(data.id) == ends.peer_fast && data.binary && data.data == fast);
        }
        assert!(!ends.has_seen(&FromLink::OutOfRange));

        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    /// The bytes of the packets an input thread's inbox got so far, in order.
    fn packets(inbox: &Receiver<ToInput>) -> Vec<Vec<u8>> {
        inbox
            .try_iter()
            .filter_map(|message| match message {
                ToInput::Packet { bytes, .. } => Some(bytes),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_long_message_on_inp_is_cut_to_one_byte_past_the_longest_packet() {
        use crate::input::wire::{Dropped, Fault, read_packet};
        assert_eq!(cut_for_input(vec![2; 10]), vec![2; 10]);
        assert_eq!(cut_for_input(vec![2; PACKET_MOST + 1]).len(), PACKET_MOST + 1);
        let cut = cut_for_input(vec![2; 200_000]);
        assert_eq!(cut.len(), PACKET_MOST + 1);
        assert!(cut.capacity() < 200_000, "the rest is let go");
        // The gate still drops it as a bad frame, and counts it.
        assert!(matches!(read_packet(&cut, 1, 1920, 1080), Err(Dropped::Bad(Fault::Frame))));
    }

    #[test]
    fn inp_opens_after_the_link_is_up_closes_and_opens_again_with_nothing_old_on_it() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        let (ctl, fast) = (ends.peer_ctl.expect("ctl"), ends.peer_fast.expect("fast"));
        // No grant, no channel.
        ends.drive_for(Duration::from_millis(200));
        assert!(ends.peer_inp.is_empty());

        // Grant 1's inp: added with no new offer.
        let (port, first) = InpPort::detached(1);
        ends.link.send(ToLink::AddInp { g: 1, port });
        ends.drive_until(Duration::from_secs(5), "inp 1 didn't open", |ends| ends.peer_inp.len() == 1);
        assert!(ends.has_seen(&FromLink::InpAdded { g: 1, added: true }), "{:?}", ends.seen);
        let one = ends.peer_inp[0];
        assert!(one != ctl && one != fast);

        // Only binary on inp reaches the input thread. Text on inp, and input on ctl or fast, are
        // dropped and counted.
        ends.phone_writes(one, true, b"one");
        ends.phone_writes(one, false, b"text on inp");
        ends.phone_writes(fast, true, b"on fast");
        ends.phone_writes(ctl, true, b"binary on ctl");
        ends.drive_until(Duration::from_secs(5), "the three weren't dropped", |ends| {
            ends.counters.data_dropped.load(Ordering::Relaxed) == 3
        });
        ends.drive_for(Duration::from_millis(100));
        assert_eq!(packets(&first), [b"one".to_vec()]);

        // The answers go out on grant 1's inp; one for another grant doesn't.
        assert!(ends.link.sender().inp(2, b"not yours".to_vec()));
        assert!(ends.link.sender().inp(1, b"answer".to_vec()));
        ends.drive_until(Duration::from_secs(5), "no answer on inp 1", |ends| ends.peer_got(one, b"answer"));
        assert!(!ends.peer_got(one, b"not yours"));

        // Closed with the grant.
        assert!(ends.link.sender().close_inp(1));
        ends.drive_until(Duration::from_secs(5), "inp 1 didn't close", |ends| ends.peer_closes.contains(&one));
        ends.phone_writes(one, true, b"after the close");

        // Grant 2's inp is a new channel. Nothing of the old one reaches it, and the old port gets
        // nothing more.
        let (port, second) = InpPort::detached(2);
        ends.link.send(ToLink::AddInp { g: 2, port });
        ends.drive_until(Duration::from_secs(5), "inp 2 didn't open", |ends| ends.peer_inp.len() == 2);
        assert!(ends.has_seen(&FromLink::InpAdded { g: 2, added: true }));
        let two = ends.peer_inp[1];
        assert_ne!(two, one);
        ends.phone_writes(two, true, b"two");
        ends.drive_for(Duration::from_millis(300));
        assert_eq!(packets(&second), [b"two".to_vec()]);
        assert!(packets(&first).is_empty(), "nothing more on the old port");

        // A channel the phone opens is closed and counted, even one it calls "inp", and nothing on
        // it is read.
        let theirs = {
            let mut api = ends.peer.sdp_api();
            let id = api.add_channel("inp".into());
            assert!(api.apply().is_none(), "a second channel needs no offer");
            id
        };
        ends.drive_until(Duration::from_secs(5), "the phone's channel wasn't refused", |ends| {
            ends.has_seen(&FromLink::ChannelRefused(1))
        });
        ends.phone_writes(theirs, true, b"theirs");
        ends.drive_until(Duration::from_secs(5), "the phone's channel wasn't closed", |ends| {
            ends.peer_closes.contains(&theirs)
        });
        ends.drive_for(Duration::from_millis(100));
        assert!(packets(&second).is_empty());
        assert_eq!(ends.counters.channels_refused.load(Ordering::Relaxed), 1);

        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    #[test]
    fn the_phone_closing_inp_tells_the_input_thread() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        let (port, inbox) = InpPort::detached(4);
        ends.link.send(ToLink::AddInp { g: 4, port });
        ends.drive_until(Duration::from_secs(5), "inp didn't open", |ends| ends.peer_inp.len() == 1);
        let id = ends.peer_inp[0];
        ends.peer.direct_api().close_data_channel(id);
        ends.drive_for(Duration::from_millis(300));
        let closed: Vec<u64> = inbox
            .try_iter()
            .filter_map(|message| match message {
                ToInput::Closed { g } => Some(g),
                _ => None,
            })
            .collect();
        assert_eq!(closed, [4]);
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn chaos_loses_reorders_and_repeats_within_its_settings() {
        for refused in [(51, 0, 0), (0, 51, 0), (0, 0, 51)] {
            assert!(Chaos::new(refused.0, refused.1, refused.2).is_none(), "{refused:?}");
        }
        // None of it: each message goes once, at once.
        let mut calm = Chaos::new(0, 0, 0).expect("0 is allowed");
        for i in 0..200u8 {
            assert_eq!(calm.pass(vec![i]), [vec![i]]);
        }
        // All three at 50 percent.
        let mut chaos = Chaos::new(50, 50, 50).expect("50 is allowed");
        let mut out = Vec::new();
        for i in 0..=255u8 {
            out.extend(chaos.pass(vec![i]));
        }
        let firsts: Vec<u8> = out.iter().map(|message| message[0]).collect();
        assert!(out.iter().all(|message| message.len() == 1), "nothing is made up or joined");
        let lost = (0..=255u8).filter(|i| !firsts.contains(i)).count();
        assert!((64..=192).contains(&lost), "lost {lost} of 256");
        assert!(firsts.windows(2).any(|pair| pair[0] == pair[1]), "something came twice");
        assert!(firsts.windows(2).any(|pair| pair[0] > pair[1]), "something came late");
        // Only loss.
        let mut lossy = Chaos::new(10, 0, 0).expect("10 is allowed");
        let kept = (0..1_000u32).filter(|i| !lossy.pass(i.to_le_bytes().to_vec()).is_empty()).count();
        assert!((850..=950).contains(&kept), "kept {kept} of 1000");
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_forced_silence_past_the_limit_ends_the_link() {
        let mut ends = link_two_ends(Duration::from_secs(2));
        let ctl = ends.peer_ctl.expect("the peer has ctl");
        ends.link.send(ToLink::Drop(Duration::from_secs(10)));

        let deadline = Instant::now() + Duration::from_secs(5);
        while !ends.closed() {
            assert!(Instant::now() < deadline, "no Closed within 5 s; the link said {:?}", ends.seen);
            // The peer keeps talking, so only the forced silence can end the link.
            if let Some(mut channel) = ends.peer.channel(ctl) {
                let _ = channel.write(false, b"still here").expect("the peer writes");
            }
            ends.turn();
        }
        ends.assert_closed_last(CloseReason::Silent);
    }

    #[test]
    fn a_picture_reaches_the_other_end() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        let holds_the_idr =
            |ends: &Ends| ends.peer_pictures.iter().any(|picture| picture.windows(IDR.len()).any(|part| part == IDR));
        let sender = ends.link.sender();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stamp = 0;
        while !holds_the_idr(&ends) {
            assert!(Instant::now() < deadline, "no picture at the peer within 5 s; it has {:?}", ends.peer_pictures);
            // Sent again every turn, in case the first is lost while the path warms up.
            assert!(sender.frame(made_up_picture(), stamp, Instant::now()), "the link takes a frame");
            stamp += 1_500;
            ends.turn();
        }
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    #[test]
    fn a_bad_answer_ends_the_link() {
        let (link, _counters, events, _offer) = lone_link(SILENCE_LIMIT);
        link.send(ToLink::Answer("rubbish".into()));
        let seen = events_until_closed(&events, Duration::from_secs(5));
        match seen.as_slice() {
            [FromLink::Closed(CloseReason::Failed(text))] => {
                assert!(text.starts_with("the answer was refused: "), "{text}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_second_answer_is_ignored() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        ends.link.send(ToLink::Answer("rubbish".into()));
        ends.link.send(ToLink::Ctl("still up".into()));
        ends.drive_until(Duration::from_secs(5), "the peer got no ctl text", |ends| ends.peer_got_ctl("still up"));
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    #[test]
    fn a_picture_before_the_link_is_up_is_dropped_without_an_error() {
        let (link, counters, events, _offer) = lone_link(SILENCE_LIMIT);
        assert!(link.sender().frame(made_up_picture(), 0, Instant::now()), "the link takes a frame");
        link.send(ToLink::Close);
        assert_eq!(events_until_closed(&events, Duration::from_secs(5)), vec![FromLink::Closed(CloseReason::Asked)]);
        assert_eq!(counters.frames.load(Ordering::SeqCst), 0);
        assert_eq!(counters.video_bytes.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_datagram_out_of_range_is_dropped_and_reported_once() {
        let (link, _counters, events, _offer) = lone_link(SILENCE_LIMIT);
        // A documentation address; it belongs to no device. Nothing is sent to it: the
        // datagrams only go into the link's inbox, as if the reader had taken them.
        let from: SocketAddr = "192.0.2.7:9".parse().expect("an address");
        for _ in 0..2 {
            link.inject(from, vec![0; 20]);
        }
        link.send(ToLink::Close);
        assert_eq!(
            events_until_closed(&events, Duration::from_secs(5)),
            vec![FromLink::OutOfRange, FromLink::Closed(CloseReason::Asked)]
        );
    }

    #[test]
    fn two_sockets_link_and_answer_from_the_right_one() {
        // Two sockets, both on 127.0.0.1, stand in for two network addresses.
        let (mut options, counters) = options(SILENCE_LIMIT);
        options.addresses = vec![Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST];
        let mut ends = link_ends(options, counters, as_it_is, None);
        let offered = match ends.seen.first() {
            Some(FromLink::Offer(offer)) => candidate_addresses(offer),
            other => panic!("the first event was not the offer: {other:?}"),
        };
        assert_eq!(offered.len(), 2, "{offered:?}");
        assert_ne!(offered[0], offered[1]);
        // The peer checks both paths, and each of the link's sockets answers what came in
        // on it: the peer hears from both, and from no other address.
        ends.drive_until(Duration::from_secs(5), "the peer didn't hear from both sockets", |ends| {
            offered.iter().all(|address| ends.heard_from.contains(address))
        });
        assert!(ends.heard_from.iter().all(|from| offered.contains(from)), "{:?}", ends.heard_from);

        ends.link.send(ToLink::Ctl("both".into()));
        ends.drive_until(Duration::from_secs(5), "the peer didn't get ctl", |ends| ends.peer_got_ctl("both"));
        assert!(!ends.has_seen(&FromLink::OutOfRange));
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(2), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    #[test]
    fn a_link_takes_one_or_two_addresses_the_rule_allows() {
        // Each is refused before any socket is bound. A documentation address; it belongs
        // to no device.
        let refused = [vec![], vec![Ipv4Addr::LOCALHOST; 3], vec![Ipv4Addr::new(192, 0, 2, 7)]];
        for addresses in refused {
            let (mut options, _counters) = options(SILENCE_LIMIT);
            options.addresses = addresses.clone();
            let refusal = spawn(options, |_| {}).err().map(|error| error.kind());
            assert_eq!(refusal, Some(ErrorKind::InvalidInput), "{addresses:?}");
        }
        // The installed helper's rule refuses loopback.
        let (mut options, _counters) = options(SILENCE_LIMIT);
        options.rule = AddressRule::Private;
        assert_eq!(spawn(options, |_| {}).err().map(|error| error.kind()), Some(ErrorKind::InvalidInput));
    }

    #[test]
    fn an_address_that_wont_bind_is_left_out() {
        // Documentation addresses; they belong to no device. Nothing is bound: the stand-in
        // for the bind hands back the address, or fails for the one given.
        let (first, second) = (Ipv4Addr::new(192, 0, 2, 1), Ipv4Addr::new(192, 0, 2, 2));
        let failing_on = |failing: Ipv4Addr| {
            move |address: Ipv4Addr| {
                if address == failing { Err(io::Error::from_raw_os_error(WSAEADDRNOTAVAIL.0)) } else { Ok(address) }
            }
        };
        let both = [first, second];
        assert_eq!(bind_each(&both, failing_on(first)).expect("the second binds"), vec![second]);
        assert_eq!(bind_each(&both, failing_on(second)).expect("the first binds"), vec![first]);
        assert_eq!(bind_each(&both, Ok).expect("both bind"), vec![first, second]);
        // The link fails only when none binds, with the last error.
        let codes = |address: Ipv4Addr| if address == first { WSAEADDRNOTAVAIL.0 } else { WSAENETDOWN.0 };
        let none = bind_each(&both, |address| Err::<Ipv4Addr, _>(io::Error::from_raw_os_error(codes(address))));
        assert_eq!(none.map_err(|error| error.raw_os_error()), Err(Some(WSAENETDOWN.0)));
        let nothing = bind_each(&[], Ok);
        assert_eq!(nothing.map_err(|error| error.kind()), Err(ErrorKind::InvalidInput));
    }

    #[test]
    fn an_answered_link_that_hears_nothing_ends_itself() {
        let (link, counters, events, offer) = lone_link(Duration::from_secs(1));
        // The peer answers but is never driven, so it never sends anything.
        let mut peer = peer_rtc();
        let offer = SdpOffer::from_sdp_string(&offer).expect("the offer reads");
        let answer = peer.sdp_api().accept_offer(offer).expect("the peer answers");
        link.send(ToLink::Answer(answer.to_sdp_string()));
        let seen = events_until_closed(&events, Duration::from_secs(4));
        assert_eq!(seen.last(), Some(&FromLink::Closed(CloseReason::Silent)), "{seen:?}");
        assert!(!seen.iter().any(|event| matches!(event, FromLink::Connected { .. })), "{seen:?}");
        // The log can tell this case, where nothing reached the PC, from the others.
        assert_eq!(counters.addresses.load(Ordering::SeqCst), 1);
        assert_eq!(counters.datagrams_in.load(Ordering::SeqCst), 0);
        assert_eq!(counters.datagrams_heard.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_stranger_on_loopback_doesnt_count_for_silence() {
        let mut ends = link_two_ends(Duration::from_secs(2));
        ends.stranger = Some(stranger());
        // The peer goes quiet: it is no longer driven. Only the stranger talks.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ends.closed() {
            assert!(Instant::now() < deadline, "no Closed within 5 s; the link said {:?}", ends.seen);
            ends.spray();
            thread::sleep(Duration::from_millis(20));
            ends.take_events();
        }
        ends.assert_closed_last(CloseReason::Silent);
        // The peer's datagrams were heard while it talked; the stranger's arrived and weren't.
        let heard = ends.counters.datagrams_heard.load(Ordering::SeqCst);
        let arrived = ends.counters.datagrams_in.load(Ordering::SeqCst);
        assert!(heard > 0, "nothing heard from the peer");
        assert!(arrived > heard, "{arrived} arrived, {heard} heard");
    }

    #[test]
    fn a_strangers_junk_doesnt_end_the_link() {
        // The junk comes from the answer on, so some lands during the DTLS handshake, when
        // a fatal alert in the clear would end it.
        let mut ends = link_two_ends_with(SILENCE_LIMIT, as_it_is, Some(stranger()));
        for _ in 0..5 {
            ends.turn();
        }
        ends.link.send(ToLink::Ctl("still up".into()));
        ends.drive_until(Duration::from_secs(5), "the peer got no ctl text", |ends| ends.peer_got_ctl("still up"));
        assert!(!ends.closed(), "{:?}", ends.seen);
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    #[test]
    fn datagrams_past_the_inbox_limit_are_dropped_and_counted() {
        let (link, counters, events, release) = held_link();
        // The link thread is held, so nothing leaves the inbox. A loopback address, so the
        // datagrams pass the address check once the link takes them; they are junk to str0m.
        let from: SocketAddr = "127.0.0.1:9".parse().expect("an address");
        for _ in 0..INBOX_DATAGRAMS + 88 {
            link.inject(from, vec![0; 20]);
        }
        assert_eq!(counters.datagrams_dropped.load(Ordering::SeqCst), 88);
        release.send(()).expect("the link is held");
        link.send(ToLink::Close);
        let seen = events_until_closed(&events, Duration::from_secs(5));
        assert_eq!(seen.last(), Some(&FromLink::Closed(CloseReason::Asked)), "{seen:?}");
        assert_eq!(counters.datagrams_dropped.load(Ordering::SeqCst), 88);
    }

    #[test]
    fn an_overdue_timeout_goes_before_queued_messages() {
        let (link, _counters, events, release) = held_link();
        // While the thread is held, str0m's first clock tick falls due, and a message waits.
        link.send(ToLink::Answer("rubbish".into()));
        thread::sleep(LONGEST_WAIT * 2);
        release.send(()).expect("the link is held");
        // The tick goes first: ICE reports Checking before the answer ends the link.
        let seen = events_until_closed(&events, Duration::from_secs(5));
        match seen.as_slice() {
            [FromLink::Ice(state), FromLink::Closed(CloseReason::Failed(text))] => {
                assert_eq!(state, "Checking");
                assert!(text.starts_with("the answer was refused: "), "{text}");
            }
            other => panic!("{other:?}"),
        }
    }

    /// Makes the peer's answer say it takes messages of at most 1 KiB.
    fn small_messages_only(answer: String) -> String {
        assert!(answer.contains("a=max-message-size:"), "the peer's answer states its largest message");
        answer
            .split_inclusive('\n')
            .map(|line| if line.starts_with("a=max-message-size:") { "a=max-message-size:1024\r\n" } else { line })
            .collect()
    }

    #[test]
    fn a_refused_channel_write_doesnt_end_the_link() {
        let mut ends = link_two_ends_with(SILENCE_LIMIT, small_messages_only, None);
        // Over the peer's largest message: str0m's write fails.
        ends.link.send(ToLink::Ctl("x".repeat(2_000)));
        // Over what str0m buffers: its write refuses it.
        ends.link.send(ToLink::Ctl("x".repeat(200_000)));
        ends.link.send(ToLink::Ctl("still up".into()));
        ends.drive_until(Duration::from_secs(5), "the peer got no ctl text", |ends| ends.peer_got_ctl("still up"));
        assert!(!ends.closed(), "{:?}", ends.seen);
        assert_eq!(ends.counters.ctl_dropped.load(Ordering::SeqCst), 2);
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    #[test]
    fn dropping_the_handle_closes_the_link() {
        let (link, _counters, events, _offer) = lone_link(SILENCE_LIMIT);
        let sender = link.sender();
        drop(link);
        assert_eq!(events_until_closed(&events, Duration::from_secs(5)), vec![FromLink::Closed(CloseReason::Asked)]);
        // The video thread learns of the end from its next frame.
        assert!(!sender.frame(made_up_picture(), 0, Instant::now()));
        assert!(!sender.fast([0; 8]));
    }

    #[test]
    fn the_counters_count_what_was_written() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        let sender = ends.link.sender();
        for stamp in [0, 1_500, 3_000] {
            assert!(sender.frame(made_up_picture(), stamp, Instant::now()), "the link takes a frame");
        }
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
        let counters = &ends.counters;
        assert_eq!(counters.frames.load(Ordering::SeqCst), 3);
        assert_eq!(counters.video_bytes.load(Ordering::SeqCst), 3 * made_up_picture().len() as u64);
        assert_eq!(counters.datagrams_dropped.load(Ordering::SeqCst), 0);
        assert_eq!(counters.ctl_dropped.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn close_tells_the_peer_at_once() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(1), "the peer heard nothing of the close in 1 s", |ends| ends.peer_closed);
        ends.drive_until(Duration::from_secs(2), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    #[test]
    fn the_peer_closing_ends_the_link_as_hung_up() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        ends.peer.close().expect("the peer closes");
        ends.drive_until(Duration::from_secs(2), "the link didn't end in 2 s", Ends::closed);
        ends.assert_closed_last(CloseReason::HungUp);
    }

    /// The pace counters: (total, longest), in microseconds.
    #[cfg(feature = "dev")]
    fn pace_of(counters: &LinkCounters) -> (u64, u64) {
        (counters.pace_us_total.load(Ordering::SeqCst), counters.pace_us_max.load(Ordering::SeqCst))
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_pace_of_a_written_frame_is_measured() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        assert_eq!(pace_of(&ends.counters), (0, 0), "nothing is timed before a picture");
        let sender = ends.link.sender();

        // A small picture: timed once, so the total and the longest are the same.
        assert!(sender.frame(made_up_picture(), 0, Instant::now()), "the link takes a frame");
        ends.drive_until(Duration::from_secs(5), "the small picture wasn't timed", |ends| {
            pace_of(&ends.counters).0 > 0
        });
        let (small, longest) = pace_of(&ends.counters);
        assert_eq!(small, longest);

        // A large one: str0m's pacer spreads its packets out. About 1.6 Mbit at a little
        // over the start estimate of 15 Mb/s takes some 100 ms.
        let mut large = made_up_picture();
        large.resize(large.len() + 200_000, 0xab);
        assert!(sender.frame(large, 3_000, Instant::now()), "the link takes a frame");
        ends.drive_until(Duration::from_secs(5), "the large picture wasn't timed", |ends| {
            pace_of(&ends.counters).0 > small
        });
        let (total, longest) = pace_of(&ends.counters);
        assert_eq!(total - small, longest, "the large picture is timed once, and took longest");
        // Only a floor: in this test the peer, a debug build reading one datagram a turn,
        // falls behind, str0m's estimate drops while the picture is on its way, and the
        // pace stretches to over half a second. The real figure comes from the phone test.
        assert!(longest >= 10_000, "the large picture left in {longest} µs");

        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(2), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn last_packet_stamp_takes_marked_rtp_on_our_type_only() {
        // An RTP header with the first two bytes given, sequence number 1, time stamp
        // 0x12345678 and source 1, then a made-up payload.
        let packet = |first: u8, second: u8| {
            let mut packet = vec![first, second, 0, 1, 0x12, 0x34, 0x56, 0x78, 0, 0, 0, 1];
            packet.extend_from_slice(&[0xab; 20]);
            packet
        };
        let marked = 0x80 | 96;
        assert_eq!(last_packet_stamp(&packet(0x80, marked), 96), Some(0x1234_5678));
        assert_eq!(last_packet_stamp(&packet(0x90, marked), 96), Some(0x1234_5678), "with header extensions");
        assert_eq!(last_packet_stamp(&packet(0x80, 96), 96), None, "not a picture's last packet");
        assert_eq!(last_packet_stamp(&packet(0x80, 0x80 | 97), 96), None, "a resend");
        assert_eq!(last_packet_stamp(&packet(0x80, 200), 96), None, "an RTCP sender report");
        assert_eq!(last_packet_stamp(&packet(0x00, marked), 96), None, "a connection check");
        assert_eq!(last_packet_stamp(&packet(23, marked), 96), None, "a DTLS record");
        assert_eq!(last_packet_stamp(&packet(0x80, marked)[..11], 96), None, "cut short");
    }

    #[test]
    fn closing_reports_asked_once_and_last() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        let sender = ends.link.sender();
        ends.link.send(ToLink::Close);
        // Whatever comes after the close changes nothing and is never sent.
        ends.link.send(ToLink::Close);
        ends.link.send(ToLink::Ctl("too late".into()));
        let _ = sender.frame(made_up_picture(), 0, Instant::now());
        ends.drive_until(Duration::from_secs(1), "no Closed within 1 s", Ends::closed);
        // The peer goes on for a while: nothing more comes from the link.
        for _ in 0..10 {
            ends.turn();
        }
        ends.assert_closed_last(CloseReason::Asked);
        assert!(!ends.peer_got_ctl("too late"));
        assert_eq!(ends.counters.frames.load(Ordering::SeqCst), 0);
    }

    /// A reader on a socket on 127.0.0.1 whose receiving side is shut: every read fails at
    /// once, with an error the reader has no rule for. (Windows says WSAESHUTDOWN; Rust's
    /// library reads that as an empty datagram from no address, and fails on the address.)
    /// Its datagrams would go to the receiver returned with it.
    fn reader_on_a_shut_socket(stop: &Arc<AtomicBool>) -> (Reader, Receiver<Inbox>) {
        let socket = UdpSocket::bind("127.0.0.1:0").expect("the socket binds");
        let local = socket.local_addr().expect("the socket has an address");
        socket.set_read_timeout(Some(READ_WAIT)).expect("the socket waits");
        let raw = SOCKET(usize::try_from(socket.as_raw_socket()).expect("a socket handle fits a usize"));
        // SAFETY: `raw` is the socket's own handle, and the socket stays open through the call.
        let shut = unsafe { shutdown(raw, SD_RECEIVE) };
        assert_eq!(shut, 0, "the receiving side shuts");
        let error = socket.recv_from(&mut [0u8; READ_BUFFER]).expect_err("a read fails");
        assert_eq!(after_read_error(&error), AfterReadError::PauseFirst, "{error:?}");
        let (inbox, datagrams) = mpsc::channel();
        let mailbox = Mailbox { inbox, waiting: Waiting::default(), counters: Arc::new(LinkCounters::default()) };
        let reader = Reader {
            socket,
            local,
            mailbox,
            stop: Arc::clone(stop),
            #[cfg(feature = "dev")]
            gate: None,
            _hold: None,
        };
        (reader, datagrams)
    }

    #[test]
    fn a_read_error_the_reader_doesnt_know_doesnt_end_it() {
        let stop = Arc::new(AtomicBool::new(false));
        let (reader, _datagrams) = reader_on_a_shut_socket(&stop);
        let running = thread::spawn(move || reader.run());
        // The reader can't tell this error from one that passes, so it keeps reading.
        thread::sleep(Duration::from_millis(300));
        let gave_up = running.is_finished();
        // Set before the check, so the reader ends whatever the check finds.
        stop.store(true, Ordering::SeqCst);
        assert!(!gave_up, "the reader gave up after an error that may pass");
        // It still sees the stop flag in time.
        let deadline = Instant::now() + READ_WAIT;
        while !running.is_finished() {
            assert!(Instant::now() < deadline, "the reader didn't stop within {READ_WAIT:?} of the stop flag");
            thread::sleep(Duration::from_millis(5));
        }
        running.join().expect("the reader ends without a panic");
    }

    #[test]
    fn after_a_read_error_the_reader_reads_again_or_pauses_first() {
        // Nothing came in time, a send went to a closed port, a datagram was too long.
        let read_again = [
            io::Error::from_raw_os_error(WSAEWOULDBLOCK.0),
            io::Error::from_raw_os_error(WSAETIMEDOUT.0),
            io::Error::from(ErrorKind::Interrupted),
            io::Error::from_raw_os_error(WSAECONNRESET.0),
            io::Error::from_raw_os_error(WSAEMSGSIZE.0),
        ];
        for error in read_again {
            assert_eq!(after_read_error(&error), AfterReadError::ReadAgain, "{error:?}");
        }
        // Errors that may pass: a route lost on the way, the adapter down or gone for a
        // moment. And any error with no rule of its own.
        let pause_first = [
            io::Error::from_raw_os_error(WSAENETRESET.0),
            io::Error::from_raw_os_error(WSAENETDOWN.0),
            io::Error::from_raw_os_error(WSAENETUNREACH.0),
            io::Error::from_raw_os_error(WSAEADDRNOTAVAIL.0),
            io::Error::from_raw_os_error(WSAESHUTDOWN.0),
            io::Error::other("anything else"),
        ];
        for error in pause_first {
            assert_eq!(after_read_error(&error), AfterReadError::PauseFirst, "{error:?}");
        }
    }

    // Stage 3, build step 1, Part E: the helper's own name (S5), and the forwarded socket.

    /// A made-up name and password, of the helper's lengths.
    const OUR_NAME: &str = "Hn3kQ8vT0pLx2Wc9";
    const OUR_PASSWORD: &str = "q1W2e3R4t5Y6u7I8o9P0a1S2d3F4g5H6";

    /// The values of the offer's lines that start with `prefix`.
    fn values_of<'a>(sdp: &'a str, prefix: &str) -> Vec<&'a str> {
        sdp.lines().filter_map(|line| line.strip_prefix(prefix)).map(str::trim).collect()
    }

    /// Starts a link with these options and takes its offer and the events up to it.
    fn spawn_taking_offer(options: LinkOptions) -> (LinkHandle, Receiver<FromLink>, String) {
        let (sender, events) = mpsc::channel();
        let link = spawn(options, move |event| {
            let _ = sender.send(event);
        })
        .expect("the link starts");
        match events.recv_timeout(Duration::from_secs(5)) {
            Ok(FromLink::Offer(offer)) => (link, events, offer),
            other => panic!("the first event was not the offer: {other:?}"),
        }
    }

    /// The link name and password the library holds now.
    fn credentials_held(link: &LinkHandle) -> IceCreds {
        let (reply, held) = mpsc::channel();
        link.send(ToLink::AskCredentials(reply));
        held.recv_timeout(Duration::from_secs(5)).expect("the link tells its name")
    }

    #[test]
    fn the_offer_holds_the_helpers_own_name_and_password() {
        let (mut fresh, _counters) = options(SILENCE_LIMIT);
        let credentials = LinkCredentials::fresh().expect("a name and a password");
        let (name, password) = (credentials.ufrag().to_string(), credentials.password().to_string());
        fresh.credentials = credentials;
        let (link, _events, offer) = spawn_taking_offer(fresh);
        let names = values_of(&offer, "a=ice-ufrag:");
        let passwords = values_of(&offer, "a=ice-pwd:");
        assert!(!names.is_empty() && names.iter().all(|value| *value == name), "{offer}");
        assert!(!passwords.is_empty() && passwords.iter().all(|value| *value == password), "{offer}");
        let held = credentials_held(&link);
        assert_eq!((held.ufrag, held.pass), (name, password));

        // And given ones, word for word.
        let (mut options, _counters) = options(SILENCE_LIMIT);
        options.credentials = LinkCredentials::given(OUR_NAME, OUR_PASSWORD);
        let (_link, _events, offer) = spawn_taking_offer(options);
        assert!(values_of(&offer, "a=ice-ufrag:").iter().all(|value| *value == OUR_NAME), "{offer}");
        assert!(values_of(&offer, "a=ice-pwd:").iter().all(|value| *value == OUR_PASSWORD), "{offer}");
    }

    #[test]
    fn each_session_has_a_new_name_and_password() {
        let offers: Vec<String> = (0..2)
            .map(|_| {
                let (options, _counters) = options(SILENCE_LIMIT);
                spawn_taking_offer(options).2
            })
            .collect();
        let name = |offer: &str| values_of(offer, "a=ice-ufrag:")[0].to_string();
        let password = |offer: &str| values_of(offer, "a=ice-pwd:")[0].to_string();
        assert_ne!(name(&offers[0]), name(&offers[1]));
        assert_ne!(password(&offers[0]), password(&offers[1]));
        // A hundred made in a row: never one twice.
        let made: Vec<LinkCredentials> = (0..100).map(|_| LinkCredentials::fresh().expect("made")).collect();
        let names: std::collections::HashSet<&str> = made.iter().map(LinkCredentials::ufrag).collect();
        let passwords: std::collections::HashSet<&str> = made.iter().map(LinkCredentials::password).collect();
        assert_eq!((names.len(), passwords.len()), (100, 100));
    }

    #[test]
    fn the_password_is_32_letters_from_24_random_bytes() {
        let standard = |text: &str| text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/');
        // Standard base64 read back through the URL form: the same letters but two.
        let bytes = |text: &str| crate::base64::decode_url(&text.replace('+', "-").replace('/', "_")).expect("base64");
        for _ in 0..50 {
            let made = LinkCredentials::fresh().expect("made");
            assert_eq!(made.password().len(), 32);
            assert_eq!(made.ufrag().len(), 16);
            assert!(standard(made.password()) && standard(made.ufrag()), "no padding, no other letter");
            assert_eq!(bytes(made.password()).len(), LinkCredentials::PASSWORD_BYTES);
            assert_eq!(bytes(made.ufrag()).len(), LinkCredentials::NAME_BYTES);
        }
        // The design's floor (S5): 24 letters or more from 18 bytes or more.
        assert!(LinkCredentials::PASSWORD_BYTES >= 18);
        // From the system's generator.
        let source = include_str!("rtc.rs");
        let maker = source.split("pub fn fresh()").nth(1).and_then(|rest| rest.split("pub fn given").next()).expect("fresh");
        assert_eq!(maker.matches("crypto::random(").count(), 2, "{maker}");
    }

    /// Reading 21, note 7: at the link's end the name and the password are zeroed in their own
    /// memory, for the credentials and for the forwarded socket's copy alike.
    #[test]
    fn the_link_passwords_text_is_wiped() {
        let made = LinkCredentials::fresh().expect("made");
        let text = made.password().to_string();
        let at = text.as_ptr();
        let bytes = wiped(text);
        assert_eq!(bytes.as_ptr(), at, "the same memory");
        assert_eq!(bytes.len(), 32);
        assert!(bytes.iter().all(|&byte| byte == 0));
        // Both of the link's holders wipe both texts when they go.
        let source = include_str!("rtc.rs");
        let code = &source[..source.find("mod tests {").expect("the tests")];
        for holder in ["impl Drop for LinkCredentials {", "impl Drop for ForwardLink {"] {
            let body = &code[code.find(holder).expect(holder)..];
            let body = &body[..body.find("\n}").expect("its end")];
            assert!(body.contains("drop(wiped(std::mem::take(&mut self.password)));"), "{holder}");
            assert!(body.contains("drop(wiped(std::mem::take(&mut self.ufrag)));"), "{holder}");
        }
        let wiping = &code[code.find("fn wiped(text: String)").expect("wiped")..];
        let wiping = &wiping[..wiping.find("\n}").expect("its end")];
        assert!(wiping.contains("text.into_bytes()") && wiping.contains("crypto::wipe(&mut bytes);"));
    }

    /// A source file's text above its test module.
    fn code_of(text: &str) -> &str {
        text.split("mod tests {").next().unwrap_or(text)
    }

    /// Every source file of the helper, as (path, text).
    fn source_files() -> Vec<(std::path::PathBuf, String)> {
        let mut folders = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut files = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).expect("the source folder reads") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    let text = std::fs::read_to_string(&path).expect("a source file reads");
                    files.push((path, text));
                }
            }
        }
        files
    }

    #[test]
    fn no_source_file_calls_the_librarys_own_maker() {
        // Written in parts, so this test does not find itself.
        let makers = [["IceCreds", "::new"].concat(), ["Rtc", "::new("].concat(), ["ice", "_restart("].concat()];
        let files = source_files();
        assert!(files.len() > 20, "the sources were found");
        for (path, text) in &files {
            for maker in &makers {
                assert!(!text.contains(maker.as_str()), "{} calls {maker}", path.display());
            }
            // Outside the tests, every `Rtc` the helper builds is given its own name and password.
            // One file is let off: proof 1's self-check in the development program makes an offer
            // that is only searched for its fingerprint, never sent, and links nothing.
            let code = code_of(text);
            let built = code.matches(&["Rtc", "::builder()"].concat()).count();
            let named = code.matches(&[".set_local_ice", "_credentials("].concat()).count();
            let self_check = path.ends_with("dev.rs") && code.contains("fn self_check()");
            assert_eq!(built, named + usize::from(self_check), "{}", path.display());
        }
        let rtc = files.iter().find(|(path, _)| path.ends_with("rtc.rs")).expect("rtc.rs");
        assert!(rtc.1.contains(".set_local_ice_credentials(options.credentials.ice_creds())"));
    }

    #[test]
    fn the_name_is_still_ours_after_inp_is_added() {
        let (mut options, counters) = options(SILENCE_LIMIT);
        options.credentials = LinkCredentials::given(OUR_NAME, OUR_PASSWORD);
        let mut ends = link_ends(options, counters, as_it_is, None);
        let held = credentials_held(&ends.link);
        assert_eq!((held.ufrag.as_str(), held.pass.as_str()), (OUR_NAME, OUR_PASSWORD));
        let (port, _inbox) = InpPort::detached(1);
        ends.link.send(ToLink::AddInp { g: 1, port });
        ends.drive_until(Duration::from_secs(5), "inp didn't open", |ends| ends.peer_inp.len() == 1);
        let held = credentials_held(&ends.link);
        assert_eq!((held.ufrag.as_str(), held.pass.as_str()), (OUR_NAME, OUR_PASSWORD));
        // The peer still knows the helper by that name.
        ends.link.send(ToLink::Ctl("still ours".into()));
        ends.drive_until(Duration::from_secs(5), "no ctl text", |ends| ends.peer_got_ctl("still ours"));
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
    }

    /// Options with a forwarded socket on 127.0.0.1, on a port Windows picks, and the outside
    /// address given. 127.0.0.2 stands for an outside address that is not the socket's own: it is
    /// loopback too, and nothing is ever sent to it.
    #[cfg(feature = "dev")]
    fn forward_options(outside: Ipv4Addr) -> (LinkOptions, Arc<LinkCounters>) {
        let (mut options, counters) = options(SILENCE_LIMIT);
        options.forward = Some(Forward {
            bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            outside,
            knock_from: KnockFrom::Loopback,
        });
        (options, counters)
    }

    #[cfg(feature = "dev")]
    const OTHER_LOOPBACK: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

    /// Another socket on a port of 127.0.0.1, held exclusively. Std's own socket first starts
    /// Winsock, as a link's home socket does before its forwarded one.
    #[cfg(feature = "dev")]
    fn a_port_held_elsewhere() -> (UdpSocket, SocketAddrV4) {
        let _winsock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("a socket on loopback");
        let holder = forward::bind_exclusive(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("another socket holds a port");
        let SocketAddr::V4(taken) = holder.local_addr().expect("its address") else { panic!("IPv4") };
        (holder, taken)
    }

    /// The forwarded socket's address and the gate's shared state.
    #[cfg(feature = "dev")]
    fn forwarded_of(link: &LinkHandle) -> (SocketAddr, Arc<Shared>) {
        let (address, shared) = link.forward.as_ref().expect("the forwarded socket is bound");
        (*address, Arc::clone(shared))
    }

    /// A plain peer's answer to the offer. The peer is never driven: it sends nothing.
    fn silent_answer(offer: &str) -> String {
        let mut peer = peer_rtc();
        let offer = SdpOffer::from_sdp_string(offer).expect("the offer reads");
        peer.sdp_api().accept_offer(offer).expect("the peer answers").to_sdp_string()
    }

    /// Waits up to 2 s for `done`.
    fn within_2_s(what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn no_forward_no_second_socket() {
        let (options, counters) = options(SILENCE_LIMIT);
        let (link, events, offer) = spawn_taking_offer(options);
        assert_eq!(candidate_addresses(&offer).len(), 1, "{offer}");
        assert!(!offer.contains("typ srflx"), "{offer}");
        assert!(link.forward.is_none());
        assert_eq!(counters.addresses.load(Ordering::SeqCst), 1);
        link.send(ToLink::Close);
        let seen = events_until_closed(&events, Duration::from_secs(5));
        assert!(!seen.iter().any(|event| matches!(event, FromLink::Forward(_))), "{seen:?}");
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_forwarded_socket_lives_only_as_long_as_its_link() {
        let (options, _counters) = forward_options(Ipv4Addr::LOCALHOST);
        let (link, events, _offer) = spawn_taking_offer(options);
        let (address, _shared) = forwarded_of(&link);
        let SocketAddr::V4(address) = address else { panic!("IPv4") };
        assert!(forward::bind_exclusive(address).is_err(), "the link holds the port");
        link.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
        // The reader lets go of it at most `READ_WAIT` after the end.
        within_2_s("the port was not free after the link", || forward::bind_exclusive(address).is_ok());
    }

    /// Pane check, fault 2: a new link whose forwarded socket is on the port an old link still holds
    /// (its reader lets go up to `READ_WAIT` after the end) waits for that socket to close, and binds
    /// the same port. No other port is tried (S9).
    #[cfg(feature = "dev")]
    #[test]
    fn a_new_forwarded_socket_waits_for_the_old_one_on_its_port() {
        let (options, _counters) = forward_options(Ipv4Addr::LOCALHOST);
        let (old, old_events, _offer) = spawn_taking_offer(options);
        let (address, _shared) = forwarded_of(&old);
        let SocketAddr::V4(address) = address else { panic!("IPv4") };
        // The old link is told to close, and the new one starts at once, as at a new start.
        old.send(ToLink::Close);
        let (mut options, _counters) = forward_options(Ipv4Addr::LOCALHOST);
        options.forward.as_mut().expect("a forward").bind = address;
        let (new, events, _offer) = spawn_taking_offer(options);
        match events.recv_timeout(Duration::from_secs(5)) {
            Ok(FromLink::Forward(Ok(()))) => {}
            other => panic!("the new forwarded socket was not bound: {other:?}"),
        }
        assert_eq!(forwarded_of(&new).0, SocketAddr::V4(address), "the same port");
        events_until_closed(&old_events, Duration::from_secs(5));
        new.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
    }

    /// Pane check, fault 2: the wait is 1 s at most. An old link that still holds the port then: the
    /// bind fails as before, said as Windows' number (the core's `port_taken`), and no other port.
    #[cfg(feature = "dev")]
    #[test]
    fn a_forwarded_port_still_held_after_the_wait_is_port_taken() {
        let (options, _counters) = forward_options(Ipv4Addr::LOCALHOST);
        let (old, old_events, _offer) = spawn_taking_offer(options);
        let (address, _shared) = forwarded_of(&old);
        let SocketAddr::V4(address) = address else { panic!("IPv4") };
        let (mut options, _counters) = forward_options(Ipv4Addr::LOCALHOST);
        options.forward.as_mut().expect("a forward").bind = address;
        let began = Instant::now();
        let (new, events, offer) = spawn_taking_offer(options);
        let waited = began.elapsed();
        assert!(waited >= Duration::from_secs(1) && waited < Duration::from_secs(3), "waited 1 s, not {waited:?}");
        assert!(new.forward.is_none());
        assert_eq!(candidate_addresses(&offer), [new.local], "{offer}");
        match events.recv_timeout(Duration::from_secs(5)) {
            Ok(FromLink::Forward(Err(err))) => assert!([10048, 10013].contains(&err), "{err}"),
            other => panic!("not the forward's news: {other:?}"),
        }
        new.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
        old.send(ToLink::Close);
        events_until_closed(&old_events, Duration::from_secs(5));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn on_the_forwarded_socket_a_stun_dtls_rtp_or_rtcp_packet_from_an_unknocked_sender_reaches_only_the_gate() {
        let (options, counters) = forward_options(Ipv4Addr::LOCALHOST);
        let (link, _events, offer) = spawn_taking_offer(options);
        let (address, shared) = forwarded_of(&link);
        let stranger = stranger();
        // Before the answer: each is read only as far as the stage.
        for datagram in junk() {
            stranger.send_to(&datagram, address).expect("sent over loopback");
        }
        within_2_s("the gate saw no early packets", || shared.counts().early == 5);
        link.send(ToLink::Answer(silent_answer(&offer)));
        within_2_s("the gate did not open", || shared.stage() == crate::link::gate::Stage::Open);
        // After it: the gate reads each and drops it.
        for datagram in junk() {
            stranger.send_to(&datagram, address).expect("sent over loopback");
        }
        within_2_s("the gate saw no wrong packets", || shared.counts().wrong == 5);
        thread::sleep(Duration::from_millis(100));
        // None of them reached the link thread, let alone the library.
        assert_eq!(counters.datagrams_in.load(Ordering::SeqCst), 0);
        assert_eq!(counters.datagrams_heard.load(Ordering::SeqCst), 0);
        assert_eq!(shared.counts().right, 0);
        assert_eq!(shared.knocked(), [None, None]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_home_sender_on_the_forwarded_socket_never_reaches_the_library() {
        // The peer links at home, and is never told of the forwarded socket.
        let (options, counters) = forward_options(Ipv4Addr::LOCALHOST);
        let mut ends = link_ends_seeing(options, counters, as_it_is, None, PeerSees::HomeOnly, Duration::ZERO);
        let (forwarded, shared) = forwarded_of(&ends.link);
        let home = ends.link.local;
        let peer = ends.local;
        // The peer is not driven from here, so it sends nothing of its own.
        thread::sleep(Duration::from_millis(200));
        let heard = ends.counters.datagrams_heard.load(Ordering::SeqCst);
        // The linked peer's own address, which the library takes anything from, on each door.
        let report = junk().pop().expect("an RTCP-like packet");
        ends.link.inject_at(forwarded, peer, report.clone());
        ends.link.inject_at(home, peer, report);
        within_2_s("the home socket's copy was not heard", || {
            ends.counters.datagrams_heard.load(Ordering::SeqCst) > heard
        });
        thread::sleep(Duration::from_millis(200));
        assert_eq!(ends.counters.datagrams_heard.load(Ordering::SeqCst), heard + 1, "only the home door's copy");
        assert!(!shared.is_knocked(peer));
        ends.link.send(ToLink::Ctl("still up".into()));
        ends.drive_until(Duration::from_secs(5), "no ctl text", |ends| ends.peer_got_ctl("still up"));
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_forwarded_reader_queues_nothing_before_a_right_knock() {
        // The peer knows only the forwarded socket, and checks for 1.5 s before the link has the
        // answer: Chrome's own early second.
        let (options, counters) = forward_options(Ipv4Addr::LOCALHOST);
        let hold = Duration::from_millis(1_500);
        let mut ends = link_ends_seeing(options, counters, as_it_is, None, PeerSees::ForwardOnly, hold);
        let (_forwarded, shared) = forwarded_of(&ends.link);
        assert_eq!(ends.in_before_answer, Some(0), "nothing was queued before the answer");
        let counts = shared.counts();
        assert!(counts.early > 0, "{counts:?}");
        assert!(counts.right >= 1, "{counts:?}");
        assert!(ends.counters.datagrams_in.load(Ordering::SeqCst) > 0);
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_gate_answers_nothing() {
        let (options, _counters) = forward_options(Ipv4Addr::LOCALHOST);
        let (link, _events, offer) = spawn_taking_offer(options);
        let (address, shared) = forwarded_of(&link);
        let stranger = stranger();
        stranger.set_read_timeout(Some(Duration::from_secs(1))).expect("the stranger waits");
        for datagram in junk() {
            stranger.send_to(&datagram, address).expect("sent over loopback");
        }
        link.send(ToLink::Answer(silent_answer(&offer)));
        within_2_s("the gate did not open", || shared.stage() == crate::link::gate::Stage::Open);
        for datagram in junk() {
            stranger.send_to(&datagram, address).expect("sent over loopback");
        }
        let mut buffer = [0u8; READ_BUFFER];
        match stranger.recv_from(&mut buffer) {
            Err(error) => assert!(matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut), "{error:?}"),
            Ok((size, from)) => panic!("the stranger heard {size} bytes from {from}"),
        }
        assert_eq!(shared.counts().wrong + shared.counts().early, 10);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_failed_bind_offers_home_only_and_says_port_taken() {
        let (_holder, taken) = a_port_held_elsewhere();
        let (mut options, _counters) = forward_options(Ipv4Addr::LOCALHOST);
        options.forward.as_mut().expect("a forward").bind = taken;
        let (link, events, offer) = spawn_taking_offer(options);
        assert!(link.forward.is_none());
        let offered = candidate_addresses(&offer);
        assert_eq!(offered, [link.local], "{offer}");
        match events.recv_timeout(Duration::from_secs(5)) {
            // WSAEADDRINUSE or WSAEACCES, as Windows says it.
            Ok(FromLink::Forward(Err(err))) => assert!([10048, 10013].contains(&err), "{err}"),
            other => panic!("not the forward's news: {other:?}"),
        }
        link.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn no_other_port_is_tried() {
        let (holder, taken) = a_port_held_elsewhere();
        let (mut options, _counters) = forward_options(OTHER_LOOPBACK);
        options.forward.as_mut().expect("a forward").bind = taken;
        let (link, events, offer) = spawn_taking_offer(options);
        // The offer names the home socket and nothing else: no outside line, no other port.
        assert_eq!(candidate_addresses(&offer), [link.local], "{offer}");
        assert!(!offer.contains("typ srflx"), "{offer}");
        link.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
        // The port is still the other socket's.
        assert!(forward::bind_exclusive(taken).is_err());
        drop(holder);
        // The bind is asked once, for the one port, in one place.
        assert_eq!(code_of(include_str!("rtc.rs")).matches("forward::bind_exclusive(").count(), 1);
        assert_eq!(code_of(include_str!("forward.rs")).matches("bind(handle").count(), 1);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_forward_off_loopback_is_refused_before_windows_is_asked() {
        for address in [OTHER_LOOPBACK, Ipv4Addr::UNSPECIFIED] {
            let (mut options, _counters) = forward_options(Ipv4Addr::LOCALHOST);
            options.forward.as_mut().expect("a forward").bind = SocketAddrV4::new(address, 0);
            let refusal = spawn(options, |_| {}).err().map(|error| error.kind());
            assert_eq!(refusal, Some(ErrorKind::InvalidInput), "{address}");
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_offer_names_the_outside_address_and_never_the_forwarded_sockets_own() {
        let (options, _counters) = forward_options(OTHER_LOOPBACK);
        let (link, events, offer) = spawn_taking_offer(options);
        let (forwarded, _shared) = forwarded_of(&link);
        let offered = candidate_addresses(&offer);
        let outside = SocketAddr::new(IpAddr::V4(OTHER_LOOPBACK), forwarded.port());
        assert!(offered.contains(&outside), "{offer}");
        assert!(!offered.contains(&forwarded), "{offer}");
        assert!(!offer.contains(&format!("raddr {} rport {}", forwarded.ip(), forwarded.port())), "{offer}");
        assert_eq!(events.recv_timeout(Duration::from_secs(5)), Ok(FromLink::Forward(Ok(()))));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn on_loopback_the_one_line_stays() {
        let (options, _counters) = forward_options(Ipv4Addr::LOCALHOST);
        let (link, _events, offer) = spawn_taking_offer(options);
        let (forwarded, _shared) = forwarded_of(&link);
        let offered = candidate_addresses(&offer);
        assert_eq!(offered.iter().filter(|address| **address == forwarded).count(), 1, "{offer}");
        assert_eq!(offered.len(), 2, "the home line and the one forwarded line: {offer}");
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_home_sockets_lines_are_untouched() {
        let (mut forwarding, counters) = forward_options(OTHER_LOOPBACK);
        forwarding.addresses = vec![Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST];
        let (link, _events, offer) = spawn_taking_offer(forwarding);
        let (forwarded, _shared) = forwarded_of(&link);
        let home: Vec<&str> = offer
            .lines()
            .filter(|line| candidate_address_of(line).is_some_and(|address| address.port() != forwarded.port()))
            .collect();
        assert_eq!(home.len(), 2, "{offer}");
        assert!(home.iter().all(|line| line.contains(" 127.0.0.1 ") && line.contains(" typ host")), "{home:?}");
        assert_eq!(counters.addresses.load(Ordering::SeqCst), 2, "the home addresses");
        // The same two lines as a link with no forward writes them: only the ports differ.
        let (mut plain, _counters) = options(SILENCE_LIMIT);
        plain.addresses = vec![Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST];
        let (_plain_link, _events, plain_offer) = spawn_taking_offer(plain);
        // All but the foundation, the port and the link name, which each link has its own.
        let shape = |line: &str| {
            let fields: Vec<&str> = line.split(' ').take_while(|field| *field != "ufrag").collect();
            [&fields[1..5], &fields[6..]].concat().join(" ")
        };
        let plain_home: Vec<String> = plain_offer.lines().filter(|line| line.starts_with("a=candidate:")).map(shape).collect();
        assert_eq!(home.iter().map(|line| shape(line)).collect::<Vec<_>>(), plain_home);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_knock_on_the_forwarded_socket_finds_its_host_address_in_the_library() {
        // The offer names the outside address alone; the peer's checks come to the socket's own
        // address, as through a router. The library takes them only because the socket's own
        // address is one of its host addresses, though the offer does not name it.
        let (options, counters) = forward_options(OTHER_LOOPBACK);
        let mut ends = link_ends_seeing(options, counters, as_it_is, None, PeerSees::ForwardOnly, Duration::ZERO);
        let (forwarded, shared) = forwarded_of(&ends.link);
        let Some(FromLink::Offer(offer)) = ends.seen.first() else { panic!("no offer: {:?}", ends.seen) };
        assert!(!candidate_addresses(offer).contains(&forwarded), "{offer}");
        assert!(shared.counts().right >= 1);
        assert_eq!(ends.heard_from, [forwarded]);
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
    }

    /// A peer's answer as text, and the peer's own half of the name.
    fn a_real_answer() -> (String, String) {
        let (options, _counters) = options(SILENCE_LIMIT);
        let (_link, _events, offer) = spawn_taking_offer(options);
        let mut peer = peer_rtc();
        let offer = SdpOffer::from_sdp_string(&offer).expect("the offer reads");
        let answer = peer.sdp_api().accept_offer(offer).expect("the peer answers").to_sdp_string();
        (answer, peer.direct_api().local_ice_credentials().ufrag)
    }

    /// The answer with its ICE name and password lines taken out.
    fn without_ice_lines(answer: &str) -> String {
        answer
            .split_inclusive('\n')
            .filter(|line| !line.starts_with("a=ice-ufrag:") && !line.starts_with("a=ice-pwd:"))
            .collect()
    }

    /// The answer with session lines put in before its first media line.
    fn with_session_lines(answer: &str, lines: &str) -> String {
        let at = answer.find("\r\nm=").expect("a media line") + 2;
        format!("{}{lines}{}", &answer[..at], &answer[at..])
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_phones_half_is_read_from_the_parsed_answer() {
        let (answer, theirs) = a_real_answer();
        let parsed = SdpAnswer::from_sdp_string(&answer).expect("the answer reads");
        assert_eq!(phones_half(&parsed), Some(theirs.clone()));
        // Only at the session's level: read there.
        let session_only = with_session_lines(&without_ice_lines(&answer), "a=ice-ufrag:Zz9y\r\na=ice-pwd:a-made-up-password-of-24\r\n");
        let parsed = SdpAnswer::from_sdp_string(&session_only).expect("the answer reads");
        assert_eq!(phones_half(&parsed).as_deref(), Some("Zz9y"));
        // Two places with two different halves: none.
        let two = with_session_lines(&answer, "a=ice-ufrag:Zz9y\r\na=ice-pwd:a-made-up-password-of-24\r\n");
        let parsed = SdpAnswer::from_sdp_string(&two).expect("the answer reads");
        assert_eq!(phones_half(&parsed), None);
        // The same half in both: read.
        let same = with_session_lines(&answer, &format!("a=ice-ufrag:{theirs}\r\na=ice-pwd:a-made-up-password-of-24\r\n"));
        let parsed = SdpAnswer::from_sdp_string(&same).expect("the answer reads");
        assert_eq!(phones_half(&parsed), Some(theirs));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn an_answer_with_no_name_opens_no_gate() {
        let (answer, _theirs) = a_real_answer();
        let parsed = SdpAnswer::from_sdp_string(&without_ice_lines(&answer)).expect("the answer reads");
        assert_eq!(phones_half(&parsed), None);
        // A link with a forward given such an answer: the gate stays as it was before the answer.
        let (options, _counters) = forward_options(Ipv4Addr::LOCALHOST);
        let (link, events, offer) = spawn_taking_offer(options);
        let (_forwarded, shared) = forwarded_of(&link);
        link.send(ToLink::Answer(without_ice_lines(&silent_answer(&offer))));
        thread::sleep(Duration::from_millis(500));
        assert_eq!(shared.stage(), crate::link::gate::Stage::BeforeAnswer);
        link.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
        assert_eq!(shared.stage(), crate::link::gate::Stage::BeforeAnswer);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_right_knock_on_loopback_links_through_the_forwarded_socket() {
        let (options, counters) = forward_options(Ipv4Addr::LOCALHOST);
        let mut ends = link_ends_seeing(options, counters, as_it_is, None, PeerSees::ForwardOnly, Duration::ZERO);
        let (forwarded, shared) = forwarded_of(&ends.link);
        assert!(ends.has_seen(&FromLink::Forward(Ok(()))), "{:?}", ends.seen);
        assert!(ends.has_seen(&FromLink::Knock { n: 1 }), "{:?}", ends.seen);
        assert!(shared.is_knocked(ends.local));
        ends.link.send(ToLink::Ctl("through the forwarded socket".into()));
        ends.drive_until(Duration::from_secs(5), "no ctl text", |ends| ends.peer_got_ctl("through the forwarded socket"));
        // The peer heard only from the forwarded socket.
        assert_eq!(ends.heard_from, [forwarded]);
        let knocks = ends.seen.iter().filter(|event| matches!(event, FromLink::Knock { .. })).count();
        assert!((1..=usize::from(KNOCK_NEWS_MOST)).contains(&knocks), "{knocks}");
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    /// CRC-32 as the check sum uses it, bit by bit, for the tests' own knocks.
    #[cfg(feature = "dev")]
    fn crc32(bytes: &[u8]) -> u32 {
        let mut sum = u32::MAX;
        for byte in bytes {
            sum ^= u32::from(*byte);
            for _ in 0..8 {
                sum = if sum & 1 == 1 { (sum >> 1) ^ 0xedb8_8320 } else { sum >> 1 };
            }
        }
        !sum
    }

    /// Puts an attribute on a message, padded to 4 bytes, and sets the header's length to the end.
    #[cfg(feature = "dev")]
    fn put_attribute(message: &mut Vec<u8>, kind: u16, value: &[u8]) {
        message.extend_from_slice(&kind.to_be_bytes());
        message.extend_from_slice(&(value.len() as u16).to_be_bytes());
        message.extend_from_slice(value);
        message.resize(message.len().div_ceil(4) * 4, 0);
        let body = (message.len() - 20) as u16;
        message[2..4].copy_from_slice(&body.to_be_bytes());
    }

    /// A right knock, made in the test by RFC 8489: a binding request from the phone, named
    /// `OUR_NAME:theirs`, signed with `OUR_PASSWORD` and closed by its check sum. `number` makes its
    /// transaction number, so that each is new to the ring.
    #[cfg(feature = "dev")]
    fn knock(theirs: &str, number: u8) -> Vec<u8> {
        let mut message = vec![0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xa4, 0x42];
        message.extend_from_slice(&[number; 12]);
        put_attribute(&mut message, 0x0006, format!("{OUR_NAME}:{theirs}").as_bytes());
        // The signature covers the message with a length that counts the signature itself.
        let signed = (message.len() - 20 + 24) as u16;
        message[2..4].copy_from_slice(&signed.to_be_bytes());
        let signature = crypto::hmac_sha1(OUR_PASSWORD.as_bytes(), &message).expect("the hash");
        put_attribute(&mut message, 0x0008, &signature);
        let summed = (message.len() - 20 + 8) as u16;
        message[2..4].copy_from_slice(&summed.to_be_bytes());
        let sum = crc32(&message) ^ 0x5354_554e;
        put_attribute(&mut message, 0x8028, &sum.to_be_bytes());
        message
    }

    /// Options with a forwarded socket, as `forward_options`, and the made-up name and password.
    #[cfg(feature = "dev")]
    fn knockable_options() -> (LinkOptions, Arc<LinkCounters>) {
        let (mut options, counters) = forward_options(Ipv4Addr::LOCALHOST);
        options.credentials = LinkCredentials::given(OUR_NAME, OUR_PASSWORD);
        (options, counters)
    }

    /// A plain peer's answer to the offer, naming the phone's address if one is given, and the
    /// peer's own half of the name. The peer is never driven: it sends nothing.
    #[cfg(feature = "dev")]
    fn answer_naming(offer: &str, phone: Option<SocketAddr>) -> (String, String) {
        let mut peer = peer_rtc();
        if let Some(phone) = phone {
            peer.add_local_candidate(Candidate::host(phone, "udp").expect("a host candidate"))
                .expect("the peer takes its candidate");
        }
        let offer = SdpOffer::from_sdp_string(offer).expect("the offer reads");
        let answer = peer.sdp_api().accept_offer(offer).expect("the peer answers").to_sdp_string();
        (answer, peer.direct_api().local_ice_credentials().ufrag)
    }

    /// A link with a forward, its gate open to the made-up name: its handle, events, forwarded
    /// socket, gate and the phone's half of the name.
    #[cfg(feature = "dev")]
    fn an_open_gate() -> (LinkHandle, Receiver<FromLink>, SocketAddr, Arc<Shared>, String) {
        let (options, _counters) = knockable_options();
        let (link, events, offer) = spawn_taking_offer(options);
        let (forwarded, shared) = forwarded_of(&link);
        let (answer, theirs) = answer_naming(&offer, None);
        link.send(ToLink::Answer(answer));
        within_2_s("the gate did not open", || shared.stage() == crate::link::gate::Stage::Open);
        (link, events, forwarded, shared, theirs)
    }

    /// The paths the link told, in order.
    fn paths_told(seen: &[FromLink]) -> Vec<Door> {
        seen.iter()
            .filter_map(|event| match event {
                FromLink::Path(door) => Some(*door),
                _ => None,
            })
            .collect()
    }

    /// The `knocks` line's numbers the link told.
    #[cfg(feature = "dev")]
    fn knocks_told(seen: &[FromLink]) -> Vec<KnockCounts> {
        seen.iter()
            .filter_map(|event| match event {
                FromLink::Knocks(counts) => Some(*counts),
                _ => None,
            })
            .collect()
    }

    /// An away link: the peer knows only the forwarded socket, and has knocked and linked.
    #[cfg(feature = "dev")]
    fn an_away_link() -> Ends {
        let (options, counters) = knockable_options();
        link_ends_seeing(options, counters, as_it_is, None, PeerSees::ForwardOnly, Duration::ZERO)
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_path_is_the_door_of_the_first_packet_that_is_no_link_check() {
        // At home with no forward, at home beside a forward, and away: told once each, before the
        // link says it is up.
        let (plain, counters) = options(SILENCE_LIMIT);
        let home = link_ends(plain, counters, as_it_is, None);
        let (forwarding, counters) = forward_options(Ipv4Addr::LOCALHOST);
        let beside = link_ends_seeing(forwarding, counters, as_it_is, None, PeerSees::HomeOnly, Duration::ZERO);
        let away = an_away_link();
        for (ends, door) in [(&home, Door::Home), (&beside, Door::Home), (&away, Door::Forwarded)] {
            assert_eq!(paths_told(&ends.seen), [door], "{:?}", ends.seen);
            let told = ends.seen.iter().position(|event| matches!(event, FromLink::Path(_)));
            let up = ends.seen.iter().position(|event| matches!(event, FromLink::Connected { .. }));
            assert!(told.is_some() && told < up, "{:?}", ends.seen);
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn link_checks_and_the_encrypted_channel_go_out_before_the_code() {
        // Linked away with no code: the link checks and the handshake went by the forwarded socket.
        let mut ends = an_away_link();
        let (forwarded, _shared) = forwarded_of(&ends.link);
        assert!(ends.peer_connected);
        assert_eq!(ends.heard_from, [forwarded]);
        // The encrypted channel both ways.
        ends.link.send(ToLink::Ctl("before the code".into()));
        ends.drive_until(Duration::from_secs(5), "no ctl text", |ends| ends.peer_got_ctl("before the code"));
        let ctl = ends.peer_ctl.expect("the peer's ctl");
        ends.phone_writes(ctl, false, br#"{"y":"pause"}"#);
        ends.drive_until(Duration::from_secs(5), "the link heard no ctl text", |ends| {
            ends.seen.iter().any(|event| matches!(event, FromLink::Ctl(_)))
        });
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_picture_packet_to_a_knocked_address_before_the_code_is_held() {
        let mut ends = an_away_link();
        let holds_the_idr =
            |ends: &Ends| ends.peer_pictures.iter().any(|picture| picture.windows(IDR.len()).any(|part| part == IDR));
        let sender = ends.link.sender();
        let mut stamp = 0;
        // A second of pictures: the link takes them, and none reaches the phone.
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            assert!(sender.frame(made_up_picture(), stamp, Instant::now()));
            stamp += 1_500;
            ends.turn();
        }
        assert!(ends.counters.frames.load(Ordering::SeqCst) > 0, "the link took no picture");
        assert!(ends.peer_pictures.is_empty(), "{:?}", ends.peer_pictures);
        // The code: the picture goes.
        ends.link.send(ToLink::CodeOk);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !holds_the_idr(&ends) {
            assert!(Instant::now() < deadline, "no picture after the code");
            assert!(sender.frame(made_up_picture(), stamp, Instant::now()));
            stamp += 1_500;
            ends.turn();
        }
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        let knocks = knocks_told(&ends.seen);
        assert!(knocks.len() == 1 && knocks[0].held > 0 && knocks[0].right >= 1, "{knocks:?}");
        // The forwarded socket closed with the link, then the counts, then `Closed`.
        let at = ends.seen.len();
        assert_eq!(ends.seen[at - 3], FromLink::ForwardClosed(ForwardEnd::End), "{:?}", ends.seen);
        assert!(matches!(ends.seen[at - 2], FromLink::Knocks(_)), "{:?}", ends.seen);
        ends.assert_closed_last(CloseReason::Asked);
    }

    // ---- Stage 3, build step 2, Part H: the cap and the bytes at the sockets (readings 16, 17) ----

    /// A made-up picture of about `size` bytes: the key frame's NAL unit made longer.
    fn big_picture(size: usize) -> Vec<u8> {
        let mut picture = made_up_picture();
        picture.resize(size, 0x5a);
        picture
    }

    /// The bytes the link sent from its sockets while `ends` took pictures of `size` bytes at
    /// about 60 a second for `length`.
    fn sent_while_streaming(ends: &mut Ends, size: usize, length: Duration, stamp: &mut u64) -> u64 {
        let sender = ends.link.sender();
        let before = ends.counters.bytes_out.load(Ordering::SeqCst);
        let until = Instant::now() + length;
        let mut next = Instant::now();
        while Instant::now() < until {
            if Instant::now() >= next {
                assert!(sender.frame(big_picture(size), *stamp, Instant::now()));
                *stamp += 1_500;
                next += Duration::from_micros(16_667);
            }
            ends.turn();
        }
        ends.counters.bytes_out.load(Ordering::SeqCst) - before
    }

    /// Reading 17: the link counts every byte at its sockets, both ways: the handshake, the link
    /// checks and the channel too, not only the pictures.
    #[test]
    fn the_link_counts_the_bytes_at_its_sockets_both_ways() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        let (got, sent) = (ends.counters.bytes_in.load(Ordering::SeqCst), ends.counters.bytes_out.load(Ordering::SeqCst));
        // Linked: the handshake went both ways, and no datagram is empty.
        assert!(got >= ends.counters.datagrams_in.load(Ordering::SeqCst) && got > 1_000, "{got}");
        assert!(sent > 1_000, "{sent}");
        // A text on the channel is more bytes out.
        ends.link.send(ToLink::Ctl("x".repeat(600)));
        ends.drive_until(Duration::from_secs(5), "no ctl text", |ends| ends.peer_got_ctl(&"x".repeat(600)));
        assert!(ends.counters.bytes_out.load(Ordering::SeqCst) >= sent + 600);
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
    }

    /// Reading 16: away after the code, Saver keeps the link to 2 Mb/s, 250,000 bytes a second,
    /// whatever the pictures want; Normal to 6. The pictures still reach the phone.
    #[cfg(feature = "dev")]
    #[test]
    fn the_link_keeps_to_the_mode_s_cap() {
        let mut ends = an_away_link();
        ends.link.send(ToLink::CodeOk);
        ends.link.send(ToLink::Mode(AwayMode::Saver));
        let mut stamp = 0;
        // About 25 Mb/s of pictures for 2 s: in 2 s the link may start 3 of its seconds.
        let sent = sent_while_streaming(&mut ends, 50_000, Duration::from_secs(2), &mut stamp);
        assert!(sent > 100_000 && sent <= 3 * 250_000, "{sent} bytes in 2 s");
        assert!(!ends.peer_pictures.is_empty(), "no picture reached the phone");
        // Normal: 750,000 bytes a second.
        ends.link.send(ToLink::Mode(AwayMode::Normal));
        let sent = sent_while_streaming(&mut ends, 50_000, Duration::from_secs(2), &mut stamp);
        assert!(sent > 3 * 250_000 && sent <= 3 * 750_000, "{sent} bytes in 2 s");
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        ends.assert_closed_last(CloseReason::Asked);
    }

    /// Reading 16: a home link has no cap, and the same pictures go out at more than Saver's.
    #[test]
    fn a_home_link_has_no_cap() {
        let mut ends = link_two_ends(SILENCE_LIMIT);
        let mut stamp = 0;
        let sent = sent_while_streaming(&mut ends, 50_000, Duration::from_secs(2), &mut stamp);
        assert!(sent > 3 * 250_000, "{sent} bytes in 2 s");
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn nothing_is_sent_to_an_outside_address_that_did_not_knock() {
        // The answer names the phone's address, and the phone never sends: it never knocks.
        let (options, _counters) = knockable_options();
        let (link, events, offer) = spawn_taking_offer(options);
        let (forwarded, shared) = forwarded_of(&link);
        let phone = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("the phone's socket");
        phone.set_read_timeout(Some(Duration::from_millis(100))).expect("the phone waits");
        let (answer, _theirs) = answer_naming(&offer, Some(phone.local_addr().expect("its address")));
        link.send(ToLink::Answer(answer));
        // For 2 s the phone hears the home socket's link checks, and nothing from the forwarded one.
        let mut heard = Vec::new();
        let mut buffer = [0u8; READ_BUFFER];
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if let Ok((_, from)) = phone.recv_from(&mut buffer)
                && !heard.contains(&from)
            {
                heard.push(from);
            }
        }
        assert!(heard.contains(&link.local), "the home socket's checks: {heard:?}");
        assert!(!heard.contains(&forwarded), "{heard:?}");
        assert_eq!(shared.knocked(), [None, None]);
        link.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn two_knocked_addresses_at_most() {
        let (link, events, forwarded, shared, theirs) = an_open_gate();
        let knockers = [stranger(), stranger(), stranger()];
        for (number, knocker) in (1u8..).zip(&knockers) {
            knocker.send_to(&knock(&theirs, number), forwarded).expect("sent over loopback");
        }
        within_2_s("two were not knocked and one refused", || {
            let counts = shared.counts();
            counts.right == 2 && counts.wrong == 1
        });
        let address = |knocker: &UdpSocket| knocker.local_addr().expect("its address");
        let listed = knockers.iter().filter(|knocker| shared.is_knocked(address(knocker))).count();
        assert_eq!(listed, 2);
        // The one left out knocks right again and again: never a third place.
        let left_out = knockers.iter().find(|knocker| !shared.is_knocked(address(knocker))).expect("one left out");
        for number in 10..20 {
            left_out.send_to(&knock(&theirs, number), forwarded).expect("sent over loopback");
        }
        within_2_s("the knocks were not all read", || shared.counts().wrong == 11);
        assert!(!shared.is_knocked(address(left_out)));
        assert_eq!(shared.knocked().iter().flatten().count(), 2);
        link.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn an_address_that_does_not_finish_in_5_s_is_taken_off_and_may_knock_again() {
        let (link, events, forwarded, shared, theirs) = an_open_gate();
        let knocker = stranger();
        let address = knocker.local_addr().expect("its address");
        knocker.send_to(&knock(&theirs, 1), forwarded).expect("sent over loopback");
        within_2_s("the knock was not taken", || shared.is_knocked(address));
        let knocked = Instant::now();
        // It never finishes a handshake. Kept for 5 s, then taken off, with no packet to make it so.
        while knocked.elapsed() < Duration::from_millis(4_500) {
            assert!(shared.is_knocked(address), "taken off after {:?}", knocked.elapsed());
            thread::sleep(Duration::from_millis(50));
        }
        let deadline = knocked + Duration::from_secs(7);
        while shared.is_knocked(address) {
            assert!(Instant::now() < deadline, "still knocked after 7 s");
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(shared.knocked(), [None, None]);
        // It may knock again.
        knocker.send_to(&knock(&theirs, 2), forwarded).expect("sent over loopback");
        within_2_s("the second knock was not taken", || shared.is_knocked(address));
        assert_eq!(shared.counts().right, 2);
        link.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_gate_shuts_when_the_link_is_up() {
        let mut ends = an_away_link();
        let (forwarded, shared) = forwarded_of(&ends.link);
        assert_eq!(shared.stage(), crate::link::gate::Stage::Shut);
        // A right knock from a stranger, with the name and the password: not read at all.
        let theirs = ends.peer.direct_api().local_ice_credentials().ufrag;
        let before = shared.counts();
        let stranger = stranger();
        stranger.send_to(&knock(&theirs, 200), forwarded).expect("sent over loopback");
        ends.drive_for(Duration::from_millis(300));
        assert_eq!(shared.counts(), before);
        assert!(!shared.is_knocked(stranger.local_addr().expect("its address")));
        // The link goes on.
        ends.link.send(ToLink::Ctl("still up".into()));
        ends.drive_until(Duration::from_secs(5), "no ctl text", |ends| ends.peer_got_ctl("still up"));
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn it_opens_again_only_after_5_s_of_silence_on_that_path() {
        use crate::link::gate::Stage;
        let mut ends = an_away_link();
        let (_forwarded, shared) = forwarded_of(&ends.link);
        // The phone speaks last now, then goes quiet: it is no longer driven.
        let ctl = ends.peer_ctl.expect("the peer's ctl");
        ends.phone_writes(ctl, false, br#"{"y":"pause"}"#);
        ends.drive_until(Duration::from_secs(5), "the link heard no ctl text", |ends| {
            ends.seen.iter().any(|event| matches!(event, FromLink::Ctl(_)))
        });
        let quiet = Instant::now();
        while quiet.elapsed() < Duration::from_millis(4_500) {
            assert_eq!(shared.stage(), Stage::Shut, "after {:?}", quiet.elapsed());
            thread::sleep(Duration::from_millis(50));
        }
        let deadline = quiet + Duration::from_secs(7);
        while shared.stage() != Stage::Open {
            assert!(Instant::now() < deadline, "still shut after 7 s of silence");
            thread::sleep(Duration::from_millis(20));
        }
        // The path is heard again: shut again.
        ends.drive_until(Duration::from_secs(10), "not shut again", |_| shared.stage() == Stage::Shut);
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_session_that_links_by_the_home_socket_closes_the_forwarded_one_at_once() {
        let (options, counters) = forward_options(Ipv4Addr::LOCALHOST);
        let mut ends = link_ends_seeing(options, counters, as_it_is, None, PeerSees::HomeOnly, Duration::ZERO);
        let (forwarded, shared) = forwarded_of(&ends.link);
        // With the first packet that is no link check, before the link is up.
        let at = |wanted: &FromLink| ends.seen.iter().position(|event| event == wanted);
        let closed = at(&FromLink::ForwardClosed(ForwardEnd::Home));
        let up = ends.seen.iter().position(|event| matches!(event, FromLink::Connected { .. }));
        assert!(closed.is_some() && at(&FromLink::Path(Door::Home)) < closed && closed < up, "{:?}", ends.seen);
        assert_eq!(shared.stage(), crate::link::gate::Stage::Shut);
        // Its port is let go.
        let SocketAddr::V4(port) = forwarded else { panic!("IPv4") };
        within_2_s("the forwarded port was not let go", || forward::bind_exclusive(port).is_ok());
        // The link goes on at home.
        ends.link.send(ToLink::Ctl("at home".into()));
        ends.drive_until(Duration::from_secs(5), "no ctl text", |ends| ends.peer_got_ctl("at home"));
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
        let closes = ends.seen.iter().filter(|event| matches!(event, FromLink::ForwardClosed(_))).count();
        assert_eq!(closes, 1, "{:?}", ends.seen);
        assert_eq!(knocks_told(&ends.seen).len(), 1, "{:?}", ends.seen);
        ends.assert_closed_last(CloseReason::Asked);
    }

    // ---- Stage 3, build step 1, Part H: the development commands ----

    /// `phone far`: the home sockets take nothing, as for a phone away from home, and nothing they
    /// drop counts as arrived. `phone near` takes them back.
    #[cfg(feature = "dev")]
    #[test]
    fn phone_far_makes_the_home_socket_take_nothing() {
        let (options, counters) = options(SILENCE_LIMIT);
        let (link, events, _offer) = spawn_taking_offer(options);
        let from = stranger().local_addr().expect("its address");
        let report = junk().pop().expect("an RTCP-like packet");
        // The inbox keeps the order: each datagram comes after the word before it.
        link.send(ToLink::PhoneFar(true));
        link.inject(from, report.clone());
        thread::sleep(Duration::from_millis(300));
        assert_eq!(counters.datagrams_in.load(Ordering::SeqCst), 0);
        link.send(ToLink::PhoneFar(false));
        link.inject(from, report);
        within_2_s("the home socket took nothing after phone near", || counters.datagrams_in.load(Ordering::SeqCst) == 1);
        link.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
    }

    /// With `phone far`, a phone told of both sockets links by the forwarded one: its knock is right,
    /// and the path is direct.
    #[cfg(feature = "dev")]
    #[test]
    fn with_the_phone_far_a_phone_told_of_both_sockets_links_through_the_forwarded_one() {
        let (options, counters) = knockable_options();
        let mut ends = link_ends_told(options, counters, as_it_is, None, PeerSees::All, Duration::ZERO, vec![ToLink::PhoneFar(true)]);
        let (forwarded, shared) = forwarded_of(&ends.link);
        assert_eq!(paths_told(&ends.seen), [Door::Forwarded], "{:?}", ends.seen);
        assert!(shared.counts().right >= 1);
        ends.link.send(ToLink::Ctl("far from home".into()));
        ends.drive_until(Duration::from_secs(5), "no ctl text", |ends| ends.peer_got_ctl("far from home"));
        assert!(ends.heard_from.contains(&forwarded), "{:?}", ends.heard_from);
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_three_bad_knocks_are_junk_a_wrong_name_and_a_wrong_signature() {
        use crate::link::gate::Why;
        let shared = Shared::new();
        assert!(shared.answer_in(OUR_NAME.as_bytes(), b"Theirs", OUR_PASSWORD.as_bytes()));
        let mut gate = Gate::new();
        let from: SocketAddr = "127.0.0.1:50000".parse().expect("an address");
        let hash = |key: &[u8], data: &[u8]| crypto::hmac_sha1(key, data).ok();
        let knocks = bad_knocks(OUR_NAME, "Theirs");
        let verdicts: Vec<Verdict> = (0u64..)
            .zip(&knocks)
            .map(|(at, packet)| gate.judge(packet, from, at * 100, &shared, |sender| KnockFrom::Loopback.allows(sender), hash))
            .collect();
        assert_eq!(verdicts, [Verdict::Dropped(Why::Header), Verdict::Dropped(Why::NameWrong), Verdict::Dropped(Why::Signature)]);
        // The third is a right knock in every way but its signature, as the library reads it too.
        let third = str0m::ice::StunMessage::parse(&knocks[2]).expect("a STUN message");
        assert!(third.is_binding_request());
        assert_eq!(third.split_username(), Some((OUR_NAME, "Theirs")));
        let hmac_of_parts = |key: &[u8], parts: &[&[u8]]| crypto::hmac_sha1(key, &parts.concat()).expect("the hash");
        assert!(!third.verify(OUR_PASSWORD.as_bytes(), hmac_of_parts));
        assert!(third.verify(b"made-up password", hmac_of_parts));
        // Each time new numbers, so none is a repeat of the last.
        assert_ne!(bad_knocks(OUR_NAME, "Theirs")[2][8..20], knocks[2][8..20]);
    }

    /// `knock bad` sends its three made-up knocks from a socket on 127.0.0.1 to the forwarded socket:
    /// with the gate open each is read and counted wrong, before the answer each is early, and with
    /// no forwarded socket nothing is sent.
    #[cfg(feature = "dev")]
    #[test]
    fn knock_bad_sends_three_made_up_knocks_from_loopback_to_the_forwarded_socket() {
        use crate::link::gate::Counts;
        let (link, events, _forwarded, shared, _theirs) = an_open_gate();
        link.send(ToLink::KnockBad);
        within_2_s("the three were not read", || shared.counts().wrong == 3);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(shared.counts(), Counts { right: 0, wrong: 3, early: 0, capped: 0 });
        assert_eq!(shared.knocked(), [None, None]);
        link.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
        // Before the answer.
        let (forwarding, _counters) = forward_options(Ipv4Addr::LOCALHOST);
        let (link, events, _offer) = spawn_taking_offer(forwarding);
        let (_forwarded, shared) = forwarded_of(&link);
        link.send(ToLink::KnockBad);
        within_2_s("the three were not early", || shared.counts().early == 3);
        link.send(ToLink::Close);
        events_until_closed(&events, Duration::from_secs(5));
        // No forwarded socket: nothing, and the link goes on.
        let (plain, counters) = options(SILENCE_LIMIT);
        let (link, events, _offer) = spawn_taking_offer(plain);
        link.send(ToLink::KnockBad);
        thread::sleep(Duration::from_millis(200));
        assert_eq!(counters.datagrams_in.load(Ordering::SeqCst), 0);
        link.send(ToLink::Close);
        let seen = events_until_closed(&events, Duration::from_secs(5));
        assert_eq!(seen.last(), Some(&FromLink::Closed(CloseReason::Asked)));
        // From 127.0.0.1, to the forwarded socket on 127.0.0.1, and nowhere else.
        let code = code_of(include_str!("rtc.rs"));
        assert_eq!(code.matches("UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))").count(), 1);
        // The link's own sends, and `knock bad`'s.
        assert_eq!(code.matches(".send_to(").count(), 2);
    }

    /// Once the link is up the gate is shut: `knock bad`'s three are not read at all.
    #[cfg(feature = "dev")]
    #[test]
    fn knock_bad_once_the_link_is_up_is_not_read() {
        let mut ends = an_away_link();
        let (_forwarded, shared) = forwarded_of(&ends.link);
        let before = shared.counts();
        ends.link.send(ToLink::KnockBad);
        ends.drive_for(Duration::from_millis(300));
        assert_eq!(shared.counts(), before);
        ends.link.send(ToLink::Ctl("still up".into()));
        ends.drive_until(Duration::from_secs(5), "no ctl text", |ends| ends.peer_got_ctl("still up"));
        ends.link.send(ToLink::Close);
        ends.drive_until(Duration::from_secs(5), "no Closed", Ends::closed);
    }
}
