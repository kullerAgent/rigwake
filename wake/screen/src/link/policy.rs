//! The link's rules, as pure functions and small state holders.
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

use crate::video::nvenc::Profile;

/// Where the bandwidth estimate starts, in bits per second.
pub const START_ESTIMATE: u64 = 15_000_000;
/// The encoder's target is kept between these, in bits per second.
pub const MIN_TARGET: u32 = 3_000_000;
pub const MAX_TARGET: u32 = 40_000_000;
/// The estimate at which the target reaches `MAX_TARGET`. The estimator is asked to probe up to it.
pub const DESIRED_ESTIMATE: u64 = 47_058_824;
/// After this long with nothing arriving from the peer, the link ends itself.
pub const SILENCE_LIMIT: Duration = Duration::from_secs(20);

/// str0m sends a connection check at least this often, answered or not (its own setting
/// is 3 s). Chrome calls a link failed after about 15 s of silence and then sends nothing
/// until one of our checks reaches it. So this is also how long the link stays deaf once
/// the path is back, and it has to fit between the end of a silence and `SILENCE_LIMIT`.
pub const CHECK_GAP: Duration = Duration::from_millis(500);
/// How many times str0m resends a check that isn't answered before it calls the path
/// dead. With `CHECK_GAP` that is 30.5 s: the checks go on for as long as the link waits.
pub const CHECK_RESENDS: usize = 61;

/// How long str0m goes on checking a path that doesn't answer, worked out as its ICE
/// code does it: the wait before a resend doubles from 250 ms until it reaches `gap`.
pub fn checks_go_on_for(gap: Duration, resends: usize) -> Duration {
    let wait = |sent: usize| Duration::from_millis(250 << sent.saturating_sub(1).min(20)).min(gap);
    (2..=resends).map(wait).sum::<Duration>() + wait(resends)
}

/// The encoder's target for an estimate: 85 % of it, kept between 3 and 40 Mb/s.
pub fn target_bitrate(estimate: u64) -> u32 {
    (estimate.saturating_mul(85) / 100).clamp(u64::from(MIN_TARGET), u64::from(MAX_TARGET)) as u32
}

/// The H.264 profile a payload type's `profile-level-id` stands for. High starts with
/// 0x64; the only other one we offer is Constrained Baseline.
pub fn profile_of(profile_level_id: u32) -> Profile {
    if profile_level_id >> 16 == 0x64 { Profile::High } else { Profile::ConstrainedBaseline }
}

/// The payload types on a description's video line, in the order its writer prefers them.
pub fn video_payload_types(sdp: &str) -> Vec<u8> {
    sdp.lines()
        .find(|line| line.starts_with("m=video "))
        .map(|line| line.split_whitespace().skip(3).filter_map(|pt| pt.parse().ok()).collect())
        .unwrap_or_default()
}

/// The addresses a link may send to and take packets from. IPv4 only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressRule {
    /// Development: 127.0.0.0/8.
    Loopback,
    /// The installed helper: the private blocks 10/8, 172.16/12 and 192.168/16.
    Private,
}

impl AddressRule {
    /// True if the rule allows the address.
    pub fn allows(self, ip: IpAddr) -> bool {
        let IpAddr::V4(ip) = ip else {
            return false;
        };
        match self {
            AddressRule::Loopback => ip.is_loopback(),
            AddressRule::Private => ip.is_private(),
        }
    }
}

/// A description with only the candidate lines the link may use: the ones whose address
/// the rule allows. Chrome's `.local` names mean nothing to str0m and go too: Chrome's
/// checks arrive without them, and str0m learns the phone's address from those.
pub fn candidate_lines_kept(sdp: &str, rule: AddressRule) -> String {
    candidate_lines_kept_where(sdp, |address| rule.allows(address))
}

/// The same, by any test of the address: the link's own, which with the switch ticked is rule 3's.
pub fn candidate_lines_kept_where(sdp: &str, allows: impl Fn(IpAddr) -> bool) -> String {
    let mut kept = String::with_capacity(sdp.len());
    for line in sdp.split_inclusive('\n') {
        let keep = match line.trim_end().strip_prefix("a=candidate:") {
            Some(candidate) => candidate
                .split(' ')
                .nth(4)
                .and_then(|address| address.parse::<IpAddr>().ok())
                .is_some_and(&allows),
            None => true,
        };
        if keep {
            kept.push_str(line);
        }
    }
    kept
}

/// A prefix length's mask: `prefix` ones from the top. 0 gives none, 32 or more all. The
/// shift is checked and the difference saturates, so no length can make it panic.
fn mask(prefix: u8) -> u32 {
    let zeros = 32u32.saturating_sub(u32::from(prefix));
    match u32::MAX.checked_shl(zeros) {
        Some(mask) => mask,
        None => 0,
    }
}

/// True if the address is inside the block, given as (first address, prefix length).
fn in_block(address: u32, (first, prefix): (Ipv4Addr, u8)) -> bool {
    address & mask(prefix) == u32::from(first)
}

/// The blocks that are not public (reading 3), as (first address, prefix length): "this"
/// network, the private blocks, the shared block, loopback, link-local, the protocol block,
/// the three documentation blocks, the benchmark block, multicast and the reserved rest.
pub const NOT_PUBLIC: [(Ipv4Addr, u8); 14] = [
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
    (Ipv4Addr::new(240, 0, 0, 0), 4),
];

/// The three private blocks of RFC 1918, as (first address, prefix length).
pub const PRIVATE_NETS: [(Ipv4Addr, u8); 3] = [
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
];

/// True for a public IPv4 address: one in none of the blocks of `NOT_PUBLIC`.
pub fn is_public(address: Ipv4Addr) -> bool {
    let address = u32::from(address);
    !NOT_PUBLIC.iter().any(|&block| in_block(address, block))
}

/// The lowest port a knock may come from.
pub const KNOCK_PORT_LOWEST: u16 = 1024;

/// Who may knock on the forwarded socket (reading 3). The gate asks it for each sender, in
/// the forwarded socket's reader thread, so it can't panic: no indexing, and only checked or
/// saturating arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnockFrom {
    /// The installed rule: a public IPv4 address, port 1024 and up, never the home's own
    /// outside address, which is the one held here.
    Public(Ipv4Addr),
    /// The development rule: 127.0.0.1, port 1024 and up. No test of the own outside address:
    /// on loopback the phone and the PC share the one address.
    #[cfg(feature = "dev")]
    Loopback,
}

/// Where a home socket may send to and take from (rules 1 and 3): what the address rule allows and,
/// when the socket has a home, only inside it.
pub fn home_allows(rule: AddressRule, home: Option<&HomeNet>, address: IpAddr) -> bool {
    rule.allows(address) && home.is_none_or(|home| home.allows(address))
}

impl KnockFrom {
    /// True if a knock from this sender may be read on.
    pub fn allows(self, from: SocketAddrV4) -> bool {
        if from.port() < KNOCK_PORT_LOWEST {
            return false;
        }
        let address = *from.ip();
        match self {
            KnockFrom::Public(outside) => is_public(address) && address != outside,
            #[cfg(feature = "dev")]
            KnockFrom::Loopback => address == Ipv4Addr::LOCALHOST,
        }
    }
}

/// The shortest and longest on-link prefix that make a home (reading 10).
pub const HOME_PREFIX_SHORTEST: u8 = 8;
pub const HOME_PREFIX_LONGEST: u8 = 30;

/// Rule 3's home: the local network of the adapter a socket is bound to, from its on-link
/// prefix. Never one of its gateways, never the network's first or last address. From step 2 the
/// installed link keeps each home socket to its own with the switch ticked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeNet {
    /// The network's first address and its last, as numbers.
    first: u32,
    last: u32,
    /// The adapter's gateways: the router's own addresses.
    gateways: Vec<Ipv4Addr>,
}

impl HomeNet {
    /// The home of an adapter's address with its on-link prefix length and the adapter's
    /// gateways. None for a prefix under 8 or over 30, or a network that is not wholly
    /// inside one private block.
    pub fn of(address: Ipv4Addr, prefix: u8, gateways: &[Ipv4Addr]) -> Option<HomeNet> {
        if !(HOME_PREFIX_SHORTEST..=HOME_PREFIX_LONGEST).contains(&prefix) {
            return None;
        }
        let mask = mask(prefix);
        let first = u32::from(address) & mask;
        // Wholly inside one private block: no wider than it, and starting inside it.
        let private = PRIVATE_NETS
            .iter()
            .any(|&(block, shortest)| prefix >= shortest && in_block(first, (block, shortest)));
        if !private {
            return None;
        }
        Some(HomeNet { first, last: first | !mask, gateways: gateways.to_vec() })
    }

