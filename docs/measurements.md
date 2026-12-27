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

## The program with one SSH session

| Target | Measured | Limit |
|---|---|---|
| Program (basic) | 12 MB | 20 MB |
| Idle processor time | 0 ticks in 10 s | 0% |
| Memory, 1 session | 26 MB | 100 MB with 5 sessions |
| Redraw of a full 1920x1080 screen | 8.5 ms median, 11 ms 95% | key to glyph 20 ms |

## Old processor

The release build, including the FIPS module, starts and runs a session under
`qemu-x86_64 -cpu core2duo` (no AVX). This shows it uses no newer instructions.
It says nothing about speed.

## Open

- Speed on a real old processor. A full redraw could exceed 20 ms there.
- Key press to glyph has not been measured end to end.
- Start time up to the password question (there is no vault yet).
