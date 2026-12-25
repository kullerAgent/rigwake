//! The video thread of one session. It makes its own graphics device, source and encoder,
//! says when it is ready, and streams once the session says `Begin`: each picture to the
//! link, the pointer's place to `fast`, each new pointer shape to the session. It holds
//! still while the page is paused or the PC is locked, opens the capture again when
//! Windows takes it away, and makes everything again when the graphics device is lost or
//! the desktop's size changes.
//!
//! When another desktop takes the input, the capture follows (`Move`): it is closed, the thread
//! moves, and it is opened there (`carry`). It is told as moved only once a picture of that desktop
//! came; nothing of the desktop before goes out after a move.

use std::any::Any;
use std::io;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

use crate::channel::Showing;
use crate::cursor::{self, Tracker};
use crate::desk::{Desk, MakeMover, Mover, NO_CAPTURE, NO_PICTURE, NOT_THE_ONE};
use crate::link::rtc::LinkSender;
use crate::log;
use crate::video::desktop::Desktop;
use crate::video::nvenc::{Encoder, EncoderError, EncoderSettings, Profile};
#[cfg(feature = "dev")]
use crate::video::pattern::{Pattern, PatternOptions};
use crate::video::source::{Captured, FrameSource, Gpu, GpuError, PointerUpdate, SourceError};
use crate::video::{self, EncodedFrame, Ended, VideoCommand, VideoReport};

/// The wait before the next try after a lost capture, a lost graphics device or no
/// monitor; and the first wait after a refusal.
pub const RETRY_FIRST: Duration = Duration::from_millis(250);
/// The longest wait between tries while Windows refuses capture.
pub const RETRY_MOST: Duration = Duration::from_secs(4);
/// For this long after an unlock, a lost or refused capture isn't told: Windows takes a
/// moment to hand the desktop back, and "secure" would flash on the page for nothing.
const UNLOCK_GRACE: Duration = Duration::from_secs(2);
/// How often the pointer's place is sent again while it stays still: `fast` never resends.
const POINTER_AGAIN: Duration = Duration::from_secs(1);
/// How long a move has until a picture of the new desktop is there. Below the session's own wait for
/// the answer (2 s), so the session hears why, not only that it was late.
const PICTURE_WAIT: Duration = Duration::from_millis(1_500);
/// How often a capture just opened is asked for its first picture.
const FIRST_LOOK: Duration = Duration::from_millis(5);
/// The wait before the next try when the capture is lost in the middle of a move.
const MOVE_PAUSE: Duration = Duration::from_millis(100);

/// Where the pictures come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// The main monitor.
    Desktop,
    /// The test pattern, with or without its noise patch. Development build only.
    #[cfg(feature = "dev")]
    Pattern { noise: bool },
}

/// What a video thread is started with.
pub struct VideoStart {
    /// The session's number. The thread doesn't read it: the closure that gets its events
    /// knows which session they belong to.
    pub number: u64,
    pub source: SourceKind,
    /// Frames a second.
    pub fps: u32,
    /// The encoder's first bitrate, in bits per second: the target for the link's start estimate.
    pub bitrate: u32,
    /// True when the PC is locked at the start: nothing is captured until `Locked(false)`.
    pub locked: bool,
    /// The desktop that shows at the start, where the thread goes first. One out of reach is the
    /// normal one: the session's next `Move` says where to go.
    pub desk: Desk,
    /// The process's time base. Each picture's time stamp counts from it, as `pong`'s `t1` does.
    pub time_base: Instant,
    /// Where the pictures and the pointer's packets go.
    pub link: LinkSender,
    /// The thread's numbers, which the session reads once a second.
    pub counters: Arc<VideoCounters>,
    /// Development only: the model sink's desktop, drawn on the pattern. The desktop ignores it.
    #[cfg(feature = "dev")]
    pub model: Option<crate::input::model::Shared>,
}

/// What the video thread did, counted as it happens.
#[derive(Debug, Default)]
pub struct VideoCounters {
    /// Pictures handed to the link.
    pub frames: AtomicU64,
    /// Microseconds spent encoding them, added up.
    pub encode_us: AtomicU64,
    /// Ticks of the clock missed: no picture was made for them.
    pub skipped: AtomicU64,
    /// Key frames among the pictures.
    pub keys: AtomicU64,
}

/// What the video thread tells the session.
#[derive(Debug)]
pub enum VideoEvent {
    /// Ready to stream, at this size. The first event, unless getting ready failed; it comes
    /// again when everything was made again at another size. 0 x 0 when no monitor shows a
    /// picture at the start: the real size follows once one does.
    Ready { width: u32, height: u32, hdr: bool },
    /// There is no usable encoder. Only in place of the first `Ready`.
    NoEncoder(String),
    /// Getting ready failed, or streaming failed for good after one try at making everything
    /// again. `Ended` follows.
    Failed(String),
    /// What the capture shows changed: `NoSignal` or `Secure`, and `Live` once a picture comes
    /// again. Until the first of these, and again from each unlock (as the session shows),
    /// the capture counts as live. Never `Locked`: that news comes from Windows.
    Showing(Showing),
    /// A new pointer shape. The `fast` packets after it carry its id.
    Shape(cursor::Shape),
    /// After `SetBitrate`: the encoder's bitrate in force changed, or the change was refused.
    Bitrate { in_force: u32, refused: bool },
    /// The answer to `Move` `n`. Ok: the thread stands on that desktop, and a picture of it came. Before
    /// `Begin` and while locked nothing is captured, and Ok says the first alone. An error is Windows'
    /// number or the helper's (`desk::NO_CAPTURE` and the others): no picture is sent until the next
    /// `Move`. `rebuilt` says that everything was dropped for it and made again. After an Ok that has a
    /// picture the capture counts as live.
    Moved { n: u64, result: Result<(), u32>, rebuilt: bool },
    /// The capture was lost on the secure desktop and opened again by itself, and a picture came.
    Again,
    /// For the log: the capture was opened on `desk`, or why not, and how long that took from the
    /// move's order, or from the loss. Not said of a capture that opens on the normal desktop as
    /// streaming begins. A failure that repeats is said once.
    Opened { desk: Desk, failed: Option<&'static str>, ms: u64 },
    /// The thread is over, with its numbers. Always the last event; the graphics device and
    /// the encoder are already gone.
    Ended(VideoReport),
}

/// Starts the video thread. It gets ready at once, before `Begin`, and runs until `Stop`,
/// the commands' sender is gone, the link is gone, or it fails. `events` is called on the
/// video thread and must not block. `mover` is called there too, and makes the thread's way from one
/// desktop to another.
pub fn spawn(start: VideoStart, mover: MakeMover, events: impl Fn(VideoEvent) + Send + 'static) -> io::Result<Sender<VideoCommand>> {
    let (sender, commands) = mpsc::channel();
    thread::Builder::new().name("video".into()).spawn(move || {
        let mut report = VideoReport::default();
        // The worker, and with it the graphics device and the encoder, is gone before `Ended`.
        let outcome = log::catching(AssertUnwindSafe(|| Worker::new(start, mover(), &commands, &events, &mut report).work()));
        if let Err(panic) = outcome {
            // The worker, the graphics device and the encoder are gone already. In the core's
            // mode the program ends here.
            log::caught("video");
            events(VideoEvent::Failed(panic_text(&*panic)));
        }
        // From here a command's sender learns at once that the thread is over.
        drop(commands);
        events(VideoEvent::Ended(report));
    })?;
    Ok(sender)
}

/// The `Failed` text for a panic on the video thread.
fn panic_text(panic: &(dyn Any + Send)) -> String {
    let message = panic.downcast_ref::<&str>().copied().or(panic.downcast_ref::<String>().map(String::as_str));
    match message {
        Some(message) => format!("the video thread panicked: {message}"),
        None => "the video thread panicked".into(),
    }
}

/// A picture's time stamp in 90 kHz units (RTP's clock for video), from the time since
/// the time base.
pub fn stamp_90khz(since_base: Duration) -> u64 {
    u64::try_from(since_base.as_micros() * 9 / 100).unwrap_or(u64::MAX)
}

/// How long to wait before the next try at the capture, and whether a desktop that doesn't
/// fit has had its rebuild. Pure.
#[derive(Debug, Default)]
pub struct Retry {
    /// Refusals in a row since capture last worked.
    refusals: u32,
    /// Desktops that didn't fit since capture last worked.
    misfits: u32,
}

impl Retry {
    /// After a lost capture, a lost graphics device or no monitor: 250 ms, every time.
    pub fn lost(&self) -> Duration {
        RETRY_FIRST
    }

    /// After a refusal: 250 ms, doubling with each refusal in a row, up to 4 s.
    pub fn refused(&mut self) -> Duration {
        let wait = RETRY_FIRST * (1 << self.refusals.min(4));
        self.refusals = self.refusals.saturating_add(1);
        wait.min(RETRY_MOST)
    }

    /// After a desktop that doesn't fit: true the first time since capture last worked,
    /// when making everything again at the desktop's new size can help; false after that,
    /// when it already didn't.
    pub fn resized(&mut self) -> bool {
        self.misfits = self.misfits.saturating_add(1);
        self.misfits == 1
    }

    /// Capture works again: the next refusal waits 250 ms, and the next misfit is a new
    /// size that gets its rebuild.
    pub fn reset(&mut self) {
        self.refusals = 0;
        self.misfits = 0;
    }
}

/// What a capture error asks of the worker.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Repair {
    /// What to tell the session, if anything.
    show: Option<Showing>,
    /// How long to wait before the next try.
    wait: Duration,
    /// True when the graphics device, the source and the encoder must all be made again;
    /// false when opening the capture again is enough.
    rebuild: bool,
}

/// The repair for a capture error, or None when nobody knows it: `Other`, and a desktop
/// that still doesn't fit once everything was made again at its size, with no picture in
/// between (an HDR desktop whose picture isn't BGRA, a turned monitor). `since_unlock` is
/// the time since the PC was last unlocked, if it was.
fn repair(error: &SourceError, retry: &mut Retry, since_unlock: Option<Duration>) -> Option<Repair> {
    let quiet = since_unlock.is_some_and(|since| since < UNLOCK_GRACE);
    let told = |showing: Showing| (!quiet).then_some(showing);
    let rebuild = |retry: &Retry| Repair { show: told(Showing::NoSignal), wait: retry.lost(), rebuild: true };
    match error {
        SourceError::Lost => Some(Repair { show: told(Showing::NoSignal), wait: retry.lost(), rebuild: false }),
        SourceError::Refused => Some(Repair { show: told(Showing::Secure), wait: retry.refused(), rebuild: false }),
        SourceError::DeviceLost => Some(rebuild(retry)),
        SourceError::Resized => retry.resized().then(|| rebuild(retry)),
        SourceError::Other(_) => None,
    }
}

/// The pointer's news, turned into what the page needs: new shapes for the session, and
/// `fast` packets for its place. Pure.
#[derive(Debug, Default)]
struct Pointer {
    tracker: Tracker,
    /// The newest shape's id: 0 before the first, then 1, 2 … 65535, 1 …
    id: u16,
    /// Where Windows last placed the shape's top left corner, in desktop pixels, and
    /// whether the pointer is shown. None until it says.
    corner: Option<(i32, i32, bool)>,
    /// The newest shape's hot spot, from its top left corner, in the PC's pixels (not
    /// scaled down as the shape's picture may be).
    hot: (i32, i32),
    /// When the place is sent again if nothing else sends it before.
    again_at: Option<Instant>,
}

impl Pointer {
    /// A picture's pointer news, at `now`: a new shape for the session, and the packet for
    /// `fast`, if any. The packet's x, y are where the pointer points: the corner Windows
    /// gives plus the hot spot.
    fn news(&mut self, update: PointerUpdate, now: Instant) -> (Option<cursor::Shape>, Option<[u8; 8]>) {
        let mut shape = None;
        if let Some((info, bytes)) = update.shape {
            // The shape the PC shows, even when its picture can't be made: its hot spot
            // says where the pointer points.
            self.hot = (info.hot_x, info.hot_y);
            let id = if self.id == u16::MAX { 1 } else { self.id + 1 };
            // A shape that can't be turned into a picture is left out: the page keeps the last.
            if let Some(made) = cursor::shape(id, &info, &bytes) {
                self.id = id;
                // The next packet carries the new id, also for a pointer that stays still.
                self.tracker.set_shape(id);
                shape = Some(made);
            }
        }
        if let Some(corner) = update.position {
            self.corner = Some(corner);
        }
        let mut packet = None;
        if let Some((x, y, visible)) = self.corner {
            let (hot_x, hot_y) = self.hot;
            packet = self.tracker.moved(x.saturating_add(hot_x), y.saturating_add(hot_y), visible);
        }
        if packet.is_none() && self.again_at.is_none_or(|at| now >= at) {
            packet = self.tracker.again();
        }
        if packet.is_some() {
            self.again_at = Some(now + POINTER_AGAIN);
        }
        (shape, packet)
    }
}

/// Sends the pointer's news: a new shape to the session, its place to `fast`.
fn tell_pointer(pointer: &mut Pointer, events: &dyn Fn(VideoEvent), link: &LinkSender, update: PointerUpdate, at: Instant) {
    let (shape, packet) = pointer.news(update, at);
    if let Some(shape) = shape {
        events(VideoEvent::Shape(shape));
    }
    if let Some(packet) = packet {
        // A packet the link doesn't take is replaced by the next; a gone link ends the run at the
        // next picture.
        let _ = link.fast(packet);
    }
}

