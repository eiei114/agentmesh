"""Regenerate the parity fixtures from the vault's Python guard.

Usage (from the repository root):

    python plugins/ops/published-source-reconciliation/testdata/generate_expected.py \
      <vault>/4_Project/Multica-Agent-Strategy/Scripts/published-source-reconciliation.py

The script imports the real module, builds a temporary state directory for each
case, calls the Python functions, and writes `<case>.input.json` (the request the
Rust port receives) next to `<case>.expected.json` (what Python returned). The
temporary root is replaced by `/srv/vault` and the hostname by `runner-a`, so no
local path or machine name reaches the fixtures.
"""
import copy
import hashlib
import importlib.util
import json
import sys
import tempfile
from contextlib import ExitStack
import unittest.mock
from pathlib import Path

if len(sys.argv) != 2:
    raise SystemExit(__doc__)
SCRIPT = Path(sys.argv[1]).resolve()
sys.path.insert(0, str(SCRIPT.parent))
SPEC = importlib.util.spec_from_file_location("published_source_reconciliation", SCRIPT)
P = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(P)

OUT = Path(__file__).resolve().parent
HOST = "runner-a"
ROOT_PLACEHOLDER = "/srv/vault"
ID = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
PROJECT = "project-synthetic"
HEAD = "a" * 40
MERGE = "c" * 40
URL = "https://github.com/example/demo/pull/1"
ROW = {"issue_id": "older-source", "stage": "done", "sha": "d" * 40,
       "at": "2026-10-26T10:00:00+09:00"}
LEDGER = json.dumps(ROW) + "\n"

RECEIPT = {
    "schema_version": 1,
    "kind": "consumed_publication",
    "source_id": ID,
    "project_id": PROJECT,
    "pr_url": URL,
    "head": HEAD,
    "merge_commit": MERGE,
    "repo_node_id": "R_demo",
    "approval_ref": "owner-approved-synthetic",
    "publication_verified": True,
    "reconciliation_only": True,
}

BASE_METADATA = {
    "work_owner": "ai",
    "pr_allowed": True,
    "delivery_review_only": True,
    "merge_authorized": False,
    "delivery_publication_hold_head": HEAD,
    "delivery_review_heads": {HEAD: "approved"},
    "sdk_wave_id": "wave-synthetic",
    "sdk_stage": "downstream",
    P.RECEIPT_KEY: P.digest(RECEIPT),
}

BASE_PR = {
    "url": URL,
    "repo": "example/demo",
    "number": 1,
    "head": HEAD,
    "state": "MERGED",
    "link_state": "merged",
    "merge_commit": MERGE,
    "repo_node_id": "R_demo",
    "reason": None,
    "independent_reviewed": True,
}


def issue_with(**overrides):
    metadata = copy.deepcopy(BASE_METADATA)
    for key, value in overrides.items():
        if value is None:
            metadata.pop(key, None)
        else:
            metadata[key] = value
    return {"id": ID, "identifier": "DOT-A", "project_id": PROJECT,
            "status": "in_review", "assignee_type": "agent",
            "assignee_id": "worker", "metadata": metadata}


def pr_with(**overrides):
    return dict(BASE_PR, **overrides)


def write(name, request, expected):
    (OUT / f"{name}.input.json").write_text(
        json.dumps(request, indent=2, ensure_ascii=False) + "\n", encoding="utf-8",
        newline="\n")
    (OUT / f"{name}.expected.json").write_text(
        json.dumps(expected, indent=2, ensure_ascii=False) + "\n", encoding="utf-8",
        newline="\n")
    print(f"{name}: {json.dumps(expected)}")


