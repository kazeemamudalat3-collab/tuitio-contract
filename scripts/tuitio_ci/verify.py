"""Compare locally built and on-chain WASM hashes with the deployment manifest."""

from __future__ import annotations

import subprocess
import tempfile
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .jsonio import CIError, sha256_file


@dataclass
class VerificationResult:
    contract: str
    expected_sha256: str
    local_sha256: str | None = None
    onchain_sha256: str | None = None
    source_sha256: str | None = None
    ok: bool = True
    detail: str = ""


def verify_hash_records(
    manifest: dict[str, Any],
    *,
    local_hashes: dict[str, str] | None = None,
    source_hashes: dict[str, str] | None = None,
    onchain_hashes: dict[str, str] | None = None,
) -> list[VerificationResult]:
    results: list[VerificationResult] = []
    for contract in sorted(manifest["wasm"]):
        record = manifest["wasm"][contract]
        expected = record["sha256"]
        result = VerificationResult(contract=contract, expected_sha256=expected)

        problems: list[str] = []
        if local_hashes is not None:
            actual = local_hashes.get(contract)
            if actual is None:
                problems.append("local artifact is missing")
            else:
                result.local_sha256 = actual
                if actual != expected:
                    problems.append(f"local build hash {actual} != manifest {expected}")

        if source_hashes is not None:
            actual = source_hashes.get(contract)
            if actual is None:
                problems.append("source build hash is missing")
            else:
                result.source_sha256 = actual
                if actual != expected:
                    problems.append(
                        f"source build hash {actual} != manifest {expected}"
                    )

        if onchain_hashes is not None:
            actual = onchain_hashes.get(contract)
            if actual is None:
                problems.append("on-chain wasm hash is missing")
            else:
                result.onchain_sha256 = actual
                if actual != expected:
                    problems.append(f"on-chain hash {actual} != manifest {expected}")

        if problems:
            result.ok = False
            result.detail = "; ".join(problems)
        results.append(result)
    return results


def load_local_hashes(manifest: dict[str, Any], wasm_dir: Path) -> dict[str, str]:
    wasm_dir = Path(wasm_dir)
    hashes: dict[str, str] = {}
    for contract, record in manifest["wasm"].items():
        path = wasm_dir / record["artifact"]
        if not path.is_file():
            raise CIError(
                f"{contract}: expected optimized artifact {path} was not found"
            )
        hashes[contract] = sha256_file(path)
    return hashes


def fetch_onchain_hashes(
    manifest: dict[str, Any],
    *,
    stellar_bin: str = "stellar",
    work_dir: Path | None = None,
    run: Callable[..., subprocess.CompletedProcess[str]] = subprocess.run,
) -> dict[str, str]:
    hashes: dict[str, str] = {}
    with tempfile.TemporaryDirectory(dir=work_dir, prefix="onchain-") as tmp:
        tmp_dir = Path(tmp)
        for contract, record in manifest["wasm"].items():
            out_file = tmp_dir / record["artifact"]
            command = [
                stellar_bin,
                "contract",
                "fetch",
                "--id",
                manifest["contracts"][contract],
                "--rpc-url",
                manifest["rpc_url"],
                "--network-passphrase",
                manifest["network_passphrase"],
                "--out-file",
                str(out_file),
            ]
            completed = run(command, capture_output=True, text=True)
            if completed.returncode != 0:
                raise CIError(
                    f"{contract}: could not fetch deployed WASM from "
                    f"{manifest['rpc_url']}: {completed.stderr.strip()}"
                )
            if not out_file.is_file():
                raise CIError(
                    f"{contract}: stellar contract fetch produced no WASM file"
                )
            hashes[contract] = sha256_file(out_file)
    return hashes


def build_source_hashes(
    manifest: dict[str, Any],
    *,
    repo_root: Path,
    build_script: Path,
    work_dir: Path | None = None,
    run: Callable[..., subprocess.CompletedProcess[str]] = subprocess.run,
    log: Callable[[str], None] = lambda _message: None,
) -> dict[str, str]:
    repo_root = Path(repo_root).resolve()
    build_script = Path(build_script).resolve()
    groups: dict[str, list[str]] = {}
    for contract, record in manifest["wasm"].items():
        groups.setdefault(record["source_commit"], []).append(contract)

    hashes: dict[str, str] = {}
    with tempfile.TemporaryDirectory(dir=work_dir, prefix="repro-") as tmp:
        tmp_dir = Path(tmp)
        for index, (commit, contracts) in enumerate(sorted(groups.items())):
            worktree = tmp_dir / f"src-{index}"
            out_dir = tmp_dir / f"wasm-{index}"
            target_dir = tmp_dir / f"target-{index}"

            add = run(
                [
                    "git",
                    "-C",
                    str(repo_root),
                    "worktree",
                    "add",
                    "--detach",
                    str(worktree),
                    commit,
                ],
                capture_output=True,
                text=True,
            )
            if add.returncode != 0:
                fetch = run(
                    ["git", "-C", str(repo_root), "fetch", "--quiet", "origin", commit],
                    capture_output=True,
                    text=True,
                )
                if fetch.returncode == 0:
                    add = run(
                        [
                            "git",
                            "-C",
                            str(repo_root),
                            "worktree",
                            "add",
                            "--detach",
                            str(worktree),
                            commit,
                        ],
                        capture_output=True,
                        text=True,
                    )
            if add.returncode != 0:
                raise CIError(
                    f"source commit {commit} is unavailable; fetch full history and retry: "
                    f"{add.stderr.strip()}"
                )

            try:
                log(f"Building {commit[:12]} for {', '.join(sorted(contracts))}")
                completed = run(
                    [
                        str(build_script),
                        "--source-dir",
                        str(worktree),
                        "--out-dir",
                        str(out_dir),
                        "--target-dir",
                        str(target_dir),
                        "--no-spec",
                    ],
                    capture_output=True,
                    text=True,
                )
                if completed.returncode != 0:
                    raise CIError(
                        f"building source commit {commit} failed:\n"
                        f"{completed.stdout[-4000:]}\n{completed.stderr[-4000:]}"
                    )
                for contract in contracts:
                    artifact = out_dir / manifest["wasm"][contract]["artifact"]
                    if not artifact.is_file():
                        raise CIError(
                            f"{contract}: source commit {commit} did not produce {artifact.name}"
                        )
                    hashes[contract] = sha256_file(artifact)
            finally:
                run(
                    [
                        "git",
                        "-C",
                        str(repo_root),
                        "worktree",
                        "remove",
                        "--force",
                        str(worktree),
                    ],
                    capture_output=True,
                    text=True,
                )
    return hashes
