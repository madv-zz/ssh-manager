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
| Imported PuTTY data plants a trusted host key | shown with host, type and SHA-256 fingerprint and trusted only on their own button; a key is only added when nothing is recorded for that host in the vault or in any `known_hosts` file the SSH configuration names, so none is replaced or added beside another; names that `known_hosts` would read as patterns are refused; the registry and files are only read, with size and count limits | the user can accept a key that was wrong when PuTTY accepted it; a `UserKnownHostsFile` inside a `Match exec` block or only for a wildcard pattern under another alias is not compared |
| A program that poses as Pageant or the SSH agent | the agent only signs; its answers are bounded, at most 256 keys, a time limit on the list | a program of the same user can do this; a Pageant that hangs on the old window-message transport can hang the connection |
| A hostile or compromised server sends crafted output | the terminal never fills or reads the clipboard; no title or file actions; a title or link at most 4 KiB, at most 16 marks on a character, a repeat at most one line; output parser fuzzed | |
| A hostile server or program on it uses the forwarded X11 display | off unless asked for per shell; the server only gets a random cookie, replaced here by the real one; channels without a forwarding or without that cookie are closed before the local X server is reached; at most 64 at a time, 10 seconds to present the cookie; dropping the forwarding ends them | whoever gets through can do what any local X program can: read keys and windows (as `ssh -Y`); the restricted mode of the X SECURITY extension is not used |
| A hostile server floods output | bounded queue and scrollback | |
| A hostile SFTP server names a file so that it lands elsewhere or looks like something else | a name must be one ordinary file name; control and direction characters are refused for local files and replaced on screen | names that only look alike (other alphabets) |
| A hostile SFTP server sends an endless directory or file | at most 100,000 names; a file longer than announced is refused | a server can announce a huge file and fill the disk; the user sees the progress and can cancel |
| A broken-off download passes for the whole file | written to a `.part` file and renamed only when the announced size has arrived; an existing file is not replaced unasked | the content is as true as the server: nothing compares it to the original; on FAT a crash at the last step can leave an empty file |
| A hostile VNC server sends huge or broken screens, texts or nonsense | at most 16,777,216 pixels, 1 MiB of clipboard, bounded rectangles per update; time limits while logging in and within a message; parser fuzzed | a server can keep a connection busy by sending very slowly; the user can close it. One picture is under way at a time, cut into small textures |
| Someone on the way reads or changes a VNC session | through SSH by default; a direct connection has to be chosen, is asked about and stays marked | a direct connection is unprotected, and its password scheme is weak (`compliance.md`) |
| A broken-off upload passes for the whole file, or overwrites another | written to a new `.part` file, opened exclusively, renamed only when the server reports the full size; replaced only when asked, only an ordinary file and only in one step; a local link is not followed | the content is as true as the server's answers; a lost connection leaves the `.part` file behind; the directories of the path are followed as the server has them |
| Renaming or removing on the server hits more than was meant | no recursion: a directory must be empty; a path ending in a slash is refused and links are renamed or removed themselves; a new name is one file name and must be free; what is removed is looked up first and checked again | SFTP has no way to check and act in one step, so the server, or someone else on it, can still swap something in between |
| A forward from a configuration file opens a way in to others | loopback unless the line names another address, which is reported as exposed; a SOCKS proxy only on loopback; names to listen on are not looked up | in the app no forward starts by itself and an exposed one only after a warning and a yes, which the lock screen discards; a silently dead network is only noticed when the SSH connection ends |
| The file window is a second way in, or acts without the user meaning it | it is one more channel on the connection of the session, with its login and host key check; replacing and deleting ask first and write out the path, as does dragging a file to a production host; file actions are in the audit log; production hosts stay marked; not shown while locked; transfers are cancelled when the tab or session ends | on a host not marked as production a dragged file is uploaded without a question; transfers go on while the vault is locked, as sessions do; the audit log records what was asked, not whether it succeeded, and nothing without a vault |
| "Wipe all" destroys someone else's files, or is set off by an attacker | only on a click or `--destroy` with a terminal as input, after typing a phrase; in the data directory only fixed names with matching content, and temporary git directories holding nothing but a bare repository; outside it only files the vault recorded and whose content (SHA-256) is unchanged; links, junctions, hard links and `.ssh` are not touched; directories are only removed when empty | anyone at the unlocked computer can do it, also on the locked screen (they could delete the files anyway); a program of the same user can offer a terminal of its own; on Windows a hard link is not noticed, so the content of its other name is overwritten too; between looking and removing, another program of the same user could swap a directory |
| Malicious clipboard content | control characters removed; several lines need a confirmation | a single line ending in a newline runs at once, as in other terminals |
| Accidentally accepting an unknown key | the dialog puts "Do not connect" first; Enter does not accept | the user can still click through |
| A forged or old release is offered as an update | Ed25519 signature checked first; not older than what runs or was ever offered; size and SHA-256 of every file; nothing fetched or installed without a click | the highest offered version is a plain file beside the program and goes with "Wipe all": a new or wiped copy accepts any signed release newer than itself; whoever holds the release key can make any update |
| Vulnerable or malicious dependency | locked versions, `cargo audit`, `cargo deny`, dependency review, Dependabot, package budget | a young drawing library (0.0.3) with one maintainer |
| Tampering with the build | actions pinned by commit, protected main branch; releases signed with Ed25519 and checked by the updater | the release key is not added yet, so nothing is released or accepted; the protected environment and the tag rule of `releasing.md` must be set up before it is; no Windows code signing |
| Theft of the computer or USB drive | the vault: AES-256-GCM, a password of 15 characters or more, PBKDF2; locking, and an optional key file as second factor | the key file is only as safe as where it is kept |
| Someone guesses the master password on a stolen vault | 600,000 rounds of PBKDF2 per guess | a weak but long password can still be guessed |
| The vault file is changed | every byte is authenticated | |
| An old copy of the vault is put back | none: there is no state outside the file | accepted |
| An old copy and an old password | changing the password replaces the content key and every slot key, and the recovery code with it; it asks for the password in use now | the old copy itself stays readable with the old password; so do `vault.replacedN`, `vault.damaged` and backups beside the vault |
| A shared list that was tampered with | nothing changes without acceptance; another address, jump host or old algorithm is marked and not accepted in bulk; strict parsing, size limits, fuzzed | a list is not signed; "administrators only" is advice (`shared-lists.md`) |
| A hostile git server or repository runs something here (feature `git`) | nothing is checked out; `hosts.toml` must be an ordinary file of limited size; git runs without user and system settings and hooks, speaks SSH only, on a new temporary repository; addresses that could be read as an option or a remote helper are refused; time, disk use and what the server may send (64 MiB) are bounded; memory too: no single allocation of git over 256 MiB, and on Linux at most 1 GiB of address space for git and each program it starts | the installed git parses what the server sends: keep it up to date; the disk limit is checked a few times per second, not enforced by the system; on Windows only the size of each allocation is limited, not their total |
| Another program on the computer uses the connection made for git | loopback only, a new 256-bit secret per operation in the environment of git, and only reading (when publishing: writing) this one repository | a program of the same user can read that environment, as it can read the memory of the program |

