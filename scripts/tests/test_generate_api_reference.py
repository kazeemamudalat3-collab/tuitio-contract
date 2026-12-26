from __future__ import annotations

import io
import shutil
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import generate_api_reference
from tuitio_ci.jsonio import CIError
from tuitio_ci.spec import (
    clean_doc,
    load_contract_spec,
    parse_contract_spec,
    render_reference,
)

FIXTURES = Path(__file__).resolve().parent / "fixtures" / "spec"


class RenderTests(unittest.TestCase):
    def setUp(self) -> None:
        self.spec = load_contract_spec(FIXTURES / "sample_registry.json")
        self.output = render_reference([self.spec])

    def test_contract_and_entrypoint_headings(self) -> None:
        self.assertIn("## sample-registry", self.output)
        self.assertIn("#### `sample_registry.initialize`", self.output)
        self.assertIn("#### `sample_registry.list`", self.output)

    def test_parameters_and_returns(self) -> None:
        self.assertIn("| `admin` | `address` | Registry admin. |", self.output)
        self.assertIn(
            "Result&lt;`()`, [`SampleError`](#errors-sample-registry-sampleerror)&gt;",
            self.output,
        )
        self.assertIn("Vec&lt;`address`&gt;", self.output)
        self.assertIn("Option&lt;`address`&gt;", self.output)

    def test_error_codes_and_descriptions(self) -> None:
        self.assertIn("#### Error `SampleError`", self.output)
        self.assertIn("`NotAdmin`", self.output)
        self.assertIn("Caller is not admin.", self.output)
        self.assertIn("`NotFound`", self.output)
        self.assertIn("No such item.", self.output)

    def test_types_and_links(self) -> None:
        self.assertIn("#### Struct `Item`", self.output)
        self.assertIn("| `id` | `u64` | Identifier. |", self.output)
        self.assertIn("[`Status`](#type-sample-registry-status)", self.output)
        self.assertIn("#### Enum `Status`", self.output)
        self.assertIn("#### Union `DataKey`", self.output)
        self.assertIn("| `Item` | `u64` | Item key. |", self.output)

    def test_events(self) -> None:
        self.assertIn("#### Event `AdminChanged`", self.output)
        self.assertIn("Topics: `admin_changed`", self.output)

    def test_non_ascii_doc_escapes_are_decoded(self) -> None:
        self.assertIn("Uses an em dash — in its doc.", self.output)
        self.assertNotIn("\\xe2", self.output)

    def test_escaped_newlines_and_bytes_are_decoded(self) -> None:
        self.assertEqual(clean_doc(r"line one\nline two"), "line one\nline two")
        self.assertEqual(clean_doc(r"slow \xe2\x80\x94 down"), "slow — down")
        self.assertNotIn("\\n", self.output)


class GeneratorCliTests(unittest.TestCase):
    def _spec_dir(self, directory: Path) -> Path:
        spec_dir = directory / "spec"
        spec_dir.mkdir()
        shutil.copy(
            FIXTURES / "sample_registry.json", spec_dir / "sample_registry.json"
        )
        return spec_dir

    def test_generate_and_check(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            spec_dir = self._spec_dir(directory)
            output = directory / "api-reference.md"

            with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
                self.assertEqual(
                    generate_api_reference.main(
                        ["--spec-dir", str(spec_dir), "--output", str(output)]
                    ),
                    0,
                )
                self.assertTrue(output.is_file())
                self.assertEqual(
                    generate_api_reference.main(
                        [
                            "--spec-dir",
                            str(spec_dir),
                            "--output",
                            str(output),
                            "--check",
                        ]
                    ),
                    0,
                )

                output.write_text(
                    output.read_text(encoding="utf-8") + "\ndrift\n", encoding="utf-8"
                )
                self.assertEqual(
                    generate_api_reference.main(
                        [
                            "--spec-dir",
                            str(spec_dir),
                            "--output",
                            str(output),
                            "--check",
                        ]
                    ),
                    1,
                )

    def test_malformed_spec_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            spec_dir = directory / "spec"
            spec_dir.mkdir()
            (spec_dir / "broken.json").write_text("{", encoding="utf-8")
            with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
                self.assertEqual(
                    generate_api_reference.main(
                        [
                            "--spec-dir",
                            str(spec_dir),
                            "--output",
                            str(directory / "out.md"),
                        ]
                    ),
                    2,
                )

    def test_multiple_contracts(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            spec_dir = self._spec_dir(directory)
            shutil.copy(
                FIXTURES / "sample_registry.json", spec_dir / "sample_escrow.json"
            )
            specs = [
                load_contract_spec(path) for path in sorted(spec_dir.glob("*.json"))
            ]
            output = render_reference(specs)
            self.assertIn("## sample-registry", output)
            self.assertIn("## sample-escrow", output)


class SpecValidationTests(unittest.TestCase):
    def test_missing_entrypoint_name_fails(self) -> None:
        with self.assertRaises(CIError):
            parse_contract_spec(
                [{"function_v0": {"inputs": [], "outputs": ["u32"]}}],
                "bad",
            )

    def test_unsupported_type_fails(self) -> None:
        with self.assertRaises(CIError):
            parse_contract_spec(
                [
                    {
                        "function_v0": {
                            "name": "bad",
                            "inputs": [],
                            "outputs": [
                                {"map": {"key_type": "u32", "value_type": "u32"}}
                            ],
                        }
                    }
                ],
                "bad",
            )

    def test_undefined_type_reference_fails(self) -> None:
        with self.assertRaises(CIError):
            parse_contract_spec(
                [
                    {
                        "function_v0": {
                            "name": "bad",
                            "inputs": [],
                            "outputs": [{"udt": {"name": "Missing"}}],
                        }
                    }
                ],
                "bad",
            )

    def test_duplicate_entrypoint_fails(self) -> None:
        function = {
            "function_v0": {
                "name": "same",
                "inputs": [],
                "outputs": ["u32"],
            }
        }
        with self.assertRaises(CIError):
            parse_contract_spec([function, function], "bad")

    def test_no_entrypoints_fails(self) -> None:
        with self.assertRaises(CIError):
            parse_contract_spec(
                [{"udt_struct_v0": {"name": "OnlyType", "fields": []}}],
                "bad",
            )

    def test_result_error_must_be_an_error_enum(self) -> None:
        spec = parse_contract_spec(
            [
                {
                    "function_v0": {
                        "name": "bad",
                        "inputs": [],
                        "outputs": [
                            {
                                "result": {
                                    "ok_type": "void",
                                    "error_type": {"udt": {"name": "NotAnError"}},
                                }
                            }
                        ],
                    }
                },
                {"udt_struct_v0": {"name": "NotAnError", "fields": []}},
            ],
            "bad",
        )
        with self.assertRaises(CIError):
            render_reference([spec])


if __name__ == "__main__":
    unittest.main()
