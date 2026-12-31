# Measurements

Development laptop (28 threads), inside a container with a virtual screen.
These are not measurements on old hardware.

## Drawing method (step 0E)

| | OpenGL (software driver) | Processor only |
|---|---|---|
| First frame | 104 ms | 54 ms |
| Memory | 105 MB | 16 MB |
| Program size of the probe | 6.8 MB | 6.1 MB |
| Idle processor time | 0 | 0 |

**Chosen: drawing on the processor.** It needs no graphics card or OpenGL,
which also covers virtual machines and remote desktops. Its library is young
(version 0.0.3) and holds `egui` at 0.34.

## Speed, memory and size of the basic program

Measured with `dev/speed.sh`: the release build in a virtual screen (Xvfb, no
graphics card) against a local sshd, on the development laptop. Other builds
were running at the same time (load 8 to 23), so the times are on the high
side and vary between runs.

| | 1920x1080 | 1100x640 | 1920x1080, 2 processors | Limit |
|---|---|---|---|---|
| Program | 18.4 MB | same | same | 20 MB |
| Start to first picture, median | 0.07 s | 0.05 s | 0.11 s | 1 s |
| Idle processor time, 30 s, 1 and 5 sessions | 0 to 0.02 s | 0.01 to 0.03 s | 0.01 s | 0% |
| Memory (RSS), 1 session | 60 MB | 35 MB | 60 MB | |
| Memory, 5 sessions, little output | 90 MB | 49 MB | 83 MB | 100 MB |
| Memory, 5 sessions, full scrollback | **280 MB** | **143 MB** | **279 MB** | 100 MB |
| Key to glyph, median | 13 to **29** ms | 8 to 12 ms | 16 to **41** ms | 20 ms |
| Key to glyph, 95% | 17 to **66** ms | 10 to 19 ms | 19 to **105** ms | 20 ms |

Memory is in units of 1024 x 1024 bytes. Key to glyph runs from a key press
through ssh and the echo until the character is on the screen.

Missed:

- **Memory with full scrollback.** Each session keeps 10,000 lines at the full
  width (177 columns at 1920x1080), about 40 MB per session. This is the
  likely cause; it grows with the width of the window.
- **Key to glyph on a large window.** The processor time per key press follows
  the size of the window (15 to 37 ms at 1920x1080, 9 to 13 ms at 1100x640),
  so drawing the window on the processor is the likely cause.

## Scrollback setting and drawing by row

`dev/speed.sh` at 1920x1080 (178 columns, 51 rows), 28 processors, load 1 to 9.
Before: one mesh for the whole terminal. After: one mesh per row, so that only
changed rows are drawn again. Two runs before, three after.

| Key to glyph, median | Before | After |
|---|---|---|
| 1 session | 9.7 to 10.4 ms | 6.9 to 7.3 ms |
| 5 sessions | 9.1 to 10.8 ms | 6.6 to 8.3 ms |
| 5 sessions, full screen of text | 9.5 to 11.7 ms | 8.0 to 9.2 ms |

Processor time per key follows the same pattern (1 session: 10.9 to 11.7 ms
before, 7.8 to 8.4 ms after). Output that scrolls changes every row; that was
not measured. The screenshots before and after differ by at most one grey level.

Memory (RSS) of 5 sessions with the scrollback full, by the setting:

| 1000 lines | 5000 lines | 10000 lines (default) | 50000 lines |
|---|---|---|---|
| 83 MB | 166 MB | 270 MB | 1100 MB |

The limit of 100 MB is only met with 1000 lines. With little output, 5 sessions
took 86 to 87 MB before and 73 to 74 MB after.

## Old processor

The release build, including the FIPS module, starts and runs five sessions
under `qemu-x86_64 -cpu core2duo` (no AVX). This shows it uses no newer
instructions. **It says nothing about speed:** every instruction is translated.
For the record, emulated at 1920x1080: start 0.7 s, memory 108 MB (270 MB with
full scrollback), idle 0.04 s in 30 s at most, key to glyph about 0.6 s.

The column "2 processors" above pins the program to two efficiency cores of a
new processor. Each is still much faster than a core of a Core 2 Duo, so an old
computer will be slower than that column.

## Windows 11 in a virtual machine (step 0F.2, 2E.3)

Run by hand in QEMU/KVM, 29-12-2026.

- The SSH probe logs in to an OpenSSH server and runs a command.
- Login with a key that only Pageant 0.85 holds works, and fails without
  Pageant (`crates/app/tests/pageant.rs`).
- With `-cpu Nehalem`, standard VGA (no 3D) and no network, Windows starts and
  the program (a build of 28-12-2026) draws its window. An older processor
  model was not tried: Windows 11 asks for more than it has.

## Typing while output scrolls (step 5C.4)

