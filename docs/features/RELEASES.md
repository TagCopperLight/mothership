# Releases

A type can run binaries that a GitHub repo publishes in its releases, the way machines run mothership itself. Part of [MOTHERSHIP](../MOTHERSHIP.md). How versions follow their publishers: [PROBE](PROBE.md).

## Requirements

1. The fleet records exactly which release of which repo each type runs, down to each binary's bytes.
2. A machine installs a binary only once its hash matches the one the fleet names. It downloads each binary from its own release, by tag and asset name, so a pin the probe set can only name bytes the publisher released.
3. Apply never overwrites or deletes a binary edited on the machine: scan reports it instead.
4. A running program switches to the new binary when apply replaces it, and a release that fails to start goes back to the binaries that ran before.

## Design

### In the fleet

The type's `system.toml`, or a layer it includes, names each repo once, with the release it runs and the binaries it takes from it:

```toml
[releases.psst]
repo = "TagCopperLight/psst"
version = "1.2.0"
binaries.psst-relay = { asset = "psst-relay-x86_64", sha256 = "…" }
binaries.snitch = { asset = "snitch-x86_64", sha256 = "…" }
binaries.psst = { asset = "psst-x86_64", sha256 = "…" }
```

A private repo's releases need a GitHub token that can read the repo's contents, in the type's `secrets/github-token.age`: `mothership secret [<type>/]github-token` encrypts it for the type's root keys and the recovery key, or the file links a shared secret, such as the token a user's `gh` logs in with. Without it, apply downloads from the public address, which a private repo doesn't answer.

`version` names the release of tag `v<version>`. Each binary goes to `/usr/local/bin/<name>`, owned by root and executable by everyone, from the release asset `asset`. `sha256` is the hash of that asset, as GitHub lists it for the release. The name `mothership` is refused, since mothership updates itself ([TRUST](TRUST.md#motherships-own-updates)). One block holds every binary of a repo, so they all move to a new version together.

### Apply

Apply downloads each asset the fleet added or changed. When the type has a GitHub token, it finds the asset in the release of that tag through GitHub's API and downloads it with the token; otherwise from the release's public download address. It checks the asset's hash, and writes it through a temporary file it then renames, so a running program keeps its old binary until the switch. It records each binary's hash in `/var/lib/mothership/applied.json`. When the fleet changes or drops a binary, apply replaces or deletes it only when the machine still holds the bytes apply wrote. Otherwise it leaves the file alone and reports it.

After replacing binaries, apply restarts every running unit of the type's `services` list whose command is one of them: systemd gives each unit's command, drop-ins included. Apply keeps the old binaries until the restarted units stay up for 30 seconds. When one fails, apply puts the old binaries back, restarts the units again, and shows the release under "Needs attention" without trying that version again until the fleet changes. Apply lists the units it restarted. A unit that starts the binary through a shell or a script, a user unit, or a program outside systemd keeps the old binary until it starts again.

Apply writes each release it moved to the journal, even when run by hand, with the topic `apply/releases/<name>` in the `MOTHERSHIP_TOPIC` field ([PROBE](PROBE.md)): a release that went back as a warning, and one that runs its new version as info.

### Scan

- A binary the machine lacks, or one the fleet moved to another version, shows under "Coming from the fleet".
- A binary whose bytes differ from those apply wrote, or that was deleted, shows under "Changed on this machine". Review can revert it, by downloading the fleet's version again, or ignore it, but not add it, since the fleet can't rebuild a binary made by hand.
- A file in `/usr/local/bin` that neither the fleet nor a package explains shows under "Changed on this machine". Review can revert it, by deleting it, or ignore it.
- A release that rolled back shows under "Needs attention".

Nothing here depends on the distribution: no package manager owns `/usr/local/bin`.
