# Scan tells my changes from the fleet's

The machine follows its fleet. Then both sides move. On the machine, I install `beta`, remove
`gamma`, edit `/etc/fleet.conf`, delete `~/.bash_profile`, add config for a new app and a folder
of tokens, and join the `audio` group.

```console
$ echo y | sudo mothership apply &>/dev/null
$ sudo pacman -S --noconfirm beta &>/dev/null
$ sudo pacman -R --noconfirm gamma &>/dev/null
$ echo "mine = yes" | sudo tee -a /etc/fleet.conf >/dev/null
$ rm ~/.bash_profile
$ mkdir -p ~/.config/newapp/themes ~/.config/tokens &&
> echo "theme = dark" > ~/.config/newapp/settings.ini &&
> touch ~/.config/newapp/themes/light ~/.config/newapp/themes/dark &&
> echo "abc123" > ~/.config/tokens/api && chmod 600 ~/.config/tokens/api
$ sudo usermod -aG audio me
```

In the fleet, `epsilon` replaces `alpha`, `/etc/new.conf` and the `video` group appear, and
`~/.bashrc` changes.

```console
$ cd /var/lib/mothership/fleet &&
> sed -i 's/^  "alpha",$/  "epsilon",/' types/workstation/system.toml &&
> printf 'new = yes\n' > types/workstation/etc/new.conf &&
> sed -i 's|^groups = .*|groups = ["wheel", "video"]|' types/workstation/users/me/user.toml &&
> printf '# from the fleet\n' >> types/workstation/users/me/home/dot_bashrc &&
> echo y | sudo mothership commit "Change the workstation" >/dev/null
```

Scan puts what I changed, which review sorts, apart from what the fleet changed, which apply
brings. Each line says what happened: `+` for what the machine gained, `~` for an edit, `-` for
what it lost. On the fleet's side, the sign says what apply does to the machine.

```console
$ sudo mothership scan
Changed on this machine
  packages   + beta              An app the fleet never lists
             - gamma
  files      + ~/.config/newapp  3 files
             + ~/.config/tokens  secret  1 file
             ~ /etc/fleet.conf
             - ~/.bash_profile
  account    + group audio

Coming from the fleet
  packages   - alpha             A library other packages need
             + epsilon
  files      ~ ~/.bashrc
             + /etc/new.conf
  account    + group video

→ sudo mothership review   7 to settle
→ sudo mothership apply    5 to bring in
```

Review asks only about my changes. I pass on `beta` and agree to the deletion, which takes the
file out of the fleet.

```console
$ printf 'p\np\np\np\np\na\nq\ny\n' | sudo mothership review
1 of 7

  packages   + beta  An app the fleet never lists

  a add      add it to `packages` in system.toml
  r revert   uninstall
  i ignore   p pass     q quit
› p

2 of 7

  packages   - gamma

  a add      remove it from system.toml
  r revert   install
  i ignore   p pass     q quit
› p

3 of 7

  files      + ~/.config/newapp  3 files

             │ ── settings.ini
             │ theme = dark
             │ ── themes/dark
             │ ── themes/light

  a add      add it to chezmoi
  s secret   add it to chezmoi, encrypted
  i ignore   p pass     q quit
› p

4 of 7

  files      + ~/.config/tokens  secret  1 file

             │ ── api
             │ abc123

  s secret   add it to chezmoi, encrypted
  a add      add it to chezmoi
  i ignore   p pass     q quit
› p

5 of 7

  files      ~ /etc/fleet.conf

             1 │  managed = yes
             2 │ +mine = yes

  a add      copy it into the type's etc/
  s secret   copy it into the type's etc/, encrypted
  r revert   write the fleet's version
  i ignore   p pass     q quit
› p

6 of 7

  files      - ~/.bash_profile

             │ -[[ -f ~/.bashrc ]] && . ~/.bashrc

  a add      remove it from chezmoi
  r revert   write the fleet's version
  i ignore   p pass     q quit
› a

7 of 7

  account    + group audio

  a add      add it to `groups` in user.toml
  r revert   leave
  i ignore   p pass     q quit
› q

To the fleet
  commit     Review on machine: 1 added
  files      - types/workstation/users/me/home/dot_bash_profile

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
→ sudo mothership review   6 to settle
→ sudo mothership apply    5 to bring in
$ git -C /var/lib/mothership/fleet show --name-status --format= HEAD
D	types/workstation/users/me/home/dot_bash_profile
```

Scan still counts what I passed on. Review pushed its commit and the one before it.

```console
$ sudo mothership scan | tail -3

→ sudo mothership review   6 to settle
→ sudo mothership apply    5 to bring in
```
