"""Collect license texts from the exact Cargo dependency set linked on Linux."""

import json
import shutil
import sys
from pathlib import Path

packages = json.load(sys.stdin)["packages"]
root = Path("licenses")
root.mkdir()
with (root / "THIRD-PARTY.txt").open("w") as manifest:
    for package in sorted(packages, key=lambda item: item["name"]):
        label = f"{package['name']}-{package['version']}"
        print(label, package["license"], package["repository"], file=manifest)
        source = Path(package["manifest_path"]).parent
        for file in source.iterdir():
            if file.is_file() and file.name.upper().startswith(
                ("COPYING", "LICENSE", "LICENCE", "NOTICE", "COPYRIGHT", "UNLICENSE")
            ):
                (root / label).mkdir(exist_ok=True)
                shutil.copyfile(file, root / label / file.name)
        if not (root / label).exists():
            if "Apache-2.0" not in (package["license"] or ""):
                raise RuntimeError(f"Missing license for {label}")
            print("See /usr/share/common-licenses/Apache-2.0", file=manifest)