/// The worker's source, and whether its capture is open.
enum Source {
    Desktop { desktop: Desktop, open: bool },
    /// The pattern has no capture; `open` is kept as the desktop's is, so the same rules run.
    #[cfg(feature = "dev")]
    Pattern { pattern: Pattern, open: bool },
}

impl Source {
    /// The source's texture; nothing is captured yet.
    fn new(kind: SourceKind, gpu: &Gpu) -> Result<Source, String> {
        match kind {
            SourceKind::Desktop => Ok(Source::Desktop { desktop: Desktop::new(gpu)?, open: false }),
            #[cfg(feature = "dev")]
            SourceKind::Pattern { noise } => Ok(Source::Pattern { pattern: Pattern::new(gpu, PatternOptions { noise })?, open: false }),
        }
    }

    /// The capture is open.
    fn is_open(&self) -> bool {
        match self {
            Source::Desktop { open, .. } => *open,
            #[cfg(feature = "dev")]
            Source::Pattern { open, .. } => *open,
        }
    }

    /// Opens the capture unless it is open. The pattern's always opens.
    fn open(&mut self, gpu: &Gpu) -> Result<(), SourceError> {
        match self {
            Source::Desktop { desktop, open } => {
                if !*open {
                    desktop.open(gpu)?;
                    *open = true;
                }
                Ok(())
            }
            #[cfg(feature = "dev")]
            Source::Pattern { open, .. } => {
                #[cfg(test)]
                script::opens(*open)?;
                *open = true;
                Ok(())
            }
        }
    }

    /// Closes the capture, for a lock or before it is opened again.
    fn close(&mut self) {
        match self {
            Source::Desktop { desktop, open } => {
                desktop.close();
                *open = false;
            }
            #[cfg(feature = "dev")]
            Source::Pattern { open, .. } => *open = false,
        }
    }

    /// True when the pictures are HDR: the desktop's when the monitor is in HDR mode; the
    /// pattern's never.
    fn hdr(&self, gpu: &Gpu) -> bool {
        match self {
            Source::Desktop { .. } => gpu.hdr(),
            #[cfg(feature = "dev")]
            Source::Pattern { .. } => false,
        }
    }
}

impl FrameSource for Source {
    fn texture(&self) -> &ID3D11Texture2D {
        match self {
            Source::Desktop { desktop, .. } => desktop.texture(),
            #[cfg(feature = "dev")]
            Source::Pattern { pattern, .. } => pattern.texture(),
        }
    }

    fn frame(&mut self, index: u64) -> Result<Captured, SourceError> {
        match self {
            Source::Desktop { desktop, .. } => desktop.frame(index),
            #[cfg(feature = "dev")]
            Source::Pattern { pattern, .. } => {
                #[cfg(test)]
                if let Some(said) = script::frames() {
                    return said;
                }
                pattern.frame(index)
            }
        }
    }
}

/// The tests' troubles for the pattern's capture, which has none of its own. Only the tests that hold
/// `ONE_SESSION` run a worker, so one at a time.
#[cfg(all(test, feature = "dev"))]
mod script {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};

    use super::{Captured, PointerUpdate, SourceError};

    /// No new picture comes, as from a screen that stands still.
    pub static STILL: AtomicBool = AtomicBool::new(false);
    /// The calls for a picture so far, each counted as it begins.
    pub static LOOKS: AtomicU32 = AtomicU32::new(0);
    /// So many of the next calls for a picture find the capture lost.
    pub static LOSE: AtomicU32 = AtomicU32::new(0);
    /// So many of the next tries to open the capture are refused.
    pub static REFUSE: AtomicU32 = AtomicU32::new(0);

    fn one_of(left: &AtomicU32) -> bool {
        left.try_update(SeqCst, SeqCst, |left| left.checked_sub(1)).is_ok()
    }

    pub fn opens(open: bool) -> Result<(), SourceError> {
        if !open && one_of(&REFUSE) { Err(SourceError::Refused) } else { Ok(()) }
    }

    pub fn frames() -> Option<Result<Captured, SourceError>> {
        LOOKS.fetch_add(1, SeqCst);
        if one_of(&LOSE) {
            return Some(Err(SourceError::Lost));
        }
        STILL.load(SeqCst).then(|| Ok(Captured { fresh: false, pointer: PointerUpdate::default() }))
    }

    /// Ends every trouble, also when a test fails.
    pub struct Over;

    impl Drop for Over {
        fn drop(&mut self) {
            STILL.store(false, SeqCst);
            LOSE.store(0, SeqCst);
            REFUSE.store(0, SeqCst);
        }
    }
}

/// What streaming is made of, all made on the video thread. The fields drop in order: the
/// encoder first, then the source's texture, then the graphics device.
struct Build {
    encoder: Encoder,
    source: Source,
    gpu: Gpu,
    /// The encoder's profile.
    profile: Profile,
}

/// Why no `Build` could be made.
enum Problem {
    /// No monitor shows a picture. Trying again later can work.
    NoMonitor,
    /// The graphics device couldn't be made, with Windows' words. Trying again later can
    /// work: a driver that is being reset comes back.
    Device(String),
    /// No usable encoder.
    NoEncoder(String),
    /// Anything else. Trying again won't help.
    Failed(String),
}

/// An encoder on the source's texture, at the monitor's size.
fn new_encoder(gpu: &Gpu, source: &Source, fps: u32, bitrate: u32, profile: Profile) -> Result<Encoder, EncoderError> {
    let settings = EncoderSettings { width: gpu.width, height: gpu.height, fps, bitrate, profile };
    Encoder::new(gpu, source.texture(), &settings)
}

impl Build {
    /// The graphics device, the source's texture (nothing captured yet) and an encoder on it.
    fn make(kind: SourceKind, fps: u32, bitrate: u32, profile: Profile) -> Result<Build, Problem> {
        let gpu = Gpu::for_main_monitor().map_err(|error| match error {
            GpuError::NoMonitor => Problem::NoMonitor,
            GpuError::Unsupported(text) => Problem::Failed(text),
            GpuError::Other(text) => Problem::Device(text),
        })?;
        let source = Source::new(kind, &gpu).map_err(Problem::Failed)?;
        let encoder = new_encoder(&gpu, &source, fps, bitrate, profile).map_err(|error| match error {
            EncoderError::NoEncoder(_) => Problem::NoEncoder(error.to_string()),
            EncoderError::Failed(_) => Problem::Failed(error.to_string()),
        })?;
        Ok(Build { encoder, source, gpu, profile })
    }

    /// The size `Ready` tells: width, height, HDR.
    fn size(&self) -> (u32, u32, bool) {
        (self.gpu.width, self.gpu.height, self.source.hdr(&self.gpu))
    }

    /// The same device and source, with an encoder in `profile` on the same texture. The
    /// old encoder goes first: a card allows only a few at once.
    fn with_profile(self, profile: Profile, fps: u32, bitrate: u32) -> Result<Build, EncoderError> {
        let Build { encoder, source, gpu, .. } = self;
        drop(encoder);
        let encoder = new_encoder(&gpu, &source, fps, bitrate, profile)?;
        Ok(Build { encoder, source, gpu, profile })
    }
}

/// What the session has asked for, as far as the worker is concerned.
struct Wish {
    /// `Begin` came: pictures may go out.
    begun: bool,
    paused: bool,
    locked: bool,
    /// The profile asked for: High until `Begin` says otherwise.
    profile: Profile,
    /// When the PC was last unlocked.
    unlocked_at: Option<Instant>,
    /// Part H (reading 16): the pictures a second, the clock's rate until an away mode's `Rate`
    /// says fewer. A new encoder is made for it.
    pictures: u32,
}

/// What the session has been told, so that each news goes out once.
struct Told {
    /// The last `Ready`'s size, None before the first.
    ready: Option<(u32, u32, bool)>,
    /// What the capture shows, as last told. Live until told otherwise.
    showing: Showing,
    /// The encoder's bitrate as the session knows it. A new encoder is made with it.
    bitrate: u32,
    /// Refused bitrate changes, as last told.
    refused: u64,
}

impl Told {
    fn ready(&mut self, events: &dyn Fn(VideoEvent), size: (u32, u32, bool)) {
        if self.ready != Some(size) {
            let (width, height, hdr) = size;
            events(VideoEvent::Ready { width, height, hdr });
            self.ready = Some(size);
        }
    }

    fn show(&mut self, events: &dyn Fn(VideoEvent), showing: Showing) {
        if self.showing != showing {
            events(VideoEvent::Showing(showing));
            self.showing = showing;
        }
    }

    /// Tells the encoder's bitrate in force and the refusals so far, if either changed.
    fn bitrate_news(&mut self, events: &dyn Fn(VideoEvent), in_force: u32, refused: u64) {
        if in_force != self.bitrate || refused != self.refused {
            events(VideoEvent::Bitrate { in_force, refused: refused != self.refused });
            self.bitrate = in_force;
            self.refused = refused;
        }
    }
}

/// What the worker does next.
#[derive(Debug)]
enum Flow {
    Go,
    End,
}

// ---- The capture's move to another desktop ------------------------------------------------------

/// The capture's way to another desktop, in the steps `carry` puts in order.
trait Carry {
    /// Closes the capture: a thread that holds one may not be let go to another desktop.
    fn close(&mut self);
    /// Moves the thread.
    fn step(&mut self) -> Result<(), u32>;
    /// Makes what is missing, and opens the capture there.
    fn open(&mut self) -> Result<(), u32>;
    /// Drops the graphics device, the source and the encoder too. False when that can't help: there
    /// are none, or they are new already.
    fn drop_all(&mut self) -> bool;
}

/// Two tries. The first keeps the graphics device and the encoder, and drops the capture alone. If
/// Windows refuses, everything is dropped, the thread moves, and all is made again. When another
/// desktop opened than the one told, there is no second try: the watcher's next look settles it.
fn carry(way: &mut impl Carry) -> Result<(), u32> {
    way.close();
    let refused = match way.step().and_then(|()| way.open()) {
        Ok(()) => return Ok(()),
        Err(number) => number,
    };
    if refused == NOT_THE_ONE || !way.drop_all() {
        return Err(refused);
    }
    way.step()?;
    way.open()
}

/// One way to a desktop: the session's move `n`, or the worker's own (None), and when it began.
#[derive(Clone, Copy)]
struct Going {
    n: Option<u64>,
    began: Instant,
}

/// A capture just opened, whose first picture hasn't come. The texture still shows what was there
/// before, so nothing is encoded and nothing is told as live.
struct First {
    going: Going,
    /// When that is told as a failure. None once it was: the wait goes on.
    until: Option<Instant>,
    /// The capture was lost here, on the secure desktop, and opened again by itself.
    again: bool,
}

/// A capture error's word in the log.
fn source_word(error: &SourceError) -> &'static str {
    match error {
        SourceError::Lost => "lost",
        SourceError::DeviceLost => "device",
        SourceError::Resized => "resized",
        SourceError::Refused => "refused",
        SourceError::Other(_) => "other",
    }
}

/// The word in the log for why nothing could be made.
fn problem_word(problem: &Problem) -> &'static str {
    match problem {
        Problem::NoMonitor => "no_monitor",
        Problem::Device(_) => "device",
        Problem::NoEncoder(_) => "encoder",
        Problem::Failed(_) => "other",
    }
}

/// The word for a thread that wasn't let go to the desktop, and for a capture that gave no picture.
const MOVE_WORD: &str = "move";
const PICTURE_WORD: &str = "no_picture";

/// The video thread's state. It lives and dies on that thread.
struct Worker<'a> {
    start: VideoStart,
    commands: &'a Receiver<VideoCommand>,
    events: &'a dyn Fn(VideoEvent),
    /// The numbers of every run, and of the bitrate changes the worker made itself.
    report: &'a mut VideoReport,
    /// None before the first make, and after a loss that needs everything made again.
    build: Option<Build>,
    wish: Wish,
    told: Told,
    pointer: Pointer,
    retry: Retry,
    /// No try at the capture or the device before this.
    rest_until: Option<Instant>,
    /// The report's frame count when the last trouble was met.
    trouble_at: Option<u64>,
    /// The thread's way from one desktop to another, and where it is to stand.
    mover: Box<dyn Mover>,
    desk: Desk,
    /// The way to `desk`, not gone yet.
    going: Option<Going>,
    /// The capture is open there, and its first picture is waited for.
    first: Option<First>,
    /// A picture came since the capture was opened.
    seen: bool,
    /// The session's last move failed: no picture until its next one.
    away: bool,
    /// Everything was dropped for a move, and none worked since.
    dropped: bool,
    /// When the capture was lost, until it is open again.
    lost_at: Option<Instant>,
    /// Why the last way failed, in a word for the log.
    why: &'static str,
    /// The last `Opened` said.
    said: Option<(Desk, Option<&'static str>)>,
}

