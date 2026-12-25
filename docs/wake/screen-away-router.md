# RigWake Screen away from home: the router

One rule in your home router lets the phone reach the PC from outside. Once, about 5 minutes.

```
  phone on mobile data
          |
       internet
          |
  [ home router ] -- one rule: UDP, one port --> [ this PC ] RigWake Screen
                                                  (and its own firewall rule)
```

The port and the PC's home address: the last lines of `screen.ps1 install` show them.
`screen.ps1 port` shows them again. Both run in an administrator's window. Each `screen.ps1` line
is short for a longer one: [screen.md](../screen.md), "Build and install".

| Do | Never |
|---|---|
| One rule: UDP, the one port, to the PC's home address | "DMZ" or "exposed host" |
| The same port outside and inside | A range of ports |
| Reserve the PC's home address for the PC | "All protocols", or TCP |
| Leave the automatic port opening (UPnP) as it is. Off is best | A second rule for RigWake |
| Your own router password | The factory sign-in, or remote administration on |

## Steps

1. Run `screen.ps1 install` and note the port and the address of its last lines.
2. Sign in to your router's page.
3. Reserve the PC's home address for the PC, so no other device gets it.
4. Add one port rule: UDP, the port, to the PC's home address.
5. Save, then look at the router's list: exactly one rule for RigWake.
6. Two routers in a row at home: the same rule on both.
7. Go on with step 3 of [away.md](../away.md): there you tick **Allow away from home**.

## Later

- The PC's home address changed: fix the rule that day, or delete it.
- A new port (`screen.ps1 newport`): change the rule to it.
- RigWake uninstalled, or away given up: delete the rule. It lives in the router, not in RigWake.
