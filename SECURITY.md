# Security

RigWake gives a phone the power button of a PC, and with RigWake Screen its screen, mouse and
keyboard. A fault here can cost someone their PC. Please report one in private.

## Report a fault

1. Open this repo's **Security** tab on GitHub.
2. Press **Report a vulnerability**.
3. Say what you found, how to see it, and which part: the box, the app, Setup or the helper.

The report is private. No email is needed. Please open no public issue for a fault that could
be used against someone.

No such button? Then open an issue that says only that you found something, and not what.

## What counts

| A fault | Not a fault |
|---|---|
| Waking, stopping, watching or controlling a PC without its pairing key | What a person with the paired phone, or with the PC itself, can do |
| Reading a key or a pairing code from where it should not be | What the site that serves your own app can do. That is by design, see [docs/safety.md](docs/safety.md) |
| A way past the stop key, the lock, or the limits on the relay | ntfy.sh or your host being down |
| The helper answering a stranger on the away port | Anything [docs/safety.md](docs/safety.md) lists as left open |

Not sure which it is? Report it.

## What happens next

- One person keeps this project, in spare time. There is no promised answer time.
- A fault that is real gets fixed in the newest version. Older versions get no fixes.
- After the fix, the fault is described in public. You are named if you want to be.

## Which version gets fixes

Only the newest commit on the main branch. There are no built programs to update: you build
your own, so pull, build and install again after a fix.

Each fix gets a release that says what changed. To hear of it, press **Watch** on the repo's page,
then **Custom**, and tick **Releases**.

## Know this before you build

No outside expert has checked RigWake. Read [docs/safety.md](docs/safety.md) first.