impl Carry for Worker<'_> {
    fn close(&mut self) {
        if let Some(build) = &mut self.build {
            build.source.close();
        }
    }

    fn step(&mut self) -> Result<(), u32> {
        self.why = MOVE_WORD;
        self.mover.step(self.desk)
    }

    /// Before `Begin` and while locked nothing is captured: the thread's move is all there is.
    fn open(&mut self) -> Result<(), u32> {
        if !self.wish.begun || self.wish.locked {
            return Ok(());
        }
        if self.build.is_none() {
            match Build::make(self.start.source, self.wish.pictures, self.told.bitrate, self.wish.profile) {
                Ok(build) => self.built(build),
                Err(problem) => {
                    self.why = problem_word(&problem);
                    return Err(NO_CAPTURE);
                }
            }
        }
        self.open_capture().map_err(|error| {
            self.why = source_word(&error);
            NO_CAPTURE
        })
    }

    /// A capture that is refused although all was just made again isn't helped by making it once more
    /// at each of the session's tries. A thread that isn't let go may still be, with nothing held.
    fn drop_all(&mut self) -> bool {
        if self.build.is_none() || (self.dropped && self.why != MOVE_WORD) {
            return false;
        }
        self.build = None;
        self.dropped = true;
        true
    }
}

impl<'a> Worker<'a> {
    fn new(
        start: VideoStart,
        mover: Box<dyn Mover>,
        commands: &'a Receiver<VideoCommand>,
        events: &'a dyn Fn(VideoEvent),
        report: &'a mut VideoReport,
    ) -> Worker<'a> {
        let desk = if start.desk.secure() { start.desk } else { Desk::Normal };
        Worker {
            mover,
            desk,
            // The thread goes there first, with nothing made yet that could hold it back.
            going: desk.secure().then(|| Going { n: None, began: Instant::now() }),
            first: None,
            seen: false,
            away: false,
            dropped: false,
            lost_at: None,
            why: MOVE_WORD,
            said: None,
            wish: Wish {
                begun: false,
                paused: false,
                locked: start.locked,
                profile: Profile::High,
                unlocked_at: None,
                pictures: start.fps,
            },
            told: Told { ready: None, showing: Showing::Live, bitrate: start.bitrate, refused: 0 },
            pointer: Pointer::default(),
            retry: Retry::default(),
            rest_until: None,
            trouble_at: None,
            build: None,
            start,
            commands,
            events,
            report,
        }
    }

    fn work(mut self) {
        while let Flow::Go = self.turn() {}
    }

    /// One turn: wait out a rest or a hold, go to another desktop, make what is missing, wait for a
    /// first picture, or stream.
    fn turn(&mut self) -> Flow {
        let now = Instant::now();
        if let Some(until) = self.rest_until.filter(|until| *until > now) {
            return match self.commands.recv_timeout(until - now) {
                Ok(command) => self.take(command),
                Err(RecvTimeoutError::Timeout) => Flow::Go,
                Err(RecvTimeoutError::Disconnected) => Flow::End,
            };
        }
        self.rest_until = None;
        if let Some(going) = self.going.take() {
            return self.go(going);
        }
        // Also while held: getting ready needs no capture. After a move that failed, only if the
        // session waits for the first `Ready`: the next move makes it again.
        if self.build.is_none() && (!self.away || self.told.ready.is_none()) {
            return self.make();
        }
        let held = !self.wish.begun || self.wish.paused || self.wish.locked || self.away;
        // A move's answer is waited for while the page is paused too.
        if self.first.as_ref().is_some_and(|first| !held || first.going.n.is_some()) {
            return self.first_picture();
        }
        if held {
            return match self.commands.recv() {
                Ok(command) => self.take(command),
                Err(_) => Flow::End,
            };
        }
        self.stream()
    }

    /// Makes the graphics device, the source and the encoder; tells `Ready` at a new size.
    fn make(&mut self) -> Flow {
        let first = self.told.ready.is_none();
        let made = Build::make(self.start.source, self.wish.pictures, self.told.bitrate, self.wish.profile);
        match made {
            Ok(build) => {
                self.built(build);
                Flow::Go
            }
            // No picture at all is "no signal", not a refusal: the start goes on without one.
            Err(Problem::NoMonitor) => {
                if first {
                    self.told.ready(self.events, (0, 0, false));
                }
                self.told.show(self.events, Showing::NoSignal);
                self.rest(self.retry.lost());
                Flow::Go
            }
            Err(Problem::Device(_)) if !first => {
                self.told.show(self.events, Showing::NoSignal);
                self.rest(self.retry.lost());
                Flow::Go
            }
            Err(Problem::NoEncoder(text)) if first => {
                (self.events)(VideoEvent::NoEncoder(text));
                Flow::End
            }
            Err(Problem::Device(text) | Problem::NoEncoder(text) | Problem::Failed(text)) => {
                if first {
                    (self.events)(VideoEvent::Failed(text));
                    return Flow::End;
                }
                self.trouble(text)
            }
        }
    }

    /// Everything was made: it is kept, and a new size is told.
    fn built(&mut self, build: Build) {
        #[cfg(feature = "dev")]
        let build = {
            let mut build = build;
            if let (Some(model), Source::Pattern { pattern, .. }) = (&self.start.model, &mut build.source) {
                pattern.attach(model.clone());
            }
            build
        };
        self.told.ready(self.events, build.size());
        self.build = Some(build);
    }

    fn capture_is_open(&self) -> bool {
        self.build.as_ref().is_some_and(|build| build.source.is_open())
    }

    /// Opens the capture on the desktop the thread stands on. No picture came from it yet.
    fn open_capture(&mut self) -> Result<(), SourceError> {
        let Some(build) = &mut self.build else { return Err(SourceError::Lost) };
        build.source.open(&build.gpu)?;
        self.seen = false;
        Ok(())
    }

    /// Goes to `self.desk` and opens the capture there. One that is open there already stays.
    fn go(&mut self, going: Going) -> Flow {
        if !(self.mover.is_at(self.desk) && self.capture_is_open())
            && let Err(number) = carry(self)
        {
            self.close();
            self.went(going, Err(number));
        } else if self.capture_is_open() {
            self.first = Some(First { going, until: Some(going.began + PICTURE_WAIT), again: false });
        } else {
            self.went(going, Ok(()));
        }
        Flow::Go
    }

    /// How a way ended: the session's move gets its answer, and the log its line.
    fn went(&mut self, going: Going, result: Result<(), u32>) {
        let pictures = self.capture_is_open() && self.seen;
        if result.is_err() || pictures {
            self.say_opened(result.err().map(|_| self.why), going.began);
        }
        let rebuilt = self.dropped;
        if result.is_ok() && pictures {
            self.lost_at = None;
            self.dropped = false;
            self.retry.reset();
        }
        if let Some(n) = going.n {
            if result.is_ok() && pictures {
                // The session counts it as live from this answer on.
                self.told.showing = Showing::Live;
            }
            // A capture that is open and only has no picture yet stays, and goes on waiting.
            self.away = result.is_err() && !self.capture_is_open();
            (self.events)(VideoEvent::Moved { n, result, rebuilt });
        } else if result.is_err() && self.wish.begun {
            self.told.show(self.events, Showing::Secure);
            let wait = self.retry.refused();
            self.rest(wait);
        }
    }

    /// Says for the log that the capture is open, or why not. The same failure again is nothing new.
    fn say_opened(&mut self, failed: Option<&'static str>, began: Instant) {
        let news = Some((self.desk, failed));
        if failed.is_some() && self.said == news {
            return;
        }
        self.said = news;
        let ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
        (self.events)(VideoEvent::Opened { desk: self.desk, failed, ms });
    }

    /// Asks the capture just opened for its first picture, and waits a little if there is none.
    fn first_picture(&mut self) -> Flow {
        let (Some(first), Some(build)) = (&mut self.first, &mut self.build) else {
            self.first = None;
            return Flow::Go;
        };
        let now = Instant::now();
        let got = match build.source.frame(0) {
            Ok(got) => got,
            Err(error) => return self.first_failed(error, now),
        };
        // The pointer's news comes once, so it is not for the run to find.
        tell_pointer(&mut self.pointer, self.events, &self.start.link, got.pointer, now);
        self.seen |= got.fresh;
        if self.seen {
            let (going, again) = (first.going, first.again);
            self.first = None;
            self.went(going, Ok(()));
            if again {
                (self.events)(VideoEvent::Again);
            }
            return Flow::Go;
        }
        if first.until.is_some_and(|until| now >= until) {
            first.until = None;
            let going = first.going;
            first.going.n = None;
            self.why = PICTURE_WORD;
            if going.n.is_some() {
                self.went(going, Err(NO_PICTURE));
            } else {
                self.say_opened(Some(PICTURE_WORD), going.began);
                self.told.show(self.events, Showing::NoSignal);
            }
        }
        match self.commands.recv_timeout(FIRST_LOOK) {
            Ok(command) => self.take(command),
            Err(RecvTimeoutError::Timeout) => Flow::Go,
            Err(RecvTimeoutError::Disconnected) => Flow::End,
        }
    }

    /// The capture failed before its first picture. A move is tried again while it has time; else it
    /// is the repair any capture gets.
    fn first_failed(&mut self, error: SourceError, now: Instant) -> Flow {
        let Some(First { going, .. }) = self.first.take() else { return Flow::Go };
        if going.n.is_none() {
            return self.capture_failed(error);
        }
        self.why = source_word(&error);
        self.close();
        // What opening it again can't repair gets everything made again.
        if !matches!(error, SourceError::Lost | SourceError::Refused) {
            self.build = None;
            self.dropped = true;
        }
        if now < going.began + PICTURE_WAIT {
            self.going = Some(going);
            self.rest(MOVE_PAUSE);
        } else {
            self.went(going, Err(NO_CAPTURE));
        }
        Flow::Go
    }

    /// Takes a command that came while no run was going, or that ended one.
    fn take(&mut self, command: VideoCommand) -> Flow {
        match command {
            VideoCommand::Begin { profile } => {
                self.wish.begun = true;
                self.wish.profile = profile;
                if let Some(build) = self.build.take_if(|build| build.profile != profile) {
                    match build.with_profile(profile, self.wish.pictures, self.told.bitrate) {
                        Ok(build) => self.build = Some(build),
                        Err(error) => return self.trouble(error.to_string()),
                    }
                }
            }
            // Every run starts with a key frame, and none is running.
            VideoCommand::ForceKey => {}
            VideoCommand::SetBitrate(bitrate) => self.set_bitrate(bitrate),
            VideoCommand::Rate { fps, bitrate } => self.set_rate(fps, bitrate),
            VideoCommand::Pause => self.wish.paused = true,
            VideoCommand::Resume => self.wish.paused = false,
            VideoCommand::Locked(true) => {
                self.wish.locked = true;
                self.close();
                // Closed on purpose from here on: no loss is being repaired.
                self.lost_at = None;
                // A move that waited for its picture: the thread stands there, and while locked that
                // is all there is.
                if let Some(First { going, .. }) = self.first.take() {
                    self.went(going, Ok(()));
                }
            }
            VideoCommand::Locked(false) => {
                if self.wish.locked {
                    self.wish.locked = false;
                    self.wish.unlocked_at = Some(Instant::now());
                    // The desktop came back: try it at once, whatever the last wait was.
                    self.rest_until = None;
                    // The session shows live again: what the capture said around the lock
                    // was the lock's doing. Real trouble is told afresh after the grace.
                    self.told.showing = Showing::Live;
                }
            }
            // The newest move counts: one under way gets no answer any more, and the session waits for
            // none. It is tried at once, whatever the last wait was.
            VideoCommand::Move { n, to } => {
                self.desk = to;
                self.first = None;
                self.away = false;
                self.rest_until = None;
                self.going = Some(Going { n: Some(n), began: Instant::now() });
            }
            VideoCommand::Stop => return Flow::End,
        }
        Flow::Go
    }

    /// A bitrate change while no run is going: the worker gives it to the encoder itself.
    fn set_bitrate(&mut self, bitrate: u32) {
        let Some(build) = &mut self.build else {
            // No encoder now: the next one is made with it. 0 is refused, as the encoder would.
            let in_force = if bitrate == 0 {
                self.report.bitrates_refused += 1;
                self.told.bitrate
            } else {
                bitrate
            };
            self.told.bitrate_news(self.events, in_force, self.report.bitrates_refused);
            return;
        };
        if build.encoder.set_bitrate(bitrate).is_err() {
            self.report.bitrates_refused += 1;
        }
        self.told.bitrate_news(self.events, build.encoder.bitrate(), self.report.bitrates_refused);
    }

    /// Part H (reading 16): an away mode's rate, `pictures` a second at `bitrate`. The encoder takes
    /// it as `Encoder::set_rate` says; with none now, the next one is made for it. A rate the clock
    /// can't make by whole ticks, or a 0, is refused and counted as a bitrate refused.
    fn set_rate(&mut self, pictures: u32, bitrate: u32) {
        let fits = pictures > 0 && self.start.fps % pictures == 0 && bitrate > 0;
        if fits {
            self.wish.pictures = pictures;
        }
        let Some(build) = &mut self.build else {
            let in_force = if fits {
                bitrate
            } else {
                self.report.bitrates_refused += 1;
                self.told.bitrate
            };
            self.told.bitrate_news(self.events, in_force, self.report.bitrates_refused);
            return;
        };
        if !fits || build.encoder.set_rate(pictures, bitrate).is_err() {
            self.report.bitrates_refused += 1;
        }
        self.told.bitrate_news(self.events, build.encoder.bitrate(), self.report.bitrates_refused);
    }

    /// Opens the capture if it isn't open, and runs the loop until it ends. On the secure desktop a
    /// capture just opened gives its first picture before anything goes out: one screen may have
    /// followed another, and the texture still shows the one before.
    fn stream(&mut self) -> Flow {
        if !self.mover.is_at(self.desk) {
            // The way there at the start failed.
            self.going = Some(Going { n: None, began: Instant::now() });
            return Flow::Go;
        }
        if !self.capture_is_open() {
            let (now, lost_at) = (Instant::now(), self.lost_at);
            let began = lost_at.unwrap_or(now);
            if let Err(error) = self.open_capture() {
                self.say_opened(Some(source_word(&error)), began);
                return self.capture_failed(error);
            }
            if self.desk.secure() {
                let going = Going { n: None, began };
                self.first = Some(First { going, until: Some(now + PICTURE_WAIT), again: lost_at.is_some() });
                return Flow::Go;
            }
            self.lost_at = None;
            if lost_at.is_some() {
                self.say_opened(None, began);
            }
        }
        let Some(build) = self.build.as_mut() else { return Flow::Go };

        let frames_before = self.report.frames;
        let events = self.events;
        let link = &self.start.link;
        let counters = &*self.start.counters;
        let time_base = self.start.time_base;
        let told = &mut self.told;
        let pointer = &mut self.pointer;
        let seen = &mut self.seen;
        // The tick the next picture should have: a later one means ticks were missed.
        let mut next_index = 0;
        let mut sink = |frame: EncodedFrame| -> bool {
            let stamp = stamp_90khz(frame.captured.saturating_duration_since(time_base));
            if !link.frame(frame.data, stamp, frame.captured) {
                return false;
            }
            let encode_us = u64::try_from(frame.encode_time.as_micros()).unwrap_or(u64::MAX);
            counters.frames.fetch_add(1, Ordering::Relaxed);
            counters.encode_us.fetch_add(encode_us, Ordering::Relaxed);
            counters.skipped.fetch_add(frame.index.saturating_sub(next_index), Ordering::Relaxed);
            counters.keys.fetch_add(u64::from(frame.key), Ordering::Relaxed);
            next_index = frame.index + 1;
            // A picture came: the capture is live, if it wasn't.
            told.show(events, Showing::Live);
            told.bitrate_news(events, frame.bitrate, frame.bitrates_refused);
            *seen |= frame.fresh;
            tell_pointer(pointer, events, link, frame.pointer, frame.captured);
            true
        };
        let ended = video::run(
            &mut build.source,
            &mut build.encoder,
            self.start.fps,
            self.commands,
            &mut sink,
            self.report,
        );
        // A bitrate change taken just before the run ended goes out now.
        self.told.bitrate_news(self.events, build.encoder.bitrate(), self.report.bitrates_refused);
        if self.report.frames > frames_before {
            self.retry.reset();
            self.dropped = false;
        }

        match ended {
            Ended::Stop | Ended::SenderGone | Ended::SinkRefused => Flow::End,
            Ended::Hold(command) => self.take(command),
            Ended::Source(error) => self.capture_failed(error),
            Ended::Encoder(error) => self.trouble(error.to_string()),
            Ended::Timer(text) => self.trouble(Ended::Timer(text).to_string()),
        }
    }

    /// Tells what the capture shows, then waits to open it again or to make everything again.
    fn capture_failed(&mut self, error: SourceError) -> Flow {
        self.lost_at.get_or_insert_with(Instant::now);
        let since_unlock = self.wish.unlocked_at.map(|at| at.elapsed());
        let Some(repair) = repair(&error, &mut self.retry, since_unlock) else {
            return self.trouble(Ended::Source(error).to_string());
        };
        if let Some(showing) = repair.show {
            self.told.show(self.events, showing);
        }
        if repair.rebuild {
            self.build = None;
        } else if let Some(build) = &mut self.build {
            build.source.close();
        }
        self.rest(repair.wait);
        Flow::Go
    }

    /// A failure nobody knows the repair of. Everything is made again, once: a second
    /// within a second of pictures after that is the end.
    fn trouble(&mut self, text: String) -> Flow {
        let fps = u64::from(self.start.fps);
        if self.trouble_at.is_some_and(|at| self.report.frames < at + fps) {
            (self.events)(VideoEvent::Failed(text));
            return Flow::End;
        }
        self.trouble_at = Some(self.report.frames);
        self.build = None;
        Flow::Go
    }

    /// No try at the capture or the device for `wait`; commands are still taken.
    fn rest(&mut self, wait: Duration) {
        self.rest_until = Some(Instant::now() + wait);
    }
}

