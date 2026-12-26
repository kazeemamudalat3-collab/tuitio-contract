from __future__ import annotations

import hashlib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from tuitio_ci.jsonio import CIError
from tuitio_ci.manifest import (
    update_manifest,
    validate_legacy_deployment,
    validate_manifest,
)
from tuitio_ci.verify import (
    fetch_onchain_hashes,
    load_local_hashes,
    verify_hash_records,
)

CONTRACT_A = "C" + "A" * 55
CONTRACT_B = "C" + "B" * 55
ADMIN = "G" + "A" * 55
COMMIT = "a" * 40
SHA_A = "a" * 64
SHA_B = "b" * 64


def wasm_record(artifact: str, sha: str, commit: str = COMMIT) -> dict:
    return {
        "package": artifact.removesuffix(".wasm").replace("_", "-"),
        "artifact": artifact,
        "sha256": sha,
        "source_commit": commit,
        "deployed_at": "2026-10-09T12:08:18Z",
        "built_with": {
            "rust": "1.96.0",
            "stellar_cli": "27.0.0",
            "soroban_sdk": "27.0.6",
        },
    }


def make_manifest(
    contracts: dict[str, str] | None = None,
    wasm: dict[str, dict] | None = None,
    network: str = "testnet",
) -> dict:
    contracts = contracts or {"alpha": CONTRACT_A, "beta": CONTRACT_B}
    if wasm is None:
        wasm = {
            "alpha": wasm_record("alpha.wasm", SHA_A),
            "beta": wasm_record("beta.wasm", SHA_B),
        }
    return {
        "schema_version": 1,
        "network": network,
        "rpc_url": "https://soroban-testnet.stellar.org",
        "network_passphrase": "Test SDF Network ; September 2015",
        "source_commit": COMMIT,
        "deployed_at": "2026-10-09T12:08:18Z",
        "admin": ADMIN,
        "dispute_window_seconds": 604800,
        "contracts": contracts,
        "wasm": wasm,
    }


class ManifestValidationTests(unittest.TestCase):
    def test_valid(self) -> None:
        validate_manifest(make_manifest())

    def test_rejects_missing_hash(self) -> None:
        manifest = make_manifest()
        del manifest["wasm"]["alpha"]["sha256"]
        with self.assertRaises(CIError):
            validate_manifest(manifest)

    def test_rejects_malformed_hash(self) -> None:
        for bad in ("A" * 64, "a" * 63, "z" * 64, 123):
            with self.subTest(bad=bad):
                manifest = make_manifest()
                manifest["wasm"]["alpha"]["sha256"] = bad
                with self.assertRaises(CIError):
                    validate_manifest(manifest)

    def test_rejects_missing_wasm_record(self) -> None:
        manifest = make_manifest()
        del manifest["wasm"]["beta"]
        with self.assertRaises(CIError):
            validate_manifest(manifest)

    def test_rejects_missing_contract_address(self) -> None:
        manifest = make_manifest()
        del manifest["contracts"]["beta"]
        with self.assertRaises(CIError):
            validate_manifest(manifest)

    def test_rejects_mainnet(self) -> None:
        with self.assertRaises(CIError):
            validate_manifest(make_manifest(network="mainnet"))

    def test_rejects_malformed_contract_address(self) -> None:
        manifest = make_manifest()
        manifest["contracts"]["alpha"] = "g" + "A" * 55
        with self.assertRaises(CIError):
            validate_manifest(manifest)

    def test_legacy_deployment_validation(self) -> None:
        legacy = {
            "network": "testnet",
            "version": "v0.2.0",
            "admin": ADMIN,
            "dispute_window_seconds": 604800,
            "contracts": {"alpha": CONTRACT_A},
            "token": {"contract": CONTRACT_B, "symbol": "XLM", "decimals": 7},
            "deployed_at": "2026-10-09T12:08:18Z",
        }
        validate_legacy_deployment(legacy)
        legacy["contracts"]["alpha"] = "not-an-address"
        with self.assertRaises(CIError):
            validate_legacy_deployment(legacy)