    /// True if the address is home.
    pub fn allows(&self, address: IpAddr) -> bool {
        let IpAddr::V4(address) = address else {
            return false;
        };
        let number = u32::from(address);
        number > self.first && number < self.last && !self.gateways.contains(&address)
    }
}

/// What a packet the link sends is, by its first byte as the link library reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketClass {
    /// A link check (STUN): 0 or 1.
    LinkCheck,
    /// The encrypted channel (DTLS): 20 to 63.
    Channel,
    /// Everything else: the picture and its reports (RTP, RTCP), and any byte the library
    /// does not read. An empty packet too.
    PictureAndReports,
}

/// The class of a packet the link sends.
pub fn class_of(packet: &[u8]) -> PacketClass {
    match packet.first() {
        Some(0..=1) => PacketClass::LinkCheck,
        Some(20..=63) => PacketClass::Channel,
        _ => PacketClass::PictureAndReports,
    }
}

/// The socket a packet came in by or leaves through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Door {
    /// The home socket: a port Windows picks, never forwarded.
    Home,
    /// The forwarded socket: every first packet goes through the gate.
    Forwarded,
}

/// What `Link::send` does with one packet (stage 3, rules S6 and 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// It goes out, by the socket the library named.
    Send,
    /// Dropped, and never sent another way (S6): from the home socket to an address that is not
    /// home, or from the forwarded socket to one that did not knock.
    Refused,
    /// Dropped and counted as `held` (rule 4): a picture or a report in an away session before
    /// the code.
    Held,
}

/// What `Doors::leave` decided for one packet, and what it learned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Leaving {
    pub leave: Leave,
    /// The path, when this packet set it or turned it away (reading 8): the session is told.
    pub path: Option<Door>,
    /// The session's first packet that is no link check left by the home socket: the forwarded
    /// socket closes at once (reading 16).
    pub close_forward: bool,
}

/// The rules for the packets a link sends, by the door each leaves through (stage 3, rules S6
/// and 4, readings 7, 8 and 16). The path is the door of the first packet that is no link check.
/// Away sticks: once a packet that is no link check left by the forwarded socket, the session is
/// away until it ends, and before the code only link checks and the encrypted channel go out,
/// whatever door they take.
#[derive(Debug, Default)]
pub struct Doors {
    path: Option<Door>,
    code_ok: bool,
}

impl Doors {
    pub fn new() -> Doors {
        Doors::default()
    }

    /// The code was right, or the pass good (stage 3, step 2: the session says so). From now on
    /// the picture goes out on an away path too.
    pub fn code_ok(&mut self) {
        self.code_ok = true;
    }

    /// The path so far.
    pub fn path(&self) -> Option<Door> {
        self.path
    }

    /// One packet of `class` leaves by `door`. `reachable` is the door's own rule for where it goes:
    /// for the home socket, the address rule allows it; for the forwarded socket, it knocked. A
    /// refused packet names no path and turns nothing.
    pub fn leave(&mut self, door: Door, reachable: bool, class: PacketClass) -> Leaving {
        if !reachable {
            return Leaving { leave: Leave::Refused, path: None, close_forward: false };
        }
        let mut told = None;
        let mut close_forward = false;
        if class != PacketClass::LinkCheck {
            match (self.path, door) {
                (None, _) => {
                    self.path = Some(door);
                    told = Some(door);
                    close_forward = door == Door::Home;
                }
                // A home session that turns away. Never back.
                (Some(Door::Home), Door::Forwarded) => {
                    self.path = Some(Door::Forwarded);
                    told = Some(Door::Forwarded);
                }
                _ => {}
            }
        }
        let away = self.path == Some(Door::Forwarded);
        let leave = if class == PacketClass::PictureAndReports && away && !self.code_ok { Leave::Held } else { Leave::Send };
        Leaving { leave, path: told, close_forward }
    }
}

/// A knocked address that has not finished the handshake in this long is taken off the list (S4).
/// It may knock again.
pub const KNOCK_FINISH_MS: u64 = 5_000;
/// A shut gate opens again after this long of silence on the path (S4).
pub const PATH_SILENCE_MS: u64 = 5_000;
/// A knock's stamp keeps 16 bits of milliseconds, so an age read from it is right only under this.
pub const STAMP_SPAN_MS: u64 = 1 << 16;

/// The link thread's watch on the knocked list (S4), on its own clock. It keeps the full time of
/// each knock it has seen, so the 16-bit stamp's wrap never keeps an address. A knock first seen
/// after a look-away too long to trust its stamp is taken off at once: it may knock again. The
/// address the link is up over (`finished`) is never taken off by age.
pub struct KnockWatch<T> {
    places: [Option<(T, u64)>; 2],
    looked_ms: u64,
}

impl<T: Copy + PartialEq> Default for KnockWatch<T> {
    fn default() -> KnockWatch<T> {
        KnockWatch::new()
    }
}

impl<T: Copy + PartialEq> KnockWatch<T> {
    /// At the link's start: no knock is older than it.
    pub fn new() -> KnockWatch<T> {
        KnockWatch { places: [None, None], looked_ms: 0 }
    }

    /// One look, at `now_ms` of the link. `slots` are the two places as the gate holds them now,
    /// each with the age its stamp gives (read before `now_ms` was taken). Gives the ones to take
    /// off now.
    pub fn look(&mut self, now_ms: u64, slots: [Option<(T, u16)>; 2], finished: impl Fn(T) -> bool) -> [Option<T>; 2] {
        // A knock first seen now came after the last look. If that was recent, the stamp's age is
        // its true age; else it may have wrapped, and the knock can't be timed.
        let gap = now_ms.saturating_sub(self.looked_ms);
        self.looked_ms = self.looked_ms.max(now_ms);
        let timed = gap < STAMP_SPAN_MS - KNOCK_FINISH_MS;
        let mut off = [None, None];
        for ((place, slot), off) in self.places.iter_mut().zip(slots).zip(off.iter_mut()) {
            let Some((value, age)) = slot else {
                *place = None;
                continue;
            };
            let knocked_ms = match *place {
                Some((kept, at)) if kept == value => Some(at),
                _ => timed.then(|| now_ms.saturating_sub(u64::from(age))),
            };
            let keep = knocked_ms.filter(|at| finished(value) || now_ms.saturating_sub(*at) < KNOCK_FINISH_MS);
            *place = keep.map(|at| (value, at));
            if keep.is_none() {
                *off = Some(value);
            }
        }
        off
    }
}

/// What the link thread does with the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateMove {
    Stay,
    Shut,
    OpenAgain,
}

/// The gate while the link is up (S4). Shut while its path is heard, open again after
/// `PATH_SILENCE_MS` of silence on that path, shut again when it is heard again. Before the link is
/// up the gate is as the answer left it.
pub fn gate_move(up: bool, shut: bool, now_ms: u64, path_heard_ms: u64) -> GateMove {
    if !up {
        return GateMove::Stay;
    }
    let silent = now_ms.saturating_sub(path_heard_ms) >= PATH_SILENCE_MS;
    match (shut, silent) {
        (true, true) => GateMove::OpenAgain,
        (false, false) => GateMove::Shut,
        _ => GateMove::Stay,
    }
}

/// The installed helper's forwarded port is drawn from these, once, at the first install (step 2).
/// Above them are the ports Windows hands out by itself.
pub const INSTALLED_PORT_LOWEST: u16 = 20_000;
pub const INSTALLED_PORT_HIGHEST: u16 = 49_151;

/// The development build's own fixed port for the forwarded socket (reading 2): never the real
/// port, which is drawn from the installed range.
#[cfg(feature = "dev")]
pub const DEV_FORWARD_PORT: u16 = 18_490;

/// True if the link may bind its forwarded socket there: on one of its own home addresses only
/// (readings 2 and 5), which the address rule has already taken: 127.0.0.1 in development, the
/// home address the router forwards to in the installed build. The link asks this before Windows is
/// asked for a socket.
pub fn forward_bind_allowed(bind: SocketAddrV4, addresses: &[Ipv4Addr]) -> bool {
    addresses.contains(bind.ip())
}

