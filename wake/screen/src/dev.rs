//! The development build's modes. None of this is compiled into the installed build.
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rigwake_screen::app::{self, AppConfig};
use rigwake_screen::input::target;
use rigwake_screen::video::desktop::Desktop;
use rigwake_screen::video::nvenc::{Encoder, EncoderSettings, Profile};
use rigwake_screen::video::pattern::{Pattern, PatternOptions, bar_layout};
use rigwake_screen::video::source::{FrameSource, Gpu};
use rigwake_screen::video::{self, Ended, VideoCommand, VideoReport};
use str0m::Rtc;
use str0m::media::{Direction, MediaKind};
use windows::Win32::System::Performance::QueryPerformanceCounter;

#[derive(Debug, PartialEq)]
pub enum Mode {
    SelfCheck,
    /// The helper itself, on the fixed pairing, 127.0.0.1, the local stand-in and the test
    /// pattern; `noise` adds the pattern's noise patch.
    Dev { noise: bool },
    Record { file: PathBuf, seconds: u32, profile: Profile },
    CaptureCheck { seconds: u32 },
    /// Proof 4: one line a second for `seconds`, saying whether the window in front runs as admin
    /// and whether Windows shows the normal desktop.
    AdminCheck { seconds: u32 },
    /// The split build's face: the tray, as a program of its own. Only the core starts it.
    Face,
    /// The split build's ask: the window that asks the owner. Only the core starts it.
    Ask,
}

/// The longest admin check: ten minutes. The owner's run is one minute; a run left going ends
/// soon by itself.
const ADMIN_CHECK_MOST: u32 = 600;

/// Reads the development build's arguments.
pub fn parse(args: &[String]) -> Result<Mode, String> {
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let seconds = || -> Result<u32, String> {
        let text = value("--seconds").ok_or("--seconds <n> is missing")?;
        match text.parse::<u32>() {
            Ok(n) if (1..=3600).contains(&n) => Ok(n),
            _ => Err(format!("--seconds must be 1 to 3600, not {text}")),
        }
    };
    match args.first().map(String::as_str) {
        Some("--self-check") => Ok(Mode::SelfCheck),
        // The four go together; only the noise patch may be added.
        Some("--dev") => match &args[1..] {
            [] => Ok(Mode::Dev { noise: false }),
            [noise] if noise == "--noise" => Ok(Mode::Dev { noise: true }),
            _ => Err("--dev takes nothing but --noise".into()),
        },
        Some("--record") => {
            let file = args.get(1).filter(|a| !a.starts_with("--")).ok_or("--record <file> is missing")?;
            let profile = match value("--profile").map(String::as_str) {
                None | Some("high") => Profile::High,
                Some("baseline") => Profile::ConstrainedBaseline,
                Some(other) => return Err(format!("--profile must be high or baseline, not {other}")),
            };
            Ok(Mode::Record { file: PathBuf::from(file), seconds: seconds()?, profile })
        }
        Some("--capture-check") => Ok(Mode::CaptureCheck { seconds: seconds()? }),
        // Only its seconds may follow, written as digits alone.
        Some("--admin-check") => match &args[1..] {
            [flag, text] if flag == "--seconds" => match text.parse::<u32>() {
                Ok(n) if text.bytes().all(|b| b.is_ascii_digit()) && (1..=ADMIN_CHECK_MOST).contains(&n) => {
                    Ok(Mode::AdminCheck { seconds: n })
                }
                _ => Err(format!("--seconds must be 1 to {ADMIN_CHECK_MOST}, not {text}")),
            },
            _ => Err("--admin-check takes --seconds <n> and nothing else".into()),
        },
        // The parts, which only the core starts, each with its one word and nothing after it.
        Some("--face") if args.len() == 1 => Ok(Mode::Face),
        Some("--ask") if args.len() == 1 => Ok(Mode::Ask),
        _ => Err("usage: rigwake-screen --self-check | --dev [--noise] | --record <file> --seconds <n> [--profile high|baseline] | --capture-check --seconds <n> | --admin-check --seconds <n>".into()),
    }
}

