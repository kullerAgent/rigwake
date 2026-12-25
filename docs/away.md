# Away from home

The phone reaches the PC from outside through one rule in your home router.

```
  phone on mobile data
          |
       internet
          |
  [ home router ] -- one rule: UDP, one port --> [ the PC ] RigWake Screen
```

**This opens one port of your PC to the internet.** One rule, never "DMZ" or "exposed host".
Allow it only for as long as you need it.

## Your home line needs

| | |
|---|---|
| A public IPv4 address of its own | If your provider shares one address among customers, no rule can work, and RigWake has no other way in |
| A router you can set | One port rule. Two routers in a row: the same rule on both |
| Windows' firewall on | And the home network marked Private |
| RigWake Screen | Installed and paired: [screen.md](screen.md) |

How to tell a shared address: compare the "Internet" address on your router's page with what
an address-lookup page shows you. If they differ, it is shared.

The address may change from day to day. That is fine: the helper asks your own site for it at
each start. No name service is needed.

## Steps

| # | Do | Good |
|---|---|---|
| 1 | Note the port and the address in the last lines of `screen.ps1 install` | `screen.ps1 port`, in an administrator's window, shows them again |
| 2 | Set the router: [wake/screen-away-router.md](wake/screen-away-router.md) | Exactly one rule for RigWake |
| 3 | At the PC: lock it, press Ctrl+Alt+Backspace once on the lock screen | The phone can then type your PIN there |
| 4 | Tray icon, **Allow away from home**. Pick **1 day** or **1 week** | It shows a six-digit away code, once |
| 5 | Write the code down, not on the phone | |
| 6 | Try it before you leave: phone Wi-Fi off, **View screen**, type the code | The picture starts |

- Each `screen.ps1` line is short for a longer one, and an administrator's window opens in another
  folder: [screen.md](screen.md), "Build and install".
- You type the away code on the phone at every start from outside.
- Ten wrong codes in a row, or 30 in all for one code, switch **Allow away from home** off, until someone ticks it at the PC.
- A new code: untick and tick again.
- **Lock the PC after away control** is ticked after install: Windows locks when away control ends.
- The PC must be awake. Wake it with the wake box first.

## What listens, and when

| | |
|---|---|
| The router's rule and the firewall rule | There all the time |
| The helper behind them | Takes the port only for a session your paired phone started, while the tick is set |
| A stranger's packet | Gets no answer |
| Before the right away code | No picture, no screen size, no word on whether the PC is locked |

## Limits

| | |
|---|---|
| Phone's network | It must let UDP out. Some office and hotel Wi-Fi does not |
| IPv6 only | Does not work |
| Data | On mobile data it starts in **Saver**: about 0.9 GB an hour at most. On another Wi-Fi in **Normal**: about 2.7 GB. To change it, tap the line of figures on the picture (it has "fps" in it). The choice shows only while you are away |
| Not tried | How the port looks to a scanner from outside. Other routers |

## Done with away

1. Untick **Allow away from home**.
2. Delete the rule in the router. It lives there, and stays after an uninstall.

A new port: `screen.ps1 newport` in an administrator's window, then change the router's rule.