#[cfg(test)]
mod tests {
    use std::mem;

    use super::*;
    use crate::cursor::{ShapeInfo, ShapeKind, pointer_packet};
    use crate::desk::PretendMover;
    use crate::link::rtc::detached_sender;

    #[test]
    fn retry_waits_250_ms_or_grow_to_4_s() {
        let ms = Duration::from_millis;
        let mut retry = Retry::default();
        // A lost capture, a lost device or no monitor: every 250 ms, however often.
        for _ in 0..3 {
            assert_eq!(retry.lost(), ms(250));
        }
        // Refusals in a row: 250 ms, doubling, then 4 s for as long as they go on.
        let waits: Vec<Duration> = (0..7).map(|_| retry.refused()).collect();
        assert_eq!(waits, [ms(250), ms(500), ms(1_000), ms(2_000), ms(4_000), ms(4_000), ms(4_000)]);
        // A loss in between doesn't start the refusals' count again; capture working does.
        assert_eq!(retry.lost(), ms(250));
        assert_eq!(retry.refused(), ms(4_000));
        retry.reset();
        assert_eq!(retry.refused(), ms(250));
        assert_eq!(retry.refused(), ms(500));
    }

    #[test]
    fn stamps_are_90_khz_from_the_time_base() {
        assert_eq!(stamp_90khz(Duration::ZERO), 0);
        assert_eq!(stamp_90khz(Duration::from_secs(1)), 90_000);
        // One frame at 60 a second.
        assert_eq!(stamp_90khz(Duration::from_micros(16_667)), 1_500);
        // A day: exact, no overflow.
        assert_eq!(stamp_90khz(Duration::from_secs(86_400)), 7_776_000_000);
        // Never past the top, whatever the time.
        assert_eq!(stamp_90khz(Duration::MAX), u64::MAX);
    }

    #[test]
    fn capture_errors_get_their_repair() {
        let ms = Duration::from_millis;
        let mut retry = Retry::default();
        let lost = repair(&SourceError::Lost, &mut retry, None);
        assert_eq!(lost, Some(Repair { show: Some(Showing::NoSignal), wait: ms(250), rebuild: false }));
        let refused = repair(&SourceError::Refused, &mut retry, None);
        assert_eq!(refused, Some(Repair { show: Some(Showing::Secure), wait: ms(250), rebuild: false }));
        let again = repair(&SourceError::Refused, &mut retry, None);
        assert_eq!(again.map(|repair| repair.wait), Some(ms(500)));
        for error in [SourceError::DeviceLost, SourceError::Resized] {
            let rebuilt = repair(&error, &mut retry, None);
            let expected = Repair { show: Some(Showing::NoSignal), wait: ms(250), rebuild: true };
            assert_eq!(rebuilt, Some(expected), "{error:?}");
        }
        // Within 2 s of an unlock Windows is still handing the desktop back: nothing is told yet.
        let soon = Some(ms(1_999));
        assert_eq!(repair(&SourceError::Refused, &mut retry, soon).and_then(|repair| repair.show), None);
        assert_eq!(repair(&SourceError::Lost, &mut retry, soon).and_then(|repair| repair.show), None);
        let later = Some(ms(2_000));
        let told = repair(&SourceError::Refused, &mut retry, later).and_then(|repair| repair.show);
        assert_eq!(told, Some(Showing::Secure));
        // Nobody knows what repairs anything else.
        assert_eq!(repair(&SourceError::Other("AcquireNextFrame: failed".into()), &mut retry, None), None);
    }

    #[test]
    fn a_desktop_that_still_doesnt_fit_has_no_repair() {
        let rebuild = Some(Repair { show: Some(Showing::NoSignal), wait: Duration::from_millis(250), rebuild: true });
        let mut retry = Retry::default();
        // The first misfit: everything is made again, at the desktop's new size.
        assert_eq!(repair(&SourceError::Resized, &mut retry, None), rebuild);
        // Made again, and still no fit before any picture: making it again won't help (an
        // HDR picture that isn't BGRA, a turned monitor). Lost or refused captures in
        // between are no picture either.
        assert!(repair(&SourceError::Lost, &mut retry, None).is_some());
        assert!(repair(&SourceError::Refused, &mut retry, None).is_some());
        assert_eq!(repair(&SourceError::Resized, &mut retry, None), None);
        assert_eq!(repair(&SourceError::Resized, &mut retry, None), None);
        // A picture in between: the next misfit is a new size, and gets its rebuild.
        retry.reset();
        assert_eq!(repair(&SourceError::Resized, &mut retry, None), rebuild);
        // A lost graphics device gets its rebuild every time.
        for _ in 0..3 {
            assert_eq!(repair(&SourceError::DeviceLost, &mut retry, None), rebuild);
        }
    }

    /// What a worker on the desktop is started with in the tests that make nothing on the
    /// graphics card: only the worker's own bookkeeping runs.
    fn bare_start() -> VideoStart {
        let (link, _) = detached_sender();
        VideoStart {
            number: 1,
            source: SourceKind::Desktop,
            fps: 60,
            bitrate: 15_000_000,
            locked: false,
            desk: Desk::Normal,
            time_base: Instant::now(),
            link,
            counters: Arc::default(),
            #[cfg(feature = "dev")]
            model: None,
        }
    }

    /// A pretend capture: it says what was done with it, and gives these answers in turn.
    struct Ways {
        said: Vec<&'static str>,
        steps: Vec<Result<(), u32>>,
        opens: Vec<Result<(), u32>>,
        /// A graphics device and an encoder are there.
        held: bool,
    }

    impl Carry for Ways {
        fn close(&mut self) {
            self.said.push("close");
        }

        fn step(&mut self) -> Result<(), u32> {
            self.said.push("step");
            self.steps.remove(0)
        }

        fn open(&mut self) -> Result<(), u32> {
            self.said.push("open");
            self.held = true;
            self.opens.remove(0)
        }

        fn drop_all(&mut self) -> bool {
            if self.held {
                self.said.push("drop");
            }
            mem::take(&mut self.held)
        }
    }

    /// One way with these answers: how it ended, and what was done, in order.
    fn carried(held: bool, steps: &[Result<(), u32>], opens: &[Result<(), u32>]) -> (Result<(), u32>, Vec<&'static str>) {
        let mut ways = Ways { said: Vec::new(), steps: steps.to_vec(), opens: opens.to_vec(), held };
        let ended = carry(&mut ways);
        assert!(ways.steps.is_empty() && ways.opens.is_empty(), "an answer nobody asked for: {:?}", ways.said);
        (ended, ways.said)
    }

    /// Reading 7, the first try: the graphics device and the encoder stay.
    #[test]
    fn at_a_change_the_capture_is_dropped_the_thread_moves_and_the_capture_is_opened_again() {
        assert_eq!(carried(true, &[Ok(())], &[Ok(())]), (Ok(()), vec!["close", "step", "open"]));
        // With nothing made yet it is the same way.
        assert_eq!(carried(false, &[Ok(())], &[Ok(())]), (Ok(()), vec!["close", "step", "open"]));
    }

    /// Reading 7, the second try: after a refused move, and after a capture that won't open there.
    #[test]
    fn a_refused_move_drops_everything_moves_and_makes_it_again() {
        assert_eq!(
            carried(true, &[Err(170), Ok(())], &[Ok(())]),
            (Ok(()), vec!["close", "step", "drop", "step", "open"])
        );
        assert_eq!(
            carried(true, &[Ok(()), Ok(())], &[Err(NO_CAPTURE), Ok(())]),
            (Ok(()), vec!["close", "step", "open", "drop", "step", "open"])
        );
        // Refused again: Windows' number, and no third try.
        assert_eq!(carried(true, &[Err(170), Err(5)], &[]), (Err(5), vec!["close", "step", "drop", "step"]));
        assert_eq!(
            carried(true, &[Err(170), Ok(())], &[Err(NO_CAPTURE)]),
            (Err(NO_CAPTURE), vec!["close", "step", "drop", "step", "open"])
        );
        // Nothing to drop, so a second try would be the first again.
        assert_eq!(carried(false, &[Err(170)], &[]), (Err(170), vec!["close", "step"]));
        // Another desktop opened than the one told: the encoder isn't the reason, and stays.
        assert_eq!(carried(true, &[Err(NOT_THE_ONE)], &[]), (Err(NOT_THE_ONE), vec!["close", "step"]));
    }

