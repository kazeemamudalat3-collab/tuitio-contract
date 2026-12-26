"""Discovery of deployable contract artifacts."""

from __future__ import annotations

from pathlib import Path

from .jsonio import CIError


def artifact_key(path: Path) -> str:
    return Path(path).stem


def discover_artifacts(wasm_dir: Path) -> dict[str, Path]:
    """Return contract artifact stems mapped to their optimized WASM files."""
    wasm_dir = Path(wasm_dir)
    if not wasm_dir.is_dir():
        raise CIError(f"{wasm_dir}: WASM artifact directory does not exist")
    artifacts = {
        path.stem: path for path in sorted(wasm_dir.glob("*.wasm")) if path.is_file()
    }
    if not artifacts:
        raise CIError(f"{wasm_dir}: no .wasm artifacts found")
    return artifacts


def display_name(artifact: str) -> str:
    return artifact.replace("_", "-")
