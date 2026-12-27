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
