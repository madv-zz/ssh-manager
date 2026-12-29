# SSH algorithms

The program offers its own fixed lists; nothing comes from library defaults. A
test reads the server's log and fails on any name that is not on the list.

## Strict (default)

| Use | Algorithms |
|---|---|
| Key exchange | ECDH P-256 and P-384, DH group 16 (SHA-512), group 14 (SHA-256) |
| Host and user keys | Ed25519, ECDSA P-256/P-384/P-521, RSA with SHA-2 and at least 2048 bits (until the end of 2030, NIST SP 800-131A; then 3072) |
| Encryption | AES-GCM, AES-CTR |
| Integrity | HMAC-SHA-2 |

## Legacy (only as an exception)

Each of these was tested against OpenSSH: it fails with the strict lists and
works with the legacy ones.

| Old algorithm | Works |
|---|---|
| `diffie-hellman-group1-sha1`, `diffie-hellman-group14-sha1` | yes |
| `aes128-cbc`, `aes256-cbc`, `3des-cbc` | yes |
| `hmac-sha1` | yes |
| `ssh-rsa` host key (SHA-1) | yes |

Not yet tested against real equipment, DSA keys are not supported.

## Where the cryptography comes from

Only AES-GCM in the SSH layer uses the FIPS module. Key exchange, ECDSA,
Ed25519, RSA and AES-CTR come from other Rust libraries inside `russh`. An
auditor who requires validated modules for the whole connection is not served
by this design.

## Exceptions in the program

Old algorithms are only offered to a host with an exception in the vault: host
patterns (or `tag:` patterns), a reason and a last day (UTC). Without one, also
when the SSH configuration names them, the strict lists are used and the session
says why. A connection without a vault has no exceptions.
