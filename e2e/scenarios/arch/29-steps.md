# On a terminal, apply hides what its tools print until one fails

The machine follows its fleet, which then lists an installer that prints as it works.

```console
$ echo y | sudo mothership apply &>/dev/null
$ cd /var/lib/mothership/fleet && cat >> types/workstation/users/me/user.toml <<'END'
> 
> [[installers]]
> name = "greeter"
> creates = "~/.greeter"
> run = "echo fetching greeter; sleep 1; mkdir ~/.greeter"
> END
> echo y | sudo mothership commit "Install greeter" >/dev/null
```

Without a terminal, as in the journal of an automatic apply, the installer's lines stay.

```console
$ sudo mothership poll --apply
Coming from the fleet
  tools      + greeter  ~/.greeter is missing

fetching greeter
  ✓ tools           installed greeter

✓ Applied 1 change
```

On a terminal, each step takes one line that changes as it goes, and the installer's output shows
only below it. Once the step is done, one line stays. `script` stands in for the terminal, and I
strip what redraws the line.

```console
$ cd /var/lib/mothership/fleet && rm -r ~/.greeter &&
> sed -i 's/greeter/waver/g' types/workstation/users/me/user.toml &&
> echo y | sudo mothership commit "Install waver instead" >/dev/null
$ script -qec "sudo mothership poll --apply" /dev/null > ~/out; grep -c '^fetching' ~/out
0
[exit 1]
$ sed 's/\x1b\[[0-9;]*[A-Za-z]//g; s/\r//g' ~/out | grep -E '^  ✓|^✓'
  ✓ tools           installed waver +1s (re)
✓ Applied 1 change in 1s
```

When a step fails, the last lines its tool printed stay under it.

```console
$ cd /var/lib/mothership/fleet && rm -r ~/.waver &&
> sed -i 's/waver/broken/g; s/sleep 1.*"/echo wrong checksum >\&2; exit 1"/' types/workstation/users/me/user.toml &&
> echo y | sudo mothership commit "Install broken instead" >/dev/null
$ script -qec "sudo mothership poll --apply" /dev/null | sed 's/\x1b\[[0-9;]*[A-Za-z]//g; s/\r//g' | sed -n '/^  ✗/,/^✗/p'
  ✗ tools           changing broken
                    fetching broken
                    wrong checksum
✗ sh -c echo fetching broken; echo wrong checksum >&2; exit 1 failed
```
