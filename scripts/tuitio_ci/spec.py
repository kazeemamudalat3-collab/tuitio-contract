"""Parse Soroban contract spec JSON and render a browsable API reference."""

from __future__ import annotations

import re
from collections.abc import Iterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .contracts import display_name
from .jsonio import CIError, load_json

KNOWN_ENTRY_KINDS = {
    "function_v0",
    "udt_struct_v0",
    "udt_enum_v0",
    "udt_union_v0",
    "udt_error_enum_v0",
    "event_v0",
}


@dataclass(frozen=True)
class Param:
    name: str
    type: Any
    doc: str = ""


@dataclass(frozen=True)
class Case:
    name: str
    value: int
    doc: str = ""


@dataclass(frozen=True)
class UnionCase:
    name: str
    doc: str = ""
    payload: tuple[Any, ...] | None = None


@dataclass(frozen=True)
class EventParam:
    name: str
    type: Any
    doc: str = ""
    location: str = "data"


@dataclass
class FunctionEntry:
    name: str
    doc: str
    inputs: list[Param]
    output: Any


@dataclass
class StructDef:
    name: str
    doc: str
    fields: list[Param]


@dataclass
class EnumDef:
    name: str
    doc: str
    cases: list[Case]


@dataclass
class UnionDef:
    name: str
    doc: str
    cases: list[UnionCase]


@dataclass
class ErrorDef:
    name: str
    doc: str
    cases: list[Case]


@dataclass
class EventDef:
    name: str
    doc: str
    topics: list[str]
    params: list[EventParam]


@dataclass
class ContractSpec:
    name: str
    functions: list[FunctionEntry] = field(default_factory=list)
    structs: list[StructDef] = field(default_factory=list)
    enums: list[EnumDef] = field(default_factory=list)
    unions: list[UnionDef] = field(default_factory=list)
    errors: list[ErrorDef] = field(default_factory=list)
    events: list[EventDef] = field(default_factory=list)
    skipped_kinds: list[str] = field(default_factory=list)


# --------------------------------------------------------------------------- #
# Parsing
# --------------------------------------------------------------------------- #


