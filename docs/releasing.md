# Releases

## Once, by the maintainer

The protection comes first: do not put the key in before steps 1 and 2 are done.

1. In the repository settings, make an environment `release` with a **required
   reviewer**, limited to **tags `v*`**, and with "Allow administrators to bypass
   configured protection rules" **off**.
2. Add a tag ruleset for `v*` that restricts who may create, move or delete
   these tags, and turn on immutable releases.
3. Make the signing key on a trusted computer, not in this repository:
   `openssl genpkey -algorithm ed25519 -out release.key`
4. Put the public key, 64 hexadecimal characters, on its own line in
   `crates/update/release-key.pub` and commit it:
   `openssl pkey -in release.key -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n'`
5. Add the whole content of `release.key` as the secret `RELEASE_SIGNING_KEY` of
   the **environment** `release`. Never as a repository or organisation secret:
   any workflow on any branch could read that.
6. Keep `release.key` offline (password manager or encrypted stick) and remove
   other copies. Whoever has it can make programs accept an update.

Without the public key or the secret the workflow fails and nothing is drafted.
Without the public key the program refuses every update.

A new key only reaches users through a release signed with the old one, or by
installing by hand. If the key leaks: remove the secret, publish an advisory and
have users install by hand.

## Each release

1. Set the version in `Cargo.toml` (`[workspace.package]`), update `Cargo.lock`
   and merge to `main`.
2. Push the tag `vX.Y.Z` on that commit. The workflow builds and then waits at
   the job `sign` for approval.
3. Before approving, check:
   - the tagged commit is on `main`;
   - `.github/workflows/release.yml` at the tag is the one on `main`
     (`git diff origin/main vX.Y.Z -- .github/workflows/release.yml` is empty,
     or shows only changes made on `main` after the tag);
   - the files in the artifact `unsigned`: download it, check `update.txt` and
     `SHA256SUMS`, start the programs.
4. Approve within a day: the artifacts are kept for one day, after that the run
   fails and has to be started again.
5. Check the draft, then publish it by hand. The updater finds only the release
   GitHub marks as latest: drafts and releases marked as pre-release are not
   offered.

Files are signed before anyone has seen the draft. **Never use a version number
again once it has been signed**, also not when the draft was rejected: a signed
copy may exist, and the program would accept it. Delete the draft, fix, and
release the next version.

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

## In the program

"Updates" (in the settings and on the unlock screen) looks for the latest
release after a click, or reads the files of one from a folder. It shows the
version and installs only after a second click. The program must still be named
`ssh-manager` (`ssh-manager.exe`). The highest version ever offered is kept in
`data/update-seen.toml`; anything older is refused. After half a year a release
build suggests looking for an update, without using the network.

### Going back, or an install that was cut off

The replaced files stay beside the program with `.old` added. Close the program
and rename them back: `ssh-manager.old` to `ssh-manager`, or on Windows
`ssh-manager.exe.old` to `ssh-manager.exe` and each `aws_lc_fips_*.dll.old` to
`.dll`. Do the same when the program is missing after the computer lost power
during an install. A leftover `.new` or `.old.tmp` file can be removed. The
program still refuses a release older than one offered before.

## Supported systems

Linux builds are made on Ubuntu 22.04 (`dev/release.Dockerfile`, glibc 2.35)
and started there and on Debian 12 before they are released. Windows builds are
made on Windows Server 2025.

## Two downloads

Every release has a basic program and a full one (VNC, Remote Desktop and git),
built with `scripts/build-release.sh` and `scripts/build-release.sh full`. In
the signed list the full files have platforms of their own
(`linux-x86_64-full`, `windows-x86_64-full`), so a program only ever updates to
its own kind. The full one may be larger (`budgets.env`).

## Not there yet

- No X server in the full download (see `docs/x-server.md`).
- No Windows code signing: Windows warns on first start.
- No proxy support for the update check; reading a folder works without network.
