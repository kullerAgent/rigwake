# RigWake

### Your PC is a strong bull that sleeps all day. Wake it up!

**This is my gift to the community.** I did the long research and the testing, so you can save your
time and still get good quality.

**Free means free.** No subscription. No "Pro" plan. No "your trial ends in 3 days". Your screen
goes straight from your PC to your phone, through nobody's server. Two outside services still do
small jobs, and [the list below](#what-you-need) names them.

**Full remote control.** Set it up with Claude's help. Then do it all from your phone: turn the PC
on, work on it, build serious hardware and software.

**Let the revolution begin.** Please bring your own screwdriver.

![The app on three phones: the PC is off or asleep, then it is starting, then it is on](docs/pictures/app.png)

![A phone on its side. It shows the PC's screen, with the buttons to control it](docs/pictures/screen.png)

This is the real app, with example data. The desktop in the second picture is a drawing. Real ones
are never this clean.

## How it works

1. **You tap the button** on your phone.
2. **A small box inside your PC** gets the message and presses the power button for you.
3. **Your PC wakes up.** You see its screen on your phone. Your taps and your typing go to the PC.

You can't buy the box. You build it from these parts:

![The board, the relay, the jumper wires, and the place on the motherboard marked PWR_SW](docs/pictures/parts.png)

The last photo is inside the PC. The white piece is the plug of the PC case's own cable. On this
PC the power button's place is marked `PWR_SW`. On yours it can look different.

## Read this before you build

**RigWake is a remote control for your PC. Know what that means.**

1. **The phone gets the whole PC.** The lock screen and administrator windows too.
2. **Whoever has your phone has your PC.** You can't block a lost phone from far away. Someone must
   be at the PC.
3. **Whoever controls your site controls your PC.** So use your own site and guard that account.
   Never use another person's copy of the app or the helper.
4. **To use it away from home, you open one port** of your PC to the internet. One rule in the
   router, never "DMZ".
5. **Force off is the same as holding the power button.** Work you did not save is lost.
6. **You open your PC and connect wires at your own risk.**
7. **No outside expert has checked it.** There is no warranty.

More about each one: [docs/safety.md](docs/safety.md).

## What you need

| | |
|---|---|
| Small parts | An ESP32 DevKit V1 board, a 5 V relay module with an H/L jumper, 7 jumper wires, a USB cable, a small plastic box |
| A PC | Windows 10 or 11. To see its screen on the phone, it needs an **NVIDIA** graphics card |
| A phone | **Android with Chrome**. Nobody has tried an iPhone |
| Outside service 1: your site | A place on the internet for the app. The guides use Vercel. A free account should be enough, but nobody has tried it yet |
| Outside service 2: messages | ntfy.sh. Free, no account. It has a daily limit, and the app counts for you |
| Only for away from home | Home internet with its own public address, and a router you can change |

## Build it

Go step by step. If you get stuck, show the guide to Claude and ask.

| Step | What you do | Guide |
|---|---|---|
| Start | Get the files and the tools | [build.md](docs/build.md) |
| 1 | Put the app on your own site | [app.md](docs/app.md), parts 1 and 2 |
| 2 | Put the program on the board. Connect the relay | [box.md](docs/box.md), parts 1 to 3 |
| 3 | Give the box your Wi-Fi. Pair your phone | [app.md](docs/app.md), parts 3 to 6 |
| 4 | Connect the box to the PC's power button | [box.md](docs/box.md), part 4 |
| | **Now your phone turns the PC on.** You can stop here | |
| 5 | See and control the PC's screen | [screen.md](docs/screen.md) |
| 6 | Use it away from home | [away.md](docs/away.md) |

There is nothing ready to download and run. You build the programs yourself, because your own
site's address goes inside them.

## Help

- Something doesn't work: open an issue. Everyone can read it, so leave out your site's address, your
  codes and your keys.
- You found a way to attack it: please tell me in private, see [SECURITY.md](SECURITY.md).
- I am one person and do this in my free time. It was tried on one PC, one phone and one home.

## For the curious

<details>
<summary><b>How the parts talk to each other</b></summary>

```
                        your own site (the app, two small functions)
                           |                      |
  [ phone ] ---- signed messages, by ntfy.sh ---- + ---- [ wake box ] -- relay -- power button
      |                                                                              |
      +=========== the screen, taps and keys: direct and encrypted ============== [ PC ]
```

| Part | Does | Made of |
|---|---|---|
| The wake box | Presses the PC's power button. Tells if the PC is on. Many PCs look the same asleep and off | An ESP32 board and a relay, inside the PC's case |
| The app | One screen: the PC's state, a big button, force off | Plain web pages on your own site, installed from Chrome |
| RigWake Setup | Gives the box your Wi-Fi and pairs the phone | A small Windows program |
| RigWake Screen | Shows the PC's screen on the phone and takes taps and keys, at home and away | A Windows service, written in Rust |

</details>

<details>
<summary><b>What is in this repo, and what looks odd</b></summary>

| Path | Is |
|---|---|
| `wake/app` | The app and its two functions |
| `wake/firmware` | The box's program |
| `wake/screen` | The screen helper |
| `wake/tools` | RigWake Setup, the build scripts, and tools for the desk |
| `tests/wake` | The tests |
| `docs` | The guides |

Some things in it will look odd. They are left as they were built:

- The scripts and comments say "the owner" and "Claude". The owner is you, the person whose PC
  it is. "Claude never runs it" was a rule for the AI. "Tell Claude" means: open an issue.
- Many comments name a design by a path under `docs/superpowers`. Those designs are not
  published. The comments still say why the code is as it is.
- Comments carry the days of the work and the steps it was built in ("stage 2", "step 5").
- `wake/screen/proofs` and `wake/tools/h264-check` are small experiments from the build. Not
  needed.
- `wake/tools/bench.ps1` is a desk tool for the box. Its `on` and `off` press a wired PC's
  power button.
- The box also tries port 8045 on the PC. That belongs to another program of the author's,
  which is not part of RigWake. Harmless.
- The READMEs under `wake/` are the working notes of each part. Where they and the guides in
  `docs` differ, the guides are newer.

</details>

## How it was built

RigWake was built by one person together with Claude, Anthropic's AI, which wrote most of the
code and these guides.

## Licence

MIT, see [LICENSE](LICENSE). What is built in from others: [THIRD-PARTY.md](THIRD-PARTY.md).
