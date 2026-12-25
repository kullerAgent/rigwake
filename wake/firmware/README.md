# RigWake firmware

The ESP32 program for the RigWake wake box. See
`docs/superpowers/specs/2026-11-13-rigwake-remote-wake-design.md`.

## Tools

- arduino-cli 1.6.0, unzipped by hand to `%LOCALAPPDATA%\Programs\arduino-cli`, from the
  Windows 64-bit zip on https://github.com/arduino/arduino-cli/releases, after checking
  its SHA-256 against the release's checksums file
- ESP32 Arduino core, version pinned in `core-version.txt`, installed by
  `wake\tools\setup-toolchain.ps1` (the script downloads nothing itself; arduino-cli does)
- Board: DOIT ESP32 DEVKIT V1, FQBN `esp32:esp32:esp32doit-devkit-v1`

## Build and upload

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\fw.ps1 compile
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\fw.ps1 upload   # finds the CP210x port by itself
```

`upload` flashes with the core's own `esptool.exe`. Never use `arduino-cli upload`:
its board discovery starts an mDNS listener, which causes a Windows Firewall prompt.

The build goes to `%TEMP%\rigwake-build`. Upload writes only the bootloader,
partition table, `boot_app0` and the app, at the offsets in the build's `flash_args`,
so the box's saved settings (the NVS partition) survive firmware updates.

## PC tests

The pure logic units (no Arduino, no network) are also built for the PC and
tested there:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\test-fw.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\test-fw.ps1 -Filter controller
```

- Compiler: WinLibs MinGW-w64 g++ 16.2.0 (UCRT, POSIX threads, release r3), from the
  official GitHub release, unzipped to `%LOCALAPPDATA%\Programs\mingw64` after its
  SHA-256 matched the release's digest. It isn't on PATH. `test-fw.ps1` looks in
  `$env:RIGWAKE_GXX`, then that folder, then PATH.
- The build uses `-Werror`, UBSan in trap mode and `-D_GLIBCXX_ASSERTIONS`, so
  most undefined behaviour and bad container indexes stop `tests.exe` at once.
  MinGW has no AddressSanitizer, so use-after-free and raw-pointer overflows
  aren't caught. Each run builds in its own `%TEMP%\rigwake-test-<pid>` folder and
  deletes it afterwards.
- The units are listed in `test/pure-units.txt`; the tests are `test/*.cpp`.
- `test-fw.ps1` first runs `node wake\tools\vectors.mjs --check`. After changing
  `wake\test-vectors.json`, run `node wake\tools\vectors.mjs` to regenerate
  `rigwake\src\TestVectors.h`. Never edit that file by hand.

