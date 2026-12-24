# Review settles a deleted folder at once or file by file

The machine follows its fleet. I add a folder under `/etc` and two folders in my home, and review
records them in the fleet.

```console
$ echo y | sudo mothership apply &>/dev/null
$ sudo mkdir /etc/app
$ echo "theme = dark" | sudo install -m 644 /dev/stdin /etc/app/settings.conf
$ echo "read me" | sudo install -m 644 /dev/stdin /etc/app/README
$ mkdir -p ~/.config/oldapp/sub ~/.config/restoreme
$ echo "one" > ~/.config/oldapp/a.conf
$ echo "two" > ~/.config/oldapp/sub/b.conf
$ echo "keep1" > ~/.config/restoreme/one.conf
$ echo "keep2" > ~/.config/restoreme/two.conf
$ printf 'a\ny\na\ny\na\ny\ny\n' | sudo mothership review &>/dev/null
$ echo y | sudo mothership apply &>/dev/null
```

Now I delete all three folders on the machine. Scan lists each deleted folder once, with how many
tracked files it held, rather than every file inside it.

```console
$ sudo rm -rf /etc/app
$ rm -rf ~/.config/oldapp ~/.config/restoreme
$ sudo mothership scan
Changed on this machine
  files      - /etc/app             2 files
             - ~/.config/oldapp     2 files
             - ~/.config/restoreme  2 files

→ sudo mothership review   3 to settle
```

In review, I open `/etc/app` to answer file by file (forgetting `README` and restoring
`settings.conf`), forget `~/.config/oldapp` as a whole, and restore `~/.config/restoreme` as a
whole.

```console
$ printf 'o\na\nr\na\ny\nr\ny\ny\n' | sudo mothership review
1 of 3

  files      - /etc/app  2 files

             │ README
             │ settings.conf

  a add      remove it from the type's etc/
  r revert   write the fleet's version
  o open     ask about each of its 2 files
  i ignore   p pass     q quit
› o

1 of 4

  files      - /etc/app/README

             │ read me

  a add      remove it from the type's etc/
  r revert   write the fleet's version
  i ignore   p pass     q quit
› a

2 of 4

  files      - /etc/app/settings.conf

             │ theme = dark

  a add      remove it from the type's etc/
  r revert   write the fleet's version
  i ignore   p pass     q quit
› r

3 of 4

  files      - ~/.config/oldapp  2 files

             │ a.conf
             │ sub/b.conf

  a add      remove it from chezmoi
  r revert   write the fleet's version
  o open     ask about each of its 2 files
  i ignore   p pass     q quit
› a
That removes 2 files. Go on? [y/N] y

4 of 4

  files      - ~/.config/restoreme  2 files

             │ one.conf
             │ two.conf

  a add      remove it from chezmoi
  r revert   write the fleet's version
  o open     ask about each of its 2 files
  i ignore   p pass     q quit
› r
That restores 2 files. Go on? [y/N] y

To the fleet
  commit     Review on machine: 2 added
  files      - types/workstation/etc/app/README
             - types/workstation/users/me/home/dot_config/oldapp/a.conf
             - types/workstation/users/me/home/dot_config/oldapp/sub/b.conf

Back on this machine
  files      + /etc/app/settings.conf
             + ~/.config/restoreme

Commit, push and revert? [y/N] y
✓ Pushed [0-9a-f]{12} and reverted 2 changes (re)
```

`~/.config/oldapp` and `/etc/app/README` are gone from the fleet, `/etc/app/settings.conf` and
`~/.config/restoreme` are back on the machine, and scan is clean.

```console
$ cat /etc/app/settings.conf ~/.config/restoreme/one.conf ~/.config/restoreme/two.conf
theme = dark
keep1
keep2
$ test ! -e /etc/app/README && test ! -e ~/.config/oldapp
$ sudo mothership scan
✓ Nothing differs from the workstation type
```
