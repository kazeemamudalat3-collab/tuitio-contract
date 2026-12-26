#!/usr/bin/env python3
"""Fail if an external Cargo dependency is not pinned to one exact version."""

import json
import re
import subprocess
import sys


metadata = subprocess.run(
    ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
    check=True,
    capture_output=True,
    text=True,
)

exact_version = re.compile(
    r"^=\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$"
)
packages = json.loads(metadata.stdout)["packages"]
unpinned = []

for package in packages:
    for dependency in package["dependencies"]:
        if dependency["source"] is None and dependency.get("path") is not None:
            continue
        requirement = dependency["req"]
        if not exact_version.fullmatch(requirement):
            unpinned.append(
                f"{package['name']}: {dependency['name']} has requirement "
                f"{requirement!r}"
            )

if unpinned:
    print("External Cargo dependencies must use exact =x.y.z pins:", file=sys.stderr)
    print("\n".join(f"  - {dependency}" for dependency in unpinned), file=sys.stderr)
    sys.exit(1)

print("All external Cargo dependencies use exact version pins.")
