# Templates in /etc and machine data

A home template and an `/etc` template both read `.machine`, and an `/etc` template can read a
secret from `etc/.secrets/`.

```console
$ echo y | sudo mothership apply &>/dev/null
$ yes | sudo mothership trust machine workstation root="$(sudo grep -o 'age1.*' /etc/mothership/key.txt)" >/dev/null
$ printf 'top-secret-for-machine\n' | sudo install -m 600 /dev/stdin /etc/temp-secret
$ printf 's\ny\n' | sudo mothership review >/dev/null
$ cd /var/lib/mothership/fleet &&
> mkdir -p types/workstation/etc/.secrets &&
> mv types/workstation/etc/temp-secret.age types/workstation/etc/.secrets/key-machine.age &&
> printf 'machine = {{ .machine }}\nprofile = {{ .profile }}\ncolor = blue\n' > types/workstation/etc/sample.conf.tmpl &&
> printf '{{ include (printf ".secrets/key-%%s.age" .machine) | decrypt }}' > types/workstation/etc/secret.key.tmpl &&
> printf 'machine = {{ .machine }}\n' > types/workstation/users/me/home/dot_machinerc.tmpl &&
> echo y | sudo mothership commit "Add etc and home templates" >/dev/null
$ sudo rm -f /etc/temp-secret
$ echo y | sudo mothership apply &>/dev/null
$ cat ~/.machinerc
machine = machine
$ cat /etc/sample.conf
machine = machine
profile = workstation
color = blue
$ sudo cat /etc/secret.key
top-secret-for-machine
$ stat -c '%a' /etc/secret.key
600
```

```console
$ sudo mothership scan
✓ Nothing differs from the workstation type
```

Editing plain text in `/etc/sample.conf` lets review save the change back into the template while
keeping `{{ .machine }}`, and editing the templated line is refused.

```console
$ sudo sed -i 's/blue/red/' /etc/sample.conf
$ printf 'a\ny\n' | sudo mothership review
1 of 1

  files      ~ /etc/sample.conf

             1 │  machine = machine
             2 │  profile = workstation
               │ -color = blue
             3 │ +color = red

  a add      copy it into the type's etc/
  s secret   copy it into the type's etc/, encrypted
  r revert   write the fleet's version
  i ignore   p pass     q quit
› a

To the fleet
  commit     Review on machine: 1 added
  files      ~ types/workstation/etc/sample.conf.tmpl

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
$ cat /var/lib/mothership/fleet/types/workstation/etc/sample.conf.tmpl
machine = {{ .machine }}
profile = {{ .profile }}
color = red
$ sudo sed -i 's/machine = machine/machine = other/' /etc/sample.conf
$ printf 'a\np\n' | sudo mothership review
1 of 1

  files      ~ /etc/sample.conf

               │ -machine = machine
             1 │ +machine = other
             2 │  profile = workstation
             3 │  color = red

  a add      copy it into the type's etc/
  s secret   copy it into the type's etc/, encrypted
  r revert   write the fleet's version
  i ignore   p pass     q quit
› a
✗ types/workstation/etc/sample.conf.tmpl is a template, and this change touches its {{ }} parts: edit it by hand
› p

Nothing changed
→ sudo mothership review   1 to settle
```
