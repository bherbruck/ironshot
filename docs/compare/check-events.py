"""Measure each rendered frame against a numbered Bloodshot PNG sequence.

Pass the directory of f000000.png outputs and the directory of 0.png,
1.png, ... references. The two clocks must both run at 24 fps.
"""
import argparse
import csv
import json
from pathlib import Path
import statistics
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("reference", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--ironshot", default="ironshot")
    parser.add_argument("--study", choices=["events", "pin", "weave"], default="events")
    args = parser.parse_args()
    rows = []
    prefix = "" if args.study == "events" else args.study + "-"
    for n in range(96 if args.study == "weave" else 144):
        image = args.candidate / f"f{n:06}.png"
        ref = args.reference / f"{prefix}{n}.png"
        command = [args.ironshot, "measure", image, ref]
        result = json.loads(subprocess.check_output(command))
        if (result["metrics"]["width"], result["metrics"]["height"]) != (960, 540):
            raise ValueError(f"unexpected image size for {image}")
        error = result["difference"]
        rows.append([n, error["mae"], error["rmse"], error["peak"],
                     *error["worst"], error["block_ssim"], error["changed_pixels"]])
    with args.report.open("w", newline="", encoding="utf8") as target:
        writer = csv.writer(target)
        writer.writerow(["frame", "mae", "rmse", "peak", "worst_x", "worst_y",
                         "block_ssim", "changed_pixels"])
        writer.writerows(rows)
    means = [r[1] for r in rows]
    print("Mean", statistics.fmean(means), "range", min(means), max(means),
          "peak", max(r[3] for r in rows), "worst frame", means.index(max(means)),
          "minimum block SSIM", min(r[6] for r in rows))


if __name__ == "__main__":
    main()
