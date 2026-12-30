# Compliance notes

This records what the software does, for auditors. The application itself holds
no certification and none is claimed.

## Cryptographic module

| Item | Linux (x86-64) | Windows (x86-64) |
|---|---|---|
| Module | AWS-LC FIPS 4.x through `aws-lc-rs` | same |
| Linking | static | shared libraries next to the program |
| NIST CMVP certificate | [#5596](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5596) (static) | [#5595](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5595) (dynamic) |
| Operating environment listed | not yet checked | not confirmed to include Windows |

The program refuses to start when the module is not in FIPS mode; there is no
fallback. Published AES-256-GCM and PBKDF2 test vectors run in CI.

## NetBox connection

Only on request, only `https`, only `GET`. TLS 1.2 or 1.3 through `rustls` on
the same FIPS module; the server certificate is checked against the system's
certificates (plus an own CA if given) and this cannot be turned off. No
redirects or links from an answer are followed, so the API token goes to the
entered server only. No proxy support.

The API token is stored only in the vault and is left out of errors and the
audit log. It belongs to the address it was entered for: changing the address
removes it. Nothing fetched enters the host list before it is shown and
accepted; the accepted list works without a network. Not wiped: the copies that
the input events of the window library and the writing of the vault content may
leave in memory.

## VNC

VNC (RFB) protects neither the screen nor the input. The normal way to reach a
server is through SSH; a direct connection is a separate, explicit choice, with
no fallback from one to the other. Without a password (the server listening on
its own loopback interface) is the default.

In the application `vnc://[user@]host[:port]` goes through SSH (also from the
host list, right mouse button). `vnc+direct://host[:port]` is the direct,
unencrypted connection: it needs a current exception with a reason, as telnet does,
asks before anything is sent and stays marked as
not encrypted. The clipboard crosses only when a button is clicked, in either
direction.

**Exception: the VNC password scheme.** It encrypts a challenge with single DES
and uses only the first 8 bytes of the password. It is not approved
cryptography; the protocol fixes it. It is used only when the caller chooses it
for that connection and the server offers nothing without a password. The DES
implementation is the RustCrypto `des` crate, not the FIPS module. Do not rely on
it for protection: the tunnel provides that. The application only asks for
such a password when the vault holds a VNC password exception for the host,
with a reason and an end date that has not passed. That list is separate from
the exceptions for old SSH algorithms and telnet: neither grants the other. It is typed every time and not stored.

## Remote Desktop (`rdp`, only with the `rdp` build feature)

Only on request. Network Level Authentication (CredSSP) is required; NTLM only
when allowed for that server. TLS 1.2 or 1.3 through `rustls` on the FIPS
module. The server certificate is pinned on first use by its SHA-256; no
credential is sent before it matches.

In the program an unknown certificate is shown with its fingerprint and asked;
Escape refuses. A certificate other than the remembered one is refused, as a
changed SSH host key is, until the remembered one is removed in the vault. NTLM needs an exception of its own per host, with a
reason and an end date, kept apart from the one for old algorithms; its use is
written in the audit log. A password comes from the vault only from an entry
whose hosts begin with `rdp://`, or is typed. The text clipboard is offered to
the server only when ticked for that connection. Drives, printers and audio
are not redirected.

VNC and Remote Desktop tabs share the window with the terminals: only the
pane with the keyboard sends input or asks a question, they take no part in
sending to several sessions, a tab restored from the last time waits for a
click, and "Wipe all" ends them with everything else.

**The login itself does not use the FIPS module.** CredSSP, Kerberos and NTLM
come from the `sspi` library and RustCrypto, including MD4, MD5 and RC4 for
NTLM.

## Git repository (only with the `git` build feature)

The installed git is used; it is not part of the program or its releases, and
keeping it up to date is up to the organisation. The SSH connection is the
program's own, with the same algorithm lists and host key checks as a session.
**Git names its objects with SHA-1** (with collision detection), which is not
approved for protecting integrity (NIST SP 800-131A): the program does not
rely on it, integrity on the way comes from SSH, and what arrives still has to
be accepted change by change.

## Releases and updates

Releases are built by GitHub Actions from a tag, with checksums, a CycloneDX
list of parts, provenance attestations and an Ed25519 signature (FIPS 186-5),
and stay a draft until a maintainer publishes them ([releasing.md](releasing.md)).
The updater (`crates/update`) checks that signature with the FIPS module before
reading anything, refuses the same or an older version, checks size and SHA-256
of every file and keeps the old program. It only connects when asked, over TLS
1.2 or 1.3 with certificate checking, and installs only after the user confirms
the version. A build without the release key refuses every update.

## What an organisation decides

This project states what it does; whether that is enough follows from the
policy of who uses it.

- Cryptography: only the parts named above come from the FIPS module. If your
  organisation requires a validated module for the whole SSH connection, this
  program does not meet that.
- "Wipe all" also wipes the audit log. If your organisation has to keep it,
  save it first; the window offers that. The offer can be skipped.

## Open points

- `sspi` brings smart card libraries that are not used, among them `heapless`
  0.7 with unsoundness advisories and two unmaintained crates. They are ignored
  one by one in `.cargo/audit.toml`; the full download contains this code.

- Match the tested operating environments of the certificates against the
  platforms in use. Until then, do not describe a build as "FIPS validated".
- Confirm that module version 4.x is what the pinned crate builds: the crate
  documentation is inconsistent about this.
- The window library brings `ttf-parser`, which is no longer maintained
  (RUSTSEC-2026-0192, no known vulnerability). Accepted until it can be removed.
- Reading a `.ppk` key uses SHA-1 (version 2), Argon2 (version 3) and AES-CBC
  from the RustCrypto libraries inside the SSH library, not from the FIPS
  module: the file format fixes them. Only used once, to take a key into the
  vault; the files ask at most 256 MiB and a few seconds (`crates/import`).

## Controls (ISO 27001:2022 annex A)

The application supports these; an organisation still has to operate them.

| Control | How | State |
|---|---|---|
| 8.5 Secure authentication | key and password logins, host key checking; old algorithms only as dated exception | in place |
| 8.24 Use of cryptography | strict SSH lists; FIPS module for storage | SSH in place; vault: AES-256-GCM (SP 800-38D), PBKDF2-HMAC-SHA-256 (SP 800-132), keys from the FIPS module |
| 5.17 Authentication information | master password (15+), keys and passwords only inside the vault | in place; optional key file as second factor, recovery code, lock after 15 minutes, after sleep and on screen lock; FIDO2 open |
| 8.10 Information deletion | "Wipe all": one pass of zeros (NIST SP 800-88 "Clear" at best), vault first, then the other own files | in place; no guarantee on flash memory, and old copies of the vault are not reached (see the threat model); the audit log goes too, which the organisation has to approve |
| 8.15 Logging | audit log without secrets inside the vault, export by the user | in place |
| 8.8, 5.21 Vulnerabilities and suppliers | audit, deny, Dependabot, dependency review | in place |
| 8.25, 8.28, 8.32 Secure development | tests with every change, CodeQL, fuzzing, protected main | in place |
