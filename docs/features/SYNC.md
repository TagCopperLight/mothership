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

## Design

```mermaid
flowchart LR
    git[("Fleet repo")] -- "apply" --> machine["Machine"]
    machine -- "scan" --> diffs["Differences"]
    diffs -- "terminal or psst" --> owner(["Owner"])
    owner -- "review" --> choice{"Who is right?"}
    choice -- "the machine:<br/>signed commit" --> git
    choice -- "the fleet:<br/>revert" --> machine
```

### Fleet to machine: apply

`mothership.toml` sets `apply = "automatic"` or `apply = "manual"`, and mothership refuses a fleet without it. With `automatic`, apply installs a timer and two services on each machine, which run as root, since installing packages needs it. Every minute, the timer runs `mothership-poll.service`, which asks the git host for the remote's `main` (one small request) and starts `mothership-apply.service` only when an apply is due:

- when that commit differs from the last one it tried, so a push lands within a minute, and a machine whose network comes back catches up at the next check;
- when the machine has started since its last apply, so a service an interrupted update left stopped comes back ([SERVICES](SERVICES.md));
- an hour after a failed apply, so a passing problem such as a registry that was down doesn't wait for the next push.

Mothership runs one command at a time: one started by hand while another runs waits for it, and says so. When another mothership command holds the lock, such as a review, or during the failure backoff window, `mothership-poll.service` exits without starting `mothership-apply.service`, so a failed apply stays failed until a later apply succeeds. `mothership-apply.service` answers yes to every question apply asks, and writes what it did and why it failed to the journal. With `manual`, apply removes the services and the timer, and nothing runs until someone runs `sudo mothership apply`.

An apply that changes something beyond individually-reported services and releases writes an entry to the journal, even when run by hand, with the topic `apply` in the `MOTHERSHIP_TOPIC` field ([PROBE](PROBE.md)), so a follower hears about a machine changing on its own. The first line lists what the run changed (such as "Updated mothership to 2.1.0; wrote 3 /etc files; installed psst. For tag: wrote 2 files"), followed by a multiline body listing the exact paths written, restored or deleted. It doesn't reach the terminal, which showed the changes before they were applied.

Apply fetches the fleet, checks the new commits' signatures ([TRUST](TRUST.md)), and moves the machine's `main` forward. When the machine's `main` and the remote's have split, it stops and says so. Without a network, apply and scan work from the last fleet the machine fetched.

It then brings the fleet's changes since its last apply: it installs what the fleet added, writes the files it changed, and removes what it dropped. Everything else stays as it is, so a package removed by hand stays removed, and shows under "Changed on this machine" until review settles it. The first apply brings everything. When it changes a file in `/etc`, it restarts the running units the type names as that file's readers, so they load the new version. It also restarts a running timer whose unit file or drop-in it changes, mothership's own included. It doesn't upgrade packages: a type that wants automatic upgrades sets up its distribution's own tool for that.

A file edited on the machine and changed in the fleet is left alone, since apply can't tell which version is right. Review settles it, and the mothership service writes it to the journal, where psst's snitch reports it.

### What scan shows

`mothership scan` compares the machine with its type, at any time, and sorts what it finds in three groups:

- **Changed on this machine**: differences review can settle (below);
- **Coming from the fleet**: what the next apply will do;
- **Needs attention**: what neither side can settle alone, such as a commit the machine refused, keys the fleet doesn't trust yet, or a service rolled back.

A machine can change in many places. Scan looks at:

- packages, including those from user repositories such as the AUR;
- tools installed outside the package manager: `bun` globals, `cargo install`, `uv tool`, AppImages, binaries in `~/.local/bin`;
- binaries in `/usr/local/bin`, from the fleet's releases or not ([RELEASES](RELEASES.md));
- tracked files changed on the machine, `/etc` included;
- untracked config: new folders in `~/.config`, dotfiles in `~`, settings in `~/.local/share`;
- system and user services enabled or disabled;
- settings stored as data, such as dconf or a browser's preferences file;
- new secrets ([SECRETS](SECRETS.md));
- accounts the type doesn't list, and files in `shared/` no home links;
- containers no service describes, and data no service owns ([SERVICES](SERVICES.md)).

It leaves out the firmware, which it can't read, and new git clones.

### Machine to fleet: review

Review walks through each difference and asks who is right:

- **add**: the machine is right. The fleet takes its version, encrypted when it's a secret.
- **revert**: the fleet is right. The machine uninstalls the package or restores the file.
- **ignore**: neither matters. The type's ignore list gets it, for noise such as a cache folder.
- **pass**: the owner doesn't know yet. The next review asks again.
- **shared**: several homes on the machine gained the same new file or folder, at the same path with the same contents. The fleet takes it once in `shared/`, and each of those homes links it ([FLEET](FLEET.md)). **shared-secret** does the same encrypted, for every home that links it. One answer settles the file in every home, and review refuses it when one of them already has an answer of its own.

A new or deleted folder is one question, and adding or reverting it first says how many files that touches. On a new folder of `/etc` or a deleted folder, **open** replaces it with one question per file. Once part of a folder is in the fleet, scan lists its other files one by one.

Review offers **add** only when the fleet can rebuild the item: a tool must come from a registry, a git branch, or an installer: a command the user lists that creates it. Otherwise it says why.

When a home file comes from a chezmoi template, **add** saves the edit into the template if it only touches the template's plain text: lines that lie wholly outside every `{{ }}` part. Review puts a marker on each plain line, renders the template with chezmoi, and so learns which line of the file each plain line wrote. A line a `range` repeats, or one a `{{-`/`-}}` trim joins to another, belongs to no plain line. Each changed or deleted line must come from consecutive plain lines, a new line must sit between two lines from adjacent plain lines, and new text can't hold `{{`. The edited template must render to the machine's file byte for byte. Otherwise review leaves the template alone and the owner edits it by hand, as for a template that sets its own delimiters.

A package no repository has, such as a driver built from its own repo, is refused too. The owner lists it by hand in the type's `built_packages`, with a comment saying where it comes from. Apply never installs it, and scan says when a machine lacks it.

`mothership scan --json` prints the differences with a digest of the state they describe, and `mothership review --answers <file>` takes the answers from a file, refusing them when the machine no longer matches the digest. For example, psst's snitch runs the scan weekly, asks the owner on their phone, and runs review with the answers.

Nothing changes while the owner answers. At the end, review shows the commit and the reverts and asks once, so Ctrl-C or a no leaves everything as it was. On a machine that may only sign some folders, review refuses an answer that changes a file outside them, and the owner answers it from a machine that can.
