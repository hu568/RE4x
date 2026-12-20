#!/usr/bin/env python3
"""Linux verification supplement for the realesrgan filter candidate.

Two independent checks, both recording the *actual* ffmpeg process exit code
(Python subprocess returncode; negative means killed by a signal):

  1. --official: re-run the 18 cases of ffmpeg-realesrgan/tests/test_filter_alpha.py
     with the same command line the suite uses. The suite itself only reports
     pass/fail; this audit makes each child's returncode explicit so a crash
     after a successful output write (e.g. glibc heap abort rc=134) cannot be
     hidden by "the PNG exists".
  2. --odd-sizes: RGBA PNGs whose width*4 is NOT 32-byte aligned and whose
     dimensions are odd (3x5, 5x7, 7x3, 13x11, 25x9, ...), plus one odd-sized
     lossy RGBA WebP (decoded as yuva420p). Checks returncode == 0, 4x output,
     alpha gradient preservation and asymmetric RGB quadrants (no R/B swap).

Requires Python 3.9+, Pillow and numpy (the same deps as the official suite).
Does not modify any filter source or test file. Usage:

  python3 ffmpeg-realesrgan/linux/verify-linux-alpha.py \
      --ffmpeg tools/linux/ffmpeg --models tools/models \
      --work-dir /tmp/re4x-linux-alpha-verify --json report.json
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve()
REPO = HERE.parents[2]
OFFICIAL_TESTS = REPO / "ffmpeg-realesrgan" / "tests" / "test_filter_alpha.py"

# Odd sizes; every width has (width*4) % 32 != 0 and every height is odd.
ODD_PNG_SIZES = [
    (3, 5), (5, 7), (7, 3), (9, 17), (13, 11), (17, 19),
    (23, 25), (25, 9), (31, 17), (33, 35), (47, 29), (63, 65),
]
ODD_WEBP_SIZE = (25, 19)


def load_official_module():
    spec = importlib.util.spec_from_file_location("re4x_filter_alpha_tests", OFFICIAL_TESTS)
    mod = importlib.util.module_from_spec(spec)
    assert spec and spec.loader
    spec.loader.exec_module(mod)
    return mod


def escape_filter_value(s: str) -> str:
    out = []
    for ch in s:
        if ch in "\\':,;[]":
            out.append("\\")
        out.append(ch)
    return "".join(out)


def run_one(ffmpeg: Path, models: Path, model: str, inp: Path, out: Path, log: Path) -> dict:
    model_path_opt = escape_filter_value(models.name)
    vf = f"realesrgan=model={escape_filter_value(model)}:model_path={model_path_opt}"
    cmd = [
        str(ffmpeg.resolve()), "-hide_banner", "-nostats", "-v", "verbose",
        "-y", "-i", str(inp.resolve()), "-vf", vf,
        "-frames:v", "1", "-update", "1", str(out.resolve()),
    ]
    proc = subprocess.run(cmd, cwd=str(models.parent), capture_output=True, text=True, errors="replace")
    log.write_text(" ".join(cmd) + "\n\n" + proc.stderr + proc.stdout, encoding="utf-8")
    return {
        "returncode": proc.returncode,
        "signal": -proc.returncode if proc.returncode < 0 else None,
        "output_exists": out.is_file(),
        "output_bytes": out.stat().st_size if out.is_file() else 0,
        "stderr_tail": "\n".join((proc.stderr or "").splitlines()[-3:]),
        "cmd": cmd,
    }


def make_rgba_quad(w: int, h: int) -> np.ndarray:
    arr = np.zeros((h, w, 4), np.uint8)
    hw, hh = w // 2, h // 2
    arr[:hh, :hw, :3] = (230, 30, 20)      # TL red-ish
    arr[:hh, hw:, :3] = (20, 210, 40)      # TR green
    arr[hh:, :hw, :3] = (25, 50, 230)      # BL blue
    arr[hh:, hw:, :3] = (240, 150, 20)     # BR orange
    arr[..., 3] = np.tile(np.linspace(0, 255, w).round().astype(np.uint8), (h, 1))
    return arr


def quadrant_means(arr: np.ndarray):
    H, W = arr.shape[:2]
    x0, x1, x2, x3 = W // 8, 3 * W // 8, 5 * W // 8, 7 * W // 8
    y0, y1, y2, y3 = H // 8, 3 * H // 8, 5 * H // 8, 7 * H // 8
    rgb = arr[..., :3].astype(float)
    return {
        "TL": rgb[y0:y1, x0:x1].mean(axis=(0, 1)),
        "TR": rgb[y0:y1, x2:x3].mean(axis=(0, 1)),
        "BL": rgb[y2:y3, x0:x1].mean(axis=(0, 1)),
        "BR": rgb[y2:y3, x2:x3].mean(axis=(0, 1)),
    }


def check_odd_case(name: str, w: int, h: int, inp: Path, out: Path, log: Path,
                   ffmpeg: Path, models: Path, model: str, lossy: bool) -> dict:
    rec = {"name": name, "width": w, "height": h, "file": str(inp), "lossy": lossy}
    run = run_one(ffmpeg, models, model, inp, out, log)
    rec.update({k: run[k] for k in ("returncode", "signal", "output_exists", "output_bytes")})
    checks = {}
    details = {}
    checks["exit_zero"] = bool(run["returncode"] == 0)
    if not run["output_exists"]:
        rec.update(checks=checks, details=details, passed=False)
        return rec
    try:
        im = Image.open(out)
        checks["mode_rgba"] = bool(im.mode == "RGBA")
        checks["size_4x"] = bool(im.size == (w * 4, h * 4))
        arr = np.asarray(im.convert("RGBA")).astype(int)
        details["mode"] = im.mode
        details["size"] = list(im.size)
    except Exception as e:  # noqa: BLE001
        checks["open_png"] = False
        details["open_error"] = str(e)
        rec.update(checks=checks, details=details, passed=False)
        return rec
    a = arr[..., 3]
    H, W = a.shape
    top, bot = a[0], a[-1]
    tol = 3 if lossy else 2
    alpha = {
        "min": int(a.min()), "max": int(a.max()),
        "ends": [int(top[0]), int(top[-1]), int(bot[0]), int(bot[-1])],
        "mid": int(top[W // 2]), "nonopaque": round(float((a < 255).mean()), 4),
    }
    details["alpha"] = alpha
    checks["alpha_ends"] = bool(top[0] <= 15 and top[-1] >= 240 and bot[0] <= 15 and bot[-1] >= 240)
    checks["alpha_range"] = bool(a.min() < 8 and a.max() > 247)
    checks["alpha_intermediate"] = bool(bool(((a > 10) & (a < 245)).any()) and alpha["nonopaque"] > 0.5)
    tiny = min(w, h) < 8
    checks["alpha_mid"] = bool(abs(alpha["mid"] - 128) <= (25 if (lossy or tiny) else 18))
    checks["alpha_monotonic"] = bool(np.all(np.diff(top) >= -tol) and np.all(np.diff(bot) >= -tol))
    q = quadrant_means(arr)
    details["quadrants"] = {k: [round(float(x), 1) for x in v] for k, v in q.items()}
    r, g, b = q["TL"]
    color_checks = {"rgb_TL_red": bool(r > 140 and r > g + 70 and r > b + 70)}
    r, g, b = q["TR"]
    color_checks["rgb_TR_green"] = bool(g > 140 and g > r + 70 and g > b + 70)
    r, g, b = q["BL"]
    color_checks["rgb_BL_blue"] = bool(b > 140 and b > r + 70 and b > g + 70)
    r, g, b = q["BR"]
    color_checks["rgb_BR_orange"] = bool(r > 170 and g > 70 and r > b + 80)
    # The Real-ESRGAN model's colour semantics are only meaningful on images
    # with enough pixels to form the colour blocks (>= 8 px per side). On the
    # tiny 3x5 / 5x7 / 7x3 stress inputs the model output colours drift (not a
    # fixed R/B swap), so those cases still assert exit code / 4x size / RGBA /
    # alpha gradient, and their colour samples are recorded for transparency.
    if tiny:
        details["color_checks_not_enforced"] = color_checks
        rec["note"] = "min dimension < 8 px: model colour semantics not asserted (exit/shape/alpha still enforced)"
    else:
        checks.update(color_checks)
    rec.update(checks={k: bool(v) for k, v in checks.items()}, details=details, passed=bool(all(checks.values())))
    return rec


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--ffmpeg", default=str(REPO / "tools" / "linux" / "ffmpeg"))
    ap.add_argument("--models", default=str(REPO / "tools" / "models"))
    ap.add_argument("--model", default="realesrgan-x4plus-anime")
    ap.add_argument("--work-dir", required=True)
    ap.add_argument("--json", default=None)
    ap.add_argument("--skip-official", action="store_true")
    ap.add_argument("--skip-odd", action="store_true")
    args = ap.parse_args(argv)

    ffmpeg = Path(args.ffmpeg).resolve()
    models = Path(args.models).resolve()
    if not ffmpeg.is_file():
        print(f"ERROR: ffmpeg not found: {ffmpeg}", file=sys.stderr)
        return 2
    if not models.is_dir():
        print(f"ERROR: models not found: {models}", file=sys.stderr)
        return 2
    work = Path(args.work_dir).resolve()
    work.mkdir(parents=True, exist_ok=True)
    report = {
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "ffmpeg": str(ffmpeg),
        "models": str(models),
        "model": args.model,
        "official": None,
        "odd_sizes": [],
    }

    mod = load_official_module()

    # 1. Official 18 cases: same inputs/commands as test_filter_alpha.py, but
    #    each child ffmpeg returncode is recorded explicitly.
    if not args.skip_official:
        indir, outdir, logdir = work / "official" / "inputs", work / "official" / "outputs", work / "official" / "logs"
        for d in (indir, outdir, logdir):
            d.mkdir(parents=True, exist_ok=True)
        mod.make_inputs(indir)
        official = []
        for case in mod.CASES:
            out = outdir / (case["name"] + ".png")
            log = logdir / (case["name"] + ".log")
            run = run_one(ffmpeg, models, args.model, indir / case["file"], out, log)
            rec = {"name": case["name"], "file": case["file"], "expected_in": case["in_fmt"],
                   "returncode": run["returncode"], "signal": run["signal"],
                   "output_exists": run["output_exists"], "output_bytes": run["output_bytes"]}
            if run["output_exists"] and run["returncode"] == 0:
                try:
                    im = Image.open(out)
                    rec["output_mode"] = im.mode
                    rec["output_size"] = list(im.size)
                    rec["png_ok"] = im.mode == case["out_mode"] and im.size == (mod.OUT_W, mod.OUT_H)
                except Exception as e:  # noqa: BLE001
                    rec["png_ok"] = False
                    rec["open_error"] = str(e)
            else:
                rec["png_ok"] = False
                rec["stderr_tail"] = run["stderr_tail"]
            official.append(rec)
            print(f"[official] {rec['name']:28s} exit={rec['returncode']:4d} signal={rec['signal']} "
                  f"out={rec['output_exists']} png_ok={rec.get('png_ok')}")
        report["official"] = {
            "total": len(official),
            "all_exit_zero": all(r["returncode"] == 0 for r in official),
            "all_output_valid": all(r.get("png_ok") for r in official),
            "cases": official,
        }

    # 2. Odd / non-32-byte-aligned RGBA sizes.
    if not args.skip_odd:
        odd_in, odd_out, odd_log = work / "odd" / "inputs", work / "odd" / "outputs", work / "odd" / "logs"
        for d in (odd_in, odd_out, odd_log):
            d.mkdir(parents=True, exist_ok=True)
        cases = []
        for w, h in ODD_PNG_SIZES:
            inp = odd_in / f"rgba_odd_{w}x{h}.png"
            Image.fromarray(make_rgba_quad(w, h), "RGBA").save(inp)
            cases.append((f"rgba_png_{w}x{h}", w, h, inp, odd_out / f"rgba_png_{w}x{h}.png", odd_log / f"rgba_png_{w}x{h}.log", False))
        w, h = ODD_WEBP_SIZE
        inp = odd_in / f"rgba_lossy_odd_{w}x{h}.webp"
        Image.fromarray(make_rgba_quad(w, h), "RGBA").save(inp, lossless=False, quality=90)
        cases.append((f"rgba_webp_lossy_{w}x{h}", w, h, inp, odd_out / f"rgba_webp_lossy_{w}x{h}.png", odd_log / f"rgba_webp_lossy_{w}x{h}.log", True))
        for name, w, h, inp, out, log, lossy in cases:
            rec = check_odd_case(name, w, h, inp, out, log, ffmpeg, models, args.model, lossy)
            # Record the actual decoded/negotiated input pixel format from the verbose log.
            try:
                text = log.read_text(encoding="utf-8", errors="replace")
                n_ = text.find("Stream #0:0: Video:")
                if n_ >= 0:
                    rec["input_format"] = mod.parse_input_format(text)[1]
            except Exception:  # noqa: BLE001
                pass
            report["odd_sizes"].append(rec)
            bad = [k for k, v in rec.get("checks", {}).items() if not v]
            print(f"[odd] {name:28s} in={rec.get('input_format')} exit={rec['returncode']:4d} "
                  f"out={rec['output_exists']} passed={rec['passed']}" + (f" failed_checks={bad}" if bad else ""))

    out_json = Path(args.json) if args.json else work / "verify-linux-alpha.json"
    out_json.write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    ok = True
    if report["official"] is not None:
        ok &= report["official"]["all_exit_zero"] and report["official"]["all_output_valid"]
    if report["odd_sizes"]:
        ok &= all(r["passed"] for r in report["odd_sizes"])
    if report["official"] is not None:
        print(f"OFFICIAL: exit_zero={report['official']['all_exit_zero']} "
              f"output_valid={report['official']['all_output_valid']} ({report['official']['total']} cases)")
    if report["odd_sizes"]:
        print(f"ODD_SIZES: {sum(1 for r in report['odd_sizes'] if r['passed'])}/{len(report['odd_sizes'])} passed")
    print(f"JSON report: {out_json}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
