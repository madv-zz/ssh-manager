# Moving from Xshell, MobaXterm or PuTTY

Also in [Dutch](migration.nl.md). Read the [manual](manual.en.md) for the rest.

## What is taken over

| | PuTTY | MobaXterm | Xshell |
|---|---|---|---|
| SSH sessions (name, address, port, user) | yes | yes | yes |
| Telnet sessions | yes | yes | yes |
| Serial sessions | yes | no | no |
| Folders | - | yes | yes |

PuTTY's **host keys** can be taken over too (see below).

Not taken over: **passwords**, key files, proxy, jump host, port forwarding, commands run after login, and all appearance settings. RDP, VNC and
other kinds of session are skipped. The preview names what each host loses.

## Importing

You need a vault. Open **Settings, Import hosts**, give the path of the file or
folder, click **Show what is in it**, check the list, then **Import N hosts**.
Nothing is stored before that last click.

### PuTTY

On the computer where PuTTY is, click **Read PuTTY on this computer**. It reads
the sessions and accepted host keys from the registry (Windows) or from
`~/.putty` or `~/.config/putty` (Linux). Nothing is changed there.

From another computer:

- Windows: export and give the path of the `.reg` file:

  ```
  reg export HKCU\Software\SimonTatham\PuTTY putty.reg
  ```

- Linux: copy `~/.putty` and give the path of that folder, or of its
  `sessions` folder or `sshhostkeys` file.

"Default Settings" is not a session and is left out.

**Host keys** are decided apart from the hosts, with **Trust N host keys**. Each
is shown with its fingerprint. Only new ones are added; one that differs from a
key already known, or is revoked, is never taken over. A trusted key means the
program connects without asking, so only trust keys from a source you trust.

**Pageant:** on Windows the keys loaded in Pageant are used when `SSH_AUTH_SOCK`
and `IdentityAgent` name no other agent.

### MobaXterm

Export your sessions to a `.mxtsessions` file, or give the path of
`MobaXterm.ini`; only its bookmarks are read.

### Xshell

Give a `.xsh` file, or the folder with them. An exported `.xts` file is a zip
archive: unpack it first and give the folder.

## After importing

- A host whose name exists already is skipped, or gets its folder in front of the
  name.
- Imported hosts are grouped under their folder, or under `import`. They have no
  tag of their own; give them one in `~/.ssh/config` as below.
- **Jump hosts and extra settings:** put them in `~/.ssh/config` under the
  **address** of the imported host:

  ```
  Host switch1.example.com
      ProxyJump admin@jump.example.com
      Tag vrp-prod
  ```

  For an imported host such a `Tag` counts for the production mark, the device
  type, the session log and `tag:` patterns (keys, passwords, exceptions).
- **Keys:** in **Settings, Vault** give the path of your key file (`.ppk` or
  OpenSSH) and click **Import**, then name the hosts it is for. Encrypted `.ppk`
  files of the old version 2 are not tested. Or point `IdentityFile` to an
  OpenSSH key.
- **Passwords:** type them at the first login and tick **Remember in the vault**.
- **Host keys:** unless the key is in `~/.ssh/known_hosts` or taken over from
  PuTTY, the first connection asks. Compare the fingerprint; do not just accept it.
- **Old equipment** needs an exception, see the
  [manual](manual.en.md#old-algorithms-and-telnet). So does every telnet host.

## Habits

Choose your old program under **Settings, Keys and mouse**:

| | Xshell | MobaXterm | PuTTY |
|---|---|---|---|
| Selecting copies | no | yes | yes |
| Right button | menu | pastes | pastes |

Copy and paste are also Ctrl+Shift+C and Ctrl+Shift+V. Pasting several lines
always asks first.

| You used | Here |
|---|---|
| Quick connect | the `user@host` field at the top left |
| Session manager, bookmarks | the host list with search and favourites |
| Compose bar | the line panel, Ctrl+Shift+L |
| Send to all sessions | tick boxes beside the tabs ([multi-send](manual.en.md#multi-send)) |
| SFTP window | **Files** |
| Tunnelling, X11 | **Tunnels**, with forwards from `~/.ssh/config` ([tunnels](manual.en.md#tunnels-and-x11)) |
