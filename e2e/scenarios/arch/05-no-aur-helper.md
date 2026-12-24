# Apply stops before installing when the AUR has no helper

The fleet lists `zeta`, which only the AUR has, but names no AUR helper.

```console
$ cd /var/lib/mothership/fleet &&
> sed -i '/^aur_helper/d' types/workstation/system.toml &&
> sed -i 's/^  "gamma",$/  "gamma",\n  "zeta",/' types/workstation/system.toml &&
> echo y | sudo mothership commit "List zeta without an AUR helper" >/dev/null
```

Apply fails before it installs anything, and changes nothing else.

```console
$ echo y | sudo mothership apply
Coming from the fleet
  packages   + alpha
             + gamma
             + zeta
  files      + /etc/fleet.conf

Apply? [y/N] y
  ✗ packages      installing alpha, gamma and zeta
✗ zeta not in pacman's repos, and system.toml sets no aur_helper
[exit 1]
$ pacman -Qq alpha
error: package 'alpha' was not found
[exit 1]
$ cat /etc/fleet.conf
cat: /etc/fleet.conf: No such file or directory
[exit 1]
```

## The helper it names isn't installed

The fleet names `paru`, which the machine lacks.

```console
$ cd /var/lib/mothership/fleet &&
> sed -i 's/^packages = \[$/aur_helper = "paru"\n&/' types/workstation/system.toml &&
> echo y | sudo mothership commit "Name paru as the AUR helper" >/dev/null
```

Apply fails the same way, before pacman installs anything.

```console
$ echo y | sudo mothership apply
Coming from the fleet
  packages   + alpha
             + gamma
             + zeta
  files      + /etc/fleet.conf

Apply? [y/N] y
  ✗ packages      installing alpha, gamma and zeta
✗ system.toml names paru as the AUR helper, but me has no paru
[exit 1]
$ pacman -Qq alpha
error: package 'alpha' was not found
[exit 1]
```
