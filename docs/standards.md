# Security standard

The rules the program is built to, so that a change can be checked against
them. They follow ISO 27001:2022, NIS2 and the NIST publications named in
`compliance.md`, which maps them to the controls. Nothing here is a
certification.

A change that cannot keep a rule changes this page first, with the reason.
"Test" means the build fails when the rule is broken; "review" means a person
has to look.

## Cryptography

| Rule | Checked by |
|---|---|
| Only approved algorithms: AES-GCM, PBKDF2 and HMAC with SHA-2, NIST curves, Ed25519; the validated module, or the program does not start | test, review |
| An older algorithm is allowed only as a named, dated exception for one host | test |
| Changing a password or recovery code leaves no earlier key able to open later versions, and asks who is asking | test |

## Secrets

| Rule | Checked by |
|---|---|
| Typed in `gate::secret_field`, which keeps no undo history | test (`ui_standard.rs`) |
| Never in debug output, error texts, logs or command lines | test for the types that hold them, review |
| Stored only in the vault; an export is made only on request, readable by its user only | test |
| Sent only to the host it was entered or stored for | test, review |

## What comes from outside

| Rule | Checked by |
|---|---|
| A server, file or list is hostile: every length, count and repetition has a limit | test, fuzzing |
| What cannot be checked is refused: a key file that cannot be read is not an empty one | test |
| Text of another computer cannot act in this one: no control characters to the clipboard, no unseen Enter | test |

## What the person does

| Rule | Checked by |
|---|---|
| Nothing types into a session while nobody can see and stop it | test |
| What would run on a host is shown in full before it is sent | test, review |
| One way for each action (`ui.md`) | test (`ui_standard.rs`), review |

## Changes and releases

| Rule | Checked by |
|---|---|
| Every change through a pull request with all checks passing | branch rule |
| No known vulnerable or unlicensed dependency | `cargo audit`, `cargo deny` |
| Releases are signed, and the program accepts nothing else | test |
| Size and idle use stay within `budgets.env` | test |

## Known gaps

- Keys and passwords of an open vault are ordinary strings: locking does not
  overwrite all of them in memory.
- Not every parser of outside input has a fuzz target.
- No review by someone outside the project yet, and one person can merge alone.