def guard_case(name, *, issue=None, prs=None, receipt=None, receipt_file=True,
               ledger_file=True, ledger_text=LEDGER, prefix_text=None,
               authority=True, authority_overrides=None, ledger_available=True,
               writable=True, host=HOST, readonly=False, path_override=None):
    issue = issue if issue is not None else issue_with()
    prs = prs if prs is not None else [dict(BASE_PR)]
    with tempfile.TemporaryDirectory(prefix="psr-") as tmp:
        root = Path(tmp).resolve()
        state = root / "state"
        state.mkdir()
        receipt_facts = {"available": False}
        if receipt_file:
            document = RECEIPT if receipt is None else receipt
            target = (root / "4_Project/Multica-Agent-Strategy/Registry"
                      / "consumed-publications" / (ID + ".json"))
            target.parent.mkdir(parents=True)
            target.write_text(json.dumps(document, ensure_ascii=False), encoding="utf-8")
            receipt_facts = {"available": True, "document": document}
        ledger_path = state / "verified-delivery.jsonl"
        facts = {"available": False, "writable": writable and not readonly, "host": host,
                 "path": str(ledger_path), "authority": {"available": False}}
        if ledger_file:
            data = ledger_text.encode("utf-8")
            ledger_path.write_bytes(data)
            # The wrapper owns availability: a regular, non-symlink file with
            # `0 < size <= 16 MiB`, exactly as `ledger_reason` requires.
            facts["available"] = ledger_available and 0 < len(data) <= 16 * 1024 * 1024
            if facts["available"]:
                facts["text"] = ledger_text
            prefix = data if prefix_text is None else prefix_text.encode("utf-8")
            owner = {"schema_version": 1, "continuity_verified": True, "host": host,
                     "ledger_path": str(ledger_path), "prefix_bytes": len(prefix),
                     "prefix_sha256": hashlib.sha256(prefix).hexdigest()}
            owner.update(authority_overrides or {})
            if authority:
                (state / P.AUTHORITY_FILE).write_text(json.dumps(owner), encoding="utf-8")
                facts["authority"] = {"available": True, "document": owner}
        if path_override is not None:
            facts["path"] = path_override
        patches = [unittest.mock.patch.object(P.socket, "gethostname", return_value=host)]
        if readonly:
            patches.append(unittest.mock.patch.object(P.os, "access", return_value=False))
        with ExitStack() as stack:
            for patch in patches:
                stack.enter_context(patch)
            reason = P.guard_reason(issue, prs, root, state)
        request = {"operation": "guard_reason", "issue": issue, "prs": prs,
                   "receipt": receipt_facts, "ledger": facts}
        write(name, replace_root(request, root), reason)


def replace_root(value, root):
    """Swap the temporary root for `/srv/vault` and use POSIX separators."""
    needle = json.dumps(str(root))[1:-1]
    text = json.dumps(value, ensure_ascii=False)
    return json.loads(text.replace(needle, ROOT_PLACEHOLDER).replace("\\\\", "/"))


# --- guard_reason: the closed-publication path ------------------------------

guard_case("valid-merged")

guard_case("receipt-unavailable", receipt_file=False)

guard_case("receipt-not-an-object", receipt=[])

guard_case("receipt-extra-key",
           receipt=dict(RECEIPT, extra_field=True),
           issue=issue_with(**{P.RECEIPT_KEY: P.digest(dict(RECEIPT, extra_field=True))}))

missing = {key: value for key, value in RECEIPT.items() if key != "repo_node_id"}
guard_case("receipt-missing-key", receipt=missing,
           issue=issue_with(**{P.RECEIPT_KEY: P.digest(missing)}))

reordered = {key: RECEIPT[key] for key in reversed(list(RECEIPT))}
guard_case("receipt-digest-ignores-key-order", receipt=reordered)

guard_case("receipt-digest-value-changed",
           receipt=dict(RECEIPT, head="e" * 40))

guard_case("receipt-metadata-not-a-digest",
           issue=issue_with(**{P.RECEIPT_KEY: {"untrusted": True}}))

guard_case("receipt-metadata-missing", issue=issue_with(**{P.RECEIPT_KEY: None}))

guard_case("invalid-source-id",
           issue=dict(issue_with(), id="not-a-uuid"))

guard_case("scope-merge-authorized", issue=issue_with(merge_authorized=True))

guard_case("scope-review-only-disabled", issue=issue_with(delivery_review_only=False))

guard_case("scope-wave-missing", issue=issue_with(sdk_wave_id=""))

