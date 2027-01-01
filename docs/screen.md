# RigWake Screen: see and control the PC

A helper on the PC sends its screen to the phone and takes the phone's taps and keys.

```
  to start (three small sealed messages)
    phone --> your site /api/relay --> ntfy.sh --> helper on the PC
    phone <-------------------------- ntfy.sh <-- helper on the PC

  then the picture and the input
    phone <========== direct, encrypted, UDP ==========> PC
```

**This gives the paired phone the whole PC:** every window, Windows' permission prompts, the
lock screen. Read [safety.md](safety.md) before you install it. The wake box is not needed for
this part.

## You need

| | |
|---|---|
| Windows | 10 or 11, 64-bit. Built and used on Windows 11 |
| Graphics card | **NVIDIA only**, and it must drive the main monitor. Its driver must be 570.0 or newer (NVENC interface 13.0). `nvidia-smi --query-gpu=driver_version --format=csv,noheader` in PowerShell shows yours |
| Windows account | An administrator's, with Windows' permission prompt (UAC) on |
| Network | The PC's home network marked **Private** in Windows: Settings, Network and internet, open the network, **Private network** |
| Your site | The app, hosted: [app.md](app.md), parts 1 and 2 |
| Phone | Android with Chrome |
| Rust | Stable, 1.89 or newer, the GNU toolchain `x86_64-pc-windows-gnu` |
| MinGW-w64 | In `%LOCALAPPDATA%\Programs\mingw64\bin`, or name its `bin` folder in `RIGWAKE_MINGW_BIN` |
| Also | Node, the .NET 10 SDK |

### Get MinGW

The build this was made with is WinLibs' MinGW-w64: g++ 16.2.0, UCRT, POSIX threads, release r3.

1. Go to <https://github.com/brechtsanders/winlibs_mingw/releases>. Take the `.zip` whose name starts
   with `winlibs-x86_64-posix-seh-gcc-16.2.0-mingw-w64ucrt` and has no `llvm` in it.
2. `Get-FileHash "$env:USERPROFILE\Downloads\<the zip>"` prints its SHA-256. It must be the one
   GitHub shows for that file. Not the same? Delete the zip. This finds a broken download. It can't
   show that the maker's own page was changed. The same goes for Rust's file below.
3. Unzip it so that this file is there: `%LOCALAPPDATA%\Programs\mingw64\bin\g++.exe`.

### Get Rust

1. Download two files from Rust's own site. The `msvc` in the address is only the installer's own
   kind; the script then picks the GNU toolchain.
   - <https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe>
   - <https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe.sha256>
2. Open the second in Notepad. It starts with 64 letters and numbers. Put only those in this line:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\setup-rust.ps1 -Installer "$env:USERPROFILE\Downloads\rustup-init.exe" -Sha256 <the 64 letters and numbers>
```

**Rust is there already?** The script then changes nothing. If its default is another toolchain, the
build stops with "`-C link-self-contained` is not supported on this target". The cure: type this
once in the window where you build and test. It holds for that window only:

```powershell
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-gnu'
```

That was tried, with the GNU toolchain on the PC beside the other one. If yours has only the other
one: `rustup toolchain install stable-x86_64-pc-windows-gnu` (not tried here).

## Build and install

From the repo's folder. Each `screen.ps1` line is short for
`powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\screen.ps1 <action>`.

| # | Do | Good |
|---|---|---|
| 1 | Get MinGW and Rust, above | The Rust line prints `host: x86_64-pc-windows-gnu` |
| 2 | `screen.ps1 libraries` | "80 libraries listed". The only step that fetches the libraries |
| 3 | Make `wake\site-address.txt` ([app.md](app.md), part 2) | |
| 4 | In a **normal** window: `screen.ps1 build`. A few minutes | "Built and fenced both programs." Nothing was run |
| 5 | In an **administrator's** Windows PowerShell 5.1, first `cd` to the repo's folder, then `screen.ps1 install` | "RigWake Screen runs as a service." |
| 6 | Look by the clock, also behind the ^ arrow | A small monitor icon. Its menu says "Not paired" |

- A warning of the compiler in step 4 is harmless when the "Good" line comes.
- Step 5 needs `powershell`, not `pwsh`, and the account that is signed in at the PC. An
  administrator's window opens in another folder: [build.md](build.md), "Get the source".
- Install's last lines give a port and an address. They are for [away.md](away.md). Skip them
  if you only use it at home.
- An update is steps 2, 4 and 5 again. The pairing and the port stay.
- An antivirus alert on a build? Stop. Do not exclude or rename anything to get past it.

## Pair the phone

Build and run RigWake Setup first ([app.md](app.md), part 3).

| # | Where | Do |
|---|---|---|
| 1 | PC | Setup, **Screen**, **Pair screen…**, **OK**, then Windows' prompt: **Yes** |
| 2 | Phone | Open the app, **View screen**. Without a wake box, open `https://your-site.example/screen.html` |
| 3 | Phone | **Scan code**, allow the camera, point at the PC's code |
| 4 | Phone | **Finish pairing**. It shows six digits |
| 5 | PC | A small window shows six digits. The same? Click **Matches** |
| 6 | Phone | **Yes, finish**. Then the app's main screen. Without a wake box: "Pairing is finished." |

