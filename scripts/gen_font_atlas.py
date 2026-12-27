#!/usr/bin/env python3
"""Generate an 8-bit anti-aliased multi-size glyph atlas for SP16:LIVE (sp16-render).

Bakes 6 crisp native 1:1 800x480 typography tiers using SIL OFL 1.1 Inter 4.1
(Regular, Medium with tabular open numerals, SemiBold) + DejaVu Sans symbol
fallback into:
  - crates/sp16-render/src/font_atlas_alpha.rle  (PackBits RLE 8-bit alpha bitmap)
  - crates/sp16-render/src/font_atlas_data.rs    (const metrics & UV/glyph tables)

Falls back cleanly to system Liberation Sans / DejaVu Sans when Inter font files
are unavailable in the environment. 100% deterministic output, pure LF line
endings, zero external runtime dependencies.
"""

from __future__ import annotations

import argparse
import os
import pathlib
import struct
import sys
from dataclasses import dataclass
from typing import Sequence

from PIL import Image, ImageDraw, ImageFont

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT_DIR = REPO_ROOT / "crates" / "sp16-render" / "src"
OUT_RLE = OUT_DIR / "font_atlas_alpha.rle"
OUT_RS = OUT_DIR / "font_atlas_data.rs"

SYS_LIBERATION_REGULAR = pathlib.Path(
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf"
)
SYS_LIBERATION_BOLD = pathlib.Path(
    "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf"
)
SYS_DEJAVU_REGULAR = pathlib.Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
SYS_DEJAVU_BOLD = pathlib.Path("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf")

ASCII_START = 0x20
ASCII_END = 0x7E
ASCII_CHARS = [chr(cp) for cp in range(ASCII_START, ASCII_END + 1)]

# Sorted strictly ascending by Unicode codepoint so Rust binary_search_by_key works directly.
EXTRA_SYMBOLS = sorted(
    [
        "\u00B0",  # ° degree
        "\u00B1",  # ± plus-minus
        "\u00B5",  # µ micro
        "\u00B7",  # · middle dot
        "\u00D7",  # × multiply
        "\u2013",  # – en dash
        "\u2014",  # — em dash
        "\u2022",  # • bullet
        "\u2026",  # … ellipsis
        "\u2190",  # ← left arrow
        "\u2191",  # ↑ up arrow
        "\u2192",  # → right arrow
        "\u2193",  # ↓ down arrow
        "\u221E",  # ∞ infinity
        "\u25A0",  # ■ black square (Stop)
        "\u25B2",  # ▲ up triangle
        "\u25B6",  # ▶ play triangle
        "\u25BC",  # ▼ down triangle
        "\u25CF",  # ● black circle (Rec)
        "\u266A",  # ♪ eighth note
        "\u266D",  # ♭ flat
        "\u266E",  # ♮ natural
        "\u266F",  # ♯ sharp
        "\u2713",  # ✓ check mark
        "\u2715",  # ✕ multiplication x
    ],
    key=ord,
)

# 6 native 1:1 800x480 studio tiers (matching sixteen-ui 1280x768 x 0.625 proportions):
#   (style_name, px_size, inter_weight_key, bold_fallback)
STYLE_SPECS: tuple[tuple[str, int, str, bool], ...] = (
    ("Caption", 10, "medium", False),
    ("Badge", 10, "semibold", True),
    ("Body", 12, "regular", False),
    ("BodyStrong", 12, "semibold", True),
    ("Value", 18, "medium", True),
    ("Display", 22, "medium", True),
)

ATLAS_WIDTH = 512
PADDING = 1


@dataclass
class FontCandidate:
    path: pathlib.Path
    cmap: set[int]
    font: ImageFont.FreeTypeFont


@dataclass
class BakedGlyph:
    codepoint: int
    width: int
    height: int
    bearing_x: int
    bearing_y: int
    advance_x: int
    bitmap: bytes
    atlas_x: int = 0
    atlas_y: int = 0


@dataclass
class StyleBake:
    name: str
    px_size: int
    weight_label: str
    line_height: int
    ascent: int
    descent: int
    digit_advance: int
    ascii_glyphs: list[BakedGlyph]
    symbol_glyphs: list[BakedGlyph]


