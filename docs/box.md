# The wake box

A small board and a relay. The relay sits beside the PC's power button and presses it for you.

```
   rear USB port of the PC (5 V, also while the PC is off)
        |
  +-----------+   VIN --> DC+   +----------------+
  |   ESP32   |   GND --> DC-   |  relay module  |
  |   board   |   D4  --> IN1   |  jumper on H   |
  +-----------+                 +----------------+
                                   COM       NO
                                    |         |
  motherboard POWER SW pins --------+---------+-------- the case's power button
```

The case button keeps working. Closing the relay is the same as pressing it.

**You open your PC and wire its power button at your own risk.**

## Parts

| Part | Exactly |
|---|---|
| Board | ESP32 DevKit V1 (DOIT), 30 pins, with a CP210x USB chip |
| Relay module | 1 channel, 5 V, with an optocoupler and an H/L jumper. Screws DC+, DC-, IN1 and NC, COM, NO |
| Wires, board to relay | 3 jumper wires, socket on one end, pin on the other |
| Wires, into the PC | 2 socket-to-pin and 2 pin-to-pin, about 20 cm. More for a one-piece case plug, see below |
| Cable | USB, from the board to a rear USB port |
| Box | A small plastic box, so nothing touches the metal case. Foam tape or cable ties |
| Tools | A small screwdriver, a light |

- The relay module must have the H/L jumper. A low-trigger module without an optocoupler does
  not work: the board's 3.3 V can't switch it off.
- A board with another USB chip (CH340) was not tried. The scripts then need `-Port COM5` (your
  port's number, from Windows' Device Manager), and in Setup you pick the port from the list.
- Your Wi-Fi must have a 2.4 GHz band. The board uses nothing else.

## 1. Flash the board

Do this first, with the bare board on USB and no wires on it.

| Need | Where it must be |
|---|---|
| arduino-cli (1.6.0 was used) | `%LOCALAPPDATA%\Programs\arduino-cli\arduino-cli.exe`. Take the Windows 64-bit zip from <https://github.com/arduino/arduino-cli/releases>, check it (below), unzip it there |
| The CP210x USB driver | From Silicon Labs, if Windows does not bring it |
| The ESP32 core 3.3.12 | The first line below fetches it |

**Check a download:** `Get-FileHash "$env:USERPROFILE\Downloads\<the zip>"` prints its SHA-256. It
must be the one in the release's checksums file. Big or small letters don't matter. Not the same?
Delete the zip. This finds a broken download. It can't show that the maker's own page was changed.

