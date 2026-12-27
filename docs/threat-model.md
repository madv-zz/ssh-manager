# Threat model

Version for the basics phase. It is updated at the end of every block.

## What is protected

| Asset | Where it is |
|---|---|
| Private keys and passwords | key files of the user; later the vault |
| What is typed into and shown by sessions | memory of the program |
| Which servers are trusted | the user's `known_hosts` (read only) |
| The devices reached through the program | the network |

## Who may attack, and what stands in the way

| Threat | Measure | Still open |
|---|---|---|
| Someone between client and server | host keys checked; changed or revoked keys refused; strict algorithms; strict key exchange (Terrapin) | host certificates not supported (refused) |
| A hostile or compromised server sends crafted output | the terminal never fills or reads the clipboard; no title or file actions; output parser fuzzed | |
| A hostile server floods output | bounded queue and scrollback | |
| Malicious clipboard content | control characters removed; several lines need a confirmation | a single line ending in a newline runs at once, as in other terminals |
| Accidentally accepting an unknown key | the dialog puts "Do not connect" first; Enter does not accept | the user can still click through |
| Vulnerable or malicious dependency | locked versions, `cargo audit`, `cargo deny`, dependency review, Dependabot, package budget | a young drawing library (0.0.3) with one maintainer |
| Tampering with the build | actions pinned by commit, protected main branch, signed commits | no release signing yet |
| Theft of the computer or USB drive | nothing is stored by the program yet | vault, lock and second factor (blocks 1G to 1I) |

## Outside what the program can do

- A compromised operating system (key loggers, memory reading).
- Passphrases and keys may remain in memory or swap; wiping them is not
  guaranteed, also not by the libraries used.
- Cryptography outside AES-GCM in SSH is not from the FIPS module, see
  `ssh-algorithms.md`.
