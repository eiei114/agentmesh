"""Generate synthetic fixtures by executing only the Python metadata slice."""

import argparse
import ast
import json
from dataclasses import asdict, dataclass, field, is_dataclass
from pathlib import Path
from typing import Any, Callable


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

    yield "limit-error-native" , "is_metadata_limit_error", {"message": "Error: Metadata cannot exceed 50 keys"}
    yield "limit-error-key-limit", "is_metadata_limit_error", {"message": "hit the METADATA KEY LIMIT today"}
    yield "limit-error-other", "is_metadata_limit_error", {"message": "permission denied"}
    yield "limit-error-null", "is_metadata_limit_error", {"message": None}
    yield "limit-error-empty", "is_metadata_limit_error", {"message": ""}

    row = lambda n, keys=0: {"id": f"row-{n}", "metadata": {f"k{i}": i for i in range(keys)}}
    yield "payload-list", "parse_issue_list_payload", {"payload": [row(1), row(2)]}
    yield "payload-dict", "parse_issue_list_payload", {"payload": {"issues": [row(1)], "has_more": True, "total": 7}}
    yield "payload-issues-string", "parse_issue_list_payload", {"payload": {"issues": "oops", "has_more": 1, "total": "12"}}
    yield "payload-issues-missing", "parse_issue_list_payload", {"payload": {"has_more": "yes"}}
    yield "payload-total-abc", "parse_issue_list_payload", {"payload": {"issues": [row(1)], "total": "abc"}}
    yield "payload-total-float", "parse_issue_list_payload", {"payload": {"issues": [], "total": 3.9}}
    yield "payload-total-list", "parse_issue_list_payload", {"payload": {"total": [1]}}
    yield "payload-scalar", "parse_issue_list_payload", {"payload": "nope"}
    yield "payload-null", "parse_issue_list_payload", {"payload": None}

    def chain(count, size, start=0):
        # `count` pages of `size` rows; every page but the last reports has_more.
        pages = []
        for index in range(count):
            rows = [row(start + index * size + n, keys=(n % 3) + 1) for n in range(size)]
            pages.append({"issues": rows, "has_more": index < count - 1, "total": count * size})
        return pages

    four = chain(4, 3)
    yield "scan-four-pages", "iter_issue_pages_bounded", {"pages": four}
    yield "scan-cut-mid-page", "iter_issue_pages_bounded", {"pages": four, "max_issues_scanned": 7}
    yield "scan-cut-at-page-edge", "iter_issue_pages_bounded", {"pages": four, "max_issues_scanned": 6}
    yield "scan-early-stop-second-page", "iter_issue_pages_bounded", {"pages": four, "early_stop_pages_fetched": 2}
    yield "scan-early-stop-issues", "iter_issue_pages_bounded", {"pages": four, "early_stop_issues_collected": 4}
    yield "scan-statuses-three", "iter_issue_pages_bounded", {
        "pages": chain(2, 2) + chain(1, 2, 100) + chain(1, 1, 200),
        "statuses": ["todo", "blocked", None],
    }
    yield "scan-statuses-bound-between", "iter_issue_pages_bounded", {
        "pages": chain(2, 2) + chain(1, 2, 100),
        "statuses": ["todo", "blocked"], "max_issues_scanned": 4,
    }
    yield "scan-empty-statuses", "iter_issue_pages_bounded", {"pages": chain(1, 2), "statuses": []}
    yield "scan-blank-status", "iter_issue_pages_bounded", {"pages": chain(1, 2), "statuses": [""]}
    yield "scan-bare-list", "iter_issue_pages_bounded", {"pages": [[row(1, 2), row(2, 4)]]}
    yield "scan-issues-string", "iter_issue_pages_bounded", {"pages": [{"issues": "oops", "has_more": True, "total": 5}]}
    yield "scan-total-abc", "iter_issue_pages_bounded", {
        "pages": [{"issues": [row(1, 2)], "has_more": False, "total": "abc"}],
        "metrics": {"total_reported": 9},
    }
    yield "scan-scalar-payload", "iter_issue_pages_bounded", {"pages": ["nope"]}
    yield "scan-supplied-metrics", "iter_issue_pages_bounded", {
        "pages": chain(2, 2),
        "metrics": {"issues_scanned": 5, "metadata_items_inspected": 10, "pages_fetched": 2,
                    "statuses_scanned": ["all"], "early_stop_reason": "earlier"},
        "max_issues_scanned": 6,
    }
    yield "scan-bound-already-met", "iter_issue_pages_bounded", {
        "pages": [], "metrics": {"issues_scanned": 3}, "max_issues_scanned": 3,
    }
    yield "scan-bound-zero", "iter_issue_pages_bounded", {"pages": [], "max_issues_scanned": 0}
    yield "scan-empty-page-stops", "iter_issue_pages_bounded", {
        "pages": [{"issues": [], "has_more": True, "total": 0}],
    }


