# A layer shares system files between types

The machine follows its fleet. Then I write a `relay` layer, with the `beta` package and
`/etc/relay.conf`, and include it in the workstation type.

```console
$ echo y | sudo mothership apply &>/dev/null
$ cd /var/lib/mothership/fleet &&
> mkdir -p layers/relay/etc &&
> echo 'packages = ["beta"]' > layers/relay/system.toml &&
> echo "port = 1" > layers/relay/etc/relay.conf &&
> sed -i '1i include = ["relay"]' types/workstation/system.toml &&
> echo y | sudo mothership commit "Include the relay layer" >/dev/null
$ echo y | sudo mothership apply
Coming from the fleet · 2
  Packages
    + beta              install
  Files
    + /etc/relay.conf  create

Apply [y/N]? y
...
$ cat /etc/relay.conf
port = 1
```

I change the port on the machine. Review offers to copy it back into the layer, which every type
including it gets, and offers no secret, since a layer holds none.

```console
$ echo "port = 2" | sudo tee /etc/relay.conf >/dev/null
$ printf 'a\ny\n' | sudo mothership review
[1/1] Files
    ~ /etc/relay.conf  edited
      @@ -1 +1 @@
      -port = 1
      +port = 2
  a  add         copy it into the relay layer's etc/, which every type including it gets
  r  revert      write the fleet's version
  i ignore · p pass · q quit
  › a
1 added
Review on machine: 1 added:
  M layers/relay/etc/relay.conf
Commit and push [y/N]? y
Committed [0-9a-f]{12} Review on machine: 1 added (re)
$ cat /var/lib/mothership/fleet/layers/relay/etc/relay.conf
port = 2
```

Commit refuses a layer that holds a file the type holds too, as the machine couldn't load the
fleet.

```console
$ cd /var/lib/mothership/fleet &&
> cp types/workstation/etc/fleet.conf layers/relay/etc/ &&
> echo y | sudo mothership commit "Hold fleet.conf twice" 2>&1 | tail -1
Error: machines couldn't load the fleet after this change, so nothing changed: loading the workstation type: etc/fleet.conf is both in the workstation type and in the relay layer
```
