#!/usr/bin/env python3
"""Generate all wet (Wi-Fi Environment Transfer) brand assets and app icons.

Visual identity belongs to the tde product family:
- Pure obsidian squircle (#000000, rx=230 on 1024x1024)
- Lowercase geometric wordmark "wet" set in URW Gothic Demi (#FFFFFF)
- Distinctive crisp sky-cyan accent mark (#38BDF8) aligned to baseline

Usage: python3 scripts/make-icons.py
"""
from __future__ import annotations

import re
from pathlib import Path

from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
import numpy as np
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
FONT = ROOT / "brand" / "fonts" / "URWGothic-Demi.otf"
BLACK = "#000000"
BLACK_RGB = (0, 0, 0)
WHITE = "#FFFFFF"
WHITE_RGB = (255, 255, 255)
CYAN = "#38BDF8"
CYAN_RGB = (56, 189, 248)
WORD = "wet"


def wordmark_path() -> tuple[str, tuple[float, float, float, float]]:
    """Return SVG path for lowercase 'wet' (y-down, baseline at y=0) and its bbox."""
    font = TTFont(FONT)
    cmap = font.getBestCmap()
    gs = font.getGlyphSet()
    hmtx = font["hmtx"]
    out = DecomposingRecordingPen(gs)
    x = 0.0
    # Slight optical kerning between w-e and e-t for a tight, crafted logotype
    kerns = {("w", "e"): -26.0, ("e", "t"): -14.0}
    prev = None
    for ch in WORD:
        if prev is not None:
            x += kerns.get((prev, ch), 0.0)
        name = cmap[ord(ch)]
        gs[name].draw(TransformPen(out, (1, 0, 0, -1, x, 0)))
        x += hmtx[name][0]
        prev = ch
    cmds = {
        "moveTo": "M",
        "lineTo": "L",
        "qCurveTo": "Q",
        "curveTo": "C",
        "closePath": "Z",
        "endPath": "Z",
    }
    parts: list[str] = []
    px: list[float] = []
    py: list[float] = []
    for op, pts in out.value:
        if op == "qCurveTo" and len(pts) > 2:
            raise ValueError("implied on-curve quadratic points are not supported")
        parts.append(cmds[op] + " ".join(f"{a:g} {b:g}" for a, b in pts))
        for a, b in pts:
            px.append(a)
            py.append(b)
    return "".join(parts), (min(px), min(py), max(px), max(py))


PATH, (BX0, BY0, BX1, BY1) = wordmark_path()
BW, BH = BX1 - BX0, BY1 - BY0

# Subtle cyan accent dot positioned cleanly at the baseline right after 't'
DOT_R = BH * 0.095
DOT_GAP = BH * 0.09
DOT_CX = BX1 + DOT_GAP + DOT_R
DOT_CY = BY1 - DOT_R
TOTAL_W = (DOT_CX + DOT_R) - BX0


def placed_metrics(width_frac: float, size: float = 1024, include_dot: bool = True) -> tuple[float, float, float]:
    w = TOTAL_W if include_dot else BW
    s = size * width_frac / w
    tx = (size - w * s) / 2 - BX0 * s
    # Slight upward optical nudge (-2% of glyph height) to balance 't' ascender vs x-height
    ty = (size - BH * s) / 2 - BY0 * s - BH * s * 0.02
    return s, tx, ty


def icon_svg(rounded: bool = True, frac: float = 0.68, include_dot: bool = True) -> str:
    rx = 230 if rounded else 0
    s, tx, ty = placed_metrics(frac, 1024, include_dot=include_dot)
    dot_el = ""
    if include_dot:
        cx = DOT_CX * s + tx
        cy = DOT_CY * s + ty
        r = DOT_R * s
        dot_el = f'<circle cx="{cx:.2f}" cy="{cy:.2f}" r="{r:.2f}" fill="{CYAN}"/>'
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" role="img" aria-label="wet">'
        f'<rect width="1024" height="1024" rx="{rx}" fill="{BLACK}"/>'
        f'<path d="{PATH}" transform="translate({tx:.2f} {ty:.2f}) scale({s:.5f})" fill="{WHITE}"/>'
        f"{dot_el}"
        "</svg>\n"
    )


def wordmark_svg() -> str:
    pad = BH * 0.04
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{BX0 - pad:.0f} {BY0 - pad:.0f} '
        f'{TOTAL_W + 2 * pad:.0f} {BH + 2 * pad:.0f}" role="img" aria-label="wet">'
        f'<path d="{PATH}" fill="currentColor"/>'
        f'<circle cx="{DOT_CX:.2f}" cy="{DOT_CY:.2f}" r="{DOT_R:.2f}" fill="{CYAN}"/>'
        "</svg>\n"
    )


