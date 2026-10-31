#!/usr/bin/env python3
"""Build the platform icon files from the 1024 px app-icon master.

Writes platform/windows/lycoris.ico: 16-96 px as 32-bit DIBs with an AND
mask, 256 px as PNG, the layout Explorer and LoadImage expect. Downscaling
is Lanczos on premultiplied alpha, so the transparent rounded corners leave
no dark fringe. Requires Python 3.10+ and Pillow. The output is checked in;
rerun only when the art changes:

    python tools/app-icon/make-icons.py
"""

from __future__ import annotations

import io
import pathlib
import struct

from PIL import Image

ROOT = pathlib.Path(__file__).resolve().parents[2]
MASTER = ROOT / "platform" / "icons" / "lycoris-icon-rounded.png"
ICO = ROOT / "platform" / "windows" / "lycoris.ico"
SIZES = (256, 96, 64, 48, 40, 32, 24, 20, 16)


def scaled(master: Image.Image, size: int) -> Image.Image:
    premultiplied = master.convert("RGBa")
    return premultiplied.resize((size, size), Image.Resampling.LANCZOS).convert("RGBA")


def dib(image: Image.Image) -> bytes:
    width, height = image.size
    pixels = image.tobytes("raw", "BGRA")
    stride = width * 4
    colour = b"".join(pixels[row * stride : (row + 1) * stride] for row in reversed(range(height)))
    mask_stride = (width + 31) // 32 * 4
    alpha = image.getchannel("A").tobytes()
    mask = bytearray()
    for row in reversed(range(height)):
        line = bytearray(mask_stride)
        for column in range(width):
            if alpha[row * width + column] == 0:
                line[column // 8] |= 0x80 >> (column % 8)
        mask += line
    header = struct.pack(
        "<IiiHHIIiiII", 40, width, height * 2, 1, 32, 0, len(colour) + len(mask), 0, 0, 0, 0
    )
    return header + colour + bytes(mask)


def png(image: Image.Image) -> bytes:
    out = io.BytesIO()
    image.save(out, format="PNG", optimize=True)
    return out.getvalue()


def main() -> None:
    master = Image.open(MASTER)
    if master.size != (1024, 1024):
        raise SystemExit(f"{MASTER} must be 1024x1024, got {master.size}")
    master = master.convert("RGBA")
    images = [(size, png(scaled(master, size)) if size >= 256 else dib(scaled(master, size))) for size in SIZES]
    offset = 6 + 16 * len(images)
    directory = struct.pack("<HHH", 0, 1, len(images))
    data = b""
    for size, payload in images:
        byte = 0 if size >= 256 else size
        directory += struct.pack("<BBBBHHII", byte, byte, 0, 0, 1, 32, len(payload), offset + len(data))
        data += payload
    ICO.parent.mkdir(parents=True, exist_ok=True)
    ICO.write_bytes(directory + data)
    print(f"{ICO.relative_to(ROOT)}: {len(images)} images, {ICO.stat().st_size} bytes")


if __name__ == "__main__":
    main()