/// Runs the mode named by the arguments and returns the process's exit code.
pub fn run(args: Vec<String>) -> i32 {
    let outcome = match parse(&args) {
        Ok(Mode::SelfCheck) => self_check(),
        Ok(Mode::Dev { noise }) => return dev(noise),
        Ok(Mode::Record { file, seconds, profile }) => record(&file, seconds, profile),
        Ok(Mode::CaptureCheck { seconds }) => {
            // Its line goes to standard output also when the run fails, with the error in it.
            let (line, passed) = capture_check(seconds);
            println!("{line}");
            return if passed { 0 } else { 1 };
        }
        Ok(Mode::AdminCheck { seconds }) => return admin_check(seconds),
        Ok(Mode::Face) => return rigwake_screen::face::run(),
        Ok(Mode::Ask) => return rigwake_screen::ask::run(),
        Err(problem) => Err(problem),
    };
    match outcome {
        Ok(line) => {
            println!("{line}");
            0
        }
        Err(problem) => {
            eprintln!("rigwake-screen: {problem}");
            1
        }
    }
}

/// `--dev`: the helper as the installed one runs, but on the fixed development pairing,
/// 127.0.0.1 only, the local stand-in for ntfy and the test pattern. Its log goes to
/// standard output too.
fn dev(noise: bool) -> i32 {
    match AppConfig::development(noise) {
        Ok(config) => app::run(config),
        Err(error) => {
            eprintln!("rigwake-screen: the development folder couldn't be made: {error}");
            1
        }
    }
}

/// Proof 1: the link library and Microsoft's Windows library build, link and run.
/// `str0m` creates its certificate through Windows' own crypto; the fingerprint in the
/// offer shows that it did.
fn self_check() -> Result<String, String> {
    str0m::crypto::from_feature_flags().install_process_default();
    let mut rtc = Rtc::builder().build(Instant::now());
    let mut api = rtc.sdp_api();
    api.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
    let (offer, _pending) = api.apply().ok_or("str0m made no offer")?;
    let sdp = offer.to_sdp_string();
    if !sdp.contains("a=fingerprint:sha-256") {
        return Err("the offer has no certificate fingerprint".into());
    }
    let mut ticks = 0i64;
    // SAFETY: `ticks` is a live `i64` that the call writes once; it asks nothing else.
    unsafe { QueryPerformanceCounter(&mut ticks) }.map_err(|e| format!("QueryPerformanceCounter: {e}"))?;
    if ticks <= 0 {
        return Err("the performance counter gave nothing".into());
    }
    Ok(format!(
        "rigwake-screen {} self-check: str0m offer {} bytes with a fingerprint; Windows call ok",
        env!("CARGO_PKG_VERSION"),
        sdp.len()
    ))
}

/// The frame rate and bitrate of the recording and the capture check.
const PROOF_FPS: u32 = 60;
const PROOF_BITRATE: u32 = 15_000_000;

/// Proof 2: encodes the test pattern (never the desktop) for `seconds` and writes the
/// stream to `file` and the check page's side file to `<file>.json`.
fn record(file: &Path, seconds: u32, profile: Profile) -> Result<String, String> {
    let mut side_file = OsString::from(file.as_os_str());
    side_file.push(".json");
    let outcome = record_to(file, Path::new(&side_file), seconds, profile);
    if outcome.is_err() {
        // A failed run leaves no half recording, and no older one, for a later check to pick up.
        let _ = std::fs::remove_file(file);
        let _ = std::fs::remove_file(&side_file);
    }
    outcome
}

