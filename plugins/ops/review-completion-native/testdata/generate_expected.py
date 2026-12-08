"""Build the synthetic completion bundles for the integrity-check fixtures.

Every seal comes from the Python implementation: `journal_digest` for a
receipt and `review-completion-common.digest_json` for the payload. Nothing
here is recomputed from the Rust output.

`load_bundle` always opens a file, so each case is written into a throwaway
store under its own seal and handed to the real function; the store is deleted
after the case and no path from it reaches a fixture. A case whose seal is not
a lowercase 64-character hex digest is rejected before the store is touched, so
it writes no file.

Bundles are synthetic: fake `SYN-` issue, project and run ids, a
`synthetic-owner/synthetic-repo` PR URL, and no credential, artifact or vault
path.
"""

import copy
import importlib.util
import json
import re
import sys
import tempfile
from pathlib import Path

TESTDATA = Path(__file__).resolve().parent
SEAL_RE = re.compile(r"[0-9a-f]{64}")
# A well-formed but deliberately wrong digest.
WRONG_SEAL = "0" * 64


def load_module(scripts_dir):
    scripts_dir = Path(scripts_dir).resolve(strict=True)
    sys.path.insert(0, str(scripts_dir))
    source = scripts_dir / "review-completion-native.py"
    spec = importlib.util.spec_from_file_location("review_completion_native", source)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {source}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def receipt(module, **changes):
    """One synthetic receipt with its own journal digest."""
    value = {
        "schema_version": 1,
        "source_issue_id": "SYN-ISSUE-A",
        "producer_issue_id": "SYN-ISSUE-B",
        "project_id": "SYN-PROJECT",
        "producer_run_id": "SYN-RUN",
        "pr_url": "https://github.com/synthetic-owner/synthetic-repo/pull/7",
        "head_sha": "a" * 40,
        "verification_origin": "runner",
        "evidence_ref": "synthetic:fixture",
        "commands": [
            {
                "argv": ["synthetic-check", "--offline"],
                "exit_code": 0,
                "timed_out": False,
                "output_sha256": "b" * 64,
            }
        ],
    }
    value.update(changes)
    value["journal_sha256"] = module.journal_digest(value)
    return value


def bundle_for(module, payload):
    """Seal the payload the way `store_bundle` does."""
    seal = module.common.digest_json(payload)
    return seal, {"schema_version": 1, "payload": payload, "payload_sha256": seal}


def payload_with(receipt_value, **siblings):
    payload = {**siblings, "receipt": receipt_value}
    return payload