def _poly_from_path(d: str, s: float, tx: float, ty: float) -> list[list[tuple[float, float]]]:
    toks = re.findall(r"[MLQCZ]|-?\d+(?:\.\d+)?", d)
    polys: list[list[tuple[float, float]]] = []
    cur: list[tuple[float, float]] = []
    i = 0
    pt = (0.0, 0.0)

    def T(p):
        return (p[0] * s + tx, p[1] * s + ty)

    while i < len(toks):
        t = toks[i]
        i += 1
        if t == "M":
            if cur:
                polys.append(cur)
            pt = (float(toks[i]), float(toks[i + 1]))
            i += 2
            cur = [T(pt)]
        elif t == "L":
            pt = (float(toks[i]), float(toks[i + 1]))
            i += 2
            cur.append(T(pt))
        elif t == "Q":
            c = (float(toks[i]), float(toks[i + 1]))
            e = (float(toks[i + 2]), float(toks[i + 3]))
            i += 4
            for k in range(1, 17):
                u = k / 16
                x = (1 - u) ** 2 * pt[0] + 2 * (1 - u) * u * c[0] + u * u * e[0]
                y = (1 - u) ** 2 * pt[1] + 2 * (1 - u) * u * c[1] + u * u * e[1]
                cur.append(T((x, y)))
            pt = e
        elif t == "C":
            c1 = (float(toks[i]), float(toks[i + 1]))
            c2 = (float(toks[i + 2]), float(toks[i + 3]))
            e = (float(toks[i + 4]), float(toks[i + 5]))
            i += 6
            for k in range(1, 21):
                u = k / 20
                a, b, c, dd = (1 - u) ** 3, 3 * (1 - u) ** 2 * u, 3 * (1 - u) * u * u, u ** 3
                cur.append(
                    T(
                        (
                            a * pt[0] + b * c1[0] + c * c2[0] + dd * e[0],
                            a * pt[1] + b * c1[1] + c * c2[1] + dd * e[1],
                        )
                    )
                )
            pt = e
        elif t == "Z":
            if cur:
                polys.append(cur)
            cur = []
        else:
            raise ValueError(f"unexpected token {t}")
    if cur:
        polys.append(cur)
    return polys


def render_icon(
    size: int,
    shape: str = "rounded",
    frac: float = 0.68,
    bg: bool = True,
    include_dot: bool = True,
    fg_rgb: tuple[int, int, int] = WHITE_RGB,
    bg_rgb: tuple[int, int, int] = BLACK_RGB,
) -> Image.Image:
    ss = 4
    S = size * ss
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    if bg:
        m = Image.new("L", (S, S), 0)
        dr = ImageDraw.Draw(m)
        if shape == "rounded":
            dr.rounded_rectangle([0, 0, S - 1, S - 1], radius=int(S * 0.225), fill=255)
        elif shape == "circle":
            dr.ellipse([0, 0, S - 1, S - 1], fill=255)
        else:
            dr.rectangle([0, 0, S, S], fill=255)
        base = Image.new("RGBA", (S, S), bg_rgb + (255,))
        img.paste(base, (0, 0), m)

    s, tx, ty = placed_metrics(frac, S, include_dot=include_dot)
    mask = Image.new("L", (S, S), 0)
    for poly in _poly_from_path(PATH, s, tx, ty):
        layer = Image.new("L", (S, S), 0)
        ImageDraw.Draw(layer).polygon(poly, fill=255)
        mask = Image.fromarray(np.bitwise_xor(np.array(mask), np.array(layer)))
    fg_layer = Image.new("RGBA", (S, S), fg_rgb + (0,))
    fg_layer.putalpha(mask)
    img = Image.alpha_composite(img, fg_layer)

    if include_dot:
        dot_layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
        dr = ImageDraw.Draw(dot_layer)
        cx = DOT_CX * s + tx
        cy = DOT_CY * s + ty
        r = DOT_R * s
        dr.ellipse([cx - r, cy - r, cx + r, cy + r], fill=CYAN_RGB + (255,))
        img = Image.alpha_composite(img, dot_layer)

    return img.resize((size, size), Image.LANCZOS)


def android_vector(frac: float = 0.88, view: float = 24) -> str:
    s, tx, ty = placed_metrics(frac, view, include_dot=False)
    return (
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    android:width="24dp"\n'
        '    android:height="24dp"\n'
        f'    android:viewportWidth="{view:g}"\n'
        f'    android:viewportHeight="{view:g}">\n'
        f'    <group android:translateX="{tx:.3f}" android:translateY="{ty:.3f}" '
        f'android:scaleX="{s:.6f}" android:scaleY="{s:.6f}">\n'
        f'        <path android:fillColor="#FFFFFFFF" android:fillType="evenOdd" android:pathData="{PATH}"/>\n'
        "    </group>\n"
        "</vector>\n"
    )


