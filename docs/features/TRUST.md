# Trust

Anyone who can push to the fleet's repo could change what every machine runs as root. Mothership doesn't trust the push: a machine applies a commit only when a key the fleet already trusts signed it. Part of [MOTHERSHIP](../MOTHERSHIP.md).

## Requirements

1. A push alone never reaches root, whoever pushed it.
2. A commit can't add the key that signs it.
3. A machine can be limited to signing its own type, so it can't change other machines.
4. With every machine lost, the recovery key still gets the owner back in.
5. A user without sudo can't make root apply something the fleet didn't sign.
6. Each user of each machine has their own SSH key, and retiring a machine removes them all.
7. A user lists who may log in to it over SSH.

## Signers

Each machine has a signing key only root reads. Its public half sits in the machine's file, with the folders it may sign ([FLEET](FLEET.md#machines)). A machine applies a commit only when a key listed in the commit before it signed it, so nobody can sign themselves in. A commit that lists no signer and no recovery key lets the next commit through unsigned: this is how a new fleet starts.

Only `main` counts, along its main line: a signed merge vouches for everything its branch brings, so agents can work on branches without keys and the owner merges their work.

A refused commit stops every machine at the commit before it, and scan shows who pushed it and why. A later signed commit can vouch for it, and the machine then checks the whole change since its last accepted commit as one. Each command that signs first lists the refused commits and their files, and asks whether to vouch for them, drop them from `main` and `origin`, or stop.

A signer limited to some folders signs only changes under them, vouches only for changes inside them, and adds or drops only signers whose folders sit inside its own. The probe's signer may only change image and release versions, and never vouches ([PROBE](PROBE.md)).

## How a machine checks

The user who owns the machine's clone of the fleet controls it and its git settings, so root never runs anything from it. Root copies the new commits into a repo only it writes, checks their signatures there, and applies the newest commit that passes. Signatures are checked by root rather than by the git host's branch protection, so the git host stays outside what root trusts.

## Signing commits

Review, `trust`, `retire`, `secret` and `credential` sign and push their own commit after showing it. Hand edits go through `sudo mothership commit <message>`. Before signing, each command loads the changed fleet for every type and machine and refuses a change that would stop one from loading.

## The recovery key

The recovery key is a single age key kept on paper. It opens every secret and, through a signing key derived from it, signs anything. Its public halves sit in `mothership.toml`, so it works with every machine lost. Install creates it on a new fleet, `mothership recovery` replaces it, and each prints it once.

## Mothership's own updates

`mothership.toml` pins the mothership release every machine runs, with its checksum, so a push can't swap the binary. Apply moves to that release first: on its own as the service, after asking when run by hand. A no stops apply.

## Adding and retiring machines

`trust` asks which folders the new machine may sign (its type by default), writes its file, encrypts again the secrets it joins ([SECRETS](SECRETS.md)), signs and pushes, then adds the keys to the owner's git host account: SSH keys for logins, the signing key for verified commits, and the probe's key as a deploy key. Apply creates any key the machine lacks later, and scan shows the `trust` command until the fleet holds it. `retire` deletes the machine's file, removes its keys from the git host, and lists the secrets it could open.

## SSH

Each user of each machine has their own `~/.ssh/id_ed25519`, so retiring one machine cuts only its access. Other logins, such as a gh token, are secrets like any other ([SECRETS](SECRETS.md)). `ssh_from = ["office-pc", "build-server/ci"]` gives a home's templates the public keys of every user of a type, or one user of a type, to write its `authorized_keys`. An unknown name or an empty list stops mothership rather than lock everyone out, so `retire` refuses to remove a user's last key.
