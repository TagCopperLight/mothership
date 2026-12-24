# Secrets go into the fleet encrypted

The machine follows its fleet, and apply made root's key and mine. Root's opens the secrets of
`/etc`, mine those of my home, and both go into the machine's file in `machines/`. This machine
already signs for the fleet, so it trusts its own keys, and commits its file.

```console
$ echo y | sudo mothership apply &>/dev/null
$ sudo stat -c '%a %U' /etc/mothership/key.txt ~/.config/mothership/key.txt
600 root
600 me
$ yes | sudo mothership trust machine workstation root="$(sudo grep -o 'age1.*' /etc/mothership/key.txt)" \
> me="$(grep -o 'age1.*' ~/.config/mothership/key.txt)"
To the fleet
  commit     Trust machine as workstation
  files      ~ machines/machine.toml

Commit and push? [y/N] y
✓ Pushed
→ On machine, type the code [0-9a-f]{12} (re)
$ yes | sudo mothership trust machine workstation dev="$(grep -o 'age1.*' ~/.config/mothership/key.txt)"
✗ machine lists keys for dev, and workstation has no such user
[exit 1]
```

I add an SSH key, a Wi-Fi password only root can read, and a token anyone can read. The scan
marks what only its owner can read, and misses the token.

```console
$ mkdir -p ~/.config/app &&
> echo "SSH-SECRET" > ~/.ssh/id_test && chmod 600 ~/.ssh/id_test &&
> echo "TOKEN-SECRET" > ~/.config/app/token
$ echo "psk=WIFI-SECRET" | sudo install -m 600 /dev/stdin /etc/wifi.conf
$ sudo mothership scan
Changed on this machine
  files      + /etc/wifi.conf  secret
             + ~/.config/app   1 file
             + ~/.ssh/id_test  secret

→ sudo mothership review   3 to settle
```

I answer **secret** for the token, then change my mind at the last question: its mode stays as
it was.

```console
$ printf 'p\ns\ny\np\nn\n' | sudo mothership review | tail -7
  files      + types/workstation/users/me/home/dot_config/app/encrypted_private_token.age

Back on this machine
  files      ~ ~/.config/app  only its owner may read it

Commit and push? [y/N] n
Nothing changed
$ stat -c '%a' ~/.config/app/token
644
```

Review offers the marked ones encrypted first. I answer **secret** for all three, the token too.
The fleet holds no secret in clear.

```console
$ printf 's\ns\ny\ns\ny\n' | sudo mothership review
1 of 3

  files      + /etc/wifi.conf  secret

             │ psk=WIFI-SECRET

  s secret   copy it into the type's etc/, encrypted
  a add      copy it into the type's etc/
  r revert   delete
  i ignore   p pass     q quit
› s

2 of 3

  files      + ~/.config/app  1 file

             │ ── token
             │ TOKEN-SECRET

  a add      add it to chezmoi
  s secret   add it to chezmoi, encrypted
  i ignore   p pass     q quit
› s
  That adds 1 file. Go on? [y/N] y

3 of 3

  files      + ~/.ssh/id_test  secret

             │ SSH-SECRET

  s secret   add it to chezmoi, encrypted
  a add      add it to chezmoi
  i ignore   p pass     q quit
› s

To the fleet
  commit     Review on machine: 3 added
  files      + types/workstation/etc/wifi.conf.age
             + types/workstation/users/me/home/dot_config/app/encrypted_private_token.age
             + types/workstation/users/me/home/private_dot_ssh/encrypted_private_id_test.age

Back on this machine
  files      ~ ~/.config/app  only its owner may read it

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
$ stat -c '%a' ~/.config/app/token
600
$ cd /var/lib/mothership/fleet && find types/workstation/users/me/home/private_dot_ssh types/workstation/users/me/home/dot_config types/workstation/etc/wifi.conf.age | sort
types/workstation/etc/wifi.conf.age
types/workstation/users/me/home/dot_config
types/workstation/users/me/home/dot_config/app
types/workstation/users/me/home/dot_config/app/encrypted_private_token.age
types/workstation/users/me/home/private_dot_ssh
types/workstation/users/me/home/private_dot_ssh/encrypted_private_id_test.age
$ grep -r SECRET /var/lib/mothership/fleet
[exit 1]
$ grep -c wifi /var/lib/mothership/fleet/types/workstation/system.toml
0
[exit 1]
```

An editor keeps its settings for its owner only, though they hold no secret. I add them in clear.

```console
$ mkdir -p ~/.config/editor && echo "theme = dark" > ~/.config/editor/settings &&
> chmod 600 ~/.config/editor/settings
$ printf 'a\ny\ny\n' | sudo mothership review
1 of 1

  files      + ~/.config/editor  secret  1 file

             │ ── settings
             │ theme = dark

  s secret   add it to chezmoi, encrypted
  a add      add it to chezmoi
  i ignore   p pass     q quit
› a
  That adds 1 file. Go on? [y/N] y

To the fleet
  commit     Review on machine: 1 added
  files      + types/workstation/users/me/home/dot_config/editor/private_settings

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
```

