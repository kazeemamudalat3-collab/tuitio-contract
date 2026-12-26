#!/usr/bin/env python3
"""Validate budget, deployment, and legacy deployment JSON files."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from tuitio_ci.budgets import load_budget_config
from tuitio_ci.jsonio import CIError, load_json
from tuitio_ci.manifest import load_manifest, validate_legacy_deployment


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--budgets",
        type=Path,
        default=Path("config/wasm-budgets.json"),
        help="WASM size budget configuration",
    )
    parser.add_argument(
        "--manifest",
        type=Path,
        default=Path("deployments/testnet-addresses.json"),
        help="testnet deployment manifest",
    )
    parser.add_argument(
        "--legacy",
        type=Path,
        default=Path("deployments/testnet.json"),
        help="legacy testnet deployment record (optional)",
    )
    args = parser.parse_args(argv)

    try:
        budgets = load_budget_config(args.budgets)
        manifest = load_manifest(args.manifest, expected_network="testnet")
        if args.legacy.is_file():
            validate_legacy_deployment(
                load_json(args.legacy),
                expected_network="testnet",
                source=str(args.legacy),
            )
    except CIError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(
        f"OK: {len(budgets)} budget(s), {len(manifest['contracts'])} deployment record(s)"
        + (f", legacy record {args.legacy}" if args.legacy.is_file() else "")
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
