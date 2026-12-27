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

## Open points

- Match the tested operating environments of the certificates against the
  platforms in use. Until then, do not describe a build as "FIPS validated".
- Confirm that module version 4.x is what the pinned crate builds: the crate
  documentation is inconsistent about this.
- The window library brings `ttf-parser`, which is no longer maintained
  (RUSTSEC-2026-0192, no known vulnerability). Accepted until it can be removed.
