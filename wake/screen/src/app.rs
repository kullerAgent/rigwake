//! The program: start-up, the session thread that turns everything that happens into the
//! session's events and does what its actions say, and the way out.
//!
//! The core path, the same in both builds that have a core: no window of any kind in this
//! process. The tray is a face program and the questions an ask program, each reached by its
//! pipes and started through the build's one `Starter`. The "session" thread owns the session,
//! the keys, the store and the handles of the running session's link and video; everything the
//! other threads hear comes to it as a `Note` on one channel. What differs between the two builds
//! is decided once, in `AppConfig` and the starter; everything else is the same code.
//!
//! Spec: "Program", "Session start", "Tray"; full access: "Architecture".

use std::collections::VecDeque;
use std::io;
use std::net::Ipv4Addr;
#[cfg(any(feature = "dev", feature = "inject"))]
use std::net::SocketAddrV4;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
#[cfg(any(feature = "dev", feature = "inject"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
// The single-instance lock's, which only a build with no core of the system's takes (`Instance`).
#[cfg(not(feature = "inject"))]
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, HANDLE, WIN32_ERROR};
#[cfg(not(feature = "inject"))]
use windows::Win32::System::Threading::CreateMutexW;
#[cfg(not(feature = "inject"))]
use windows::core::PCWSTR;

use crate::account::{self, AccountId, Who};
use crate::awake::Awake;
use crate::bond::{self, Holds, Keep, Made, MemoryKeep, Removed};
use crate::folder::Checked;
#[cfg(feature = "inject")]
use crate::folder;
#[cfg(feature = "inject")]
use crate::local;
use crate::mode::Mode;
use crate::service;
use crate::channel::{self, HelperMessage, Showing, Src};
use crate::control::{ControlSetup, Forms, HotkeyOrder, InputEnd, InputOrder, KillSwitch, StopBy};
use crate::desk::{Desk, MakeMover};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::desk::{Feed, Look, Told};
#[cfg(feature = "dev")]
use crate::desk::{DeskName, Watch};
use crate::input::gate::{Counters, GivenUp, Reach};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::input::gate::LockPress;
#[cfg(feature = "inject")]
use crate::input::inject::RealSink;
#[cfg(feature = "dev")]
use crate::input::keys::LockKey;
#[cfg(feature = "dev")]
use crate::input::model::{self, Front};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::input::sink::InputSink;
use crate::input::target::{self, Started};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::input::thread as input_thread;
use crate::input::thread::{EndLines, FromInput, InputThread, ToInput};
use crate::crypto::CryptoError;
use crate::envelope::{self, Down, Form, Keys, NoReason, Remembered, SealError, Sid, Up, Way};
use crate::away;
use crate::link::addresses::{Adapter, adapters, pick};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::link::addresses::pick_homes;
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::link::outside::{Kept, OutsideRule, Used, Why};
use crate::link::policy::{AddressRule, ForwardWhy, HomeNet, SILENCE_LIMIT, START_ESTIMATE, target_bitrate};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::link::policy::{Door, KnockFrom, forward_bind_allowed};
#[cfg(feature = "dev")]
use crate::link::policy::DEV_FORWARD_PORT;
use crate::link::rtc::{self, Forward, FromLink, LinkCounters, LinkCredentials, LinkHandle, LinkOptions, ToLink};
use crate::log::{Log, LogLine, install_panic_hook, narrow_line};
#[cfg(feature = "dev")]
use crate::pairing;
use crate::pairing::{Loaded, Pairing, Watcher};
use crate::parts::{FromFace, NoticeKind, Question, SessionNews, ToAsk, ToFace, View};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::parts::{self, FromAsk};
use crate::session::{
    Action, CONNECT_WAIT, Event, Now, PAUSE_LIMIT, PREPARE_WAIT, PublishFailure, Session, SessionConfig, Totals,
    VideoOrder,
};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::signal::ask;
use crate::signal::budget::{Budget, Counts};
use crate::signal::listener::{DEAD_AFTER, Heard, ListenOptions, Listener};
use crate::signal::ntfy::{self, Base, Channel, NtfyError, parse_base};
use crate::stopkey::{self, StopDesk, StopNote};
#[cfg(feature = "dev")]
use crate::stopkey::StopKeys;
use crate::store::{FileKeep, Found, State, Store};
use crate::timer::{self, Keeper, WakeTimer, Want};
use crate::tray::{self, AllowItem, Icon, TrayView};
#[cfg(test)]
use crate::tray::UiEvent;
use crate::video::VideoCommand;
use crate::video::source::make_dpi_aware;
use crate::video::worker::{self, SourceKind, VideoCounters, VideoEvent, VideoStart};

/// The installed helper's single-instance name, its ntfy server, and its frame rate. The
/// one check against the real ntfy uses the same server.
const INSTANCE: &str = "Local\\RigWakeScreen";
pub const NTFY: &str = "https://ntfy.sh";
const FPS: u32 = 60;
/// The development build's own single-instance name, the local stand-in for ntfy, and the
/// channel its test commands come on.
#[cfg(feature = "dev")]
const DEV_INSTANCE: &str = "Local\\RigWakeScreen-dev";
#[cfg(feature = "dev")]
const DEV_NTFY: &str = "http://127.0.0.1:5178/dev-ntfy";
#[cfg(feature = "dev")]
const TEST_CHANNEL: &str = "rws-dev-test";

/// What `hello` says the helper's version is.
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The session thread looks at the clock at least this often.
const MOST_WAIT: Duration = Duration::from_secs(1);
/// How often the pairing file is looked at.
const POLL_EVERY: Duration = Duration::from_secs(2);
/// On the way out: how long the link has to say it closed and the video that it ended.
const END_WAIT: Duration = Duration::from_secs(1);
/// On the way out: how long the input thread has to release all and end.
const QUIT_WAIT: Duration = Duration::from_secs(1);
/// On the way out: how long the log has to write its last lines.
const LOG_WAIT: Duration = Duration::from_secs(1);

/// Where the pairing comes from.
pub enum PairingSource {
    /// screen-pairing.bin, which RigWake Setup writes; watched for changes.
    File,
    /// The fixed development bond (from build step 2; the development code before it).
    #[cfg(feature = "dev")]
    Development,
}

/// Which addresses the link offers, and so which ones it may talk to.
pub enum AddressSource {
    /// The PC's local network addresses; the private blocks only.
    LocalNetwork,
    /// 127.0.0.1 only.
    #[cfg(feature = "dev")]
    Loopback,
}

impl AddressSource {
    /// The rule the link keeps to.
    pub fn rule(&self) -> AddressRule {
        match self {
            AddressSource::LocalNetwork => AddressRule::Private,
            #[cfg(feature = "dev")]
            AddressSource::Loopback => AddressRule::Loopback,
        }
    }

    /// The addresses to offer, looked up when a link starts.
    pub fn list(&self) -> io::Result<Vec<Ipv4Addr>> {
        self.list_from(&local_adapters)
    }

    /// `list`, with Windows' adapter read given as a function, for the tests.
    fn list_from(&self, adapters: &Adapters<'_>) -> io::Result<Vec<Ipv4Addr>> {
        match self {
            AddressSource::LocalNetwork => Ok(pick(&adapters()?)),
            #[cfg(feature = "dev")]
            AddressSource::Loopback => {
                let _ = adapters;
                Ok(vec![Ipv4Addr::LOCALHOST])
            }
        }
    }
}

/// Windows' adapter read, as a function a test can stand in for.
type Adapters<'a> = dyn Fn() -> io::Result<Vec<Adapter>> + 'a;

/// The real adapter read.
fn local_adapters() -> io::Result<Vec<Adapter>> {
    adapters()
}

/// Stage 3: how the away path is reached (the step 2 plan's reading 2). Whether away is on is the
/// switch's state, Allow away from home, kept in screen-away.json and told to the session; this
/// says what an away session uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwaySource {
    /// Never away: no forwarded socket, no outside request, every form 2 offer says `"away":false`.
    /// Only a build with neither feature has it.
    Never,
    /// The switch, in both programs that run, with the one value that differs between them.
    #[cfg(any(feature = "dev", feature = "inject"))]
    Switch(AwayRules),
}

/// The away path's rules: the one thing the two programs do differently on it, each made here.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwayRules {
    /// The installed program: the site's own function at its fixed host, one public outside
    /// address, knocks from public addresses only, the port and the home address of
    /// screen-port.json, and each home socket kept to its own adapter's home (rule 3).
    Installed,
    /// The development program: the loopback rules (rule 15), the ask's stand-in, the
    /// forwarded socket on 127.0.0.1 at its own fixed port.
    #[cfg(feature = "dev")]
    Development,
}

/// Where a ticked link's forwarded socket goes, or why it has none (reading 5).
#[cfg(any(feature = "dev", feature = "inject"))]
type ForwardBind = Result<SocketAddrV4, ForwardWhy>;

#[cfg(any(feature = "dev", feature = "inject"))]
impl AwayRules {
    /// Where the outside address is asked: by `https` at the site's fixed host, or the stand-in.
    fn outside_base(self) -> Option<Base> {
        match self {
            AwayRules::Installed => parse_base(ask::SITE_OUTSIDE).ok(),
            #[cfg(feature = "dev")]
            AwayRules::Development => parse_base(ask::DEV_OUTSIDE).ok(),
        }
    }

    /// The rule the outside address's answer keeps to.
    fn outside_rule(self) -> OutsideRule {
        match self {
            AwayRules::Installed => OutsideRule::Public,
            #[cfg(feature = "dev")]
            AwayRules::Development => OutsideRule::Loopback,
        }
    }

    /// Who may knock on the forwarded socket offered under `outside`.
    fn knock_from(self, outside: Ipv4Addr) -> KnockFrom {
        match self {
            AwayRules::Installed => KnockFrom::Public(outside),
            #[cfg(feature = "dev")]
            AwayRules::Development => KnockFrom::Loopback,
        }
    }

    /// Where the forwarded socket binds, among the link's home `addresses` read now: the installed
    /// program reads screen-port.json at each away start (so a new port needs no restart), the
    /// development one has its fixed loopback port. Why not, in one word.
    fn forward_bind(self, store: &Store, addresses: &[Ipv4Addr]) -> ForwardBind {
        let bind = match self {
            AwayRules::Installed => {
                let file = store.read_port().ok_or(ForwardWhy::File)?;
                SocketAddrV4::new(file.home, file.port)
            }
            #[cfg(feature = "dev")]
            AwayRules::Development => SocketAddrV4::new(Ipv4Addr::LOCALHOST, DEV_FORWARD_PORT),
        };
        if forward_bind_allowed(bind, addresses) { Ok(bind) } else { Err(ForwardWhy::Address) }
    }

    /// Whether a ticked link keeps each home socket to its own adapter's home (rule 3). The
    /// development link keeps its loopback rule (rule 15).
    fn homes(self) -> bool {
        match self {
            AwayRules::Installed => true,
            #[cfg(feature = "dev")]
            AwayRules::Development => false,
        }
    }

    /// A new away code, made only after the away question's answer (reading 8): six digits from the
    /// system's random source in the installed program. The development program's is fixed, drawn
    /// from its own text, so a test can type it. None when the random source failed.
    fn away_code(self) -> Option<away::AwayCode> {
        match self {
            AwayRules::Installed => away::AwayCode::make(&mut |out| crate::crypto::random(out).is_ok()),
            #[cfg(feature = "dev")]
            AwayRules::Development => crate::crypto::sha256(std::hint::black_box(DEV_CODE_TEXT))
                .ok()
                .and_then(|hash| away::AwayCode::from_draw([0, hash[0], hash[1], hash[2]])),
        }
    }
}

/// The text the development program's fixed away code is drawn from (reading 8). Read through
/// `black_box`, so it stays in the development program, where the fence looks for it.
#[cfg(feature = "dev")]
const DEV_CODE_TEXT: &[u8] = b"rigwake screen development away code";

/// What a link starts with, beside its counters and its name and password: the home addresses,
/// the rule, rule 3's homes and the forwarded socket, made from the switch and what is read now.
#[derive(Debug, PartialEq)]
struct LinkPlan {
    addresses: Vec<Ipv4Addr>,
    rule: AddressRule,
    homes: Vec<HomeNet>,
    forward: Option<Forward>,
    /// Why a link that was to have a forwarded socket has none.
    problem: Option<ForwardWhy>,
}

/// The link's plan (rules 1, 3 and 5; readings 5 and 6). Unticked, or with Never: today's link,
/// the address rule alone, no forward. Ticked: in the installed program each home address with its
/// adapter's home only (an address whose adapter makes no home is left out, so the link fails
/// closed), and with an outside address the forwarded socket on the port file's home address if the
/// adapters list it now. `adapters` is Windows' adapter read, given as a function for the tests.
fn link_plan(
    addresses: &AddressSource,
    away: AwaySource,
    ticked: bool,
    outside: Option<Ipv4Addr>,
    store: &Store,
    adapters: &Adapters<'_>,
) -> io::Result<LinkPlan> {
    let rule = addresses.rule();
    #[cfg(not(any(feature = "dev", feature = "inject")))]
    {
        let _ = (away, ticked, outside, store);
        Ok(LinkPlan { addresses: addresses.list_from(adapters)?, rule, homes: Vec::new(), forward: None, problem: None })
    }
    #[cfg(any(feature = "dev", feature = "inject"))]
    {
        let rules = match away {
            AwaySource::Switch(rules) if ticked => rules,
            _ => {
                let _ = (outside, store);
                let list = addresses.list_from(adapters)?;
                return Ok(LinkPlan { addresses: list, rule, homes: Vec::new(), forward: None, problem: None });
            }
        };
        let (list, homes) = home_sockets(addresses, rules, adapters)?;
        let mut plan = LinkPlan { addresses: list, rule, homes, forward: None, problem: None };
        if let Some(outside) = outside {
            match rules.forward_bind(store, &plan.addresses) {
                Ok(bind) => plan.forward = Some(Forward { bind, outside, knock_from: rules.knock_from(outside) }),
                Err(why) => plan.problem = Some(why),
            }
        }
        Ok(plan)
    }
}

/// A ticked link's home sockets: with the installed rules each private address with its own
/// adapter's home (an address whose adapter makes none is left out); with the development rules the
/// address source's list, with no homes.
#[cfg(any(feature = "dev", feature = "inject"))]
fn home_sockets(addresses: &AddressSource, rules: AwayRules, adapters: &Adapters<'_>) -> io::Result<(Vec<Ipv4Addr>, Vec<HomeNet>)> {
    if !rules.homes() {
        return Ok((addresses.list_from(adapters)?, Vec::new()));
    }
    Ok(pick_homes(&adapters()?).into_iter().filter_map(|(address, home)| Some((address, home?))).unzip())
}

/// The `forward` line of a link that gets no forwarded socket, and why in one word. No address, no
/// port.
#[cfg(any(feature = "dev", feature = "inject"))]
fn forward_problem_line(number: u64, why: ForwardWhy) -> LogLine {
    line("forward", vec![("session", number.into()), ("ok", false.into()), ("why", why.word().into())])
}

/// The switch at the core's start (reading 9): the away file of the pairing held, ticked while its
/// end time has not come. Another pairing's files, or any with no pairing, are deleted; a missing or
/// unreadable file is unticked. A tick whose end time has come is unticked in the file, its code
/// file goes, and the line for the log says so. With Never nothing is read.
fn away_at_start(store: &Store, away: AwaySource, id: Option<&str>, now_unix: u64) -> (bool, Option<LogLine>) {
    if away == AwaySource::Never {
        return (false, None);
    }
    let record = store.away_for(id);
    if !record.on {
        return (false, None);
    }
    if record.until == 0 || now_unix < record.until {
        return (true, None);
    }
    // The end time came while the core was down.
    if let Some(id) = id {
        let _ = store.write_away(id, &away::Record { on: false, until: 0, ..record });
    }
    store.delete_away_code();
    (false, Some(line("away", vec![("on", false.into()), ("by", "end_time".into())])))
}

/// The Timer's times at the core's start and at a new pairing: those of the pairing held, by its
/// file, else none. A file that can't be read is left as it is, and the line for the log says so.
/// `unsure`: the pairing file is there and can't be used now, so the times are left for when it can be.
fn timer_at_start(store: &Store, id: Option<&str>, unsure: bool) -> (timer::Kept, Option<LogLine>) {
    if unsure {
        return (timer::Kept::default(), None);
    }
    match store.timer_for(id) {
        Found::Ours(kept) => (kept, None),
        Found::Missing | Found::Stale => (timer::Kept::default(), None),
        Found::Unusable => (timer::Kept::default(), Some(line("timer_unread", vec![]))),
    }
}

/// What the Timer does outside itself, for one call: the file of the pairing held, the log, and
/// Windows' wake timer.
struct TimerPlace<'a> {
    store: &'a Store,
    id: Option<&'a str>,
    log: &'a Log,
    wake: &'a mut WakeTimer,
}

impl timer::Place for TimerPlace<'_> {
    fn keep(&mut self, kept: &timer::Kept) -> bool {
        // With no pairing held no message opens, so nothing is there to keep.
        let Some(id) = self.id else { return false };
        match self.store.write_timer(id, kept) {
            Ok(()) => true,
            Err(error) => {
                self.log.line(&unsaved_line("timer", &error));
                false
            }
        }
    }

    fn log(&mut self, line: LogLine) {
        self.log.line(&line);
    }

    fn wake_at(&mut self, at: Option<u64>) -> Result<(), u32> {
        self.wake.set(at)
    }

    fn rang(&mut self, now: u64) -> bool {
        self.wake.rang(now)
    }
}

/// Stage 3, reading 7: the away question was answered. `code` was made only now; it is written to
/// the code file, and the away file of pairing `id` says off, so the tick doesn't stand yet. A new
/// code clears both counts (reading 9, as `away::Away` does); the owed lock and the last try stay.
/// The digits for the code's
/// window, only to go over the ask's pipe; or, when no code was made or a file couldn't be written,
/// the line for the log, the code file gone and no window.
#[cfg(any(feature = "dev", feature = "inject"))]
fn given_away(store: &Store, id: &str, code: Option<away::AwayCode>) -> Result<parts::Digits, LogLine> {
    let Some(code) = code else {
        return Err(line("away", vec![("on", false.into()), ("by", "ask".into()), ("why", "no_code".into())]));
    };
    let record = away::Record { on: false, until: 0, row: 0, all: 0, ..store.away_for(Some(id)) };
    let written = store.write_away_code(&code).and_then(|()| store.write_away(id, &record));
    if let Err(error) = written {
        store.delete_away_code();
        return Err(error_line("away_write_failed", vec![], &error));
    }
    Ok(parts::Digits::of_away(&code))
}

/// Stage 3, reading 7: the away code's window said shown, so the tick stands: the away file of
/// pairing `id` says on, until the answer's end time from `now_unix` (0: until the untick), its
/// counts kept. The log's line and the end time; or, when the file couldn't be written, the line for
/// the log, and the switch stays off.
#[cfg(any(feature = "dev", feature = "inject"))]
fn shown_away(store: &Store, id: &str, until: away::Until, now_unix: u64) -> Result<(LogLine, u64), LogLine> {
    let end = until.end(now_unix);
    let record = away::Record { on: true, until: end, ..store.away_for(Some(id)) };
    match store.write_away(id, &record) {
        Ok(()) => Ok((line("away", vec![("on", true.into()), ("by", "ask".into()), ("until", until.word().into())]), end)),
        Err(error) => {
            store.delete_away_code();
            Err(error_line("away_write_failed", vec![], &error))
        }
    }
}

/// Stage 3, reading 7: the away code's window was never shown, or was closed before it said so:
/// the code file goes, the away file says off as it did, and the log says why.
#[cfg(any(feature = "dev", feature = "inject"))]
fn not_shown_away(store: &Store) -> LogLine {
    store.delete_away_code();
    line("away", vec![("on", false.into()), ("why", "not_shown".into())])
}

/// The away record the rules start from again when Allow away from home is ticked: the file's, but
/// Lock the PC after away control ticked in `stands`, the record in memory, stays ticked, with its
/// mark, against a file that says unticked (its save failed). The safe side: the lock stays.
#[cfg(any(feature = "dev", feature = "inject"))]
fn kept_over(file: away::Record, stands: away::Record) -> away::Record {
    if file.no_lock && !stands.no_lock {
        away::Record { no_lock: false, owed: file.owed || stands.owed, ..file }
    } else {
        file
    }
}

/// The log's line when a new pairing, or none, ticked Lock the PC after away control again: it was
/// unticked (`was` false) and is ticked now. Its file is new, so nothing is left to save.
fn end_lock_back(was: bool, is: bool) -> Option<LogLine> {
    (!was && is).then(|| line("end_lock", vec![("on", true.into()), ("by", "pairing".into()), ("saved", true.into())]))
}

/// Everything the two builds do differently.
pub struct AppConfig {
    /// The single-instance name.
    pub instance: &'static str,
    /// The folder: the log, the counts, the newest `t`, the pairing file.
    pub store: Store,
    /// The ntfy server.
    pub ntfy: Base,
    pub pairing: PairingSource,
    pub addresses: AddressSource,
    /// Where the pictures come from.
    pub source: SourceKind,
    /// Start the day's count from zero, whatever was saved.
    pub counts_from_zero: bool,
    /// The log goes to standard output too.
    pub stdout: bool,
    /// The channel the test commands come on.
    #[cfg(feature = "dev")]
    pub test_channel: Option<Channel>,
    /// Stage 3: how the away path is reached.
    pub away: AwaySource,
}

impl AppConfig {
    /// The installed helper: the pairing file, the PC's local network, ntfy.sh, the desktop.
    pub fn installed() -> io::Result<AppConfig> {
        AppConfig::installed_in(Store::installed()?)
    }

    fn installed_in(store: Store) -> io::Result<AppConfig> {
        Ok(AppConfig {
            instance: INSTANCE,
            store,
            ntfy: parse_base(NTFY).map_err(io::Error::other)?,
            pairing: PairingSource::File,
            addresses: AddressSource::LocalNetwork,
            source: SourceKind::Desktop,
            counts_from_zero: false,
            stdout: false,
            #[cfg(feature = "dev")]
            test_channel: None,
            away: INSTALLED_AWAY,
        })
    }

    /// `--dev`: the fixed pairing, 127.0.0.1 only, the local stand-in for ntfy and the test
    /// pattern. The four always go together; nothing overrides one of them.
    #[cfg(feature = "dev")]
    pub fn development(noise: bool) -> io::Result<AppConfig> {
        AppConfig::development_in(Store::development()?, noise)
    }

    #[cfg(feature = "dev")]
    fn development_in(store: Store, noise: bool) -> io::Result<AppConfig> {
        Ok(AppConfig {
            instance: DEV_INSTANCE,
            store,
            ntfy: parse_base(DEV_NTFY).map_err(io::Error::other)?,
            pairing: PairingSource::Development,
            addresses: AddressSource::Loopback,
            source: SourceKind::Pattern { noise },
            counts_from_zero: true,
            stdout: true,
            test_channel: Channel::new(TEST_CHANNEL),
            away: AwaySource::Switch(AwayRules::Development),
        })
    }
}

/// The installed program's away source: the switch with the installed rules. A build with neither
/// feature has no away path.
#[cfg(any(feature = "dev", feature = "inject"))]
const INSTALLED_AWAY: AwaySource = AwaySource::Switch(AwayRules::Installed);
#[cfg(not(any(feature = "dev", feature = "inject")))]
const INSTALLED_AWAY: AwaySource = AwaySource::Never;

/// A test command, a plain line on `rws-dev-test`.
#[cfg(feature = "dev")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TestCommand {
    /// `drop <1..=60>`: the link sends and takes nothing for that many seconds.
    Drop(u64),
    /// `lock on` / `lock off`: pretend the PC is locked, or stop pretending.
    Lock(bool),
    /// `stop`: as the tray's Stop watching.
    Stop,
    /// `quit`: as the tray's Quit.
    Quit,
    /// As the tray's Allow control, ticked or unticked.
    Allow(bool),
    /// As the stop hotkey.
    ControlStop,
    /// What Windows answers at the next registration of the stop hotkey.
    Hotkey { taken: bool },
    /// `secure on` / `secure off`: a Windows permission prompt taking the screen, and gone.
    Secure(bool),
    /// What the model says has the keyboard.
    Front(Front),
    /// `chaos <loss> <reorder> <repeat>`, each 0 to 50 percent, or `chaos off`: a bad network for
    /// `inp` only.
    Chaos(Option<(u8, u8, u8)>),
    /// `reach normal` / `reach full`: what the gate lets through, from the next epoch on.
    Reach(Reach),
    /// `pause old` (true) / `pause new` (false): the page's `pause` ends the grant as helper 0.2.0
    /// does, or holds it.
    PauseOld(bool),
    /// A fresh pairing: the helper forgets its bond and is paired, not bonded, under the
    /// development code's QR key, with a fresh 10 minutes, 3 tries and 4 starts.
    BondReset,
    /// As Matches in the code window.
    BondMatches,
    /// As Doesn't match in the code window.
    BondNo,
    /// `face gone`: the face that runs now is ended, as a face that died.
    FaceGone,
    /// `face sleep`: a pretend click on the face's Stop RigWake Screen, sent to the face, whose
    /// answer comes back over the pipe as the real click's.
    FaceSleep,
    /// `wake now`: undoes Stop RigWake Screen, and lifts the hold on faces. Allow control stays
    /// unticked.
    Wake,
    /// `face freeze`: the face's window stops, as a hung one; the core ends it within 2 s.
    FaceFreeze,
    /// `face flood`: the face says more lines at once than the core reads in a second.
    FaceFlood,
    /// `face late`: the face's next `shown` comes first with an older view's number.
    FaceLate,
    /// `face close`: the face's window is asked to close, as something outside would ask it. Its
    /// answer comes back over the pipe as a real close's.
    FaceClose,
    /// `ask yes` / `ask no`: a pretend click on the ask's button, sent to the ask that is up, whose
    /// answer comes back over its pipe as a real click's would.
    Ask(parts::Button),
    /// `desktop prompt|lock|signin|normal`: the watcher sees a pretend screen, or the normal desktop
    /// again. Under normal each is the stage 2 command it stands for.
    Desktop(Desk),
    /// The core's own read of the lock says locked whatever Windows says (true), or is Windows'
    /// own answer again (false). Read at once, then each second as always.
    LockRead(bool),
    /// `move fail input|capture`, `move ok`: whether a thread's move to another desktop fails.
    Move(MoveTest),
    /// `stopkey secure none` (false) / `stopkey secure ok` (true): whether Windows gives the stop
    /// hotkey on the secure desktop at the next registrations there.
    StopKeySecure(bool),
    /// `stopkey heard`: a press of the stop hotkey on the secure desktop, if its set is held there.
    StopKeyHeard,
    /// `away off`: stage 3's stand-in for the owner's untick of Allow away from home, for the
    /// sessions that start after it. Taking away needs nothing; only an ask's answer gives (rule 9).
    AwayOff,
    /// `away ask`: a pretend click on the unticked Allow away from home, sent to the face, whose
    /// answer comes back as the real click's: it only asks. `ask day|week|open|done` then click the
    /// ask's buttons (`Ask`).
    AwayAsk,
    /// `phone far` (true) / `phone near`: the home sockets take nothing in, as for a phone away
    /// from home, from this link on. Near at every start.
    PhoneFar(bool),
    /// `knock bad`: three made-up knocks from 127.0.0.1 to the forwarded socket on 127.0.0.1.
    KnockBad,
    /// `form old` (true) / `form new`: the helper meets the page as 0.4.0 did. A form 2 start is
    /// dropped unread, hello says no `away`, and no `path` is told. New at every start.
    FormOld(bool),
    /// Stage 3, step 2, Part I: `away end`: the switch's end time is now. It unticks as the end
    /// time does.
    AwayEnd,
    /// Part I: `pass late`: the 90 s of the chain's pass are over now. The next session needs the
    /// code.
    PassLate,
    /// Part I: `still soon`: "Still there?" in 10 s and 5 s in place of 10 minutes and 60 s, until
    /// the core ends.
    StillSoon,
    /// The unlock plan, part H6: `endlock ask`: a pretend click on the ticked Lock the PC after away
    /// control, sent to the face, whose answer comes back as the real click's: it only asks, and
    /// `ask yes` then unticks.
    EndLockAsk,
    /// `endlock on`: the click on the same item unticked, which ticks it at once.
    EndLockOn,
    /// `timer clear`: a pretend click on "Clear the timer", sent to the face, whose answer comes back
    /// as the real click's.
    TimerClear,
    /// `lock opens ctrl|space|none`: the key whose press on the pretend lock picture opens the
    /// pretend PIN box, until the next such command. None at every start.
    LockOpens(Option<LockKey>),
}

/// What the `move` commands say of the next moves to another desktop. Each failure holds until
/// `move ok`. A move that failed is tried again each second, so `move ok` mends the one before.
#[cfg(feature = "dev")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MoveTest {
    /// The input thread can't move.
    FailInput,
    /// The capture can't move.
    FailCapture,
    /// Both can.
    Ok,
}

/// The test commands that stand in for what only the owner at the PC, or Windows, may do, each
/// its whole line. Read through `black_box`, so each text stays in the development program as it
/// is written here, where the fence looks for it.
#[cfg(feature = "dev")]
static STAND_INS: [(&str, TestCommand); 41] = [
    ("allow on", TestCommand::Allow(true)),
    ("allow off", TestCommand::Allow(false)),
    ("control stop", TestCommand::ControlStop),
    ("hotkey taken", TestCommand::Hotkey { taken: true }),
    ("hotkey free", TestCommand::Hotkey { taken: false }),
    ("front normal", TestCommand::Front(Front::Normal)),
    ("front admin", TestCommand::Front(Front::Admin)),
    ("front none", TestCommand::Front(Front::Nothing)),
    ("bond reset", TestCommand::BondReset),
    ("bond matches", TestCommand::BondMatches),
    ("bond no", TestCommand::BondNo),
    // The split build's face: its end, a press of its Stop RigWake Screen, and the wake after it.
    ("face gone", TestCommand::FaceGone),
    ("face sleep", TestCommand::FaceSleep),
    ("wake now", TestCommand::Wake),
    // The split build's face misbehaving: a hung window, a flood of lines, a late answer.
    ("face freeze", TestCommand::FaceFreeze),
    ("face flood", TestCommand::FaceFlood),
    ("face late", TestCommand::FaceLate),
    // Its window asked to close, which only something outside does.
    ("face close", TestCommand::FaceClose),
    // The split build's ask: a pretend click on either of its buttons.
    ("ask yes", TestCommand::Ask(parts::Button::Yes)),
    ("ask no", TestCommand::Ask(parts::Button::No)),
    // A change of the input desktop, which only Windows makes: a permission prompt, the lock
    // screen, the sign-in screen, and the normal desktop again.
    ("desktop prompt", TestCommand::Desktop(Desk::Prompt)),
    ("desktop lock", TestCommand::Desktop(Desk::Lock)),
    ("desktop signin", TestCommand::Desktop(Desk::Signin)),
    ("desktop normal", TestCommand::Desktop(Desk::Normal)),
    // The core's own read of the lock, which only Windows answers: locked, and Windows' answer again.
    ("lock read on", TestCommand::LockRead(true)),
    ("lock read off", TestCommand::LockRead(false)),
    // A thread's move to another desktop, which only Windows refuses: refused, and let through again.
    ("move fail input", TestCommand::Move(MoveTest::FailInput)),
    ("move fail capture", TestCommand::Move(MoveTest::FailCapture)),
    ("move ok", TestCommand::Move(MoveTest::Ok)),
    // The stop hotkey on the secure desktop: refused there by Windows, given again, and the owner's
    // press on it.
    ("stopkey secure none", TestCommand::StopKeySecure(false)),
    ("stopkey secure ok", TestCommand::StopKeySecure(true)),
    ("stopkey heard", TestCommand::StopKeyHeard),
    // Stage 3: the owner's untick of Allow away from home. Nothing here ticks it (rule 9).
    ("away off", TestCommand::AwayOff),
    // Stage 3, step 2: the owner's click on the unticked Allow away from home, which only asks, and
    // the away windows' buttons: 1 day, 1 week, Until I untick it, and Done.
    ("away ask", TestCommand::AwayAsk),
    ("ask day", TestCommand::Ask(parts::Button::Day)),
    ("ask week", TestCommand::Ask(parts::Button::Week)),
    ("ask open", TestCommand::Ask(parts::Button::Open)),
    ("ask done", TestCommand::Ask(parts::Button::Yes)),
    // The owner's two clicks on Lock the PC after away control: ticked it only asks, unticked it
    // ticks. Nothing here unticks it.
    ("endlock ask", TestCommand::EndLockAsk),
    ("endlock on", TestCommand::EndLockOn),
    // The owner's click on "Clear the timer".
    ("timer clear", TestCommand::TimerClear),
];

/// The development build's own test commands of fixed words, each its whole line. Read through
/// `black_box` as the stand-ins are, so each text stays in the development program as it is written
/// here, where the fence looks for it, and none is ever in the installed program.
#[cfg(feature = "dev")]
static TEST_LINES: [(&str, TestCommand); 20] = [
    ("lock on", TestCommand::Lock(true)),
    ("lock off", TestCommand::Lock(false)),
    ("secure on", TestCommand::Secure(true)),
    ("secure off", TestCommand::Secure(false)),
    ("reach normal", TestCommand::Reach(Reach::Normal)),
    ("reach full", TestCommand::Reach(Reach::Full)),
    ("pause old", TestCommand::PauseOld(true)),
    ("pause new", TestCommand::PauseOld(false)),
    ("chaos off", TestCommand::Chaos(None)),
    // Stage 3, step 1: a phone away from home, three bad knocks, and a page that meets 0.4.0.
    ("phone far", TestCommand::PhoneFar(true)),
    ("phone near", TestCommand::PhoneFar(false)),
    ("knock bad", TestCommand::KnockBad),
    ("form old", TestCommand::FormOld(true)),
    ("form new", TestCommand::FormOld(false)),
    // Stage 3, step 2, Part I: the end time now, the pass's 90 s over, "Still there?" soon.
    ("away end", TestCommand::AwayEnd),
    ("pass late", TestCommand::PassLate),
    ("still soon", TestCommand::StillSoon),
    // The unlock plan, part H6: which key's press opens the pretend PIN box.
    ("lock opens ctrl", TestCommand::LockOpens(Some(LockKey::Ctrl))),
    ("lock opens space", TestCommand::LockOpens(Some(LockKey::Space))),
    ("lock opens none", TestCommand::LockOpens(None)),
];

/// The core's reach at start in both builds that have a core: full, as the design's "Testing"
/// says, for its input thread, its control and the change of desktop alike. The development
/// build's `reach normal|full` sets it again.
#[cfg(any(feature = "dev", feature = "inject"))]
const CORE_REACH: Reach = Reach::Full;

/// The number a move to another desktop fails with where no thread was asked: no input thread, or no
/// video thread. Windows' own for "refused".
#[cfg(any(feature = "dev", feature = "inject"))]
const NOT_MOVED: u32 = 5;

/// Reads a test command: `drop <1..=60>`, `stop`, `quit`, `chaos <loss> <reorder> <repeat>`, one
/// of the lines of fixed words, or one of the stand-ins, exactly, with nothing around it but
/// the line's end.
#[cfg(feature = "dev")]
pub fn parse_test_command(line: &str) -> Option<TestCommand> {
    let line = line.trim_end_matches(['\r', '\n']);
    let mut whole = std::hint::black_box(&STAND_INS).iter().chain(std::hint::black_box(&TEST_LINES).iter());
    if let Some((_, command)) = whole.find(|(text, _)| *text == line) {
        return Some(*command);
    }
    let words: Vec<&str> = line.split(' ').collect();
    match words.as_slice() {
        ["drop", seconds] => number_in(seconds, 1, 60).map(TestCommand::Drop),
        ["stop"] => Some(TestCommand::Stop),
        ["quit"] => Some(TestCommand::Quit),
        ["chaos", loss, reorder, repeat] => {
            let percent = |word: &str| number_in(word, 0, 50).and_then(|number| u8::try_from(number).ok());
            Some(TestCommand::Chaos(Some((percent(loss)?, percent(reorder)?, percent(repeat)?))))
        }
        _ => None,
    }
}

/// A test command's number: digits only, from `least` to `most`.
#[cfg(feature = "dev")]
fn number_in(word: &str, least: u64, most: u64) -> Option<u64> {
    if word.is_empty() || !word.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    word.parse().ok().filter(|number| (least..=most).contains(number))
}

/// How the helper was started, for control. The installed core that passed its own check that it
/// runs as the system (`AsSystem`, which only `core_start` gives) and runs at full reach is the
/// system by design: stage 2's rule for a helper started as administrator is not for it, and its
/// own token is not read for it. Any other helper, the development core and a core at normal
/// reach among them, reads its own token's elevation (`read`) as stage 2 does.
fn started_for(system: Option<AsSystem>, reach: Reach, read: impl FnOnce() -> Option<bool>) -> Started {
    match (system, reach) {
        (Some(AsSystem(())), Reach::Full) => Started::System,
        _ => target::started(read()),
    }
}

/// What control starts with, from how the helper was started and from what is kept of the bond,
/// and the line that says it was started as administrator, or that it couldn't tell.
fn control_at_start(started: Started, keep: &dyn Keep) -> (ControlSetup, Option<LogLine>) {
    let said = match started {
        Started::Normally | Started::System => None,
        Started::Elevated => Some(line("elevated", vec![])),
        Started::Unread => Some(line("elevation_unread", vec![])),
    };
    (ControlSetup { elevated: started.control_off(), bonded: keep.bond().is_some(), allow: keep.allow() }, said)
}

/// What is kept of the bond at start, for what the pairing file holds (`loaded`), and the bond
/// that went as it was read. A build with the bond keeps it in the bond file and the control file
/// in the store's folder; a build without it keeps nothing. The development pairing starts on its
/// fixed development bond, with Allow control ticked, as after a bond, kept in memory only.
fn keep_at_start(source: &PairingSource, store: &Store, loaded: Loaded) -> (Box<dyn Keep + Send>, Option<Removed>, Loaded) {
    match source {
        PairingSource::File if crate::CONTROL => {
            let (loaded, holds) = with_id(loaded, Pairing::id);
            let (keep, removed) = FileKeep::open(store, holds);
            (Box::new(keep), removed, loaded)
        }
        PairingSource::File => (Box::new(MemoryKeep::default()), None, loaded),
        #[cfg(feature = "dev")]
        PairingSource::Development => (Box::new(MemoryKeep::bonded(development_made())), None, loaded),
    }
}

/// What the pairing file holds, for what is kept: a pairing by its id, none, or one that can't be
/// used; and the pairing as it is to be used. A pairing whose id can't be made can't be tied to
/// what is kept of it, so it can't be used at all, keys and all: its QR key never stands in for a
/// bond it may have, and its starts and tries are never counted from nothing. `id` makes a
/// pairing's id: `Pairing::id`, or a stand-in in a test.
fn with_id(loaded: Loaded, id: impl Fn(&Pairing) -> Result<String, CryptoError>) -> (Loaded, Holds) {
    match loaded {
        Loaded::NotPaired => (Loaded::NotPaired, Holds::Nothing),
        Loaded::Unusable(why) => (Loaded::Unusable(why), Holds::Unusable),
        Loaded::Paired(pairing) => match id(&pairing) {
            Ok(id) => (Loaded::Paired(pairing), Holds::Pairing(id)),
            Err(_) => (Loaded::Unusable("the pairing's id couldn't be made"), Holds::Unusable),
        },
    }
}

/// The id of the pairing found, for its away file. None with no pairing, or one whose id couldn't
/// be made: the switch is then unticked and any away file goes.
fn pairing_id_of(loaded: &Loaded) -> Option<String> {
    match loaded {
        Loaded::Paired(pairing) => pairing.id().ok(),
        Loaded::NotPaired | Loaded::Unusable(_) => None,
    }
}

/// Whether a pairing file is there and can't be used now, so whose pairing it is can't be known.
fn pairing_unsure(loaded: &Loaded) -> bool {
    matches!(loaded, Loaded::Unusable(_))
}

/// `bond_removed`, with why the bond went.
fn removed_line(removed: Removed) -> LogLine {
    line("bond_removed", vec![("reason", removed.word().into())])
}

/// A line for an error of the standard library's: `event`, then `fields`, then the error's kind
/// and Windows' number, never its text (step 2's security review, finding 5).
fn error_line(event: &'static str, mut fields: Vec<(&'static str, Value)>, error: &io::Error) -> LogLine {
    fields.extend(crate::log::io_fields(error));
    line(event, fields)
}

/// `save_failed` for the file `file` (a fixed word).
fn unsaved_line(file: &'static str, error: &io::Error) -> LogLine {
    error_line("save_failed", vec![("file", file.into())], error)
}

/// Keeps Allow control's tick, and gives `allow_control` with `saved`, then `save_failed` when
/// the control file couldn't be written. `saved` is false too when the files are left as they
/// are (the pairing file can't be used, or a file of the pairing can't be read). The tick stands
/// for the run either way.
fn keep_allow(keep: &mut dyn Keep, on: bool, by: &'static str) -> Vec<LogLine> {
    let saved = keep.save_allow(on);
    let mut lines = vec![line("allow_control", vec![("on", on.into()), ("by", by.into()), ("saved", matches!(saved, Ok(true)).into())])];
    if let Err(error) = saved {
        lines.push(unsaved_line("control", &error));
    }
    lines
}

/// The development bond as a made bond: its key is `b`, its channels the bonded names.
#[cfg(feature = "dev")]
fn development_made() -> Made {
    let fixed = pairing::development_bond();
    Made { secret: bond::Secret(fixed.key), up: fixed.up.clone(), down: fixed.down.clone(), made: 0 }
}

/// The answer for code window `window` in a build with no core, which has no ask: nothing was
/// shown, so the bond ends `nohide` and gives its try back. A core's asks answer the same through
/// their judge (`parts::Asks`).
#[cfg_attr(any(feature = "dev", feature = "inject"), allow(dead_code))]
fn not_shown(window: u64) -> Event {
    Event::CodeShown { window, hidden: None }
}

/// The session thread's one inbox: what every other thread hears.
enum Note {
    /// A message on `u`, as the listener of this pairing generation heard it.
    Up { generation: u64, text: String },
    /// The listener on `u` connected, lost its stream, or found it dead. For the log.
    Heard { generation: u64, what: &'static str },
    /// A line on the test channel.
    #[cfg(feature = "dev")]
    Test(String),
    /// The test channel's listener connected, lost its stream, or found it dead. For the log.
    #[cfg(feature = "dev")]
    TestHeard(&'static str),
    /// News from a session's link.
    Link { number: u64, event: FromLink },
    /// News from a session's video thread.
    Video { number: u64, event: VideoEvent },
    /// How a publish went.
    Published { number: u64, outcome: Result<(), NtfyError> },
    /// The Timer's sleep, ordered by the core itself, came back: Windows' number when it said no.
    Slept(Result<(), u32>),
    /// The face said something: a click, or what Windows told its window. A stop among them has
    /// raised the stopped mark already, on the thread that heard it (`parts::FaceReader`). The
    /// executor makes it from a face's `FaceSaid`, once it has judged which face said it.
    #[cfg_attr(not(any(feature = "dev", feature = "inject")), allow(dead_code))]
    Face(FromFace),
    /// News from the input thread. Only a build with a sink starts one: the development build,
    /// with the model, and the installed build, with the real sink.
    #[cfg_attr(not(any(feature = "dev", feature = "inject")), allow(dead_code))]
    Input(FromInput),
    /// News from the stop thread: a registration's answer, or a press of the stop key. The
    /// installed core's stop thread has no window (Part H); the development build answers with its
    /// stand-in and starts none.
    #[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
    Stop(StopNote),
    /// The split build: the wake event was set, from the Start menu's `--wake`. It undoes the
    /// sleep, and nothing else.
    #[cfg(any(feature = "dev", feature = "inject"))]
    #[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
    Wake,
    /// The installed core's watcher saw another desktop, or another answer of who is signed in there.
    /// The development build's commands hand their look over at once (`pretend_desktop`).
    #[cfg(any(feature = "dev", feature = "inject"))]
    #[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
    Looked(Look),
    /// The split build: a face's message, off its pipe, by the face's number. A stop among them has
    /// raised the stopped mark already, on the face's reader thread. It holds its place in the
    /// face's queue until it is taken (`parts::PartQueue`). A stop in the line that ended the pipe
    /// (the cap, a full queue, the face's end) comes with no place (`parts::FaceReader`).
    #[cfg(any(feature = "dev", feature = "inject"))]
    FaceSaid { face: u64, said: FromFace, place: Option<parts::Place> },
    /// The split build: a face's pipe ended, brought a bad line, or couldn't be written; or its
    /// process couldn't start.
    #[cfg(any(feature = "dev", feature = "inject"))]
    FaceEnded { face: u64 },
    /// The split build: an ask's message, off its pipe, by the ask's number. The core judges it
    /// (`parts::Asks`): only the ask made for the question up counts. It holds its place in the
    /// ask's queue until it is taken.
    #[cfg(any(feature = "dev", feature = "inject"))]
    AskSaid { ask: u64, said: FromAsk, place: parts::Place },
    /// The split build: an ask's pipe ended, brought a bad line, or couldn't be written. With no
    /// answer, that is its close, never a yes.
    #[cfg(any(feature = "dev", feature = "inject"))]
    AskEnded { ask: u64 },
    /// Stage 3: session `number`'s outside address, as the ask on its own thread read it, or why not.
    #[cfg(any(feature = "dev", feature = "inject"))]
    Outside { number: u64, asked: Result<Ipv4Addr, Why> },
}

/// What a note asks of the session thread.
#[derive(Debug, PartialEq)]
enum Step {
    /// Hand the session this event.
    Event(Event),
    /// Write this to the log.
    Log(LogLine),
    /// The PC woke: the listeners connect again at once.
    Reconnect,
    /// Put this question to the ask. It gives nothing by itself: only the ask's `yes` does.
    Ask(Question),
    /// That session's video thread is over.
    VideoEnded { number: u64 },
    /// One of the Timer's messages from the phone. The session never hears of it.
    Timer { sid: Sid, t: u64, want: Want },
    /// "Clear the timer" was picked at the tray.
    TimerClear,
    /// Development: the current link sends and takes nothing for this long.
    #[cfg(feature = "dev")]
    DropLink(Duration),
    /// Development: the tray's Pretend the PC is locked is ticked, or not.
    #[cfg(feature = "dev")]
    PretendTick(bool),
    /// Development: whether the stop hotkey's stand-in says taken at the next registration.
    #[cfg(feature = "dev")]
    HotkeyTaken(bool),
    /// Development: whether its stand-in on the secure desktop gives the forms from now on.
    #[cfg(feature = "dev")]
    StopKeySecure(bool),
    /// Development: a press of the stop hotkey on the secure desktop.
    #[cfg(feature = "dev")]
    StopKeyHeard,
    /// A grant's counts from the input thread, to be written with its `ctl_ended`.
    Counted { g: u64, counters: Counters, queue: u64 },
    /// Development: the model's pretend permission prompt, on or off.
    #[cfg(feature = "dev")]
    Secure(bool),
    /// Development: what the model says has the keyboard.
    #[cfg(feature = "dev")]
    Front(Front),
    /// Development: the bad network for `inp`, or none.
    #[cfg(feature = "dev")]
    Chaos(Option<(u8, u8, u8)>),
    /// Development: the gate's reach from the next epoch on.
    #[cfg(feature = "dev")]
    Reach(Reach),
    /// Development: `pause old` (true) or `pause new` (false), for control.
    #[cfg(feature = "dev")]
    PauseOld(bool),
    /// Development: `bond reset`, a fresh pairing under the development code.
    #[cfg(feature = "dev")]
    BondReset,
    /// Development: `ask yes|no`, and with `code` `bond matches|no`: a pretend click on the ask's
    /// button, for the ask that is up (with `code`, only at the code question).
    #[cfg(feature = "dev")]
    Click { button: parts::Button, code: bool },
    /// Development, the split build: `face gone`, the face that runs now is ended and counted.
    #[cfg(feature = "dev")]
    FaceGone,
    /// Development: a pretend press of this menu item, for the face to answer as its click.
    #[cfg(feature = "dev")]
    Press(parts::Item),
    /// The split build: Stop RigWake Screen. The face closes, and none starts until the wake.
    #[cfg(any(feature = "dev", feature = "inject"))]
    Sleep,
    /// The split build: something outside asked the face's window to close (`by` `close`), or told it
    /// that Windows' session ends (`by` `end`). The face that runs now ends, its end is counted, and
    /// the next one starts. The core stays awake.
    #[cfg(any(feature = "dev", feature = "inject"))]
    FaceClosed { by: &'static str },
    /// The split build: the wake (`wake now`, or the installed core's wake event). A face starts
    /// again.
    #[cfg(any(feature = "dev", feature = "inject"))]
    Wake,
    /// Development, the split build: one of the face's own test commands, for the face.
    #[cfg(feature = "dev")]
    ToFace(ToFace),
    /// The installed core's watcher saw this. The executor reads the lock right after it.
    #[cfg(any(feature = "dev", feature = "inject"))]
    Looked(Look),
    /// Development, under full: the pretend watcher sees this desktop.
    #[cfg(feature = "dev")]
    Desktop(Desk),
    /// Development: `lock read on|off`. The core's own read of the lock is set, and read at once.
    #[cfg(feature = "dev")]
    LockRead(bool),
    /// Development: `lock opens ctrl|space|none`.
    #[cfg(feature = "dev")]
    LockOpens(Option<LockKey>),
    /// Development: `move fail input|capture` and `move ok`.
    #[cfg(feature = "dev")]
    Move(MoveTest),
    /// Stage 3: the owner's untick of Allow away from home, from the tray's item, or the development
    /// build's `away off`.
    AwayOff,
    /// Session `number`'s outside address answered, or failed.
    #[cfg(any(feature = "dev", feature = "inject"))]
    Outside { number: u64, asked: Result<Ipv4Addr, Why> },
    /// Development: `phone far|near`, for the current link and the next ones.
    #[cfg(feature = "dev")]
    PhoneFar(bool),
    /// Development: `knock bad`, on the current link.
    #[cfg(feature = "dev")]
    KnockBad,
}

/// Turns notes into steps. It holds what that needs: the pairing's generation and keys, the
/// two lock flags, and the counts of messages that couldn't be read. Pure: it starts no
/// thread and writes nothing.
struct NoteReader {
    /// Bumped at each pairing change. A note from a listener of an older one is dropped.
    generation: u64,
    /// The pairing's keys. None while not paired.
    keys: Option<Keys>,
    /// Windows' lock notices say the PC is locked, as the face tells them.
    windows_locked: bool,
    /// The core's own read of the lock says it is locked (2.2).
    read_locked: bool,
    /// Development: `lock on` or the tray's item. Always false in the installed build.
    pretend_locked: bool,
    /// Another account than the installer's is signed in at the core's session: it shows as
    /// locked (Part H).
    other_locked: bool,
    /// Messages on `u` that didn't open or weren't a start or an answer.
    up_unread: u64,
    /// `ctl` texts that weren't one of the page's messages.
    ctl_unread: u64,
    /// The build speaks control (`crate::CONTROL`). Without it the page's control messages are
    /// texts it can't read, as for a stage 1 helper.
    speaks_control: bool,
    /// Development: lines on the test channel that weren't a test command.
    #[cfg(feature = "dev")]
    test_unread: u64,
    /// Development: `form old`. A form 2 start is dropped unread and the helper speaks on `ctl` as
    /// 0.4.0 did, so the page's fall back can be seen.
    #[cfg(feature = "dev")]
    form_old: bool,
    /// The split build: asleep after Stop RigWake Screen, until the wake (the development build's
    /// `wake now`). No start from the phone is taken.
    #[cfg(any(feature = "dev", feature = "inject"))]
    asleep: bool,
    /// The core's reach: full from its start, and as the development build's `reach normal|full` last
    /// said it. Under normal the desktop commands are stage 2's, and no look is taken.
    #[cfg(any(feature = "dev", feature = "inject"))]
    reach: Reach,
    /// A watcher looks at the input desktop. Without one nothing here knows of a desktop, and a lock
    /// is stage 1's wherever it shows, as helper 0.3.0: so an installed build whose watcher couldn't
    /// start.
    #[cfg(any(feature = "dev", feature = "inject"))]
    watched: bool,
    /// The watcher's last look and the core's last read of the lock, as one desktop.
    #[cfg(any(feature = "dev", feature = "inject"))]
    feed: Feed,
    /// Lines of the feed for the log, until the next `take_said`.
    said: Vec<LogLine>,
}

impl NoteReader {
    /// The PC counts as unlocked until the window says otherwise: as soon as it hears
    /// Windows' lock notices, it asks for the state at that moment and sends it as one.
    fn new(generation: u64, keys: Option<Keys>) -> NoteReader {
        NoteReader {
            generation,
            keys,
            windows_locked: false,
            read_locked: false,
            pretend_locked: false,
            other_locked: false,
            up_unread: 0,
            ctl_unread: 0,
            speaks_control: crate::CONTROL,
            #[cfg(feature = "dev")]
            test_unread: 0,
            #[cfg(feature = "dev")]
            form_old: false,
            #[cfg(any(feature = "dev", feature = "inject"))]
            asleep: false,
            #[cfg(any(feature = "dev", feature = "inject"))]
            reach: Reach::Normal,
            #[cfg(any(feature = "dev", feature = "inject"))]
            watched: false,
            #[cfg(any(feature = "dev", feature = "inject"))]
            feed: Feed::default(),
            said: Vec::new(),
        }
    }

    /// A new pairing, or none: its keys, and a new generation. Says whether it woke a sleeping
    /// core: a new pairing does (an administrator wrote it at the PC, and the wake is the owner's
    /// at normal rights anyway); the pairing going does not.
    fn next_pairing(&mut self, keys: Option<Keys>) -> bool {
        self.generation += 1;
        self.keys = keys;
        #[cfg(any(feature = "dev", feature = "inject"))]
        if self.asleep && self.keys.is_some() {
            self.asleep = false;
            return true;
        }
        false
    }

    /// Development: `form old` is in force, and the helper meets the page as 0.4.0 did.
    #[cfg(feature = "dev")]
    fn speaks_old(&self) -> bool {
        self.form_old
    }

    /// The installed build speaks as it is.
    #[cfg(not(feature = "dev"))]
    fn speaks_old(&self) -> bool {
        false
    }

    /// The PC is locked, as the session is to see it: the core's own read says so, Windows' notices
    /// do, another account is signed in, or the development build pretends. The face's notices can
    /// only add to the core's read. While a watcher sees the secure desktop, a lock the core reads is
    /// a screen of its own there (`Desk::Lock`), not this one. Nor is it one while the read lags
    /// behind an unlock (`desk::UNLOCK_LAG`): that desktop counts as out of reach. Another account's
    /// desktop is locked, and a prompt on it; its lock screen and the sign-in screen are served.
    fn locked(&self) -> bool {
        (self.read_locked && !self.on_winlogon() && !self.lags())
            || self.windows_locked
            || self.pretend_locked
            || (self.other_locked && !self.on_lock_screen())
    }

    /// An unlock whose lock read lags is being waited out.
    fn lags(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        return self.fed() && self.feed.lags();
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        false
    }

    /// Windows' own lock picture is up, and a key would bring the PIN box: the core's own read says
    /// locked, and the watcher sees the normal desktop, with no unlock's read lagging. `locked` is
    /// more: the face's word, the pretend lock and another account's desktop count there, and here
    /// they don't. Without a watcher it is never said.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn lock_picture(&self) -> bool {
        self.fed() && self.read_locked && !self.other_locked && self.desk() == Desk::Normal && !self.lags()
    }

    /// The watcher sees the lock screen or the sign-in screen: nobody's own desktop.
    fn on_lock_screen(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        return matches!(self.desk(), Desk::Lock | Desk::Signin);
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        false
    }

    /// A watcher feeds the rows: it looks, and the reach is full.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn fed(&self) -> bool {
        self.watched && self.reach == Reach::Full
    }

    /// The watcher sees the secure desktop.
    fn on_winlogon(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        return self.fed() && self.feed.on_winlogon();
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        false
    }

    /// The desktop as last read, the threads there or not. Normal without a watcher.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn desk(&self) -> Desk {
        if self.fed() { self.feed.desk() } else { Desk::Normal }
    }

    /// The watcher's look, with the core's read of the lock made right after it: the events for the
    /// session, in order. Each look at a new name must come with a fresh read (reading 2). A lock
    /// that shows as stage 1's goes before the change of desktop and its end after it, so nothing
    /// comes back on between the two. A way back to the secure desktop while an unlock's read lags
    /// was no unlock: a grant ends there, whatever the read says.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn looked(&mut self, look: Look, read: Option<bool>, now: Instant) -> Vec<Event> {
        if !self.fed() {
            return Vec::new();
        }
        let before = self.locked();
        let lagged = self.lags();
        self.read_locked = read.unwrap_or(self.read_locked);
        let told = self.feed.looked(look, Some(self.read_locked), now);
        let mut events = Vec::new();
        if lagged && self.on_winlogon() {
            events.push(Event::SessionAway);
        }
        events.extend(self.changed(before, told));
        events
    }

    /// What changed for the session since `before`, the lock it saw: the lock, the desktop, then a
    /// lock's end.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn changed(&mut self, before: bool, told: Option<Told>) -> Vec<Event> {
        let after = self.locked();
        let mut events = Vec::new();
        if after && !before {
            events.push(Event::Locked(true));
        }
        events.extend(told.map(|told| self.told(told)));
        if before && !after {
            events.push(Event::Locked(false));
        }
        events
    }

    /// A change of desktop: its line for the log, and its event.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn told(&mut self, told: Told) -> Event {
        let signed_in = told.look.signed_in.map_or(Value::from("unread"), Value::from);
        self.said.push(line(
            "desktop",
            vec![
                ("name", told.look.name.word().into()),
                ("desk", told.desk.word().into()),
                ("signed_in", signed_in),
                ("locked", told.locked.into()),
                ("ms", told.ms.into()),
            ],
        ));
        Event::Desktop(told.desk)
    }

    /// The feed's lines for the log, since the last call. Each belongs before its event.
    fn take_said(&mut self) -> Vec<LogLine> {
        std::mem::take(&mut self.said)
    }

    /// The input thread's own read of the lock, before the first press at a prompt may pass (reading
    /// 2). It counts as the core's. The line says how long after the secure desktop was first read.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn lock_again(&mut self, locked: bool, now: Instant, out: &mut Vec<Step>) {
        out.push(line_step("lock_again", vec![("locked", locked.into()), ("ms", self.feed.since_first_read(now).into())]));
        let events = self.own_read_at(Some(locked), now);
        out.extend(self.take_said().into_iter().map(Step::Log));
        out.extend(events.into_iter().map(Step::Event));
    }

    /// When the core reads the lock next, after a read at `now`: in a second, and every 100 ms while an
    /// unlock's read lags, with one as that wait ends.
    fn next_lock_read(&self, now: Instant) -> Instant {
        #[cfg(any(feature = "dev", feature = "inject"))]
        if self.fed()
            && let Some(ends) = self.feed.lag_ends()
        {
            return ends.min(now + LAG_READ_EVERY);
        }
        now + LOCK_READ_EVERY
    }

    /// Whether another account than the installer's is signed in, as the core last asked. The
    /// session hears only a change of the lock it sees.
    #[cfg_attr(not(any(test, feature = "dev", feature = "inject")), allow(dead_code))]
    fn other_at_screen(&mut self, other: bool) -> Option<Event> {
        let before = self.locked();
        self.other_locked = other;
        let after = self.locked();
        (after != before).then_some(Event::Locked(after))
    }

    /// The core's own read of the lock (2.2): Windows' answer now, None when it couldn't say. A read
    /// that failed changes nothing. The session hears only a change of the lock it sees, or, while a
    /// watcher sees the secure desktop, of the screen that shows there.
    fn own_read(&mut self, read: Option<bool>) -> Vec<Event> {
        self.own_read_at(read, Instant::now())
    }

    #[cfg(any(feature = "dev", feature = "inject"))]
    fn own_read_at(&mut self, read: Option<bool>, now: Instant) -> Vec<Event> {
        let before = self.locked();
        self.read_locked = read.unwrap_or(self.read_locked);
        let told = if self.fed() { self.feed.locked(self.read_locked, now) } else { None };
        self.changed(before, told)
    }

    #[cfg(not(any(feature = "dev", feature = "inject")))]
    fn own_read_at(&mut self, read: Option<bool>, _now: Instant) -> Vec<Event> {
        let before = self.locked();
        self.read_locked = read.unwrap_or(self.read_locked);
        let after = self.locked();
        if after == before { Vec::new() } else { vec![Event::Locked(after)] }
    }

    /// What the session thread is to do with `note`, in order.
    fn read(&mut self, note: Note) -> Vec<Step> {
        let mut out = Vec::new();
        match note {
            Note::Up { generation, .. } | Note::Heard { generation, .. } if generation != self.generation => {}
            // Asleep, the phone's starts are let go unread.
            #[cfg(any(feature = "dev", feature = "inject"))]
            Note::Up { .. } if self.asleep => {}
            Note::Up { text, .. } => self.up(&text, &mut out),
            Note::Heard { what, .. } => out.push(line_step("listener", vec![("what", what.into())])),
            #[cfg(feature = "dev")]
            Note::Test(text) => self.test(&text, &mut out),
            #[cfg(feature = "dev")]
            Note::TestHeard(what) => out.push(line_step("test_listener", vec![("what", what.into())])),
            Note::Link { number, event } => self.link(number, event, &mut out),
            Note::Video { number, event } => video_note(number, event, &mut out),
            Note::Published { number, outcome } => published_note(number, outcome, &mut out),
            Note::Slept(answer) => out.push(Step::Log(timer::slept_line("core", answer.err().unwrap_or(0)))),
            Note::Face(said) => self.face(said, &mut out),
            #[cfg(any(feature = "dev", feature = "inject"))]
            Note::Input(FromInput::LockRead { locked }) => self.lock_again(locked, Instant::now(), &mut out),
            Note::Input(note) => input_note(note, &mut out),
            Note::Stop(note) => stop_note(note, &mut out),
            // The wake undoes the sleep, and ticks nothing: Allow control stays as the sleep left it.
            #[cfg(any(feature = "dev", feature = "inject"))]
            Note::Wake => {
                self.asleep = false;
                out.push(line_step("wake", vec![("by", "event".into())]));
                out.push(Step::Wake);
            }
            #[cfg(any(feature = "dev", feature = "inject"))]
            Note::Looked(look) => out.push(Step::Looked(look)),
            // The executor reads these itself: which face or ask said it is its to know.
            #[cfg(any(feature = "dev", feature = "inject"))]
            Note::FaceSaid { .. } | Note::FaceEnded { .. } | Note::AskSaid { .. } | Note::AskEnded { .. } => {}
            // The executor keeps the address a session linked over, so the choice is its.
            #[cfg(any(feature = "dev", feature = "inject"))]
            Note::Outside { number, asked } => out.push(Step::Outside { number, asked }),
        }
        out
    }

    /// A message on `u`: opened with `K_up`, then read. A start or an answer is logged by its
    /// kind and sealed size. One that doesn't open or read is counted; nothing of it is
    /// written anywhere.
    fn up(&mut self, body: &str, out: &mut Vec<Step>) {
        let plain = self.keys.as_ref().and_then(|keys| envelope::open(keys, Way::Up, body));
        let read = plain.as_deref().map(envelope::parse_up);
        match read {
            // `form old`: 0.4.0 can't read a form 2 start.
            Some(Some(Up::Start { form: Form::Two, .. })) if self.speaks_old() => self.up_unread("unread", out),
            Some(Some(Up::Start { sid, t, form })) => {
                out.push(Step::Log(sealed_in_line("start", body.len())));
                out.push(Step::Event(match form {
                    Form::One => Event::Start { sid, t },
                    Form::Two => Event::Start2 { sid, t },
                }));
            }
            Some(Some(Up::Answer { sid, t, sdp })) => {
                out.push(Step::Log(sealed_in_line("answer", body.len())));
                out.push(Step::Event(Event::Answer { sid, t, sdp }));
            }
            Some(Some(Up::Timer { .. })) if self.speaks_old() => self.up_unread("unread", out),
            Some(Some(Up::Timer { sid, t, want })) => {
                let kind = if want == Want::Times { "timer_ask" } else { "timer_set" };
                out.push(Step::Log(sealed_in_line(kind, body.len())));
                out.push(Step::Timer { sid, t, want });
            }
            Some(None) => self.up_unread("unread", out),
            None => self.up_unread("unopened", out),
        }
    }

    fn up_unread(&mut self, why: &'static str, out: &mut Vec<Step>) {
        self.up_unread += 1;
        out.push(line_step("up_unread", vec![("why", why.into()), ("count", self.up_unread.into())]));
    }

    /// News from a link. The connection check's states and a refused address are for the
    /// log only.
    fn link(&mut self, number: u64, event: FromLink, out: &mut Vec<Step>) {
        let session = ("session", Value::from(number));
        let event = match event {
            FromLink::Offer(sdp) => Event::Offer { number, sdp },
            FromLink::Ice(state) => {
                out.push(line_step("ice", vec![session, ("state", state.into())]));
                return;
            }
            FromLink::Prints(prints) => Event::Prints { number, prints },
            FromLink::Connected { profile } => Event::Connected { number, profile },
            FromLink::ChannelOpen(label) => Event::ChannelOpen { number, label },
            FromLink::Ctl(text) => match channel::parse_phone(&text) {
                Some(message) if self.speaks_control || !message.is_control() => Event::Phone { number, message },
                _ => {
                    out.push(Step::Log(self.unread_ctl(number)));
                    return;
                }
            },
            FromLink::KeyframeWanted => Event::KeyframeWanted { number },
            FromLink::Estimate(bps) => Event::Estimate { number, bps },
            FromLink::OutOfRange => {
                out.push(line_step("out_of_range", vec![session]));
                return;
            }
            FromLink::InpAdded { g, added } => Event::InpAdded { number, g, added },
            FromLink::ChannelRefused(count) => {
                out.push(line_step("channel_refused", vec![session, ("count", count.into())]));
                return;
            }
            // The forwarded socket's news: no address, no port. The session hears how it went, for
            // the tray.
            FromLink::Forward(Ok(())) => {
                out.push(line_step("forward", vec![session, ("ok", true.into())]));
                Event::Forward { number, problem: None }
            }
            FromLink::Forward(Err(err)) => {
                out.push(line_step("forward", vec![session.clone(), ("ok", false.into())]));
                out.push(line_step("port_taken", vec![session, ("err", err.into())]));
                Event::Forward { number, problem: Some(ForwardWhy::PortTaken) }
            }
            FromLink::Knock { n } => {
                out.push(line_step("knock", vec![session, ("ok", true.into()), ("n", n.into())]));
                return;
            }
            // The session logs the path and tells the page.
            FromLink::Path(door) => Event::Path { number, door },
            FromLink::ForwardClosed(why) => {
                out.push(line_step("forward_closed", vec![session, ("why", why.word().into())]));
                return;
            }
            // Counts only: no address, no port, no number of a knock.
            FromLink::Knocks(counts) => {
                let fields = vec![
                    session,
                    ("right", counts.right.into()),
                    ("wrong", counts.wrong.into()),
                    ("early", counts.early.into()),
                    ("capped", counts.capped.into()),
                    ("held", counts.held.into()),
                ];
                out.push(line_step("knocks", fields));
                return;
            }
            FromLink::Closed(reason) => Event::LinkClosed { number, reason },
        };
        out.push(Step::Event(event));
    }

    /// Something the face said. Stop control, Stop watching, the untick and Stop RigWake Screen go
    /// to the session; a click on the unticked Allow control only asks; the PC waking only
    /// reconnects the listeners (the link rides it out by itself). A stop also ends a question
    /// that is up, at the judge of the asks (`parts::Asks::stop`), so a late `yes` gives nothing.
    fn face(&mut self, said: FromFace, out: &mut Vec<Step>) {
        match said {
            // The same stop as the stop hotkey's, by the tray.
            FromFace::StopControl => out.push(Step::Event(Event::StopControl(StopBy::Tray))),
            FromFace::StopWatching => out.push(Step::Event(Event::StopWatching)),
            FromFace::AllowOff => out.push(Step::Event(Event::AllowControl { on: false })),
            // Stop RigWake Screen unticks Allow away from home (Part G) and Allow control, ends the
            // session and closes the face; the core stays, asleep, until the wake. Only the menu's
            // item does this. The log says so: with no tray icon left, a sleeping core looks like a
            // broken one.
            #[cfg(any(feature = "dev", feature = "inject"))]
            FromFace::Sleep => {
                out.push(line_step("stop_screen", vec![("by", "menu".into())]));
                self.asleep = true;
                out.push(Step::Event(Event::Untick { by: away::By::Stop }));
                out.push(Step::Event(Event::AllowControl { on: false }));
                out.push(Step::Event(Event::StopWatching));
                out.push(Step::Sleep);
            }
            // A close asked of the face's window from outside ends that face only (Stop 2). Its mark
            // stopped input already; the end suspends control until the new face shows red.
            #[cfg(any(feature = "dev", feature = "inject"))]
            FromFace::Close => out.push(Step::FaceClosed { by: "close" }),
            // A build with no core has no face to sleep or to start again: both are Quit there. Stop
            // RigWake Screen unticks Allow away from home first, as with a core (Part G).
            #[cfg(not(any(feature = "dev", feature = "inject")))]
            FromFace::Sleep => {
                out.push(Step::Event(Event::Untick { by: away::By::Stop }));
                out.push(Step::Event(Event::Quit));
            }
            #[cfg(not(any(feature = "dev", feature = "inject")))]
            FromFace::Close => out.push(Step::Event(Event::Quit)),
            // The core's judge of the asks puts the question, and only the yes of the ask made for
            // it ticks (`parts::Asks`). Nothing here waits for an answer.
            FromFace::AllowAsk => out.push(Step::Ask(Question::Allow)),
            // Stage 3: the same for Allow away from home. Its click only asks; only the away
            // question's answer and its code window shown tick (rule 9). Its untick takes away.
            FromFace::AwayAsk => out.push(Step::Ask(Question::Away)),
            FromFace::AwayOff => out.push(Step::AwayOff),
            // The lock at the end the other way round: its untick only asks, and the ask's yes alone
            // unticks. Its tick gives the phone nothing, so it stands at once.
            FromFace::EndLockAsk => out.push(Step::Ask(Question::EndLock)),
            FromFace::EndLockOn => out.push(Step::Event(Event::EndLock { on: true, by: "menu" })),
            FromFace::TimerClear => out.push(Step::TimerClear),
            FromFace::Suspended(err) => out.push(Step::Log(timer::slept_line("face", err))),
            // Control on the normal desktop waits for the face's red icon. The executor lets only
            // the answer to the newest view come here (`parts::FaceLife`).
            #[cfg(any(feature = "dev", feature = "inject"))]
            FromFace::Shown(icon, _) => out.push(Step::Event(Event::FaceShown { red: icon == Icon::Controlled })),
            #[cfg(not(any(feature = "dev", feature = "inject")))]
            FromFace::Shown(..) => {}
            // A sign of life is the executor's to count: nothing for the session.
            FromFace::Alive => {}
            FromFace::Session(news) => match news {
                // With a watcher the core's own reads say which screen it is, and the face's word of a
                // lock only ends a grant, as its stopped mark did already. It moves no row.
                #[cfg(any(feature = "dev", feature = "inject"))]
                SessionNews::Locked if self.fed() => out.push(Step::Event(Event::SessionAway)),
                SessionNews::Locked => self.set_lock(|reader| reader.windows_locked = true, out),
                SessionNews::Unlocked => self.set_lock(|reader| reader.windows_locked = false, out),
                SessionNews::Resumed => out.push(Step::Reconnect),
                // Any program of the owner's can send the window this message, so with a core it ends that
                // face only, as a close does (step 3's security review, S1). At a real sign-out the core
                // stays for the sign-in screen, which ends the grant, and the service ends a core whose
                // session left the screen. A build with no core ends with its tray.
                #[cfg(any(feature = "dev", feature = "inject"))]
                SessionNews::End => out.push(Step::FaceClosed { by: "end" }),
                #[cfg(not(any(feature = "dev", feature = "inject")))]
                SessionNews::End => out.push(Step::Event(Event::Quit)),
                SessionNews::Away => out.push(Step::Event(Event::SessionAway)),
            },
            #[cfg(feature = "dev")]
            FromFace::DevDrop(seconds) => out.push(Step::DropLink(Duration::from_secs(seconds))),
            #[cfg(feature = "dev")]
            FromFace::DevLocked(on) => self.pretend(on, out),
        }
    }

    /// Changes one of the two lock flags. The session hears of it only when the lock it
    /// sees changes.
    fn set_lock(&mut self, change: impl FnOnce(&mut NoteReader), out: &mut Vec<Step>) {
        let before = self.locked();
        change(self);
        let after = self.locked();
        if after != before {
            out.push(Step::Event(Event::Locked(after)));
        }
    }

    /// Development: the pretend lock set to `on`, by the tray's item or `lock on|off`. The
    /// tray's tick is set to the same, so the two never come apart.
    #[cfg(feature = "dev")]
    fn pretend(&mut self, on: bool, out: &mut Vec<Step>) {
        out.push(Step::PretendTick(on));
        self.set_lock(|reader| reader.pretend_locked = on, out);
    }

    /// A line on the test channel. Each command taken is logged, by its words only.
    #[cfg(feature = "dev")]
    fn test(&mut self, text: &str, out: &mut Vec<Step>) {
        let Some(command) = parse_test_command(text) else {
            self.test_unread += 1;
            out.push(line_step("test_unread", vec![("count", self.test_unread.into())]));
            return;
        };
        let mut fields = vec![("command", Value::from(test_word(&command)))];
        match command {
            TestCommand::Drop(seconds) => {
                fields.push(("seconds", seconds.into()));
                out.push(line_step("test", fields));
                out.push(Step::DropLink(Duration::from_secs(seconds)));
            }
            TestCommand::Lock(on) => {
                fields.push(("on", on.into()));
                out.push(line_step("test", fields));
                self.pretend(on, out);
            }
            TestCommand::Stop => {
                out.push(line_step("test", fields));
                out.push(Step::Event(Event::StopWatching));
            }
            TestCommand::Quit => {
                out.push(line_step("test", fields));
                out.push(Step::Event(Event::Quit));
            }
            TestCommand::Allow(on) => {
                fields.push(("on", on.into()));
                out.push(line_step("test", fields));
                // The tick is the click on the unticked item, a pretend press at the face, which
                // asks. Only the ask's yes ticks.
                if on {
                    out.push(Step::Press(parts::Item::AllowAsk));
                } else {
                    out.push(Step::Event(Event::AllowControl { on }));
                }
            }
            TestCommand::ControlStop => {
                out.push(line_step("test", fields));
                out.push(Step::Event(Event::StopControl(StopBy::Hotkey)));
            }
            TestCommand::Hotkey { taken } => {
                fields.push(("taken", taken.into()));
                out.push(line_step("test", fields));
                out.push(Step::HotkeyTaken(taken));
            }
            TestCommand::StopKeySecure(given) => {
                fields.extend([("what", "secure".into()), ("given", given.into())]);
                out.push(line_step("test", fields));
                out.push(Step::StopKeySecure(given));
            }
            TestCommand::StopKeyHeard => {
                fields.push(("what", "heard".into()));
                out.push(line_step("test", fields));
                out.push(Step::StopKeyHeard);
            }
            TestCommand::Secure(on) => {
                fields.push(("on", on.into()));
                out.push(line_step("test", fields));
                out.push(Step::Secure(on));
            }
            TestCommand::Front(front) => {
                let what = match front {
                    Front::Normal => "normal",
                    Front::Admin => "admin",
                    Front::Nothing => "none",
                };
                fields.push(("what", what.into()));
                out.push(line_step("test", fields));
                out.push(Step::Front(front));
            }
            TestCommand::Chaos(settings) => {
                match settings {
                    Some((loss, reorder, repeat)) => {
                        fields.extend([("loss", loss.into()), ("reorder", reorder.into()), ("repeat", repeat.into())]);
                    }
                    None => fields.push(("on", false.into())),
                }
                out.push(line_step("test", fields));
                out.push(Step::Chaos(settings));
            }
            TestCommand::Reach(reach) => {
                let what = match reach {
                    Reach::Normal => "normal",
                    Reach::Full => "full",
                };
                fields.push(("what", what.into()));
                out.push(line_step("test", fields));
                self.reach = reach;
                out.push(Step::Reach(reach));
            }
            TestCommand::Desktop(desk) => {
                fields.push(("what", desk.word().into()));
                out.push(line_step("test", fields));
                if self.reach == Reach::Full {
                    out.push(Step::Desktop(desk));
                    return;
                }
                // Under normal, the stage 2 command each stands for, step for step.
                match desk {
                    Desk::Prompt | Desk::Unreachable => out.push(Step::Secure(true)),
                    Desk::Lock | Desk::Signin => self.pretend(true, out),
                    Desk::Normal => {
                        out.push(Step::Secure(false));
                        self.pretend(false, out);
                    }
                }
            }
            TestCommand::PauseOld(old) => {
                fields.push(("what", if old { "old" } else { "new" }.into()));
                out.push(line_step("test", fields));
                out.push(Step::PauseOld(old));
            }
            TestCommand::BondReset => {
                fields.push(("what", "reset".into()));
                out.push(line_step("test", fields));
                out.push(Step::BondReset);
            }
            // Other names for `ask yes|no`, at the code question only.
            TestCommand::BondMatches => {
                fields.push(("what", "matches".into()));
                out.push(line_step("test", fields));
                out.push(Step::Click { button: parts::Button::Yes, code: true });
            }
            TestCommand::BondNo => {
                fields.push(("what", "no".into()));
                out.push(line_step("test", fields));
                out.push(Step::Click { button: parts::Button::No, code: true });
            }
            TestCommand::Ask(button) => {
                fields.push(("what", button.word().into()));
                out.push(line_step("test", fields));
                out.push(Step::Click { button, code: false });
            }
            TestCommand::FaceGone => {
                fields.push(("what", "gone".into()));
                out.push(line_step("test", fields));
                out.push(Step::FaceGone);
            }
            TestCommand::FaceSleep => {
                fields.push(("what", "sleep".into()));
                out.push(line_step("test", fields));
                out.push(Step::Press(parts::Item::Sleep));
            }
            // It wakes a core asleep, and lifts the hold on faces after six ends in ten minutes;
            // with a face running it changes nothing.
            TestCommand::Wake => {
                out.push(line_step("test", fields));
                self.asleep = false;
                out.push(Step::Wake);
            }
            TestCommand::FaceFreeze => {
                fields.push(("what", "freeze".into()));
                out.push(line_step("test", fields));
                out.push(Step::ToFace(ToFace::DevFreeze));
            }
            TestCommand::FaceFlood => {
                fields.push(("what", "flood".into()));
                out.push(line_step("test", fields));
                out.push(Step::ToFace(ToFace::DevFlood));
            }
            TestCommand::FaceLate => {
                fields.push(("what", "late".into()));
                out.push(line_step("test", fields));
                out.push(Step::ToFace(ToFace::DevLate));
            }
            TestCommand::FaceClose => {
                fields.push(("what", "close".into()));
                out.push(line_step("test", fields));
                out.push(Step::ToFace(ToFace::DevClose));
            }
            TestCommand::LockRead(on) => {
                fields.extend([("what", "read".into()), ("on", on.into())]);
                out.push(line_step("test", fields));
                out.push(Step::LockRead(on));
            }
            TestCommand::Move(test) => {
                let what = match test {
                    MoveTest::FailInput => "fail_input",
                    MoveTest::FailCapture => "fail_capture",
                    MoveTest::Ok => "ok",
                };
                fields.push(("what", what.into()));
                out.push(line_step("test", fields));
                out.push(Step::Move(test));
            }
            TestCommand::AwayOff => {
                fields.push(("on", false.into()));
                out.push(line_step("test", fields));
                out.push(Step::AwayOff);
            }
            // As `allow on`: a pretend press at the face, which only asks.
            TestCommand::AwayAsk => {
                fields.push(("what", "ask".into()));
                out.push(line_step("test", fields));
                out.push(Step::Press(parts::Item::AwayAsk));
            }
            TestCommand::PhoneFar(far) => {
                fields.push(("what", if far { "far" } else { "near" }.into()));
                out.push(line_step("test", fields));
                out.push(Step::PhoneFar(far));
            }
            TestCommand::KnockBad => {
                fields.push(("what", "bad".into()));
                out.push(line_step("test", fields));
                out.push(Step::KnockBad);
            }
            TestCommand::FormOld(old) => {
                fields.push(("what", if old { "old" } else { "new" }.into()));
                out.push(line_step("test", fields));
                self.form_old = old;
            }
            // Part I: told to the session, which keeps the rules of away.
            TestCommand::AwayEnd => {
                fields.push(("what", "end".into()));
                out.push(line_step("test", fields));
                out.push(Step::Event(Event::AwayEnd));
            }
            TestCommand::PassLate => {
                fields.push(("what", "late".into()));
                out.push(line_step("test", fields));
                out.push(Step::Event(Event::PassLate));
            }
            TestCommand::StillSoon => {
                fields.push(("what", "soon".into()));
                out.push(line_step("test", fields));
                out.push(Step::Event(Event::StillSoon));
            }
            // As `away ask`: a pretend press at the face, which only asks.
            TestCommand::EndLockAsk => {
                fields.push(("what", "ask".into()));
                out.push(line_step("test", fields));
                out.push(Step::Press(parts::Item::EndLock));
            }
            // The face's own word for that click, on its own way from here.
            TestCommand::EndLockOn => {
                fields.push(("on", true.into()));
                out.push(line_step("test", fields));
                self.face(FromFace::EndLockOn, out);
            }
            // As `endlock ask`: a pretend press at the face.
            TestCommand::TimerClear => {
                fields.push(("what", "clear".into()));
                out.push(line_step("test", fields));
                out.push(Step::Press(parts::Item::TimerClear));
            }
            TestCommand::LockOpens(key) => {
                let what = match key {
                    Some(LockKey::Ctrl) => "opens_ctrl",
                    Some(LockKey::Space) => "opens_space",
                    None => "opens_none",
                };
                fields.push(("what", what.into()));
                out.push(line_step("test", fields));
                out.push(Step::LockOpens(key));
            }
        }
    }

    /// A `ctl` text the helper couldn't read, or a bond message that didn't fit: counted, by
    /// session, in one count.
    fn unread_ctl(&mut self, number: u64) -> LogLine {
        self.ctl_unread += 1;
        line("ctl_unread", vec![("session", number.into()), ("count", self.ctl_unread.into())])
    }
}

/// News from the input thread. Its counts wait for the grant's `ctl_ended`; the owed list's late
/// line goes as it is.
fn input_note(note: FromInput, out: &mut Vec<Step>) {
    match note {
        FromInput::SelfChecked { g, result } => out.push(Step::Event(Event::SelfChecked { g, result })),
        FromInput::Ended { g, why } => out.push(Step::Event(Event::InputEnded { g, why })),
        FromInput::Counted { g, counters, queue } => out.push(Step::Counted { g, counters, queue }),
        FromInput::GivenUp(GivenUp { grant, count, stuck }) => {
            out.push(line_step("owed_given_up", vec![("grant", grant.into()), ("count", count.into()), ("stuck", stuck.into())]));
        }
        #[cfg(any(feature = "dev", feature = "inject"))]
        FromInput::Moved { n, result } => out.push(Step::Event(Event::InputMoved { n, result })),
        #[cfg(any(feature = "dev", feature = "inject"))]
        FromInput::LockPressed { n, key, result } => out.push(Step::Event(Event::LockPressed { n, key, result })),
        // The reader takes it itself (`NoteReader::lock_again`).
        FromInput::LockRead { .. } => {}
        #[cfg(feature = "dev")]
        FromInput::Now { g, counters, queue } => {
            let mut line = input_thread::counters_line(None, g, &counters, queue);
            line.event = "input_now";
            out.push(Step::Log(line));
        }
    }
}

/// News from a stop thread. A press is logged by the fixed word alone, with its desktop, never a
/// key's name, and stops control as the stop hotkey: the stop thread raised the stopped mark already.
fn stop_note(note: StopNote, out: &mut Vec<Step>) {
    out.push(Step::Log(match note {
        StopNote::Registered { desk, again, missing, .. } => hotkey_registered_line(desk, again, missing),
        StopNote::FirstHeld { again, missing } => hotkey_registered_line(StopDesk::Secure, again, missing),
        StopNote::MadeRoom { desk, .. } => line("hotkey", vec![("what", "made_room".into()), ("desk", desk.word().into())]),
        StopNote::Pressed { desk } => line("hotkey", vec![("what", "pressed".into()), ("desk", desk.word().into())]),
        StopNote::Ended { desk, err } => stop_failed_line(desk, "ended", err),
    }));
    out.push(Step::Event(stop_event(note)));
}

/// What a stop thread's note is for the session. A grant needs all four forms: the session refuses
/// one with any missing. This is the only place that makes a press on the secure desktop: no word of
/// the face, the page or a part can.
fn stop_event(note: StopNote) -> Event {
    match note {
        StopNote::Registered { g, desk, missing, .. } => Event::HotkeyRegistered { g, desk, missing },
        StopNote::MadeRoom { g, desk } => Event::HotkeyRoom { g, desk },
        StopNote::FirstHeld { missing, .. } => Event::FirstHeld { missing },
        StopNote::Pressed { desk: StopDesk::Normal } => Event::StopControl(StopBy::Hotkey),
        StopNote::Pressed { desk: StopDesk::Secure } => Event::SecureStopKey,
        StopNote::Ended { desk, .. } => Event::StopThreadEnded { desk },
    }
}

/// How long Lock PC waits for the input thread's word that the grant is over.
const LOCK_WAIT: Duration = Duration::from_secs(1);

/// What a lock told to the face is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LockFor {
    /// Lock PC, from the page, for grant `g` of session `number`.
    Pc { number: u64, g: u64 },
    /// Stage 3, step 2, Part F: the lock an away chain owes, with its word for `lock_again`.
    Again { why: &'static str },
}

/// The locks asked for, each waiting for the input thread's word that a grant is over (its counts)
/// or for its second to run out; then the face is told `lock`. Lock PC waits for its own grant, the
/// lock owed for the chain's newest. *Why wait:* locked first, Windows could drop the ups of what
/// the phone held. *Why no longer:* a lock only takes access away, so it is done anyway.
#[derive(Debug, Default)]
struct LockWait(Vec<(LockFor, u64, Instant)>);

impl LockWait {
    /// `lock`, waiting for grant `g`'s counts, asked at `now`.
    fn wait(&mut self, lock: LockFor, g: u64, now: Instant) {
        self.0.push((lock, g, now + LOCK_WAIT));
    }

    /// When the first second runs out, while a lock waits.
    fn deadline(&self) -> Option<Instant> {
        self.0.iter().map(|(_, _, at)| *at).min()
    }

    /// The input thread's word that grant `g` is over: its locks are due now.
    fn counted(&mut self, g: u64) -> Vec<LockFor> {
        self.due(|waiting, _| waiting == g)
    }

    /// The locks whose second has run out at `now`.
    fn overdue(&mut self, now: Instant) -> Vec<LockFor> {
        self.due(|_, at| at <= now)
    }

    /// Every lock that still waits, at a sleep or on the way out.
    fn take_all(&mut self) -> Vec<LockFor> {
        self.due(|_, _| true)
    }

    /// A lock owed waits here.
    #[cfg(test)]
    fn waits_again(&self) -> bool {
        self.0.iter().any(|(lock, _, _)| matches!(lock, LockFor::Again { .. }))
    }

    /// The locks `is_due` picks: each given once, and no longer waiting.
    fn due(&mut self, is_due: impl Fn(u64, Instant) -> bool) -> Vec<LockFor> {
        let mut done = Vec::new();
        self.0.retain(|&(lock, g, at)| {
            let now = is_due(g, at);
            if now {
                done.push(lock);
            }
            !now
        });
        done
    }
}

/// Reading 13: nobody is signed in, so a lock owed has nothing to lock: Windows says nobody is, or
/// the desktop that shows is the sign-in screen.
#[cfg_attr(not(any(test, feature = "dev", feature = "inject")), allow(dead_code))]
fn nobody_signed_in(who: Option<Who>, desk: Desk) -> bool {
    who == Some(Who::Nobody) || desk == Desk::Signin
}

/// The split build: face `face` reported the icon it shows now, as a fixed word.
#[cfg(any(feature = "dev", feature = "inject"))]
fn face_shown_line(face: u64, icon: Icon) -> LogLine {
    line("face", vec![("what", "shown".into()), ("face", face.into()), ("icon", parts::icon_word(icon).into())])
}

/// The split build: face `face` answered view `n`, not the newest the core sent: it counts for
/// nothing.
#[cfg(any(feature = "dev", feature = "inject"))]
fn face_old_shown_line(face: u64, icon: Icon, n: u64) -> LogLine {
    line("face", vec![("what", "old_shown".into()), ("face", face.into()), ("icon", parts::icon_word(icon).into()), ("view", n.into())])
}

/// The split build: face `face` was closed from outside, `by` a close or Windows' session end.
#[cfg(any(feature = "dev", feature = "inject"))]
fn face_closed_line(face: u64, by: &'static str) -> LogLine {
    line("face", vec![("what", "closed".into()), ("face", face.into()), ("by", by.into())])
}

/// How long after Lock PC told the face `lock` the core reads whether the PC locked.
const LOCK_CHECK: Duration = Duration::from_secs(2);

/// One lock told to the face: what it is for, whether the face took `lock`, and when the core reads
/// whether the PC locked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LockCheck {
    lock: LockFor,
    asked: bool,
    at: Instant,
}

/// The reads the locks wait for, each `LOCK_CHECK` after the face was told.
#[derive(Debug, Default)]
struct LockChecks(Vec<LockCheck>);

impl LockChecks {
    /// The face was told `lock` at `now`, or could not be.
    fn asked(&mut self, lock: LockFor, asked: bool, now: Instant) {
        self.0.push(LockCheck { lock, asked, at: now + LOCK_CHECK });
    }

    /// When the first read is due, while one waits.
    fn deadline(&self) -> Option<Instant> {
        self.0.iter().map(|check| check.at).min()
    }

    /// The reads due at `now`: each given once, and no longer waiting.
    fn due(&mut self, now: Instant) -> Vec<LockCheck> {
        let (due, waiting) = self.0.iter().partition(|check| check.at <= now);
        self.0 = waiting;
        due
    }

    /// Every read that still waits, on the way out.
    fn take_all(&mut self) -> Vec<LockCheck> {
        std::mem::take(&mut self.0)
    }

    /// Review finding 4: on the way out, when the last read a lock owed waits for is due, if one
    /// waits. Lock PC's reads wait for nothing there.
    fn owed_by(&self) -> Option<Instant> {
        self.0.iter().filter(|check| matches!(check.lock, LockFor::Again { .. })).map(|check| check.at).max()
    }
}

/// How often the orderly end reads the lock while a lock owed waits for its read.
const LOCK_POLL: Duration = Duration::from_millis(100);

/// Review finding 4: at the orderly end, waits until `read` says locked or `by` comes, reading every
/// `LOCK_POLL`, so the face has its time to lock before it is closed. True when it read locked.
fn wait_for_lock(
    by: Instant,
    mut read: impl FnMut() -> Option<bool>,
    mut now: impl FnMut() -> Instant,
    mut sleep: impl FnMut(Duration),
) -> bool {
    loop {
        let at = now();
        if at >= by {
            return false;
        }
        if read() == Some(true) {
            return true;
        }
        sleep(LOCK_POLL.min(by - at));
    }
}

/// How often the core reads the lock itself, whatever else happens (2.2).
const LOCK_READ_EVERY: Duration = Duration::from_secs(1);

/// How often it reads it while an unlock's read lags (`desk::UNLOCK_LAG`).
#[cfg(any(feature = "dev", feature = "inject"))]
const LAG_READ_EVERY: Duration = Duration::from_millis(100);

/// The core's own read of the lock (2.2): whether this session is locked now, None when Windows
/// can't say. The real read in every build; the development build's `lock read on|off` stands in.
/// Shared with the face's reader, which believes a face's unlock only when this read agrees.
trait LockRead: Send + Sync {
    fn locked(&self) -> Option<bool>;
}

/// Windows' own answer for this session.
struct WindowsRead;

impl LockRead for WindowsRead {
    fn locked(&self) -> Option<bool> {
        tray::session_locked()
    }
}

/// Development: while on, or on the pretend lock screen, the read says locked whatever Windows says;
/// else it is Windows' own answer.
#[cfg(feature = "dev")]
#[derive(Default)]
struct PretendRead {
    /// `lock read on`.
    on: AtomicBool,
    /// `desktop lock`, until the next desktop command.
    lock_screen: AtomicBool,
}

#[cfg(feature = "dev")]
impl PretendRead {
    /// The pretend watcher is to see `desk`.
    fn stand_on(&self, desk: Desk) {
        self.lock_screen.store(desk == Desk::Lock, Ordering::Release);
    }
}

#[cfg(feature = "dev")]
impl LockRead for PretendRead {
    fn locked(&self) -> Option<bool> {
        let pretends = self.on.load(Ordering::Acquire) || self.lock_screen.load(Ordering::Acquire);
        if pretends { Some(true) } else { WindowsRead.locked() }
    }
}

/// Development: the watcher of the input desktop that the desktop commands stand in for. It sees the
/// one screen it was given, as Windows' own would look; whether it is a lock the lock read says.
#[cfg(feature = "dev")]
struct PretendWatch(Desk);

#[cfg(feature = "dev")]
impl Watch for PretendWatch {
    fn look(&mut self) -> Look {
        let name = match self.0 {
            Desk::Normal => DeskName::Default,
            Desk::Prompt | Desk::Lock | Desk::Signin => DeskName::Winlogon,
            Desk::Unreachable => DeskName::Other,
        };
        Look { name, signed_in: Some(self.0 != Desk::Signin) }
    }
}

/// Development: whether `event` opens the pretend PIN box: the input thread's word that it pressed
/// the key `opens` (`lock opens ctrl|space`). A press it refused opens nothing.
#[cfg(feature = "dev")]
fn opens_the_box(opens: Option<LockKey>, event: &Event) -> bool {
    matches!(event, Event::LockPressed { key, result: LockPress::Pressed(_), .. } if opens == Some(*key))
}

/// What the session hears of an order no input thread took, if it waits for a word on it.
fn unsent(order: InputOrder) -> Option<Event> {
    match order {
        InputOrder::Begin { g, .. } => Some(Event::InputEnded { g, why: InputEnd::Failed }),
        // No thread moved, so none stands there.
        #[cfg(any(feature = "dev", feature = "inject"))]
        InputOrder::Move { n, .. } => Some(Event::InputMoved { n, result: Err(NOT_MOVED) }),
        #[cfg(any(feature = "dev", feature = "inject"))]
        InputOrder::LockOpen { n, key } => Some(Event::LockPressed { n, key, result: LockPress::Failed }),
        _ => None,
    }
}

/// The events that may bring control back or give it: before each the core reads the lock itself
/// (2.2), so none of them gives control while its read says locked.
fn may_return(event: &Event) -> bool {
    #[cfg(any(feature = "dev", feature = "inject"))]
    if matches!(
        event,
        Event::FaceShown { .. }
            | Event::Desktop(_)
            | Event::InputMoved { .. }
            | Event::CaptureMoved { .. }
            | Event::CaptureAgain { .. }
    ) {
        return true;
    }
    matches!(
        event,
        Event::Phone { .. }
            | Event::Capture { .. }
            | Event::Locked(false)
            | Event::SelfChecked { .. }
            | Event::HotkeyRegistered { .. }
            | Event::HotkeyRoom { .. }
            | Event::InpAdded { .. }
    )
}

/// The events to hand the session for `event`, in order. When it may bring control back, the core
/// reads the lock first (`read` is asked only then), and a lock that read finds goes first. An
/// unlock that read overtook is not handed on: the PC is locked. Nor is a change of desktop it
/// overtook: a prompt that is the lock screen.
fn read_first(reader: &mut NoteReader, event: Event, read: impl FnOnce() -> Option<bool>) -> Vec<Event> {
    if !may_return(&event) {
        return vec![event];
    }
    let mut events = reader.own_read(read());
    #[cfg(any(feature = "dev", feature = "inject"))]
    if matches!(event, Event::Desktop(to) if reader.fed() && to != reader.desk()) {
        return events;
    }
    if !(event == Event::Locked(false) && reader.locked()) {
        events.push(event);
    }
    events
}

/// The core's own read of the lock, and its line when Windows stops answering it and when it
/// answers again, none while nothing changes. `unread` is whether the last read had no answer.
fn read_lock_with(read: &dyn LockRead, unread: &mut bool) -> (Option<bool>, Option<LogLine>) {
    let locked = read.locked();
    let mut said = None;
    if locked.is_none() != *unread {
        *unread = locked.is_none();
        said = Some(line("lock_read", vec![("what", if *unread { "unread" } else { "read" }.into())]));
    }
    (locked, said)
}

/// The events after which the owed list can be read again, and is tried at once: the unlock,
/// and a permission prompt gone.
fn tries_owed(event: &Event) -> bool {
    // The input thread stands on another desktop: the owed list may be read there.
    #[cfg(any(feature = "dev", feature = "inject"))]
    if matches!(event, Event::InputMoved { result: Ok(()), .. }) {
        return true;
    }
    matches!(event, Event::Locked(false) | Event::Capture { showing: Showing::Live, .. })
}

/// The split build: the ask's judge sees the normal desktop only with no lock, no prompt (the
/// development build's `secure on`) and no other screen of the desktop. A question due off it
/// waits.
#[cfg(any(feature = "dev", feature = "inject"))]
fn on_the_desktop(locked: bool, secure: bool, desk: Desk) -> bool {
    !locked && !secure && desk == Desk::Normal
}

/// The text that goes on `ctl` for `message`. Speaking old (the development build's `form old`), it
/// is as helper 0.4.0 said it: hello without its last fields `away` and `lock`, and no `path` at all.
fn ctl_text(message: &HelperMessage, old: bool) -> Option<String> {
    let text = channel::text(message);
    match message {
        _ if !old => Some(text),
        HelperMessage::Path(_) => None,
        HelperMessage::Hello { .. } | HelperMessage::HelloCtl { .. } => {
            let (away, lock) = (format!(",\"away\":{}", channel::AWAY_VERSION), format!(",\"lock\":{}", channel::LOCK_VERSION));
            let fields = text.strip_suffix('}').unwrap_or(&text);
            let fields = fields.strip_suffix(&lock).unwrap_or(fields);
            Some(format!("{}}}", fields.strip_suffix(&away).unwrap_or(fields)))
        }
        _ => Some(text),
    }
}

/// A test command's first word, for the log.
#[cfg(feature = "dev")]
fn test_word(command: &TestCommand) -> &'static str {
    match command {
        TestCommand::Drop(_) => "drop",
        TestCommand::Lock(_) => "lock",
        TestCommand::Stop => "stop",
        TestCommand::Quit => "quit",
        TestCommand::Allow(_) => "allow",
        TestCommand::ControlStop => "control",
        TestCommand::Hotkey { .. } => "hotkey",
        TestCommand::Secure(_) => "secure",
        TestCommand::Front(_) => "front",
        TestCommand::Chaos(_) => "chaos",
        TestCommand::Reach(_) => "reach",
        TestCommand::PauseOld(_) => "pause",
        TestCommand::BondReset | TestCommand::BondMatches | TestCommand::BondNo => "bond",
        TestCommand::FaceGone
        | TestCommand::FaceSleep
        | TestCommand::FaceFreeze
        | TestCommand::FaceFlood
        | TestCommand::FaceLate
        | TestCommand::FaceClose => "face",
        TestCommand::Wake => "wake",
        TestCommand::Ask(_) => "ask",
        TestCommand::Desktop(_) => "desktop",
        TestCommand::LockRead(_) | TestCommand::LockOpens(_) => "lock",
        TestCommand::EndLockAsk | TestCommand::EndLockOn => "endlock",
        TestCommand::TimerClear => "timer",
        TestCommand::Move(_) => "move",
        TestCommand::StopKeySecure(_) | TestCommand::StopKeyHeard => "stopkey",
        TestCommand::AwayOff | TestCommand::AwayAsk | TestCommand::AwayEnd => "away",
        TestCommand::PhoneFar(_) => "phone",
        TestCommand::KnockBad => "knock",
        TestCommand::FormOld(_) => "form",
        TestCommand::PassLate => "pass",
        TestCommand::StillSoon => "still",
    }
}

/// The answer to a hotkey order for `desk` where no stop thread takes it: nothing is registered with
/// Windows, so every form is missing. No grant can exist without a real hotkey, and no control on
/// the secure desktop without one there. The installed core uses it for a stop thread that couldn't
/// start or has ended.
#[cfg_attr(feature = "dev", allow(dead_code))]
fn no_stop_thread(order: HotkeyOrder, desk: StopDesk) -> Option<Event> {
    stopkey::no_thread(order, desk).map(stop_event)
}

/// The development build's two stop threads: the same orders, carried out by the same `StopKeys`,
/// with Windows' answers pretended, and nothing registered. The notes go the stop threads' way.
#[cfg(feature = "dev")]
#[derive(Default)]
struct StandInKeys {
    normal: StopKeys,
    secure: StopKeys,
    /// `hotkey taken`: another program has the forms on the normal desktop.
    taken: bool,
    /// `stopkey secure none`: Windows gives none on the secure desktop.
    secure_none: bool,
}

#[cfg(feature = "dev")]
impl StandInKeys {
    fn carry(&mut self, order: HotkeyOrder) -> Vec<StopNote> {
        let (taken, none) = (self.taken, self.secure_none);
        let normal = self.normal.carry(order, StopDesk::Normal, |_| !taken, |_| {});
        normal.into_iter().chain(self.secure.carry(order, StopDesk::Secure, |_| !none, |_| {})).collect()
    }

    /// `stopkey heard`: a press on the secure desktop, which Windows brings only to a set held there.
    fn press_secure(&self, kill: &KillSwitch, notes: &dyn Fn(StopNote)) {
        if self.secure.holds() {
            stopkey::press(kill, StopDesk::Secure, notes);
        }
    }
}

/// The stops at the PC, which raise the kill switch's stopped mark before the session hears them:
/// the stop hotkey and Stop control, the Allow control untick, Stop watching, Quit, Windows' lock
/// and session notices, a new pairing or none from RigWake Setup, which ends the session, and stage
/// 3's untick of Allow away from home (rule 9).
/// Here on the session's thread, before `Session::handle`. A face's reader raises the mark for the
/// face's stops on its thread first (`parts::FaceReader`); this raise is for the development build's
/// stand-ins and the pairing, and a second raise for the same stop does no harm. The lock screen and
/// the sign-in screen are a lock too, read by the core's own watcher.
fn raises_stop(event: &Event) -> bool {
    #[cfg(any(feature = "dev", feature = "inject"))]
    if matches!(event, Event::Desktop(Desk::Lock | Desk::Signin)) {
        return true;
    }
    matches!(
        event,
        Event::StopControl(_)
            | Event::SecureStopKey
            | Event::AllowControl { on: false }
            | Event::StopWatching
            | Event::Quit
            | Event::Locked(true)
            | Event::SessionAway
            | Event::PairingChanged { .. }
            | Event::Away { on: false }
            | Event::Untick { .. }
    )
}

/// Stage 3, step 2, Part G: the notice at the PC an action of away shows: someone watching from
/// away (the right code), a wrong code, and the switch unticked at a limit. Any other end of the
/// switch shows none.
fn away_notice(action: &Action) -> Option<NoticeKind> {
    match action {
        Action::NotifyAway => Some(NoticeKind::AwayWatching),
        Action::NotifyAwayWrong => Some(NoticeKind::AwayWrong),
        Action::AwayOff(away::By::Limit) => Some(NoticeKind::AwayLimit),
        _ => None,
    }
}

/// Stage 3, step 2, Part G (reading 20): the bond goes with the pairing it belongs to, when that
/// pairing ends or another replaces it. The same pairing read again, or a first one, is no change.
fn bond_went(old: Option<&str>, new: Option<&str>) -> bool {
    old.is_some() && old != new
}

/// News from a video thread. The texts of `NoEncoder` and `Failed` go to the log (scrubbed
/// there); the end goes to the log with the thread's numbers.
fn video_note(number: u64, event: VideoEvent, out: &mut Vec<Step>) {
    let session = ("session", Value::from(number));
    let event = match event {
        VideoEvent::Ready { width, height, hdr } => {
            out.push(line_step("video_ready", vec![session.clone()]));
            Event::VideoReady { number, width, height, hdr }
        }
        VideoEvent::NoEncoder(text) => {
            out.push(line_step("video_no_encoder", vec![session, ("text", text.into())]));
            Event::VideoNoEncoder { number }
        }
        VideoEvent::Failed(text) => {
            out.push(line_step("video_failed", vec![session, ("text", text.into())]));
            Event::VideoFailed { number }
        }
        VideoEvent::Showing(showing) => Event::Capture { number, showing },
        VideoEvent::Shape(shape) => Event::Shape { number, shape },
        VideoEvent::Bitrate { in_force, refused } => Event::Bitrate { number, in_force, refused },
        #[cfg(any(feature = "dev", feature = "inject"))]
        VideoEvent::Moved { n, result, rebuilt } => Event::CaptureMoved { number, n, result, rebuilt },
        #[cfg(any(feature = "dev", feature = "inject"))]
        VideoEvent::Again => Event::CaptureAgain { number },
        // A build with no watcher asks for no move.
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        VideoEvent::Moved { .. } | VideoEvent::Again => return,
        VideoEvent::Opened { desk, failed, ms } => {
            let mut fields = vec![session, ("desk", desk.word().into()), ("opened", failed.is_none().into()), ("ms", ms.into())];
            fields.extend(failed.map(|why| ("err", why.into())));
            out.push(line_step("capture", fields));
            return;
        }
        VideoEvent::Ended(report) => {
            let fields = vec![
                session,
                ("frames", report.frames.into()),
                ("key_frames", report.key_frames.into()),
                ("skipped", report.skipped.into()),
                ("bitrates_refused", report.bitrates_refused.into()),
            ];
            out.push(line_step("video_ended", fields));
            out.push(Step::VideoEnded { number });
            return;
        }
    };
    out.push(Step::Event(event));
}

/// What the way out takes from a note, once the session said Exit: a link that says it
/// closed, and a video thread that says it ended, with its `video_ended` line as the reader
/// gives it. Everything else is let go: the helper is closing, and nothing else matters now.
fn closing_steps(note: Note) -> Vec<Step> {
    let mut out = Vec::new();
    match note {
        Note::Link { number, event: FromLink::Closed(reason) } => out.push(Step::Event(Event::LinkClosed { number, reason })),
        Note::Video { number, event: event @ VideoEvent::Ended(_) } => video_note(number, event, &mut out),
        Note::Input(FromInput::Counted { g, counters, queue }) => out.push(Step::Counted { g, counters, queue }),
        _ => {}
    }
    out
}

/// How a publish went, as the session counts it. A network failure's text goes to the log.
fn published_note(number: u64, outcome: Result<(), NtfyError>, out: &mut Vec<Step>) {
    let outcome = outcome.map_err(|error| match error {
        NtfyError::Network(text) => {
            out.push(line_step("publish_network", vec![("session", number.into()), ("text", text.into())]));
            PublishFailure::Network
        }
        // Nothing cancels a publish; were it to happen, the message didn't go.
        NtfyError::Cancelled => PublishFailure::Network,
        NtfyError::Status(status) => PublishFailure::Status(status),
        NtfyError::Limited(kind) => PublishFailure::Limited(kind),
    });
    out.push(Step::Event(Event::Published { number, outcome }));
}

/// The log's line for a message from the phone that opened: its kind ("start" or "answer")
/// and the sealed body's size in bytes. Nothing of the body.
fn sealed_in_line(kind: &'static str, bytes: usize) -> LogLine {
    line("sealed", vec![("way", "up".into()), ("kind", kind.into()), ("bytes", bytes.into())])
}

/// The log's line for a message the helper sealed to publish: its kind (an offer, or `no`
/// and why) and the sealed body's size in bytes. Nothing of the body or the message.
fn sealed_out_line(number: u64, message: &Down, bytes: usize) -> LogLine {
    let mut fields = vec![("way", Value::from("down")), ("session", number.into())];
    match message {
        Down::Offer { .. } => fields.push(("kind", "offer".into())),
        Down::No { reason, .. } => {
            let why = match reason {
                NoReason::NoEncoder => "no_encoder",
                NoReason::Error => "error",
            };
            fields.extend([("kind", "no".into()), ("why", why.into())]);
        }
        Down::Timer { .. } => fields.push(("kind", "timer".into())),
    }
    fields.push(("bytes", bytes.into()));
    line("sealed", fields)
}

/// The log's line for a link that closed: its counters, numbers only. The development build
/// adds how long its pictures took to leave, in microseconds: the mean over the pictures it
/// sent, and the longest.
fn counters_line(number: u64, counters: &LinkCounters) -> LogLine {
    let frames = counters.frames.load(Relaxed);
    let fields = vec![
        ("session", Value::from(number)),
        ("frames", frames.into()),
        ("datagrams_dropped", counters.datagrams_dropped.load(Relaxed).into()),
        ("ctl_dropped", counters.ctl_dropped.load(Relaxed).into()),
        ("addresses", counters.addresses.load(Relaxed).into()),
        ("datagrams_in", counters.datagrams_in.load(Relaxed).into()),
        ("datagrams_heard", counters.datagrams_heard.load(Relaxed).into()),
        ("data_dropped", counters.data_dropped.load(Relaxed).into()),
        // Stage 3, step 2, Part I (reading 16): the packets the away cap dropped. `over_cap`, as
        // the knocks' line has a `capped` of its own.
        ("over_cap", counters.capped.load(Relaxed).into()),
    ];
    #[cfg(feature = "dev")]
    let fields = {
        let mut fields = fields;
        let mean = counters.pace_us_total.load(Relaxed).checked_div(frames).unwrap_or(0);
        fields.extend([("pace_avg_us", mean.into()), ("pace_max_us", counters.pace_us_max.load(Relaxed).into())]);
        fields
    };
    line("link_counters", fields)
}

/// Stage 3, step 2, Part I: the `away` line of the switch going off, and by whom in one word:
/// `menu`, `end_time`, `limit`, `bond`, `stop` or `save`.
fn away_off_line(by: &'static str) -> LogLine {
    line("away", vec![("on", false.into()), ("by", by.into())])
}

fn line(event: &'static str, fields: Vec<(&'static str, Value)>) -> LogLine {
    LogLine { event, fields }
}

fn line_step(event: &'static str, fields: Vec<(&'static str, Value)>) -> Step {
    Step::Log(line(event, fields))
}

/// The clock as the session's events see it.
fn now() -> Now {
    Now { at: Instant::now(), unix: unix_now() }
}

/// Seconds since 1970, UTC. A clock set before 1970 reads as 0.
fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// What `hello` says the pictures come from.
fn src_of(source: SourceKind) -> Src {
    match source {
        SourceKind::Desktop => Src::Desktop,
        #[cfg(feature = "dev")]
        SourceKind::Pattern { .. } => Src::Pattern,
    }
}

/// The worker's command for one of the session's orders: the same thing under its name.
fn command(order: VideoOrder) -> VideoCommand {
    match order {
        VideoOrder::ForceKey => VideoCommand::ForceKey,
        VideoOrder::SetBitrate(bitrate) => VideoCommand::SetBitrate(bitrate),
        VideoOrder::Rate { fps, bitrate } => VideoCommand::Rate { fps, bitrate },
        VideoOrder::Pause => VideoCommand::Pause,
        VideoOrder::Resume => VideoCommand::Resume,
        VideoOrder::Locked(locked) => VideoCommand::Locked(locked),
    }
}

/// The listener's news, in a word, for the log.
fn heard_word(heard: &Heard) -> &'static str {
    match heard {
        Heard::Message(_) => "message",
        Heard::Connected => "connected",
        Heard::Lost(_) => "lost",
        Heard::Dead => "dead",
    }
}

/// A pairing in use: its keys, and its two channels.
struct Paired {
    keys: Keys,
    up: Channel,
    down: Channel,
}

/// What the pairing file (or the fixed pairing) gave, written to the log: the pairing to use,
/// or None. The log says only whether there is one and, if not, why.
fn take_pairing(loaded: Loaded, log: &Log) -> Option<Paired> {
    let (paired, why) = match loaded {
        Loaded::NotPaired => (None, None),
        Loaded::Unusable(why) => (None, Some(why)),
        // Fixed words only: the crypto error's text is not for the log (step 2's security review,
        // finding 5).
        Loaded::Paired(pairing) => match derive(&pairing) {
            Ok(paired) => (Some(paired), None),
            Err(_) => (None, Some(KEYS_NOT_MADE)),
        },
    };
    let mut fields = vec![("paired", Value::from(paired.is_some()))];
    if let Some(why) = why {
        fields.push(("why", why.into()));
    }
    log.line(&line("pairing", fields));
    paired
}

/// The `pairing` line's `why` when a pairing's keys, or the bond's, couldn't be made.
const KEYS_NOT_MADE: &str = "the keys couldn't be made";
const BOND_KEYS_NOT_MADE: &str = "the bond's keys couldn't be made";

/// The keys and channels of a pairing. The pairing's own key bytes are wiped when it goes.
fn derive(pairing: &Pairing) -> Result<Paired, CryptoError> {
    Ok(Paired { keys: Keys::derive(&pairing.key)?, up: pairing.up.clone(), down: pairing.down.clone() })
}

/// The pairing in force once what is kept is read: under the bond's keys when one is kept. Keys
/// that couldn't be made leave no pairing, and the log says so, as `take_pairing` does.
fn use_bond(paired: Option<Paired>, bond: Option<Made>, log: &Log) -> Option<Paired> {
    match in_force(paired, bond) {
        Ok(paired) => paired,
        Err(_) => {
            log.line(&line("pairing", vec![("paired", false.into()), ("why", BOND_KEYS_NOT_MADE.into())]));
            None
        }
    }
}

/// The keys and channels of a made bond: `b` in the QR key's place, and its two new names.
fn bond_pairing(made: &Made) -> Result<Paired, CryptoError> {
    Ok(Paired { keys: made.keys()?, up: made.up.clone(), down: made.down.clone() })
}

/// What a `start` opens under, once the pairing is read: the bond's keys and names when a bond was
/// kept for it, else the pairing's own. No pairing, nothing, whatever is kept.
fn in_force(paired: Option<Paired>, bond: Option<Made>) -> Result<Option<Paired>, CryptoError> {
    match (paired, bond) {
        (Some(_), Some(made)) => bond_pairing(&made).map(Some),
        (paired, _) => Ok(paired),
    }
}

/// The single-instance mutex, held while the helper runs. The development build's and stage 1's,
/// in the user's own session space; the installed core takes none (`core_start`).
#[cfg(not(feature = "inject"))]
struct Instance(HANDLE);

#[cfg(not(feature = "inject"))]
impl Instance {
    /// Claims `name` for this process. None when another copy holds it already.
    fn claim(name: &str) -> windows::core::Result<Option<Instance>> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is a zero-ended text that lives through the call; no security
        // attributes. The handle it gives is ours to close.
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }?;
        // The call succeeded, so the thread's last error says whether the mutex was there already.
        if WIN32_ERROR::from_thread() == ERROR_ALREADY_EXISTS {
            // SAFETY: the handle was opened just above and is closed only here.
            let _ = unsafe { CloseHandle(handle) };
            return Ok(None);
        }
        Ok(Some(Instance(handle)))
    }
}

#[cfg(not(feature = "inject"))]
impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: opened in `claim` and closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The core's one way to its parts, the face and the ask. The core hands it a message for one of
/// them and knows nothing of how it gets there; what they say comes back to the session thread as
/// notes (`Note::FaceSaid`, `Note::AskSaid`), and a face's stop raises the stopped mark first, on
/// the thread that heard it (`parts::FaceReader`). Both builds that have a core reach their parts by
/// their pipes (`Piped`); a build with no core has none (`NoParts`).
trait PartLink: Send {
    /// For the face. Whether it was taken: a face runs and its queue had room.
    fn to_face(&self, said: ToFace) -> bool;
    /// For the ask. A build with no core puts no question.
    #[cfg_attr(not(any(feature = "dev", feature = "inject")), allow(dead_code))]
    fn to_ask(&self, said: ToAsk);
    /// The core is done: the face goes.
    fn close(&self);
}

/// The link of a build with no core: it has no face and no ask, so nothing is taken.
#[cfg(not(any(feature = "dev", feature = "inject")))]
struct NoParts;

#[cfg(not(any(feature = "dev", feature = "inject")))]
impl PartLink for NoParts {
    fn to_face(&self, _: ToFace) -> bool {
        false
    }

    fn to_ask(&self, _: ToAsk) {}

    fn close(&self) {}
}

/// A part's process, as the core holds it (2.9): its id, for the input thread's `own`, and its end.
#[cfg(any(feature = "dev", feature = "inject"))]
trait PartProcess: Send {
    /// Its process id.
    fn id(&self) -> u32;
    /// Whether it has ended by itself.
    fn ended(&mut self) -> bool;
    /// Ends it now.
    fn end(&mut self);
}

/// The development build's parts: this program, started by `start::start_part`.
#[cfg(feature = "dev")]
impl PartProcess for std::process::Child {
    fn id(&self) -> u32 {
        std::process::Child::id(self)
    }

    fn ended(&mut self) -> bool {
        matches!(self.try_wait(), Ok(Some(_)))
    }

    fn end(&mut self) {
        crate::start::end_part(self);
    }
}

/// The user's token at the core's session, as the sign-in ask got it (`SignIn::ask`): the
/// installed core starts the face with it, and closes it at once when no face starts. The
/// development build's parts run as Claude's account, with no token.
#[cfg(feature = "inject")]
type UserToken = local::token::Token;
#[cfg(not(feature = "inject"))]
type UserToken = ();

/// The step at which a part's start failed, as its line says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "inject"), allow(dead_code))]
enum StartStep {
    /// Its two pipes couldn't be made.
    Pipe,
    /// No user token was in hand for the face.
    Token,
    /// Program Files or System32, as Windows names them, couldn't be read.
    Place,
    /// The start itself: Windows' start of the program, with its environment and its list.
    Start,
    /// The core's two threads for its pipes couldn't start.
    Threads,
    /// Not built: the tests' starter that starts nothing.
    #[cfg(test)]
    NotBuilt,
}

#[cfg_attr(not(any(feature = "dev", feature = "inject")), allow(dead_code))]
impl StartStep {
    fn word(self) -> &'static str {
        match self {
            StartStep::Pipe => "pipe",
            StartStep::Token => "token",
            StartStep::Place => "place",
            StartStep::Start => "start",
            StartStep::Threads => "threads",
            #[cfg(test)]
            StartStep::NotBuilt => "not_built",
        }
    }
}

/// A failed start of a part: the step, and Windows' number (0 when Windows gave none). No text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(feature = "dev", feature = "inject")), allow(dead_code))]
struct StartFailed {
    step: StartStep,
    err: u32,
}

#[cfg_attr(not(feature = "inject"), allow(dead_code))]
impl StartFailed {
    fn at(step: StartStep, err: u32) -> StartFailed {
        StartFailed { step, err }
    }

    /// From an error of the standard library's: its Windows number only.
    fn of(step: StartStep, error: &io::Error) -> StartFailed {
        StartFailed { step, err: crate::log::os_number(error) }
    }
}

/// A line for a failure: `event`, the part's number when there is one, the step as a fixed word and
/// Windows' number. Never Windows' text.
#[cfg_attr(not(any(feature = "dev", feature = "inject")), allow(dead_code))]
fn failed_line(event: &'static str, part: Option<(&'static str, u64)>, step: &'static str, err: u32) -> LogLine {
    let mut fields: Vec<(&'static str, Value)> = part.into_iter().map(|(name, n)| (name, n.into())).collect();
    fields.extend([("step", step.into()), ("err", err.into())]);
    line(event, fields)
}

/// A stop thread that couldn't start (`open`, `name` and `enter` are the secure desktop's: opening it,
/// its name, going there), or that ended by itself (`ended`): its desktop, the step and Windows' number.
fn stop_failed_line(desk: StopDesk, step: &'static str, err: u32) -> LogLine {
    let mut said = failed_line("hotkey_failed", None, step, err);
    said.fields.insert(0, ("desk", desk.word().into()));
    said
}

/// The `ask` `shown` line: the question up as its word, how the ask's window is hidden from
/// capture, and whether the ask runs at high. Fixed words only: never the digits.
#[cfg(any(feature = "dev", feature = "inject"))]
fn ask_shown_line(q: &'static str, hidden: bond::Hidden, high: bool) -> LogLine {
    line("ask", vec![("what", "shown".into()), ("q", q.into()), ("hidden", hidden.word().into()), ("high", high.into())])
}

/// The core's one way to start a part on the part's two ends. The development build starts this
/// program with the part's word (`OwnProgram`). The installed build starts the face with the
/// user's token by the one start in `local/startas.rs` (`RealStarter`). `user` is that token: the
/// face's, given by the sign-in ask; the ask's, the administrator half of the owner's
/// (`admin_half`). The development build's parts get none.
#[cfg(any(feature = "dev", feature = "inject"))]
trait Starter: Send {
    fn start(&self, part: crate::start::Part, ends: crate::pipe::PartEnds, user: Option<UserToken>) -> Result<Box<dyn PartProcess>, StartFailed>;
}

/// The development build's start: this program, `--face` or `--ask`.
#[cfg(feature = "dev")]
struct OwnProgram;

#[cfg(feature = "dev")]
impl Starter for OwnProgram {
    fn start(&self, part: crate::start::Part, ends: crate::pipe::PartEnds, _: Option<UserToken>) -> Result<Box<dyn PartProcess>, StartFailed> {
        let child = crate::start::start_part(part, ends).map_err(|error| StartFailed::of(StartStep::Start, &error))?;
        Ok(Box::new(child))
    }
}

/// A starter that starts nothing: every start fails, as not built, and the part's two ends go
/// unused. The tests' stand-in for a build with no start.
#[cfg(test)]
struct NotBuilt;

#[cfg(test)]
impl Starter for NotBuilt {
    fn start(&self, _: crate::start::Part, _: crate::pipe::PartEnds, _: Option<UserToken>) -> Result<Box<dyn PartProcess>, StartFailed> {
        Err(StartFailed::at(StartStep::NotBuilt, 0))
    }
}

/// The installed core's start (Part I). Program Files and System32 are asked of Windows once, as
/// the core starts, never read from the program's own path or the environment. Each part gets the
/// token it is given, System32 as its folder and exactly its two ends (`start::plan`), and runs in
/// the core's job, as the core's child. The face gets the user's token and the user's environment;
/// the ask (Part J) the administrator half of the owner's token, for this start only, and the
/// core's own environment, never the user's.
#[cfg(feature = "inject")]
struct RealStarter {
    program_files: Option<PathBuf>,
    system32: Option<PathBuf>,
}

#[cfg(feature = "inject")]
impl RealStarter {
    fn new() -> RealStarter {
        RealStarter { program_files: local::place::program_files().ok(), system32: local::place::system32().ok() }
    }
}

#[cfg(feature = "inject")]
impl Starter for RealStarter {
    fn start(&self, part: crate::start::Part, ends: crate::pipe::PartEnds, user: Option<UserToken>) -> Result<Box<dyn PartProcess>, StartFailed> {
        use std::os::windows::io::OwnedHandle;
        let token = user.ok_or(StartFailed::at(StartStep::Token, 0))?;
        let (Some(program_files), Some(system32)) = (&self.program_files, &self.system32) else {
            return Err(StartFailed::at(StartStep::Place, 0));
        };
        let crate::pipe::PartEnds { reads, writes } = ends;
        let plan = crate::start::plan(part, program_files, system32, OwnedHandle::from(reads), OwnedHandle::from(writes))
            .ok_or(StartFailed::at(StartStep::Place, 0))?;
        let crate::start::StartPlan { program, line, folder, environment, handles } = plan;
        let started = local::startas::start(local::startas::Plan {
            token: &token,
            program: &program,
            line: &line,
            folder: &folder,
            job: None,
            ends: Some(handles),
            user_environment: environment == crate::start::Environment::User,
        })
        .map_err(|err| StartFailed::at(StartStep::Start, err))?;
        Ok(Box::new(RealPart(started)))
    }
}

/// A part the installed core started: its handle, held while the core holds the part, so its id
/// can't pass to another program.
#[cfg(feature = "inject")]
struct RealPart(local::startas::Started);

#[cfg(feature = "inject")]
impl PartProcess for RealPart {
    fn id(&self) -> u32 {
        self.0.id()
    }

    fn ended(&mut self) -> bool {
        local::startas::wait(&self.0, 0)
    }

    fn end(&mut self) {
        local::startas::end(&self.0);
    }
}

/// How many lines for a face may wait to be written. A face that reads none of them for so long is
/// taken as ended, so the core never waits on it. As many of the face's messages may wait for the
/// session thread (2.1): one more ends the face's pipe.
#[cfg(any(feature = "dev", feature = "inject"))]
const FACE_QUEUE: usize = 64;
/// How many lines for an ask may wait to be written: its question and a few pretend clicks. An ask
/// that reads none of them is taken as ended. As many of the ask's messages may wait for the
/// session thread: one more ends the ask's pipe.
#[cfg(any(feature = "dev", feature = "inject"))]
const ASK_QUEUE: usize = 8;
/// How long a face that ended, or was closed, has to go by itself before it is made to.
#[cfg(any(feature = "dev", feature = "inject"))]
const FACE_LEAVE: Duration = Duration::from_secs(2);

/// The way to the face that runs now: its number and the line queue its writer thread empties.
#[cfg(any(feature = "dev", feature = "inject"))]
struct FaceLine {
    face: u64,
    lines: mpsc::SyncSender<String>,
}

/// The face's way, shared by the link and the executor, which sets it at each start.
#[cfg(any(feature = "dev", feature = "inject"))]
type FaceWay = Arc<std::sync::Mutex<Option<FaceLine>>>;

/// The face's way, also after a thread panicked while holding it (its value is whole).
#[cfg(any(feature = "dev", feature = "inject"))]
fn face_way(way: &FaceWay) -> std::sync::MutexGuard<'_, Option<FaceLine>> {
    way.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The way to the ask that is up: its number and the line queue its writer thread empties.
#[cfg(any(feature = "dev", feature = "inject"))]
struct AskLine {
    ask: u64,
    lines: mpsc::SyncSender<String>,
}

/// The ask's way, shared by the link and the executor, which sets it at each start.
#[cfg(any(feature = "dev", feature = "inject"))]
type AskWay = Arc<std::sync::Mutex<Option<AskLine>>>;

/// The ask's way, also after a thread panicked while holding it (its value is whole).
#[cfg(any(feature = "dev", feature = "inject"))]
fn ask_way(way: &AskWay) -> std::sync::MutexGuard<'_, Option<AskLine>> {
    way.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The link of the split build, both builds that have a core: each message for the face goes to
/// its pipe, and each for the ask to the pipe of the ask that is up, which the executor started for
/// its question. Nothing is answered here: the answer comes back over that ask's pipe, for the core
/// to judge (`parts::Asks`). A part whose queue is full, or whose writer has ended, is taken as
/// ended at once: its way is dropped, and the session thread hears it. Never waits.
#[cfg(any(feature = "dev", feature = "inject"))]
struct Piped {
    way: FaceWay,
    ask: AskWay,
    notes: Sender<Note>,
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl PartLink for Piped {
    fn to_face(&self, said: ToFace) -> bool {
        let mut way = face_way(&self.way);
        let Some(face) = way.as_ref() else { return false };
        if face.lines.try_send(parts::line(&said)).is_err() {
            let ended = face.face;
            *way = None;
            let _ = self.notes.send(Note::FaceEnded { face: ended });
            return false;
        }
        true
    }

    fn to_ask(&self, said: ToAsk) {
        let mut way = ask_way(&self.ask);
        let Some(ask) = way.as_ref() else { return };
        if ask.lines.try_send(parts::line(&said)).is_err() {
            let ended = ask.ask;
            *way = None;
            let _ = self.notes.send(Note::AskEnded { ask: ended });
        }
    }

    /// The face's and the ask's queues go: their writers end and close the pipes, and the parts,
    /// seeing the end, go too.
    fn close(&self) {
        *face_way(&self.way) = None;
        *ask_way(&self.ask) = None;
    }
}

/// A part's two threads, as the core holds them: the queue its writer empties, the mark that ends
/// both (2.9), and the threads themselves.
#[cfg(any(feature = "dev", feature = "inject"))]
struct PartThreads {
    lines: mpsc::SyncSender<String>,
    over: Arc<AtomicBool>,
    /// The core lets them go: each ends by itself, as `part_threads` says. A test joins them.
    #[cfg_attr(not(test), allow(dead_code))]
    threads: [JoinHandle<()>; 2],
}

/// Starts a part's two threads on the core's ends of its pipes. The writer writes the queue's lines
/// (at most `most` waiting) to the part's input; `read` reads the part's output. Each ends at its
/// pipe's end, and also once the part is ended (`over`), whatever its pipes do: the writer at once,
/// with its queue gone, and the reader at its next line, which it does not read. The writer's end
/// is the part's end (`ended`); the reader says its own.
#[cfg(any(feature = "dev", feature = "inject"))]
fn part_threads(
    names: [&str; 2],
    core: crate::pipe::CoreEnds,
    most: usize,
    ended: impl FnOnce() + Send + 'static,
    read: impl FnOnce(std::io::PipeReader, &AtomicBool) + Send + 'static,
) -> io::Result<PartThreads> {
    let crate::pipe::CoreEnds { reads, mut writes } = core;
    let (lines, queue) = mpsc::sync_channel::<String>(most);
    let over = Arc::new(AtomicBool::new(false));
    let writer_over = Arc::clone(&over);
    let writer = thread::Builder::new().name(names[0].into()).spawn(move || {
        for line in queue {
            if writer_over.load(Ordering::Acquire) || crate::pipe::write_line(&mut writes, &line).is_err() {
                break;
            }
        }
        // The pipe closes here, as `writes` goes: the part sees its end.
        drop(writes);
        ended();
    })?;
    let reader_over = Arc::clone(&over);
    // A reader that can't start: the queue goes with `lines`, so the writer ends too.
    let reader = thread::Builder::new().name(names[1].into()).spawn(move || read(reads, &reader_over))?;
    Ok(PartThreads { lines, over, threads: [writer, reader] })
}

/// Reads an ask's output (2.1): each line as the ask's words (`parts::Reader`), at most
/// `parts::LINES_A_SECOND` a second, until the ask is ended (`over`). A bad line ends the pipe,
/// and so does one more line in a second than the cap, unread; nothing after either is read. Each
/// message goes to `each`, which says whether to read on. A face's pipe has its own reader
/// (`read_face`), as a face's stops must never be lost.
#[cfg(any(feature = "dev", feature = "inject"))]
fn read_part<M: parts::Message>(from: impl io::Read, over: &AtomicBool, mut each: impl FnMut(M) -> bool) {
    let mut read = parts::Reader::<M>::new();
    let mut cap = parts::LineCap::default();
    crate::pipe::lines(from, |text| {
        if over.load(Ordering::Acquire) || !cap.take(Instant::now()) {
            return false;
        }
        match read.read(text) {
            Ok(said) => each(said),
            Err(_) => false,
        }
    });
}

/// Starts face `face`: two pipes, the face's process through `starter` with the user's token
/// `user`, and its two threads. Either thread's end (the pipe ended, a bad line, the cap, a full
/// queue, a write that failed, the face ended) is the face's end. The core holds the process, to
/// end it. A failure says its step and Windows' number.
#[cfg(any(feature = "dev", feature = "inject"))]
fn start_face(
    face: u64,
    (starter, user): (&dyn Starter, Option<UserToken>),
    kill: &KillSwitch,
    lock: &Arc<dyn LockRead>,
    notes: &Sender<Note>,
) -> Result<(Box<dyn PartProcess>, PartThreads, FaceAlive), StartFailed> {
    let (core, part) = crate::pipe::pair().map_err(|error| StartFailed::of(StartStep::Pipe, &error))?;
    let mut process = starter.start(crate::start::Part::Face, part, user)?;
    match face_threads(face, core, kill, lock, notes) {
        Ok((threads, alive)) => Ok((process, threads, alive)),
        Err(error) => {
            process.end();
            Err(StartFailed::of(StartStep::Threads, &error))
        }
    }
}

/// When face's reader last read its `alive`, for the session thread to count (`parts::FaceLife`).
/// Kept by the reader itself, so a session thread that was busy still sees an answer that came.
#[cfg(any(feature = "dev", feature = "inject"))]
type FaceAlive = Arc<std::sync::Mutex<Option<Instant>>>;

/// The face's two threads on the core's ends of its pipes (`part_threads`, `read_face`).
#[cfg(any(feature = "dev", feature = "inject"))]
fn face_threads(
    face: u64,
    core: crate::pipe::CoreEnds,
    kill: &KillSwitch,
    lock: &Arc<dyn LockRead>,
    notes: &Sender<Note>,
) -> io::Result<(PartThreads, FaceAlive)> {
    let ended = notes.clone();
    let (kill, lock, notes) = (kill.clone(), Arc::clone(lock), notes.clone());
    let alive = FaceAlive::default();
    let heard = Arc::clone(&alive);
    let queue = parts::PartQueue::new(FACE_QUEUE);
    let threads = part_threads(
        ["face-write", "face-read"],
        core,
        FACE_QUEUE,
        move || {
            let _ = ended.send(Note::FaceEnded { face });
        },
        move |reads, over| read_face(reads, face, (&kill, lock.as_ref()), &queue, over, &heard, &notes),
    )?;
    Ok((threads, alive))
}

/// Reads face `face`'s output, as `parts::FaceReader` says: at most `parts::LINES_A_SECOND` lines a
/// second, until a bad line, a full queue or the face's end (`over`). A stop raises the stopped mark
/// first, on this thread; then each message takes a place in the face's queue to the session thread.
/// A stop in the line that ends the pipe is still handed on, with no place, so none is lost. Its
/// `alive` is kept here, in `alive`, and takes no place. A face's unlock is taken only when the
/// core's own read agrees (`believed`). The pipe's end is the face's end.
#[cfg(any(feature = "dev", feature = "inject"))]
fn read_face(
    from: impl io::Read,
    face: u64,
    (kill, lock): (&KillSwitch, &dyn LockRead),
    queue: &parts::PartQueue,
    over: &AtomicBool,
    alive: &std::sync::Mutex<Option<Instant>>,
    notes: &Sender<Note>,
) {
    let mut reader = parts::FaceReader::new(face, queue.clone());
    let takes = |said: &FromFace| believed(said, lock);
    // The last notes, each with no place: a stop in the line that ended the pipe, then the untick.
    let end = |stop: Option<FromFace>, untick: bool| {
        for said in stop.into_iter().chain(untick.then_some(FromFace::AllowOff)) {
            let _ = notes.send(Note::FaceSaid { face, said, place: None });
        }
    };
    let stopped = crate::pipe::lines(from, |text| match reader.line(text, Instant::now(), over.load(Ordering::Acquire), kill, &takes) {
        parts::FaceLine::Alive => {
            *alive.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Instant::now());
            true
        }
        parts::FaceLine::Skip => true,
        parts::FaceLine::Pass(said, place) => notes.send(Note::FaceSaid { face, said, place: Some(place) }).is_ok(),
        parts::FaceLine::End { stop, untick } => {
            end(stop, untick);
            false
        }
    });
    // A line the pipe itself refused is a bad line: the face misbehaved.
    if matches!(stopped, crate::pipe::Stop::Long | crate::pipe::Stop::NotText)
        && let parts::FaceLine::End { stop, untick } = reader.bad_line(kill)
    {
        end(stop, untick);
    }
    let _ = notes.send(Note::FaceEnded { face });
}

/// Whether the core takes a face's message as it is. A face's unlock gives access back, so the core
/// believes it only when its own read says the session is unlocked now. Every other message only
/// takes access away, asks, or reports.
#[cfg(any(feature = "dev", feature = "inject"))]
fn believed(said: &FromFace, lock: &dyn LockRead) -> bool {
    match said {
        FromFace::Session(SessionNews::Unlocked) => lock.locked() == Some(false),
        _ => true,
    }
}

/// Starts ask `ask` for one question: two pipes, the ask's process through `starter`, and its two
/// threads. The writer writes the queue's lines to the ask's input, the question first; the reader
/// reads the ask's output (`read_ask`). Either thread's end is the ask's end. The core holds the
/// process, to end it. `admin` is the administrator half of the owner's token, for this start
/// only: the installed core's; the development build's stand-in gets none.
#[cfg(any(feature = "dev", feature = "inject"))]
fn start_ask(ask: u64, starter: &dyn Starter, notes: &Sender<Note>, admin: Option<UserToken>) -> Result<(Box<dyn PartProcess>, PartThreads), StartFailed> {
    let (core, part) = crate::pipe::pair().map_err(|error| StartFailed::of(StartStep::Pipe, &error))?;
    let mut process = starter.start(crate::start::Part::Ask, part, admin)?;
    let ended = notes.clone();
    let notes = notes.clone();
    let queue = parts::PartQueue::new(ASK_QUEUE);
    let threads = part_threads(
        ["ask-write", "ask-read"],
        core,
        ASK_QUEUE,
        move || {
            let _ = ended.send(Note::AskEnded { ask });
        },
        move |reads, over| read_ask(reads, ask, &queue, over, &notes),
    );
    match threads {
        Ok(threads) => Ok((process, threads)),
        Err(error) => {
            process.end();
            Err(StartFailed::of(StartStep::Threads, &error))
        }
    }
}

/// Reads ask `ask`'s output (`read_part`): each message, as the ask's words, is handed on by the
/// ask's number for the core to judge, each with its place in the ask's queue to the session
/// thread. A bad line (not the ask's word, not one JSON object, over 1 KB, not UTF-8, cut off), one
/// line too many in a second, or a full queue ends the pipe: nothing after it is read, and the ask
/// has ended.
#[cfg(any(feature = "dev", feature = "inject"))]
fn read_ask(from: impl io::Read, ask: u64, queue: &parts::PartQueue, over: &AtomicBool, notes: &Sender<Note>) {
    read_part::<FromAsk>(from, over, |said| {
        let Some(place) = queue.take() else { return false };
        notes.send(Note::AskSaid { ask, said, place }).is_ok()
    });
    let _ = notes.send(Note::AskEnded { ask });
}

/// The split build: parts on their way out, each made to end at its time.
#[cfg(any(feature = "dev", feature = "inject"))]
type Leaving = Vec<(Box<dyn PartProcess>, Instant)>;

/// The parts on their way out that ended are let go; those whose time ran out are ended.
#[cfg(any(feature = "dev", feature = "inject"))]
fn reap(leaving: &mut Leaving, now: Instant) {
    leaving.retain_mut(|(process, at)| {
        if process.ended() {
            return false;
        }
        if *at <= now {
            process.end();
            return false;
        }
        true
    });
}

/// On the way out: the parts still running have until `until` to go, then they are ended.
#[cfg(any(feature = "dev", feature = "inject"))]
fn end_all(leaving: &mut Leaving, until: Instant) {
    while !leaving.is_empty() && Instant::now() < until {
        reap(leaving, Instant::now());
        thread::sleep(Duration::from_millis(20));
    }
    for (process, _) in leaving.iter_mut() {
        process.end();
    }
    leaving.clear();
}

/// The split build: a part that runs, as the core holds it (2.9): its number, its process, and the
/// mark that ends its two threads.
#[cfg(any(feature = "dev", feature = "inject"))]
struct Held {
    number: u64,
    process: Box<dyn PartProcess>,
    over: Arc<AtomicBool>,
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl Held {
    /// Ended now: its threads stop, and its process is made to end at once.
    fn end(mut self) {
        self.over.store(true, Ordering::Release);
        self.process.end();
    }

    /// Closed: its threads stop, and its process has until `until` to go by itself.
    fn close(self, until: Instant) -> (Box<dyn PartProcess>, Instant) {
        self.over.store(true, Ordering::Release);
        (self.process, until)
    }
}

/// The split build: the ask programs, the one up now and those on their way out. The core starts
/// one for each question, and closes it at the question's end.
#[cfg(any(feature = "dev", feature = "inject"))]
struct Asking {
    way: AskWay,
    /// The ask that is up.
    now: Option<Held>,
    leaving: Leaving,
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl Asking {
    fn new(way: AskWay) -> Asking {
        Asking { way, now: None, leaving: Vec::new() }
    }

    /// The ask that is up, by number.
    fn up(&self) -> Option<u64> {
        self.now.as_ref().map(|held| held.number)
    }

    /// Ask `ask` goes: its way is dropped, so its pipe closes and it sees the end, its threads stop,
    /// and it has `FACE_LEAVE` to go before it is ended.
    fn close(&mut self, ask: u64, now: Instant) {
        if self.up() != Some(ask) {
            return;
        }
        let Some(held) = self.now.take() else { return };
        let mut way = ask_way(&self.way);
        if way.as_ref().is_some_and(|line| line.ask == ask) {
            *way = None;
        }
        self.leaving.push(held.close(now + FACE_LEAVE));
    }

    fn deadline(&self) -> Option<Instant> {
        self.leaving.iter().map(|(_, at)| *at).min()
    }

    /// The process ids of the asks the core holds: the one up and those on their way out.
    fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.now.iter().map(|held| held.process.id()).chain(self.leaving.iter().map(|(process, _)| process.id()))
    }
}

/// On every way out of the session thread, a panic included: the ask's pipe closes, and every ask
/// still running is ended, so none outlives the core.
#[cfg(any(feature = "dev", feature = "inject"))]
impl Drop for Asking {
    fn drop(&mut self) {
        *ask_way(&self.way) = None;
        let until = Instant::now() + FACE_LEAVE;
        if let Some(held) = self.now.take() {
            self.leaving.push(held.close(until));
        }
        end_all(&mut self.leaving, until);
    }
}

/// The split build: the faces the core starts, the one that runs now and those on their way out,
/// and their count (`parts::FaceLife`).
#[cfg(any(feature = "dev", feature = "inject"))]
struct Faces {
    way: FaceWay,
    /// The face that runs now.
    now: Option<Held>,
    /// When the face that runs now last said `alive`, as its reader keeps it.
    alive: FaceAlive,
    /// Faces that were closed, each made to end at its time if it hasn't by then.
    leaving: Leaving,
    /// Which face runs, its sign of life, its newest view, its ends and the next start.
    life: parts::FaceLife,
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl Faces {
    fn new(way: FaceWay) -> Faces {
        Faces { way, now: None, alive: FaceAlive::default(), leaving: Vec::new(), life: parts::FaceLife::new(Instant::now()) }
    }

    /// The soonest time something is due: a start, a sign of life asked or missed, or a face made
    /// to end.
    fn deadline(&self) -> Option<Instant> {
        let leave = self.leaving.iter().map(|(_, at)| *at).min();
        match (self.life.deadline(), leave) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The faces on their way out that ended are let go; those whose time ran out are ended.
    fn reap(&mut self, now: Instant) {
        reap(&mut self.leaving, now);
    }

    /// The process ids of the faces the core holds: the one that runs and those on their way out.
    fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.now.iter().map(|held| held.process.id()).chain(self.leaving.iter().map(|(process, _)| process.id()))
    }

    /// The face that runs now, taken off its way: no line goes to it again.
    fn take_now(&mut self, face: u64) -> Option<Held> {
        if self.now.as_ref().is_none_or(|held| held.number != face) {
            return None;
        }
        let mut way = face_way(&self.way);
        if way.as_ref().is_some_and(|line| line.face == face) {
            *way = None;
        }
        self.now.take()
    }

    /// Face `face` is ended now: its threads stop and its process is made to end at once.
    fn end_now(&mut self, face: u64) {
        if let Some(held) = self.take_now(face) {
            held.end();
        }
    }

    /// Face `face` goes: its pipe closes so it sees the end, its threads stop, and it has
    /// `FACE_LEAVE` to go before it is ended.
    fn close_now(&mut self, face: u64, now: Instant) {
        if let Some(held) = self.take_now(face) {
            self.leaving.push(held.close(now + FACE_LEAVE));
        }
    }
}

/// On every way out of the session thread, a panic included: the face's pipe closes, and every face
/// still running is ended, so none outlives the core. On the normal way out they have had their
/// time already.
#[cfg(any(feature = "dev", feature = "inject"))]
impl Drop for Faces {
    fn drop(&mut self) {
        *face_way(&self.way) = None;
        let until = Instant::now() + FACE_LEAVE;
        if let Some(held) = self.now.take() {
            self.leaving.push(held.close(until));
        }
        end_all(&mut self.leaving, until);
    }
}

/// Waits at most `most` for `thread` to end, and joins it if it did.
fn join_within(thread: JoinHandle<()>, most: Duration) {
    let until = Instant::now() + most;
    while !thread.is_finished() && Instant::now() < until {
        thread::sleep(Duration::from_millis(10));
    }
    if thread.is_finished() {
        let _ = thread.join();
    }
}

// ---- The core's start (full access, build step 2, Part H) ----
//
// The core takes no named lock (step 2's security review, finding 4): a normal program could make
// the name first and keep every core down. One core at a time is the service's: only the system
// passes the core's first check, only the service starts `--core` as the system, and it starts one
// only when none runs, starts or ends (`service::Machine`), and ends the old one's job first.

/// Why a core ended at its start, before it served anything. Each is its own exit code, so the
/// service's `core_end` line tells them apart. A panic in the core ends it with `log::PANIC_CODE`.
/// Code 12 was a second core's, while the core took a named lock; it is given to nothing now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreEnd {
    /// It does not run as the system, or its own account could not be read. Nothing was opened.
    NotSystem,
    /// It is not the program under Program Files as Windows names it, or that could not be read.
    Place,
    /// ProgramData could not be read, or a folder failed its check. No file was opened.
    Folder,
    /// The folders passed, but screen.log could not be opened.
    Log,
    /// Its first act failed: libraries from System32 only and the extension points off. Its log
    /// opened and says so.
    Narrow,
}

impl CoreEnd {
    /// The core's exit code.
    pub fn code(self) -> i32 {
        match self {
            CoreEnd::NotSystem => 10,
            CoreEnd::Place => 11,
            CoreEnd::Folder => 13,
            CoreEnd::Log => 14,
            CoreEnd::Narrow => 15,
        }
    }
}

/// Windows, as the core's start uses it. The installed build's is `RealCore`: each method one call
/// into a thin file under `src/local/`, the standard library or the store. The tests make one up.
pub trait CoreHost {
    /// What keeps the three folders open for the core's run.
    type Kept;
    /// The open screen.log.
    type Log;

    /// How the core's first act went, done before its start. Err: Windows' number.
    fn narrowed(&mut self) -> Result<(), u32>;
    /// The account in the core's own token, as Windows' text form. It goes into no line.
    fn own_account(&mut self) -> Option<String>;
    /// The program's own path, and Program Files and System32 as Windows names them.
    fn own_path(&mut self) -> Option<PathBuf>;
    fn program_files(&mut self) -> Option<PathBuf>;
    fn system32(&mut self) -> Option<PathBuf>;
    /// ProgramData as Windows names it.
    fn program_data(&mut self) -> Option<PathBuf>;
    /// The three folders under it checked on kept handles, each after the one it sits in.
    fn check(&mut self, program_data: &Path) -> Checked<Self::Kept>;
    /// Opens screen.log to add to it.
    fn open_log(&mut self, file: &Path) -> Option<Self::Log>;
    /// Writes one last line in it and closes it, and waits a little for the line to be in the file.
    fn last_line(&mut self, log: Self::Log, line: &LogLine);
    /// The installer's account, from the account file.
    fn account(&mut self, store: &Store) -> Option<AccountId>;
    /// The core's own session, and Windows' answer for the one at the PC's screen.
    fn session(&mut self) -> Option<u32>;
    fn console(&mut self) -> u32;
}

/// The mark of a core that passed its own check that it runs as the system. Only `core_start`
/// makes one, after that check and the others passed. With it, at full reach, stage 2's rule for a
/// helper started as administrator is not for the core (`started_for`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsSystem(());

/// What a core holds once its start passed, for its whole run.
pub struct CoreBegun<H: CoreHost> {
    /// It runs as the system: its own check said so.
    pub system: AsSystem,
    pub kept: Vec<H::Kept>,
    pub log: H::Log,
    pub store: Store,
    /// The installer's account. None when the account file is missing or holds anything else:
    /// then nobody is the owner.
    pub known: Option<AccountId>,
    /// The lines for the log once it is open: `narrow`, `started`, the three folders' and `account`.
    pub lines: Vec<LogLine>,
}

/// The core's start, in this order, before anything else is opened: it must run as the system; it
/// must be the program under Program Files; the three folders are checked on kept handles, so a
/// failed check ends it before any file is opened; then screen.log is opened, and then the account
/// file read. The first that fails ends the core. Its first act came before all of it (main.rs;
/// build step 3, Part H): how it went is the log's first line, and a failed one ends the core there,
/// before the account file. It takes no named lock: one core at a time is the service's (see above).
pub fn core_start<H: CoreHost>(host: &mut H) -> Result<CoreBegun<H>, CoreEnd> {
    if !account::is_system(host.own_account().as_deref()) {
        return Err(CoreEnd::NotSystem);
    }
    let own = host.own_path();
    let program_files = host.program_files();
    let system32 = host.system32();
    if service::place(own.as_deref(), program_files.as_deref(), system32.as_deref()) != service::Place::Ok {
        return Err(CoreEnd::Place);
    }
    let Some(program_data) = host.program_data() else {
        return Err(CoreEnd::Folder);
    };
    let checked = host.check(&program_data);
    let folders = checked.lines();
    let Some(kept) = checked.into_kept() else {
        return Err(CoreEnd::Folder);
    };
    let Ok(store) = Store::installed_under(&program_data) else {
        return Err(CoreEnd::Folder);
    };
    let Some(log) = host.open_log(&store.log_file()) else {
        return Err(CoreEnd::Log);
    };
    let narrowed = host.narrowed();
    let narrow = narrow_line(Mode::Core, narrowed);
    if narrowed.is_err() {
        host.last_line(log, &narrow);
        return Err(CoreEnd::Narrow);
    }
    let known = host.account(&store);
    let facts = StartFacts {
        mode: Mode::Core.word().trim_start_matches('-'),
        system: Some(true),
        session: host.session(),
        console: service::console_of(host.console()),
        reach: Some(Reach::Full),
    };
    let mut lines = vec![narrow, started_line(Src::Desktop, &facts)];
    lines.extend(folders);
    lines.push(account_line(known.is_some()));
    Ok(CoreBegun { system: AsSystem(()), kept, log, store, known, lines })
}

/// What the `started` line says of the run, from Part H: the mode, whether it runs as the system,
/// its own session and the one at the PC's screen, and its reach. Null where the build can't say.
pub struct StartFacts {
    pub mode: &'static str,
    pub system: Option<bool>,
    pub session: Option<u32>,
    pub console: Option<u32>,
    pub reach: Option<Reach>,
}

/// The reach in a word.
fn reach_word(reach: Reach) -> &'static str {
    match reach {
        Reach::Normal => "normal",
        Reach::Full => "full",
    }
}

/// `started`: the version, the pictures' source, and the run's facts. Fixed words and numbers only.
fn started_line(src: Src, facts: &StartFacts) -> LogLine {
    line(
        "started",
        vec![
            ("version", VERSION.into()),
            ("src", src.word().into()),
            ("mode", facts.mode.into()),
            ("system", facts.system.into()),
            ("session", facts.session.into()),
            ("console", facts.console.into()),
            ("reach", facts.reach.map(reach_word).into()),
        ],
    )
}

/// `account`: whether the account file named the installer. Never the id.
fn account_line(known: bool) -> LogLine {
    line("account", vec![("known", known.into())])
}

/// The development build's facts: its own words, as Windows is not asked.
#[cfg(not(feature = "inject"))]
fn build_facts() -> StartFacts {
    #[cfg(feature = "dev")]
    let reach = Some(CORE_REACH);
    #[cfg(not(feature = "dev"))]
    let reach = None;
    StartFacts { mode: "dev", system: None, session: None, console: None, reach }
}

// ---- Who is served (Part H, reading 11) ----

/// How often the core asks Windows who is signed in at its session, while no face runs.
const SIGN_IN_EVERY: Duration = Duration::from_secs(2);

/// Who is signed in at the core's session, as the core last asked. Only the installer's account
/// is served: another account shows as locked and gets no face, and with nobody there no face
/// starts. Pure: the asking is the caller's.
struct SignIn {
    known: Option<AccountId>,
    who: Option<Who>,
    next: Option<Instant>,
}

impl SignIn {
    #[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
    fn new(known: Option<AccountId>) -> SignIn {
        SignIn { known, who: None, next: None }
    }

    /// Whether to ask Windows now: never while a face runs, else at once the first time and then
    /// every 2 s. It stays: `face_start` uses it in the development and the installed build. The
    /// library alone, as the system proof builds it with no feature, has no `face_start`.
    #[cfg_attr(not(any(test, feature = "dev", feature = "inject")), allow(dead_code))]
    fn due(&self, now: Instant, face_runs: bool) -> bool {
        !face_runs && self.next.is_none_or(|next| now >= next)
    }

    /// The next ask is due at once. It stays, as `due` does.
    #[cfg_attr(not(any(test, feature = "dev", feature = "inject")), allow(dead_code))]
    fn ask_again(&mut self) {
        self.next = None;
    }

    /// The account Windows gave for the session, as text, or None when nobody is signed in or it
    /// couldn't be read. The `signed_in` line when who is there changed.
    fn heard(&mut self, now: Instant, account: Option<&str>) -> Option<LogLine> {
        self.next = Some(now + SIGN_IN_EVERY);
        let at_screen = account.map(|text| AccountId::parse(text).ok_or(()));
        let who = match at_screen {
            None => Who::Nobody,
            // An id that can't be read is nobody's we know: another account.
            Some(Err(())) => Who::Other,
            Some(Ok(id)) => account::who(self.known.as_ref(), Some(&id)),
        };
        let changed = self.who != Some(who);
        self.who = Some(who);
        changed.then(|| line("signed_in", vec![("who", who.word().into())]))
    }

    /// What one ask of Windows gave: the account signed in at the session and its token, or
    /// nothing. As `heard`, and the token back only when it is the owner's; any other is dropped,
    /// so closed, here, at once.
    #[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
    fn take<T>(&mut self, now: Instant, asked: Option<(String, T)>) -> (Option<LogLine>, Option<T>) {
        let (account, token) = asked.unzip();
        let said = self.heard(now, account.as_deref());
        (said, token.filter(|_| self.serves()))
    }

    /// One ask of Windows made for an ask's start (Part J): the token back only when the account
    /// signed in is the owner's, any other dropped, so closed, at once. It changes nothing of the
    /// check itself: the face that runs keeps its times, and who is served is still the check's.
    #[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
    fn owners<T>(&self, asked: Option<(String, T)>) -> Option<T> {
        let (account, token) = asked?;
        let id = AccountId::parse(&account)?;
        (self.serves() && account::who(self.known.as_ref(), Some(&id)) == Who::Owner).then_some(token)
    }

    /// Another account is at the screen: it shows as locked. It stays, as `due` does.
    #[cfg_attr(not(any(test, feature = "dev", feature = "inject")), allow(dead_code))]
    fn other(&self) -> bool {
        self.who == Some(Who::Other)
    }

    /// A face may start: the owner is signed in.
    fn serves(&self) -> bool {
        self.who == Some(Who::Owner)
    }
}

/// The core's ask of Windows for the account signed in at its session, and its token. The installed
/// build's opens the session's user token and reads the account from it; the token goes back with
/// it, for the face's start, and is closed at once when no face starts (`SignIn::take`). None when
/// nobody is signed in, or the account can't be read.
#[cfg_attr(not(feature = "inject"), allow(dead_code))]
trait SignInRead: Send {
    fn ask(&self) -> Option<(String, UserToken)>;
}

/// The sign-in check and its ask, as the executor holds them. The development build has none:
/// its one desktop is served.
#[cfg_attr(not(feature = "inject"), allow(dead_code))]
struct SignInGate {
    sign_in: SignIn,
    read: Box<dyn SignInRead>,
}

// ---- The ask's administrator half (Part J, reading 15) ----

/// Windows' elevation types of a token, by its own numbers (TOKEN_ELEVATION_TYPE).
#[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
const ELEVATION_DEFAULT: i32 = 1;
#[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
const ELEVATION_FULL: i32 = 2;
#[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
const ELEVATION_LIMITED: i32 = 3;

/// What the owner's token says of its administrator half, for an ask's start.
#[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Half {
    /// A limited token: its linked token is the administrator half, and the ask starts with it.
    Linked,
    /// No other half, below high: a standard account.
    Standard,
    /// No other half at high, or the administrator half itself: Windows' prompt is switched off.
    PromptOff,
    /// Its type or its level couldn't be read.
    Unread,
}

/// The owner's token's half, from its elevation type and its level.
#[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
fn half_of(kind: Option<i32>, level: Option<u32>) -> Half {
    match (kind, level) {
        (Some(ELEVATION_LIMITED), _) => Half::Linked,
        (Some(ELEVATION_FULL), _) => Half::PromptOff,
        (Some(ELEVATION_DEFAULT), Some(level)) if level >= target::ADMIN_LEVEL => Half::PromptOff,
        (Some(ELEVATION_DEFAULT), Some(_)) => Half::Standard,
        _ => Half::Unread,
    }
}

/// Why no ask starts: the `ask_failed` line's step and Windows' number, and the tray's notice when
/// the owner can change it. No ask is started then, so no question is asked and no bond is made.
#[cfg_attr(not(any(test, feature = "dev", feature = "inject")), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AskRefused {
    step: &'static str,
    err: u32,
    notice: Option<NoticeKind>,
}

#[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
impl AskRefused {
    /// The start itself failed, at its step (`StartStep`).
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn of(failed: StartFailed) -> AskRefused {
        AskRefused { step: failed.step.word(), err: failed.err, notice: None }
    }

    /// The owner's token couldn't be had or read: nobody signed in, another account, or its type or
    /// level unread.
    fn token(err: u32) -> AskRefused {
        AskRefused { step: "token", err, notice: None }
    }

    /// Windows wouldn't give the linked token.
    fn linked(err: u32) -> AskRefused {
        AskRefused { step: "linked", err, notice: None }
    }
}

#[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
impl Half {
    /// None when the ask may start with the linked token; else why not.
    fn refused(self) -> Option<AskRefused> {
        match self {
            Half::Linked => None,
            Half::Standard => Some(AskRefused { notice: Some(NoticeKind::NoAdmin), ..AskRefused::linked(0) }),
            Half::PromptOff => Some(AskRefused { notice: Some(NoticeKind::NoPrompt), ..AskRefused::linked(0) }),
            Half::Unread => Some(AskRefused::token(0)),
        }
    }
}

/// Whether a face may start: always without a gate, else when the owner is signed in. The
/// executor's start takes the owner's token instead (`SignIn::take`), which comes only then.
#[cfg_attr(not(test), allow(dead_code))]
fn face_gate(gate: Option<&SignIn>) -> bool {
    gate.is_none_or(SignIn::serves)
}

// ---- The wake event (Part H, reading 2) ----

/// The wake event's list: the system has all of it, and the installer's account may set it and
/// wait for it. The id is in the list as Windows asks for it, and nowhere else.
#[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
fn wake_list(owner: &AccountId) -> String {
    format!("D:(A;;GA;;;SY)(A;;0x100002;;;{})", owner.text())
}

/// How making the wake event went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
enum WakeMade {
    /// Made, and used.
    Made,
    /// An event of that name was there already: it is not used.
    There,
    /// Windows refused to make it.
    Failed,
    /// No account is known, so nobody could set it: none is made.
    NoAccount,
}

#[cfg_attr(not(any(test, feature = "inject")), allow(dead_code))]
impl WakeMade {
    /// From what the make gave: None when no account is known, else Windows' error or whether one
    /// was there already.
    fn of(made: Option<Result<bool, u32>>) -> WakeMade {
        match made {
            None => WakeMade::NoAccount,
            Some(Err(_)) => WakeMade::Failed,
            Some(Ok(true)) => WakeMade::There,
            Some(Ok(false)) => WakeMade::Made,
        }
    }

    /// The event is waited on.
    fn used(self) -> bool {
        self == WakeMade::Made
    }

    /// `wake_event`: whether it is used, and why not.
    fn line(self) -> LogLine {
        let why = match self {
            WakeMade::Made => "made",
            WakeMade::There => "there",
            WakeMade::Failed => "failed",
            WakeMade::NoAccount => "no_account",
        };
        line("wake_event", vec![("ok", self.used().into()), ("why", why.into())])
    }
}

/// `hotkey registered`: how many of the four forms Windows gave on which desktop, whether the set
/// was taken again, and that no window holds them.
fn hotkey_registered_line(desk: StopDesk, again: bool, missing: Forms) -> LogLine {
    let given = [missing.plain, missing.shift, missing.win, missing.shift_win].iter().filter(|gone| !**gone).count();
    line(
        "hotkey",
        vec![("what", "registered".into()), ("desk", desk.word().into()), ("again", again.into()), ("forms", given.into()), ("window", false.into())],
    )
}

/// Runs the helper until it is told to quit. Gives the process's exit code: 0, also when
/// another copy is running already (which carries on); 1 when the helper couldn't start or
/// its session thread failed. The installed build runs `run_core` instead.
#[cfg(not(feature = "inject"))]
pub fn run(config: AppConfig) -> i32 {
    // The time base, for `pong` and the pictures' stamps alike.
    let time_base = Instant::now();
    let process_start = unix_now();
    let _instance = match Instance::claim(config.instance) {
        Ok(Some(instance)) => instance,
        Ok(None) => {
            if config.stdout {
                eprintln!("rigwake-screen: another copy is running already");
            }
            return 0;
        }
        Err(error) => {
            if config.stdout {
                eprintln!("rigwake-screen: the single-instance check failed: {error}");
            }
            return 1;
        }
    };
    make_dpi_aware();
    let (log, log_thread) = match Log::start(config.store.log_file(), config.stdout) {
        Ok(started) => started,
        Err(error) => {
            if config.stdout {
                eprintln!("rigwake-screen: the log couldn't start: {error}");
            }
            return 1;
        }
    };
    // Without a console, a panic's text goes to the log file.
    if !config.stdout {
        install_panic_hook(config.store.log_file(), false);
    }
    log.line(&started_line(src_of(config.source), &build_facts()));
    serve(config, log, log_thread, time_base, process_start, None, None)
}

/// The installed core: `--core`, started by the service as the system in the session at the PC's
/// screen. Its checks come first (`core_start`); a failed one ends it with its own code, and the
/// folders it kept stay held until it ends. A panic ends it with `log::PANIC_CODE`. `narrowed` is
/// how its first act went, which main.rs does before this.
#[cfg(feature = "inject")]
pub fn run_core(narrowed: Result<(), u32>) -> i32 {
    let time_base = Instant::now();
    let process_start = unix_now();
    let begun = match core_start(&mut RealCore { narrowed }) {
        Ok(begun) => begun,
        Err(end) => return end.code(),
    };
    let CoreBegun { system, kept: _kept, log: (log, log_thread), store, known, lines } = begun;
    install_panic_hook(store.log_file(), true);
    for said in &lines {
        log.line(said);
    }
    make_dpi_aware();
    let config = match AppConfig::installed_in(store) {
        Ok(config) => config,
        Err(error) => {
            log.line(&error_line("config_failed", vec![], &error));
            drop(log);
            join_within(log_thread, LOG_WAIT);
            return 1;
        }
    };
    serve(config, log, log_thread, time_base, process_start, known, Some(system))
}

/// The real core's Windows: each method one call, deciding nothing.
#[cfg(feature = "inject")]
struct RealCore {
    narrowed: Result<(), u32>,
}

#[cfg(feature = "inject")]
impl CoreHost for RealCore {
    type Kept = local::folder::Kept;
    type Log = (Log, JoinHandle<()>);

    fn narrowed(&mut self) -> Result<(), u32> {
        self.narrowed
    }

    fn last_line(&mut self, (log, log_thread): (Log, JoinHandle<()>), line: &LogLine) {
        log.line(line);
        drop(log);
        join_within(log_thread, LOG_WAIT);
    }

    fn own_account(&mut self) -> Option<String> {
        local::token::account_text(&local::token::own_to_read().ok()?)
    }

    fn own_path(&mut self) -> Option<PathBuf> {
        std::env::current_exe().ok()
    }

    fn program_files(&mut self) -> Option<PathBuf> {
        local::place::program_files().ok()
    }

    fn system32(&mut self) -> Option<PathBuf> {
        local::place::system32().ok()
    }

    fn program_data(&mut self) -> Option<PathBuf> {
        local::place::program_data().ok()
    }

    fn check(&mut self, program_data: &Path) -> Checked<local::folder::Kept> {
        folder::check(&mut local::folder::Folders, program_data)
    }

    fn open_log(&mut self, file: &Path) -> Option<(Log, JoinHandle<()>)> {
        Log::start(file.to_path_buf(), false).ok()
    }

    fn account(&mut self, store: &Store) -> Option<AccountId> {
        store.read_account()
    }

    fn session(&mut self) -> Option<u32> {
        local::token::session_of(&local::token::own_to_read().ok()?)
    }

    fn console(&mut self) -> u32 {
        local::token::console()
    }
}

/// The real ask for the account signed in at the core's session: the session's user token and the
/// account read from it. A token whose account can't be read is closed here.
#[cfg(feature = "inject")]
struct WindowsSignIn {
    session: Option<u32>,
}

#[cfg(feature = "inject")]
impl SignInRead for WindowsSignIn {
    fn ask(&self) -> Option<(String, UserToken)> {
        let user = local::token::user_at(self.session?).ok()?;
        Some((local::token::account_text(&user)?, user))
    }
}

/// The stop thread of `desk`, with no window: its notes come to the session thread. None, and a
/// line, when it couldn't start: then no form is registered on that desktop. With none on the normal
/// desktop every grant fails; with none on the secure desktop control stays off there (`nostop`).
#[cfg(feature = "inject")]
fn start_stop(desk: StopDesk, kill: &KillSwitch, notes: &Sender<Note>, log: &Log) -> Option<local::hotkey::StopThread> {
    let notes = notes.clone();
    match local::hotkey::StopThread::start(desk, kill.clone(), move |note| {
        let _ = notes.send(Note::Stop(note));
    }) {
        Ok(stop) => Some(stop),
        Err((step, err)) => {
            log.line(&stop_failed_line(desk, step, err));
            None
        }
    }
}

/// The wake event, made for the installer's account and waited on by a thread of its own: each set
/// is a `Note::Wake`. One already there is not used. The line says how it went.
#[cfg(feature = "inject")]
fn start_wake(known: Option<&AccountId>, notes: &Sender<Note>, log: &Log) {
    let made = known.map(|owner| local::wake::make(&wake_list(owner)));
    let kind = WakeMade::of(made.as_ref().map(|made| made.as_ref().map(|(_, there)| *there).map_err(|err| *err)));
    log.line(&kind.line());
    let Some(Ok((event, _))) = made else { return };
    if !kind.used() {
        return;
    }
    let notes = notes.clone();
    let spawned = thread::Builder::new().name("wake".into()).spawn(move || {
        while event.wait() {
            if notes.send(Note::Wake).is_err() {
                break;
            }
        }
    });
    if let Err(error) = spawned {
        log.line(&failed_line("wake_failed", None, "thread", crate::log::os_number(&error)));
    }
}

/// The watcher of the input desktop, on a thread of its own: each change it sees is a `Note::Looked`.
/// False, and a line, when the thread couldn't start: then the core stays on the normal desktop, and a
/// lock is stage 1's.
#[cfg(feature = "inject")]
fn start_watch(session: Option<u32>, notes: &Sender<Note>, log: &Log) -> bool {
    let notes = notes.clone();
    let spawned = thread::Builder::new().name("desk".into()).spawn(move || {
        let rest = |wait| {
            thread::sleep(wait);
            true
        };
        crate::desk::watch(&mut local::desk::Watcher::new(session), rest, |look| notes.send(Note::Looked(look)).is_ok());
    });
    if let Err(error) = &spawned {
        log.line(&failed_line("desk_failed", None, "thread", crate::log::os_number(error)));
    }
    spawned.is_ok()
}

/// The run itself, once the log is open and its first lines written: the same in every build.
/// `known` is the installer's account, which only the installed core reads. `system` is the mark of
/// the installed core that passed its own check that it runs as the system; None in any other run.
#[cfg_attr(not(feature = "inject"), allow(unused_variables))]
fn serve(
    config: AppConfig,
    log: Log,
    log_thread: JoinHandle<()>,
    time_base: Instant,
    process_start: u64,
    known: Option<AccountId>,
    system: Option<AsSystem>,
) -> i32 {
    let counts = if config.counts_from_zero { Counts::default() } else { config.store.read_counts() };
    let saved = config.store.read_state();
    let remembered = Remembered::new(saved.newest_t, process_start);
    let (watcher, loaded) = match config.pairing {
        PairingSource::File => {
            let mut watcher = Watcher::new(config.store.pairing_file());
            // The first look always says what it finds.
            let loaded = watcher.poll().unwrap_or(Loaded::NotPaired);
            (Some(watcher), loaded)
        }
        // The development build starts on the development bond, so control can be asked for with
        // no bond made. `bond reset` goes back to the development code's pairing.
        #[cfg(feature = "dev")]
        PairingSource::Development => (None, Loaded::Paired(pairing::development_bond())),
    };
    // What is kept is read for the pairing found; another pairing's files go.
    let (keep, removed, loaded) = keep_at_start(&config.pairing, &config.store, loaded);
    if let Some(removed) = removed {
        log.line(&removed_line(removed));
    }
    // Stage 3: the switch is the away file of this pairing (reading 9).
    let pairing_id = pairing_id_of(&loaded);
    let pairing_unsure = pairing_unsure(&loaded);
    let paired = take_pairing(loaded, &log);
    // In a build with the bond, a start opens under the bond's keys once one is kept.
    let paired = if crate::CONTROL { use_bond(paired, keep.bond(), &log) } else { paired };
    let session_config = SessionConfig {
        src: src_of(config.source),
        fps: FPS,
        version: VERSION,
        time_base,
        prepare_wait: PREPARE_WAIT,
        connect_wait: CONNECT_WAIT,
        pause_limit: PAUSE_LIMIT,
        local_time: tray::local_hour_minute,
        random: bond::system_random,
        // Each pass's 16 bytes come from the system's random source; a draw that fails gives no pass.
        away_draw: || Box::new(|out: &mut [u8]| crate::crypto::random(out).is_ok()),
    };
    // Unlocked to start with. The core has no window: its own read of the lock, made each second
    // from the first turn of the loop, corrects it, and a face's lock notice can only add a lock.
    let mut session = Session::new(session_config, paired.is_some(), false, remembered, Budget::new(counts));
    // Only a build that can do control reads its own token: control is off when it was started
    // as administrator, or when it can't tell. The installed core that is the system at full
    // reach is not read: it runs at that level by design (`started_for`). The same build has the
    // bond's rules: what the bond says at once (its record kept, or the pairing found dead) is done
    // as the session thread starts.
    #[cfg(any(feature = "dev", feature = "inject"))]
    let reach = CORE_REACH;
    #[cfg(not(any(feature = "dev", feature = "inject")))]
    let reach = Reach::Normal;
    let mut begun = Vec::new();
    if crate::CONTROL {
        let (setup, said) = control_at_start(started_for(system, reach, target::read_elevation), keep.as_ref());
        if let Some(said) = said {
            log.line(&said);
        }
        session.enable_control(setup);
        begun = session.enable_bond(keep.setup(), now());
    }

    let (notes, inbox) = mpsc::channel();
    // One kill switch: the session publishes grants on it, and a face's reader and the session
    // both raise its stopped mark.
    let kill = KillSwitch::default();
    // The core path, in both builds that have a core: no tray, no code window and no window of any
    // kind in this process. The face and the ask are parts, each reached by its pipes and started
    // through the build's one starter. Control on the normal desktop waits for the face's red icon,
    // and the face's Stop RigWake Screen puts the core to sleep.
    #[cfg(any(feature = "dev", feature = "inject"))]
    let way = FaceWay::default();
    #[cfg(any(feature = "dev", feature = "inject"))]
    let ask = AskWay::default();
    #[cfg(any(feature = "dev", feature = "inject"))]
    let parts: Box<dyn PartLink> = Box::new(Piped { way: way.clone(), ask: ask.clone(), notes: notes.clone() });
    #[cfg(not(any(feature = "dev", feature = "inject")))]
    let parts: Box<dyn PartLink> = Box::new(NoParts);
    #[cfg(feature = "dev")]
    let starter: Box<dyn Starter> = Box::new(OwnProgram);
    #[cfg(feature = "inject")]
    let starter: Box<dyn Starter> = Box::new(RealStarter::new());
    #[cfg(any(feature = "dev", feature = "inject"))]
    session.need_face();
    #[cfg(any(feature = "dev", feature = "inject"))]
    session.set_reach(CORE_REACH);
    // The mark of the first press, from an earlier run. A file that can't be read has none.
    #[cfg(any(feature = "dev", feature = "inject"))]
    if saved.stop_heard {
        session.stop_keys_heard();
    }

    let (keys, up, down) = match paired {
        Some(Paired { keys, up, down }) => (Some(keys), Some(up), Some(down)),
        None => (None, None, None),
    };
    // The input thread: the development build's with the model sink, the installed build's with
    // the real sink, made on the input thread itself, both at full reach. A build with neither has
    // no sink: its control is off.
    #[cfg(feature = "dev")]
    let model = model::Shared::default();
    // The core's own read of the lock: Windows' answer, which the development build's
    // `lock read on|off` and `desktop lock` stand in for, for the input thread's read too.
    #[cfg(feature = "dev")]
    let pretend_read = Arc::new(PretendRead::default());
    #[cfg(feature = "dev")]
    let input = {
        let (sink_model, sink_read) = (model.clone(), pretend_read.clone());
        start_input(move || model::ModelSink::with_lock(sink_model, move || sink_read.locked()), &kill, time_base, CORE_REACH, &notes, &log)
    };
    #[cfg(feature = "inject")]
    let input = start_input(|| RealSink::start(CORE_REACH), &kill, time_base, CORE_REACH, &notes, &log);
    #[cfg(not(any(feature = "dev", feature = "inject")))]
    let input = None;
    #[cfg(feature = "dev")]
    let lock_read: Arc<dyn LockRead> = pretend_read.clone();
    #[cfg(not(feature = "dev"))]
    let lock_read: Arc<dyn LockRead> = Arc::new(WindowsRead);
    // The installed core: the two stop threads with no window, the wake event, and the check of who
    // is signed in at its session, against the installer's account.
    #[cfg(feature = "inject")]
    let stop = start_stop(StopDesk::Normal, &kill, &notes, &log);
    #[cfg(feature = "inject")]
    let stop_secure = start_stop(StopDesk::Secure, &kill, &notes, &log);
    #[cfg(feature = "inject")]
    start_wake(known.as_ref(), &notes, &log);
    #[cfg(feature = "inject")]
    let at = local::token::own_to_read().ok().and_then(|own| local::token::session_of(&own));
    #[cfg(feature = "inject")]
    let sign_in = Some(SignInGate { sign_in: SignIn::new(known), read: Box::new(WindowsSignIn { session: at }) });
    #[cfg(feature = "inject")]
    let watched = start_watch(at, &notes, &log);
    // The development build's watcher is its desktop commands.
    #[cfg(all(feature = "dev", not(feature = "inject")))]
    let watched = true;
    #[cfg(all(feature = "dev", not(feature = "inject")))]
    let sign_in = None;
    let main_log = log.clone();
    #[cfg_attr(not(any(feature = "dev", feature = "inject")), allow(unused_mut))]
    let mut reader = NoteReader::new(1, keys);
    #[cfg(any(feature = "dev", feature = "inject"))]
    {
        reader.reach = CORE_REACH;
        reader.watched = watched;
    }
    let mut executor = Executor {
        session,
        reader,
        inbox,
        notes: notes.clone(),
        log,
        parts,
        view: View::new(Icon::Idle, "", AllowItem::Absent),
        store: config.store,
        saved,
        ntfy: config.ntfy,
        addresses: config.addresses,
        away: config.away,
        pairing_id,
        pairing_unsure,
        away_until: 0,
        keeper: Keeper::new(timer::Kept::default(), process_start),
        wake_timer: WakeTimer::default(),
        timer_looked: 0,
        awake: Awake::default(),
        process_start,
        #[cfg(any(feature = "dev", feature = "inject"))]
        kept: Kept::default(),
        source: config.source,
        time_base,
        watcher,
        next_poll: Instant::now() + POLL_EVERY,
        down,
        listener: None,
        #[cfg(feature = "dev")]
        test_channel: config.test_channel,
        #[cfg(feature = "dev")]
        test_listener: None,
        run: None,
        closing: Closing::default(),
        exit: false,
        kill,
        #[cfg(feature = "dev")]
        stop_keys: StandInKeys::default(),
        #[cfg(feature = "dev")]
        model,
        #[cfg(feature = "dev")]
        chaos: None,
        #[cfg(feature = "dev")]
        phone_far: false,
        #[cfg(feature = "dev")]
        secure: false,
        #[cfg(feature = "dev")]
        no_capture_move: Arc::default(),
        input,
        end_lines: EndLines::default(),
        keep,
        lock_wait: LockWait::default(),
        lock_checks: LockChecks::default(),
        lock_read,
        next_lock_read: Instant::now(),
        lock_unread: false,
        #[cfg(feature = "dev")]
        pretend_read,
        #[cfg(feature = "dev")]
        lock_opens: None,
        #[cfg(any(feature = "dev", feature = "inject"))]
        starter,
        #[cfg(any(feature = "dev", feature = "inject"))]
        faces: Faces::new(way),
        #[cfg(any(feature = "dev", feature = "inject"))]
        asks: parts::Asks::default(),
        #[cfg(any(feature = "dev", feature = "inject"))]
        asking: Asking::new(ask),
        #[cfg(any(feature = "dev", feature = "inject"))]
        parts_given: Vec::new(),
        #[cfg(feature = "inject")]
        stop,
        #[cfg(feature = "inject")]
        stop_secure,
        #[cfg(any(feature = "dev", feature = "inject"))]
        sign_in,
    };
    let spawned = thread::Builder::new().name("session".into()).spawn(move || executor.work(up, begun));
    let session_thread = match spawned {
        Ok(thread) => thread,
        Err(error) => {
            main_log.line(&error_line("session_thread_failed", vec![], &error));
            drop(main_log);
            join_within(log_thread, LOG_WAIT);
            return 1;
        }
    };
    // From here the session thread holds the log; it ends when that thread does.
    drop(main_log);
    // No window here: the session thread runs until the development build's `quit`. The service ends
    // the installed core.
    drop(notes);
    let joined = session_thread.join();
    join_within(log_thread, LOG_WAIT);
    if joined.is_err() { 1 } else { 0 }
}

/// Starts the input thread with the sink `make_sink` makes on it: the model in the development
/// build, the real sink in the installed build. It reads the kill switch's stopped mark, and tells
/// the session thread what it has to say. None, and a log line, if it couldn't start: control is
/// then refused at each grant.
#[cfg(any(feature = "dev", feature = "inject"))]
fn start_input<S, M>(
    make_sink: M,
    kill: &KillSwitch,
    time_base: Instant,
    reach: Reach,
    notes: &Sender<Note>,
    log: &Log,
) -> Option<InputThread>
where
    S: InputSink,
    M: FnOnce() -> S + Send + 'static,
{
    let notes = notes.clone();
    let spawned = input_thread::spawn(make_sink, kill.clone(), time_base, reach, move |note| {
        let _ = notes.send(Note::Input(note));
    });
    match spawned {
        Ok(input) => Some(input),
        Err(error) => {
            log.line(&error_line("input_failed", vec![], &error));
            None
        }
    }
}

/// The running session's link and video, and their counters.
struct Run {
    number: u64,
    /// The link was started (or tried): one link per session.
    link_started: bool,
    /// The link, until it says it closed.
    link: Option<LinkHandle>,
    link_counters: Arc<LinkCounters>,
    /// The video thread's commands, until it is told to stop.
    video: Option<Sender<VideoCommand>>,
    /// The video thread runs: until it says it ended.
    video_running: bool,
    video_counters: Arc<VideoCounters>,
    /// Stage 3: what this session's link offered away, and how it linked.
    #[cfg(any(feature = "dev", feature = "inject"))]
    away: AwayRun,
}

impl Run {
    fn new(number: u64) -> Run {
        Run {
            number,
            link_started: false,
            link: None,
            link_counters: Arc::default(),
            video: None,
            video_running: false,
            video_counters: Arc::default(),
            #[cfg(any(feature = "dev", feature = "inject"))]
            away: AwayRun::default(),
        }
    }
}

/// Stage 3: the outside address a session's link offered, the door its first packet that is no
/// link check left by, and whether it linked. Only an address that a session really linked over,
/// by the forwarded socket, is kept (the design's "The PC's outside address").
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Default)]
struct AwayRun {
    outside: Option<Ipv4Addr>,
    door: Option<Door>,
    connected: bool,
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl AwayRun {
    /// Session `number`'s news. Once it has linked and its path is the forwarded socket, the
    /// address it offered is kept. The library's `Connected` comes after the handshake checked the
    /// fingerprint of the sealed answer: it is the phone of this pairing at the other end.
    fn heard(&mut self, number: u64, event: &Event, kept: &mut Kept) {
        match *event {
            Event::Path { number: of, door } if of == number => self.door = Some(door),
            Event::Connected { number: of, .. } if of == number => self.connected = true,
            _ => return,
        }
        if self.connected {
            kept.linked(self.outside, self.door);
        }
    }
}

/// Stage 3: the `outside` line. No address, ever: whether it was asked right, why not, and which
/// address the offer then names.
#[cfg(any(feature = "dev", feature = "inject"))]
fn outside_line(number: u64, asked: &Result<Ipv4Addr, Why>, used: Used) -> LogLine {
    let mut fields = vec![("session", number.into()), ("ok", asked.is_ok().into())];
    if let Err(why) = asked {
        fields.push(("why", why.word().into()));
    }
    fields.push(("used", used.word().into()));
    line("outside", fields)
}

/// The links of sessions a newer one replaced, told to close but not yet closed: their
/// counters, for the log when they say they have.
#[derive(Default)]
struct Closing(Vec<(u64, Arc<LinkCounters>)>);

impl Closing {
    /// The most that wait. A link says it closed moments after it is told to; one that
    /// never does is let go, unlogged, when a fifth comes.
    const MOST: usize = 4;

    fn add(&mut self, number: u64, counters: Arc<LinkCounters>) {
        if self.0.len() == Closing::MOST {
            self.0.remove(0);
        }
        self.0.push((number, counters));
    }

    /// The counters of session `number`'s link, if it was waiting; it waits no more.
    fn take(&mut self, number: u64) -> Option<Arc<LinkCounters>> {
        let at = self.0.iter().position(|(waiting, _)| *waiting == number)?;
        Some(self.0.remove(at).1)
    }
}

/// The session thread: the session, and everything it drives.
struct Executor {
    session: Session,
    reader: NoteReader,
    inbox: Receiver<Note>,
    /// For the other threads' closures.
    notes: Sender<Note>,
    log: Log,
    /// The way to the face and the ask.
    parts: Box<dyn PartLink>,
    /// The view last said to the face.
    view: View,
    store: Store,
    /// What screen-state.json holds, read at start and kept here: this thread alone writes it.
    saved: State,
    ntfy: Base,
    addresses: AddressSource,
    /// Stage 3: how the away path is reached.
    away: AwaySource,
    /// Stage 3: the id of the pairing held, whose away file is the switch. None with no pairing.
    pairing_id: Option<String>,
    /// The pairing file is there and can't be used now, so there is no id and nobody unpaired.
    pairing_unsure: bool,
    /// Stage 3: while the switch is ticked, its end time in unix seconds (0: until the untick), for
    /// the tray's second line. Kept with the switch.
    away_until: u64,
    /// The Timer: the times of the pairing held, and what is under way.
    keeper: Keeper,
    /// The Timer: Windows' own timer, which wakes the PC.
    wake_timer: WakeTimer,
    /// The Timer: the unix second of its last look at the clock, one look each.
    timer_looked: u64,
    /// What this thread asks of Windows: for the session, and for the Timer after a wake.
    awake: Awake,
    /// When this program started: no message from before it is heard.
    process_start: u64,
    /// Stage 3: the last outside address a session linked over, in memory only.
    #[cfg(any(feature = "dev", feature = "inject"))]
    kept: Kept,
    source: SourceKind,
    time_base: Instant,
    /// The pairing file's watcher. None for the fixed development pairing.
    watcher: Option<Watcher>,
    next_poll: Instant,
    /// `d` of the pairing in force.
    down: Option<Channel>,
    /// The listener on `u` of the pairing in force.
    listener: Option<Listener>,
    #[cfg(feature = "dev")]
    test_channel: Option<Channel>,
    #[cfg(feature = "dev")]
    test_listener: Option<Listener>,
    /// The newest session's link and video.
    run: Option<Run>,
    /// The links of the sessions before it that are still closing.
    closing: Closing,
    /// The session said Exit.
    exit: bool,
    /// The kill switch's marks, shared with the threads that stop control.
    kill: KillSwitch,
    /// Development: the stop threads' stand-in, on both desktops.
    #[cfg(feature = "dev")]
    stop_keys: StandInKeys,
    /// Development: the model sink's desktop, drawn on the pattern and set by the test commands.
    #[cfg(feature = "dev")]
    model: model::Shared,
    /// Development: the bad network for `inp` (`chaos`), given to each new link too.
    #[cfg(feature = "dev")]
    chaos: Option<(u8, u8, u8)>,
    /// Development: `phone far`, given to each new link too.
    #[cfg(feature = "dev")]
    phone_far: bool,
    /// Development: the pretend permission prompt is up (`secure on`), so the normal desktop doesn't
    /// show and a question waits.
    #[cfg(feature = "dev")]
    secure: bool,
    /// Development: the capture can't move to another desktop (`move fail capture`). The video
    /// thread's pretend mover reads it.
    #[cfg(feature = "dev")]
    no_capture_move: Arc<AtomicBool>,
    /// The input thread, in a build that has a sink: the development build, with the model.
    input: Option<InputThread>,
    /// Each grant's `ctl_ended`, waiting for its counts from the input thread, or the reverse.
    end_lines: EndLines,
    /// What is kept of the bond.
    keep: Box<dyn Keep + Send>,
    /// Lock PC's locks, waiting for their grant's release or 1 s.
    lock_wait: LockWait,
    /// Lock PC's reads of whether the PC locked, each 2 s after the face was told.
    lock_checks: LockChecks,
    /// The core's own read of the lock (2.2), shared with the face's reader.
    lock_read: Arc<dyn LockRead>,
    /// When the core next reads the lock: each second, whatever else happens.
    next_lock_read: Instant,
    /// Whether the last read of the lock had no answer from Windows.
    lock_unread: bool,
    /// Development: `lock read on|off` and the pretend lock screen, behind `lock_read`.
    #[cfg(feature = "dev")]
    pretend_read: Arc<PretendRead>,
    /// Development: the key whose press opens the pretend PIN box (`lock opens`).
    #[cfg(feature = "dev")]
    lock_opens: Option<LockKey>,
    /// The split build: the one way the parts are started.
    #[cfg(any(feature = "dev", feature = "inject"))]
    starter: Box<dyn Starter>,
    /// The split build: the face programs.
    #[cfg(any(feature = "dev", feature = "inject"))]
    faces: Faces,
    /// The split build: the judge of the asks' questions and answers.
    #[cfg(any(feature = "dev", feature = "inject"))]
    asks: parts::Asks,
    /// The split build: the ask programs.
    #[cfg(any(feature = "dev", feature = "inject"))]
    asking: Asking,
    /// The split build: the parts' process ids as the input thread last had them.
    #[cfg(any(feature = "dev", feature = "inject"))]
    parts_given: Vec<u32>,
    /// The installed core: the normal desktop's stop thread, with no window. None when it couldn't
    /// start.
    #[cfg(feature = "inject")]
    stop: Option<local::hotkey::StopThread>,
    /// The installed core: the secure desktop's stop thread. None when it couldn't start, or couldn't
    /// go there.
    #[cfg(feature = "inject")]
    stop_secure: Option<local::hotkey::StopThread>,
    /// The split build: who is signed in at the core's session, and the ask for it. None in the
    /// development build, whose one desktop is served.
    #[cfg(any(feature = "dev", feature = "inject"))]
    sign_in: Option<SignInGate>,
}

impl Executor {
    /// The session thread's life: listen on `up`, then take notes and keep the clock until
    /// the session says Exit; then the way out.
    fn work(&mut self, up: Option<Channel>, begun: Vec<Action>) {
        // What the bond said as it began. A pairing found dead there has no keys left, and
        // nothing is listened for.
        let mut queue = VecDeque::new();
        for action in begun {
            self.act(action, &mut queue);
        }
        for event in queue {
            self.handle(event);
        }
        // Stage 3: the switch as its file says, before the first start is heard. The Timer's times too.
        self.read_switch();
        self.read_timer();
        let mut view = self.view.clone();
        view.allow = tray::allow_item(self.session.control_view());
        (view.away, view.line, view.last) = self.away_shows();
        view.end_lock = self.end_lock_shows();
        self.view = view;
        self.say_tray(self.session.tray_view());
        // The split build's first face, which is then told the view.
        #[cfg(any(feature = "dev", feature = "inject"))]
        self.faces_due();
        #[cfg(any(feature = "dev", feature = "inject"))]
        self.give_parts();
        // Reading 13: a mark found at the start is paid now (a face that started above has paid it).
        self.handle(Event::PayOwed);
        if self.reader.keys.is_some() {
            self.listener = up.and_then(|up| self.listen_up(up));
        }
        #[cfg(feature = "dev")]
        self.listen_for_tests();
        while !self.exit {
            match self.inbox.recv_timeout(self.wait()) {
                Ok(note) => self.take(note),
                Err(RecvTimeoutError::Timeout) => {}
                // Never: this thread holds a sender itself.
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if self.exit {
                break;
            }
            #[cfg(any(feature = "dev", feature = "inject"))]
            self.faces_due();
            #[cfg(any(feature = "dev", feature = "inject"))]
            self.asks_due();
            self.poll_pairing();
            if self.session.next_deadline().is_some_and(|at| at <= Instant::now()) {
                let totals = self.totals();
                self.handle(Event::Tick { totals });
            }
            for line in self.end_lines.overdue(Instant::now()) {
                self.log.line(&line);
            }
            for lock in self.lock_wait.overdue(Instant::now()) {
                self.lock_now(lock);
            }
            if Instant::now() >= self.next_lock_read {
                self.read_lock();
            }
            for check in self.lock_checks.due(Instant::now()) {
                self.lock_checked(check);
            }
            self.look_at_timer();
            // The parts that started or ended: their ids, for the input thread.
            #[cfg(any(feature = "dev", feature = "inject"))]
            self.give_parts();
        }
        self.shut_down();
    }

    /// How long to wait for a note: until the session's next deadline or the next look at
    /// the pairing file, and never more than a second.
    fn wait(&self) -> Duration {
        let now = Instant::now();
        let mut until = now + MOST_WAIT;
        if let Some(at) = self.session.next_deadline() {
            until = until.min(at);
        }
        if self.watcher.is_some() {
            until = until.min(self.next_poll);
        }
        if let Some(at) = self.lock_wait.deadline() {
            until = until.min(at);
        }
        until = until.min(self.next_lock_read);
        if let Some(at) = self.lock_checks.deadline() {
            until = until.min(at);
        }
        #[cfg(any(feature = "dev", feature = "inject"))]
        for at in [self.faces.deadline(), self.asks.deadline(), self.asking.deadline()].into_iter().flatten() {
            until = until.min(at);
        }
        until.saturating_duration_since(now)
    }

    /// The split build: what the judge of the asks needs to know of the PC now. The desktop is the
    /// one last read, whether or not the threads stand there yet. With no watcher it is the lock only.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn ask_facts(&self) -> parts::Facts {
        let view = self.session.control_view();
        #[cfg(feature = "dev")]
        let secure = self.secure;
        #[cfg(not(feature = "dev"))]
        let secure = false;
        let desktop = on_the_desktop(self.reader.locked(), secure, self.reader.desk());
        parts::Facts {
            granting: self.session.granting(),
            allow: view.as_ref().is_some_and(|view| view.allow),
            away: self.session.away_on(),
            end_lock: self.session.end_lock(),
            bonded: view.as_ref().is_some_and(|view| view.bonded),
            desktop,
        }
    }

    /// The split build: the clock and the PC for the asks. A question up ends at its time or when a
    /// grant comes; one that waits is put once it can be; asks on their way out that haven't gone by
    /// their time are ended.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn asks_due(&mut self) {
        let now = Instant::now();
        reap(&mut self.asking.leaving, now);
        let facts = self.ask_facts();
        let outs = self.asks.due(now, facts);
        self.ask_outs(outs);
    }

    /// The split build: does what the judge of the asks says, outside the session's handling: its
    /// events are handled here.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn ask_outs(&mut self, outs: Vec<parts::AskOut>) {
        let mut queue = VecDeque::new();
        self.carry_asks(outs, &mut queue);
        for event in queue {
            self.handle(event);
        }
    }

    /// The token an ask starts with: none in the development build, whose stand-in has no window.
    #[cfg(feature = "dev")]
    fn admin_half(&mut self, _now: Instant) -> Result<Option<UserToken>, AskRefused> {
        Ok(None)
    }

    /// The token an ask starts with, in the installed core (Part J, reading 15): the administrator
    /// half of the owner's token, asked of Windows for this start only. The sign-in ask gives the
    /// token only when the account signed in is the owner's (`SignIn::take`); others are closed at
    /// once. Its elevation type and level say whether it has a linked token; only then is that read.
    /// The owner's own token is closed when this ends, and the linked one after the start.
    #[cfg(all(not(feature = "dev"), feature = "inject"))]
    fn admin_half(&mut self, _now: Instant) -> Result<Option<UserToken>, AskRefused> {
        let gate = self.sign_in.as_ref().ok_or(AskRefused::token(0))?;
        let owner = gate.sign_in.owners(gate.read.ask()).ok_or(AskRefused::token(0))?;
        let kind = crate::local::token::elevation_type(&owner);
        let level = target::token_level_of(owner.raw());
        if let Some(refused) = half_of(kind, level).refused() {
            return Err(refused);
        }
        crate::local::token::linked(&owner).map(Some).map_err(AskRefused::linked)
    }

    /// The split build: does what the judge of the asks says. Its events for the session go to
    /// `queue`. An ask that can't start, or whose first line can't be written, has ended, and the
    /// judge hears it at once. Before an ask starts, the owner's token's administrator half is had
    /// (`admin_half`); with none, no ask starts, `ask_failed` says the step, and the tray says why
    /// when the owner can change it.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn carry_asks(&mut self, outs: Vec<parts::AskOut>, queue: &mut VecDeque<Event>) {
        let mut outs = VecDeque::from(outs);
        while let Some(out) = outs.pop_front() {
            match out {
                parts::AskOut::Start { ask, question } => {
                    let now = Instant::now();
                    if let Some(old) = self.asking.up() {
                        self.asking.close(old, now);
                    }
                    let started = match self.admin_half(now) {
                        Ok(admin) => start_ask(ask, self.starter.as_ref(), &self.notes, admin).map_err(AskRefused::of),
                        Err(refused) => Err(refused),
                    };
                    match started {
                        Ok((process, PartThreads { lines, over, .. })) => {
                            *ask_way(&self.asking.way) = Some(AskLine { ask, lines });
                            self.asking.now = Some(Held { number: ask, process, over });
                            self.give_parts();
                            self.log.line(&line("ask", vec![("what", "started".into()), ("ask", ask.into())]));
                            // Its first line, within its 2 s: the question, the bond's digits with it.
                            self.parts.to_ask(ToAsk::Ask(question));
                        }
                        Err(AskRefused { step, err, notice }) => {
                            self.log.line(&failed_line("ask_failed", Some(("ask", ask)), step, err));
                            if let Some(kind) = notice {
                                self.parts.to_face(ToFace::Notice(kind));
                            }
                            outs.extend(self.asks.ended(ask, now));
                        }
                    }
                }
                parts::AskOut::Send { ask, said } => {
                    if self.asking.up() == Some(ask) {
                        self.parts.to_ask(said);
                    }
                }
                parts::AskOut::Close { ask } => self.asking.close(ask, Instant::now()),
                parts::AskOut::Event(event) => queue.push_back(event),
                parts::AskOut::Log { what, q, why } => {
                    self.log.line(&line("ask", vec![("what", what.into()), ("q", q.into()), ("why", why.into())]));
                }
                parts::AskOut::Shown { q, hidden, high } => self.log.line(&ask_shown_line(q, hidden, high)),
                // Stage 3, reading 7: the away question was answered. Only now is the code made, and
                // both files written with the switch still off; then its window is put.
                parts::AskOut::AwayGiven { until } => {
                    let AwaySource::Switch(rules) = self.away else { continue };
                    let Some(id) = self.pairing_id.clone() else { continue };
                    match given_away(&self.store, &id, rules.away_code()) {
                        Ok(digits) => outs.extend(self.asks.away_code(digits, until, Instant::now(), self.ask_facts())),
                        Err(said) => self.log.line(&said),
                    }
                }
                // The tick stands only now, once its window said shown.
                parts::AskOut::AwayShown { until } => {
                    let Some(id) = self.pairing_id.clone() else { continue };
                    match shown_away(&self.store, &id, until, unix_now()) {
                        Ok((said, end)) => {
                            self.log.line(&said);
                            self.away_until = end;
                            // The rules start from the file as just written: a new code, both counts 0.
                            self.session.set_away(kept_over(self.store.away_for(Some(&id)), self.session.away_record()));
                            queue.push_back(Event::Away { on: true });
                        }
                        Err(said) => self.log.line(&said),
                    }
                }
                parts::AskOut::AwayNotShown => self.log.line(&not_shown_away(&self.store)),
            }
        }
    }

    /// The split build: the faces' clock. Faces on their way out that haven't gone by their time are
    /// ended; a face silent for 2 s after an ask is ended and counted; a face starts when one is due;
    /// and the face that runs is asked for a sign of life each second.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn faces_due(&mut self) {
        let now = Instant::now();
        self.faces.reap(now);
        // Its reader's word of its last `alive`, which a busy session thread may not have taken.
        if let Some(face) = self.faces.life.running() {
            let heard = *self.faces.alive.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(at) = heard {
                self.faces.life.heard(face, FromFace::Alive, at);
            }
        }
        if let Some(face) = self.faces.life.silent(now) {
            self.log.line(&line("face", vec![("what", "silent".into()), ("face", face.into())]));
            self.end_face(face);
        }
        // Only the owner's desktop is served: no face starts for anyone else, or for nobody.
        // A face due waits, untaken, until the owner signs in.
        if let Some((face, user)) = self.face_start(now) {
            match start_face(face, (self.starter.as_ref(), user), &self.kill, &self.lock_read, &self.notes) {
                Ok((process, PartThreads { lines, over, .. }, alive)) => {
                    *face_way(&self.faces.way) = Some(FaceLine { face, lines });
                    self.faces.now = Some(Held { number: face, process, over });
                    self.faces.alive = alive;
                    // Its id, for the input thread, before its window can show.
                    self.give_parts();
                    self.log.line(&line("face", vec![("what", "started".into()), ("face", face.into())]));
                    // Its first line, within its 2 s: what the tray shows now.
                    self.say_view(self.view.clone());
                    // Reading 13: a lock owed outside a chain is paid at each face's start.
                    self.handle(Event::PayOwed);
                }
                Err(StartFailed { step, err }) => {
                    self.log.line(&failed_line("face_failed", Some(("face", face)), step.word(), err));
                    self.face_counted(face, now);
                }
            }
        }
        if self.faces.life.alive_due(now).is_some() {
            self.parts.to_face(ToFace::Alive);
        }
    }

    /// The split build: face `face` ended or is to be ended. Only the face that runs now counts; one
    /// already closed or ended is let go. Its process is ended at once, its threads with it, and the
    /// end counted: control is suspended (the third end inside a minute ends the grant), and a face
    /// starts again, or none after six ends in ten minutes.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn end_face(&mut self, face: u64) {
        if self.faces.life.running() != Some(face) {
            return;
        }
        let now = Instant::now();
        self.faces.end_now(face);
        self.log.line(&line("face", vec![("what", "ended".into()), ("face", face.into())]));
        self.face_counted(face, now);
    }

    /// Face `face`'s end, counted: what control does, and when the next face starts.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn face_counted(&mut self, face: u64, now: Instant) {
        let Some(end) = self.faces.life.ended(face, now) else { return };
        self.handle(Event::FaceGone { third: end.third });
        self.face_over(face);
        if self.faces.life.held() {
            self.log.line(&line("face", vec![("what", "held".into()), ("ends", parts::FACE_HOLD_ENDS.into())]));
        }
    }

    /// Tells the input thread that face `face`'s end is dealt with. The suspend or the end it gave
    /// control went the same way before this, so a close mark of that face still held every epoch
    /// begun before the session heard, and holds none begun after.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn face_over(&self, face: u64) {
        if let Some(input) = &self.input {
            input.send(ToInput::FaceOver(face));
        }
    }

    /// The split build: something outside asked the window of the face that runs now to close
    /// (Stop 2), or told it that Windows' session ends. Its pipe closes, so its icon goes and it ends
    /// by itself. The end is counted as any face's: control waits for the new face's red icon, the
    /// third end inside a minute ends the grant, and six in ten minutes hold the faces until the
    /// wake. The core stays awake.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn face_closed(&mut self, by: &'static str) {
        let Some(face) = self.faces.life.running() else { return };
        let now = Instant::now();
        self.faces.close_now(face, now);
        self.log.line(&face_closed_line(face, by));
        self.face_counted(face, now);
    }

    /// The split build: Stop RigWake Screen. The face goes, not counted as an end, and none starts
    /// until the wake.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn sleep(&mut self) {
        // A lock still waiting (Stop RigWake Screen ends a chain that owes one) is told to the face
        // now, before it goes: its read follows 2 s on, as any.
        for lock in self.lock_wait.take_all() {
            self.lock_now(lock);
        }
        let face = self.faces.life.closed();
        if let Some(face) = face {
            self.faces.close_now(face, Instant::now());
            self.log.line(&line("face", vec![("what", "closed".into()), ("face", face.into())]));
        }
        self.handle(Event::FaceGone { third: false });
        if let Some(face) = face {
            self.face_over(face);
        }
        // The Timer rests too: no sleep, and no wake, until the wake.
        self.timer(|keeper, place| keeper.stop(place));
    }

    /// The split build: the wake (the development build's `wake now`, the installed core's wake
    /// event). The sleep and the hold are over, and a face starts at once if none runs. Allow
    /// control stays as it is: unticked after the sleep.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn wake(&mut self) {
        self.keeper.go();
        self.faces.life.wake(Instant::now());
        self.faces_due();
    }

    /// The split build: the face to start now, if one is due, and the user's token to start it with.
    /// With no gate (the development build) its one desktop is served and there is no token. With a
    /// gate, Windows is asked who is signed in at the core's session, and for their token, every 2 s
    /// while no face runs, and never while one runs. Another account shows as locked. A face starts
    /// only at an ask that found the owner, with that ask's token; a token no start takes is closed
    /// at once.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn face_start(&mut self, now: Instant) -> Option<(u64, Option<UserToken>)> {
        let face_runs = self.faces.life.running().is_some();
        let Some(gate) = self.sign_in.as_mut() else {
            return self.faces.life.start_due(now).map(|face| (face, None));
        };
        if !gate.sign_in.due(now, face_runs) {
            return None;
        }
        let user = self.ask_who(now)?;
        self.faces.life.start_due(now).map(|face| (face, Some(user)))
    }

    /// Asks Windows who is signed in at the core's session, says what changed, and gives the token
    /// when it is the owner's. With no gate, nobody is asked.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn ask_who(&mut self, now: Instant) -> Option<UserToken> {
        let gate = self.sign_in.as_mut()?;
        let asked = gate.read.ask();
        let (said, user) = gate.sign_in.take(now, asked);
        let other = gate.sign_in.other();
        if let Some(said) = said {
            self.log.line(&said);
        }
        if let Some(event) = self.reader.other_at_screen(other) {
            self.handle(event);
        }
        user
    }

    /// The desktop changed: before the session hears of it, the core asks who is signed in, unless a
    /// face runs, which only the owner's does. So another account's desktop is locked before it shows
    /// here, not 2 s later. The token is closed at once, and the next turn asks again for a face.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn who_at_a_change(&mut self, now: Instant) {
        if self.faces.life.running().is_some() {
            return;
        }
        let _ = self.ask_who(now);
        if let Some(gate) = self.sign_in.as_mut() {
            gate.sign_in.ask_again();
        }
    }

    /// Starts listening on `u`; its notes carry the pairing's generation.
    fn listen_up(&self, up: Channel) -> Option<Listener> {
        let generation = self.reader.generation;
        let notes = self.notes.clone();
        let options = ListenOptions { base: self.ntfy.clone(), channel: up, catch_up: true, dead_after: DEAD_AFTER };
        let spawned = Listener::spawn(options, move |heard| {
            let note = match heard {
                Heard::Message(text) => Note::Up { generation, text },
                other => Note::Heard { generation, what: heard_word(&other) },
            };
            let _ = notes.send(note);
        });
        match spawned {
            Ok(listener) => Some(listener),
            Err(error) => {
                self.log.line(&error_line("listener_failed", vec![], &error));
                None
            }
        }
    }

    /// Development: starts listening on the test channel. No catch-up there, so a `quit`
    /// from an earlier run is never replayed into this one.
    #[cfg(feature = "dev")]
    fn listen_for_tests(&mut self) {
        let Some(channel) = self.test_channel.clone() else {
            return;
        };
        let notes = self.notes.clone();
        let options = ListenOptions { base: self.ntfy.clone(), channel, catch_up: false, dead_after: DEAD_AFTER };
        let spawned = Listener::spawn(options, move |heard| {
            let note = match heard {
                Heard::Message(text) => Note::Test(text),
                other => Note::TestHeard(heard_word(&other)),
            };
            let _ = notes.send(note);
        });
        match spawned {
            Ok(listener) => self.test_listener = Some(listener),
            Err(error) => self.log.line(&error_line("test_listener_failed", vec![], &error)),
        }
    }

    /// Every 2 s: has the pairing file appeared, changed or gone?
    fn poll_pairing(&mut self) {
        let now = Instant::now();
        let Some(watcher) = self.watcher.as_mut() else {
            return;
        };
        if now < self.next_poll {
            return;
        }
        self.next_poll = now + POLL_EVERY;
        if let Some(loaded) = watcher.poll() {
            self.pairing_changed(loaded);
        }
    }

    /// A new pairing, or none: new keys and a new generation, the old listener stopped and
    /// one started on the new `u`; then the session hears of it. In a build with the bond, what
    /// was kept of the old pairing's bond goes first (`bond_removed`), and the new pairing's is
    /// read; the same pairing read again changes nothing at all.
    fn pairing_changed(&mut self, loaded: Loaded) {
        if !crate::CONTROL {
            let id = pairing_id_of(&loaded);
            self.pairing_unsure = pairing_unsure(&loaded);
            self.bond_goes(id.as_deref());
            self.pairing_id = id;
            self.read_switch();
            self.read_timer();
            let paired = take_pairing(loaded, &self.log);
            let is_paired = paired.is_some();
            self.use_pairing(paired);
            self.handle(Event::PairingChanged { paired: is_paired, bond: None, allow: false });
            return;
        }
        let (loaded, holds) = with_id(loaded, Pairing::id);
        let change = self.keep.pairing(holds);
        if change.same {
            return;
        }
        if let Some(removed) = change.removed {
            self.log.line(&removed_line(removed));
        }
        // Stage 3: a new pairing's switch is its own file's; another pairing's files go. Part G: the
        // old pairing's switch goes with its bond first, written unticked in its own file.
        let id = pairing_id_of(&loaded);
        self.pairing_unsure = pairing_unsure(&loaded);
        self.bond_goes(id.as_deref());
        self.pairing_id = id;
        self.read_switch();
        self.read_timer();
        let paired = use_bond(take_pairing(loaded, &self.log), self.keep.bond(), &self.log);
        let is_paired = paired.is_some();
        self.use_pairing(paired);
        let bond = is_paired.then(|| self.keep.setup());
        self.handle(Event::PairingChanged { paired: is_paired, bond, allow: self.keep.allow() });
    }

    /// From now on `start`s open with these keys (a new generation, so whatever the old listener
    /// still had on its way is dropped), and the helper publishes on this `d` and listens on this
    /// `u`. None: nothing opens, and nothing is listened for.
    fn use_pairing(&mut self, paired: Option<Paired>) {
        let (keys, up, down) = match paired {
            Some(Paired { keys, up, down }) => (Some(keys), Some(up), Some(down)),
            None => (None, None, None),
        };
        let woke = self.reader.next_pairing(keys);
        self.down = down;
        if let Some(old) = self.listener.take() {
            old.stop();
        }
        self.listener = up.and_then(|up| self.listen_up(up));
        // A new pairing wakes a sleeping core: the sleep is over and a face starts.
        #[cfg(any(feature = "dev", feature = "inject"))]
        if woke {
            self.log.line(&line("wake", vec![("by", "pairing".into())]));
            self.wake();
        }
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        let _ = woke;
    }

    /// The bond is kept: only keys from its secret open a `start` now, under its new names. The
    /// QR key's are dropped. Keys that couldn't be made leave nothing to open with.
    fn bonded(&mut self, made: &Made) {
        match bond_pairing(made) {
            Ok(paired) => self.use_pairing(Some(paired)),
            Err(_) => {
                self.log.line(&line("pairing", vec![("paired", false.into()), ("why", BOND_KEYS_NOT_MADE.into())]));
                self.use_pairing(None);
            }
        }
    }

    /// Development: `bond reset`. The bond is forgotten and the development code's pairing comes
    /// back, unbonded, as a new pairing would.
    #[cfg(feature = "dev")]
    fn bond_reset(&mut self) {
        self.pairing_changed(Loaded::Paired(pairing::development()));
    }

    /// Does what a note asks.
    fn take(&mut self, note: Note) {
        // The split build's faces: the one that runs now is heard, and its `shown` only for the
        // newest view; one closed or ended is heard only when it stops something for the core
        // (`parts::FaceLife`). A note's place in its part's queue is given back as it is taken.
        #[cfg(any(feature = "dev", feature = "inject"))]
        let note = match note {
            Note::FaceSaid { face, said, place } => {
                drop(place);
                match self.faces.life.heard(face, said, Instant::now()) {
                    parts::FaceHeard::Take(said) => {
                        if let FromFace::Shown(icon, _) = said {
                            self.log.line(&face_shown_line(face, icon));
                        }
                        Note::Face(said)
                    }
                    parts::FaceHeard::Old => {
                        if let FromFace::Shown(icon, n) = said {
                            self.log.line(&face_old_shown_line(face, icon, n));
                        }
                        return;
                    }
                    parts::FaceHeard::Drop => return,
                }
            }
            Note::FaceEnded { face } => return self.end_face(face),
            // The asks: the judge hears which ask said it, and takes only the one up.
            Note::AskSaid { ask, said, place } => {
                drop(place);
                let (now, facts) = (Instant::now(), self.ask_facts());
                let outs = self.asks.said(ask, said, now, facts);
                return self.ask_outs(outs);
            }
            Note::AskEnded { ask } => {
                let outs = self.asks.ended(ask, Instant::now());
                return self.ask_outs(outs);
            }
            note => note,
        };
        for step in self.reader.read(note) {
            match step {
                Step::Event(event) => {
                    #[cfg(feature = "dev")]
                    let opens = opens_the_box(self.lock_opens, &event);
                    self.handle(event);
                    #[cfg(feature = "dev")]
                    if opens && !self.exit {
                        self.pretend_desktop(Desk::Lock);
                    }
                }
                Step::Log(line) => self.log.line(&line),
                Step::Reconnect => {
                    self.keeper.resumed();
                    if let Some(listener) = &self.listener {
                        listener.reconnect_now();
                    }
                    #[cfg(feature = "dev")]
                    if let Some(listener) = &self.test_listener {
                        listener.reconnect_now();
                    }
                }
                Step::VideoEnded { number } => self.video_ended(number),
                Step::Timer { sid, t, want } => self.hear_timer(sid, t, want),
                Step::TimerClear => {
                    self.timer(|keeper, place| keeper.clear(unix_now(), place));
                    self.say_timer();
                }
                #[cfg(feature = "dev")]
                Step::DropLink(length) => match self.run.as_ref().and_then(|run| run.link.as_ref()) {
                    Some(link) => link.send(ToLink::Drop(length)),
                    None => self.log.line(&line("drop_without_link", vec![])),
                },
                // Only the Allow control, away and end lock questions come this way, and the judge
                // puts each, or not. The code questions are the core's own.
                #[cfg(any(feature = "dev", feature = "inject"))]
                Step::Ask(question) => {
                    let (now, facts) = (Instant::now(), self.ask_facts());
                    let outs = match question {
                        Question::Allow => self.asks.allow(now, facts),
                        Question::Away => self.asks.away(now, facts),
                        Question::EndLock => self.asks.end_lock(now, facts),
                        Question::Code { .. } | Question::AwayCode { .. } => Vec::new(),
                    };
                    self.ask_outs(outs);
                }
                // A build with no core has no ask: nothing is asked.
                #[cfg(not(any(feature = "dev", feature = "inject")))]
                Step::Ask(_) => {}
                #[cfg(feature = "dev")]
                Step::PretendTick(on) => {
                    let mut view = self.view.clone();
                    view.locked = on;
                    self.say_view(view);
                }
                #[cfg(feature = "dev")]
                Step::HotkeyTaken(taken) => self.stop_keys.taken = taken,
                #[cfg(feature = "dev")]
                Step::StopKeySecure(given) => self.stop_keys.secure_none = !given,
                #[cfg(feature = "dev")]
                Step::StopKeyHeard => self.stop_keys.press_secure(&self.kill, &|note| {
                    let _ = self.notes.send(Note::Stop(note));
                }),
                Step::Counted { g, counters, queue } => self.counted(g, counters, queue),
                #[cfg(feature = "dev")]
                Step::Secure(on) => self.pretend_secure(on),
                #[cfg(feature = "dev")]
                Step::Front(front) => self.model.set_front(front),
                #[cfg(feature = "dev")]
                Step::Chaos(settings) => {
                    self.chaos = settings;
                    if let Some(link) = self.run.as_ref().and_then(|run| run.link.as_ref()) {
                        link.send(ToLink::Chaos(settings));
                    }
                }
                #[cfg(feature = "dev")]
                Step::PhoneFar(far) => {
                    self.phone_far = far;
                    if let Some(link) = self.run.as_ref().and_then(|run| run.link.as_ref()) {
                        link.send(ToLink::PhoneFar(far));
                    }
                }
                // For the link of the session now; none is told to a link that is not there.
                #[cfg(feature = "dev")]
                Step::KnockBad => {
                    if let Some(link) = self.run.as_ref().and_then(|run| run.link.as_ref()) {
                        link.send(ToLink::KnockBad);
                    }
                }
                #[cfg(feature = "dev")]
                Step::Reach(reach) => {
                    if let Some(input) = &self.input {
                        input.send(ToInput::Reach(reach));
                    }
                    self.session.set_reach(reach);
                }
                #[cfg(feature = "dev")]
                Step::PauseOld(old) => self.session.pause_as_old(old),
                #[cfg(feature = "dev")]
                Step::BondReset => self.bond_reset(),
                // A pretend click, for the ask that is up; with no question up it does nothing.
                #[cfg(feature = "dev")]
                Step::Click { button, code } => {
                    let outs = self.asks.click(button, code);
                    self.ask_outs(outs);
                }
                #[cfg(feature = "dev")]
                Step::FaceGone => {
                    if let Some(face) = self.faces.life.running() {
                        self.end_face(face);
                    }
                }
                #[cfg(feature = "dev")]
                Step::ToFace(said) => {
                    self.parts.to_face(said);
                }
                #[cfg(feature = "dev")]
                Step::Press(item) => {
                    self.parts.to_face(ToFace::DevPress(item));
                }
                #[cfg(any(feature = "dev", feature = "inject"))]
                Step::Sleep => self.sleep(),
                #[cfg(any(feature = "dev", feature = "inject"))]
                Step::FaceClosed { by } => self.face_closed(by),
                #[cfg(any(feature = "dev", feature = "inject"))]
                Step::Wake => self.wake(),
                #[cfg(any(feature = "dev", feature = "inject"))]
                Step::Looked(look) => self.looked(look),
                #[cfg(feature = "dev")]
                Step::Desktop(desk) => self.pretend_desktop(desk),
                #[cfg(feature = "dev")]
                Step::LockRead(on) => {
                    self.pretend_read.on.store(on, Ordering::Release);
                    self.read_lock();
                }
                #[cfg(feature = "dev")]
                Step::LockOpens(key) => self.lock_opens = key,
                #[cfg(feature = "dev")]
                Step::Move(test) => match test {
                    MoveTest::FailInput => self.model.set_no_move(true),
                    MoveTest::FailCapture => self.no_capture_move.store(true, Ordering::Release),
                    MoveTest::Ok => {
                        self.model.set_no_move(false);
                        self.no_capture_move.store(false, Ordering::Release);
                    }
                },
                Step::AwayOff => self.untick("menu"),
                #[cfg(any(feature = "dev", feature = "inject"))]
                Step::Outside { number, asked } => {
                    let event = self.outside_answered(number, asked);
                    self.handle(event);
                }
            }
            if self.exit {
                return;
            }
        }
    }

    /// Stage 3: the switch is unticked, `by` the word for the log. The away file keeps its counts
    /// with the tick and its end time gone, the code file goes, and the session hears it, for the
    /// sessions that start after. The tray's item calls it in both programs, and the development
    /// program's `away off`. Not ticked, there are no files to change, but it is a stop all the same
    /// (rule 9): the session hears it, so the stopped mark goes up and a question up ends, the away
    /// code's window among them, before its tick can stand.
    fn untick(&mut self, by: &'static str) {
        if self.session.away_on() {
            self.away_until = 0;
            if let Some(id) = self.pairing_id.as_deref() {
                let record = self.store.away_for(Some(id));
                if let Err(error) = self.store.write_away(id, &away::Record { on: false, until: 0, ..record }) {
                    self.log.line(&error_line("away_write_failed", vec![], &error));
                }
            }
            self.store.delete_away_code();
            self.log.line(&away_off_line(by));
        }
        self.handle(Event::Away { on: false });
    }

    /// Stage 3, step 2, Part G (reading 20): the pairing held is about to become `id`. If that takes
    /// its bond away and the switch is ticked, the switch goes off by `bond` as the menu's untick does:
    /// a stop, a grant ended, an away session ended with `bye` `away_off`, the code file gone and the
    /// old pairing's away file written unticked (`SaveAway`, while its id is still held), then logged.
    fn bond_goes(&mut self, id: Option<&str>) {
        if bond_went(self.pairing_id.as_deref(), id) && self.session.away_on() {
            self.handle(Event::Untick { by: away::By::Bond });
        }
    }

    /// Stage 3: the switch as the away file of the pairing held says, read at the core's start and
    /// at each new pairing, so another pairing's tick is never used.
    fn read_switch(&mut self) {
        let (on, said) = away_at_start(&self.store, self.away, self.pairing_id.as_deref(), unix_now());
        if let Some(said) = said {
            self.log.line(&said);
        }
        self.away_until = if on { self.store.away_for(self.pairing_id.as_deref()).until } else { 0 };
        // The rules of away start from this pairing's file, its counts kept; the tick, if it stands,
        // comes with the event below.
        let was = self.session.away_on();
        let locked = self.session.end_lock();
        let record = self.store.away_for(self.pairing_id.as_deref());
        self.session.set_away(away::Record { on: false, until: if on { record.until } else { 0 }, ..record });
        // Another pairing's file is gone, so Lock the PC after away control is ticked again.
        if let Some(said) = end_lock_back(locked, self.session.end_lock()) {
            self.log.line(&said);
        }
        if on || was {
            self.handle(Event::Away { on });
        }
    }

    /// The Timer: the times as the file of the pairing held says, read where the switch is, so
    /// another pairing's times are never used. The next look says them to the face, and sets the wake
    /// timer anew.
    fn read_timer(&mut self) {
        let (kept, said) = timer_at_start(&self.store, self.pairing_id.as_deref(), self.pairing_unsure);
        if let Some(said) = said {
            self.log.line(&said);
        }
        self.keeper = self.keeper.anew(kept, self.process_start);
        self.timer_looked = 0;
    }

    /// The Timer, with all it does outside itself: its file, the log and the wake timer.
    fn timer<R>(&mut self, act: impl FnOnce(&mut Keeper, &mut TimerPlace) -> R) -> R {
        let id = self.pairing_id.as_deref();
        let mut place = TimerPlace { store: &self.store, id, log: &self.log, wake: &mut self.wake_timer };
        act(&mut self.keeper, &mut place)
    }

    /// The Timer's look at the clock, once each second: a sleep due now is ordered, unless the phone
    /// or a lock keeps it waiting.
    fn look_at_timer(&mut self) {
        let now = unix_now();
        if now == self.timer_looked {
            return;
        }
        self.timer_looked = now;
        let busy = self.session.busy() || self.lock_wait.deadline().is_some() || self.lock_checks.deadline().is_some();
        let ordered = self.timer(|keeper, place| keeper.look(now, busy, &tray::local_ahead, place));
        // First, so a PC that is to sleep isn't held awake as the order goes out.
        let stays = self.keeper.stays(now);
        if stays != self.awake.timer {
            self.awake.timer = stays;
            self.awake.ask();
            self.log.line(&line("timer_awake", vec![("on", stays.into())]));
        }
        if let Some(due) = ordered {
            self.order_sleep(due);
        }
        self.say_timer();
    }

    /// The sleep due at `due`, ordered once. The face makes the call, as the account signed in; the
    /// core only when no face takes it. On this thread it never is: it may return only after the wake.
    fn order_sleep(&mut self, due: u64) {
        let by = if self.parts.to_face(ToFace::Suspend) {
            "face"
        } else {
            let notes = self.notes.clone();
            timer::sleep_aside(move |answer| {
                let _ = notes.send(Note::Slept(answer));
            });
            "core"
        };
        self.log.line(&timer::asked_line(by, due));
    }

    /// One of the Timer's messages from the phone. Its answer is published; a refused one has none.
    fn hear_timer(&mut self, sid: Sid, t: u64, want: Want) {
        let now = unix_now();
        let bonded = self.session.control_view().is_some_and(|view| view.bonded);
        let heard = timer::Heard { now, bonded, room: self.session.room(now) };
        if let Some(answer) = self.timer(|keeper, place| keeper.hear(sid, t, want, heard, &tray::local_ahead, place)) {
            self.handle(Event::TimerAnswer(answer));
        }
        self.say_timer();
    }

    /// Says to the face what the Timer has ahead, when it changed.
    fn say_timer(&mut self) {
        let (sleep, wake) = self.keeper.ahead(unix_now(), &tray::local_ahead);
        let ahead = (sleep.unwrap_or(0), wake.unwrap_or(0));
        if ahead != (self.view.next_sleep, self.view.next_wake) {
            self.say_view(View { next_sleep: ahead.0, next_wake: ahead.1, ..self.view.clone() });
        }
    }

    /// Stage 3: asks for session `number`'s outside address, on a thread of its own, whose answer
    /// comes back as a note. First the forwarded socket must have a place: the port file read and its
    /// home address among the adapters' now (reading 5); else nothing is asked, and the link starts
    /// with home addresses only. With Never, or if the thread can't start, it has failed at once.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn ask_outside(&mut self, number: u64, queue: &mut VecDeque<Event>) {
        let AwaySource::Switch(rules) = self.away else {
            queue.push_back(Event::Outside { number, address: None });
            return;
        };
        let placed = home_sockets(&self.addresses, rules, &local_adapters)
            .map_err(|_| ForwardWhy::Address)
            .and_then(|(addresses, _)| rules.forward_bind(&self.store, &addresses));
        if let Err(why) = placed {
            self.log.line(&forward_problem_line(number, why));
            queue.push_back(Event::Forward { number, problem: Some(why) });
            queue.push_back(Event::Outside { number, address: None });
            return;
        }
        let (Some(base), rule) = (rules.outside_base(), rules.outside_rule()) else {
            queue.push_back(Event::Outside { number, address: None });
            return;
        };
        let notes = self.notes.clone();
        let asked = ask::ask_aside(base, rule, move |asked| {
            let _ = notes.send(Note::Outside { number, asked });
        });
        if let Err(error) = asked {
            self.log.line(&error_line("outside_failed", vec![("session", number.into())], &error));
            queue.push_back(self.outside_answered(number, Err(Why::Network)));
        }
    }

    /// Stage 3: the address session `number`'s offer names, from the ask's answer or the address
    /// kept, and its line.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn outside_answered(&mut self, number: u64, asked: Result<Ipv4Addr, Why>) -> Event {
        let (address, used) = self.kept.choose(asked);
        self.log.line(&outside_line(number, &asked, used));
        Event::Outside { number, address }
    }

    /// A grant's counts: written with its `ctl_ended` once both are in. They are the input thread's
    /// word that the grant is over, so a Lock PC that waits for it locks now.
    fn counted(&mut self, g: u64, counters: Counters, queue: u64) {
        for line in self.end_lines.counted(g, counters, queue, Instant::now()) {
            self.log.line(&line);
        }
        for lock in self.lock_wait.counted(g) {
            self.lock_now(lock);
        }
    }

    /// A lock whose grant is released, or whose second ran out: the face is told `lock`, and the
    /// core reads whether the PC locked 2 s later.
    fn lock_now(&mut self, lock: LockFor) {
        let asked = self.parts.to_face(ToFace::Lock);
        self.lock_checks.asked(lock, asked, Instant::now());
    }

    /// A lock's read: the core's own, which counts for the lock as any read does; then the session
    /// hears it. For Lock PC it logs it and tells the page if the PC did not lock; for the lock owed
    /// it clears the mark when the PC locked or nobody is signed in (reading 13).
    fn lock_checked(&mut self, check: LockCheck) {
        let LockCheck { lock, asked, .. } = check;
        let read = self.read_now();
        self.heard_lock(read);
        let locked = read == Some(true);
        match lock {
            LockFor::Pc { number, g } => self.handle(Event::LockChecked { number, g, asked, locked }),
            LockFor::Again { why } => {
                let nobody = self.nobody_signed_in();
                self.handle(Event::LockAgainRead { why, asked, locked, nobody });
            }
        }
    }

    /// Reading 13: nobody is signed in at the core's session, as Windows last said or as the desktop
    /// shows. The development build asks its pretend desktop.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn nobody_signed_in(&self) -> bool {
        let who = self.sign_in.as_ref().and_then(|gate| gate.sign_in.who);
        nobody_signed_in(who, self.reader.desk())
    }

    /// The library alone has no desktop to read: somebody is.
    #[cfg(not(any(feature = "dev", feature = "inject")))]
    fn nobody_signed_in(&self) -> bool {
        false
    }

    /// The core's own read of the lock, each second and at `lock read on|off`: a lock it finds ends
    /// a grant, with no word from the face (2.2).
    fn read_lock(&mut self) {
        let read = self.read_now();
        self.heard_lock(read);
        self.next_lock_read = self.reader.next_lock_read(Instant::now());
    }

    /// Gives the reader the core's read of the lock, and the session what it changed.
    fn heard_lock(&mut self, read: Option<bool>) {
        let events = self.reader.own_read(read);
        self.log_said();
        for event in events {
            self.handle(event);
        }
    }

    /// The watcher's look at the input desktop. Who is signed in is asked first, then the core reads
    /// the lock, and the session hears what changed.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn looked(&mut self, look: Look) {
        self.who_at_a_change(Instant::now());
        let read = self.read_now();
        let events = self.reader.looked(look, read, Instant::now());
        self.log_said();
        for event in events {
            self.handle(event);
        }
        self.next_lock_read = self.next_lock_read.min(self.reader.next_lock_read(Instant::now()));
    }

    /// Writes what the reader had to say of the desktop.
    fn log_said(&mut self) {
        for said in self.reader.take_said() {
            self.log.line(&said);
        }
    }

    /// Reads the lock now, with its line when Windows stops or starts answering.
    fn read_now(&mut self) -> Option<bool> {
        let (read, said) = read_lock_with(self.lock_read.as_ref(), &mut self.lock_unread);
        if let Some(said) = said {
            self.log.line(&said);
        }
        read
    }

    /// The split build: the parts' process ids, for the input thread, when they changed since it
    /// last had them. The core holds each process while its id is in the list.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn give_parts(&mut self) {
        let ids: Vec<u32> = self.faces.ids().chain(self.asking.ids()).collect();
        if ids == self.parts_given {
            return;
        }
        if self.input.as_ref().is_some_and(|input| input.send(ToInput::Parts(ids.clone()))) {
            self.parts_given = ids;
        }
    }

    /// Development: `secure on` / `secure off`. The model's checks see the pretend permission
    /// prompt, and the session sees the capture change as it would for a real one.
    #[cfg(feature = "dev")]
    fn pretend_secure(&mut self, on: bool) {
        self.model.set_secure(on);
        self.secure = on;
        if let Some(number) = self.run.as_ref().map(|run| run.number) {
            self.handle(Event::Capture { number, showing: if on { Showing::Secure } else { Showing::Live } });
        }
    }

    /// Development, under full: `desktop prompt|lock|signin|normal`, a look of the pretend watcher, on
    /// the real one's way from there on. The input thread's move changes the model's screen, and so
    /// what its checks and the pattern see.
    #[cfg(feature = "dev")]
    fn pretend_desktop(&mut self, desk: Desk) {
        self.pretend_read.stand_on(desk);
        self.looked(PretendWatch(desk).look());
    }

    /// Hands the session an event and does its actions. An action that fails at once (a
    /// link or video that couldn't start, an offer too large to seal) gives the session
    /// another event, handled right after.
    fn handle(&mut self, event: Event) {
        let mut queue = VecDeque::from([event]);
        while let Some(next) = queue.pop_front() {
            // Before anything that may bring control back, the core reads the lock itself (2.2): a
            // lock that read finds is handled first.
            let (lock_read, unread, log) = (self.lock_read.as_ref(), &mut self.lock_unread, &self.log);
            let read = || {
                let (read, said) = read_lock_with(lock_read, unread);
                if let Some(said) = said {
                    log.line(&said);
                }
                read
            };
            let events = read_first(&mut self.reader, next, read);
            self.log_said();
            for event in events {
                self.handle_one(event, &mut queue);
                if self.exit {
                    return;
                }
            }
        }
        // The menu's Allow control as the session has it now: the bond, the tick, a new pairing. The
        // same for stage 3's Allow away from home, the tray's second line, and the lock at the end.
        let allow = tray::allow_item(self.session.control_view());
        let (away, second, last) = self.away_shows();
        let end_lock = self.end_lock_shows();
        let shown = &self.view;
        if allow != shown.allow || away != shown.away || second != shown.line || last != shown.last || end_lock != shown.end_lock {
            let mut view = self.view.clone();
            view.end_lock = end_lock;
            view.allow = allow;
            view.away = away;
            view.line = second;
            view.last = last;
            self.say_view(view);
        }
    }

    /// What the menu shows of Lock the PC after away control, as the session has it now.
    fn end_lock_shows(&self) -> AllowItem {
        tray::end_lock_item(self.away != AwaySource::Never, self.session.control_view(), self.session.end_lock())
    }

    /// Stage 3: what the menu shows of Allow away from home, and the tray's second line, as the
    /// session and the switch have them now. The line says the port's problem while the switch is
    /// ticked and the last session found the port taken, else how long it stays ticked. Part G: and
    /// the last away session, wherever the item shows, ticked or not.
    fn away_shows(&self) -> (AllowItem, crate::parts::AwayLine, away::Last) {
        use crate::parts::AwayLine;
        let on = self.session.away_on();
        let item = tray::away_item(self.away != AwaySource::Never, self.session.control_view(), on);
        let line = match (on, self.session.forward_problem()) {
            (false, _) => AwayLine::None,
            (true, Some(ForwardWhy::PortTaken)) => AwayLine::PortTaken,
            (true, _) => AwayLine::Until(self.away_until),
        };
        let last = if item == AllowItem::Absent { away::Last::default() } else { self.session.away_last() };
        (item, line, last)
    }

    /// One event for the session, and its actions. What they give the session after goes to `queue`.
    fn handle_one(&mut self, event: Event, queue: &mut VecDeque<Event>) {
        if let Event::LinkClosed { number, .. } = &event {
            self.link_closed(*number);
        }
        if raises_stop(&event) {
            self.kill.raise();
            // A stop at the PC ends the question up, and lets go of one that waits. The first press on
            // the secure desktop, with no grant, is no stop: it leaves the question be.
            #[cfg(any(feature = "dev", feature = "inject"))]
            if event != Event::SecureStopKey || self.session.granting() {
                let outs = self.asks.stop(Instant::now());
                self.carry_asks(outs, queue);
            }
        }
        if tries_owed(&event)
            && let Some(input) = &self.input
        {
            input.send(ToInput::TryNow);
        }
        // Stage 3: the running session's path and link, for the address kept.
        #[cfg(any(feature = "dev", feature = "inject"))]
        if let Some(run) = self.run.as_mut() {
            run.away.heard(run.number, &event, &mut self.kept);
        }
        // Whether the lock picture is up, for the page's `lock_open`.
        #[cfg(any(feature = "dev", feature = "inject"))]
        self.session.set_lock_picture(self.reader.lock_picture());
        for action in self.session.handle(event, now()) {
            self.act(action, queue);
        }
    }

    /// The stop thread of `desk`, if it started. Without one that desktop's set counts as refused, and
    /// control stays off there.
    #[cfg(feature = "inject")]
    fn stop_thread(&self, desk: StopDesk) -> Option<&local::hotkey::StopThread> {
        match desk {
            StopDesk::Normal => self.stop.as_ref(),
            StopDesk::Secure => self.stop_secure.as_ref(),
        }
    }

    /// Says the tray's view to the face, with Allow control as last said.
    fn say_tray(&mut self, tray: TrayView) {
        let new = View::new(tray.icon, &tray.status, self.view.allow);
        let view = View { away: self.view.away, line: self.view.line, last: self.view.last, end_lock: self.view.end_lock, ..new };
        let view = View { next_sleep: self.view.next_sleep, next_wake: self.view.next_wake, ..view };
        #[cfg(feature = "dev")]
        let view = View { locked: self.view.locked, ..view };
        self.say_view(view);
    }

    /// Says `view` to the face, and keeps it as the view last said. In the split build each view
    /// sent has a new number, the newest the face's `shown` may answer (`parts::FaceLife`).
    fn say_view(&mut self, view: View) {
        self.view = view.clone();
        #[cfg(any(feature = "dev", feature = "inject"))]
        let view = View { n: self.faces.life.view(), ..view };
        self.parts.to_face(ToFace::View(view));
    }

    fn act(&mut self, action: Action, queue: &mut VecDeque<Event>) {
        match action {
            Action::StartVideo { number, locked } => self.start_video(number, locked, queue),
            Action::BeginVideo { number, profile } => {
                self.command(number, VideoCommand::Begin { profile });
            }
            Action::Video { number, order } => {
                self.command(number, command(order));
            }
            // The answer is the video thread's. With none to take the order, no capture moved.
            #[cfg(any(feature = "dev", feature = "inject"))]
            Action::MoveCapture { number, n, to } => {
                if !self.command(number, VideoCommand::Move { n, to }) {
                    queue.push_back(Event::CaptureMoved { number, n, result: Err(NOT_MOVED), rebuilt: false });
                }
            }
            Action::StopVideo { number } => {
                self.command(number, VideoCommand::Stop);
                if let Some(run) = self.run.as_mut()
                    && run.number == number
                {
                    run.video = None;
                }
            }
            // Stage 3: with an outside address to offer, the link has the forwarded socket too, as
            // the away source gives it. With Never, or none, the link is today's.
            Action::StartLink { number, outside } => {
                self.link_for(number, outside, queue);
            }
            // Stage 3: the outside request, off the session thread.
            #[cfg(any(feature = "dev", feature = "inject"))]
            Action::AskOutside { number } => self.ask_outside(number, queue),
            // A build with neither feature never ticks, so never asks; if it did, nothing is asked.
            #[cfg(not(any(feature = "dev", feature = "inject")))]
            Action::AskOutside { number } => queue.push_back(Event::Outside { number, address: None }),
            Action::ApplyAnswer { number, sdp } => self.to_link(number, ToLink::Answer(sdp)),
            Action::SendCtl { number, message } => {
                if let Some(text) = ctl_text(&message, self.reader.speaks_old()) {
                    self.to_link(number, ToLink::Ctl(text));
                }
            }
            Action::CloseLink { number } => self.to_link(number, ToLink::Close),
            Action::Publish { number, message } => self.publish(number, &message, queue),
            Action::SaveNewestT(newest_t) => {
                if let Err(error) = self.saved.keep_newest_t(&self.store, newest_t) {
                    self.log.line(&unsaved_line("state", &error));
                }
            }
            #[cfg(any(feature = "dev", feature = "inject"))]
            Action::SaveStopHeard => {
                let kept = self.saved.keep_heard(&self.store);
                queue.push_back(Event::StopHeardSaved { ok: kept.is_ok() });
                if let Err(error) = kept {
                    self.log.line(&unsaved_line("state", &error));
                }
            }
            Action::SaveCounts(counts) => {
                if let Err(error) = self.store.write_counts(&counts) {
                    self.log.line(&unsaved_line("counts", &error));
                }
            }
            Action::Tray(view) => self.say_tray(view),
            Action::Notify => {
                self.parts.to_face(ToFace::Notice(NoticeKind::Watching));
            }
            Action::KeepAwake(on) => {
                self.awake.session = on;
                self.awake.ask();
            }
            Action::Log(line) => self.log_line(line),
            Action::Exit => self.exit = true,
            Action::PublishGrant(g) => self.kill.publish(g),
            Action::RaiseStop => self.kill.raise(),
            Action::Input { order, .. } => self.input_order(order, queue),
            // The development build answers with its stand-in, on the stop threads' path. The
            // installed core hands the order to each stop thread it is for, which has no window; the
            // answer comes back as a note. With no stop thread a registration fails at once, so no
            // grant stands without the four forms. A build with neither always fails.
            #[cfg(feature = "dev")]
            Action::Hotkey(order) => {
                for note in self.stop_keys.carry(order) {
                    let _ = self.notes.send(Note::Stop(note));
                }
            }
            #[cfg(feature = "inject")]
            Action::Hotkey(order) => {
                for desk in StopDesk::BOTH {
                    if !self.stop_thread(desk).is_some_and(|stop| stop.send(order)) {
                        queue.extend(no_stop_thread(order, desk));
                    }
                }
            }
            #[cfg(not(any(feature = "dev", feature = "inject")))]
            Action::Hotkey(order) => queue.extend(StopDesk::BOTH.into_iter().filter_map(|desk| no_stop_thread(order, desk))),
            Action::AddInp { number, g } => self.add_inp(number, g, queue),
            Action::CloseInp { number, g } => {
                // Through the input thread, so its answer to the grant's end goes out first.
                let sent = self.input.as_ref().is_some_and(|input| input.send(ToInput::CloseInp { g }));
                if !sent {
                    self.to_link(number, ToLink::CloseInp { g });
                }
            }
            // The warning at each grant, before the page hears of it.
            Action::NotifyControl => {
                self.parts.to_face(ToFace::Notice(NoticeKind::Control));
            }
            // Told to the face once the input thread says the grant is over, or after 1 s
            // (`LockWait`); read 2 s after that (`LockChecks`).
            Action::LockPc { number, g } => self.lock_wait.wait(LockFor::Pc { number, g }, g, Instant::now()),
            // Part F: the lock owed, as Lock PC: after the newest grant's release, or at once.
            Action::LockAgain { why, g: Some(g) } => self.lock_wait.wait(LockFor::Again { why }, g, Instant::now()),
            Action::LockAgain { why, g: None } => self.lock_now(LockFor::Again { why }),
            // Taken by the session on its way to the rules of away: it never comes here.
            Action::OweLock { .. } => {}
            Action::KeepRecord(record) => {
                if let Err(error) = self.keep.save_record(record) {
                    self.log.line(&unsaved_line("control", &error));
                }
            }
            // The split build's code question goes to an ask: the digits only in its `ask` line,
            // never logged. The judge puts it, keeps it waiting, or answers that nothing was shown.
            #[cfg(any(feature = "dev", feature = "inject"))]
            Action::ShowCode { window, code, again, .. } => {
                let (now, facts) = (Instant::now(), self.ask_facts());
                let outs = self.asks.code(window, parts::Digits::of(code), again, now, facts);
                self.carry_asks(outs, queue);
            }
            #[cfg(any(feature = "dev", feature = "inject"))]
            Action::CloseCode => {
                let outs = self.asks.close_code();
                self.carry_asks(outs, queue);
            }
            // A build with neither feature has no window: nothing is shown, and there is nothing
            // to close.
            #[cfg(not(any(feature = "dev", feature = "inject")))]
            Action::ShowCode { window, .. } => queue.push_back(not_shown(window)),
            #[cfg(not(any(feature = "dev", feature = "inject")))]
            Action::CloseCode => {}
            // The bond is kept before anything of it is sent; the session hears how that went.
            Action::WriteBond(made) => {
                let written = self.keep.write_bond(&made);
                if let Err(error) = &written {
                    self.log.line(&unsaved_line("bond", error));
                }
                queue.push_back(Event::BondWritten { ok: written.is_ok() });
            }
            Action::Allow { on, by } => {
                for line in keep_allow(self.keep.as_mut(), on, by) {
                    self.log.line(&line);
                }
            }
            Action::Bonded(made) => self.bonded(&made),
            Action::BondNotice(notice) => {
                self.parts.to_face(ToFace::Notice(NoticeKind::of_bond(notice)));
            }
            // The QR key goes: nothing opens, and nothing is listened for, until a new pairing.
            Action::PairingDead => self.use_pairing(None),
            Action::CtlUnread { number } => {
                let said = self.reader.unread_ctl(number);
                self.log.line(&said);
            }
            // Stage 3, step 2: the code file is read at each try, and the read goes back to the
            // session at once; the code is wiped with it there.
            Action::ReadCode { number, sent } => {
                queue.push_back(Event::CodeRead { number, sent, kept: self.store.read_away_code() });
            }
            // The count is written and flushed before any answer goes out (rule 7).
            Action::SaveAway(record) => {
                let saved = match self.pairing_id.as_deref() {
                    Some(id) => self.store.write_away(id, &record),
                    None => Err(io::Error::other("no pairing")),
                };
                if let Err(error) = &saved {
                    self.log.line(&error_line("away_write_failed", vec![], error));
                }
                queue.push_back(Event::AwaySaved { ok: saved.is_ok() });
            }
            Action::ForgetCode => {
                self.store.delete_away_code();
            }
            Action::CodeOk { number } => self.to_link(number, ToLink::CodeOk),
            Action::Mode { number, mode } => self.to_link(number, ToLink::Mode(mode)),
            // Part G: the notices of away (`away_notice`).
            Action::NotifyAway | Action::NotifyAwayWrong => {
                if let Some(kind) = away_notice(&action) {
                    self.parts.to_face(ToFace::Notice(kind));
                }
            }
            // The menu's untick wrote and logged its own (`untick`). A limit also says it at the PC.
            Action::AwayOff(by) => {
                self.away_until = 0;
                if by != away::By::Menu {
                    self.log.line(&away_off_line(by.word()));
                }
                if let Some(kind) = away_notice(&action) {
                    self.parts.to_face(ToFace::Notice(kind));
                }
            }
        }
    }

    /// A log line from the session. A grant's `ctl_ended` waits for its counts from the input
    /// thread, so the two lines go together.
    fn log_line(&mut self, line: LogLine) {
        if line.event == "ctl_ended" && self.input.is_some() {
            for line in self.end_lines.ended(line, Instant::now()) {
                self.log.line(&line);
            }
        } else {
            self.log.line(&line);
        }
    }

    /// An order for the input thread. With none to take it, a grant's epoch can't begin, and the
    /// grant ends as failed; a self-check that gets no answer runs out as `late`.
    fn input_order(&self, order: InputOrder, queue: &mut VecDeque<Event>) {
        let sent = self.input.as_ref().is_some_and(|input| input.send(ToInput::Order(order)));
        if !sent && let Some(event) = unsent(order) {
            queue.push_back(event);
        }
    }

    /// The development build's capture is the pattern, which shows every pretend screen: its thread
    /// goes wherever it is told, until `move fail capture` says not.
    #[cfg(feature = "dev")]
    fn mover(&self) -> MakeMover {
        crate::desk::PretendMover::make(Arc::clone(&self.no_capture_move))
    }

    /// The installed build's capture thread moves by Windows' own calls.
    #[cfg(all(not(feature = "dev"), feature = "inject"))]
    fn mover(&self) -> MakeMover {
        Box::new(|| Box::new(local::desk::Mover::default()))
    }

    /// The desktop a new capture begins on: the one in force, so a view opened at the lock screen
    /// shows the lock screen.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn video_desk(&self) -> Desk {
        self.session.desk()
    }

    /// A build with no watcher stays on the normal desktop.
    #[cfg(not(any(feature = "dev", feature = "inject")))]
    fn video_desk(&self) -> Desk {
        Desk::Normal
    }

    #[cfg(not(any(feature = "dev", feature = "inject")))]
    fn mover(&self) -> MakeMover {
        Box::new(|| Box::new(crate::desk::Stays))
    }

    /// Opens grant `g`'s `inp` on session `number`'s link: the input thread first hears which link
    /// takes its answers, then the link adds the channel with the thread's port and says whether it
    /// was added. With no link or no input thread, it wasn't.
    fn add_inp(&self, number: u64, g: u64, queue: &mut VecDeque<Event>) {
        let link = self.run.as_ref().filter(|run| run.number == number).and_then(|run| run.link.as_ref());
        match (&self.input, link) {
            (Some(input), Some(link)) if input.send(ToInput::Link(link.sender())) => {
                link.send(ToLink::AddInp { g, port: input.port(g) });
            }
            _ => queue.push_back(Event::InpAdded { number, g, added: false }),
        }
    }

    /// The session's link, started now if it wasn't yet. None if it couldn't start or has
    /// closed; the session hears once that it couldn't start. A new session's number takes
    /// the place of the one before: its link and video were closed and stopped already, and
    /// dropping their handles says so again, which changes nothing. Its link's counters wait
    /// for it to say it closed.
    fn link_for(&mut self, number: u64, outside: Option<Ipv4Addr>, queue: &mut VecDeque<Event>) -> Option<&LinkHandle> {
        if self.run.as_ref().is_none_or(|run| run.number != number) {
            let before = self.run.replace(Run::new(number));
            if let Some(before) = before
                && before.link.is_some()
            {
                self.closing.add(before.number, before.link_counters);
            }
        }
        let run = self.run.as_mut()?;
        if !run.link_started {
            run.link_started = true;
            let ticked = self.session.away_on();
            let started = link_plan(&self.addresses, self.away, ticked, outside, &self.store, &local_adapters).and_then(|plan| {
                if let Some(why) = plan.problem {
                    #[cfg(any(feature = "dev", feature = "inject"))]
                    self.log.line(&forward_problem_line(number, why));
                    queue.push_back(Event::Forward { number, problem: Some(why) });
                }
                // Only an address the offer really names can be kept.
                #[cfg(any(feature = "dev", feature = "inject"))]
                {
                    run.away.outside = plan.forward.as_ref().map(|forward| forward.outside);
                }
                start_link(plan, Arc::clone(&run.link_counters), number, self.notes.clone())
            });
            match started {
                Ok(link) => {
                    #[cfg(feature = "dev")]
                    if self.chaos.is_some() {
                        link.send(ToLink::Chaos(self.chaos));
                    }
                    #[cfg(feature = "dev")]
                    if self.phone_far {
                        link.send(ToLink::PhoneFar(true));
                    }
                    run.link = Some(link);
                }
                Err(error) => {
                    self.log.line(&error_line("link_failed", vec![("session", number.into())], &error));
                    queue.push_back(Event::LinkCouldntStart { number });
                }
            }
        }
        run.link.as_ref()
    }

    /// Starts the session's video thread, sending to its link (started first if need be).
    fn start_video(&mut self, number: u64, locked: bool, queue: &mut VecDeque<Event>) {
        // Without a link there is nothing to send to: the session hears that the link
        // couldn't start, and ends.
        let Some(link) = self.link_for(number, None, queue).map(LinkHandle::sender) else {
            return;
        };
        let notes = self.notes.clone();
        let (desk, mover) = (self.video_desk(), self.mover());
        let Some(run) = self.run.as_mut().filter(|run| run.number == number) else {
            return;
        };
        let start = VideoStart {
            number,
            source: self.source,
            fps: FPS,
            // The session's first target is the same (R19).
            bitrate: target_bitrate(START_ESTIMATE),
            locked,
            desk,
            time_base: self.time_base,
            link,
            counters: Arc::clone(&run.video_counters),
            #[cfg(feature = "dev")]
            model: Some(self.model.clone()),
        };
        match worker::spawn(start, mover, move |event| {
            let _ = notes.send(Note::Video { number, event });
        }) {
            Ok(commands) => {
                run.video = Some(commands);
                run.video_running = true;
            }
            Err(error) => {
                self.log.line(&error_line("video_failed", vec![("session", number.into())], &error));
                queue.push_back(Event::VideoFailed { number });
            }
        }
    }

    /// A command for the session's video thread. One that has ended takes nothing, and needs
    /// nothing: its `Ended` is on its way. False when none took it.
    fn command(&self, number: u64, command: VideoCommand) -> bool {
        let video = self.run.as_ref().filter(|run| run.number == number).and_then(|run| run.video.as_ref());
        video.is_some_and(|video| video.send(command).is_ok())
    }

    /// A message for the session's link, if it is still there.
    fn to_link(&self, number: u64, message: ToLink) {
        if let Some(run) = &self.run
            && run.number == number
            && let Some(link) = &run.link
        {
            link.send(message);
        }
    }

    /// A session's video thread said it ended: it runs no more and takes no more commands.
    fn video_ended(&mut self, number: u64) {
        if let Some(run) = self.run.as_mut()
            && run.number == number
        {
            run.video_running = false;
            run.video = None;
        }
    }

    /// A session's link said it closed: its handle goes, and its counters go to the log, once.
    fn link_closed(&mut self, number: u64) {
        if let Some(run) = self.run.as_mut()
            && run.number == number
        {
            if run.link.take().is_some() {
                self.log.line(&counters_line(number, &run.link_counters));
            }
        } else if let Some(counters) = self.closing.take(number) {
            self.log.line(&counters_line(number, &counters));
        }
    }

    /// Seals the message with `K_down` and publishes it on `d`, on a thread of its own. What
    /// fails here, before anything is sent, comes back to the session at once.
    fn publish(&mut self, number: u64, message: &Down, queue: &mut VecDeque<Event>) {
        let not_sent = Event::Published { number, outcome: Err(PublishFailure::Network) };
        let (Some(keys), Some(down)) = (&self.reader.keys, &self.down) else {
            self.log.line(&line("publish_unpaired", vec![("session", number.into())]));
            queue.push_back(not_sent);
            return;
        };
        let body = match envelope::seal(keys, Way::Down, &envelope::down_text(message)) {
            Ok(body) => {
                self.log.line(&sealed_out_line(number, message, body.len()));
                body
            }
            Err(SealError::TooLarge(size)) => {
                self.log.line(&line("too_large", vec![("session", number.into()), ("size", size.into())]));
                queue.push_back(Event::TooLarge { number });
                return;
            }
            // Fixed words only: the crypto error's text is not for the log (finding 5).
            Err(SealError::Crypto(_)) => {
                self.log.line(&line("seal_failed", vec![("session", number.into())]));
                queue.push_back(not_sent);
                return;
            }
        };
        let base = self.ntfy.clone();
        let channel = down.clone();
        let notes = self.notes.clone();
        let spawned = thread::Builder::new().name("publish".into()).spawn(move || {
            let outcome = ntfy::publish(&base, &channel, &body);
            let _ = notes.send(Note::Published { number, outcome });
        });
        if let Err(error) = spawned {
            self.log.line(&error_line("publish_failed_to_start", vec![("session", number.into())], &error));
            queue.push_back(not_sent);
        }
    }

    /// The running session's counters, for the tick.
    fn totals(&self) -> Option<Totals> {
        let run = self.run.as_ref()?;
        Some(Totals {
            video_bytes: run.link_counters.video_bytes.load(Relaxed),
            frames_sent: run.link_counters.frames.load(Relaxed),
            frames_encoded: run.video_counters.frames.load(Relaxed),
            encode_us: run.video_counters.encode_us.load(Relaxed),
            socket_bytes: run.link_counters.bytes_in.load(Relaxed).saturating_add(run.link_counters.bytes_out.load(Relaxed)),
        })
    }

    /// The way out, after the session's `bye`, close and stop: nothing more from ntfy; the
    /// link has a second to say it closed and the video that it ended; the window goes.
    fn shut_down(&mut self) {
        if let Some(listener) = self.listener.take() {
            listener.stop();
        }
        #[cfg(feature = "dev")]
        if let Some(listener) = self.test_listener.take() {
            listener.stop();
        }
        if let Some(run) = &self.run {
            // The session asked for both already if a session was running; asking again
            // changes nothing.
            if let Some(link) = &run.link {
                link.send(ToLink::Close);
            }
            if let Some(video) = &run.video {
                let _ = video.send(VideoCommand::Stop);
            }
        }
        let until = Instant::now() + END_WAIT;
        loop {
            // The last grant's counts are waited for too, so its two lines go together.
            let busy = self.run.as_ref().is_some_and(|run| run.link.is_some() || run.video_running) || self.end_lines.waiting();
            let left = until.saturating_duration_since(Instant::now());
            if !busy || left.is_zero() {
                break;
            }
            let Ok(note) = self.inbox.recv_timeout(left) else {
                break;
            };
            for step in closing_steps(note) {
                match step {
                    Step::Event(Event::LinkClosed { number, .. }) => self.link_closed(number),
                    Step::Log(line) => self.log.line(&line),
                    Step::VideoEnded { number } => self.video_ended(number),
                    Step::Counted { g, counters, queue } => self.counted(g, counters, queue),
                    // `closing_steps` gives no other step.
                    _ => {}
                }
            }
        }
        // The input thread releases all and ends, waited for, so nothing it holds outlasts the
        // helper. Its last counts, if a grant still stood, go with what still waits, as it is.
        if let Some(input) = self.input.take() {
            input.quit(QUIT_WAIT);
        }
        // Each stop thread gives back its four and ends. Both are told before either is waited for.
        #[cfg(feature = "inject")]
        {
            let ending = [self.stop.take(), self.stop_secure.take()].map(|stop| stop.map(local::hotkey::StopThread::quit));
            ending.into_iter().flatten().for_each(|thread| join_within(thread, QUIT_WAIT));
        }
        while let Ok(note) = self.inbox.try_recv() {
            for step in closing_steps(note) {
                if let Step::Counted { g, counters, queue } = step {
                    self.counted(g, counters, queue);
                }
            }
        }
        for line in self.end_lines.flush() {
            self.log.line(&line);
        }
        // A lock still waiting is done now: the input thread has released all, or had its second.
        for lock in self.lock_wait.take_all() {
            self.lock_now(lock);
        }
        // Review finding 4: a lock owed gets its time before its read and before the face goes: until
        // the PC reads locked, 2 s at most.
        if let Some(by) = self.lock_checks.owed_by() {
            wait_for_lock(by, || self.read_now(), Instant::now, thread::sleep);
        }
        // A read Lock PC still waits for is made now, so its line is never lost.
        for check in self.lock_checks.take_all() {
            self.lock_checked(check);
        }
        self.log.line(&line("stopped", vec![]));
        self.parts.close();
    }
}

/// The link's options from its plan (`link_plan`), with a new name and password.
fn link_options(plan: LinkPlan, counters: Arc<LinkCounters>) -> io::Result<LinkOptions> {
    // The helper's own link name and password, new for each link, in every build (S5).
    // A failure has no number to give, and its text stays out of the log.
    let credentials = LinkCredentials::fresh().map_err(|_| io::Error::other("no random bytes for the link's name"))?;
    Ok(LinkOptions {
        addresses: plan.addresses,
        rule: plan.rule,
        homes: plan.homes,
        silence: SILENCE_LIMIT,
        counters,
        credentials,
        forward: plan.forward,
    })
}

/// Starts a session's link from its plan; its news comes back as notes.
fn start_link(plan: LinkPlan, counters: Arc<LinkCounters>, number: u64, notes: Sender<Note>) -> io::Result<LinkHandle> {
    let options = link_options(plan, counters)?;
    rtc::spawn(options, move |event| {
        let _ = notes.send(Note::Link { number, event });
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bond::{Hidden, Prints, Record, Secret};
    use crate::session::CodeAnswer;
    use crate::codeview;
    use crate::store;
    use crate::channel::{PhoneMessage, Showing};
    use crate::control::{Forms, StopBy};
    use crate::envelope::seal;
    use crate::input::gate::{Can, Counters, GivenUp};
    #[cfg(feature = "dev")]
    use crate::input::model::Front;
    use crate::json;
    use crate::link::policy::Door;
    use crate::link::rtc::CloseReason;
    use crate::link::rtc::{ForwardEnd, KnockCounts};
    #[cfg(feature = "dev")]
    use crate::parts::Button;
    use crate::parts::Digits;
    use crate::signal::budget::LimitKind;
    use crate::timer::Times;
    use crate::tray::MenuChoice;
    use crate::store::TempFolder;
    use crate::video::VideoReport;
    use crate::video::nvenc::Profile;

    /// A made-up pairing key, and another one.
    const KEY: [u8; 32] = [7; 32];
    const OTHER_KEY: [u8; 32] = [8; 32];
    /// A made-up `t`.
    const T: u64 = 1_800_000_000;

    fn keys(key: &[u8; 32]) -> Keys {
        Keys::derive(key).expect("CNG makes the keys")
    }

    fn sid() -> Sid {
        Sid::parse("0123456789abcdef").expect("a sid")
    }

    /// The notes of a helper whose pairing changed once (generation 2), with its keys.
    fn reader() -> NoteReader {
        NoteReader::new(2, Some(keys(&KEY)))
    }

    fn start_text() -> String {
        json::object(&[("y", "start".into()), ("sid", sid().hex().into()), ("t", T.into())])
    }

    /// `plain` sealed for `way` with `key`.
    fn sealed(key: &[u8; 32], way: Way, plain: &str) -> String {
        seal(&keys(key), way, plain).expect("sealed")
    }

    fn log(event: &'static str, fields: Vec<(&'static str, Value)>) -> Step {
        Step::Log(LogLine { event, fields })
    }

    fn event(event: Event) -> Step {
        Step::Event(event)
    }

    /// The note the session thread gets for one of the tray's events: what the face says for it, as
    /// the executor hands it on from the face's pipe.
    fn tray_note(event: UiEvent) -> Note {
        Note::Face(tray::says(event).expect("the event reaches the session"))
    }

    /// The log's line for a message from the phone that opened: its kind and its sealed size.
    fn opened(kind: &str, body: &str) -> Step {
        log("sealed", vec![("way", "up".into()), ("kind", kind.into()), ("bytes", body.len().into())])
    }

    #[test]
    fn notes_from_an_old_generation_are_dropped() {
        let mut reader = reader();
        let start = sealed(&KEY, Way::Up, &start_text());
        // The listener of the pairing before still had these on their way.
        let steps = reader.read(Note::Up { generation: 1, text: start.clone() });
        assert!(steps.is_empty(), "{steps:?}");
        let steps = reader.read(Note::Heard { generation: 1, what: "lost" });
        assert!(steps.is_empty(), "{steps:?}");
        // The same from the listener of the pairing in force.
        assert_eq!(
            reader.read(Note::Up { generation: 2, text: start.clone() }),
            [opened("start", &start), event(Event::Start { sid: sid(), t: T })]
        );
        assert_eq!(
            reader.read(Note::Heard { generation: 2, what: "connected" }),
            [log("listener", vec![("what", "connected".into())])]
        );
        let answer = json::object(&[
            ("y", "answer".into()),
            ("sid", sid().hex().into()),
            ("t", T.into()),
            ("sdp", "v=0 the page's answer".into()),
        ]);
        let answer = sealed(&KEY, Way::Up, &answer);
        assert_eq!(
            reader.read(Note::Up { generation: 2, text: answer.clone() }),
            [opened("answer", &answer), event(Event::Answer { sid: sid(), t: T, sdp: "v=0 the page's answer".into() })]
        );
        // The pairing changes again: generation 2 is old now, whatever its keys.
        reader.next_pairing(Some(keys(&KEY)));
        let steps = reader.read(Note::Up { generation: 2, text: start.clone() });
        assert!(steps.is_empty(), "{steps:?}");
        assert_eq!(
            reader.read(Note::Up { generation: 3, text: start.clone() }),
            [opened("start", &start), event(Event::Start { sid: sid(), t: T })]
        );
    }

    /// Stage 3: the reader hands a form 2 start on as its own event, logged as any start; a start
    /// whose `v` is not 2 is unread.
    #[test]
    fn a_form_2_start_is_read_as_its_own_event() {
        let mut reader = reader();
        let two = json::object(&[("y", "start".into()), ("sid", sid().hex().into()), ("t", T.into()), ("v", 2.into())]);
        let two = sealed(&KEY, Way::Up, &two);
        assert_eq!(reader.read(Note::Up { generation: 2, text: two.clone() }), [opened("start", &two), event(Event::Start2 { sid: sid(), t: T })]);
        let one = sealed(&KEY, Way::Up, &start_text());
        assert_eq!(reader.read(Note::Up { generation: 2, text: one.clone() }), [opened("start", &one), event(Event::Start { sid: sid(), t: T })]);
        let three = json::object(&[("y", "start".into()), ("sid", sid().hex().into()), ("t", T.into()), ("v", 3.into())]);
        let three = sealed(&KEY, Way::Up, &three);
        assert_eq!(
            reader.read(Note::Up { generation: 2, text: three }),
            [log("up_unread", vec![("why", "unread".into()), ("count", 1.into())])]
        );
    }

    /// The Timer's two messages go to the Timer, never to the session: they start, end and change none.
    #[test]
    fn a_timer_message_is_read_as_the_timers_own() {
        let mut reader = reader();
        let send = |reader: &mut NoteReader, kind: &str, more: &[(&str, Value)]| {
            let mut fields = vec![("y", kind.into()), ("sid", sid().hex().into()), ("t", T.into())];
            fields.extend_from_slice(more);
            let body = sealed(&KEY, Way::Up, &json::object(&fields));
            (reader.read(Note::Up { generation: 2, text: body.clone() }), opened(kind, &body))
        };
        let (steps, line) = send(&mut reader, "timer_ask", &[]);
        assert_eq!(steps, [line, Step::Timer { sid: sid(), t: T, want: Want::Times }]);
        let times = Times { once: Some(T + 3_600), ..Times::default() };
        let mut more = vec![("n", Value::from(4))];
        more.extend(times.fields());
        let (steps, line) = send(&mut reader, "timer_set", &more);
        assert_eq!(steps, [line, Step::Timer { sid: sid(), t: T, want: Want::Set { n: 4, times } }]);
        // Stopped, the core hears nothing, as for a start.
        reader.asleep = true;
        assert_eq!(send(&mut reader, "timer_ask", &[]).0, []);
        reader.asleep = false;
        // `form old`: helper 0.4.0 can't read them.
        #[cfg(feature = "dev")]
        {
            reader.form_old = true;
            assert_eq!(send(&mut reader, "timer_ask", &[]).0, [log("up_unread", vec![("why", "unread".into()), ("count", 1.into())])]);
        }
    }

    /// The face's two words of the Timer: "Clear the timer", and how the sleep went, which only goes
    /// to the log. The core's own answer reads the same, by its own name.
    #[test]
    fn the_faces_words_of_the_timer_become_their_steps() {
        let mut reader = reader();
        assert_eq!(reader.read(tray_note(UiEvent::Menu(MenuChoice::TimerClear))), [Step::TimerClear]);
        for (err, answer) in [(0, Ok(())), (5, Err(5))] {
            assert_eq!(reader.read(Note::Face(FromFace::Suspended(err))), [Step::Log(timer::slept_line("face", err))]);
            assert_eq!(reader.read(Note::Slept(answer)), [Step::Log(timer::slept_line("core", err))]);
        }
        // The pretend press goes to the face, and comes back as the click's own word.
        #[cfg(feature = "dev")]
        {
            let said = log("test", vec![("command", "timer".into()), ("what", "clear".into())]);
            assert_eq!(reader.read(Note::Test("timer clear".into())), [said, Step::Press(parts::Item::TimerClear)]);
            assert_eq!(parts::Item::TimerClear.said(), FromFace::TimerClear);
        }
    }

    /// The times are the pairing's own: another's file goes, and one that can't be read is left, said
    /// once in the log and never used.
    #[test]
    fn the_timers_file_is_read_for_the_pairing_held() {
        let folder = TempFolder::new();
        let store = Store::at(folder.path().to_path_buf());
        let none = (timer::Kept::default(), None);
        assert_eq!(timer_at_start(&store, Some(OURS), false), none);
        let kept = timer::Kept { n: 3, times: Times { once: Some(T), ..Times::default() }, ..timer::Kept::default() };
        store.write_timer(OURS, &kept).expect("the file");
        assert_eq!(timer_at_start(&store, Some(OURS), false), (kept, None));
        assert_eq!(timer_at_start(&store, Some("made-up-pairing-theirs"), false), none);
        assert!(!store.timer_file().exists());
        store.write_timer(OURS, &kept).expect("the file");
        assert_eq!(timer_at_start(&store, None, false), none);
        assert!(!store.timer_file().exists());
        std::fs::write(store.timer_file(), "no times").expect("the file");
        assert_eq!(timer_at_start(&store, Some(OURS), false), (timer::Kept::default(), Some(line("timer_unread", vec![]))));
        assert!(store.timer_file().exists());
    }

    /// A pairing file that is there and can't be read for a moment is no unpairing: no times are used
    /// meanwhile, and their file stays for when it can be read again.
    #[test]
    fn the_times_outlast_a_pairing_file_that_cant_be_read() {
        let folder = TempFolder::new();
        let store = Store::at(folder.path().to_path_buf());
        let kept = timer::Kept { n: 3, times: Times { once: Some(T), ..Times::default() }, ..timer::Kept::default() };
        store.write_timer(OURS, &kept).expect("the file");
        assert!(pairing_unsure(&Loaded::Unusable("the pairing file can't be read")));
        assert!(!pairing_unsure(&Loaded::NotPaired));
        assert_eq!(timer_at_start(&store, None, true), (timer::Kept::default(), None));
        assert_eq!(timer_at_start(&store, Some(OURS), false), (kept, None));
        // The session thread knows it wherever it takes a pairing's id.
        let core = core_path().replace("\r\n", "\n");
        assert_eq!(core.matches("let id = pairing_id_of(&loaded);\n").count(), 2);
        for indent in ["        ", "            "] {
            assert!(core.contains(&format!("{indent}let id = pairing_id_of(&loaded);\n{indent}self.pairing_unsure = pairing_unsure(&loaded);\n")));
        }
        assert!(core.contains("let pairing_id = pairing_id_of(&loaded);\n    let pairing_unsure = pairing_unsure(&loaded);\n"));
        assert!(core.contains("timer_at_start(&self.store, self.pairing_id.as_deref(), self.pairing_unsure)"));
        assert!(core.contains("self.keeper = self.keeper.anew(kept, self.process_start);"));
    }

    /// The Timer's way out of the core: the file of the pairing held, the log, and the wake timer.
    #[test]
    fn the_timers_place_is_the_file_the_log_and_the_wake_timer() {
        use crate::timer::Place;
        let folder = TempFolder::new();
        let store = Store::at(folder.path().to_path_buf());
        let (log, thread) = Log::start(folder.path().join("screen.log"), false).expect("the log");
        let mut wake = WakeTimer::default();
        let kept = timer::Kept { n: 3, ..timer::Kept::default() };
        let mut place = TimerPlace { store: &store, id: Some(OURS), log: &log, wake: &mut wake };
        assert!(place.keep(&kept));
        assert_eq!(store.timer_for(Some(OURS)), Found::Ours(kept));
        // This build's wake timer is the stand-in, which rings by the clock it is shown.
        assert_eq!(place.wake_at(Some(T)), Ok(()));
        assert!(!place.rang(T - 1));
        assert!(place.rang(T));
        // Not written: said in the log, and the file is as it was.
        std::fs::create_dir(folder.path().join("screen-timer.json.tmp")).expect("a folder in the way");
        assert!(!place.keep(&timer::Kept { n: 4, ..kept }));
        assert_eq!(store.timer_for(Some(OURS)), Found::Ours(kept));
        // With no pairing held there is no file to write.
        assert!(!TimerPlace { store: &store, id: None, log: &log, wake: &mut wake }.keep(&kept));
        drop(log);
        thread.join().expect("the log's thread");
        let text = std::fs::read_to_string(folder.path().join("screen.log")).expect("the log");
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains(r#""event":"save_failed","file":"timer""#), "{text}");
    }

    /// What no test can run, as the session thread does it, by its own text: the times are read
    /// wherever the switch is; Stop RigWake Screen, a wake and a resume reach the Timer; its look is
    /// in the loop; a sleep is the face's to order, and the core's only when no face takes it; and
    /// the call itself is never made here, nor on this thread.
    #[test]
    fn the_session_thread_does_the_timers_part() {
        let core = core_path().replace("\r\n", "\n");
        assert_eq!(core.matches("self.read_switch();").count(), 3);
        assert_eq!(core.matches("self.read_switch();\n        self.read_timer();\n").count() + core.matches("self.read_switch();\n            self.read_timer();\n").count(), 3);
        let body = |start: &str| {
            let from = core.find(start).unwrap_or_else(|| panic!("{start}"));
            &core[from..from + core[from..].find("\n    }\n").expect("its end")]
        };
        assert!(body("    fn sleep(&mut self) {").contains("self.timer(|keeper, place| keeper.stop(place));"));
        assert!(body("    fn wake(&mut self) {").contains("self.keeper.go();"));
        assert!(body("    fn take(&mut self, note: Note) {").contains("Step::Reconnect => {\n                    self.keeper.resumed();"));
        assert!(body("    fn work(&mut self, ").contains("self.look_at_timer();"));
        let order = body("    fn order_sleep(&mut self, ");
        assert!(order.contains("if self.parts.to_face(ToFace::Suspend) {"));
        assert_eq!(core.matches("ToFace::Suspend").count(), 1);
        assert_eq!((core.matches("sleep_aside(").count(), order.matches("sleep_aside(").count()), (1, 1));
        assert!(!core.contains("sleep_pc("));
        // What keeps a sleep waiting: the session's part, and the locks this thread holds.
        let look = body("    fn look_at_timer(&mut self) {");
        assert!(look.contains("self.session.busy() || self.lock_wait.deadline().is_some() || self.lock_checks.deadline().is_some()"));
        // After a wake the PC stays awake a while. The request goes before a sleep is ordered.
        let (stays, orders) = (look.find("self.awake.ask();"), look.find("self.order_sleep("));
        assert!(look.contains("let stays = self.keeper.stays(now);") && stays.is_some() && stays < orders, "{look}");
        // The menu's line goes with every view said.
        assert!(body("    fn say_tray(&mut self, ").contains("next_sleep: self.view.next_sleep, next_wake: self.view.next_wake"));
    }

    #[test]
    fn sealed_sizes_are_logged_by_kind() {
        // What the helper seals and publishes: the offer, and `no` for either reason.
        let offer = Down::Offer { sid: sid(), t: T, sdp: "v=0 a secret description".into(), away: None };
        let no_encoder = Down::No { sid: sid(), t: T, reason: NoReason::NoEncoder };
        let error = Down::No { sid: sid(), t: T, reason: NoReason::Error };
        let times = Times::default();
        let timer = Down::Timer { sid: sid(), t: T, n: 4, times, next_sleep: None, next_wake: None, zone: Some(60) };
        for (message, kind) in [
            (timer, vec![("kind", "timer".into())]),
            (offer, vec![("kind", "offer".into())]),
            (no_encoder, vec![("kind", "no".into()), ("why", "no_encoder".into())]),
            (error, vec![("kind", "no".into()), ("why", "error".into())]),
        ] {
            let body = seal(&keys(&KEY), Way::Down, &envelope::down_text(&message)).expect("sealed");
            let mut fields = vec![("way", "down".into()), ("session", 3.into())];
            fields.extend(kind);
            fields.push(("bytes", body.len().into()));
            let line = sealed_out_line(3, &message, body.len());
            assert_eq!(line, LogLine { event: "sealed", fields });
            // Words and numbers only: nothing of the body, nor of the message inside it.
            let text = json::object(&line.fields);
            let hex = sid().hex();
            for content in ["rws1", "secret", "v=0", hex.as_str()] {
                assert!(!text.contains(content), "{text}");
            }
        }
        // What the phone sent, once opened: a start and an answer, by kind and size only.
        let mut reader = reader();
        let start = sealed(&KEY, Way::Up, &start_text());
        let steps = reader.read(Note::Up { generation: 2, text: start.clone() });
        assert_eq!(steps[0], log("sealed", vec![("way", "up".into()), ("kind", "start".into()), ("bytes", start.len().into())]));
        let answer = json::object(&[
            ("y", "answer".into()),
            ("sid", sid().hex().into()),
            ("t", T.into()),
            ("sdp", "v=0 a secret answer".into()),
        ]);
        let answer = sealed(&KEY, Way::Up, &answer);
        let steps = reader.read(Note::Up { generation: 2, text: answer.clone() });
        assert_eq!(steps[0], log("sealed", vec![("way", "up".into()), ("kind", "answer".into()), ("bytes", answer.len().into())]));
        // Both are well under ntfy's 4,096 bytes.
        assert!(start.len() < 4_096 && answer.len() < 4_096);
    }

    #[test]
    fn a_note_that_wont_open_is_counted_not_logged() {
        let mut reader = reader();
        let unread = |why: &str, count: u64| log("up_unread", vec![("why", why.into()), ("count", count.into())]);
        // Not a sealed body at all.
        let junk = "a secret-looking text";
        // Sealed the other way: the phone only ever sends up, so a reflected message doesn't open.
        let reflected = sealed(&KEY, Way::Down, &start_text());
        // Sealed with another pairing's key.
        let stranger = sealed(&OTHER_KEY, Way::Up, &start_text());
        // Opens, but is neither a start nor an answer.
        let offer = json::object(&[
            ("y", "offer".into()),
            ("sid", sid().hex().into()),
            ("t", T.into()),
            ("sdp", "v=0 a secret description".into()),
        ]);
        let not_up = sealed(&KEY, Way::Up, &offer);
        for (text, step) in [
            (junk.to_string(), unread("unopened", 1)),
            (reflected, unread("unopened", 2)),
            (stranger, unread("unopened", 3)),
            (not_up, unread("unread", 4)),
        ] {
            // Exactly the count: nothing of the text, the plain text or the description.
            assert_eq!(reader.read(Note::Up { generation: 2, text }), [step]);
        }
        // A good one after them is still read.
        let start = sealed(&KEY, Way::Up, &start_text());
        assert_eq!(
            reader.read(Note::Up { generation: 2, text: start.clone() }),
            [opened("start", &start), event(Event::Start { sid: sid(), t: T })]
        );
        // With no keys (no pairing) nothing opens; it is counted the same way.
        let mut unpaired = NoteReader::new(1, None);
        assert_eq!(unpaired.read(Note::Up { generation: 1, text: start }), [unread("unopened", 1)]);
    }

    #[test]
    fn link_and_video_notes_become_their_events() {
        let mut reader = reader();
        let number = 4;
        let link = |reader: &mut NoteReader, event: FromLink| reader.read(Note::Link { number, event });
        let session = || ("session", Value::from(number));
        assert_eq!(link(&mut reader, FromLink::Offer("v=0 offer".into())), [event(Event::Offer { number, sdp: "v=0 offer".into() })]);
        assert_eq!(
            link(&mut reader, FromLink::Ice("Checking".into())),
            [log("ice", vec![session(), ("state", "Checking".into())])]
        );
        // The fingerprints go to the session for the bond, and nothing of them to the log.
        let prints = Prints { pc: [1; 32], phone: [2; 32] };
        assert_eq!(link(&mut reader, FromLink::Prints(Some(prints))), [event(Event::Prints { number, prints: Some(prints) })]);
        assert_eq!(link(&mut reader, FromLink::Prints(None)), [event(Event::Prints { number, prints: None })]);
        assert_eq!(
            link(&mut reader, FromLink::Connected { profile: Profile::High }),
            [event(Event::Connected { number, profile: Profile::High })]
        );
        assert_eq!(
            link(&mut reader, FromLink::ChannelOpen("ctl".into())),
            [event(Event::ChannelOpen { number, label: "ctl".into() })]
        );
        assert_eq!(
            link(&mut reader, FromLink::Ctl(r#"{"y":"pause"}"#.into())),
            [event(Event::Phone { number, message: PhoneMessage::Pause })]
        );
        // A `ctl` text that isn't one of the page's messages is counted, not written down.
        assert_eq!(
            link(&mut reader, FromLink::Ctl("a secret-looking text".into())),
            [log("ctl_unread", vec![session(), ("count", 1.into())])]
        );
        assert_eq!(link(&mut reader, FromLink::KeyframeWanted), [event(Event::KeyframeWanted { number })]);
        assert_eq!(link(&mut reader, FromLink::Estimate(5_000_000)), [event(Event::Estimate { number, bps: 5_000_000 })]);
        assert_eq!(link(&mut reader, FromLink::OutOfRange), [log("out_of_range", vec![session()])]);
        assert_eq!(
            link(&mut reader, FromLink::InpAdded { g: 3, added: true }),
            [event(Event::InpAdded { number, g: 3, added: true })]
        );
        assert_eq!(
            link(&mut reader, FromLink::InpAdded { g: 4, added: false }),
            [event(Event::InpAdded { number, g: 4, added: false })]
        );
        // A channel the phone opened: a count, and nothing of its label.
        assert_eq!(link(&mut reader, FromLink::ChannelRefused(2)), [log("channel_refused", vec![session(), ("count", 2.into())])]);
        // The forwarded socket's news: the log, with no address and no port, and the session's word
        // for the tray.
        {
            assert_eq!(
                link(&mut reader, FromLink::Forward(Ok(()))),
                [log("forward", vec![session(), ("ok", true.into())]), event(Event::Forward { number, problem: None })]
            );
            assert_eq!(
                link(&mut reader, FromLink::Forward(Err(10048))),
                [
                    log("forward", vec![session(), ("ok", false.into())]),
                    log("port_taken", vec![session(), ("err", 10048.into())]),
                    event(Event::Forward { number, problem: Some(ForwardWhy::PortTaken) }),
                ]
            );
            assert_eq!(
                link(&mut reader, FromLink::Knock { n: 2 }),
                [log("knock", vec![session(), ("ok", true.into()), ("n", 2.into())])]
            );
            for (why, word) in [(ForwardEnd::Home, "home"), (ForwardEnd::End, "end")] {
                assert_eq!(
                    link(&mut reader, FromLink::ForwardClosed(why)),
                    [log("forward_closed", vec![session(), ("why", word.into())])]
                );
            }
            let counts = KnockCounts { right: 1, wrong: 2, early: 3, capped: 4, held: 5 };
            assert_eq!(
                link(&mut reader, FromLink::Knocks(counts)),
                [log(
                    "knocks",
                    vec![
                        session(),
                        ("right", 1.into()),
                        ("wrong", 2.into()),
                        ("early", 3.into()),
                        ("capped", 4.into()),
                        ("held", 5.into())
                    ]
                )]
            );
        }
        // The path goes to the session, which logs it and tells the page.
        for door in [Door::Home, Door::Forwarded] {
            assert_eq!(link(&mut reader, FromLink::Path(door)), [event(Event::Path { number, door })]);
        }
        assert_eq!(
            link(&mut reader, FromLink::Closed(CloseReason::Silent)),
            [event(Event::LinkClosed { number, reason: CloseReason::Silent })]
        );

        let video = |reader: &mut NoteReader, event: VideoEvent| reader.read(Note::Video { number, event });
        assert_eq!(
            video(&mut reader, VideoEvent::Ready { width: 1280, height: 720, hdr: false }),
            [log("video_ready", vec![session()]), event(Event::VideoReady { number, width: 1280, height: 720, hdr: false })]
        );
        assert_eq!(
            video(&mut reader, VideoEvent::NoEncoder("no encoder here".into())),
            [log("video_no_encoder", vec![session(), ("text", "no encoder here".into())]), event(Event::VideoNoEncoder { number })]
        );
        assert_eq!(
            video(&mut reader, VideoEvent::Failed("the encoder failed".into())),
            [log("video_failed", vec![session(), ("text", "the encoder failed".into())]), event(Event::VideoFailed { number })]
        );
        assert_eq!(
            video(&mut reader, VideoEvent::Showing(Showing::Secure)),
            [event(Event::Capture { number, showing: Showing::Secure })]
        );
        assert_eq!(
            video(&mut reader, VideoEvent::Bitrate { in_force: 4_250_000, refused: true }),
            [event(Event::Bitrate { number, in_force: 4_250_000, refused: true })]
        );
        // The capture's move, and its line: fixed words and numbers.
        #[cfg(feature = "dev")]
        {
            assert_eq!(
                video(&mut reader, VideoEvent::Moved { n: 4, result: Err(5), rebuilt: true }),
                [event(Event::CaptureMoved { number, n: 4, result: Err(5), rebuilt: true })]
            );
            assert_eq!(video(&mut reader, VideoEvent::Again), [event(Event::CaptureAgain { number })]);
        }
        assert_eq!(
            video(&mut reader, VideoEvent::Opened { desk: crate::desk::Desk::Lock, failed: None, ms: 61 }),
            [log("capture", vec![session(), ("desk", "lock".into()), ("opened", true.into()), ("ms", 61.into())])]
        );
        assert_eq!(
            video(&mut reader, VideoEvent::Opened { desk: crate::desk::Desk::Prompt, failed: Some("refused"), ms: 7 }),
            [log("capture", vec![session(), ("desk", "prompt".into()), ("opened", false.into()), ("ms", 7.into()), ("err", "refused".into())])]
        );
        let report = VideoReport { frames: 600, key_frames: 3, skipped: 2, bitrates_refused: 1, ..VideoReport::default() };
        assert_eq!(
            video(&mut reader, VideoEvent::Ended(report)),
            [
                log(
                    "video_ended",
                    vec![
                        session(),
                        ("frames", 600.into()),
                        ("key_frames", 3.into()),
                        ("skipped", 2.into()),
                        ("bitrates_refused", 1.into()),
                    ]
                ),
                Step::VideoEnded { number }
            ]
        );
    }

    /// What the input thread says: the self-check and its own ends go to the session; the counts
    /// go to be joined with `ctl_ended`; the owed list's late line goes to the log as it is.
    #[test]
    fn input_notes_become_their_events_and_lines() {
        let mut reader = reader();
        assert_eq!(
            reader.read(Note::Input(FromInput::SelfChecked { g: 3, result: Ok(None) })),
            [event(Event::SelfChecked { g: 3, result: Ok(None) })]
        );
        assert_eq!(
            reader.read(Note::Input(FromInput::SelfChecked { g: 3, result: Err(2) })),
            [event(Event::SelfChecked { g: 3, result: Err(2) })]
        );
        assert_eq!(
            reader.read(Note::Input(FromInput::Ended { g: 3, why: InputEnd::Protocol })),
            [event(Event::InputEnded { g: 3, why: InputEnd::Protocol })]
        );
        let counters = Counters { packets: 12, keys: 3, ..Counters::default() };
        assert_eq!(
            reader.read(Note::Input(FromInput::Counted { g: 3, counters: counters.clone(), queue: 2 })),
            [Step::Counted { g: 3, counters: counters.clone(), queue: 2 }]
        );
        assert_eq!(
            reader.read(Note::Input(FromInput::GivenUp(GivenUp { grant: 3, count: 2, stuck: 1 }))),
            [log("owed_given_up", vec![("grant", 3.into()), ("count", 2.into()), ("stuck", 1.into())])]
        );
        // The development build's counts once a second: the counts by cause, never the keys.
        #[cfg(feature = "dev")]
        {
            let steps = reader.read(Note::Input(FromInput::Now { g: 3, counters, queue: 2 }));
            let [Step::Log(line)] = steps.as_slice() else { panic!("{steps:?}") };
            assert_eq!(line.event, "input_now");
            assert!(line.fields.contains(&("grant", 3.into())) && line.fields.contains(&("packets", 12.into())));
            assert!(!line.fields.iter().any(|(name, _)| *name == "keys" || *name == "text_chars"));
        }
    }

    /// The owed list is tried again when it can be read: at the unlock, and when a permission
    /// prompt is gone.
    #[test]
    fn the_owed_list_is_tried_at_the_unlock_and_at_the_end_of_secure() {
        assert!(tries_owed(&Event::Locked(false)));
        assert!(tries_owed(&Event::Capture { number: 1, showing: Showing::Live }));
        for event in [
            Event::Locked(true),
            Event::Capture { number: 1, showing: Showing::Secure },
            Event::Capture { number: 1, showing: Showing::NoSignal },
            Event::Tick { totals: None },
        ] {
            assert!(!tries_owed(&event), "{event:?}");
        }
        // And when the input thread stands on another desktop, not before.
        #[cfg(feature = "dev")]
        {
            assert!(tries_owed(&Event::InputMoved { n: 1, result: Ok(()) }));
            for event in [Event::InputMoved { n: 1, result: Err(5) }, Event::Desktop(Desk::Normal)] {
                assert!(!tries_owed(&event), "{event:?}");
            }
        }
    }

    #[test]
    fn control_at_start_is_off_when_the_helper_was_started_elevated_or_couldnt_tell() {
        // A bond and the tick, as the development build starts.
        let made = Made { secret: Secret(KEY), up: bond::channel_name(&[1; 16]), down: bond::channel_name(&[2; 16]), made: T };
        let keep = MemoryKeep::bonded(made);
        let at_start = |read: Option<bool>| control_at_start(target::started(read), &keep);
        assert_eq!(at_start(Some(false)), (ControlSetup { elevated: false, bonded: true, allow: true }, None));
        assert_eq!(at_start(Some(true)), (ControlSetup { elevated: true, bonded: true, allow: true }, Some(line("elevated", vec![]))));
        assert_eq!(
            at_start(None),
            (ControlSetup { elevated: true, bonded: true, allow: true }, Some(line("elevation_unread", vec![])))
        );
    }

    /// How a helper's start is read for control, and how often it read its own token for it.
    fn started_counting(system: Option<AsSystem>, reach: Reach, read: Option<bool>) -> (Started, u32) {
        let reads = std::cell::Cell::new(0);
        let started = started_for(system, reach, || {
            reads.set(reads.get() + 1);
            read
        });
        (started, reads.get())
    }

    #[test]
    fn a_core_that_is_the_system_at_full_reach_does_not_switch_control_off_for_its_own_level() {
        let made = Made { secret: Secret(KEY), up: bond::channel_name(&[1; 16]), down: bond::channel_name(&[2; 16]), made: T };
        let keep = MemoryKeep::bonded(made);
        // The installed core runs as the system on purpose, and its own token would read elevated.
        // At full reach that is the design's level: its token is not read for it at all.
        for read in [Some(true), Some(false), None] {
            assert_eq!(started_counting(Some(AsSystem(())), Reach::Full, read), (Started::System, 0), "{read:?}");
        }
        assert!(!Started::System.control_off());
        // Control is not switched off for it, and no line says it was started as administrator.
        let (setup, said) = control_at_start(Started::System, &keep);
        assert_eq!((setup, said), (ControlSetup { elevated: false, bonded: true, allow: true }, None));
        // So the tray never shows "Started as administrator".
        assert!(!crate::control::Control::new(setup).view().elevated);
        // Only the core's start gives the mark, and only when its own account is the system.
        let mut host = MadeCore::new();
        assert_eq!(core_start(&mut host).expect("a start").system, AsSystem(()));
        let mut host = MadeCore::new();
        host.account = Some(OWNER_ID.into());
        assert!(core_start(&mut host).is_err());
    }

    #[test]
    fn under_normal_a_helper_started_as_administrator_still_has_control_off() {
        // The core that is the system, but at normal reach: stage 2's rule, its own token read.
        // The development build's core has no mark: stage 2's rule at either reach.
        for (system, reach) in [(Some(AsSystem(())), Reach::Normal), (None, Reach::Normal), (None, Reach::Full)] {
            assert_eq!(started_counting(system, reach, Some(true)), (Started::Elevated, 1), "{system:?} {reach:?}");
            assert_eq!(started_counting(system, reach, None), (Started::Unread, 1), "{system:?} {reach:?}");
            assert_eq!(started_counting(system, reach, Some(false)), (Started::Normally, 1), "{system:?} {reach:?}");
        }
        let keep = MemoryKeep::default();
        let (setup, said) = control_at_start(Started::Elevated, &keep);
        assert_eq!((setup, said), (ControlSetup { elevated: true, bonded: false, allow: false }, Some(line("elevated", vec![]))));
        assert!(crate::control::Control::new(setup).view().elevated);
        let (setup, said) = control_at_start(Started::Unread, &keep);
        assert_eq!((setup, said), (ControlSetup { elevated: true, bonded: false, allow: false }, Some(line("elevation_unread", vec![]))));
    }

    #[test]
    fn controls_messages_reach_the_session_only_from_a_build_that_speaks_control() {
        let number = 4;
        let texts = [
            (r#"{"y":"ctl_ask","a":3,"want":["ptr","key","txt"]}"#, PhoneMessage::CtlAsk { a: 3, want: Can::ALL }),
            (r#"{"y":"ctl_end"}"#, PhoneMessage::CtlEnd),
            (r#"{"y":"lock_pc"}"#, PhoneMessage::LockPc),
            (r#"{"y":"lock_open"}"#, PhoneMessage::LockOpen),
        ];
        // This build speaks control.
        assert!(crate::CONTROL);
        let mut reader = reader();
        assert!(reader.speaks_control);
        for (text, message) in texts.clone() {
            assert_eq!(reader.read(Note::Link { number, event: FromLink::Ctl(text.into()) }), [event(Event::Phone { number, message })]);
        }
        // A build that doesn't counts them as texts it can't read, as a stage 1 helper does.
        reader.speaks_control = false;
        for (count, (text, _)) in (1u64..).zip(texts) {
            assert_eq!(
                reader.read(Note::Link { number, event: FromLink::Ctl(text.into()) }),
                [log("ctl_unread", vec![("session", number.into()), ("count", count.into())])]
            );
        }
        // Stage 1's messages go on as before.
        assert_eq!(
            reader.read(Note::Link { number, event: FromLink::Ctl(r#"{"y":"pause"}"#.into()) }),
            [event(Event::Phone { number, message: PhoneMessage::Pause })]
        );
    }

    /// After `quit`, the way out reads the notes itself. The session it ended gets its
    /// `video_ended` line there, as every other session gets it from the reader.
    #[test]
    fn the_way_out_logs_the_video_end_and_the_link_close() {
        let number = 8;
        let report = VideoReport { frames: 900, key_frames: 2, skipped: 1, bitrates_refused: 0, ..VideoReport::default() };
        let ended = || Note::Video { number, event: VideoEvent::Ended(report.clone()) };
        let line = log(
            "video_ended",
            vec![
                ("session", number.into()),
                ("frames", 900.into()),
                ("key_frames", 2.into()),
                ("skipped", 1.into()),
                ("bitrates_refused", 0.into()),
            ],
        );
        assert_eq!(closing_steps(ended()), [line, Step::VideoEnded { number }]);
        // The same line as the reader's, the way every other session ends.
        assert_eq!(closing_steps(ended()), reader().read(ended()));
        // The link's close: its counters are logged by `link_closed`, as before.
        assert_eq!(
            closing_steps(Note::Link { number, event: FromLink::Closed(CloseReason::Asked) }),
            [event(Event::LinkClosed { number, reason: CloseReason::Asked })]
        );
        // The last grant's counts, so its `ctl_ended` goes with them.
        let counters = Counters { packets: 4, ..Counters::default() };
        assert_eq!(
            closing_steps(Note::Input(FromInput::Counted { g: 2, counters: counters.clone(), queue: 1 })),
            [Step::Counted { g: 2, counters, queue: 1 }]
        );
        // Everything else is let go on the way out, Windows' session end too.
        for note in [
            tray_note(UiEvent::EndSession),
            Note::Video { number, event: VideoEvent::Showing(Showing::Secure) },
            Note::Video { number, event: VideoEvent::Failed("the encoder failed".into()) },
            Note::Link { number, event: FromLink::KeyframeWanted },
            Note::Published { number, outcome: Ok(()) },
            Note::Heard { generation: 2, what: "lost" },
            Note::Input(FromInput::Ended { g: 2, why: InputEnd::Failed }),
        ] {
            let steps = closing_steps(note);
            assert!(steps.is_empty(), "{steps:?}");
        }
    }

    #[test]
    fn a_closed_links_counters_are_logged() {
        let counters = LinkCounters::default();
        counters.video_bytes.store(9_000_000, Relaxed);
        counters.frames.store(600, Relaxed);
        counters.datagrams_dropped.store(3, Relaxed);
        counters.ctl_dropped.store(1, Relaxed);
        counters.addresses.store(2, Relaxed);
        counters.datagrams_in.store(5_000, Relaxed);
        counters.datagrams_heard.store(4_990, Relaxed);
        counters.data_dropped.store(7, Relaxed);
        counters.channels_refused.store(2, Relaxed);
        // Stage 3, step 2, Part I: the packets the away cap dropped (reading 16).
        counters.capped.store(11, Relaxed);
        #[cfg(feature = "dev")]
        {
            counters.pace_us_total.store(1_200_000, Relaxed);
            counters.pace_us_max.store(9_500, Relaxed);
        }
        let fields = vec![
            ("session", Value::from(4)),
            ("frames", 600.into()),
            ("datagrams_dropped", 3.into()),
            ("ctl_dropped", 1.into()),
            ("addresses", 2.into()),
            ("datagrams_in", 5_000.into()),
            ("datagrams_heard", 4_990.into()),
            ("data_dropped", 7.into()),
            ("over_cap", 11.into()),
        ];
        // Development only: the mean time a picture took to leave, and the longest, in µs.
        #[cfg(feature = "dev")]
        let fields = [fields, vec![("pace_avg_us", 2_000.into()), ("pace_max_us", 9_500.into())]].concat();
        assert_eq!(counters_line(4, &counters), LogLine { event: "link_counters", fields });
        // A link that sent no picture has no mean: 0, not a division by zero.
        let fields = counters_line(5, &LinkCounters::default()).fields;
        assert!(fields.iter().skip(1).all(|(_, value)| *value == 0), "{fields:?}");
    }

    #[test]
    fn a_replaced_links_counters_wait_for_its_close() {
        let mut closing = Closing::default();
        let first: Arc<LinkCounters> = Arc::default();
        closing.add(1, Arc::clone(&first));
        closing.add(2, Arc::default());
        assert!(closing.take(3).is_none());
        // Its own counters, once.
        assert!(closing.take(1).is_some_and(|counters| Arc::ptr_eq(&counters, &first)));
        assert!(closing.take(1).is_none());
        // Four wait at most: with a fifth, the oldest (2) is let go.
        for number in 3..=6 {
            closing.add(number, Arc::default());
        }
        assert!(closing.take(2).is_none());
        for number in 3..=6 {
            assert!(closing.take(number).is_some(), "{number}");
        }
    }

    #[test]
    fn publish_and_tray_notes_become_their_events() {
        let mut reader = reader();
        let number = 2;
        let mut published = |outcome| reader.read(Note::Published { number, outcome });
        let failed = |failure| event(Event::Published { number, outcome: Err(failure) });
        assert_eq!(published(Ok(())), [event(Event::Published { number, outcome: Ok(()) })]);
        assert_eq!(published(Err(NtfyError::Status(500))), [failed(PublishFailure::Status(500))]);
        assert_eq!(published(Err(NtfyError::Limited(LimitKind::Daily))), [failed(PublishFailure::Limited(LimitKind::Daily))]);
        assert_eq!(published(Err(NtfyError::Cancelled)), [failed(PublishFailure::Network)]);
        assert_eq!(
            published(Err(NtfyError::Network("the server couldn't be reached".into()))),
            [
                log("publish_network", vec![("session", 2.into()), ("text", "the server couldn't be reached".into())]),
                failed(PublishFailure::Network)
            ]
        );

        let mut ui = |event| reader.read(tray_note(event));
        assert_eq!(ui(UiEvent::Menu(MenuChoice::StopWatching)), [event(Event::StopWatching)]);
        // Stop RigWake Screen puts the core to sleep: the face goes, the core stays. Part G: Allow
        // away from home is unticked first.
        assert_eq!(
            ui(UiEvent::Menu(MenuChoice::StopScreen)),
            [
                log("stop_screen", vec![("by", "menu".into())]),
                event(Event::Untick { by: away::By::Stop }),
                event(Event::AllowControl { on: false }),
                event(Event::StopWatching),
                Step::Sleep
            ]
        );
        // Windows' session end ends that face, and the core stays (step 3's security review, S1).
        assert_eq!(ui(UiEvent::EndSession), [Step::FaceClosed { by: "end" }]);
        assert_eq!(ui(UiEvent::Resumed), [Step::Reconnect]);
        // The window acts on this itself: nothing reaches the session.
        assert_eq!(tray::says(UiEvent::Menu(MenuChoice::OpenLogFolder)), None);
        // Windows' lock notices, each change once.
        assert_eq!(ui(UiEvent::Locked(true)), [event(Event::Locked(true))]);
        assert!(ui(UiEvent::Locked(true)).is_empty());
        assert_eq!(ui(UiEvent::Locked(false)), [event(Event::Locked(false))]);
    }

    /// The tray's Stop control is the same stop as the stop hotkey's, by the tray.
    #[test]
    fn the_trays_stop_control_takes_the_hotkeys_path() {
        let mut reader = reader();
        assert_eq!(reader.read(tray_note(UiEvent::Menu(MenuChoice::StopControl))), [event(Event::StopControl(StopBy::Tray))]);
    }

    /// The tray's Allow control: the untick is a stop at once, and the session's side raises the
    /// mark for it too; the tick only asks. Only the yes of the ask made for that question ticks
    /// (`parts::Asks`).
    #[test]
    fn the_trays_allow_control_unticks_at_once_and_only_asks_to_tick() {
        let mut reader = reader();
        let off = Event::AllowControl { on: false };
        assert_eq!(reader.read(tray_note(UiEvent::Menu(MenuChoice::AllowControl(false)))), [Step::Event(off.clone())]);
        assert!(raises_stop(&off));
        assert_eq!(reader.read(tray_note(UiEvent::Menu(MenuChoice::AllowControl(true)))), [Step::Ask(Question::Allow)]);
    }

    /// The face's `allow_ask` only asks: the question goes to the judge of the asks, and nothing
    /// else happens. It is no stop either, and asked again it only asks again.
    #[test]
    fn allow_ask_gives_nothing_by_itself() {
        let mut reader = reader();
        for _ in 0..2 {
            assert_eq!(reader.read(Note::Face(FromFace::AllowAsk)), [Step::Ask(Question::Allow)]);
        }
        assert!(!parts::raises_stop(&FromFace::AllowAsk));
    }

    /// Every item of the tray's menu only takes access away, or asks, whatever it shows; and no
    /// message of the face's, read by the core, ticks Allow control.
    #[test]
    fn the_menu_only_takes_access_away_at_all_times() {
        use MenuChoice::*;
        let mut every =
            vec![StopControl, StopWatching, AllowControl(true), AllowControl(false), AllowAway(true), AllowAway(false), OpenLogFolder, StopScreen];
        every.extend([EndLock(true), EndLock(false), TimerClear]);
        #[cfg(feature = "dev")]
        every.extend([Drop(5), Drop(25), PretendLocked(true), PretendLocked(false)]);
        // What each item says to the core. Open log folder is the face's own and says nothing.
        for choice in every.iter().copied() {
            let expected = match choice {
                StopControl => Some(FromFace::StopControl),
                StopWatching => Some(FromFace::StopWatching),
                AllowControl(false) => Some(FromFace::AllowOff),
                AllowControl(true) => Some(FromFace::AllowAsk),
                AllowAway(false) => Some(FromFace::AwayOff),
                AllowAway(true) => Some(FromFace::AwayAsk),
                EndLock(false) => Some(FromFace::EndLockAsk),
                EndLock(true) => Some(FromFace::EndLockOn),
                TimerClear => Some(FromFace::TimerClear),
                StopScreen => Some(FromFace::Sleep),
                OpenLogFolder => None,
                #[cfg(feature = "dev")]
                Drop(seconds) => Some(FromFace::DevDrop(seconds)),
                #[cfg(feature = "dev")]
                PretendLocked(on) => Some(FromFace::DevLocked(on)),
            };
            assert_eq!(tray::says(UiEvent::Menu(choice)), expected, "{choice:?}");
        }
        // Whatever the menu shows, with a grant or without, an item that can be chosen only takes
        // access away, or asks. The development build's items stand for the link's drop and
        // Windows' lock.
        let icons = [Icon::NotPaired, Icon::Idle, Icon::Watching, Icon::Paused, Icon::Error, Icon::Controlled];
        for icon in icons {
            for allow in [AllowItem::Absent, AllowItem::NoBond, AllowItem::Off, AllowItem::On] {
                for test_items in [None, Some(false), Some(true)] {
                    let view = TrayView { icon, status: "Ready".into() };
                    for item in tray::menu(&view, tray::watching(icon), allow, allow, allow, "", test_items) {
                        let Some(choice) = item.choice.filter(|_| item.enabled) else { continue };
                        match tray::says(UiEvent::Menu(choice)) {
                            None => assert!(matches!(choice, OpenLogFolder), "{choice:?}"),
                            Some(said) => {
                                #[cfg(feature = "dev")]
                                let stand_in = matches!(said, FromFace::DevDrop(_) | FromFace::DevLocked(_));
                                #[cfg(not(feature = "dev"))]
                                let stand_in = false;
                                let asks = matches!(said, FromFace::AllowAsk | FromFace::AwayAsk | FromFace::EndLockAsk);
                                // The tick of the lock at the end gives the phone nothing.
                                let locks = said == FromFace::EndLockOn;
                                assert!(parts::raises_stop(&said) || asks || locks || stand_in, "{icon:?} {allow:?} {choice:?}");
                            }
                        }
                    }
                }
            }
        }
        // No message of the face's, read by the core, ticks Allow control, or Allow away from home.
        let mut said = vec![
            FromFace::StopControl,
            FromFace::StopWatching,
            FromFace::AllowOff,
            FromFace::Sleep,
            FromFace::Close,
            FromFace::AllowAsk,
            FromFace::AwayAsk,
            FromFace::AwayOff,
            FromFace::EndLockAsk,
            FromFace::EndLockOn,
            FromFace::TimerClear,
            FromFace::Suspended(0),
        ];
        said.extend(icons.map(|icon| FromFace::Shown(icon, 1)));
        said.push(FromFace::Alive);
        for news in [SessionNews::Locked, SessionNews::Unlocked, SessionNews::Resumed, SessionNews::End, SessionNews::Away] {
            said.push(FromFace::Session(news));
        }
        #[cfg(feature = "dev")]
        said.extend([FromFace::DevDrop(5), FromFace::DevLocked(true), FromFace::DevLocked(false)]);
        let mut reader = reader();
        for said in said {
            let steps = reader.read(Note::Face(said));
            assert!(!steps.contains(&event(Event::AllowControl { on: true })), "{said:?}: {steps:?}");
            assert!(!steps.contains(&event(Event::Away { on: true })), "{said:?}: {steps:?}");
            // Nor does one untick the lock at the end.
            assert!(!steps.iter().any(|step| matches!(step, Step::Event(Event::EndLock { on: false, .. }))), "{said:?}: {steps:?}");
        }
    }

    /// Windows' session disconnected, taken over by Remote Desktop, left by it, or signed out:
    /// the session hears it as it is, and the lock is untouched.
    #[test]
    fn the_windows_session_going_away_reaches_the_session() {
        let mut reader = reader();
        assert_eq!(reader.read(tray_note(UiEvent::SessionAway)), [event(Event::SessionAway)]);
        assert_eq!(reader.read(tray_note(UiEvent::SessionAway)), [event(Event::SessionAway)]);
        assert_eq!(reader.read(tray_note(UiEvent::Locked(true))), [event(Event::Locked(true))]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn locks_come_from_windows_and_the_test_channel_together() {
        let mut reader = reader();
        let test = |reader: &mut NoteReader, text: &str| reader.read(Note::Test(text.into()));
        let lock_line = |on: bool| log("test", vec![("command", "lock".into()), ("on", on.into())]);
        // Windows locks the PC.
        assert_eq!(reader.read(tray_note(UiEvent::Locked(true))), [event(Event::Locked(true))]);
        // `lock on` changes nothing for the session, which already sees the PC locked; the
        // tray's tick follows.
        assert_eq!(test(&mut reader, "lock on"), [lock_line(true), Step::PretendTick(true)]);
        // Windows unlocks it, but the pretend lock holds.
        let steps = reader.read(tray_note(UiEvent::Locked(false)));
        assert!(steps.is_empty(), "{steps:?}");
        // `lock off`: now it is unlocked.
        assert_eq!(test(&mut reader, "lock off"), [lock_line(false), Step::PretendTick(false), event(Event::Locked(false))]);
        // The tray's item says what it sets the pretend lock to; the tick follows.
        let pretend = |reader: &mut NoteReader, on: bool| reader.read(tray_note(UiEvent::Menu(MenuChoice::PretendLocked(on))));
        assert_eq!(pretend(&mut reader, true), [Step::PretendTick(true), event(Event::Locked(true))]);
        assert_eq!(pretend(&mut reader, false), [Step::PretendTick(false), event(Event::Locked(false))]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_tray_and_the_reader_agree_on_the_pretend_lock() {
        let mut reader = reader();
        let click = |reader: &mut NoteReader, on: bool| reader.read(tray_note(UiEvent::Menu(MenuChoice::PretendLocked(on))));
        // `lock on` comes while the menu still shows the item unticked. The owner's click
        // there means "locked": so it stays, and the tick says so.
        reader.read(Note::Test("lock on".into()));
        assert_eq!(click(&mut reader, true), [Step::PretendTick(true)]);
        assert!(reader.locked());
        // Unticking unlocks, once; the same again changes nothing for the session.
        assert_eq!(click(&mut reader, false), [Step::PretendTick(false), event(Event::Locked(false))]);
        assert_eq!(click(&mut reader, false), [Step::PretendTick(false)]);
        assert!(!reader.locked());
    }

    #[cfg(feature = "dev")]
    #[test]
    fn test_and_drop_notes_become_their_steps() {
        let mut reader = reader();
        let test = |reader: &mut NoteReader, text: &str| reader.read(Note::Test(text.into()));
        let seconds = std::time::Duration::from_secs;
        assert_eq!(
            test(&mut reader, "drop 19"),
            [log("test", vec![("command", "drop".into()), ("seconds", 19.into())]), Step::DropLink(seconds(19))]
        );
        assert_eq!(test(&mut reader, "stop"), [log("test", vec![("command", "stop".into())]), event(Event::StopWatching)]);
        assert_eq!(test(&mut reader, "quit"), [log("test", vec![("command", "quit".into())]), event(Event::Quit)]);
        // A line that isn't a test command is counted, not written down.
        assert_eq!(test(&mut reader, "a secret-looking text"), [log("test_unread", vec![("count", 1.into())])]);
        assert_eq!(
            reader.read(Note::TestHeard("connected")),
            [log("test_listener", vec![("what", "connected".into())])]
        );
        // The tray's drop items.
        assert_eq!(reader.read(tray_note(UiEvent::Menu(MenuChoice::Drop(5)))), [Step::DropLink(seconds(5))]);
        assert_eq!(reader.read(tray_note(UiEvent::Menu(MenuChoice::Drop(25)))), [Step::DropLink(seconds(25))]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn test_commands_are_read() {
        for (line, command) in [
            ("drop 1", TestCommand::Drop(1)),
            ("drop 5", TestCommand::Drop(5)),
            ("drop 19", TestCommand::Drop(19)),
            ("drop 25", TestCommand::Drop(25)),
            ("drop 60", TestCommand::Drop(60)),
            ("lock on", TestCommand::Lock(true)),
            ("lock off", TestCommand::Lock(false)),
            ("stop", TestCommand::Stop),
            ("quit", TestCommand::Quit),
            ("secure on", TestCommand::Secure(true)),
            ("secure off", TestCommand::Secure(false)),
            ("chaos 0 0 0", TestCommand::Chaos(Some((0, 0, 0)))),
            ("chaos 10 20 30", TestCommand::Chaos(Some((10, 20, 30)))),
            ("chaos 50 50 50", TestCommand::Chaos(Some((50, 50, 50)))),
            ("chaos off", TestCommand::Chaos(None)),
            ("reach normal", TestCommand::Reach(crate::input::gate::Reach::Normal)),
            ("reach full", TestCommand::Reach(crate::input::gate::Reach::Full)),
            ("pause old", TestCommand::PauseOld(true)),
            ("pause new", TestCommand::PauseOld(false)),
            // A line may come with its end.
            ("quit\n", TestCommand::Quit),
            ("drop 5\r\n", TestCommand::Drop(5)),
            ("chaos 5 0 0\n", TestCommand::Chaos(Some((5, 0, 0)))),
        ] {
            assert_eq!(parse_test_command(line), Some(command), "{line:?}");
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn odd_test_commands_are_refused() {
        for line in [
            "",
            "drop",
            "drop 0",
            "drop 61",
            "drop 99999999999999999999999",
            "drop -5",
            "drop +5",
            "drop 5s",
            "drop five",
            "drop \"5\"",
            "drop  5",
            "drop 5 5",
            "Drop 5",
            // The proof's old form, a JSON message.
            r#"{"y":"drop","s":5}"#,
            "lock",
            "lock yes",
            "lock on off",
            "LOCK ON",
            "stop now",
            "quit!",
            "QUIT",
            "start",
            "secure",
            "secure yes",
            "SECURE ON",
            "secure on off",
            "chaos",
            "chaos on",
            "chaos 1 2",
            "chaos 1 2 3 4",
            "chaos 51 0 0",
            "chaos 0 51 0",
            "chaos 0 0 51",
            "chaos 256 0 0",
            "chaos -1 0 0",
            "chaos +1 0 0",
            "chaos 1  2 3",
            "chaos 1.5 0 0",
            "chaos off 0",
            "front",
            "front back",
        ] {
            assert_eq!(parse_test_command(line), None, "{line:?}");
        }
    }

    /// The stand-ins of build steps 2 and 4, each its whole line. Lines that only hold one are made
    /// at run time: the fence allows a test command's text only as a whole string of its own.
    #[cfg(feature = "dev")]
    #[test]
    fn the_stand_in_commands_are_read_whole() {
        let stand_ins = [
            ("allow on", TestCommand::Allow(true)),
            ("allow off", TestCommand::Allow(false)),
            ("control stop", TestCommand::ControlStop),
            ("hotkey taken", TestCommand::Hotkey { taken: true }),
            ("hotkey free", TestCommand::Hotkey { taken: false }),
            ("front normal", TestCommand::Front(Front::Normal)),
            ("front admin", TestCommand::Front(Front::Admin)),
            ("front none", TestCommand::Front(Front::Nothing)),
            ("bond reset", TestCommand::BondReset),
            ("bond matches", TestCommand::BondMatches),
            ("bond no", TestCommand::BondNo),
            ("face gone", TestCommand::FaceGone),
            ("face sleep", TestCommand::FaceSleep),
            ("wake now", TestCommand::Wake),
            ("face freeze", TestCommand::FaceFreeze),
            ("face flood", TestCommand::FaceFlood),
            ("face late", TestCommand::FaceLate),
            ("face close", TestCommand::FaceClose),
            ("ask yes", TestCommand::Ask(Button::Yes)),
            ("ask no", TestCommand::Ask(Button::No)),
            ("desktop prompt", TestCommand::Desktop(Desk::Prompt)),
            ("desktop lock", TestCommand::Desktop(Desk::Lock)),
            ("desktop signin", TestCommand::Desktop(Desk::Signin)),
            ("desktop normal", TestCommand::Desktop(Desk::Normal)),
            ("lock read on", TestCommand::LockRead(true)),
            ("lock read off", TestCommand::LockRead(false)),
            ("move fail input", TestCommand::Move(MoveTest::FailInput)),
            ("move fail capture", TestCommand::Move(MoveTest::FailCapture)),
            ("move ok", TestCommand::Move(MoveTest::Ok)),
            ("stopkey secure none", TestCommand::StopKeySecure(false)),
            ("stopkey secure ok", TestCommand::StopKeySecure(true)),
            ("stopkey heard", TestCommand::StopKeyHeard),
            ("away off", TestCommand::AwayOff),
            ("away ask", TestCommand::AwayAsk),
            ("ask day", TestCommand::Ask(Button::Day)),
            ("ask week", TestCommand::Ask(Button::Week)),
            ("ask open", TestCommand::Ask(Button::Open)),
            ("ask done", TestCommand::Ask(Button::Yes)),
            ("endlock ask", TestCommand::EndLockAsk),
            ("endlock on", TestCommand::EndLockOn),
            ("timer clear", TestCommand::TimerClear),
        ];
        // Stage 3, build step 2, Part E: the real code stands where `code ok` stood in for it.
        assert_eq!(parse_test_command(&["code", "ok"].join(" ")), None);
        assert_eq!(stand_ins.len(), STAND_INS.len());
        for (line, command) in stand_ins {
            assert_eq!(parse_test_command(line), Some(command), "{line:?}");
            // A line may come with its end.
            assert_eq!(parse_test_command(&format!("{line}\n")), Some(command), "{line:?}");
            assert_eq!(parse_test_command(&format!("{line}\r\n")), Some(command), "{line:?}");
            // Nothing else around it, and its own case only.
            for odd in [line.to_uppercase(), format!(" {line}"), format!("{line} "), format!("{line} now"), line.replace(' ', "  ")] {
                assert_eq!(parse_test_command(&odd), None, "{odd:?}");
            }
        }
        for line in ["allow", "allow yes", "allow  off", "control", "control start", "hotkey", "hotkey busy", "stop control"] {
            assert_eq!(parse_test_command(line), None, "{line:?}");
        }
        for line in ["bond", "bond yes", "bond match", "bond n", "matches", "reset"] {
            assert_eq!(parse_test_command(line), None, "{line:?}");
        }
        for line in ["ask", "ask maybe", "ask y", "yes", "ask allow"] {
            assert_eq!(parse_test_command(line), None, "{line:?}");
        }
        for line in ["lock read", "lock read yes", "read on", "lock  read", "lock unread"] {
            assert_eq!(parse_test_command(line), None, "{line:?}");
        }
        for line in ["stopkey", "stopkey secure", "stopkey secure yes", "stopkey normal none", "stopkey pressed", "heard"] {
            assert_eq!(parse_test_command(line), None, "{line:?}");
        }
        for line in ["away", "away yes", "away  on", "on", "away from home", "away direct"] {
            assert_eq!(parse_test_command(line), None, "{line:?}");
        }
        // Nothing unticks Lock the PC after away control but the ask's yes, so no command says off.
        for line in ["endlock", "endlock off", "endlock yes", "endlock  ask", "end lock on", "end_lock_ask"] {
            assert_eq!(parse_test_command(line), None, "{line:?}");
        }
        // No test command names a desktop the thread can't reach: only the watcher can.
        for line in ["desktop", "desktop unreachable", "desktop secure", "desktop sign-in", "desktop winlogon", "desktop Default"] {
            assert_eq!(parse_test_command(line), None, "{line:?}");
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_stand_ins_become_what_the_pc_would_say() {
        let mut reader = reader();
        let test = |reader: &mut NoteReader, text: &str| reader.read(Note::Test(text.into()));
        let said = |word: &'static str, more: Option<(&'static str, bool)>| {
            let mut fields = vec![("command", Value::from(word))];
            fields.extend(more.map(|(name, on)| (name, Value::from(on))));
            log("test", fields)
        };
        // As the tray's Allow control: the tick a pretend press at the face, which only asks.
        assert_eq!(test(&mut reader, "allow on"), [said("allow", Some(("on", true))), Step::Press(parts::Item::AllowAsk)]);
        assert_eq!(test(&mut reader, "allow off"), [said("allow", Some(("on", false))), event(Event::AllowControl { on: false })]);
        // As the stop hotkey.
        assert_eq!(test(&mut reader, "control stop"), [said("control", None), event(Event::StopControl(StopBy::Hotkey))]);
        // What Windows will answer at the next registration of the stop hotkey.
        assert_eq!(test(&mut reader, "hotkey taken"), [said("hotkey", Some(("taken", true))), Step::HotkeyTaken(true)]);
        assert_eq!(test(&mut reader, "hotkey free"), [said("hotkey", Some(("taken", false))), Step::HotkeyTaken(false)]);
        // The same on the secure desktop, and the owner's press there.
        for (text, given) in [("stopkey secure none", false), ("stopkey secure ok", true)] {
            let line = log("test", vec![("command", "stopkey".into()), ("what", "secure".into()), ("given", given.into())]);
            assert_eq!(test(&mut reader, text), [line, Step::StopKeySecure(given)]);
        }
        assert_eq!(test(&mut reader, "stopkey heard"), [log("test", vec![("command", "stopkey".into()), ("what", "heard".into())]), Step::StopKeyHeard]);
        // The bond's: a fresh pairing under the development code, and the code window's two buttons.
        let bond = |what: &'static str| log("test", vec![("command", "bond".into()), ("what", what.into())]);
        assert_eq!(test(&mut reader, "bond reset"), [bond("reset"), Step::BondReset]);
        // The code question's two buttons: pretend clicks at the ask, at the code question only.
        assert_eq!(test(&mut reader, "bond matches"), [bond("matches"), Step::Click { button: Button::Yes, code: true }]);
        assert_eq!(test(&mut reader, "bond no"), [bond("no"), Step::Click { button: Button::No, code: true }]);
        // The ask's two buttons, at whichever question is up.
        let ask = |what: &'static str| log("test", vec![("command", "ask".into()), ("what", what.into())]);
        assert_eq!(test(&mut reader, "ask yes"), [ask("yes"), Step::Click { button: Button::Yes, code: false }]);
        assert_eq!(test(&mut reader, "ask no"), [ask("no"), Step::Click { button: Button::No, code: false }]);
    }

    #[cfg(feature = "dev")]
    fn a_start(reader: &mut NoteReader) -> Vec<Step> {
        reader.read(Note::Up { generation: 2, text: sealed(&KEY, Way::Up, &start_text()) })
    }

    /// The face's test commands: its end, and a pretend press of Stop RigWake Screen that comes back
    /// over the pipe as the real click would.
    #[cfg(feature = "dev")]
    #[test]
    fn the_face_test_commands_become_their_steps() {
        let mut reader = reader();
        let test = |reader: &mut NoteReader, text: &str| reader.read(Note::Test(text.into()));
        let said = |word: &'static str, what: &'static str| log("test", vec![("command", word.into()), ("what", what.into())]);
        assert_eq!(test(&mut reader, "face gone"), [said("face", "gone"), Step::FaceGone]);
        assert_eq!(test(&mut reader, "face sleep"), [said("face", "sleep"), Step::Press(parts::Item::Sleep)]);
        // Step 2's Part B: the face misbehaving, each sent to the face to do.
        assert_eq!(test(&mut reader, "face freeze"), [said("face", "freeze"), Step::ToFace(ToFace::DevFreeze)]);
        assert_eq!(test(&mut reader, "face flood"), [said("face", "flood"), Step::ToFace(ToFace::DevFlood)]);
        assert_eq!(test(&mut reader, "face late"), [said("face", "late"), Step::ToFace(ToFace::DevLate)]);
        // Step 3's Part G: the face's window is asked to close, as something outside would ask it.
        assert_eq!(test(&mut reader, "face close"), [said("face", "close"), Step::ToFace(ToFace::DevClose)]);
        for line in ["face", "face frozen", "freeze", "flood", "late", "close"] {
            assert_eq!(parse_test_command(line), None, "{line:?}");
        }
        // The press's answer is the face's own `sleep`, as a click: Item says so.
        assert_eq!(parts::Item::Sleep.said(), FromFace::Sleep);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn sleep_ends_the_session_unticks_allow_control_and_the_core_stays() {
        let mut reader = reader();
        let steps = reader.read(Note::Face(FromFace::Sleep));
        // Allow control unticked, the session ended with its bye, the face closed: and no quit.
        // The log says what stopped it: the menu's item, the only way here.
        // Part G: Allow away from home is unticked first, by `stop`.
        let menu = log("stop_screen", vec![("by", "menu".into())]);
        let untick = event(Event::Untick { by: away::By::Stop });
        assert_eq!(steps, [menu, untick, event(Event::AllowControl { on: false }), event(Event::StopWatching), Step::Sleep]);
        assert!(!steps.contains(&event(Event::Quit)));
        // Each raises the stopped mark on the session's thread too, after the face's reader did.
        assert!(parts::raises_stop(&FromFace::Sleep));
        assert!(raises_stop(&Event::AllowControl { on: false }) && raises_stop(&Event::StopWatching));
        assert!(raises_stop(&Event::Untick { by: away::By::Stop }));
        // Asleep: no start from the phone is taken, and nothing of it is written.
        assert_eq!(a_start(&mut reader), []);
        // A second Stop RigWake Screen says it again; nothing more.
        assert_eq!(reader.read(Note::Face(FromFace::Sleep)), steps);
        // `quit` still ends the development core.
        let quit = reader.read(Note::Test("quit".into()));
        assert_eq!(quit, [log("test", vec![("command", "quit".into())]), event(Event::Quit)]);
    }

    /// Full access, build step 3, Part G (Stop 2): something outside asked the face's window to close
    /// (as "taskkill" without /F does). That face ends, and nothing else: no sleep, no untick, no
    /// session ended, no quit.
    #[cfg(feature = "dev")]
    #[test]
    fn a_close_from_outside_ends_that_face_and_the_core_stays_awake() {
        // The window says it in its own word, and the session thread ends that face.
        assert_eq!(tray::says(UiEvent::CloseAsked), Some(FromFace::Close));
        let mut reader = reader();
        assert_eq!(reader.read(Note::Face(FromFace::Close)), [Step::FaceClosed { by: "close" }]);
        // Awake: a start from the phone is taken as ever, so are the menu's other items.
        let body = sealed(&KEY, Way::Up, &start_text());
        assert_eq!(
            reader.read(Note::Up { generation: 2, text: body.clone() }),
            [opened("start", &body), event(Event::Start { sid: sid(), t: T })]
        );
        assert_eq!(reader.read(Note::Face(FromFace::StopWatching)), [event(Event::StopWatching)]);
        // Its line, which tells it from a face that died (`ended`) and from the menu's item.
        assert_eq!(face_closed_line(3, "close"), line("face", vec![("what", "closed".into()), ("face", 3.into()), ("by", "close".into())]));
        // The executor: the face goes with its icon (its pipe closes, and it has its time), the line,
        // and then the end counted as any face's, which suspends control and starts the next.
        let core = core_path().replace("\r\n", "\n");
        let does = "self.faces.close_now(face, now);\n        self.log.line(&face_closed_line(face, by));\n        self.face_counted(face, now);";
        assert_eq!(core.matches(does).count(), 1);
        assert_eq!(core.matches("Step::FaceClosed { by } => self.face_closed(by),").count(), 1);
    }

    /// Step 3's security review, S1: Windows' session-end message to the face's window is one any
    /// program of the owner's can send too. It ends that face only, as a close does, however often it
    /// comes: no quit, so the service counts no fall of the core and never keeps it down.
    #[cfg(feature = "dev")]
    #[test]
    fn a_session_end_the_face_hears_ends_that_face_only_and_the_core_stays_awake() {
        let end = tray::says(UiEvent::EndSession).expect("the core hears it");
        assert_eq!(end, FromFace::Session(SessionNews::End));
        let mut reader = reader();
        for _ in 0..parts::FACE_HOLD_ENDS {
            assert_eq!(reader.read(Note::Face(end)), [Step::FaceClosed { by: "end" }]);
            assert!(!reader.asleep);
        }
        // Its line, which tells it from a close.
        assert_eq!(face_closed_line(4, "end"), line("face", vec![("what", "closed".into()), ("face", 4.into()), ("by", "end".into())]));
        // Nothing a face can say ends the core.
        let icons = [Icon::NotPaired, Icon::Idle, Icon::Watching, Icon::Paused, Icon::Error, Icon::Controlled];
        let mut said = vec![FromFace::StopControl, FromFace::StopWatching, FromFace::AllowOff, FromFace::Sleep, FromFace::Close, FromFace::AllowAsk, FromFace::Alive];
        said.extend(icons.map(|icon| FromFace::Shown(icon, 1)));
        for news in [SessionNews::Locked, SessionNews::Unlocked, SessionNews::Resumed, SessionNews::End, SessionNews::Away] {
            said.push(FromFace::Session(news));
        }
        said.extend([FromFace::DevDrop(5), FromFace::DevLocked(true), FromFace::DevLocked(false)]);
        for watcher in [false, true] {
            for said in &said {
                let mut reader = if watcher { watched() } else { self::reader() };
                assert!(!reader.read(Note::Face(*said)).contains(&event(Event::Quit)), "{said:?}");
            }
        }
        // Awake: a start from the phone is taken as ever.
        let body = sealed(&KEY, Way::Up, &start_text());
        assert_eq!(
            reader.read(Note::Up { generation: 2, text: body.clone() }),
            [opened("start", &body), event(Event::Start { sid: sid(), t: T })]
        );
    }

    /// S1: at a real sign-out the core lives on, with the grant held for its face. What ends that
    /// grant is the core's own: the sign-in screen, and another account at the screen. Each raises
    /// the stopped mark as the session hears it (what the two do to the grant is control's own test,
    /// `after_a_session_end_the_grant_never_serves_the_next_person`). The service besides ends a core
    /// whose session left the screen.
    #[cfg(feature = "dev")]
    #[test]
    fn after_a_session_end_the_cores_own_reads_end_the_grant() {
        let zero = Instant::now();
        let (leaving, nobody) = (look(DeskName::Winlogon, Some(true)), look(DeskName::Winlogon, Some(false)));
        let signed_out = || {
            let mut reader = watched();
            reader.looked(look(DeskName::Default, None), Some(false), zero);
            assert_eq!(reader.read(Note::Face(FromFace::Session(SessionNews::End))), [Step::FaceClosed { by: "end" }]);
            reader
        };
        // Windows' own screen while it signs out reads as a prompt. Once nobody is signed in it is the
        // sign-in screen, at the latest a second later (`desk::WHO_EVERY`), with or without the first.
        let mut reader = signed_out();
        assert_eq!(reader.looked(leaving, Some(false), zero), [Event::Desktop(Desk::Prompt)]);
        assert_eq!(reader.looked(nobody, Some(false), zero), [Event::Desktop(Desk::Signin)]);
        assert_eq!(signed_out().looked(nobody, Some(false), zero), [Event::Desktop(Desk::Signin)]);
        assert!(raises_stop(&Event::Desktop(Desk::Signin)));
        // Should Windows never say that nobody is signed in: the next person's account is another's,
        // and that lock comes before their desktop does.
        for seen in [leaving, look(DeskName::Winlogon, None)] {
            let mut reader = signed_out();
            reader.looked(seen, Some(false), zero);
            assert_eq!(reader.other_at_screen(true), Some(Event::Locked(true)));
            assert_eq!(reader.looked(look(DeskName::Default, None), Some(false), zero), [Event::Desktop(Desk::Normal)]);
            assert!(reader.locked());
        }
        assert!(raises_stop(&Event::Locked(true)));
        // The executor asks who it is before it hands on the change of desktop.
        let core = core_path().replace("\r\n", "\n");
        assert!(core.contains("self.who_at_a_change(Instant::now());\n        let read = self.read_now();\n        let events = self.reader.looked("));
    }

    /// Part G: of all the window hears and of all a face can say, only the menu's Stop RigWake Screen
    /// puts the core to sleep.
    #[cfg(feature = "dev")]
    #[test]
    fn only_the_menus_item_puts_the_core_to_sleep() {
        use tray::MenuChoice::*;
        let mut heard: Vec<UiEvent> = [StopControl, StopWatching, AllowControl(true), AllowControl(false), StopScreen, OpenLogFolder, Drop(5), PretendLocked(true)]
            .into_iter()
            .map(UiEvent::Menu)
            .collect();
        heard.extend([UiEvent::Locked(true), UiEvent::Locked(false), UiEvent::Resumed, UiEvent::EndSession, UiEvent::SessionAway]);
        heard.extend([UiEvent::Shown(Icon::Controlled, 1), UiEvent::Alive, UiEvent::CloseAsked]);
        for what in heard {
            let Some(said) = tray::says(what) else { continue };
            let sleeps = what == UiEvent::Menu(StopScreen);
            assert_eq!(said == FromFace::Sleep, sleeps, "{what:?}");
            let mut reader = reader();
            let steps = reader.read(Note::Face(said));
            assert_eq!(steps.contains(&Step::Sleep), sleeps, "{what:?}: {steps:?}");
            assert_eq!(reader.asleep, sleeps, "{what:?}");
        }
        // Nor do six closes, which hold the faces (`parts::FaceLife`): the core stays awake.
        let mut reader = reader();
        for _ in 0..parts::FACE_HOLD_ENDS {
            assert_eq!(reader.read(Note::Face(FromFace::Close)), [Step::FaceClosed { by: "close" }]);
        }
        assert!(!reader.asleep);
    }

    /// Part G: the close raises its mark on the thread that reads the face, before the session hears.
    /// It is the close's own mark: the grant's stays, so control can come back at the new face's red
    /// icon. A face that misbehaves as it closes is stopped as any that does.
    #[cfg(feature = "dev")]
    #[test]
    fn a_close_still_raises_the_stopped_mark() {
        let close = lines_of(r#"{"y":"close"}"#, 1);
        let kill = KillSwitch::default();
        kill.publish(3);
        let (notes, inbox) = mpsc::channel();
        read_face(&close[..], 2, (&kill, &Says(Some(false))), &parts::PartQueue::new(FACE_QUEUE), &AtomicBool::new(false), &Default::default(), &notes);
        assert_eq!((kill.closed_face(), kill.stopped()), (2, 0));
        assert!(matches!(inbox.try_recv(), Ok(Note::FaceSaid { face: 2, said: FromFace::Close, .. })));
        assert!(matches!(inbox.try_recv(), Ok(Note::FaceEnded { face: 2 })));
        // Past the cap, or with a full queue: it is heard, and the untick of a misbehaving face too.
        let cap = parts::LINES_A_SECOND;
        let mut flood = lines_of(r#"{"y":"alive"}"#, cap);
        flood.extend(&close);
        let full = parts::PartQueue::new(1);
        let _held = full.take().expect("a place");
        for (bytes, queue) in [(flood, parts::PartQueue::new(FACE_QUEUE)), (close, full)] {
            let kill = KillSwitch::default();
            kill.publish(3);
            let (heard, _) = face_heard(&bytes, &queue, &kill);
            assert_eq!(heard, [(Some(FromFace::Close), 3), (Some(FromFace::AllowOff), 3), (None, 3)]);
            assert_eq!(kill.closed_face(), 2);
        }
        // Every end of a face tells the input thread that it is dealt with, after the suspend or the
        // end it gave control: from there a close's mark holds no later epoch.
        let core = core_path().replace("\r\n", "\n");
        assert!(core.contains("self.handle(Event::FaceGone { third: end.third });\n        self.face_over(face);"));
        assert!(core.contains("self.handle(Event::FaceGone { third: false });\n        if let Some(face) = face {\n            self.face_over(face);"));
        assert_eq!(core.matches("input.send(ToInput::FaceOver(face))").count(), 1);
        assert_eq!(core.matches("self.faces.life.ended(").count(), 1);
        assert_eq!(core.matches("self.faces.life.closed(").count(), 1);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn wake_undoes_sleep_and_leaves_allow_control_unticked() {
        let mut reader = reader();
        let test = |reader: &mut NoteReader, text: &str| reader.read(Note::Test(text.into()));
        let wake_line = || log("test", vec![("command", "wake".into())]);
        // Awake already, it still goes to the executor: there it lifts a hold on faces after six
        // ends in ten minutes, and with a face running it changes nothing (`parts::FaceLife`).
        assert_eq!(test(&mut reader, "wake now"), [wake_line(), Step::Wake]);
        reader.read(Note::Face(FromFace::Sleep));
        let steps = test(&mut reader, "wake now");
        assert_eq!(steps, [wake_line(), Step::Wake]);
        // It undoes the sleep and nothing else: Allow control stays unticked.
        assert!(!steps.iter().any(|step| matches!(step, Step::Event(Event::AllowControl { on: true }))));
        // Starts are taken again.
        let body = sealed(&KEY, Way::Up, &start_text());
        assert_eq!(
            reader.read(Note::Up { generation: 2, text: body.clone() }),
            [opened("start", &body), event(Event::Start { sid: sid(), t: T })]
        );
        // A second wake changes nothing here: starts are still taken.
        assert_eq!(test(&mut reader, "wake now"), [wake_line(), Step::Wake]);
        assert_eq!(
            reader.read(Note::Up { generation: 2, text: body.clone() }),
            [opened("start", &body), event(Event::Start { sid: sid(), t: T })]
        );
    }

    /// In the split build an `allow_ask` from the face, read off its pipe, only asks: no note the
    /// session thread reads ticks Allow control. Only the core's judge of the ask's pipe does
    /// (`parts::Asks`), at the ask's `yes`.
    #[cfg(feature = "dev")]
    #[test]
    fn an_allow_ask_over_the_pipe_gives_no_tick_in_the_split_build() {
        let mut face = parts::Reader::<FromFace>::new();
        let said = face.read(r#"{"y":"allow_ask"}"#).expect("a face's message");
        let mut reader = reader();
        let steps = reader.read(Note::Face(said));
        assert_eq!(steps, [Step::Ask(Question::Allow)]);
        // No message of the face's ticks it either.
        for said in [FromFace::AllowAsk, FromFace::Shown(Icon::Controlled, 1), FromFace::Session(SessionNews::Unlocked), FromFace::Alive] {
            let steps = reader.read(Note::Face(said));
            assert!(!steps.contains(&event(Event::AllowControl { on: true })), "{said:?}: {steps:?}");
        }
        // Nor the core's own `allow on`: it is a pretend press of the unticked item.
        let steps = reader.read(Note::Test("allow on".into()));
        assert!(!steps.contains(&event(Event::AllowControl { on: true })), "{steps:?}");
    }

    /// What `out` hands the session.
    #[cfg(feature = "dev")]
    fn ask_events(out: &[parts::AskOut]) -> Vec<Event> {
        out.iter()
            .filter_map(|said| match said {
                parts::AskOut::Event(event) => Some(event.clone()),
                _ => None,
            })
            .collect()
    }

    /// The ask started by `out`, and its question.
    #[cfg(feature = "dev")]
    fn ask_started(out: &[parts::AskOut]) -> Option<(u64, Question)> {
        out.iter().find_map(|said| match said {
            parts::AskOut::Start { ask, question } => Some((*ask, *question)),
            _ => None,
        })
    }

    #[cfg(feature = "dev")]
    const AT_THE_PC: parts::Facts = parts::Facts { granting: false, allow: false, away: false, bonded: true, desktop: true, end_lock: true };

    /// `allow on` is the click on the unticked item: the face's press, an `allow_ask`, the question to
    /// an ask, and only its `yes`, a pretend click the ask answers after its dead second, ticks.
    #[cfg(feature = "dev")]
    #[test]
    fn allow_on_ticks_only_after_ask_yes() {
        use parts::{AskDoes, AskOut, AskSide, Asks};
        let mut reader = reader();
        let test = |reader: &mut NoteReader, text: &str| reader.read(Note::Test(text.into()));
        let allow_line = log("test", vec![("command", "allow".into()), ("on", true.into())]);
        assert_eq!(test(&mut reader, "allow on"), [allow_line, Step::Press(parts::Item::AllowAsk)]);
        // The face answers the press as its click, which only asks.
        assert_eq!(parts::Item::AllowAsk.said(), FromFace::AllowAsk);
        assert_eq!(reader.read(Note::Face(FromFace::AllowAsk)), [Step::Ask(Question::Allow)]);
        // The core puts the question to an ask of its own, which says it is up.
        let t0 = Instant::now();
        let mut asks = Asks::default();
        let (ask, question) = ask_started(&asks.allow(t0, AT_THE_PC)).expect("put");
        let mut side = AskSide::default();
        assert_eq!(side.heard(ToAsk::Ask(question), t0), AskDoes::Say(parts::STAND_IN_SHOWN));
        assert!(ask_events(&asks.said(ask, parts::STAND_IN_SHOWN, t0, AT_THE_PC)).is_empty());
        // `ask yes`: a pretend click, sent to that ask.
        let click = test(&mut reader, "ask yes");
        assert_eq!(click, [log("test", vec![("command", "ask".into()), ("what", "yes".into())]), Step::Click { button: Button::Yes, code: false }]);
        let sent = asks.click(Button::Yes, false);
        assert_eq!(sent, [AskOut::Send { ask, said: ToAsk::DevClick(Button::Yes) }]);
        // In the first second the ask takes it as nothing, and nothing ticks.
        assert_eq!(side.heard(ToAsk::DevClick(Button::Yes), t0 + Duration::from_millis(500)), AskDoes::Nothing);
        // After it the click comes back over the pipe as a real one would, and ticks Allow control.
        let later = t0 + Duration::from_millis(1_500);
        let AskDoes::Last(yes) = side.heard(ToAsk::DevClick(Button::Yes), later) else { panic!("the click is the answer") };
        assert_eq!(ask_events(&asks.said(ask, yes, later, AT_THE_PC)), [Event::AllowControl { on: true }]);
        // `ask no` ticks nothing.
        let at = t0 + Duration::from_secs(20);
        let (ask, question) = ask_started(&asks.allow(at, AT_THE_PC)).expect("put");
        let mut side = AskSide::default();
        side.heard(ToAsk::Ask(question), at);
        asks.said(ask, parts::STAND_IN_SHOWN,at, AT_THE_PC);
        assert_eq!(asks.click(Button::No, false), [AskOut::Send { ask, said: ToAsk::DevClick(Button::No) }]);
        let later = at + Duration::from_secs(2);
        let AskDoes::Last(no) = side.heard(ToAsk::DevClick(Button::No), later) else { panic!("the click is the answer") };
        assert!(ask_events(&asks.said(ask, no, later, AT_THE_PC)).is_empty());
    }

    /// `bond matches` and `bond no` are `ask yes` and `ask no` at the code question, and at no other.
    #[cfg(feature = "dev")]
    #[test]
    fn bond_matches_and_bond_no_still_answer_the_code_question() {
        use parts::{AskDoes, AskOut, AskSide, Asks};
        let mut reader = reader();
        let test = |reader: &mut NoteReader, text: &str| reader.read(Note::Test(text.into()));
        let bond = |what: &'static str| log("test", vec![("command", "bond".into()), ("what", what.into())]);
        assert_eq!(test(&mut reader, "bond matches"), [bond("matches"), Step::Click { button: Button::Yes, code: true }]);
        assert_eq!(test(&mut reader, "bond no"), [bond("no"), Step::Click { button: Button::No, code: true }]);
        let t0 = Instant::now();
        let sends = |out: &[AskOut]| out.iter().any(|said| matches!(said, AskOut::Send { .. }));
        // At the Allow control question they do nothing.
        let mut asks = Asks::default();
        let (ask, _) = ask_started(&asks.allow(t0, AT_THE_PC)).expect("put");
        asks.said(ask, parts::STAND_IN_SHOWN, t0, AT_THE_PC);
        assert!(!sends(&asks.click(Button::Yes, true)) && !sends(&asks.click(Button::No, true)));
        asks.said(ask, FromAsk::No, t0 + Duration::from_secs(2), AT_THE_PC);
        // The bond's window 3: the ask has the digits, says it is up, and the bond hears it as shown,
        // hidden by having no window.
        let code = Digits::of(a_code(482_913));
        let at = t0 + Duration::from_secs(3);
        let (ask, question) = ask_started(&asks.code(3, code, false, at, AT_THE_PC)).expect("put");
        assert_eq!(question, Question::Code { digits: code, again: false });
        let mut side = AskSide::default();
        let AskDoes::Say(shown) = side.heard(ToAsk::Ask(question), at) else { panic!("it is up") };
        assert_eq!(ask_events(&asks.said(ask, shown, at, AT_THE_PC)), [Event::CodeShown { window: 3, hidden: Some(Hidden::NoWindow) }]);
        // `bond matches`: Matches is greyed for the bond's 2 s, then the click answers the window.
        assert_eq!(asks.click(Button::Yes, true), [AskOut::Send { ask, said: ToAsk::DevClick(Button::Yes) }]);
        assert_eq!(side.heard(ToAsk::DevClick(Button::Yes), at + Duration::from_secs(1)), AskDoes::Nothing);
        let later = at + bond::MATCHES_GREY;
        let AskDoes::Last(yes) = side.heard(ToAsk::DevClick(Button::Yes), later) else { panic!("the click is the answer") };
        assert_eq!(ask_events(&asks.said(ask, yes, later, AT_THE_PC)), [Event::CodeAnswer { window: 3, answer: CodeAnswer::Matches }]);
        // `bond no` at window 4, a second one: Doesn't match at once.
        let at = t0 + Duration::from_secs(10);
        let (ask, question) = ask_started(&asks.code(4, code, true, at, AT_THE_PC)).expect("put");
        let mut side = AskSide::default();
        side.heard(ToAsk::Ask(question), at);
        asks.said(ask, parts::STAND_IN_SHOWN,at, AT_THE_PC);
        assert_eq!(asks.click(Button::No, true), [AskOut::Send { ask, said: ToAsk::DevClick(Button::No) }]);
        let AskDoes::Last(no) = side.heard(ToAsk::DevClick(Button::No), at) else { panic!("the click is the answer") };
        assert_eq!(ask_events(&asks.said(ask, no, at, AT_THE_PC)), [Event::CodeAnswer { window: 4, answer: CodeAnswer::Mismatch }]);
    }

    /// The core's reader of an ask's pipe: each good line is passed on for the core to judge, and a
    /// bad line ends the pipe, so nothing after it is read and the ask counts as ended.
    #[cfg(feature = "dev")]
    #[test]
    fn an_asks_bad_line_ends_its_pipe_and_gives_no_yes() {
        let heard = |bytes: &[u8]| ask_heard(bytes, &parts::PartQueue::new(ASK_QUEUE), &AtomicBool::new(false)).0;
        assert_eq!(heard(b"{\"y\":\"shown\",\"hidden\":\"none\",\"high\":false}\n{\"y\":\"yes\"}\n"), [(4, Some(parts::STAND_IN_SHOWN)), (4, Some(FromAsk::Yes)), (4, None)]);
        let long = format!("{{\"y\":\"yes\",\"x\":\"{}\"}}\n{{\"y\":\"yes\"}}\n", "a".repeat(parts::MOST));
        for bad in [
            &b"{\"y\":\"shown\",\"hidden\":\"none\",\"high\":false}\n{\"y\":\"stop_control\"}\n{\"y\":\"yes\"}\n"[..],
            b"{\"y\":\"shown\",\"hidden\":\"none\",\"high\":false}\nyes\n{\"y\":\"yes\"}\n",
            b"{\"y\":\"shown\",\"hidden\":\"none\",\"high\":false}\n{\"y\":\"yes\",\"g\":1}\n{\"y\":\"yes\"}\n",
            b"{\"y\":\"shown\",\"hidden\":\"none\",\"high\":false}\n\xff\n{\"y\":\"yes\"}\n",
            b"{\"y\":\"shown\",\"hidden\":\"none\",\"high\":false}\n{\"y\":\"ye",
            long.as_bytes(),
        ] {
            let notes = heard(bad);
            assert!(!notes.contains(&(4, Some(FromAsk::Yes))), "{notes:?}");
            assert_eq!(notes.last(), Some(&(4, None)), "{notes:?}");
        }
    }

    /// What ask 4's reader handed on for `bytes`, in order (None for its end), and the places its
    /// messages still hold in `queue`, as the session thread had not taken them yet.
    #[cfg(feature = "dev")]
    fn ask_heard(bytes: &[u8], queue: &parts::PartQueue, over: &AtomicBool) -> (Vec<(u64, Option<FromAsk>)>, Vec<parts::Place>) {
        let (notes, inbox) = mpsc::channel();
        read_ask(bytes, 4, queue, over, &notes);
        drop(notes);
        let mut places = Vec::new();
        let heard = inbox
            .iter()
            .map(|note| match note {
                Note::AskSaid { ask, said, place } => {
                    places.push(place);
                    (ask, Some(said))
                }
                Note::AskEnded { ask } => (ask, None),
                _ => panic!("only the ask's notes"),
            })
            .collect();
        (heard, places)
    }

    /// What face 2's reader handed on for `bytes`, in order (None for its end), each with the
    /// stopped mark once the reader is done, and whether it kept an `alive`.
    #[cfg(feature = "dev")]
    fn face_heard(bytes: &[u8], queue: &parts::PartQueue, kill: &KillSwitch) -> (Vec<(Option<FromFace>, u64)>, bool) {
        let (notes, inbox) = mpsc::channel();
        let alive = std::sync::Mutex::new(None);
        read_face(bytes, 2, (kill, &Says(Some(false))), queue, &AtomicBool::new(false), &alive, &notes);
        drop(notes);
        let heard = inbox
            .iter()
            .map(|note| match note {
                Note::FaceSaid { face: 2, said, .. } => (Some(said), kill.stopped()),
                Note::FaceEnded { face: 2 } => (None, kill.stopped()),
                _ => panic!("only face 2's notes"),
            })
            .collect();
        (heard, alive.into_inner().unwrap().is_some())
    }

    /// `count` lines of `line`, each with its end.
    #[cfg(feature = "dev")]
    fn lines_of(line: &str, count: usize) -> Vec<u8> {
        format!("{line}\n").repeat(count).into_bytes()
    }

    /// Step 2's Part B, 2.1: the core reads at most 20 lines a second from a part. One more ends its
    /// pipe as a bad line does: it is not read, nothing after it is, and the part has ended.
    #[cfg(feature = "dev")]
    #[test]
    fn more_than_the_cap_of_lines_a_second_ends_the_pipe_as_a_bad_line_does() {
        let cap = parts::LINES_A_SECOND;
        // An ask: twenty lines are read, the next is not. (Its queue here is long enough for all.)
        let queue = parts::PartQueue::new(10 * cap);
        let over = AtomicBool::new(false);
        let mut bytes = lines_of(r#"{"y":"shown","hidden":"none","high":false}"#, cap);
        bytes.extend(lines_of(r#"{"y":"yes"}"#, 2));
        let (notes, inbox) = mpsc::channel();
        read_ask(&bytes[..], 4, &queue, &over, &notes);
        drop(notes);
        let heard: Vec<_> = inbox
            .iter()
            .map(|note| match note {
                Note::AskSaid { said, .. } => Some(said),
                Note::AskEnded { .. } => None,
                _ => panic!("only the ask's notes"),
            })
            .collect();
        assert_eq!(heard.len(), cap + 1);
        assert!(heard[..cap].iter().all(|said| *said == Some(parts::STAND_IN_SHOWN)), "{heard:?}");
        assert_eq!(heard[cap], None);
        // A face: its signs of life count too, so a flood of them ends its pipe. The face
        // misbehaved, so the mark goes up and Allow control is unticked, with no place (step 2's
        // security review, finding 3).
        let kill = KillSwitch::default();
        kill.publish(2);
        let (heard, alive) = face_heard(&lines_of(r#"{"y":"alive"}"#, 2 * cap), &parts::PartQueue::new(FACE_QUEUE), &kill);
        assert_eq!(heard, [(Some(FromFace::AllowOff), 2), (None, 2)]);
        assert!(alive);
        // A stop past the cap is still read and handed on, then the untick; nothing after it.
        let kill = KillSwitch::default();
        kill.publish(3);
        let mut bytes = lines_of(r#"{"y":"alive"}"#, cap);
        bytes.extend(lines_of(r#"{"y":"stop_control"}"#, 1));
        bytes.extend(lines_of(r#"{"y":"allow_ask"}"#, 1));
        let (heard, _) = face_heard(&bytes, &parts::PartQueue::new(FACE_QUEUE), &kill);
        assert_eq!(heard, [(Some(FromFace::StopControl), 3), (Some(FromFace::AllowOff), 3), (None, 3)]);
        // Anything else past the cap is not handed on, as 2.1 says.
        let kill = KillSwitch::default();
        kill.publish(3);
        let mut bytes = lines_of(r#"{"y":"alive"}"#, cap);
        bytes.extend(lines_of(r#"{"y":"allow_ask"}"#, 1));
        let (heard, _) = face_heard(&bytes, &parts::PartQueue::new(FACE_QUEUE), &kill);
        assert_eq!(heard, [(Some(FromFace::AllowOff), 3), (None, 3)]);
        // Inside the cap the stop is read as ever, its mark raised before it is handed on.
        let kill = KillSwitch::default();
        kill.publish(3);
        let mut bytes = lines_of(r#"{"y":"alive"}"#, cap - 1);
        bytes.extend(lines_of(r#"{"y":"stop_control"}"#, 1));
        let (heard, _) = face_heard(&bytes, &parts::PartQueue::new(FACE_QUEUE), &kill);
        assert_eq!(heard, [(Some(FromFace::StopControl), 3), (None, 3)]);
        // A line the pipe refuses (over 1 KB) is a bad line: the same untick.
        let kill = KillSwitch::default();
        kill.publish(4);
        let mut bytes = lines_of(&"x".repeat(2 * parts::MOST), 1);
        bytes.extend(lines_of(r#"{"y":"allow_ask"}"#, 1));
        let (heard, _) = face_heard(&bytes, &parts::PartQueue::new(FACE_QUEUE), &kill);
        assert_eq!(heard, [(Some(FromFace::AllowOff), 4), (None, 4)]);
        // A face whose pipe just ends unticks nothing.
        let kill = KillSwitch::default();
        kill.publish(4);
        let (heard, _) = face_heard(&lines_of(r#"{"y":"allow_ask"}"#, 1), &parts::PartQueue::new(FACE_QUEUE), &kill);
        assert_eq!(heard, [(Some(FromFace::AllowAsk), 0), (None, 0)]);
    }

    /// Step 2's Part B, 2.1: the messages a part said wait for the session thread in a queue of a
    /// fixed size: today's 64 for a face and 8 for an ask. A part whose queue is full has ended. A
    /// stop still raises the stopped mark first.
    #[cfg(feature = "dev")]
    #[test]
    fn the_queue_from_a_part_is_fixed_and_a_full_one_ends_the_part() {
        assert_eq!((FACE_QUEUE, ASK_QUEUE), (64, 8));
        // An ask whose messages the session thread has not taken: eight wait, the ninth ends it.
        let queue = parts::PartQueue::new(ASK_QUEUE);
        let over = AtomicBool::new(false);
        let (heard, places) = ask_heard(&lines_of(r#"{"y":"shown","hidden":"none","high":false}"#, ASK_QUEUE + 1), &queue, &over);
        assert_eq!(heard.len(), ASK_QUEUE + 1);
        assert_eq!(heard.last(), Some(&(4, None)));
        assert_eq!((places.len(), queue.held()), (ASK_QUEUE, ASK_QUEUE));
        // As the session thread takes them, their places come back.
        drop(places);
        assert_eq!(queue.held(), 0);
        let (heard, _places) = ask_heard(&lines_of(r#"{"y":"yes"}"#, 1), &queue, &over);
        assert_eq!(heard, [(4, Some(FromAsk::Yes)), (4, None)]);
        // A face whose queue is full: its next message ends it. A stop is still handed on, with no
        // place, then Allow control's untick (step 2's security review, finding 3).
        let queue = parts::PartQueue::new(FACE_QUEUE);
        let held: Vec<_> = (0..FACE_QUEUE).map(|_| queue.take().expect("a place")).collect();
        let kill = KillSwitch::default();
        kill.publish(5);
        let (heard, _) = face_heard(&lines_of(r#"{"y":"stop_watching"}"#, 2), &queue, &kill);
        assert_eq!(heard, [(Some(FromFace::StopWatching), 5), (Some(FromFace::AllowOff), 5), (None, 5)]);
        assert_eq!(queue.held(), FACE_QUEUE);
        // Its signs of life take no place.
        let (heard, alive) = face_heard(&lines_of(r#"{"y":"alive"}"#, 3), &queue, &KillSwitch::default());
        assert_eq!((heard, alive), (vec![(None, 0)], true));
        drop(held);
        let (heard, _) = face_heard(&lines_of(r#"{"y":"allow_ask"}"#, 1), &queue, &KillSwitch::default());
        assert_eq!(heard, [(Some(FromFace::AllowAsk), 0), (None, 0)]);
    }

    /// Step 2's Part B, 2.4: only the answer to the newest view gives control; one to an older view
    /// never reaches the session.
    #[cfg(feature = "dev")]
    #[test]
    fn an_old_shown_gives_no_control() {
        let t0 = Instant::now();
        let mut life = parts::FaceLife::new(t0);
        let face = life.start_due(t0).expect("a face");
        let old = life.view();
        let newest = life.view();
        let mut reader = reader();
        // What the executor hands the session for each: the old answer, red as it is, gives nothing.
        let mut heard = |said: FromFace| match life.heard(face, said, t0) {
            parts::FaceHeard::Take(said) => reader.read(Note::Face(said)),
            parts::FaceHeard::Old | parts::FaceHeard::Drop => Vec::new(),
        };
        assert_eq!(heard(FromFace::Shown(Icon::Controlled, old)), []);
        assert_eq!(heard(FromFace::Shown(Icon::Controlled, newest)), [event(Event::FaceShown { red: true })]);
        // And control waits for a red icon from the newest view only.
        assert_eq!(heard(FromFace::Shown(Icon::Watching, newest)), [event(Event::FaceShown { red: false })]);
        assert_eq!(life.heard(face, FromFace::Shown(Icon::Controlled, old), t0), parts::FaceHeard::Old);
    }

    /// Step 2's Part B, 2.9: once the core ends a part, both its threads end, also when its pipes
    /// are still held open (as a program it started would hold them): the writer at once, the reader
    /// at its next line, which it does not read. The part's process is ended by the core
    /// (`start::end_part`); here the test holds the part's ends.
    #[cfg(feature = "dev")]
    #[test]
    fn a_parts_two_threads_end_when_the_part_is_ended() {
        use std::io::{BufRead as _, BufReader, Write as _};
        let joined = |threads: [JoinHandle<()>; 2]| {
            let until = Instant::now() + Duration::from_secs(5);
            while threads.iter().any(|thread| !thread.is_finished()) && Instant::now() < until {
                thread::sleep(Duration::from_millis(5));
            }
            threads.iter().all(JoinHandle::is_finished)
        };
        // A face that still holds both its pipes.
        let (core, part) = crate::pipe::pair().expect("two pipes");
        let (notes, inbox) = mpsc::channel();
        let kill = KillSwitch::default();
        let unlocked: Arc<dyn LockRead> = Arc::new(Says(Some(false)));
        let (threads, alive) = face_threads(2, core, &kill, &unlocked, &notes).expect("its threads");
        let PartThreads { lines, over, threads } = threads;
        let crate::pipe::PartEnds { reads, mut writes } = part;
        let mut reads = BufReader::new(reads);
        // It works: a line each way.
        lines.send(parts::line(&ToFace::Alive)).expect("queued");
        let mut got = String::new();
        reads.read_line(&mut got).expect("a line");
        assert_eq!(got, "{\"y\":\"alive\"}\n");
        writeln!(writes, "{}", parts::line(&FromFace::AllowAsk)).expect("written");
        let said = inbox.recv_timeout(Duration::from_secs(5)).expect("a note");
        assert!(matches!(said, Note::FaceSaid { face: 2, said: FromFace::AllowAsk, .. }));
        // The core ends it: the mark is set and its queue goes.
        over.store(true, Ordering::Release);
        drop(lines);
        // A line the part says after its end is not read, and its reader ends there.
        writeln!(writes, "{}", parts::line(&FromFace::AllowAsk)).expect("written");
        assert!(joined(threads), "both threads end");
        let rest: Vec<Note> = inbox.try_iter().collect();
        assert!(rest.iter().all(|note| matches!(note, Note::FaceEnded { face: 2 })), "nothing more is handed on");
        assert!(!rest.is_empty());
        // The writer closed the face's input: the part sees its end.
        let mut tail = String::new();
        assert_eq!(reads.read_line(&mut tail).expect("the end"), 0);
        drop(alive);
        // A part that is gone (its process ended, so its ends closed) ends both threads too, with
        // no mark set and the queue still there.
        let (core, part) = crate::pipe::pair().expect("two pipes");
        let (threads, _alive) = face_threads(3, core, &kill, &unlocked, &notes).expect("its threads");
        let PartThreads { lines, threads, .. } = threads;
        drop(part);
        // The writer finds the input gone at its next line.
        let _ = lines.send(parts::line(&ToFace::Alive));
        assert!(joined(threads), "both threads end");
    }

    /// In the split build the face's report of what it shows reaches control.
    #[cfg(feature = "dev")]
    #[test]
    fn the_faces_shown_reaches_control_in_the_split_build() {
        let mut reader = reader();
        assert_eq!(reader.read(Note::Face(FromFace::Shown(Icon::Controlled, 3))), [event(Event::FaceShown { red: true })]);
        assert_eq!(reader.read(Note::Face(FromFace::Shown(Icon::Watching, 4))), [event(Event::FaceShown { red: false })]);
        // A sign of life is nothing for the session.
        assert_eq!(reader.read(Note::Face(FromFace::Alive)), []);
    }

    /// The text of `app.rs` before its tests: the core path, the same in both builds that have a
    /// core.
    fn core_path() -> &'static str {
        let text = include_str!("app.rs");
        &text[..text.find("\nmod tests {").expect("the tests' module")]
    }

    /// The item `marker` begins in `text` is behind `#[cfg(feature = "dev")]`, among the attribute
    /// and doc lines just above it.
    fn dev_only(text: &str, marker: &str) -> bool {
        let at = text.find(marker).unwrap_or_else(|| panic!("the source holds {marker}"));
        let start = text[..at].rfind('\n').map_or(0, |end| end + 1);
        text[..start]
            .lines()
            .rev()
            .take_while(|line| line.trim().starts_with("#[") || line.trim().starts_with("///"))
            .any(|line| line.trim() == r#"#[cfg(feature = "dev")]"#)
    }

    /// The core path makes no tray, and starts no code window's thread, as each has a window: no
    /// window of any kind in the core's process. Its stop thread (Part H) has none either, which the
    /// fence holds `local/hotkey.rs` to: no window is made or posted to there. Its parts are reached
    /// by their pipes only, and with none running the way to them takes nothing and says so.
    #[cfg(feature = "dev")]
    #[test]
    fn the_core_path_holds_no_tray_and_no_code_window() {
        let core = core_path();
        for name in ["Ui::create", "UiHandle", ".pump(", "CloseTray", "InProcess", "CodeThread", "local::codewin", "CreateWindowEx", "RegisterClassEx"] {
            assert!(!core.contains(name), "the core path names {name}");
        }
        // The stop threads are the installed core's alone: one for each desktop, each started once and
        // by itself, so the second one's failure is nothing to the first. Both end at the way out.
        for marker in [
            "fn start_stop(",
            "    stop: Option<local::hotkey::StopThread>,",
            "    stop_secure: Option<local::hotkey::StopThread>,",
            "let stop = start_stop(StopDesk::Normal, &kill, &notes, &log);",
            "let stop_secure = start_stop(StopDesk::Secure, &kill, &notes, &log);",
            "[self.stop.take(), self.stop_secure.take()]",
            "local::hotkey::StopThread::start(desk, ",
            "StopThread::quit",
        ] {
            assert_eq!(core.matches(marker).count(), 1, "{marker}");
        }
        let (notes, inbox) = mpsc::channel();
        let link = Piped { way: FaceWay::default(), ask: AskWay::default(), notes };
        assert!(!link.to_face(ToFace::Lock));
        assert!(!link.to_face(ToFace::Alive));
        link.to_ask(ToAsk::Ask(Question::Allow));
        link.close();
        drop(link);
        assert_eq!(inbox.iter().count(), 0);
    }

    // ---- The core's start, who is served, the wake (Part H) ----

    /// Made-up ids of the well-known shapes only: the system's, Administrators' and Users'. No real
    /// account's id is in any test.
    const SYSTEM_ID: &str = "S-1-5-18";
    const OWNER_ID: &str = "S-1-5-32-544";
    const OTHER_ID: &str = "S-1-5-32-545";
    /// Made-up places.
    const PROGRAM_DATA: &str = r"C:\Example\ProgramData";
    const PROGRAM_FILES: &str = r"C:\Example\Program Files";
    const SYSTEM32: &str = r"C:\Example\Windows\System32";
    /// The folders' lists as the plan gives them, with the owner and the group.
    const CLOSED_TEXT: &str = "O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
    const LOG_TEXT: &str = "O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
    const USERS_OWN: &str = "O:BUG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

    /// Made-up folders: all three pass, but `bad`.
    struct MadeFolders {
        bad: Option<crate::folder::Which>,
    }

    impl crate::folder::Reader for MadeFolders {
        type Kept = ();

        fn read(&mut self, path: &Path) -> (crate::folder::Look, Option<()>) {
            use crate::folder::{Kind, Look, Which};
            let which = Which::ALL.into_iter().find(|which| which.path(Path::new(PROGRAM_DATA)) == path).expect("one of the three");
            let text = match which {
                _ if Some(which) == self.bad => USERS_OWN,
                Which::Log => LOG_TEXT,
                Which::RigWake | Which::Screen => CLOSED_TEXT,
            };
            (Look { kind: Kind::Folder, text: Some(text.into()) }, Some(()))
        }
    }

    /// A made-up Windows for the core's start: what each call gives, and the calls in their order.
    struct MadeCore {
        account: Option<String>,
        own: Option<PathBuf>,
        program_data: Option<PathBuf>,
        bad: Option<crate::folder::Which>,
        log_opens: bool,
        known: Option<AccountId>,
        narrowed: Result<(), u32>,
        calls: Vec<&'static str>,
        /// Every file opened: only screen.log, and only after the folders passed.
        opened: Vec<PathBuf>,
        /// The line a log was closed with.
        last: Vec<LogLine>,
    }

    impl MadeCore {
        fn new() -> MadeCore {
            MadeCore {
                account: Some(SYSTEM_ID.into()),
                own: Some(service::program_path(Path::new(PROGRAM_FILES))),
                program_data: Some(PROGRAM_DATA.into()),
                bad: None,
                log_opens: true,
                known: AccountId::parse(OWNER_ID),
                narrowed: Ok(()),
                calls: Vec::new(),
                opened: Vec::new(),
                last: Vec::new(),
            }
        }
    }

    impl CoreHost for MadeCore {
        type Kept = ();
        type Log = ();

        fn narrowed(&mut self) -> Result<(), u32> {
            self.narrowed
        }

        fn last_line(&mut self, _log: (), line: &LogLine) {
            self.calls.push("last_line");
            self.last.push(line.clone());
        }

        fn own_account(&mut self) -> Option<String> {
            self.calls.push("account");
            self.account.clone()
        }

        fn own_path(&mut self) -> Option<PathBuf> {
            self.calls.push("own");
            self.own.clone()
        }

        fn program_files(&mut self) -> Option<PathBuf> {
            self.calls.push("program_files");
            Some(PROGRAM_FILES.into())
        }

        fn system32(&mut self) -> Option<PathBuf> {
            self.calls.push("system32");
            Some(SYSTEM32.into())
        }

        fn program_data(&mut self) -> Option<PathBuf> {
            self.calls.push("program_data");
            self.program_data.clone()
        }

        fn check(&mut self, program_data: &Path) -> Checked<()> {
            self.calls.push("folders");
            crate::folder::check(&mut MadeFolders { bad: self.bad }, program_data)
        }

        fn open_log(&mut self, file: &Path) -> Option<()> {
            self.calls.push("log");
            self.opened.push(file.to_path_buf());
            self.log_opens.then_some(())
        }

        fn account(&mut self, store: &Store) -> Option<AccountId> {
            self.calls.push("account_file");
            self.opened.push(store.account_file());
            self.known.clone()
        }

        fn session(&mut self) -> Option<u32> {
            Some(1)
        }

        fn console(&mut self) -> u32 {
            1
        }
    }

    /// How a made-up core's start ended: its code, or 0 when it passed.
    fn start_code(host: &mut MadeCore) -> i32 {
        core_start(host).map_or_else(CoreEnd::code, |_| 0)
    }

    #[test]
    fn a_core_that_is_not_the_system_ends_before_anything() {
        for account in [Some(OWNER_ID), Some(OTHER_ID), Some("S-1-5-19"), Some("S-1-5-20"), Some("not an id"), None] {
            let mut host = MadeCore::new();
            host.account = account.map(String::from);
            assert_eq!(start_code(&mut host), CoreEnd::NotSystem.code(), "{account:?}");
            // Its own token's account is read, and nothing else is done: no path, no folder, no
            // file.
            assert_eq!(host.calls, ["account"], "{account:?}");
            assert!(host.opened.is_empty());
        }
        // The system: the start goes on, every check in its order. It takes no named lock (step 2's
        // security review, finding 4): a normal program could make the name first and keep every
        // core down. One core at a time is the service's.
        let mut host = MadeCore::new();
        assert_eq!(start_code(&mut host), 0);
        assert_eq!(host.calls, ["account", "own", "program_files", "system32", "program_data", "folders", "log", "account_file"]);
        // The wrong place, or one that can't be read: it ends before any folder.
        for own in [Some(PathBuf::from(r"C:\Example\Elsewhere\rigwake-screen.exe")), None] {
            let mut host = MadeCore::new();
            host.own = own;
            assert_eq!(start_code(&mut host), CoreEnd::Place.code());
            assert_eq!(host.calls, ["account", "own", "program_files", "system32"]);
        }
        // Each end its own code, none of them 0, 1, the refused word's 2 or a panic's. 12 was a
        // second core's, and is given to nothing now, so an old core_end line can't be misread.
        let codes: Vec<i32> = [CoreEnd::NotSystem, CoreEnd::Place, CoreEnd::Folder, CoreEnd::Log, CoreEnd::Narrow].map(CoreEnd::code).to_vec();
        assert_eq!(codes, [10, 11, 13, 14, 15]);
        for code in codes {
            assert!(![0, 1, 12, crate::mode::REFUSED, crate::log::PANIC_CODE].contains(&code), "{code}");
        }
    }

    #[test]
    fn a_failed_folder_check_ends_the_core_before_any_file_is_opened() {
        for bad in crate::folder::Which::ALL {
            let mut host = MadeCore::new();
            host.bad = Some(bad);
            assert_eq!(start_code(&mut host), CoreEnd::Folder.code(), "{bad:?}");
            assert_eq!(host.calls.last(), Some(&"folders"));
            assert!(host.opened.is_empty(), "{bad:?}: {:?}", host.opened);
        }
        // ProgramData unread: the same, with no folder looked at.
        let mut host = MadeCore::new();
        host.program_data = None;
        assert_eq!(start_code(&mut host), CoreEnd::Folder.code());
        assert!(host.opened.is_empty());
        // The log that can't be opened: no other file is read.
        let mut host = MadeCore::new();
        host.log_opens = false;
        assert_eq!(start_code(&mut host), CoreEnd::Log.code());
        assert_eq!(host.opened, [PathBuf::from(r"C:\Example\ProgramData\RigWake\Screen\log\screen.log")]);
        // All passed: screen.log in the log folder, then the account file, and the lines for the log.
        let mut host = MadeCore::new();
        let begun = core_start(&mut host).expect("a start");
        assert_eq!(
            host.opened,
            [PathBuf::from(r"C:\Example\ProgramData\RigWake\Screen\log\screen.log"), PathBuf::from(r"C:\Example\ProgramData\RigWake\Screen\screen-account.txt")]
        );
        assert_eq!(begun.kept.len(), 3);
        assert_eq!(begun.known, AccountId::parse(OWNER_ID));
        let events: Vec<&str> = begun.lines.iter().map(|line| line.event).collect();
        assert_eq!(events, ["narrow", "started", "folder", "folder", "folder", "account"]);
        assert_eq!(begun.lines[0].fields, [("mode", Value::from("core")), ("ok", Value::from(true)), ("err", Value::from(0))]);
        assert!(host.last.is_empty(), "the log stays open");
    }

    /// Step 3, Part H: the core's first act failed. It goes on only to its log, says so there, and
    /// ends with a code of its own: the account file is not read, and nothing is served.
    #[test]
    fn a_failed_narrowing_is_logged_and_ends_the_mode() {
        let mut host = MadeCore::new();
        host.narrowed = Err(5);
        assert_eq!(start_code(&mut host), CoreEnd::Narrow.code());
        assert_eq!(host.calls, ["account", "own", "program_files", "system32", "program_data", "folders", "log", "last_line"]);
        assert_eq!(host.opened, [PathBuf::from(r"C:\Example\ProgramData\RigWake\Screen\log\screen.log")]);
        assert_eq!(host.last, [line("narrow", vec![("mode", "core".into()), ("ok", false.into()), ("err", 5.into())])]);
        // With no log to say it in, what kept the log shut is what ended it, as before.
        let mut host = MadeCore::new();
        host.narrowed = Err(5);
        host.log_opens = false;
        assert_eq!((start_code(&mut host), host.last.len()), (CoreEnd::Log.code(), 0));
    }

    #[test]
    fn only_the_owners_desktop_is_served_another_account_shows_locked_and_gets_no_face() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut sign_in = SignIn::new(AccountId::parse(OWNER_ID));
        let mut reader = reader();
        // Before the first ask nobody is served.
        assert!(!face_gate(Some(&sign_in)));
        assert!(sign_in.due(at(0), false));
        // Another account: it shows as locked, and no face starts for it.
        let said = sign_in.heard(at(0), Some(OTHER_ID));
        assert_eq!(said, Some(line("signed_in", vec![("who", "other".into())])));
        assert!(sign_in.other() && !face_gate(Some(&sign_in)));
        assert_eq!(reader.other_at_screen(sign_in.other()), Some(Event::Locked(true)));
        assert!(raises_stop(&Event::Locked(true)));
        // Asked again every 2 s, not sooner; the same answer says nothing more.
        assert!(!sign_in.due(at(1_999), false));
        assert!(sign_in.due(at(2_000), false));
        assert_eq!(sign_in.heard(at(2_000), Some(OTHER_ID)), None);
        assert_eq!(reader.other_at_screen(sign_in.other()), None);
        // Nobody: no face, and nothing locked by the sign-in.
        assert_eq!(sign_in.heard(at(4_000), None), Some(line("signed_in", vec![("who", "none".into())])));
        assert!(!face_gate(Some(&sign_in)));
        assert_eq!(reader.other_at_screen(sign_in.other()), Some(Event::Locked(false)));
        // The owner: served, and unlocked.
        assert_eq!(sign_in.heard(at(6_000), Some(OWNER_ID)), Some(line("signed_in", vec![("who", "owner".into())])));
        assert!(face_gate(Some(&sign_in)) && !sign_in.other());
        // While a face runs nothing is asked.
        assert!(!sign_in.due(at(60_000), true));
        // Another account's lock adds to the core's own read, never takes from it.
        let mut read_locked = NoteReader::new(2, Some(keys(&KEY)));
        assert_eq!(read_locked.own_read(Some(true)), [Event::Locked(true)]);
        assert_eq!(read_locked.other_at_screen(true), None);
        assert_eq!(read_locked.other_at_screen(false), None);
        assert!(read_locked.locked());
        // An id that can't be read is not the owner's; with no account file nobody is the owner.
        let mut sign_in = SignIn::new(AccountId::parse(OWNER_ID));
        sign_in.heard(at(0), Some("S-1-5-0x20"));
        assert!(sign_in.other() && !face_gate(Some(&sign_in)));
        let mut sign_in = SignIn::new(None);
        sign_in.heard(at(0), Some(OWNER_ID));
        assert!(sign_in.other() && !face_gate(Some(&sign_in)));
        // With no gate, as in the development build, its one desktop is served.
        assert!(face_gate(None));
        // The executor asks before a face's start, and a face due waits untaken: with a gate it is
        // taken only after an ask that found the owner, with that ask's token.
        let core = core_path().replace("\r\n", "\n");
        assert!(core.contains("let user = self.ask_who(now)?;\n        self.faces.life.start_due(now).map(|face| (face, Some(user)))"));
        assert!(core.contains("let Some(gate) = self.sign_in.as_mut() else {\n            return self.faces.life.start_due(now).map(|face| (face, None));"));
        assert_eq!(core.matches("self.faces.life.start_due(").count(), 2);
        assert_eq!(core.matches("self.face_start(now)").count(), 1);
    }

    /// A user token as the tests hold one: it counts its closes.
    struct TestToken(Arc<std::sync::atomic::AtomicUsize>);

    impl Drop for TestToken {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_token_is_asked_for_every_2_s_at_most() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let closed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let token = || Some((OWNER_ID.to_string(), TestToken(Arc::clone(&closed))));
        let mut sign_in = SignIn::new(AccountId::parse(OWNER_ID));
        // The first ask is at once; then not before 2 s have passed.
        assert!(sign_in.due(at(0), false));
        let (_, kept) = sign_in.take(at(0), token());
        assert!(kept.is_some());
        drop(kept);
        for ms in [1, 500, 1_999] {
            assert!(!sign_in.due(at(ms), false), "{ms} ms");
        }
        assert!(sign_in.due(at(2_000), false));
        // Never while a face runs, however long.
        assert!(!sign_in.due(at(2_000), true));
        assert!(!sign_in.due(at(600_000), true));
        // Each ask counts from itself.
        let (_, kept) = sign_in.take(at(2_500), token());
        drop(kept);
        assert!(!sign_in.due(at(4_000), false) && sign_in.due(at(4_500), false));
        // A token no face takes is closed as soon as it is let go: nothing keeps one.
        assert_eq!(closed.load(Ordering::SeqCst), 2);
        // The executor asks for the face only when the gate says so, and gives the token straight
        // to the start. The one other ask is an ask's start (Part J): once for each question,
        // checked by `owners`, which changes none of the gate's times. A change of desktop asks too,
        // while no face runs, and lets the token go at once (full access, build step 3).
        let core = core_path().replace("\r\n", "\n");
        assert_eq!(core.matches("gate.read.ask()").count(), 2);
        assert!(core.contains("if !gate.sign_in.due(now, face_runs) {\n            return None;\n        }\n        let user = self.ask_who(now)?;"));
        assert_eq!(core.matches("self.ask_who(now)").count(), 2);
        assert!(core.contains("if self.faces.life.running().is_some() {\n            return;\n        }\n        let _ = self.ask_who(now);"));
        assert_eq!(core.matches("gate.sign_in.owners(gate.read.ask())").count(), 1);
    }

    /// Part J: the ask's start asks Windows once more for the token at the screen. It comes back
    /// only when the account is the owner's and the check already serves the owner; any other is
    /// closed at once, and the check's own state and times stay as they were.
    #[test]
    fn an_asks_token_is_the_owners_only_and_changes_nothing_of_the_check() {
        let start = Instant::now();
        let closed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let asked = |account: &str| Some((account.to_string(), TestToken(Arc::clone(&closed))));
        let mut sign_in = SignIn::new(AccountId::parse(OWNER_ID));
        // Before the check found the owner: none, even for the owner's account.
        assert!(sign_in.owners(asked(OWNER_ID)).is_none());
        let (_, kept) = sign_in.take(start, asked(OWNER_ID));
        drop(kept);
        assert_eq!(closed.load(Ordering::SeqCst), 2);
        // The owner served: the owner's token comes back; another's, the system's or an unreadable
        // id is closed at once.
        assert!(sign_in.owners(asked(OWNER_ID)).is_some());
        assert_eq!(closed.load(Ordering::SeqCst), 3);
        for (n, account) in [OTHER_ID, SYSTEM_ID, "S-1-5-0x20"].into_iter().enumerate() {
            assert!(sign_in.owners(asked(account)).is_none(), "{account}");
            assert_eq!(closed.load(Ordering::SeqCst), 4 + n);
        }
        assert!(sign_in.owners(None::<(String, TestToken)>).is_none());
        // Nothing of the check changed: still the owner's, and its next ask at the same time.
        assert!(sign_in.serves());
        assert!(!sign_in.due(start + Duration::from_millis(1_999), false) && sign_in.due(start + SIGN_IN_EVERY, false));
        // With no account file there is no owner.
        let nobody_known = SignIn::new(None);
        assert!(nobody_known.owners(asked(OWNER_ID)).is_none());
    }

    #[test]
    fn a_face_is_started_only_for_the_owner_and_again_when_it_ends() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let closed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let asked = |account: &str| Some((account.to_string(), TestToken(Arc::clone(&closed))));
        let mut sign_in = SignIn::new(AccountId::parse(OWNER_ID));
        // Another account, the system's, or an id that can't be read: no token comes back, and the
        // one Windows gave is closed at once.
        for (n, account) in [OTHER_ID, SYSTEM_ID, "S-1-5-0x20"].into_iter().enumerate() {
            let (_, kept) = sign_in.take(at(n as u64 * 2_000), asked(account));
            assert!(kept.is_none(), "{account}");
            assert_eq!(closed.load(Ordering::SeqCst), n + 1);
        }
        // Nobody: no token at all.
        let (said, kept) = sign_in.take(at(6_000), None::<(String, TestToken)>);
        assert!(kept.is_none() && said.is_some());
        // The owner: the token comes back, for the face's start.
        let (said, kept) = sign_in.take(at(8_000), asked(OWNER_ID));
        assert_eq!(said, Some(line("signed_in", vec![("who", "owner".into())])));
        assert!(kept.is_some());
        assert_eq!(closed.load(Ordering::SeqCst), 3);
        // With no account file nobody is the owner, so no token ever comes back.
        let mut nobody_known = SignIn::new(None);
        assert!(nobody_known.take(at(0), asked(OWNER_ID)).1.is_none());
        // A face starts at the owner's ask, and again after it ends, as the face's back-off says
        // (parts::FaceLife): the next ask after its end, which comes at once as no face runs.
        let mut life = parts::FaceLife::new(at(0));
        let first = life.start_due(at(0)).expect("the first face");
        assert_eq!(life.start_due(at(1)), None, "one face at a time");
        assert!(!sign_in.due(at(9_000), true), "no ask while it runs");
        let end = life.ended(first, at(10_000)).expect("counted");
        assert!(sign_in.due(end.start_at, false));
        let second = life.start_due(end.start_at).expect("again");
        assert!(second > first);
    }

    #[test]
    fn a_start_that_fails_logs_windows_number_and_no_text() {
        let failed = failed_line("face_failed", Some(("face", 3)), StartStep::Start.word(), 5);
        assert_eq!(failed, line("face_failed", vec![("face", 3.into()), ("step", "start".into()), ("err", 5.into())]));
        assert_eq!(failed_line("hotkey_failed", None, "event", 0), line("hotkey_failed", vec![("step", "event".into()), ("err", 0.into())]));
        // Each step is a fixed word.
        let steps = [StartStep::Pipe, StartStep::Token, StartStep::Place, StartStep::Start, StartStep::Threads, StartStep::NotBuilt];
        let words: Vec<_> = steps.iter().map(|step| step.word()).collect();
        assert_eq!(words, ["pipe", "token", "place", "start", "threads", "not_built"]);
        for word in words {
            assert!(word.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'_'), "{word}");
        }
        // Windows' number from an error of the standard library's, and 0 from one with none.
        assert_eq!(StartFailed::of(StartStep::Pipe, &io::Error::from_raw_os_error(5)), StartFailed::at(StartStep::Pipe, 5));
        assert_eq!(StartFailed::of(StartStep::Pipe, &io::Error::other("text")), StartFailed::at(StartStep::Pipe, 0));
        // The failure lines hold no text field, and no error is made into text on the core path.
        let core = core_path();
        for event in ["face_failed", "ask_failed", "hotkey_failed", "wake_failed", "desk_failed"] {
            let at = core.find(&format!("\"{event}\"")).unwrap_or_else(|| panic!("{event}"));
            let used = core[at..].lines().next().expect("its line");
            assert!(used.starts_with(&format!("\"{event}\", ")) && !used.contains("text"), "{event}: {used}");
            assert!(core[..at].ends_with("failed_line("), "{event} is a failed_line");
        }
        assert_eq!(core.matches("failed_line(\"").count(), 5);
    }

    /// Step 2's security review, finding 5: on the core's path an error goes into a line as its
    /// kind's fixed word and Windows' number, never as text. Three lines keep a text field: their
    /// texts are made in this program from fixed words and Windows' own messages and numbers (the
    /// encoder's, and the relay's), with addresses scrubbed, and install 1 needs them to read a
    /// failure of NVENC or the relay as the system.
    #[test]
    fn an_error_goes_into_a_line_as_its_number_never_as_text() {
        let core = core_path();
        for text in ["error.to_string()", "error.0", "SealError::Crypto(text)"] {
            assert!(!core.contains(text), "{text}");
        }
        let with_text: Vec<&str> = core.lines().filter(|line| line.contains("(\"text\",")).map(str::trim).collect();
        assert_eq!(with_text.len(), 3, "{with_text:#?}");
        for (line, event) in with_text.iter().zip(["video_no_encoder", "video_failed", "publish_network"]) {
            assert!(line.starts_with(&format!("out.push(line_step(\"{event}\", ")), "{line}");
        }
        // The lines that took an error's text before: each now its kind and number.
        assert_eq!(
            unsaved_line("bond", &io::Error::from_raw_os_error(5)),
            line("save_failed", vec![("file", "bond".into()), ("kind", "PermissionDenied".into()), ("err", 5.into())])
        );
        assert_eq!(
            error_line("link_failed", vec![("session", 2.into())], &io::Error::other(r"C:\Users\Example\x")),
            line("link_failed", vec![("session", 2.into()), ("kind", "Other".into()), ("err", 0.into())])
        );
        for event in [
            "config_failed", "session_thread_failed", "input_failed", "listener_failed", "test_listener_failed", "link_failed", "video_failed",
            "publish_failed_to_start",
        ] {
            assert!(core.contains(&format!("error_line(\"{event}\", ")), "{event}");
        }
        assert_eq!(core.matches("unsaved_line(\"").count(), 7);
        // The pairing's keys: fixed words, no crypto error's text.
        assert_eq!((KEYS_NOT_MADE, BOND_KEYS_NOT_MADE), ("the keys couldn't be made", "the bond's keys couldn't be made"));
    }

    #[test]
    fn no_socket_is_bound_before_a_sealed_start() {
        // The link binds its sockets as it starts, and it is started for a session only: by the
        // session's StartLink or StartVideo, which it gives only for a start that opened under the
        // pairing's or the bond's keys.
        let core = core_path();
        assert_eq!(core.matches("start_link(").count(), 2, "one start of a link, and its own line");
        assert_eq!(core.matches("start_link(plan, Arc::clone(&run.link_counters), number, self.notes.clone())").count(), 1);
        assert_eq!(core.matches("fn link_for(").count(), 1);
        assert_eq!(core.matches("self.link_for(").count(), 2, "from StartLink and from the video's start");
        assert_eq!(core.matches("Action::StartLink { number, outside } =>").count(), 1);
        assert_eq!(core.matches("self.link_for(number, outside, queue);").count(), 1);
        assert_eq!(core.matches("self.link_for(number, None, queue)").count(), 1, "the video's start offers no outside address");
        assert_eq!(core.matches("Action::StartVideo { number, locked } => self.start_video(").count(), 1);
        let rtc = include_str!("link/rtc.rs");
        let rtc = &rtc[..rtc.find("\nmod tests {").expect("the tests")];
        // The one bind in the link's start, and Part H's `knock bad`: the development build's alone,
        // on 127.0.0.1, at a command from the test channel to a link that is already up.
        assert_eq!(rtc.matches("UdpSocket::bind(").count(), 2, "the link's start and knock bad");
        assert_eq!(rtc.matches("UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))").count(), 1);
        assert!(dev_only(rtc, "fn knock_bad(&self)"));
        // No other file binds or listens.
        for (file, text) in [
            ("signal/ntfy.rs", include_str!("signal/ntfy.rs")),
            ("signal/listener.rs", include_str!("signal/listener.rs")),
            ("session.rs", include_str!("session.rs")),
        ] {
            for word in ["UdpSocket", "TcpListener", "bind("] {
                assert!(!text.contains(word), "{file} names {word}");
            }
        }
        assert!(!core.contains("UdpSocket") && !core.contains("TcpListener"));
        // A start that doesn't open, or one with no pairing, gives no event: so no session, no link.
        let mut reader = reader();
        let wrong = sealed(&[9; 32], Way::Up, &start_text());
        let steps = reader.read(Note::Up { generation: 2, text: wrong });
        assert!(!steps.iter().any(|step| matches!(step, Step::Event(_))), "{steps:?}");
        let mut unpaired = NoteReader::new(2, None);
        let body = sealed(&KEY, Way::Up, &start_text());
        let steps = unpaired.read(Note::Up { generation: 2, text: body.clone() });
        assert!(!steps.iter().any(|step| matches!(step, Step::Event(_))), "{steps:?}");
        // Only one that opens gives the session its start.
        assert_eq!(reader.read(Note::Up { generation: 2, text: body.clone() }), [opened("start", &body), event(Event::Start { sid: sid(), t: T })]);
    }

    #[test]
    fn a_grant_needs_all_four_forms_registered_with_no_window() {
        // The stop thread's answer goes to the session as it is, with the line: a grant stands only
        // when none is missing. The line says how many Windows gave and that no window holds them.
        let mut reader = reader();
        for (missing, forms) in [(Forms::NONE, 4usize), (Forms { plain: true, ..Forms::NONE }, 3), (Forms::ALL, 0)] {
            let steps = reader.read(Note::Stop(StopNote::Registered { g: 7, desk: StopDesk::Normal, again: false, missing }));
            assert_eq!(steps, [registered("normal", false, forms), event(Event::HotkeyRegistered { g: 7, desk: StopDesk::Normal, missing })]);
            assert_eq!(missing.any(), forms != 4);
        }
        // With no stop thread, or one that has ended, every registration fails: all four missing. Each
        // order goes to the stop thread of its desktop, each desktop's to its own.
        for desk in StopDesk::BOTH {
            let order = HotkeyOrder::Register { g: 7, desk, again: false };
            assert_eq!(no_stop_thread(order, desk), Some(Event::HotkeyRegistered { g: 7, desk, missing: Forms::ALL }));
            assert_eq!(no_stop_thread(order, desk.other()), None);
        }
        let core = core_path();
        assert_eq!(core.matches("if !self.stop_thread(desk).is_some_and(|stop| stop.send(order)) {").count(), 1);
        assert_eq!(core.matches("StopDesk::Normal => self.stop.as_ref(),").count(), 1);
        assert_eq!(core.matches("StopDesk::Secure => self.stop_secure.as_ref(),").count(), 1);
    }

    /// `hotkey registered`, as the log has it.
    fn registered(desk: &'static str, again: bool, forms: usize) -> Step {
        let fields = vec![("what", "registered".into()), ("desk", desk.into()), ("again", again.into()), ("forms", forms.into()), ("window", false.into())];
        log("hotkey", fields)
    }

    #[cfg(feature = "dev")]
    #[test]
    fn wake_undoes_sleep_and_ticks_nothing() {
        let mut reader = reader();
        let body = sealed(&KEY, Way::Up, &start_text());
        let wake_line = || log("wake", vec![("by", "event".into())]);
        reader.read(Note::Face(FromFace::Sleep));
        assert_eq!(reader.read(Note::Up { generation: 2, text: body.clone() }), []);
        // The wake event: the sleep is over, and nothing is ticked or stopped.
        let steps = reader.read(Note::Wake);
        assert_eq!(steps, [wake_line(), Step::Wake]);
        assert!(!steps.iter().any(|step| matches!(step, Step::Event(_))), "{steps:?}");
        // Starts are taken again.
        assert_eq!(reader.read(Note::Up { generation: 2, text: body.clone() }), [opened("start", &body), event(Event::Start { sid: sid(), t: T })]);
        // Awake already, it changes nothing here: the executor's wake lifts a hold on faces only.
        assert_eq!(reader.read(Note::Wake), [wake_line(), Step::Wake]);
        // On the way out a wake is let go.
        assert_eq!(closing_steps(Note::Wake), []);
        // The face's life after a wake: a face is due at once.
        let now = Instant::now();
        let mut life = parts::FaceLife::new(now);
        life.wake(now);
        assert!(life.start_due(now).is_some());
    }

    /// A new pairing wakes a sleeping core. Install day, 2026-12-20: the core slept after a Stop
    /// RigWake Screen, the owner paired again at the PC, and the phone got no answer. A pairing is
    /// written by an administrator at the PC; the wake itself is the owner's at normal rights.
    /// Only keys wake: the pairing going leaves it asleep, and an awake core is not woken.
    #[cfg(feature = "dev")]
    #[test]
    fn a_new_pairing_wakes_a_sleeping_core() {
        let mut reader = reader();
        let body = sealed(&KEY, Way::Up, &start_text());
        let taken = [opened("start", &body), event(Event::Start { sid: sid(), t: T })];
        // Awake, a new pairing wakes nothing.
        assert!(!reader.next_pairing(Some(keys(&KEY))));
        reader.read(Note::Face(FromFace::Sleep));
        assert_eq!(reader.read(Note::Up { generation: 3, text: body.clone() }), []);
        // The pairing going: still asleep.
        assert!(!reader.next_pairing(None));
        // A new pairing: awake, said once, and starts are taken again.
        assert!(reader.next_pairing(Some(keys(&KEY))));
        assert_eq!(reader.read(Note::Up { generation: 5, text: body.clone() }), taken);
        assert!(!reader.next_pairing(Some(keys(&KEY))));
        assert_eq!(reader.read(Note::Up { generation: 6, text: body.clone() }), taken);
        // The executor says it in the log and starts a face, once, where the pairing is taken.
        let core = core_path();
        assert_eq!(core.matches("let woke = self.reader.next_pairing(keys);").count(), 1);
        assert_eq!(core.matches(r#"line("wake", vec![("by", "pairing".into())])"#).count(), 1);
    }

    #[test]
    fn an_event_already_there_is_not_used() {
        // Made: used. Already there, refused or with no account to give it to: not used, and said.
        assert_eq!(WakeMade::of(Some(Ok(false))), WakeMade::Made);
        assert_eq!(WakeMade::of(Some(Ok(true))), WakeMade::There);
        assert_eq!(WakeMade::of(Some(Err(5))), WakeMade::Failed);
        assert_eq!(WakeMade::of(None), WakeMade::NoAccount);
        assert!(WakeMade::Made.used());
        for not in [WakeMade::There, WakeMade::Failed, WakeMade::NoAccount] {
            assert!(!not.used(), "{not:?}");
        }
        assert_eq!(WakeMade::There.line(), line("wake_event", vec![("ok", false.into()), ("why", "there".into())]));
        assert_eq!(WakeMade::Made.line(), line("wake_event", vec![("ok", true.into()), ("why", "made".into())]));
        // Its list: the system all, the installer's account set and wait, nobody else.
        let owner = AccountId::parse(OWNER_ID).unwrap();
        assert_eq!(wake_list(&owner), "D:(A;;GA;;;SY)(A;;0x100002;;;S-1-5-32-544)");
        // Only a made event is waited on: the core asks before it starts the wake thread.
        let core = core_path();
        assert_eq!(core.matches("if !kind.used() {").count(), 1);
    }

    #[test]
    fn the_start_lines_hold_fixed_words_and_numbers_only() {
        let mut lines = Vec::new();
        let mut host = MadeCore::new();
        lines.extend(core_start(&mut host).expect("a start").lines);
        let mut unknown = MadeCore::new();
        unknown.known = None;
        lines.extend(core_start(&mut unknown).expect("a start").lines);
        lines.push(started_line(Src::Pattern, &build_facts()));
        lines.push(started_line(Src::Desktop, &StartFacts { mode: "core", system: Some(true), session: None, console: None, reach: Some(Reach::Normal) }));
        let mut sign_in = SignIn::new(AccountId::parse(OWNER_ID));
        let now = Instant::now();
        for account in [Some(OWNER_ID), Some(OTHER_ID), None] {
            lines.extend(sign_in.heard(now, account));
        }
        for made in [WakeMade::Made, WakeMade::There, WakeMade::Failed, WakeMade::NoAccount] {
            lines.push(made.line());
        }
        // Step 3, Part C: each note of a stop thread, with its desktop as a fixed word.
        let mut said = Vec::new();
        for desk in StopDesk::BOTH {
            for missing in [Forms::NONE, Forms::ALL] {
                stop_note(StopNote::Registered { g: 1, desk, again: true, missing }, &mut said);
                stop_note(StopNote::FirstHeld { again: false, missing }, &mut said);
            }
            stop_note(StopNote::MadeRoom { g: 1, desk }, &mut said);
            stop_note(StopNote::Pressed { desk }, &mut said);
            stop_note(StopNote::Ended { desk, err: 6 }, &mut said);
        }
        lines.extend(said.into_iter().filter_map(|step| if let Step::Log(said) = step { Some(said) } else { None }));
        // Part I: the failures of a start, of the stop thread and of the wake's thread.
        for step in [StartStep::Pipe, StartStep::Token, StartStep::Place, StartStep::Start, StartStep::Threads, StartStep::NotBuilt] {
            lines.push(failed_line("face_failed", Some(("face", 1)), step.word(), 5));
            lines.push(failed_line("ask_failed", Some(("ask", 1)), step.word(), 0));
        }
        // Part J: an ask with no administrator half, and one whose linked token Windows refused.
        for refused in [Half::Standard, Half::PromptOff, Half::Unread].map(|half| half.refused().expect("refused")).into_iter().chain([AskRefused::linked(1312)]) {
            lines.push(failed_line("ask_failed", Some(("ask", 2)), refused.step, refused.err));
        }
        for step in ["open", "name", "enter", "event", "thread", "queue"] {
            lines.extend(StopDesk::BOTH.map(|desk| stop_failed_line(desk, step, 8)));
        }
        lines.push(failed_line("wake_failed", None, "thread", 8));
        lines.push(failed_line("desk_failed", None, "thread", 8));
        let mut out = Vec::new();
        video_note(3, VideoEvent::Ready { width: 1920, height: 1080, hdr: false }, &mut out);
        for step in out {
            if let Step::Log(said) = step {
                lines.push(said);
            }
        }
        // Step 3, Part B: the desktop by five fixed words, never the name Windows gave, and the read
        // of the lock before the first press.
        for name in ["Default", "Winlogon", "Screen-saver", "Made-up", ""].map(|name| DeskName::of((!name.is_empty()).then_some(name))) {
            for signed_in in [Some(true), Some(false), None] {
                let mut reader = watched();
                // Away from the normal desktop first, so each look is a change.
                reader.looked(look(if name == DeskName::Default { DeskName::Other } else { DeskName::Default }, signed_in), Some(false), now);
                assert!(!reader.looked(look(name, signed_in), Some(false), now).is_empty(), "{name:?}");
                let mut steps = Vec::new();
                reader.lock_again(true, now, &mut steps);
                lines.extend(reader.take_said());
                lines.extend(steps.into_iter().filter_map(|step| if let Step::Log(said) = step { Some(said) } else { None }));
            }
        }
        let words = [
            VERSION, "desktop", "pattern", "core", "dev", "full", "normal", "rigwake", "screen", "log", "ok", "owner", "other", "none", "made",
            "there", "failed", "no_account", "registered", "pipe", "token", "place", "start", "threads", "not_built", "event", "thread",
            "queue", "linked", "default", "winlogon", "screensaver", "unread", "prompt", "lock", "signin", "unreachable",
            "secure", "made_room", "pressed", "open", "name", "enter", "ended",
        ];
        let events = [
            "narrow", "started", "folder", "account", "signed_in", "wake_event", "hotkey", "video_ready", "face_failed", "ask_failed", "hotkey_failed",
            "wake_failed", "desk_failed", "desktop", "lock_again",
        ];
        let mut seen = std::collections::BTreeSet::new();
        for said in &lines {
            assert!(events.contains(&said.event), "{said:?}");
            seen.insert(said.event);
            for (name, value) in &said.fields {
                match value {
                    Value::Number(_) | Value::Bool(_) | Value::Null => {}
                    Value::String(word) => assert!(words.contains(&word.as_str()), "{word:?} for {name} in {said:?}"),
                    other => panic!("{other:?} in {said:?}"),
                }
            }
            // No account's id, in any form.
            let text = format!("{said:?}");
            assert!(!text.contains("S-1-") && !text.contains("544") && !text.contains("545"), "{text}");
        }
        assert_eq!(seen.len(), events.len(), "{seen:?}");
        // The core's `started`: the mode, the system, its session and the one at the screen, its reach.
        let started = &lines[1];
        let field = |name: &str| started.fields.iter().find(|(field, _)| *field == name).map(|(_, value)| value.clone());
        assert_eq!(field("mode"), Some(Value::from("core")));
        assert_eq!(field("system"), Some(Value::from(true)));
        assert_eq!((field("session"), field("console")), (Some(Value::from(1)), Some(Value::from(1))));
        assert_eq!(field("reach"), Some(Value::from("full")));
        let known = |at: usize| lines[at].fields.clone();
        assert_eq!(known(5), vec![("known", Value::from(true))]);
        assert_eq!(known(11), vec![("known", Value::from(false))]);
    }

    /// A starter that starts nothing, as a build whose start fails each time. So with it a core has
    /// no face: each start fails and is counted as an end, and after six none starts. No question:
    /// an ask that can't start has ended, with no tick, and a code window is answered as not shown,
    /// so the bond gives its try back. No grant: with no stop thread every registration of the stop
    /// hotkey fails.
    #[cfg(feature = "dev")]
    #[test]
    fn with_no_starter_there_is_no_face_no_question_and_no_grant() {
        use crate::start::Part;
        for part in [Part::Face, Part::Ask] {
            let (_, ends) = crate::pipe::pair().expect("two pipes");
            let error = NotBuilt.start(part, ends, None).err().expect("nothing starts");
            assert_eq!(error, StartFailed::at(StartStep::NotBuilt, 0));
        }
        // Started as the core starts them: nothing runs, and no thread of theirs says anything.
        let (notes, inbox) = mpsc::channel();
        let unlocked: Arc<dyn LockRead> = Arc::new(Says(Some(false)));
        let failed = start_face(1, (&NotBuilt, None), &KillSwitch::default(), &unlocked, &notes).err();
        assert_eq!(failed, Some(StartFailed::at(StartStep::NotBuilt, 0)));
        assert!(start_ask(1, &NotBuilt, &notes, None).is_err());
        drop(notes);
        assert_eq!(inbox.iter().count(), 0);
        // No face.
        let t0 = Instant::now();
        let mut life = parts::FaceLife::new(t0);
        for _ in 0..parts::FACE_HOLD_ENDS {
            let due = life.deadline().expect("a start is due");
            let face = life.start_due(due).expect("a face is started");
            assert!(life.ended(face, due).is_some());
        }
        assert!(life.held() && life.running().is_none() && life.deadline().is_none());
        // No question.
        let mut asks = parts::Asks::default();
        let (ask, _) = ask_started(&asks.allow(t0, AT_THE_PC)).expect("put");
        assert!(!ask_events(&asks.ended(ask, t0)).contains(&Event::AllowControl { on: true }));
        let at = t0 + Duration::from_secs(3);
        let (ask, _) = ask_started(&asks.code(3, Digits::of(a_code(482_913)), false, at, AT_THE_PC)).expect("put");
        assert_eq!(ask_events(&asks.ended(ask, at)), [Event::CodeShown { window: 3, hidden: None }]);
        // No grant.
        let desk = StopDesk::Normal;
        let order = HotkeyOrder::Register { g: 1, desk, again: false };
        assert_eq!(no_stop_thread(order, desk), Some(Event::HotkeyRegistered { g: 1, desk, missing: Forms::ALL }));
    }

    /// The stand-in for the ask (`ask.rs`, `AskSide`) answers over its pipe as a real window would,
    /// so the core can't tell its yes from the owner's click. So it is never built outside the
    /// development build, nor is anything that starts it or clicks it. The installed build's ask is
    /// the real window (Part J), and the installed core takes an answer only from an ask that said
    /// it is hidden from capture and runs at high (`parts::ShownRule`); the stand-in says neither.
    #[cfg(feature = "dev")]
    #[test]
    fn the_stand_ins_answer_is_never_taken_outside_the_development_build() {
        let (ask_rs, main, parts_rs, app) = (include_str!("ask.rs"), include_str!("main.rs"), include_str!("parts.rs"), core_path());
        for (text, item) in [
            (ask_rs, "pub fn run() -> i32"),
            (ask_rs, "pub fn serve("),
            (ask_rs, "use crate::parts::{AskDoes, AskSide, FromAsk};"),
            (parts_rs, "pub const STAND_IN_SHOWN"),
            (main, "mod dev;"),
            (parts_rs, "pub struct AskSide"),
            (parts_rs, "pub enum AskDoes"),
            (parts_rs, "DevClick(Button),"),
            (parts_rs, "pub fn click("),
            (app, "struct OwnProgram;"),
            (app, "static STAND_INS"),
            (app, "pub fn parse_test_command"),
        ] {
            assert!(dev_only(text, item), "{item} is the development build's only");
        }
        let (_, ends) = crate::pipe::pair().expect("two pipes");
        assert!(NotBuilt.start(crate::start::Part::Ask, ends, None).is_err());
        // The stand-in's word is refused by the installed rule, and the installed window's by the
        // development rule: neither build takes the other's ask.
        let parts::FromAsk::Shown { hidden, high } = parts::STAND_IN_SHOWN else { panic!("a shown") };
        assert!(!parts::ShownRule::Window.takes(hidden, high));
        assert!(parts::ShownRule::StandIn.takes(hidden, high));
        assert!(!parts::ShownRule::StandIn.takes(Hidden::Exclude, true));
        assert_eq!(parts::SHOWN_RULE, parts::ShownRule::StandIn);
        // The installed starter starts any part with the token it is given, and none without one:
        // its first step.
        let app = app.replace("\r\n", "\n");
        let real = &app[app.find("impl Starter for RealStarter {").expect("the installed starter")..];
        assert!(real.contains("use std::os::windows::io::OwnedHandle;\n        let token = user.ok_or(StartFailed::at(StartStep::Token, 0))?;"));
        assert!(!real[..real.find("\n}\n").expect("its end")].contains("NotBuilt"));
    }

    /// Reading 15. The ask starts only with the owner's token's administrator half: a limited token
    /// has one, linked. A token with no other half is a standard account below high, and Windows'
    /// prompt switched off at high; the administrator half itself is the prompt switched off. In
    /// each of those no ask starts and the tray says why. A token unread starts nothing and says
    /// nothing. The linked token is asked for only when there is one.
    #[test]
    fn no_ask_without_an_admin_half() {
        let high = Some(target::ADMIN_LEVEL);
        let medium = Some(0x2000);
        assert_eq!(half_of(Some(ELEVATION_LIMITED), medium), Half::Linked);
        assert_eq!(half_of(Some(ELEVATION_LIMITED), None), Half::Linked);
        assert_eq!(half_of(Some(ELEVATION_DEFAULT), medium), Half::Standard);
        assert_eq!(half_of(Some(ELEVATION_DEFAULT), high), Half::PromptOff);
        assert_eq!(half_of(Some(ELEVATION_DEFAULT), Some(0x4000)), Half::PromptOff);
        assert_eq!(half_of(Some(ELEVATION_FULL), high), Half::PromptOff);
        assert_eq!(half_of(Some(ELEVATION_DEFAULT), None), Half::Unread);
        assert_eq!(half_of(None, high), Half::Unread);
        assert_eq!(half_of(Some(7), high), Half::Unread);
        assert_eq!(Half::Linked.refused(), None);
        assert_eq!(Half::Standard.refused(), Some(AskRefused { step: "linked", err: 0, notice: Some(NoticeKind::NoAdmin) }));
        assert_eq!(Half::PromptOff.refused(), Some(AskRefused { step: "linked", err: 0, notice: Some(NoticeKind::NoPrompt) }));
        assert_eq!(Half::Unread.refused(), Some(AskRefused { step: "token", err: 0, notice: None }));
        assert_eq!(AskRefused::linked(1314), AskRefused { step: "linked", err: 1314, notice: None });
        // Each step is a word of the `ask_failed` line, as Part J names them.
        for refused in [Half::Standard, Half::PromptOff, Half::Unread].map(|half| half.refused().expect("refused")) {
            assert!(["token", "linked", "start"].contains(&refused.step));
        }
        assert_eq!(StartStep::Start.word(), "start");
        // Windows' own numbers for the three types.
        assert_eq!((ELEVATION_DEFAULT, ELEVATION_FULL, ELEVATION_LIMITED), (1, 2, 3));
    }

    /// A made-up pairing, as the pairing file would hold it.
    fn a_pairing(key: [u8; 32]) -> Loaded {
        Loaded::Paired(Pairing { key, up: bond::channel_name(&[3; 16]), down: bond::channel_name(&[4; 16]) })
    }

    /// The id of a made-up pairing.
    fn id_of(key: [u8; 32]) -> String {
        match a_pairing(key) {
            Loaded::Paired(pairing) => pairing.id().expect("the id"),
            _ => unreachable!(),
        }
    }

    /// A build with the bond keeps it in the files for a pairing from the pairing file; the
    /// development pairing starts on its fixed bond, ticked as after a bond, kept in memory.
    #[test]
    fn what_is_kept_at_start_depends_on_where_the_pairing_comes_from() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let made = Made { secret: Secret(OTHER_KEY), up: bond::channel_name(&[1; 16]), down: bond::channel_name(&[2; 16]), made: T };
        store.write_bond(&id_of(KEY), &made).unwrap();
        store.write_control(&id_of(KEY), Record { seen: T, starts: 1, tries: 1, dead: false }, true).unwrap();
        let (keep, removed, loaded) = keep_at_start(&PairingSource::File, &store, a_pairing(KEY));
        assert_eq!(removed, None);
        assert_eq!(keep.bond().is_some(), crate::CONTROL);
        assert_eq!(keep.allow(), crate::CONTROL);
        assert!(matches!(loaded, Loaded::Paired(_)));
        // Another pairing in the file: the old pairing's files are stale, and go.
        let (keep, removed, _) = keep_at_start(&PairingSource::File, &store, a_pairing(OTHER_KEY));
        assert_eq!(keep.bond(), None);
        assert!(!keep.allow());
        if crate::CONTROL {
            assert_eq!(removed, Some(Removed::StaleFile));
            assert_eq!(store.read_bond(&id_of(KEY)), store::Found::Missing);
        }
        // The pairing file read for what it holds.
        assert_eq!(with_id(Loaded::NotPaired, Pairing::id).1, Holds::Nothing);
        assert_eq!(with_id(Loaded::Unusable("the pairing file can't be read"), Pairing::id).1, Holds::Unusable);
        assert_eq!(with_id(a_pairing(KEY), Pairing::id).1, Holds::Pairing(id_of(KEY)));
        assert_ne!(id_of(KEY), id_of(OTHER_KEY));
        // A pairing whose id can't be made can't be tied to its files: it can't be used at all,
        // so no key of it opens a `start`, and its QR key never stands in for its bond.
        let (loaded, holds) = with_id(a_pairing(KEY), |_| Err(CryptoError("made up".into())));
        assert_eq!(holds, Holds::Unusable);
        assert!(matches!(loaded, Loaded::Unusable(_)), "{loaded:?}");
        #[cfg(feature = "dev")]
        {
            let (keep, removed, _) = keep_at_start(&PairingSource::Development, &store, Loaded::Paired(pairing::development_bond()));
            assert_eq!(removed, None);
            let made = keep.bond().expect("the development bond");
            let fixed = pairing::development_bond();
            assert_eq!((made.secret.bytes(), &made.up, &made.down), (&fixed.key, &fixed.up, &fixed.down));
            assert!(keep.setup().bonded && keep.allow());
        }
    }

    /// A change of the tick is saved, then logged as `allow_control` with `saved`. If the control
    /// file can't be written, `saved` is false, the failed write is logged, and the tick stands
    /// for the run.
    #[test]
    fn allow_control_says_whether_the_tick_was_saved() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let (mut keep, _) = FileKeep::open(&store, Holds::Pairing(id_of(KEY)));
        let made = Made { secret: Secret(OTHER_KEY), up: bond::channel_name(&[1; 16]), down: bond::channel_name(&[2; 16]), made: T };
        keep.write_bond(&made).unwrap();
        let allow = |on: bool, by: &'static str, saved: bool| {
            line("allow_control", vec![("on", on.into()), ("by", by.into()), ("saved", saved.into())])
        };
        assert_eq!(keep_allow(&mut keep, true, "bond"), [allow(true, "bond", true)]);
        let kept = Record { seen: T, starts: 0, tries: 0, dead: false };
        assert_eq!(store.read_control(&id_of(KEY)), store::Found::Ours((kept, true)));
        std::fs::create_dir(temp.path().join("screen-control.json.tmp")).unwrap();
        let lines = keep_allow(&mut keep, false, "tray");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0], allow(false, "tray", false));
        assert_eq!((lines[1].event, &lines[1].fields[0]), ("save_failed", &("file", "control".into())));
        assert!(!keep.allow());
        assert_eq!(store.read_control(&id_of(KEY)), store::Found::Ours((kept, true)));
        // The pairing file can't be used for a while: its files are left as they are, ticked, so
        // the untick isn't saved. Nothing failed, so nothing more is logged.
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let (mut keep, _) = FileKeep::open(&store, Holds::Pairing(id_of(KEY)));
        keep.write_bond(&made).unwrap();
        keep.save_allow(true).unwrap();
        keep.pairing(Holds::Unusable);
        assert_eq!(keep_allow(&mut keep, false, "pairing"), [allow(false, "pairing", false)]);
        assert_eq!(store.read_control(&id_of(KEY)), store::Found::Ours((kept, true)));
        // No pairing at all: its files go, and no file reads as unticked.
        keep.pairing(Holds::Nothing);
        assert_eq!(keep_allow(&mut keep, false, "pairing"), [allow(false, "pairing", true)]);
        // A bond file that can't be read: the files are left as they are, so nothing is saved.
        let (mut keep, _) = FileKeep::open(&store, Holds::Pairing(id_of(KEY)));
        keep.write_bond(&made).unwrap();
        keep.save_allow(true).unwrap();
        std::fs::write(store.bond_file(), b"damaged").unwrap();
        let (mut keep, _) = FileKeep::open(&store, Holds::Pairing(id_of(KEY)));
        assert_eq!(keep_allow(&mut keep, false, "tray"), [allow(false, "tray", false)]);
        assert_eq!(store.read_control(&id_of(KEY)), store::Found::Ours((kept, true)));
        // Kept in memory, as the development build does: always saved.
        let mut keep = MemoryKeep::bonded(made);
        assert_eq!(keep_allow(&mut keep, false, "hotkey"), [allow(false, "hotkey", true)]);
        assert!(!keep.allow());
    }

    /// `bond_removed`, with its reason and nothing else.
    #[test]
    fn a_bond_removed_is_logged_with_its_reason() {
        for (removed, word) in [(Removed::Paired, "paired"), (Removed::Unpaired, "unpaired"), (Removed::StaleFile, "stale_file")] {
            assert_eq!(removed_line(removed), line("bond_removed", vec![("reason", word.into())]));
        }
    }

    /// Once a bond is made only its keys open a `start`: the QR key's start is unopened, and so is
    /// anything the QR pairing's listener still had on its way. Its channels are the new names.
    #[test]
    fn a_made_bond_gives_new_keys_and_channels_and_the_qr_key_opens_nothing() {
        let made = Made { secret: Secret(OTHER_KEY), up: bond::channel_name(&[1; 16]), down: bond::channel_name(&[2; 16]), made: T };
        let paired = bond_pairing(&made).expect("the keys");
        assert_eq!((&paired.up, &paired.down), (&made.up, &made.down));
        // The QR pairing's reader, at generation 2; the bond's switch gives generation 3.
        let mut reader = reader();
        reader.next_pairing(Some(paired.keys));
        let qr_start = sealed(&KEY, Way::Up, &start_text());
        let bond_start = sealed(&OTHER_KEY, Way::Up, &start_text());
        assert!(reader.read(Note::Up { generation: 2, text: bond_start.clone() }).is_empty());
        assert_eq!(
            reader.read(Note::Up { generation: 3, text: qr_start }),
            [log("up_unread", vec![("why", "unopened".into()), ("count", 1.into())])]
        );
        assert_eq!(
            reader.read(Note::Up { generation: 3, text: bond_start.clone() }),
            [opened("start", &bond_start), event(Event::Start { sid: sid(), t: T })]
        );
        // At start, a pairing with a kept bond is used under the bond's keys and names; one without
        // under its own; no pairing, no keys, whatever is kept.
        let pairing = || Some(Paired { keys: keys(&KEY), up: bond::channel_name(&[3; 16]), down: bond::channel_name(&[4; 16]) });
        let used = in_force(pairing(), Some(made.clone())).expect("the keys").expect("paired");
        assert_eq!((&used.up, &used.down), (&made.up, &made.down));
        let mut check = NoteReader::new(1, Some(used.keys));
        assert!(matches!(check.read(Note::Up { generation: 1, text: bond_start.clone() }).last(), Some(Step::Event(Event::Start { .. }))));
        let used = in_force(pairing(), None).expect("the keys").expect("paired");
        assert_eq!(used.up, bond::channel_name(&[3; 16]));
        assert!(in_force(None, Some(made)).expect("nothing to make").is_none());
    }

    /// A bond message that doesn't fit the bond as it stands is counted with the `ctl` texts the
    /// helper can't read, in the same count.
    #[test]
    fn a_bond_message_that_doesnt_fit_is_counted_with_the_unread_ctl_texts() {
        let mut reader = reader();
        let unread = |count: u64| log("ctl_unread", vec![("session", 4.into()), ("count", count.into())]);
        assert_eq!(reader.read(Note::Link { number: 4, event: FromLink::Ctl("not a message".into()) }), [unread(1)]);
        assert_eq!(Step::Log(reader.unread_ctl(4)), unread(2));
    }

    /// What control starts with comes from what is kept: a bond and its tick, or neither.
    #[test]
    fn control_starts_with_what_is_kept() {
        let made = Made { secret: Secret(OTHER_KEY), up: bond::channel_name(&[1; 16]), down: bond::channel_name(&[2; 16]), made: T };
        let (setup, _) = control_at_start(Started::Normally, &MemoryKeep::bonded(made));
        assert_eq!(setup, ControlSetup { elevated: false, bonded: true, allow: true });
        let (setup, _) = control_at_start(Started::Normally, &MemoryKeep::default());
        assert_eq!(setup, ControlSetup { elevated: false, bonded: false, allow: false });
    }

    /// From build step 5 the installed build (`inject`) has the bond. A pairing file written 11
    /// minutes ago by a stage 1 Setup, with no bond and no control file, is read as that build
    /// reads it at start: it is dead at once, its window over, before any start is answered.
    #[test]
    fn an_old_pairing_with_no_bond_reads_dead_at_once() {
        // Both builds with control have the bond's rules: the installed one and this one.
        assert_eq!(crate::CONTROL, cfg!(any(feature = "dev", feature = "inject")));
        assert!(crate::CONTROL, "the tests run in a build with control");
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        std::fs::write(store.pairing_file(), b"made-up").unwrap();
        let eleven_minutes_ago = SystemTime::now() - Duration::from_secs(11 * 60);
        std::fs::File::options().write(true).open(store.pairing_file()).unwrap().set_modified(eleven_minutes_ago).unwrap();
        let (keep, removed, loaded) = keep_at_start(&PairingSource::File, &store, a_pairing(KEY));
        assert_eq!(removed, None);
        assert!(matches!(loaded, Loaded::Paired(_)));
        let setup = keep.setup();
        assert!(!setup.bonded && setup.saved.is_none() && !setup.unreadable, "{setup:?}");
        let mut out = Vec::new();
        let bond = bond::Bond::new(setup, bond::system_random(), now(), &mut out);
        assert_eq!(bond.dead(), Some(bond::Dead::Window));
        assert!(out.contains(&bond::Out::Log(line("pairing_dead", vec![("reason", "window".into())]))), "{out:?}");
        assert!(out.contains(&bond::Out::Dead(bond::Dead::Window)), "{out:?}");
        assert!(!out.iter().any(|said| matches!(said, bond::Out::Log(line) if line.event == "pairing_seen")), "{out:?}");
        assert_eq!(bond::Dead::Window.status(), "Pairing ran out. Pair again in RigWake Setup.");
    }

    /// The helper with the Timer is 0.7.0: `started` and `hello` say so.
    #[test]
    fn the_helper_says_version_0_7_0() {
        assert_eq!(VERSION, "0.7.0");
    }

    /// The model's commands, and the bad network for `inp`.
    #[cfg(feature = "dev")]
    #[test]
    fn the_model_and_chaos_commands_become_their_steps() {
        let mut reader = reader();
        let test = |reader: &mut NoteReader, text: &str| reader.read(Note::Test(text.into()));
        let said = |fields: Vec<(&'static str, Value)>| log("test", fields);
        // A permission prompt taking the screen, and gone.
        assert_eq!(test(&mut reader, "secure on"), [said(vec![("command", "secure".into()), ("on", true.into())]), Step::Secure(true)]);
        assert_eq!(test(&mut reader, "secure off"), [said(vec![("command", "secure".into()), ("on", false.into())]), Step::Secure(false)]);
        // What the model says has the keyboard.
        for (what, front) in [("normal", Front::Normal), ("admin", Front::Admin), ("none", Front::Nothing)] {
            let line = format!("front {what}");
            assert_eq!(test(&mut reader, &line), [said(vec![("command", "front".into()), ("what", what.into())]), Step::Front(front)]);
        }
        assert_eq!(
            test(&mut reader, "chaos 10 20 30"),
            [
                said(vec![("command", "chaos".into()), ("loss", 10.into()), ("reorder", 20.into()), ("repeat", 30.into())]),
                Step::Chaos(Some((10, 20, 30)))
            ]
        );
        assert_eq!(test(&mut reader, "chaos off"), [said(vec![("command", "chaos".into()), ("on", false.into())]), Step::Chaos(None)]);
    }

    /// `reach normal` and `reach full`: read whole, logged, and handed to the input thread.
    #[cfg(feature = "dev")]
    #[test]
    fn reach_full_and_reach_normal_are_read() {
        use crate::input::gate::Reach;
        assert_eq!(parse_test_command("reach full"), Some(TestCommand::Reach(Reach::Full)));
        assert_eq!(parse_test_command("reach normal\r\n"), Some(TestCommand::Reach(Reach::Normal)));
        for odd in ["reach", "reach Full", "reach admin", "reach full now", "reach  full", "REACH FULL", " reach full"] {
            assert_eq!(parse_test_command(odd), None, "{odd:?}");
        }
        let mut reader = reader();
        let said = |what: &'static str| log("test", vec![("command", "reach".into()), ("what", what.into())]);
        assert_eq!(reader.read(Note::Test("reach full".into())), [said("full"), Step::Reach(Reach::Full)]);
        assert_eq!(reader.read(Note::Test("reach normal".into())), [said("normal"), Step::Reach(Reach::Normal)]);
    }

    /// `desktop prompt|lock|signin|normal` under full: a change of desktop for the model, the session
    /// and the ask. The reader's reach follows `reach full|normal`.
    #[cfg(feature = "dev")]
    #[test]
    fn under_full_the_desktop_commands_change_the_desktop() {
        let mut reader = reader();
        reader.read(Note::Test("reach full".into()));
        let said = |what: &'static str| log("test", vec![("command", "desktop".into()), ("what", what.into())]);
        for (text, what, desk) in [
            ("desktop prompt", "prompt", Desk::Prompt),
            ("desktop lock", "lock", Desk::Lock),
            ("desktop signin", "signin", Desk::Signin),
            ("desktop normal", "normal", Desk::Normal),
        ] {
            assert_eq!(reader.read(Note::Test(text.into())), [said(what), Step::Desktop(desk)], "{text}");
        }
        // The lock screen under full is a desktop, not stage 2's lock: the pretend lock stays off.
        reader.read(Note::Test("desktop lock".into()));
        assert!(!reader.locked());
    }

    /// A reader a watcher feeds, under full.
    #[cfg(feature = "dev")]
    fn watched() -> NoteReader {
        NoteReader { watched: true, reach: Reach::Full, ..reader() }
    }

    #[cfg(feature = "dev")]
    fn look(name: DeskName, signed_in: Option<bool>) -> Look {
        Look { name, signed_in }
    }

    /// The `desktop` line of one change.
    #[cfg(feature = "dev")]
    fn desktop_line(name: &'static str, desk: &'static str, signed_in: bool, locked: bool, ms: u64) -> LogLine {
        line("desktop", vec![("name", name.into()), ("desk", desk.into()), ("signed_in", signed_in.into()), ("locked", locked.into()), ("ms", ms.into())])
    }

    /// Reading 2: the lock is read at the change to `winlogon` and again before the first press may
    /// pass. A prompt that turns out to be a lock is the lock: its change ends the grant (the
    /// session's own tests), with the stopped mark raised first. The log says how long after the first
    /// read the second was.
    #[cfg(feature = "dev")]
    #[test]
    fn a_prompt_that_reads_locked_before_the_first_press_ends_the_grant() {
        let zero = Instant::now();
        let mut reader = watched();
        let winlogon = look(DeskName::Winlogon, Some(true));
        assert_eq!(reader.looked(winlogon, Some(false), zero), [Event::Desktop(Desk::Prompt)]);
        assert_eq!(reader.take_said(), [desktop_line("winlogon", "prompt", true, false, 0)]);
        let again = |locked: bool, ms: u64| log("lock_again", vec![("locked", locked.into()), ("ms", ms.into())]);
        // The second read agrees with the first: said, and nothing more.
        let mut steps = Vec::new();
        reader.lock_again(false, zero + Duration::from_millis(30), &mut steps);
        assert_eq!(steps, [again(false, 30)]);
        // It finds the lock.
        let mut steps = Vec::new();
        reader.lock_again(true, zero + Duration::from_millis(40), &mut steps);
        assert_eq!(
            steps,
            [again(true, 40), Step::Log(desktop_line("winlogon", "lock", true, true, 40)), event(Event::Desktop(Desk::Lock))]
        );
        assert!(raises_stop(&Event::Desktop(Desk::Lock)));
        assert!(raises_stop(&Event::Desktop(Desk::Signin)));
        for goes_on in [Desk::Normal, Desk::Prompt, Desk::Unreachable] {
            assert!(!raises_stop(&Event::Desktop(goes_on)), "{goes_on:?}");
        }
        // The same from the input thread's own note.
        let mut reader = watched();
        reader.looked(winlogon, Some(false), zero);
        let steps = reader.read(Note::Input(FromInput::LockRead { locked: true }));
        assert_eq!(steps.last(), Some(&event(Event::Desktop(Desk::Lock))));
        // The core's read of each second finds it too.
        let mut reader = watched();
        reader.looked(winlogon, Some(false), zero);
        assert_eq!(reader.own_read(Some(true)), [Event::Desktop(Desk::Lock)]);
    }

    /// Reading 4: every row is fed by the watcher and the core's own reads. The face's word of a lock
    /// ends a grant, as before, and moves nothing: not to the lock screen, and not back.
    #[cfg(feature = "dev")]
    #[test]
    fn no_word_of_the_face_moves_a_row() {
        let face = |news| Note::Face(FromFace::Session(news));
        let zero = Instant::now();
        for (before, desk) in [
            (look(DeskName::Default, Some(true)), Desk::Normal),
            (look(DeskName::Winlogon, Some(true)), Desk::Prompt),
            (look(DeskName::Winlogon, Some(false)), Desk::Signin),
            (look(DeskName::ScreenSaver, Some(true)), Desk::Unreachable),
        ] {
            let mut reader = watched();
            reader.looked(before, Some(false), zero);
            assert_eq!(reader.desk(), desk);
            assert_eq!(reader.read(face(SessionNews::Locked)), [event(Event::SessionAway)], "{desk:?}");
            assert_eq!((reader.desk(), reader.locked()), (desk, false), "{desk:?}");
            assert_eq!(reader.read(face(SessionNews::Unlocked)), [], "{desk:?}");
            assert_eq!((reader.desk(), reader.locked()), (desk, false), "{desk:?}");
        }
        // On the lock screen the face's unlock opens nothing: the core's read and the name do.
        let mut reader = watched();
        reader.looked(look(DeskName::Winlogon, Some(true)), Some(true), zero);
        assert_eq!(reader.read(face(SessionNews::Unlocked)), []);
        assert_eq!(reader.desk(), Desk::Lock);
    }

    /// Under full with a watcher the lock screen is a screen of its own: stage 1's lock is gone while
    /// the secure desktop shows, and holds on every other one.
    #[cfg(feature = "dev")]
    #[test]
    fn a_lock_on_the_secure_desktop_is_the_lock_screen_and_elsewhere_stage_1s() {
        let zero = Instant::now();
        let (winlogon, default) = (look(DeskName::Winlogon, Some(true)), look(DeskName::Default, Some(true)));
        // The lock is read before the name changes: stage 1's lock, then the lock screen without it.
        let mut reader = watched();
        assert_eq!(reader.own_read(Some(true)), [Event::Locked(true)]);
        assert_eq!(reader.looked(winlogon, Some(true), zero), [Event::Desktop(Desk::Lock), Event::Locked(false)]);
        assert!(!reader.locked());
        // Read again each second: nothing new.
        assert_eq!(reader.own_read(Some(true)), []);
        // Unlocked, and the name changes with it.
        assert_eq!(reader.looked(default, Some(false), zero), [Event::Desktop(Desk::Normal)]);
        // From a prompt to the normal desktop while Windows says locked: the lock first, so nothing
        // comes back on before the read says unlocked.
        let mut reader = watched();
        reader.looked(winlogon, Some(false), zero);
        assert_eq!(reader.looked(default, Some(true), zero), [Event::Locked(true), Event::Desktop(Desk::Normal)]);
        assert_eq!(reader.own_read(Some(false)), [Event::Locked(false)]);
        // A read with no answer keeps the one before.
        let mut reader = watched();
        assert_eq!(reader.looked(winlogon, None, zero), [Event::Desktop(Desk::Prompt)]);
        assert_eq!(reader.looked(winlogon, None, zero), []);
    }

    /// The unlock: the desktop can be the normal one a moment before Windows' read says unlocked. A
    /// grant given on the lock screen is suspended meanwhile (the desktop counts as out of reach), for
    /// 3 s at most, and only a lock that is one ends it.
    #[cfg(feature = "dev")]
    #[test]
    fn an_unlock_whose_lock_read_lags_keeps_the_grant_suspended_for_3_s_at_most() {
        let zero = Instant::now();
        let at = |ms: u64| zero + Duration::from_millis(ms);
        let (winlogon, default) = (look(DeskName::Winlogon, Some(true)), look(DeskName::Default, None));
        let unlocking = || {
            let mut reader = watched();
            assert_eq!(reader.looked(winlogon, Some(true), at(0)), [Event::Desktop(Desk::Lock)]);
            assert_eq!(reader.looked(default, Some(true), at(1_000)), [Event::Desktop(Desk::Unreachable)]);
            assert!(!reader.locked());
            reader
        };
        // It suspends, and is no stop.
        let change = crate::desk::change(Desk::Lock, Desk::Unreachable, Reach::Full).expect("a change");
        assert_eq!(change.does, crate::desk::Does::Suspended);
        assert!(!raises_stop(&Event::Desktop(Desk::Unreachable)));
        // The lock is read every 100 ms meanwhile, and at the end of the 3 s, else each second.
        let mut reader = unlocking();
        assert_eq!(reader.next_lock_read(at(1_000)), at(1_100));
        assert_eq!(reader.next_lock_read(at(3_950)), at(4_000));
        assert_eq!(reader.own_read_at(Some(true), at(2_000)), []);
        assert_eq!(reader.own_read_at(None, at(3_000)), []);
        // Unlocked: the normal desktop, where a face must show the red icon first.
        assert_eq!(reader.own_read_at(Some(false), at(3_100)), [Event::Desktop(Desk::Normal)]);
        let change = crate::desk::change(Desk::Unreachable, Desk::Normal, Reach::Full).expect("a change");
        assert_eq!(change.does, crate::desk::Does::GoesOn { wait: false, face_again: true });
        assert_eq!(reader.next_lock_read(at(3_100)), at(4_100));
        // Then locked again: a lock, at once.
        assert_eq!(reader.own_read_at(Some(true), at(3_200)), [Event::Locked(true)]);
        // Still locked after 3 s: a lock, before the desktop.
        let mut reader = unlocking();
        assert_eq!(reader.own_read_at(Some(true), at(3_999)), []);
        assert_eq!(reader.own_read_at(Some(true), at(4_000)), [Event::Locked(true), Event::Desktop(Desk::Normal)]);
        assert_eq!(reader.own_read_at(Some(false), at(5_000)), [Event::Locked(false)]);
        // Back to the secure desktop: the grant ends, whatever the read says there.
        for (locked, desk) in [(true, Desk::Lock), (false, Desk::Prompt)] {
            let mut reader = unlocking();
            assert_eq!(reader.looked(winlogon, Some(locked), at(1_200)), [Event::SessionAway, Event::Desktop(desk)], "{locked}");
            assert!(raises_stop(&Event::SessionAway));
        }
        // Away to any other desktop while it says locked: a lock.
        let mut reader = unlocking();
        assert_eq!(reader.looked(look(DeskName::ScreenSaver, None), Some(true), at(1_200)), [Event::Locked(true)]);
        // Nothing that may bring control back passes the read: the desktop stays out of reach.
        let mut reader = unlocking();
        assert_eq!(read_first(&mut reader, Event::FaceShown { red: true }, || Some(true)), [Event::FaceShown { red: true }]);
        assert_eq!(reader.desk(), Desk::Unreachable);
    }

    /// Step 2's rule holds with the watcher: another account's desktop, and a prompt on it, shows as
    /// locked. The lock screen and the sign-in screen are served whoever is signed in.
    #[cfg(feature = "dev")]
    #[test]
    fn another_accounts_desktop_is_locked_and_the_lock_and_signin_screens_are_served() {
        let zero = Instant::now();
        let (winlogon, default) = (look(DeskName::Winlogon, Some(true)), look(DeskName::Default, None));
        let mut reader = watched();
        assert_eq!(reader.other_at_screen(true), Some(Event::Locked(true)));
        // Its lock screen: served. Its desktop again: locked before the change, so nothing shows.
        assert_eq!(reader.looked(winlogon, Some(true), zero), [Event::Desktop(Desk::Lock), Event::Locked(false)]);
        assert!(!reader.locked());
        assert_eq!(reader.looked(default, Some(false), zero), [Event::Locked(true), Event::Desktop(Desk::Normal)]);
        // While the lock read lags behind its unlock too.
        reader.looked(winlogon, Some(true), zero);
        assert_eq!(reader.looked(default, Some(true), zero), [Event::Locked(true), Event::Desktop(Desk::Unreachable)]);
        // A prompt on its desktop is its own: locked. One that turns out to be the lock is served.
        let mut reader = watched();
        reader.other_at_screen(true);
        assert_eq!(reader.looked(winlogon, Some(false), zero), [Event::Desktop(Desk::Prompt)]);
        assert!(reader.locked());
        assert_eq!(reader.own_read_at(Some(true), zero), [Event::Desktop(Desk::Lock), Event::Locked(false)]);
        // The sign-in screen, then another account signs in: the ask made at that change says so
        // before the desktop does.
        let mut reader = watched();
        reader.looked(look(DeskName::Winlogon, Some(false)), Some(false), zero);
        assert_eq!(reader.desk(), Desk::Signin);
        assert_eq!(reader.other_at_screen(true), None);
        assert_eq!(reader.looked(default, Some(false), zero), [Event::Locked(true), Event::Desktop(Desk::Normal)]);
        // That ask comes before the look is read, and leaves the next one, for a face, due at once.
        let core = core_path().replace("\r\n", "\n");
        assert!(core.contains("self.who_at_a_change(Instant::now());\n        let read = self.read_now();\n        let events = self.reader.looked("));
        let mut sign_in = SignIn::new(AccountId::parse(OWNER_ID));
        sign_in.heard(zero, Some(OTHER_ID));
        assert!(!sign_in.due(zero, false));
        sign_in.ask_again();
        assert!(sign_in.due(zero, false) && !sign_in.due(zero, true));
        assert!(sign_in.other());
    }

    /// Part D: the watcher's look comes as a note, and goes to the executor, which reads the lock right
    /// after it. Without a watcher thread the installed build stays as helper 0.3.0.
    #[cfg(feature = "dev")]
    #[test]
    fn the_watchers_look_goes_to_the_executor() {
        for look in [look(DeskName::Winlogon, Some(true)), look(DeskName::Default, None)] {
            assert_eq!(watched().read(Note::Looked(look)), [Step::Looked(look)]);
        }
        let core = core_path().replace("\r\n", "\n");
        assert!(core.contains("Step::Looked(look) => self.looked(look),"));
        assert!(core.contains("let watched = start_watch(at, &notes, &log);"));
        assert!(core.contains("reader.watched = watched;"));
    }

    /// With no watcher, as in an installed build whose watcher couldn't start, and under `reach
    /// normal`, the reader is helper 0.3.0's: no look gives a change, a lock is stage 1's, and the
    /// face's lock adds to it.
    #[cfg(feature = "dev")]
    #[test]
    fn with_no_watcher_a_lock_is_what_it_was() {
        for mut reader in [NoteReader { reach: Reach::Full, ..reader() }, NoteReader { watched: true, ..reader() }] {
            assert_eq!(reader.looked(look(DeskName::Winlogon, Some(true)), Some(true), Instant::now()), []);
            assert_eq!((reader.desk(), reader.locked()), (Desk::Normal, false));
            assert_eq!(reader.own_read(Some(true)), [Event::Locked(true)]);
            assert_eq!(reader.own_read(Some(false)), [Event::Locked(false)]);
            let face = |news| Note::Face(FromFace::Session(news));
            assert_eq!(reader.read(face(SessionNews::Locked)), [event(Event::Locked(true))]);
            assert_eq!(reader.read(face(SessionNews::Unlocked)), [event(Event::Locked(false))]);
            assert_eq!(reader.take_said(), []);
        }
    }

    /// Before a change of desktop is handed on the core reads the lock again, as before anything that
    /// may bring control back. A change that read overtook is not handed on after it.
    #[cfg(feature = "dev")]
    #[test]
    fn a_change_the_lock_read_overtook_is_not_handed_on() {
        let mut reader = watched();
        let events = reader.looked(look(DeskName::Winlogon, Some(true)), Some(false), Instant::now());
        assert_eq!(events, [Event::Desktop(Desk::Prompt)]);
        assert_eq!(read_first(&mut reader, Event::Desktop(Desk::Prompt), || Some(true)), [Event::Desktop(Desk::Lock)]);
        // One it agrees with is.
        assert_eq!(read_first(&mut reader, Event::Desktop(Desk::Lock), || Some(true)), [Event::Desktop(Desk::Lock)]);
        // A thread's word is always handed on, after the change the read found.
        let moved = Event::InputMoved { n: 1, result: Ok(()) };
        assert_eq!(read_first(&mut reader, moved.clone(), || Some(false)), [Event::Desktop(Desk::Prompt), moved]);
    }

    /// The development build's watcher: each desktop command is a look that the same rules read, and
    /// the pretend read says locked on the pretend lock screen only.
    #[cfg(feature = "dev")]
    #[test]
    fn the_desktop_commands_are_looks_of_a_pretend_watcher() {
        for desk in Desk::ALL {
            let look = PretendWatch(desk).look();
            assert_eq!(crate::desk::classify(look, desk == Desk::Lock), desk);
        }
        let pretend = PretendRead::default();
        pretend.stand_on(Desk::Lock);
        assert_eq!(pretend.locked(), Some(true));
        for desk in [Desk::Prompt, Desk::Signin, Desk::Normal] {
            pretend.stand_on(desk);
            assert_eq!(pretend.locked(), WindowsRead.locked(), "{desk:?}");
        }
        // `lock read on` still says locked wherever it is.
        pretend.on.store(true, Ordering::Release);
        assert_eq!(pretend.locked(), Some(true));
    }

    /// `move fail input|capture` and `move ok`: whether the thread's next move to another desktop
    /// fails, as when Windows refuses it.
    #[cfg(feature = "dev")]
    #[test]
    fn the_move_commands_say_whether_a_move_fails() {
        let mut reader = reader();
        for (text, what, test) in [
            ("move fail input", "fail_input", MoveTest::FailInput),
            ("move fail capture", "fail_capture", MoveTest::FailCapture),
            ("move ok", "ok", MoveTest::Ok),
        ] {
            let said = log("test", vec![("command", "move".into()), ("what", what.into())]);
            assert_eq!(reader.read(Note::Test(text.into())), [said, Step::Move(test)], "{text}");
        }
        for odd in ["move", "move fail", "move fail both", "move input", "move fails input", "move  ok"] {
            assert_eq!(parse_test_command(odd), None, "{odd:?}");
        }
    }

    /// The ask's judge sees the normal desktop only with no lock, no pretend prompt and no pretend
    /// screen of the secure desktop: a question due off it waits.
    #[cfg(feature = "dev")]
    #[test]
    fn a_question_waits_off_the_normal_desktop() {
        assert!(on_the_desktop(false, false, Desk::Normal));
        for desk in [Desk::Prompt, Desk::Lock, Desk::Signin, Desk::Unreachable] {
            assert!(!on_the_desktop(false, false, desk), "{desk:?}");
        }
        assert!(!on_the_desktop(true, false, Desk::Normal));
        assert!(!on_the_desktop(false, true, Desk::Normal));
    }

    /// Under normal each desktop command is exactly the stage 2 command it stands for: `desktop
    /// prompt` is `secure on`, `desktop lock` and `desktop signin` are `lock on`, and `desktop
    /// normal` is `secure off` then `lock off`. Only the log line's words differ.
    #[cfg(feature = "dev")]
    #[test]
    fn under_normal_the_desktop_commands_are_stage_2s() {
        let steps = |reader: &mut NoteReader, texts: &[&str]| -> Vec<Step> {
            texts.iter().flat_map(|text| reader.read(Note::Test((*text).into()))).filter(|step| !matches!(step, Step::Log(_))).collect()
        };
        for (desk, stage_2) in [
            ("desktop prompt", &["secure on"][..]),
            ("desktop lock", &["lock on"][..]),
            ("desktop signin", &["lock on"][..]),
            ("desktop normal", &["secure off", "lock off"][..]),
        ] {
            // From the normal desktop, and from a pretend lock and prompt.
            for before in [&[][..], &["lock on"][..], &["secure on", "lock on"][..]] {
                let (mut one, mut two) = (reader(), reader());
                steps(&mut one, before);
                steps(&mut two, before);
                assert_eq!(steps(&mut one, &[desk]), steps(&mut two, stage_2), "{desk} after {before:?}");
                assert_eq!(one.locked(), two.locked(), "{desk} after {before:?}");
            }
        }
        // No step of full's ever comes under normal.
        let mut reader = reader();
        for text in ["desktop prompt", "desktop lock", "desktop signin", "desktop normal"] {
            assert!(!steps(&mut reader, &[text]).iter().any(|step| matches!(step, Step::Desktop(_))), "{text}");
        }
    }

    /// `pause old` and `pause new`: read whole, logged, and handed to control. `pause old` makes
    /// the helper answer the page's `pause` as helper 0.2.0 does.
    #[cfg(feature = "dev")]
    #[test]
    fn pause_old_and_pause_new_are_read() {
        assert_eq!(parse_test_command("pause old"), Some(TestCommand::PauseOld(true)));
        assert_eq!(parse_test_command("pause new\n"), Some(TestCommand::PauseOld(false)));
        for odd in ["pause", "pause Old", "pause older", "pause old now", "pause  old", "PAUSE OLD", " pause new"] {
            assert_eq!(parse_test_command(odd), None, "{odd:?}");
        }
        let mut reader = reader();
        let said = |what: &'static str| log("test", vec![("command", "pause".into()), ("what", what.into())]);
        assert_eq!(reader.read(Note::Test("pause old".into())), [said("old"), Step::PauseOld(true)]);
        assert_eq!(reader.read(Note::Test("pause new".into())), [said("new"), Step::PauseOld(false)]);
    }

    /// The development build's stop hotkey: no real registration, the same orders, notes and lines
    /// as the two stop threads'. Taken, or none given on the secure desktop: all four forms are
    /// missing there. A give-back has nothing to say.
    #[cfg(feature = "dev")]
    #[test]
    fn the_hotkey_stand_in_answers_as_the_stop_threads_will() {
        use StopDesk::{Normal, Secure};
        let mut keys = StandInKeys::default();
        let register = |desk| HotkeyOrder::Register { g: 3, desk, again: false };
        let answer = |desk, missing| vec![StopNote::Registered { g: 3, desk, again: false, missing }];
        for (desk, taken, secure_none, missing) in [
            (Normal, false, true, Forms::NONE),
            (Normal, true, false, Forms::ALL),
            (Secure, true, false, Forms::NONE),
            (Secure, false, true, Forms::ALL),
        ] {
            (keys.taken, keys.secure_none) = (taken, secure_none);
            assert_eq!(keys.carry(register(desk)), answer(desk, missing), "{desk:?} {taken} {secure_none}");
        }
        assert_eq!(keys.carry(HotkeyOrder::GiveBack { g: 3 }), []);
        assert_eq!(keys.carry(HotkeyOrder::MakeRoom { g: 3, desk: Normal }), [StopNote::MadeRoom { g: 3, desk: Normal }]);
        // `stopkey heard`: the stopped mark first, then the note, and only for a set held there.
        let kill = KillSwitch::default();
        kill.publish(6);
        let heard = |keys: &StandInKeys| {
            let heard = std::cell::RefCell::new(Vec::new());
            keys.press_secure(&kill, &|note| heard.borrow_mut().push((note, kill.stopped())));
            heard.into_inner()
        };
        assert_eq!((heard(&keys), kill.stopped()), (vec![], 0));
        keys.secure_none = false;
        assert_eq!(keys.carry(HotkeyOrder::HoldFirst { again: false }), [StopNote::FirstHeld { again: false, missing: Forms::NONE }]);
        assert_eq!(heard(&keys), [(StopNote::Pressed { desk: Secure }, 6)]);
    }

    /// Reading 5: a press on the secure desktop is made from a stop thread's note and nowhere else.
    /// Outside the tests the core names the event where it is made and where it raises the mark, and
    /// no other file but the session, which takes it, names it at all.
    #[test]
    fn only_a_stop_thread_makes_a_press_on_the_secure_desktop() {
        let core = core_path();
        assert_eq!(core.matches("desk: StopDesk::Secure } => Event::SecureStopKey").count(), 1);
        assert_eq!(core.matches("=> Event::SecureStopKey").count(), 1);
        assert_eq!(core.matches("Event::SecureStopKey").count(), 3, "made, raised, and the question up");
        for (file, text) in [
            ("channel.rs", include_str!("channel.rs")),
            ("parts.rs", include_str!("parts.rs")),
            ("face.rs", include_str!("face.rs")),
            ("tray.rs", include_str!("tray.rs")),
            ("desk.rs", include_str!("desk.rs")),
        ] {
            assert!(!text.contains("SecureStopKey") && !text.contains("SaveStopHeard"), "{file}");
        }
    }

    /// The real stop key's notes, from the stop thread: a press is logged by the fixed word alone
    /// and stops control as the stop hotkey; a registration's answer goes to the session as it is.
    #[test]
    fn a_press_of_the_stop_key_is_logged_and_stops_control() {
        let mut reader = reader();
        assert_eq!(
            reader.read(Note::Stop(StopNote::Pressed { desk: StopDesk::Normal })),
            [log("hotkey", vec![("what", "pressed".into()), ("desk", "normal".into())]), event(Event::StopControl(StopBy::Hotkey))]
        );
        // On the secure desktop it is the first press there too, so it has its own event.
        assert_eq!(
            reader.read(Note::Stop(StopNote::Pressed { desk: StopDesk::Secure })),
            [log("hotkey", vec![("what", "pressed".into()), ("desk", "secure".into())]), event(Event::SecureStopKey)]
        );
        // The session's thread raises the stopped mark for it too, after the stop thread's own.
        assert!(raises_stop(&Event::StopControl(StopBy::Hotkey)) && raises_stop(&Event::SecureStopKey));
        for (missing, forms) in [(Forms::NONE, 4), (Forms { win: true, shift_win: true, ..Forms::NONE }, 2), (Forms::ALL, 0)] {
            for (desk, again) in [(StopDesk::Normal, false), (StopDesk::Secure, false), (StopDesk::Secure, true)] {
                assert_eq!(
                    reader.read(Note::Stop(StopNote::Registered { g: 4, desk, again, missing })),
                    [registered(desk.word(), again, forms), event(Event::HotkeyRegistered { g: 4, desk, missing })]
                );
            }
            assert_eq!(
                reader.read(Note::Stop(StopNote::FirstHeld { again: true, missing })),
                [registered("secure", true, forms), event(Event::FirstHeld { missing })]
            );
        }
        // On the way out, a press is let go: the helper is closing.
        for desk in StopDesk::BOTH {
            assert_eq!(closing_steps(Note::Stop(StopNote::Pressed { desk })), []);
        }
    }

    /// Step 3, Part F: a stop thread that ended by itself is a failure line with its desktop and
    /// Windows' number, and the session ends any grant. It is no stop of the owner's, so it ends no
    /// question and unticks nothing. On the way out it is nothing: the thread was told to end.
    #[test]
    fn a_stop_thread_that_ended_is_logged_and_told_to_the_session() {
        let mut reader = reader();
        for desk in StopDesk::BOTH {
            let said = Step::Log(stop_failed_line(desk, "ended", 6));
            assert_eq!(reader.read(Note::Stop(StopNote::Ended { desk, err: 6 })), [said, event(Event::StopThreadEnded { desk })]);
            assert!(!raises_stop(&Event::StopThreadEnded { desk }), "the thread raised the mark itself");
            assert_eq!(closing_steps(Note::Stop(StopNote::Ended { desk, err: 0 })), []);
        }
        // Each failure of a stop thread names its desktop, its step and Windows' number, and no text.
        assert_eq!(
            stop_failed_line(StopDesk::Secure, "open", 5),
            line("hotkey_failed", vec![("desk", "secure".into()), ("step", "open".into()), ("err", 5.into())])
        );
    }

    /// A made-up code: the transcript hash's first 4 bytes are the number.
    fn a_code(number: u32) -> bond::Code {
        let mut t = [0; 32];
        t[..4].copy_from_slice(&number.to_be_bytes());
        bond::Code::of(&t)
    }

    /// Windows refused both ways to hide the ask's window: it is never shown and never says
    /// `shown`, so the bond hears "not hidden" and ends `nohide` with its try given back
    /// (`parts::Asks`). A build with no ask answers the same at once.
    #[test]
    fn a_window_windows_wont_hide_is_answered_not_hidden() {
        assert_eq!(codeview::hide(|_| false), None);
        assert_eq!(not_shown(3), Event::CodeShown { window: 3, hidden: None });
        // Monitor is taken when Windows refuses the first.
        assert_eq!(codeview::hide(|affinity| affinity == codeview::Affinity::Monitor), Some(Hidden::Monitor));
    }

    /// Lock PC waits for the input thread's word that the grant is over (its counts), so the ups
    /// go before Windows locks; or 1 s, then locks anyway. Each lock is done once.
    #[test]
    fn the_pc_is_locked_after_the_grants_release_or_1_s() {
        assert_eq!(LOCK_WAIT, Duration::from_secs(1));
        let start = Instant::now();
        let pc = |number, g| LockFor::Pc { number, g };
        let mut wait = LockWait::default();
        assert_eq!(wait.deadline(), None);
        wait.wait(pc(2, 7), 7, start);
        assert_eq!(wait.deadline(), Some(start + LOCK_WAIT));
        // Another grant's counts, and the clock inside the second, lock nothing.
        assert_eq!(wait.counted(6), []);
        assert_eq!(wait.overdue(start + Duration::from_millis(999)), []);
        // The word that grant 7 is over: locked now, once.
        assert_eq!(wait.counted(7), [pc(2, 7)]);
        assert_eq!(wait.counted(7), []);
        assert_eq!(wait.overdue(start + Duration::from_secs(5)), []);
        assert_eq!(wait.deadline(), None);
        // No word within the second: locked anyway, once.
        wait.wait(pc(3, 8), 8, start);
        assert_eq!(wait.overdue(start + LOCK_WAIT), [pc(3, 8)]);
        assert_eq!(wait.overdue(start + LOCK_WAIT), []);
        assert_eq!(wait.counted(8), []);
        // On the way out, a lock that still waits is done.
        wait.wait(pc(4, 9), 9, start);
        assert_eq!(wait.take_all(), [pc(4, 9)]);
        assert_eq!(wait.take_all(), []);
        assert_eq!(wait.deadline(), None);
    }

    /// Stage 3, step 2, Part F (rule 13): the lock an away chain owes waits as Lock PC does, for the
    /// counts of the chain's newest grant or for 1 s, so every key is let go first. It is said with
    /// its word, and is there to be done at a sleep or on the way out.
    #[test]
    fn the_lock_owed_waits_for_the_grants_release_or_1_s() {
        let start = Instant::now();
        let again = LockFor::Again { why: "bye" };
        let mut wait = LockWait::default();
        wait.wait(again, 3, start);
        assert!(wait.waits_again());
        assert_eq!(wait.counted(2), []);
        assert_eq!(wait.counted(3), [again]);
        assert!(!wait.waits_again());
        wait.wait(LockFor::Again { why: "late" }, 3, start);
        assert_eq!(wait.overdue(start + LOCK_WAIT), [LockFor::Again { why: "late" }]);
        wait.wait(again, 4, start);
        wait.wait(LockFor::Pc { number: 2, g: 5 }, 5, start);
        assert_eq!(wait.take_all(), [again, LockFor::Pc { number: 2, g: 5 }]);
        // Its read comes 2 s after the face was told, with its word.
        let mut checks = LockChecks::default();
        checks.asked(again, true, start);
        assert_eq!(checks.due(start + LOCK_CHECK), [LockCheck { lock: again, asked: true, at: start + LOCK_CHECK }]);
    }

    /// Reading 13: the mark is cleared when nobody is signed in: Windows says nobody, or the
    /// desktop is the sign-in screen.
    #[test]
    fn nobody_is_signed_in_by_windows_word_or_at_the_sign_in_screen() {
        assert!(nobody_signed_in(Some(Who::Nobody), Desk::Normal));
        assert!(nobody_signed_in(None, Desk::Signin));
        for who in [None, Some(Who::Owner), Some(Who::Other)] {
            for desk in [Desk::Normal, Desk::Prompt, Desk::Lock, Desk::Unreachable] {
                assert!(!nobody_signed_in(who, desk), "{who:?} {desk:?}");
            }
        }
    }

    /// A lock read that says what it is told: Windows' answer as a test needs it.
    struct Says(Option<bool>);

    impl LockRead for Says {
        fn locked(&self) -> Option<bool> {
            self.0
        }
    }

    /// Step 2, 2.2: the core reads the lock itself, each second, and a lock its read finds ends the
    /// grant (the session's own tests: a lock ends it) with no word from the face.
    #[test]
    fn the_grant_ends_on_the_cores_own_lock_read_with_no_word_from_the_face() {
        assert_eq!(LOCK_READ_EVERY, Duration::from_secs(1));
        let mut reader = reader();
        assert_eq!(reader.own_read(Some(false)), []);
        // The face says nothing; the core's read finds the PC locked: the session hears it, once.
        assert_eq!(reader.own_read(Some(true)), [Event::Locked(true)]);
        assert!(reader.locked());
        assert_eq!(reader.own_read(Some(true)), []);
        // A read Windows couldn't answer changes nothing.
        assert_eq!(reader.own_read(None), []);
        assert!(reader.locked());
        // Its read of the unlock gives the PC back.
        assert_eq!(reader.own_read(Some(false)), [Event::Locked(false)]);
        assert!(!reader.locked());
        // The read the executor makes, with a line when Windows stops answering and when it answers
        // again, and none while nothing changes.
        let mut unread = false;
        let said = |what: &'static str| Some(LogLine { event: "lock_read", fields: vec![("what", what.into())] });
        assert_eq!(read_lock_with(&Says(Some(true)), &mut unread), (Some(true), None));
        assert_eq!(read_lock_with(&Says(None), &mut unread), (None, said("unread")));
        assert_eq!(read_lock_with(&Says(None), &mut unread), (None, None));
        assert_eq!(read_lock_with(&Says(Some(false)), &mut unread), (Some(false), said("read")));
        assert_eq!(read_lock_with(&Says(Some(true)), &mut unread), (Some(true), None));
    }

    /// `lock read on|off`: the development build's stand-in for the core's read, read at once.
    #[cfg(feature = "dev")]
    #[test]
    fn the_pretend_read_says_locked_while_on_and_windows_answer_while_off() {
        let pretend = PretendRead::default();
        pretend.on.store(true, Ordering::Release);
        assert_eq!(pretend.locked(), Some(true));
        pretend.on.store(false, Ordering::Release);
        // Off, it is Windows' own answer, whatever that is now.
        assert_eq!(pretend.locked(), WindowsRead.locked());
        let mut reader = reader();
        let read = |on: bool| log("test", vec![("command", "lock".into()), ("what", "read".into()), ("on", on.into())]);
        assert_eq!(reader.read(Note::Test("lock read on".into())), [read(true), Step::LockRead(true)]);
        assert_eq!(reader.read(Note::Test("lock read off".into())), [read(false), Step::LockRead(false)]);
    }

    /// Step 2, 2.2: before anything that may bring control back the core reads the lock itself, and
    /// a lock its read finds goes to the session first, so nothing comes back. Other events wait
    /// for no read.
    #[test]
    fn no_return_while_the_cores_read_says_locked() {
        let number = 1;
        #[cfg_attr(not(feature = "dev"), allow(unused_mut))]
        let mut returns = vec![
            Event::Phone { number, message: channel::PhoneMessage::Resume },
            Event::Capture { number, showing: Showing::Live },
            Event::SelfChecked { g: 1, result: Ok(None) },
            Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::default() },
            Event::HotkeyRoom { g: 1, desk: StopDesk::Secure },
            Event::InpAdded { number, g: 1, added: true },
        ];
        #[cfg(feature = "dev")]
        returns.extend([
            Event::FaceShown { red: true },
            Event::Desktop(Desk::Normal),
            Event::InputMoved { n: 1, result: Ok(()) },
            Event::CaptureMoved { number, n: 1, result: Ok(()), rebuilt: false },
            Event::CaptureAgain { number },
        ]);
        for event in returns {
            let mut notes = reader();
            assert_eq!(read_first(&mut notes, event.clone(), || Some(true)), [Event::Locked(true), event.clone()], "{event:?}");
            // Read again before the next: still locked, nothing new.
            assert_eq!(read_first(&mut notes, event.clone(), || Some(true)), [event.clone()], "{event:?}");
            // A read with no answer changes nothing.
            let mut notes = reader();
            assert_eq!(read_first(&mut notes, event.clone(), || None), [event.clone()], "{event:?}");
        }
        // An unlock the read overtook is not handed on; one the read agrees with is.
        let mut notes = reader();
        assert_eq!(read_first(&mut notes, Event::Locked(false), || Some(true)), [Event::Locked(true)]);
        assert_eq!(read_first(&mut notes, Event::Locked(false), || Some(true)), []);
        assert_eq!(notes.own_read(Some(false)), [Event::Locked(false)]);
        assert_eq!(read_first(&mut notes, Event::Locked(false), || Some(false)), [Event::Locked(false)]);
        #[cfg_attr(not(feature = "dev"), allow(unused_mut))]
        let mut others = vec![Event::Tick { totals: None }, Event::Locked(true), Event::StopWatching, Event::AllowControl { on: true }];
        // The lock picture's press brings no control back.
        #[cfg(feature = "dev")]
        others.push(Event::LockPressed { n: 1, key: LockKey::Ctrl, result: LockPress::Failed });
        for event in others {
            let mut notes = reader();
            assert_eq!(read_first(&mut notes, event.clone(), || panic!("no read for {event:?}")), [event.clone()]);
        }
    }

    /// The unlock plan, pick 4: Windows' lock picture is up only when the core's own read says
    /// locked, the watcher sees the normal desktop, no unlock's read lags, and nobody else is signed
    /// in. A lock from anywhere else is none, whatever the page is shown.
    #[cfg(feature = "dev")]
    #[test]
    fn only_the_cores_own_lock_on_the_normal_desktop_is_the_lock_picture() {
        let zero = Instant::now();
        let at = |ms: u64| zero + Duration::from_millis(ms);
        let (winlogon, default) = (look(DeskName::Winlogon, Some(true)), look(DeskName::Default, Some(true)));
        let mut reader = watched();
        assert!(!reader.lock_picture());
        reader.own_read_at(Some(true), at(0));
        assert!(reader.locked() && reader.lock_picture());
        // The PIN box; then the unlock, while its read lags; then unlocked.
        reader.looked(winlogon, Some(true), at(1_000));
        assert!(!reader.lock_picture());
        reader.looked(default, Some(true), at(2_000));
        assert!(!reader.lock_picture());
        reader.own_read_at(Some(false), at(2_100));
        assert!(!reader.lock_picture());
        // Another account is signed in: its lock is not the owner's.
        let mut reader = watched();
        reader.other_at_screen(true);
        assert!(reader.locked() && !reader.lock_picture());
        reader.own_read_at(Some(true), at(0));
        assert!(reader.locked() && !reader.lock_picture());
        // The face's word of a lock, and the development build's pretend lock.
        for told in [NoteReader { windows_locked: true, ..watched() }, NoteReader { pretend_locked: true, ..watched() }] {
            assert!(told.locked() && !told.lock_picture());
        }
        // Without a watcher, or under normal, nothing says the PIN box isn't up already.
        for blind in [reader_locked(false, Reach::Full), reader_locked(true, Reach::Normal)] {
            assert!(blind.locked() && !blind.lock_picture());
        }
    }

    /// A reader whose own read says locked.
    #[cfg(feature = "dev")]
    fn reader_locked(watched: bool, reach: Reach) -> NoteReader {
        NoteReader { watched, reach, read_locked: true, ..reader() }
    }

    /// The input thread's word on the press goes to the session as it is. With no thread to take the
    /// order the session hears that it failed, so the page gets its answer.
    #[cfg(feature = "dev")]
    #[test]
    fn the_lock_pictures_press_is_answered_with_and_without_an_input_thread() {
        let mut reader = reader();
        for result in [LockPress::Pressed(crate::input::target::Found::Normal), LockPress::NotLocked, LockPress::Failed] {
            assert_eq!(
                reader.read(Note::Input(FromInput::LockPressed { n: 4, key: LockKey::Space, result })),
                [event(Event::LockPressed { n: 4, key: LockKey::Space, result })]
            );
        }
        assert_eq!(
            unsent(InputOrder::LockOpen { n: 4, key: LockKey::Ctrl }),
            Some(Event::LockPressed { n: 4, key: LockKey::Ctrl, result: LockPress::Failed })
        );
        assert_eq!(unsent(InputOrder::Move { n: 2, to: Desk::Lock }), Some(Event::InputMoved { n: 2, result: Err(NOT_MOVED) }));
        assert_eq!(unsent(InputOrder::SelfCheck { g: 1, w: 8, h: 8 }), None);
        // The session is given the reader's fact before each event it acts on.
        let core = core_path().replace("\r\n", "\n");
        assert!(core.contains("self.session.set_lock_picture(self.reader.lock_picture());\n        for action in self.session.handle(event, now()) {"));
    }

    /// Step 2, 2.2: the face's `session lock` can only add to the core's own read. Its lock locks;
    /// its unlock gives nothing back while the core's read says locked, and is believed at all only
    /// when that read says unlocked.
    #[test]
    fn the_faces_session_lock_can_only_add() {
        let face = |news| Note::Face(FromFace::Session(news));
        let mut reader = reader();
        // The core's read says unlocked; the face says locked: locked.
        assert_eq!(reader.own_read(Some(false)), []);
        assert_eq!(reader.read(face(SessionNews::Locked)), [event(Event::Locked(true))]);
        // The core's read still says unlocked: the face's lock holds.
        assert_eq!(reader.own_read(Some(false)), []);
        assert!(reader.locked());
        assert_eq!(reader.read(face(SessionNews::Unlocked)), [event(Event::Locked(false))]);
        // The core's read says locked: the face's unlock gives nothing back.
        assert_eq!(reader.own_read(Some(true)), [Event::Locked(true)]);
        assert!(reader.read(face(SessionNews::Locked)).is_empty());
        assert!(reader.read(face(SessionNews::Unlocked)).is_empty());
        assert!(reader.locked());
        assert_eq!(reader.own_read(Some(false)), [Event::Locked(false)]);
        // The face's reader believes an unlock only when the core's read says unlocked.
        #[cfg(feature = "dev")]
        {
            let unlocked = FromFace::Session(SessionNews::Unlocked);
            assert!(believed(&unlocked, &Says(Some(false))));
            assert!(!believed(&unlocked, &Says(Some(true))));
            assert!(!believed(&unlocked, &Says(None)));
            // Its lock and every other message are taken as they are.
            for said in [FromFace::Session(SessionNews::Locked), FromFace::StopControl, FromFace::AllowAsk] {
                assert!(believed(&said, &Says(Some(true))), "{said:?}");
            }
        }
    }

    /// Step 2, reading 16: once the grant is released, Lock PC tells the face `lock`, and the core
    /// reads the lock 2 s later, once. With no face the read still comes, `asked` false.
    #[test]
    fn lock_pc_sends_lock_to_the_face_and_reads_the_state_2_s_later() {
        assert_eq!(LOCK_CHECK, Duration::from_secs(2));
        assert_eq!(parts::line(&ToFace::Lock), "{\"y\":\"lock\"}");
        let start = Instant::now();
        let mut checks = LockChecks::default();
        assert_eq!(checks.deadline(), None);
        checks.asked(LockFor::Pc { number: 2, g: 7 }, true, start);
        checks.asked(LockFor::Pc { number: 2, g: 8 }, false, start + Duration::from_millis(500));
        assert_eq!(checks.deadline(), Some(start + LOCK_CHECK));
        assert_eq!(checks.due(start + Duration::from_millis(1_999)), []);
        let at = start + LOCK_CHECK;
        assert_eq!(checks.due(at), [LockCheck { lock: LockFor::Pc { number: 2, g: 7 }, asked: true, at }]);
        assert_eq!(checks.due(at), []);
        // On the way out a read that still waits is made at once.
        let at = start + Duration::from_millis(2_500);
        assert_eq!(checks.take_all(), [LockCheck { lock: LockFor::Pc { number: 2, g: 8 }, asked: false, at }]);
        assert_eq!(checks.deadline(), None);
    }

    /// Review finding 4: at the orderly end a lock owed told the face is read when its read is due,
    /// or as soon as the PC reads locked, before the face is closed: never later than its 2 s. Lock PC
    /// keeps its read at once.
    #[test]
    fn at_the_end_a_lock_owed_waits_for_its_read_2_s_at_most() {
        let start = Instant::now();
        let mut checks = LockChecks::default();
        assert_eq!(checks.owed_by(), None);
        checks.asked(LockFor::Pc { number: 2, g: 7 }, true, start + Duration::from_secs(5));
        assert_eq!(checks.owed_by(), None, "Lock PC waits for nothing");
        checks.asked(LockFor::Again { why: "bye" }, true, start);
        checks.asked(LockFor::Again { why: "stop" }, true, start + Duration::from_millis(300));
        assert_eq!(checks.owed_by(), Some(start + Duration::from_millis(300) + LOCK_CHECK));
        // A made-up clock that sleeps by moving on.
        let clock = std::cell::Cell::new(start);
        let slept = std::cell::Cell::new(Duration::ZERO);
        let sleep = |time: Duration| {
            clock.set(clock.get() + time);
            slept.set(slept.get() + time);
        };
        // Never locked: it waits out the 2 s, and no more.
        let by = start + LOCK_CHECK;
        assert!(!wait_for_lock(by, || Some(false), || clock.get(), sleep));
        assert_eq!(clock.get(), by);
        // Locked after 0.3 s: it stops there.
        clock.set(start);
        let reads = std::cell::Cell::new(0);
        let read = || {
            reads.set(reads.get() + 1);
            Some(clock.get() >= start + Duration::from_millis(300))
        };
        assert!(wait_for_lock(by, read, || clock.get(), sleep));
        assert_eq!(clock.get(), start + Duration::from_millis(300));
        // Its read due already: nothing is waited for.
        slept.set(Duration::ZERO);
        clock.set(by);
        assert!(!wait_for_lock(by, || None, || clock.get(), sleep));
        assert_eq!(slept.get(), Duration::ZERO);
        // The orderly end calls it before the face is closed.
        let core = core_path();
        let end = &core[core.find("fn shut_down(").expect("shut_down")..];
        let waits = end.find("wait_for_lock(").expect("it waits");
        assert!(waits < end.find("self.lock_checks.take_all()").expect("the reads") && waits < end.find("self.parts.close();").expect("the close"));
    }

    /// The split build's way to the face takes `lock` when a face runs, and says so; with none it
    /// says it was not taken.
    #[cfg(feature = "dev")]
    #[test]
    fn the_face_is_told_lock_and_says_whether_it_took_it() {
        let (notes, _inbox) = mpsc::channel();
        let way = FaceWay::default();
        let link = Piped { way: way.clone(), ask: AskWay::default(), notes };
        assert!(!link.to_face(ToFace::Lock));
        let (lines, queue) = mpsc::sync_channel(FACE_QUEUE);
        *face_way(&way) = Some(FaceLine { face: 3, lines });
        assert!(link.to_face(ToFace::Lock));
        assert_eq!(queue.try_recv().as_deref(), Ok("{\"y\":\"lock\"}"));
    }

    /// Full access, build step 1, the pane check: the log says when the face that runs reports
    /// the icon it shows, with which face and which icon, as fixed words.
    #[cfg(feature = "dev")]
    #[test]
    fn a_faces_shown_is_logged_with_its_face_and_icon() {
        for (icon, word) in [(Icon::Controlled, "controlled"), (Icon::Watching, "watching"), (Icon::Idle, "idle")] {
            assert_eq!(
                face_shown_line(4, icon),
                LogLine { event: "face", fields: vec![("what", "shown".into()), ("face", 4.into()), ("icon", word.into())] }
            );
        }
    }

    /// The design's kill switch: each stop at the PC raises the stopped mark before the session
    /// hears it. Nothing else does.
    #[test]
    fn stops_at_the_pc_raise_the_stopped_mark_first() {
        for event in [
            Event::StopControl(StopBy::Hotkey),
            Event::StopControl(StopBy::Tray),
            Event::SecureStopKey,
            Event::AllowControl { on: false },
            Event::StopWatching,
            Event::Quit,
            Event::Locked(true),
            Event::SessionAway,
            // A new pairing, or none, from RigWake Setup at the PC: it ends the session and so
            // any grant.
            Event::PairingChanged { paired: true, bond: None, allow: false },
            Event::PairingChanged { paired: false, bond: None, allow: false },
        ] {
            assert!(raises_stop(&event), "{event:?}");
        }
        for event in [
            Event::AllowControl { on: true },
            Event::Locked(false),
            Event::Tick { totals: None },
            Event::HotkeyRegistered { g: 1, desk: StopDesk::Secure, missing: Forms::NONE },
            Event::FirstHeld { missing: Forms::NONE },
            Event::Phone { number: 1, message: PhoneMessage::CtlEnd },
        ] {
            assert!(!raises_stop(&event), "{event:?}");
        }
        // Raised, the mark stands at the newest grant: that grant is stopped, a later one isn't.
        let kill = KillSwitch::default();
        kill.publish(4);
        kill.raise();
        assert_eq!(kill.stopped(), 4);
        kill.publish(5);
        assert_eq!(kill.stopped(), 4);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn dev_config_has_the_four_together() {
        for noise in [false, true] {
            let folder = TempFolder::new();
            let config = AppConfig::development_in(Store::at(folder.path().to_path_buf()), noise).expect("the config");
            // The fixed pairing, loopback only, the local stand-in for ntfy and the test pattern.
            assert!(matches!(config.pairing, PairingSource::Development));
            assert!(matches!(config.addresses, AddressSource::Loopback));
            assert_eq!(config.addresses.rule(), AddressRule::Loopback);
            assert_eq!(config.addresses.list().expect("the addresses"), [Ipv4Addr::LOCALHOST]);
            assert_eq!(config.ntfy, parse_base("http://127.0.0.1:5178/dev-ntfy").expect("a base"));
            assert_eq!(config.source, SourceKind::Pattern { noise });
            // Kept apart from the installed helper, and never stopped by the day's cap.
            assert_eq!(config.instance, "Local\\RigWakeScreen-dev");
            assert!(config.counts_from_zero);
            assert!(config.stdout);
            assert_eq!(config.test_channel.as_ref().map(|channel| channel.as_str()), Some("rws-dev-test"));
        }
    }

    #[test]
    fn the_installed_config_is_the_real_one() {
        let folder = TempFolder::new();
        let config = AppConfig::installed_in(Store::at(folder.path().to_path_buf())).expect("the config");
        assert!(matches!(config.pairing, PairingSource::File));
        assert!(matches!(config.addresses, AddressSource::LocalNetwork));
        assert_eq!(config.addresses.rule(), AddressRule::Private);
        assert_eq!(config.ntfy, parse_base("https://ntfy.sh").expect("a base"));
        assert_eq!(config.source, SourceKind::Desktop);
        assert_eq!(config.instance, "Local\\RigWakeScreen");
        assert!(!config.counts_from_zero);
        assert!(!config.stdout);
        #[cfg(feature = "dev")]
        assert!(config.test_channel.is_none());
    }

    #[test]
    fn one_copy_holds_the_instance() {
        // A name of this test run's own, so neither helper's instance is touched.
        let name = format!("Local\\RigWakeScreen-test-{}", std::process::id());
        let first = Instance::claim(&name).expect("the call").expect("the first claim holds it");
        // A second copy finds it taken, and lets go of its own handle at once.
        assert!(Instance::claim(&name).expect("the call").is_none());
        assert!(Instance::claim(&name).expect("the call").is_none());
        // Once the first copy ends, the name is free again.
        drop(first);
        let again = Instance::claim(&name).expect("the call");
        assert!(again.is_some());
    }

    /// Every source file of the helper, as (its path under src/, the text above its tests).
    fn source_code() -> Vec<(String, String)> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut folders = vec![root.clone()];
        let mut files = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).expect("the source folder reads") {
                let found = entry.expect("an entry").path();
                if found.is_dir() {
                    folders.push(found);
                } else if found.extension().is_some_and(|extension| extension == "rs") {
                    let text = std::fs::read_to_string(&found).expect("a source file reads");
                    let code = text.split("mod tests {").next().unwrap_or(&text).to_string();
                    let name = found.strip_prefix(&root).expect("under src").to_string_lossy().replace('\\', "/");
                    files.push((name, code));
                }
            }
        }
        assert!(files.len() > 20, "the sources were found");
        files
    }

    /// The files whose code, above their tests, holds `text`, with how many times.
    fn holding(text: &str) -> Vec<(String, usize)> {
        let mut found: Vec<(String, usize)> = source_code()
            .into_iter()
            .map(|(name, code)| (name, code.matches(text).count()))
            .filter(|(_, count)| *count > 0)
            .collect();
        found.sort();
        found
    }

    /// The made-up pairing of the away tests.
    const OURS: &str = "made-up-pairing-ours";
    /// A made-up home address and the port of a made-up port file. Nothing is bound on them.
    const MADE_UP_HOME: Ipv4Addr = Ipv4Addr::new(192, 168, 7, 20);
    const MADE_UP_PORT: u16 = 31_337;
    /// A made-up outside address, as the site's answer would give it. Nothing is sent to it.
    const MADE_UP_OUTSIDE: Ipv4Addr = Ipv4Addr::new(9, 9, 9, 9);

    /// A made-up adapter: wired, up, with a gateway, and these addresses on a /24.
    fn made_up_adapter(addresses: &[Ipv4Addr], gateway: Ipv4Addr) -> Adapter {
        Adapter {
            up: true,
            if_type: 6,
            has_gateway: true,
            metric: 25,
            ipv4: addresses.iter().map(|&address| crate::link::addresses::OwnAddress { address, prefix: 24 }).collect(),
            gateways: vec![gateway],
        }
    }

    /// The made-up port file, exactly as the install writes it.
    fn write_port_file(store: &Store, port: u16, home: Ipv4Addr) {
        std::fs::write(store.port_file(), format!("{{\"v\":1,\"port\":{port},\"home\":\"{home}\"}}")).expect("the port file");
    }

    /// A ticked away file of our pairing, with no end time.
    fn write_ticked(store: &Store) {
        store.write_away(OURS, &away::Record { on: true, ..away::Record::default() }).expect("the away file");
    }

    /// Finding 12: the installed program's source, run with a made-up ticked file, a made-up adapter
    /// and the port file, and the two Windows calls (the adapter read and the outside request) stood
    /// in for. It sees the public knock rule, rule 3's home rule, the port from the file and the
    /// site's fixed host, and the options pass every refusal of the link's.
    #[test]
    fn the_installed_source_runs_the_whole_away_path() {
        use crate::link::outside::OutsideRule;
        let folder = TempFolder::new();
        let config = AppConfig::installed_in(Store::at(folder.path().to_path_buf())).expect("the config");
        let store = Store::at(folder.path().to_path_buf());
        assert_eq!(config.away, AwaySource::Switch(AwayRules::Installed));
        // The switch from its file, read as the core starts.
        assert_eq!(away_at_start(&store, config.away, Some(OURS), 1_000), (false, None));
        write_ticked(&store);
        write_port_file(&store, MADE_UP_PORT, MADE_UP_HOME);
        assert_eq!(away_at_start(&store, config.away, Some(OURS), 1_000), (true, None));
        let AwaySource::Switch(rules) = config.away else { panic!("the switch") };
        // The outside request: https at the site's fixed host, kept to one public address.
        assert_eq!(rules.outside_base(), parse_base(ask::SITE_OUTSIDE).ok());
        let base = rules.outside_base().expect("the site");
        assert!(base.secure);
        assert_eq!(base.host, ask::SITE_OUTSIDE.trim_start_matches("https://").split('/').next().expect("a host"));
        assert_eq!(rules.outside_rule(), OutsideRule::Public);
        // The adapter read, stood in for.
        let read = || Ok(vec![made_up_adapter(&[MADE_UP_HOME], Ipv4Addr::new(192, 168, 7, 1))]);
        let plan = link_plan(&config.addresses, config.away, true, Some(MADE_UP_OUTSIDE), &store, &read).expect("a plan");
        let home = HomeNet::of(MADE_UP_HOME, 24, &[Ipv4Addr::new(192, 168, 7, 1)]).expect("a home");
        assert_eq!(plan.addresses, [MADE_UP_HOME]);
        assert_eq!(plan.rule, AddressRule::Private);
        assert_eq!(plan.homes, [home]);
        assert_eq!(plan.problem, None);
        let forward = plan.forward.clone().expect("a forwarded socket");
        assert_eq!(forward.bind, SocketAddrV4::new(MADE_UP_HOME, MADE_UP_PORT));
        assert_eq!(forward.outside, MADE_UP_OUTSIDE);
        assert_eq!(forward.knock_from, KnockFrom::Public(MADE_UP_OUTSIDE));
        // The options the link would start with keep to every one of its rules.
        let options = link_options(plan, Arc::default()).expect("the options");
        rtc::check_options(&options).expect("the link takes them");
        // The core reaches it through the same calls: the plan at each link, the check before the ask.
        let core = core_path();
        assert_eq!(core.matches("link_plan(&self.addresses, self.away, ticked, outside, &self.store, &local_adapters)").count(), 1);
        assert_eq!(core.matches("home_sockets(&self.addresses, rules, &local_adapters)").count(), 1);
        assert_eq!(core.matches("const INSTALLED_AWAY: AwaySource = AwaySource::Switch(AwayRules::Installed);").count(), 1);
    }

    /// Reading 5: the forwarded socket binds on the port file's home address only while the adapters
    /// list it. Not listed: no forwarded socket, why `address`. No file, or a wrong one: why `file`.
    #[test]
    fn a_home_address_the_adapters_do_not_list_binds_nothing() {
        let folder = TempFolder::new();
        let store = Store::at(folder.path().to_path_buf());
        let away = AwaySource::Switch(AwayRules::Installed);
        let gateway = Ipv4Addr::new(192, 168, 7, 1);
        let plan = |read: &Adapters<'_>| link_plan(&AddressSource::LocalNetwork, away, true, Some(MADE_UP_OUTSIDE), &store, read).expect("a plan");
        // No port file.
        let listed = move || Ok(vec![made_up_adapter(&[MADE_UP_HOME], gateway)]);
        let missing = plan(&listed);
        assert_eq!((missing.forward, missing.problem), (None, Some(ForwardWhy::File)));
        // A wrong one: out of range.
        write_port_file(&store, 18_490, MADE_UP_HOME);
        let wrong = plan(&listed);
        assert_eq!((wrong.forward, wrong.problem), (None, Some(ForwardWhy::File)));
        // A right file whose home the adapters no longer list: another address now, or none.
        write_port_file(&store, MADE_UP_PORT, MADE_UP_HOME);
        let moved = move || Ok(vec![made_up_adapter(&[Ipv4Addr::new(192, 168, 7, 21)], gateway)]);
        for read in [&moved as &Adapters<'_>, &|| Ok(Vec::new())] {
            let unlisted = plan(read);
            assert_eq!((unlisted.forward, unlisted.problem), (None, Some(ForwardWhy::Address)));
        }
        // Listed: bound there, with no problem.
        let bound = plan(&listed);
        assert_eq!(bound.problem, None);
        assert_eq!(bound.forward.map(|forward| forward.bind), Some(SocketAddrV4::new(MADE_UP_HOME, MADE_UP_PORT)));
        // The words, and the line: no address, no port.
        assert_eq!([ForwardWhy::File, ForwardWhy::Address, ForwardWhy::PortTaken].map(ForwardWhy::word), ["file", "address", "port_taken"]);
        let said = forward_problem_line(4, ForwardWhy::Address);
        assert_eq!(said, line("forward", vec![("session", 4.into()), ("ok", false.into()), ("why", "address".into())]));
        // The ask is not made when the socket has no place: the check comes first in ask_outside.
        let core = core_path();
        let asking = &core[core.find("fn ask_outside(").expect("the ask")..];
        let asking = &asking[..asking.find("\n    }").expect("its end")];
        assert!(asking.find("rules.forward_bind(").expect("the check") < asking.find("ask::ask_aside(").expect("the ask"));
    }

    /// Rule 3: ticked, the installed link keeps each home socket to its own adapter's network, also
    /// for form 1 (the plan does not read the form: `link_for` reads only the switch). An address
    /// whose adapter makes no home is left out, so the link fails closed.
    #[test]
    fn ticked_the_home_rule_is_the_adapters_own_network_for_form_1_too() {
        use std::net::IpAddr;
        let folder = TempFolder::new();
        let store = Store::at(folder.path().to_path_buf());
        let away = AwaySource::Switch(AwayRules::Installed);
        let wired = Ipv4Addr::new(192, 168, 7, 20);
        let wireless = Ipv4Addr::new(10, 1, 2, 3);
        let read = || {
            let mut second = made_up_adapter(&[wireless], Ipv4Addr::new(10, 1, 2, 1));
            second.metric = 50;
            Ok(vec![made_up_adapter(&[wired], Ipv4Addr::new(192, 168, 7, 1)), second])
        };
        // Form 1 has no outside address.
        let plan = link_plan(&AddressSource::LocalNetwork, away, true, None, &store, &read).expect("a plan");
        assert_eq!(plan.addresses, [wired, wireless]);
        assert_eq!(
            plan.homes,
            [
                HomeNet::of(wired, 24, &[Ipv4Addr::new(192, 168, 7, 1)]).expect("a home"),
                HomeNet::of(wireless, 24, &[Ipv4Addr::new(10, 1, 2, 1)]).expect("a home"),
            ]
        );
        assert_eq!((plan.forward.clone(), plan.problem), (None, None));
        let options = link_options(plan, Arc::default()).expect("the options");
        rtc::check_options(&options).expect("the link takes them");
        // The wired socket's home takes its own network and not the other's, nor its router.
        let first = &options.homes[0];
        assert!(first.allows(IpAddr::V4(Ipv4Addr::new(192, 168, 7, 99))));
        assert!(!first.allows(IpAddr::V4(Ipv4Addr::new(10, 1, 2, 99))));
        assert!(!first.allows(IpAddr::V4(Ipv4Addr::new(192, 168, 7, 1))));
        // A /31 makes no home: that address is left out, and with none left the link can't start.
        let narrow = || {
            let mut adapter = made_up_adapter(&[wired], Ipv4Addr::new(192, 168, 7, 21));
            adapter.ipv4[0].prefix = 31;
            Ok(vec![adapter])
        };
        let plan = link_plan(&AddressSource::LocalNetwork, away, true, None, &store, &narrow).expect("a plan");
        assert_eq!((plan.addresses.clone(), plan.homes.clone()), (vec![], vec![]));
        assert!(rtc::check_options(&link_options(plan, Arc::default()).expect("the options")).is_err());
        // The development link keeps its loopback rule and no homes (rule 15).
        #[cfg(feature = "dev")]
        {
            let away = AwaySource::Switch(AwayRules::Development);
            let plan = link_plan(&AddressSource::Loopback, away, true, None, &store, &read).expect("a plan");
            assert_eq!((plan.addresses, plan.rule, plan.homes), (vec![Ipv4Addr::LOCALHOST], AddressRule::Loopback, vec![]));
        }
        // The core's link reads the switch alone, whatever the form.
        assert_eq!(core_path().matches("let ticked = self.session.away_on();").count(), 1);
    }

    /// Rule 6, with the switch: the outside request is made only by the session's AskOutside, which
    /// it gives after the acceptance rules and the day's count (session.rs's tests), and only once the
    /// forwarded socket has a place.
    #[test]
    fn the_outside_ask_still_comes_after_the_acceptance_rules_and_the_days_count() {
        let core = core_path();
        assert_eq!(core.matches("ask::ask_aside(").count(), 1);
        assert_eq!(core.matches("self.ask_outside(").count(), 1);
        assert_eq!(core.matches("Action::AskOutside { number } => self.ask_outside(number, queue),").count(), 1);
        let session = include_str!("session.rs");
        let session = &session[..session.find("mod tests {").expect("the tests")];
        assert_eq!(session.matches("Action::AskOutside {").count(), 1);
        let start = &session[session.find("fn start(&mut self").expect("start")..];
        let (remembered, counted, asked) = (
            start.find("self.remembered.remember(sid, t);").expect("remembered"),
            start.find("Action::SaveNewestT(").expect("saved"),
            start.find("Action::AskOutside {").expect("asked"),
        );
        assert!(remembered < asked && counted < asked);
        // The switch the session reads is the file's, told before the first start is heard.
        let work = &core[core.find("fn work(&mut self").expect("work")..];
        assert!(work.find("self.read_switch();").expect("read") < work.find("while !self.exit").expect("the loop"));
    }

    /// Rule 15: only the development rules make a loopback rule, each in one place.
    #[test]
    fn only_the_development_rules_make_a_loopback_rule() {
        #[cfg(feature = "dev")]
        {
            use crate::link::outside::OutsideRule;
            let rules = AwayRules::Development;
            assert_eq!(rules.knock_from(MADE_UP_OUTSIDE), KnockFrom::Loopback);
            assert_eq!(rules.outside_rule(), OutsideRule::Loopback);
            let folder = TempFolder::new();
            let store = Store::at(folder.path().to_path_buf());
            // The forwarded socket: on 127.0.0.1 at the development port, with no port file.
            let bind = rules.forward_bind(&store, &[Ipv4Addr::LOCALHOST]);
            assert_eq!(bind, Ok(SocketAddrV4::new(Ipv4Addr::LOCALHOST, crate::link::policy::DEV_FORWARD_PORT)));
            assert_eq!(rules.forward_bind(&store, &[]), Err(ForwardWhy::Address));
            // The installed rules make none.
            assert_eq!(AwayRules::Installed.knock_from(MADE_UP_OUTSIDE), KnockFrom::Public(MADE_UP_OUTSIDE));
            assert_eq!(AwayRules::Installed.outside_rule(), OutsideRule::Public);
        }
        let knock = ["KnockFrom", "::Loopback"].concat();
        assert_eq!(holding(&knock), [("app.rs".to_string(), 1), ("link/policy.rs".to_string(), 1)]);
        assert_eq!(core_path().matches(&format!("AwayRules::Development => {knock}")).count(), 1);
        let outside = ["OutsideRule", "::Loopback"].concat();
        assert_eq!(holding(&outside), [("app.rs".to_string(), 1), ("link/outside.rs".to_string(), 1)]);
        assert_eq!(core_path().matches(&format!("AwayRules::Development => {outside},")).count(), 1);
    }

    /// Rule 15: the development program asks its stand-in only, on 127.0.0.1, by plain http.
    #[test]
    fn the_development_source_asks_only_its_stand_in() {
        #[cfg(feature = "dev")]
        {
            let folder = TempFolder::new();
            let config = AppConfig::development_in(Store::at(folder.path().to_path_buf()), false).expect("the config");
            assert_eq!(config.away, AwaySource::Switch(AwayRules::Development));
            let base = AwayRules::Development.outside_base().expect("the stand-in");
            assert_eq!(base, parse_base("http://127.0.0.1:5178/dev-outside").expect("a base"));
            assert_eq!(base.host, "127.0.0.1");
            assert!(!base.secure);
        }
        // The core asks through AwayRules only: one parse of each host, one ask aside.
        let core = core_path();
        assert_eq!(core.matches("parse_base(ask::DEV_OUTSIDE)").count(), 1);
        assert_eq!(core.matches("parse_base(ask::SITE_OUTSIDE)").count(), 1);
        assert_eq!(core.matches("ask::ask_aside(").count(), 1);
        // The core names two hosts, ntfy and its development stand-in; the site's is in ask.rs alone.
        assert_eq!(core.matches("\"http").count(), 2);
        assert_eq!(holding("outside.example"), []);
        assert_eq!(holding(&["/api/", "outside"].concat()), [("signal/ask.rs".to_string(), 1)]);
        assert_eq!(holding(&["dev", "-outside"].concat()), [("signal/ask.rs".to_string(), 1)]);
    }

    /// Rule 9: nothing ticks the switch but an ask's answer. No test command ticks it; the core tells
    /// the session it is on only from the away file's read, and once the away code's window said
    /// shown (Part D); the core writes the away file ticked only there, and else only to untick it,
    /// or with the tick off; `away off` unticks.
    #[test]
    fn nothing_ticks_the_switch_but_an_asks_answer() {
        #[cfg(feature = "dev")]
        {
            assert_eq!(parse_test_command(&["away", "on"].join(" ")), None);
            let mut reader = reader();
            let steps = reader.read(Note::Test("away off".into()));
            assert_eq!(steps, [log("test", vec![("command", "away".into()), ("on", false.into())]), Step::AwayOff]);
        }
        let core = core_path();
        assert_eq!(core.matches("Event::Away { on: true }").count(), 1);
        assert_eq!(core.matches("self.handle(Event::Away { on });").count(), 1);
        assert_eq!(core.matches("self.handle(Event::Away { on: false });").count(), 1);
        // Part E's fifth: the session's `SaveAway`, the counts of a wrong try as the rules of away
        // keep them. Those rules never tick the switch themselves: the session tells them no `On`.
        assert_eq!(core.matches(".write_away(").count(), 5);
        let rules = include_str!("session.rs");
        let rules = &rules[..rules.find("\nmod tests {").expect("the tests' module")];
        assert!(!rules.contains("away::Event::On"));
        assert_eq!(core.matches("&away::Record { on: false, until: 0, ..record }").count(), 2);
        // The third is the tick of Lock the PC after away control, which gives nothing.
        assert_eq!(core.matches("on: true").count(), 3);
        assert_eq!(core.matches("Event::EndLock { on: true, by: \"menu\" }").count(), 1);
        assert_eq!(core.matches("away::Record { on: true, until: end, ..store.away_for(Some(id)) }").count(), 1);
        assert_eq!(core.matches("away::Record { on: false, until: 0, row: 0, all: 0, ..store.away_for(Some(id)) }").count(), 1);
        // The one tick is the shown away code's: its arm alone calls `shown_away` and tells the session.
        let shown = core.find("parts::AskOut::AwayShown { until } =>").expect("the arm");
        let after = shown + core[shown..].find("parts::AskOut::AwayNotShown =>").expect("the next arm");
        assert_eq!(core.matches("match shown_away(").count(), 1);
        assert!(core[shown..after].contains("match shown_away(") && core[shown..after].contains("Event::Away { on: true }"));
        // A tick whose end time came while the core was down is unticked in the file, and its code
        // file goes.
        let folder = TempFolder::new();
        let store = Store::at(folder.path().to_path_buf());
        let away = AwaySource::Switch(AwayRules::Installed);
        store.write_away(OURS, &away::Record { on: true, until: 500, row: 2, all: 3, ..away::Record::default() }).expect("the file");
        store.write_away_code(&away::AwayCode::read(b"123456").expect("a code")).expect("the code file");
        assert_eq!(away_at_start(&store, away, Some(OURS), 499), (true, None));
        let (on, said) = away_at_start(&store, away, Some(OURS), 500);
        assert!(!on);
        assert_eq!(said, Some(line("away", vec![("on", false.into()), ("by", "end_time".into())])));
        assert_eq!(store.away_for(Some(OURS)), away::Record { on: false, until: 0, row: 2, all: 3, ..away::Record::default() });
        assert!(store.read_away_code().is_none());
        // Never reads nothing, and so never ticks.
        write_ticked(&store);
        assert_eq!(away_at_start(&store, AwaySource::Never, Some(OURS), 1), (false, None));
        // Another pairing's tick is not ours, and its files go.
        assert_eq!(away_at_start(&store, away, Some("made-up-pairing-theirs"), 1), (false, None));
        assert!(!store.away_file().exists());
    }

    /// Part D, reading 7: the code is made only after the away question's answer, in its arm alone,
    /// and written with the switch still off; both counts are cleared, the owed lock kept. With no
    /// code made, nothing is written and no window is put.
    #[test]
    fn the_code_is_made_only_after_the_answer() {
        let core = core_path();
        assert_eq!(core.matches("rules.away_code()").count(), 1);
        let given = core.find("parts::AskOut::AwayGiven { until } =>").expect("the arm");
        let shown = core.find("parts::AskOut::AwayShown { until } =>").expect("the next arm");
        assert!(core[given..shown].contains("rules.away_code()") && core[given..shown].contains("self.asks.away_code("));
        assert_eq!(core.matches("given_away(").count(), 2, "its definition and its one call");
        // The installed program draws it from the system's random source; the development one's is
        // fixed, from its own text.
        assert!(core.contains("AwayRules::Installed => away::AwayCode::make(&mut |out| crate::crypto::random(out).is_ok()),"));
        let folder = TempFolder::new();
        let store = Store::at(folder.path().to_path_buf());
        store.write_away(OURS, &away::Record { on: false, until: 0, row: 2, all: 7, owed: true, ..away::Record::default() }).expect("the file");
        let code = away::AwayCode::read(b"482913").expect("a code");
        let digits = given_away(&store, OURS, Some(code.clone())).expect("written");
        assert_eq!(digits.text(), "482913");
        assert_eq!(store.read_away_code(), Some(code));
        assert_eq!(store.away_for(Some(OURS)), away::Record { on: false, until: 0, row: 0, all: 0, owed: true, ..away::Record::default() });
        // No code: nothing written, the log says why, with no digits.
        let folder = TempFolder::new();
        let store = Store::at(folder.path().to_path_buf());
        let said = given_away(&store, OURS, None).expect_err("no code");
        assert_eq!(said, line("away", vec![("on", false.into()), ("by", "ask".into()), ("why", "no_code".into())]));
        assert!(store.read_away_code().is_none() && !store.away_file().exists());
        #[cfg(feature = "dev")]
        {
            let first = AwayRules::Development.away_code().expect("the development code");
            assert_eq!(AwayRules::Development.away_code(), Some(first));
            assert!(AwayRules::Installed.away_code().is_some());
        }
    }

    /// Part D, reading 7: the tick stands only once the away code's window said shown: the away file
    /// says on until the answer's end time, its counts kept, and the log says by whom and for how
    /// long. Never shown, the code file goes and the switch stays off.
    #[test]
    fn the_tick_stands_only_once_the_code_window_is_shown() {
        let folder = TempFolder::new();
        let store = Store::at(folder.path().to_path_buf());
        let code = away::AwayCode::read(b"482913").expect("a code");
        given_away(&store, OURS, Some(code.clone())).expect("written");
        store.write_away(OURS, &away::Record { row: 1, all: 1, ..store.away_for(Some(OURS)) }).expect("a count");
        // Given, not yet shown: off.
        assert!(!store.away_for(Some(OURS)).on);
        for (until, word, end) in [(away::Until::Day, "day", 1_000 + 86_400), (away::Until::Week, "week", 1_000 + 604_800), (away::Until::Open, "open", 0)] {
            let (said, at) = shown_away(&store, OURS, until, 1_000).expect("written");
            assert_eq!(said, line("away", vec![("on", true.into()), ("by", "ask".into()), ("until", word.into())]));
            assert_eq!(at, end);
            assert_eq!(store.away_for(Some(OURS)), away::Record { on: true, until: end, row: 1, all: 1, ..away::Record::default() });
            assert_eq!(store.read_away_code(), Some(code.clone()));
        }
        // At the core's next start it reads as ticked.
        assert_eq!(away_at_start(&store, AwaySource::Switch(AwayRules::Installed), Some(OURS), 2_000), (true, None));
        // Never shown: the code file goes, the away file stays off as given.
        let folder = TempFolder::new();
        let store = Store::at(folder.path().to_path_buf());
        given_away(&store, OURS, Some(code)).expect("written");
        assert_eq!(not_shown_away(&store), line("away", vec![("on", false.into()), ("why", "not_shown".into())]));
        assert!(store.read_away_code().is_none());
        assert!(!store.away_for(Some(OURS)).on);
        assert_eq!(away_at_start(&store, AwaySource::Switch(AwayRules::Installed), Some(OURS), 2_000), (false, None));
    }

    /// Part D, rule 9: the untick is a stop where the session's thread hears it too: the stopped mark
    /// goes up and a question up ends, also when the switch was not ticked yet (the away code's
    /// window up). Ticking is none.
    #[test]
    fn away_off_raises_the_stop_mark_where_it_is_heard() {
        assert!(raises_stop(&Event::Away { on: false }));
        assert!(!raises_stop(&Event::Away { on: true }));
        let mut reader = reader();
        assert_eq!(reader.read(Note::Face(FromFace::AwayOff)), [Step::AwayOff]);
        assert_eq!(reader.read(Note::Face(FromFace::AwayAsk)), [Step::Ask(Question::Away)]);
        // The untick tells the session whether or not it was ticked.
        let core = core_path();
        let untick = &core[core.find("fn untick(").expect("untick")..core.find("fn read_switch(").expect("read_switch")];
        let told = "self.handle(Event::Away { on: false });";
        let tells = untick.find(told).expect("it tells the session");
        let ticked = untick.find("if self.session.away_on() {").expect("the files only when ticked");
        // Last, after the block for the files, the function's end.
        assert!(tells > ticked && untick[ticked..tells].trim_end().ends_with('}'));
        assert!(untick[tells + told.len()..].trim_start().starts_with('}'));
        assert!(!untick.contains("return;"));
    }

    /// Part G, reading 20: the bond going and Stop RigWake Screen untick as the menu does, each a
    /// stop where it is heard. The bond goes with a pairing that ends or is replaced; the same
    /// pairing read again, or a first one, takes nothing away.
    #[test]
    fn the_bond_going_and_stop_rigwake_screen_untick_in_the_core() {
        for by in [away::By::Menu, away::By::Bond, away::By::Stop, away::By::EndTime, away::By::Limit, away::By::Save] {
            assert!(raises_stop(&Event::Untick { by }), "{by:?}");
        }
        assert!(bond_went(Some("a"), None));
        assert!(bond_went(Some("a"), Some("b")));
        assert!(!bond_went(Some("a"), Some("a")));
        assert!(!bond_went(None, Some("b")));
        assert!(!bond_went(None, None));
        // In both builds the old pairing's switch goes before the new pairing's id is held, so its
        // away file is the one written unticked.
        let core = core_path();
        let changed = &core[core.find("fn pairing_changed(").expect("pairing_changed")..core.find("fn use_pairing(").expect("use_pairing")];
        assert_eq!(changed.matches("self.bond_goes(id.as_deref());").count(), 2);
        assert_eq!(changed.matches("self.pairing_id = id;").count(), 2);
        let mut rest = changed;
        for _ in 0..2 {
            let goes = rest.find("self.bond_goes(id.as_deref());").expect("the untick");
            let held = rest.find("self.pairing_id = id;").expect("the id held");
            let read = rest.find("self.read_switch();").expect("the new switch read");
            assert!(goes < held && held < read);
            rest = &rest[read + 1..];
        }
        let goes = &core[core.find("fn bond_goes(").expect("bond_goes")..];
        let goes = &goes[..goes.find("\n    }\n").expect("its end")];
        assert!(goes.contains("bond_went(self.pairing_id.as_deref(), id)") && goes.contains("self.handle(Event::Untick { by: away::By::Bond });"));
    }

    // ---- The lock at the end as a setting (the unlock and end-lock plan, part H5) ----

    /// The untick of Lock the PC after away control is kept by whatever else writes the away file: a
    /// new code, the tick of Allow away from home, its untick and its end time. The session's own
    /// writes are the rules of away's (`away.rs`).
    #[test]
    fn each_away_file_writer_keeps_the_tick() {
        for no_lock in [false, true] {
            let folder = TempFolder::new();
            let store = Store::at(folder.path().to_path_buf());
            let kept = |store: &Store| store.away_for(Some(OURS)).no_lock;
            store.write_away(OURS, &away::Record { no_lock, ..away::Record::default() }).expect("the file");
            given_away(&store, OURS, away::AwayCode::read(b"482913")).expect("written");
            assert_eq!(kept(&store), no_lock);
            shown_away(&store, OURS, away::Until::Day, 1_000).expect("written");
            assert_eq!(kept(&store), no_lock);
            assert_eq!(away_at_start(&store, AwaySource::Switch(AwayRules::Installed), Some(OURS), 1_000 + 86_400).0, false);
            assert_eq!(kept(&store), no_lock);
        }
        // The untick writes the file's own record with the switch off, and no code of the core's
        // names the tick's field but where the rules start again from a file.
        let core = core_path();
        let untick = &core[core.find("fn untick(").expect("untick")..core.find("fn bond_goes(").expect("bond_goes")];
        assert!(untick.contains("let record = self.store.away_for(Some(id));") && untick.contains("&away::Record { on: false, until: 0, ..record }"));
        let over = &core[core.find("fn kept_over(").expect("kept_over")..core.find("fn end_lock_back(").expect("end_lock_back")];
        assert_eq!(core.matches("no_lock").count(), over.matches("no_lock").count());
        // There, a tick made in memory whose save failed stands against the file: the safe side. So
        // does its mark.
        let file = away::Record { on: true, no_lock: true, ..away::Record::default() };
        let ticked = away::Record { owed: true, ..away::Record::default() };
        assert_eq!(kept_over(file, ticked), away::Record { on: true, owed: true, ..away::Record::default() });
        let unticked = away::Record { no_lock: true, ..away::Record::default() };
        assert_eq!(kept_over(file, unticked), file);
        let shown = &core[core.find("parts::AskOut::AwayShown { until } =>").expect("the arm")..core.find("parts::AskOut::AwayNotShown =>").expect("the next arm")];
        assert!(shown.contains("self.session.set_away(kept_over("));
    }

    /// Rule 6: a new pairing, or none, ticks it again, whether Allow away from home was ticked or not,
    /// and the log says so. The same tick again is no change.
    #[test]
    fn a_new_pairing_ticks_it_again_and_logs_it() {
        for next in [Some("made-up-pairing-theirs"), None] {
            let folder = TempFolder::new();
            let store = Store::at(folder.path().to_path_buf());
            store.write_away(OURS, &away::Record { no_lock: true, ..away::Record::default() }).expect("the file");
            let was = !store.away_for(Some(OURS)).no_lock;
            let is = !store.away_for(next).no_lock;
            assert_eq!((was, is), (false, true), "{next:?}");
            let said = line("end_lock", vec![("on", true.into()), ("by", "pairing".into()), ("saved", true.into())]);
            assert_eq!(end_lock_back(was, is), Some(said));
        }
        for (was, is) in [(true, true), (false, false), (true, false)] {
            assert_eq!(end_lock_back(was, is), None, "{was} {is}");
        }
        // It is said where a pairing's file is read, which each new pairing does.
        let core = core_path();
        let read = &core[core.find("fn read_switch(").expect("read_switch")..];
        let read = &read[..read.find("\n    }").expect("its end")];
        let before = read.find("let locked = self.session.end_lock();").expect("the tick before");
        let set = read.find("self.session.set_away(").expect("the rules start again");
        let said = read.find("end_lock_back(locked, self.session.end_lock())").expect("the line");
        assert!(before < set && set < said);
    }

    /// The menu's two clicks: the untick only asks, and only the ask's yes unticks; the tick goes to
    /// the session at once. Neither is a stop, and neither may bring control back.
    #[test]
    fn the_end_lock_clicks_ask_or_tick() {
        let mut reader = reader();
        assert_eq!(reader.read(tray_note(UiEvent::Menu(MenuChoice::EndLock(false)))), [Step::Ask(Question::EndLock)]);
        let on = Event::EndLock { on: true, by: "menu" };
        assert_eq!(reader.read(tray_note(UiEvent::Menu(MenuChoice::EndLock(true)))), [event(on.clone())]);
        for said in [on, Event::EndLock { on: false, by: "ask" }] {
            assert!(!raises_stop(&said) && !may_return(&said), "{said:?}");
        }
        // The core's path makes no untick of its own: the judge of the asks alone does.
        assert!(!core_path().contains("Event::EndLock { on: false"));
        let parts = include_str!("parts.rs");
        let parts = &parts[..parts.find("\nmod tests {").expect("the tests' module")];
        assert_eq!(parts.matches("Event::EndLock { on: false").count(), 1);
    }

    /// Part G: the three notices of away, at the PC: someone watching from away, a wrong code, and
    /// the switch off at a limit. No other end of the switch shows one.
    #[test]
    fn the_notices_of_away() {
        assert_eq!(away_notice(&Action::NotifyAway), Some(NoticeKind::AwayWatching));
        assert_eq!(away_notice(&Action::NotifyAwayWrong), Some(NoticeKind::AwayWrong));
        assert_eq!(away_notice(&Action::AwayOff(away::By::Limit)), Some(NoticeKind::AwayLimit));
        for by in [away::By::Menu, away::By::Bond, away::By::Stop, away::By::EndTime, away::By::Save] {
            assert_eq!(away_notice(&Action::AwayOff(by)), None, "{by:?}");
        }
        assert_eq!(away_notice(&Action::ForgetCode), None);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_outside_line_names_no_address() {
        use crate::link::outside::{Used, Why};
        let ok = outside_line(3, &Ok(Ipv4Addr::new(192, 0, 2, 9)), Used::Fresh);
        assert_eq!(ok, line("outside", vec![("session", 3.into()), ("ok", true.into()), ("used", "fresh".into())]));
        let kept = outside_line(4, &Err(Why::Timeout), Used::Kept);
        assert_eq!(kept, line("outside", vec![("session", 4.into()), ("ok", false.into()), ("why", "timeout".into()), ("used", "kept".into())]));
        let none = outside_line(5, &Err(Why::V6), Used::HomeOnly);
        assert_eq!(none, line("outside", vec![("session", 5.into()), ("ok", false.into()), ("why", "v6".into()), ("used", "none".into())]));
        for made in [ok, kept, none] {
            assert!(!format!("{made:?}").contains("192.0.2"), "{made:?}");
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_run_keeps_the_address_only_once_linked_over_the_forwarded_socket() {
        use crate::link::outside::Kept;
        let address = Ipv4Addr::LOCALHOST;
        let went = |number, door| Event::Path { number, door };
        let connected = |number| Event::Connected { number, profile: Profile::High };
        // Linked over the forwarded socket: kept, whichever came first.
        for events in [[went(2, Door::Forwarded), connected(2)], [connected(2), went(2, Door::Forwarded)]] {
            let (mut run, mut kept) = (AwayRun { outside: Some(address), ..AwayRun::default() }, Kept::default());
            for event in &events {
                run.heard(2, event, &mut kept);
            }
            assert_eq!(kept.address(), Some(address), "{events:?}");
        }
        // By the home socket, or another session's news, or not linked, or nothing offered: not kept.
        let cases: [(Option<Ipv4Addr>, Vec<Event>); 4] = [
            (Some(address), vec![went(2, Door::Home), connected(2)]),
            (Some(address), vec![went(3, Door::Forwarded), connected(3)]),
            (Some(address), vec![went(2, Door::Forwarded)]),
            (None, vec![went(2, Door::Forwarded), connected(2)]),
        ];
        for (outside, events) in cases {
            let (mut run, mut kept) = (AwayRun { outside, ..AwayRun::default() }, Kept::default());
            for event in &events {
                run.heard(2, event, &mut kept);
            }
            assert_eq!(kept.address(), None, "{outside:?} {events:?}");
        }
    }

    // ---- Stage 3, build step 1, Part H: the last test commands, the log, the size ----

    /// A form 2 start, sealed up with the made-up key.
    #[cfg(feature = "dev")]
    fn form_2_start() -> String {
        let two = json::object(&[("y", "start".into()), ("sid", sid().hex().into()), ("t", T.into()), ("v", 2.into())]);
        sealed(&KEY, Way::Up, &two)
    }

    #[cfg(feature = "dev")]
    #[test]
    fn each_new_test_command_is_read_and_logged_by_its_words() {
        let commands = [
            ("phone far", TestCommand::PhoneFar(true)),
            ("phone near", TestCommand::PhoneFar(false)),
            ("knock bad", TestCommand::KnockBad),
            ("form old", TestCommand::FormOld(true)),
            ("form new", TestCommand::FormOld(false)),
            // Stage 3, build step 2, Part I: the end time now, the pass's 90 s over, and "Still
            // there?" soon.
            ("away end", TestCommand::AwayEnd),
            ("pass late", TestCommand::PassLate),
            ("still soon", TestCommand::StillSoon),
            // The unlock plan, part H6: which key opens the pretend PIN box.
            ("lock opens ctrl", TestCommand::LockOpens(Some(LockKey::Ctrl))),
            ("lock opens space", TestCommand::LockOpens(Some(LockKey::Space))),
            ("lock opens none", TestCommand::LockOpens(None)),
        ];
        for (line, command) in commands {
            assert_eq!(parse_test_command(line), Some(command), "{line:?}");
            assert_eq!(parse_test_command(&format!("{line}\n")), Some(command), "{line:?}");
            assert_eq!(parse_test_command(&format!("{line}\r\n")), Some(command), "{line:?}");
            for odd in [line.to_uppercase(), format!(" {line}"), format!("{line} "), format!("{line} now"), line.replace(' ', "  ")] {
                assert_eq!(parse_test_command(&odd), None, "{odd:?}");
            }
        }
        // Stage 3, build step 2, Part E: `code ok` is no command any more; the real code stands there.
        for odd in ["code", "code yes", "ok", "phone", "phone away", "phone home", "far", "knock", "knock good", "knock bad bad", "form", "form 2", "form older"] {
            assert_eq!(parse_test_command(odd), None, "{odd:?}");
        }
        // Part I's three, each only as its two words.
        for odd in ["away", "away now", "away ends", "end", "pass", "pass early", "late", "still", "still late", "soon", "still soon 10"] {
            assert_eq!(parse_test_command(odd), None, "{odd:?}");
        }
        for odd in ["lock opens", "lock opens enter", "lock opens  ctrl", "lock open", "opens space", "opens"] {
            assert_eq!(parse_test_command(odd), None, "{odd:?}");
        }
        // Each logged by its words only, then handed on.
        let mut reader = reader();
        let said = |command: &'static str, what: &'static str| log("test", vec![("command", command.into()), ("what", what.into())]);
        assert_eq!(reader.read(Note::Test(["code", "ok"].join(" "))), [log("test_unread", vec![("count", 1.into())])]);
        assert_eq!(reader.read(Note::Test("phone far".into())), [said("phone", "far"), Step::PhoneFar(true)]);
        assert_eq!(reader.read(Note::Test("phone near".into())), [said("phone", "near"), Step::PhoneFar(false)]);
        assert_eq!(reader.read(Note::Test("knock bad".into())), [said("knock", "bad"), Step::KnockBad]);
        // `form old`: a form 2 start is dropped unread, as helper 0.4.0 drops it; form 1 is read.
        let (two, one) = (form_2_start(), sealed(&KEY, Way::Up, &start_text()));
        assert_eq!(reader.read(Note::Test("form old".into())), [said("form", "old")]);
        assert_eq!(reader.read(Note::Up { generation: 2, text: two.clone() }), [log("up_unread", vec![("why", "unread".into()), ("count", 1.into())])]);
        assert_eq!(reader.read(Note::Up { generation: 2, text: one.clone() }), [opened("start", &one), event(Event::Start { sid: sid(), t: T })]);
        // `form new`: read again.
        assert_eq!(reader.read(Note::Test("form new".into())), [said("form", "new")]);
        assert_eq!(reader.read(Note::Up { generation: 2, text: two.clone() }), [opened("start", &two), event(Event::Start2 { sid: sid(), t: T })]);
        // Off at every start.
        assert_eq!(NoteReader::new(2, Some(keys(&KEY))).read(Note::Up { generation: 2, text: two.clone() }), [opened("start", &two), event(Event::Start2 { sid: sid(), t: T })]);
        assert_eq!(core_path().matches("form_old: false,").count(), 1, "the one start of the flag");
        // Part I: each of the three is told to the session, which keeps the rules of away.
        assert_eq!(reader.read(Note::Test("away end".into())), [said("away", "end"), event(Event::AwayEnd)]);
        assert_eq!(reader.read(Note::Test("pass late".into())), [said("pass", "late"), event(Event::PassLate)]);
        assert_eq!(reader.read(Note::Test("still soon".into())), [said("still", "soon"), event(Event::StillSoon)]);
    }

    /// The unlock plan, part H6: `lock opens ctrl|space|none`. A press of that key the input thread
    /// says it made, and no other word, opens the pretend PIN box; none does at the start. The box is
    /// a look of the pretend watcher, so the session hears it as it hears the real one.
    #[cfg(feature = "dev")]
    #[test]
    fn the_pretend_pin_box_opens_only_at_the_press_of_the_key_that_opens_it() {
        let mut reader = reader();
        for (text, what, key) in [
            ("lock opens ctrl", "opens_ctrl", Some(LockKey::Ctrl)),
            ("lock opens space", "opens_space", Some(LockKey::Space)),
            ("lock opens none", "opens_none", None),
        ] {
            let said = log("test", vec![("command", "lock".into()), ("what", what.into())]);
            assert_eq!(reader.read(Note::Test(text.into())), [said, Step::LockOpens(key)]);
        }
        let word = |key: LockKey, result: LockPress| Event::LockPressed { n: 1, key, result };
        let made = LockPress::Pressed(crate::input::target::Found::Normal);
        for key in [LockKey::Ctrl, LockKey::Space] {
            for opens in [None, Some(LockKey::Ctrl), Some(LockKey::Space)] {
                assert_eq!(opens_the_box(opens, &word(key, made)), opens == Some(key), "{opens:?} {key:?}");
            }
            for no in [LockPress::Grant, LockPress::Desk, LockPress::Unread, LockPress::NotLocked, LockPress::OtherDesktop, LockPress::Own, LockPress::Failed] {
                assert!(!opens_the_box(Some(key), &word(key, no)), "{no:?}");
            }
        }
        assert!(!opens_the_box(Some(LockKey::Ctrl), &Event::Locked(true)));
        // What that look tells the session, from the lock picture on: the PIN box, then the lock's end.
        let zero = Instant::now();
        let mut reader = watched();
        assert_eq!(reader.own_read_at(Some(true), zero), [Event::Locked(true)]);
        assert!(reader.lock_picture());
        let pretend = PretendRead::default();
        pretend.stand_on(Desk::Lock);
        let events = reader.looked(PretendWatch(Desk::Lock).look(), pretend.locked(), zero + Duration::from_secs(1));
        assert_eq!(events, [Event::Desktop(Desk::Lock), Event::Locked(false)]);
        assert!(!reader.lock_picture());
        // The session hears the press first, and none opens it at the start.
        let core = core_path().replace("\r\n", "\n");
        let press = core.find("let opens = opens_the_box(self.lock_opens, &event);").expect("the press");
        let heard = press + core[press..].find("self.handle(event);").expect("the session");
        assert!(core[heard..].starts_with("self.handle(event);\n                    #[cfg(feature = \"dev\")]\n                    if opens && !self.exit {\n                        self.pretend_desktop(Desk::Lock);\n"));
        assert_eq!(core.matches("lock_opens: None,").count(), 1);
        for item in ["fn opens_the_box(", "lock_opens: Option<LockKey>,"] {
            assert!(dev_only(core_path(), item), "{item}");
        }
    }

    /// Part H6: `endlock ask` is a pretend press of the ticked item, so it only asks; `endlock on` is
    /// the click on the unticked one, on the click's own way.
    #[cfg(feature = "dev")]
    #[test]
    fn the_endlock_commands_ask_or_tick_as_the_menu_does() {
        let mut reader = reader();
        let said = |name: &'static str, value: Value| log("test", vec![("command", "endlock".into()), (name, value)]);
        assert_eq!(reader.read(Note::Test("endlock ask".into())), [said("what", "ask".into()), Step::Press(parts::Item::EndLock)]);
        assert_eq!(parts::Item::EndLock.said(), FromFace::EndLockAsk);
        let click = reader.read(tray_note(UiEvent::Menu(MenuChoice::EndLock(true))));
        let mut wanted = vec![said("on", true.into())];
        wanted.extend(click);
        assert_eq!(reader.read(Note::Test("endlock on".into())), wanted);
        assert_eq!(wanted.last(), Some(&event(Event::EndLock { on: true, by: "menu" })));
    }

    /// Part I: `away on` and `code ok` are no commands any more. Nothing ticks the switch but an
    /// ask's answer (rule 9), and the real code stands where `code ok` stood in. Each is read as an
    /// unread line and counted, is on no list of the commands, and is no text of the core.
    #[cfg(feature = "dev")]
    #[test]
    fn away_on_and_code_ok_are_no_commands_any_more() {
        let gone = [["away", "on"].join(" "), ["code", "ok"].join(" ")];
        let mut reader = reader();
        for (n, text) in (1u64..).zip(&gone) {
            for line in [text.clone(), format!("{text}\n"), format!("{text}\r\n")] {
                assert_eq!(parse_test_command(&line), None, "{line:?}");
            }
            assert_eq!(reader.read(Note::Test(text.clone())), [log("test_unread", vec![("count", n.into())])]);
        }
        for (text, _) in STAND_INS.iter().chain(TEST_LINES.iter()) {
            assert!(!gone.iter().any(|gone| gone == text), "{text}");
        }
        let core = core_path();
        let session = include_str!("session.rs");
        for text in &gone {
            assert!(!core.contains(&format!("\"{text}")) && !session.contains(&format!("\"{text}")), "{text}");
        }
        assert!(!core.contains("TestCommand::AwayOn") && !core.contains("TestCommand::CodeOk"));
    }

    /// Helper 0.4.0's hello ends with `ctl`, and stage 1's with `ver`: `form old` takes `lock` and
    /// `away` off, both, and nothing else.
    #[test]
    fn form_old_strips_lock_and_away() {
        let with_ctl = HelperMessage::HelloCtl { w: 1280, h: 720, fps: 60, src: Src::Pattern, hdr: false, ver: "0.4.0" };
        assert_eq!(
            ctl_text(&with_ctl, true).as_deref(),
            Some(r#"{"y":"hello","v":1,"w":1280,"h":720,"fps":60,"src":"pattern","hdr":false,"ver":"0.4.0","ctl":1}"#)
        );
        let hello = HelperMessage::Hello { w: 1280, h: 720, fps: 60, src: Src::Pattern, hdr: false, ver: "0.4.0" };
        assert_eq!(
            ctl_text(&hello, true).as_deref(),
            Some(r#"{"y":"hello","v":1,"w":1280,"h":720,"fps":60,"src":"pattern","hdr":false,"ver":"0.4.0"}"#)
        );
    }

    /// `form old` speaks on `ctl` as helper 0.4.0 did: hello with no `away` and no `lock`, and no
    /// `path`. Every other message, and every message under `form new`, is as it always is.
    #[test]
    fn form_old_speaks_on_ctl_as_helper_0_4_0() {
        use crate::channel::Path as LinkPath;
        let hello = HelperMessage::Hello { w: 1280, h: 720, fps: 60, src: Src::Pattern, hdr: false, ver: "0.4.0" };
        let with_ctl = HelperMessage::HelloCtl { w: 1280, h: 720, fps: 60, src: Src::Pattern, hdr: false, ver: "0.4.0" };
        for (message, new) in [(&hello, ",\"away\":1}"), (&with_ctl, ",\"away\":1,\"lock\":1}")] {
            let today = channel::text(message);
            assert!(today.ends_with(new), "{today}");
            assert_eq!(ctl_text(message, false), Some(today.clone()));
            assert_eq!(ctl_text(message, true), Some(today.replace(new, "}")));
        }
        let direct = HelperMessage::Path(LinkPath::Direct);
        assert_eq!(ctl_text(&direct, false), Some(channel::text(&direct)));
        assert_eq!(ctl_text(&direct, true), None);
        for other in [HelperMessage::NotLocked, HelperMessage::Path(LinkPath::Home)] {
            assert_eq!(ctl_text(&other, false), Some(channel::text(&other)));
        }
        assert_eq!(ctl_text(&HelperMessage::NotLocked, true), Some(channel::text(&HelperMessage::NotLocked)));
        // Every `ctl` text goes by `ctl_text`, and the installed build's `speaks_old` is false.
        assert_eq!(core_path().matches("ctl_text(&message, self.reader.speaks_old())").count(), 1);
        assert_eq!(core_path().matches("channel::text(").count(), 1);
        #[cfg(not(feature = "dev"))]
        assert!(!reader().speaks_old());
    }

    /// Rule 14, the core's part: every line of this step the core writes, made with made-up values,
    /// then searched. No address, no port, no link name, no password, no number of a knock. The
    /// session's lines are session.rs's twin test.
    #[cfg(feature = "dev")]
    #[test]
    fn no_new_line_holds_an_address_a_port_a_name_or_a_password() {
        // The made-up values, each of a kind no line may hold.
        let address = Ipv4Addr::new(192, 0, 2, 77);
        let port = DEV_FORWARD_PORT;
        let (name, password) = ("MadeUpNameOf16Ab", "MadeUpPasswordOfThirtyTwoLetters");
        let mut lines = Vec::new();
        let mut reader = reader();
        let mut keep = |steps: Vec<Step>| {
            for step in steps {
                if let Step::Log(line) = step {
                    lines.push(line);
                }
            }
        };
        // The link's news, as the reader writes it.
        let counts = KnockCounts { right: 2, wrong: 7, early: 3, capped: 1, held: 40 };
        for event in [
            FromLink::Forward(Ok(())),
            FromLink::Forward(Err(10_048)),
            FromLink::Knock { n: 1 },
            FromLink::Knock { n: 2 },
            FromLink::ForwardClosed(ForwardEnd::Home),
            FromLink::ForwardClosed(ForwardEnd::End),
            FromLink::Knocks(counts),
        ] {
            keep(reader.read(Note::Link { number: 4, event }));
        }
        // The test commands of this step, and `away off` (`code ok` left with step 2's Part E).
        for text in ["phone far", "phone near", "knock bad", "form old", "form new", "away off"] {
            keep(reader.read(Note::Test(text.into())));
        }
        // A forwarded socket with no place, each way, and an end time that came while the core was
        // down.
        lines.push(forward_problem_line(4, ForwardWhy::File));
        lines.push(forward_problem_line(4, ForwardWhy::Address));
        {
            let folder = TempFolder::new();
            let store = Store::at(folder.path().to_path_buf());
            store.write_away(OURS, &away::Record { on: true, until: 5, ..away::Record::default() }).expect("the file");
            write_port_file(&store, MADE_UP_PORT, MADE_UP_HOME);
            let (_, said) = away_at_start(&store, AwaySource::Switch(AwayRules::Installed), Some(OURS), 9);
            lines.push(said.expect("the line"));
        }
        // The outside address: right, and each way it fails; the thread that couldn't start.
        let mut made = vec![outside_line(4, &Ok(address), Used::Fresh)];
        for why in [Why::Timeout, Why::Network, Why::Status, Why::Shape, Why::Number, Why::Address, Why::V6] {
            for used in [Used::Kept, Used::HomeOnly] {
                made.push(outside_line(4, &Err(why), used));
            }
        }
        let failed = io::Error::other(format!("{address}:{port} {name}:{password}"));
        made.push(error_line("outside_failed", vec![("session", 4.into())], &failed));
        lines.extend(made);
        // Each line by its fields, as the plan's table names them.
        let wanted: [(&str, &[&str]); 9] = [
            ("forward", &["session", "ok", "why"]),
            ("away", &["on", "by"]),
            ("port_taken", &["session", "err"]),
            ("knock", &["session", "ok", "n"]),
            ("forward_closed", &["session", "why"]),
            ("knocks", &["session", "right", "wrong", "early", "capped", "held"]),
            ("test", &["command", "what", "on"]),
            ("outside", &["session", "ok", "why", "used"]),
            ("outside_failed", &["session", "kind", "err"]),
        ];
        // The link's news: `port_taken` comes with its `forward`.
        assert_eq!(lines.len(), 8 + 6 + 2 + 1 + 15 + 1, "{lines:?}");
        for line in &lines {
            let (_, names) = wanted.iter().find(|(event, _)| *event == line.event).unwrap_or_else(|| panic!("a line of another kind: {line:?}"));
            assert!(line.fields.iter().all(|(field, _)| names.contains(field)), "{line:?}");
            // Searched: nothing shaped like an address, and none of the made-up values.
            let text = json::object(&line.fields);
            assert_eq!(crate::log::scrub(&text), text, "{line:?}");
            let file = [MADE_UP_PORT.to_string(), MADE_UP_HOME.to_string(), OURS.into()];
            for held in [address.to_string(), "192.0.2".into(), port.to_string(), name.into(), password.into(), sid().hex()].iter().chain(&file) {
                assert!(!text.contains(held.as_str()), "{held} in {text}");
            }
        }
        // `n` is the knocked place, 1 or 2, never a knock's own number.
        let places: Vec<&Value> = lines.iter().filter(|line| line.event == "knock").flat_map(|line| line.fields.iter().filter(|(field, _)| *field == "n").map(|(_, n)| n)).collect();
        assert_eq!(places, [&Value::from(1), &Value::from(2)]);
    }

    /// Rule 14, build step 2's part in the core (Part I): every line of this step the core writes,
    /// made with made-up values, then searched. The away code, the port's number, the PC's home
    /// address and the pairing are written in the files the lines are made from; no line holds one,
    /// nor an outside address, nor anything shaped like an address. The session's lines (the code,
    /// the pass, the chain, the lock owed, the mode) are session.rs's twin test.
    #[cfg(feature = "dev")]
    #[test]
    fn no_line_of_this_step_holds_a_code_a_pass_an_address_or_a_port() {
        let address = Ipv4Addr::new(192, 0, 2, 77);
        let code = away::AwayCode::read(b"482913").expect("a code");
        let mut lines = Vec::new();
        // The switch: given, shown for each answer, never shown, no code made, and an end time that
        // came while the core was down; and each untick of the executor's by its word.
        {
            let folder = TempFolder::new();
            let store = Store::at(folder.path().to_path_buf());
            write_port_file(&store, MADE_UP_PORT, MADE_UP_HOME);
            assert!(given_away(&store, OURS, Some(code.clone())).is_ok());
            for until in [away::Until::Day, away::Until::Week, away::Until::Open] {
                lines.push(shown_away(&store, OURS, until, 1_000).expect("written").0);
            }
            lines.push(not_shown_away(&store));
            lines.push(given_away(&store, OURS, None).expect_err("no code"));
            store.write_away(OURS, &away::Record { on: true, until: 5, ..away::Record::default() }).expect("the file");
            lines.push(away_at_start(&store, AwaySource::Switch(AwayRules::Installed), Some(OURS), 9).1.expect("the line"));
        }
        lines.push(away_off_line("menu"));
        for by in [away::By::EndTime, away::By::Limit, away::By::Bond, away::By::Stop, away::By::Save] {
            lines.push(away_off_line(by.word()));
        }
        // The forwarded socket with no place, each way.
        for why in [ForwardWhy::File, ForwardWhy::Address, ForwardWhy::PortTaken] {
            lines.push(forward_problem_line(4, why));
        }
        // The test commands of this step, each logged by its words.
        let mut reader = reader();
        for text in ["away ask", "ask day", "ask week", "ask open", "ask done", "away off", "away end", "pass late", "still soon"] {
            for step in reader.read(Note::Test(text.into())) {
                if let Step::Log(line) = step {
                    lines.push(line);
                }
            }
        }
        // A closed link's counters, with the packets the cap dropped; the service's start of
        // `--lock`, each way.
        let counters = LinkCounters::default();
        counters.capped.store(11, Relaxed);
        lines.push(counters_line(4, &counters));
        lines.push(crate::service::lock_start_line(Ok(())));
        lines.push(crate::service::lock_start_line(Err(1_008)));
        // Each line by its fields, as the plan's table names them.
        let wanted: [(&str, &[&str]); 5] = [
            ("away", &["on", "by", "until", "why"]),
            ("forward", &["session", "ok", "why"]),
            ("test", &["command", "what", "on"]),
            ("link_counters", &[
                "session", "frames", "datagrams_dropped", "ctl_dropped", "addresses", "datagrams_in", "datagrams_heard", "data_dropped", "over_cap",
                "pace_avg_us", "pace_max_us",
            ]),
            ("lock_start", &["ok", "err"]),
        ];
        assert_eq!(lines.len(), 3 + 1 + 1 + 1 + 6 + 3 + 9 + 1 + 2, "{lines:?}");
        let held = [
            "482913".to_string(),
            MADE_UP_HOME.to_string(),
            "192.168.7".into(),
            address.to_string(),
            "192.0.2".into(),
            DEV_FORWARD_PORT.to_string(),
            MADE_UP_PORT.to_string(),
            OURS.into(),
        ];
        for line in &lines {
            let (_, names) = wanted.iter().find(|(event, _)| *event == line.event).unwrap_or_else(|| panic!("a line of another kind: {line:?}"));
            assert!(line.fields.iter().all(|(field, _)| names.contains(field)), "{line:?}");
            let text = json::object(&line.fields);
            assert_eq!(crate::log::scrub(&text), text, "{line:?}");
            for held in &held {
                assert!(!text.contains(held.as_str()), "{held} in {text}");
            }
        }
        assert!(lines.iter().any(|line| line.event == "link_counters" && line.fields.contains(&("over_cap", 11.into()))), "{lines:?}");
        // `forward` says why in one word, `away` by whom and until when in words.
        let words = |event: &str, field: &str| -> Vec<Value> {
            lines.iter().filter(|line| line.event == event).flat_map(|line| line.fields.iter().filter(|(name, _)| *name == field).map(|(_, value)| value.clone())).collect()
        };
        assert_eq!(words("forward", "why"), [Value::from("file"), "address".into(), "port_taken".into()]);
        assert_eq!(words("away", "until"), [Value::from("day"), "week".into(), "open".into()]);
        assert_eq!(words("away", "by"), [Value::from("ask"), "ask".into(), "ask".into(), "ask".into(), "end_time".into(), "menu".into(), "end_time".into(), "limit".into(), "bond".into(), "stop".into(), "save".into()]);
    }

    /// Reading 12: the silent port way has no relay step, so the offer must fit ntfy by itself. A
    /// real offer with two home addresses and the outside one, each address written as the longest
    /// IPv4 text there is (15 letters, a private one; nothing is sent to it), sealed as a form 2
    /// offer, 50 times: every body at most 4,095 bytes with 200 to spare.
    #[cfg(feature = "dev")]
    #[test]
    fn the_largest_sealed_form_2_offer_fits_ntfy() {
        const NTFY_MOST: usize = 4_095;
        const SPARE: usize = 200;
        let widest = "192.168.255.254";
        let mut longest = 0;
        for _ in 0..50 {
            let (sender, events) = mpsc::channel();
            let options = LinkOptions {
                addresses: vec![Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST],
                rule: AddressRule::Loopback,
                homes: Vec::new(),
                silence: SILENCE_LIMIT,
                counters: Arc::default(),
                credentials: LinkCredentials::fresh().expect("a name and a password"),
                // The outside address is not the socket's own, so the offer names it in place of it.
                forward: Some(Forward {
                    bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
                    outside: Ipv4Addr::new(127, 0, 0, 2),
                    knock_from: KnockFrom::Loopback,
                }),
            };
            let link = rtc::spawn(options, move |event| {
                let _ = sender.send(event);
            })
            .expect("the link starts");
            let sdp = match events.recv_timeout(Duration::from_secs(5)) {
                Ok(FromLink::Offer(sdp)) => sdp,
                other => panic!("no offer: {other:?}"),
            };
            drop(link);
            // Two home lines and the outside one.
            assert_eq!(sdp.matches("a=candidate:").count(), 3, "{sdp}");
            assert_eq!(sdp.matches(" typ srflx").count(), 1, "{sdp}");
            let sdp = sdp.replace("127.0.0.1", widest).replace("127.0.0.2", widest);
            let message = Down::Offer { sid: sid(), t: T, sdp, away: Some(true) };
            let body = seal(&keys(&KEY), Way::Down, &envelope::down_text(&message)).expect("sealed");
            assert!(body.len() <= NTFY_MOST - SPARE, "{} bytes", body.len());
            longest = longest.max(body.len());
        }
        assert!(longest > 0);
    }

    /// Rule 1, the step's closing proof, the core's part: with away off the session starts its link
    /// with no outside address (session.rs's twin test). The link the core then starts is today's:
    /// one socket on each address, no forwarded one, the same rule, an offer of the same lines, and
    /// no news of a forward, a knock or a path's socket, as with Never.
    #[cfg(feature = "dev")]
    #[test]
    fn unticked_means_today() {
        let folder = TempFolder::new();
        let store = Store::at(folder.path().to_path_buf());
        // Even a port file and an outside address change nothing while unticked.
        write_port_file(&store, MADE_UP_PORT, MADE_UP_HOME);
        let switches = [AwaySource::Switch(AwayRules::Installed), AwaySource::Switch(AwayRules::Development), AwaySource::Never];
        let read = || Ok(vec![made_up_adapter(&[MADE_UP_HOME], Ipv4Addr::new(192, 168, 7, 1))]);
        for addresses in [AddressSource::Loopback, AddressSource::LocalNetwork] {
            let today = LinkPlan { addresses: addresses.list_from(&read).expect("a list"), rule: addresses.rule(), homes: vec![], forward: None, problem: None };
            for away in switches {
                for outside in [None, Some(MADE_UP_OUTSIDE)] {
                    assert_eq!(link_plan(&addresses, away, false, outside, &store, &read).expect("a plan"), today, "{away:?}");
                }
            }
            // Never is today's ticked or not.
            assert_eq!(link_plan(&addresses, AwaySource::Never, true, Some(MADE_UP_OUTSIDE), &store, &read).expect("a plan"), today);
        }
        let addresses = AddressSource::Loopback;
        let started = |away: AwaySource| {
            let (notes, inbox) = mpsc::channel();
            let counters = Arc::new(LinkCounters::default());
            let plan = link_plan(&addresses, away, false, None, &store, &read).expect("a plan");
            let link = start_link(plan, Arc::clone(&counters), 7, notes).expect("the link starts");
            let mut seen = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !seen.iter().any(|event| matches!(event, FromLink::Offer(_))) {
                match inbox.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(Note::Link { number: 7, event }) => seen.push(event),
                    other => panic!("not the link's news: {}", other.is_ok()),
                }
            }
            drop(link);
            while !seen.iter().any(|event| matches!(event, FromLink::Closed(_))) {
                match inbox.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(Note::Link { number: 7, event }) => seen.push(event),
                    other => panic!("not the link's news: {}", other.is_ok()),
                }
            }
            (seen, counters.addresses.load(Ordering::SeqCst))
        };
        let kinds = |seen: &[FromLink]| {
            let Some(FromLink::Offer(offer)) = seen.first() else { panic!("the offer first: {seen:?}") };
            let lines: Vec<String> = offer.lines().map(|line| line.split([':', ' ', '=']).take(2).collect::<Vec<_>>().join(" ")).collect();
            let candidates: Vec<String> = offer.lines().filter(|line| line.starts_with("a=candidate:")).map(|line| line.split(' ').skip(2).filter(|field| !field.chars().all(|c| c.is_ascii_digit())).take(4).collect::<Vec<_>>().join(" ")).collect();
            (lines, candidates)
        };
        let (unticked, unticked_sockets) = started(AwaySource::Switch(AwayRules::Development));
        let (installed, installed_sockets) = started(AwaySource::Switch(AwayRules::Installed));
        let (never, never_sockets) = started(AwaySource::Never);
        assert_eq!((unticked_sockets, installed_sockets, never_sockets), (1, 1, 1));
        assert_eq!(kinds(&unticked), kinds(&never));
        assert_eq!(kinds(&installed), kinds(&never));
        assert_eq!(kinds(&unticked).1, ["udp 127.0.0.1 typ host"], "{unticked:?}");
        for seen in [&unticked, &installed, &never] {
            assert!(
                !seen.iter().any(|event| matches!(event, FromLink::Forward(_) | FromLink::Knock { .. } | FromLink::ForwardClosed(_) | FromLink::Knocks(_))),
                "{seen:?}"
            );
            let Some(FromLink::Offer(offer)) = seen.first() else { panic!("the offer first") };
            assert!(!offer.contains("srflx"), "{offer}");
        }
        assert_eq!(addresses.rule(), AddressRule::Loopback);
    }
}
