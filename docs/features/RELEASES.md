# Releases

A type can run binaries that a GitHub repo publishes in its releases, the way machines run mothership itself. Part of [MOTHERSHIP](../MOTHERSHIP.md). How versions follow their publishers: [PROBE](PROBE.md).

## Requirements

1. The fleet records exactly which release of which repo each type runs, down to each binary's bytes.
2. A machine installs a binary only once its hash matches the one the fleet names. It downloads each binary from its own release, by tag and asset name, so a pin the probe set can only name bytes the publisher released.
3. Apply never overwrites or deletes a binary edited on the machine: scan reports it instead.
4. A running program switches to the new binary when apply replaces it, and a release that fails to start goes back to the binaries that ran before.

## In the fleet

The type's `system.toml`, or a layer it includes, names each repo once, with the release it runs and the binaries it takes from it:

```toml
[releases.psst]
repo = "TagCopperLight/psst"
version = "1.2.0"
binaries.psst-relay = { asset = "psst-relay-x86_64", sha256 = "…" }
binaries.snitch = { asset = "snitch-x86_64", sha256 = "…" }
binaries.psst = { asset = "psst-x86_64", sha256 = "…" }
```

When a layer or type serves more than one CPU architecture, a binary can map each architecture name (`x86_64`, `aarch64`, …) to its own asset and hash instead, and each machine takes the entry for its architecture:

```toml
[releases.bunker.binaries.bunker]
x86_64 = { asset = "bunker-x86_64", sha256 = "…" }
aarch64 = { asset = "bunker-aarch64", sha256 = "…" }
```

A private repo's release adds `private = true`, and apply downloads it with the fleet's credential for `github.com` ([SECRETS](SECRETS.md#credentials-for-private-sources)).

`version` names the release of tag `v<version>`. Each binary goes to `/usr/local/bin/<name>`, owned by root and executable by everyone, from the release asset `asset`. `sha256` is the hash of that asset, as GitHub lists it for the release. The name `mothership` is refused, since mothership updates itself ([TRUST](TRUST.md#motherships-own-updates)). One block holds every binary of a repo, so they all move to a new version together.

## Apply

Apply downloads each asset the fleet added or changed, checks its hash, and swaps it in so a running program keeps its old binary until it restarts. When the fleet changes or drops a binary, apply replaces or deletes it only when the machine still holds the bytes apply wrote; otherwise it leaves the file alone and reports it.

After replacing binaries, apply restarts every running unit of the type's `services` list and each user's `user_services` list whose command, drop-ins included, is one of them, and lists them (with the user for user units). When one doesn't stay up, apply puts the old binaries back, restarts the units again, and shows the release under "Needs attention" without trying that version again until the fleet changes. A unit that starts the binary through a shell or script, or a program outside systemd keeps the old binary until it starts again.

Apply writes each release it moved to the journal, even when run by hand, with the topic `programs/<name>` in the `MOTHERSHIP_TOPIC` field ([PROBE](PROBE.md)): a release that went back as a warning ("Update to 1.3.0 failed and rolled back: …"), and one that runs its new version as info ("Installed 1.3.0" the first time, "Updated 1.2.0 → 1.3.0" after).

## Scan

- A binary the machine lacks, or one the fleet moved to another version, shows under "Coming from the fleet".
- A binary whose bytes differ from those apply wrote, or that was deleted, shows under "Changed on this machine". Review can revert it, by downloading the fleet's version again, or ignore it, but not add it, since the fleet can't rebuild a binary made by hand.
- A file in `/usr/local/bin` that neither the fleet nor a package explains shows under "Changed on this machine". Review can revert it, by deleting it, or ignore it.
- A release that rolled back shows under "Needs attention".

Nothing here depends on the distribution: no package manager owns `/usr/local/bin`.
