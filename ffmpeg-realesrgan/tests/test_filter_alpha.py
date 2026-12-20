#!/usr/bin/env python3
"""Regression tests for the realesrgan FFmpeg filter: alpha + pixel formats.

Scope: ffmpeg-realesrgan/tests.  Generates all test images itself (Pillow +
numpy; the 16-bit PNGs are written with the stdlib only), runs the realesrgan
filter through the given FFmpeg binary, and checks:

  * RGBA/LA/BGRA/ARGB/YUVA/16-bit RGBA alpha is preserved and upscaled 4x
    (the standalone engine's RGB model + separate GPU bicubic alpha path);
  * asymmetric RGB colors survive unchanged (catches R/B channel swaps on
    non-Windows builds, where the engine's shaders expect RGB/RGBA);
  * special pixel formats (BMP/TIFF/WebP/JPEG/palette/gray/16-bit) negotiate
    and convert as documented.

If --baseline-engine points at the old standalone realesrgan-ncnn-vulkan
binary, its PNG output is generated for every case and compared pixel-wise.

Usage (from the repository root):
  python ffmpeg-realesrgan/tests/test_filter_alpha.py \
      --ffmpeg tools/ffmpeg.exe --models tools/models \
      [--baseline-engine tools/realesrgan-ncnn-vulkan.exe] \
      [--model realesrgan-x4plus-anime] [--json report.json] [--keep]

On Linux:
  python3 ffmpeg-realesrgan/tests/test_filter_alpha.py \
      --ffmpeg /path/to/ffmpeg --models /path/to/tools/models

Requires Python 3.9+, Pillow and numpy.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from datetime import datetime, timezone
from pathlib import Path

import numpy as np
from PIL import Image

W = H = 24
SCALE = 4
OUT_W = W * SCALE
OUT_H = H * SCALE

# ---------------------------------------------------------------------------
# Synthetic inputs
# ---------------------------------------------------------------------------

def _chunk(tag: bytes, data: bytes) -> bytes:
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)


def write_png16(path: Path, arr: np.ndarray, color_type: int) -> None:
    """Write a 16-bit PNG (color_type 0=gray, 2=RGB, 6=RGBA) with stdlib only."""
    h, w = arr.shape[:2]
    be = arr.astype(">u2")
    raw = b"".join(b"\x00" + be[y].tobytes() for y in range(h))
    png = (b"\x89PNG\r\n\x1a\n"
           + _chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 16, color_type, 0, 0, 0))
           + _chunk(b"IDAT", zlib.compress(raw, 9))
           + _chunk(b"IEND", b""))
    path.write_bytes(png)


def make_inputs(indir: Path) -> None:
    indir.mkdir(parents=True, exist_ok=True)
    rgb = np.zeros((H, W, 3), np.uint8)
    rgb[:H // 2, :W // 2] = (230, 30, 20)     # red-ish TL
    rgb[:H // 2, W // 2:] = (20, 210, 40)     # green TR
    rgb[H // 2:, :W // 2] = (25, 50, 230)     # blue BL
    rgb[H // 2:, W // 2:] = (240, 150, 20)    # orange BR

    rgba = np.zeros((H, W, 4), np.uint8)
    rgba[..., :3] = rgb
    alpha_grad = np.tile(np.linspace(0, 255, W).astype(np.uint8), (H, 1))
    rgba[..., 3] = alpha_grad

    checker = rgba.copy()
    yy, xx = np.indices((H, W))
    checker[..., 3] = (((yy + xx) // 8) % 2 * 255).astype(np.uint8)

    la = np.zeros((H, W, 2), np.uint8)
    la[..., 0] = np.tile(np.linspace(10, 240, W).astype(np.uint8), (H, 1))
    la[..., 1] = np.tile(np.linspace(255, 0, W).astype(np.uint8), (H, 1))

    gray8 = np.tile(np.linspace(0, 255, W).astype(np.uint8), (H, 1))

    Image.fromarray(rgb).save(indir / "rgb_asym.png")
    Image.fromarray(rgba, "RGBA").save(indir / "rgba_asym.png")
    Image.fromarray(checker, "RGBA").save(indir / "rgba_checker.png")
    Image.fromarray(la, "LA").save(indir / "la_gradient.png")
    Image.fromarray(gray8).save(indir / "gray.png")

    # palette, opaque and with a transparent palette entry
    p = Image.fromarray(rgba, "RGBA").convert("P", palette=Image.ADAPTIVE, colors=64)
    p.save(indir / "palette.png")
    p.save(indir / "palette_trns.png", transparency=0)

    # 16-bit PNGs (full-range 16-bit samples)
    write_png16(indir / "rgb16.png", rgb.astype(np.uint16) * 257, 2)
    write_png16(indir / "rgba16.png", rgba.astype(np.uint16) * 257, 6)
    gray16 = np.tile(np.linspace(0, 65535, W).astype(np.uint16), (H, 1))
    write_png16(indir / "gray16.png", gray16, 0)

    # BMP / TIFF / WebP / JPEG
    Image.fromarray(rgb).save(indir / "rgb.bmp")
    Image.fromarray(rgba, "RGBA").save(indir / "rgba.bmp")
    Image.fromarray(rgb).save(indir / "rgb.tiff")
    Image.fromarray(rgba, "RGBA").save(indir / "rgba.tiff")
    Image.fromarray(rgb).save(indir / "rgb.webp", lossless=True)
    Image.fromarray(rgba, "RGBA").save(indir / "rgba.webp", lossless=True)
    Image.fromarray(rgba, "RGBA").save(indir / "rgba_lossy.webp", lossless=False, quality=90)
    Image.fromarray(rgb).save(indir / "rgb.jpg", quality=95)


# ---------------------------------------------------------------------------
# Case table
# ---------------------------------------------------------------------------
# alpha: opaque | rgba_gradient | la_gradient | checker | rgba_gradient_lossy
# color: quad (asymmetric RGB quadrants) | gray | none
# baseline: key into BASELINE_RULES (None = no standalone-engine baseline)
CASES = [
    dict(name="png_rgb24", file="rgb_asym.png", in_fmt="rgb24", out_mode="RGB",
         alpha="opaque", color="quad", baseline="rgb"),
    dict(name="png_rgba_gradient", file="rgba_asym.png", in_fmt="rgba", out_mode="RGBA",
         alpha="rgba_gradient", color="quad", baseline="alpha"),
    dict(name="png_rgba_checker", file="rgba_checker.png", in_fmt="rgba", out_mode="RGBA",
         alpha="checker", color="quad", baseline="alpha"),
    dict(name="png_la_gray_alpha", file="la_gradient.png", in_fmt="ya8", out_mode="RGBA",
         alpha="la_gradient", color="gray", baseline="alpha"),
    dict(name="bmp_bgr24", file="rgb.bmp", in_fmt="bgr24", out_mode="RGB",
         alpha="opaque", color="quad", baseline="rgb"),
    dict(name="bmp_bgra", file="rgba.bmp", in_fmt="bgra", out_mode="RGBA",
         alpha="rgba_gradient", color="quad", baseline="rgb_only"),
    dict(name="tiff_rgb24", file="rgb.tiff", in_fmt="rgb24", out_mode="RGB",
         alpha="opaque", color="quad", baseline="rgb"),
    dict(name="tiff_rgba", file="rgba.tiff", in_fmt="rgba", out_mode="RGBA",
         alpha="rgba_gradient", color="quad", baseline="alpha"),
    dict(name="webp_argb_opaque", file="rgb.webp", in_fmt="argb", out_mode="RGBA",
         alpha="opaque", color="quad", baseline="rgb"),
    dict(name="webp_argb_lossless_alpha", file="rgba.webp", in_fmt="argb", out_mode="RGBA",
         alpha="rgba_gradient", color="quad", baseline="alpha"),
    dict(name="webp_yuva420p_lossy_alpha", file="rgba_lossy.webp", in_fmt="yuva420p", out_mode="RGBA",
         alpha="rgba_gradient_lossy", color="quad", baseline="lossy"),
    dict(name="png_rgb48be", file="rgb16.png", in_fmt="rgb48be", out_mode="RGB",
         alpha="opaque", color="quad", baseline="16bit"),
    dict(name="png_rgba64be", file="rgba16.png", in_fmt="rgba64be", out_mode="RGBA",
         alpha="rgba_gradient", color="quad", baseline="16bit_rgba"),
    dict(name="png_gray8", file="gray.png", in_fmt="gray", out_mode="L",
         alpha="opaque", color="none", baseline="gray"),
    dict(name="png_gray16be", file="gray16.png", in_fmt="gray16be", out_mode="L",
         alpha="opaque", color="none", baseline="gray"),
    dict(name="png_pal8", file="palette.png", in_fmt="pal8", out_mode="RGB",
         alpha="opaque", color="quad", baseline="rgb"),
    dict(name="png_pal8_trns", file="palette_trns.png", in_fmt="pal8", out_mode="RGB",
         alpha="opaque", color="quad", baseline="rgb"),
    dict(name="jpeg_yuvj420p", file="rgb.jpg", in_fmt="yuvj420p", out_mode="RGB",
         alpha="opaque", color="quad", baseline="jpeg"),
]

# Tolerances when comparing against the old standalone engine binary.
# alpha_max/rgb_max/rgb_mean are maximum allowed absolute differences.
BASELINE_RULES = {
    "alpha":       dict(alpha_max=1, rgb_max=8, rgb_mean=1.5),
    "rgb":         dict(alpha_max=0, rgb_max=8, rgb_mean=1.5),
    "rgb_only":    dict(alpha="skip", rgb_max=10, rgb_mean=2.0,
                        note="old standalone engine (WIC) dropped alpha for this input; new filter preserves it"),
    "lossy":       dict(alpha_max=2, rgb_mean=10.0, rgb_max=None,
                        note="lossy WebP: FFmpeg decodes to yuva420p, old engine via libwebp; YUV->RGB differs"),
    "16bit":       dict(alpha_max=0, rgb_max=10, rgb_mean=2.0),
    "16bit_rgba":  dict(alpha="skip", rgb_max=10, rgb_mean=2.0,
                        note="old standalone engine (WIC) dropped alpha for 16-bit RGBA PNG; new filter keeps it"),
    "gray":        dict(alpha_max=0, rgb_max=10, rgb_mean=2.0),
    "jpeg":        dict(alpha_max=0, rgb_mean=6.0, rgb_max=None,
                        note="JPEG decoder (FFmpeg vs WIC) rounding differs"),
}


def escape_filter_value(s: str) -> str:
    out = []
    for ch in s:
        if ch in "\\':,;[]":
            out.append("\\")
        out.append(ch)
    return "".join(out)


def parse_input_format(log_text: str):
    m = re.search(r"Stream #0:0: Video: ([^\r\n]+)", log_text)
    if not m:
        return None, None
    desc = m.group(1).strip()
    # "png, 1 reference frame, rgba(pc, ...), 24x24, ..." or "mjpeg, 1 reference frame, yuvj420p(...)"
    parts = [p.strip() for p in desc.split(",")]
    decoder = parts[0]
    fmt = None
    for p in parts[1:]:
        if p.startswith("1 reference frame"):
            continue
        if p and p[0].isalpha() and not p.startswith("25 fps") and not p.startswith("SAR"):
            m2 = re.match(r"([A-Za-z0-9_]+)", p)
            if m2:
                fmt = m2.group(1)
                break
    return decoder, fmt


# ---------------------------------------------------------------------------
# Checks
# ---------------------------------------------------------------------------

class CaseResult:
    def __init__(self, name):
        self.name = name
        self.checks = []
        self.baseline = None
        self.input_format = None
        self.output_mode = None
        self.error = None

    def check(self, label, ok, detail=""):
        self.checks.append(dict(label=label, ok=bool(ok), detail=detail))
        return bool(ok)

    @property
    def passed(self):
        return self.error is None and bool(self.checks) and all(c["ok"] for c in self.checks)


def check_quadrants(res, arr, label="rgb_quadrants"):
    px = {
        "TL": arr[OUT_H // 4, OUT_W // 4, :3].astype(int).tolist(),
        "TR": arr[OUT_H // 4, 3 * OUT_W // 4, :3].astype(int).tolist(),
        "BL": arr[3 * OUT_H // 4, OUT_W // 4, :3].astype(int).tolist(),
        "BR": arr[3 * OUT_H // 4, 3 * OUT_W // 4, :3].astype(int).tolist(),
    }
    ok = True
    details = []
    r, g, b = px["TL"]
    ok &= r > 150 and r > g + 100 and r > b + 100
    details.append(f"TL(red)={px['TL']}")
    r, g, b = px["TR"]
    ok &= g > 150 and g > r + 100 and g > b + 100
    details.append(f"TR(green)={px['TR']}")
    r, g, b = px["BL"]
    ok &= b > 150 and b > r + 100 and b > g + 100
    details.append(f"BL(blue)={px['BL']}")
    r, g, b = px["BR"]
    ok &= r > 180 and g > 80 and r > b + 100
    details.append(f"BR(orange)={px['BR']}")
    return res.check(label, ok, " ".join(details))


def check_alpha(res, kind, arr):
    a = arr[..., 3].astype(int)
    H_, W_ = a.shape
    if kind == "opaque":
        ok = bool(a.min() == 255 and a.max() == 255)
        return res.check("alpha_opaque", ok, f"alpha range [{a.min()}..{a.max()}]")
    if kind in ("rgba_gradient", "rgba_gradient_lossy"):
        mid_tol = 15 if kind.endswith("lossy") else 12
        row_top = a[0]
        row_bot = a[-1]
        ok = True
        ends = (row_top[0], row_top[-1], row_bot[0], row_bot[-1])
        ok &= row_top[0] <= 6 and row_top[-1] >= 249 and row_bot[0] <= 6 and row_bot[-1] >= 249
        monotonic = bool(np.all(np.diff(row_top) >= -1) and np.all(np.diff(row_bot) >= -1))
        ok &= monotonic
        mid = int(row_top[W_ // 2])
        ok &= abs(mid - 128) <= mid_tol
        frac = float((a < 255).mean())
        ok &= 0.5 < frac < 1.0
        return res.check("alpha_gradient", ok,
                         f"ends(tl,tr,bl,br)={ends} mid={mid} monotonic={monotonic} nonopaque={frac:.1%} range[{a.min()}..{a.max()}]")
    if kind == "la_gradient":
        row_top = a[0]
        ok = True
        ok &= row_top[0] >= 249 and row_top[-1] <= 6
        monotonic = bool(np.all(np.diff(row_top) <= 1))
        ok &= monotonic
        mid = int(row_top[W_ // 2])
        ok &= abs(mid - 128) <= 12
        frac = float((a < 255).mean())
        ok &= 0.5 < frac < 1.0
        return res.check("alpha_gradient", ok,
                         f"left={row_top[0]} right={row_top[-1]} mid={mid} monotonic={monotonic} nonopaque={frac:.1%} range[{a.min()}..{a.max()}]")
    if kind == "checker":
        has0 = bool((a == 0).any())
        has255 = bool((a == 255).any())
        hasmid = bool(((a > 0) & (a < 255)).any())
        frac = float((a < 255).mean())
        ok = has0 and has255 and hasmid and 0.3 < frac < 0.95
        return res.check("alpha_checker", ok,
                         f"has0={has0} has255={has255} intermediate={hasmid} nonopaque={frac:.1%} range[{a.min()}..{a.max()}]")
    raise ValueError(kind)


def check_gray(res, arr):
    px = [arr[OUT_H // 4, OUT_W // 4, :3], arr[3 * OUT_H // 4, 3 * OUT_W // 4, :3]]
    ok = all(int(p.max()) - int(p.min()) <= 6 for p in px)
    return res.check("grayscale", ok, "samples=" + " ".join(str(p.astype(int).tolist()) for p in px))


# ---------------------------------------------------------------------------
# Runner
# ---------------------------------------------------------------------------

def run_ffmpeg(case, args, inputs_dir, outputs_dir, logs_dir, work_cwd):
    inp = inputs_dir / case["file"]
    out = outputs_dir / (case["name"] + ".png")
    log = logs_dir / (case["name"] + ".log")
    model_path_opt = escape_filter_value(Path(args.models).resolve().name)
    vf = f"realesrgan=model={escape_filter_value(args.model)}:model_path={model_path_opt}"
    cmd = [str(Path(args.ffmpeg).resolve()), "-hide_banner", "-nostats", "-v", "verbose",
           "-y", "-i", str(inp.resolve()), "-vf", vf, "-frames:v", "1", "-update", "1", str(out.resolve())]
    proc = subprocess.run(cmd, cwd=str(work_cwd), capture_output=True, text=True, errors="replace")
    log.write_text(" ".join(cmd) + "\n\n" + proc.stderr + proc.stdout, encoding="utf-8")
    return proc.returncode, out, log, proc


def run_baseline(engine, inp, out, models, model, cwd):
    cmd = [str(Path(engine).resolve()), "-i", str(inp.resolve()), "-o", str(out.resolve()),
           "-s", str(SCALE), "-n", model, "-m", str(Path(models).resolve()), "-f", "png"]
    proc = subprocess.run(cmd, cwd=str(cwd), capture_output=True, text=True, errors="replace")
    out.with_suffix(".log").write_text(" ".join(cmd) + "\n\n" + proc.stderr + proc.stdout, encoding="utf-8")
    return proc.returncode, out


def compare_baseline(res, kind, arr_new, old_png):
    rule = BASELINE_RULES[kind]
    im_old = Image.open(old_png)
    arr_old = np.array(im_old.convert("RGBA")).astype(int)
    arr_new_i = arr_new.astype(int)
    info = dict(rule=kind, old_mode=im_old.mode, old_shape=list(arr_old.shape))
    if arr_old.shape[:2] != arr_new_i.shape[:2]:
        res.check("baseline_size", False, f"old {arr_old.shape} vs new {arr_new_i.shape}")
        return info
    d_rgb = np.abs(arr_old[..., :3] - arr_new_i[..., :3])
    d_a = np.abs(arr_old[..., 3] - arr_new_i[..., 3])
    info.update(old_nonopaque_px=int((arr_old[..., 3] < 255).sum()),
                new_nonopaque_px=int((arr_new_i[..., 3] < 255).sum()),
                rgb_max=int(d_rgb.max()), rgb_mean=round(float(d_rgb.mean()), 4))
    ok = True
    if "rgb_max" in rule and rule["rgb_max"] is not None:
        ok &= info["rgb_max"] <= rule["rgb_max"]
    if "rgb_mean" in rule:
        ok &= info["rgb_mean"] <= rule["rgb_mean"]
    if rule.get("alpha") != "skip":
        info["alpha_max"] = int(d_a.max())
        info["alpha_mean"] = round(float(d_a.mean()), 4)
        ok &= info["alpha_max"] <= rule.get("alpha_max", 0)
    else:
        info["alpha"] = "not comparable - old engine output has no alpha channel for this input"
    if rule.get("note"):
        info["note"] = rule["note"]
    res.check("baseline_parity", ok, json.dumps(info, ensure_ascii=False))
    return info


def main(argv=None) -> int:
    repo = Path(__file__).resolve().parents[2]
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--ffmpeg", default=os.environ.get("RE4X_FFMPEG", str(repo / "tools" / "ffmpeg.exe")),
                    help="ffmpeg binary containing the realesrgan filter (default: <repo>/tools/ffmpeg.exe)")
    ap.add_argument("--models", default=str(repo / "tools" / "models"),
                    help="directory with model .param/.bin (default: <repo>/tools/models)")
    ap.add_argument("--model", default="realesrgan-x4plus-anime", help="model base name")
    ap.add_argument("--baseline-engine", default=None,
                    help="optional path to the old standalone realesrgan-ncnn-vulkan executable")
    ap.add_argument("--work-dir", default=None, help="directory for generated inputs, outputs and logs")
    ap.add_argument("--keep", action="store_true", help="keep the temporary work directory")
    ap.add_argument("--json", default=None, help="write a machine-readable JSON report to this path")
    args = ap.parse_args(argv)

    ffmpeg = Path(args.ffmpeg)
    if not ffmpeg.is_absolute():
        ffmpeg = (Path.cwd() / ffmpeg)
    models = Path(args.models).resolve()
    if not ffmpeg.exists():
        print(f"ERROR: ffmpeg not found: {ffmpeg}", file=sys.stderr)
        return 2
    if not models.is_dir():
        print(f"ERROR: models directory not found: {models}", file=sys.stderr)
        return 2
    args.ffmpeg = str(ffmpeg)
    args.models = str(models)

    filters_proc = subprocess.run([str(ffmpeg), "-hide_banner", "-filters"], capture_output=True, text=True, errors="replace")
    if " realesrgan " not in filters_proc.stdout and "realesrgan" not in filters_proc.stdout:
        print("ERROR: the given ffmpeg has no realesrgan filter:\n" + filters_proc.stdout[:800], file=sys.stderr)
        return 2
    version_proc = subprocess.run([str(ffmpeg), "-hide_banner", "-version"], capture_output=True, text=True, errors="replace")
    ffmpeg_version = (version_proc.stdout.splitlines() or [""])[0]
    filters_line = next((ln.strip() for ln in filters_proc.stdout.splitlines() if "realesrgan" in ln), "")

    temp_ctx = None
    if args.work_dir:
        work = Path(args.work_dir).resolve()
        work.mkdir(parents=True, exist_ok=True)
    else:
        temp_ctx = tempfile.TemporaryDirectory(prefix="re4x-filter-alpha-")
        work = Path(temp_ctx.name)

    try:
        inputs_dir = work / "inputs"
        outputs_dir = work / "outputs"
        logs_dir = work / "logs"
        for d in (inputs_dir, outputs_dir, logs_dir):
            d.mkdir(parents=True, exist_ok=True)
        make_inputs(inputs_dir)

        results = []
        for case in CASES:
            res = CaseResult(case["name"])
            results.append(res)
            code, out, log, proc = run_ffmpeg(case, args, inputs_dir, outputs_dir, logs_dir, models.parent)
            log_text = log.read_text(encoding="utf-8", errors="replace")
            decoder, in_fmt = parse_input_format(log_text)
            res.input_format = in_fmt
            if code != 0 or not out.exists():
                res.error = f"ffmpeg exit {code}: " + " | ".join(
                    ln.strip() for ln in (proc.stderr or "").splitlines()[-4:])
                continue
            res.check("input_format", in_fmt == case["in_fmt"],
                      f"decoder={decoder} negotiated/decoded={in_fmt} expected={case['in_fmt']}")
            im = Image.open(out)
            arr = np.array(im.convert("RGBA"))
            res.output_mode = im.mode
            res.check("output_mode", im.mode == case["out_mode"],
                      f"mode={im.mode} expected={case['out_mode']}")
            res.check("output_size", im.size == (OUT_W, OUT_H), f"size={im.size} expected=({OUT_W},{OUT_H})")
            check_alpha(res, case["alpha"], arr)
            if case["color"] == "quad":
                check_quadrants(res, arr)
            elif case["color"] == "gray":
                check_gray(res, arr)

            if args.baseline_engine and case["baseline"]:
                old_png = outputs_dir / (case["name"] + ".old.png")
                bcode, _ = run_baseline(args.baseline_engine, inputs_dir / case["file"], old_png,
                                        models, args.model, models.parent)
                if bcode != 0 or not old_png.exists():
                    res.check("baseline_available", False, f"old engine exit {bcode}")
                else:
                    res.baseline = compare_baseline(res, case["baseline"], arr, old_png)

        passed = sum(1 for r in results if r.passed)
        print(f"ffmpeg : {ffmpeg}")
        print(f"version: {ffmpeg_version}")
        print(f"filter : {filters_line}")
        print(f"models : {models}  model={args.model}")
        print(f"workdir: {work}")
        print("-" * 100)
        for r in results:
            if r.error:
                print(f"[FAIL] {r.name}: {r.error}")
                continue
            status = "PASS" if r.passed else "FAIL"
            facts = []
            for c in r.checks:
                if c["label"] in ("alpha_gradient", "alpha_opaque", "alpha_checker", "rgb_quadrants", "grayscale"):
                    facts.append(f"{c['label']}={'ok' if c['ok'] else 'BAD'}")
                elif c["label"] == "baseline_parity":
                    b = r.baseline or {}
                    a = f"alpha_max={b.get('alpha_max')}" if "alpha_max" in b else "alpha=skip(old lacked alpha)"
                    facts.append(f"baseline({b.get('rule')}): {a} rgb_max={b.get('rgb_max')} rgb_mean={b.get('rgb_mean')}")
                elif not c["ok"]:
                    facts.append(f"{c['label']} FAILED: {c['detail']}")
            print(f"[{status}] {r.name:28s} in={r.input_format} out={r.output_mode:5s} " + "; ".join(facts))
            if not r.passed:
                for c in r.checks:
                    if not c["ok"]:
                        print(f"         -> {c['label']}: {c['detail']}")
        print("-" * 100)
        print(f"SUMMARY: {passed}/{len(results)} cases passed"
              + (f" (baseline engine: {args.baseline_engine})" if args.baseline_engine else " (no baseline engine given)"))

        report = dict(
            generated_at=datetime.now(timezone.utc).isoformat(),
            platform=sys.platform,
            python=sys.version.split()[0],
            ffmpeg=str(ffmpeg),
            ffmpeg_version=ffmpeg_version,
            filter_line=filters_line,
            models=str(models),
            model=args.model,
            baseline_engine=str(args.baseline_engine) if args.baseline_engine else None,
            passed=passed,
            total=len(results),
            cases=[dict(name=r.name, passed=r.passed, error=r.error, input_format=r.input_format,
                        output_mode=r.output_mode, checks=r.checks, baseline=r.baseline) for r in results],
        )
        if args.json:
            Path(args.json).write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
            print(f"JSON report: {args.json}")
        print(f"WORKDIR={work}")
        return 0 if passed == len(results) else 1
    finally:
        if temp_ctx is not None and not args.keep:
            temp_ctx.cleanup()


if __name__ == "__main__":
    sys.exit(main())
