"""Generate the parity fixtures from the owner vault's bounded_work_controller_checks.py.

This script owns the case table. For every case it writes `<name>.input.json`
(a stdio request with an `op` field: `normalize`, `load`, `lint`, `assert` or
`check`) and then `<name>.expected.json`, the output of the matching Python
function. `check` runs the module's real `main(["--contract", <file>, "--json"])`
and parses what it prints. The valid and invalid contracts come from the vault's
`test_bounded_work_controller_checks.py` (`VALID_CONTROLLER_CONTRACT`,
`INVALID_UNBOUNDED_CONTRACT`); the rest cover the refusal branches the vault
tests do not reach. Nothing is written by hand and no Multica command runs.
"""

import argparse
import contextlib
import copy
import importlib.util
import io
import json
import sys
import tempfile
from pathlib import Path

TESTDATA = Path(__file__).resolve().parent

DEFAULT_SCRIPTS = (
    Path.home()
    / "Projects"
    / "Notes"
    / "obsidian-note"
    / "4_Project"
    / "Multica-Agent-Strategy"
    / "Scripts"
)


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def fence(contract_text, prose="# Controller\n\nBefore.\n\n"):
    return prose + "```bounded-work-controller-json\n" + contract_text + "\n```\n\nAfter.\n"


def cases(valid, invalid):
    """Return {case name: request}."""
    out = {}

    def put(name, request):
        out[name] = request

    def mutated(**changes):
        contract = copy.deepcopy(valid)
        for key, value in changes.items():
            if value is DROP:
                contract.pop(key, None)
            else:
                contract[key] = value
        return contract

    # Vault cases.
    put("lint-valid", {"op": "lint", "contract": valid})
    put("lint-invalid-unbounded", {"op": "lint", "contract": invalid})
    put("normalize-valid", {"op": "normalize", "contract": valid})
    put("assert-valid", {"op": "assert", "contract": valid})
    put("assert-invalid-unbounded", {"op": "assert", "contract": invalid})
    put("load-markdown-fence", {"op": "load", "text": fence(json.dumps(valid, indent=2))})
    put("check-json-valid", {"op": "check", "text": json.dumps(valid)})
    put("check-json-invalid", {"op": "check", "text": json.dumps(invalid)})
    put("check-markdown-fence-valid", {"op": "check", "text": fence(json.dumps(valid, indent=2))})

    # Document branches.
    put("load-json-leading-whitespace", {"op": "load", "text": "\n  " + json.dumps(valid)})
    put("load-text-before-fence-is-not-json", {
        "op": "load",
        "text": fence(json.dumps(mutated(name="from-fence")), "Note: {braces} before the fence\n\n"),
    })
    put("load-first-fence-wins", {
        "op": "load",
        "text": fence(json.dumps(mutated(name="first")), "") + fence(json.dumps(mutated(name="second")), ""),
    })
    put("check-markdown-without-fence", {"op": "check", "text": "# Controller\n\nNo contract here.\n"})
    put("load-markdown-without-fence", {"op": "load", "text": "plain text"})
    put("check-fence-with-invalid-contract", {"op": "check", "text": fence(json.dumps(invalid))})

    # Normalisation refusals and coercions.
    put("normalize-root-array", {"op": "normalize", "contract": [1, 2]})
    put("normalize-root-null", {"op": "normalize", "contract": None})
    put("check-fence-root-array", {"op": "check", "text": fence("[1, 2]")})
    put("normalize-unknown-key", {"op": "normalize", "contract": mutated(zeta=1, alpha=2)})
    put("normalize-unknown-key-quote", {"op": "normalize", "contract": mutated(**{"it's": 1})})
    put("normalize-wrong-schema-version", {"op": "normalize", "contract": mutated(schema_version="bounded-work-controller.v2")})
    put("normalize-null-schema-version", {"op": "normalize", "contract": mutated(schema_version=None)})
    put("normalize-missing-schema-version", {"op": "normalize", "contract": mutated(schema_version=DROP)})
    put("normalize-name-stripped", {"op": "normalize", "contract": mutated(name="  padded  ")})
    put("normalize-name-missing", {"op": "normalize", "contract": mutated(name=DROP)})
    put("normalize-name-blank", {"op": "normalize", "contract": mutated(name="   ")})
    put("normalize-name-not-string", {"op": "normalize", "contract": mutated(name=5)})
    put("normalize-input-cap-bool", {"op": "normalize", "contract": mutated(input_cap=True)})
    put("normalize-input-cap-float", {"op": "normalize", "contract": mutated(input_cap=5.0)})
    put("normalize-output-cap-string", {"op": "normalize", "contract": mutated(output_cap="120")})
    put("normalize-max-retries-float", {"op": "normalize", "contract": mutated(max_retries=1.5)})
    put("normalize-timeout-bool", {"op": "normalize", "contract": mutated(timeout_seconds=False)})
    put("normalize-timeout-string", {"op": "normalize", "contract": mutated(timeout_seconds="30")})
    put("normalize-timeout-float", {"op": "normalize", "contract": mutated(timeout_seconds=0.5)})
    put("normalize-cache-staleness-string", {"op": "normalize", "contract": mutated(cache_staleness_seconds="900")})
    put("normalize-backoff-scalar", {"op": "normalize", "contract": mutated(backoff_seconds=5)})
    put("normalize-backoff-null", {"op": "normalize", "contract": mutated(backoff_seconds=None)})
    put("normalize-backoff-negative-entry", {"op": "normalize", "contract": mutated(backoff_seconds=[1, -2, 4])})
    put("normalize-backoff-bool-entry", {"op": "normalize", "contract": mutated(backoff_seconds=[1, True])})
    put("normalize-backoff-float-entry", {"op": "normalize", "contract": mutated(backoff_seconds=[1.5])})
    put("normalize-backoff-string", {"op": "normalize", "contract": mutated(backoff_seconds="1,2")})
    put("normalize-backoff-bool", {"op": "normalize", "contract": mutated(backoff_seconds=True)})
    put("lint-backoff-scalar-coerced", {"op": "lint", "contract": mutated(backoff_seconds=3)})
    put("lint-backoff-empty-list", {"op": "lint", "contract": mutated(backoff_seconds=[])})
    put("lint-negative-scalar-backoff", {"op": "lint", "contract": mutated(backoff_seconds=-1)})
    put("check-unknown-key", {"op": "check", "text": json.dumps(mutated(extra=True))})

    # Violation codes and their `value` field.
    put("lint-respect-retry-after-false", {"op": "lint", "contract": mutated(respect_retry_after=False)})
    put("lint-respect-retry-after-string", {"op": "lint", "contract": mutated(respect_retry_after="true")})
    put("lint-respect-retry-after-one", {"op": "lint", "contract": mutated(respect_retry_after=1)})
    put("lint-respect-retry-after-null", {"op": "lint", "contract": mutated(respect_retry_after=None)})
    put("lint-respect-retry-after-array", {"op": "lint", "contract": mutated(respect_retry_after=[True])})
    put("lint-respect-retry-after-absent", {"op": "lint", "contract": mutated(respect_retry_after=DROP)})
    put("lint-input-cap-negative", {"op": "lint", "contract": mutated(input_cap=-3)})
    put("lint-input-cap-null", {"op": "lint", "contract": mutated(input_cap=None)})
    put("lint-output-cap-zero", {"op": "lint", "contract": mutated(output_cap=0)})
    put("lint-timeout-zero-float", {"op": "lint", "contract": mutated(timeout_seconds=0.0)})
    put("lint-timeout-null", {"op": "lint", "contract": mutated(timeout_seconds=None)})
    put("lint-max-retries-negative", {"op": "lint", "contract": mutated(max_retries=-1)})
    put("lint-max-retries-null", {"op": "lint", "contract": mutated(max_retries=None)})
    put("lint-max-retries-zero-is-bounded", {"op": "lint", "contract": mutated(max_retries=0)})
    put("lint-cache-key-blank", {"op": "lint", "contract": mutated(cache_key="   ")})
    put("lint-cache-key-number", {"op": "lint", "contract": mutated(cache_key=42)})
    put("lint-cache-key-array", {"op": "lint", "contract": mutated(cache_key=["a", "b"])})
    put("lint-cache-key-object", {"op": "lint", "contract": mutated(cache_key={"k": None})})
    put("lint-cache-staleness-negative", {"op": "lint", "contract": mutated(cache_staleness_seconds=-5)})
    put("lint-cache-staleness-null", {"op": "lint", "contract": mutated(cache_staleness_seconds=None)})
    put("lint-early-stop-blank", {"op": "lint", "contract": mutated(early_stop_reason_field="\t ")})
    put("lint-early-stop-number", {"op": "lint", "contract": mutated(early_stop_reason_field=0)})
    put("lint-cleanup-missing", {"op": "lint", "contract": mutated(cleanup_failure_policy=DROP)})
    put("lint-cleanup-blank", {"op": "lint", "contract": mutated(cleanup_failure_policy="  ")})
    put("lint-cleanup-number", {"op": "lint", "contract": mutated(cleanup_failure_policy=3)})
    for spelling in ("silent", "ignore", "swallow", "none"):
        put(f"lint-cleanup-silent-{spelling}", {"op": "lint", "contract": mutated(cleanup_failure_policy=spelling)})
    put("lint-cleanup-silent-uppercase-padded", {"op": "lint", "contract": mutated(cleanup_failure_policy="  SWALLOW ")})
    put("lint-cleanup-null-string-is-not-silent", {"op": "lint", "contract": mutated(cleanup_failure_policy="null")})
    put("lint-minimal-contract-all-violations", {"op": "lint", "contract": {"name": "bare"}})

    # assert summary: the 8-entry cap over 9 violations, and a short list.
    put("assert-caps-summary-at-eight", {"op": "assert", "contract": {"name": "bare", "cleanup_failure_policy": "silent"}})
    put("assert-single-violation", {"op": "assert", "contract": mutated(cache_key="")})
    put("assert-format-error", {"op": "assert", "contract": []})
    return out


