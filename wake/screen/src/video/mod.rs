//! The picture: a frame source, the encoder, and the 60 Hz clock that drives them; and
//! the video thread of a session, which runs them (worker.rs).
pub mod desktop;
pub mod nvenc;
pub mod nvenc_layout;
pub mod nvenc_sys;
pub mod pacing;
#[cfg(feature = "dev")]
pub mod pattern;
pub mod source;
pub mod worker;

use std::fmt;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer, TIMER_ALL_ACCESS,
    WaitForSingleObject,
};
use windows::core::PCWSTR;

use crate::desk::Desk;
use crate::video::nvenc::{Encoder, EncoderError, Profile};
use crate::video::pacing::{Pacer, Poll, picture_of, ticks_a_picture};
use crate::video::source::{FrameSource, PointerUpdate, SourceError};

/// What the video thread is told. The loop takes `ForceKey` and `SetBitrate` itself; it
/// ends on any other, and whoever runs it acts on that one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCommand {
    /// Start sending pictures, made in this H.264 profile: the one Chrome picked.
    Begin { profile: Profile },
    /// The next picture is a key frame.
    ForceKey,
    /// The encoder's new bitrate, in bits per second. No key frame comes with it.
    SetBitrate(u32),
    /// Stage 3, step 2, Part H (reading 16): `fps` pictures a second at `bitrate`, an away mode's
    /// rate. The loop ends on it; the worker gives it the encoder and runs the loop again.
    Rate { fps: u32, bitrate: u32 },
    /// The page went to the background: no pictures until `Resume`. The capture stays open.
    Pause,
    /// The page is back: pictures again, starting with a key frame.
    Resume,
    /// The PC was locked (true) or unlocked (false). While locked the capture is closed and
    /// no picture is made; after the unlock they start again with a key frame.
    Locked(bool),
    /// The desktop that takes input changed: the capture goes to `to`, and the answer is
    /// `VideoEvent::Moved` with the same `n`. A newer one takes the place of one under way as the
    /// worker takes it. An answer to the older one may still come before that, and the session drops
    /// it.
    Move { n: u64, to: Desk },
    /// The end of the video thread.
    Stop,
}

pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub key: bool,
    /// The picture's number, counted from 0 in each run. At 60 pictures a second it is the tick's;
    /// at 30, every second tick makes one.
    pub index: u64,
    /// When the frame was taken: the moment its tick began, just before the source was asked.
    pub captured: Instant,
    pub fresh: bool,
    /// What the source said of the pointer on this tick.
    pub pointer: PointerUpdate,
    pub encode_time: Duration,
    /// The encoder's bitrate in force, after this tick's commands, in bits per second.
    pub bitrate: u32,
    /// Bitrate changes the encoder refused so far, as the report counts them.
    pub bitrates_refused: u64,
}

/// Why `run` returned. Its report has the numbers up to here, whichever way it ended.
#[derive(Debug)]
pub enum Ended {
    /// A `Stop` command came.
    Stop,
    /// The commands' sender is gone.
    SenderGone,
    /// The sink returned false.
    SinkRefused,
    /// A command the loop doesn't take itself: `Begin`, `Rate`, `Pause`, `Resume`, `Locked` or `Move`.
    /// Whoever runs the loop acts on it, then runs it again if it should.
    Hold(VideoCommand),
    /// The source gave no frame. Its kind says what repairs it.
    Source(SourceError),
    /// The encoder failed, or doesn't fit the source or the frame rate.
    Encoder(EncoderError),
    /// The clock's timer failed, with the call's name and Windows' words.
    Timer(String),
}