def clamp_i8(val: int) -> int:
    return max(-128, min(127, val))


def clamp_u8(val: int) -> int:
    return max(0, min(255, val))


def read_ttf_cmap(path: pathlib.Path) -> set[int]:
    """Read supported Unicode codepoints directly from a TrueType/OpenType cmap table."""
    data = path.read_bytes()
    if len(data) < 12:
        return set()
    num_tables = struct.unpack(">H", data[4:6])[0]
    cmap_off: int | None = None
    for i in range(num_tables):
        rec_off = 12 + i * 16
        if rec_off + 16 > len(data):
            break
        tag, _, off, _ = struct.unpack(">4sIII", data[rec_off : rec_off + 16])
        if tag == b"cmap":
            cmap_off = off
            break
    if cmap_off is None or cmap_off + 4 > len(data):
        return set()

    _, num_sub = struct.unpack(">HH", data[cmap_off : cmap_off + 4])
    cps: set[int] = set()
    for i in range(num_sub):
        sub_rec = cmap_off + 4 + i * 8
        if sub_rec + 8 > len(data):
            break
        _, _, sub_off = struct.unpack(">HHI", data[sub_rec : sub_rec + 8])
        o = cmap_off + sub_off
        if o + 2 > len(data):
            continue
        fmt = struct.unpack(">H", data[o : o + 2])[0]
        if fmt == 4 and o + 14 <= len(data):
            seg_count = struct.unpack(">H", data[o + 6 : o + 8])[0] // 2
            end_start = o + 14
            start_start = end_start + seg_count * 2 + 2
            if start_start + seg_count * 2 > len(data):
                continue
            end_codes = struct.unpack(
                f">{seg_count}H", data[end_start : end_start + seg_count * 2]
            )
            start_codes = struct.unpack(
                f">{seg_count}H", data[start_start : start_start + seg_count * 2]
            )
            for s, e in zip(start_codes, end_codes):
                if s == 0xFFFF and e == 0xFFFF:
                    continue
                cps.update(range(s, e + 1))
        elif fmt == 12 and o + 16 <= len(data):
            ngroups = struct.unpack(">I", data[o + 12 : o + 16])[0]
            for g in range(ngroups):
                go = o + 16 + g * 12
                if go + 12 > len(data):
                    break
                s, e, _ = struct.unpack(">III", data[go : go + 12])
                cps.update(range(s, e + 1))
    return cps


def find_inter_font_dir(explicit_dir: str | None) -> pathlib.Path | None:
    """Locate SIL OFL 1.1 Inter 4.1 font directory using relative/env discovery."""
    candidates: list[pathlib.Path] = []
    if explicit_dir:
        candidates.append(pathlib.Path(explicit_dir))
    env_dir = os.environ.get("SP16_FONT_DIR")
    if env_dir:
        candidates.append(pathlib.Path(env_dir))
    candidates.extend(
        [
            REPO_ROOT / "resources" / "fonts",
            REPO_ROOT.parent / "livesp16" / "resources" / "fonts",
            pathlib.Path("/usr/share/fonts/truetype/inter"),
        ]
    )
    for d in candidates:
        if not d.is_dir():
            continue
        has_reg = (d / "Inter-Regular.subset.ttf").is_file() or (
            d / "Inter-Regular.ttf"
        ).is_file()
        has_med = (d / "Inter-Medium.subset.ttf").is_file() or (
            d / "Inter-Medium.ttf"
        ).is_file()
        has_semi = (d / "Inter-SemiBold.subset.ttf").is_file() or (
            d / "Inter-SemiBold.ttf"
        ).is_file()
        if has_reg and has_med and has_semi:
            return d
    return None


def pick_existing(paths: Sequence[pathlib.Path]) -> pathlib.Path | None:
    for p in paths:
        if p.is_file():
            return p
    return None


