# Review takes its answers from a file

The machine follows its fleet. Then I install `beta`, add config for a new app and edit
`/etc/fleet.conf`.

```console
$ echo y | sudo mothership apply &>/dev/null
$ sudo pacman -S --noconfirm beta &>/dev/null
$ mkdir -p ~/.config/newapp && echo "theme = dark" > ~/.config/newapp/settings.ini
$ echo "mine = yes" | sudo tee -a /etc/fleet.conf >/dev/null
```

Another tool reads the scan as JSON. The digest covers the fleet's commit and every item, with
what it shows and the answers it takes.

```console
$ sudo mothership scan --json | tee /tmp/scan.json
{
  "digest": "[0-9a-f]{64}", (re)
  "commit": "[0-9a-f]{40}", (re)
  "items": [
    {
      "section": "machine",
      "area": "Packages",
      "kind": "package",
      "change": "added",
      "user": null,
      "subject": "beta",
      "detail": "installed",
      "note": "An app the fleet never lists",
      "secret": false,
      "preview": [],
      "answers": [
        {
          "answer": "add",
          "does": "add it to `packages` in system.toml"
        },
        {
          "answer": "revert",
          "does": "uninstall"
        },
        {
          "answer": "ignore",
          "does": "ignore it from now on"
        },
        {
          "answer": "pass",
          "does": "ask again at the next review"
        }
      ]
    },
    {
      "section": "machine",
      "area": "Files",
      "kind": "home",
      "change": "added",
      "user": "me",
      "subject": "~/.config/newapp",
      "detail": "new",
      "note": "1 file",
      "secret": false,
      "preview": [
        "── settings.ini",
        "theme = dark"
      ],
      "answers": [
        {
          "answer": "add",
          "does": "add it to chezmoi"
        },
        {
          "answer": "secret",
          "does": "add it to chezmoi, encrypted"
        },
        ...
      ]
    },
    {
      "section": "machine",
      "area": "Files",
      "kind": "etc",
      "change": "edited",
      "user": null,
      "subject": "/etc/fleet.conf",
      "detail": "edited",
      "note": "",
      "secret": false,
      "preview": [
        "@@ -1 +1,2 @@",
        " managed = yes",
        "+mine = yes"
      ],
      ...
    }
  ],
  "refused": null
}
```

Answers that follow an older scan change nothing once the machine moved on.

```console
$ digest=$(sed -n 's/^  "digest": "\(.*\)",$/\1/p' /tmp/scan.json) &&
> printf '{"digest": "%s", "answers": {"0": "add", "1": "add"}}' "$digest" > /tmp/answers.json
$ echo "theme = light" > ~/.config/newapp/settings.ini
$ sudo mothership review --answers /tmp/answers.json
Error: the machine or the fleet changed since the scan these answers follow, so nothing changed: scan again
[exit 1]
```

Once the tool scans again, review checks every answer before it changes anything, and
refuses one the item doesn't take.

```console
$ sudo mothership scan --json | sed -n 's/^  "digest": "\(.*\)",$/\1/p' > /tmp/digest &&
> printf '{"digest": "%s", "answers": {"1": "revert"}}' "$(cat /tmp/digest)" > /tmp/answers.json
$ sudo mothership review --answers /tmp/answers.json
Error: item 1, ~/.config/newapp, takes add, secret, ignore, pass, not revert
[exit 1]
```

Review adds `beta` and the new app, ignores the edit, and answers yes to its own questions.

```console
$ printf '{"digest": "%s", "answers": {"0": "add", "1": "add", "2": "ignore"}}' "$(cat /tmp/digest)" > /tmp/answers.json
$ sudo mothership review --answers /tmp/answers.json
  That adds 1 file. Go on [y/N]? y
2 added, 1 ignored
Review on machine: 2 added, 1 ignored:
  M types/workstation/ignore.txt
  M types/workstation/system.toml
  A types/workstation/users/me/home/dot_config/newapp/settings.ini
Commit and push [y/N]? y
Committed [0-9a-f]{12} Review on machine: 2 added, 1 ignored (re)
$ sudo mothership scan
✓ Nothing differs from the workstation type
\d+ ignored (re)
```
