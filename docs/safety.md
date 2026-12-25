# Safety: what protects you, and what is left open

RigWake is a remote control for a PC. This page says plainly what it rests on.

```
  phone  ----------  your site  ----------  ntfy.sh  ----------  wake box, PC
  holds the keys     serves the app         carries messages     hold the keys
                     passes messages on     it can't forge them
```

**No outside expert has checked RigWake.** It was built with an AI and reviewed by AI helpers,
step by step. There is no warranty. Use it only where you can live with that.

## The short list

1. The paired phone holds the PC: its power button, and with RigWake Screen every window, the
   permission prompts, the lock screen and the Timer, which sleeps and wakes the PC.
2. A lost phone **can't be shut out from far away**. Someone must be at the PC. From afar there is
   only a brake: "A lost phone", below.
3. Whoever controls the site that serves your app controls your phone's app, and so the PC.
4. Away from home opens one port of your PC to the internet.
5. Force off is a held power button. Unsaved work is lost.
6. You open your PC and wire its power button at your own risk.

## What protects you

| | How |
|---|---|
| The keys | Made at random when you pair. They live in the box, on the phone and on the PC. None is in this repo |
| Wake commands | Signed with a 256-bit key (HMAC-SHA256). The box refuses a wrong signature, a command older than a minute, and one it has seen |
| Pairing the box | A QR code on the PC's screen, from the box over its USB cable. Never over the network. Hidden from screenshots |
| Pairing the screen | Two steps. The QR code alone shows nothing: a six-digit code must match at the PC, and you click **Matches** there |
| Screen messages | Sealed (AES-256-GCM), the Timer's too. The picture and the input go direct between phone and PC, encrypted, through no company |
| The Timer | Only the paired phone sets it. It can put the PC to sleep, wake it and keep it on for 2 hours after a wake, and nothing more: no shutdown, no restart, nothing shown or typed |
| Two ticks at the PC | **Allow control** and **Allow away from home**. Giving one asks in a window that a normal program can't click |
| The stop key | Ctrl+Alt+Backspace at the PC ends control at once. If Windows won't give the helper that key, control is never given |
| Away | No answer to strangers on the port. A six-digit away code, with few tries. An end time, if you pick one. The lock at the end |
| The relay | The box presses for 0.3 seconds, or 5 for force off, never longer than 6. It never presses on a start or a crash |
| The helper's keys | In a folder only the system and administrators can read. The helper won't run if that folder is opened up |
| The fence | A check at every build. It reads the built program and stops if it holds calls it must not have, or another site's address |

Nothing here rests on the code being secret. Knowing the code does not help without a key.

The development build has a fixed key that is public on purpose. It shows a test pattern only,
on your own PC only, and the installed build does not take that key.

## What is left open