The scan doesn't guess again about a file the fleet tracks in clear, until I paste a token into
it. Review then only offers to encrypt it, and reminds me to change the token.

```console
$ echo "theme = light" > ~/.config/editor/settings && sudo mothership scan
Changed on this machine
  files      ~ ~/.config/editor/settings

→ sudo mothership review   1 to settle
$ echo "token = ghp_$(head -c 36 /dev/zero | tr '\0' x)" >> ~/.config/editor/settings
$ printf 'a\ny\n' | sudo mothership review
1 of 1

  files      ~ ~/.config/editor/settings  secret  holds what looks like a GitHub token

               │ -theme = dark
             1 │ +theme = light
             2 │ +token = ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx

  a add      copy this machine's version into chezmoi, encrypted
  r revert   write the fleet's version
  i ignore   p pass     q quit
› a
  git history keeps the version in clear, so change it.

To the fleet
  commit     Review on machine: 1 added
  files      + types/workstation/users/me/home/dot_config/editor/encrypted_private_settings.age
             - types/workstation/users/me/home/dot_config/editor/private_settings

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
```

Apply and revert write secrets decrypted, for their owner only. Review shows them decrypted.

```console
$ sudo rm /etc/wifi.conf && echo "MINE" > ~/.ssh/id_test
$ echo y | sudo mothership apply
Coming from the fleet
  files      + /etc/wifi.conf  secret

Apply? [y/N] y
  ✓ files         changed /etc/wifi.conf

✓ Applied 1 change
→ sudo mothership review   1 to settle
$ sudo stat -c '%a %U' /etc/wifi.conf && sudo cat /etc/wifi.conf
600 root
psk=WIFI-SECRET
$ printf 'r\ny\n' | sudo mothership review
1 of 1

  files      ~ ~/.ssh/id_test  secret

               │ -SSH-SECRET
             1 │ +MINE

  a add      copy this machine's version into chezmoi, encrypted
  r revert   write the fleet's version
  i ignore   p pass     q quit
› r

Back on this machine
  files      ~ ~/.ssh/id_test

Revert? [y/N] y
✓ Reverted 1 change
$ stat -c '%a' ~/.ssh/id_test && cat ~/.ssh/id_test
600
SSH-SECRET
```

A secret of `/etc` edited on the machine stays one the fleet holds: review doesn't ask whether it
is one.

```console
$ echo "psk=OTHER" | sudo install -m 600 /dev/stdin /etc/wifi.conf
$ printf 'r\ny\n' | sudo mothership review
1 of 1

  files      ~ /etc/wifi.conf  secret

               │ -psk=WIFI-SECRET
             1 │ +psk=OTHER

  a add      copy it into the type's etc/, encrypted
  r revert   write the fleet's version
  i ignore   p pass     q quit
› r

Back on this machine
  files      ~ /etc/wifi.conf

Revert? [y/N] y
✓ Reverted 1 change
$ sudo cat /etc/wifi.conf
psk=WIFI-SECRET
```

A second machine, the desktop, has its own name and keys, which the fleet doesn't know yet. I play
it on this container: I set its keys aside and name it in its own `machine.toml`. Scan says what
to run where the secrets open, and apply leaves them alone.

```console
$ sudo mv /etc/mothership/key.txt /root/laptop.txt && sudo mv /etc/mothership/signing /root/laptop-signing &&
> mv ~/.config/mothership/key.txt ~/laptop.txt
$ printf 'name = "desktop"\ntype = "workstation"\n' | sudo tee /etc/mothership/machine.toml >/dev/null
$ echo y | sudo mothership apply &>/dev/null
$ sudo mothership scan
Needs attention
  files      ? /etc/wifi.conf             locked  this machine's key isn't on its list
             ? ~/.config/app/token        locked  this machine's key isn't on its list
             ? ~/.config/editor/settings  locked  this machine's key isn't on its list
             ? ~/.ssh/id_test             locked  this machine's key isn't on its list
  keys       + desktop                    not trusted

→ sudo mothership review   5 to settle
→ On a machine that signs for the fleet, run
sudo mothership trust desktop workstation root=age1[a-z0-9]+ me=age1[a-z0-9]+ 'me=ssh-ed25519 [A-Za-z0-9+/]+' 'signing=ssh-ed25519 [A-Za-z0-9+/]+' (re)
$ echo y | sudo mothership apply
✓ Nothing to apply
→ sudo mothership review   5 to settle
```

Back on the laptop, a template takes a secret value from my home's `.secrets/` folder, which
chezmoi writes nowhere. Commit refuses it until its name says only I may read the result. The
laptop trusts the desktop, which may sign everything, and every
secret its keys read opens for it.

