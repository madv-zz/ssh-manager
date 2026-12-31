# ssh-manager

A small SSH session manager for Linux and Windows. Working name.

> **Early version.** Nothing has had an external security review. Do not trust
> it with credentials of production systems.

Downloads are on the [releases page](https://github.com/madv-zz/ssh-manager/releases);
how to check them is in [docs/releasing.md](docs/releasing.md).

## Known limitations

- Windows warns on the first start: the programs are not code signed.
- No second factor with a FIDO2 key.
- On a large window (1920x1080) on a slow two core computer, typing lags while
  output scrolls ([#361](https://github.com/madv-zz/ssh-manager/issues/361)).
- No X server is included ([docs/x-server.md](docs/x-server.md)), and the check
  for updates does not use a proxy.

## Manual

- [User manual](docs/manual.en.md) ([Nederlands](docs/manual.nl.md))
- [Moving from Xshell, MobaXterm or PuTTY](docs/migration.en.md)
  ([Nederlands](docs/migration.nl.md))

## Goals

- Runs from a USB stick without installing anything.
- Works fully offline: no telemetry, no accounts, no background connections.
- Small and light, also on old 64-bit x86 processors.
- Line-by-line pasting that waits for the device prompt.
- Encrypted vault for keys and passwords, with a self-destruct option.
- Shared host lists (file, git, NetBox) that change only when you accept it.
- Built to support ISO 27001 and NIS2 audits with NIST-approved algorithms.
  The application itself is not certified.

## Supported systems

x86-64 only. Linux from Ubuntu 22.04 and Debian 12; Windows 11 and Windows
Server 2025. **Windows 10 is not supported.** On Windows older than 11 24H2 a
console window stays open behind the program.

## Wipe all

"Wipe all" (in the settings and on the unlock screen) and `ssh-manager
--destroy` (refused when the input is not a terminal) destroy what the program
owns, after you type a phrase. No password is needed, and nothing in the
program starts it by itself: not wrong passwords and not anything from the
network. It overwrites the vault first, then overwrites and removes the other
files the program wrote, including a temporary git repository that a stopped
fetch left behind, and removes the program last. On Windows that last
step is attempted after you close it: keep the drive in and check.

The screen and the terminal list the files beforehand. With the password, the
screen also shows the hosts the keys are known to be used on, and the backups
and key files the program made. Those are only destroyed if you tick that, and
only while they still hold what the program made; a destroyed key file also
locks any other vault that uses it. That list can be incomplete.

Left alone: `~/.ssh`, shared lists, downloaded files, files in the `data`
directory that are not recognised by name and content (the directory then
stays), links and whatever they point to, and the licence and library files
beside the program.

Limits: earlier versions of the vault can remain in free space on any disk
(also a hard disk, and certainly with Btrfs, ZFS or snapshots), and on SSD and
USB flash memory overwriting is not guaranteed. Such a version, like a backup or
synchronised folder, still opens with the password of that time. Not wiped
either: swap and hibernation files, traces the operating system keeps, copies
on network drives or in git, and public keys on your devices.

## Building

Only Docker is needed; nothing else is installed on your system.

```sh
dev/run.sh cargo test --workspace            # build and test
dev/run.sh --offline cargo test --offline    # the same without any network
dev/vnc-real.sh                              # the VNC tab against a real server
```

Enable the checks that run before each commit and push:
`git config core.hooksPath .githooks`.

## Contributing

Bug reports and ideas are welcome. Code contributions are not accepted before
version 1.0. Report vulnerabilities privately, see [SECURITY.md](SECURITY.md).

## Licence

MIT or Apache-2.0, at your option.