impl fmt::Display for Ended {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ended::Stop => write!(f, "the loop was told to stop"),
            Ended::SenderGone => write!(f, "the loop's commands' sender is gone"),
            Ended::SinkRefused => write!(f, "the sink took no more frames"),
            Ended::Hold(command) => write!(f, "the loop was held by {command:?}"),
            Ended::Source(SourceError::Lost) => write!(f, "the source was lost"),
            Ended::Source(SourceError::DeviceLost) => write!(f, "the graphics device was lost"),
            Ended::Source(SourceError::Resized) => write!(f, "the desktop no longer fits the texture"),
            Ended::Source(SourceError::Refused) => write!(f, "Windows refused capture"),
            Ended::Source(SourceError::Other(text)) => write!(f, "the source failed: {text}"),
            Ended::Encoder(error) => write!(f, "{error}"),
            Ended::Timer(text) => write!(f, "the timer failed: {text}"),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct VideoReport {
    pub ticks: u64,
    pub skipped: u64,
    pub frames: u64,
    pub fresh: u64,
    pub key_frames: u64,
    pub bytes: u64,
    pub largest_frame: u64,
    pub pointer_shapes: u64,
    pub encode_us_total: u64,
    pub encode_us_max: u64,
    /// Bitrate changes the encoder refused. The stream went on at the bitrate it had.
    pub bitrates_refused: u64,
}

/// A high-resolution waitable timer, made once per run. Dropping it closes it.
struct Timer(HANDLE);

impl Timer {
    /// The timer, or the failed call's name and Windows' words.
    fn new() -> Result<Timer, String> {
        // SAFETY: no security attributes and no name; the call only returns a new handle.
        let handle = unsafe {
            CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
        }
        .map_err(|e| format!("CreateWaitableTimerExW: {e}"))?;
        Ok(Timer(handle))
    }

