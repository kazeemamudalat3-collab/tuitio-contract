from __future__ import annotations

import io
import json
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import check_wasm_size
from tuitio_ci.budgets import check_budgets, load_budget_config, validate_budget_config
from tuitio_ci.jsonio import CIError


def write_wasm(directory: Path, name: str, size: int) -> Path:
    path = directory / name
    path.write_bytes(b"\0" * size)
    return path


def budget_config(entries: dict[str, dict]) -> dict:
    return {"schema_version": 1, "contracts": entries}


class BudgetValidationTests(unittest.TestCase):
    def test_valid_config_is_normalized(self) -> None:
        raw = budget_config(
            {
                "institution_registry": {
                    "artifact": "institution_registry.wasm",
                    "budget_bytes": 1024,
                    "baseline_bytes": 1000,
                    "notes": "test",
                }
            }
        )
        normalized = validate_budget_config(raw)
        self.assertEqual(normalized["institution_registry"]["budget_bytes"], 1024)

    def test_rejects_wrong_schema_version(self) -> None:
        raw = budget_config({"a": {"artifact": "a.wasm", "budget_bytes": 1}})
        raw["schema_version"] = 2
        with self.assertRaises(CIError):
            validate_budget_config(raw)

    def test_rejects_zero_and_non_integer_budgets(self) -> None:
        for budget in (0, "100", True, -1):
            with self.subTest(budget=budget):
                raw = budget_config(
                    {"a": {"artifact": "a.wasm", "budget_bytes": budget}}
                )
                with self.assertRaises(CIError):
                    validate_budget_config(raw)

    def test_rejects_artifact_paths_and_duplicates(self) -> None:
        with self.assertRaises(CIError):
            validate_budget_config(
                budget_config({"a": {"artifact": "../a.wasm", "budget_bytes": 10}})
            )
        with self.assertRaises(CIError):
            validate_budget_config(
                budget_config(
                    {
                        "a": {"artifact": "same.wasm", "budget_bytes": 10},
                        "b": {"artifact": "same.wasm", "budget_bytes": 10},
                    }
                )
            )

    def test_rejects_unknown_field(self) -> None:
        with self.assertRaises(CIError):
            validate_budget_config(
                budget_config(
                    {"a": {"artifact": "a.wasm", "budget_bytes": 10, "budget": 10}}
                )
            )

    def test_rejects_malformed_json_file(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "budgets.json"
            path.write_text("{not json", encoding="utf-8")
            with self.assertRaises(CIError):
                load_budget_config(path)


class BudgetComparisonTests(unittest.TestCase):
    def test_within_budget(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            write_wasm(directory, "a.wasm", 100)
            write_wasm(directory, "b.wasm", 200)
            config = validate_budget_config(
                budget_config(
                    {
                        "a": {"artifact": "a.wasm", "budget_bytes": 100},
                        "b": {"artifact": "b.wasm", "budget_bytes": 300},
                    }
                )
            )
            results = check_budgets(config, directory)
            self.assertTrue(all(result["ok"] for result in results))

    def test_over_budget_is_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            write_wasm(directory, "a.wasm", 101)
            config = validate_budget_config(
                budget_config({"a": {"artifact": "a.wasm", "budget_bytes": 100}})
            )
            results = check_budgets(config, directory)
            self.assertFalse(results[0]["ok"])
            self.assertEqual(results[0]["headroom_bytes"], -1)

    def test_missing_artifact_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            config = validate_budget_config(
                budget_config({"a": {"artifact": "a.wasm", "budget_bytes": 100}})
            )
            with self.assertRaises(CIError):
                check_budgets(config, Path(tmp))

    def test_unbudgeted_artifact_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            write_wasm(directory, "a.wasm", 10)
            write_wasm(directory, "new_contract.wasm", 10)
            config = validate_budget_config(
                budget_config({"a": {"artifact": "a.wasm", "budget_bytes": 100}})
            )
            with self.assertRaises(CIError):
                check_budgets(config, directory)

    def test_multiple_contracts_one_over_budget(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            write_wasm(directory, "a.wasm", 10)
            write_wasm(directory, "b.wasm", 10)
            config = validate_budget_config(
                budget_config(
                    {
                        "a": {"artifact": "a.wasm", "budget_bytes": 100},
                        "b": {"artifact": "b.wasm", "budget_bytes": 5},
                    }
                )
            )
            results = check_budgets(config, directory)
            self.assertEqual(
                [result["contract"] for result in results if not result["ok"]], ["b"]
            )


class BudgetCliTests(unittest.TestCase):
    def test_exit_codes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            wasm_dir = directory / "wasm"
            wasm_dir.mkdir()
            write_wasm(wasm_dir, "a.wasm", 100)

            ok_config = directory / "ok.json"
            ok_config.write_text(
                json.dumps(
                    budget_config({"a": {"artifact": "a.wasm", "budget_bytes": 100}})
                ),
                encoding="utf-8",
            )
            over_config = directory / "over.json"
            over_config.write_text(
                json.dumps(
                    budget_config({"a": {"artifact": "a.wasm", "budget_bytes": 1}})
                ),
                encoding="utf-8",
            )
            invalid_config = directory / "invalid.json"
            invalid_config.write_text("{", encoding="utf-8")

            with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
                self.assertEqual(
                    check_wasm_size.main(
                        ["--config", str(ok_config), "--wasm-dir", str(wasm_dir)]
                    ),
                    0,
                )
                self.assertEqual(
                    check_wasm_size.main(
                        ["--config", str(over_config), "--wasm-dir", str(wasm_dir)]
                    ),
                    1,
                )
                self.assertEqual(
                    check_wasm_size.main(
                        ["--config", str(invalid_config), "--wasm-dir", str(wasm_dir)]
                    ),
                    2,
                )


if __name__ == "__main__":
    unittest.main()
