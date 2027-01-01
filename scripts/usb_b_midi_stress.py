#!/usr/bin/env python3
"""No-DAW CLI USB-B MIDI stress & jitter verifier for TORAIZ SP-16 (s1r72v27, 2b73:0015).

Works on any Linux PC host with ALSA RawMIDI (/dev/snd/midiC*D*) — zero DAW required.
Supports --self-test (offline synthetic jitter verification) and live --device /dev/snd/midiC1D0.
"""
from __future__ import annotations

import argparse
import errno
import json
import math
import os
import select
import sys
import time
from pathlib import Path

SP16_USB_VID_PID = "2b73:0015"
SP16_ID_TOKENS = ("pioneer", "sp-16", "sp16", "tsp-16", "tsp16", "s1r72v27", SP16_USB_VID_PID)
REAL_DISCONNECT_ERRNOS = {
    errno.ENODEV,
    errno.EIO,
    errno.ESHUTDOWN,
    errno.ENXIO,
    errno.EPIPE,
}
RETRY_ERRNOS = {errno.EAGAIN, errno.EWOULDBLOCK, errno.EINTR}


def _card_matches_sp16(card_id: str, card_text: str) -> bool:
    hay = f"{card_id}\n{card_text}".lower()
    if SP16_USB_VID_PID in hay:
        return True
    return any(tok in hay for tok in SP16_ID_TOKENS if tok != SP16_USB_VID_PID)


def discover_sp16_midi_devices():
    found = []
    asound = Path("/proc/asound")
    snd = Path("/dev/snd")
    if not asound.exists() or not snd.exists():
        return found
    for card_dir in sorted(asound.glob("card*")):
        if not card_dir.is_dir():
            continue
        id_file = card_dir / "id"
        card_id = id_file.read_text(encoding="utf-8", errors="ignore").strip() if id_file.exists() else ""
        # Gather card metadata; only accept Pioneer/SP-16/TSP-16/s1r72v27/2b73:0015.
        meta_parts = [card_id]
        for name in ("usbid", "id", "uevent"):
            p = card_dir / name
            if p.exists():
                try:
                    meta_parts.append(p.read_text(encoding="utf-8", errors="ignore"))
                except OSError:
                    pass
        card_text = "\n".join(meta_parts)
        has_meta = bool(card_id.strip()) or any((card_dir / n).exists() for n in ("usbid", "uevent"))
        if has_meta and not _card_matches_sp16(card_id, card_text):
            continue
        card_num = card_dir.name.replace("card", "")
        if not card_num.isdigit():
            continue
        for dev in sorted(snd.glob(f"midiC{card_num}D*")):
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


def _is_retry(exc: OSError) -> bool:
    if isinstance(exc, BlockingIOError):
        return True
    return exc.errno in RETRY_ERRNOS


def _is_real_disconnect(exc: OSError) -> bool:
    return exc.errno in REAL_DISCONNECT_ERRNOS


def write_all(fd: int, payload: bytes, timeout_s: float = 0.25) -> None:
    """Write a complete MIDI message; retry on EAGAIN/EINTR via select."""
    if not isinstance(payload, (bytes, bytearray)) or len(payload) == 0:
        return
    view = memoryview(payload)
    offset = 0
    deadline = time.monotonic() + timeout_s
    while offset < len(view):
        try:
            n = os.write(fd, view[offset:])
        except OSError as exc:
            if _is_retry(exc):
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError(f"write_all timeout after {timeout_s}s") from exc
                select.select([], [fd], [], min(0.01, remaining))
                continue
            raise
        if n <= 0:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f"write_all made no progress after {timeout_s}s")
            select.select([], [fd], [], min(0.01, remaining))
            continue
        offset += n


def all_notes_off_payload():
    # CC 123 (All Notes Off) on channels 0..15
    return b"".join(bytes([0xB0 | ch, 123, 0]) for ch in range(16))


class _FakeFD:
    """Self-test fake descriptor: simulates EAGAIN then partial writes."""

    def __init__(self, eagain_count=2, chunk_size=1):
        self.eagain_count = eagain_count
        self.chunk_size = chunk_size
        self.written = bytearray()
        self.write_calls = 0

    def write(self, data):
        self.write_calls += 1
        if self.eagain_count > 0:
            self.eagain_count -= 1
            raise BlockingIOError(errno.EAGAIN, "Resource temporarily unavailable")
        take = min(len(data), self.chunk_size)
        self.written.extend(data[:take])
        return take


