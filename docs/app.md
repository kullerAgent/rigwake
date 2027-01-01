# The app: host it, set up the box, pair the phone

The app is a small web page that you host yourself. The phone installs it from Chrome.

```
  phone --> your site /api/relay --> ntfy.sh --> wake box     (turn on, force off, check)
  phone <-------------------------- ntfy.sh <-- wake box     (on, asleep, off)
```

Every message is signed with a key that only the box and the phone hold. They are signed, not
hidden: ntfy.sh and your host can read "on" and "off", and can't forge them.

**Host your own copy. Never pair with an app someone else hosts.** Whoever controls the site
controls the code on your phone, and with it your PC. Guard that hosting account with a strong
password and two-step sign-in.

## You need

| | |
|---|---|
| A host | A Vercel account. A free one is expected to do; that was not tried |
| On the PC | The source ([build.md](build.md), "Get the source"), Node, the Vercel CLI, the .NET 10 SDK |
| The phone | Android with Chrome. iPhone was not tried, and its browsers likely can't scan the pairing code |
| The box | Only from part 4 on: flashed and on the PC's USB, [box.md](box.md), parts 1 to 3 |
| Wi-Fi | A 2.4 GHz band, with "client isolation" off. The box and the PC on the same home network |

## 1. Host the app

1. Get the CLI and sign in: `npm.cmd i -g vercel`, then `vercel.cmd login`.
2. Make a project with a random name: `vercel.cmd project add your-random-name`.
3. Read the project's id and your team's id from Vercel's settings pages (each has a General page).
4. Deploy, from the repo's folder:

```powershell
$env:VERCEL_ORG_ID = '<team id>'; $env:VERCEL_PROJECT_ID = '<project id>'
vercel.cmd deploy --cwd wake/app --prod --yes
```

5. Find your site's address: the short one, `https://your-random-name.vercel.app`. The project's
   page at Vercel shows it under **Domains**.
6. Open it in a private window. Good: the **Pair** screen shows, with no sign-in asked.