def _require_dict(value: Any, context: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise CIError(f"{context}: expected an object, got {type(value).__name__}")
    return value


def _require_list(value: Any, context: str) -> list[Any]:
    if not isinstance(value, list):
        raise CIError(f"{context}: expected a list, got {type(value).__name__}")
    return value


def _require_str(value: Any, context: str) -> str:
    if not isinstance(value, str) or not value:
        raise CIError(f"{context}: expected a non-empty string")
    return value


def _optional_str(value: Any, context: str) -> str:
    if value is None:
        return ""
    if not isinstance(value, str):
        raise CIError(f"{context}: expected a string")
    return value


def _require_int(value: Any, context: str) -> int:
    if not isinstance(value, int) or isinstance(value, bool):
        raise CIError(f"{context}: expected an integer")
    return value


def _schema_name(value: dict[str, Any], context: str) -> str:
    return _require_str(value.get("name"), f"{context}.name")


def _validate_type(value: Any, context: str) -> None:
    """Reject spec type shapes the renderer cannot describe faithfully."""
    if isinstance(value, str):
        if not value:
            raise CIError(f"{context}: empty type name")
        return
    if not isinstance(value, dict):
        raise CIError(f"{context}: unsupported type {value!r}")
    if len(value) != 1:
        raise CIError(
            f"{context}: type object must have exactly one key, got {sorted(value)}"
        )

    kind, payload = next(iter(value.items()))
    if kind == "vec":
        payload = _require_dict(payload, f"{context}.vec")
        if "element_type" not in payload:
            raise CIError(f"{context}.vec: missing element_type")
        _validate_type(payload["element_type"], f"{context}.vec.element_type")
    elif kind == "option":
        payload = _require_dict(payload, f"{context}.option")
        if "value_type" not in payload:
            raise CIError(f"{context}.option: missing value_type")
        _validate_type(payload["value_type"], f"{context}.option.value_type")
    elif kind == "result":
        payload = _require_dict(payload, f"{context}.result")
        for field_name in ("ok_type", "error_type"):
            if field_name not in payload:
                raise CIError(f"{context}.result: missing {field_name}")
            _validate_type(payload[field_name], f"{context}.result.{field_name}")
    elif kind == "udt":
        payload = _require_dict(payload, f"{context}.udt")
        _require_str(payload.get("name"), f"{context}.udt.name")
    elif kind == "tuple_v0":
        payload = _require_dict(payload, f"{context}.tuple_v0")
        types = _require_list(payload.get("type_"), f"{context}.tuple_v0.type_")
        for index, item in enumerate(types):
            _validate_type(item, f"{context}.tuple_v0.type_[{index}]")
    elif kind == "void_v0":
        _require_dict(payload, f"{context}.void_v0")
    else:
        raise CIError(f"{context}: unsupported type variant {kind!r}")


def _iter_udt_names(value: Any) -> Iterator[str]:
    if isinstance(value, str):
        return
    kind, payload = next(iter(value.items()))
    if kind == "udt":
        yield payload["name"]
    elif kind == "vec":
        yield from _iter_udt_names(payload["element_type"])
    elif kind == "option":
        yield from _iter_udt_names(payload["value_type"])
    elif kind == "result":
        yield from _iter_udt_names(payload["ok_type"])
        yield from _iter_udt_names(payload["error_type"])
    elif kind == "tuple_v0":
        for item in payload["type_"]:
            yield from _iter_udt_names(item)


def _parse_param(value: Any, context: str) -> Param:
    value = _require_dict(value, context)
    if "type_" not in value:
        raise CIError(f"{context}: missing type_")
    _validate_type(value["type_"], f"{context}.type_")
    return Param(
        name=_require_str(value.get("name"), f"{context}.name"),
        type=value["type_"],
        doc=_optional_str(value.get("doc"), f"{context}.doc"),
    )


def _parse_function(value: dict[str, Any], context: str) -> FunctionEntry:
    inputs_raw = _require_list(value.get("inputs"), f"{context}.inputs")
    outputs_raw = _require_list(value.get("outputs"), f"{context}.outputs")

    inputs: list[Param] = []
    seen_inputs: set[str] = set()
    for index, raw in enumerate(inputs_raw):
        param = _parse_param(raw, f"{context}.inputs[{index}]")
        if param.name in seen_inputs:
            raise CIError(f"{context}: duplicate input name {param.name!r}")
        seen_inputs.add(param.name)
        inputs.append(param)

    if not outputs_raw:
        output: Any = {"void_v0": {}}
    elif len(outputs_raw) == 1:
        output = outputs_raw[0]
        _validate_type(output, f"{context}.outputs[0]")
    else:
        output = {"tuple_v0": {"type_": outputs_raw}}
        _validate_type(output, f"{context}.outputs")

    return FunctionEntry(
        name=_schema_name(value, context),
        doc=_optional_str(value.get("doc"), f"{context}.doc"),
        inputs=inputs,
        output=output,
    )


def _parse_struct(value: dict[str, Any], context: str) -> StructDef:
    fields_raw = _require_list(value.get("fields"), f"{context}.fields")
    fields: list[Param] = []
    seen: set[str] = set()
    for index, raw in enumerate(fields_raw):
        param = _parse_param(raw, f"{context}.fields[{index}]")
        if param.name in seen:
            raise CIError(f"{context}: duplicate field name {param.name!r}")
        seen.add(param.name)
        fields.append(param)
    return StructDef(
        name=_schema_name(value, context),
        doc=_optional_str(value.get("doc"), f"{context}.doc"),
        fields=fields,
    )


def _parse_cases(value: dict[str, Any], context: str) -> list[Case]:
    cases_raw = _require_list(value.get("cases"), f"{context}.cases")
    if not cases_raw:
        raise CIError(f"{context}: enum has no cases")
    cases: list[Case] = []
    seen_names: set[str] = set()
    seen_values: set[int] = set()
    for index, raw in enumerate(cases_raw):
        raw = _require_dict(raw, f"{context}.cases[{index}]")
        name = _require_str(raw.get("name"), f"{context}.cases[{index}].name")
        number = _require_int(raw.get("value"), f"{context}.cases[{index}].value")
        if name in seen_names:
            raise CIError(f"{context}: duplicate case name {name!r}")
        if number in seen_values:
            raise CIError(f"{context}: duplicate case value {number}")
        seen_names.add(name)
        seen_values.add(number)
        cases.append(
            Case(
                name=name,
                value=number,
                doc=_optional_str(raw.get("doc"), f"{context}.cases[{index}].doc"),
            )
        )
    return cases


def _parse_enum(value: dict[str, Any], context: str) -> EnumDef:
    return EnumDef(
        name=_schema_name(value, context),
        doc=_optional_str(value.get("doc"), f"{context}.doc"),
        cases=_parse_cases(value, context),
    )


def _parse_error_enum(value: dict[str, Any], context: str) -> ErrorDef:
    return ErrorDef(
        name=_schema_name(value, context),
        doc=_optional_str(value.get("doc"), f"{context}.doc"),
        cases=_parse_cases(value, context),
    )


def _parse_union(value: dict[str, Any], context: str) -> UnionDef:
    cases_raw = _require_list(value.get("cases"), f"{context}.cases")
    cases: list[UnionCase] = []
    seen: set[str] = set()
    for index, raw in enumerate(cases_raw):
        case_context = f"{context}.cases[{index}]"
        raw = _require_dict(raw, case_context)
        if len(raw) != 1:
            raise CIError(f"{case_context}: union case must have exactly one variant")
        kind, payload = next(iter(raw.items()))
        payload = _require_dict(payload, f"{case_context}.{kind}")
        name = _require_str(payload.get("name"), f"{case_context}.name")
        if name in seen:
            raise CIError(f"{context}: duplicate union case name {name!r}")
        seen.add(name)
        doc = _optional_str(payload.get("doc"), f"{case_context}.doc")

        if kind == "void_v0":
            cases.append(UnionCase(name=name, doc=doc))
        elif kind == "tuple_v0":
            types = _require_list(payload.get("type_"), f"{case_context}.type_")
            for type_index, item in enumerate(types):
                _validate_type(item, f"{case_context}.type_[{type_index}]")
            cases.append(UnionCase(name=name, doc=doc, payload=tuple(types)))
        else:
            raise CIError(f"{case_context}: unsupported union variant {kind!r}")
    if not cases:
        raise CIError(f"{context}: union has no cases")
    return UnionDef(
        name=_schema_name(value, context),
        doc=_optional_str(value.get("doc"), f"{context}.doc"),
        cases=cases,
    )


def _parse_event(value: dict[str, Any], context: str) -> EventDef:
    topics = [
        _require_str(topic, f"{context}.prefix_topics[{index}]")
        for index, topic in enumerate(
            _require_list(value.get("prefix_topics"), f"{context}.prefix_topics")
        )
    ]
    params: list[EventParam] = []
    seen: set[str] = set()
    for index, raw in enumerate(
        _require_list(value.get("params"), f"{context}.params")
    ):
        param_context = f"{context}.params[{index}]"
        raw = _require_dict(raw, param_context)
        if "type_" not in raw:
            raise CIError(f"{param_context}: missing type_")
        _validate_type(raw["type_"], f"{param_context}.type_")
        name = _require_str(raw.get("name"), f"{param_context}.name")
        if name in seen:
            raise CIError(f"{context}: duplicate event param {name!r}")
        seen.add(name)
        params.append(
            EventParam(
                name=name,
                type=raw["type_"],
                doc=_optional_str(raw.get("doc"), f"{param_context}.doc"),
                location=_optional_str(raw.get("location"), f"{param_context}.location")
                or "data",
            )
        )
    return EventDef(
        name=_schema_name(value, context),
        doc=_optional_str(value.get("doc"), f"{context}.doc"),
        topics=topics,
        params=params,
    )


def parse_contract_spec(data: Any, contract: str) -> ContractSpec:
    if not isinstance(data, list) or not data:
        raise CIError(f"{contract}: spec must be a non-empty list of entries")

    spec = ContractSpec(name=contract)
    for index, entry in enumerate(data):
        context = f"{contract}: spec[{index}]"
        entry = _require_dict(entry, context)
        if len(entry) != 1:
            raise CIError(f"{context}: spec entry must have exactly one key")
        kind, value = next(iter(entry.items()))
        value = _require_dict(value, f"{context}.{kind}")

        if kind == "function_v0":
            spec.functions.append(_parse_function(value, f"{context}.function_v0"))
        elif kind == "udt_struct_v0":
            spec.structs.append(_parse_struct(value, f"{context}.udt_struct_v0"))
        elif kind == "udt_enum_v0":
            spec.enums.append(_parse_enum(value, f"{context}.udt_enum_v0"))
        elif kind == "udt_union_v0":
            spec.unions.append(_parse_union(value, f"{context}.udt_union_v0"))
        elif kind == "udt_error_enum_v0":
            spec.errors.append(_parse_error_enum(value, f"{context}.udt_error_enum_v0"))
        elif kind == "event_v0":
            spec.events.append(_parse_event(value, f"{context}.event_v0"))
        else:
            spec.skipped_kinds.append(kind)

    if not spec.functions:
        raise CIError(f"{contract}: spec contains no entrypoints")

    _validate_references(spec)
    spec.functions.sort(key=lambda item: item.name)
    spec.structs.sort(key=lambda item: item.name)
    spec.enums.sort(key=lambda item: item.name)
    spec.unions.sort(key=lambda item: item.name)
    spec.errors.sort(key=lambda item: item.name)
    spec.events.sort(key=lambda item: item.name)
    return spec


def _validate_references(spec: ContractSpec) -> None:
    type_names: dict[str, str] = {}
    for kind, items in (
        ("struct", spec.structs),
        ("enum", spec.enums),
        ("union", spec.unions),
    ):
        for item in items:
            if item.name in type_names:
                raise CIError(
                    f"{spec.name}: type {item.name!r} is defined more than once "
                    f"({type_names[item.name]} and {kind})"
                )
            type_names[item.name] = kind

    error_names = {item.name for item in spec.errors}
    for name in error_names & set(type_names):
        raise CIError(f"{spec.name}: error enum {name!r} collides with a type name")

    referenced: set[str] = set()
    for function in spec.functions:
        for param in function.inputs:
            referenced.update(_iter_udt_names(param.type))
        referenced.update(_iter_udt_names(function.output))
    for struct in spec.structs:
        for item in struct.fields:
            referenced.update(_iter_udt_names(item.type))
    for union in spec.unions:
        for case in union.cases:
            for item in case.payload or ():
                referenced.update(_iter_udt_names(item))
    for event in spec.events:
        for item in event.params:
            referenced.update(_iter_udt_names(item.type))

    unknown = sorted(referenced - set(type_names) - error_names)
    if unknown:
        raise CIError(
            f"{spec.name}: spec references undefined type(s): {', '.join(unknown)}"
        )

    function_names: set[str] = set()
    for function in spec.functions:
        if function.name in function_names:
            raise CIError(f"{spec.name}: duplicate entrypoint {function.name!r}")
        function_names.add(function.name)


def load_contract_spec(path: Path) -> ContractSpec:
    path = Path(path)
    return parse_contract_spec(load_json(path), path.stem)


# --------------------------------------------------------------------------- #
# Rendering
# --------------------------------------------------------------------------- #


def _slug(value: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", value.lower()).strip("-")


def clean_doc(text: str) -> str:
    """Decode the escaped bytes and newlines the spec stores in doc strings."""
    result = bytearray()
    index = 0
    while index < len(text):
        if text[index] == "\\" and index + 1 < len(text):
            marker = text[index + 1]
            if (
                marker == "x"
                and index + 3 < len(text)
                and all(
                    char in "0123456789abcdefABCDEF"
                    for char in text[index + 2 : index + 4]
                )
            ):
                result.append(int(text[index + 2 : index + 4], 16))
                index += 4
                continue
            escapes = {"n": 10, "t": 9, "r": 13, "\\": 92, '"': 34}
            if marker in escapes:
                result.append(escapes[marker])
                index += 2
                continue
        result.extend(text[index].encode("utf-8"))
        index += 1
    return result.decode("utf-8", errors="replace")


def _cell(text: str) -> str:
    text = clean_doc(text).strip()
    if not text:
        return "—"
    return text.replace("|", "\\|").replace("\n", "<br>")


def _paragraph(text: str) -> str:
    return clean_doc(text).strip()


def _result_parts(value: Any) -> tuple[Any, Any] | None:
    if isinstance(value, dict) and "result" in value:
        return value["result"]["ok_type"], value["result"]["error_type"]
    return None


def _udt_name(value: Any) -> str | None:
    if isinstance(value, dict) and "udt" in value:
        return value["udt"]["name"]
    return None


def _type_anchor(spec: ContractSpec, name: str) -> str | None:
    contract = _slug(spec.name)
    if any(item.name == name for item in spec.structs):
        return f"type-{contract}-{_slug(name)}"
    if any(item.name == name for item in spec.enums):
        return f"type-{contract}-{_slug(name)}"
    if any(item.name == name for item in spec.unions):
        return f"type-{contract}-{_slug(name)}"
    if any(item.name == name for item in spec.errors):
        return f"errors-{contract}-{_slug(name)}"
    return None


def format_type_code(value: Any) -> str:
    if isinstance(value, str):
        return "()" if value == "void" else value
    kind, payload = next(iter(value.items()))
    if kind == "vec":
        return f"Vec<{format_type_code(payload['element_type'])}>"
    if kind == "option":
        return f"Option<{format_type_code(payload['value_type'])}>"
    if kind == "result":
        return (
            f"Result<{format_type_code(payload['ok_type'])}, "
            f"{format_type_code(payload['error_type'])}>"
        )
    if kind == "udt":
        return payload["name"]
    if kind == "tuple_v0":
        return (
            "(" + ", ".join(format_type_code(item) for item in payload["type_"]) + ")"
        )
    if kind == "void_v0":
        return "()"
    raise CIError(f"unsupported type variant {kind!r}")


def format_type_md(value: Any, spec: ContractSpec) -> str:
    if isinstance(value, str):
        return "`()`" if value == "void" else f"`{value}`"
    kind, payload = next(iter(value.items()))
    if kind == "vec":
        return f"Vec&lt;{format_type_md(payload['element_type'], spec)}&gt;"
    if kind == "option":
        return f"Option&lt;{format_type_md(payload['value_type'], spec)}&gt;"
    if kind == "result":
        return (
            f"Result&lt;{format_type_md(payload['ok_type'], spec)}, "
            f"{format_type_md(payload['error_type'], spec)}&gt;"
        )
    if kind == "udt":
        name = payload["name"]
        anchor = _type_anchor(spec, name)
        if anchor:
            return f"[`{name}`](#{anchor})"
        return f"`{name}`"
    if kind == "tuple_v0":
        return (
            "("
            + ", ".join(format_type_md(item, spec) for item in payload["type_"])
            + ")"
        )
    if kind == "void_v0":
        return "`()`"
    raise CIError(f"unsupported type variant {kind!r}")


def _signature(spec: ContractSpec, function: FunctionEntry) -> str:
    params = ", ".join(
        f"{item.name}: {format_type_code(item.type)}" for item in function.inputs
    )
    return f"{function.name}({params}) -> {format_type_code(function.output)}"


def _render_function(
    spec: ContractSpec, function: FunctionEntry, lines: list[str]
) -> None:
    contract = _slug(spec.name)
    lines.append(f'<a id="entry-{contract}-{_slug(function.name)}"></a>')
    lines.append(f"#### `{spec.name}.{function.name}`")
    lines.append("")
    lines.append("```text")
    lines.append(_signature(spec, function))
    lines.append("```")
    lines.append("")

    doc = _paragraph(function.doc)
    if doc:
        lines.append(doc)
        lines.append("")

    lines.append("| Parameter | Type | Description |")
    lines.append("|---|---|---|")
    if function.inputs:
        for param in function.inputs:
            lines.append(
                f"| `{param.name}` | {format_type_md(param.type, spec)} | {_cell(param.doc)} |"
            )
    else:
        lines.append("| — | — | No parameters. |")
    lines.append("")

    result = _result_parts(function.output)
    lines.append("**Returns**")
    lines.append("")
    if result is None:
        if isinstance(function.output, dict) and "void_v0" in function.output:
            lines.append("No return value.")
        else:
            lines.append(format_type_md(function.output, spec))
    else:
        ok_type, error_type = result
        ok_md = format_type_md(ok_type, spec)
        error_md = format_type_md(error_type, spec)
        if isinstance(ok_type, str) and ok_type == "void":
            lines.append(f"Result&lt;{ok_md}, {error_md}&gt; — no value on success.")
        else:
            lines.append(f"Result&lt;{ok_md}, {error_md}&gt;")
    lines.append("")

    error_name = _udt_name(result[1]) if result else None
    if error_name:
        error_def = next(
            (item for item in spec.errors if item.name == error_name), None
        )
        if error_def is None:
            raise CIError(
                f"{spec.name}.{function.name}: result references {error_name!r}, "
                "but the spec does not define that error enum"
            )
        links = ", ".join(
            f"[{case.value} `{case.name}`](#error-{contract}-{_slug(error_def.name)}-{case.value})"
            for case in error_def.cases
        )
        lines.append(f"**Errors** — {links}")
        lines.append("")


def _render_types(spec: ContractSpec, lines: list[str]) -> None:
    contract = _slug(spec.name)
    lines.append(f'<a id="types-{contract}"></a>')
    lines.append("### Types")
    lines.append("")

    if not (spec.structs or spec.enums or spec.unions):
        lines.append("No custom types are exposed.")
        lines.append("")
        return

    for struct in spec.structs:
        lines.append(f'<a id="type-{contract}-{_slug(struct.name)}"></a>')
        lines.append(f"#### Struct `{struct.name}`")
        lines.append("")
        doc = _paragraph(struct.doc)
        if doc:
            lines.append(doc)
            lines.append("")
        lines.append("| Field | Type | Description |")
        lines.append("|---|---|---|")
        for item in struct.fields:
            lines.append(
                f"| `{item.name}` | {format_type_md(item.type, spec)} | {_cell(item.doc)} |"
            )
        lines.append("")

    for enum in spec.enums:
        lines.append(f'<a id="type-{contract}-{_slug(enum.name)}"></a>')
        lines.append(f"#### Enum `{enum.name}`")
        lines.append("")
        doc = _paragraph(enum.doc)
        if doc:
            lines.append(doc)
            lines.append("")
        lines.append("| Value | Name | Description |")
        lines.append("|---:|---|---|")
        for case in enum.cases:
            lines.append(f"| {case.value} | `{case.name}` | {_cell(case.doc)} |")
        lines.append("")

    for union in spec.unions:
        lines.append(f'<a id="type-{contract}-{_slug(union.name)}"></a>')
        lines.append(f"#### Union `{union.name}`")
        lines.append("")
        doc = _paragraph(union.doc)
        if doc:
            lines.append(doc)
            lines.append("")
        lines.append("| Variant | Payload | Description |")
        lines.append("|---|---|---|")
        for case in union.cases:
            if case.payload is None:
                payload = "`()`"
            elif len(case.payload) == 1:
                payload = format_type_md(case.payload[0], spec)
            else:
                payload = (
                    "("
                    + ", ".join(format_type_md(item, spec) for item in case.payload)
                    + ")"
                )
            lines.append(f"| `{case.name}` | {payload} | {_cell(case.doc)} |")
        lines.append("")


def _render_errors(spec: ContractSpec, lines: list[str]) -> None:
    contract = _slug(spec.name)
    lines.append(f'<a id="errors-{contract}"></a>')
    lines.append("### Errors")
    lines.append("")

    if not spec.errors:
        lines.append("This contract has no `contracterror` enum.")
        lines.append("")
        return

    for error in spec.errors:
        lines.append(f'<a id="errors-{contract}-{_slug(error.name)}"></a>')
        lines.append(f"#### Error `{error.name}`")
        lines.append("")
        doc = _paragraph(error.doc)
        if doc:
            lines.append(doc)
            lines.append("")
        lines.append("| Code | Name | Description |")
        lines.append("|---:|---|---|")
        for case in error.cases:
            lines.append(
                f'| <a id="error-{contract}-{_slug(error.name)}-{case.value}"></a>{case.value} '
                f"| `{case.name}` | {_cell(case.doc)} |"
            )
        lines.append("")


def _render_events(spec: ContractSpec, lines: list[str]) -> None:
    contract = _slug(spec.name)
    lines.append(f'<a id="events-{contract}"></a>')
    lines.append("### Events")
    lines.append("")

    if not spec.events:
        lines.append("This contract emits no events.")
        lines.append("")
        return

    for event in spec.events:
        lines.append(f'<a id="event-{contract}-{_slug(event.name)}"></a>')
        lines.append(f"#### Event `{event.name}`")
        lines.append("")
        doc = _paragraph(event.doc)
        if doc:
            lines.append(doc)
            lines.append("")
        if event.topics:
            lines.append("Topics: " + ", ".join(f"`{topic}`" for topic in event.topics))
            lines.append("")
        lines.append("| Parameter | Type | Location | Description |")
        lines.append("|---|---|---|---|")
        for item in event.params:
            lines.append(
                f"| `{item.name}` | {format_type_md(item.type, spec)} | `{item.location}` | "
                f"{_cell(item.doc)} |"
            )
        lines.append("")


def _render_contract(spec: ContractSpec, lines: list[str]) -> None:
    contract = _slug(spec.name)
    lines.append(f'<a id="contract-{contract}"></a>')
    lines.append(f"## {display_name(spec.name)}")
    lines.append("")
    lines.append(f"Generated from `{spec.name}.wasm`.")
    lines.append("")
    lines.append("| Summary | |")
    lines.append("|---|---|")
    lines.append(f"| Entrypoints | {len(spec.functions)} |")
    lines.append(
        f"| Types | {len(spec.structs) + len(spec.enums) + len(spec.unions)} |"
    )
    lines.append(f"| Error enums | {len(spec.errors)} |")
    lines.append(f"| Events | {len(spec.events)} |")
    lines.append("")

    lines.append(f'<a id="entrypoints-{contract}"></a>')
    lines.append("### Entrypoints")
    lines.append("")
    for function in spec.functions:
        _render_function(spec, function, lines)

    _render_types(spec, lines)
    _render_errors(spec, lines)
    _render_events(spec, lines)


_HEADER = """<!-- Generated by scripts/generate_api_reference.py from Soroban contract spec JSON. Do not edit by hand. -->
# Contract API reference

This page is generated from the contract spec JSON embedded in the optimized
contract WASM artifacts. It describes only what the contracts expose: entrypoint
names, parameter and return types, error codes, custom types and events. Doc
text comes from the contracts' Rust comments.

Regenerate it after changing a contract:

```bash
./scripts/build_contracts.sh
python3 scripts/generate_api_reference.py
```

Check that the committed copy matches the built contracts:

```bash
python3 scripts/generate_api_reference.py --check
```

## Contents
"""


def render_reference(specs: list[ContractSpec]) -> str:
    if not specs:
        raise CIError("no contract specs supplied")
    specs = sorted(specs, key=lambda item: item.name)

    lines: list[str] = [_HEADER.rstrip()]
    for spec in specs:
        contract = _slug(spec.name)
        lines.append(f"- [{display_name(spec.name)}](#contract-{contract})")
        lines.append(f"  - [Entrypoints](#entrypoints-{contract})")
        lines.append(f"  - [Types](#types-{contract})")
        lines.append(f"  - [Errors](#errors-{contract})")
        lines.append(f"  - [Events](#events-{contract})")
    lines.append("")

    for spec in specs:
        _render_contract(spec, lines)
        lines.append("---")
        lines.append("")

    return "\n".join(lines).rstrip() + "\n"
