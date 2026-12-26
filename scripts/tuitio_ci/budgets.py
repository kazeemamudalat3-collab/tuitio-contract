"""WASM size-budget configuration and comparison."""

from __future__ import annotations

import re
from pathlib import Path
from typing import Any

from .contracts import discover_artifacts
from .jsonio import CIError, load_json

SCHEMA_VERSION = 1
_NAME_RE = re.compile(r"^[a-z][a-z0-9_]*$")
_ALLOWED_FIELDS = {"artifact", "budget_bytes", "baseline_bytes", "notes"}


def _is_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def validate_budget_config(
    data: Any, source: str = "budget config"
) -> dict[str, dict[str, Any]]:
    if not isinstance(data, dict):
        raise CIError(f"{source}: top-level value must be an object")

    problems: list[str] = []
    if data.get("schema_version") != SCHEMA_VERSION:
        problems.append(f"schema_version must be {SCHEMA_VERSION}")

    contracts = data.get("contracts")
    if not isinstance(contracts, dict) or not contracts:
        problems.append("contracts must be a non-empty object")
        contracts = {}

    normalized: dict[str, dict[str, Any]] = {}
    seen_artifacts: dict[str, str] = {}

    for name, entry in contracts.items():
        if not isinstance(name, str) or not _NAME_RE.match(name):
            problems.append(f"{name!r}: contract key must match {_NAME_RE.pattern}")
            continue
        if not isinstance(entry, dict):
            problems.append(f"{name}: entry must be an object")
            continue

        unknown = sorted(set(entry) - _ALLOWED_FIELDS)
        if unknown:
            problems.append(f"{name}: unknown field(s): {', '.join(unknown)}")

        artifact = entry.get("artifact")
        if (
            not isinstance(artifact, str)
            or not artifact.endswith(".wasm")
            or Path(artifact).name != artifact
        ):
            problems.append(f"{name}: artifact must be a bare .wasm filename")
            artifact = None
        elif artifact in seen_artifacts:
            problems.append(
                f"{name}: artifact {artifact} is already used by {seen_artifacts[artifact]}"
            )
        else:
            seen_artifacts[artifact] = name

        budget = entry.get("budget_bytes")
        if not _is_int(budget) or budget <= 0:
            problems.append(f"{name}: budget_bytes must be a positive integer")

        baseline = entry.get("baseline_bytes")
        if baseline is not None and (not _is_int(baseline) or baseline < 0):
            problems.append(f"{name}: baseline_bytes must be a non-negative integer")

        notes = entry.get("notes")
        if notes is not None and not isinstance(notes, str):
            problems.append(f"{name}: notes must be a string")

        normalized[name] = {
            "artifact": artifact,
            "budget_bytes": budget,
            "baseline_bytes": baseline,
            "notes": notes,
        }

    if problems:
        raise CIError(
            f"{source}: invalid configuration:\n  - " + "\n  - ".join(problems)
        )
    return normalized


def load_budget_config(path: Path) -> dict[str, dict[str, Any]]:
    return validate_budget_config(load_json(path), source=str(path))


def check_budgets(
    config: dict[str, dict[str, Any]],
    wasm_dir: Path,
    require_all: bool = True,
) -> list[dict[str, Any]]:
    artifacts = discover_artifacts(wasm_dir)

    missing = sorted(set(config) - set(artifacts))
    unbudgeted = sorted(set(artifacts) - set(config)) if require_all else []

    problems: list[str] = []
    for name in missing:
        problems.append(
            f"{name}: configured budget has no artifact "
            f"{config[name]['artifact']} in {wasm_dir}"
        )
    for name in unbudgeted:
        problems.append(
            f"{name}: deployable artifact {artifacts[name].name} has no size budget; "
            "add it to the budget configuration"
        )
    if problems:
        raise CIError(
            "WASM size budget coverage is incomplete:\n  - " + "\n  - ".join(problems)
        )

    results: list[dict[str, Any]] = []
    for name in sorted(config):
        entry = config[name]
        path = artifacts[name]
        actual = path.stat().st_size
        budget = entry["budget_bytes"]
        results.append(
            {
                "contract": name,
                "artifact": path.name,
                "actual_bytes": actual,
                "budget_bytes": budget,
                "headroom_bytes": budget - actual,
                "ok": actual <= budget,
            }
        )
    return results