/// Why a session asked for a forwarded socket and got none (the step 2 plan's reading 5): one word
/// for the `forward` line and the tray, never the port or an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardWhy {
    /// screen-port.json is missing, or not exactly as the install writes it.
    File,
    /// The port file's home address is not one the adapters list now.
    Address,
    /// Windows refused the bind: another program holds the port.
    PortTaken,
}

impl ForwardWhy {
    /// The word.
    pub fn word(self) -> &'static str {
        match self {
            ForwardWhy::File => "file",
            ForwardWhy::Address => "address",
            ForwardWhy::PortTaken => "port_taken",
        }
    }
}

/// The offer without the lines that name the forwarded socket's own address (reading 19), as an
/// address or as a related address, unless that address is the outside address itself (on
/// loopback, where the library keeps only the host line, it stays). The phone at home then never
/// tries the forwarded socket. Every other line, the home sockets' among them, is kept as it is.
pub fn forward_lines_kept(sdp: &str, own: SocketAddrV4, outside: SocketAddrV4) -> String {
    let mut kept = String::with_capacity(sdp.len());
    for line in sdp.split_inclusive('\n') {
        let names_own = match line.trim_end().strip_prefix("a=candidate:") {
            Some(candidate) => own != outside && names_address(candidate, own),
            None => false,
        };
        if !names_own {
            kept.push_str(line);
        }
    }
    kept
}

/// True if a candidate line's address and port, or its related address and port, are `own`.
fn names_address(candidate: &str, own: SocketAddrV4) -> bool {
    let fields: Vec<&str> = candidate.split(' ').collect();
    let is_own = |address: Option<&&str>, port: Option<&&str>| match (address, port) {
        (Some(address), Some(port)) => {
            address.parse::<Ipv4Addr>().ok() == Some(*own.ip()) && port.parse::<u16>().ok() == Some(own.port())
        }
        _ => false,
    };
    let related = fields.iter().position(|field| *field == "raddr");
    let rport = fields.iter().position(|field| *field == "rport");
    is_own(fields.get(4), fields.get(5))
        || is_own(related.and_then(|at| fields.get(at + 1)), rport.and_then(|at| fields.get(at + 1)))
}

/// Lets a key frame through at most once every 500 ms, however often one is asked for.
#[derive(Default)]
pub struct KeyframeLimiter {
    last: Option<Instant>,
}

impl KeyframeLimiter {
    pub const GAP: Duration = Duration::from_millis(500);

    /// True if a key frame may be made now.
    pub fn allow(&mut self, now: Instant) -> bool {
        if self.last.is_some_and(|last| now.duration_since(last) < Self::GAP) {
            return false;
        }
        self.last = Some(now);
        true
    }

    /// When the next key frame may be made. `None` before the first: at any time.
    pub fn next_allowed(&self) -> Option<Instant> {
        self.last.map(|last| last + Self::GAP)
    }
}

/// A new target is held back while the stream sends less than the smaller of the two
/// targets divided by this.
pub const HOLD_FACTOR: u64 = 2;

/// True if a new bitrate is worth giving the encoder. While the stream sends far less
/// than both the old and the new target, as it does on a still screen, the estimate
/// wanders without the pictures needing it, and each change would reconfigure the
/// encoder for nothing. `sent_bps` is what went out in the last second.
pub fn worth_changing(sent_bps: u64, current: u32, next: u32) -> bool {
    sent_bps.saturating_mul(HOLD_FACTOR) >= u64::from(current.min(next))
}

/// Decides when a new target is worth giving to the encoder: only when it moved by
/// 250 kb/s or more, and at most once a second. A step that is held back isn't
/// remembered, so the caller asks again with the newest target, at least once a second,
/// also when no new estimate comes.
pub struct BitrateSteps {
    current: u32,
    changed: Option<Instant>,
}

impl BitrateSteps {
    pub fn new(start: u32) -> BitrateSteps {
        BitrateSteps { current: start, changed: None }
    }

    /// The bitrate to give the encoder now, if any.
    pub fn next(&mut self, target: u32, now: Instant) -> Option<u32> {
        if self.current.abs_diff(target) < 250_000 {
            return None;
        }
        if self.changed.is_some_and(|at| now.duration_since(at) < Duration::from_secs(1)) {
            return None;
        }
        self.current = target;
        self.changed = Some(now);
        Some(target)
    }
}

/// Stage 3, step 2 (reading 16): how much an away session may send on mobile data. Every away
/// session starts in Saver; the page may ask for another after the code. A home session has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwayMode {
    /// 2 Mb/s at most, 30 pictures a second.
    Saver,
    /// 6 Mb/s at most, 60 pictures a second.
    Normal,
    /// 40 Mb/s at most, today's top, 60 pictures a second.
    Full,
}

impl AwayMode {
    /// The word on the wire and in the log.
    pub fn word(self) -> &'static str {
        match self {
            AwayMode::Saver => "saver",
            AwayMode::Normal => "normal",
            AwayMode::Full => "full",
        }
    }

    /// The mode of one of the three words, exactly as the page writes them.
    pub fn read(word: &str) -> Option<AwayMode> {
        match word {
            "saver" => Some(AwayMode::Saver),
            "normal" => Some(AwayMode::Normal),
            "full" => Some(AwayMode::Full),
            _ => None,
        }
    }

    /// The most the link sends in a second, every byte counted, in bits per second.
    pub fn cap_bps(self) -> u32 {
        match self {
            AwayMode::Saver => 2_000_000,
            AwayMode::Normal => 6_000_000,
            AwayMode::Full => MAX_TARGET,
        }
    }

    /// The pictures a second.
    pub fn fps(self) -> u32 {
        match self {
            AwayMode::Saver => 30,
            AwayMode::Normal | AwayMode::Full => 60,
        }
    }
}

/// The lowest away target: 0.5 Mb/s, where home keeps 3.
pub const AWAY_FLOOR: u32 = 500_000;
/// The target an away session starts with, in every mode.
pub const AWAY_START_TARGET: u32 = 1_500_000;
/// The estimate the link starts from away: its 85 % is the start target.
pub const AWAY_START_ESTIMATE: u64 = 1_764_706;

/// The encoder's away target for an estimate: 85 % of it, from the floor up to 85 % of the
/// mode's cap, so the pictures leave room for the rest of what the link sends.
pub fn away_target(estimate: u64, mode: AwayMode) -> u32 {
    let top = u64::from(mode.cap_bps()) * 85 / 100;
    let target = (u128::from(estimate) * 85 / 100).min(u128::from(top)) as u64;
    target.max(u64::from(AWAY_FLOOR)) as u32
}

/// How high the link's estimator looks for room away: the mode's cap, no higher.
pub fn away_search(mode: AwayMode) -> u64 {
    u64::from(mode.cap_bps())
}

/// The cap away (reading 16): every byte the link sends in a second is counted. Link checks and
/// the encrypted channel always go; pictures, resends and filler beyond the cap are dropped and
/// not counted. A second starts with the first packet after the last one ended.
#[derive(Debug)]
pub struct Cap {
    /// The most in a second, in bytes.
    most: usize,
    /// The second running: when it began and what went out in it.
    began: Option<Instant>,
    sent: usize,
}

impl Cap {
    const SECOND: Duration = Duration::from_secs(1);

    pub fn new(mode: AwayMode) -> Cap {
        Cap { most: Cap::bytes(mode), began: None, sent: 0 }
    }

    fn bytes(mode: AwayMode) -> usize {
        mode.cap_bps() as usize / 8
    }

    /// A new mode, from now: what the second sent already counts against it.
    pub fn set(&mut self, mode: AwayMode) {
        self.most = Cap::bytes(mode);
    }

    /// Whether a packet of `len` bytes of this class goes now. One that goes is counted.
    pub fn goes(&mut self, class: PacketClass, len: usize, now: Instant) -> bool {
        if self.began.is_none_or(|began| now.saturating_duration_since(began) >= Cap::SECOND) {
            self.began = Some(now);
            self.sent = 0;
        }
        let always = matches!(class, PacketClass::LinkCheck | PacketClass::Channel);
        if !always && self.sent.saturating_add(len) > self.most {
            return false;
        }
        self.sent = self.sent.saturating_add(len);
        true
    }
}

