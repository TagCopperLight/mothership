# Binaries from a release follow the fleet

The machine follows its fleet. I put a binary of my own in `/usr/local/bin`. Scan reports it,
and review offers only to delete it, since the fleet can't rebuild it.

```console
$ echo y | sudo mothership apply &>/dev/null
$ echo mine | sudo install -m 755 /dev/stdin /usr/local/bin/handmade
$ sudo mothership scan | grep -A1 Binaries
  Binaries
    + /usr/local/bin/handmade  not in the fleet
```

The fleet adds psst's release. The machine has no network here, so I copy the binary the
release would bring by hand: once its hash matches the fleet's, apply has nothing to do.

```console
$ printf 'relay 1.2.0\n' | sudo install -m 755 /dev/stdin /usr/local/bin/psst-relay
$ cd /var/lib/mothership/fleet && sha=$(sha256sum /usr/local/bin/psst-relay | cut -d' ' -f1) &&
> printf '\n[releases.psst]\nrepo = "me/psst"\nversion = "1.2.0"\nbinaries.psst-relay = { asset = "psst-relay-x86_64", sha256 = "%s" }\n' "$sha" >> types/workstation/system.toml &&
> echo y | sudo mothership commit "Run psst's relay" >/dev/null
$ echo y | sudo mothership apply
1 changed on this machine, for sudo mothership review
Nothing to apply.
```

The fleet moves psst to 1.3.0. Apply would download the new binary, and fails loudly without a
network, leaving the old one in place.

```console
$ cd /var/lib/mothership/fleet && sed -i 's/1.2.0/1.3.0/; s/sha256 = "[0-9a-f]*"/sha256 = "'"$(printf 1%.0s {1..64})"'"/' types/workstation/system.toml &&
> echo y | sudo mothership commit "Move psst to 1.3.0" >/dev/null
$ echo y | sudo mothership apply
Coming from the fleet · 1
  Binaries
    ~ /usr/local/bin/psst-relay  update

1 changed on this machine, for sudo mothership review
Apply [y/N]? y
Error: reaching https://github.com/me/psst/releases/download/v1.3.0/psst-relay-x86_64: .* (re)
[exit 1]
$ cat /usr/local/bin/psst-relay
relay 1.2.0
```

I edit the binary by hand. Apply leaves it alone, and review can't add it.

```console
$ echo mine | sudo tee /usr/local/bin/psst-relay >/dev/null
$ echo n | sudo mothership apply
Left alone, since they were edited on this machine:
  Binaries
    ~ /usr/local/bin/psst-relay  edited

2 changed on this machine, for sudo mothership review
Nothing to apply.
```

Review deletes my own binary when I revert it.

```console
$ printf 'r\np\ny\n' | sudo mothership review
[1/2] Binaries
    + /usr/local/bin/handmade  not in the fleet
  r  revert      delete
  can't add: the fleet can't rebuild a binary made by hand
  i ignore · p pass · q quit
  › r
[2/2] Binaries
    ~ /usr/local/bin/psst-relay  edited
  r  revert      download the fleet's version
  can't add: the fleet can't rebuild a binary made by hand
  i ignore · p pass · q quit
  › p
1 reverted, 1 passed
Then on this machine:
  /usr/local/bin/handmade: delete
Revert them [y/N]? y
...
$ ls /usr/local/bin/handmade
ls: cannot access '/usr/local/bin/handmade': No such file or directory
[exit 2]
```
