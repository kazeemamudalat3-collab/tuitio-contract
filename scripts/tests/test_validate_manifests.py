from __future__ import annotations

import io
import json
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import validate_manifests

REPO = Path(__file__).resolve().parents[2]
BUDGETS = REPO / "config" / "wasm-budgets.json"
MANIFEST = REPO / "deployments" / "testnet-addresses.json"
LEGACY = REPO / "deployments" / "testnet.json"


class ValidateManifestsCliTests(unittest.TestCase):
    def run_cli(self, budgets: Path, manifest: Path, legacy: Path) -> int:
        with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            return validate_manifests.main(
                [
                    "--budgets",
                    str(budgets),
                    "--manifest",
                    str(manifest),
                    "--legacy",
                    str(legacy),
                ]
            )

    def test_repository_files_are_valid(self) -> None:
        self.assertEqual(self.run_cli(BUDGETS, MANIFEST, LEGACY), 0)

    def test_invalid_budget_config(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "budgets.json"
            data = json.loads(BUDGETS.read_text(encoding="utf-8"))
            data["schema_version"] = 99
            path.write_text(json.dumps(data), encoding="utf-8")
            self.assertEqual(self.run_cli(path, MANIFEST, LEGACY), 1)

    def test_invalid_manifest(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "manifest.json"
            data = json.loads(MANIFEST.read_text(encoding="utf-8"))
            data["wasm"]["institution_registry"]["sha256"] = "not-a-hash"
            path.write_text(json.dumps(data), encoding="utf-8")
            self.assertEqual(self.run_cli(BUDGETS, path, LEGACY), 1)

    def test_missing_manifest(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(
                self.run_cli(BUDGETS, Path(tmp) / "absent.json", LEGACY), 1
            )

    def test_invalid_legacy_record(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "testnet.json"
            data = json.loads(LEGACY.read_text(encoding="utf-8"))
            data["contracts"]["institution_registry"] = "invalid"
            path.write_text(json.dumps(data), encoding="utf-8")
            self.assertEqual(self.run_cli(BUDGETS, MANIFEST, path), 1)


if __name__ == "__main__":
    unittest.main()
