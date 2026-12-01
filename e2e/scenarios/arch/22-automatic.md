# Machines apply the fleet on their own

The fleet asks machines to apply on their own. Apply then installs a timer that runs
`mothership poll` every minute.

```console
$ echo y | sudo mothership apply &>/dev/null
$ cd /var/lib/mothership/fleet && sed -i 's/^apply = .*/apply = "automatic"/' mothership.toml &&
> git add mothership.toml && echo y | sudo mothership commit "Apply on its own" >/dev/null
$ echo y | sudo mothership apply
Coming from the fleet · 1
  Services
    + mothership-apply.timer  install and start it  mothership.toml says apply = "automatic"

Apply [y/N]? y
$ grep mothership-apply /var/log/systemctl.log
enable --now -- mothership-apply.timer
$ sudo mkdir -p /etc/systemd/system/timers.target.wants &&
> sudo ln -s ../mothership-apply.timer /etc/systemd/system/timers.target.wants/
$ sudo mothership scan | grep -c mothership-apply
0
[exit 1]
```

The first poll since the machine started applies. The next one has nothing new to apply, so it
does nothing.

```console
$ sudo mothership poll | tail -1
Nothing to apply.
$ sudo mothership poll
```

A push reaches the machine at the next poll. While another mothership command runs, poll waits for
the next minute.

```console
$ cd /var/lib/mothership/fleet && printf 'pushed = yes\n' > types/workstation/etc/pushed.conf &&
> echo y | sudo mothership commit "Push a file" >/dev/null
$ sudo cat /etc/pushed.conf
cat: /etc/pushed.conf: No such file or directory
[exit 1]
$ sudo flock /var/lib/mothership/lock mothership poll
$ sudo mothership poll >/dev/null && sudo cat /etc/pushed.conf
pushed = yes
```

Once the fleet says `manual`, apply removes the timer.

```console
$ cd /var/lib/mothership/fleet && sed -i 's/^apply = .*/apply = "manual"/' mothership.toml &&
> git add mothership.toml && echo y | sudo mothership commit "Apply by hand" >/dev/null
$ sudo mothership poll >/dev/null && ls /etc/systemd/system/ | grep -c mothership-apply
0
[exit 1]
$ grep mothership-apply /var/log/systemctl.log
enable --now -- mothership-apply.timer
disable --now -- mothership-apply.timer
```