From the repo's folder, in PowerShell:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\setup-toolchain.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\fw.ps1 upload
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\box.ps1 -Send selftest
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\box.ps1 -Send info
```

1. The first line installs the ESP32 core. A large download, once.
2. The second compiles, about 4 minutes the first time, and flashes. It finds the board's port by
   itself.
3. It worked when the third prints `selftest pass 14/14`.
4. The fourth shows the box's state. A fresh box says `wifi not_set` and `pairing none`.

- No board yet? After the first line, the second with `compile` in place of `upload` only builds.
  It touches no board.
- Stuck at "Connecting..."? Hold the board's BOOT button while the upload starts.
- Never use `arduino-cli upload`. It opens a network listener and Windows asks about the firewall.
- A later update is lines 1 and 2 again. Line 1 skips what is there. Wi-Fi and pairing stay.

## 2. Wire the relay, on the desk

Unplug the board first. Work on a bare table, not on the black foam the board came in.

| Board pin | Relay screw |
|---|---|
| VIN | DC+ |
| GND | DC- |
| D4 | IN1 |

1. Check the jumper: its cap covers the H pin and the middle pin.
2. Loosen each screw, push the wire's pin all the way in, tighten, tug. It must not move.
3. Leave NC, COM and NO empty for now.

Go by the labels printed on your board. On the board this was built with, USB socket up: VIN is
the top pin of the right row, GND the one below it, D4 the fifth pin of the left row.

## 3. Desk test

The relay must stay silent whenever the board starts. A click here would later be a press of
your PC's power button.

| Do | Good |
|---|---|
| Plug the USB cable in | No click |
| `powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\box.ps1 -Send click -OwnerPresent` | One quick click-click |
| Press the board's EN button 10 times, 2 seconds apart | No click, all 10 times |
| Unplug and plug in 10 times, 3 seconds apart | No click, all 10 times |
| Run the upload line again | No click |

- `-OwnerPresent` only means: I am here, and it may click.
- A click at plug-in? Unplug. Check the jumper and the three wires. Do not go on.

Now set the box up with RigWake Setup and pair the phone: [app.md](app.md). All of that works
on the desk, with the box on the PC's USB. Come back here when the app shows **On**.

## 4. Into the PC

Read this through first. The PC is off for most of it.

**Only the two POWER SW pins go to the relay.** Never mains, also when "250V" is printed on it, and
never a wire of the power supply. Never open the power supply.

**PC on**

1. Press Win+R, type `powercfg.cpl`, Enter. **Choose what the power buttons do**.
2. Set **When I press the power button** to **Sleep**. **Save changes**.

Why: the box presses when it can't find the PC on the network. If it is ever wrong, a press on
a running PC then only sleeps it, and the app can wake it again. Windows' own default would
shut it down.

**PC off**

Steps 7 to 9 are for a POWER SW plug of its own. That way is designed and was not tried. The
one this was built with is the one-piece plug, below.

3. Shut down. Wait until the fans stop.
4. Switch the power supply at the back to **O**. No switch there? Pull the mains cable. Press the
   case button once, to drain what is left.
5. Touch bare metal on the case. Open the side panel.
6. Find the front-panel header on the motherboard. Take a photo of it.
7. Find the case's POWER SW plug. Note how it sits, then pull it straight off.
8. Two socket-to-pin wires: sockets on the two POWER SW pins, one pin end in COM, one in NO.
9. Two pin-to-pin wires: into the plug's two holes, the other ends in the same COM and NO.
10. Tighten and tug all four. COM holds two wires, NO holds two, NC is empty.
11. Put board and relay in the plastic box, inside the case, away from fans.
12. Lead the USB cable out through a gap to a **rear** USB port.
13. Switch the power supply to **I**, or plug the mains cable back in. Good: no click, and the board's red light is on.
14. Press the case button. Good: the PC starts, no click.

**PC on again**

15. Run the `info` line of part 1. Good: `wifi up`, `ntfy up`, `pairing paired`.
16. Shut down. Good: the board's red light stays on.
17. Close the side panel. Test from the phone: [app.md](app.md), "First test".

| If | Then |
|---|---|
| The red light goes out with the PC | Try another rear USB port. Or in the BIOS, set **ErP** to **Disabled** (names and keys differ by maker) |
| Step 14 does nothing | Power supply off, tighten COM and NO again, compare with your photo |
| The wrong pins went to the relay | The case button now sits on the same wrong pins, so it fails too. On the RESET pins a press restarts a running PC. Power supply off, then compare with your photo and the motherboard's manual. Never connect a pin you can't name: some carry 5 V |

### A one-piece case plug

Some cases have one 9-pin plug for everything. Then pull it off whole and bridge each spot with
a wire of its own.

| Spot | Wires | From | To |
|---|---|---|---|
| POWER SW | 2 socket-to-pin | the header's two pins | COM, NO |
| POWER SW | 2 pin-to-pin | the plug's two holes | COM, NO |
| RESET, POWER LED, HDD LED | 2 socket-to-pin each | the header's pins | the same spots in the plug |

- On the common header (two rows of five, one gap) the POWER SW pins are the two beside the gap,
  in the gap's row. Your motherboard's manual and the labels on the plug win over this.
- Keep the plug the way it sat. Do not flip it: the LEDs work one way round only.
- The header does not look like this? Push the plug back, close the PC, and stop.

## The light on the board

| Blue light | Means |
|---|---|
| Fast blink | Not set up: no Wi-Fi saved, or no phone paired yet |
| Slow blink | Set up, connecting to Wi-Fi or to ntfy.sh |
| Steady | Ready |

## What the box does, and never does

| | |
|---|---|
| Turn on | Checks the PC first. Presses for 0.3 seconds only if the PC is asleep or not found |
| Force off | Holds for 5 seconds, like a held case button. **Unsaved work is lost** |
| Never | Presses on its own, at a start, a restart, a crash or an update |
| Longest press | 6 seconds. Two separate stops end every press |
| After a turn on | No second turn-on press for 4 minutes, unless the PC was seen on |
| On its own | Rejoins Wi-Fi. Restarts itself when it is stuck, with the relay off |

It keeps the Wi-Fi password and the pairing key in its memory, not encrypted. Whoever takes the
board out of your PC can read them. So can any program on the PC it is plugged into. Before you
give a board away, erase it.

More on safety: [safety.md](safety.md).

## Erase a board

It takes everything off: the program, the Wi-Fi password, the pairing key.

First take the box out of the PC: shut down, power off as in part 4, step 4, take the relay's
wires off the motherboard, and push the case's plug back as in your photo. Then pull all wires off
the board and plug it in by USB, alone:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\find-port.ps1
& "$env:LOCALAPPDATA\Arduino15\packages\esp32\tools\esptool_py\5.3.1\esptool.exe" --chip esp32 --port COM5 erase-flash
```

1. The first line prints the board's port. Write that one in the second, in place of `COM5`.
2. The second erases. The tool came with the ESP32 core.

This was not tried on a board here. The command is from the tool's own help. To use the board
again, flash it as in part 1.

## Tests on the PC

Not needed to build a box. The box's logic is also built for the PC and tested there:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\test-fw.ps1
```

It needs Node and MinGW-w64 `g++` (in `%LOCALAPPDATA%\Programs\mingw64\bin`, or name it in
`$env:RIGWAKE_GXX`). How to get MinGW: [screen.md](screen.md), "Get MinGW". The test touches
neither the box nor the network. More in `wake/firmware/README.md`.