class Drop:
    pass


DROP = Drop()


def run_check(module, text):
    with tempfile.TemporaryDirectory() as temp:
        path = Path(temp) / "contract.txt"
        path.write_text(text, encoding="utf-8", newline="")
        stdout = io.StringIO()
        with contextlib.redirect_stdout(stdout):
            module.main(["--contract", str(path), "--json"])
        return json.loads(stdout.getvalue())


def output_for(module, request):
    op = request["op"]
    try:
        if op == "normalize":
            return module.normalize_controller_contract(request["contract"])
        if op == "load":
            with tempfile.TemporaryDirectory() as temp:
                path = Path(temp) / "contract.txt"
                path.write_text(request["text"], encoding="utf-8", newline="")
                return module.load_controller_contract(path)
        if op == "lint":
            return [module._violation_dict(v) for v in module.lint_bounded_work_controller(request["contract"])]
        if op == "assert":
            module.assert_bounded_work_controller(request["contract"])
            return None
        if op == "check":
            return run_check(module, request["text"])
    except module.ContractFormatError as exc:
        return {"error": {"kind": "invalid_request", "message": str(exc)}}
    except module.BoundedWorkControllerError as exc:
        return {"error": {"kind": "failed", "message": str(exc)}}
    raise RuntimeError(f"unknown op: {op}")


def write_json(path, value):
    path.write_text(
        json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
        newline="\n",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--scripts-dir",
        type=Path,
        default=DEFAULT_SCRIPTS,
        help="the vault's Multica-Agent-Strategy/Scripts directory",
    )
    args = parser.parse_args()
    scripts = args.scripts_dir.resolve()
    module = load_module("bounded_work_controller_checks", scripts / "bounded_work_controller_checks.py")
    vault_tests = load_module(
        "test_bounded_work_controller_checks", scripts / "test_bounded_work_controller_checks.py"
    )
    for name, request in cases(
        vault_tests.VALID_CONTROLLER_CONTRACT, vault_tests.INVALID_UNBOUNDED_CONTRACT
    ).items():
        write_json(TESTDATA / f"{name}.input.json", request)
        write_json(TESTDATA / f"{name}.expected.json", output_for(module, request))
        print(f"generated {name}")


if __name__ == "__main__":
    main()
