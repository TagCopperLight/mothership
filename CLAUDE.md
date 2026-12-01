# mothership

mothership sets up machines from a git repo (the fleet) and reports how each machine drifts from it. It runs as root on Arch, Debian and Ubuntu, and hands users' homes to chezmoi.

## Docs

Read the doc for the area you touch before changing it, and update it in the same change.

- [docs/MOTHERSHIP.md](docs/MOTHERSHIP.md): requirements, concepts, every command.
- [docs/features/](docs/features/): one design doc per area (FLEET, INSTALL, SYNC, TRUST, SECRETS, SERVICES, RELEASES, PROBE). `src/` has a module for most of them.
- [docs/fleet.md](docs/fleet.md): the fleet's layout and its TOML files, as a user writes them.
- [docs/internals.md](docs/internals.md): surprising behaviour of pacman, dpkg, chezmoi, git, Docker and systemd that the code relies on. Check it before you "simplify" a workaround, and add to it when you find a new one.

The docs describe what is built. A planned feature doesn't go in them.

## Security model

The threat is something that can push to the fleet or act as an unprivileged user, such as an AI agent or a compromised container. Requirements 4 and 6 in MOTHERSHIP.md are the contract: a push alone never reaches root, and a user without sudo can't reach root through mothership. So when root touches anything a user controls (their home, their fleet checkout, `PATH`, links), assume it is hostile: don't follow links, don't run the user's binaries, don't trust unsigned commits. Past bugs came from exactly that.

## No comments

`lint/comments.py` fails CI on any comment in Rust, Python, shell, TOML, YAML or Dockerfiles. Write code that reads without them, and put the why in the docs (design in `docs/features/`, tool quirks in `docs/internals.md`). `lint/comments.py --fix` strips them.

## Tests

`./ci.sh` runs everything CI runs: the comment lint, fmt, clippy with `-D warnings`, unit tests and the e2e scenarios. Run it before saying something works.

- **Unit tests** live in `tests/`, mirroring `src/`, but each file compiles as a child module of its source file through `#[cfg(test)] #[path = "../tests/..."] mod tests;` at the bottom of that file (`autotests = false`). They use `super::*` and see private items. Shared helpers are in `tests/support.rs`.
- **e2e scenarios** are Markdown stories in `e2e/scenarios/{arch,debian}/`. `e2e/run.py` runs each one in a Docker container: in a `console` block, `$ ` lines are commands, the lines after are the exact expected output, and `[exit N]` marks a failing exit code. `e2e/run.py 03-review` runs one by name. Write a new scenario when you add a behaviour a user sees, and keep the prose a story a user could follow. Fixture fleets are in `e2e/fleet/`.
- **VM tests** are not in `ci.sh`. `e2e/vm/run.py` installs Arch in QEMU with Secure Boot and a TPM (needs an Arch host and the ISO in `~/.cache/mothership-vm`). `e2e/vm/services.py` runs the services on a cloud image. Run them when you change install, boot, disk or services code, or ask the user to.

## Releases

A release is a commit `Release X.Y.Z.` that bumps the version in `Cargo.toml` and `Cargo.lock`, tagged `vX.Y.Z` and pushed with main. `release.yml` waits for that commit's CI run and publishes its musl binary. Only release when asked.
