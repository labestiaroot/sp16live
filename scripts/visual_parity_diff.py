#!/usr/bin/env python3
"""Build 3-column (LEGACY | RUST | DIFF HEATMAP) visual parity contact sheets and RGB/Px metrics."""

import argparse
import json
import sys
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw, ImageStat

PAIRS = [
    ("home-global.png", "core-home-global.png", "HOME (Global)"),
    ("home-rack-focused.png", "core-home-rack-focused.png", "HOME (Rack Focused)"),
    ("mixer-tracks.png", "core-mixer-tracks.png", "MIXER (Tracks)"),
    ("mixer-racks.png", "core-mixer-racks.png", "MIXER (Racks)"),
    ("mixer-split.png", None, "MIXER (Split 16T+16R)"),
    ("mixer-afs.png", "mixer-afs.png", "MIXER (Prophet-6 AFS)"),
    ("buses-tracks.png", "core-buses-tracks.png", "BUSES (Tracks)"),
    ("buses-global.png", "core-buses-global.png", "BUSES (Global)"),
    ("buses-racks.png", "core-buses-racks.png", "BUSES (Racks)"),
    ("buses-outputs.png", "core-buses-outputs.png", "BUSES (Outputs)"),
    ("xyfx.png", "core-xyfx.png", "XY FX (22 Modes)"),
    ("device-fx-eq.png", "fx-studioEq.png", "DEVICE FX (Studio EQ)"),
    ("device-fx-comp.png", "fx-studioComp.png", "DEVICE FX (Studio Comp)"),
    ("device-fx-delay.png", "fx-delay.png", "DEVICE FX (Delay)"),
    ("device-fx-filter.png", "fx-filter.png", "DEVICE FX (Filter)"),
    ("device-fx-reverb.png", "fx-reverb.png", "DEVICE FX (Reverb)"),
    ("track-menu.png", "track-menu-sample.png", "TRACK MENU (Sample)"),
    ("track-menu-thru.png", "track-menu-thru.png", "TRACK MENU (Thru)"),
    ("track-menu-bypass.png", "track-menu-bypass.png", "TRACK MENU (Bypass)"),
    ("track-menu-shift.png", "track-menu-shift.png", "TRACK MENU (Shift)"),
    ("mod-amp-env.png", "mod-amp-envelope.png", "MOD (Amp Envelope)"),
    ("mod-lfo.png", "mod-lfo.png", "MOD (LFO)"),
    ("mod-motion.png", "mod-motion.png", "MOD (Motion)"),
    ("mod-sequence.png", "mod-sequence.png", "MOD (Sequence)"),
    ("mod-browse.png", "mod-browse.png", "MOD (Browse)"),
    ("mod-midi-note.png", "mod-midi-note.png", "MOD (MIDI Note)"),
    ("mod-midi-cc1.png", "mod-midi-cc1.png", "MOD (MIDI CC1)"),
    ("mod-midi-cc2.png", "mod-midi-cc2.png", "MOD (MIDI CC2)"),
    ("mod-midi-set-scale.png", "mod-midi-set-scale.png", "MOD (MIDI Set Scale)"),
    ("sampling-live.png", "sampling-live.png", "SAMPLING (Live)"),
    ("sampling-edit.png", "sampling-edit.png", "SAMPLING (Wave Edit)"),
    ("song-arranger.png", "core-arranger.png", "SONG / ARRANGER"),
    ("utility-hub.png", "util-hub.png", "UTILITY (Hub)"),
    ("utility-display.png", "util-display.png", "UTILITY (Display)"),
    ("utility-system.png", "util-system.png", "UTILITY (System)"),
    ("utility-audio.png", "util-audio.png", "UTILITY (Audio)"),
    ("utility-midi-sync.png", "util-sync.png", "UTILITY (MIDI/Sync)"),
    ("utility-touch-cal.png", "util-touch-cal.png", "UTILITY (Touch Cal)"),
    ("overlay-fx-picker.png", "pop-fx-select.png", "OVERLAY (FX Picker)"),
    ("overlay-keyboard.png", "rt-dialog-keyboard.png", "OVERLAY (Keyboard)"),
    ("popup-bpm-quantize.png", "pop-bpm-quantize.png", "POPUP (BPM Quantize)"),
    ("popup-scale.png", "pop-scale-type.png", "POPUP (Scale Picker)"),
    ("popup-preset-browser.png", "rt-preset-browser.png", "POPUP (Preset Browser)"),
    ("popup-project.png", "proj-main.png", "POPUP (Project Modal)"),
    ("popup-copy-target.png", "pop-copy-to-track.png", "POPUP (Copy Target)"),
    ("popup-copy-rack.png", "pop-copy-to-rack.png", "POPUP (Copy Rack)"),
    ("popup-slice-grid.png", "pop-slice-grid.png", "POPUP (Slice Grid)"),
    ("popup-track-type.png", "pop-track-type.png", "POPUP (Track Type)"),
    ("popup-confirm-delete-track.png", "pop-confirm-delete-track.png", "POPUP (Confirm Delete)"),
    ("popup-motion-param.png", "pop-motion-add-parameter.png", "POPUP (Motion Param)"),
]


