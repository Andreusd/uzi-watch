#!/usr/bin/env python3
"""Generate original, crisp minimalist system tray and notification icons for UziWatch.

Matches the shared UziDrive / UziGamepad / UziMonitor / UziMouse aesthetic:
clean bright widescreen cinema display silhouette + dark screen + bold amber Play mark
+ signature bottom-right status dot.
"""

from __future__ import annotations

import math
from pathlib import Path
import cairo

ICONS_DIR = Path(__file__).resolve().parent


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

    # Work in normalized 24x24 coordinate space
    scale = size / 24.0
    ctx.scale(scale, scale)

    if symbolic:
        # Clean monochrome screen outline + stand + play triangle
        rounded_rect(ctx, 2.2, 3.8, 19.6, 13.8, 2.8)
        ctx.set_line_width(1.8)
        ctx.set_source_rgba(0.92, 0.94, 0.98, 0.95)
        ctx.stroke()

        # Stand
        ctx.move_to(8.0, 20.2)
        ctx.line_to(16.0, 20.2)
        ctx.set_line_width(1.9)
        ctx.stroke()

        # Play triangle
        ctx.move_to(9.8, 7.6)
        ctx.line_to(15.8, 10.7)
        ctx.line_to(9.8, 13.8)
        ctx.close_path()
        ctx.fill()

        surf.write_to_png(str(out_path))
        print(f"Generated {out_path.name}")
        return

    # 1. Outer sleek widescreen TV / display chassis (matching UziGamepad / UziDrive bright frame)
    rounded_rect(ctx, 1.5, 3.0, 21.0, 14.8, 3.2)
    ctx.set_source_rgba(0.88, 0.91, 0.96, 0.96)
    ctx.fill_preserve()
    ctx.set_line_width(0.9)
    ctx.set_source_rgba(0.08, 0.10, 0.14, 0.85)
    ctx.stroke()

    # 2. Dark cinema screen inset
    rounded_rect(ctx, 3.2, 4.7, 17.6, 11.4, 1.8)
    grad = cairo.LinearGradient(3.2, 4.7, 20.8, 16.1)
    grad.add_color_stop_rgba(0.0, 0.09, 0.12, 0.18, 1.0)
    grad.add_color_stop_rgba(1.0, 0.05, 0.07, 0.11, 1.0)
    ctx.set_source(grad)
    ctx.fill()

    # 3. Minimalist TV stand neck + base
    ctx.set_source_rgba(0.84, 0.88, 0.94, 0.95)
    ctx.set_line_width(2.0)
    ctx.move_to(12.0, 17.8)
    ctx.line_to(12.0, 20.1)
    ctx.stroke()

    ctx.set_line_width(2.1)
    ctx.move_to(7.8, 20.4)
    ctx.line_to(16.2, 20.4)
    ctx.stroke()

    # 4. Bold original Play triangle in warm cinema amber (#f59e0b)
    ctx.move_to(9.5, 7.2)
    ctx.line_to(16.0, 10.4)
    ctx.line_to(9.5, 13.6)
    ctx.close_path()
    play_grad = cairo.LinearGradient(9.5, 7.2, 16.0, 13.6)
    play_grad.add_color_stop_rgba(0.0, 0.99, 0.75, 0.15, 1.0)
    play_grad.add_color_stop_rgba(1.0, 0.94, 0.55, 0.04, 1.0)
    ctx.set_source(play_grad)
    ctx.fill()

    # 5. Optional bottom-right status badge dot (exact match to UziDrive / UziGamepad)
    if badge_rgba is not None:
        ctx.arc(19.0, 19.0, 3.6, 0, 2 * math.pi)
        ctx.set_source_rgba(0.09, 0.10, 0.12, 0.96)
        ctx.fill()

        ctx.arc(19.0, 19.0, 2.7, 0, 2 * math.pi)
        ctx.set_source_rgba(*badge_rgba)
        ctx.fill()

        ctx.set_line_width(0.5)
        ctx.set_source_rgba(0.05, 0.05, 0.05, 0.65)
        ctx.stroke()

    surf.write_to_png(str(out_path))
    print(f"Generated {out_path.name}")


def make_icons() -> None:
    ICONS_DIR.mkdir(parents=True, exist_ok=True)

    # Clean up legacy UziPlex icons if any remain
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
