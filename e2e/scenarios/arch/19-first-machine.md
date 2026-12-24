# Install sets up a new fleet's first machine

I wrote a new fleet: its types and a `mothership.toml` that only says how machines apply, but no
machines. The machine has nothing of mothership yet.

```console
$ mkdir ~/new && git -C /var/lib/mothership/fleet archive HEAD types | tar -x -C ~/new &&
> echo 'apply = "manual"' > ~/new/mothership.toml &&
> git -C ~/new init -q -b main && git -C ~/new add -A &&
> git -C ~/new -c user.name=Me -c user.email=me@example.com commit -q -m "A new fleet" &&
> git clone -q --bare ~/new ~/fleet.git
$ mkdir ~/signed && git -C /var/lib/mothership/fleet archive HEAD types machines | tar -x -C ~/signed &&
> echo 'apply = "manual"' > ~/signed/mothership.toml &&
> git -C ~/signed init -q -b main && git -C ~/signed add -A &&
> git -C ~/signed -c user.name=Me -c user.email=me@example.com commit -q -m "A signed fleet" &&
> git clone -q --bare ~/signed ~/signed.git
$ sudo rm -r /var/lib/mothership /etc/mothership
```

Only a fleet where no machine signs may make its recovery key at install: on any other, machines
would refuse the commit it signs.

```console
$ echo r | sudo mothership install --admin me --fleet /home/me/signed.git --type workstation --hostname box 2>&1 | tail -1
✗ the fleet names no recovery key, and machines would refuse a key made now: type the code `sudo mothership trust` prints on a machine that signs
$ sudo rm -r /var/lib/mothership /etc/mothership
```

No machine signs for the fleet, so install goes straight to the recovery key. The fleet has none,
so install makes one, and names it in the commit that trusts the machine, signed with it.

```console
$ printf 'n\ny\n\ny\n' |
> sudo mothership install --admin me --fleet /home/me/fleet.git --type workstation --hostname box &> ~/out
$ sed -n '/^No machine/,/^✓ Pushed/p' ~/out
No machine signs for the fleet yet, so the recovery key lets this one in.
The fleet has no recovery key yet
  n new    make a new one
  t type   type the one you have
› n

Write this key on paper and in your password manager: it opens every
secret and signs any change, and nothing else keeps it.

  AGE-SECRET-KEY-1[A-Z0-9]+ (re)

The fleet's newest commits
  commit     [0-9a-f]{12} Me: A new fleet  \(the fleet's first commit\) (re)

Trust the fleet as it is? [y/N] y
What may box sign?
  Enter types/workstation
  *     everything
  or folders, separated by spaces
›

To the fleet
  commit     Trust box as workstation
  signs      types/workstation
  ssh        me
  files      + machines/box.toml
             ~ mothership.toml

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
```

The fleet's copy on the machine has nothing left to commit, and the pushed fleet names the key.

```console
$ git -C /var/lib/mothership/fleet status --short
$ git -C ~/fleet.git show main:mothership.toml | grep -c '^age = "age1'
1
$ sudo mothership apply < /dev/null > /dev/null
```
