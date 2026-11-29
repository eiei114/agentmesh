"""Generate synthetic fixtures by executing only the Python metadata slice."""

import argparse
import ast
import json
from pathlib import Path
from typing import Any


def cases():
    for name, value in {
        "true": " \ttrue ",
        "false": " false\n",
        "object": ' {"nested": [true, null, 0.12345678901234567]} ',
        "array": ' ["false", {}, 1.0] ',
        "quoted": ' " hello " ',
        "plain": "  padded  ",
        "numeric-string": " 123 ",
        "null-string": " null ",
        "blank": "\t\u001c\u3000",
        "malformed": '  {"broken": }  ',
        "negative-zero": r'[-0, -0.0, -0e0, {"-0": -0}, "雪: \"[-0]\" \\", -0 ]',
        "negative-zero-malformed": '  [-00]  ',
        "depth-limit": '[' * 127 + '0' + ']' * 127,
        "native-array": ["true", "{}"],
    }.items():
        yield f"parse-{name}", "parse_metadata_value", {"value": value}

    native = {"label": " true ", "null": None, "plain": "  original  "}
    packed = json.dumps({"label": ' ["inner", false] '})
    wrapped = {"metadata": native, "issue": {"metadata": packed}}

    yield "lookup-packed-wrapper", "metadata", {"issue": wrapped, "key": "label"}
    yield "lookup-one-wrapper", "metadata", {
        "issue": {"issue": {"metadata": {"x": '"middle"'}, "issue": {"metadata": {"x": "inner"}}}},
        "key": "x",
    }
    yield "lookup-ignore-scalar-wrapper", "metadata", {
        "issue": {"metadata": native, "issue": "ignored"}, "key": "label",
    }
    yield "lookup-no-key", "metadata", {"issue": wrapped, "key": "missing"}
    yield "lookup-decode-default", "metadata", {"issue": wrapped, "key": "missing", "default": " false "}
    yield "lookup-raw-default", "metadata", {"issue": {}, "key": "missing", "default": " false "}
    yield "lookup-no-outer-fallback", "metadata", {"issue": {"metadata": native, "issue": {}}, "key": "label"}
    yield "lookup-present-null", "metadata", {"issue": {"metadata": native}, "key": "null", "default": True}
    for name, value in {"negative-zero-int": "-0", "negative-zero-float": "-0.0"}.items():
        yield f"lookup-{name}", "metadata", {"issue": {"metadata": '{"k": ' + value + '}'}, "key": "k"}
    at_map_limit = '[' * 126 + '0' + ']' * 126
    yield "lookup-depth-limit", "metadata", {
        "issue": {"metadata": '{"k":' + at_map_limit + '}'}, "key": "k", "default": False,
    }

    for name, value in {
        "null": None,
        "blank": "\u001f \t",
        "empty-array-text": " [] ",
        "encoded-array-text": " [true] ",
        "array": ["  text  ", None, 0],
        "object": {"k": " value "},
    }.items():
        yield f"list-{name}", "as_list", {"value": value}

    yield "map-raw", "issue_metadata_map", {"issue": wrapped}
    yield "map-packed", "issue_metadata_map", {"issue": {"metadata": packed}}
    yield "count-absent", "count_metadata_items", {"issue": {}}
    yield "count-inner-only", "count_metadata_items", {"issue": {"issue": {"metadata": native}}}
    yield "count-top-level", "count_metadata_items", {"issue": wrapped}
    yield "new-keys", "metadata_keys_to_add", {"issue": wrapped, "keys": ["z", "null", "y", "z", "label"]}
    yield "packed-key-not-present", "metadata_keys_to_add", {"issue": {"metadata": packed}, "keys": ["label"]}

    near_limit = {"metadata": {f"k{i:02d}": None for i in range(49)}}
    yield "headroom-zero", "metadata_headroom", {"issue": near_limit, "keys_to_add": ["new", "k00"]}
    yield "headroom-negative", "metadata_headroom", {"issue": near_limit, "keys_to_add": ["new", "k00", "new"]}
    yield "headroom-empty", "metadata_headroom", {"issue": {}, "keys_to_add": []}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path, help="path to vault autopilot_common.py")
    args = parser.parse_args()
    names = {op for _, op, _ in cases()}
    source = ast.parse(args.reference.read_text(encoding="utf-8"))
    functions = [node for node in source.body if isinstance(node, ast.FunctionDef) and node.name in names]
    if {node.name for node in functions} != names:
        parser.error("reference is missing a metadata helper")
    (limit,) = [
        node for node in source.body
        if isinstance(node, ast.Assign)
        and any(isinstance(target, ast.Name) and target.id == "METADATA_KEY_LIMIT" for target in node.targets)
    ]
    namespace = {"Any": Any, "json": json, "METADATA_KEY_LIMIT": ast.literal_eval(limit.value)}
    exec(compile(ast.Module(body=functions, type_ignores=[]), "autopilot_common.py", "exec"), namespace)

    directory = Path(__file__).resolve().parent
    for name, op, arguments in cases():
        request = json.dumps({"op": op, **arguments}, allow_nan=False)
        result = json.dumps(namespace[op](**arguments), allow_nan=False)
        (directory / f"{name}.input.json").write_bytes((request + "\n").encode("utf-8"))
        (directory / f"{name}.expected.json").write_bytes((result + "\n").encode("utf-8"))


if __name__ == "__main__":
    main()
