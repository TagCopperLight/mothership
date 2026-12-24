# Review adds a group a listed package's install script creates

Debian packages create their groups in their install scripts. `lambda`'s creates the `lambda`
group. I install it, add it to the fleet, then join its group and one I make by hand.

```console
$ echo y | sudo mothership apply > /dev/null 2>&1
$ sudo apt-get install -y lambda > /dev/null 2>&1
$ printf 'a\ny\n' | sudo mothership review > /dev/null
$ sudo groupadd mine && sudo gpasswd -a me lambda > /dev/null && sudo gpasswd -a me mine > /dev/null
```

A new machine of the type would get `lambda`'s group from the package, so review offers to add
it. Nothing the fleet lists creates `mine`.

```console
$ printf 'a\np\ny\n' | sudo mothership review
1 of 2

  account    + group lambda

  a add      add it to `groups` in user.toml
  r revert   leave
  i ignore   p pass     q quit
› a

2 of 2

  account    + group mine

  can't add: no package the fleet lists creates this group
  r revert   leave
  i ignore   p pass     q quit
› p

To the fleet
  commit     Review on machine: 1 added
  files      ~ types/server/users/me/user.toml

Commit and push? [y/N] y
✓ Pushed [0-9a-f]{12} (re)
→ sudo mothership review   1 to settle
$ grep groups /var/lib/mothership/fleet/types/server/users/me/user.toml
groups = ["sudo", "lambda"]
```
