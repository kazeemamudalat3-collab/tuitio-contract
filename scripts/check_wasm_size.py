#!/usr/bin/env python3
"""Fail when an optimized contract WASM artifact exceeds its committed budget."""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from tuitio_ci.budgets import check_budgets, load_budget_config
from tuitio_ci.jsonio import CIError, format_bytes


def _print_table(results: list[dict]) -> None:
    headers = ("Contract", "Artifact", "Actual", "Budget", "Headroom", "Result")
    rows = []
    for result in results:
        headroom = result["headroom_bytes"]
        rows.append(
            (
                result["contract"],
                result["artifact"],
                format_bytes(result["actual_bytes"]),
                format_bytes(result["budget_bytes"]),
                format_bytes(headroom)
                if headroom >= 0
                else f"over by {format_bytes(-headroom)}",
                "ok" if result["ok"] else "OVER BUDGET",
            )
        )

    widths = [len(header) for header in headers]
    for row in rows:
        widths = [max(width, len(value)) for width, value in zip(widths, row)]

    print("  ".join(header.ljust(width) for header, width in zip(headers, widths)))
    print("  ".join("-" * width for width in widths))
    for row in rows:
        print("  ".join(value.ljust(width) for value, width in zip(row, widths)))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--config",
        type=Path,
        default=Path("config/wasm-budgets.json"),
        help="committed budget configuration (default: config/wasm-budgets.json)",
    )
    parser.add_argument(
        "--wasm-dir",
        type=Path,
        default=Path("target/wasm-optimized"),
        help="directory holding optimized .wasm artifacts",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="print machine-readable results",
    )
    args = parser.parse_args(argv)

    try:
        config = load_budget_config(args.config)
        results = check_budgets(config, args.wasm_dir)
    except CIError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    if args.json:
        print(json.dumps(results, indent=2))
    else:
        _print_table(results)

    violations = [result for result in results if not result["ok"]]
    if violations:
        print(file=sys.stderr)
        for result in violations:
            print(
                f"::error file={result['artifact']}::WASM size budget exceeded: "
                f"{result['actual_bytes']} > {result['budget_bytes']} bytes. "
                "Reduce the artifact or raise the budget in config/wasm-budgets.json "
                "with reviewer sign-off.",
                file=sys.stderr,
            )
        return 1

    print(f"All {len(results)} WASM artifact(s) are within budget.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
