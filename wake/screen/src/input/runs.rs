//! The shared vectors' `inp.runs`, played into the gate with the recorder. Unit tests only.
//! Design: "Shared test vectors" in docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//! A run is a whole script: a grant's start, then steps at times in ms, each a packet in hex, a
//! tick, what the checks find, a suspension or an end. Each step names what the gate must give:
//! the sink's calls, in order, and the answer in hex, or none. The page made the packets with its
//! own `buildInp`; wake/tools/screen-vectors.mjs wrote the outputs from the design's rules, and
//! checks them as far as bytes go. The gate must give exactly them. A run with a `stop` is played
//! twice: once with the mark never raised, to find the read after its `afterCalls`-th call, then
//! with the mark raised from that read on.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use serde_json::Value;

use super::gate::{Can, Discard, Ending, Gate, Outcome, Trigger};
use super::sink::{Call, Recorded, Recorder, StopScript};
use super::target::{readable, Found};
use super::wire::{write_answer, Button};

type Reader = Box<dyn FnMut() -> u64>;
type Clock = Box<dyn FnMut() -> Duration>;

/// The shared vectors, which the page's tests and wake/tools/screen-vectors.mjs read too.
fn vectors() -> Value {
    serde_json::from_str(include_str!("../../../screen-vectors.json")).unwrap()
}

/// Bytes from hex digits. Test data only.
fn bytes(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
}

/// Lower-case hex of bytes.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A whole-number field, in the type the gate takes.
fn field<T: TryFrom<i64>>(value: &Value, name: &str) -> T {
    let number = value[name].as_i64().unwrap_or_else(|| panic!("no {name} in {value}"));
    T::try_from(number).unwrap_or_else(|_| panic!("{name} {number} doesn't fit"))
}

fn flag(value: &Value, name: &str) -> bool {
    value[name].as_bool().unwrap_or_else(|| panic!("no {name} in {value}"))
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_else(|| panic!("no {name} in {value}"))
}

fn codes(value: &Value) -> Vec<u8> {
    value.as_array().unwrap().iter().map(|code| u8::try_from(code.as_u64().unwrap()).unwrap()).collect()
}

/// What the checks find, by the runs' names.
fn found_named(name: &str) -> Found {
    match name {
        "normal" => Found::Normal,
        "admin" => Found::Admin,
        "unknown" => Found::Unknown,
        "own" => Found::Own,
        "desktop" => Found::OtherDesktop,
        "nowindow" => Found::NoWindow,
        other => panic!("no check result {other}"),
    }
}

fn trigger_named(name: &str) -> Trigger {
    Trigger::ALL.into_iter().find(|trigger| trigger.name() == name).unwrap_or_else(|| panic!("no trigger {name}"))
}

/// A sink call from the runs.
fn call_of(call: &Value) -> Call {
    match text(call, "call") {
        "move" => Call::Move { nx: field(call, "nx"), ny: field(call, "ny") },
        "button" => Call::Button {
            button: Button::from_number(field(call, "button")).unwrap(),
            down: flag(call, "down"),
            nx: field(call, "nx"),
            ny: field(call, "ny"),
        },
        "wheel" => Call::Wheel { dx: field(call, "dx"), dy: field(call, "dy"), nx: field(call, "nx"), ny: field(call, "ny") },
        "key" => Call::Key { code: field(call, "code"), down: flag(call, "down") },
        "taps" => Call::Taps { code: field(call, "code"), count: field(call, "count") },
        "char" => Call::Char { unit: field(call, "unit"), shift_held: flag(call, "shift") },
        "text" => Call::Text(text(call, "text").encode_utf16().collect()),
        "release" => Call::Release { buttons: field(call, "buttons"), keys: codes(&call["keys"]) },
        other => panic!("no sink call {other}"),
    }
}

/// What one step gave, or must give.
#[derive(Debug, PartialEq, Eq)]
struct Gave {
    /// What became of a packet or a tick. None for the other steps.
    gives: Option<String>,
    calls: Vec<Call>,
    /// The answer's hex, when there was one.
    answer: Option<String>,
}

/// What each step of a run must give.
fn wanted(run: &Value) -> Vec<Gave> {
    let steps = run["steps"].as_array().unwrap();
    steps
        .iter()
        .map(|step| Gave {
            gives: step["gives"].as_str().map(str::to_string),
            calls: step["calls"].as_array().unwrap().iter().map(call_of).collect(),
            answer: step["answer"].as_str().map(str::to_string),
        })
        .collect()
}

