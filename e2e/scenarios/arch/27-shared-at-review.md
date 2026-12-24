# Review shares a new file that several homes have

The machine follows its fleet, which lists a second user, `dev`. The fleet trusts this machine's
keys, mine and dev's.

```console
$ echo y | sudo mothership apply &>/dev/null
$ cd /var/lib/mothership/fleet && mkdir -p types/workstation/users/dev/home &&
> touch types/workstation/users/dev/user.toml types/workstation/users/dev/home/.keep &&
> printf 'home ~/.cargo\nhome ~/.bash{rc,_profile,_logout}\n' > types/workstation/users/dev/ignore.txt &&
> echo y | sudo mothership commit "Add dev" >/dev/null
$ yes | sudo mothership apply &>/dev/null
$ yes | sudo mothership trust machine workstation root="$(sudo grep -o 'age1.*' /etc/mothership/key.txt)" \
> me="$(grep -o 'age1.*' ~/.config/mothership/key.txt)" dev="$(sudo grep -o 'age1.*' /home/dev/.config/mothership/key.txt)" \
> dev="$(sudo cat /home/dev/.ssh/id_ed25519.pub)" >/dev/null
$ sudo mothership scan
✓ Nothing differs from the workstation type
```

dev and I set up the same tool the same way. Review sees the same new folder in both homes and
offers to share it. Answering shared on mine settles dev's too.

```console
$ mkdir -p ~/.config/tool && echo "color = blue" > ~/.config/tool/conf
$ sudo -u dev bash -c 'mkdir -p ~/.config/tool && echo "color = blue" > ~/.config/tool/conf'
$ printf 'h\ny\ny\n' | sudo mothership review
1 of 2

  files · dev   + ~/.config/tool  1 file

             │ ── conf
             │ color = blue

  a add             add it to chezmoi
  s secret          add it to chezmoi, encrypted
  h shared          add it to shared/ for me too
  e shared-secret   add it to shared/ for me too, encrypted
  i ignore          p pass            q quit
› h
  That adds 1 file. Go on? [y/N] y

To the fleet
  commit     Review on machine: 1 shared
  files      + shared/dot_config/tool/conf
             + types/workstation/users/dev/home/dot_config/tool/conf
             + types/workstation/users/me/home/dot_config/tool/conf

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
$ cd /var/lib/mothership/fleet && find types shared -path '*tool*' -printf '%y %p\n' | sort
d shared/dot_config/tool
d types/workstation/users/dev/home/dot_config/tool
d types/workstation/users/me/home/dot_config/tool
f shared/dot_config/tool/conf
l types/workstation/users/dev/home/dot_config/tool/conf
l types/workstation/users/me/home/dot_config/tool/conf
$ sudo mothership scan
✓ Nothing differs from the workstation type
```

We both keep the same login in `~/.netrc`, which only its owner reads, so scan guesses a secret.
A tool answers from a file: shared-secret encrypts the one copy in `shared/` for both of us.

```console
$ printf 'machine example.com password hunter2\n' > ~/.netrc && chmod 600 ~/.netrc
$ sudo -u dev bash -c "printf 'machine example.com password hunter2\n' > ~/.netrc && chmod 600 ~/.netrc"
$ sudo mothership scan --json > /tmp/scan.json && grep -o '"answer": "[a-z-]*"' /tmp/scan.json
"answer": "secret"
"answer": "add"
"answer": "shared-secret"
"answer": "shared"
"answer": "ignore"
"answer": "pass"
"answer": "secret"
"answer": "add"
"answer": "shared-secret"
"answer": "shared"
"answer": "ignore"
"answer": "pass"
$ printf '{"digest": "%s", "answers": {"1": "shared-secret", "0": "add"}}' \
> "$(sed -n 's/^  "digest": "\(.*\)",$/\1/p' /tmp/scan.json)" > /tmp/clash.json
$ sudo mothership review --answers /tmp/clash.json
✗ ~/.netrc: shared-secret: dev's ~/.netrc has an answer of its own already
[exit 1]
$ printf '{"digest": "%s", "answers": {"1": "shared-secret"}}' \
> "$(sed -n 's/^  "digest": "\(.*\)",$/\1/p' /tmp/scan.json)" > /tmp/answers.json
$ sudo mothership review --answers /tmp/answers.json
To the fleet
  commit     Review on machine: 1 shared
  files      + shared/encrypted_private_dot_netrc.age
             + types/workstation/users/dev/home/encrypted_private_dot_netrc.age
             + types/workstation/users/me/home/encrypted_private_dot_netrc.age

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
$ cd /var/lib/mothership/fleet && grep -q hunter2 shared/encrypted_private_dot_netrc.age || echo encrypted
encrypted
$ sudo -u dev chezmoi cat ~dev/.netrc --config /home/dev/.config/chezmoi/chezmoi.toml
machine example.com password hunter2
$ sudo mothership scan
✓ Nothing differs from the workstation type
```
