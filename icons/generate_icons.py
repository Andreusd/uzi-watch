#!/usr/bin/env python3
"""Generate crisp 24x24 system tray icons for UziWatch."""

import math
import os
from pathlib import Path
import cairo

ICONS_DIR = Path(__file__).resolve().parent


def find_plex_source_icon() -> Path | None:
    candidates = [
        Path(os.path.expanduser("~/.config/uziwatch/plex-icon.png")),
        Path(os.path.expanduser("~/.config/uziplex/plex-icon.png")),
        Path(os.path.expanduser("~/.config/plex-stream-monitor/plex-icon.png")),
        Path(os.path.expanduser("~/.config/plex-auto-downloader/plex-icon.png")),
    ]
    for candidate in candidates:
        if candidate.exists():
            return candidate
    return None


def draw_fallback_chevron(ctx: cairo.Context) -> None:
    """Draw a clean rounded-square + amber Plex chevron if plex-icon.png is absent."""
    # Dark rounded tile
    r = 4.0
    x, y, w, h = 1.5, 1.5, 21.0, 21.0
    ctx.new_sub_path()
    ctx.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    ctx.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    ctx.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    ctx.arc(x + r, y + r, r, math.pi, 3 * math.pi / 2)
    ctx.close_path()
    ctx.set_source_rgba(0.14, 0.14, 0.16, 0.98)
    ctx.fill()

    # Plex amber chevron
    ctx.move_to(8.0, 5.2)
    ctx.line_to(12.2, 5.2)
    ctx.line_to(16.8, 12.0)
    ctx.line_to(12.2, 18.8)
    ctx.line_to(8.0, 18.8)
    ctx.line_to(12.6, 12.0)
    ctx.close_path()
    ctx.set_source_rgba(0.90, 0.63, 0.05, 1.0)
    ctx.fill()


def make_icons() -> None:
    ICONS_DIR.mkdir(parents=True, exist_ok=True)

    # Clean up legacy UziPlex icon files
    for old in ICONS_DIR.glob("uziplex*.png"):
        old.unlink(missing_ok=True)

    plex_icon = find_plex_source_icon()
    src = cairo.ImageSurface.create_from_png(str(plex_icon)) if plex_icon else None

    def make_icon(out_path: Path, badge_color=None):
        surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, 24, 24)
        ctx = cairo.Context(surf)
        ctx.set_antialias(cairo.ANTIALIAS_BEST)

        if src is not None:
            sw, sh = src.get_width(), src.get_height()
            target_size = 22.0
            scale = target_size / max(sw, sh)
            offset_x = (24.0 - sw * scale) / 2.0
            offset_y = (24.0 - sh * scale) / 2.0

            ctx.save()
            ctx.translate(offset_x, offset_y)
            ctx.scale(scale, scale)
            ctx.set_source_surface(src, 0, 0)
            ctx.get_source().set_filter(cairo.FILTER_BEST)
            ctx.paint()
            ctx.restore()
        else:
            draw_fallback_chevron(ctx)

        if badge_color:
            ctx.arc(19.0, 19.0, 3.2, 0, 2 * math.pi)
            ctx.set_source_rgba(0.12, 0.12, 0.12, 0.95)
            ctx.fill()
            ctx.arc(19.0, 19.0, 2.5, 0, 2 * math.pi)
            ctx.set_source_rgba(*badge_color)
            ctx.fill()
            ctx.set_line_width(0.6)
            ctx.set_source_rgba(0.1, 0.1, 0.1, 0.7)
            ctx.stroke()

        surf.write_to_png(str(out_path))
        print(f"Generated {out_path.name}")

    make_icon(ICONS_DIR / "uziwatch.png")
    make_icon(ICONS_DIR / "uziwatch-active.png", badge_color=(0.2, 0.85, 0.3, 1.0))
    make_icon(ICONS_DIR / "uziwatch-downloading.png", badge_color=(0.2, 0.6, 1.0, 1.0))
    make_icon(ICONS_DIR / "uziwatch-error.png", badge_color=(0.9, 0.25, 0.2, 1.0))

    # Symbolic chevron icon
    if plex_icon is not None:
        try:
            from PIL import Image

            src_img = Image.open(str(plex_icon)).convert("RGBA")
            w, h = src_img.size
            sym_img = Image.new("RGBA", (w, h), (0, 0, 0, 0))
            for y in range(h):
                for x in range(w):
                    r, _g, _b, a = src_img.getpixel((x, y))
                    if a > 0 and r > 80:
                        t = min(1.0, max(0.0, (r - 40) / 180.0))
                        sym_img.putpixel((x, y), (229, 160, 13, int(255 * t)))
            sym_small = sym_img.resize((24, 24), Image.Resampling.LANCZOS)
            sym_small.save(str(ICONS_DIR / "uziwatch-symbolic.png"))
            print("Generated uziwatch-symbolic.png")
        except Exception as exc:
            print(f"Skipping PIL symbolic icon ({exc})")


if __name__ == "__main__":
    make_icons()