| Risk | What it means | What helps |
|---|---|---|
| An unlocked phone in the wrong hands | The wake app asks for nothing: they can turn the PC on, force it off and set the Timer. At home, two taps give them the whole PC | A screen lock on the phone. Untick **Allow control** when you don't use it. That does not stop the Timer. **Unpair screen** in Setup does, and **Stop RigWake Screen** for as long as it is off. A restart of the PC turns it on again |
| **Unlock** on the phone | The PC is locked and **Allow control** is ticked: a paired phone that only watches can have the PC press Ctrl, and Space if that did nothing. Windows' PIN box then shows, and it is what keeps the PC shut | A PIN or a password on the Windows account, and not the phone's own PIN. Untick **Allow control** when you don't use it |
| A lost phone, away | They can still turn the PC on, force it off and set the Timer. The screen: not with **Allow away from home** unticked. Ticked, they need the away code | Pick 1 day or 1 week. Don't keep the code with the phone |
| No shut-out from far away | There is no button for it | See "A lost phone" below |
| The site that serves the app | Whoever can deploy to it can change the app on your phone: take the wake key, take control when you open it, read the away code as you type | Your own site. A strong password and two-step sign-in on the host and on its mail account. No automatic deploys |
| ntfy.sh | It sees the channel names, the times, "on" and "off" in the clear, and the internet address of your home and of your phone. It can drop messages. It can't forge them | Nothing. It is a free service: it can go away or change its rules |
| Your host | It sees the phone's address, the times, and with away the home's address | As above |
| Someone who learns a channel name | Can see when the PC is on, and send junk that gets in the way. Can't control | A new pairing makes new names |
| Someone on your home network | Can't watch or control without the key. Their packets can reach the helper while a session runs | A guest network for guests |
| Someone on the internet | Gets no answer on the away port. Can flood your line, as without RigWake | Allow away only when needed |
| A fault in the helper or its libraries | The helper runs as the system. A fault that can be reached from the network would give full rights | Keep it up to date. Nothing updates itself. Each fix is a release here: to get a word from GitHub, press **Watch** on the repo's page, then **Custom**, and tick **Releases**. Report faults: [SECURITY.md](../SECURITY.md) |
| A program already on the PC | One that runs as you can end control. It can change the source, the scripts or the built program before you install it. Over the box's USB cable it can pair the box anew, read the Wi-Fi password and the wake key out of it, or put another program on it | A clean PC. Had a bad program on it? Clean the PC first. Then erase the box ([box.md](box.md)), flash it, change the Wi-Fi password and pair again |
| Someone at the PC | Can untick, stop, or pair their own phone. During away control the monitor shows what you do. For 2 hours after a wake time the PC doesn't sleep by itself, so one left unlocked stays open | The lock at the end. **Lock PC**. Win+L when you leave. Keep Windows' sign-in after sleep on |
| Whoever once had control | Had the whole PC, and could have left anything behind | Pair again, and look the PC over |
| The box taken out of the PC | The Wi-Fi password and the wake key can be read from its memory | Erase it before you give it away: [box.md](box.md), "Erase a board" |
| Passwords typed on the phone | The phone's keyboard may learn them, except on Windows' own screens | A keyboard you trust |
| A wrong press | If the box can't find a running PC on the network, a tap presses its button | The power button set to Sleep: [box.md](box.md), part 4 |
| Antivirus | A service that sends the screen and takes input looks like a remote-access tool, because it is one. The program is not signed | Don't switch protection off for it. You built it: compare its hash, [screen.md](screen.md), "More" |
| The app's relay | It has no sign-in. A script can use up its 30 messages a minute, and your taps wait. It can't forge anything | A rate rule at your host |

## A lost phone

| Where you are | Do |
|---|---|
| At the PC, screen | Setup, **Unpair screen**. The phone is out within seconds |
| At the PC, and it goes back to sleep after each wake | The lost phone can do that with the Timer. Pull the network cable or switch the Wi-Fi off, then Setup, **Unpair screen** |
| At the PC, wake box | Setup, **Pair phone…**, **OK**. The old phone is out the moment the new code is made |
| Not at the PC | Ask someone there: untick **Allow away from home**, or switch the PC off and pull the box's USB cable |
| Anywhere | Lock or wipe the phone with the phone maker's own service |
| Nobody at the PC | A brake, not a lock: take your site offline at your host. Pause the project, don't delete it. The app then can't start the PC, force it off, set the Timer or open the screen anew. Times already set go on |

**What the brake does not stop:** a screen that is already open, and someone skilled who gets into
the phone, copies the wake key and sends without the app. Back home, do the first two rows, then put
the site back. The brake was not tried here, and hosts differ in how they pause a site.

## What each part can reach

| Part | Talks to | Listens on |
|---|---|---|
| The wake box | ntfy.sh and two time servers, outgoing only. At home it looks for the PC: it asks around on the network, pings the PC and tries its port 8045 | Nothing. No router rule is needed for it |
| The app | Your site and ntfy.sh. The PC, direct, while you see its screen | Nothing but that direct link |
| Your site's two functions | ntfy.sh | Take only messages of the right form. They log nothing and need no secret |
| The helper, at home | ntfy.sh, outgoing. The phone, direct | A UDP port for the home network, only while a session runs |
| The helper, away | ntfy.sh and your site, outgoing. The phone, direct | One UDP port, only for a session the paired phone started |

## Built by one person, with an AI

Every build step had one security review, by an AI helper. Some fixes made after a review were
not reviewed again. It was tried on one PC, one phone and one home. Read the code before you
trust it, and report what you find: [SECURITY.md](../SECURITY.md).