def resolve_font_paths(
    inter_dir: pathlib.Path | None,
) -> tuple[str, dict[str, tuple[pathlib.Path, str]], list[pathlib.Path]]:
    """Return (family_banner, weight_map, symbol_fallback_paths)."""
    sym_fallbacks: list[pathlib.Path] = []
    if inter_dir is not None:
        sym_subset = inter_dir / "DejaVuSans-Symbols.subset.ttf"
        if sym_subset.is_file():
            sym_fallbacks.append(sym_subset)

        reg = pick_existing(
            [inter_dir / "Inter-Regular.subset.ttf", inter_dir / "Inter-Regular.ttf"]
        )
        med = pick_existing(
            [inter_dir / "Inter-Medium.subset.ttf", inter_dir / "Inter-Medium.ttf"]
        )
        semi = pick_existing(
            [inter_dir / "Inter-SemiBold.subset.ttf", inter_dir / "Inter-SemiBold.ttf"]
        )
        if reg and med and semi:
            if SYS_DEJAVU_REGULAR.is_file():
                sym_fallbacks.append(SYS_DEJAVU_REGULAR)
            if SYS_DEJAVU_BOLD.is_file():
                sym_fallbacks.append(SYS_DEJAVU_BOLD)
            return (
                "Inter 4.1 (SIL OFL 1.1) + DejaVu Sans symbols",
                {
                    "regular": (reg, "Inter-Regular"),
                    "medium": (med, "Inter-Medium"),
                    "semibold": (semi, "Inter-SemiBold"),
                },
                sym_fallbacks,
            )

    # Clean fallback when Inter 4.1 fonts are not present on the host
    reg_fb = pick_existing([SYS_LIBERATION_REGULAR, SYS_DEJAVU_REGULAR])
    bold_fb = pick_existing([SYS_LIBERATION_BOLD, SYS_DEJAVU_BOLD, SYS_DEJAVU_REGULAR])
    if reg_fb is None or bold_fb is None:
        raise FileNotFoundError(
            "Neither Inter 4.1 nor system Liberation/DejaVu TrueType fonts found"
        )
    if SYS_DEJAVU_REGULAR.is_file():
        sym_fallbacks.append(SYS_DEJAVU_REGULAR)
    if SYS_DEJAVU_BOLD.is_file():
        sym_fallbacks.append(SYS_DEJAVU_BOLD)
    return (
        "Liberation Sans fallback + DejaVu Sans symbols",
        {
            "regular": (reg_fb, "LiberationSans-Regular"),
            "medium": (reg_fb, "LiberationSans-Regular"),
            "semibold": (bold_fb, "LiberationSans-Bold"),
        },
        sym_fallbacks,
    )


def render_single_glyph(
    font: ImageFont.FreeTypeFont,
    ch: str,
    ascent: int,
    line_height: int,
) -> BakedGlyph:
    cp = ord(ch)
    raw_adv = int(round(font.getlength(ch)))
    advance = max(1, raw_adv)

    if ch == " ":
        return BakedGlyph(
            codepoint=cp,
            width=0,
            height=0,
            bearing_x=0,
            bearing_y=0,
            advance_x=clamp_u8(advance),
            bitmap=b"",
        )

    # Render onto a generous canvas anchored at baseline (origin_x, baseline_y)
    # so descenders, accents, and negative left bearings are never clipped.
    canvas_w = max(64, advance * 3 + 24)
    canvas_h = max(64, line_height * 3 + 24)
    origin_x = 16
    baseline_y = 16 + ascent

    img = Image.new("L", (canvas_w, canvas_h), 0)
    draw = ImageDraw.Draw(img)
    draw.text((origin_x, baseline_y), ch, fill=255, font=font, anchor="ls")

    bbox = img.getbbox()
    if bbox is None:
        return BakedGlyph(
            codepoint=cp,
            width=0,
            height=0,
            bearing_x=0,
            bearing_y=0,
            advance_x=clamp_u8(advance),
            bitmap=b"",
        )

    left, top, right, bottom = bbox
    crop = img.crop(bbox)
    w, h = crop.size
    bearing_x = left - origin_x
    # bearing_y is offset from top of line box (origin_y = 16) downward to glyph top.
    bearing_y = top - 16

    return BakedGlyph(
        codepoint=cp,
        width=w,
        height=h,
        bearing_x=clamp_i8(bearing_x),
        bearing_y=clamp_i8(bearing_y),
        advance_x=clamp_u8(advance),
        bitmap=crop.tobytes(),
    )


