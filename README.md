# ssh-manager

A small SSH session manager for Linux and Windows. Working name.

> **Pre-release.** Nothing here is usable yet, and nothing has had an external
> security review. Do not trust it with real credentials.

## Goals

- Runs from a USB stick without installing anything.
- Works fully offline: no telemetry, no accounts, no background connections.
- Small and light, also on old 64-bit x86 processors.
- Line-by-line pasting that waits for the device prompt.
- Encrypted vault for keys and passwords, with a self-destruct option.
- Shared host lists (file, git, NetBox) that change only when you accept it.
- Built to support ISO 27001 and NIS2 audits with NIST-approved algorithms.
  The application itself is not certified.

## Wipe all

"Wipe all" (in the settings and on the unlock screen) and `ssh-manager
--destroy` (only when typed at a terminal) destroy what the program owns, after
you type a phrase. No password is needed, and nothing ever starts it by itself:
not wrong passwords and not anything from the network. It overwrites the vault
first, then overwrites and removes the other files in the `data` directory, and
removes the program last (on Windows just after you close it). With the
password, the screen first shows the hosts the keys are known to be used on,
and the backups and key files the program made, which are only destroyed if you
tick that.

Left alone: `~/.ssh`, shared lists, downloaded files, unknown files in the
`data` directory (which then stays), links and whatever they point to, and the
licence files beside the program.

Limits: overwriting is not guaranteed on SSD and USB flash memory. Destroying
the key in the vault file does not help against a copy that holds an old vault
file (a backup, snapshot, synchronised folder or old flash blocks): that still
opens with the password of that time. Not wiped either: swap and hibernation
files, traces the operating system keeps, copies on network drives or in git,
and public keys on your devices.

## Building

Only Docker is needed; nothing else is installed on your system.

```sh
dev/run.sh cargo test --workspace            # build and test
dev/run.sh --offline cargo test --offline    # the same without any network
```

Enable the checks that run before each commit and push:
`git config core.hooksPath .githooks`.

## Contributing

Bug reports and ideas are welcome. Code contributions are not accepted before
version 1.0. Report vulnerabilities privately, see [SECURITY.md](SECURITY.md).

## Licence

MIT or Apache-2.0, at your option.