    /// Waits about `ns` nanoseconds, at most one second.
    fn wait(&self, ns: u64) -> Result<(), String> {
        // A relative due time is negative, in units of 100 ns.
        let due = -((ns / 100).clamp(1, i64::MAX as u64) as i64);
        // SAFETY: the timer is open; `due` lives through the call; no completion routine.
        unsafe { SetWaitableTimer(self.0, &due, 0, None, None, false) }.map_err(|e| format!("SetWaitableTimer: {e}"))?;
        // SAFETY: the timer is open; the call only waits on it.
        let waited = unsafe { WaitForSingleObject(self.0, 1000) };
        if waited == WAIT_OBJECT_0 || waited == WAIT_TIMEOUT {
            Ok(())
        } else {
            Err(format!("WaitForSingleObject returned {}", waited.0))
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        // SAFETY: the handle was made by `Timer::new` and is closed only here, once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Runs the clock, the source and the encoder on the calling thread until `sink`
/// returns false, a command it doesn't take itself arrives, the commands' sender is
/// gone, or something fails. The first frame is a key frame; so is the first of every
/// run, which is why a pause, an unlock or a repaired capture runs it again.
///
/// The numbers are added to `report` as the frames come, so they survive every end,
/// an error too; one report can go through several runs.
///
/// `encoder` must have been made on `source`'s texture and for `fps`. Whoever calls
/// this keeps the commands' sender for as long as the loop should run: with nobody
/// left to send `Stop`, the loop ends rather than run on unseen.
///
/// The clock runs at `fps`. An encoder given fewer pictures a second (Part H, Saver's 30) gets a
/// picture on every second tick only, numbered from 0; the ticks between make nothing.
pub fn run(
    source: &mut dyn FrameSource,
    encoder: &mut Encoder,
    fps: u32,
    commands: &Receiver<VideoCommand>,
    sink: &mut dyn FnMut(EncodedFrame) -> bool,
    report: &mut VideoReport,
) -> Ended {
    // An encoder on another texture would encode a stale picture without any error.
    if !encoder.reads(source.texture()) {
        return Ended::Encoder(EncoderError::Failed("its input isn't the source's texture".to_string()));
    }
    // Made for the clock's rate, or for the pictures' if it took them; the clock a whole multiple.
    let pictures = encoder.pictures();
    if pictures == 0 || fps % pictures != 0 || (encoder.fps() != fps && encoder.fps() != pictures) {
        return Ended::Encoder(EncoderError::Failed("it was made for another frame rate".to_string()));
    }
    let every = ticks_a_picture(fps, pictures);
    let timer = match Timer::new() {
        Ok(timer) => timer,
        Err(text) => return Ended::Timer(text),
    };
    let mut pacer = Pacer::new(fps);
    let mut force_key = true;
    let mut last_size = 0;
    // The time base starts here, when the first frame can be made: a later first poll
    // would count the ticks before it as skipped.
    let start = Instant::now();
    loop {
        // Every waiting command.
        loop {
            match commands.try_recv() {
                Ok(VideoCommand::ForceKey) => force_key = true,
                Ok(VideoCommand::SetBitrate(bitrate)) => {
                    // A refused bitrate isn't the end: the encoder goes on with the one it had.
                    if encoder.set_bitrate(bitrate).is_err() {
                        report.bitrates_refused += 1;
                    }
                }
                Ok(VideoCommand::Stop) => return Ended::Stop,
                Ok(other) => return Ended::Hold(other),
                Err(TryRecvError::Disconnected) => return Ended::SenderGone,
                Err(TryRecvError::Empty) => break,
            }
        }

        let now = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        match pacer.poll(now) {
            Poll::Wait(ns) => {
                if let Err(text) = timer.wait(ns) {
                    return Ended::Timer(text);
                }
            }
            Poll::Tick { index: tick, skipped } => {
                report.skipped += skipped;
                // A tick between two pictures makes nothing, and counts as no tick.
                let Some(index) = picture_of(tick, every) else {
                    continue;
                };
                report.ticks += 1;
                let captured = Instant::now();
                let got = match source.frame(index) {
                    Ok(got) => got,
                    Err(error) => return Ended::Source(error),
                };
                let began = Instant::now();
                let mut data = Vec::with_capacity(last_size);
                let info = match encoder.encode(force_key, &mut data) {
                    Ok(info) => info,
                    Err(error) => return Ended::Encoder(error),
                };
                let encode_time = began.elapsed();
                force_key = false;
                last_size = data.len();

                let size = data.len() as u64;
                let encode_us = u64::try_from(encode_time.as_micros()).unwrap_or(u64::MAX);
                report.frames += 1;
                report.fresh += u64::from(got.fresh);
                report.key_frames += u64::from(info.key);
                report.bytes += size;
                report.largest_frame = report.largest_frame.max(size);
                report.pointer_shapes += u64::from(got.pointer.shape.is_some());
                report.encode_us_total += encode_us;
                report.encode_us_max = report.encode_us_max.max(encode_us);

                let frame = EncodedFrame {
                    data,
                    key: info.key,
                    index,
                    captured,
                    fresh: got.fresh,
                    pointer: got.pointer,
                    encode_time,
                    bitrate: encoder.bitrate(),
                    bitrates_refused: report.bitrates_refused,
                };
                if !sink(frame) {
                    return Ended::SinkRefused;
                }
            }
        }
    }
}

#[cfg(all(test, feature = "dev"))]
mod tests {
    use std::sync::mpsc;

    use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

    use super::*;
    use crate::video::nvenc::{EncoderSettings, ONE_SESSION, Profile};
    use crate::video::pattern::{Pattern, PatternOptions};
    use crate::video::source::{Captured, Gpu};

    const FPS: u32 = 60;

    /// The pattern, failing with `error` from its `fails_at`th frame on: how a run meets
    /// a source's error.
    struct Failing<'a> {
        pattern: &'a mut Pattern,
        frames: u64,
        fails_at: u64,
        error: SourceError,
    }

    impl FrameSource for Failing<'_> {
        fn texture(&self) -> &ID3D11Texture2D {
            self.pattern.texture()
        }

        fn frame(&mut self, index: u64) -> Result<Captured, SourceError> {
            if self.frames == self.fails_at {
                return Err(self.error.clone());
            }
            self.frames += 1;
            self.pattern.frame(index)
        }
    }

    /// The ways a run can end, for `run_three`.
    #[derive(Debug, Clone, Copy)]
    enum End {
        Stop,
        Sink,
        Pause,
        Sender,
        Source,
    }

    /// Runs until the third picture, then ends the run the way `end` says.
    fn run_three(pattern: &mut Pattern, encoder: &mut Encoder, end: End, report: &mut VideoReport) -> Ended {
        let (sender, receiver) = mpsc::channel();
        let mut sender = Some(sender);
        if let End::Source = end {
            let mut failing = Failing { pattern, frames: 0, fails_at: 3, error: SourceError::Lost };
            return run(&mut failing, encoder, FPS, &receiver, &mut |_| true, report);
        }
        let mut seen = 0;
        run(
            pattern,
            encoder,
            FPS,
            &receiver,
            &mut |_| {
                seen += 1;
                if seen < 3 {
                    return true;
                }
                // The loop reads the commands before its next tick.
                match end {
                    End::Stop | End::Pause => {
                        let command = if let End::Stop = end { VideoCommand::Stop } else { VideoCommand::Pause };
                        if let Some(sender) = &sender {
                            let _ = sender.send(command);
                        }
                        true
                    }
                    End::Sender => {
                        sender = None;
                        true
                    }
                    End::Sink | End::Source => false,
                }
            },
            report,
        )
    }

    /// The graphics device, or None where there is no NVIDIA card.
    fn nvidia_gpu() -> Option<Gpu> {
        let gpu = Gpu::for_main_monitor().expect("a graphics device");
        if !gpu.nvidia {
            eprintln!("skipped: the main monitor isn't on an NVIDIA card");
            return None;
        }
        Some(gpu)
    }

    fn pattern(gpu: &Gpu) -> Pattern {
        Pattern::new(gpu, PatternOptions { noise: false }).expect("the pattern")
    }

    fn settings(gpu: &Gpu) -> EncoderSettings {
        EncoderSettings { width: gpu.width, height: gpu.height, fps: FPS, bitrate: 15_000_000, profile: Profile::High }
    }

    #[test]
    fn the_loop_ends_when_the_commands_sender_is_gone() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(gpu) = nvidia_gpu() else { return };
        let mut pattern = pattern(&gpu);
        let mut encoder = Encoder::new(&gpu, pattern.texture(), &settings(&gpu)).expect("the encoder");
        let (sender, receiver) = mpsc::channel::<VideoCommand>();
        drop(sender);
        // The sink never ends the loop, so only the missing sender can.
        let mut report = VideoReport::default();
        let ended = run(&mut pattern, &mut encoder, FPS, &receiver, &mut |_| true, &mut report);
        assert!(matches!(ended, Ended::SenderGone), "{ended:?}");
        assert_eq!(report.frames, 0);
    }

