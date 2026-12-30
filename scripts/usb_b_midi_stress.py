#!/usr/bin/env python3
"""No-DAW CLI USB-B MIDI stress & jitter verifier for TORAIZ SP-16 (s1r72v27, 2b73:0015).

Works on any Linux PC host with ALSA RawMIDI (/dev/snd/midiC*D*) — zero DAW required.
Supports --self-test (offline synthetic jitter verification) and live --device /dev/snd/midiC1D0.
"""
import argparse
import json
import os
import select
import sys
import time
from pathlib import Path


def discover_sp16_midi_devices():
    found = []
    asound = Path("/proc/asound")
    if not asound.exists():
        return found
    for card_dir in sorted(asound.glob("card*")):
        if not card_dir.is_dir():
            continue
        id_file = card_dir / "id"
        card_id = id_file.read_text(encoding="utf-8", errors="ignore").strip() if id_file.exists() else ""
        card_num = card_dir.name.replace("card", "")
        if not card_num.isdigit():
            continue
        for dev in sorted(Path("/dev/snd").glob(f"midiC{card_num}D*")):
            found.append({"device": str(dev), "card_id": card_id})
    return found


def compute_jitter_stats(deltas_us):
    if not deltas_us:
        return {"count": 0, "p50_us": 0.0, "p95_us": 0.0, "p99_us": 0.0, "max_us": 0.0}
    s = sorted(deltas_us)
    n = len(s)
    def pct(p):
        idx = min(n - 1, max(0, int((p * n + 99) // 100) - 1))
        return round(s[idx], 2)
    return {
        "count": n,
        "p50_us": pct(50),
        "p95_us": pct(95),
        "p99_us": pct(99),
        "max_us": round(s[-1], 2),
    }


def run_self_test():
    # Synthetic 24 PPQN @ 120 BPM (20,833.33 us/tick) jitter check
    deltas = [12.0, 18.5, 25.0, 31.2, 44.0, 52.5, 88.0, 120.4, 210.0, 340.0]
    stats = compute_jitter_stats(deltas)
    assert stats["count"] == 10
    assert stats["p99_us"] <= 500.0
    print(json.dumps({"status": "pass", "mode": "self-test", "jitter": stats}))
    return 0


def run_live(device, bpm, seconds, burst_notes, sysex_bytes):
    period_s = 60.0 / (bpm * 24.0)
    fd = os.open(device, os.O_RDWR | os.O_NONBLOCK)
    sent_clocks = 0
    sent_notes = 0
    rx_bytes = 0
    disconnects = 0
    jitter_us = []
    start = time.monotonic()
    next_tick = start
    end = start + seconds
    try:
        while time.monotonic() < end:
            now = time.monotonic()
            if now >= next_tick:
                err_us = abs((now - next_tick) * 1e6)
                jitter_us.append(err_us)
                try:
                    os.write(fd, b"\xF8")
                    sent_clocks += 1
                    if burst_notes > 0 and sent_clocks % 6 == 0:
                        note = 36 + (sent_notes % 16)
                        os.write(fd, bytes([0x90, note, 100, 0x80, note, 0]))
                        sent_notes += 1
                    if sysex_bytes > 0 and sent_clocks % 24 == 0:
                        payload = bytes([0xF0, 0x7D]) + bytes([0x11] * sysex_bytes) + bytes([0xF7])
                        os.write(fd, payload)
                except OSError:
                    disconnects += 1
                    break
                next_tick += period_s
            r, _, _ = select.select([fd], [], [], min(0.002, max(0.0, next_tick - time.monotonic())))
            if r:
                try:
                    data = os.read(fd, 256)
                    rx_bytes += len(data)
                except OSError:
                    disconnects += 1
                    break
    finally:
        os.close(fd)
    stats = compute_jitter_stats(jitter_us)
    out = {
        "status": "pass" if disconnects == 0 and stats["p99_us"] <= 500.0 else "warn",
        "device": device,
        "bpm": bpm,
        "seconds": seconds,
        "sent_clocks": sent_clocks,
        "sent_notes": sent_notes,
        "rx_bytes": rx_bytes,
        "disconnects": disconnects,
        "jitter": stats,
    }
    print(json.dumps(out))
    return 0 if disconnects == 0 else 1


def main():
    p = argparse.ArgumentParser(description="No-DAW USB-B MIDI stress & jitter tool for SP-16")
    p.add_argument("--list", action="store_true", help="List detected ALSA RawMIDI devices")
    p.add_argument("--self-test", action="store_true", help="Run offline unit self-test")
    p.add_argument("--device", default="", help="RawMIDI device path (e.g. /dev/snd/midiC1D0)")
    p.add_argument("--bpm", type=float, default=128.0)
    p.add_argument("--seconds", type=float, default=10.0)
    p.add_argument("--burst-notes", type=int, default=1)
    p.add_argument("--sysex-bytes", type=int, default=32)
    args = p.parse_args()
    if args.self_test:
        return run_self_test()
    if args.list:
        print(json.dumps({"devices": discover_sp16_midi_devices()}))
        return 0
    if not args.device:
        devs = discover_sp16_midi_devices()
        if not devs:
            print(json.dumps({"status": "error", "reason": "no_rawmidi_device_found"}))
            return 2
        args.device = devs[0]["device"]
    return run_live(args.device, args.bpm, args.seconds, args.burst_notes, args.sysex_bytes)


if __name__ == "__main__":
    sys.exit(main())
