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

## Accepting

- A rejected change stays away until the source changes that host again.
- A change that gives another address or port, another jump host or an extra old
  algorithm is marked, and "accept all" leaves it. This also holds for a new
  entry with the name of a host you already have.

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
