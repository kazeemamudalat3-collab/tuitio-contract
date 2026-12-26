"""Validation and updating of the testnet deployment manifest."""

from __future__ import annotations

import copy
import re
from datetime import datetime
from pathlib import Path
from typing import Any
from urllib.parse import urlparse

from .jsonio import CIError, load_json

SCHEMA_VERSION = 1
CONTRACT_RE = re.compile(r"^C[A-Z2-7]{55}$")
ACCOUNT_RE = re.compile(r"^G[A-Z2-7]{55}$")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
COMMIT_RE = re.compile(r"^[0-9a-f]{40}$")
NAME_RE = re.compile(r"^[a-z][a-z0-9_]*$")

_REQUIRED_TOP_LEVEL = {
    "schema_version",
    "network",
    "rpc_url",
    "network_passphrase",
    "contracts",
    "wasm",
}
_REQUIRED_WASM_FIELDS = {
    "package",
    "artifact",
    "sha256",
    "source_commit",
    "deployed_at",
    "built_with",
}
_REQUIRED_BUILT_WITH = {"rust", "stellar_cli", "soroban_sdk"}


def _is_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def is_iso_timestamp(value: Any) -> bool:
    if not isinstance(value, str) or not value.endswith("Z"):
        return False
    try:
        datetime.fromisoformat(value[:-1])
    except ValueError:
        return False
    return True


def validate_manifest(
    data: Any,
    expected_network: str | None = "testnet",
    source: str = "deployment manifest",
) -> dict[str, Any]:
    if not isinstance(data, dict):
        raise CIError(f"{source}: top-level value must be an object")

    problems: list[str] = []
    missing = sorted(_REQUIRED_TOP_LEVEL - set(data))
    if missing:
        problems.append(f"missing required field(s): {', '.join(missing)}")

    if data.get("schema_version") != SCHEMA_VERSION:
        problems.append(f"schema_version must be {SCHEMA_VERSION}")

    network = data.get("network")
    if not isinstance(network, str) or not network:
        problems.append("network must be a non-empty string")
    elif expected_network is not None and network != expected_network:
        problems.append(
            f"network must be {expected_network!r}; refusing to treat {network!r} as a testnet record"
        )

    rpc_url = data.get("rpc_url")
    if not isinstance(rpc_url, str) or urlparse(rpc_url).scheme not in (
        "http",
        "https",
    ):
        problems.append("rpc_url must be an http(s) URL")

    if not isinstance(data.get("network_passphrase"), str) or not data.get(
        "network_passphrase"
    ):
        problems.append("network_passphrase must be a non-empty string")

    if "source_commit" in data and not (
        isinstance(data["source_commit"], str)
        and COMMIT_RE.match(data["source_commit"])
    ):
        problems.append("source_commit must be a 40-character lowercase hex commit")

    if "deployed_at" in data and not is_iso_timestamp(data["deployed_at"]):
        problems.append(
            "deployed_at must be an ISO-8601 UTC timestamp (YYYY-MM-DDTHH:MM:SSZ)"
        )

    if "admin" in data and not (
        isinstance(data["admin"], str) and ACCOUNT_RE.match(data["admin"])
    ):
        problems.append("admin must be a Stellar account address")

    if "dispute_window_seconds" in data and (
        not _is_int(data["dispute_window_seconds"])
        or data["dispute_window_seconds"] <= 0
    ):
        problems.append("dispute_window_seconds must be a positive integer")

    contracts = data.get("contracts")
    if not isinstance(contracts, dict) or not contracts:
        problems.append("contracts must be a non-empty object")
        contracts = {}

    addresses: dict[str, str] = {}
    for name, address in contracts.items():
        if not isinstance(name, str) or not NAME_RE.match(name):
            problems.append(f"{name!r}: contract key must match {NAME_RE.pattern}")
            continue
        if not isinstance(address, str) or not CONTRACT_RE.match(address):
            problems.append(
                f"{name}: contract address must match {CONTRACT_RE.pattern}"
            )
            continue
        if address in addresses.values():
            problems.append(f"{name}: duplicate contract address {address}")
        addresses[name] = address

    wasm = data.get("wasm")
    if not isinstance(wasm, dict) or not wasm:
        problems.append("wasm must be a non-empty object")
        wasm = {}

    if contracts and wasm and set(contracts) != set(wasm):
        only_contracts = sorted(set(contracts) - set(wasm))
        only_wasm = sorted(set(wasm) - set(contracts))
        if only_contracts:
            problems.append(
                "contracts without wasm records: " + ", ".join(only_contracts)
            )
        if only_wasm:
            problems.append(
                "wasm records without contract addresses: " + ", ".join(only_wasm)
            )

    for name, record in wasm.items():
        if not isinstance(name, str) or not NAME_RE.match(name):
            problems.append(f"{name!r}: wasm key must match {NAME_RE.pattern}")
            continue
        if not isinstance(record, dict):
            problems.append(f"{name}: wasm record must be an object")
            continue
        missing_fields = sorted(_REQUIRED_WASM_FIELDS - set(record))
        if missing_fields:
            problems.append(
                f"{name}: wasm record missing field(s): {', '.join(missing_fields)}"
            )
            continue

        artifact = record["artifact"]
        if (
            not isinstance(artifact, str)
            or not artifact.endswith(".wasm")
            or Path(artifact).name != artifact
        ):
            problems.append(f"{name}: artifact must be a bare .wasm filename")

        if not isinstance(record["package"], str) or not record["package"]:
            problems.append(f"{name}: package must be a non-empty string")

        if not isinstance(record["sha256"], str) or not SHA256_RE.match(
            record["sha256"]
        ):
            problems.append(
                f"{name}: sha256 must be a 64-character lowercase hex digest"
            )

        if not isinstance(record["source_commit"], str) or not COMMIT_RE.match(
            record["source_commit"]
        ):
            problems.append(
                f"{name}: source_commit must be a 40-character lowercase hex commit"
            )

        if not is_iso_timestamp(record["deployed_at"]):
            problems.append(
                f"{name}: deployed_at must be an ISO-8601 UTC timestamp (YYYY-MM-DDTHH:MM:SSZ)"
            )

        built_with = record["built_with"]
        if not isinstance(built_with, dict):
            problems.append(f"{name}: built_with must be an object")
        else:
            missing_tools = sorted(_REQUIRED_BUILT_WITH - set(built_with))
            if missing_tools:
                problems.append(
                    f"{name}: built_with missing field(s): {', '.join(missing_tools)}"
                )
            for tool in _REQUIRED_BUILT_WITH:
                if tool in built_with and not isinstance(built_with[tool], str):
                    problems.append(f"{name}: built_with.{tool} must be a string")

    if problems:
        raise CIError(f"{source}: invalid manifest:\n  - " + "\n  - ".join(problems))
    return data


