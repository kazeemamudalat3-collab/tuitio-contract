#!/usr/bin/env python3
"""Merge a completed deployment into the testnet address manifest."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from tuitio_ci.jsonio import CIError, load_json, write_json_atomic
from tuitio_ci.manifest import update_manifest, validate_manifest


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="manifest to write")
    parser.add_argument("--current", type=Path, help="existing manifest to merge into")
    parser.add_argument(
        "--deployments", type=Path, required=True, help="deployment records JSON"
    )
    parser.add_argument("--network", default="testnet")
    parser.add_argument("--rpc-url", required=True)
    parser.add_argument("--network-passphrase", required=True)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--deployed-at", required=True)
    parser.add_argument("--admin")
    parser.add_argument("--dispute-window-seconds", type=int)
    parser.add_argument("--version")
    args = parser.parse_args(argv)

    try:
        if args.network != "testnet":
            raise CIError(
                f"refusing to write a {args.network!r} manifest; only testnet is managed"
            )
        current = (
            load_json(args.current) if args.current and args.current.is_file() else None
        )
        deployments = load_json(args.deployments)
        if not isinstance(deployments, dict) or not deployments:
            raise CIError(f"{args.deployments}: expected a non-empty object")
        updated = update_manifest(
            current,
            network=args.network,
            rpc_url=args.rpc_url,
            network_passphrase=args.network_passphrase,
            source_commit=args.source_commit,
            deployed_at=args.deployed_at,
            deployments=deployments,
            admin=args.admin,
            dispute_window_seconds=args.dispute_window_seconds,
            version=args.version,
        )
        validate_manifest(updated, expected_network="testnet", source=str(args.output))
        write_json_atomic(args.output, updated)
    except CIError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(f"Wrote {args.output} with {len(deployments)} contract record(s).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