/// The name of what became of a packet, as the runs give it, and its answer.
fn outcome_named(outcome: Outcome) -> (&'static str, Option<Vec<u8>>) {
    match outcome {
        Outcome::Discarded(Discard::Flood) => ("flood", None),
        Outcome::Discarded(Discard::Bad(_)) => ("bad", None),
        Outcome::Discarded(Discard::Stale) => ("stale", None),
        Outcome::Discarded(Discard::Off) => ("off", None),
        Outcome::Answered(answer) => ("answer", Some(write_answer(&answer))),
        Outcome::Ends(Ending::Protocol, answer) => ("protocol", answer.map(|answer| write_answer(&answer))),
        Outcome::Ends(Ending::Stopped, answer) => ("stopped", answer.map(|answer| write_answer(&answer))),
    }
}

/// Plays a run into a gate on a recorder, the clock at 0 ms at the start. What each step gave,
/// and every call with the reads of the mark before it.
fn play(run: &Value, stop: Option<Rc<StopScript>>) -> (Vec<Gave>, Vec<Recorded>) {
    let hand = Rc::new(Cell::new(Duration::ZERO));
    let reader: Reader = match stop.clone() {
        Some(script) => Box::new(move || script.read()),
        None => Box::new(|| 0),
    };
    let time = Rc::clone(&hand);
    let clock: Clock = Box::new(move || time.get());
    let mut sink = Recorder::default();
    sink.stop = stop;
    let mut gate = Gate::new(sink, reader, clock);
    let mut gave = Vec::new();
    for step in run["steps"].as_array().unwrap() {
        hand.set(Duration::from_millis(field(step, "at")));
        let before = gate.sink().calls.len();
        let (gives, answer) = if let Some(begin) = step.get("begin") {
            let can = Can { ptr: flag(&begin["can"], "ptr"), key: flag(&begin["can"], "key"), txt: flag(&begin["can"], "txt") };
            let started = gate.begin(field(begin, "grant"), can, field(begin, "epoch"), field(begin, "w"), field(begin, "h"));
            assert_eq!(started, Ok(()), "{step}");
            (None, None)
        } else if let Some(packet) = step.get("packet") {
            let (name, answer) = outcome_named(gate.handle(&bytes(packet.as_str().unwrap()), hand.get()));
            (Some(name), answer)
        } else if step.get("tick").is_some() {
            let ticked = gate.tick();
            assert_eq!(ticked.given_up, None, "{step}");
            let name = match ticked.ending {
                None => "ticked",
                Some(Ending::Stopped) => "stopped",
                Some(Ending::Protocol) => "protocol",
            };
            (Some(name), ticked.answer.map(|answer| write_answer(&answer)))
        } else if let Some(checks) = step.get("checks") {
            let sink = gate.sink_mut();
            sink.at = found_named(text(checks, "at"));
            sink.keyboard = found_named(text(checks, "keyboard"));
            sink.readable = readable(sink.keyboard);
            (None, None)
        } else if let Some(trigger) = step.get("suspend") {
            (None, gate.suspend(trigger_named(trigger.as_str().unwrap())).map(|answer| write_answer(&answer)))
        } else if let Some(trigger) = step.get("end") {
            (None, gate.end(trigger_named(trigger.as_str().unwrap())).map(|answer| write_answer(&answer)))
        } else {
            panic!("a step of no known kind: {step}");
        };
        let calls = gate.sink().calls[before..].iter().map(|recorded| recorded.call.clone()).collect();
        gave.push(Gave { gives: gives.map(str::to_string), calls, answer: answer.map(|answer| hex(&answer)) });
    }
    (gave, gate.sink().calls.clone())
}

/// The run's stop, if it has one: the mark raised from the first read after its `afterCalls`-th
/// call, found by playing the run once with a mark that is never raised.
fn stop_of(run: &Value) -> Option<Rc<StopScript>> {
    let stop = run.get("stop").filter(|stop| !stop.is_null())?;
    let after: usize = field(stop, "afterCalls");
    let mark: u64 = field(stop, "mark");
    let (_, calls) = play(run, Some(StopScript::new(u64::MAX, mark)));
    let raise_at = if after == 0 { 0 } else { calls.get(after - 1).unwrap_or_else(|| panic!("no call {after}: {stop}")).reads };
    Some(StopScript::new(raise_at, mark))
}

