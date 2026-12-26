#!/usr/bin/env python3
"""Generate docs/pages/api-reference.md from built Soroban contract spec JSON."""

from __future__ import annotations

import argparse
import difflib
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from tuitio_ci.jsonio import CIError, write_text_atomic
from tuitio_ci.spec import load_contract_spec, render_reference


def _read(path: Path) -> str:
    return path.read_text(encoding="utf-8")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--spec-dir",
        type=Path,
        default=Path("target/spec"),
        help="directory holding <contract>.json spec files (default: target/spec)",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=Path("docs/pages/api-reference.md"),
        help="generated Markdown file",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="fail if the committed file differs from the generated output",
    )
    args = parser.parse_args(argv)

    try:
        if not args.spec_dir.is_dir():
            raise CIError(
                f"{args.spec_dir}: spec directory does not exist; run build_contracts.sh"
            )
        spec_paths = sorted(
            path
            for path in args.spec_dir.glob("*.json")
            if path.is_file() and not path.name.startswith(".")
        )
        if not spec_paths:
            raise CIError(f"{args.spec_dir}: no contract spec JSON files found")
        specs = [load_contract_spec(path) for path in spec_paths]
        rendered = render_reference(specs)
    except CIError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    if args.check:
        if not args.output.is_file():
            print(
                f"error: {args.output} does not exist; run the generator",
                file=sys.stderr,
            )
            return 1
        current = _read(args.output)
        if current != rendered:
            diff = list(
                difflib.unified_diff(
                    current.splitlines(),
                    rendered.splitlines(),
                    fromfile=str(args.output),
                    tofile="generated",
                    lineterm="",
                )
            )
            print(
                f"error: {args.output} is out of date. Run "
                "`python3 scripts/generate_api_reference.py` and commit the result.",
                file=sys.stderr,
            )
            print("\n".join(diff[:120]), file=sys.stderr)
            return 1
        print(f"{args.output} is up to date ({len(specs)} contract(s)).")
        return 0

    try:
        write_text_atomic(args.output, rendered)
    except OSError as exc:
        print(f"error: cannot write {args.output}: {exc}", file=sys.stderr)
        return 2

    entrypoints = sum(len(spec.functions) for spec in specs)
    print(
        f"Generated {args.output} from {len(specs)} contract(s), "
        f"{entrypoints} entrypoint(s)."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