```console
$ sudo mv /etc/mothership/key.txt /root/desktop.txt && sudo mv /etc/mothership/signing /root/desktop-signing &&
> sudo mv /root/laptop.txt /etc/mothership/key.txt && sudo mv /root/laptop-signing /etc/mothership/signing
$ mv ~/.config/mothership/key.txt ~/desktop.txt && mv ~/laptop.txt ~/.config/mothership/key.txt
$ printf 'name = "machine"\n' | sudo tee /etc/mothership/machine.toml >/dev/null
$ cd /var/lib/mothership/fleet/types/workstation/users/me/home && mkdir .secrets &&
> echo "PROXY-SECRET" | chezmoi encrypt > .secrets/proxy-key.age &&
> echo '{{ include ".secrets/proxy-key.age" | decrypt | trim }}' > dot_proxy.tmpl &&
> echo y | sudo mothership commit "Read the proxy key"
✗ machines couldn't load the fleet after this change, so nothing changed: loading the server type: types/workstation/users/me/home/dot_proxy.tmpl reads a secret, so only its owner may read it: add `private_` to its name
[exit 1]
$ cd /var/lib/mothership/fleet/types/workstation/users/me/home && mv dot_proxy.tmpl private_dot_proxy.tmpl &&
> echo y | sudo mothership commit "Read the proxy key" >/dev/null
$ echo y | sudo mothership apply >/dev/null && echo y | sudo mothership apply >/dev/null && cat ~/.proxy && stat -c '%a' ~/.proxy
PROXY-SECRET
600
$ printf '*\ny\n' | sudo mothership trust desktop workstation root="$(sudo grep -o 'age1.*' /root/desktop.txt)" \
> me="$(grep -o 'age1.*' ~/desktop.txt)" me="$(cat ~/.ssh/id_ed25519.pub)" \
> signing="$(sudo ssh-keygen -y -f /root/desktop-signing)"
What may desktop sign?
  Enter types/workstation
  *     everything
  or folders, separated by spaces
› *

To the fleet
  commit     Trust desktop as workstation
  signs      everything
  opens      1 secret of root and 4 of me
  ssh        me
  files      + machines/desktop.toml
             ~ types/workstation/etc/wifi.conf.age
             ~ types/workstation/users/me/home/.secrets/proxy-key.age
             ~ types/workstation/users/me/home/dot_config/app/encrypted_private_token.age
             ~ types/workstation/users/me/home/dot_config/editor/encrypted_private_settings.age
             ~ types/workstation/users/me/home/private_dot_ssh/encrypted_private_id_test.age

Commit and push? [y/N] y
✓ Pushed
→ On desktop, type the code [0-9a-f]{12} (re)
```

On the desktop, everything opens. It retires the laptop and lists what to change.

```console
$ sudo mv /etc/mothership/key.txt /root/laptop.txt && sudo mv /etc/mothership/signing /root/laptop-signing &&
> sudo mv /root/desktop.txt /etc/mothership/key.txt && sudo mv /root/desktop-signing /etc/mothership/signing
$ mv ~/.config/mothership/key.txt ~/laptop.txt && mv ~/desktop.txt ~/.config/mothership/key.txt
$ printf 'name = "desktop"\n' | sudo tee /etc/mothership/machine.toml >/dev/null
$ echo y | sudo mothership apply >/dev/null
$ sudo mothership scan
✓ Nothing differs from the workstation type
$ yes | sudo mothership retire machine
To the fleet
  commit             Retire machine
  signs              machine signs nothing from now on
  files              - machines/machine.toml

Change these secrets, since the machine can still open them
  workstation/root   /etc/wifi.conf
  workstation/me     .secrets/proxy-key.age
                     ~/.config/app/token
                     ~/.config/editor/settings
                     ~/.ssh/id_test

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
$ ls /var/lib/mothership/fleet/machines
desktop.toml
$ chezmoi execute-template < /var/lib/mothership/fleet/types/workstation/users/me/home/private_dot_proxy.tmpl
PROXY-SECRET
$ find /var/lib/mothership/fleet -not -user me | wc -l
0
```

Two services of the workstation need the same token. I name both, type the token once, and one
commit holds it once in `shared/`, with a link from each service.

```console
$ cd /var/lib/mothership/fleet/types/workstation && for service in app web; do
> mkdir -p services/$service &&
> printf '[images.app]\nimage = "ghcr.io/me/app"\nversion = "1.0.0"\ndigest = "sha256:%s"\n' \
> "$(printf '1%.0s' {1..64})" > services/$service/service.toml &&
> echo 'services: {app: {}}' > services/$service/compose.yaml; done &&
> echo y | sudo mothership commit "Add app and web" >/dev/null
$ printf 'TOKEN-SHARED\ny\n' | sudo mothership secret app web token
token's value ›

To the fleet
  commit     Set token of workstation/app, workstation/web
  files      + shared/.secrets/token.age
             + types/workstation/services/app/secrets/token.age
             + types/workstation/services/web/secrets/token.age

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
$ cd /var/lib/mothership/fleet && readlink types/workstation/services/*/secrets/token.age
../../../../../shared/.secrets/token.age
../../../../../shared/.secrets/token.age
$ grep -r TOKEN-SHARED /var/lib/mothership/fleet
[exit 1]
```
