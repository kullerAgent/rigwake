# RigWake app: the code

The phone side of RigWake: a web app, installed from Chrome on Android. **To host it and pair
a phone, read `docs/app.md`.** This page is for someone who works on the code.

It has two pages. The wake page turns the PC on, forces it off, and shows whether it's On,
Asleep, or Off or asleep (a PC that's silent on Wi-Fi in sleep can't be told from one that's
off). The Screen page shows the PC's screen and controls it.

```
  sends:    the page --> its own site, /api/relay --> ntfy.sh --> wake box, or the helper
  listens:  the page <------------------------------- ntfy.sh
```

ntfy.sh refuses messages that a web page of another site publishes. So the pages send through
their own site's relay, and listen at ntfy.sh directly. Every wake message is signed and every
Screen message is sealed. The picture and the input go straight between phone and PC.

Plain HTML, CSS and JavaScript modules: no framework, no build step.

| File | What it does |
|---|---|
| `index.html` | The wake page's three screens: main, pair, scanner; and the info sheet. |
| `app.css` | The "Pilot Light" look and its motion. Still under reduced motion. |
| `logic.js` | Pure logic: pairing codes, signing, which statuses to show, what the screen says, when to ask, the daily caps. |
| `ui.js` | What the user sees and touches: the status text, the big button, the force-off hold, haptics. |
| `app.js` | Listening at ntfy.sh, sending through the relay, the clock, storage and the pairing scanner. |
| `view-link.js` | Lets **View screen** start the picture in one tap. |
| `timer.js` | The Timer's pure logic: its messages, the next time, what the pill and the sheet say. |
| `timer-link.js`, `timer-ui.js` | Its sealed messages to the helper on the PC, over the Screen page's pairing; and the pill and the sheet. |
| `screen.html`, `screen.css` | The Screen page. |
| `screen-logic.js`, `screen-view.js`, `screen-input.js` | Its pure logic: the sealed messages, what the page says, the typing and the touches. |
| `screen-ui.js`, `screen.js` | What the user sees and touches there, and the connection to the PC. |
| `api/relay.js` | Runs on the site. Passes a message of the right form on to ntfy.sh, at most 30 a minute. |
| `api/outside.js` | Runs on the site. Tells the PC's helper the address it called from, for away from home. |
| `sw.js` | Keeps the app shell for offline opens (network first, the kept copy after 3 s). Never touches ntfy. |
| `manifest.webmanifest`, `icons/` | Install. `wake/tools/make-icons.ps1` draws the icons. |
| `fonts/` | Doto and Martian Mono (SIL OFL 1.1, licenses beside them). |
| `vercel.json` | Headers: CSP, camera only for this site, no referrer, no-index. And the time limit of the two functions. |

## Run it locally

```powershell
node wake/tools/serve-app.mjs
```

Then open `http://127.0.0.1:5178/`. It serves on this PC only, with the `vercel.json`
headers. `/?demo` swaps in `wake/tools/app-demo/demo.js`, which steps through every
state with no wake box and no ntfy. `/?demo&look=timer` opens on the Timer's sheet, for a
picture. The demo and the server are never deployed.

## Tests

```powershell
node --test "tests/wake/*.test.mjs" "tests/wake/screen-page/*.test.mjs"
```

The second folder holds the Screen page's own.

## Deploy

Only this folder is deployed, to a Vercel project of your own. Give the project a random
name: with no-index the address then isn't easy to find (the pairing key is the real
lock). With the Vercel CLI signed in:

```powershell
$env:VERCEL_ORG_ID = '<team id>'; $env:VERCEL_PROJECT_ID = '<project id>'
vercel.cmd deploy --cwd wake/app --prod --yes
```

The two ids keep the CLI from writing a `.vercel` folder into the repo, and
`.vercelignore` keeps this README off the site.

## The site's address

The site's address is written in no file of the repo. It has one place:
`wake/site-address.txt`, which git does not keep. Copy `wake/site-address.example.txt`
to that name and write your own site's address in it:

```
https://your-site.example
```

One line: `https://` and the host name, nothing else (no `/` at the end, no path, no
port). Save it as plain text, UTF-8 without a byte order mark. Write it in an editor:
Windows PowerShell's `>` writes another encoding, with a mark.

Two programs read the file when they are built. RigWake Setup shows the address as a QR
code, and the screen helper asks the site's own function for the PC's outside address.
A text that is not of that form stops both builds with one line. So does the example's
own address, left as it is. Without the file the tests and the development builds are
still made, with a stand-in address at a name no one can hold; the builds you hand out
or install (Setup's Release build, the helper's installed build) stop and name the file
to make. If the address changes, change the file and build both again. Pair the phone at the
new address and take the old app off it, and only then delete the old project: someone else
could take its name, and the old app would open their page.

One difference: a file saved with a byte order mark stops the helper's build and not
Setup's, which reads past the mark and takes the same address. Save it again without
the mark.

The helper's built program is checked too (`screen.ps1 build`, `fence` and `check`):
it must hold the address of the file in this folder, so those three need the file.