## Outside what the program can do

- Every save writes a new vault file, so earlier versions can remain in free
  space on any disk, certainly with copy-on-write file systems and snapshots.
  Flash memory also keeps old blocks: overwriting a vault on a USB drive or SSD does
  not guarantee that older copies are gone, and such a copy opens with the
  password of that time. "Wipe all" is best effort unless part of the key lives
  elsewhere (key file or hardware key, block 1I) and is destroyed too. It
  overwrites the program's files once with zeros and destroys a key file only
  when asked, with the password. It does not overwrite the program file (it
  holds no secrets) or the libraries beside it. The list of backups and key
  files can be incomplete: a restored older vault does not know of those made
  after it, and an interrupted run loses the list with the vault. On Windows a second name of a file (hard link) is not noticed.
- A compromised operating system (key loggers, memory reading).
- Passphrases and keys may remain in memory or swap; wiping them is not
  guaranteed, also not by the libraries used. Locking wipes the stored passwords,
  private keys, tokens and log key of the vault and what was typed; copies made
  while the vault was read, while a field grew or by a session that still runs
  are not reached.
- Cryptography outside AES-GCM in SSH is not from the FIPS module, see
  `ssh-algorithms.md`.

## Locking, second factor, recovery

- The vault locks after 15 minutes without input, when the computer slept and
  when the screen is locked (Linux and Windows). Running sessions continue;
  a block of commands being sent is paused.
