#!/usr/bin/env python3
"""Generate crisp, minimalist amber/gold clapperboard icons for UziWatch.

Matches the UziWatch WebApp palette (#f59e0b) and the shared Uzi suite tray aesthetic:
dark cinema body + vibrant amber clapper slate & border + bold amber Play triangle
+ bottom-right status dot.
"""

from __future__ import annotations

import math
from pathlib import Path
import cairo

ICONS_DIR = Path(__file__).resolve().parent

ACCENT_TOP = (0.98, 0.72, 0.14, 1.0)
ACCENT_BOT = (0.92, 0.54, 0.04, 1.0)
PLAY_COLOR = (0.98, 0.72, 0.14, 1.0)
BODY_FILL = (0.11, 0.14, 0.20, 0.98)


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
        rounded_rect(ctx, 2.2, 3.6, 19.6, 16.8, 3.2)
        ctx.set_source_rgba(0.92, 0.94, 0.98, 0.95)
        ctx.set_line_width(1.6)
        ctx.stroke()

        ctx.move_to(2.6, 8.8)
        ctx.line_to(21.4, 8.8)
        ctx.set_line_width(1.3)
        ctx.stroke()

        for x in (7.4, 13.0, 18.6):
            ctx.move_to(x, 3.8)
            ctx.line_to(x - 1.9, 8.7)
            ctx.stroke()

        ctx.move_to(9.5, 11.2)
        ctx.line_to(15.8, 14.5)
        ctx.line_to(9.5, 17.8)
        ctx.close_path()
        ctx.fill()

        surf.write_to_png(str(out_path))
        print(f"Generated {out_path.name}")
        return

    # 1. Clipped clapperboard body + amber top slate band
    ctx.save()
    rounded_rect(ctx, 2.2, 3.6, 19.6, 16.8, 3.2)
    ctx.clip()

    ctx.set_source_rgba(*BODY_FILL)
    ctx.paint()

    grad = cairo.LinearGradient(2.2, 3.6, 21.8, 8.8)
    grad.add_color_stop_rgba(0.0, *ACCENT_TOP)
    grad.add_color_stop_rgba(1.0, *ACCENT_BOT)
    ctx.rectangle(2.0, 3.4, 20.0, 5.4)
    ctx.set_source(grad)
    ctx.fill()

    # Crisp dark diagonal clapper stripes on the amber top band
    ctx.set_source_rgba(0.09, 0.11, 0.15, 0.92)
    ctx.set_line_width(1.6)
    for x in (7.4, 13.0, 18.6):
        ctx.move_to(x, 3.4)
        ctx.line_to(x - 2.0, 8.8)
        ctx.stroke()

    # Thin divider below top slate
    ctx.set_line_width(1.1)
    ctx.move_to(2.0, 8.8)
    ctx.line_to(22.0, 8.8)
    ctx.stroke()

    ctx.restore()

    # 2. Outer amber border
    rounded_rect(ctx, 2.2, 3.6, 19.6, 16.8, 3.2)
    ctx.set_line_width(1.3)
    ctx.set_source_rgba(*ACCENT_TOP)
    ctx.stroke()

    # 3. Bold amber Play triangle
    ctx.move_to(9.5, 11.2)
    ctx.line_to(15.8, 14.5)
    ctx.line_to(9.5, 17.8)
    ctx.close_path()
    ctx.set_source_rgba(*PLAY_COLOR)
    ctx.fill()

    # 4. Optional bottom-right status badge dot
    if badge_rgba is not None:
        ctx.arc(19.0, 19.0, 3.5, 0, 2 * math.pi)
        ctx.set_source_rgba(0.08, 0.09, 0.11, 0.96)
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
