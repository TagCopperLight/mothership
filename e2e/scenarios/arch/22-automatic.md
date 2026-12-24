# Machines apply the fleet on their own

The fleet asks machines to apply on their own. Apply then installs a timer that runs
`mothership-poll.service` every minute, which starts `mothership-apply.service` only when an apply
is due.

```console
$ echo y | sudo mothership apply &>/dev/null
$ cd /var/lib/mothership/fleet && sed -i 's/^apply = .*/apply = "automatic"/' mothership.toml &&
> git add mothership.toml && echo y | sudo mothership commit "Apply on its own" >/dev/null
$ echo y | sudo mothership apply
Coming from the fleet
  services   + mothership-apply.timer  mothership.toml says apply = "automatic"

Apply? [y/N] y
  ✓ services      turned automatic apply on

✓ Applied 1 change
$ grep mothership-apply /var/log/systemctl.log
enable -- mothership-apply.timer
restart -- mothership-apply.timer
$ sudo mkdir -p /etc/systemd/system/timers.target.wants &&
> sudo ln -s ../mothership-apply.timer /etc/systemd/system/timers.target.wants/
$ sudo mothership scan | grep -c mothership-
0
[exit 1]
```

The first poll since the machine started triggers `mothership-apply.service`. Once applied, the next
poll has nothing new to apply, so it does not start `mothership-apply.service`.

```console
$ sudo mothership poll --trigger && tail -1 /var/log/systemctl.log
start --no-block -- mothership-apply.service
$ sudo mothership poll --apply | tail -1
✓ Nothing to apply
$ sudo mothership poll --trigger && grep -c "start --no-block -- mothership-apply.service" /var/log/systemctl.log
1
```

A push reaches the machine at the next poll. While another mothership command runs, poll waits for
the next minute without touching `mothership-apply.service`.

```console
$ cd /var/lib/mothership/fleet && printf 'pushed = yes\n' > types/workstation/etc/pushed.conf &&
> echo y | sudo mothership commit "Push a file" >/dev/null
$ sudo cat /etc/pushed.conf
cat: /etc/pushed.conf: No such file or directory
[exit 1]
$ sudo flock /var/lib/mothership/lock mothership poll --trigger
$ grep -c "start --no-block -- mothership-apply.service" /var/log/systemctl.log
1
$ sudo mothership poll --trigger && grep -c "start --no-block -- mothership-apply.service" /var/log/systemctl.log
2
$ sudo mothership poll --apply >/dev/null && sudo cat /etc/pushed.conf
pushed = yes
```

A command started by hand while another runs waits for it, and says so.

```console
$ (sudo flock /var/lib/mothership/lock sleep 3 &) && sleep 1 && sudo mothership scan 2>&1 >/dev/null
Waiting for another mothership command to finish…
```

systemd keeps a running timer on its old schedule after its unit file changes, so apply restarts a
timer whose file it changes.

```console
$ cd /var/lib/mothership/fleet && mkdir -p types/workstation/etc/systemd/system &&
> printf '[Timer]\nOnCalendar=daily\n' > types/workstation/etc/systemd/system/backup.timer &&
> git add types && echo y | sudo mothership commit "Back up daily" >/dev/null
$ echo y | sudo mothership apply >/dev/null && cd /var/lib/mothership/fleet &&
> sed -i 's/daily/hourly/' types/workstation/etc/systemd/system/backup.timer &&
> git add types && echo y | sudo mothership commit "Back up hourly" >/dev/null
$ echo y | sudo mothership apply | tail -1
✓ Applied 1 change
```

Once the fleet says `manual`, apply removes the timer and both services.

```console
$ cd /var/lib/mothership/fleet && sed -i 's/^apply = .*/apply = "manual"/' mothership.toml &&
> git add mothership.toml && echo y | sudo mothership commit "Apply by hand" >/dev/null
$ sudo mothership poll >/dev/null && ls /etc/systemd/system/ | grep -c mothership-
0
[exit 1]
$ grep mothership-apply /var/log/systemctl.log
enable -- mothership-apply.timer
restart -- mothership-apply.timer
start --no-block -- mothership-apply.service
start --no-block -- mothership-apply.service
disable --now -- mothership-apply.timer
```