    #[test]
    fn a_refused_bitrate_is_counted_and_the_loop_goes_on() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(gpu) = nvidia_gpu() else { return };
        let mut pattern = pattern(&gpu);
        let mut encoder = Encoder::new(&gpu, pattern.texture(), &settings(&gpu)).expect("the encoder");
        let (sender, receiver) = mpsc::channel();
        // The encoder refuses a bitrate of zero.
        sender.send(VideoCommand::SetBitrate(0)).expect("a waiting loop");
        // Each frame: key, the bitrate in force, the refusals so far.
        let mut seen = Vec::new();
        let mut report = VideoReport::default();
        let ended = run(
            &mut pattern,
            &mut encoder,
            FPS,
            &receiver,
            &mut |frame| {
                seen.push((frame.key, frame.bitrate, frame.bitrates_refused));
                if seen.len() == 2 {
                    // Taken before the next tick: the third frame says it.
                    let _ = sender.send(VideoCommand::SetBitrate(8_000_000));
                }
                seen.len() < 4
            },
            &mut report,
        );
        assert!(matches!(ended, Ended::SinkRefused), "{ended:?}");
        assert_eq!(report.bitrates_refused, 1);
        assert_eq!(
            seen,
            [(true, 15_000_000, 1), (false, 15_000_000, 1), (false, 8_000_000, 1), (false, 8_000_000, 1)],
            "the first frame is a key frame; the refused bitrate leaves the one in force"
        );
    }

