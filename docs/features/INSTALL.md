# Install

`mothership install` turns a blank machine into one that follows the fleet. Part of [MOTHERSHIP](../MOTHERSHIP.md).

## Requirements

1. One command turns a blank machine into one that follows the fleet. When it ends, scan reports nothing.
2. Install works on an empty disk, and on a machine whose system is already installed, such as a cloud provider's image.
3. Disk encryption is an option. With it, the TPM opens the disk only for the machine's own signed system, so a stolen disk or a foreign system reads nothing.
4. A new machine trusts the fleet only once a machine already trusted vouches for it, or the owner types the recovery key.
5. Running install again after a failure picks up where it stopped.

## Starting points

- **A live installer** booted from a USB stick (the Arch ISO): install prepares the disk and installs the system.
- **An installed system** (Debian or Ubuntu), such as a cloud image: install skips the disk.

## Steps

1. **Ask** the fleet's SSH URL, the hostname and which user will own the machine's clone of the fleet. Each question also has a command-line option.
2. **Clone the fleet** once the git host accepts the new SSH key install prints. When the fleet already has a file for this hostname, install takes the type and options from it, and refuses a `--type` or `--option` that disagrees. Otherwise it asks for them.
3. **Prepare the disk**, on a live installer only, and install the base system.
4. **Create the users** the type lists, and ask for the clone owner's password.
5. **Create the machine's keys** (age, SSH, signing) and get the fleet to trust them.
6. **Apply** the fleet. When the fleet configures `bunker` (`/etc/bunker/config.toml`), install prepares container services without starting them and holds back `bunker*.timer` and automatic apply so nothing starts empty.
7. **Restore the data** with `bunker restore --all` (unless `--skip-restore` is passed), then start the held-back services and timers. If restoring fails, install stops with services still stopped so the owner can fix the cause and run install again; re-running install after a completed restore skips it.
8. **Remove extra packages**, on an installed system only, once the owner agrees.

On a live installer, steps 4 to 6 run inside the new system before it boots, and the first boot finishes what needs a running system, such as user services.

## The disk

Install changes a disk only after the owner types its name. **wipe** gives the system the whole disk; **beside** uses the largest free space and keeps an existing system, such as Windows, bootable. With encryption, the machine signs its own boot image for Secure Boot, and after the first boot the TPM opens the disk by itself.

On Arch, the type must list `linux`, `sbctl` and `tpm2-tss`, hold `/etc/kernel/cmdline`, and build a UKI with the `systemd` and `sd-encrypt` hooks; install checks this before it touches the disk. Start the ISO in UEFI mode with Secure Boot in Setup Mode, and suspend BitLocker first, since new Secure Boot keys make it ask for its recovery key.

## Trust

The new machine applies the fleet only once a signed commit lists its keys. Install shows a `mothership trust` command; the owner runs it on a trusted machine, which pushes the signed commit and shows its hash; the owner types that hash on the new machine, which trusts the fleet from that commit on.

With no trusted machine at hand, the owner types the recovery key instead. Install trusts the newest commit the recovery key signed, checks every later one, asks whether to vouch for or drop the ones it refuses, and adds its own keys in a commit the recovery key signs. When the recovery key signed nothing, install stops. On a new fleet with no signer yet, install goes straight to the recovery key and creates it when the fleet has none, after the owner accepts the fleet's newest commits.

## Failures

Install saves its answers and skips steps already done, so running it again redoes only what's left. It doesn't bring back logins inside apps, browser profiles or work clones, and fingerprints are enrolled by hand.
