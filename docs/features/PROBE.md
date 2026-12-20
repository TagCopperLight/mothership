# Probe

The fleet pins every container image and release binary to exact bytes, so nothing a machine runs changes without a fleet commit. The probe writes those commits: it watches for new versions and moves the pins forward. Part of [MOTHERSHIP](../MOTHERSHIP.md), for [SERVICES](SERVICES.md) and [RELEASES](RELEASES.md).

## Requirements

1. Each machine runs exactly the image and binary bytes the fleet names.
2. Patches and minor versions arrive on their own. A new major waits for the owner.
3. A public release waits 2 days before machines run it, so a broken or hijacked release gets caught first. The owner's own images arrive as soon as CI publishes them.
4. A fix in a base image reaches the owner's images without a new release.
5. A stolen probe can only move versions forward: never add a service, or change a config, a port, a link or a secret.
6. No machine builds an image.
7. A small custom image needs no repo of its own.

## Pins

Each image has a **version**, the tag people read, and a **digest** of its exact bytes. A version has a **shape**, its count of numbers and suffix: `17.12-alpine` and `17.13-alpine` share one, `17.13-bookworm` doesn't. The probe follows only the pin's shape and major. Images without versions are refused, since root couldn't check what the probe gives them.

Images come from a public registry, from one of the owner's repos whose CI publishes them, or from a **recipe**: a single Dockerfile in the service's folder, built by a workflow mothership writes into the fleet repo.

## What the probe does

The probe runs on the machine `mothership.toml` names, under a temporary user of its own. For each pinned image or release it picks the newest version with the pin's major and shape, at least 2 days old when public, and writes the new version and digest (or binary hashes) when it moved forward, or when the same version got a new digest. A newer major only goes to the journal as a warning. It signs one commit on top of `main`, after checking every commit since its machine's last accepted one, and waits while one would be refused.

The probe writes its journal entries as `mothership-probe`, and each carries a `MOTHERSHIP_TOPIC`: `majors/<service>-<image>`, without repeating a word the two share (or `majors/<release>`), when a new major comes out or the last one is taken, and `updates` for each pushed commit, titled with what moved, such as "New versions: psst 1.4.2, immich server 2.1.0".

When a base image an owner's Dockerfile names changes, the probe asks that repo's CI to rebuild the current version through a `rebuild` event, and pins the new digest. A recipe image is pinned only when it was built from a fleet commit root accepted.

## What root checks

The probe's signer may change only image versions and digests, and release versions and hashes. A machine refuses a probe commit that changes anything else, a major or a shape, or goes back a version. Before first running a pin the probe set, it asks the registry whether that tag gives that digest, and for a recipe checks the image was built from an accepted commit with the same Dockerfile. A release binary is checked against the hash the fleet names ([RELEASES](RELEASES.md)). A pin the owner commits skips these checks; when its tag moved since, install asks the owner.

## Credentials

The probe follows private sources with the fleet's credential for their host ([SECRETS](SECRETS.md#credentials-for-private-sources)), pushes with its own deploy key, sends `rebuild` events with a git host token, and signs with its own limited key ([TRUST](TRUST.md)). These keys are created on its machine and never enter the fleet.

## The owner's images

A repo whose image the fleet runs:

- makes a release from a version tag (`v1.9.2` or `1.9.2`), and rebuilds the current version on a `rebuild` event;
- keeps its Dockerfile at the root, or at the path `dockerfile` names, with base images named by version, never digest;
- has a health check that answers only when the app can serve;
- migrates its data at start, and reads its secrets from files.