## Talk to the box

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\box.ps1 -Send info
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\box.ps1 -Send click -OwnerPresent
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\box.ps1 -SetPcMac Fake
```

Every reply line starts with its command word. Lines starting `log ` are events,
printed whenever they happen; tools skip them. Anything else gets
`unknown command`; the box never echoes what it receives.

| Command | Reply |
|---|---|
| `info` | version, uptime, reset reason, relay, Wi-Fi, clock, ntfy, pairing (first 6 characters of each channel), PC MAC set, fixed IP or auto, ping flag, last verdict and phase, budget, heap; then `end` |
| `selftest` | `selftest pass 14/14`, or `selftest fail <vector> <passed>/<total>` |
| `probe` | `probe wifi=1 mac=1 found=1 ping=1 port=0 failed=0 sweeps=0 ms=230 verdict=on`, or `probe busy` / `probe error failed`. Never an IP or a MAC. `failed=1` (verdict `unknown`) also when Wi-Fi or the router stopped answering during the probe. |
| `click` | `click ok` or `click busy`. Owner present only. |
| `paniccheck` | `paniccheck holding`, then a deliberate crash 1 s into a 5 s hold. The panic hook must end the hold. Desk test only, owner present. |
| `set pcmac <aa:bb:cc:dd:ee:ff>` | `set ok`, or `set error bad_mac` / `save_failed` |
| `set pcip <a.b.c.d>` / `set pcip auto` | `set ok`, or `set error bad_ip` / `no_wifi` / `reserved` / `not_in_subnet` / `network_or_broadcast` / `box_itself` / `save_failed` |
| `wifi scan` | `wifi net <hex ssid> <rssi> open\|secured <channel>` lines, then `wifi scan end <n>`; or `wifi error busy` / `scan_failed` |
| `wifi set <hex ssid> [<hex password>]` | `wifi ok`, or `wifi error bad_fields` / `busy` / `not_found` / `wrong_password` / `failed` / `save_failed` |
| `pair new` | `pair ok <pairing code>` (printed once, never saved on the PC), or `pair error no_wifi` / `failed` / `save_failed` |
| `pingflag clear` | `pingflag ok` or `pingflag error save_failed` |
| `bench <hex key> <commands> <status>` | `bench ok` or `bench error bad_args`. RAM only. |

Who sends what:

- `box.ps1` is Claude's tool. It refuses `wifi` and `pair`, refuses `click` and
  `paniccheck` without `-OwnerPresent`, and refuses anything but one line of plain
  ASCII (a newline would start a second command).
- RigWake Setup (`wake\tools\RigWakeSetup`) is the owner's: it sends `wifi scan`,
  `wifi set`, `set pcmac`, `pair new` and `pingflag clear`. See below.
- `wake\tools\bench.ps1` is Claude's desk-test tool: `pair` sends `bench` with a
  throwaway key; `send` publishes signed commands to ntfy; `watch` reads statuses.
- `wake\scripts\allow-ping.ps1` and `remove-ping.ps1` (owner, as admin) add and
  remove the "RigWake ping" firewall rule.

## RigWake Setup

The owner's Windows tool (WinForms, .NET 10). First make `wake\site-address.txt`
with your site's address (see `wake\app\README.md`, "The site's address"): the
Release build stops without it. Then build it, and run it:

```powershell
dotnet build -c Release wake\tools\RigWakeSetup
wake\tools\RigWakeSetup\bin\Release\net10.0-windows\RigWakeSetup.exe
```

1. **Find the wake box** picks the CP210x port (`\Device\Silabser*`) and shows
   a summary of `info`. Opening the port may restart the box; that's safe.
2. **Wi-Fi** lists networks from `wifi scan` and sends `wifi set` (lowercase hex).
   It then sends `set pcmac` with the adapter that carries this PC's default route.
3. **Phone:** **Get the app…** shows the app's address (`AppAddress.Url`, which
   the build reads from `wake\site-address.txt`; see `wake\app\README.md`, "The
   site's address") as a
   plain QR code, for the phone's camera; it works without the box. **Pair
   phone…** sends `pair new` and shows the code as a QR code for 2 minutes, in a
   window that screenshots and screen recorders see as blank. A new pairing
   unpairs the previous phone.

**Reset ping check** sends `pingflag clear`. Setup never logs serial traffic and
saves nothing. Its tests: `dotnet test tests\wake\RigWakeSetup.Tests`.

## Relay safety

The relay is on D4, which has a pull-down during every external reset: EN,
power-on, USB plug-in, upload and opening the port. Software, watchdog and
brownout restarts keep the pin's output level, so the firmware adds:

- an `esp_timer` that ends every press, by 6 s at most;
- a main-loop backstop that forces the relay off at 6.5 s;
- a panic hook (crashes and watchdog resets) and a shutdown handler
  (`esp_restart`) that drive D4 low;
- a global constructor that drives D4 low before `setup()`;
- no self-restart while the relay is on;
- `wifi scan` and `wifi set` answer `busy` while the relay is on, because they
  block the main loop (and its backstop) for up to 20 s.

## On its own

- The task watchdog restarts the box if the main loop stalls for 30 s.
- The box restarts itself, with the relay off, if the ntfy task stops checking in
  for 3 minutes, or Wi-Fi stays down for 10 minutes.
- The LED blinks fast when the box isn't set up (no Wi-Fi or no pairing), slowly
  while it connects, and stays on when the ntfy stream is up.