    #[test]
    fn an_encoder_on_another_texture_is_refused() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(gpu) = nvidia_gpu() else { return };
        let mut pattern = pattern(&gpu);
        let other = gpu.new_frame_texture().expect("a texture");
        let mut encoder = Encoder::new(&gpu, &other, &settings(&gpu)).expect("the encoder");
        let (_sender, receiver) = mpsc::channel::<VideoCommand>();
        let mut report = VideoReport::default();
        let ended = run(&mut pattern, &mut encoder, FPS, &receiver, &mut |_| false, &mut report);
        assert!(matches!(ended, Ended::Encoder(EncoderError::Failed(_))), "{ended:?}");
        assert_eq!(report.ticks, 0);
    }

    #[test]
    fn the_report_survives_every_end() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(gpu) = nvidia_gpu() else { return };
        let mut pattern = pattern(&gpu);
        let mut encoder = Encoder::new(&gpu, pattern.texture(), &settings(&gpu)).expect("the encoder");
        // One report through every way a run ends, three pictures a run: each run adds
        // its numbers, whatever ended it, also an error.
        let mut report = VideoReport::default();
        let ends = [End::Stop, End::Sink, End::Pause, End::Sender, End::Source];
        for (done, end) in ends.into_iter().enumerate() {
            let ended = run_three(&mut pattern, &mut encoder, end, &mut report);
            let fits = match end {
                End::Stop => matches!(ended, Ended::Stop),
                End::Sink => matches!(ended, Ended::SinkRefused),
                End::Pause => matches!(ended, Ended::Hold(VideoCommand::Pause)),
                End::Sender => matches!(ended, Ended::SenderGone),
                End::Source => matches!(ended, Ended::Source(SourceError::Lost)),
            };
            assert!(fits, "{end:?} ended as {ended:?}");
            let runs = done as u64 + 1;
            assert_eq!(report.frames, runs * 3, "after {end:?}");
            assert_eq!(report.key_frames, runs, "each run starts with a key frame");
        }
        // The tick that met the error counts as a tick, not as a frame.
        assert_eq!(report.ticks, report.frames + 1);
        assert!(report.bytes > 0 && report.encode_us_total > 0);
        // The pattern gives its pointer's shape once, with its very first frame.
        assert_eq!(report.pointer_shapes, 1);
    }

    /// Stage 3, build step 2, Part H (reading 16): at 30 pictures a second the loop takes every
    /// second tick of its 60 Hz clock, the pictures numbered from 0. A new rate ends the run, for
    /// whoever runs it to give the encoder.
    #[test]
    fn a_rate_of_30_takes_every_second_tick() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(gpu) = nvidia_gpu() else { return };
        let mut pattern = pattern(&gpu);
        let mut encoder = Encoder::new(&gpu, pattern.texture(), &settings(&gpu)).expect("the encoder");
        encoder.set_rate(30, 4_000_000).expect("a rate of 30");
        let (sender, receiver) = mpsc::channel();
        let mut numbers = Vec::new();
        let mut report = VideoReport::default();
        let began = Instant::now();
        let ended = run(
            &mut pattern,
            &mut encoder,
            FPS,
            &receiver,
            &mut |frame| {
                numbers.push(frame.index);
                numbers.len() < 31
            },
            &mut report,
        );
        let took = began.elapsed();
        assert!(matches!(ended, Ended::SinkRefused), "{ended:?}");
        // 31 pictures, 30 gaps of a thirtieth of a second at least: at 60 it would be half that.
        assert!(took >= Duration::from_millis(950), "{took:?}");
        assert_eq!(numbers.first(), Some(&0));
        assert!(numbers.windows(2).all(|pair| pair[0] < pair[1]), "{numbers:?}");
        assert_eq!(report.frames, 31);
        // A new rate is no command the loop takes itself.
        sender.send(VideoCommand::Rate { fps: 60, bitrate: 6_000_000 }).expect("a waiting loop");
        let ended = run(&mut pattern, &mut encoder, FPS, &receiver, &mut |_| true, &mut report);
        assert!(matches!(ended, Ended::Hold(VideoCommand::Rate { fps: 60, bitrate: 6_000_000 })), "{ended:?}");
        assert_eq!(report.frames, 31);
    }
}
