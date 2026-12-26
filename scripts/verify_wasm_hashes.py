#!/usr/bin/env python3
"""Verify built WASM hashes against the recorded Stellar testnet deployment."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from tuitio_ci.jsonio import CIError
from tuitio_ci.manifest import load_manifest
from tuitio_ci.verify import (
    build_source_hashes,
    fetch_onchain_hashes,
    load_local_hashes,
    verify_hash_records,
)


def _print_table(results, columns: list[str]) -> None:
    headers = ["Contract"] + columns + ["Result"]
    rows = []
    for result in results:
        row = [result.contract]
        if "local" in columns:
            row.append(result.local_sha256 or "missing")
        if "source" in columns:
            row.append(result.source_sha256 or "missing")
        if "on-chain" in columns:
            row.append(result.onchain_sha256 or "missing")
        row.append("ok" if result.ok else "MISMATCH")
        rows.append(row)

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
        "--manifest",
        type=Path,
        default=Path("deployments/testnet-addresses.json"),
        help="deployment manifest with expected addresses and hashes",
    )
    parser.add_argument(
        "--wasm-dir",
        type=Path,
        help="compare these already-built optimized WASM artifacts",
    )
    parser.add_argument(
        "--build-source",
        action="store_true",
        help="check out each recorded source commit and rebuild it",
    )
    parser.add_argument(
        "--fetch-onchain",
        action="store_true",
        help="fetch the deployed WASM from Stellar RPC and hash it",
    )
    parser.add_argument(
        "--source-dir",
        type=Path,
        default=Path("."),
        help="repository root (default: current directory)",
    )
    parser.add_argument(
        "--build-script",
        type=Path,
        default=Path("scripts/build_contracts.sh"),
        help="canonical build script",
    )
    parser.add_argument("--stellar-bin", default="stellar", help="Stellar CLI binary")
    args = parser.parse_args(argv)

    if not any((args.wasm_dir, args.build_source, args.fetch_onchain)):
        parser.error(
            "choose at least one of --wasm-dir, --build-source, or --fetch-onchain"
        )

    try:
        manifest = load_manifest(args.manifest, expected_network="testnet")

        local_hashes = None
        source_hashes = None
        onchain_hashes = None

        if args.wasm_dir:
            print(f"==> Hashing local artifacts in {args.wasm_dir}", file=sys.stderr)
            local_hashes = load_local_hashes(manifest, args.wasm_dir)

        if args.build_source:
            print("==> Rebuilding recorded source commits", file=sys.stderr)
            source_hashes = build_source_hashes(
                manifest,
                repo_root=args.source_dir,
                build_script=args.source_dir / args.build_script
                if not args.build_script.is_absolute()
                else args.build_script,
                log=lambda message: print(message, file=sys.stderr),
            )

        if args.fetch_onchain:
            print(
                f"==> Fetching deployed WASM from {manifest['rpc_url']}",
                file=sys.stderr,
            )
            onchain_hashes = fetch_onchain_hashes(
                manifest, stellar_bin=args.stellar_bin
            )

        results = verify_hash_records(
            manifest,
            local_hashes=local_hashes,
            source_hashes=source_hashes,
            onchain_hashes=onchain_hashes,
        )
    except CIError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    columns: list[str] = []
    if local_hashes is not None:
        columns.append("local")
    if source_hashes is not None:
        columns.append("source")
    if onchain_hashes is not None:
        columns.append("on-chain")
    _print_table(results, columns)

    failures = [result for result in results if not result.ok]
    if failures:
        print(file=sys.stderr)
        for result in failures:
            print(f"::error::{result.contract}: {result.detail}", file=sys.stderr)
        print(
            "Deployed WASM verification failed. The manifest, the source build, and the "
            "on-chain bytecode must all agree.",
            file=sys.stderr,
        )
        return 1

    print(
        f"Verified {len(results)} contract(s) against the recorded "
        f"{manifest['network']} deployment."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
