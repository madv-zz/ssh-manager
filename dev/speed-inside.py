#!/usr/bin/env python3
"""Measure the release program in a virtual screen; run by dev/speed.sh.

Arguments are an emulator command to put in front of the program, if any.
"""
import ctypes as c
import getpass
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

# The size of the screen and the window.
WIDTH, HEIGHT = (int(v) for v in os.environ.get("SPEED_SIZE", "1920x1080").split("x"))
# Where the "user@host" box is, to open a session in another tab.
NEW_HOST = ("100", "84")
PORT = 2222
EMULATOR = sys.argv[1:]
# SPEED_PROGRAM measures another build, to compare two on the same machine.
PROGRAM = os.environ.get("SPEED_PROGRAM") or os.environ["CARGO_TARGET_DIR"] + "/dist/ssh-manager"
# The scrollback setting to measure with; the program's own when unset.
SCROLLBACK = os.environ.get("SPEED_SCROLLBACK", "")
# Enough output to fill it.
LINES = max(20000, int(SCROLLBACK or 0) + 1000)
# Emulated runs are many times slower, so wait longer between steps.
PACE = 6 if EMULATOR else 1
OUT = "target/speed"


class XImage(c.Structure):
    _fields_ = [("width", c.c_int), ("height", c.c_int), ("xoffset", c.c_int),
                ("format", c.c_int), ("data", c.c_void_p), ("byte_order", c.c_int),
                ("bitmap_unit", c.c_int), ("bitmap_bit_order", c.c_int),
                ("bitmap_pad", c.c_int), ("depth", c.c_int),
                ("bytes_per_line", c.c_int)]


x = c.CDLL("libX11.so.6")
xtst = c.CDLL("libXtst.so.6")
x.XOpenDisplay.restype = c.c_void_p
x.XDefaultRootWindow.restype = c.c_ulong
x.XDefaultRootWindow.argtypes = [c.c_void_p]
x.XGetImage.restype = c.POINTER(XImage)
x.XGetImage.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_int, c.c_uint,
                        c.c_uint, c.c_ulong, c.c_int]
x.XFree.argtypes = [c.c_void_p]
x.XFlush.argtypes = [c.c_void_p]
x.XKeysymToKeycode.argtypes = [c.c_void_p, c.c_ulong]
x.XKeysymToKeycode.restype = c.c_ubyte
xtst.XTestFakeKeyEvent.argtypes = [c.c_void_p, c.c_uint, c.c_int, c.c_ulong]
display = root = None


def grab(left, top, width, height):
    image = x.XGetImage(display, root, left, top, width, height, ~0 & (2**64 - 1), 2)
    data = c.string_at(image.contents.data, image.contents.bytes_per_line * height)
    x.XFree(image.contents.data)
    x.XFree(image)
    return data


def key(symbol):
    code = x.XKeysymToKeycode(display, symbol)
    xtst.XTestFakeKeyEvent(display, code, 1, 0)
    xtst.XTestFakeKeyEvent(display, code, 0, 0)
    x.XFlush(display)


def xdo(*arguments):
    subprocess.run(["xdotool", *arguments], check=True)


def pause(seconds):
    time.sleep(seconds * PACE)


def shot(name):
    subprocess.run(f"xwd -root -silent | convert xwd:- {OUT}/{name}.png",
                   shell=True, check=True)