`dev/speed.sh`, 29-12-2026, 1920x1080, five sessions, about 100 full lines per
second above the typed line, load 4 to 8: key to glyph median 20.1 ms, 95%
29.5 ms (limit 20 ms), 53 ms of processor time per key, which includes drawing
the scrolling output. Without the output, in the same run: 17.0 and 21.8 ms.

## Drawing with several threads

The renderer draws the rows that changed one after another; with its `rayon`
feature it spreads them over threads. `dev/speed.sh`, 29-12-2026, 1920x1080, 28
processors. Key to glyph, median and 95%:

| Threads | 1 (before) | 2 | 4 | 28 |
|---|---|---|---|---|
| Output scrolling | 25.7 / 32.1 ms | 19.9 / 26.9 ms | 12.1 / 16.2 ms | 10.4 / 15.1 ms |
| Full screen of text | 10.4 / 13.5 ms | 10.2 / 13.7 ms | 8.4 / 10.8 ms | 8.6 / 10.6 ms |
| Processor time per key, scrolling | 58 ms | 76 ms | 77 ms | 211 ms |
| Memory, 5 sessions, little output | 76 MB | 80 MB | 93 MB | 97 MB |

The program uses at most 4. The 4 thread column was measured with
`RAYON_NUM_THREADS`. The final build against the one before, three runs each in
turn, output scrolling: 9.4 to 11.6 ms median and 13.5 to 16.6 ms at 95%,
before 17.6 to 18.4 and 25.4 to 28.3 ms. One other run of the final build gave
19.5 and 25.0 ms; the load at that moment was not recorded.

## An old computer, simulated (step 5C.4)

There is no old computer to measure on, so two bounds, `dev/speed.sh`,
29-12-2026, two processors, five sessions; a real old computer should fall
between them. Too kind: two efficiency cores of the development laptop. Too
harsh: `qemu-x86_64 -cpu core2duo` (every instruction emulated). "Old" is the
build before drawing with threads. Key to glyph, median.

| | Typing, old / new | Output scrolling, old / new |
|---|---|---|
| Two cores, 1366x768 | 4.8 / 5.2 ms | 7.2 / 6.9 ms |
| Two cores, 1920x1080 | 13.3 / 8.7 ms | **42.8 / 38.2** ms |
| Emulated, 1366x768 | **140 / 158** ms | **488 / 413** ms |

The limit of 20 ms is met on two cores except for scrolling output on a large
window. Under emulation it is missed everywhere, and threads make typing a
little slower there. Emulated 1920x1080 was not finished.

## The simulated old computer is the measure (step 5C.4)

No old computer is available, and simulating one is the only option, so these
bounds are what the program is judged by. `dev/speed.sh`, 31-12-2026, the
basic build, load 4 to 6, key to glyph median and 95% with five sessions:

| | Two cores, 1366x768 | Two cores, 1920x1080 | Emulated Core 2 Duo, 1366x768 |
|---|---|---|---|
| Start to first picture | 0.07 s | 0.07 s | 0.56 s |
| Typing | 7.2 / 8.4 ms | 12.5 / 14.4 ms | **71 / 76** ms |
| Full screen of text | 7.8 / 9.3 ms | 13.2 / 15.1 ms | **75 / 81** ms |
| Output scrolling | 11.0 / 14.6 ms | **33 / 42** ms | **209 / 227** ms |
| Memory, little output | 59 MB | 93 MB | 103 MB |
| Memory, full scrollback | **188 MB** | **288 MB** | **209 MB** |

Limits: 1 s to start, 20 ms key to glyph, 100 MB. The emulated run used all 28
processors of the laptop, unlike the run of 29-12-2026, so those two cannot be
compared. On two real cores typing meets the limit at both sizes; output
scrolling past on a large window does not, and full scrollback uses more memory
than the limit (the scrollback setting lowers it). A real old processor lies
between the columns.

## Open

- Start time with an empty file cache, and up to the password question of a
  vault.
- A real display: the time the screen itself takes is not included.

## Scrolling output on a large window (issue #361)

At 1920x1080 on two cores a key takes about 33 ms (median) while output
scrolls, above the limit of 20 ms. Holding back the repaint after output by
8 or 20 ms was tried and gave no gain (34 ms, 87 ms of processor time per
key both times), so it was not kept. The time goes into drawing the changed
pixels in the software renderer.

## Compact history (issue #360)

A line of the terminal grid has the full width at 24 bytes a cell. Only the
newest 200 lines of history now stay there; older ones are kept as text with
style runs, and are broken again when the width changes. Five sessions with the
default scrollback full, two cores:

| Screen | before | after |
|---|---|---|
| 1366x768 | 188 MB | 75 MB |
| 1920x1080 | 288 MB | 109 MB |

The limit of 100 MB is met at 1366x768 and missed by 9 MB at 1920x1080. Time
from key to glyph did not change.
