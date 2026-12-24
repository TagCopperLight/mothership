# Sync

Changes flow both ways between the fleet and each machine. Apply brings the fleet's changes to the machine. Scan and review bring the machine's changes back to the fleet, or undo them. Part of [MOTHERSHIP](../MOTHERSHIP.md).

## Requirements

1. When the fleet asks for it, a push reaches every online machine within a minute, and a machine that was off catches up when it starts or its network comes back.
2. The fleet says whether machines apply on their own or only when someone runs apply, and has no default, so every owner knows which one their machines do.
3. Apply never undoes a change made on the machine: it leaves it and says so.
4. A machine applies only signed commits ([TRUST](TRUST.md)), and stops when its `main` and the remote's have split.
5. Another tool, such as psst, can carry a machine's differences to the owner and bring the answers back, so review can happen away from the machine.
6. Review changes nothing until the owner confirms all answers at once.
7. Review puts something in the fleet only when the fleet can rebuild it.

## Apply

`mothership.toml` sets `apply = "automatic"` or `apply = "manual"`, and mothership refuses a fleet without it. With `automatic`, every machine checks the remote's `main` each minute and applies when it moved, when the machine has restarted since its last apply, or some time after a failed apply. The automatic apply answers yes to every question and writes what it did, or why it failed, to the journal under the topic `mothership` ([PROBE](PROBE.md)), titled with what changed grouped by verb, such as "Updated mothership to 2.9.0 and changed tag's chezmoi config". With `manual`, nothing runs until someone runs `sudo mothership apply`. Mothership runs one command at a time: a second one waits and says so.

Apply checks the new commits' signatures, then brings only the fleet's changes since its last apply: it installs what the fleet added, writes what it changed and removes what it dropped. A package removed by hand stays removed and shows in scan until review settles it. A file edited on the machine and changed in the fleet is left alone. When a file in `/etc` changes, the running units the type names as its readers restart, and so does a running timer whose unit changed. Apply doesn't upgrade packages. On a terminal, each step takes one line, and what a tool printed shows only when its step fails. Elsewhere, such as the journal, all of it stays. Without a network, apply and scan work from the last fleet the machine fetched.

## Scan

`mothership scan` sorts what differs from the type in three groups: **Changed on this machine** (review settles it), **Coming from the fleet** (the next apply does it), and **Needs attention** (neither side alone can, such as a refused commit, an untrusted key or a rolled-back service).

Scan looks at packages (AUR included), tools installed outside the package manager (`bun`, `cargo install`, `uv tool`, AppImages, `~/.local/bin`), `/usr/local/bin` ([RELEASES](RELEASES.md)), tracked files including `/etc`, untracked config in `~/.config`, `~` and `~/.local/share`, enabled services, settings stored as data such as dconf, new secrets ([SECRETS](SECRETS.md)), unlisted accounts, unlinked shared files, and containers or data no service owns ([SERVICES](SERVICES.md)). It leaves out firmware and new git clones.

## Review

Review walks through each difference and asks who is right:

- **add**: the machine is right, and the fleet takes its version, encrypted when it's a secret.
- **revert**: the fleet is right, and the machine undoes the change.
- **ignore**: the type's ignore list gets it.
- **pass**: the next review asks again.
- **shared** and **shared-secret**: several homes gained the same file, so the fleet keeps it once in `shared/` and each home links it ([FLEET](FLEET.md)).
- **open**: on a new `/etc` folder, a deleted folder, or a dconf section, asks about each item instead.

Review offers **add** only when the fleet can rebuild the item: a tool must come from a registry, a git branch or an installer command the user lists. A package no repository has goes by hand in the type's `built_packages`, which apply never installs. An edit to a chezmoi template's plain text goes back into the template; an edit to its `{{ }}` parts is left to the owner.

Nothing changes while the owner answers. At the end, review shows the commit and the reverts and asks once, so Ctrl-C or a no leaves everything as it was. A machine that may only sign some folders refuses answers outside them.

`mothership scan --json` prints the differences with a digest of their state, and `mothership review --answers <file>` takes `{"digest": …, "answers": {"<position>": "add"}}`, refusing all of them when the digest no longer matches.