guard_case("scope-stage-unknown", issue=issue_with(sdk_stage="release"))

guard_case("two-merged-prs", prs=[dict(BASE_PR), dict(BASE_PR)])

guard_case("no-prs", prs=[])

guard_case("draft-pr", prs=[pr_with(state="OPEN", link_state="open", isDraft=True)])

guard_case("closed-pr", prs=[pr_with(state="CLOSED", link_state="closed")])

guard_case("pr-link-state-missing", prs=[pr_with(link_state=None)])

guard_case("pr-head-mismatch", prs=[pr_with(head="e" * 40)])

guard_case("pr-merge-commit-mismatch", prs=[pr_with(merge_commit="f" * 40)])

guard_case("pr-repo-node-mismatch", prs=[pr_with(repo_node_id="R_replaced")])

guard_case("pr-publication-hold-head",
           issue=issue_with(delivery_publication_hold_head="b" * 40))

guard_case("quality-not-independently-reviewed", prs=[pr_with(independent_reviewed=False)])

guard_case("quality-blocking-reason", prs=[pr_with(reason="checks_failed")])

guard_case("quality-approval-changes-requested",
           issue=issue_with(delivery_review_heads={HEAD: "changes_requested"}))

guard_case("quality-approval-for-other-head",
           issue=issue_with(delivery_review_heads={"e" * 40: "approved"}))

# --- guard_reason: the canonical ledger -------------------------------------

guard_case("ledger-unavailable", ledger_file=False, ledger_available=False)

guard_case("ledger-empty", ledger_text="")

guard_case("ledger-other-source",
           ledger_text=json.dumps(dict(ROW, issue_id="unrelated-source")) + "\n")

guard_case("ledger-conflict-on-done",
           ledger_text=LEDGER + json.dumps(dict(ROW, issue_id=ID, sha="f" * 40)) + "\n")

guard_case("ledger-conflict-with-different-stage",
           ledger_text=LEDGER + json.dumps(dict(ROW, issue_id=ID, stage="reviewed",
                                                sha="f" * 40)) + "\n")

guard_case("ledger-review-then-conflicting-done",
           ledger_text=LEDGER
           + json.dumps(dict(ROW, issue_id=ID, stage="reviewed", sha="e" * 40)) + "\n"
           + json.dumps(dict(ROW, issue_id=ID, stage="done", sha="f" * 40)) + "\n")

guard_case("ledger-legitimate-append",
           ledger_text=LEDGER + json.dumps(dict(ROW, issue_id=ID, stage="done",
                                                sha=HEAD)) + "\n")

guard_case("ledger-continuity-mismatch",
           ledger_text=LEDGER + json.dumps(dict(ROW, issue_id="new-source")) + "\n",
           prefix_text=json.dumps(dict(ROW, sha="e" * 40)) + "\n")

guard_case("ledger-prefix-beyond-data",
           authority_overrides={"prefix_bytes": len(LEDGER.encode("utf-8")) + 5})

guard_case("ledger-prefix-not-a-line",
           ledger_text=LEDGER, authority_overrides={"prefix_bytes": 5})

guard_case("ledger-prefix-hash-shape",
           authority_overrides={"prefix_sha256": "0" * 63})

guard_case("ledger-authority-missing", authority=False)

guard_case("ledger-authority-not-an-object", authority=True,
           authority_overrides={"schema_version": [1]})

guard_case("ledger-owner-host", authority_overrides={"host": "other-host"})

guard_case("ledger-owner-path", authority_overrides={"ledger_path": "/srv/vault/state/copy.jsonl"})

guard_case("ledger-owner-continuity-flag", authority_overrides={"continuity_verified": False})

guard_case("ledger-owner-schema", authority_overrides={"schema_version": 2})

guard_case("ledger-readonly", readonly=True)

guard_case("ledger-invalid-line", ledger_text=LEDGER + "invalid\n")

guard_case("ledger-naive-timestamp",
           ledger_text=json.dumps(dict(ROW, at="2026-10-26T10:00:00")) + "\n")

