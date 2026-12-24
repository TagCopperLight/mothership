# Each user of the type gets their own home folder

The machine follows its fleet. Then the fleet adds a second user, `dev`, who keeps their
services running without a login, gets a tool from an installer, and has an ignore list of
their own. `.gitconfig` moves to `shared/`, and both home folders link it.

```console
$ echo y | sudo mothership apply &>/dev/null
$ cd /var/lib/mothership/fleet && mkdir -p types/workstation/users/dev/home shared &&
> git mv types/workstation/users/me/home/dot_gitconfig shared/dot_gitconfig &&
> ln -s ../../../../../shared/dot_gitconfig types/workstation/users/me/home/dot_gitconfig &&
> ln -s ../../../../../shared/dot_gitconfig types/workstation/users/dev/home/dot_gitconfig &&
> printf 'linger = true\n\n[[installers]]\nname = "greeter"\nrun = "mkdir ~/.greeter && echo hi > ~/.greeter/hi"\ncreates = "~/.greeter"\n' > types/workstation/users/dev/user.toml &&
> printf 'home ~/.cargo\nhome ~/.bash{rc,_profile,_logout}\n' > types/workstation/users/dev/ignore.txt &&
> echo y | sudo mothership commit "Add dev" >/dev/null
$ sudo mothership scan
Coming from the fleet
  users      + dev

→ sudo mothership apply   1 to bring in
```

Apply creates `dev`, then goes round again for what the new account brings: dev's chezmoi
config, linger and the installer, then dev's files. dev gets keys too, and scan says the fleet
doesn't list dev's SSH key yet.

```console
$ printf 'y\ny\ny\n' | sudo mothership apply
Coming from the fleet
  users      + dev

Apply? [y/N] y
  ✓ users         created dev

Coming from the fleet
  tools · dev     + greeter  ~/.greeter is missing
  files · dev     + chezmoi  its config isn't the one mothership writes
  account · dev   + linger   user services run without a login

Apply? [y/N] y
  ✓ files · dev   changed the chezmoi config
  ✓ account · dev  turned lingering on
  ✓ tools · dev   installed greeter

Coming from the fleet
  files · dev   + ~/.gitconfig

Apply? [y/N] y
  ✓ files · dev   changed /home/dev/.gitconfig

✓ Applied 5 changes
$ ls /var/lib/systemd/linger
dev
$ sudo stat -c '%U %a %n' /home/dev/.greeter/hi /home/dev/.gitconfig /home/dev/.config/mothership/key.txt /home/dev/.ssh/id_ed25519
dev 644 /home/dev/.greeter/hi
dev 644 /home/dev/.gitconfig
dev 600 /home/dev/.config/mothership/key.txt
dev 600 /home/dev/.ssh/id_ed25519
$ sudo grep sourceDir /home/dev/.config/chezmoi/chezmoi.toml
sourceDir = "/var/lib/mothership/current/types/workstation/users/dev/home"
$ sudo mothership scan | sed -n 2,3p
  keys       + machine  not trusted

$ yes | sudo mothership trust machine workstation dev="$(sudo cat /home/dev/.ssh/id_ed25519.pub)" > ~/out; grep ' ssh ' ~/out
  ssh        dev
$ sudo mothership scan
✓ Nothing differs from the workstation type
```

`dev` can't write the fleet, which I own. Review adds dev's new config to dev's own folder: the
files it writes into the fleet are mine, and dev's chezmoi state stays dev's.

```console
$ sudo -u dev bash -c 'mkdir -p ~/.config/devapp && echo "theme = light" > ~/.config/devapp/conf'
$ printf 'a\ny\ny\n' | sudo mothership review
1 of 1

  files · dev   + ~/.config/devapp  1 file

             │ ── conf
             │ theme = light

  a add      add it to chezmoi
  s secret   add it to chezmoi, encrypted
  i ignore   p pass     q quit
› a
  That adds 1 file. Go on? [y/N] y

To the fleet
  commit     Review on machine: 1 added
  files      + types/workstation/users/dev/home/dot_config/devapp/conf

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
$ cd /var/lib/mothership/fleet && find types -name conf
types/workstation/users/dev/home/dot_config/devapp/conf
$ find /var/lib/mothership/fleet -not -user me | wc -l
0
$ sudo stat -c %U /home/dev/.config/chezmoi/chezmoistate.boltdb
dev
$ sudo mothership scan
✓ Nothing differs from the workstation type
```