    #[test]
    fn a_desktop_that_never_fits_fails() {
        let (_sender, commands) = mpsc::channel();
        let (tell, heard) = mpsc::channel();
        let events = move |event: VideoEvent| {
            let _ = tell.send(event);
        };
        let mut report = VideoReport::default();
        let mut worker = Worker::new(bare_start(), PretendMover::make(Arc::default())(), &commands, &events, &mut report);
        let told = || heard.try_iter().collect::<Vec<VideoEvent>>();

        // The first misfit: "no signal", and everything is made again after 250 ms.
        assert!(matches!(worker.capture_failed(SourceError::Resized), Flow::Go));
        let first = told();
        assert!(matches!(first.as_slice(), [VideoEvent::Showing(Showing::NoSignal)]), "{first:?}");
        // The rest passes, everything is made again (the steps do that), and the desktop
        // still doesn't fit, with no picture in between: a failure nobody knows the repair
        // of. Everything is made again once more, at once, and nothing is told.
        worker.rest_until = None;
        assert!(matches!(worker.capture_failed(SourceError::Resized), Flow::Go));
        assert!(worker.build.is_none() && worker.rest_until.is_none());
        assert!(told().is_empty());
        // And still no fit: the end, and the session says `bye` / `error`.
        assert!(matches!(worker.capture_failed(SourceError::Resized), Flow::End));
        let last = told();
        let failed = |text: &str| text == "the desktop no longer fits the texture";
        assert!(matches!(last.as_slice(), [VideoEvent::Failed(text)] if failed(text)), "{last:?}");
    }

    #[test]
    fn an_unlock_tells_trouble_afresh() {
        let (_sender, commands) = mpsc::channel();
        let (tell, heard) = mpsc::channel();
        let events = move |event: VideoEvent| {
            let _ = tell.send(event);
        };
        let mut report = VideoReport::default();
        let mut worker = Worker::new(bare_start(), PretendMover::make(Arc::default())(), &commands, &events, &mut report);
        let told = || heard.try_iter().collect::<Vec<VideoEvent>>();
        let no_signal = |told: &[VideoEvent]| matches!(told, [VideoEvent::Showing(Showing::NoSignal)]);

        // Windows takes the capture away as the PC locks, before the lock's notice comes.
        assert!(matches!(worker.capture_failed(SourceError::Lost), Flow::Go));
        let lost = told();
        assert!(no_signal(&lost), "{lost:?}");
        assert!(matches!(worker.take(VideoCommand::Locked(true)), Flow::Go));
        // Unlocked: the session shows live again, and the worker counts it as told.
        assert!(matches!(worker.take(VideoCommand::Locked(false)), Flow::Go));
        assert_eq!(worker.told.showing, Showing::Live);
        // Within 2 s of the unlock nothing is told: Windows is still handing the desktop back.
        assert!(matches!(worker.capture_failed(SourceError::Lost), Flow::Go));
        assert!(told().is_empty());
        // After that, the same trouble as before the lock is told again.
        worker.wish.unlocked_at = Instant::now().checked_sub(UNLOCK_GRACE);
        assert!(matches!(worker.capture_failed(SourceError::Lost), Flow::Go));
        let again = told();
        assert!(no_signal(&again), "{again:?}");
    }

    #[test]
    fn the_pointer_is_sent_again_each_second() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let place = |x, y| PointerUpdate { position: Some((x, y, true)), shape: None };
        let nothing = PointerUpdate::default;
        let mut pointer = Pointer::default();
        // No place yet: nothing to send.
        assert_eq!(pointer.news(nothing(), at(0)), (None, None));
        // A place: its packet, with no shape yet (id 0).
        assert_eq!(pointer.news(place(10, 20), at(10)), (None, Some(pointer_packet(true, 0, 10, 20))));
        // Still: nothing until a second has passed, then the same packet again.
        assert_eq!(pointer.news(place(10, 20), at(500)), (None, None));
        assert_eq!(pointer.news(nothing(), at(1_009)), (None, None));
        assert_eq!(pointer.news(nothing(), at(1_010)), (None, Some(pointer_packet(true, 0, 10, 20))));

        // A new shape under a still pointer: the shape for the session, and at once a
        // packet with its id.
        let info = ShapeInfo { kind: ShapeKind::Color, width: 2, height: 2, pitch: 8, hot_x: 0, hot_y: 0 };
        let white = || Some((info, vec![255; 16]));
        let (shape, packet) = pointer.news(PointerUpdate { position: None, shape: white() }, at(1_100));
        assert_eq!(shape.map(|shape| shape.id), Some(1));
        assert_eq!(packet, Some(pointer_packet(true, 1, 10, 20)));
        // A move: its packet. A shape whose picture can't be made isn't sent, and the id stays.
        let unreadable = Some((ShapeInfo { width: 0, ..info }, vec![255; 16]));
        let moved = pointer.news(PointerUpdate { position: Some((11, 20, true)), shape: unreadable }, at(1_200));
        assert_eq!(moved, (None, Some(pointer_packet(true, 1, 11, 20))));
        // The ids go round past 65535 to 1, never 0.
        pointer.id = u16::MAX;
        let (shape, _) = pointer.news(PointerUpdate { position: None, shape: white() }, at(1_300));
        assert_eq!(shape.map(|shape| shape.id), Some(1));
    }

    #[test]
    fn the_packet_says_where_the_hot_spot_is() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut pointer = Pointer::default();
        // An I-beam: Windows places its picture's top left corner at 100, 200, and it points
        // with the pixel 4 right and 8 down of that corner. The packet says where it points.
        let beam = ShapeInfo { kind: ShapeKind::Color, width: 9, height: 16, pitch: 36, hot_x: 4, hot_y: 8 };
        let update = PointerUpdate { position: Some((100, 200, true)), shape: Some((beam, vec![255; 36 * 16])) };
        let (shape, packet) = pointer.news(update, at(0));
        let shape = shape.expect("the I-beam");
        assert_eq!((shape.id, shape.hot_x, shape.hot_y), (1, 4, 8));
        assert_eq!(packet, Some(pointer_packet(true, 1, 104, 208)));
        // A move: the same hot spot, at the new place.
        let moved = PointerUpdate { position: Some((110, 190, true)), shape: None };
        assert_eq!(pointer.news(moved, at(10)), (None, Some(pointer_packet(true, 1, 114, 198))));

        // A shape too large for its message is sent smaller, its hot spot with it: `hx`, `hy`
        // are in the picture the page gets. The packet stays in the screen's pixels.
        let large = ShapeInfo { kind: ShapeKind::Color, width: 128, height: 128, pitch: 512, hot_x: 31, hot_y: 17 };
        let update = PointerUpdate { position: Some((100, 200, true)), shape: Some((large, vec![255; 512 * 128])) };
        let (shape, packet) = pointer.news(update, at(20));
        let shape = shape.expect("the large shape");
        assert_eq!((shape.id, shape.rgba.width, shape.hot_x, shape.hot_y), (2, 64, 15, 8));
        assert_eq!(packet, Some(pointer_packet(true, 2, 131, 217)));

        // A shape whose picture can't be made isn't sent, but it is the one the PC shows:
        // its hot spot says where the pointer points.
        let unreadable = ShapeInfo { width: 0, hot_x: 2, hot_y: 3, ..beam };
        let update = PointerUpdate { position: Some((100, 200, true)), shape: Some((unreadable, vec![255; 16])) };
        assert_eq!(pointer.news(update, at(30)), (None, Some(pointer_packet(true, 2, 102, 203))));
        // A new shape with no new place: the newest corner, with the new shape's hot spot.
        let (shape, packet) = pointer.news(PointerUpdate { position: None, shape: Some((beam, vec![255; 36 * 16])) }, at(40));
        assert_eq!(shape.map(|shape| shape.id), Some(3));
        assert_eq!(packet, Some(pointer_packet(true, 3, 104, 208)));
    }
}

/// The worker on the test pattern, with a real encoder. Each test holds `ONE_SESSION`.
#[cfg(all(test, feature = "dev"))]
mod pattern_tests {
    use std::sync::atomic::AtomicBool;
    use std::mem;
    use std::sync::atomic::Ordering::Relaxed;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::channel::{ByeReason, HelperMessage, PhoneMessage, Screen, Src};
    use crate::desk::PretendMover;
    use crate::envelope::{Down, Remembered, Sid};
    use crate::link::policy::{START_ESTIMATE, target_bitrate};
    use crate::link::rtc::{Handed, ToLink, detached_sender};
    use crate::session::{
        Action, CONNECT_WAIT, Event, Now, PAUSE_LIMIT, PREPARE_WAIT, Session, SessionConfig, Totals, VideoOrder,
    };
    use crate::signal::budget::{Budget, Counts};
    use crate::tray::{Icon, TrayView};
    use crate::video::nvenc::ONE_SESSION;

    const FPS: u32 = 60;
    const BITRATE: u32 = 15_000_000;
    /// The longest a test waits for the worker to get ready, or for a picture or an event.
    const WAIT: Duration = Duration::from_secs(5);
    /// Long enough for the pictures already on their way to arrive.
    const SETTLE: Duration = Duration::from_millis(200);
    /// How long no picture must come to count as none.
    const QUIET: Duration = Duration::from_millis(300);

    /// A picture the worker handed to the link.
    struct Picture {
        data: Vec<u8>,
        stamp: u64,
        captured: Instant,
        key: bool,
    }

    /// A worker on the pattern, with its three ends: commands in; events, and what it
    /// handed to the link, out.
    struct Running {
        commands: Sender<VideoCommand>,
        events: Receiver<VideoEvent>,
        handed: Handed,
        counters: Arc<VideoCounters>,
        time_base: Instant,
        /// The `fast` packets met while waiting for pictures.
        fast: Vec<[u8; 8]>,
        /// The capture thread's moves are refused while it is set (`move fail capture`).
        refuse: Arc<AtomicBool>,
    }

    /// The main monitor's size, or None where it isn't on an NVIDIA card: the test then
    /// has nothing to run.
    fn nvidia_size() -> Option<(u32, u32)> {
        let gpu = Gpu::for_main_monitor().expect("a graphics device");
        if !gpu.nvidia {
            eprintln!("skipped: the main monitor isn't on an NVIDIA card");
            return None;
        }
        Some((gpu.width, gpu.height))
    }

    fn start(locked: bool) -> Running {
        on_pattern(1, locked, Desk::Normal, false, BITRATE, Instant::now())
    }

    /// A worker for session `number` on the pattern, with or without its noise, starting on `desk` at
    /// `bitrate`, its pictures stamped from `time_base`.
    fn on_pattern(number: u64, locked: bool, desk: Desk, noise: bool, bitrate: u32, time_base: Instant) -> Running {
        let refuse = Arc::<AtomicBool>::default();
        let (link, handed) = detached_sender();
        let counters = Arc::new(VideoCounters::default());
        let (tell, events) = mpsc::channel();
        let start = VideoStart {
            number,
            source: SourceKind::Pattern { noise },
            fps: FPS,
            bitrate,
            locked,
            desk,
            time_base,
            link,
            counters: Arc::clone(&counters),
            model: None,
        };
        let commands = spawn(start, PretendMover::make(Arc::clone(&refuse)), move |event| {
            let _ = tell.send(event);
        })
        .expect("the video thread");
        Running { commands, events, handed, counters, time_base, fast: Vec::new(), refuse }
    }

