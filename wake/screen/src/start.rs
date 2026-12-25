//! The only two program starts in the crate: Explorer for the log folder, and, in the split
//! build, a part of this program (the face, later the ask). The fence holds them here
//! (`STARTER_FILE` in wake/tools/screen-fence.mjs).
//!
//! A part is started by this program's own full path with one fixed word, never a word from a
//! variable. It gets its two pipe ends as its standard input and output; its error output goes
//! nowhere, and nothing else of the core's is handed to it.
//!
//! The installed core starts its parts another way (full access, build step 2, Part I): with a
//! token, by the one start in `local/startas.rs`. What that start is given is decided here, in
//! pure code (`StartPlan`): the path Windows names, one word, System32 as the folder, whose
//! environment, and exactly the part's two ends.

use std::path::Path;
#[cfg(any(feature = "dev", feature = "inject"))]
use std::{ffi::OsString, path::PathBuf};
use std::process::{Command, Stdio};
#[cfg(feature = "dev")]
use std::process::Child;

#[cfg(feature = "dev")]
use crate::pipe::PartEnds;

/// Opens the log folder in Explorer, named by its full path under the Windows folder so that no
/// program of the same name elsewhere starts instead. Explorer gets no standard handle: none of the
/// face's own (its pipe ends) can reach it this way.
pub fn open_folder(folder: &Path) {
    let Some(windows) = std::env::var_os("SystemRoot") else {
        return;
    };
    let explorer = Path::new(&windows).join("explorer.exe");
    let _ = Command::new(explorer).arg(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

/// The parts the core starts. The development build starts them here; the installed build's own
/// start is `local/startas.rs`, given a `StartPlan`.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The tray: `--face`.
    Face,
    /// The window that asks the owner: `--ask`.
    Ask,
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl Part {
    /// The part's one word.
    pub fn word(self) -> &'static str {
        match self {
            Part::Face => "--face",
            Part::Ask => "--ask",
        }
    }
}

/// Starts `part`: this program again, by its own full path, with the part's word, `ends` as its
/// standard input and output and its error output closed. The core's copies of `ends` go with this
/// call, so the part holds the only ones: when it ends, the core reads the end of its pipe.
#[cfg(feature = "dev")]
pub fn start_part(part: Part, ends: PartEnds) -> std::io::Result<Child> {
    let own = std::env::current_exe()?;
    Command::new(own).arg(part.word()).stdin(Stdio::from(ends.reads)).stdout(Stdio::from(ends.writes)).stderr(Stdio::null()).spawn()
}

/// Ends a part the core started: the process is made to end now, whatever it is doing, and is
/// let go. The core holds each part's process for this, so a part never outlives the core's end
/// of it, not even one that reads nothing and still holds its pipes.
#[cfg(feature = "dev")]
pub fn end_part(child: &mut Child) {
    let _ = child.kill();
    let _ = child.try_wait();
}

/// Whose environment a part gets (design, "How the ask process is started"; plan, Part I).
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    /// The signed-in user's own, made by Windows from the user's token: the face's.
    User,
    /// The core's own, the system's: the ask's, so nothing of the user's reaches it.
    Core,
}

/// What the installed core hands the one start of a part (design, 2.5 of "Carried to step 2"):
/// the program by the path Windows names for Program Files, a line of that path in quotes and the
/// part's one word, System32 as its folder, whose environment, and the part's two ends, its
/// standard input then its standard output, which are the only handles it gets. Pure: the start
/// itself is `local/startas.rs`'s.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartPlan<H> {
    pub program: PathBuf,
    pub line: OsString,
    pub folder: PathBuf,
    pub environment: Environment,
    pub handles: [H; 2],
}

/// The plan for `part`, from Program Files and System32 as Windows names them, and the part's two
/// ends. None when either folder is not a full path, or the program's path holds a quote, which
/// would end the quoted path early. Nothing comes from the program's own path or the environment.
#[cfg(any(feature = "dev", feature = "inject"))]
pub fn plan<H>(part: Part, program_files: &Path, system32: &Path, input: H, output: H) -> Option<StartPlan<H>> {
    if !program_files.is_absolute() || !system32.is_absolute() {
        return None;
    }
    let program = crate::service::program_path(program_files);
    if program.as_os_str().to_str().is_none_or(|text| text.contains('"')) {
        return None;
    }
    let mut line = OsString::from("\"");
    line.push(program.as_os_str());
    line.push("\" ");
    line.push(part.word());
    let environment = match part {
        Part::Face => Environment::User,
        Part::Ask => Environment::Core,
    };
    Some(StartPlan { program, line, folder: system32.to_path_buf(), environment, handles: [input, output] })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM_FILES: &str = r"C:\Example\Program Files";
    const SYSTEM32: &str = r"C:\Example\Windows\System32";

    fn plan_of(part: Part) -> StartPlan<u32> {
        plan(part, Path::new(PROGRAM_FILES), Path::new(SYSTEM32), 7, 9).expect("a plan")
    }

    #[test]
    fn the_start_names_exactly_the_parts_two_ends() {
        // Its standard input first, then its standard output: the two, and no other handle.
        for part in [Part::Face, Part::Ask] {
            assert_eq!(plan_of(part).handles, [7, 9], "{part:?}");
        }
        // The handles are the caller's: what goes in comes out, in its place.
        let plan = plan(Part::Face, Path::new(PROGRAM_FILES), Path::new(SYSTEM32), "reads", "writes").expect("a plan");
        assert_eq!(plan.handles, ["reads", "writes"]);
    }

    #[test]
    fn the_face_gets_the_users_environment_and_the_ask_the_cores() {
        assert_eq!(plan_of(Part::Face).environment, Environment::User);
        assert_eq!(plan_of(Part::Ask).environment, Environment::Core);
        // Both in System32 as Windows names it.
        for part in [Part::Face, Part::Ask] {
            assert_eq!(plan_of(part).folder, PathBuf::from(SYSTEM32), "{part:?}");
        }
    }

    #[test]
    fn the_command_line_is_the_path_from_windows_in_quotes_and_one_word() {
        let program = r"C:\Example\Program Files\RigWake\Screen\rigwake-screen.exe";
        let face = plan_of(Part::Face);
        assert_eq!(face.program, PathBuf::from(program));
        assert_eq!(face.program, crate::service::program_path(Path::new(PROGRAM_FILES)));
        assert_eq!(face.line, OsString::from(format!("\"{program}\" --face")));
        assert_eq!(plan_of(Part::Ask).line, OsString::from(format!("\"{program}\" --ask")));
        // One word after the quoted path, and it is the part's own.
        let line = face.line.to_str().expect("text");
        assert_eq!(line.matches('"').count(), 2);
        assert_eq!(line.rsplit_once("\" ").map(|(_, word)| word), Some("--face"));
        assert!(line.starts_with(&format!("\"{program}\"")));
        // Each word is one of the installed program's mode words.
        for part in [Part::Face, Part::Ask] {
            assert!(crate::mode::parse([OsString::from(part.word())]).is_some(), "{part:?}");
        }
        // A folder that is not a full path, or a path with a quote in it, gives no plan.
        for (files, system) in [("Program Files", SYSTEM32), (PROGRAM_FILES, "System32"), ("", SYSTEM32), (PROGRAM_FILES, "")] {
            assert!(plan(Part::Face, Path::new(files), Path::new(system), 7, 9).is_none(), "{files:?} {system:?}");
        }
        assert!(plan(Part::Face, Path::new(r#"C:\Example\Pro"gram Files"#), Path::new(SYSTEM32), 7, 9).is_none());
    }
}