When dev changes the shared `.gitconfig`, review says it reaches me too, then writes the change
into `shared/`, and the link stays. Apply then brings it to me.

```console
$ sudo -u dev bash -c 'echo "[user]" >> ~/.gitconfig'
$ printf 'a\ny\ny\n' | sudo mothership review
1 of 1

  files · dev   ~ ~/.gitconfig

             1 │  [user]
             2 │      name = Me
             3 │      email = me@example.com
             4 │ +[user]

  a add      copy this machine's version into chezmoi
  s secret   copy this machine's version into chezmoi, encrypted
  r revert   write the fleet's version
  i ignore   p pass     q quit
› a
  shared/dot_gitconfig is shared: dev's version reaches workstation/me too.
  Go on? [y/N] y

To the fleet
  commit     Review on machine: 1 added
  files      ~ shared/dot_gitconfig

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
$ cd /var/lib/mothership/fleet && git show --name-only --format= HEAD && test -L types/workstation/users/dev/home/dot_gitconfig && tail -1 shared/dot_gitconfig
shared/dot_gitconfig
[user]
$ echo y | sudo mothership apply
Coming from the fleet
  files · me   ~ ~/.gitconfig

Apply? [y/N] y
  ✓ files · me    changed /home/me/.gitconfig

✓ Applied 1 change
$ tail -1 ~/.gitconfig
[user]
```

`dev` has a key of their own, next to root's and mine. From this machine I can trust a machine of
another type, whose secrets I list from the fleet's rules for that type.

```console
$ sudo stat -c '%a %U' /home/dev/.config/mothership/key.txt
600 dev
$ cd /var/lib/mothership/fleet && mkdir -p types/server/etc types/server/users/dev &&
> touch types/server/system.toml types/server/users/dev/user.toml &&
> echo y | sudo mothership commit "Add a server type" >/dev/null
$ yes | sudo mothership trust minipc server dev="$(grep -o 'age1.*' ~/.config/mothership/key.txt)"
To the fleet
  commit     Trust minipc as server
  files      + machines/minipc.toml

Commit and push? [y/N] y
✓ Pushed
→ On minipc, type the code [0-9a-f]{12} (re)
$ sed 's/age1[a-z0-9]*/<key>/' /var/lib/mothership/fleet/machines/minipc.toml
type = "server"

[users.dev]
age = "<key>"
```

A secret both homes use lives once in `shared/.secrets/`, and each home links it. Trust re-encrypts
it for every key of both homes, and asks first. A machine `devbox` lets my key open dev's home:
retiring `devbox` leaves the secret open to my key through my own home.

```console
$ yes | sudo mothership trust machine workstation me="$(grep -o 'age1.*' ~/.config/mothership/key.txt)"
To the fleet
  commit     Trust machine as workstation
  files      ~ machines/machine.toml

Commit and push? [y/N] y
✓ Pushed
→ On machine, type the code [0-9a-f]{12} (re)
$ cd /var/lib/mothership/fleet && mkdir -p shared/.secrets types/workstation/users/{me,dev}/home/.secrets &&
> echo "SHARED-TOKEN" | chezmoi encrypt > shared/.secrets/token.age &&
> for user in me dev; do ln -s ../../../../../../shared/.secrets/token.age types/workstation/users/$user/home/.secrets/token.age; done &&
> echo '{{ include ".secrets/token.age" | decrypt | trim }}' > shared/private_dot_token.tmpl &&
> ln -s ../../../../../shared/private_dot_token.tmpl types/workstation/users/dev/home/private_dot_token.tmpl &&
> echo y | sudo mothership commit "Share a token" >/dev/null
$ yes | sudo mothership trust machine workstation dev="$(sudo grep -o 'age1.*' /home/dev/.config/mothership/key.txt)" 
To the fleet
  commit     Trust machine as workstation
  opens      1 secret of dev
  files      ~ machines/machine.toml
             ~ shared/.secrets/token.age

Commit and push? [y/N] y
✓ Pushed
→ On machine, type the code [0-9a-f]{12} (re)
$ echo n | sudo mothership trust devbox workstation dev="$(grep -o 'age1.*' ~/.config/mothership/key.txt)"
To the fleet
  commit     Trust devbox as workstation
  opens      1 secret of dev
  files      + machines/devbox.toml
             ~ shared/.secrets/token.age

Commit and push? [y/N] n
Nothing changed
$ yes | sudo mothership trust devbox workstation dev="$(grep -o 'age1.*' ~/.config/mothership/key.txt)" | tail -3
Commit and push? [y/N] y
✓ Pushed
→ On devbox, type the code [0-9a-f]{12} (re)
$ yes | sudo mothership retire devbox
To the fleet
  commit            Retire devbox
  files             - machines/devbox.toml

Change these secrets, since the machine can still open them
  workstation/dev   .secrets/token.age

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
$ echo y | sudo mothership apply
Coming from the fleet
  files · dev   + ~/.token

Apply? [y/N] y
  ✓ files · dev   changed /home/dev/.token

✓ Applied 1 change
$ sudo cat /home/dev/.token
SHARED-TOKEN
$ test -e ~/.token || test -e ~/.secrets || test -e /home/dev/.secrets || echo "nothing else"
nothing else
```