- **Don't photograph or share the code.** Click **Matches** only for your own phone, right now.
- After this the phone can control the PC at home, and set the Timer from anywhere. To switch
  control off: right-click the tray icon and untick **Allow control**.
- One phone at a time. A new pairing ends the old phone. **Unpair screen** in Setup ends it too.
- Without a wake box, keep the `screen.html` address as a bookmark and don't install the app: the
  installed app opens on the wake box's page.

## Use it

| On the phone | Does |
|---|---|
| **View screen** | Starts the picture. Watching alone can't click or type |
| **✕** | Ends the picture and goes back to where you started it |
| **Control** | Lets the phone click and type. Only while **Allow control** is ticked at the PC |
| **Pad** or **Touch** | The screen as a touchpad, or tap where you want to click |
| **⋯**, then **Lock PC** | Locks Windows |
| **Unlock** | Shows while the PC is locked and **Allow control** is ticked. Brings up Windows' PIN box. Then tap **Control** and type the PIN |

| At the PC, the tray icon's menu | Does |
|---|---|
| **Stop control** | Ends control and unticks **Allow control**. Watching goes on |
| **Stop watching** | Ends the session |
| **Allow control** | A tick. Ticking it asks first. Unticking acts at once |
| **Allow away from home** | A tick, see [away.md](away.md). Off after install |
| **Lock the PC after away control** | A tick. On after install |
| **Clear the timer** | Switches off every sleep and wake time the phone set: [app.md](app.md), "The Timer" |
| **Stop RigWake Screen** | Off, with both Allow ticks gone. No set time runs while it is off. The Start menu entry or a restart of the PC wakes it again |

**Ctrl+Alt+Backspace at the PC ends the phone's control at once.** The icon is deep red with a
white pointer while the phone is in control, green while it only watches.

**Do this once, at the PC:** lock it (Win+L), and on the lock screen press Ctrl+Alt+Backspace.
Until then the phone can see the lock screen and can't type on it.

## If the link fails at home

Check in this order:

1. Phone and PC on the same home Wi-Fi, not a guest network.
2. Android: Settings, Apps, Chrome, Permissions, **Nearby devices**: allow.
3. The PC's network is marked Private in Windows.
4. No VPN on the phone or the PC.
5. The PC is on and awake. **View screen** doesn't wake it: that is what the wake box is for.

## Take it off

In an administrator's Windows PowerShell 5.1:

```powershell
cd "C:\path\to\rigwake"
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\screen.ps1 uninstall
```

It removes the service, both firewall rules, the program and its keys and logs. It leaves the
rule in your router, if you made one: delete that yourself.

## What install puts on the PC

| | |
|---|---|
| A service | "RigWake Screen". It runs as the system and starts with Windows |
| The program | One file, in `RigWake\Screen` under Program Files |
| Keys and settings | In `RigWake\Screen` under ProgramData. Only the system and administrators can read them |
| Logs | In its `log` folder. Every user of the PC can read them. Fixed words and numbers only, the Timer's times among them: no keys, no typed text, no addresses |
| Firewall rule 1 | UDP in, from the home network only, for this program, on Private networks |
| Firewall rule 2 | UDP in, one port, from anywhere, for this program. For away. Nothing listens behind it until you allow away |

## Limits

| | |
|---|---|
| Picture | The main monitor only, at its own size, 60 pictures a second. No sound |
| Card | No NVIDIA card on the main monitor, no picture |
| One | One phone, one session, one Windows account |
| Keys | No Ctrl+Alt+Del from the phone |
| At home | Control has no time limit. Close the page when you are done |
| Needs | ntfy.sh and your site to start a session, also at home |
| Tried on | One PC, one phone, one home |

## More

- `screen.ps1 check`, in a normal window, reads the installed program without running it and says
  if it passed.
- Is it the program you built? The two must be the same, big or small letters aside:
  `Get-FileHash "$env:ProgramFiles\RigWake\Screen\rigwake-screen.exe"` and the one line in
  `wake\screen\out\hashes.txt`, which each build writes anew.
- `screen.ps1 test` runs the helper's tests. `wake/screen/README.md` lists every action.
- The scripts' own lines say "the owner" and "Tell Claude". The owner is you. See the README.
