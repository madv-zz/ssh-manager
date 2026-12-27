# X server for Windows: assessment of VcXsrv

Checked on 27 December 2026, from web pages and the source tree only: no
installer or program was downloaded or run. On Linux the program uses the X
server that is already there; this concerns shipping one for Windows.

## Summary

- The last release is build 1 of 21.1.16, of 10 March 2025, 21 months old.
  ("21.1.16 build 1" stands for its four-part version number.)
- It predates every X server security fix published since June 2025, and it
  carries old copies of OpenSSL, expat and libxml2.
- Advice: **do not ship this release** with the program. The choice is open (see
  "Choices").

## Maintenance (6A.1)

Project: <https://github.com/marchaesen/vcxsrv>. The older copies on
SourceForge and at `ArcticaProject/vcxsrv` (last release July 2015) are not
current. The project has warned about look-alike download sites
([issue 73](https://github.com/marchaesen/vcxsrv/issues/73),
[issue 67](https://github.com/marchaesen/vcxsrv/issues/67)).

| Point | Found |
|---|---|
| [Releases](https://github.com/marchaesen/vcxsrv/releases) | 21.1.10 (7 Feb 2024), 21.1.13 (18 May 2024), 21.1.16 (2 Mar 2025), 21.1.16 build 1 (10 Mar 2025) |
| [Commits](https://github.com/marchaesen/vcxsrv/commits/master) after the last release | a few, up to 20 October 2025: build container and typing errors |
| People | almost all commits by one maintainer ([contributors](https://github.com/marchaesen/vcxsrv/graphs/contributors)) |
| Open issues and pull requests | 53 |
| Security policy or published advisories | no advisories in the repository |

## Known vulnerabilities (6A.1)

The [NVD search for "vcxsrv"](https://services.nvd.nist.gov/rest/json/cves/2.0?keywordSearch=vcxsrv)
gives no entries. That says little: flaws are recorded against the parts it is
built from.

### X server

From the [X.Org advisory list](https://www.x.org/Development/Security/), all
published after the last release:

| Date | CVEs | Fixed in xorg-server |
|---|---|---|
| 17 and 18 Jun 2025 | 4 (CVE-2025-49175 to 49178) | 21.1.17, 21.1.18 |
| 28 Oct 2025 | 3 (CVE-2025-62229 to 62231) | 21.1.19 |
| 14 Apr 2026 | 5 (CVE-2026-33999 to 34003) | 21.1.22 |
| 2 Jun 2026 | 9 (CVE-2026-50256 to 50264) | 21.1.23 |
| 8 Jul 2026 | 2 (CVE-2026-55999, 56000) | 21.1.24 |
| 7 Oct 2026 | 12 (CVE-2026-88812 to 93536) | 21.1.25 |
| 10 Nov 2026 | 8 (CVE-2026-109091 to 109904) | 21.1.26 |

These are mostly memory errors that a connected X program can trigger. With X11
forwarding, a program on a server is such a client, so a hostile server could
use them against the computer of the user.

### Bundled libraries

Versions read from the source tree at the tag of the last release and from its
release notes.

| Part | Version | Since then |
|---|---|---|
| OpenSSL | 3.4.1 | more than 50 CVEs for this version, among them High ones (CVE-2025-15467, CVE-2026-45447, CVE-2026-84782), [list](https://openssl-library.org/news/vulnerabilities-3.4/) |
| expat | 2.6.2 | CVE-2024-45490 to 45492 (fixed in 2.6.3, before the release) and many later ones, [changes](https://github.com/libexpat/libexpat/blob/master/expat/Changes) |
| libxml2 | 2.9.1 (headers; the ready-made DLL was added in July 2013) | many; the project's [issue 31](https://github.com/marchaesen/vcxsrv/issues/31) is open |

Users have reported the OpenSSL and expat points
([issue 74](https://github.com/marchaesen/vcxsrv/issues/74), issue 31); both
are open without an answer from the maintainer.

### Not verified

- Which of the CVEs can actually be reached in the Windows build. Some concern
  parts that may not be built or used on Windows.
- That no single fix was taken over by hand. This rests on the dates: the source
  has not changed since March 2025.
- Whether the fixes of February 2025 (xorg-server 21.1.16) are all in; the
  version number suggests it.
- The versions inside the shipped DLLs, and whether the installer is signed.

## Choices

This is for the owner of the project to decide; the plan assumed VcXsrv inside
the full version (6C).

1. **Ship nothing; use an X server the user installed** (advised). The program
   forwards to a display on this computer, whoever provides it. Updates and
   licences stay with that project. Cost: the user installs one more thing.
2. Cygwin/X: maintained, [xorg-server 21.1.25](https://cygwin.com/packages/summary/xorg-server.html)
   (31 October 2026), one release behind. Shipping it was not assessed.
3. Build VcXsrv from updated sources ourselves. That makes this project the
   maintainer of an X server and its libraries. Not advised.
4. Ship the last release as it is, with a warning. Not advised.

Look again when VcXsrv has a new release.

If a server on Windows is used: listen on loopback only, never disable access
control (`-ac`), and give it a cookie file (`-auth`) whose cookie the program
passes on.