def run_self_test():
    # Synthetic 24 PPQN @ 120 BPM (20,833.33 us/tick) jitter check
    deltas = [12.0, 18.5, 25.0, 31.2, 44.0, 52.5, 88.0, 120.4, 210.0, 340.0]
    stats = compute_jitter_stats(deltas)
    assert stats["count"] == 10
    assert stats["p99_us"] <= 500.0

    # write_all: EAGAIN + partial writes must still send complete message
    fake = _FakeFD(eagain_count=2, chunk_size=2)
    real_write = os.write
    real_select = select.select
    os.write = lambda fd, data: fake.write(data)  # type: ignore[assignment]
    select.select = lambda r, w, x, t=None: ([], w, [])  # type: ignore[assignment]
    try:
        write_all(99, b"\x90\x24\x64", timeout_s=0.5)
    finally:
        os.write = real_write  # type: ignore[assignment]
        select.select = real_select  # type: ignore[assignment]
    assert bytes(fake.written) == b"\x90\x24\x64", bytes(fake.written)
    assert fake.write_calls >= 3  # 2 EAGAIN + at least 2 partial/complete writes

    # errno classification
    assert _is_retry(BlockingIOError(errno.EAGAIN, "eagain"))
    assert _is_retry(OSError(errno.EINTR, "eintr"))
    assert not _is_retry(OSError(errno.ENODEV, "nodev"))
    assert _is_real_disconnect(OSError(errno.ENODEV, "nodev"))
    assert _is_real_disconnect(OSError(errno.EIO, "eio"))
    assert _is_real_disconnect(OSError(errno.ESHUTDOWN, "eshutdown"))
    assert _is_real_disconnect(OSError(errno.ENXIO, "enxio"))
    assert _is_real_disconnect(OSError(errno.EPIPE, "epipe"))
    assert not _is_real_disconnect(OSError(errno.EAGAIN, "eagain"))

    # All Notes Off payload: 16 channels * 3 bytes
    off = all_notes_off_payload()
    assert len(off) == 16 * 3
    for ch in range(16):
        i = ch * 3
        assert off[i] == (0xB0 | ch)
        assert off[i + 1] == 123
        assert off[i + 2] == 0

    # discovery filter: only SP-16-like card IDs match
    assert _card_matches_sp16("SP-16", "") is True
    assert _card_matches_sp16("tsp16", "") is True
    assert _card_matches_sp16("something", "usb 2b73:0015") is True
    assert _card_matches_sp16("random-midi", "usb 1234:5678") is False

    # exit code policy: non-pass must return non-zero
    assert status_exit_code("pass") == 0
    assert status_exit_code("warn") == 1
    assert status_exit_code("fail") == 1
    assert status_exit_code("error") == 1

    print(json.dumps({"status": "pass", "mode": "self-test", "jitter": stats}))
    return 0


def status_exit_code(status: str) -> int:
    return 0 if status == "pass" else 1


def _is_positive_finite(value) -> bool:
    if not isinstance(value, (int, float)):
        return False
    f = float(value)
    return math.isfinite(f) and f > 0.0


def _parse_positive_finite(raw):
    try:
        value = float(raw)
    except (TypeError, ValueError):
        return None
    if not math.isfinite(value) or value <= 0.0:
        return None
    return value


