# A Debian machine follows its fleet with apt

The machine runs Debian, so mothership reads dpkg's database and installs with apt. The fleet
lists `alpha` and `gamma` and holds `/etc/fleet.conf`.

```console
$ sudo mothership scan
Coming from the fleet
  packages   + alpha
             + gamma
  files      + /etc/fleet.conf

→ sudo mothership apply   3 to bring in
$ echo y | sudo mothership apply
Coming from the fleet
  packages   + alpha
             + gamma
  files      + /etc/fleet.conf

Apply? [y/N] y
...
  ✓ packages      installed alpha and gamma
  ✓ files         changed /etc/fleet.conf

✓ Applied 3 changes
$ dpkg-query -W -f '${Package} ${db:Status-Abbrev}\n' alpha gamma
alpha ii
gamma ii
$ sudo mothership scan
✓ Nothing differs from the server type
```

I install `beta` from apt's sources and `omega`, which I built, and I edit the config file
`gamma` ships. Scan tells which package owns the file.

```console
$ sudo apt-get install -y beta > /dev/null 2>&1
$ sudo dpkg -i /local/omega_1_all.deb > /dev/null
$ echo "volume = 11" | sudo tee /etc/gamma.conf > /dev/null
$ sudo mothership scan
Changed on this machine
  packages   + beta             An app the fleet never lists
             + omega            An app built on this machine
  files      ~ /etc/gamma.conf  owned by gamma

→ sudo mothership review   3 to settle
```

Review adds `beta`. apt can't install `omega`, so review refuses it and I pass. The
file's diff and its revert both come from the package apt keeps in its cache.

```console
$ printf 'a\na\np\nr\ny\n' | sudo mothership review
1 of 3

  packages   + beta  An app the fleet never lists

  a add      add it to `packages` in system.toml
  r revert   uninstall
  i ignore   p pass     q quit
› a

2 of 3

  packages   + omega  An app built on this machine

  a add      add it to `packages` in system.toml
  r revert   uninstall
  i ignore   p pass     q quit
› a
✗ it is in none of apt's sources. List it in `built_packages` by hand, with where it comes from
› p

3 of 3

  files      ~ /etc/gamma.conf  owned by gamma

               │ -volume = 5
             1 │ +volume = 11

  a add      copy it into the type's etc/
  s secret   copy it into the type's etc/, encrypted
  r revert   restore the package's version
  i ignore   p pass     q quit
› r

To the fleet
  commit     Review on machine: 1 added
  files      ~ types/server/system.toml

Back on this machine
  files      ~ /etc/gamma.conf  restore the package's version

Commit, push and revert? [y/N] y
✓ Pushed [0-9a-f]{12} and reverted 1 change (re)
→ sudo mothership review   1 to settle
$ cat /etc/gamma.conf
volume = 5
$ git -C /var/lib/mothership/fleet show -U0 HEAD | grep '^[+-] '
+  "beta",
```

The fleet drops `alpha` and `gamma`. Apply removes `gamma` and deletes its unedited config
file, without running its purge script, and keeps `alpha`, which `epsilon` needs, as a
dependency.

```console
$ sudo apt-get install -y epsilon > /dev/null 2>&1
$ cd /var/lib/mothership/fleet &&
> sed -i '/"alpha",/d; /"gamma",/d' types/server/system.toml
> echo y | sudo mothership commit "Drop alpha and gamma" >/dev/null
$ echo y | sudo mothership apply
Coming from the fleet
  packages   - alpha  A library other packages need
             - gamma  An app with a config file

Apply? [y/N] y
...
  ✓ packages      uninstalled gamma
                  alpha stays installed, as epsilon needs it

✓ Applied 2 changes
→ sudo mothership review   2 to settle
$ dpkg-query -W -f '${Package} ${db:Status-Abbrev}\n' alpha epsilon
alpha ii
epsilon ii
$ apt-mark showauto alpha
alpha
$ dpkg-query -W -f '${db:Status-Abbrev}\n' gamma
rc
$ ls /etc/gamma.conf
ls: cannot access '/etc/gamma.conf': No such file or directory
[exit 2]
```

When the fleet lists `gamma` again, apply brings its config file back with it.

```console
$ cd /var/lib/mothership/fleet &&
> git revert --no-commit HEAD && echo y | sudo mothership commit "List alpha and gamma again" >/dev/null
$ echo y | sudo mothership apply > /dev/null
$ cat /etc/gamma.conf
volume = 5
```
