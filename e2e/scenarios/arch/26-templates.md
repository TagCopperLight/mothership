# Review saves a template's plain text

My home has a template, `~/.toolrc`, that writes my name from the fleet's data and a colour as
plain text.

```console
$ echo y | sudo mothership apply &>/dev/null
$ cd /var/lib/mothership/fleet &&
> printf 'user = {{ .user }}\ncolor = blue\n' > types/workstation/users/me/home/dot_toolrc.tmpl &&
> echo y | sudo mothership commit "Add toolrc" >/dev/null
$ echo y | sudo mothership apply &>/dev/null
$ cat ~/.toolrc
user = me
color = blue
```

I change the colour and add a size. Both are plain text in the template, so review saves them
into it and keeps the `{{ .user }}` part.

```console
$ sed -i 's/blue/red/' ~/.toolrc && echo 'size = 2' >> ~/.toolrc
$ printf 'a\ny\n' | sudo mothership review
1 of 1

  files      ~ ~/.toolrc

             1 │  user = me
               │ -color = blue
             2 │ +color = red
             3 │ +size = 2

  a add      copy this machine's version into chezmoi
  s secret   copy this machine's version into chezmoi, encrypted
  r revert   write the fleet's version
  i ignore   p pass     q quit
› a

To the fleet
  commit     Review on machine: 1 added
  files      ~ types/workstation/users/me/home/dot_toolrc.tmpl

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
$ cat /var/lib/mothership/fleet/types/workstation/users/me/home/dot_toolrc.tmpl
user = {{ .user }}
color = red
size = 2
$ sudo mothership scan | grep -c toolrc
0
[exit 1]
```

Then I change my name in the file. The template writes that line, so review refuses to guess
how the template should change, and I edit it by hand.

```console
$ sed -i 's/user = me/user = you/' ~/.toolrc
$ printf 'a\np\n' | sudo mothership review
1 of 1

  files      ~ ~/.toolrc

               │ -user = me
             1 │ +user = you
             2 │  color = red
             3 │  size = 2

  a add      copy this machine's version into chezmoi
  s secret   copy this machine's version into chezmoi, encrypted
  r revert   write the fleet's version
  i ignore   p pass     q quit
› a
✗ types/workstation/users/me/home/dot_toolrc.tmpl is a template, and this change touches its {{ }} parts: edit it by hand
› p

Nothing changed
→ sudo mothership review   1 to settle
$ cat /var/lib/mothership/fleet/types/workstation/users/me/home/dot_toolrc.tmpl
user = {{ .user }}
color = red
size = 2
```
