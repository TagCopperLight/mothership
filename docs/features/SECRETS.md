# Secrets

A secret is anything that gives access when read: a private key, a password, a token. The fleet holds secrets encrypted with age, so the repo can sit on a git host, and each machine decrypts only the ones it needs. Part of [MOTHERSHIP](../MOTHERSHIP.md).

## Requirements

1. No secret sits in the fleet in clear.
2. Each machine and user opens only what it needs: a server doesn't open a user's SSH key, and a user without sudo doesn't open root's secrets.
3. Losing one machine never blocks another of its type, and the recovery key opens everything.
4. A secret written on disk is readable by its owner only.
5. Scan finds new secrets, and they go into the fleet encrypted.
6. Retiring a machine lists every secret it could open, so the owner can change them.

## Who opens what

Each machine has an age key for root and one for each user. Their public halves sit in the machines' files ([FLEET](FLEET.md#machines)), and mothership builds lists from them:

- **a type's root list**: root on each machine of the type, which opens the type's `/etc` and container secrets;
- **a user's list**: that user on each machine of the type, which opens that user's secrets.

A machine that may sign a folder also opens its secrets, so one that signs everything can encrypt any secret again. Every secret also opens with the recovery key. Only a reader can give a new key a copy.

## Two forms of secret

- **A whole file**, such as an SSH key: a `.age` file under the type's `etc/`, or a home file with chezmoi's `encrypted_` and `private_` prefixes. Apply writes it readable by its owner only.
- **A value inside a config file**: the value sits in a `.secrets/` folder (under `etc/` or a user's `home/`) and a template inserts it, with `private_` on home templates and root-only permissions on `/etc` templates.

A secret several homes or types need sits once in `shared/.secrets/`, encrypted for every list that links it. A new link opens nothing by itself: the next command that encrypts the secret again asks before adding the new list. `mothership secret` with several services writes such a secret and its links in one commit, and asks before replacing a value.

## Credentials for private sources

A release or image marked `private = true` needs a login to its host. The fleet holds one credential per host in `credentials/<host>.age`, encrypted for the root list of every type with a private source on that host, the probe's machine and the recovery key. For github.com a fine-grained token that reads the private repos' contents is enough; ghcr.io needs a classic token with `read:packages`. `mothership credential <host>` reads the token and encrypts it. Run without a new value, it encrypts the current one for types that lack it, after asking. Apply reports a credential its type lacks, and scan reports a probe credential that differs from the fleet's.

## Apply and scan

Root decrypts `/etc` and container secrets with its key, and each user's chezmoi decrypts that user's home. A secret the machine can't open yet is skipped and listed. Scan compares decrypted contents.

## Finding new secrets

Scan treats a new file as a secret when other users can't read it, or when it holds what looks like a private key, an age key or a common API token. Review then offers it encrypted, and only encrypted when its content looks secret; if the fleet held it in clear before, review reminds the owner to change it, since git history keeps the old version. Adding a file encrypted makes it readable by its owner only; adding it in clear settles it. Review can also mark any file **secret**.

## Machines joining and leaving

`trust` runs on a machine whose keys are already in the lists it touches, or install uses the recovery key ([TRUST](TRUST.md#the-recovery-key)). Until a new machine is trusted, its apply skips secrets. `retire` removes the machine's keys from every list and lists every secret it could open. It doesn't encrypt them again, since git history and the machine's own copies keep the old values: the owner changes each one. Logins inside apps stay out of the fleet.
