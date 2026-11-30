# Binaries from a release on Debian

The fleet adds psst's release to the server type. The machine has no network here, so I copy
the binary the release would bring by hand. Once its hash matches the fleet's, scan reports
only the binary of my own.

```console
$ echo y | sudo mothership apply > /dev/null 2>&1
$ printf 'relay 1.2.0\n' | sudo install -m 755 /dev/stdin /usr/local/bin/psst-relay
$ echo mine | sudo install -m 755 /dev/stdin /usr/local/bin/handmade
$ cd /var/lib/mothership/fleet && sha=$(sha256sum /usr/local/bin/psst-relay | cut -d' ' -f1) &&
> printf '\n[releases.psst]\nrepo = "me/psst"\nversion = "1.2.0"\nbinaries.psst-relay = { asset = "psst-relay-x86_64", sha256 = "%s" }\n' "$sha" >> types/server/system.toml &&
> echo y | sudo mothership commit "Run psst's relay" > /dev/null
$ echo y | sudo mothership apply > /dev/null 2>&1
$ sudo mothership scan
Changed on this machine · 1
  Binaries
    + /usr/local/bin/handmade  not in the fleet

1 to review     sudo mothership review
\d+ ignored (re)
```