/// The three private IPv4 blocks of RFC 1918, as (first address, size), for the tests of
/// the address rule. Block starts, not the address of any device.
#[cfg(test)]
pub(crate) const PRIVATE_BLOCKS: [(std::net::Ipv4Addr, u32); 3] = [
    (std::net::Ipv4Addr::new(10, 0, 0, 0), 1 << 24),
    (std::net::Ipv4Addr::new(172, 16, 0, 0), 1 << 20),
    (std::net::Ipv4Addr::new(192, 168, 0, 0), 1 << 16),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn the_target_is_85_percent_kept_between_3_and_40() {
        for (estimate, target) in [
            (0, 3_000_000), (1_000_000, 3_000_000), (3_529_412, 3_000_000), (15_000_000, 12_750_000),
            (20_000_000, 17_000_000), (47_058_824, 40_000_000), (100_000_000, 40_000_000), (u64::MAX, 40_000_000),
        ] {
            assert_eq!(target_bitrate(estimate), target, "{estimate}");
        }
        assert_eq!(target_bitrate(START_ESTIMATE), 12_750_000);
        assert_eq!(target_bitrate(DESIRED_ESTIMATE), MAX_TARGET);
        assert!(target_bitrate(DESIRED_ESTIMATE - 1) < MAX_TARGET);
    }

    #[test]
    fn the_checks_come_often_and_outlast_the_silence_limit() {
        let ms = Duration::from_millis;
        // str0m's own settings, as a check of the sum: a gap of 3 s, with 9 and with 12 resends.
        assert_eq!(checks_go_on_for(ms(3000), 9), ms(21_500));
        assert_eq!(checks_go_on_for(ms(3000), 12), ms(30_500));
        // Ours: a check at least every half second, going on well past the silence limit.
        assert!(CHECK_GAP <= ms(500));
        assert_eq!(checks_go_on_for(CHECK_GAP, CHECK_RESENDS), ms(30_500));
        assert!(checks_go_on_for(CHECK_GAP, CHECK_RESENDS) >= SILENCE_LIMIT + Duration::from_secs(10));
    }

    #[test]
    fn the_profile_comes_from_the_first_byte() {
        assert_eq!(profile_of(0x64001f), Profile::High);
        assert_eq!(profile_of(0x640033), Profile::High);
        assert_eq!(profile_of(0x42e01f), Profile::ConstrainedBaseline);
        assert_eq!(profile_of(0x42001f), Profile::ConstrainedBaseline);
        assert_eq!(profile_of(0), Profile::ConstrainedBaseline);
    }

    #[test]
    fn the_video_payload_types_are_read_in_order() {
        let sdp = "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 98 99 96 97\r\na=mid:0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n";
        assert_eq!(video_payload_types(sdp), vec![98, 99, 96, 97]);
        assert_eq!(video_payload_types("v=0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n"), Vec::<u8>::new());
    }

    /// The first address, the last, and the ones just outside a block.
    fn edges(base: Ipv4Addr, size: u32) -> ([Ipv4Addr; 2], [Ipv4Addr; 2]) {
        let start = u32::from(base);
        let inside = [base, Ipv4Addr::from(start + (size - 1))];
        let outside = [Ipv4Addr::from(start - 1), Ipv4Addr::from(start + size)];
        (inside, outside)
    }

    #[test]
    fn the_rule_allows() {
        let v4 = IpAddr::V4;
        // Documentation addresses: public ones that belong to no device.
        let public: [Ipv4Addr; 3] =
            ["192.0.2.7", "198.51.100.7", "203.0.113.7"].map(|text| text.parse().expect("an address"));
        assert!(AddressRule::Loopback.allows(v4(Ipv4Addr::LOCALHOST)));
        assert!(!AddressRule::Private.allows(v4(Ipv4Addr::LOCALHOST)));
        for address in public {
            assert!(!AddressRule::Loopback.allows(v4(address)), "{address}");
            assert!(!AddressRule::Private.allows(v4(address)), "{address}");
        }
        for (base, size) in PRIVATE_BLOCKS {
            let (inside, outside) = edges(base, size);
            for address in inside {
                assert!(AddressRule::Private.allows(v4(address)), "{address}");
                assert!(!AddressRule::Loopback.allows(v4(address)), "{address}");
            }
            for address in outside {
                assert!(!AddressRule::Private.allows(v4(address)), "{address}");
            }
        }
        // IPv4 only, in both rules.
        assert!(!AddressRule::Loopback.allows(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(!AddressRule::Private.allows(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(!AddressRule::Loopback.allows(IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped())));
    }

    #[test]
    fn candidate_lines_kept_by_rule() {
        // A private address: the start of a private block. Only documentation addresses
        // and loopback otherwise.
        let private = PRIVATE_BLOCKS[2].0;
        let sdp = format!(
            concat!(
                "v=0\r\n",
                "a=candidate:1 1 udp 2113937151 4c1f6f0e-9d2b-4c58-8d0e-5f3b6f0a1b2c.local 50000 typ host generation 0\r\n",
                "a=candidate:2 1 udp 2113937151 127.0.0.1 50001 typ host\r\n",
                "a=candidate:3 1 udp 2113937151 192.0.2.7 50002 typ host\r\n",
                "a=candidate:4 1 udp 2113937151 {} 50003 typ host\r\n",
                "a=candidate:5 1 udp 2113937151 ::1 50004 typ host\r\n",
                "a=candidate:6 1 udp\r\n",
                "a=end-of-candidates\r\n",
            ),
            private
        );
        assert_eq!(
            candidate_lines_kept(&sdp, AddressRule::Loopback),
            "v=0\r\na=candidate:2 1 udp 2113937151 127.0.0.1 50001 typ host\r\na=end-of-candidates\r\n"
        );
        assert_eq!(
            candidate_lines_kept(&sdp, AddressRule::Private),
            format!("v=0\r\na=candidate:4 1 udp 2113937151 {private} 50003 typ host\r\na=end-of-candidates\r\n")
        );
        let none = "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n";
        assert_eq!(candidate_lines_kept(none, AddressRule::Private), none);
    }

    /// Reading 3's list as the plan writes it, so the table is checked against the text.
    const READING_3: [&str; 14] = [
        "0.0.0.0/8",
        "10.0.0.0/8",
        "100.64.0.0/10",
        "127.0.0.0/8",
        "169.254.0.0/16",
        "172.16.0.0/12",
        "192.0.0.0/24",
        "192.0.2.0/24",
        "192.168.0.0/16",
        "198.18.0.0/15",
        "198.51.100.0/24",
        "203.0.113.0/24",
        "224.0.0.0/4",
        "240.0.0.0/4",
    ];

    /// A block's first address and its size, from its text.
    fn block(text: &str) -> (u64, u64) {
        let (first, prefix) = text.split_once('/').expect("a block");
        let first: Ipv4Addr = first.parse().expect("an address");
        let prefix: u32 = prefix.parse().expect("a length");
        (u64::from(u32::from(first)), 1u64 << (32 - prefix))
    }

    // Public addresses that belong to no person (reading 3); no packet is sent.
    const ONE: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);
    const OUTSIDE: Ipv4Addr = Ipv4Addr::new(9, 9, 9, 9);

    #[test]
    fn a_public_address_is_none_of_the_listed_blocks() {
        assert_eq!(NOT_PUBLIC.len(), READING_3.len());
        for (text, &(first, prefix)) in READING_3.iter().zip(NOT_PUBLIC.iter()) {
            assert_eq!(format!("{first}/{prefix}"), *text);
            assert_eq!(u32::from(first) & !mask(prefix), 0, "{text} starts on its boundary");
        }
        let rule = KnockFrom::Public(OUTSIDE);
        let knock = |address: Ipv4Addr| rule.allows(SocketAddrV4::new(address, 50000));
        let listed = |number: u64| {
            READING_3.iter().any(|text| {
                let (first, size) = block(text);
                (first..first + size).contains(&number)
            })
        };
        for text in READING_3 {
            let (first, size) = block(text);
            let last = first + size - 1;
            for address in [first, last].map(|number| Ipv4Addr::from(number as u32)) {
                assert!(!is_public(address), "{address} in {text}");
                assert!(!knock(address), "{address} in {text}");
            }
            // One address beside each block, worked out here, where it is in no block. Only
            // the last block has none: below it is multicast, above it nothing.
            let beside: Vec<Ipv4Addr> = [first.checked_sub(1), Some(last + 1)]
                .into_iter()
                .flatten()
                .filter(|&number| number <= u64::from(u32::MAX) && !listed(number))
                .map(|number| Ipv4Addr::from(number as u32))
                .collect();
            assert_eq!(beside.is_empty(), text == "240.0.0.0/4", "{text}");
            for address in beside {
                assert!(is_public(address), "{address} beside {text}");
                assert!(knock(address), "{address} beside {text}");
            }
        }
        assert!(knock(ONE));
        assert!(!knock(Ipv4Addr::BROADCAST) && !is_public(Ipv4Addr::BROADCAST));
    }

    #[test]
    fn the_public_rule_wants_port_1024_and_up_and_never_the_outside_address() {
        let rule = KnockFrom::Public(OUTSIDE);
        for port in [0, 80, 443, 1023] {
            assert!(!rule.allows(SocketAddrV4::new(ONE, port)), "port {port}");
        }
        for port in [1024, 50000, u16::MAX] {
            assert!(rule.allows(SocketAddrV4::new(ONE, port)), "port {port}");
        }
        // The home's own outside address is public, and still never knocks.
        assert!(is_public(OUTSIDE));
        assert!(!rule.allows(SocketAddrV4::new(OUTSIDE, 50000)));
        assert!(KnockFrom::Public(ONE).allows(SocketAddrV4::new(OUTSIDE, 50000)));
        assert!(!KnockFrom::Public(ONE).allows(SocketAddrV4::new(ONE, 50000)));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_loopback_rule_takes_127_0_0_1_from_port_1024_only() {
        let rule = KnockFrom::Loopback;
        assert!(rule.allows(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1024)));
        assert!(rule.allows(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 50000)));
        assert!(!rule.allows(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1023)));
        for address in [Ipv4Addr::new(127, 0, 0, 2), ONE, OUTSIDE, PRIVATE_BLOCKS[0].0, Ipv4Addr::UNSPECIFIED] {
            assert!(!rule.allows(SocketAddrV4::new(address, 50000)), "{address}");
        }
    }

    /// A made-up home: a network inside the first private block, its router on the first
    /// address after the network's own.
    const HOME_PC: Ipv4Addr = Ipv4Addr::new(10, 20, 30, 40);
    const ROUTER: Ipv4Addr = Ipv4Addr::new(10, 20, 30, 1);

    fn v4(address: Ipv4Addr) -> IpAddr {
        IpAddr::V4(address)
    }

    #[test]
    fn home_is_the_adapters_own_prefix() {
        let home = HomeNet::of(HOME_PC, 24, &[ROUTER]).expect("a home");
        for last in [2, 40, 77, 254] {
            assert!(home.allows(v4(Ipv4Addr::new(10, 20, 30, last))), "{last}");
        }
        for outside in [Ipv4Addr::new(10, 20, 31, 5), Ipv4Addr::new(10, 20, 29, 255), Ipv4Addr::new(10, 21, 30, 5)] {
            assert!(!home.allows(v4(outside)), "{outside}");
        }
        // A wider prefix makes a wider home, from the same address.
        let wide = HomeNet::of(HOME_PC, 16, &[ROUTER]).expect("a home");
        assert!(wide.allows(v4(Ipv4Addr::new(10, 20, 31, 5))));
        assert!(!wide.allows(v4(Ipv4Addr::new(10, 21, 0, 5))));
        // The smallest home there is: two addresses.
        let small = HomeNet::of(Ipv4Addr::new(10, 20, 30, 41), 30, &[]).expect("a home");
        let kept: Vec<u8> = (36..=47).filter(|&last| small.allows(v4(Ipv4Addr::new(10, 20, 30, last)))).collect();
        assert_eq!(kept, vec![41, 42]);
        // IPv4 only.
        assert!(!home.allows(IpAddr::V6(Ipv4Addr::new(10, 20, 30, 5).to_ipv6_mapped())));
        assert!(!home.allows(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)));
    }

    #[test]
    fn the_routers_own_address_is_not_home() {
        let second = Ipv4Addr::new(10, 20, 30, 254);
        let home = HomeNet::of(HOME_PC, 24, &[ROUTER, second]).expect("a home");
        assert!(!home.allows(v4(ROUTER)));
        assert!(!home.allows(v4(second)));
        // Nor the network's first or last address.
        assert!(!home.allows(v4(Ipv4Addr::new(10, 20, 30, 0))));
        assert!(!home.allows(v4(Ipv4Addr::new(10, 20, 30, 255))));
        // With no gateway named, the same address is home.
        assert!(HomeNet::of(HOME_PC, 24, &[]).expect("a home").allows(v4(ROUTER)));
    }

    #[test]
    fn another_private_block_is_not_home() {
        let home = HomeNet::of(HOME_PC, 24, &[ROUTER]).expect("a home");
        for (first, _) in PRIVATE_BLOCKS.into_iter().skip(1) {
            let inside = Ipv4Addr::from(u32::from(first) + 0x0105);
            assert!(!home.allows(v4(inside)), "{inside}");
        }
        for address in [ONE, OUTSIDE, Ipv4Addr::LOCALHOST, Ipv4Addr::new(169, 254, 30, 5), Ipv4Addr::new(100, 64, 30, 5)] {
            assert!(!home.allows(v4(address)), "{address}");
        }
        // A home in the second block takes nothing of the first.
        let other = HomeNet::of(Ipv4Addr::new(172, 16, 5, 9), 24, &[]).expect("a home");
        assert!(other.allows(v4(Ipv4Addr::new(172, 16, 5, 10))));
        assert!(!other.allows(v4(Ipv4Addr::new(10, 20, 30, 41))));
    }

    #[test]
    fn a_prefix_under_8_or_a_public_network_gives_no_home() {
        for prefix in [0, 1, 7, 31, 32, 33, u8::MAX] {
            assert_eq!(HomeNet::of(HOME_PC, prefix, &[ROUTER]), None, "prefix {prefix}");
        }
        assert!(HomeNet::of(HOME_PC, 8, &[ROUTER]).is_some());
        assert!(HomeNet::of(HOME_PC, 30, &[ROUTER]).is_some());
        // A network that is not wholly inside one private block.
        for (address, prefix) in [
            (ONE, 24),
            (Ipv4Addr::new(192, 0, 2, 7), 24),
            (Ipv4Addr::LOCALHOST, 8),
            (Ipv4Addr::new(169, 254, 3, 4), 16),
            (Ipv4Addr::new(100, 64, 3, 4), 24),
            (Ipv4Addr::new(172, 16, 3, 4), 11),
            (Ipv4Addr::new(172, 16, 3, 4), 8),
            (Ipv4Addr::new(172, 32, 3, 4), 16),
            (Ipv4Addr::new(192, 168, 3, 4), 15),
        ] {
            assert_eq!(HomeNet::of(address, prefix, &[]), None, "{address}/{prefix}");
        }
        for (address, prefix) in
            [(Ipv4Addr::new(172, 16, 3, 4), 12), (Ipv4Addr::new(172, 31, 3, 4), 24), (Ipv4Addr::new(192, 168, 3, 4), 16)]
        {
            assert!(HomeNet::of(address, prefix, &[]).is_some(), "{address}/{prefix}");
        }
    }

    #[test]
    fn the_first_byte_names_the_class() {
        for first in 0..=u8::MAX {
            let class = class_of(&[first, 0, 0, 0]);
            let wanted = match first {
                0 | 1 => PacketClass::LinkCheck,
                20..=63 => PacketClass::Channel,
                _ => PacketClass::PictureAndReports,
            };
            assert_eq!(class, wanted, "{first}");
            assert_eq!(class_of(&[first]), wanted, "{first} alone");
        }
        // Nothing to read is no link check.
        assert_eq!(class_of(&[]), PacketClass::PictureAndReports);
        // The picture and its reports, as the library writes them.
        assert_eq!(class_of(&[0x80, 96]), PacketClass::PictureAndReports);
        assert_eq!(class_of(&[0x81, 200]), PacketClass::PictureAndReports);
    }

    const CLASSES: [PacketClass; 3] = [PacketClass::LinkCheck, PacketClass::Channel, PacketClass::PictureAndReports];

    fn sent(path: Option<Door>) -> Leaving {
        Leaving { leave: Leave::Send, path, close_forward: false }
    }

    fn held(path: Option<Door>) -> Leaving {
        Leaving { leave: Leave::Held, path, close_forward: false }
    }

    const REFUSED: Leaving = Leaving { leave: Leave::Refused, path: None, close_forward: false };

    #[test]
    fn doors_name_the_path_by_the_first_packet_that_is_no_link_check() {
        // Link checks go out by either door and name no path.
        let mut doors = Doors::new();
        for door in [Door::Home, Door::Forwarded] {
            assert_eq!(doors.leave(door, true, PacketClass::LinkCheck), sent(None));
        }
        assert_eq!(doors.path(), None);
        // The first that is no link check: the encrypted channel, by the home socket. The forwarded
        // socket closes at once.
        let home = doors.leave(Door::Home, true, PacketClass::Channel);
        assert_eq!(home, Leaving { leave: Leave::Send, path: Some(Door::Home), close_forward: true });
        assert_eq!(doors.path(), Some(Door::Home));
        // Told once.
        assert_eq!(doors.leave(Door::Home, true, PacketClass::PictureAndReports), sent(None));
        // By the forwarded socket first: away, and nothing closes.
        let mut doors = Doors::new();
        assert_eq!(doors.leave(Door::Forwarded, true, PacketClass::Channel), sent(Some(Door::Forwarded)));
        assert_eq!(doors.path(), Some(Door::Forwarded));
        // A refused packet names nothing, of any class.
        let mut doors = Doors::new();
        for class in CLASSES {
            assert_eq!(doors.leave(Door::Home, false, class), REFUSED);
            assert_eq!(doors.leave(Door::Forwarded, false, class), REFUSED);
        }
        assert_eq!(doors.path(), None);
    }

    #[test]
    fn nothing_leaves_the_forwarded_socket_to_a_home_address() {
        // A home address never knocked on the forwarded socket: whatever the class, before and after
        // the path and the code, it is refused, and never sent by the other door in its place.
        let mut doors = Doors::new();
        for step in 0..3 {
            if step == 1 {
                assert_eq!(doors.leave(Door::Home, true, PacketClass::Channel).leave, Leave::Send);
            }
            if step == 2 {
                doors.code_ok();
            }
            for class in CLASSES {
                assert_eq!(doors.leave(Door::Forwarded, false, class), REFUSED, "step {step}, {class:?}");
            }
        }
    }

    #[test]
    fn a_path_that_turns_from_home_to_away_holds_the_picture_with_no_code() {
        let mut doors = Doors::new();
        assert_eq!(doors.leave(Door::Home, true, PacketClass::Channel).path, Some(Door::Home));
        assert_eq!(doors.leave(Door::Home, true, PacketClass::PictureAndReports), sent(None));
        // The library turns to a knocked address: the session is told it is away, and the picture
        // is held, by either door.
        assert_eq!(doors.leave(Door::Forwarded, true, PacketClass::PictureAndReports), held(Some(Door::Forwarded)));
        assert_eq!(doors.leave(Door::Forwarded, true, PacketClass::PictureAndReports), held(None));
        assert_eq!(doors.leave(Door::Home, true, PacketClass::PictureAndReports), held(None));
        // Link checks and the encrypted channel still go out.
        assert_eq!(doors.leave(Door::Forwarded, true, PacketClass::LinkCheck), sent(None));
        assert_eq!(doors.leave(Door::Forwarded, true, PacketClass::Channel), sent(None));
        // A turn by a link check alone is no turn.
        let mut doors = Doors::new();
        doors.leave(Door::Home, true, PacketClass::Channel);
        assert_eq!(doors.leave(Door::Forwarded, true, PacketClass::LinkCheck), sent(None));
        assert_eq!(doors.path(), Some(Door::Home));
        assert_eq!(doors.leave(Door::Home, true, PacketClass::PictureAndReports), sent(None));
    }

    #[test]
    fn away_sticks_until_the_session_ends() {
        let mut doors = Doors::new();
        assert_eq!(doors.leave(Door::Forwarded, true, PacketClass::Channel).path, Some(Door::Forwarded));
        // Back by the home socket: never told, never home again, the picture still held.
        for _ in 0..3 {
            assert_eq!(doors.leave(Door::Home, true, PacketClass::Channel), sent(None));
            assert_eq!(doors.leave(Door::Home, true, PacketClass::PictureAndReports), held(None));
            assert_eq!(doors.path(), Some(Door::Forwarded));
        }
        // After the code the picture goes, by either door, and the path stays away.
        doors.code_ok();
        assert_eq!(doors.leave(Door::Forwarded, true, PacketClass::PictureAndReports), sent(None));
        assert_eq!(doors.leave(Door::Home, true, PacketClass::PictureAndReports), sent(None));
        assert_eq!(doors.path(), Some(Door::Forwarded));
        // A home session is never held, code or not.
        let mut home = Doors::new();
        home.leave(Door::Home, true, PacketClass::Channel);
        for class in CLASSES {
            assert_eq!(home.leave(Door::Home, true, class), sent(None));
        }
    }

    /// The watch's view of a place: a made-up value and the age its 16-bit stamp gives at `now`.
    #[cfg(feature = "dev")]
    fn slot(value: u32, knocked_ms: u64, now_ms: u64) -> Option<(u32, u16)> {
        Some((value, (now_ms as u16).wrapping_sub(knocked_ms as u16)))
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_watch_takes_off_an_unfinished_knock_at_5_s_and_never_the_finished_path() {
        let mut watch = KnockWatch::new();
        let none = |_: u32| false;
        // Knocked at 1000; looked at every 50 ms.
        let mut off_at = None;
        for now in (1_000..=7_000).step_by(50) {
            let off = watch.look(now, [slot(7, 1_000, now), None], none);
            if off != [None, None] {
                assert_eq!(off, [Some(7), None]);
                off_at = Some(now);
                break;
            }
        }
        assert_eq!(off_at, Some(1_000 + KNOCK_FINISH_MS));
        // The finished one stays as long as it is the path, whatever its age; the other goes.
        let mut watch = KnockWatch::new();
        let is_path = |value: u32| value == 7;
        for now in (1_000..=60_000).step_by(50) {
            let off = watch.look(now, [slot(7, 1_000, now), slot(8, 1_000, now)], is_path);
            assert_eq!(off[0], None, "{now}");
            assert_eq!(off[1].is_some(), now >= 6_000, "{now}");
        }
        // Once it is no longer the path, it goes at the next look.
        assert_eq!(watch.look(60_050, [slot(7, 1_000, 60_050), None], none), [Some(7), None]);
        // A place that empties and fills again is a new knock, timed afresh.
        let mut watch = KnockWatch::new();
        assert_eq!(watch.look(1_000, [slot(7, 1_000, 1_000), None], none), [None, None]);
        assert_eq!(watch.look(1_050, [None, None], none), [None, None]);
        assert_eq!(watch.look(4_000, [slot(7, 4_000, 4_000), None], none), [None, None]);
        assert_eq!(watch.look(8_950, [slot(7, 4_000, 8_950), None], none), [None, None]);
        assert_eq!(watch.look(9_000, [slot(7, 4_000, 9_000), None], none), [Some(7), None]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn an_address_knocked_long_ago_past_the_wrap_is_never_kept() {
        let none = |_: u32| false;
        // Seen at its knock, then not looked at for 69 s: its stamp now reads 3.5 s, but the watch
        // kept its knock's time, and it goes.
        let mut watch = KnockWatch::new();
        assert_eq!(watch.look(1_000, [slot(7, 1_000, 1_000), None], none), [None, None]);
        let late = 70_000;
        assert!(slot(7, 1_000, late).is_some_and(|(_, age)| u64::from(age) < KNOCK_FINISH_MS), "the stamp has wrapped");
        assert_eq!(watch.look(late, [slot(7, 1_000, late), None], none), [Some(7), None]);
        // First seen after a look-away too long to trust any stamp: off at once, whatever it reads.
        let mut watch = KnockWatch::new();
        assert_eq!(watch.look(0, [None, None], none), [None, None]);
        assert_eq!(watch.look(late, [slot(7, 1_000, late), None], none), [Some(7), None]);
        // At the very first look, the link's start is the last look.
        let mut watch = KnockWatch::new();
        assert_eq!(watch.look(late, [slot(7, 1_000, late), None], none), [Some(7), None]);
        // Every stamp age, after every look-away from 0 to 70 s: never kept 5 s past its knock.
        for away in (0..=70_000u64).step_by(250) {
            for knocked in [0u64, 100, away / 2, away] {
                let mut watch = KnockWatch::new();
                watch.look(knocked.min(away), [None, None], none);
                let now = away.max(knocked) + 1;
                let off = watch.look(now, [slot(7, knocked, now), None], none);
                let kept = off == [None, None];
                assert!(!kept || now - knocked < KNOCK_FINISH_MS, "kept at {now}, knocked at {knocked}");
            }
        }
        // Even the path is not kept when its stamp can't be read and the watch never saw it.
        let mut watch = KnockWatch::new();
        assert_eq!(watch.look(late, [slot(7, 1_000, late), None], |_: u32| true), [Some(7), None]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_gate_is_shut_while_the_path_is_heard_and_opens_after_5_s_of_silence() {
        // Before the link is up: as the answer left it.
        for shut in [false, true] {
            assert_eq!(gate_move(false, shut, 9_000, 0), GateMove::Stay);
        }
        // Up and heard: shut, and kept shut.
        assert_eq!(gate_move(true, false, 1_000, 1_000), GateMove::Shut);
        assert_eq!(gate_move(true, true, 1_000 + PATH_SILENCE_MS - 1, 1_000), GateMove::Stay);
        // 5 s of silence: open again; it stays open while the silence lasts.
        assert_eq!(gate_move(true, true, 1_000 + PATH_SILENCE_MS, 1_000), GateMove::OpenAgain);
        assert_eq!(gate_move(true, false, 60_000, 1_000), GateMove::Stay);
        // Heard again: shut again.
        assert_eq!(gate_move(true, false, 60_000, 59_990), GateMove::Shut);
        // A time from before the last hearing reads as heard now.
        assert_eq!(gate_move(true, true, 500, 1_000), GateMove::Stay);
    }

    #[test]
    fn key_frames_are_at_least_500_ms_apart() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut limiter = KeyframeLimiter::default();
        assert!(limiter.allow(at(0)));
        assert!(!limiter.allow(at(499)));
        assert!(limiter.allow(at(500)));
        assert!(!limiter.allow(at(600)));
        assert!(limiter.allow(at(1000)));
    }

    #[test]
    fn keyframe_limiter_says_when_next() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut limiter = KeyframeLimiter::default();
        assert_eq!(limiter.next_allowed(), None, "nothing made yet: any time");
        assert!(limiter.allow(at(100)));
        assert_eq!(limiter.next_allowed(), Some(at(600)));
        // A refused key frame doesn't move the time.
        assert!(!limiter.allow(at(400)));
        assert_eq!(limiter.next_allowed(), Some(at(600)));
        assert!(limiter.allow(at(600)));
        assert_eq!(limiter.next_allowed(), Some(at(1100)));
    }

    #[test]
    fn worth_changing_holds_while_far_under_target() {
        assert_eq!(HOLD_FACTOR, 2);
        // A still screen: the stream sends far less than either target, so the encoder is left alone.
        assert!(!worth_changing(0, 12_750_000, 20_000_000));
        assert!(!worth_changing(1_000_000, 12_750_000, 20_000_000));
        assert!(!worth_changing(6_374_999, 12_750_000, 20_000_000));
        // Half of the smaller target or more: the change goes through.
        assert!(worth_changing(6_375_000, 12_750_000, 20_000_000));
        assert!(worth_changing(12_000_000, 12_750_000, 20_000_000));
        // Going down counts the same way, against the new, smaller target.
        assert!(!worth_changing(1_499_999, 20_000_000, 3_000_000));
        assert!(worth_changing(1_500_000, 20_000_000, 3_000_000));
        // No overflow at the top.
        assert!(worth_changing(u64::MAX, MAX_TARGET, MAX_TARGET));
    }

    #[test]
    fn the_encoder_gets_a_new_bitrate_at_most_once_a_second() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut steps = BitrateSteps::new(12_750_000);
        assert_eq!(steps.next(12_900_000, at(0)), None); // Moved by less than 250 kb/s.
        assert_eq!(steps.next(13_000_000, at(0)), Some(13_000_000));
        assert_eq!(steps.next(14_000_000, at(500)), None); // Too soon.
        assert_eq!(steps.next(14_000_000, at(1000)), Some(14_000_000));
        assert_eq!(steps.next(3_000_000, at(2000)), Some(3_000_000));
        assert_eq!(steps.next(3_100_000, at(5000)), None);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_development_port_is_below_the_installed_range() {
        assert!(DEV_FORWARD_PORT < INSTALLED_PORT_LOWEST);
        assert!(!(INSTALLED_PORT_LOWEST..=INSTALLED_PORT_HIGHEST).contains(&DEV_FORWARD_PORT));
        assert_eq!((INSTALLED_PORT_LOWEST, INSTALLED_PORT_HIGHEST), (20_000, 49_151));
    }

    /// The forwarded socket binds only on one of the link's own home addresses, as read now: the
    /// development link's 127.0.0.1, or the installed link's private ones. Any address, another
    /// loopback one, a private one not listed and public ones are refused.
    #[test]
    fn the_forward_binds_only_on_a_listed_home_address() {
        let home = Ipv4Addr::new(192, 168, 7, 20);
        let listed = [Ipv4Addr::LOCALHOST, home];
        assert!(forward_bind_allowed(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 18_490), &listed));
        assert!(forward_bind_allowed(SocketAddrV4::new(home, 30_000), &listed));
        let refused = [
            Ipv4Addr::new(127, 0, 0, 2),
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::new(192, 168, 7, 21),
            PRIVATE_BLOCKS[2].0,
            Ipv4Addr::new(192, 0, 2, 7),
            Ipv4Addr::new(9, 9, 9, 9),
        ];
        for address in refused {
            assert!(!forward_bind_allowed(SocketAddrV4::new(address, 30_000), &listed), "{address}");
        }
        // With no home address read, nothing binds.
        assert!(!forward_bind_allowed(SocketAddrV4::new(home, 30_000), &[]));
    }

    /// Rule 3: with homes, a home socket's packet goes to or comes from its adapter's own network
    /// only, and the address rule still holds; with none, the rule alone.
    #[test]
    fn a_home_socket_keeps_to_its_own_home() {
        let home = HomeNet::of(Ipv4Addr::new(192, 168, 7, 20), 24, &[]).expect("a home");
        let same = IpAddr::V4(Ipv4Addr::new(192, 168, 7, 99));
        let other = IpAddr::V4(Ipv4Addr::new(192, 168, 8, 99));
        let public = IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9));
        assert!(home_allows(AddressRule::Private, Some(&home), same));
        assert!(!home_allows(AddressRule::Private, Some(&home), other));
        assert!(!home_allows(AddressRule::Private, Some(&home), public));
        assert!(home_allows(AddressRule::Private, None, other));
        assert!(!home_allows(AddressRule::Private, None, public));
    }

    /// An offer's text with a home line, the forwarded socket's host line and the outside line, as
    /// the library writes them. Documentation addresses stand for the outside; nothing is sent.
    #[cfg(feature = "dev")]
    fn offer_with(home: &str, forwarded: &str, outside: &str) -> String {
        format!(
            concat!(
                "v=0\r\n",
                "a=ice-ufrag:abcd\r\n",
                "a=candidate:1 1 udp 2130706175 {} typ host\r\n",
                "a=candidate:2 1 udp 2130706174 {} typ host\r\n",
                "a=candidate:3 1 udp 1694498559 {} typ srflx raddr 0.0.0.0 rport 0\r\n",
                "a=end-of-candidates\r\n",
            ),
            home, forwarded, outside
        )
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_offer_keeps_the_outside_line_and_never_the_forwarded_sockets_own() {
        let own = SocketAddrV4::new(Ipv4Addr::LOCALHOST, DEV_FORWARD_PORT);
        let outside = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 7), DEV_FORWARD_PORT);
        let sdp = offer_with("127.0.0.1 50001", "127.0.0.1 18490", "192.0.2.7 18490");
        let kept = forward_lines_kept(&sdp, own, outside);
        assert_eq!(kept, sdp.replace("a=candidate:2 1 udp 2130706174 127.0.0.1 18490 typ host\r\n", ""));
        // A line that names the forwarded socket only as its related address goes too.
        let related = "a=candidate:4 1 udp 1 192.0.2.8 18490 typ srflx raddr 127.0.0.1 rport 18490\r\n";
        let kept = forward_lines_kept(&format!("{sdp}{related}"), own, outside);
        assert!(!kept.contains("raddr 127.0.0.1 rport 18490"), "{kept}");
        assert!(kept.contains("192.0.2.7 18490 typ srflx"), "{kept}");
    }

    // ---- Stage 3, build step 2, Part H: the modes and the cap (reading 16) ----

    const MODES: [AwayMode; 3] = [AwayMode::Saver, AwayMode::Normal, AwayMode::Full];

    #[test]
    fn the_three_modes_have_their_word_their_cap_and_their_pictures() {
        for (mode, word, cap, fps) in
            [(AwayMode::Saver, "saver", 2_000_000, 30), (AwayMode::Normal, "normal", 6_000_000, 60), (AwayMode::Full, "full", 40_000_000, 60)]
        {
            assert_eq!(mode.word(), word);
            assert_eq!(AwayMode::read(word), Some(mode));
            assert_eq!((mode.cap_bps(), mode.fps()), (cap, fps), "{word}");
        }
        // Only the three words, as the page writes them.
        for word in ["", "Saver", "SAVER", " saver", "saver ", "ultra", "home", "max"] {
            assert_eq!(AwayMode::read(word), None, "{word:?}");
        }
        // Full's cap is today's top.
        assert_eq!(AwayMode::Full.cap_bps(), MAX_TARGET);
    }

    #[test]
    fn the_away_target_is_85_percent_between_the_floor_and_the_cap() {
        assert_eq!((AWAY_FLOOR, AWAY_START_TARGET), (500_000, 1_500_000));
        // The start, in every mode: the estimate whose 85 % is 1.5 Mb/s.
        for mode in MODES {
            assert_eq!(away_target(AWAY_START_ESTIMATE, mode), AWAY_START_TARGET, "{mode:?}");
        }
        // Estimate, then the target in Saver, Normal and Full: 85 %, from 0.5 Mb/s, at most 85 % of the cap.
        for (estimate, saver, normal, full) in [
            (0, 500_000, 500_000, 500_000),
            (500_000, 500_000, 500_000, 500_000),
            (588_235, 500_000, 500_000, 500_000),
            (1_000_000, 850_000, 850_000, 850_000),
            (2_000_000, 1_700_000, 1_700_000, 1_700_000),
            (3_000_000, 1_700_000, 2_550_000, 2_550_000),
            (10_000_000, 1_700_000, 5_100_000, 8_500_000),
            (50_000_000, 1_700_000, 5_100_000, 34_000_000),
            (u64::MAX, 1_700_000, 5_100_000, 34_000_000),
        ] {
            let got = MODES.map(|mode| away_target(estimate, mode));
            assert_eq!(got, [saver, normal, full], "{estimate}");
        }
        // Home is today's: from 3 Mb/s, up to 40.
        assert_eq!((target_bitrate(1_000_000), target_bitrate(u64::MAX)), (MIN_TARGET, MAX_TARGET));
    }

    #[test]
    fn the_search_for_room_stops_at_the_cap() {
        for mode in MODES {
            let top = mode.cap_bps() / 100 * 85;
            assert_eq!(away_search(mode), u64::from(mode.cap_bps()), "{mode:?}");
            // At the top of the search the target is at its top, and just under it not: no room is
            // looked for that the pictures would not use.
            assert_eq!(away_target(away_search(mode), mode), top, "{mode:?}");
            assert!(away_target(away_search(mode) - 1, mode) < top, "{mode:?}");
        }
        // Away never looks as high as home.
        assert!(away_search(AwayMode::Full) < DESIRED_ESTIMATE);
    }

    /// The made-up clock of a cap test.
    fn clock() -> impl Fn(u64) -> Instant {
        let start = Instant::now();
        move |ms| start + Duration::from_millis(ms)
    }

    const PICTURE: PacketClass = PacketClass::PictureAndReports;

    #[test]
    fn the_cap_holds_with_resends_and_filler_counted() {
        let at = clock();
        // Saver: 2 Mb/s, 250,000 bytes in a second. A picture's packet, a resend and the link's
        // filler are all of one class: each byte of them counts the same.
        let mut cap = Cap::new(AwayMode::Saver);
        let mut sent = 0;
        for packet in 0..600u64 {
            let size = match packet % 3 {
                0 => 1_200, // a picture's packet
                1 => 1_200, // its resend
                _ => 255,   // filler
            };
            if cap.goes(PICTURE, size, at(packet)) {
                sent += size;
            }
        }
        // The filler fills the second to less than one filler packet from the cap.
        assert!(sent <= 250_000 && sent > 250_000 - 255, "{sent}");
        // Over the cap, dropped: a filler packet too.
        assert!(!cap.goes(PICTURE, 255, at(700)));
        // To the byte: a second of exactly the cap goes, one byte more does not.
        let mut cap = Cap::new(AwayMode::Saver);
        assert!(cap.goes(PICTURE, 249_999, at(0)));
        assert!(cap.goes(PICTURE, 1, at(1)));
        assert!(!cap.goes(PICTURE, 1, at(2)));
        // Each mode by its own cap.
        for mode in MODES {
            let second = mode.cap_bps() as usize / 8;
            let mut cap = Cap::new(mode);
            assert!(cap.goes(PICTURE, second, at(0)), "{mode:?}");
            assert!(!cap.goes(PICTURE, 1, at(10)), "{mode:?}");
        }
    }

    #[test]
    fn link_checks_and_the_channel_pass_a_full_second() {
        let at = clock();
        let mut cap = Cap::new(AwayMode::Saver);
        assert!(cap.goes(PICTURE, 250_000, at(0)));
        assert!(!cap.goes(PICTURE, 1, at(10)));
        // However full the second, link checks and the encrypted channel go.
        for ms in [20, 500, 999] {
            assert!(cap.goes(PacketClass::LinkCheck, 100, at(ms)), "{ms}");
            assert!(cap.goes(PacketClass::Channel, 1_200, at(ms)), "{ms}");
        }
        // They are counted too: early in a second they leave less room for the pictures.
        let mut cap = Cap::new(AwayMode::Saver);
        assert!(cap.goes(PacketClass::Channel, 100_000, at(0)));
        assert!(cap.goes(PacketClass::LinkCheck, 50_000, at(1)));
        assert!(!cap.goes(PICTURE, 100_001, at(2)));
        assert!(cap.goes(PICTURE, 100_000, at(3)));
        assert!(!cap.goes(PICTURE, 1, at(4)));
    }

    #[test]
    fn the_next_second_is_free() {
        let at = clock();
        let mut cap = Cap::new(AwayMode::Saver);
        assert!(cap.goes(PICTURE, 250_000, at(0)));
        assert!(!cap.goes(PICTURE, 1, at(999)));
        // A second after its first packet, a new second: the whole cap again.
        assert!(cap.goes(PICTURE, 250_000, at(1_000)));
        assert!(!cap.goes(PICTURE, 1, at(1_999)));
        // After a quiet spell the next second starts with the next packet.
        assert!(cap.goes(PICTURE, 250_000, at(5_500)));
        assert!(!cap.goes(PICTURE, 1, at(6_499)));
        assert!(cap.goes(PICTURE, 1, at(6_500)));
        // A new mode counts from what the second sent already.
        let mut cap = Cap::new(AwayMode::Saver);
        assert!(cap.goes(PICTURE, 250_000, at(0)));
        cap.set(AwayMode::Normal);
        assert!(cap.goes(PICTURE, 500_000, at(10)));
        assert!(!cap.goes(PICTURE, 1, at(20)));
        cap.set(AwayMode::Saver);
        assert!(!cap.goes(PICTURE, 1, at(30)));
        assert!(cap.goes(PICTURE, 250_000, at(1_010)));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn on_loopback_the_forwarded_line_is_the_outside_line_and_stays() {
        let own = SocketAddrV4::new(Ipv4Addr::LOCALHOST, DEV_FORWARD_PORT);
        let sdp = offer_with("127.0.0.1 50001", "127.0.0.1 18490", "127.0.0.1 18490");
        assert_eq!(forward_lines_kept(&sdp, own, own), sdp);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_home_lines_are_kept_as_they_are() {
        let own = SocketAddrV4::new(Ipv4Addr::LOCALHOST, DEV_FORWARD_PORT);
        let outside = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 7), DEV_FORWARD_PORT);
        // The same address on another port is a home socket's, and stays; so do the other lines.
        let sdp = offer_with("127.0.0.1 18491", "127.0.0.1 18490", "192.0.2.7 18490");
        let kept = forward_lines_kept(&sdp, own, outside);
        for line in sdp.lines().filter(|line| !line.contains("127.0.0.1 18490")) {
            assert!(kept.lines().any(|kept| kept == line), "{line}");
        }
        assert_eq!(kept.lines().count(), sdp.lines().count() - 1);
    }
}
