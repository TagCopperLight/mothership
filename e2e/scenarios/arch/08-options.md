# An option brings its block, and takes it back

The machine follows its fleet. Then I turn on the `extra` option in the machine's file in
`machines/`, whose block lists `beta` and `/etc/option.conf`. My home's templates see the machine's
options, so chezmoi gets a new config too.

```console
$ echo y | sudo mothership apply &>/dev/null
$ cd /var/lib/mothership/fleet &&
> sed -i '1a options = ["extra"]' machines/machine.toml &&
> echo y | sudo mothership commit "Turn on extra" >/dev/null
$ echo y | sudo mothership apply
Coming from the fleet · 3
  Packages
    + beta              install
  Files
    + /etc/option.conf  create
    + chezmoi           write its config  its config isn't the one mothership writes

Apply [y/N]? y
...
$ cat /etc/option.conf
option = yes
```

Turning it off again removes both.

```console
$ cd /var/lib/mothership/fleet &&
> sed -i '/^options/d' machines/machine.toml &&
> echo y | sudo mothership commit "Turn off extra" >/dev/null
$ echo y | sudo mothership apply
Coming from the fleet · 3
  Packages
    - beta              uninstall  An app the fleet never lists
  Files
    - /etc/option.conf  delete
    + chezmoi           write its config  its config isn't the one mothership writes

Apply [y/N]? y
...
$ pacman -Qq beta
error: package 'beta' was not found
[exit 1]
$ ls /etc/option.conf
ls: cannot access '/etc/option.conf': No such file or directory
[exit 2]
```

A template in my home sees the options the machine turns on, and the hardware blocks it detects.
This type names no hardware, so that list stays empty.

```console
$ cd /var/lib/mothership/fleet &&
> printf 'options {{ .options }} hardware {{ .hardware }}\n' > types/workstation/users/me/home/dot_machine.tmpl &&
> sed -i '1a options = ["extra"]' machines/machine.toml &&
> echo y | sudo mothership commit "Tell my home about extra" >/dev/null
$ printf "y\ny\n" | sudo mothership apply &>/dev/null
$ cat ~/.machine
options [extra] hardware []
```

Commit refuses an option the type doesn't offer, as the machine couldn't load the fleet.

```console
$ cd /var/lib/mothership/fleet &&
> sed -i 's/"extra"/"nope"/' machines/machine.toml &&
> echo y | sudo mothership commit "Turn on nope" 2>&1 | tail -1
Error: machines couldn't load the fleet after this change, so nothing changed: loading machine: workstation has no option nope
```