def load_manifest(
    path: Path, expected_network: str | None = "testnet"
) -> dict[str, Any]:
    return validate_manifest(
        load_json(path), expected_network=expected_network, source=str(path)
    )


def validate_legacy_deployment(
    data: Any,
    expected_network: str | None = "testnet",
    source: str = "legacy deployment record",
) -> dict[str, Any]:
    """Validate the older deployments/testnet.json shape kept for consumers."""
    if not isinstance(data, dict):
        raise CIError(f"{source}: top-level value must be an object")

    problems: list[str] = []
    network = data.get("network")
    if not isinstance(network, str) or not network:
        problems.append("network must be a non-empty string")
    elif expected_network is not None and network != expected_network:
        problems.append(f"network must be {expected_network!r}")

    contracts = data.get("contracts")
    if not isinstance(contracts, dict) or not contracts:
        problems.append("contracts must be a non-empty object")
        contracts = {}
    for name, address in contracts.items():
        if not isinstance(name, str) or not NAME_RE.match(name):
            problems.append(f"{name!r}: contract key must match {NAME_RE.pattern}")
        if not isinstance(address, str) or not CONTRACT_RE.match(address):
            problems.append(
                f"{name}: contract address must match {CONTRACT_RE.pattern}"
            )

    if "admin" in data and not (
        isinstance(data["admin"], str) and ACCOUNT_RE.match(data["admin"])
    ):
        problems.append("admin must be a Stellar account address")

    if "dispute_window_seconds" in data and (
        not _is_int(data["dispute_window_seconds"])
        or data["dispute_window_seconds"] <= 0
    ):
        problems.append("dispute_window_seconds must be a positive integer")

    if "deployed_at" in data and not is_iso_timestamp(data["deployed_at"]):
        problems.append("deployed_at must be an ISO-8601 UTC timestamp")

    if "version" in data and not isinstance(data["version"], str):
        problems.append("version must be a string")

    token = data.get("token")
    if token is not None:
        if not isinstance(token, dict):
            problems.append("token must be an object")
        else:
            if not isinstance(token.get("contract"), str) or not CONTRACT_RE.match(
                token["contract"]
            ):
                problems.append("token.contract must be a Stellar contract address")
            if "symbol" in token and not isinstance(token["symbol"], str):
                problems.append("token.symbol must be a string")
            if "decimals" in token and not _is_int(token["decimals"]):
                problems.append("token.decimals must be an integer")

    if problems:
        raise CIError(
            f"{source}: invalid deployment record:\n  - " + "\n  - ".join(problems)
        )
    return data


def update_manifest(
    current: dict[str, Any] | None,
    *,
    network: str,
    rpc_url: str,
    network_passphrase: str,
    source_commit: str,
    deployed_at: str,
    deployments: dict[str, dict[str, Any]],
    admin: str | None = None,
    dispute_window_seconds: int | None = None,
    version: str | None = None,
) -> dict[str, Any]:
    """Merge a deployment into a manifest without dropping unrelated records."""
    updated = copy.deepcopy(current) if isinstance(current, dict) else {}

    updated["schema_version"] = SCHEMA_VERSION
    updated["network"] = network
    updated["rpc_url"] = rpc_url
    updated["network_passphrase"] = network_passphrase
    updated["source_commit"] = source_commit
    updated["deployed_at"] = deployed_at
    if admin is not None:
        updated["admin"] = admin
    if dispute_window_seconds is not None:
        updated["dispute_window_seconds"] = dispute_window_seconds
    if version is not None:
        updated["version"] = version
    else:
        updated.pop("version", None)

    contracts = dict(updated.get("contracts") or {})
    wasm = dict(updated.get("wasm") or {})

    for name, deployment in deployments.items():
        contracts[name] = deployment["contract_id"]
        wasm[name] = {
            "package": deployment["package"],
            "artifact": deployment["artifact"],
            "sha256": deployment["sha256"],
            "source_commit": deployment.get("source_commit", source_commit),
            "deployed_at": deployment.get("deployed_at", deployed_at),
            "built_with": deployment["built_with"],
        }

    updated["contracts"] = contracts
    updated["wasm"] = wasm
    return updated
