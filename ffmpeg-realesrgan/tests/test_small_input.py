#!/usr/bin/env python3
"""Regression test for the realesrgan FFmpeg filter on degenerate / tiny /
threshold-sized inputs.

Focus: the upstream preprocess shader mirrors coordinates as
  (n-1) - |x-(n-1)|
which stays inside [0, n-1] only while the mirror border (prepadding) is
<= n-1. With the fixed prepadding (10 for the default models, 16 for spanv2)
any input narrower or shorter than prepadding+1 makes the reflected index run
negative; the model then reads out of bounds, 1x1 comes out completely black
and other sub-preprocessing sizes get colour-shifted. This behaviour is shared
byte-for-byte with the legacy standalone realesrgan-ncnn-vulkan engine, so it
is NOT a filter-only regression.

The filter now edge-replicates such inputs up to prepadding+1 per axis before
inference and crops the original region back out. This test pins that repair
and guards the normal fast path:

  * degenerate (1xN / Nx1 / 1x1) and sub-threshold inputs must exit 0, keep
    their exact 4x output size and must NOT be all black;
  * inputs at or above the threshold must be unchanged: with
    --reference-ffmpeg (the pre-fix binary) those cases are asserted
    BYTE-IDENTICAL to the reference;
  * model colour semantics on <8 px inputs are deliberately NOT asserted as
    pass/fail here -- only the legacy engine can vouch for them, so an
    optional --baseline-engine comparison is reported for threshold+ sizes
    and never used to flag tiny-input colour drift as a regression.

Requires Python 3.9+, Pillow and numpy. Run from the repository root.
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

import numpy as np
from PIL import Image

SCALE = 4
PREPADDING_DEFAULT = 10   # realesrgan-*, realesr-animevideov3-*
PREPADDING_SPANV2 = 16    # spanv2


def prepadding_for(model):
    return PREPADDING_SPANV2 if "spanv2" in model else PREPADDING_DEFAULT


def make_quad(w, h, alpha):
    """Four asymmetric colour quadrants (TL red / TR green / BL blue / BR orange)
    with a horizontal alpha ramp when alpha is requested."""
    arr = np.zeros((h, w, 4), np.uint8)
    hx, hy = w // 2, h // 2
    for y in range(h):
        for x in range(w):
            top, left = y < hy, x < hx
            if top and left:
                c = (230, 30, 20)
            elif top and not left:
                c = (20, 210, 40)
            elif (not top) and left:
                c = (25, 50, 230)
            else:
                c = (240, 150, 20)
            arr[y, x, :3] = c
            arr[y, x, 3] = int(round(255 * (x / max(1, w - 1)))) if alpha else 255
    return arr


def save_input(path, w, h, alpha):
    arr = make_quad(w, h, alpha)
    if alpha:
        Image.fromarray(arr, "RGBA").save(path)
    else:
        Image.fromarray(arr[..., :3], "RGB").save(path)


class CaseResult:
    def __init__(self, name):
        self.name = name
        self.checks = []
        self.notes = []
        self.error = None

    def check(self, label, ok, detail=""):
        self.checks.append(dict(label=label, ok=bool(ok), detail=detail))
        return bool(ok)

    @property
    def passed(self):
        return self.error is None and bool(self.checks) and all(c["ok"] for c in self.checks)


def run_ffmpeg(ffmpeg, inp, out, models, model, cwd):
    # cwd is the models parent so model_path stays a colon-free relative name
    vf = "realesrgan=model=" + model + ":model_path=" + models.name
    cmd = [ffmpeg, "-hide_banner", "-nostats", "-v", "error", "-y",
           "-i", str(inp), "-vf", vf, "-frames:v", "1", "-update", "1", str(out)]
    proc = subprocess.run(cmd, cwd=str(cwd), capture_output=True, text=True, errors="replace")
    return proc.returncode, (proc.stderr or "")


def run_engine(engine, inp, out, models, model, cwd):
    cmd = [engine, "-i", str(inp), "-o", str(out), "-s", str(SCALE),
           "-n", model, "-m", str(models), "-f", "png"]
    proc = subprocess.run(cmd, cwd=str(cwd), capture_output=True, text=True, errors="replace")
    return proc.returncode, (proc.stderr or "")


def load_rgba(path):
    return np.array(Image.open(path).convert("RGBA")).astype(int)


def diff(a, b):
    d = np.abs(a - b)
    return float(d.mean()), int(d.max())


def main(argv=None):
    repo = Path(__file__).resolve().parents[2]
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--ffmpeg", default=os.environ.get("RE4X_FFMPEG", str(repo / "tools" / "ffmpeg.exe")))
    ap.add_argument("--models", default=str(repo / "tools" / "models"))
    ap.add_argument("--model", default="realesrgan-x4plus-anime")
    ap.add_argument("--reference-ffmpeg", default=None)
    ap.add_argument("--baseline-engine", default=None)
    ap.add_argument("--work-dir", default=None)
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--json", default=None)
    args = ap.parse_args(argv)

    ffmpeg = str(Path(args.ffmpeg).resolve())
    models = Path(args.models).resolve()
    if not Path(ffmpeg).exists():
        print("ERROR: ffmpeg not found: " + ffmpeg, file=sys.stderr)
        return 2
    if not models.is_dir():
        print("ERROR: models directory not found: " + str(models), file=sys.stderr)
        return 2
    filters = subprocess.run([ffmpeg, "-hide_banner", "-filters"], capture_output=True, text=True, errors="replace")
    if "realesrgan" not in filters.stdout:
        print("ERROR: ffmpeg has no realesrgan filter", file=sys.stderr)
        return 2

    temp_ctx = None
    if args.work_dir:
        work = Path(args.work_dir).resolve()
        work.mkdir(parents=True, exist_ok=True)
    else:
        temp_ctx = tempfile.TemporaryDirectory(prefix="re4x-small-input-")
        work = Path(temp_ctx.name)
    indir, outdir = work / "inputs", work / "outputs"
    for d in (indir, outdir):
        d.mkdir(parents=True, exist_ok=True)
    cwd = models.parent
    has_spanv2 = (models / "spanv2.param").exists() and (models / "spanv2.bin").exists()

    cases = []
    for kind, w, h in [("rgb", 1, 1), ("rgba", 1, 1), ("rgb", 1, 5), ("rgb", 5, 1), ("rgba", 1, 5), ("rgba", 5, 1)]:
        cases.append(("degenerate", kind, w, h, args.model))
    for kind, w, h in [("rgb", 10, 10), ("rgb", 11, 11), ("rgba", 10, 10), ("rgba", 11, 11)]:
        cases.append(("threshold10", kind, w, h, args.model))
    for kind, w, h in [("rgb", 9, 17), ("rgba", 13, 11)]:
        cases.append(("odd", kind, w, h, args.model))
    for kind, w, h in [("rgb", 24, 24), ("rgba", 24, 24)]:
        cases.append(("normal", kind, w, h, args.model))
    if has_spanv2:
        for kind, w, h in [("rgb", 16, 16), ("rgb", 17, 17)]:
            cases.append(("threshold16", kind, w, h, "spanv2"))

    results = []
    for group, kind, w, h, model in cases:
        name = group + "_" + kind + "_" + str(w) + "x" + str(h)
        res = CaseResult(name)
        results.append(res)
        alpha = kind == "rgba"
        minp = prepadding_for(model) + 1
        below = w < minp or h < minp
        inp = indir / (name + ".png")
        save_input(inp, w, h, alpha)
        out = outdir / (name + ".png")
        rc, err = run_ffmpeg(ffmpeg, inp, out, models, model, cwd)
        if rc != 0 or not out.exists():
            res.error = "ffmpeg exit " + str(rc) + ": " + " | ".join((err or "").splitlines()[-3:])
            continue
        im = Image.open(out)
        arr = load_rgba(out)
        oh, ow = arr.shape[:2]
        res.check("output_size", (ow, oh) == (w * SCALE, h * SCALE),
                  "size=" + str(ow) + "x" + str(oh) + " expected=" + str(w * SCALE) + "x" + str(h * SCALE))
        res.check("output_mode", im.mode == ("RGBA" if alpha else "RGB"), "mode=" + im.mode)
        rgb = arr[..., :3]
        res.check("not_black", int(rgb.max()) > 8, "rgb_max=" + str(int(rgb.max())))
        if alpha and w > 1 and h > 1:
            a = arr[..., 3]
            res.check("alpha_present", int(a.max()) > 0, "alpha_range=" + str(int(a.min())) + ".." + str(int(a.max())))

        if not below and args.reference_ffmpeg:
            ref = outdir / (name + ".ref.png")
            rrc, rerr = run_ffmpeg(str(Path(args.reference_ffmpeg).resolve()), inp, ref, models, model, cwd)
            if rrc != 0 or not ref.exists():
                res.check("reference_available", False, "ref exit " + str(rrc))
            else:
                mae, md = diff(arr, load_rgba(ref))
                res.check("byte_identical_to_reference", md == 0, "mae=" + str(round(mae, 4)) + " max=" + str(md))
        if not below and args.baseline_engine:
            eng = outdir / (name + ".eng.png")
            erc, eerr = run_engine(str(Path(args.baseline_engine).resolve()), inp, eng, models, model, cwd)
            if erc != 0 or not eng.exists():
                res.notes.append("baseline engine unavailable rc=" + str(erc))
            else:
                earr = load_rgba(eng)
                if earr.shape[:2] == arr.shape[:2]:
                    mae, md = diff(arr[..., :3], earr[..., :3])
                    res.check("baseline_rgb_parity", md <= 8 and mae <= 1.5,
                              "engine_match mae=" + str(round(mae, 4)) + " max=" + str(md))
                else:
                    res.notes.append("engine size " + str(earr.shape[:2]) + " != " + str(arr.shape[:2]))

    passed = sum(1 for r in results if r.passed)
    print("ffmpeg   : " + ffmpeg)
    print("models   : " + str(models) + "  model=" + args.model + "  spanv2=" + ("yes" if has_spanv2 else "no"))
    if args.reference_ffmpeg:
        print("reference: " + str(Path(args.reference_ffmpeg).resolve()))
    if args.baseline_engine:
        print("engine   : " + str(Path(args.baseline_engine).resolve()))
    print("-" * 100)
    for r in results:
        if r.error:
            print("[FAIL] " + r.name.ljust(26) + " " + r.error)
            continue
        status = "PASS" if r.passed else "FAIL"
        facts = []
        for c in r.checks:
            facts.append(c["label"] + "=" + ("ok" if c["ok"] else "BAD"))
        if r.notes:
            facts.append("notes=" + "; ".join(r.notes))
        print("[" + status + "] " + r.name.ljust(26) + " " + "; ".join(facts))
        if not r.passed:
            for c in r.checks:
                if not c["ok"]:
                    print("         -> " + c["label"] + ": " + c["detail"])
    print("-" * 100)
    print("SUMMARY: " + str(passed) + "/" + str(len(results)) + " cases passed")

    report = dict(
        generated_at=datetime.now(timezone.utc).isoformat(),
        platform=sys.platform, python=sys.version.split()[0],
        ffmpeg=ffmpeg, models=str(models), model=args.model,
        reference_ffmpeg=str(Path(args.reference_ffmpeg).resolve()) if args.reference_ffmpeg else None,
        baseline_engine=str(Path(args.baseline_engine).resolve()) if args.baseline_engine else None,
        spanv2=has_spanv2, passed=passed, total=len(results),
        cases=[dict(name=r.name, passed=r.passed, error=r.error, checks=r.checks, notes=r.notes) for r in results],
    )
    if args.json:
        Path(args.json).write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
        print("JSON report: " + args.json)
    print("WORKDIR=" + str(work))
    if temp_ctx is not None and not args.keep:
        temp_ctx.cleanup()
    return 0 if passed == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
