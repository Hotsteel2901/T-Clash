# SPDX-License-Identifier: AGPL-3.0-or-later
"""Linux black-box tests. Never consult a host bus or a real GSettings backend."""
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import time

BIN = Path(sys.argv[1]).resolve()
FIX = Path(__file__).resolve().parent
CORE = FIX / "mihomo"

def until(check, description, timeout=8):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(0.04)
    raise AssertionError("timeout: " + description)

def available_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]

def not_listening(port):
    with socket.socket() as s:
        return s.connect_ex(("127.0.0.1", port)) != 0

def main(work):
    root = work / "profiles"
    config = work / "xdg"
    path = work / "settings.json"
    env = {**os.environ, "HOME": str(work), "XDG_CONFIG_HOME": str(config),
           # An invalid bus and dummy backend ensure a real gsettings, even if
           # accidentally selected, cannot change the desktop.
           "DBUS_SESSION_BUS_ADDRESS": "unix:path=" + str(work / "no-bus"),
           "GSETTINGS_BACKEND": "memory",
           "TCLASH_TEST_SETTINGS": str(path), "TERM": "xterm-256color",
           "PATH": str(FIX) + os.pathsep + os.defpath, "TOKIO_WORKER_THREADS": "1"}
    env.pop("TCLASH_CONTROLLER", None)
    env.pop("TCLASH_SECRET", None)
    port = available_port()
    url = "http://127.0.0.1:" + str(port)
    args = [str(BIN), "--data-dir", str(root), "--lang", "en"]

    def cli(*more, success=True):
        p = subprocess.run([*args, "--json", *map(str, more)], env=env,
                           capture_output=True, timeout=22)
        assert (p.returncode == 0) == success, (p.returncode, p.stdout, p.stderr)
        return json.loads(p.stdout if success else p.stderr)

    # The CLI start command exits; the service stays usable. Duplicate starts
    # cannot disturb it, and ordinary status authenticates without user credentials.
    assert cli("--core", CORE, "--controller", url, "daemon", "start")["data"]["running"]
    try:
        cli("--core", CORE, "--controller", url, "daemon", "start", success=False)
        assert cli("status")["data"]["core_version"] == "fixture-0.3"
    finally:
        assert not cli("daemon", "stop")["data"]["running"]
    until(lambda: not_listening(port), "daemon stop closed its core")

    # Kill the supervisor by its *actual* process handle obtained when spawning,
    # never by a PID read from disk. Its guard must stop the real child; the OS
    # generation lock must immediately invalidate stale session credentials.
    proc = subprocess.Popen([str(BIN), "--__tclash-supervise", root, CORE, url],
                            env=env, stdout=subprocess.PIPE)
    try:
        until(lambda: bool(select.select([proc.stdout], [], [], 0)[0]), "supervisor ready")
        assert proc.stdout.readline() == b"null\n"
        assert cli("daemon", "status")["data"]["running"]
        stale = json.loads((root / "daemon/session.json").read_text())["generation"]
    finally:
        proc.kill()
        proc.wait(timeout=6)
    assert not cli("daemon", "status")["data"]["running"]
    until(lambda: not_listening(port), "dead supervisor's core stopped")
    assert cli("--core", CORE, "--controller", url, "daemon", "start")["data"]["running"]
    try:
        (root / "daemon" / (stale + ".stop")).touch()
        time.sleep(0.25)
        assert cli("status")["data"]["core_version"] == "fixture-0.3"
    finally:
        cli("daemon", "stop")

    base = "org.gnome.system.proxy"
    originals = {base + "/mode": "'auto'", base + "/ignore-hosts": "['prior.lan']"}
    for scheme in ["http", "https", "socks"]:
        originals[base + "." + scheme + "/host"] = "'prior.lan'"
        originals[base + "." + scheme + "/port"] = "1180"
    path.write_text(json.dumps(originals))
    journal = config / "tclash/system-proxy/pending.json"
    # Real foreground TUI, real owner pipe EOF on SIGKILL. Leave its controlling
    # terminal alone so teardown does not accidentally deliver another stop signal.
    def crash_tui(block_restore, inflight=False):
        p, fd = pty.fork()
        if p == 0:
            os.execve(BIN, [*args, "--ascii", "--no-mouse",
                            "--core", str(CORE), "--controller", url], env)
        try:
            fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 35, 105, 0, 0))
            os.set_blocking(fd, False)
            view = bytearray()

            def live():
                try:
                    view.extend(os.read(fd, 65536))
                except BlockingIOError:
                    pass
                return b"fixture-0.3" in view
            until(live, "TUI connected to fake core")
            if inflight:
                path.with_suffix(".delay").touch()
            os.write(fd, b"s")  # Overview: toggle GNOME system proxy
            if inflight:
                until(lambda: path.with_suffix(".inflight").exists(), "setter in flight")
            else:
                until(lambda: json.loads(path.read_text())[base + "/mode"] == "'manual'",
                      "TUI applied fake GNOME settings")
                # A second instance's --data-dir must not restore an actively owned setup.
                assert cli("daemon", "recover")["ok"]
                assert json.loads(path.read_text())[base + "/mode"] == "'manual'"
                settings = json.loads(path.read_text())
                settings[base + ".http/host"] = "'new-user-choice'"
                path.write_text(json.dumps(settings))
                if block_restore:
                    path.with_suffix(".fail").touch()
        finally:
            os.kill(p, signal.SIGKILL)
            os.waitpid(p, 0)
            os.close(fd)
        until(lambda: not_listening(port), "dead foreground launcher's core stopped")
        if block_restore:
            # The watcher will encounter a broken backend. An explicit later
            # recovery must retry, not forget what needs restoring.
            def watcher_attempted_and_released():
                if not path.with_suffix(".attempted").exists():
                    return False
                with (journal.parent / "proxy.lock").open("r+") as lease:
                    try:
                        fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    except BlockingIOError:
                        return False
                    return True
            until(watcher_attempted_and_released, "watchdog retained failed recovery")
            cli("daemon", "recover", success=False)
            assert journal.exists()
            path.with_suffix(".fail").unlink()
            until(lambda: cli("daemon", "recover")["ok"] and not journal.exists(),
                  "explicit journal recovery")
        else:
            until(lambda: not journal.exists(), "watchdog restored settings without relaunch")
        expected = originals if inflight else {**originals, base + ".http/host": "'new-user-choice'"}
        assert json.loads(path.read_text()) == expected

    crash_tui(False)
    path.write_text(json.dumps(originals))
    crash_tui(True)
    path.write_text(json.dumps(originals))
    crash_tui(False, inflight=True)

with tempfile.TemporaryDirectory() as tmp:
    main(Path(tmp))