def start(*arguments):
    return subprocess.Popen([*EMULATOR, PROGRAM, *arguments],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def stop(process):
    process.kill()
    process.wait()
    time.sleep(0.3)


def first_paint(arguments):
    """Seconds from starting the program until something is on the screen."""
    begin = time.monotonic()
    process = start(*arguments)
    try:
        # Text has many shades; an empty window has one or two.
        while len(set(memoryview(grab(0, 0, 640, 400)).cast("I"))) < 8:
            if time.monotonic() - begin > 120:
                raise RuntimeError("nothing was drawn")
            time.sleep(0.002)
        return time.monotonic() - begin
    finally:
        stop(process)


def ticks(pid):
    with open(f"/proc/{pid}/stat") as stat:
        fields = stat.read().rsplit(")", 1)[1].split()
    return int(fields[11]) + int(fields[12])


def memory(pid):
    values = {}
    for file in ("status", "smaps_rollup"):
        with open(f"/proc/{pid}/{file}") as lines:
            for line in lines:
                name, _, rest = line.partition(":")
                if name in ("VmRSS", "VmHWM", "Pss", "Threads"):
                    values[name] = int(rest.split()[0])
    return (f"RSS {values['VmRSS'] / 1024:.1f} MB, PSS {values['Pss'] / 1024:.1f} MB, "
            f"peak {values['VmHWM'] / 1024:.1f} MB, {values['Threads']} threads")


def idle(pid, label):
    pause(5)
    before = ticks(pid)
    time.sleep(30)
    print(f"idle, {label}: {ticks(pid) - before} ticks in 30 s "
          f"({os.sysconf('SC_CLK_TCK')} per second)")


def type_line(text):
    xdo("type", "--delay", str(20 * PACE), text)
    xdo("key", "Return")
    pause(1)


# Runs on the server: text scrolls above the last line, and every key shows
# on that line, so that the echo can be seen while the rest moves.
SCROLL = """
import os, select, termios, tty
rows, columns = os.get_terminal_size().lines, os.get_terminal_size().columns
old = termios.tcgetattr(0)
tty.setraw(0)
os.write(1, f"\\033[2J\\033[1;{rows - 2}r\\033[?25l".encode())
typed, moving, number = 0, False, 0
try:
    while True:
        if select.select([0], [], [], 0.01 if moving else None)[0]:
            key = os.read(0, 1)
            if key == b"q":
                break
            if key == b"s":
                moving = True
                continue
            typed = typed % 40 + 1
            os.write(1, f"\\033[{rows};1H\\033[2K{'x' * typed}".encode())
        if moving:
            number += 1
            line = f"{number} " + "abcdefghij " * (columns // 11 - 1)
            os.write(1, f"\\033[{rows - 2};1H\\n{line}".encode())
finally:
    os.write(1, b"\\033[r\\033[?25h\\033[2J")
    termios.tcsetattr(0, termios.TCSADRAIN, old)
"""


def latency(label, count=200, clear=True):
    """Key press until the echoed character is on the screen, through ssh."""
    if clear:
        xdo("key", "ctrl+u")
        pause(1)
    before = grab(0, 0, WIDTH, HEIGHT)
    key(ord("x"))
    pause(1)
    after = grab(0, 0, WIDTH, HEIGHT)
    stride = len(before) // HEIGHT
    rows = [y for y in range(HEIGHT)
            if before[y * stride:(y + 1) * stride] != after[y * stride:(y + 1) * stride]]
    if not rows:
        shot("latency-failed")
        raise RuntimeError("a key press changed nothing")
    top, height = rows[0], rows[-1] - rows[0] + 1
    if not clear:
        # Start the output, and check that only the rest of the window moves.
        key(ord("s"))
        pause(1)
        still = grab(0, top, WIDTH, height)
        whole = grab(0, 0, WIDTH, HEIGHT)
        pause(0.5)
        if grab(0, top, WIDTH, height) != still or grab(0, 0, WIDTH, HEIGHT) == whole:
            shot("latency-failed")
            raise RuntimeError("the output does not scroll above the typed line")
    times = []
    used = ticks(APP)
    for number in range(count):
        if clear and number % 40 == 0:
            xdo("key", "ctrl+u")
            pause(0.5)
        old = grab(0, top, WIDTH, height)
        begin = time.monotonic()
        key(ord("x"))
        while grab(0, top, WIDTH, height) == old:
            if time.monotonic() - begin > 10:
                raise RuntimeError("no glyph")
        times.append((time.monotonic() - begin) * 1000)
        # Not in step with anything periodic in the program.
        time.sleep(0.03 * PACE + (number % 7) * 0.003)
    # Includes the few ctrl+u presses in between.
    used = (ticks(APP) - used) * 1000 / os.sysconf("SC_CLK_TCK") / count
    if clear:
        xdo("key", "ctrl+u")
    times.sort()
    print(f"key to glyph, {label}: median {statistics.median(times):.1f} ms, "
          f"95% {times[int(count * 0.95) - 1]:.1f} ms, max {times[-1]:.1f} ms "
          f"(n={count}, {used:.1f} ms of processor time per key)")


def main():
    global display, root, APP
    os.makedirs(OUT, exist_ok=True)
    temp = tempfile.mkdtemp()
    for name in ("host", "user"):
        subprocess.run(["ssh-keygen", "-q", "-N", "", "-t", "ed25519",
                        "-f", f"{temp}/{name}"], check=True)
    with open(f"{temp}/sshd_config", "w") as config:
        config.write(f"Port {PORT}\nPort 22\nListenAddress 127.0.0.1\nHostKey {temp}/host\n"
                     f"AuthorizedKeysFile {temp}/user.pub\nPidFile {temp}/pid\n"
                     "StrictModes no\nUsePAM no\n")
    user = getpass.getuser()
    ssh = os.path.expanduser("~/.ssh")
    os.makedirs(ssh, exist_ok=True)
    # A typed user@host uses port 22 and the default key.
    shutil.copy(f"{temp}/user", f"{ssh}/id_ed25519")
    with open(f"{temp}/host.pub") as public, open(f"{ssh}/known_hosts", "w") as known:
        line = public.read()
        known.write(f"127.0.0.1 {line}[127.0.0.1]:{PORT} {line}")

    servers = [subprocess.Popen(["/usr/sbin/sshd", "-D", "-f", f"{temp}/sshd_config"]),
               subprocess.Popen(["Xvfb", ":9", "-screen", "0", f"{WIDTH}x{HEIGHT}x24"],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)]
    app = None
    # Where the program looks for its appearance settings.
    data = os.path.join(os.path.dirname(PROGRAM), "data")
    if SCROLLBACK:
        os.makedirs(data, exist_ok=True)
        with open(f"{data}/appearance.toml", "w") as settings:
            settings.write(f'scrollback = "{SCROLLBACK}"\n')
    try:
        os.environ["DISPLAY"] = ":9"
        time.sleep(1)
        display = x.XOpenDisplay(None)
        root = x.XDefaultRootWindow(display)

        print(f"window {WIDTH}x{HEIGHT}, {len(os.sched_getaffinity(0))} processors, "
              f"load of the whole machine {os.getloadavg()[0]:.1f}, emulator: "
              f"{' '.join(EMULATOR) or 'none'}")
        print(f"program: {os.path.getsize(PROGRAM)} bytes")
        arguments = ["connect", f"{user}@127.0.0.1", "-p", str(PORT), "-i", f"{temp}/user"]
        for label, args in (("empty window", []), ("connect", arguments)):
            times = [first_paint(args) for _ in range(10)]
            print(f"start to first picture, {label}: median {statistics.median(times):.3f} s, "
                  f"max {max(times):.3f} s (n=10, warm file cache)")

        app = start(*arguments)
        APP = app.pid
        pause(4)
        window = subprocess.check_output(
            ["xdotool", "search", "--name", "ssh-manager"], text=True).split()[0]
        xdo("windowsize", window, str(WIDTH), str(HEIGHT))
        xdo("windowfocus", window)
        pause(2)
        xdo("key", "Escape")  # skip the setup
        pause(1)
        xdo("key", "Escape")  # go on without a vault
        pause(4)
        xdo("windowfocus", window)
        # A short prompt, so that the typed line does not wrap.
        type_line("PS1='$ '; clear; stty size")
        shot("1-session")

        print(f"memory, 1 session: {memory(app.pid)}")
        idle(app.pid, "1 session")
        latency("1 session")

        for _ in range(4):
            xdo("mousemove", *NEW_HOST, "click", "1")
            pause(1)
            type_line(f"{user}@127.0.0.1")
            pause(4)
            type_line("PS1='$ '; clear; stty size")
        shot("2-five-sessions")
        with open("/proc/net/tcp") as table:
            # Established connections (state 01) that end at the test server.
            ends = {f"0100007F:{port:04X}" for port in (22, PORT)}
            sessions = sum(1 for line in table
                           if line.split()[1] in ends and line.split()[3] == "01")
        if sessions != 5:
            raise RuntimeError(f"{sessions} sessions instead of 5, see 2-five-sessions.png")
        print(f"memory, 5 sessions: {memory(app.pid)}")
        idle(app.pid, "5 sessions")
        latency("5 sessions")

        for _ in range(5):
            xdo("key", "ctrl+Tab")
            pause(1)
            type_line(f"seq -f '%g abcdefghij abcdefghij abcdefghij abcdefghij' 1 {LINES}")
            pause(3 + LINES // 10000)
        shot("3-scrollback")
        print(f"memory, 5 sessions with {LINES} lines each, scrollback {SCROLLBACK or 'default'}: {memory(app.pid)}")
        latency("5 sessions, full screen of text")
        with open(f"{temp}/scroll.py", "w") as script:
            script.write(SCROLL)
        type_line(f"clear; python3 -I {temp}/scroll.py")
        pause(2)
        latency("5 sessions, output scrolling", clear=False)
        shot("4-scrolling")
        key(ord("q"))
        print(f"load of the whole machine at the end {os.getloadavg()[0]:.1f}")
    finally:
        for process in [app, *servers]:
            if process:
                process.kill()
        if SCROLLBACK:
            shutil.rmtree(data, ignore_errors=True)
        shutil.rmtree(temp, ignore_errors=True)


main()