def cases(module):
    """Every case as `(name, seal, bundle)`; inputs are written from these."""
    built = []

    def add(name, payload):
        seal, bundle = bundle_for(module, payload)
        built.append((name, seal, bundle))

    # --- valid bundles -----------------------------------------------------
    add(
        "valid-bundle-null-optional-evidence",
        payload_with(receipt(module), sdk_report=None, checkout_evidence=None),
    )
    # Insertion order deliberately unsorted, values deliberately non-ASCII:
    # the seal is only reproducible when keys are sorted and text stays
    # literal UTF-8.
    add(
        "valid-bundle-non-ascii-reordered-keys",
        payload_with(
            receipt(
                module,
                **{
                    "synthetic_note_雪": "保存された証跡 😀",
                    "ascii_note": "plain",
                    "accented_note": "café",
                },
            ),
            **{"zulu": {"雪": ["😀", "café"]}, "alpha": None},
        ),
    )
    add(
        "valid-bundle-float-spellings",
        payload_with(
            receipt(module),
            sdk_report={
                "zero": 0.0,
                "negative_zero": -0.0,
                "one": 1.0,
                "smallest_positional": 0.0001,
                "smallest_scientific": 0.00001,
                "tiny": 1e-07,
                "largest_positional": 1e15,
                "first_scientific": 1e16,
                "huge": 1e20,
                "accumulated": 0.1 + 0.2,
                "denormal": 5e-324,
                "max_finite": 1.7976931348623157e308,
            },
            checkout_evidence={"path_checks_passed": True, "evidence_ref": "synthetic:checkout"},
        ),
    )
    add(
        "valid-bundle-string-escapes",
        payload_with(
            receipt(
                module,
                evidence_ref="quote\" backslash\\ tab\t line\n bell\x07 del\x7f sep\u2028 雪",
            ),
        ),
    )
    # Python compares `schema_version != 1`, and `1.0 == 1` / `True == 1`, so
    # both spellings pass the schema check.
    float_schema_seal, float_schema_bundle = bundle_for(
        module, payload_with(receipt(module))
    )
    float_schema_bundle["schema_version"] = 1.0
    built.append(("valid-schema-version-float", float_schema_seal, float_schema_bundle))
    true_schema_seal, true_schema_bundle = bundle_for(
        module, payload_with(receipt(module))
    )
    true_schema_bundle["schema_version"] = True
    built.append(("valid-schema-version-true", true_schema_seal, true_schema_bundle))

    # --- a valid seal over changed content ---------------------------------
    seal, bundle = bundle_for(module, payload_with(receipt(module)))
    mutated = copy.deepcopy(bundle)
    mutated["payload"]["receipt"]["head_sha"] = "d" * 40
    built.append(("seal-mismatch", seal, mutated))

    seal, bundle = bundle_for(module, payload_with(receipt(module)))
    wrong_sha = copy.deepcopy(bundle)
    wrong_sha["payload_sha256"] = WRONG_SEAL
    built.append(("payload-sha256-mismatch", seal, wrong_sha))

    seal, bundle = bundle_for(module, payload_with(receipt(module)))
    unsupported = copy.deepcopy(bundle)
    unsupported["schema_version"] = 2
    built.append(("unsupported-schema", seal, unsupported))

    seal, bundle = bundle_for(module, payload_with(receipt(module)))
    list_payload = copy.deepcopy(bundle)
    list_payload["payload"] = [{"receipt": "synthetic"}]
    built.append(("payload-not-object", seal, list_payload))

    # The outer seal is valid and only the receipt's own seal is wrong.
    wrong_journal = receipt(module)
    wrong_journal["journal_sha256"] = WRONG_SEAL
    seal, bundle = bundle_for(module, payload_with(wrong_journal))
    built.append(("journal-mismatch", seal, bundle))

    seal, bundle = bundle_for(module, payload_with("synthetic-receipt"))
    built.append(("receipt-not-object", seal, bundle))

    absent_journal = receipt(module)
    del absent_journal["journal_sha256"]
    seal, bundle = bundle_for(module, payload_with(absent_journal))
    built.append(("journal-sha256-absent", seal, bundle))

    # --- seals rejected before the bundle is read --------------------------
    seal, bundle = bundle_for(module, payload_with(receipt(module)))
    built.append(("seal-uppercase", "A" * 64, bundle))
    built.append(("seal-short", "a" * 63, bundle))
    built.append(("seal-traversal", "../foreign", bundle))
    built.append(("seal-not-string", 7, bundle))
    built.append(("seal-null", None, bundle))

    # The seal is checked first, so the unsupported schema is never reached.
    seal, bundle = bundle_for(module, payload_with(receipt(module)))
    schema_two = copy.deepcopy(bundle)
    schema_two["schema_version"] = 2
    built.append(("seal-invalid-before-schema", "../foreign", schema_two))

    # The payload digest is checked before the journal, so the changed receipt
    # is reported as a digest failure.
    seal, bundle = bundle_for(module, payload_with(receipt(module)))
    both_wrong = copy.deepcopy(bundle)
    both_wrong["payload"]["receipt"]["journal_sha256"] = WRONG_SEAL
    both_wrong["payload"]["receipt"]["head_sha"] = "d" * 40
    built.append(("digest-invalid-before-journal", seal, both_wrong))

    return built


def expected_for(module, seal, bundle):
    """Python's `load_bundle` answer, or its rejection as the wire error."""
    with tempfile.TemporaryDirectory() as directory:
        store = Path(directory)
        if isinstance(seal, str) and SEAL_RE.fullmatch(seal):
            (store / (seal + ".json")).write_text(
                json.dumps(bundle), encoding="utf-8", newline="\n"
            )
        try:
            return module.load_bundle(seal, store=store)
        except ValueError as error:
            return {"error": {"kind": "failed", "message": str(error)}}


def main():
    module = load_module(sys.argv[1])
    for name, seal, bundle in cases(module):
        input_path = TESTDATA / f"{name}.input.json"
        input_path.write_text(
            json.dumps({"seal": seal, "bundle": bundle}, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
            newline="\n",
        )
        expected_path = TESTDATA / f"{name}.expected.json"
        expected_path.write_text(
            json.dumps(expected_for(module, seal, bundle), ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
            newline="\n",
        )
        print(f"generated {input_path.name} and {expected_path.name}")


if __name__ == "__main__":
    main()
