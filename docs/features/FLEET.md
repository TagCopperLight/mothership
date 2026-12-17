# Fleet

The fleet is the git repo that describes every machine: packages, files, users, system and user services, containers and secrets. Part of [MOTHERSHIP](../MOTHERSHIP.md). [fleet.md](../fleet.md) shows how to write each file.

## Requirements

1. The fleet describes kinds of machine, not single machines, so two machines of one kind can't drift apart.
2. A machine finds its own hardware: a swapped part gets its driver without a fleet edit, when its type knows that part.
3. A machine has several users, each with their own home, groups, user services and tools. A file several homes use exists once.
4. Everything installed outside the package manager is in the fleet, when the fleet can rebuild it.
5. Removing a user from a type never deletes their user or their files on the machines: scan reports the untracked user instead.
6. The fleet lists every machine, so a reinstalled machine gets back its type and options without anyone typing them.

## Types and options

A type holds everything its machines share, down to the tools users install outside the package manager. An option is a choice that differs between machines of one type, such as adding Windows to the boot menu.

## Layers

A layer holds system files several types need, such as a Debian base. A type pulls it in with `include`, and mothership treats its packages, services, releases and `/etc` files as the type's own. Mothership refuses a type whose layers and itself hold the same file, release or `/etc` setting twice, so a machine never depends on which one wins. A layer holds no hardware, options, users or secrets. Review writes a changed `/etc` file back to the layer it comes from, so a signer limited to one type can't change it.

## Machines

Each machine has one file, `machines/<host>.toml`, with its type, options, the folders it may sign and its public keys. Mothership builds every list from these files: who may sign, who opens each secret ([SECRETS](SECRETS.md)), and the SSH keys `ssh_from` gives a home ([TRUST](TRUST.md)). `trust` writes the file and `retire` deletes it. The machine itself keeps only its name, plus its chosen type and options while it waits for `trust`. Type and user names are plain folder names, without `/` or `..`. A signer may change a machine's file only when it may sign that machine's type, and only to let it sign at most what the signer can.

## Users

Mothership creates a listed user the machine lacks, and scan reports accounts the type doesn't list, leaving out system ones such as `postgres`. One user per machine owns the fleet's clone, commits from it and has sudo. Other users can live without sudo, such as an account for AI agents.

Each user's home comes from chezmoi, pointed at root's checked copy of the fleet, so the user reads the fleet but can't change it. A home gets a file from `shared/` by linking it, and review asks before changing a shared file, since every home linking it gets the change.

## Hardware

Each hardware block of a type says what to look for (a CPU vendor, a GPU vendor, an ACPI id or a battery) and what it brings: packages, system services and `/etc` files. Mothership detects hardware on every scan and apply. Hardware no block names brings nothing. Home and `/etc` templates see the machine's name, type, detected blocks and options, so a file can differ by machine.
