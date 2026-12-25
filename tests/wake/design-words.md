# The designs' words and numbers

The page's texts, times and limits were fixed in design papers before the code was written. Those
papers are not in the public repo. This file holds the lines the tests check the code against,
word for word as the designs have them, one to a line. Change one here only when the design
changes: the tests then fail until the code says the same.

Read by `design-words.mjs`, for `screen-view.test.mjs` and `screen-install-script.test.mjs`.

## Stage 1

```
"No internet."
"No more screen sessions today. The wake button still works."
"The message service's daily limit is used up. Try again tomorrow."
"Too many messages just now. Try again in a minute."
"Couldn't reach the message service. Check the internet connection."
"No answer from the PC. It may be asleep, or the screen helper isn't running."
"The PC can't start the picture: no supported graphics card encoder."
"The PC hit a problem starting the picture."
"Couldn't start: this phone's reply is too large to send."
"Couldn't link to the PC. Is the phone on the home Wi-Fi?"
"Linked, but no picture arrived."
"The picture stopped."
"The link dropped."
"Pair this phone with your PC's screen"
"Asking the PC…"
"Linking…"
"Reconnecting…"
"The PC is locked"
"Windows is asking for permission at the PC"
"No picture from the PC right now."
"Resuming…"
Hint: allow-screen.ps1 must have been run once on the PC.
where to find the code: RigWake Setup → Screen → Pair screen…
| stopped | helper | **Stop watching** in the tray. | "Stopped at the PC."
| quit | helper | The helper is closing. | "The screen helper was closed."
| replaced | helper | A newer start was accepted. | "Viewing started somewhere else."
| unpaired | helper | The pairing was replaced or removed. | "This phone is no longer paired"
| hidden | helper | 60 s after pause with no resume. | "Paused too long."
| error | helper | The encoder couldn't be set up once the answer was in, or failed later and couldn't be restarted. Sent as soon as the link is up. | "The PC hit a problem with the picture."
| expired | helper | From helper 0.2.0: the pairing died before a bond (its 10 minutes, tries or starts were used up). See the stage 2 design, "The 10-minute window". | "Pairing ran out. Pair again at the PC."
| Page | its ntfy stream to open, before publishing start | 5 s | "Couldn't reach the message service" |
| Page | the offer or no, after publishing start | 8 s | "No answer from the PC" |
| Page | the link, after publishing answer | 10 s | "Couldn't link to the PC" |
| Page | once linked: the first frame, or a state other than live | 5 s | "Linked, but no picture arrived" |
| Page | a frame, while the helper's state is live, the page is visible and the link is not silent | 20 s | "The picture stopped" |
| Both | anything at all from the other side, once linked, in every state | 20 s |
| Helper | resume, after pause | 60 s |
no frame has arrived for 700 ms
Pinch from 1× to 4× around the fingers
Double-tap switches between the whole desktop and 2× at that point
Of the last ten exchanges it trusts the one with the shortest round trip.
For example 1080p · 60 fps · 38 ms · 24 Mb/s.
```

## Stage 2

```
"The PC's screen helper is older than this app. Update it at the PC."
"This PC is already paired with a phone. Pair again at the PC."
"Pairing wasn't finished. Try again."
"Unlock the PC, then try again."
"The PC couldn't check this phone. Try again; if it repeats, pair again at the PC."
"The PC couldn't show the code."
"The PC said the codes differ. Pair again at the PC."
"Nobody confirmed at the PC. Try again."
"The PC hit a problem. Try again."
"Something else answered in the PC's place. Pair again at the PC."
"Pairing wasn't finished on this phone. Pair again at the PC."
"Pairing couldn't be saved on this phone. Pair again at the PC."
"Control is off."
"Control turned off while the app was in the background."
"Control was stopped at the PC."
"Allow control was unticked at the PC."
"Control ended when the PC was locked."
"Control stopped. Tap Control to carry on."
"No answer from the PC about control."
"Control couldn't start. Try again."
"Control is switched off at the PC. Right-click the RigWake screen icon by the PC's clock and tick Allow control."
"Control can't start: another program on the PC has taken Ctrl+Alt+Backspace, the stop key."
"The screen helper on the PC can't do control yet. Install the new one."
"Control was never set up for this pairing. Pair again: RigWake Setup → Screen → Pair screen…"
"Too many tries. Wait a minute."
"The screen helper on the PC was started as administrator, so control is off. Quit it at the PC and start it normally."
"Control can't start: the PC's screen size doesn't add up. The PC's log says more."
"Asking the PC…"
"You're in control."
"Pad: the whole screen is a touchpad."
"Touch: tap where you want to click."
"Waiting for the PC…"
"This window runs as admin. Use it at the PC."
"The click missed its place and wasn't sent. Try again."
"No window on the PC has the keyboard. Tap one first."
"RigWake's own windows can't be used from the phone."
"Too much at once. The PC dropped some input."
"The PC refused that input."
"The PC let go of what was held."
"A key may be stuck at the PC. Press and release it there."
"No key for "é" on the PC's keyboard."
"One more step at the PC: compare a 6-digit code."
"If more than 10 minutes passed since the scan, pair again at the PC."
"If you clicked Matches a moment ago and this phone still can't finish, pair again at the PC."
"If the PC's helper was updated, pair again: RigWake Setup → Screen → Pair screen…"
"Finishing pairing…"
"Check this code at the PC"
"If the PC shows the same code, click Matches there."
"Did the PC show 482 913, and did you click Matches there?"
"Saving…"
"Pairing is finished."
- bond_no reasons, ten: window (too late), bonded (a bond exists), tries, locked (the PC isn't showing the desktop), busy (a bond is already running in this session, or a grant is live or being set up), bad (the commitment didn't fit), timeout (20 s without bond_open, or 2 minutes at the code window), mismatch, nohide (Windows wouldn't hide the code window, so no code was shown), error (anything else: the bond file couldn't be written, the link's fingerprints couldn't be read). Each has its words on the phone
```

## Stage 3

```
"Couldn't link to the PC from this network."
"Couldn't link to the PC. Allow away from home is not ticked at the PC."
"The session ended. Nobody answered."
"Wrong code."
"Still there?"
"Full quality can use up to 18 GB an hour on mobile data."
```

## Stage 3, step 2

```
"Away from home was switched off at the PC."
"3 wrong codes were tried since you last connected."
```

## Full access

```
- **Name** `RigWakeScreen`, shown as "RigWake Screen".
Its description says what it is: "Lets the paired phone see and control this PC at home. Stop this service to switch RigWake Screen off."
"Now pair the phone once more: RigWake Setup, Pair screen…"
"Windows asks for permission"
"Lock screen"
"Sign-in screen"
"Windows is locked. Tap Control to type your PIN."
"Control can't go on here: the stop key can't be set on this screen."
```

## Full access, step 2

```
"The PC did not lock."
```

## Full access, step 3

```
"Windows is locked. Tap Control to type your PIN."
"Control can't go on here yet: press Ctrl+Alt+Backspace once on this screen at the PC."
```

## Unlock and the end lock

```
"Could not open the lock"
"This PC won't lock when you leave. Tap Lock PC to lock it."
```
