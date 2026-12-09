"""Isolated TClash demo in a real POSIX pseudo-terminal (no mihomo)."""
# SPDX-License-Identifier: AGPL-3.0-or-later
import fcntl
import os
import pty
import select
import struct
import subprocess
import termios
import time
from contextlib import contextmanager

COLS, ROWS = 116, 28
# Ratatui HIDEs the cursor at the end of a non-editing frame.
END = b"\x1b[?25l"


def environment(home):
    # Don't inherit TCLASH_*, desktop session, controller secrets, or proxy vars.
    return {"HOME": str(home), "XDG_CONFIG_HOME": str(home),
            "TERM": "xterm-256color", "LANG": "C.UTF-8", "TOKIO_WORKER_THREADS": "2"}


def controlling_terminal():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


class Demo:
    def __init__(self, fd, proc, started):
        self.fd, self.proc, self.started = fd, proc, started
        self.pending = b""

    def frame(self, marker, key=b"", timeout=5):
        """Read through a whole frame that contains marker; preserve all prior diffs."""
        if key:
            os.write(self.fd, key)
        data = self.pending
        self.pending = b""
        limit = time.monotonic() + timeout
        while True:
            pos = data.find(marker)
            end = data.find(END, pos + len(marker)) if pos >= 0 else -1
            if end >= 0:
                split = end + len(END)
                self.pending = data[split:]
                return data[:split]
            remaining = limit - time.monotonic()
            if remaining <= 0 or not select.select([self.fd], [], [], remaining)[0]:
                raise RuntimeError(f"timed out waiting for TUI frame {marker!r}")
            try:
                packet = os.read(self.fd, 65536)
            except OSError as exc:
                raise RuntimeError(f"TUI stopped before drawing {marker!r}") from exc
            if not packet:
                raise RuntimeError(f"TUI exited before drawing {marker!r}")
            data += packet


@contextmanager
def demo(binary, home, lang="en"):
    master, slave = pty.openpty()
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        args = [binary, "--data-dir", home, "--demo", "--no-mouse", "--lang", lang]
        env = environment(home)
        started = time.perf_counter_ns()
        proc = subprocess.Popen(args, stdin=slave, stdout=slave, stderr=slave, env=env,
                                preexec_fn=controlling_terminal)
        os.close(slave)
        slave = None
        try:
            yield Demo(master, proc, started)
            os.write(master, b"q")
            if proc.wait(timeout=5):
                raise RuntimeError(f"TUI returned {proc.returncode}")
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.wait()
    finally:
        if slave is not None:
            os.close(slave)
        os.close(master)