def android_adaptive_foreground_vector(monochrome: bool = False) -> str:
    # 108dp adaptive canvas; safe circle is 66dp (61% centered).
    # Fit wordmark cleanly at 46% width inside the 108dp canvas.
    view = 108.0
    s, tx, ty = placed_metrics(0.46, view, include_dot=True)
    dot_cx = DOT_CX * s + tx
    dot_cy = DOT_CY * s + ty
    dot_r = DOT_R * s
    dot_color = "#FFFFFFFF" if monochrome else "#FF38BDF8"
    # Render circle as an SVG/Android vector path so it works on all API 26+ vector parsers
    dot_path = (
        f"M {dot_cx - dot_r:.3f},{dot_cy:.3f} "
        f"a {dot_r:.3f},{dot_r:.3f} 0 1,0 {2 * dot_r:.3f},0 "
        f"a {dot_r:.3f},{dot_r:.3f} 0 1,0 {-2 * dot_r:.3f},0 Z"
    )
    return (
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    android:width="108dp"\n'
        '    android:height="108dp"\n'
        '    android:viewportWidth="108"\n'
        '    android:viewportHeight="108">\n'
        f'    <group android:translateX="{tx:.3f}" android:translateY="{ty:.3f}" '
        f'android:scaleX="{s:.6f}" android:scaleY="{s:.6f}">\n'
        f'        <path android:fillColor="#FFFFFFFF" android:fillType="evenOdd" android:pathData="{PATH}"/>\n'
        "    </group>\n"
        f'    <path android:fillColor="{dot_color}" android:pathData="{dot_path}"/>\n'
        "</vector>\n"
    )


def android_adaptive_background_vector() -> str:
    return (
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    android:width="108dp"\n'
        '    android:height="108dp"\n'
        '    android:viewportWidth="108"\n'
        '    android:viewportHeight="108">\n'
        '    <path android:fillColor="#FF000000" android:pathData="M0,0h108v108h-108z"/>\n'
        "</vector>\n"
    )


def android_adaptive_xml() -> str:
    return (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">\n'
        '    <background android:drawable="@drawable/ic_launcher_background"/>\n'
        '    <foreground android:drawable="@drawable/ic_launcher_foreground"/>\n'
        '    <monochrome android:drawable="@drawable/ic_launcher_monochrome"/>\n'
        "</adaptive-icon>\n"
    )


def main() -> None:
    brand = ROOT / "brand"
    brand.mkdir(exist_ok=True)
    (brand / "wet-wordmark.svg").write_text(wordmark_svg())
    svg = icon_svg()
    (brand / "icon.svg").write_text(svg)
    render_icon(1024).save(brand / "icon-1024.png")

    # Fedora Linux desktop assets
    desk = ROOT / "desktop" / "assets"
    desk.mkdir(parents=True, exist_ok=True)
    (desk / "run.ntsn.wet.svg").write_text(svg)
    for sz in (32, 64, 128, 256, 512):
        canvas = Image.new("RGBA", (sz, sz), (0, 0, 0, 0))
        inner = max(1, round(sz * 0.88))
        off = (sz - inner) // 2
        canvas.paste(render_icon(inner), (off, off))
        canvas.save(desk / f"wet-{sz}.png")
    render_icon(32, shape="rounded", frac=0.74).save(desk / "wet-tray.png")

    # Android resources
    res = ROOT / "android" / "app" / "src" / "main" / "res"
    dens = {"mdpi": 1.0, "hdpi": 1.5, "xhdpi": 2.0, "xxhdpi": 3.0, "xxxhdpi": 4.0}
    for name, k in dens.items():
        d = res / f"mipmap-{name}"
        d.mkdir(parents=True, exist_ok=True)
        render_icon(round(48 * k), "rounded", 0.68).save(d / "ic_launcher.png")
        render_icon(round(48 * k), "circle", 0.62).save(d / "ic_launcher_round.png")
        old_fg = d / "ic_launcher_foreground.png"
        if old_fg.exists():
            old_fg.unlink()

    (res / "values").mkdir(parents=True, exist_ok=True)
    (res / "values" / "colors.xml").write_text(
        '<?xml version="1.0" encoding="utf-8"?>\n'
        "<resources>\n"
        '    <color name="ic_launcher_background">#000000</color>\n'
        "</resources>\n"
    )
    (res / "drawable").mkdir(parents=True, exist_ok=True)
    (res / "drawable" / "ic_stat_wet.xml").write_text(android_vector())
    (res / "drawable" / "ic_launcher_background.xml").write_text(android_adaptive_background_vector())
    (res / "drawable" / "ic_launcher_foreground.xml").write_text(android_adaptive_foreground_vector(False))
    (res / "drawable" / "ic_launcher_monochrome.xml").write_text(android_adaptive_foreground_vector(True))

    anydpi = res / "mipmap-anydpi-v26"
    anydpi.mkdir(parents=True, exist_ok=True)
    (anydpi / "ic_launcher.xml").write_text(android_adaptive_xml())
    (anydpi / "ic_launcher_round.xml").write_text(android_adaptive_xml())
    print("Generated wet brand assets and icons successfully.")


if __name__ == "__main__":
    main()
