#!/usr/bin/env python3
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT
"""
Generate an authentic BeOS/Haiku 3D isometric HVIF vector icon for
RenkuMissionControl: a brushed-steel desktop stage in classic RenkuOS blue
holding three fanned Haiku windows with golden-yellow title tabs.

Writes:
  - packaging/RenkuMissionControl.rdef
"""

from __future__ import annotations

import pathlib
import struct

ROOT = pathlib.Path(__file__).resolve().parent.parent

STYLE_SOLID_RGBA = 1
STYLE_GRADIENT = 2
STYLE_SOLID_RGB = 3

GRAD_LINEAR = 0
GRAD_FLAG_TRANSFORM = 1 << 1
GRAD_FLAG_NO_ALPHA = 1 << 2

PATH_FLAG_CLOSED = 1 << 1
PATH_FLAG_NO_CURVES = 1 << 3

SHAPE_TYPE_PATH_SOURCE = 10
SHAPE_FLAG_HINTING = 1 << 2
SHAPE_FLAG_HAS_TRANSFORMERS = 1 << 4

TRANSFORMER_STROKE = 23


def encode_coord(val: float) -> bytes:
    val = max(-128.0, min(192.0, float(val)))
    if int(round(val * 100.0)) == int(val) * 100 and -32.0 <= val <= 95.0:
        return bytes([int(val) + 32])
    raw = int(round((val + 128.0) * 102.0))
    raw = max(0, min(0x7FFF, raw)) | 0x8000
    return bytes([(raw >> 8) & 0xFF, raw & 0xFF])


def encode_float24(val: float) -> bytes:
    if val == 0.0:
        return b"\x00\x00\x00"
    bits = struct.unpack("<I", struct.pack("<f", float(val)))[0]
    sign = (bits & 0x80000000) >> 31
    exp = ((bits & 0x7F800000) >> 23) - 127
    mant = bits & 0x007FFFFF
    if exp >= 32 or exp < -32:
        return b"\x00\x00\x00"
    short = (sign << 23) | ((exp + 32) << 17) | (mant >> 6)
    return bytes([(short >> 16) & 0xFF, (short >> 8) & 0xFF, short & 0xFF])


class HvifBuilder:
    def __init__(self) -> None:
        self.styles: list[bytes] = []
        self.paths: list[bytes] = []
        self.shapes: list[bytes] = []

    def solid(self, r: int, g: int, b: int, a: int = 255) -> int:
        if a == 255:
            data = bytes([STYLE_SOLID_RGB, r, g, b])
        else:
            data = bytes([STYLE_SOLID_RGBA, r, g, b, a])
        self.styles.append(data)
        return len(self.styles) - 1

    def linear_gradient(
        self,
        x0: float,
        y0: float,
        x1: float,
        y1: float,
        stops: list[tuple[float, tuple[int, int, int, int]]],
    ) -> int:
        tx = (x0 + x1) * 0.5
        ty = (y0 + y1) * 0.5
        dx = (x1 - x0) / 128.0
        dy = (y1 - y0) / 128.0
        matrix = [dx, dy, -dy, dx, tx, ty]
        has_alpha = any(c[3] < 255 for _, c in stops)
        flags = GRAD_FLAG_TRANSFORM | (0 if has_alpha else GRAD_FLAG_NO_ALPHA)
        out = bytearray([STYLE_GRADIENT, GRAD_LINEAR, flags, len(stops)])
        for m in matrix:
            out.extend(encode_float24(m))
        for pos, (r, g, b, a) in stops:
            out.append(max(0, min(255, int(round(pos * 255.0)))))
            out.extend([r, g, b])
            if has_alpha:
                out.append(a)
        self.styles.append(bytes(out))
        return len(self.styles) - 1

    def polygon(self, pts: list[tuple[float, float]]) -> int:
        out = bytearray([PATH_FLAG_CLOSED | PATH_FLAG_NO_CURVES, len(pts)])
        for x, y in pts:
            out.extend(encode_coord(x))
            out.extend(encode_coord(y))
        self.paths.append(bytes(out))
        return len(self.paths) - 1

    def fill(self, style_id: int, path_ids: list[int]) -> None:
        out = bytearray([SHAPE_TYPE_PATH_SOURCE, style_id, len(path_ids)])
        out.extend(path_ids)
        out.append(SHAPE_FLAG_HINTING)
        self.shapes.append(bytes(out))

    def stroke(self, style_id: int, path_ids: list[int], width: float = 1.6) -> None:
        out = bytearray([SHAPE_TYPE_PATH_SOURCE, style_id, len(path_ids)])
        out.extend(path_ids)
        out.append(SHAPE_FLAG_HINTING | SHAPE_FLAG_HAS_TRANSFORMERS)
        out.append(1)  # 1 transformer
        w_byte = max(0, min(255, int(round(width)) + 128))
        # line_options: round join + round cap (0x22), miter limit 4
        out.extend([TRANSFORMER_STROKE, w_byte, 0x22, 4])
        self.shapes.append(bytes(out))

    def build(self) -> bytes:
        out = bytearray(b"ncif")
        out.append(len(self.styles))
        for s in self.styles:
            out.extend(s)
        out.append(len(self.paths))
        for p in self.paths:
            out.extend(p)
        out.append(len(self.shapes))
        for sh in self.shapes:
            out.extend(sh)
        return bytes(out)