fn record_to(file: &Path, side_file: &Path, seconds: u32, profile: Profile) -> Result<String, String> {
    let gpu = Gpu::for_main_monitor().map_err(|e| e.to_string())?;
    let mut pattern = Pattern::new(&gpu, PatternOptions { noise: false })?;
    let (width, height) = (gpu.width, gpu.height);
    let settings = EncoderSettings { width, height, fps: PROOF_FPS, bitrate: PROOF_BITRATE, profile };
    let mut encoder = Encoder::new(&gpu, pattern.texture(), &settings).map_err(|e| e.to_string())?;

    let writing = |e: std::io::Error| format!("writing {}: {e}", file.display());
    let last = u64::from(seconds) * u64::from(PROOF_FPS) - 1;
    // Each frame goes to the file as it comes, so a long recording isn't held in memory.
    // The megabyte in between keeps disk writes rare: they run on the clock's thread.
    let mut stream = BufWriter::with_capacity(1 << 20, File::create(file).map_err(writing)?);
    let mut stream_error = None;
    let mut frames = String::new();
    let mut first: Option<Instant> = None;
    // Kept to the end of the run: the loop stops when the commands' sender is gone.
    let (_commands, receiver) = mpsc::channel::<VideoCommand>();
    let mut report = VideoReport::default();
    let ended = video::run(
        &mut pattern,
        &mut encoder,
        PROOF_FPS,
        &receiver,
        &mut |frame| {
            let first = *first.get_or_insert(frame.captured);
            let us = frame.captured.duration_since(first).as_micros();
            if !frames.is_empty() {
                frames.push(',');
            }
            let _ = write!(frames, "{{\"us\":{us},\"bytes\":{},\"key\":{}}}", frame.data.len(), frame.key);
            if let Err(error) = stream.write_all(&frame.data) {
                stream_error = Some(error);
                return false;
            }
            frame.index < last
        },
        &mut report,
    );
    drop(encoder);
    if let Some(error) = stream_error {
        return Err(writing(error));
    }
    // The sink ends the recording after its last frame; any other end is a failure.
    if !matches!(ended, Ended::SinkRefused) {
        return Err(ended.to_string());
    }
    stream.flush().map_err(writing)?;
    drop(stream);

    let bars = bar_layout(width, height)
        .iter()
        .map(|bar| {
            format!(
                "{{\"name\":\"{}\",\"x\":{},\"y\":{},\"rgb\":[{},{},{}]}}",
                bar.name, bar.x, bar.y, bar.rgb[0], bar.rgb[1], bar.rgb[2]
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let side = format!(
        "{{\"v\":1,\"width\":{width},\"height\":{height},\"fps\":{PROOF_FPS},\"seconds\":{seconds},\n \"frames\":[{frames}],\n \"bars\":[{bars}]}}\n"
    );
    std::fs::write(side_file, side).map_err(|e| format!("writing {}: {e}", side_file.display()))?;

    let mbps = report.bytes as f64 * 8.0 / f64::from(seconds) / 1_000_000.0;
    let encode_ms_avg =
        if report.frames == 0 { 0.0 } else { report.encode_us_total as f64 / report.frames as f64 / 1000.0 };
    let encode_ms_max = report.encode_us_max as f64 / 1000.0;
    Ok(format!(
        "{{\"mode\":\"record\",\"frames\":{},\"skipped\":{},\"key_frames\":{},\"bytes\":{},\"mbps\":{mbps:.3},\"encode_ms_avg\":{encode_ms_avg:.3},\"encode_ms_max\":{encode_ms_max:.3}}}",
        report.frames, report.skipped, report.key_frames, report.bytes
    ))
}

/// Proof 2's capture check: encodes the desktop for `seconds` and keeps only numbers.
/// Each frame's data is dropped unread; nothing of the screen is written, shown or sent.
/// Returns the one JSON line, and true if the run ended without an error. The loop's
/// report is filled as the frames come, so a run that ends with an error still has the
/// numbers up to its last frame (the tick that failed counts as a tick).
fn capture_check(seconds: u32) -> (String, bool) {
    let mut size = (0, 0);
    let mut report = VideoReport::default();
    let errors: Vec<String> = capture_check_run(seconds, &mut size, &mut report).err().into_iter().collect();
    let passed = errors.is_empty();
    (check_line(size, &report, &errors), passed)
}

fn capture_check_run(seconds: u32, size: &mut (u32, u32), report: &mut VideoReport) -> Result<(), String> {
    let gpu = Gpu::for_main_monitor().map_err(|e| e.to_string())?;
    *size = (gpu.width, gpu.height);
    let mut desktop = Desktop::new(&gpu)?;
    desktop.open(&gpu).map_err(|e| Ended::Source(e).to_string())?;
    let settings = EncoderSettings {
        width: gpu.width,
        height: gpu.height,
        fps: PROOF_FPS,
        bitrate: PROOF_BITRATE,
        profile: Profile::High,
    };
    let mut encoder = Encoder::new(&gpu, desktop.texture(), &settings).map_err(|e| e.to_string())?;

    let last = u64::from(seconds) * u64::from(PROOF_FPS) - 1;
    // Kept to the end of the run: the loop stops when the commands' sender is gone.
    let (_commands, receiver) = mpsc::channel::<VideoCommand>();
    // Only each frame's index is read; its data is dropped with it at the end of the call.
    let ended = video::run(&mut desktop, &mut encoder, PROOF_FPS, &receiver, &mut |frame| frame.index < last, report);
    // The sink ends the check after its last frame; any other end is a failure.
    match ended {
        Ended::SinkRefused => Ok(()),
        other => Err(other.to_string()),
    }
}

/// The capture check's one line. The error texts are written by serde_json, so quotes,
/// backslashes and control characters in them are escaped.
fn check_line((width, height): (u32, u32), report: &VideoReport, errors: &[String]) -> String {
    let r = report;
    let bytes_avg = if r.frames == 0 { 0 } else { r.bytes / r.frames };
    let encode_ms_avg = if r.frames == 0 { 0.0 } else { r.encode_us_total as f64 / r.frames as f64 / 1000.0 };
    let encode_ms_max = r.encode_us_max as f64 / 1000.0;
    let errors = serde_json::to_string(errors)
        .unwrap_or_else(|_| "[\"the error's text couldn't be written\"]".to_string());
    format!(
        "{{\"mode\":\"capture-check\",\"width\":{width},\"height\":{height},\"ticks\":{},\"skipped\":{},\"frames\":{},\"fresh\":{},\"key_frames\":{},\"bytes_per_frame_avg\":{bytes_avg},\"bytes_per_frame_max\":{},\"pointer_shape_seen\":{},\"encode_ms_avg\":{encode_ms_avg:.3},\"encode_ms_max\":{encode_ms_max:.3},\"errors\":{errors}}}",
        r.ticks,
        r.skipped,
        r.frames,
        r.fresh,
        r.key_frames,
        r.largest_frame,
        r.pointer_shapes > 0,
    )
}

/// Proof 4: for `seconds`, one line a second on standard output and nothing else there, such as
/// `front: admin desktop: default`. It only reads (see `input::target`): it opens no network, no
/// capture, no window of its own and no key file. Of what it reads, only the two words are printed.
fn admin_check(seconds: u32) -> i32 {
    let own = target::read_own();
    let start = Instant::now();
    let look = || {
        let (front, desktop) = target::admin_check(&target::read_front().look(), &own);
        target::admin_check_line(front, desktop)
    };
    let wait_until = |after: Duration| thread::sleep((start + after).saturating_duration_since(Instant::now()));
    match admin_check_run(&own, seconds, &mut std::io::stdout().lock(), look, wait_until) {
        Ok(()) => 0,
        Err(problem) => {
            eprintln!("rigwake-screen: {problem}");
            1
        }
    }
}

/// Proof 4's run for the helper as it was started. A helper that can't tell admin windows (see
/// `target::admin_check_blind`) looks at nothing and writes no line, and says why: its lines would
/// look like a failed proof, and the script copies nothing when there are none.
fn admin_check_run(
    own: &target::Own,
    seconds: u32,
    out: &mut impl std::io::Write,
    look: impl FnMut() -> String,
    wait_until: impl FnMut(Duration),
) -> Result<(), String> {
    if let Some(blind) = target::admin_check_blind(own) {
        return Err(blind_text(blind).into());
    }
    admin_check_lines(seconds, out, look, wait_until).map_err(|error| format!("the admin check's line couldn't be written: {error}"))
}

/// Why the admin check wrote no line. It names no window, program or level.
fn blind_text(blind: target::Blind) -> &'static str {
    match blind {
        target::Blind::Elevated => {
            "started as administrator, so the check can't tell admin windows. Run it again from a window opened the normal way, not as administrator. Nothing was checked."
        }
        target::Blind::OwnLevelUnread => "the helper couldn't read its own level, so the check can't tell any window's. Nothing was checked.",
    }
}

/// Proof 4's loop: `seconds` lines, the first at once and each next one a second after the one
/// before, each written whole and flushed before the wait. `wait_until` waits until that long after
/// the start, so the seconds don't drift. It ends after the last second, or at the first line that
/// can't be written.
fn admin_check_lines(
    seconds: u32,
    out: &mut impl std::io::Write,
    mut look: impl FnMut() -> String,
    mut wait_until: impl FnMut(Duration),
) -> std::io::Result<()> {
    for second in 1..=seconds {
        writeln!(out, "{}", look())?;
        out.flush()?;
        wait_until(Duration::from_secs(u64::from(second)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_modes_are_read() {
        assert_eq!(parse(&args("--self-check")), Ok(Mode::SelfCheck));
        assert_eq!(
            parse(&args("--record out.h264 --seconds 3")),
            Ok(Mode::Record { file: PathBuf::from("out.h264"), seconds: 3, profile: Profile::High })
        );
        assert_eq!(
            parse(&args("--record out.h264 --seconds 3 --profile baseline")),
            Ok(Mode::Record { file: PathBuf::from("out.h264"), seconds: 3, profile: Profile::ConstrainedBaseline })
        );
        assert_eq!(parse(&args("--capture-check --seconds 5")), Ok(Mode::CaptureCheck { seconds: 5 }));
    }

    #[test]
    fn bad_arguments_are_refused() {
        for text in ["", "--real", "--record", "--record --seconds 3", "--record a.h264", "--record a.h264 --seconds 0",
                     "--record a.h264 --seconds 3 --profile main", "--capture-check", "--capture-check --seconds x"] {
            assert!(parse(&args(text)).is_err(), "{text}");
        }
    }

    #[test]
    fn dev_parses_dash_dash_dev() {
        assert_eq!(parse(&args("--dev")), Ok(Mode::Dev { noise: false }));
        assert_eq!(parse(&args("--dev --noise")), Ok(Mode::Dev { noise: true }));
        // The four go together: nothing else may follow, and --noise alone is no mode.
        for text in ["--noise", "--dev --noise --noise", "--dev noise", "--dev --seconds 3", "--dev --real", "--noise --dev"] {
            assert!(parse(&args(text)).is_err(), "{text}");
        }
    }

    /// The face and the ask, which only the core starts: each its one word, with nothing after it.
    #[test]
    fn dev_parses_face_and_ask_with_nothing_after_them() {
        assert_eq!(parse(&args("--face")), Ok(Mode::Face));
        assert_eq!(parse(&args("--ask")), Ok(Mode::Ask));
        for text in ["--face --noise", "--face x", "--face --face", "--face --ask", "--ask --dev", "--ask --seconds 3",
                     "--noise --face", "--dev --face", "--dev --ask", "face", "ask"] {
            assert!(parse(&args(text)).is_err(), "{text}");
        }
        // The usage names only what anyone types: the core starts the two.
        let usage = parse(&args("")).unwrap_err();
        assert!(!usage.contains("--face") && !usage.contains("--ask"), "{usage}");
    }

    #[test]
    fn the_admin_check_is_read_with_its_seconds() {
        assert_eq!(parse(&args("--admin-check --seconds 60")), Ok(Mode::AdminCheck { seconds: 60 }));
        assert_eq!(parse(&args("--admin-check --seconds 1")), Ok(Mode::AdminCheck { seconds: 1 }));
        assert_eq!(parse(&args("--admin-check --seconds 600")), Ok(Mode::AdminCheck { seconds: 600 }));
        assert!(parse(&args("")).unwrap_err().contains("--admin-check --seconds <n>"), "the usage names it");
    }

    #[test]
    fn the_admin_check_refuses_missing_or_bad_seconds_and_anything_more() {
        for text in [
            "--admin-check",
            "--admin-check --seconds",
            "--admin-check 60",
            "--admin-check --second 60",
            "--admin-check --seconds 0",
            "--admin-check --seconds 601",
            "--admin-check --seconds 3600",
            "--admin-check --seconds 4294967296",
            "--admin-check --seconds -1",
            "--admin-check --seconds +60",
            "--admin-check --seconds 1.5",
            "--admin-check --seconds x",
            "--admin-check --seconds 60s",
            "--admin-check --seconds 60 --noise",
            "--admin-check --seconds 60 --seconds 60",
            "--admin-check --noise --seconds 60",
            "--admin-check --dev",
            "--seconds 60 --admin-check",
        ] {
            assert!(parse(&args(text)).is_err(), "{text}");
        }
        // Each bad number says the bound.
        assert_eq!(parse(&args("--admin-check --seconds 601")), Err("--seconds must be 1 to 600, not 601".into()));
        assert_eq!(parse(&args("--admin-check --seconds 0")), Err("--seconds must be 1 to 600, not 0".into()));
    }

    /// A stand-in for standard output: what was written, with each flush noted among the loop's steps.
    struct Out<'a> {
        text: Vec<u8>,
        steps: &'a RefCell<Vec<String>>,
        gone: bool,
    }

    impl std::io::Write for Out<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.gone {
                return Err(std::io::Error::other("standard output is gone"));
            }
            self.text.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.steps.borrow_mut().push(format!("flush {}", self.text.len()));
            Ok(())
        }
    }

    #[test]
    fn the_admin_check_writes_one_whole_line_a_second_and_nothing_else() {
        let steps = RefCell::new(Vec::new());
        let mut out = Out { text: Vec::new(), steps: &steps, gone: false };
        let line = "front: admin desktop: other";
        let look = || {
            steps.borrow_mut().push("look".to_string());
            line.to_string()
        };
        let wait_until = |after: Duration| steps.borrow_mut().push(format!("wait {}", after.as_secs()));
        assert!(admin_check_lines(3, &mut out, look, wait_until).is_ok());
        // Exactly the three lines, and nothing else.
        assert_eq!(String::from_utf8(out.text).unwrap(), format!("{line}\n").repeat(3));
        // Each line is looked at, written whole and flushed before its second's wait, and the last
        // second is waited out before it ends.
        let size = line.len() + 1;
        let expected =
            ["look".to_string(), format!("flush {size}"), "wait 1".to_string(), "look".to_string(), format!("flush {}", 2 * size),
             "wait 2".to_string(), "look".to_string(), format!("flush {}", 3 * size), "wait 3".to_string()];
        assert_eq!(*steps.borrow(), expected);
    }

    #[test]
    fn a_helper_that_cant_tell_admin_windows_looks_at_nothing_and_writes_no_line() {
        let own = |level| target::Own { process: 4242, level, parts: Vec::new(), shows: true };
        let cases = [
            (own(Some(target::ADMIN_LEVEL)), "started as administrator"),
            (own(Some(0x4000)), "started as administrator"),
            (own(None), "couldn't read its own level"),
        ];
        for (own, why) in cases {
            let steps = RefCell::new(Vec::new());
            let mut out = Out { text: Vec::new(), steps: &steps, gone: false };
            let look = || {
                steps.borrow_mut().push("look".to_string());
                "front: normal desktop: default".to_string()
            };
            let wait_until = |_: Duration| steps.borrow_mut().push("wait".to_string());
            let problem = admin_check_run(&own, 60, &mut out, look, wait_until).unwrap_err();
            assert!(problem.contains(why) && problem.ends_with("Nothing was checked.") && !problem.contains('\n'), "{problem}");
            assert!(out.text.is_empty(), "{why}: a line was written");
            assert!(steps.borrow().is_empty(), "{why}: it looked or waited");
        }
        // At the normal level it runs.
        let steps = RefCell::new(Vec::new());
        let mut out = Out { text: Vec::new(), steps: &steps, gone: false };
        let normal = own(Some(0x2000));
        assert!(admin_check_run(&normal, 2, &mut out, || "front: admin desktop: default".to_string(), |_| ()).is_ok());
        assert_eq!(String::from_utf8(out.text).unwrap(), "front: admin desktop: default\n".repeat(2));
    }

    #[test]
    fn the_admin_check_stops_when_its_output_is_gone() {
        let steps = RefCell::new(Vec::new());
        let mut out = Out { text: Vec::new(), steps: &steps, gone: true };
        let look = || {
            steps.borrow_mut().push("look".to_string());
            "front: normal desktop: default".to_string()
        };
        let wait_until = |_: Duration| steps.borrow_mut().push("wait".to_string());
        assert!(admin_check_lines(5, &mut out, look, wait_until).is_err());
        assert_eq!(*steps.borrow(), ["look"]);
    }
}