A link alone opens nothing: here the server's dev links the token, in a commit that leaves the
secret as it is. The next time trust encrypts the token again, it asks about each home it was
never encrypted for, and no stops it.

```console
$ cd /var/lib/mothership/fleet && mkdir -p types/server/users/dev/home/.secrets &&
> ln -s ../../../../../../shared/.secrets/token.age types/server/users/dev/home/.secrets/token.age &&
> echo y | sudo mothership commit "Link the token from the server" >/dev/null
$ echo n | sudo mothership trust devbox workstation dev="$(grep -o 'age1.*' ~/.config/mothership/key.txt)" 2>&1
server/dev links shared/.secrets/token.age, which was never encrypted for it. Let server/dev open it? [y/N] n
✗ shared/.secrets/token.age stays closed to server/dev: remove its link from server/dev first
[exit 1]
```

Scan shows accounts the type doesn't list. Adding one lists the user with an empty home, which
the next scan treats like any other user. Ignoring one writes a `user` line in the type's
`ignore.txt`.

```console
$ sudo useradd -m -s /bin/bash guest && sudo useradd -m -s /bin/bash visitor
$ sudo mothership scan
Changed on this machine
  users      + guest
             + visitor

→ sudo mothership review   2 to settle
$ printf 'a\ny\ni\ny\n' | sudo mothership review
1 of 2

  users      + guest

  a add      list the user in the type, with an empty home
  i ignore   p pass     q quit
› a
  mothership then manages guest's account, services and files here. Go on? [y/N] y

2 of 2

  users      + visitor

  a add      list the user in the type, with an empty home
  i ignore   p pass     q quit
› i

To the fleet
  commit     Review on machine: 1 added, 1 ignored
  files      ~ types/workstation/ignore.txt
             + types/workstation/users/guest/home/.keep
             + types/workstation/users/guest/user.toml

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
$ cd /var/lib/mothership/fleet && git show --name-only --format= HEAD && tail -1 types/workstation/ignore.txt
types/workstation/ignore.txt
types/workstation/users/guest/home/.keep
types/workstation/users/guest/user.toml
user visitor
$ sudo mothership scan | head -4
Coming from the fleet
  files · guest   + chezmoi  its config isn't the one mothership writes

→ sudo mothership apply   1 to bring in
```

A file in `shared/` that no home links needs attention: it reaches nobody. Ignoring it writes a
`shared` line in the type's `ignore.txt`.

```console
$ cd /var/lib/mothership/fleet && touch shared/dot_unused && echo y | sudo mothership commit "Leave a file unlinked" >/dev/null
$ sudo mothership scan | head -4
Needs attention
  shared files    + dot_unused  linked by nothing  link it from a home or a root secret, or delete it

Coming from the fleet
$ printf 'i\ny\n' | sudo mothership review | tail -3
Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
→ sudo mothership apply   1 to bring in
$ tail -1 /var/lib/mothership/fleet/types/workstation/ignore.txt
shared dot_unused
```
