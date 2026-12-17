# Writing a fleet

```text
mothership.toml           whether machines apply on their own, the recovery key, which install adds, and the mothership release every machine runs
machines/desk.toml        a machine's type, options, the folders it may sign, and its public keys
shared/                   files and secrets several homes get, linked from each home or root's secrets
layers/psst/              system.toml and etc/ several types include
types/workstation/
├── system.toml           packages, services, releases, hardware and options
├── etc/                  files and *.tmpl templates copied into /etc
│   └── .secrets/         secrets /etc templates read, never written to /etc
├── ignore.txt            differences scan never reports (also per user)
├── services/app/         a service: its containers, files and secrets
└── users/alice/
    ├── home/             alice's home on a workstation, as chezmoi source files
    │   └── .secrets/     secrets templates read, never written to the home
    ├── dconf.ini         alice's dconf settings, in `dconf dump` format
    └── user.toml         groups, shell, linger, user services, tools and ssh_from
```

`mothership.toml` must say `apply = "automatic"`, so every machine applies a push within a minute, or `apply = "manual"`, so a machine changes only when someone runs `sudo mothership apply` on it.

A home links each shared file it wants, one link per file, and only the homes linking a file get it. When several homes on a machine gain the same new file, review offers to write it there and link it from each of them. Scan reports a shared file no home links. An encrypted file in a type's `etc/` or `services/` can link a shared secret too, which root then opens. A template reads a secret with `{{ include ".secrets/api-key.age" | decrypt }}`, and then needs `private_` in its name. It can read `.machine` (the machine's name), `.profile` (the type), `.user`, `.options` (the options the machine turns on) and `.hardware` (the names of the hardware blocks it detects), such as `{{ if has "nvidia" .hardware }}`. With `ssh_from = ["workstation", "server/dev"]` in `user.toml`, `.authorized_keys` lists the SSH keys of every workstation user and of dev on every server, for an `authorized_keys.tmpl` to write. Files in `etc/` (in a type or a layer) may be `.tmpl` templates too, with `.machine`, `.profile`, `.options` and `.hardware`, reading secrets from the type's `etc/.secrets/` with `{{ include ".secrets/name.age" | decrypt }}` (written readable by root only). Review saves an edit to a template's plain text back into it, and leaves an edit to its `{{ }}` parts to you.

```toml
include = ["psst"]
packages = ["base", "linux", "git"]
services = ["NetworkManager.service"]
etc_readers = { "ssh/sshd_config.d" = ["sshd.service"] }

[etc_checks]
"sudoers.d/wheel" = ["visudo", "-cf"]

[hardware.intel]
detect = { cpu = "GenuineIntel" }
packages = ["intel-ucode"]
```

`include` adds what each named layer of `layers/` holds. A layer's `system.toml` takes `packages`, `built_packages`, `services`, `releases` and the `etc_` tables, and its `etc/` holds files in clear: a secret stays in each type. A type and its layers can't hold the same file, or name the same release or `etc_` entry, twice. `etc_readers` names the units that read a file or folder of `/etc`: when apply or review changes it, the running ones restart. Apply runs a file's check on the new version, given as the last argument, and refuses to write it when the check fails, so a broken `sudoers` can't lock you out. `[releases.<name>]` installs binaries from a GitHub release ([RELEASES](features/RELEASES.md)). An option is a `[options.<name>]` block with its own packages and `etc` files. A hardware block turns on when the machine has what its `detect` names: a CPU vendor (`cpu`), a GPU's PCI vendor id (`gpu`), an ACPI id (`acpi`) or `"battery"`. A machine turns options on in its file:

```toml
type = "workstation"
options = ["encrypted"]
signs = "everything"      # or folders, such as ["types/workstation"]
[keys]
signing = "ssh-ed25519 AAAA…"
age = "age1…"             # root's
[users.alice]
age = "age1…"
ssh = "ssh-ed25519 AAAA…"
```

`trust` writes this file. Each line of `ignore.txt` is a kind and a pattern, such as `home ~/.cache` or `package linux-firmware-*`.

## Services

A service folder holds a `compose.yaml` without `image:` lines, the files it mounts, `*.tmpl` templates that read `{{ secret "name" }}`, and `secrets/*.age`, encrypted for the type's root keys, which containers read in `/run/secrets/`. A private image adds `private = true`, and mothership writes Docker's login file from the fleet's credential for its registry. `service.toml` pins each container's image:

```toml
[images.app]
image = "ghcr.io/me/app"
version = "1.4.2"
digest = "sha256:…"
repo = "me/app"
ports.public = ["443/tcp"]
callers = ["gateway/caddy"]
health = "http://localhost:8080/health"
```

Each port faces `public`, `local` or a network interface. `callers` names, as `<service>/<container>`, the containers of other services that may reach this one as `<container>.<service>`. `health` checks an image that ships none: a URL, or a command list such as `["pg_isready", "-h", "localhost"]`, run from the machine inside the container's network. A service with bulky data that updates never change names the part to copy before an update, such as `snapshot = ["db"]` ([SERVICES](features/SERVICES.md)).

A recipe is a `Dockerfile` in the service's folder that names its version with `LABEL org.opencontainers.image.version="2.8.4"`, and an image with `recipe = true` and no digest yet. `[probe] host = "server"` in `mothership.toml` makes that machine follow new patches and minors of every image and release ([PROBE](features/PROBE.md)).
