#!/usr/bin/env python3
"""Render TClash's actual PTY output to PNG/GIF, from its offline demo only."""
# SPDX-License-Identifier: AGPL-3.0-or-later
import argparse
import tempfile
import unicodedata
from functools import lru_cache
from pathlib import Path

import pyte
from PIL import Image, ImageColor, ImageDraw, ImageFont

from demo_pty import COLS, ROWS, demo

CELL = (9, 18)


def render(screen, fonts):
    width, height = CELL
    image = Image.new("RGB", (COLS * width, ROWS * height))
    draw = ImageDraw.Draw(image)

    @lru_cache(maxsize=128)
    def color(value, default):
        if value == "default":
            value = default
        return ImageColor.getrgb("#" + value)

    # Paint all cells before text so that the second cell of wide glyphs stays visible.
    for y in range(ROWS):
        for x in range(COLS):
            c = screen.buffer[y][x]
            bg = color(c.fg, "e5eff9") if c.reverse else color(c.bg, "0c1420")
            draw.rectangle((x * width, y * height, (x + 1)*width-1, (y + 1)*height-1), fill=bg)

    for y in range(ROWS):
        for x in range(COLS):
            c = screen.buffer[y][x]
            if not c.data.strip():
                continue
            wide = unicodedata.east_asian_width(c.data[0]) in "WF"
            font = fonts[(wide, c.bold)]
            fg = color(c.bg, "0c1420") if c.reverse else color(c.fg, "e5eff9")
            draw.text((x * width, y * height + 14), c.data, anchor="ls", font=font, fill=fg)
    return image


def grab(session, stream, screen, fonts, marker, expected, key=b""):
    stream.feed(session.frame(marker, key))
    if expected not in "\n".join(screen.display):
        raise RuntimeError(f"actual terminal did not show {expected!r}")
    return render(screen, fonts)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", type=Path)
    p.add_argument("--output", type=Path, default=Path("docs/media"))
    p.add_argument("--mono-dir", type=Path, default=Path("/usr/share/fonts/truetype/dejavu"))
    p.add_argument("--cjk-dir", type=Path, default=Path("/usr/share/fonts/opentype/noto"))
    args = p.parse_args()
    binary = args.binary.resolve(strict=True)
    fonts = {}
    for bold in (False, True):
        fonts[False, bold] = ImageFont.truetype(str(args.mono_dir / ("DejaVuSansMono-Bold.ttf" if bold
                                                                     else "DejaVuSansMono.ttf")), 15)
        fonts[True, bold] = ImageFont.truetype(str(args.cjk_dir / ("NotoSansCJK-Bold.ttc" if bold
                                                                   else "NotoSansCJK-Regular.ttc")), 17, index=2)
    args.output.mkdir(parents=True, exist_ok=True)
    for lang in ("zh", "en"):
        with tempfile.TemporaryDirectory() as tmp, demo(binary, Path(tmp), lang) as session:
            screen = pyte.Screen(COLS, ROWS)
            stream = pyte.ByteStream(screen)
            first = grab(session, stream, screen, fonts, b"mihomo", "下载" if lang == "zh" else "DOWNLOAD")
            first.save(args.output / f"overview-{lang}.png", optimize=True)
            if lang == "en":
                frames = [first]
                # Wait for a real demo traffic tick (the first redraw may be a no-op).
                previous = screen.display[10:18]
                for _ in range(10):
                    stream.feed(session.frame(b""))
                    if screen.display[10:18] != previous:
                        break
                else:
                    raise RuntimeError("no change in demo traffic chart")
                frames += [render(screen, fonts),
                           grab(session, stream, screen, fonts, b"Timeout", "Singapore", b"2"),
                           grab(session, stream, screen, fonts, b"Destination", "Connection activity", b"3"),
                           grab(session, stream, screen, fonts, b"offline", "Current rate", b"\r")]
                # Close the detail dialog before the context manager sends q to exit.
                stream.feed(session.frame(b"", key=b"q"))
                frames[0].save(args.output / "demo.gif", save_all=True, append_images=frames[1:],
                               loop=0, duration=[1000, 1400, 2400, 2500, 2800], optimize=True)


if __name__ == "__main__":
    main()
