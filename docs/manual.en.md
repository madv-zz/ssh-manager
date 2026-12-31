# User manual

Also in [Dutch](manual.nl.md). Coming from Xshell, MobaXterm or PuTTY: read the
[migration guide](migration.en.md) too.

> **Pre-release.** The program has had no external security review. Do not trust
> it with real credentials yet. See [what is untested](#what-is-untested).

Button names below are those of the English interface. All names in this manual
under `example.com` are examples.

## Getting the program

There is no published release yet. Build it from source; on Linux only Docker is
needed. In a checkout of the repository:

A release has two downloads: the **basic** one, without VNC, Remote Desktop and
git, and the **full** one (file names ending in `-full`) with all three. Each
updates only from its own kind; to change kind, download the other one and put
it over the program. To build the basic program in a checkout of the repository:

```sh
dev/release.sh sh -ec 'scripts/build-release.sh; mkdir -p target/dist
    cp "$CARGO_TARGET_DIR"/dist/* target/dist/'
```

The program is then `target/dist/ssh-manager`, built for Ubuntu 22.04, Debian 12
and newer (x86-64). For the full program:

```sh
dev/release.sh sh -ec 'scripts/build-release.sh full; mkdir -p target/dist-full
    cp "$CARGO_TARGET_DIR"/dist-full/* target/dist-full/'
```

Windows builds are made by the release workflow; building by
hand on Windows is not described here. On Windows the `.exe` and the `.dll` files
beside it have to stay together.

Put the program in a folder you can write to, for example on a USB stick, and
start it. Nothing is installed. It keeps everything in a `data` folder beside the
program, never in your user profile. It does read your SSH files in `~/.ssh`
(Windows: `%USERPROFILE%\.ssh`) and never writes them.

Supported: x86-64 Linux from Ubuntu 22.04 and Debian 12, Windows 11 and Windows
Server 2025. **Windows 10 is not supported.** On Windows older than 11 24H2 a
console window stays open behind the program.

## First start

The language follows your system (Dutch or English).

The first start is a setup of five steps. **Skip setup** (or Esc) leaves it;
nothing is read then.

1. **Appearance:** language, theme and **Text size** (Small, Normal, Large).
2. **Make a vault.** Type a **Master password** of at least 15 characters
   (NIST SP 800-63B asks that of a password used on its own), type it **Again**
   and click **Create**. The vault holds keys, passwords, host keys you
   remember, imported hosts and settings, encrypted. If you lose the password
   and have no recovery code, the content is lost. **Continue without storing**
   (or Esc) works too, but then nothing is kept and the Vault, import, list,
   NetBox, command and log windows are not there.
3. **Which program are you used to?** **Xshell**, **MobaXterm**, **PuTTY** or
   **Linux**. This decides what selecting and the mouse buttons do (see
   [Keys and mouse](#keys-and-mouse)).
4. **Where do your hosts come from?** Nothing is ticked: your SSH configuration,
   an import from another program, NetBox or a shared list. The last three need
   a vault.
5. **Ready:** what will happen. Nothing is read before **Finish**.

Later starts show **Open the vault**: type the password and click **Open**.

The window has a menu, a toolbar, the host list on the left, tabs above the
terminal and a status line with the session and the size of the terminal.

- **View:** **Theme** (System, Light, Dark), **Text size**, **Scrollback** (1000,
  5000, 10000 or 50000 lines per session; fewer drops the oldest lines, more takes
  more memory), **Language**, **Keys and mouse**.
- **Tools:** **Use my SSH configuration**, **Choose where hosts come from…** and,
  with a vault, **Session logs**, **Commands**, **Vault**, **Profiles**, **Aliases**, **Import
  hosts**, **Shared list…** and **NetBox**.
- **Help:** **Updates**, **Wipe all** and the version.

The windows of these (and Files and Tunnels) are windows of their own: move them
anywhere, also to another screen. The system close button closes them.

## Connecting

Three ways:

- Type `user@host` in the field at the top left and press Enter. This field takes
  no port: `host:22` would be read as a host name. Set the port in your SSH
  configuration.
- Double-click a host in the list, or move to it with the keyboard and press
  Enter.
- From a terminal: `ssh-manager connect [USER@]HOST [-p PORT] [-i KEYFILE]`.

### Where hosts come from

The list shows the hosts named in `~/.ssh/config`, imported hosts, and hosts you
accepted from a shared list or NetBox. The program has no form to add a single
host: add it to your SSH configuration and restart. Right-click an imported host
to **Edit** its name, address, user or port, or to **Delete** it from the list.

The SSH configuration is only read when you chose that, in the setup or under
Tools. Without it, nothing below applies.

```
Host switch1
    HostName switch1.example.com
    User admin
    Port 2222
    ProxyJump jump.example.com
    Tag vrp-prod
```

Applied from the configuration: `HostName`, `User`, `Port`, `IdentityFile`,
`IdentitiesOnly`, `IdentityAgent`, `UserKnownHostsFile`, `HostKeyAlias`,
`ProxyJump`, `ProxyCommand`, `ServerAliveInterval`, `ServerAliveCountMax`, `Tag`,
`Host`, `Match` and `Include`; old algorithms only with an
[exception](#old-algorithms-and-telnet). Most other options are not used;
when connecting fails, the terminal names them. `LocalForward`, `RemoteForward` and `DynamicForward` are
listed under [Tunnels](#tunnels-and-x11).

A `ProxyCommand` or `Match exec` command is only run after you click **Run** in
the question **Run a command on this computer?**.

### The host list

- **Search hosts** filters on name, address, tag and site.
- **Group by** File, Site or Tag.
- The star marks a favourite. **Favourites** and **Recent** are shown on top.
- When two hosts have the same name, each is shown with its address, and a
  favourite or recent use of that name shows both.
- A tag `production`, `prod` or ending in `-prod` marks the host red, with the
  line **PRODUCTION: …** above the terminal.
- A tag containing `vrp`/`huawei`, `comware`/`h3c`, `cisco`/`ios`,
  `junos`/`juniper` or `linux`/`debian`/`ubuntu` sets the device type for
  colouring and [line by line](#sending-line-by-line).
- These marks count however you open the host, also for imported hosts and from
  the `user@host` field. An entry of your SSH configuration with `HostName` also
  marks and logs sessions to that address; `tag:` patterns for keys, passwords
  and exceptions do not take its tag that way. Production wins.

### Host keys

A known key (`~/.ssh/known_hosts`, or remembered in the vault) connects at once.
An unknown one shows **Unknown host key** with the fingerprint. Compare it with a
trusted source, then **Do not connect**, **Trust this once** or **Trust and
remember**. A changed or revoked key is refused; there is no button to override
it. For a key in `known_hosts`, remove the old line there after you have checked.
A key remembered in the vault is removed in **Tools, Vault**, under
**Remembered host keys**: **Remove**, then **Remove this host key**.

### Logging in

Tried in this order: vault keys whose host patterns name the host; the key files
of the configuration (or `id_ed25519`, `id_ecdsa`, `id_rsa`), through the SSH
agent when it holds them; the other vault keys without patterns; other agent
keys (not with `IdentitiesOnly`); a password. The agent is the one in
`SSH_AUTH_SOCK` or `IdentityAgent`; on Windows, when neither names one, PuTTY's
Pageant.

An encrypted key file asks for its passphrase. For a password, tick **Remember
in the vault** if you want, and click **Log in**. Logins that ask a second
question, such as a one-time code, are not supported.

A password remembered this way is only sent to the port it was typed for; on
another port the terminal says so and you are asked again. A password you add by
hand under **Keys and passwords** is for any port.

When a session ends, press Enter to connect again.

## Profiles

A profile gives a group of hosts a default user, key and device type, for those
who do not keep that in an SSH configuration. Click **Tools**, **Profiles**.
Give a **Profile name** and **Host patterns** (such as `sw-*, *-core*, *-olt-*`)
and/or a **Tag**, and as wanted a **User name**, a **Key from the vault** and a
**Device type**. The form says how many hosts in the list it matches. Click
**Add**. **Change** puts a profile back in the form (**Save profile** or
**Cancel**), **Move up** and **Move down** set the order, **Delete** and then
**Really delete** removes it.

- A profile applies to hosts from every source and to jump hosts. It matches on
  the name in the list and on the address. The patterns work as for keys and
  passwords: `*`, `?`, `!` excludes, case counts. A host that matches the
  patterns or the tag matches.
- What you type, what is set for the host, the SSH configuration and the list go
  first. A key of the profile is only used when you give none and the
  configuration has no `IdentityFile`. A device type that the tag already says
  also goes first, except a tag from a shared list: there your profile's device
  type goes before it.
- A shared list chooses the names, addresses and tags of its hosts, and so which
  profile matches them. When you review a list, each new or changed host that a
  profile would give a user or key says so, and **Accept all without warnings**
  leaves it out.
- Then, for each of user, key and device type, the first matching profile in your
  order that has it.
- A profile cannot allow old algorithms and holds no passwords, exceptions or
  jump hosts. It is kept in the vault; a shared list cannot add or change one.
- User and key count for SSH, also VNC through SSH; not for Remote Desktop.

## Working in the terminal

### Tabs and panes

Each session is a tab; **x** closes it. **Split right** and **Split down** show up
to six terminals at once. While the window is split, each pane has its own row of
tabs, and `>` marks the pane with the keyboard. A new tab opens in that pane.
Drag a tab onto a pane, or right-click it and choose **Move to pane**; an empty
pane has a button for each session; panes are
numbered left to right and top to bottom. A pane goes when its last tab does.
**Close pane** removes a pane; its tabs stay open and move to the neighbouring
pane. With a vault, tabs and panes come back at the next start **without**
connecting: click **Connect**.

### Keys and mouse

| | Xshell | MobaXterm | PuTTY | Linux |
|---|---|---|---|---|
| Selecting copies at once | no | yes | yes | no |
| Right button | menu Copy/Paste | pastes | pastes | menu Copy/Paste |
| Middle button | - | - | - | pastes the clipboard |

Without a choice the MobaXterm behaviour applies. In every profile:

| Keys | Action |
|---|---|
| Ctrl+Shift+C / Ctrl+Shift+V | copy / paste |
| Ctrl+C, Ctrl+V | sent to the device |
| Ctrl+Shift+F | search the screen and scrollback (**Older**, **Newer**) |
| Ctrl+Shift+L | open or close the line panel |
| Ctrl+Tab, Ctrl+Shift+Tab | next, previous tab |
| Ctrl+Shift+W | close the tab (or an empty pane) |
| Shift+PageUp, Shift+PageDown | scroll (10,000 lines are kept) |

### Pasting several lines

Pasting more than one line, or one line that ends in a line break and would so
run at once, shows **Send the pasted text?** with the text:
**Cancel**, **Paste** (all at once) or **Line by line**.

### Sending line by line

The line panel sends a block one line at a time and waits for the device prompt
before the next one (at most 30 seconds). Choose the device type (Huawei, H3C,
Cisco, Juniper, Linux, Other) or tick **Fixed delay**. **Send all** starts,
**Pause**, **Resume** and **Stop** control it. It stops by itself on an error
line, on a question such as `[Y/N]` or a password prompt, and when no prompt
comes back. A pager (`---- More ----`) is paged through with the space bar. **Send all** sends every ticked line that was not sent yet,
wherever the cursor is. **Enter** sends one line and takes it out of the block,
from the top or from where you clicked; **Shift+Enter** starts a new line.
Ctrl+Enter sends one line and keeps it; click in the text to choose which. A line counts as sent until you change it or paste the
block again.

Every line has a tick box. Unticked lines are skipped, also by the sessions that
follow with multi-send. A following session is not sent a line twice either. Open the panel with **Line by line** in the toolbar or
with Ctrl+Shift+L.

Below the terminals the stored commands are buttons: one fills the line panel,
so nothing reaches a host until you send it. The bar at the bottom sends one
line, on Enter, to the current tab and to the ticked ones.

### Multi-send

With more than one tab, each tab has a tick box. What you type or paste in a
ticked tab also goes to the other ticked tabs; a bar at the top names them. With a
production host in the group you are asked first (**Send to these hosts**).
**Stop multi-send** ends it, **Stop all** stops running blocks.

### Saved commands

**Tools, Commands**: give a name and a command and click **Add**. Fields
written as `{{name}}` are asked for. Choosing a command puts it in the line panel;
nothing is sent until you do that. Under **Shared commands** you can read a
[command file](shared-lists.md#shared-commands) and accept its commands.

### Command aliases

One way of typing for several vendors. **Tools, Command aliases**: tick
**Replace aliases on Enter** (off by default). Each alias has a command per device
type; the starter set has read-only `show` commands such as `sh ip route`, which
becomes `display ip routing-table` on Huawei and H3C, `show route` on Juniper and
`show ip route` on Cisco. Change, add or remove them, or **Restore starter set**.
They are kept in the vault; shared lists cannot add them.

The device type is the one used for sending line by line (tag or profile). On
Enter, the program erases what you typed and sends the command; the device shows
it. That only happens when the line on screen is exactly its command prompt
followed by the alias, and you typed exactly that. Otherwise the line goes as you
typed it: for an unknown type or an empty field, when the echo has not arrived
yet, at a password or yes/no question, in a pager or a full-screen program, and
after arrows, history or Tab completion. Lines sent one by one are translated too,
but not while several sessions get them. With multi-send every session gets the
command for its own type, or, if one of them cannot be translated safely, none is.

Juniper completes words when you press Space, so the line no longer matches what
you typed and nothing is replaced. `set cli complete-on-space off` on the device
turns that off for the session.

## Files (SFTP)

With an SSH session open, click **Files**. **Up**, **Home**, **Refresh** and
**Open folder** move around. **Download** saves the selected file in the folder of
**Download to folder**; **Choose...** fills the **File to upload**, **Upload** sends it, or drag files
(not on Wayland)
onto the program (on a production host that is asked first). With the vault
open, uploads, downloads, deletes and renames that were asked for are in the
audit log, by name. Give full paths. **Rename** and **Delete** work on the server;
deleting asks first and only removes empty folders. Folders are not transferred.
Replacing an existing file is asked first.

## Tunnels and X11

With an SSH session open, click **Tunnels**. It lists the `LocalForward`,
`RemoteForward` and `DynamicForward` lines your SSH configuration has for this
host; the program has no form to add one.

```
Host switch1
    LocalForward 8443 web.example.com:443
    DynamicForward 1080
```

None starts by itself: click **Start tunnel**, and **Stop tunnel** to end it. A
forward that others than this computer (or the server) can reach is marked and
asks first (**Open to others**). A SOCKS proxy only listens on this computer. A
running tunnel shows as `[tunnel]` or `[open tunnel]` behind the tab title.
Tunnels end with the session.

X11 forwarding is off. **Connect again with X11...** and **Connect with X11** end
the running shell of the tab and start a new one with it; the tab shows `[X11]`.
It is trusted forwarding, like `ssh -Y`: programs on the server can read your
screen, keyboard and clipboard.

No X server is shipped with the program. On Linux it uses that of your desktop,
named by `DISPLAY`. On Windows you can optionally install one yourself (such as
VcXsrv or Xming); without `DISPLAY` the program then looks at `localhost:0`. When
nothing listens there, the tab says no X server was found. This has not been
tried on real Windows.

## Telnet and serial

Type in the `user@host` field:

- `serial:/dev/ttyUSB0@115200` or `serial:COM3` (9600 when no speed is given), or
  open **Serial port**, choose the speed, click **Search ports** and click a
  port. A serial tab has a **Break** button.
- `telnet://host` or `telnet://host:2323`. Telnet is not encrypted and needs an
  exception first.

## VNC

Right-click a host and choose **VNC screen (through SSH)**, or type
`vnc://user@host:5901`. The program logs in with SSH and reaches the VNC server
on that computer itself (port 5900 when none is given).
`vnc+direct://host` goes straight over the network, **not encrypted**. It needs an
exception first, as telnet does, and asks you to confirm (**Connect
unencrypted**). A VNC server that asks for a VNC
password needs an exception under **Exceptions for VNC passwords**; that scheme is
weak. **Send my clipboard** and **Copy the server's clipboard** move text, only
when you click them.

## The vault

**Tools, Vault** holds:

- **Keys.** Give a **Name**, choose Ed25519, ECDSA P-256 or P-384 and click
  **Generate**; or give the path of a private key file (OpenSSH or PuTTY `.ppk`)
  and click **Import**. **Copy public key** gives what you put on the device. In
  the host field, name hosts for which the key is tried first.
- **Passwords**, per host pattern and user.
- **Master password**: give the **Current password or recovery code**, type the
  new one twice and click **Change master password**. A vault with a recovery
  code gets a new one, shown once; the earlier code stops working.
- **Key file** as second factor: give a path on another drive, click **Make a key
  file there**, then set the password with that path still filled in. From then on
  both are needed.
- **New recovery code**: give the current password first. The code is shown
  once. Write it down; it opens the vault in the password field, without
  password or key file.
- **Make backup** writes an encrypted copy. To put one back: on the start screen
  type the password of the backup, open **Restore a backup**, give the file and
  click **Restore**.
- **Lock now**, and **Audit log**, **Export** (readable text, not encrypted).

The vault locks itself after 15 minutes without keys or mouse, and after the
computer slept: after a suspend it locks within a few seconds of waking up, not
before going to sleep. It also locks within a few seconds after you lock the
screen. On Linux that needs `loginctl` and a desktop that reports the lock to
it; on Windows the program asks `tasklist` whether the lock screen is up, so
where that is not allowed the lock is not noticed. Open sessions go on.

Host patterns are separated by spaces or commas; `*` and `?` match, `!` excludes,
`tag:pattern` matches the tag. They are compared with the host as connected to:
for an imported or listed host that is its **address**, not its name in the list.

### Old algorithms and telnet

Old SSH algorithms and telnet are only used with an exception: under **Exceptions
for old algorithms** give the hosts, a reason and a last day (`YYYY-MM-DD`) and
click **Add**. See [SSH algorithms](ssh-algorithms.md).

An RSA key shorter than 2048 bits, of the server or your own, also needs an
exception that allows `ssh-rsa`, even when the server signs with SHA-2. An
exception added here for a host whose configuration names no old algorithms
allows all of them; one that names some allows only those.

With an open vault there is also a button under the terminal, **Allow with an
exception…**. The host is filled in, the end date is half a year from now and you
give the reason. **Add and connect again** keeps the exception, writes it in the
audit log and connects again. Such an exception allows only the algorithms it
was offered for, and not telnet.

## Session logs

A new vault logs every session (`*`). **Tools, Session logs**: narrow the host
patterns or empty the field to stop, and set **Days to keep** (90 by default). Logs are encrypted in `data`; **Export** writes
one as readable text into the `data` folder. It applies to sessions opened after
you set it.

## Shared host lists

**Tools, Shared list…**: give the path of the list file or its folder and click
**Fetch**. Nothing is taken over until you **Accept** or **Reject** each change (or
**Accept all without warnings**) and click **Apply**. The program only reads the
file; there is no screen for publishing, so edit it with a text editor. You can
have several lists, from files, servers and git: each one you applied stays listed
in this window, with its own **Folder in the host list** and a button to forget
it. Format:
[shared host lists](shared-lists.md).

### From a server

In the same field give the address of the list file:

- `sftp://user@example.com/srv/lists/hosts.toml`, with `:2222` behind the server
  for another port. It logs in as a tab does, but nothing is asked: connect to
  the server once first to remember its host key, and use a key or the SSH agent.
- `https://user@example.com/dav/hosts.toml` for a web server or WebDAV share.
  With a user a **Password** field appears; the password is kept in the vault and
  sent only to that address. The certificate has to be valid for this computer,
  and redirects are not followed.

Only a `hosts.toml` can be fetched. A list of MobaXterm, PuTTY or Xshell is taken
over once with **Import hosts**.

### From a git repository

Only in the full download; the basic one says
**This is the basic build; git is in the full download.** It uses the git installed on your computer, over SSH
only. In the same field give `user@example.com:team/lists.git` or
`ssh://user@example.com:2222/srv/lists.git`, with `#branch` behind it for another
branch. The list is `hosts.toml` at the top of the repository. Locking the vault,
**Wipe all** or closing the window stops a fetch that is still running.

Nothing is asked during a fetch, so first connect to the server once in a tab and
click **Trust and remember** (a git server then refuses the shell; that is fine),
unless its key is in `known_hosts` already. You also need a key that works without
typing: from the vault, the SSH agent, or a key file without a passphrase.

## NetBox

**Tools, NetBox**: fill in **Address** (`https://netbox.example.com`), **API
token** (read only is enough) and, if needed, **Extra CA file**; click **Save**,
then **Fetch**, and accept the changes as for a shared list. Devices and virtual
machines with a primary IP address are offered. NetBox is only read, only when you
ask. Accepted hosts also work without a network.

**Another NetBox** adds a further server, each with its own address, token,
selection and accepted list. **Folder in the host list** says where its hosts
stand; left empty it is `netbox`. Click a server at the top of the window to
change or forget it.

### Choosing what is imported

After **Fetch** the window says how many hosts are selected. Open **Selection**
to narrow that down; nothing is fetched again and nothing changes in the host
list until you accept the changes.

- Pick a kind: **Site group**, **Role**, **Region**, **Site**, **NetBox tag** or
  **Manufacturer**. Each value shows how many hosts have it.
- Tick a value to import only that; **Leave out** drops it, and always wins.
  With ticks in several kinds a host must fit each of those kinds; within one
  kind one tick is enough. A value does not include its sub-groups or
  sub-regions.
- **Only sites with a device named** takes patterns with `*` and `?`, separated
  by commas or spaces, such as `*-core*, *-ups*`: everything on a site with a
  device that fits one of them. Case does not matter. This also has to fit
  together with the ticks.
- Nothing ticked and no pattern: everything.

The selection is kept in the vault with the NetBox settings. A host you accepted
before that falls outside it is offered as a removal, and the window says how
many of the removals are of that kind.

In the host list NetBox hosts stand under their site group, then their site. When
the device names of a site begin alike, that start is shown beside the site name:
`101 (ex.abc)` for `ex.abc.er1` and `ex.abc.ups1`. A device made by Huawei, H3C,
Cisco or Juniper gets that device type (for line-by-line paste and command
aliases) unless a tag or a profile says otherwise.

## Updates

**Updates** (under Help and on the start screen) is meant to look for a newer
release (**Check for updates**) or read a downloaded one (**Update from this
folder**), and to install it only after you click **Install version**.
**It does not work yet:** there is no release key, so every build says it has
none and can neither check nor install anything. To get a newer version, build
it again. See [releases](releasing.md) for how it is meant to work.

## Wipe all

**Wipe all** (under Help and on the start screen) destroys the vault, the
program's data and the program itself after you type `destroy everything`.
From a terminal: `ssh-manager --destroy`. Read the limits shown on that screen.

The audit log goes too. With the vault open (or after **overview**), the window
can first save it to a file outside the data folder.

## What is only in the full download

- **VNC** (`vnc://host`) and **Remote Desktop** (`rdp://host`).
- **Git** as the source of a shared list; it uses the git installed on the
  computer.

The basic program says so when you try one of them. Not in this version:
publishing to shared lists, and an X server. Updating waits for the release key.

## What is untested

- **Real devices.** The SSH algorithms, line-by-line prompts and errors, telnet,
  serial and the Break button have not been verified against real equipment.
- **VNC and Remote Desktop** have not been tried against real servers, only
  against test servers. Remote Desktop not against a real Windows server.
- **Tunnels, X11, git and updates** have only been tried in automated tests, not
  in daily use: X11 not with a range of desktops, git not against hosting
  services, updates never with a real release. Locking with the screen was not
  tried with the lock screens of real desktops.
- **Windows.** The automated tests run on Windows; the program has not been tried
  by hand on a Windows computer as a user would, including serial ports, the SSH
  agent, Pageant, reading PuTTY from the registry and wiping the program itself.
- Imports from other programs and NetBox are tested with sample data, not with
  every version of those products.