class HashRecordTests(unittest.TestCase):
    def test_matching_hashes(self) -> None:
        manifest = make_manifest()
        hashes = {"alpha": SHA_A, "beta": SHA_B}
        results = verify_hash_records(
            manifest,
            local_hashes=hashes,
            source_hashes=hashes,
            onchain_hashes=hashes,
        )
        self.assertTrue(all(result.ok for result in results))

    def test_local_mismatch(self) -> None:
        manifest = make_manifest()
        results = verify_hash_records(
            manifest,
            local_hashes={"alpha": SHA_B, "beta": SHA_B},
        )
        alpha = next(result for result in results if result.contract == "alpha")
        beta = next(result for result in results if result.contract == "beta")
        self.assertFalse(alpha.ok)
        self.assertIn("local build hash", alpha.detail)
        self.assertTrue(beta.ok)

    def test_multiple_contracts_one_mismatch(self) -> None:
        manifest = make_manifest()
        results = verify_hash_records(
            manifest,
            onchain_hashes={"alpha": SHA_A, "beta": "c" * 64},
        )
        self.assertEqual(
            [result.contract for result in results if not result.ok], ["beta"]
        )

    def test_missing_hash_input(self) -> None:
        manifest = make_manifest()
        results = verify_hash_records(manifest, source_hashes={"alpha": SHA_A})
        beta = next(result for result in results if result.contract == "beta")
        self.assertFalse(beta.ok)
        self.assertIn("source build hash is missing", beta.detail)

    def test_load_local_hashes_missing_artifact(self) -> None:
        manifest = make_manifest()
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            (directory / "alpha.wasm").write_bytes(b"alpha")
            with self.assertRaises(CIError):
                load_local_hashes(manifest, directory)

    def test_fetch_onchain_hashes_with_fake_runner(self) -> None:
        payload = b"deployed-bytecode"
        expected = hashlib.sha256(payload).hexdigest()
        manifest = make_manifest(
            wasm={
                "alpha": wasm_record("alpha.wasm", expected),
                "beta": wasm_record("beta.wasm", expected),
            }
        )

        def fake_run(command, capture_output=True, text=True):
            out_file = Path(command[command.index("--out-file") + 1])
            out_file.write_bytes(payload)
            return subprocess.CompletedProcess(command, 0, "", "")

        hashes = fetch_onchain_hashes(manifest, run=fake_run)
        self.assertEqual(hashes, {"alpha": expected, "beta": expected})

    def test_fetch_onchain_command_failure(self) -> None:
        manifest = make_manifest()

        def failing_run(command, capture_output=True, text=True):
            return subprocess.CompletedProcess(command, 1, "", "rpc unavailable")

        with self.assertRaises(CIError):
            fetch_onchain_hashes(manifest, run=failing_run)


class UpdateManifestTests(unittest.TestCase):
    def test_preserves_unrelated_records(self) -> None:
        current = make_manifest()
        current["version"] = "v0.2.0"
        current["token"] = {"contract": CONTRACT_B, "symbol": "XLM", "decimals": 7}
        current["contracts"]["other"] = "C" + "C" * 55
        current["wasm"]["other"] = wasm_record("other.wasm", "c" * 64)

        deployments = {
            "alpha": {
                "contract_id": "C" + "D" * 55,
                "package": "alpha",
                "artifact": "alpha.wasm",
                "sha256": "d" * 64,
                "source_commit": "b" * 40,
                "deployed_at": "2026-11-01T00:00:00Z",
                "built_with": {
                    "rust": "1.96.0",
                    "stellar_cli": "27.0.0",
                    "soroban_sdk": "27.0.6",
                },
            }
        }
        updated = update_manifest(
            current,
            network="testnet",
            rpc_url="https://soroban-testnet.stellar.org",
            network_passphrase="Test SDF Network ; September 2015",
            source_commit="b" * 40,
            deployed_at="2026-11-01T00:00:00Z",
            deployments=deployments,
            admin=ADMIN,
            dispute_window_seconds=604800,
        )
        validate_manifest(updated)
        self.assertEqual(updated["contracts"]["alpha"], "C" + "D" * 55)
        self.assertEqual(updated["contracts"]["other"], "C" + "C" * 55)
        self.assertEqual(updated["wasm"]["other"]["sha256"], "c" * 64)
        self.assertEqual(updated["token"]["symbol"], "XLM")
        self.assertNotIn("version", updated)

    def test_update_rejects_non_testnet_network(self) -> None:
        updated = update_manifest(
            None,
            network="mainnet",
            rpc_url="https://example.invalid",
            network_passphrase="Public Global Stellar Network ; September 2015",
            source_commit=COMMIT,
            deployed_at="2026-10-09T12:08:18Z",
            deployments={
                "alpha": {
                    "contract_id": CONTRACT_A,
                    "package": "alpha",
                    "artifact": "alpha.wasm",
                    "sha256": SHA_A,
                    "built_with": {
                        "rust": "1.96.0",
                        "stellar_cli": "27.0.0",
                        "soroban_sdk": "27.0.6",
                    },
                }
            },
        )
        with self.assertRaises(CIError):
            validate_manifest(updated)


if __name__ == "__main__":
    unittest.main()
