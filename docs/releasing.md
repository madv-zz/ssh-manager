# Releases

## Once, by the maintainer

1. Make the signing key on a trusted computer, not in this repository:
   `openssl genpkey -algorithm ed25519 -out release.key`
2. Put the public key, 64 hexadecimal characters, on its own line in
   `crates/update/release-key.pub` and commit it:
   `openssl pkey -in release.key -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n'`
3. In the repository settings, make an environment `release` with a required
   reviewer, allowed only for tags `v*`. Add the whole content of `release.key`
   as the **environment** secret `RELEASE_SIGNING_KEY`.
4. Keep `release.key` offline (password manager or encrypted stick) and remove
   other copies. Whoever has it can make programs accept an update.
5. Restrict who may create tags `v*`, and turn on immutable releases.

Without the public key or the secret the workflow fails and nothing is drafted.
Without the public key the program refuses every update.

A new key only reaches users through a release signed with the old one, or by
installing by hand. If the key leaks: remove the secret, publish an advisory and
have users install by hand.

## Each release

1. Set the version in `Cargo.toml` (`[workspace.package]`), update `Cargo.lock`
   and merge to `main`.
2. Push the tag `vX.Y.Z` on that commit, and approve the `release` environment.
3. Check the draft (below), start the programs, then publish it by hand. The
   updater finds only the release GitHub marks as latest: drafts and releases
   marked as pre-release are not offered.

## Checking a download

```sh
sha256sum -c --ignore-missing SHA256SUMS
gh attestation verify FILE --repo madv-zz/ssh-manager
```

Signature, with the public key from `release-key.pub`:

```sh
(echo 302a300506032b6570032100; cat KEYHEX) | xxd -r -p >key.der
openssl pkeyutl -verify -pubin -inkey key.der -keyform DER -rawin \
    -in SHA256SUMS -sigfile SHA256SUMS.sig
```

`KEYHEX` is a file with only the 64 characters. Or, with a checkout of this
repository and the folder of downloaded release files:

```sh
dev/run.sh cargo run -p update --bin release-tool -- verify DIR crates/update/release-key.pub
```

## Supported systems

Linux builds are made on Ubuntu 22.04 (`dev/release.Dockerfile`, glibc 2.35)
and started there and on Debian 12 before they are released. Windows builds are
made on Windows Server 2025.

## Not there yet

- One flavour only. The "full" release (with RDP, VNC and X11) needs the
  program to have those as optional parts first.
- No Windows code signing: Windows warns on first start.
- The program has no button for updates and no reminder yet; `crates/update`
  holds the logic. Whoever adds them keeps the highest version offered
  (`Running::highest_seen`) with the settings.
- No proxy support for the update check; reading a folder works without network.
