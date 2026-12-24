# Apply follows the fleet's changes and leaves the machine's own

The machine follows its fleet.

```console
$ echo y | sudo mothership apply &>/dev/null
```

Then I change the machine by hand: I install `beta`, remove `gamma`, and edit `/etc/fleet.conf`.

```console
$ sudo pacman -S --noconfirm beta &>/dev/null
$ sudo pacman -R --noconfirm gamma &>/dev/null
$ echo "mine = yes" | sudo tee -a /etc/fleet.conf >/dev/null
```

Meanwhile the fleet changes:

- It lists `epsilon` and `zeta`, and drops `alpha`. `epsilon` needs `alpha`, and `zeta` comes
  from the AUR.
- It changes `/etc/fleet.conf` and adds `/etc/new.conf`, which `reader.service` reads.
- It moves the login shell to `/usr/bin/bash` and adds the `video` group.

```console
$ cd /var/lib/mothership/fleet &&
> sed -i 's/^  "alpha",$/  "epsilon",\n  "zeta",/' types/workstation/system.toml &&
> printf 'managed = yes\nlevel = 2\n' > types/workstation/etc/fleet.conf &&
> printf 'new = yes\n' > types/workstation/etc/new.conf &&
> printf '\n[etc_readers]\n"new.conf" = ["reader.service"]\n' >> types/workstation/system.toml &&
> sed -i 's|^shell = .*|shell = "/usr/bin/bash"|; s|^groups = .*|groups = ["wheel", "video"]|' types/workstation/users/me/user.toml &&
> echo y | sudo mothership commit "Change the workstation" >/dev/null
```

Apply follows the fleet's changes. It leaves the file I edited, and the packages I installed
and removed by hand wait for review.

```console
$ echo y | sudo mothership apply
Coming from the fleet
  packages   - alpha            A library other packages need
             + epsilon
             + zeta
  files      + /etc/new.conf
  account    ~ shell /bin/bash  make /usr/bin/bash the login shell
             + group video

Apply? [y/N] y
...
  ✓ packages      installed epsilon and zeta
...
  ✓ packages      kept what others need
                  alpha stays installed, as epsilon needs it
  ✓ files         changed /etc/new.conf
  ✓ services      restarted reader.service, where running
...
  ✓ account       set the login shell to /usr/bin/bash and joined video

✓ Applied 6 changes
→ sudo mothership review   3 to settle
```

Apply restarted the service reading `/etc/new.conf`, if it was running.

```console
$ grep try-restart /var/log/systemctl.log
try-restart -- reader.service
```

`alpha` stays, as a dependency, because `epsilon` needs it. `gamma` stays removed and `beta`
stays installed.

```console
$ pacman -Qq alpha beta epsilon zeta
alpha
beta
epsilon
zeta
$ pacman -Qq gamma
error: package 'gamma' was not found
[exit 1]
$ pacman -Qi alpha | grep Reason
Install Reason : Installed as a dependency for another package
$ cat /etc/new.conf /etc/fleet.conf
new = yes
managed = yes
mine = yes
$ getent passwd me | cut -d: -f7
/usr/bin/bash
$ id -nG me | tr ' ' '\n' | sort
me
video
wheel
```

A second apply keeps leaving my changes alone.

```console
$ echo y | sudo mothership apply
✓ Nothing to apply
→ sudo mothership review   3 to settle
```

The fleet makes `visudo` check `/etc/sudoers.d/wheel`, then breaks the file. Apply refuses to
write it, so sudo keeps working.

```console
$ cd /var/lib/mothership/fleet &&
> printf '\n[etc_checks]\n"sudoers.d/wheel" = ["visudo", "-cf"]\n' >> types/workstation/system.toml &&
> echo '%wheel ALL=(ALL:ALL) NOPASSWD ALL' > types/workstation/etc/sudoers.d/wheel &&
> echo y | sudo mothership commit "Break sudo" >/dev/null
$ echo y | sudo mothership apply
Coming from the fleet
  files      ~ /etc/sudoers.d/wheel

Apply? [y/N] y
  ✗ files           writing /etc/sudoers.d/wheel
✗ /etc/sudoers\.d/wheel stays as it was: the fleet's version fails its check: visudo -cf /etc/sudoers\.d/\.tmp\w+\.wheel failed: /etc/sudoers\.d/\.tmp\w+\.wheel:1:31: syntax error (re)
  %wheel ALL=(ALL:ALL) NOPASSWD ALL
                                ^~~
[exit 1]
$ sudo cat /etc/sudoers.d/wheel
%wheel ALL=(ALL:ALL) NOPASSWD: ALL
$ sudo ls -A /etc/sudoers.d
wheel
```
