#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Fetch a pinned core before Cargo, then package only binaries containing those exact bytes."""
import argparse
import contextlib
import gzip
import hashlib
import mmap
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
LOCK = ROOT / "packaging/mihomo.lock"
HEADER, *ROWS = [line.split() for line in LOCK.read_text().splitlines()]
TAG, COMMIT, SOURCE_SHA = HEADER
TARGETS = {target: (asset, archive, raw) for target, asset, archive, raw in ROWS}
CACHE = ROOT / "target/mihomo"
SOURCE = CACHE / f"mihomo-{TAG}-source.tar.gz"
MAX_RAW = 160 << 20


def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def check(path, digest):
    if sha(path) != digest:
        raise ValueError(f"SHA-256 mismatch for {path}; refusing to use this file")


@contextlib.contextmanager
def staging(dest):
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as folder:
        tmp = Path(folder) / "stage"
        yield tmp
        os.replace(tmp, dest)


def download(url, path, digest):
    if path.exists() and sha(path) == digest:
        return
    with staging(path) as tmp:
        subprocess.run(["curl", "--fail", "--location", "--silent", "--show-error", "--proto", "=https",
                        "--proto-redir", "=https", "--retry", "3", "--connect-timeout", "30",
                        "--max-time", "300", "--output", str(tmp), url], check=True)
        check(tmp, digest)


def unpack(archive, raw, digest):
    # Never trust archive member names as paths; stream a single file to a new private destination.
    with contextlib.ExitStack() as stack:
        if archive.name.endswith(".zip"):
            z = stack.enter_context(zipfile.ZipFile(archive))
            infos = z.infolist()
            if len(infos) != 1 or infos[0].is_dir() or not re.fullmatch(r"mihomo-[\w.-]+\.exe", infos[0].filename):
                raise ValueError("unexpected members in upstream ZIP")
            src = stack.enter_context(z.open(infos[0]))
        else:
            src = stack.enter_context(gzip.open(archive, "rb"))
        with staging(raw) as tmp:
            count = 0
            with tmp.open("wb") as out:
                for block in iter(lambda: src.read(1 << 20), b""):
                    count += len(block)
                    if count > MAX_RAW:
                        raise ValueError("core exceeds size limit")
                    out.write(block)
            check(tmp, digest)


def fetch(target):
    asset, compressed_sha, raw_sha = TARGETS[target]
    archive = CACHE / "archives" / asset
    download(f"https://github.com/MetaCubeX/mihomo/releases/download/{TAG}/{asset}", archive, compressed_sha)
    raw = CACHE / target / "core"
    if not raw.exists() or sha(raw) != raw_sha:
        unpack(archive, raw, raw_sha)
    print(f"{target}: verified {asset} and extracted {raw_sha}")


def source():
    download(f"https://codeload.github.com/MetaCubeX/mihomo/tar.gz/{COMMIT}", SOURCE, SOURCE_SHA)


def pack(target, binary, output):
    binary = binary.resolve(strict=True)
    raw = CACHE / target / "core"
    _, _, digest = TARGETS[target]
    check(raw, digest)
    check(SOURCE, SOURCE_SHA)
    # Reject a plain build or a mix-up, even for targets that cannot execute on the host.
    with binary.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as binary_map:
        if binary_map.find(raw.read_bytes()) < 0:
            raise ValueError(f"{binary.name} does not embed the pinned core for {target}")
    version = re.search(r'(?m)^version = "([\w.+-]+)"$', (ROOT / "Cargo.toml").read_text()).group(1)
    name = f"tclash-{version}-{target}"
    output.mkdir(parents=True, exist_ok=True)
    win = "windows" in target
    result = output / (name + (".zip" if win else ".tar.gz"))
    with tempfile.TemporaryDirectory() as td, staging(result) as tmp:
        folder = Path(td) / name
        folder.mkdir()
        exe = folder / ("tclash.exe" if win else "tclash")
        shutil.copyfile(binary, exe)
        exe.chmod(0o755)
        for file in ("LICENSE", "README.md", "README.en.md"):
            shutil.copyfile(ROOT / file, folder / file)
        shutil.copytree(ROOT / "docs", folder / "docs")
        for file in ("LICENSE-mihomo", "CORE-NOTICE.md", "mihomo.lock"):
            shutil.copyfile(ROOT / "packaging" / file, folder / file)
        shutil.copyfile(SOURCE, folder / SOURCE.name)
        if win:
            with zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as z:
                for path in sorted(folder.rglob("*")):
                    if path.is_file():
                        z.write(path, path.relative_to(folder.parent).as_posix())
        else:
            with tarfile.open(tmp, "w:gz") as t:
                t.add(folder, arcname=name)
    checksum = f"{sha(result)}  {result.name}\n"
    result.with_name(result.name + ".sha256").write_text(checksum, encoding="ascii")
    print(checksum, end="")


def main():
    p = argparse.ArgumentParser(__doc__)
    commands = p.add_subparsers(dest="action", required=True)
    for name in ("fetch", "pack"):
        c = commands.add_parser(name)
        c.add_argument("target", choices=TARGETS)
        if name == "pack":
            c.add_argument("binary", type=Path)
            c.add_argument("--out", type=Path, default=ROOT / "target/dist")
    commands.add_parser("source")
    args = p.parse_args()
    if args.action == "fetch":
        fetch(args.target)
    elif args.action == "source":
        source()
    else:
        pack(args.target, args.binary, args.out)


if __name__ == "__main__":
    main()
