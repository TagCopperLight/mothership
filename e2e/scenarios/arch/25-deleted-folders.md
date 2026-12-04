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
Changed on this machine · 3
  Files
    - /etc/app             deleted  2 files
    - ~/.config/oldapp     deleted  2 files
    - ~/.config/restoreme  deleted  2 files

3 to review     sudo mothership review
\d+ ignored (re)
```

In review, I open `/etc/app` to answer file by file (forgetting `README` and restoring
`settings.conf`), forget `~/.config/oldapp` as a whole, and restore `~/.config/restoreme` as a
whole.

```console
$ printf 'o\na\nr\na\ny\nr\ny\ny\n' | sudo mothership review
[1/3] Files
    - /etc/app  deleted  2 files
      README
      settings.conf
  a  add         remove it from the type's etc/
  r  revert      write the fleet's version
  o  open        ask about each of its 2 files
  i ignore · p pass · q quit
  › o
[1/4] Files
    - /etc/app/README  deleted
      read me
  a  add         remove it from the type's etc/
  r  revert      write the fleet's version
  i ignore · p pass · q quit
  › a
[2/4] Files
    - /etc/app/settings.conf  deleted
      theme = dark
  a  add         remove it from the type's etc/
  r  revert      write the fleet's version
  i ignore · p pass · q quit
  › r
[3/4] Files
    - ~/.config/oldapp  deleted  2 files
      a.conf
      sub/b.conf
  a  add         remove it from chezmoi
  r  revert      write the fleet's version
  o  open        ask about each of its 2 files
  i ignore · p pass · q quit
  › a
  That removes 2 files. Go on [y/N]? y
[4/4] Files
    - ~/.config/restoreme  deleted  2 files
      one.conf
      two.conf
  a  add         remove it from chezmoi
  r  revert      write the fleet's version
  o  open        ask about each of its 2 files
  i ignore · p pass · q quit
  › r
  That restores 2 files. Go on [y/N]? y
2 added, 2 reverted
Review on machine: 2 added:
  D types/workstation/etc/app/README
  D types/workstation/users/me/home/dot_config/oldapp/a.conf
  D types/workstation/users/me/home/dot_config/oldapp/sub/b.conf
Then on this machine:
  /etc/app/settings.conf: write the fleet's version
  ~/.config/restoreme: write the fleet's version
Commit, push and revert [y/N]? y
Committed [0-9a-f]{12} Review on machine: 2 added (re)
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
\d+ ignored (re)
```