    /// The NAL unit types in an Annex B picture: the 5 low bits of the byte after each start code.
    fn nal_types(data: &[u8]) -> Vec<u8> {
        let mut types = Vec::new();
        let mut i = 0;
        while i + 3 < data.len() {
            if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
                types.push(data[i + 3] & 0x1f);
                i += 3;
            } else {
                i += 1;
            }
        }
        types
    }

    /// The `profile_idc` of the picture's sequence parameter set, if it has one.
    fn profile_idc(data: &[u8]) -> Option<u8> {
        let at = data.windows(4).position(|w| w[0] == 0 && w[1] == 0 && w[2] == 1 && w[3] & 0x1f == 7)?;
        data.get(at + 4).copied()
    }

    impl Running {
        fn send(&self, command: VideoCommand) {
            self.commands.send(command).expect("a running video thread");
        }

        /// The next event, waiting at most `WAIT`.
        fn event(&self) -> VideoEvent {
            self.events.recv_timeout(WAIT).expect("an event")
        }

        /// The first event, which must be `Ready`: its size.
        fn ready(&self) -> (u32, u32, bool) {
            match self.event() {
                VideoEvent::Ready { width, height, hdr } => (width, height, hdr),
                other => panic!("{other:?} came first"),
            }
        }

        /// The next `Bitrate` event's two values. Shapes on the way are passed over.
        fn bitrate(&self) -> (u32, bool) {
            loop {
                match self.event() {
                    VideoEvent::Bitrate { in_force, refused } => return (in_force, refused),
                    VideoEvent::Shape(_) => {}
                    other => panic!("{other:?} came before a bitrate"),
                }
            }
        }

        /// The next picture, waiting at most `wait`. The `fast` packets on the way are kept.
        fn picture(&mut self, wait: Duration) -> Option<Picture> {
            let until = Instant::now() + wait;
            loop {
                match self.handed.next(until.saturating_duration_since(Instant::now()))? {
                    ToLink::Frame { data, stamp, captured } => {
                        let key = nal_types(&data).contains(&5);
                        return Some(Picture { data, stamp, captured, key });
                    }
                    ToLink::Fast(packet) => self.fast.push(packet),
                    _ => panic!("the worker hands the link pictures and pointer packets only"),
                }
            }
        }

        /// True when no picture comes for `QUIET`, once those already on their way are in.
        fn none_come(&mut self) -> bool {
            thread::sleep(SETTLE);
            while self.picture(Duration::ZERO).is_some() {}
            self.picture(QUIET).is_none()
        }

        /// Stops the worker. Returns the events before `Ended`, and its report.
        fn stop(self) -> (Vec<VideoEvent>, VideoReport) {
            self.send(VideoCommand::Stop);
            let mut before = Vec::new();
            loop {
                match self.event() {
                    VideoEvent::Ended(report) => {
                        // The last event: the thread is over, and takes no command.
                        let after = self.events.recv_timeout(WAIT);
                        assert!(matches!(after, Err(RecvTimeoutError::Disconnected)), "{after:?} after Ended");
                        assert!(self.commands.send(VideoCommand::ForceKey).is_err(), "a command taken after Ended");
                        return (before, report);
                    }
                    other => before.push(other),
                }
            }
        }
    }

    #[test]
    fn ready_then_frames_after_begin() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(size) = nvidia_size() else { return };
        let mut running = start(false);
        let (width, height, hdr) = running.ready();
        assert_eq!((width, height), size, "the monitor's size");
        assert!(!hdr, "the pattern is never HDR");
        // Nothing goes to the link before `Begin`.
        assert!(running.picture(QUIET).is_none());

        running.send(VideoCommand::Begin { profile: Profile::High });
        let first = running.picture(WAIT).expect("a first picture");
        assert!(first.key, "the first picture is a key frame");
        assert_eq!(profile_idc(&first.data), Some(100), "High");
        let mut last_stamp = first.stamp;
        for _ in 0..10 {
            let picture = running.picture(WAIT).expect("a picture");
            assert!(!picture.key);
            // In 90 kHz units since the process's time base, and going up.
            assert_eq!(picture.stamp, stamp_90khz(picture.captured.duration_since(running.time_base)));
            assert!(picture.stamp > last_stamp);
            last_stamp = picture.stamp;
        }

        // The pattern's arrow came as shape 1, and the pointer's packets carry its id.
        match running.event() {
            VideoEvent::Shape(shape) => {
                assert_eq!(shape.id, 1);
                assert_eq!((shape.hot_x, shape.hot_y), (0, 0));
            }
            other => panic!("{other:?} came instead of the shape"),
        }
        assert!(!running.fast.is_empty(), "no pointer packet");
        for packet in &running.fast {
            assert_eq!(packet[..4], [1, 1, 1, 0], "type 1, visible, shape 1");
        }

        let counters = Arc::clone(&running.counters);
        let (events, report) = running.stop();
        // Nothing else to tell: the pattern is always live, and no bitrate was asked for.
        assert!(events.is_empty(), "{events:?}");
        assert!(report.frames >= 11, "{report:?}");
        assert_eq!(report.key_frames, 1);
        assert_eq!(counters.frames.load(Relaxed), report.frames);
        assert_eq!(counters.keys.load(Relaxed), 1);
        assert_eq!(counters.skipped.load(Relaxed), report.skipped);
        assert!(counters.encode_us.load(Relaxed) > 0);
    }

    #[test]
    fn a_different_profile_remakes_the_encoder() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        let mut running = start(false);
        running.ready();
        running.send(VideoCommand::Begin { profile: Profile::ConstrainedBaseline });
        let first = running.picture(WAIT).expect("a first picture");
        assert!(first.key);
        assert_eq!(profile_idc(&first.data), Some(66), "Constrained Baseline");
        let (events, _) = running.stop();
        // The same texture, so the same size: no second `Ready`.
        assert!(events.iter().all(|event| matches!(event, VideoEvent::Shape(_))), "{events:?}");
    }

    #[test]
    fn pause_stops_frames_and_resume_starts_with_a_key_frame() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        let mut running = start(false);
        running.ready();
        running.send(VideoCommand::Begin { profile: Profile::High });
        for _ in 0..3 {
            running.picture(WAIT).expect("a picture");
        }
        running.send(VideoCommand::Pause);
        assert!(running.none_come(), "a picture came while paused");
        running.send(VideoCommand::Resume);
        let back = running.picture(WAIT).expect("a picture after the resume");
        assert!(back.key, "the first picture after a resume is a key frame");
        assert!(!running.picture(WAIT).expect("a picture").key);
        let (_, report) = running.stop();
        assert_eq!(report.key_frames, 2);
    }

    #[test]
    fn locked_stops_frames_until_unlocked() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        // Made while locked: the texture and the encoder don't need the capture.
        let mut running = start(true);
        running.ready();
        running.send(VideoCommand::Begin { profile: Profile::High });
        assert!(running.none_come(), "a picture came while locked");
        running.send(VideoCommand::Locked(false));
        assert!(running.picture(WAIT).expect("a picture after the unlock").key);
        running.send(VideoCommand::Locked(true));
        assert!(running.none_come(), "a picture came while locked again");
        running.send(VideoCommand::Locked(false));
        assert!(running.picture(WAIT).expect("a picture after the second unlock").key);
        let (events, report) = running.stop();
        // A lock is Windows' news, not the capture's: the worker says no `Showing` for it.
        assert!(!events.iter().any(|event| matches!(event, VideoEvent::Showing(_))), "{events:?}");
        assert_eq!(report.key_frames, 2);
    }

    #[test]
    fn stop_ends_with_ended() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        // While streaming: `Ended` is the last event, with the pictures' numbers.
        let mut running = start(false);
        running.ready();
        running.send(VideoCommand::Begin { profile: Profile::High });
        running.picture(WAIT).expect("a picture");
        let (_, report) = running.stop();
        assert!(report.frames >= 1, "{report:?}");

        // Before `Begin`, the commands' sender gone: it ends all the same, having sent nothing.
        let running = start(false);
        running.ready();
        let Running { commands, events, handed, .. } = running;
        drop(commands);
        match events.recv_timeout(WAIT) {
            Ok(VideoEvent::Ended(report)) => assert_eq!(report.frames, 0),
            other => panic!("{other:?} came instead of Ended"),
        }
        assert!(handed.next(Duration::ZERO).is_none());

        // The link gone: the next picture finds no one to take it, and the worker ends.
        let mut running = start(false);
        running.ready();
        running.send(VideoCommand::Begin { profile: Profile::High });
        running.picture(WAIT).expect("a picture");
        let Running { commands: _kept, events, handed, .. } = running;
        drop(handed);
        let report = loop {
            match events.recv_timeout(WAIT).expect("an event") {
                VideoEvent::Ended(report) => break report,
                VideoEvent::Shape(_) => {}
                other => panic!("{other:?} came before Ended"),
            }
        };
        assert!(report.frames >= 1, "{report:?}");
    }

    #[test]
    fn a_refused_bitrate_is_reported() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        let mut running = start(false);
        running.ready();
        running.send(VideoCommand::Begin { profile: Profile::High });
        running.picture(WAIT).expect("a picture");
        // Refused while streaming (the encoder takes no 0): the one in force stays.
        running.send(VideoCommand::SetBitrate(0));
        assert_eq!(running.bitrate(), (BITRATE, true));
        running.send(VideoCommand::SetBitrate(8_000_000));
        assert_eq!(running.bitrate(), (8_000_000, false));
        // While paused the worker takes the change itself, with the same news.
        running.send(VideoCommand::Pause);
        running.send(VideoCommand::SetBitrate(0));
        assert_eq!(running.bitrate(), (8_000_000, true));
        running.send(VideoCommand::SetBitrate(6_000_000));
        assert_eq!(running.bitrate(), (6_000_000, false));
        let (_, report) = running.stop();
        assert_eq!(report.bitrates_refused, 2);
    }

    /// Stage 3, build step 2, Part H (reading 16): a mode's rate reaches the encoder while streaming
    /// and while paused, its bitrate is told as the session gave it, and the pictures come at it.
    #[test]
    fn a_rate_order_reaches_the_encoder() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        // The time 31 pictures take: 30 gaps.
        let thirty_gaps = |running: &mut Running| {
            let first = running.picture(WAIT).expect("a picture").captured;
            let mut last = first;
            for _ in 0..30 {
                last = running.picture(WAIT).expect("a picture").captured;
            }
            last.duration_since(first)
        };
        let mut running = start(false);
        running.ready();
        running.send(VideoCommand::Begin { profile: Profile::High });
        running.picture(WAIT).expect("a picture");
        running.send(VideoCommand::Rate { fps: 30, bitrate: 4_000_000 });
        assert_eq!(running.bitrate(), (4_000_000, false));
        // Pictures on their way at 60 come first.
        thread::sleep(SETTLE);
        while running.picture(Duration::ZERO).is_some() {}
        let gaps = thirty_gaps(&mut running);
        assert!(gaps >= Duration::from_millis(950), "{gaps:?}");
        // Paused, the worker takes it itself; back, the pictures come at 60.
        running.send(VideoCommand::Pause);
        running.send(VideoCommand::Rate { fps: 60, bitrate: 6_000_000 });
        assert_eq!(running.bitrate(), (6_000_000, false));
        running.send(VideoCommand::Resume);
        let gaps = thirty_gaps(&mut running);
        assert!(gaps < Duration::from_millis(900), "{gaps:?}");
        let (_, report) = running.stop();
        assert_eq!(report.bitrates_refused, 0);
    }

    /// The worker's command for one of the session's orders: the same thing under the
    /// worker's name, as the app's executor gives it.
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

    /// The clock as the session's events see it.
    fn now() -> Now {
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).expect("a clock after 1970").as_secs();
        Now { at: Instant::now(), unix }
    }

    /// A session and its real video thread, wired as the app wires them: the session's
    /// video actions become the worker's commands, the worker's events the session's
    /// events. The test plays the phone, the link and the PC. The session's other actions
    /// are only kept: nothing is published, shown or kept awake.
    struct Wired {
        session: Session,
        /// The process's time base: the session's `pong` and the worker's stamps share it.
        time_base: Instant,
        /// The session's number, and its video thread once `StartVideo` came.
        number: u64,
        video: Option<Running>,
        /// The session's other actions, in order, since the last look.
        out: Vec<Action>,
        /// The worker's events by kind, in order.
        heard: Vec<&'static str>,
        /// The worker's report, once it ended.
        ended: Option<VideoReport>,
        /// The pictures the link took, their bytes, and the key frames among them.
        pictures: u64,
        bytes: u64,
        keys: u64,
    }

    impl Wired {
        /// A paired, unlocked helper on the pattern, with nothing accepted yet.
        fn new() -> Wired {
            let time_base = Instant::now();
            let config = SessionConfig {
                src: Src::Pattern,
                fps: FPS,
                version: "0.1.0",
                time_base,
                prepare_wait: PREPARE_WAIT,
                connect_wait: CONNECT_WAIT,
                pause_limit: PAUSE_LIMIT,
                // This session never speaks control, and has no bond.
                local_time: |_| None,
                random: crate::bond::system_random,
                // Nor goes away from home: no pass is ever drawn.
                away_draw: || Box::new(|_: &mut [u8]| false),
            };
            // The process started a minute ago.
            let remembered = Remembered::new(None, now().unix - 60);
            let session = Session::new(config, true, false, remembered, Budget::new(Counts::default()));
            Wired {
                session,
                time_base,
                number: 0,
                video: None,
                out: Vec::new(),
                heard: Vec::new(),
                ended: None,
                pictures: 0,
                bytes: 0,
                keys: 0,
            }
        }

        fn video(&mut self) -> &mut Running {
            self.video.as_mut().expect("a video thread")
        }

        /// Hands the session an event, now. What it asks of the video thread is done at
        /// once; its other actions are kept.
        fn handle(&mut self, event: Event) {
            for action in self.session.handle(event, now()) {
                match action {
                    Action::StartVideo { number, locked } => {
                        assert!(self.video.is_none(), "a second video thread");
                        self.number = number;
                        // The noise keeps the encoder busy, so the stream sends what its
                        // bitrate allows: enough for the session to change it (R19).
                        let bitrate = target_bitrate(START_ESTIMATE);
                        self.video = Some(on_pattern(number, locked, Desk::Normal, true, bitrate, self.time_base));
                    }
                    Action::MoveCapture { number, n, to } => {
                        assert_eq!(number, self.number);
                        self.video().send(VideoCommand::Move { n, to });
                    }
                    Action::BeginVideo { number, profile } => {
                        assert_eq!(number, self.number);
                        self.video().send(VideoCommand::Begin { profile });
                    }
                    Action::Video { number, order } => {
                        assert_eq!(number, self.number);
                        self.video().send(command(order));
                    }
                    Action::StopVideo { number } => {
                        assert_eq!(number, self.number);
                        // A thread that already ended takes no command, and needs none.
                        let _ = self.video().commands.send(VideoCommand::Stop);
                    }
                    other => self.out.push(other),
                }
            }
        }

        /// Hands one of the worker's events to the session, as the app does. Gives the
        /// session's event; None for `Ended`, whose report is kept (the app logs it).
        fn take(&mut self, event: VideoEvent) -> Option<Event> {
            let number = self.number;
            let (kind, event) = match event {
                VideoEvent::Ready { width, height, hdr } => ("ready", Event::VideoReady { number, width, height, hdr }),
                // The app logs the texts.
                VideoEvent::NoEncoder(_) => ("no_encoder", Event::VideoNoEncoder { number }),
                VideoEvent::Failed(_) => ("failed", Event::VideoFailed { number }),
                VideoEvent::Showing(showing) => ("showing", Event::Capture { number, showing }),
                VideoEvent::Shape(shape) => ("shape", Event::Shape { number, shape }),
                VideoEvent::Bitrate { in_force, refused } => ("bitrate", Event::Bitrate { number, in_force, refused }),
                VideoEvent::Moved { n, result, rebuilt } => ("moved", Event::CaptureMoved { number, n, result, rebuilt }),
                VideoEvent::Again => ("again", Event::CaptureAgain { number }),
                // A line for the log.
                VideoEvent::Opened { .. } => {
                    self.heard.push("opened");
                    return None;
                }
                VideoEvent::Ended(report) => {
                    self.heard.push("ended");
                    self.ended = Some(report);
                    return None;
                }
            };
            self.heard.push(kind);
            self.handle(event.clone());
            Some(event)
        }

        /// Hands the worker's events to the session until one that `found` picks, and gives it.
        fn until(&mut self, what: &str, found: impl Fn(&Event) -> bool) -> Event {
            loop {
                let event = self.video().events.recv_timeout(WAIT).unwrap_or_else(|_| panic!("no {what} came"));
                if let Some(event) = self.take(event)
                    && found(&event)
                {
                    return event;
                }
            }
        }

        /// Hands the session the events the worker already sent.
        fn pass(&mut self) {
            while let Ok(event) = self.video().events.try_recv() {
                self.take(event);
            }
        }

        /// Hands the worker's events to the session up to `Ended`, which must be the last,
        /// then takes the pictures left. Gives the worker's report.
        fn ended(&mut self) -> VideoReport {
            while self.ended.is_none() {
                let event = self.video().events.recv_timeout(WAIT).expect("Ended");
                self.take(event);
            }
            let after = self.video().events.recv_timeout(WAIT);
            assert!(matches!(after, Err(RecvTimeoutError::Disconnected)), "{after:?} after Ended");
            // The worker's end of the link went with it: what it handed over is all there.
            while self.picture(Duration::ZERO).is_some() {}
            self.ended.take().expect("the report")
        }

        /// The next picture the link took, waiting at most `wait`.
        fn picture(&mut self, wait: Duration) -> Option<Picture> {
            let picture = self.video().picture(wait)?;
            self.pictures += 1;
            self.bytes += picture.data.len() as u64;
            self.keys += u64::from(picture.key);
            Some(picture)
        }

        /// Takes the pictures already made and those on their way.
        fn drain(&mut self) {
            thread::sleep(SETTLE);
            while self.picture(Duration::ZERO).is_some() {}
        }

        /// True when no picture comes for `QUIET`, once those on their way are in.
        fn none_come(&mut self) -> bool {
            self.drain();
            self.picture(QUIET).is_none()
        }

        /// The clock's tick, with the counters as the app reads them: the link's for what
        /// it took, the video thread's for what it made.
        fn tick(&mut self) {
            self.drain();
            self.pass();
            let counters = Arc::clone(&self.video().counters);
            let totals = Totals {
                video_bytes: self.bytes,
                frames_sent: self.pictures,
                frames_encoded: counters.frames.load(Relaxed),
                encode_us: counters.encode_us.load(Relaxed),
                ..Totals::default()
            };
            self.handle(Event::Tick { totals: Some(totals) });
        }

        /// The session's other actions since the last look.
        fn taken(&mut self) -> Vec<Action> {
            mem::take(&mut self.out)
        }

        /// The messages the session sent on `ctl` since the last look; its other actions go.
        fn ctl(&mut self) -> Vec<HelperMessage> {
            let number = self.number;
            let mut sent = Vec::new();
            for action in self.taken() {
                if let Action::SendCtl { number: to, message } = action {
                    assert_eq!(to, number);
                    sent.push(message);
                }
            }
            sent
        }
    }

    /// The answer to move `n`, with the shapes on the way passed over: what the log's line said just
    /// before it, if anything, the result, and whether everything was made again.
    type Answer = (Option<(Desk, Option<&'static str>)>, Result<(), u32>, bool);

    impl Running {
        fn answer(&self, n: u64) -> Answer {
            let mut line = None;
            loop {
                match self.event() {
                    VideoEvent::Moved { n: moved, result, rebuilt } => {
                        assert_eq!(moved, n);
                        return (line, result, rebuilt);
                    }
                    VideoEvent::Opened { desk, failed, .. } => line = Some((desk, failed)),
                    VideoEvent::Shape(_) => {}
                    other => panic!("{other:?} came before the answer to move {n}"),
                }
            }
        }

        /// Waits until a worker that looks for pictures has taken the one command just sent. It takes
        /// commands between two looks, so a second look from here on comes after that.
        fn taken(&self) {
            let (from, began) = (script::LOOKS.load(Ordering::SeqCst), Instant::now());
            while script::LOOKS.load(Ordering::SeqCst).wrapping_sub(from) < 2 {
                assert!(began.elapsed() < WAIT, "the worker looks for no picture");
                thread::sleep(Duration::from_millis(1));
            }
        }

        /// Waits until the worker has found the capture lost as often as the test asked for.
        fn lost(&self) {
            let began = Instant::now();
            while script::LOSE.load(Ordering::SeqCst) > 0 {
                assert!(began.elapsed() < WAIT, "the worker looks for no picture");
                thread::sleep(Duration::from_millis(1));
            }
        }

        fn moved(&self, n: u64, to: Desk) -> Answer {
            self.send(VideoCommand::Move { n, to });
            self.answer(n)
        }

        /// The next `Opened`, with the shapes on the way passed over.
        fn opened(&self) -> (Desk, Option<&'static str>) {
            loop {
                match self.event() {
                    VideoEvent::Opened { desk, failed, .. } => return (desk, failed),
                    VideoEvent::Shape(_) => {}
                    other => panic!("{other:?} came before the capture's line"),
                }
            }
        }

        fn refuse(&self, refuse: bool) {
            self.refuse.store(refuse, Ordering::Release);
        }

        /// Ready and streaming, with a few pictures out.
        fn streams(&mut self) {
            self.ready();
            self.send(VideoCommand::Begin { profile: Profile::High });
            for _ in 0..3 {
                self.picture(WAIT).expect("a picture");
            }
        }

        /// The pictures already on their way are in; nothing more is waited for.
        fn settle(&mut self) {
            thread::sleep(SETTLE);
            while self.picture(Duration::ZERO).is_some() {}
        }
    }

    /// Each way to another desktop begins a new run, so the page never waits for a key frame: the
    /// first try, and the second with a new encoder.
    #[test]
    fn the_first_picture_after_a_move_is_a_key_frame() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        let mut running = start(false);
        running.streams();
        for (n, to) in [(1, Desk::Prompt), (2, Desk::Normal), (3, Desk::Lock), (4, Desk::Signin)] {
            // Pictures are taken until the first key frame; the ones before it were on their way.
            assert_eq!(running.moved(n, to), (Some((to, None)), Ok(()), false), "{to:?}");
            let mut before = 0;
            while !running.picture(WAIT).expect("a picture after the move").key {
                before += 1;
            }
            assert!(before < 10, "{before} pictures of the desktop before {to:?}");
            assert!(!running.picture(WAIT).expect("a picture").key);
        }
        // Refused, so everything is dropped; the next move makes it again, and says so.
        running.refuse(true);
        assert_eq!(running.moved(5, Desk::Normal), (Some((Desk::Normal, Some("move"))), Err(5), true));
        running.settle();
        running.refuse(false);
        assert_eq!(running.moved(6, Desk::Normal), (Some((Desk::Normal, None)), Ok(()), true));
        assert!(running.picture(WAIT).expect("a picture from the new encoder").key);
        let (events, report) = running.stop();
        // No new `Ready`: the size is the same. Nothing is told of the capture.
        assert!(events.iter().all(|event| matches!(event, VideoEvent::Shape(_))), "{events:?}");
        assert_eq!(report.key_frames, 6);
    }

    /// Reading 6: a capture that can't show the new desktop is the Locked view, and no picture goes out
    /// until a later try works. The session and the real worker, wired as the app wires them.
    #[test]
    fn a_second_refusal_shows_the_locked_view() {
        use crate::input::gate::Reach;
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        let mut wired = Wired::new();
        wired.session.set_reach(Reach::Full);
        let sid = Sid::parse("5e55104000000002").expect("16 lowercase hex digits");
        wired.handle(Event::Start { sid, t: now().unix });
        wired.until("Ready", |event| matches!(event, Event::VideoReady { .. }));
        wired.handle(Event::Offer { number: 1, sdp: "v=0 the link's offer".into() });
        wired.handle(Event::Published { number: 1, outcome: Ok(()) });
        wired.handle(Event::Answer { sid, t: now().unix, sdp: "v=0 the page's answer".into() });
        wired.handle(Event::Connected { number: 1, profile: Profile::High });
        wired.handle(Event::ChannelOpen { number: 1, label: "ctl".into() });
        assert!(wired.picture(WAIT).expect("a first picture").key);
        wired.until("the shape", |event| matches!(event, Event::Shape { .. }));
        wired.ctl();

        // Both tries are refused: Locked, and nothing goes out.
        wired.video().refuse(true);
        wired.handle(Event::Desktop(Desk::Prompt));
        let moved = wired.until("the answer", |event| matches!(event, Event::CaptureMoved { .. }));
        assert_eq!(moved, Event::CaptureMoved { number: 1, n: 1, result: Err(5), rebuilt: true });
        assert_eq!(wired.ctl(), [HelperMessage::State(Showing::Locked)]);
        assert_eq!(wired.session.desk(), Desk::Unreachable);
        assert!(wired.none_come(), "a picture came of a desktop the capture can't show");

        // The session tries again each second. The one that works shows the prompt, from a key frame.
        wired.video().refuse(false);
        thread::sleep(Duration::from_secs(1));
        wired.tick();
        let moved = wired.until("the second answer", |event| matches!(event, Event::CaptureMoved { .. }));
        assert_eq!(moved, Event::CaptureMoved { number: 1, n: 2, result: Ok(()), rebuilt: true });
        assert!(wired.ctl().contains(&HelperMessage::LiveOn(Screen::Prompt)));
        assert!(wired.picture(WAIT).expect("a picture of the prompt").key);
        wired.handle(Event::StopWatching);
        wired.ended();
    }

    /// A move is answered whatever the session waits for. Before `Begin` nothing is captured, so the
    /// thread's place is the answer; while the page is paused the capture is opened, and held.
    #[test]
    fn a_move_works_before_begin_while_paused_and_while_locked() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        // Asked for before the encoder is there: the move is the first thing done, or the second.
        let mut running = start(false);
        running.send(VideoCommand::Move { n: 1, to: Desk::Lock });
        let (mut ready, mut moved) = (false, false);
        while !(ready && moved) {
            match running.event() {
                VideoEvent::Ready { .. } => ready = true,
                VideoEvent::Moved { n: 1, result: Ok(()), rebuilt: false } => moved = true,
                other => panic!("{other:?} came first"),
            }
        }
        assert!(running.picture(QUIET).is_none(), "a picture before Begin");
        running.send(VideoCommand::Begin { profile: Profile::High });
        assert!(running.picture(WAIT).expect("the lock screen").key);
        assert!(matches!(running.opened(), (Desk::Lock, None)));

        running.send(VideoCommand::Pause);
        running.settle();
        assert_eq!(running.moved(2, Desk::Normal), (Some((Desk::Normal, None)), Ok(()), false));
        assert!(running.none_come(), "a picture came while paused");
        running.send(VideoCommand::Resume);
        assert!(running.picture(WAIT).expect("a picture after the resume").key);

        running.send(VideoCommand::Locked(true));
        running.settle();
        assert_eq!(running.moved(3, Desk::Prompt), (None, Ok(()), false));
        assert!(running.none_come(), "a picture came while locked");
        running.send(VideoCommand::Locked(false));
        assert!(running.picture(WAIT).expect("a picture after the unlock").key);

        // Everything was dropped for a move while locked. Once pictures come again that is over: the
        // next move says nothing of it, and has both its tries.
        running.send(VideoCommand::Locked(true));
        running.settle();
        running.refuse(true);
        assert_eq!(running.moved(4, Desk::Normal), (Some((Desk::Normal, Some("move"))), Err(5), true));
        running.refuse(false);
        assert_eq!(running.moved(5, Desk::Normal), (None, Ok(()), true));
        running.send(VideoCommand::Locked(false));
        assert!(running.picture(WAIT).expect("a picture from the new encoder").key);
        running.settle();
        assert_eq!(running.moved(6, Desk::Prompt), (Some((Desk::Prompt, None)), Ok(()), false));
        running.stop();
    }

    /// A phone that opens the view at the lock screen sees the lock screen: the thread goes there
    /// before anything is made, and the first picture is a key frame. A start that can't is told, not
    /// shown as live.
    #[test]
    fn a_view_that_begins_on_the_secure_desktop_shows_it() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        for desk in [Desk::Lock, Desk::Signin, Desk::Prompt] {
            let mut running = on_pattern(1, false, desk, false, BITRATE, Instant::now());
            running.ready();
            assert!(running.picture(QUIET).is_none(), "a picture before Begin");
            running.send(VideoCommand::Begin { profile: Profile::High });
            assert!(running.picture(WAIT).expect("a first picture").key);
            assert_eq!(running.opened(), (desk, None));
            // The session's own order for the same desktop changes nothing but the answer.
            assert_eq!(running.moved(1, desk), (Some((desk, None)), Ok(()), false));
            running.stop();
        }
        // One out of reach: the normal desktop, until the session's next move.
        let mut running = on_pattern(1, false, Desk::Unreachable, false, BITRATE, Instant::now());
        running.streams();
        assert_eq!(running.moved(1, Desk::Lock), (Some((Desk::Lock, None)), Ok(()), false));
        running.stop();
    }

    /// A still screen may give its first picture late. Until it comes the texture shows the desktop
    /// before, so nothing goes out and nothing is told as moved.
    #[test]
    fn an_old_picture_never_counts_as_the_new_desktops() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        let _over = script::Over;
        let mut running = start(false);
        running.streams();
        script::STILL.store(true, Ordering::SeqCst);
        running.send(VideoCommand::Move { n: 1, to: Desk::Lock });
        assert!(running.none_come(), "a picture of the desktop before");
        // In time: the answer, then the pictures.
        script::STILL.store(false, Ordering::SeqCst);
        assert_eq!(running.answer(1), (Some((Desk::Lock, None)), Ok(()), false));
        assert!(running.picture(WAIT).expect("the lock screen").key);

        // Not in time: the session hears why, below its own 2 s, and the encoder stays.
        script::STILL.store(true, Ordering::SeqCst);
        let began = Instant::now();
        assert_eq!(running.moved(2, Desk::Normal), (Some((Desk::Normal, Some("no_picture"))), Err(NO_PICTURE), false));
        assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
        assert!(running.none_come(), "a picture of the desktop before");
        // The capture stays open and is still asked: once its picture is there the next move has it.
        script::STILL.store(false, Ordering::SeqCst);
        assert!(running.picture(WAIT).expect("a late picture").key);
        assert_eq!(running.moved(3, Desk::Normal), (Some((Desk::Normal, None)), Ok(()), false));
        running.stop();
    }

    /// The newest move counts, also while the one before waits for its picture: once the worker has
    /// taken the newer one, the older gets no answer.
    #[test]
    fn a_second_change_takes_the_place_of_the_first() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        let _over = script::Over;
        let mut running = start(false);
        running.streams();
        script::STILL.store(true, Ordering::SeqCst);
        running.send(VideoCommand::Move { n: 1, to: Desk::Prompt });
        assert!(running.none_come(), "a picture before the move's end");
        running.send(VideoCommand::Move { n: 2, to: Desk::Normal });
        // A picture found before the worker has taken move 2 would still answer move 1. The session
        // drops such a late answer (its own test, `a_late_answer_is_dropped`); here there is to be none.
        running.taken();
        script::STILL.store(false, Ordering::SeqCst);
        // `answer` fails at an answer to any other move.
        assert_eq!(running.answer(2), (Some((Desk::Normal, None)), Ok(()), false));
        running.stop();
    }

    /// The capture is lost as the desktop changes, and refused where the thread stands no more. The
    /// move cuts the repair's wait short. A capture that won't open there gets everything made again.
    #[test]
    fn a_move_repairs_a_lost_capture_and_one_that_wont_open() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        let _over = script::Over;
        let mut running = start(false);
        running.streams();
        while running.events.try_recv().is_ok() {}
        script::REFUSE.store(2, Ordering::SeqCst);
        script::LOSE.store(1, Ordering::SeqCst);
        assert!(matches!(running.event(), VideoEvent::Showing(Showing::NoSignal)));
        assert!(matches!(running.event(), VideoEvent::Opened { desk: Desk::Normal, failed: Some("refused"), .. }));
        assert!(matches!(running.event(), VideoEvent::Showing(Showing::Secure)));
        assert_eq!(running.moved(1, Desk::Prompt), (Some((Desk::Prompt, None)), Ok(()), true));
        running.settle();
        // Refused at both tries, then at the only one of the next move: nothing is made a third time.
        script::REFUSE.store(3, Ordering::SeqCst);
        assert_eq!(running.moved(2, Desk::Normal), (Some((Desk::Normal, Some("refused"))), Err(NO_CAPTURE), true));
        assert_eq!(running.moved(3, Desk::Normal), (None, Err(NO_CAPTURE), true));
        assert_eq!(script::REFUSE.load(Ordering::SeqCst), 0);
        assert!(running.none_come(), "a picture after a move that failed");
        assert_eq!(running.moved(4, Desk::Normal), (Some((Desk::Normal, None)), Ok(()), true));
        // Lost in the middle of a move: it is opened again while the move has time. No picture ends the
        // move before both losses came, and neither comes before the worker has taken the move.
        script::STILL.store(true, Ordering::SeqCst);
        running.send(VideoCommand::Move { n: 5, to: Desk::Lock });
        running.taken();
        script::LOSE.store(2, Ordering::SeqCst);
        running.lost();
        script::STILL.store(false, Ordering::SeqCst);
        assert_eq!(running.answer(5), (Some((Desk::Lock, None)), Ok(()), false));
        running.stop();
    }

    /// Reading 3: one screen may have followed another on the secure desktop. The capture that comes
    /// back by itself shows a picture of its own first, and the session hears of it. On the normal
    /// desktop it is stage 1's repair.
    #[test]
    fn a_capture_lost_and_opened_again_on_the_secure_desktop_is_told() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(_) = nvidia_size() else { return };
        let _over = script::Over;
        for (desk, again) in [(Desk::Prompt, true), (Desk::Normal, false)] {
            let mut running = on_pattern(1, false, desk, false, BITRATE, Instant::now());
            running.streams();
            while running.events.try_recv().is_ok() {}
            script::LOSE.store(1, Ordering::SeqCst);
            let mut heard = Vec::new();
            loop {
                match running.event() {
                    VideoEvent::Showing(Showing::Live) => break,
                    VideoEvent::Showing(Showing::NoSignal) => heard.push("no signal"),
                    VideoEvent::Opened { desk: on, failed: None, ms } => {
                        assert_eq!(on, desk);
                        assert!((200..5_000).contains(&ms), "{ms} ms from the loss");
                        heard.push("opened");
                    }
                    VideoEvent::Again => heard.push("again"),
                    VideoEvent::Shape(_) => {}
                    other => panic!("{other:?}"),
                }
            }
            let told: &[&str] = if again { &["no signal", "opened", "again"] } else { &["no signal", "opened"] };
            assert_eq!(heard, told, "{desk:?}");
            running.stop();
        }
    }

    #[test]
    fn the_session_drives_the_worker_on_the_pattern() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(size) = nvidia_size() else { return };
        let mut wired = Wired::new();
        let sid = Sid::parse("5e55104000000001").expect("16 lowercase hex digits");

        // An accepted start starts the video thread, which gets ready while the link makes
        // its offer; the offer goes out once both are in (R4).
        wired.handle(Event::Start { sid, t: now().unix });
        let ready = wired.until("Ready", |event| matches!(event, Event::VideoReady { .. }));
        assert_eq!(ready, Event::VideoReady { number: 1, width: size.0, height: size.1, hdr: false });
        wired.handle(Event::Offer { number: 1, sdp: "v=0 the link's offer".into() });
        wired.handle(Event::Published { number: 1, outcome: Ok(()) });
        wired.handle(Event::Answer { sid, t: now().unix, sdp: "v=0 the page's answer".into() });
        let actions = wired.taken();
        let published = actions.iter().any(|action| matches!(action, Action::Publish { message: Down::Offer { .. }, .. }));
        let applied = actions.iter().any(|action| matches!(action, Action::ApplyAnswer { .. }));
        assert!(published && applied, "{actions:?}");
        // Nothing goes to the link before it is up.
        assert!(wired.picture(QUIET).is_none(), "a picture before the link");

        // Linked: the pictures begin with a key frame. The pattern's pointer shape comes
        // before `ctl` opens, and waits for it (R8).
        wired.handle(Event::Connected { number: 1, profile: Profile::High });
        let linked = Instant::now();
        assert!(wired.picture(WAIT).expect("a first picture").key, "the first picture is a key frame");
        wired.until("the shape", |event| matches!(event, Event::Shape { .. }));
        assert!(wired.ctl().is_empty(), "a message before ctl opened");
        wired.handle(Event::ChannelOpen { number: 1, label: "ctl".into() });
        let sent = wired.ctl();
        assert_eq!(sent.len(), 3, "hello, state and the shape");
        let HelperMessage::Hello { w, h, fps, src, hdr, .. } = &sent[0] else { panic!("hello isn't first") };
        assert_eq!(((*w, *h), *fps, *src, *hdr), (size, FPS, Src::Pattern, false), "hello has the worker's size");
        assert_eq!(sent[1], HelperMessage::State(Showing::Live));
        assert!(matches!(&sent[2], HelperMessage::Shape(shape) if shape.id == 1), "the pattern's shape");

        // A ping is answered at once, on the clock that stamps the pictures (R17).
        wired.drain();
        let picture = wired.picture(WAIT).expect("a picture");
        wired.handle(Event::Phone { number: 1, message: PhoneMessage::Ping { id: 1, t0: 0.0 } });
        let sent = wired.ctl();
        let [HelperMessage::Pong { id: 1, t1 }] = &sent[..] else { panic!("{sent:?} instead of a pong") };
        let taken_ms = picture.stamp as f64 / 90.0;
        assert!(taken_ms <= *t1 && *t1 - taken_ms < 1_000.0, "a picture stamped {taken_ms} ms, a pong at {t1} ms");

        // The first second's stats, from the real counters.
        thread::sleep((linked + Duration::from_millis(1_100)).saturating_duration_since(Instant::now()));
        wired.tick();
        let sent = wired.ctl();
        let [HelperMessage::Stats { mbps, est, enc_ms, fps }] = &sent[..] else { panic!("{sent:?} instead of stats") };
        assert_eq!(*est, START_ESTIMATE);
        assert!(*fps > 0 && *enc_ms > 0.0, "fps {fps}, enc_ms {enc_ms}");
        // Enough is sent for a lower target to be worth giving the encoder (R19).
        let lower = target_bitrate(5_000_000);
        assert!(*mbps * 2_000_000.0 >= f64::from(lower), "only {mbps} Mb/s sent");

        // A lower estimate: the session asks for its target, and the worker says it is in force.
        wired.handle(Event::Estimate { number: 1, bps: 5_000_000 });
        let bitrate = wired.until("the bitrate", |event| matches!(event, Event::Bitrate { .. }));
        assert_eq!(bitrate, Event::Bitrate { number: 1, in_force: lower, refused: false });
        let actions = wired.taken();
        assert!(!actions.iter().any(|action| matches!(action, Action::Log(line) if line.event == "bitrate_refused")));

        // The page asks for a key frame: the limiter has let none through yet, so it comes
        // at once. A picture already on its way may come first.
        wired.drain();
        let keys = wired.keys;
        wired.handle(Event::KeyframeWanted { number: 1 });
        for _ in 0..3 {
            if wired.picture(WAIT).expect("a picture").key {
                break;
            }
        }
        assert_eq!(wired.keys, keys + 1, "the key frame asked for");

        // The PC locks: the page hears it and no picture is made. Unlocked: live again,
        // from a key frame. The lock is Windows' news: the worker says nothing of it.
        wired.handle(Event::Locked(true));
        assert_eq!(wired.ctl(), [HelperMessage::State(Showing::Locked)]);
        assert!(wired.none_come(), "a picture came while locked");
        wired.handle(Event::Locked(false));
        assert_eq!(wired.ctl(), [HelperMessage::State(Showing::Live)]);
        assert!(wired.picture(WAIT).expect("a picture after the unlock").key);

        // The page goes to the background, then comes back. The tray says so.
        wired.handle(Event::Phone { number: 1, message: PhoneMessage::Pause });
        assert_eq!(wired.taken(), [Action::Tray(TrayView { icon: Icon::Paused, status: "Paused".into() })]);
        assert!(wired.none_come(), "a picture came while paused");
        wired.handle(Event::Phone { number: 1, message: PhoneMessage::Resume });
        let watching = TrayView { icon: Icon::Watching, status: "Someone is watching".into() };
        assert_eq!(wired.taken(), [Action::Tray(watching)]);
        assert!(wired.picture(WAIT).expect("a picture after the resume").key);

        // Stop watching: `bye`, the link closes, and the worker ends with its numbers.
        wired.handle(Event::StopWatching);
        let actions = wired.taken();
        let bye = Action::SendCtl { number: 1, message: HelperMessage::Bye(ByeReason::Stopped) };
        assert_eq!(actions[..2], [bye, Action::CloseLink { number: 1 }]);
        let report = wired.ended();
        assert_eq!(wired.heard, ["ready", "shape", "bitrate", "ended"]);
        // Every picture the worker made reached the link, and the counters agree.
        let counters = Arc::clone(&wired.video().counters);
        assert_eq!((report.frames, counters.frames.load(Relaxed)), (wired.pictures, wired.pictures));
        // Four key frames: the first, the one asked for, after the unlock, after the resume.
        assert_eq!((report.key_frames, counters.keys.load(Relaxed), wired.keys), (4, 4, 4));
        assert_eq!(report.bitrates_refused, 0);
    }
}