- The `.cmd`: a new Windows refuses the bare `npm` and `vercel` in PowerShell ("running scripts
  is disabled on this system").
- The CLI may also print a longer address. That one is for this one deploy. Don't use it.
- A sign-in is asked at the short address? Look in the project's settings under **Deployment
  Protection**. The phone and the PC must reach the site without one.
- What Vercel prints and shows is from general knowledge here. It may have moved.
- Only the folder `wake/app` goes up. There is no build step and no setting, key or secret.
- The random name: the site asks search engines not to list it, so it is hard to find. That is
  no lock. The pairing key is the lock.
- The two ids keep the CLI from writing its own folder into the repo.
- Another host was not tried. It would have to run the two small functions in `wake/app/api`
  and set the headers of `wake/app/vercel.json`. Plain file hosting is not enough.

## 2. Write the site's address down

1. Copy `wake/site-address.example.txt` to `wake/site-address.txt`.
2. Put your site's address in it, as one line: `https://your-random-name.vercel.app`

- Small letters. Nothing after the host name: no `/`, no path, no port.
- Save it as plain UTF-8 text from an editor, not with PowerShell's `>`.
- Git does not keep this file. Setup and the screen helper read it when they are built.

## 3. Build RigWake Setup

```powershell
dotnet build -c Release wake\tools\RigWakeSetup
wake\tools\RigWakeSetup\bin\Release\net10.0-windows\RigWakeSetup.exe
```

The first build fetches two packages (QRCoder, System.IO.Ports). Without the address file it
stops and names the file to make.

Run Setup **on the PC you want to wake**, on its normal network, with any VPN off.

## 4. Set up the box

**Is this PC on Wi-Fi? First** turn **Random hardware addresses** off for your home network:
Settings, Network and internet, Wi-Fi, your network's properties. The box learns the PC's address
at **2. Wi-Fi** below, and a random one can change. No such switch there: nothing to do.

| In Setup | Do | Good |
|---|---|---|
| **1. Find the wake box** | **Refresh**, then **Connect** | "Wake box 0.2.1" and three lines on its state |
| **2. Wi-Fi** | **Find networks**, pick yours, type the password, **Connect the box to Wi-Fi** | "Connected. The box uses this network from now on, and looks for this PC on its ... adapter." |

- Read the adapter's name in that last line. It must be the one this PC uses at home. A wrong
  one means the box looks for the wrong PC.
- Changed the PC's network, its adapter or that switch later? Do **2. Wi-Fi** again.
- Setup picks the box's port by its CP210x chip. With another chip, pick the port from the list.
- Only one program can hold the box's port. Close Setup before you use `box.ps1` or `fw.ps1`.

## 5. Let the PC answer the box's ping

In PowerShell **as administrator**. That window opens in another folder, so go to the repo's first:

```powershell
cd "C:\path\to\rigwake"
powershell -NoProfile -ExecutionPolicy Bypass -File wake\scripts\allow-ping.ps1
```

It adds one Windows Firewall rule, "RigWake ping": ping, only from the network the PC is on. That is
any network it joins, not just your home's. An awake PC then answers the box and a sleeping one
does not. Without it the app says "Can't check the PC" and never "On". To take the rule away, run
`wake\scripts\remove-ping.ps1` the same way.

## 6. Get the app and pair

| In Setup, **3. Phone** | On the phone |
|---|---|
| **Get the app…** shows a QR code | Scan it with the camera. In Chrome's menu: **Add to Home screen**, then **Install** |
| **Pair phone…**, then **OK** | Open RigWake, tap **Scan code**, allow the camera, point at the code |

- Good: the phone buzzes and shows the main screen. The box's blue light turns steady.
- The installed app fills the whole screen and hides the clock and the battery. Swipe down from the
  top to see them.
- The pairing code is the key. **Don't photograph or share it.** Its window closes after 2
  minutes, and screenshots and recorders see it blank.
- One phone at a time. A new pairing stops the old phone at once.
- The phone's clock must be right to the minute, or the box ignores it.

## First test

Wire the box into the PC first ([box.md](box.md), part 4). Save your work: the test
shuts the PC down, sleeps it and forces it off.

| # | Do | Good |
|---|---|---|
| 1 | Shut the PC down. Open RigWake | "Off or asleep" |
| 2 | Tap the big button | "Checking the PC…", a click, "Starting…", then "On" within 2 minutes |
| 3 | Put the PC to sleep. Wait a minute, open RigWake | "Off or asleep", or "Asleep" |
| 4 | Tap the big button | The PC wakes. "On" |
| 5 | Tap it again | A shake. Still "On", no press |
| 6 | Hold **Hold to force off** for 2 seconds | "Turning off…", the PC stops after about 5 seconds |
| 7 | Phone on mobile data: rows 2 and 4 again | The same |

**Force off is a held power button. Unsaved work is lost.** On a PC that is already off, the
hold may start it.

## What the app says

| It says | Means |
|---|---|
| On | The PC answers the box's ping |
| Asleep | The PC sleeps and its network card still answers |
| Off or asleep | The box can't find the PC on the home network. Many PCs are silent in sleep |
| Can't check the PC | The box can't tell. Most often the ping rule of part 5 is missing |
| Wake box not answering | The box has no power or no Wi-Fi, or the phone's clock is wrong |
| No internet | The phone is offline, or your site or ntfy.sh refused |
| Didn't start | The box pressed, and the PC was not seen on within 2 minutes |

**"Off or asleep" while the PC is running? Don't tap. Fix it first.** The box is looking for
the wrong adapter, or it can't reach the PC (a guest network, client isolation). A tap would
press the button of a running PC. That is why the power button is set to Sleep.

## The Timer

**Timer**, beside **View screen**, has the PC sleep and wake at set times. It needs the app paired
with the wake box (part 6), RigWake Screen 0.7.0 or newer on the PC and a finished screen pairing
([screen.md](screen.md)).

**New, and not proven yet.** Its tests pass and the PC takes the times from the phone. A real sleep
and wake by it has not been seen yet. Try it once while you are at home before you rely on it.

| In its sheet | Does |
|---|---|
| **Sleep in** | Once, in 30 minutes, 1 hour or 2. **Other** takes any number of minutes from 1 to 1439 (1 becomes 90 seconds). Tap the time to pick another, up to 24 hours ahead |
| **Sleep at**, **Wake at** | Every week on the days you pick. Tap the time to change it |

- The PC keeps the times itself. It needs the phone only when you change them.
- Change them while the PC is on. A sleeping PC can't hear the phone.
- **The PC sleeps on time also with someone at its keyboard, with no warning.** Open work stays in
  memory. While the phone shows the screen, a sleep waits for the end. After 2 hours it is skipped.
- A sleep set for the last 2 minutes before a wake is skipped.
- It wakes the PC from sleep, not from off, and only if Windows' power plan allows wake timers.
- It keeps the PC on for 2 hours after a wake time, also if the PC was already on. The display may
  stay dark. After that Windows' own sleep settings count again.
- **Leaving the PC in those 2 hours? Lock it (Win+L).** It doesn't sleep by itself then. And keep
  Windows' sign-in after sleep on, so a PC that wakes with nobody there asks for it.
- Only the paired phone can set it. **Clear the timer** in the tray icon's menu switches it all off.
- Its messages are sealed: ntfy.sh and your host can't read the times.

## Limits

| | |
|---|---|
| Messages | The phone sends at most 100 a day, the box 120. "Sent today" is in the app's info sheet (tap **RigWake**). The Timer and the Screen page share 100 more. The day ends at midnight UTC |
| ntfy.sh | A free public service with its own daily limits, shared by address. When it refuses, the app waits a minute |
| Needs | Your home internet, your site and ntfy.sh, all three. The case button always works |
| One box | One PC and one phone |

## A lost phone

There is **no way to shut a phone out from far away.**

- At the PC: Setup, **Pair phone…**, **OK**. The old phone is out the moment the new code is made.
- Not at the PC: have someone pull the box's USB cable.
- Nobody there: take your site offline at your host. That is a brake, not a lock. What it stops and
  what not: [safety.md](safety.md), "A lost phone".
- An unlocked paired phone can turn the PC on, force it off and set the Timer, from anywhere. Keep
  a screen lock on the phone.

## Look at the app without a box

```powershell
node wake/tools/serve-app.mjs
```

Then open `http://127.0.0.1:5178/?demo`. It steps through every state, on this PC only, with no
box and no ntfy.sh. The app's tests: [build.md](build.md), "Check your work".