IMMUTABLE_TOPBAR_PREFIXES = ("track-menu", "sampling-", "mod-")


def zone_mae_pct(diff_img: Image.Image, box: tuple[int, int, int, int]) -> float:
    stat = ImageStat.Stat(diff_img.crop(box))
    return (sum(stat.mean) / 3.0) / 255.0 * 100.0


def px_gt_thresh_pct(diff_img: Image.Image, box: tuple[int, int, int, int], thresh: int = 16) -> float:
    crop = diff_img.crop(box)
    r, g, b = crop.split()
    max_ch = ImageChops.lighter(ImageChops.lighter(r, g), b)
    hist = max_ch.histogram()
    above = sum(hist[thresh + 1 :])
    total = max(1, crop.width * crop.height)
    return above / total * 100.0


def build_heatmap(diff_img: Image.Image, size: tuple[int, int]) -> Image.Image:
    r, g, b = diff_img.split()
    max_ch = ImageChops.lighter(ImageChops.lighter(r, g), b)
    # Amplify 4x into a high-visibility red/yellow heatmap over dark background
    amp = max_ch.point(lambda v: min(255, v * 4))
    heat_r = amp
    heat_g = amp.point(lambda v: min(255, max(0, (v - 96) * 2)))
    heat_b = amp.point(lambda v: 24 if v == 0 else max(0, 64 - v // 4))
    return Image.merge("RGB", (heat_r, heat_g, heat_b)).resize(size, Image.Resampling.LANCZOS)


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Compute visual parity metrics (RGB MAE%, Px>16%, Top/Body/Foot%) and 3-column contact sheets."
    )
    parser.add_argument("rust_png_dir", type=Path, help="Directory with sp16-sim rendered PNGs")
    parser.add_argument("legacy_screens_dir", type=Path, help="Directory with legacy 800x480 reference PNGs")
    parser.add_argument(
        "--fail-above",
        type=float,
        default=None,
        help="Exit 1 if any comparable pair exceeds this certified RGB MAE%% threshold",
    )
    args = parser.parse_args()

    rust_dir = args.rust_png_dir
    legacy_dir = args.legacy_screens_dir
    metrics = []
    rows = []
    missing_rust = []

    cell_w, cell_h = 320, 192
    header_h = 24
    pad = 8

    for rust_name, legacy_name, title in PAIRS:
        r_path = rust_dir / rust_name
        if not r_path.exists():
            missing_rust.append(rust_name)
            print(f"[WARN] missing rust png: {r_path}", file=sys.stderr)
            continue

        r_img = Image.open(r_path).convert("RGB")
        if r_img.size != (800, 480):
            r_img = r_img.resize((800, 480), Image.Resampling.LANCZOS)

        immutable_topbar = rust_name.startswith(IMMUTABLE_TOPBAR_PREFIXES)
        eval_box = (0, 70, 800, 480) if immutable_topbar else (0, 0, 800, 480)

        l_path = (legacy_dir / legacy_name) if legacy_name else None
        if l_path and l_path.exists():
            l_img = Image.open(l_path).convert("RGB")
            if l_img.size != (800, 480):
                l_img = l_img.resize((800, 480), Image.Resampling.LANCZOS)
            diff = ImageChops.difference(l_img, r_img)
            stat = ImageStat.Stat(diff.crop(eval_box))
            mean_rgb_delta = sum(stat.mean) / 3.0
            rms_rgb_delta = sum(stat.rms) / 3.0
            rgb_mae_pct = mean_rgb_delta / 255.0 * 100.0
            full_rgb_mae_pct = zone_mae_pct(diff, (0, 0, 800, 480))
            px_gt_16_pct = px_gt_thresh_pct(diff, eval_box, 16)
            top_mae_pct = zone_mae_pct(diff, (0, 0, 800, 70))
            body_mae_pct = zone_mae_pct(diff, (0, 70, 800, 420))
            foot_mae_pct = zone_mae_pct(diff, (0, 420, 800, 480))
            l_thumb = l_img.resize((cell_w, cell_h), Image.Resampling.LANCZOS)
            h_thumb = build_heatmap(diff, (cell_w, cell_h))
        else:
            mean_rgb_delta = -1.0
            rms_rgb_delta = -1.0
            rgb_mae_pct = -1.0
            full_rgb_mae_pct = -1.0
            px_gt_16_pct = -1.0
            top_mae_pct = -1.0
            body_mae_pct = -1.0
            foot_mae_pct = -1.0
            l_thumb = Image.new("RGB", (cell_w, cell_h), (28, 30, 35))
            d = ImageDraw.Draw(l_thumb)
            tag = "V3 ENHANCEMENT (NO LEGACY REF)" if legacy_name is None else f"MISSING REF: {legacy_name}"
            d.text((12, 88), tag, fill=(254, 98, 112))
            h_thumb = Image.new("RGB", (cell_w, cell_h), (20, 22, 26))

        r_thumb = r_img.resize((cell_w, cell_h), Image.Resampling.LANCZOS)
        metrics.append({
            "title": title,
            "rust": rust_name,
            "legacy": legacy_name,
            "immutable_topbar": immutable_topbar,
            "mean_rgb_delta": round(mean_rgb_delta, 2),
            "rms_rgb_delta": round(rms_rgb_delta, 2),
            "rgb_mae_pct": round(rgb_mae_pct, 2),
            "full_rgb_mae_pct": round(full_rgb_mae_pct, 2),
            "px_gt_16_pct": round(px_gt_16_pct, 2),
            "top_mae_pct": round(top_mae_pct, 2),
            "body_mae_pct": round(body_mae_pct, 2),
            "foot_mae_pct": round(foot_mae_pct, 2),
        })
        rows.append((title, rgb_mae_pct, px_gt_16_pct, top_mae_pct, body_mae_pct, foot_mae_pct, l_thumb, r_thumb, h_thumb))

    rows_per_sheet = 10
    sheet_paths = []
    for sheet_idx in range(0, len(rows), rows_per_sheet):
        chunk = rows[sheet_idx : sheet_idx + rows_per_sheet]
        sheet_w = pad * 4 + cell_w * 3
        sheet_h = pad + len(chunk) * (header_h + cell_h + pad)
        sheet = Image.new("RGB", (sheet_w, sheet_h), (14, 15, 18))
        draw = ImageDraw.Draw(sheet)

        for i, (title, mae, px, top, body, foot, l_thumb, r_thumb, h_thumb) in enumerate(chunk):
            y = pad + i * (header_h + cell_h + pad)
            if mae >= 0:
                label = (
                    f"{title}  |  LEGACY / RUST / DIFF(4x)  |  "
                    f"MAE={mae:.2f}%  Px>16={px:.2f}%  (Top={top:.2f}% Body={body:.2f}% Foot={foot:.2f}%)"
                )
            else:
                label = f"{title}  |  V3 ENHANCEMENT (NO LEGACY REF)"
            draw.rectangle([pad, y, sheet_w - pad, y + header_h - 2], fill=(28, 30, 35))
            draw.text((pad + 8, y + 6), label, fill=(236, 238, 242))
            sheet.paste(l_thumb, (pad, y + header_h))
            sheet.paste(r_thumb, (pad * 2 + cell_w, y + header_h))
            sheet.paste(h_thumb, (pad * 3 + cell_w * 2, y + header_h))

        out_path = rust_dir / f"parity-sheet-{(sheet_idx // rows_per_sheet) + 1}.png"
        sheet.save(out_path, optimize=True)
        sheet_paths.append(str(out_path))

    comparable = [m for m in metrics if m["rgb_mae_pct"] >= 0]
    n_comp = max(1, len(comparable))
    avg_mean_rgb_delta = round(sum(m["mean_rgb_delta"] for m in comparable) / n_comp, 2)
    avg_rgb_mae_pct = round(sum(m["rgb_mae_pct"] for m in comparable) / n_comp, 2)
    avg_px_gt_16_pct = round(sum(m["px_gt_16_pct"] for m in comparable) / n_comp, 2)
    avg_top_pct = round(sum(m["top_mae_pct"] for m in comparable) / n_comp, 2)
    avg_body_pct = round(sum(m["body_mae_pct"] for m in comparable) / n_comp, 2)
    avg_foot_pct = round(sum(m["foot_mae_pct"] for m in comparable) / n_comp, 2)

    exceeded = []
    if args.fail_above is not None:
        exceeded = [m["title"] for m in comparable if m["rgb_mae_pct"] > args.fail_above]

    report = {
        "pairs_compared": len(comparable),
        "pairs_total": len(metrics),
        "missing_rust": missing_rust,
        "avg_mean_rgb_delta": avg_mean_rgb_delta,
        "avg_rgb_mae_pct": avg_rgb_mae_pct,
        "avg_px_gt_16_pct": avg_px_gt_16_pct,
        "avg_top_mae_pct": avg_top_pct,
        "avg_body_mae_pct": avg_body_pct,
        "avg_foot_mae_pct": avg_foot_pct,
        "fail_above_pct": args.fail_above,
        "threshold_passed": (len(exceeded) == 0 and len(missing_rust) == 0) if args.fail_above is not None else True,
        "threshold_exceeded": exceeded,
        "sheets": sheet_paths,
        "pairs": metrics,
    }
    report_path = rust_dir / "parity-report.json"
    report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(
        f"visual_parity_diff: compared={len(comparable)}/{len(PAIRS)} "
        f"avg_rgb_mae={avg_rgb_mae_pct:.2f}% avg_px_gt_16={avg_px_gt_16_pct:.2f}% "
        f"(Top={avg_top_pct:.2f}% Body={avg_body_pct:.2f}% Foot={avg_foot_pct:.2f}%) sheets={len(sheet_paths)}"
    )
    for m in sorted(comparable, key=lambda x: x["rgb_mae_pct"], reverse=True):
        print(
            f"  {m['title']:<26} MAE={m['rgb_mae_pct']:5.2f}%  Px>16={m['px_gt_16_pct']:5.2f}%  "
            f"Top={m['top_mae_pct']:5.2f}% Body={m['body_mae_pct']:5.2f}% Foot={m['foot_mae_pct']:5.2f}%  ({m['legacy']})"
        )

    if args.fail_above is not None and (exceeded or missing_rust):
        print(
            f"FAIL: {len(exceeded)} pair(s) exceeded --fail-above={args.fail_above:.2f}%, "
            f"{len(missing_rust)} missing rust PNG(s).",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
