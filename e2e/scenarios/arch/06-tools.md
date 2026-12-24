# Apply installs the fleet's tools as me

The machine follows its fleet.

```console
$ echo y | sudo mothership apply &>/dev/null
```

The fleet adds a cargo tool from git, and an installer script, to my part of the type.

```console
$ cd /var/lib/mothership/fleet && cat >> types/workstation/users/me/user.toml <<'TOML' && echo y | sudo mothership commit "Add tools" >/dev/null
> [[installers]]
> name = "greeter"
> run = "mkdir ~/.greeter && echo hi > ~/.greeter/hi"
> creates = "~/.greeter"
> [tools]
> cargo = [{ name = "hello", git = "file:///crates/hello" }]
> TOML
```

Apply installs both, in my home and as me.

```console
$ echo y | sudo mothership apply
Coming from the fleet
  tools      + cargo hello
             + greeter  ~/.greeter is missing

Apply? [y/N] y
...
  ✓ tools         installed hello and greeter

✓ Applied 2 changes
$ ~/.cargo/bin/hello
hello
$ stat -c %U ~/.cargo/bin/hello ~/.greeter/hi
me
me
```

The fleet moves `hello` to its `loud` branch, and apply reinstalls it from there.

```console
$ cd /var/lib/mothership/fleet &&
> sed -i 's|"file:///crates/hello" }|"file:///crates/hello", branch = "loud" }|' types/workstation/users/me/user.toml &&
> echo y | sudo mothership commit "Follow the loud branch" >/dev/null
$ echo y | sudo mothership apply
Coming from the fleet
  tools      ~ cargo hello  from file:///crates/hello, the fleet says file:///crates/hello, branch loud

Apply? [y/N] y
...
  ✓ tools         reinstalled hello

✓ Applied 1 change
$ ~/.cargo/bin/hello
HELLO
```

The fleet drops `hello`, and I delete what the installer made. Apply uninstalls `hello`, and
doesn't run the installer again: the missing folder waits for review.

```console
$ cd /var/lib/mothership/fleet && sed -i '/^\[tools\]/,$d' types/workstation/users/me/user.toml &&
> echo y | sudo mothership commit "Drop hello" >/dev/null && rm -r ~/.greeter
$ echo y | sudo mothership apply
Coming from the fleet
  tools      - cargo hello  from file:///crates/hello, branch loud

Apply? [y/N] y
...
  ✓ tools         uninstalled hello

✓ Applied 1 change
→ sudo mothership review   1 to settle
$ cargo install --list
$ sudo mothership scan | head -3
Changed on this machine
  tools      - greeter  not installed  ~/.greeter is missing

```

I install `hello` again by hand, from its `loud` branch. Review offers to declare it with that
source, and once added, the scan finds nothing left to say about it.

```console
$ cargo install -q --git file:///crates/hello --branch loud hello &>/dev/null
$ printf 'a\nq\ny\n' | sudo mothership review
1 of 2

  tools      + cargo hello  from file:///crates/hello, branch loud

  a add      write this machine's source into `tools.cargo` in user.toml
  r revert   uninstall
  i ignore   p pass     q quit
› a

2 of 2

  tools      - greeter  not installed  ~/.greeter is missing

  a add      remove its installer from user.toml
  r revert   run its installer
  i ignore   p pass     q quit
› q

To the fleet
  commit     Review on machine: 1 added
  files      ~ types/workstation/users/me/user.toml

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
→ sudo mothership review   1 to settle
$ grep hello /var/lib/mothership/fleet/types/workstation/users/me/user.toml
cargo = [{ name = "hello", git = "file:///crates/hello", branch = "loud" }]
$ sudo mothership scan | head -3
Changed on this machine
  tools      - greeter  not installed  ~/.greeter is missing

```

I download a program into `~/.local/bin` and an app into `~/.local/opt`, and write a script of
my own next to the program. The fleet could keep the script as a file, but it can't download the
other two again, so review only offers to add the script.

```console
$ mkdir -p ~/.local/opt ~/.local/bin && cp /usr/bin/true ~/.local/bin/stamp && cp /usr/bin/true ~/.local/opt/App.AppImage &&
> printf '#!/bin/sh\necho hi\n' > ~/.local/bin/hi
$ printf 'p\np\np\nq\ny\n' | sudo mothership review
1 of 4

  tools      + ~/.local/bin/stamp

  can't add: nothing in the fleet downloads it: write an installer for it
  i ignore   p pass     q quit
› p

2 of 4

  tools      + ~/.local/opt/App.AppImage

  can't add: nothing in the fleet downloads it: write an installer for it
  i ignore   p pass     q quit
› p

3 of 4

  tools      - greeter  not installed  ~/.greeter is missing

  a add      remove its installer from user.toml
  r revert   run its installer
  i ignore   p pass     q quit
› p

4 of 4

  files      + ~/.local/bin/hi

             │ #!/bin/sh
             │ echo hi

  a add      add it to chezmoi
  s secret   add it to chezmoi, encrypted
  i ignore   p pass     q quit
› q

Nothing changed
→ sudo mothership review   4 to settle
```
