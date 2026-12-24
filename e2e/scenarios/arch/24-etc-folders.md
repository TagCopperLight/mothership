# Review adds a new folder of /etc

The machine follows its fleet, which trusts its keys, so review can encrypt root's secrets.

```console
$ echo y | sudo mothership apply &>/dev/null
$ yes | sudo mothership trust machine workstation root="$(sudo grep -o 'age1.*' /etc/mothership/key.txt)" \
> me="$(grep -o 'age1.*' ~/.config/mothership/key.txt)" >/dev/null
```

I set up a VPN client: its config and a script anyone can read, and a key only root can read. I
also add an app's folder, with nothing secret in it.

```console
$ sudo mkdir /etc/vpn /etc/app
$ echo "remote vpn.example.com" | sudo install -m 644 /dev/stdin /etc/vpn/client.conf
$ echo "ip link set tun0 up" | sudo install -m 755 /dev/stdin /etc/vpn/up.sh
$ echo "KEY-SECRET" | sudo install -m 600 /dev/stdin /etc/vpn/client.key
$ echo "theme = dark" | sudo install -m 644 /dev/stdin /etc/app/settings.conf
$ echo "read me" | sudo install -m 644 /dev/stdin /etc/app/README
$ sudo mothership scan
Changed on this machine
  files      + /etc/app  2 files
             + /etc/vpn  secret  1 of 3 files
             + /etc/vpn  2 of 3 files

→ sudo mothership review   3 to settle
```

Scan guesses the key is a secret, so the VPN folder shows as two items: the key, and the rest. I
open the app's folder to answer file by file, add the key encrypted, and ignore the rest.

```console
$ printf 'o\np\na\ns\ny\ni\ny\n' | sudo mothership review
1 of 3

  files      + /etc/app  2 files

             │ ── README
             │ read me
             │ ── settings.conf
             │ theme = dark

  a add      copy it into the type's etc/
  s secret   copy it into the type's etc/, encrypted
  r revert   delete
  o open     ask about each of its 2 files
  i ignore   p pass     q quit
› o

1 of 4

  files      + /etc/app/README

             │ read me

  a add      copy it into the type's etc/
  s secret   copy it into the type's etc/, encrypted
  r revert   delete
  i ignore   p pass     q quit
› p

2 of 4

  files      + /etc/app/settings.conf

             │ theme = dark

  a add      copy it into the type's etc/
  s secret   copy it into the type's etc/, encrypted
  r revert   delete
  i ignore   p pass     q quit
› a

3 of 4

  files      + /etc/vpn  secret  1 of 3 files

             │ ── client.key
             │ KEY-SECRET

  s secret   copy it into the type's etc/, encrypted
  a add      copy it into the type's etc/
  r revert   delete
  i ignore   p pass     q quit
› s
That adds 1 file. Go on? [y/N] y

4 of 4

  files      + /etc/vpn  2 of 3 files

             │ ── client.conf
             │ remote vpn.example.com
             │ ── up.sh
             │ ip link set tun0 up

  a add      copy it into the type's etc/
  s secret   copy it into the type's etc/, encrypted
  r revert   delete
  o open     ask about each of its 2 files
  i ignore   p pass     q quit
› i

To the fleet
  commit     Review on machine: 2 added, 1 ignored
  files      + types/workstation/etc/app/settings.conf
             + types/workstation/etc/vpn/client.key.age
             ~ types/workstation/ignore.txt

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
→ sudo mothership review   1 to settle
```

The fleet holds the key encrypted, and ignores the VPN's other files one by one, so the app's
README is all that's left.

```console
$ cd /var/lib/mothership/fleet/types/workstation && find etc/app etc/vpn | sort
etc/app
etc/app/settings.conf
etc/vpn
etc/vpn/client.key.age
$ grep -r SECRET /var/lib/mothership/fleet
[exit 1]
$ tail -2 /var/lib/mothership/fleet/types/workstation/ignore.txt
etc /etc/vpn/client.conf
etc /etc/vpn/up.sh
$ sudo mothership scan
Changed on this machine
  files      + /etc/app/README

→ sudo mothership review   1 to settle
```
