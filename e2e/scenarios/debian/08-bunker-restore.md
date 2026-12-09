# Install restores data with bunker before starting timers

A server whose fleet configures bunker holds back `bunker.timer` and automatic apply until
`bunker restore --all` succeeds. Here, a stand-in `/usr/local/bin/bunker` checks that
`/etc/bunker/config.toml` is already in place and neither timer has been enabled yet.

```console
$ echo y | sudo mothership apply &>/dev/null
$ cd /var/lib/mothership/fleet &&
> mkdir -p types/server/etc/bunker types/server/etc/systemd/system &&
> printf 'primary = "backup"\n' > types/server/etc/bunker/config.toml &&
> printf '[Timer]\nOnCalendar=daily\n' > types/server/etc/systemd/system/bunker.timer &&
> sed -i '1i services = ["bunker.timer"]' types/server/system.toml &&
> sed -i 's/^apply = .*/apply = "automatic"/' mothership.toml &&
> git add -A && echo y | sudo mothership commit "Configure bunker" >/dev/null
$ git clone -q --bare /var/lib/mothership/fleet ~/fleet.git
$ sudo rm -rf /var/lib/mothership /etc/mothership /etc/bunker /var/log/systemctl.log
$ printf '%s\n' \
> '#!/bin/sh' \
> 'echo "bunker $*" >> /var/log/bunker.log' \
> 'test -f /etc/bunker/config.toml || exit 2' \
> 'if [ -f /var/log/systemctl.log ]; then' \
> '  grep -q "enable.*bunker.timer" /var/log/systemctl.log && exit 3' \
> '  grep -q "enable.*mothership-apply.timer" /var/log/systemctl.log && exit 4' \
> 'fi' \
> 'if [ -f /tmp/bunker-fail ]; then' \
> '  echo "no repository reachable" >&2' \
> '  exit 1' \
> 'fi' \
> 'echo restored > /var/lib/restored-data' | sudo tee /usr/local/bin/bunker >/dev/null
$ sudo chmod 755 /usr/local/bin/bunker
```

When `bunker restore --all` cannot reach its repository yet, install stops with an error and leaves
the timers held back so nothing runs on empty data.

```console
$ touch /tmp/bunker-fail
$ printf 'r\n%s\nv\n\ny\n' "$(grep AGE-SECRET ~/recovery.txt)" |
> sudo mothership install --admin me --fleet /home/me/fleet.git --type server --hostname box --remove-unlisted no 2>&1 |
> tail -1
Error: bunker restore --all failed: services are still stopped so nothing starts empty. Fix the error above and run `sudo mothership install` again, or pass --skip-restore to start without restoring: /usr/local/bin/bunker restore --all failed
$ grep -E 'enable.*(bunker\.timer|mothership-apply\.timer)' /var/log/systemctl.log
[exit 1]
$ sudo test -f /var/lib/mothership/restore-pending
```

Once the repository is reachable, running install again resumes at the restore step, clears the
pending marker, and enables the held-back timers.

```console
$ rm /tmp/bunker-fail
$ sudo mothership install --remove-unlisted no >/dev/null
$ cat /var/lib/restored-data
restored
$ sudo test -f /var/lib/mothership/restore-pending
[exit 1]
$ grep -E 'enable --now -- bunker\.timer|enable -- mothership-apply\.timer' /var/log/systemctl.log
enable --now -- bunker.timer
enable -- mothership-apply.timer
```

Running install again on an already-restored machine does not run `bunker restore --all` a second
time.

```console
$ sudo mothership install --remove-unlisted no >/dev/null
$ wc -l < /var/log/bunker.log
2
```

Passing `--skip-restore` starts fresh without invoking bunker, enabling the timers right away.

```console
$ sudo rm -rf /var/lib/mothership /etc/mothership /etc/bunker /var/log/bunker.log /var/log/systemctl.log
$ touch /tmp/bunker-fail
$ printf 'r\n%s\nv\n\ny\n' "$(grep AGE-SECRET ~/recovery.txt)" |
> sudo mothership install --admin me --fleet /home/me/fleet.git --type server --hostname fresh --remove-unlisted no --skip-restore &>/dev/null
$ test -e /var/log/bunker.log
[exit 1]
$ grep 'enable --now -- bunker.timer' /var/log/systemctl.log
enable --now -- bunker.timer
```