def run(namespace, op, arguments):
    if op == "parse_issue_list_payload":
        return asdict(namespace[op](arguments["payload"]))
    if op != "iter_issue_pages_bounded":
        return namespace[op](**arguments)
    pages = iter(arguments["pages"])
    requests = []

    def fake_run_json(cmd, cwd=None):
        # Stands in for the CLI: record the request and hand back the next payload.
        status = cmd[cmd.index("--status") + 1] if "--status" in cmd else None
        requests.append({"status": status, "offset": int(cmd[cmd.index("--offset") + 1])})
        return next(pages)

    namespace["run_json"] = fake_run_json
    pages_limit = arguments.get("early_stop_pages_fetched")
    issues_limit = arguments.get("early_stop_issues_collected")
    early_stop = None
    if pages_limit is not None or issues_limit is not None:
        early_stop = lambda issues, m: (
            (pages_limit is not None and m.pages_fetched >= pages_limit)
            or (issues_limit is not None and len(issues) >= issues_limit)
        )
    supplied = arguments.get("metrics")
    metrics = namespace["ScanMetrics"](**supplied) if supplied is not None else None
    issues, scan = namespace[op](
        "multica", cwd=Path("."), statuses=arguments.get("statuses"),
        max_issues_scanned=arguments.get("max_issues_scanned"), metrics=metrics, early_stop=early_stop,
    )
    return {"issues": issues, "metrics": scan.to_dict(), "requests": requests}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path, help="path to vault autopilot_common.py")
    args = parser.parse_args()
    names = {op for _, op, _ in cases()}
    source = ast.parse(args.reference.read_text(encoding="utf-8"))
    # The scan group also needs two dataclasses and the helpers they call.
    needed = names | {"issue_metadata_map", "count_metadata_items", "run_json"}
    functions = [
        node for node in source.body
        if isinstance(node, (ast.FunctionDef, ast.ClassDef)) and (
            node.name in needed or node.name in {"IssueListPage", "ScanMetrics"})
    ]
    found = {node.name for node in functions}
    if not (needed | {"IssueListPage", "ScanMetrics"}) <= found:
        parser.error("reference is missing a helper")
    (limit,) = [
        node for node in source.body
        if isinstance(node, ast.Assign)
        and any(isinstance(target, ast.Name) and target.id == "METADATA_KEY_LIMIT" for target in node.targets)
    ]
    namespace = {
        "Any": Any, "Callable": Callable, "json": json, "Path": Path,
        "dataclass": dataclass, "field": field, "asdict": asdict,
        "METADATA_KEY_LIMIT": ast.literal_eval(limit.value),
    }
    exec(compile(ast.Module(body=functions, type_ignores=[]), "autopilot_common.py", "exec"), namespace)

    directory = Path(__file__).resolve().parent
    for name, op, arguments in cases():
        request = json.dumps({"op": op, **arguments}, allow_nan=False)
        result = json.dumps(run(namespace, op, arguments), allow_nan=False)
        (directory / f"{name}.input.json").write_bytes((request + "\n").encode("utf-8"))
        (directory / f"{name}.expected.json").write_bytes((result + "\n").encode("utf-8"))


if __name__ == "__main__":
    main()
