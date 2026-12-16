# Docs/implementation contract lint

This crate ports `docs_implementation_contract_lint.py`: the deterministic G11
lint that compares a documented public contract with the implementation's
exported contract before review. Python remains authoritative until a separate
owner decision switches the controller.

Ported:

- `CONTRACT_SCHEMA_VERSION`, `TOP_LEVEL_KEYS`, `COMMAND_KEYS` and `SET_FIELDS`;
- `_as_string_list`, `_normalize_counts`, `_normalize_command_spec` and
  `normalize_contract`, message strings included;
- `_load_json_or_markdown_contract` and `load_contract`;
- `_set_violations`, `lint_docs_implementation_contract`,
  `assert_docs_implementation_contract`, `ContractViolation` and
  `_violation_dict`;
- the payload and exit codes of `main`.

Reading the contract files, the CLI argument parsing, shadow wiring and the
`verify-weekly-efficiency-fixes.py` call site stay in the vault. The library and
binary are pure: no file, shell, network, Multica or Git access, and no state
file.

## Request shape

The binary reads one JSON object from stdin and writes one JSON document and a
newline to stdout. Every request has an `op` string:

| Operation | Request fields | Result |
| --- | --- | --- |
| `normalize_contract` | `contract` (any JSON value) | the normalized contract |
| `load_contract` | `text`, optional `label` (default `contract`) | the normalized contract |
| `lint_docs_implementation_contract` | `documented`, `implemented` | list of violations |
| `assert_docs_implementation_contract` | `documented`, `implemented` | `{"drift": bool, "message": string \| null}` |
| `main` | `documented` or `documented_text` (+ optional `documented_label`), the same for `implemented` | the CLI payload |

`text` is the document as Python's `read_text` returns it (universal
newlines), and `label` replaces the path in the "must be JSON or contain exactly
one docs-implementation-contract-json fenced block" message so that no absolute
path appears. In `main`, a side is either a contract object or document text;
giving both or neither is an `invalid_request`.

A violation is `{"code", "subject", "detail", "documented", "implemented"}`; the
two values are `null`, a string, or an integer count.

## Exit codes and format failures

| Outcome | stdout | exit |
| --- | --- | --- |
| `main`, no violations | `{"ok": true, "violation_count": 0, "violations": []}` | 0 |
| `main`, violations | `{"ok": false, "violation_count": N, "violations": [...]}` | 1 |
| a contract cannot be parsed | `{"ok": false, "error_code": "contract_format", "error": "..."}` | 2 |
| request is not JSON or does not match the shape | `{"error": {"kind": "invalid_request", ...}}` | 2 |

The `contract_format` payload is returned by every operation. It is a normal
result document, not an `invalid_request`, so the shadow comparison against
Python stays a plain JSON comparison. The other operations exit 0 on success.

## Violation codes

There are seven kinds (`command`, `option`, `precondition`, `field`, `target`,
`route`, `count`), each with a `documented_<kind>_not_implemented` and an
`implemented_<kind>_not_documented` code, plus `count_mismatch`: fifteen codes.
`precondition` is emitted at two levels with different subjects:
`<command> requires <x>` for a command and `<x>` for the top level.

## Differences recorded

- A JSON syntax error in a contract document is returned as a
  `contract_format` payload (exit 2) like Python, but the message is
  `serde_json`'s, not Python's `JSONDecodeError` text. No fixture pins that
  message.
- Request JSON objects are held in key order, not insertion order. Python
  raises the first error in insertion order; when one object holds several
  invalid entries (for example two bad `commands` specs), this crate reports
  the first in sorted key order. Keys that collide after `strip()` keep the
  value of the later sorted key instead of the later inserted key.
- Integers are `i64`/`u64`. A count beyond `u64` is read as a float and refused.
- `name` that is not a string is stringified like `str()`: integers, booleans,
  `None`, floats and the `repr` of strings match Python; a nested object's keys
  are printed in sorted order. Contract names are strings in practice.
- `repr` of a string treats unassigned and private-use code points as
  printable.
- A `commands` list with a list or object entry makes Python raise an uncaught
  `TypeError`; the crate returns `{"error": {"kind": "failed"}}` with exit 1.