def build_mission_control_icon() -> bytes:
    b = HvifBuilder()

    # Palette styles
    shadow = b.solid(0, 0, 0, 72)
    outline = b.solid(24, 32, 44)
    deck_bg = b.linear_gradient(
        6.0, 10.0, 58.0, 56.0,
        [(0.0, (70, 128, 184, 255)), (1.0, (38, 78, 122, 255))],
    )
    deck_rim = b.linear_gradient(
        6.0, 48.0, 58.0, 58.0,
        [(0.0, (226, 232, 238, 255)), (1.0, (148, 160, 174, 255))],
    )
    strip_bar = b.linear_gradient(
        6.0, 8.0, 58.0, 18.0,
        [(0.0, (238, 240, 242, 255)), (1.0, (206, 210, 216, 255))],
    )
    gold_tab = b.linear_gradient(
        0.0, 16.0, 0.0, 44.0,
        [(0.0, (255, 224, 82, 255)), (1.0, (238, 182, 0, 255))],
    )
    win_face = b.linear_gradient(
        10.0, 20.0, 54.0, 52.0,
        [(0.0, (252, 253, 255, 255)), (1.0, (222, 228, 236, 255))],
    )
    win_dark = b.solid(30, 36, 44)
    ws_thumb_bg = b.solid(56, 104, 152)

    # Drop shadow
    p_shadow = b.polygon([(7.0, 55.0), (59.0, 55.0), (61.0, 59.0), (5.0, 59.0)])
    b.fill(shadow, [p_shadow])

    # Outer desktop screen frame (6..58, 7..56)
    p_frame = b.polygon([(5.0, 7.0), (59.0, 7.0), (59.0, 56.0), (5.0, 56.0)])
    b.fill(deck_rim, [p_frame])

    # Inner blue desktop viewport
    p_desktop = b.polygon([(7.0, 18.0), (57.0, 18.0), (57.0, 54.0), (7.0, 54.0)])
    b.fill(deck_bg, [p_desktop])

    # Top Mission Control workspace strip
    p_strip = b.polygon([(7.0, 9.0), (57.0, 9.0), (57.0, 18.0), (7.0, 18.0)])
    b.fill(strip_bar, [p_strip])

    # 3 miniature workspace thumbnails in the strip
    ws1 = b.polygon([(12.0, 11.0), (24.0, 11.0), (24.0, 16.5), (12.0, 16.5)])
    ws2 = b.polygon([(26.5, 11.0), (38.5, 11.0), (38.5, 16.5), (26.5, 16.5)])
    ws3 = b.polygon([(41.0, 11.0), (52.0, 11.0), (52.0, 16.5), (41.0, 16.5)])
    b.fill(ws_thumb_bg, [ws1, ws2, ws3])
    b.stroke(gold_tab, [ws1], width=1.4)

    # Window 1 (top-left, dark terminal look with golden tab)
    w1_tab = b.polygon([(10.0, 22.0), (23.0, 22.0), (23.0, 25.0), (10.0, 25.0)])
    w1_body = b.polygon([(10.0, 25.0), (30.0, 25.0), (30.0, 38.0), (10.0, 38.0)])
    b.fill(gold_tab, [w1_tab])
    b.fill(win_dark, [w1_body])
    b.stroke(outline, [w1_tab, w1_body], width=1.2)

    # Window 2 (top-right, light Tracker look with golden tab)
    w2_tab = b.polygon([(34.0, 22.0), (47.0, 22.0), (47.0, 25.0), (34.0, 25.0)])
    w2_body = b.polygon([(34.0, 25.0), (54.0, 25.0), (54.0, 38.0), (34.0, 38.0)])
    b.fill(gold_tab, [w2_tab])
    b.fill(win_face, [w2_body])
    b.stroke(outline, [w2_tab, w2_body], width=1.2)

    # Window 3 (bottom-center, highlighted golden active selection)
    w3_tab = b.polygon([(20.0, 39.5), (34.0, 39.5), (34.0, 42.5), (20.0, 42.5)])
    w3_body = b.polygon([(20.0, 42.5), (45.0, 42.5), (45.0, 52.0), (20.0, 52.0)])
    b.fill(gold_tab, [w3_tab])
    b.fill(win_face, [w3_body])
    b.stroke(gold_tab, [w3_body], width=1.6)
    b.stroke(outline, [w3_tab], width=1.1)

    # Crisp outer outline
    b.stroke(outline, [p_frame], width=1.8)
    return b.build()


def format_rdef_hex(data: bytes) -> str:
    hex_str = data.hex().upper()
    chunks = [hex_str[i : i + 64] for i in range(0, len(hex_str), 64)]
    return "\n".join(f'\t$"{c}"' for c in chunks)


def main() -> None:
    hvif = build_mission_control_icon()
    out_dir = ROOT / "packaging"
    out_dir.mkdir(parents=True, exist_ok=True)
    rdef = f'''resource app_signature "application/x-vnd.RenkuOS-MissionControl";

resource app_flags B_MULTIPLE_LAUNCH | B_BACKGROUND_APP;

resource app_version {{
\tmajor      = 0,
\tmiddle     = 1,
\tminor      = 0,
\tvariety    = B_APPV_FINAL,
\tinternal   = 0,
\tshort_info = "Mission Control",
\tlong_info  = "Mission Control 0.1.0 - Live window overview, workspace switcher, and window snapping for RenkuOS"
}};

resource vector_icon {{
{format_rdef_hex(hvif)}
}};
'''
    (out_dir / "RenkuMissionControl.rdef").write_text(rdef, encoding="utf-8")
    print(f"[OK] Generated packaging/RenkuMissionControl.rdef ({len(hvif)} bytes HVIF)")


if __name__ == "__main__":
    main()
