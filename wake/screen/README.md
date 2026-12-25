# RigWake Screen: the helper's code

The Windows program that sends the PC's screen to the phone and takes the phone's taps and
keys. It also puts the PC to sleep and wakes it at the times the owner set (the Timer), and never
restarts it or shuts it down. Written in Rust, one program file, version 0.7.0.

**To build, install, pair and use it, read `docs/screen.md`.** This page is for someone who
works on the code.

The comments name designs by a path under `docs/superpowers`. Those are not published.

## The two builds

`screen.ps1 build` makes both. One program is never both: the compiler stops it.

| | Development build | Installed build |
|---|---|---|
| Cargo feature | `dev` | `inject` |
| Started by | `screen.ps1 dev`, in your window | Windows, as the service `install` makes |
| Shows the phone | A test pattern, never the desktop | The PC's screen |
| Taps and keys | Move things on the test pattern | Go to Windows |
| The Timer's sleep and wake | A line in the log, marked `pretend`. The PC never sleeps | Windows is asked (`src/local/power.rs`) |
| Key | A fixed one, public on purpose | Made at random when you pair |
| Talks to | This PC only (`127.0.0.1`) | ntfy.sh, your own site, the phone |
| Site's address | A stand-in no one can hold | From `wake\site-address.txt`, as it is compiled |

## The installed program's modes

One program file, started with exactly one word (`src/mode.rs`).

| Word | Started by | Runs as | Does |
|---|---|---|---|
| `--service` | Windows | the system | Keeps one core running at the PC's screen. Uses no network |
| `--core` | the service | the system | The session: picture, input, messages |
| `--face` | the core | the user | The icon by the clock and its menu |
| `--ask` | the core | the user, as administrator | One question in one window |
| `--wake` | the Start menu entry | the user | Starts the helper again after **Stop RigWake Screen** |
| `--pair`, `--unpair` | RigWake Setup | administrator | A new pairing, or none |
| `--lock` | the service | the user | Locks the PC when a lock is owed and the core stays down |

## Tools

How to get each one, step by step: `docs/screen.md`, "Get MinGW" and "Get Rust".

| What | Where |
|---|---|
| Rust, stable, 1.89 or newer, `x86_64-pc-windows-gnu` | `%USERPROFILE%\.cargo` and `%USERPROFILE%\.rustup`, by `wake\tools\setup-rust.ps1` |
| MinGW-w64 | `%LOCALAPPDATA%\Programs\mingw64\bin`, or the `bin` folder named in `RIGWAKE_MINGW_BIN` |
| The libraries' source files | `%USERPROFILE%\.cargo\registry`, by `screen.ps1 libraries`. The list: `docs/wake/screen-libraries.md` |
| Node | On PATH. The fence and a part of the tests run on it |
| .NET 10 SDK | For `screen.ps1 test` |

**Why MinGW.** Microsoft's `windows` library has its import libraries made by `dlltool`, and the
copy that comes with Rust can't run on its own. `windres` makes the version details, and
`objdump` reads the built programs for the fence. `screen.ps1` puts the MinGW folder first on
PATH for each call and changes nothing for good.

The programs are linked by the linker and the C runtime pieces that come with Rust
(`-C link-self-contained=yes`), so they use Windows' own `msvcrt.dll` and need no MinGW file to
run. That flag needs the GNU toolchain. With the MSVC one as the default, the build stops:
`docs/screen.md` has the cure.

## Every action

From the repo's folder. Each line is short for
`powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\screen.ps1 <action>`.
More on each: the script's first lines.

**In a normal window**

| Action | Does |
|---|---|
| `libraries` | Fetches the libraries' source files and writes `docs/wake/screen-libraries.md`. The only action that lets cargo use the network |
| `build` | Builds both programs, then the fence reads both. Writes the installed program's hash to `wake\screen\out\hashes.txt`. Runs neither |
| `test` | Builds the tests, the fence reads them, then runs them. `-Ignored` runs only the ones left out otherwise. Most need the local server running |
| `fence` | The fence alone, on the two programs as last built |
| `check` | The fence on the installed program in Program Files. Reads it, never runs it |
| `selfcheck` | Checks that the link library and a Windows call work |
| `dev` | Runs the development build until Ctrl+C. See below. `-Noise` adds a patch of noise to the pattern |
| `record` | Encodes 3 seconds of the test pattern into `wake\screen\out\pattern.h264`. Look at it at `http://127.0.0.1:5178/h264-check/`, with the local server running |
| `capturecheck` | Captures 3 seconds of the real desktop and prints numbers only. Nothing of the screen is kept, shown or sent |
| `admincheck` | For 60 seconds, one line a second: does the window in front run as administrator, and does Windows show the normal desktop. Copies the lines to the clipboard |
| `ntfycheck` | The one test that reaches the real ntfy.sh: three messages on two throwaway channels |
| `layout` | Makes `src\video\nvenc_layout.rs` again. See "The NVIDIA header" |

**In an administrator's Windows PowerShell 5.1**

| Action | Does |
|---|---|
| `install` | Installs what `build` made, as a service |
| `uninstall` | Takes it off. The wake app stays |
| `port` | Prints the away port and the PC's home address again. Changes nothing |
| `newport` | Picks a new away port and makes its firewall rule again |

## The development build

1. In one window: `node wake/tools/serve-app.mjs`. It serves on this PC only.
2. In another: `screen.ps1 dev`. Its log shows there.
3. In Chrome on the same PC: `http://127.0.0.1:5178/screen.html?dev`.

## The site's address

The installed build asks one outside address: your site's own function, by `https`. It reads the
host from `wake\site-address.txt` as it is compiled (see `wake/app/README.md`, "The site's
address").

| Action | Needs the file |
|---|---|
| `build`, `fence`, `check` | Yes. Without it, or with a text that is not of the form, they stop with one line. A program made for another site fails too |
| `test`, `dev` and the other development actions | No |

## The system proof

`proofs/system-proof` is a small experiment from the build: can a service start a program at the
PC's screen. **Not needed to build or use RigWake.** Its actions are `screen.ps1 systemproof
build`, `systemproof` and `systemproof remove`. The script's first lines say what each does.

## The NVIDIA header

The helper calls the encoder that the graphics driver installs. The layouts for those calls come
from NVIDIA's public header `nvEncodeAPI.h`, which is not kept in this repo.
`nvenc_layout.rs` is, so **a build doesn't need the header**. Only to move to another version:

1. Save this one file as `wake\screen\out\nvenc\nvEncodeAPI.h`:
   `https://raw.githubusercontent.com/FFmpeg/nv-codec-headers/n13.0.19.1/include/ffnvcodec/nvEncodeAPI.h`
2. Run `screen.ps1 layout`. It compiles `layout\nvenc_layout.c` against the header and writes
   `src\video\nvenc_layout.rs`: sizes, offsets, flag bits and version numbers.

The driver must be at least the version that tag's README names.

## Rules for work on it

- An antivirus alert on a file or a build stops the work. Nothing is retried, renamed or
  excluded to get past it.
- The development build sends the test pattern, never the desktop, and only to `127.0.0.1`.
- No details of a PC in this folder: no monitor size, graphics card, driver version or address.
- An AI that works on this code builds both programs and runs only the development build. Only
  the PC's owner installs and runs the installed one.
