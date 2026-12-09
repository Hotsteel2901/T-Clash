#!/usr/bin/env python3
"""Measure wall-clock time of the offline client. POSIX/Python standard library only."""
# SPDX-License-Identifier: AGPL-3.0-or-later
import argparse
import hashlib
import json
import math
import os
import platform
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

from demo_pty import COLS, ROWS, demo, environment


def ms(start_ns):
    return (time.perf_counter_ns() - start_ns) / 1_000_000


def measurements(binary):
    with tempfile.TemporaryDirectory(prefix="tclash-bench-") as tmp:
        data = Path(tmp)
        command, env = [binary, "--lang", "en", "--help"], environment(data)
        start = time.perf_counter_ns()
        result = subprocess.run(command, env=env, capture_output=True, check=True, timeout=5)
        help_ms = ms(start)
        if b"--demo" not in result.stdout:
            raise RuntimeError("unexpected --help response")
        with demo(binary, data) as session:
            session.frame(b"DOWNLOAD")
            first_ms = ms(session.started)
            start = time.perf_counter_ns()
            session.frame(b"Timeout", key=b"2")
            switch_ms = ms(start)
    return {"help_exit_ms": help_ms, "first_overview_ms": first_ms, "open_proxies_ms": switch_ms}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", type=Path)
    p.add_argument("--samples", type=int, default=30)
    p.add_argument("--warmup", type=int, default=5)
    args = p.parse_args()
    if args.samples < 1 or args.warmup < 0:
        p.error("samples must be positive and warmup non-negative")
    binary = args.binary.resolve(strict=True)
    for _ in range(args.warmup):
        measurements(binary)
    runs = [measurements(binary) for _ in range(args.samples)]
    summary = {}
    for key in runs[0]:
        values = sorted(row[key] for row in runs)
        summary[key] = {"median": round(statistics.median(values), 3),
                        "p95": round(values[math.ceil(0.95 * len(values)) - 1], 3)}
    cpu = platform.processor()
    if Path("/proc/cpuinfo").is_file():
        cpu = next((ln.partition(":")[2].strip() for ln in Path("/proc/cpuinfo").read_text().splitlines()
                    if ln.startswith("model name")), cpu)
    with tempfile.TemporaryDirectory() as tmp:
        version = subprocess.check_output([binary, "--version"], env=environment(tmp), text=True, timeout=5).strip()
    metadata = {"version": version,
                "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
                "binary_bytes": binary.stat().st_size, "system": platform.platform(),
                "cpu": cpu or "unknown", "python": platform.python_version(),
                "cpu_affinity_count": len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else None,
                "terminal": [COLS, ROWS], "tokio_workers": 2,
                "samples": args.samples, "warmup": args.warmup}
    print(json.dumps({"metadata": metadata, "summary_ms": summary, "samples_ms": runs}, indent=2))


if __name__ == "__main__":
    main()
