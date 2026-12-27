#!/usr/bin/env python3
"""Build side-by-side (LEGACY | RUST) visual parity contact sheets and RGB diff metrics."""

import json
import os
import sys
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw, ImageStat

PAIRS = [
    ("home-global.png", "core-home-global.png", "HOME (Global)"),
    ("home-rack-focused.png", "core-home-rack-focused.png", "HOME (Rack Focused)"),
    ("mixer-tracks.png", "core-mixer-tracks.png", "MIXER (Tracks)"),
    ("mixer-racks.png", "core-mixer-racks.png", "MIXER (Racks)"),
    ("mixer-split.png", "core-mixer-tracks.png", "MIXER (Split 16T+16R)"),
    ("mixer-afs.png", "mixer-afs.png", "MIXER (Prophet-6 AFS)"),
    ("buses-tracks.png", "core-buses-tracks.png", "BUSES (19)"),
    ("xyfx.png", "core-xyfx.png", "XY FX (22 Modes)"),
    ("device-fx-eq.png", "fx-studioEq.png", "DEVICE FX (Studio EQ)"),
    ("device-fx-comp.png", "fx-studioComp.png", "DEVICE FX (Studio Comp)"),
    ("device-fx-delay.png", "fx-delay.png", "DEVICE FX (Delay)"),
    ("track-menu.png", "track-menu-sample.png", "TRACK MENU"),
    ("mod-amp-env.png", "mod-amp-envelope.png", "MOD (Amp Envelope)"),
    ("mod-lfo.png", "mod-lfo.png", "MOD (LFO)"),
    ("mod-motion.png", "mod-motion.png", "MOD (Motion)"),
    ("sampling-live.png", "sampling-live.png", "SAMPLING (Live)"),
    ("sampling-edit.png", "sampling-edit.png", "SAMPLING (Wave Edit)"),
    ("song-arranger.png", "core-arranger.png", "SONG / ARRANGER"),
    ("utility-hub.png", "util-hub.png", "UTILITY (Hub)"),
    ("utility-display.png", "util-display.png", "UTILITY (Display)"),
    ("utility-system.png", "util-system.png", "UTILITY (System)"),
    ("overlay-fx-picker.png", "core-device-fx-trk.png", "OVERLAY (FX Picker)"),
    ("overlay-keyboard.png", "rt-dialog-keyboard.png", "OVERLAY (Keyboard)"),
]


def main() -> int:
    if len(sys.argv) < 3:
        print("Usage: visual_parity_diff.py <rust_png_dir> <legacy_screens_dir>", file=sys.stderr)
        return 2

    rust_dir = Path(sys.argv[1])
    legacy_dir = Path(sys.argv[2])
    metrics = []
    rows = []

    cell_w, cell_h = 400, 240
    header_h = 24
    pad = 8

    for rust_name, legacy_name, title in PAIRS:
        r_path = rust_dir / rust_name
        l_path = legacy_dir / legacy_name
        if not r_path.exists():
            print(f"[WARN] missing rust png: {r_path}", file=sys.stderr)
            continue

        r_img = Image.open(r_path).convert("RGB")
        if l_path.exists():
            l_img = Image.open(l_path).convert("RGB")
            if l_img.size != r_img.size:
                l_img = l_img.resize(r_img.size, Image.Resampling.LANCZOS)
            diff = ImageChops.difference(l_img, r_img)
            stat = ImageStat.Stat(diff)
            mean_rgb_delta = sum(stat.mean) / 3.0
            rms_rgb_delta = sum(stat.rms) / 3.0
            l_thumb = l_img.resize((cell_w, cell_h), Image.Resampling.LANCZOS)
        else:
            mean_rgb_delta = -1.0
            rms_rgb_delta = -1.0
            l_thumb = Image.new("RGB", (cell_w, cell_h), (28, 30, 35))
            d = ImageDraw.Draw(l_thumb)
            d.text((16, 110), f"MISSING REF: {legacy_name}", fill=(254, 98, 112))

        r_thumb = r_img.resize((cell_w, cell_h), Image.Resampling.LANCZOS)
        metrics.append({
            "title": title,
            "rust": rust_name,
            "legacy": legacy_name,
            "mean_rgb_delta": round(mean_rgb_delta, 2),
            "rms_rgb_delta": round(rms_rgb_delta, 2),
        })
        rows.append((title, mean_rgb_delta, l_thumb, r_thumb))

    rows_per_sheet = 8
    sheet_paths = []
    for sheet_idx in range(0, len(rows), rows_per_sheet):
        chunk = rows[sheet_idx : sheet_idx + rows_per_sheet]
        sheet_w = pad * 3 + cell_w * 2
        sheet_h = pad + len(chunk) * (header_h + cell_h + pad)
        sheet = Image.new("RGB", (sheet_w, sheet_h), (14, 15, 18))
        draw = ImageDraw.Draw(sheet)

        for i, (title, delta, l_thumb, r_thumb) in enumerate(chunk):
            y = pad + i * (header_h + cell_h + pad)
            label = f"{title}   |   LEFT: LEGACY two-layer   |   RIGHT: RUST sp16live   (mean RGB delta: {delta:.1f})"
            draw.rectangle([pad, y, sheet_w - pad, y + header_h - 2], fill=(28, 30, 35))
            draw.text((pad + 8, y + 6), label, fill=(236, 238, 242))
            sheet.paste(l_thumb, (pad, y + header_h))
            sheet.paste(r_thumb, (pad * 2 + cell_w, y + header_h))

        out_path = rust_dir / f"parity-sheet-{(sheet_idx // rows_per_sheet) + 1}.png"
        sheet.save(out_path, optimize=True)
        sheet_paths.append(str(out_path))

    report = {
        "pairs_compared": len(metrics),
        "avg_mean_rgb_delta": round(
            sum(m["mean_rgb_delta"] for m in metrics if m["mean_rgb_delta"] >= 0)
            / max(1, sum(1 for m in metrics if m["mean_rgb_delta"] >= 0)),
            2,
        ),
        "sheets": sheet_paths,
        "pairs": metrics,
    }
    report_path = rust_dir / "parity-report.json"
    report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"visual_parity_diff: compared {report['pairs_compared']} pairs, avg_mean_rgb_delta={report['avg_mean_rgb_delta']}, sheets={len(sheet_paths)}")
    for m in metrics:
        print(f"  {m['title']:<26} delta={m['mean_rgb_delta']:>5.1f}  ({m['legacy']} vs {m['rust']})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