def pick_font_for_char(
    ch: str,
    primary: FontCandidate,
    fallbacks: Sequence[FontCandidate],
) -> ImageFont.FreeTypeFont:
    cp = ord(ch)
    if cp in primary.cmap:
        return primary.font
    for fb in fallbacks:
        if cp in fb.cmap:
            return fb.font
    return primary.font


def bake_style(
    name: str,
    px_size: int,
    primary_path: pathlib.Path,
    weight_label: str,
    fallback_paths: Sequence[pathlib.Path],
    cmap_cache: dict[pathlib.Path, set[int]],
) -> StyleBake:
    def load_candidate(path: pathlib.Path) -> FontCandidate:
        if path not in cmap_cache:
            cmap_cache[path] = read_ttf_cmap(path)
        return FontCandidate(
            path=path,
            cmap=cmap_cache[path],
            font=ImageFont.truetype(str(path), px_size),
        )

    primary = load_candidate(primary_path)
    fallbacks = [load_candidate(p) for p in fallback_paths if p != primary_path]

    ascent, descent = primary.font.getmetrics()
    line_height = ascent + descent

    ascii_glyphs: list[BakedGlyph] = []
    for ch in ASCII_CHARS:
        use_font = pick_font_for_char(ch, primary, fallbacks)
        ascii_glyphs.append(render_single_glyph(use_font, ch, ascent, line_height))

    # Enforce strict tabular numerals ('0'..'9' share identical advance_x, centered).
    digit_start = ord("0") - ASCII_START
    digit_end = ord("9") - ASCII_START
    max_digit_adv = max(
        ascii_glyphs[i].advance_x for i in range(digit_start, digit_end + 1)
    )
    for i in range(digit_start, digit_end + 1):
        g = ascii_glyphs[i]
        delta = max_digit_adv - g.advance_x
        if delta > 0:
            g.bearing_x = clamp_i8(g.bearing_x + (delta // 2))
            g.advance_x = clamp_u8(max_digit_adv)

    symbol_glyphs: list[BakedGlyph] = []
    for ch in EXTRA_SYMBOLS:
        use_font = pick_font_for_char(ch, primary, fallbacks)
        symbol_glyphs.append(render_single_glyph(use_font, ch, ascent, line_height))

    return StyleBake(
        name=name,
        px_size=px_size,
        weight_label=weight_label,
        line_height=line_height,
        ascent=ascent,
        descent=descent,
        digit_advance=max_digit_adv,
        ascii_glyphs=ascii_glyphs,
        symbol_glyphs=symbol_glyphs,
    )


def next_pow2(n: int) -> int:
    p = 1
    while p < n:
        p <<= 1
    return p


def pack_atlas(styles: Sequence[StyleBake]) -> tuple[int, int, bytes]:
    all_glyphs: list[BakedGlyph] = []
    for st in styles:
        all_glyphs.extend(st.ascii_glyphs)
        all_glyphs.extend(st.symbol_glyphs)

    # Shelf-pack tallest glyphs first for compact packing.
    non_empty = [g for g in all_glyphs if g.width > 0 and g.height > 0]
    non_empty.sort(key=lambda g: (-g.height, -g.width, g.codepoint))

    cursor_x = PADDING
    cursor_y = PADDING
    shelf_h = 0

    for g in non_empty:
        if cursor_x + g.width + PADDING > ATLAS_WIDTH:
            cursor_x = PADDING
            cursor_y += shelf_h + PADDING
            shelf_h = 0
        g.atlas_x = cursor_x
        g.atlas_y = cursor_y
        cursor_x += g.width + PADDING
        shelf_h = max(shelf_h, g.height)

    used_height = cursor_y + shelf_h + PADDING
    atlas_height = next_pow2(max(64, used_height))

    buf = bytearray(ATLAS_WIDTH * atlas_height)
    for g in non_empty:
        for row in range(g.height):
            dst_off = (g.atlas_y + row) * ATLAS_WIDTH + g.atlas_x
            src_off = row * g.width
            buf[dst_off : dst_off + g.width] = g.bitmap[src_off : src_off + g.width]

    return ATLAS_WIDTH, atlas_height, bytes(buf)


def encode_packbits_rle(raw: bytes) -> bytes:
    """PackBits-style RLE codec:
      - header 0..=127  => literal run of (header + 1) bytes
      - header 128..=255 => repeat run of (257 - header) copies of next byte
    """
    out = bytearray()
    n = len(raw)
    i = 0
    while i < n:
        # Check for run of identical bytes of length >= 3
        run_len = 1
        while i + run_len < n and run_len < 129 and raw[i + run_len] == raw[i]:
            run_len += 1

        if run_len >= 3:
            out.append(257 - run_len)
            out.append(raw[i])
            i += run_len
            continue

        # Literal run up to 128 bytes, stopping before a repeat run of >= 3
        lit_start = i
        while i < n and (i - lit_start) < 128:
            if i + 2 < n and raw[i] == raw[i + 1] == raw[i + 2]:
                break
            i += 1
        lit_len = i - lit_start
        out.append(lit_len - 1)
        out.extend(raw[lit_start:i])

    return bytes(out)


def decode_packbits_rle(encoded: bytes, expected_len: int) -> bytes:
    out = bytearray()
    i = 0
    n = len(encoded)
    while i < n:
        hdr = encoded[i]
        i += 1
        if hdr <= 127:
            count = hdr + 1
            out.extend(encoded[i : i + count])
            i += count
        else:
            count = 257 - hdr
            val = encoded[i]
            i += 1
            out.extend([val] * count)
    assert len(out) == expected_len, (
        f"RLE roundtrip mismatch: {len(out)} != {expected_len}"
    )
    return bytes(out)


def format_glyph_entry(g: BakedGlyph) -> str:
    return (
        f"    GlyphEntry {{ codepoint: 0x{g.codepoint:04X}, "
        f"atlas_x: {g.atlas_x}, atlas_y: {g.atlas_y}, "
        f"w: {g.width}, h: {g.height}, "
        f"bearing_x: {g.bearing_x}, bearing_y: {g.bearing_y}, "
        f"advance_x: {g.advance_x} }},"
    )


def write_rust_table(
    atlas_w: int,
    atlas_h: int,
    styles: Sequence[StyleBake],
    rle_len: int,
    family_banner: str,
) -> None:
    lines: list[str] = []
    lines.append("// @generated by scripts/gen_font_atlas.py -- DO NOT EDIT BY HAND.")
    lines.append("//")
    lines.append(f"// 8-bit anti-aliased multi-size glyph atlas ({family_banner}).")
    lines.append("// Pure LF line endings, tabular numerals 0..=9 across all 6 tiers.")
    lines.append("")
    lines.append("use crate::font_atlas::{FontStyleMetrics, GlyphEntry};")
    lines.append("")
    lines.append(f"pub const ATLAS_WIDTH: u16 = {atlas_w};")
    lines.append(f"pub const ATLAS_HEIGHT: u16 = {atlas_h};")
    lines.append(f"pub const STYLE_COUNT: usize = {len(styles)};")
    lines.append(f"pub const ASCII_GLYPH_COUNT: usize = {len(ASCII_CHARS)};")
    lines.append(f"pub const SYMBOL_GLYPH_COUNT: usize = {len(EXTRA_SYMBOLS)};")
    lines.append(f"pub const ATLAS_RLE_BYTES_LEN: usize = {rle_len};")
    lines.append("")
    lines.append(
        'pub const ATLAS_ALPHA_RLE: &[u8] = include_bytes!("font_atlas_alpha.rle");'
    )
    lines.append("")
    lines.append("#[rustfmt::skip]")
    lines.append("pub const SYMBOL_CODEPOINTS: [u32; SYMBOL_GLYPH_COUNT] = [")
    sym_chunks = [f"0x{ord(c):04X}" for c in EXTRA_SYMBOLS]
    for idx in range(0, len(sym_chunks), 8):
        lines.append("    " + ", ".join(sym_chunks[idx : idx + 8]) + ",")
    lines.append("];")
    lines.append("")
    lines.append("#[rustfmt::skip]")
    lines.append("pub const STYLE_METRICS: [FontStyleMetrics; STYLE_COUNT] = [")
    for st in styles:
        lines.append(
            f"    FontStyleMetrics {{ px_size: {st.px_size}, line_height: {st.line_height}, "
            f"ascent: {st.ascent}, descent: {st.descent}, digit_advance: {st.digit_advance} }}, "
            f"// {st.name} ({st.weight_label} {st.px_size} px)"
        )
    lines.append("];")
    lines.append("")
    lines.append("#[rustfmt::skip]")
    lines.append(
        "pub const ASCII_GLYPHS: [[GlyphEntry; ASCII_GLYPH_COUNT]; STYLE_COUNT] = ["
    )
    for st in styles:
        lines.append(f"    // {st.name} ({st.weight_label} {st.px_size} px)")
        lines.append("    [")
        for g in st.ascii_glyphs:
            lines.append("    " + format_glyph_entry(g))
        lines.append("    ],")
    lines.append("];")
    lines.append("")
    lines.append("#[rustfmt::skip]")
    lines.append(
        "pub const SYMBOL_GLYPHS: [[GlyphEntry; SYMBOL_GLYPH_COUNT]; STYLE_COUNT] = ["
    )
    for st in styles:
        lines.append(f"    // {st.name} ({st.weight_label} {st.px_size} px)")
        lines.append("    [")
        for g in st.symbol_glyphs:
            lines.append("    " + format_glyph_entry(g))
        lines.append("    ],")
    lines.append("];")
    lines.append("")

    OUT_RS.write_text("\n".join(lines), encoding="utf-8", newline="\n")


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Bake SP16:LIVE 6-tier 8-bit AA glyph atlas (Inter 4.1 + symbol fallback)."
    )
    parser.add_argument(
        "--font-dir",
        default=None,
        help="Optional directory containing Inter-4.1 TTF/subset files (overrides SP16_FONT_DIR).",
    )
    args = parser.parse_args(argv)

    inter_dir = find_inter_font_dir(args.font_dir)
    try:
        family_banner, weight_map, sym_fallbacks = resolve_font_paths(inter_dir)
    except FileNotFoundError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    cmap_cache: dict[pathlib.Path, set[int]] = {}
    styles: list[StyleBake] = []
    for name, px_size, weight_key, bold_fb in STYLE_SPECS:
        prim_path, weight_label = weight_map[weight_key]
        # Prefer matching symbol weight in system fallback chain
        ordered_fb = list(sym_fallbacks)
        if bold_fb and SYS_DEJAVU_BOLD in ordered_fb and SYS_DEJAVU_REGULAR in ordered_fb:
            ordered_fb = [p for p in ordered_fb if p not in (SYS_DEJAVU_BOLD, SYS_DEJAVU_REGULAR)]
            ordered_fb.extend([SYS_DEJAVU_BOLD, SYS_DEJAVU_REGULAR])
        styles.append(
            bake_style(name, px_size, prim_path, weight_label, ordered_fb, cmap_cache)
        )

    atlas_w, atlas_h, raw_alpha = pack_atlas(styles)
    rle_alpha = encode_packbits_rle(raw_alpha)
    decoded = decode_packbits_rle(rle_alpha, len(raw_alpha))
    assert decoded == raw_alpha, "PackBits RLE verification failed!"

    OUT_RLE.write_bytes(rle_alpha)
    write_rust_table(atlas_w, atlas_h, styles, len(rle_alpha), family_banner)

    total_glyphs = sum(len(s.ascii_glyphs) + len(s.symbol_glyphs) for s in styles)
    print(
        f"gen_font_atlas: baked {total_glyphs} glyphs ({family_banner}) across {len(styles)} styles "
        f"into {atlas_w}x{atlas_h} ({len(raw_alpha)} B raw -> {len(rle_alpha)} B RLE, "
        f"{len(rle_alpha) * 100.0 / len(raw_alpha):.1f}%)"
    )
    for st in styles:
        print(
            f"  - {st.name:10s}: {st.weight_label:20s} {st.px_size:2d}px, "
            f"line_h={st.line_height:2d}, asc={st.ascent:2d}, desc={st.descent:2d}, "
            f"tab_digit_adv={st.digit_advance:2d}"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
