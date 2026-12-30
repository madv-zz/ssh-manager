# Shared host lists

A list is a TOML file that several people use. The program never changes what
you have accepted on its own: it shows what differs, and you accept or reject
each change.

```toml
version = 1
publish = "administrators"      # or "everyone"
administrators = ["alice"]

[[host]]
id = "r1"                       # stays the same when the host is renamed
name = "core router"
address = "r1.example.com"
port = 22
user = "admin"
jump = "admin@jump.example.com"
allow_old = ["ssh-rsa"]         # old algorithms this host needs
folder = "core"
site = "north"
region = "west"
role = "router"
tags = ["router"]
```

Only `id`, `name` and `address` are required. A list never holds secrets: there
is no field for passwords, keys, key files or commands, and unknown fields are
refused. The free text fields (name, folder, site, region, role, tags) are not checked for
secrets: do not put any there.

The path may be the file or a directory that holds `hosts.toml`.

## From a git repository

Only in the full build (`scripts/build-release.sh full`, or `--features git`);
the basic build has no git code and says so. It uses the git installed on the computer.

In the shared list window, give the address instead of a path:
`user@host:team/lists.git` or `ssh://user@host:2222/srv/lists.git`, with
`#branch` after it for another branch than the server's own. The list is the
file `hosts.toml` at the top of the repository. Only SSH is used: no `https`,
no local repository, no password in the address.

- The program makes the SSH connection itself, under the rules of a session.
  The server's host key has to be known already: connect to the server once in
  a tab (a git server refuses the shell, after the key was asked), then fetch.
- It logs in with a key from the vault, the SSH agent or a key file from your
  SSH configuration without a passphrase. Stored passwords are not used and
  nothing is asked.
- git works on a temporary copy in the program's data directory that is removed
  afterwards. Nothing is checked out, so submodules, links and filters in the
  repository do nothing; your git settings and hooks are not used.
- Closing the window, locking the vault or "Wipe all" stops a fetch that is
  still running: git and the connection are ended before they go on. A publish
  that is stopped during the push says that the server may or may not have it.
- Publishing adds one commit and never forces: when someone else pushed
  meanwhile, nothing is written. Use branch protection on the server to decide
  who may publish. There is no screen for publishing yet, for files either.

## Accepting

- A rejected change stays away until the source changes that host again.
- A change that gives another address or port, another jump host or an extra old
  algorithm is marked, and "accept all" leaves it. This also holds for a new
  entry with the name of a host you already have.

## Connecting

Accepted hosts are in the host list, under their folder or under "shared".

- The connection goes through the jump host of the list, in place of the jump
  host or proxy command your SSH configuration names for that address. Every
  server on the way has its host key checked. Your own settings for a jump host
  do apply to it.
- `allow_old` allows nothing: old algorithms need your own exception that has
  not ended. With one, only those named by the list and your configuration are
  offered.
- A list never makes the program run a command, open a serial line or use
  telnet.

## Publishing

- Every edit carries what you saw when you made it. If someone else changed that
  host meanwhile, nothing is written and you choose.
- The file is compared once more just before it is replaced, and the previous
  version stays beside it as `.previous`. Locks on network shares are not always
  reliable: two people publishing in the same instant can still lose one of the
  two. Use git when that matters.
- A new version of the file belongs to whoever published it. On a Linux share,
  give the directory a shared group and the set-group-ID bit, or others lose
  write access.

## Administrators only is advice

With a plain file, `publish = "administrators"` only makes this program refuse.
Anyone who can write the file can edit it, including this setting, and the user
name is whatever the program is told. To enforce it, restrict write access to
the file and its directory on the share, or use a git server with protected
branches.

## Shared commands

A file of commands is read on request from the commands window. Every new,
changed and removed command is shown and decided on; only accepted ones are
kept, in the vault, and work without the file. A command is never sent by
itself: choosing it puts it in the line panel.

```toml
version = 1

[[command]]
name = "uplink"
text = "show interface {{port}}"
```

At most 500 commands and 512 KiB; a name of at most 100 bytes and a text of at
most 8 KiB, which may have several lines. A file with a double name, an unknown
field or a hidden or control character (tabs included) is refused whole. The
program does not write this file.

## A list on a server

Instead of a file or folder, the address of the list file can be given. It is
only read.

- `sftp://user@host/srv/lists/hosts.toml` (also `host:port`): the connection
  uses your keys, known host keys and SSH configuration, as a session does. No
  questions are asked, so connect to the server once first and remember its host
  key, and log in with a key or an agent.
- `https://user@host/dav/hosts.toml`: for a web server or WebDAV share. With a
  user a **Password** field appears; the password is kept in the vault and sent
  only to exactly that address. The certificate has to be valid for this
  computer and redirects are not followed.