# A timestamp the calendar does not have is `fromisoformat` ValueError in Python,
# so the row is invalid; a leap day in a leap year stays valid.
guard_case("ledger-impossible-date",
           ledger_text=json.dumps(dict(ROW, at="2026-02-30T10:00:00+00:00")) + "\n")

guard_case("ledger-common-year-leap-day",
           ledger_text=json.dumps(dict(ROW, at="2025-02-29T10:00:00+00:00")) + "\n")

guard_case("ledger-day-in-30-day-month",
           ledger_text=json.dumps(dict(ROW, at="2026-04-31T10:00:00+00:00")) + "\n")

guard_case("ledger-leap-day-valid",
           ledger_text=json.dumps(dict(ROW, at="2024-02-29T10:00:00+00:00")) + "\n")

# Python only replaces the uppercase `Z` before `fromisoformat`.
guard_case("ledger-lowercase-z-offset",
           ledger_text=json.dumps(dict(ROW, at="2026-10-26T10:00:00z")) + "\n")

guard_case("ledger-uppercase-z-offset",
           ledger_text=json.dumps(dict(ROW, at="2026-10-26T10:00:00Z")) + "\n")

# `str.isspace()` also sees the ASCII information separators U+001C-U+001F.
blank_ref = "\u001c\u001f"
guard_case("receipt-approval-ref-control-blank",
           receipt=dict(RECEIPT, approval_ref=blank_ref),
           issue=issue_with(**{P.RECEIPT_KEY: P.digest(dict(RECEIPT, approval_ref=blank_ref))}))

# `parse_metadata_value` strips with the same whitespace set before it parses.
guard_case("scope-control-padded-flag",
           issue=issue_with(delivery_review_only="\u001ctrue"))

guard_case("ledger-sha-shape", ledger_text=json.dumps(dict(ROW, sha="xyz")) + "\n")

guard_case("ledger-missing-issue", ledger_text=json.dumps(dict(ROW, issue_id="")) + "\n")

# --- the ported helpers -----------------------------------------------------

write("digest-key-order",
      {"operation": "digest",
       "value": {"b": [1, True, None], "a": {"z": "snow ❄", "y": 2}}},
      P.digest({"b": [1, True, None], "a": {"z": "snow ❄", "y": 2}}))

write("digest-receipt", {"operation": "digest", "value": RECEIPT}, P.digest(RECEIPT))

write("all-merged-empty", {"operation": "all_merged", "prs": []}, P.all_merged([]))

write("all-merged-open", {"operation": "all_merged",
                          "prs": [pr_with(state="OPEN", link_state="open")]},
      P.all_merged([pr_with(state="OPEN", link_state="open")]))

write("all-merged-mixed", {"operation": "all_merged",
                           "prs": [dict(BASE_PR), pr_with(state="CLOSED")]},
      P.all_merged([dict(BASE_PR), pr_with(state="CLOSED")]))

# --- ledger_reason on its own ----------------------------------------------

with tempfile.TemporaryDirectory(prefix="psr-op-") as tmp:
    root = Path(tmp).resolve()
    state = root / "state"
    state.mkdir()
    ledger_path = state / "verified-delivery.jsonl"
    text = LEDGER + json.dumps(dict(ROW, issue_id=ID, stage="done", sha="f" * 40)) + "\n"
    data = text.encode("utf-8")
    ledger_path.write_bytes(data)
    owner = {"schema_version": 1, "continuity_verified": True, "host": HOST,
             "ledger_path": str(ledger_path), "prefix_bytes": len(data),
             "prefix_sha256": hashlib.sha256(data).hexdigest()}
    (state / P.AUTHORITY_FILE).write_text(json.dumps(owner), encoding="utf-8")
    with unittest.mock.patch.object(P.socket, "gethostname", return_value=HOST):
        reason = P.ledger_reason(state, ID, HEAD)
    write("ledger-operation-conflict",
          replace_root({"operation": "ledger_reason", "source_id": ID, "head": HEAD,
                        "ledger": {"available": True, "writable": True, "text": text,
                                   "host": HOST, "path": str(ledger_path),
                                   "authority": {"available": True, "document": owner}}},
                       root),
          reason)
