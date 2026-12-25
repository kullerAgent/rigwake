# Build your own RigWake: the whole way

One page, in order. Each step points to the guide that has the details.

```
  1 host the app --> 2 flash the box --> 3 set up and pair --> 4 wire it into the PC
                                                                       |
                         6 away from home <-- 5 the screen helper <----+
```

Steps 1 to 4 give you the wake part: turn the PC on, see its state, force it off.
Steps 5 and 6 are optional. Step 5 also works without a wake box.

**Read [safety.md](safety.md) first.** This gives a phone control of a PC.

## What you need

| For | Need |
|---|---|
| The box | An ESP32 DevKit V1 board, a 5 V one-relay module with an H/L jumper, 7 jumper wires, a USB cable, a small plastic box |
| The site | A Vercel account |
| The phone | Android with Chrome |
| The home | Wi-Fi with a 2.4 GHz band. Home internet |
| The PC | Windows 10 or 11. A free rear USB port that has power while the PC is off |
| Tools, wake part | Git, arduino-cli, Node (24 was used), the Vercel CLI, the .NET 10 SDK |
| For the screen | An NVIDIA graphics card on the main monitor. Rust, MinGW-w64 |
| For the tests | MinGW-w64, also for the box's test |
| For away | A home line with a public IPv4 address of its own. A router you can set |

Git, Node and the .NET 10 SDK each have an installer on their own site: `git-scm.com`, `nodejs.org`,
`dotnet.microsoft.com`. After it, open a new PowerShell window. The guides say how to get the rest.

Tried on one Windows 11 PC, one phone and one home. Not tried: Windows 10, a free Vercel account,
an iPhone, another board, another host, another graphics card.

**How far these guides are checked:** an AI helper that did not know the project followed them
once, on the author's PC, with every tool already there. It built all three programs and ran the
tests. It only read the rest: getting the tools, hosting, flashing, wiring, pairing, installing,
the router. Where it got stuck, the words were changed after. Stuck somewhere? Open an issue.

**Everyone can read an issue.** Leave out your site's address, your home's address and port, channel
names, codes, keys and the Wi-Fi password. Show none of the keys and codes to an AI either.

## Get the source

1. On this repo's page press **Code** and copy the HTTPS address.
2. In PowerShell, in the folder you want it in: `git clone <the address>`, then `cd rigwake`.

Type every command of these guides in that folder, "the repo's folder".

| In PowerShell | Mind |
|---|---|
| A script (`.ps1`) | A new Windows refuses to run one: "running scripts is disabled on this system". So start each the long way: `powershell -NoProfile -ExecutionPolicy Bypass -File <the script>`. That lets this one script run, this one time |
| `npm` and `vercel` | Refused the same way. Type `npm.cmd` and `vercel.cmd` |
| An administrator's window | Right-click Start, **Terminal (Admin)** or **PowerShell (Admin)**. It opens in another folder. First go to the repo's: `cd "C:\path\to\rigwake"` |

## The steps

| # | Do | Guide | Good |
|---|---|---|---|
| 1 | Host the app on your own site. Write its address in `wake/site-address.txt` | [app.md](app.md), parts 1 and 2 | The site shows the **Pair** screen |
| 2 | Flash the board. Wire the relay to it. Run the desk test | [box.md](box.md), parts 1 to 3 | `selftest pass 14/14`. No click at plug-in |
| 3 | Build RigWake Setup. Give the box your Wi-Fi. Add the ping rule. Install the app on the phone and pair | [app.md](app.md), parts 3 to 6 | The app says **On**. The box's light is steady |
| 4 | Set the power button to Sleep. Wire the relay beside the case's power button | [box.md](box.md), part 4 | The app starts the PC from off |
| 5 | Build and install the screen helper. Pair the phone with it | [screen.md](screen.md) | The phone shows the PC's screen |
| 6 | One rule in the router. Tick **Allow away from home** | [away.md](away.md) | The picture starts on mobile data |

## Where each step can hurt

| Step | Mind |
|---|---|
| 1 | Whoever controls that site controls your phone's app. Your own account, two-step sign-in |
| 2 | A relay that clicks at plug-in would later press your power button. Do not go on |
| 3 | The pairing code is the key. Don't photograph or share it |
| 4 | Power supply off before you touch the motherboard. Force off loses unsaved work |
| 5 | The phone then holds the whole PC. Ctrl+Alt+Backspace at the PC ends its control |
| 6 | One rule, one port, UDP. Never "DMZ" |

## Check your work

```powershell
node --test "tests/wake/*.test.mjs" "tests/wake/screen-page/*.test.mjs"
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\test-fw.ps1
dotnet test tests\wake\RigWakeSetup.Tests
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\screen.ps1 test
powershell -NoProfile -ExecutionPolicy Bypass -File wake\tools\screen.ps1 check
```

| Line | Tests | Needs | Took |
|---|---|---|---|
| 1 | The app and the tools | Node | 1 minute |
| 2 | The box's logic | Node, MinGW-w64 | 1 minute |
| 3 | RigWake Setup | The .NET 10 SDK. Fetches its test packages the first time | Under a minute |
| 4 | The helper | Rust, MinGW-w64 and the libraries ([screen.md](screen.md), steps 1 and 2), Node, the .NET 10 SDK | 3 minutes |
| 5 | The installed helper, read and never run | Step 5 done | Not timed |

Good: none fails. A few are skipped or ignored, that is meant. All of them run on your PC alone.
None touches the box, ntfy.sh or your site.

## Later

| | |
|---|---|
| A new phone | Pair again, both parts. The old phone stops |
| A lost phone | [safety.md](safety.md), "A lost phone" |
| New Wi-Fi | Setup, step 2 again |
| An update | `git pull`. Then deploy ([app.md](app.md), part 1, step 4), build Setup, flash ([box.md](box.md), part 1, lines 1 and 2), and for the screen steps 2, 4 and 5 of [screen.md](screen.md). Pairings stay |

**To give it up:**

1. Delete the router's rule, if you made one.
2. Take the helper off: [screen.md](screen.md), "Take it off".
3. Take the ping rule away, in an administrator's window:
   `powershell -NoProfile -ExecutionPolicy Bypass -File wake\scripts\remove-ping.ps1`
4. Take the box out of the PC and erase it: [box.md](box.md), "Erase a board".
5. Take the app off the phone, with its data. Then delete the project at your host. In that order:
   someone else could take the name, and an app left on the phone would open their page.