#[test]
fn the_gate_gives_exactly_each_runs_calls_and_answers() {
    let vectors = vectors();
    let runs = vectors["inp"]["runs"].as_array().expect("inp.runs is a list");
    assert!(runs.len() >= 16, "{} runs", runs.len());
    for run in runs {
        let why = text(run, "why");
        let stop = stop_of(run);
        let (gave, recorded) = play(run, stop.clone());
        let wanted = wanted(run);
        assert_eq!(gave.len(), wanted.len(), "{why}");
        for (at, (got, want)) in gave.iter().zip(&wanted).enumerate() {
            assert_eq!(got, want, "{why}: step {at}");
        }
        if let Some(stop) = stop {
            assert!(stop.seen(), "{why}: the stop was never read");
            assert!(recorded.iter().filter(|call| call.after_stop).all(|call| call.call.is_up()), "{why}: more than ups after the stop");
        }
    }
}

/// Where two lists first differ, if they do.
fn first_difference<T: PartialEq + std::fmt::Debug>(got: &[T], want: &[T]) -> Option<String> {
    let at = got.iter().zip(want).position(|(got, want)| got != want).unwrap_or(got.len().min(want.len()));
    (at < got.len().max(want.len()))
        .then(|| format!("{} against {}, first at {at}: {:?} where {:?} was wanted", got.len(), want.len(), got.get(at), want.get(at)))
}

/// The page's half of the fuzz, across the two programs: tests/wake/screen-input.test.mjs plays
/// every seed of every recording with the page's real sender and its stand-in helper, and writes
/// each seed's run (each grant's start, the packets as they arrived, each tick that did
/// something, each suspension and end) with the calls and the answers the stand-in helper gave,
/// into the folder named in RIGWAKE_SCREEN_REPLAY_DIR. screen.ps1 test makes the folder, runs the
/// page's half, then this, and removes it. The real reader and gate play each run on the recorder
/// and must give exactly those calls and answers. Without the folder there is nothing to replay.
#[test]
fn the_pages_fuzzed_runs_give_the_same_calls_and_answers_in_the_gate() {
    let Some(folder) = std::env::var_os("RIGWAKE_SCREEN_REPLAY_DIR") else {
        return;
    };
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&folder)
        .expect("the replay folder")
        .map(|entry| entry.expect("a replay file").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    assert!(files.len() >= 5, "{} replay files", files.len());
    for path in files {
        let file: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("a replay file")).expect("JSON");
        let name = text(&file, "recording");
        let runs = file["runs"].as_array().expect("runs");
        assert!(runs.len() >= 500, "{name}: {} runs", runs.len());
        for run in runs {
            let seed = run["seed"].as_u64().expect("a seed");
            let (gave, recorded) = play(run, None);
            let calls: Vec<Call> = recorded.into_iter().map(|recorded| recorded.call).collect();
            let wanted: Vec<Call> = run["calls"].as_array().expect("calls").iter().map(call_of).collect();
            if let Some(difference) = first_difference(&calls, &wanted) {
                panic!("{name}, seed {seed}: the calls differ, {difference}");
            }
            let answers: Vec<String> = gave.into_iter().filter_map(|gave| gave.answer).collect();
            let wanted: Vec<String> =
                run["answers"].as_array().expect("answers").iter().map(|answer| answer.as_str().expect("hex").to_string()).collect();
            if let Some(difference) = first_difference(&answers, &wanted) {
                panic!("{name}, seed {seed}: the answers differ, {difference}");
            }
        }
    }
}

#[test]
fn the_runs_cover_what_the_design_lists() {
    let vectors = vectors();
    let runs = vectors["inp"]["runs"].as_array().expect("inp.runs is a list");
    let steps: Vec<&Value> = runs.iter().flat_map(|run| run["steps"].as_array().unwrap()).collect();
    let gives = |name: &str| steps.iter().any(|step| step["gives"].as_str() == Some(name));
    for name in ["answer", "stale", "off", "bad", "protocol", "stopped"] {
        assert!(gives(name), "no step gives {name}");
    }
    assert!(steps.iter().any(|step| step.get("suspend").is_some()), "no suspension");
    assert!(steps.iter().any(|step| step.get("end").is_some()), "no end");
    assert!(steps.iter().any(|step| step["checks"]["at"].as_str() == Some("admin")), "no admin window");
    let stops: Vec<&Value> = runs.iter().filter(|run| !run["stop"].is_null()).collect();
    assert!(stops.len() >= 4, "{} runs with a stop", stops.len());
    let resized = runs.iter().any(|run| {
        let begins = run["steps"].as_array().unwrap().iter().filter_map(|step| step.get("begin"));
        let sizes: Vec<(u32, u32)> = begins.map(|begin| (field(begin, "w"), field(begin, "h"))).collect();
        sizes.windows(2).any(|pair| pair[0] != pair[1])
    });
    assert!(resized, "no run with a size change");
}