- The screen lock is asked every 5 seconds while the vault is open: the
  `LockedHint` of logind, or on Windows `LogonUI.exe` in `tasklist`. A screen
  locker that does not set the hint is not noticed.
- A suspend is noticed after waking up, as a tick that came 10 seconds late: the
  keys stay in memory (and a hibernation file) while the computer sleeps.
- A window that is not drawn may only lock when it is shown again.
- A key file is refused on the same file system (drive letter on Windows) as
  the vault. Two partitions of one stick count as different and are not noticed.
- The recovery code (160 bits) opens without password and key file: whoever
  holds it holds the vault.
- A backup is a copy of the encrypted file and opens with the password of that
  moment.
- Running sessions hold copies of the stored keys and passwords, also while the
  vault is locked: locking stops the user interface, it does not wipe those.
- A recovery code stays valid after a change of password, until a new one is
  made.
- On Windows a sleep shorter than 15 minutes is not noticed.

## Session logs

Built as a library (`crates/sessionlog`).

- A log may hold secrets a device echoed. It is AES-256-GCM encrypted per
  record under a key per file, derived from a log key of its own. File names
  are random; the host name is inside the encryption. Sizes, the number of
  records and file times stay visible.
- Changed, reordered, left out or borrowed records are refused. A log that was
  cut off at the end, also between records, shows as unfinished, like one of a
  crashed program. Deleting a log, or putting an older copy back, is not
  noticed: there is no state outside the file.
- Records reach the operating system at once but the disk only on sync and at
  the end, so a power cut can lose the last part.
- Files are made readable for the owner only (on Windows: the rights of the
  folder).
- Retention (90 days unless changed) removes only files that open with the log
  key and are not being written. A damaged log whose start still opens ages by
  its last record that opens. It trusts the clock of the computer: a clock
  set far ahead removes logs early. Removing is not wiping; what stays on the
  disk is encrypted.
- Export writes readable text where the user says, never over an existing file
  and without a temporary file. Escape sequences and control characters are
  left out, so showing the file cannot steer a terminal. That file is outside
  the protection of the program and outside retention.

## Colour rules

Built as a library (`crates/highlight`). The rules only return positions in the text on screen, so copies and logs
are unchanged. The matcher does not backtrack, but finding all matches of a
pattern of the user can still take time quadratic in the line. So only the
first 4096 bytes of a line are looked at, and all rules together have a budget
of work and time per line; past it the rest stays uncoloured. Colour is a
hint: a device can print anything, also "up" in green. Rules of the user are
limited in number, length and compiled size.

## Serial and telnet

- Telnet sends everything readable; it only starts with an exception in the
  vault that names the host and has not ended.
- A serial console has no login of its own: whoever uses the port has what the
  device shows there.

## Remote Desktop (only with the `rdp` feature)

- An unknown or changed certificate is refused before anything is sent inside
  TLS; NTLM only when the caller allows it. In the program a changed
  certificate cannot be accepted by answering a question.
- With the clipboard ticked, the server can replace the local clipboard while
  its tab is shown, also in a pane beside the one with the keyboard.
- The picture is limited to 4096 by 4096 pixels. No key or click is sent while
  a dialog or the lock screen is up, or another tab or pane has the keyboard
  (the same for VNC).
- The login library keeps copies of the password that are not wiped, and uses
  cryptography outside the FIPS module.
- It brings unmaintained and unsound parts (see `.cargo/audit.toml`); a panic
  while decoding what the server sends closes the whole program.
- Not yet tried against a real Windows server.

## Session logs in the program

On for every host in a new vault, so that a session can be traced; the host
patterns narrow or stop it. The output can hold secrets of a device, so the logs
are encrypted and removed after 90 days. Only what the device sends is written, so typed
passwords are not, unless the device shows them. The key is in the vault; a log
exported as text is readable.

## Unsafe code

The workspace forbids `unsafe`, with one exception: `crates/waydrop`, which
receives dropped files under Wayland. It has one `unsafe` call, to share the
connection of the window library. What another program drops is read as a list
of local files only, at most 1 MiB, and uploading to production still asks.
The exception ends with winit 0.31.
