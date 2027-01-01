"""Compare the Bloodshot v1 sampler with an installed reference executable.

Use --record on the reference host and --check on the Ironshot host.
The JSON contains the command arguments and unrounded sample results.
"""
import argparse
import json
import math
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE if (HERE / "bloodshot").is_dir() else HERE.parent / "examples"
CASES = (
    "events assembly --events",
    "events assembly --event-id align --uv 0.494 0.4375",
    "events assembly --event-kind contact --from 65 --to 67",
    "events assembly --picture 6 --events",
    "events assembly --step 7 --events",
    "motion card1 --inside assembly --events",
    "motion card3 --inside fan --uv 0.2 0.9",
    "motion card2 --inside alloy",
    "coating assembly --uv 1 0",
    "coating titlecard --step 7",
    "shutter card4 --inside assembly --uv 0.1 0.9",
    "edit explode",
    "edit blades --step 3",
    "edit rings",
    "retime assembly --uv 0.1 0.6",
    "events alignPin --step 4",
    "shutter arrow --step 3",
    "events sheet --uv 0 0",
    "motion indicator --uv 0 0",
    "events assembly --from @rush --to 84 --event-kind inspection --step 2",
    "pin plate --uv 0.5 0.5",
    "pin name --uv 0.75 0.3",
    "weave weave --uv 0.5 0.5",
    "weave weave --uv 0.31 0.73",
    "weave weave --uv 0 0",
    "weave weave --uv 1 1",
)


def compare(actual, expected, path):
    if isinstance(expected, dict) and isinstance(actual, dict):
        if expected.keys() != actual.keys():
            raise ValueError(f"{path} fields differ: {expected.keys() ^ actual.keys()}")
        for key, value in expected.items():
            compare(actual[key], value, f"{path}.{key}")
    elif isinstance(expected, list) and isinstance(actual, list):
        if len(expected) != len(actual):
            raise ValueError(f"{path} expected {len(expected)} items, got {len(actual)}")
        for index, value in enumerate(expected):
            compare(actual[index], value, f"{path}[{index}]")
    elif type(expected) is float and type(actual) in (float, int):
        if not math.isclose(expected, actual, rel_tol=0, abs_tol=1e-6):
            raise ValueError(f"{path} expected {expected}, got {actual}")
    elif type(actual) is not type(expected) or actual != expected:
        raise ValueError(f"{path} expected {expected!r}, got {actual!r}")


def run(program, case):
    file, *args = case.split()
    cmd = [program, "project", "sample", f"bloodshot/{file}.json", "--clip", *args]
    sample = json.loads(subprocess.check_output(cmd, cwd=ROOT))
    if not sample.get("ok"):
        raise ValueError(f"{case} failed: {sample}")
    return sample


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("program", help="path to bloodshot or ironshot")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--record", type=Path)
    group.add_argument("--check", type=Path)
    args = parser.parse_args()
    program = Path(args.program)
    exe = str(program.resolve()) if program.is_file() else args.program
    if args.record:
        samples = {case: run(exe, case) for case in CASES}
        with args.record.open("x", encoding="utf8") as target:
            json.dump(samples, target, allow_nan=False, separators=(",", ":"))
    else:
        samples = json.loads(args.check.read_text(encoding="utf8"))
        if set(samples) != set(CASES):
            raise ValueError("Record the reference with the same version of this script")
        for case in CASES:
            compare(run(exe, case), samples[case], case)
    count = sum(len(sample["rows"]) for sample in samples.values())
    print(f"{len(samples)} cases, {count} rows")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
