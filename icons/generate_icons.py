#!/usr/bin/env python3
"""Generate crisp, minimalist 24x24 (and 128x128) clapperboard icons for UziWatch.

Matches the shared UziDrive / UziGamepad / UziMouse tray aesthetic:
clean bright silhouette + dark interior cutouts + bottom-right status dot.
"""

from __future__ import annotations

import math
from pathlib import Path
import cairo

ICONS_DIR = Path(__file__).resolve().parent

BODY = (0.88, 0.91, 0.96, 0.96)
STROKE = (0.10, 0.11, 0.14, 0.85)
CUT = (0.13, 0.15, 0.19, 0.95)


def rounded_rect(ctx: cairo.Context, x: float, y: float, w: float, h: float, r: float) -> None:
    ctx.new_sub_path()
    ctx.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    ctx.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    ctx.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    ctx.arc(x + r, y + r, r, math.pi, 3 * math.pi / 2)
    ctx.close_path()


def draw_icon(
    out_path: Path,
    size: int = 24,
    badge_rgba: tuple[float, float, float, float] | None = None,
    symbolic: bool = False,
) -> None:
    surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    ctx = cairo.Context(surf)
    ctx.set_antialias(cairo.ANTIALIAS_BEST)
    ctx.set_line_cap(cairo.LINE_CAP_ROUND)
    ctx.set_line_join(cairo.LINE_JOIN_ROUND)

    # Normalized 24x24 coordinate space
    ctx.scale(size / 24.0, size / 24.0)

    if symbolic:
        rounded_rect(ctx, 2.5, 4.0, 19.0, 16.0, 3.0)
        ctx.set_source_rgba(0.92, 0.94, 0.98, 0.95)
        ctx.set_line_width(1.7)
        ctx.stroke()

        ctx.move_to(3.0, 8.6)
        ctx.line_to(21.0, 8.6)
        ctx.set_line_width(1.4)
        ctx.stroke()

        for x in (7.8, 13.6):
            ctx.move_to(x, 4.4)
            ctx.line_to(x - 1.8, 8.5)
            ctx.stroke()

        ctx.move_to(9.8, 11.2)
        ctx.line_to(15.4, 14.2)
        ctx.line_to(9.8, 17.2)
        ctx.close_path()
        ctx.fill()

        surf.write_to_png(str(out_path))
        print(f"Generated {out_path.name}")
        return

    # 1. Clean bright clapperboard silhouette
    rounded_rect(ctx, 2.5, 4.0, 19.0, 16.0, 3.0)
    ctx.set_source_rgba(*BODY)
    ctx.fill_preserve()
    ctx.set_line_width(1.1)
    ctx.set_source_rgba(*STROKE)
    ctx.stroke()

    # 2. Top horizontal slate divider
    ctx.set_source_rgba(*CUT)
    ctx.set_line_width(1.4)
    ctx.move_to(2.8, 8.6)
    ctx.line_to(21.2, 8.6)
    ctx.stroke()

    # 3. Two minimal diagonal clapper stripes
    ctx.set_line_width(1.5)
    for x in (7.8, 13.6):
        ctx.move_to(x, 4.3)
        ctx.line_to(x - 1.8, 8.5)
        ctx.stroke()

    # 4. Crisp Play triangle cutout in the body
    ctx.move_to(9.8, 11.2)
    ctx.line_to(15.4, 14.2)
    ctx.line_to(9.8, 17.2)
    ctx.close_path()
    ctx.fill()

    # 5. Optional bottom-right status dot (exact match to UziDrive / UziGamepad)
    if badge_rgba is not None:
        ctx.arc(19.0, 19.0, 3.5, 0, 2 * math.pi)
        ctx.set_source_rgba(0.10, 0.10, 0.12, 0.95)
        ctx.fill()

        ctx.arc(19.0, 19.0, 2.6, 0, 2 * math.pi)
        ctx.set_source_rgba(*badge_rgba)
        ctx.fill()

        ctx.set_line_width(0.5)
        ctx.set_source_rgba(0.05, 0.05, 0.05, 0.65)
        ctx.stroke()

    surf.write_to_png(str(out_path))
    print(f"Generated {out_path.name}")


def make_icons() -> None:
    ICONS_DIR.mkdir(parents=True, exist_ok=True)
    for old in ICONS_DIR.glob("uziplex*.png"):
        old.unlink(missing_ok=True)

    draw_icon(ICONS_DIR / "uziwatch.png", size=24)
    draw_icon(ICONS_DIR / "uziwatch-active.png", size=24, badge_rgba=(0.20, 0.85, 0.35, 1.0))
    draw_icon(ICONS_DIR / "uziwatch-downloading.png", size=24, badge_rgba=(0.22, 0.62, 1.00, 1.0))
    draw_icon(ICONS_DIR / "uziwatch-error.png", size=24, badge_rgba=(0.92, 0.25, 0.22, 1.0))
    draw_icon(ICONS_DIR / "uziwatch-symbolic.png", size=24, symbolic=True)
    draw_icon(ICONS_DIR / "uziwatch-128.png", size=128)


if __name__ == "__main__":
    make_icons()