def run_live(device, bpm, seconds, burst_notes, sysex_bytes):
    if not (_is_positive_finite(bpm) and _is_positive_finite(seconds)):
        print(json.dumps({"status": "error", "reason": "invalid_args"}))
        return 2
    period_s = 60.0 / (bpm * 24.0)
    fd = None
    device_opened = False
    try:
        fd = os.open(device, os.O_RDWR | os.O_NONBLOCK)
        device_opened = True
    except OSError as exc:
        print(json.dumps({"status": "error", "reason": f"open_failed:{exc.errno}:{exc.strerror}"}))
        return 2
    sent_clocks = 0
    sent_notes = 0
    rx_bytes = 0
    disconnects = 0
    write_errors = 0
    jitter_us = []
    start = time.monotonic()
    next_tick = start
    end = start + seconds
    fatal_error = None
    try:
        while time.monotonic() < end:
            now = time.monotonic()
            if now >= next_tick:
                err_us = abs((now - next_tick) * 1e6)
                jitter_us.append(err_us)
                try:
                    write_all(fd, b"\xF8")
                    sent_clocks += 1
                    if burst_notes > 0 and sent_clocks % 6 == 0:
                        note = 36 + (sent_notes % 16)
                        write_all(fd, bytes([0x90, note, 100]))
                        write_all(fd, bytes([0x80, note, 0]))
                        sent_notes += 1
                    if sysex_bytes > 0 and sent_clocks % 24 == 0:
                        payload = bytes([0xF0, 0x7D]) + bytes([0x11] * sysex_bytes) + bytes([0xF7])
                        write_all(fd, payload)
                except OSError as exc:
                    if _is_real_disconnect(exc):
                        disconnects += 1
                        fatal_error = f"disconnect:{exc.errno}:{exc.strerror}"
                        break
                    write_errors += 1
                    fatal_error = f"write_error:{exc.errno}:{exc.strerror}"
                    break
                except TimeoutError as exc:
                    write_errors += 1
                    fatal_error = f"write_timeout:{exc}"
                    break
                next_tick += period_s
            wait_s = min(0.002, max(0.0, next_tick - time.monotonic()))
            r, _, _ = select.select([fd], [], [], wait_s)
            if r:
                try:
                    data = os.read(fd, 256)
                    rx_bytes += len(data)
                except OSError as exc:
                    if _is_retry(exc):
                        continue
                    if _is_real_disconnect(exc):
                        disconnects += 1
                        fatal_error = f"disconnect:{exc.errno}:{exc.strerror}"
                        break
                    write_errors += 1
                    fatal_error = f"read_error:{exc.errno}:{exc.strerror}"
                    break
    finally:
        if device_opened and fd is not None:
            try:
                write_all(fd, all_notes_off_payload(), timeout_s=0.2)
            except Exception:
                pass
        if fd is not None:
            try:
                os.close(fd)
            except OSError:
                pass
    stats = compute_jitter_stats(jitter_us)
    status = "pass"
    if disconnects > 0 or write_errors > 0 or fatal_error is not None:
        status = "fail"
    elif sent_clocks <= 0:
        status = "fail"
        fatal_error = "no_clocks_sent"
    elif stats["p99_us"] > 500.0:
        status = "warn"
    out = {
        "status": status,
        "device": device,
        "bpm": bpm,
        "seconds": seconds,
        "sent_clocks": sent_clocks,
        "sent_notes": sent_notes,
        "rx_bytes": rx_bytes,
        "disconnects": disconnects,
        "write_errors": write_errors,
        "jitter": stats,
    }
    if fatal_error is not None:
        out["error"] = fatal_error
    print(json.dumps(out))
    return status_exit_code(status)


def main():
    p = argparse.ArgumentParser(description="No-DAW USB-B MIDI stress & jitter tool for SP-16")
    p.add_argument("--list", action="store_true", help="List detected ALSA RawMIDI devices")
    p.add_argument("--self-test", action="store_true", help="Run offline unit self-test")
    p.add_argument("--device", default="", help="RawMIDI device path (e.g. /dev/snd/midiC1D0)")
    p.add_argument("--bpm", default=128.0)
    p.add_argument("--seconds", default=10.0)
    p.add_argument("--burst-notes", type=int, default=1)
    p.add_argument("--sysex-bytes", type=int, default=32)
    args = p.parse_args()
    bpm = _parse_positive_finite(args.bpm)
    seconds = _parse_positive_finite(args.seconds)
    if bpm is None or seconds is None:
        print(json.dumps({"status": "error", "reason": "invalid_args"}))
        return 2
    if args.self_test:
        return run_self_test()
    if args.list:
        print(json.dumps({"devices": discover_sp16_midi_devices()}))
        return 0
    if not args.device:
        devs = discover_sp16_midi_devices()
        if not devs:
            print(json.dumps({"status": "error", "reason": "no_sp16_rawmidi_device_found"}))
            return 2
        args.device = devs[0]["device"]
    return run_live(args.device, bpm, seconds, args.burst_notes, args.sysex_bytes)


if __name__ == "__main__":
    sys.exit(main())
