# Review offers to add only what a new machine would get

The machine follows its fleet. Then I change it in ways a new machine of the type couldn't
repeat from the fleet alone, and one way it could:

- I install `omega`, a package I built here, and `zeta` from the AUR.
- I write a service of my own into `/etc` and enable it.
- I make a group of my own and join it.

```console
$ echo y | sudo mothership apply &>/dev/null
$ sudo pacman -U --noconfirm /local/omega-1-1-any.pkg.tar.zst &>/dev/null
$ yay -S --needed zeta &>/dev/null
$ printf '[Service]\nExecStart=/bin/true\n[Install]\nWantedBy=multi-user.target\n' |
> sudo tee /etc/systemd/system/mine.service >/dev/null &&
> sudo mkdir -p /etc/systemd/system/multi-user.target.wants &&
> sudo ln -s /etc/systemd/system/mine.service /etc/systemd/system/multi-user.target.wants/
$ sudo groupadd mine && sudo usermod -aG mine me
```

`zeta` is in the AUR, so review lists it like any package. `omega` is in neither pacman's
repos nor the AUR, so review refuses to add it: only I list such a package, by hand, in
`built_packages`. The service's unit file and the group come from nothing the fleet holds,
so review doesn't offer to add them.

```console
$ printf 'a\np\na\np\np\np\ny\n' | sudo mothership review
1 of 5

  packages   + omega  An app built on this machine

  a add      add it to `packages` in system.toml
  r revert   uninstall
  i ignore   p pass     q quit
› a
✗ it is in neither pacman's repos nor the AUR (yay -Si omega failed: -> No AUR package found for omega). List it in `built_packages` by hand, with where it comes from
› p

2 of 5

  packages   + zeta  An app only the AUR has

  a add      add it to `packages` in system.toml
  r revert   uninstall
  i ignore   p pass     q quit
› a

3 of 5

  files      + /etc/systemd/system/mine.service

             │ [Service]
             │ ExecStart=/bin/true
             │ [Install]
             │ WantedBy=multi-user.target

  a add      copy it into the type's etc/
  s secret   copy it into the type's etc/, encrypted
  r revert   delete
  i ignore   p pass     q quit
› p

4 of 5

  services   + mine.service

  can't add: its unit file comes from outside the fleet
  r revert   disable and stop
  i ignore   p pass     q quit
› p

5 of 5

  account    + group mine

  can't add: no package the fleet lists creates this group
  r revert   leave
  i ignore   p pass     q quit
› p

To the fleet
  commit     Review on machine: 1 added
  files      ~ types/workstation/system.toml

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
→ sudo mothership review   4 to settle
```

Only `zeta` reached the fleet.

```console
$ grep -E 'zeta|omega' /var/lib/mothership/fleet/types/workstation/system.toml
  "zeta",
$ git -C /var/lib/mothership/fleet show --name-only --format= HEAD
types/workstation/system.toml
```
