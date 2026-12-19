"""Write the synthetic `<name>.input.json` requests of this crate.

The graph inputs carry real `source_hash` and `normalized_graph_hash` values;
those come from the vault's `okf_artifact_contract.py`, so the inputs are
reproducible. Run `generate_expected.py` afterwards to write the Python output
for every input. Nothing here touches the vault, Multica or the network.

A value `{"$repeat": [unit, times]}` stands for `unit * times`
(`generate_expected.py` and `tests/parity.rs` expand it).
"""

import argparse
import importlib
import json
import sys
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

CASES = {}
artifact = None

NS = "project:demo"
DEMO = "4_Project/Demo"
GENERATED_AT = "2026-01-02T03:04:05Z"


def repeat(unit, times):
    return {"$repeat": [unit, times]}


def text_of(value):
    return value["$repeat"][0] * value["$repeat"][1] if isinstance(value, dict) else value


def add(name, value):
    if name in CASES:
        raise RuntimeError(f"duplicate case {name}")
    CASES[name] = value


# --- contracts ------------------------------------------------------------------


def contract_text(
    namespaces=((NS, (DEMO,), "internal"),),
    restricted=("secret", "token"),
    fixtures=None,
    agent_runs="[Q18, Q19, Q20]",
    source="fixture.md",
    schema="okf-evidence-contract.v2",
    restricted_block=None,
    prefix="# Contract\n",
    fixtures_block=None,
    namespace_block=None,
):
    ids = ", ".join(f"Q{i:02d}" for i in range(1, 21))
    lines = ["evidence_compiler_contract:", f"  schema_version: {schema}"]
    if namespace_block is not None:
        lines.append(namespace_block)
    elif namespaces is not None:
        lines.append("  namespace_registry:")
        for name, roots, sensitivity in namespaces:
            lines.append(f"    - namespace: {name}")
            lines.append("      roots:")
            lines.extend(f"        - {root}" for root in roots)
            lines.append(f"      default_sensitivity: {sensitivity}")
    if restricted_block is not None:
        lines.append(restricted_block)
    elif restricted is not None:
        lines.append("  restricted_path_fragments:")
        lines.extend(f"    - {fragment}" for fragment in restricted)
    lines.append("  evaluation:")
    if source is not None:
        lines.append(f"    source_contract: {source}")
    lines.append(fixtures_block if fixtures_block is not None else f"    fixture_ids: {fixtures if fixtures is not None else '[' + ids + ']'}")
    if agent_runs is not None:
        lines.append(f"    agent_run_fixture_ids: {agent_runs}")
    return prefix + "```yaml\n" + "\n".join(lines) + "\n```\n"


STD = contract_text()


def std_request(**overrides):
    value = {"kind": "Decision", "query": "local JSON", "namespace": NS}
    value.update(overrides)
    return value


# --- notes and graphs -----------------------------------------------------------


def note(path, text):
    return {"path": path, "text": text}


def decision_note(title, decision=None, rationale=None, alternatives=None, status=None, front=None):
    head = ""
    if front is not None or status is not None:
        pairs = dict(front or {})
        if status is not None:
            pairs["decision_status"] = status
        head = "---\n" + "".join(f"{key}: {value}\n" for key, value in pairs.items()) + "---\n"
    body = f"# {title}\n"
    for heading, content in (("Decision", decision), ("Rationale", rationale), ("Alternatives", alternatives)):
        if content is not None:
            body += f"\n## {heading}\n\n{content}\n"
    return head + body


def graph_for(notes, nodes, edges, schema="okf-derived-graph.v2", **node_extra):
    """Build a validated graph over `notes` (`{path: text}`)."""
    texts = {path: text_of(text) for path, text in notes.items()}
    graph_nodes = []
    for node_id, path, extra in nodes:
        node = {
            "id": node_id,
            "type": "Decision",
            "title": node_id.upper(),
            "source_path": path,
            "source_hash": artifact.sha256_bytes(texts[path].encode("utf-8")),
            "namespace": NS,
            "sensitivity": "internal",
        }
        node.update(node_extra)
        node.update(extra)
        graph_nodes.append(node)
    by_id = {node["id"]: node for node in graph_nodes}
    graph_edges = []
    for edge_id, from_id, to_id, relation, extra in edges:
        edge = {
            "edge_id": edge_id,
            "from_id": from_id,
            "to_id": to_id,
            "relation_type": relation,
            "source_path": by_id[from_id]["source_path"],
            "source_hash": by_id[from_id]["source_hash"],
            "origin": "explicit",
            "review_status": "accepted",
        }
        edge.update(extra)
        graph_edges.append(edge)
    graph = {
        "schema_version": schema,
        "generated_at": "2026-08-09T00:00:00Z",
        "bundle_path": "bundle",
        "bundle_hash": "sha256:bundle",
        "node_count": len(graph_nodes),
        "edge_count": len(graph_edges),
        "warning_count": 0,
        "warnings": [],
        "nodes": graph_nodes,
        "edges": graph_edges,
    }
    graph["normalized_graph_hash"] = artifact.normalized_graph_hash(expanded(graph))
    return graph


def expanded(value):
    if isinstance(value, dict):
        if list(value) == ["$repeat"]:
            return text_of(value)
        return {key: expanded(item) for key, item in value.items()}
    if isinstance(value, list):
        return [expanded(item) for item in value]
    return value


def compile_input(
    notes,
    seeds=None,
    graph=None,
    discovery="override",
    contract=None,
    duration_ms=7,
    deadline=None,
    **request_overrides,
):
    value = {
        "op": "compile_packet",
        "contract_text": contract if contract is not None else STD,
        "request": std_request(**request_overrides),
        "notes": [note(path, text) for path, text in (notes.items() if isinstance(notes, dict) else notes)],
        "graph": graph,
        "generated_at": GENERATED_AT,
        "duration_ms": duration_ms,
    }
    if discovery == "override":
        value["discovery"] = {"seeds": list(seeds or [])}
    elif discovery is not None:
        value["discovery"] = discovery
    if deadline is not None:
        value["deadline_after_sources"] = deadline
    return value


# --- the six in-memory vault cases -------------------------------------------------

A_TEXT = "# A\n\n## Decision\n\nUse local JSON.\n\n## Rationale\n\nPortable.\n\n## Alternatives\n\nAWS.\n\n## Status\n\nadopted\n"
B_TEXT = "# B\n\n## Decision\n\nUse cache.\n"
C_TEXT = "# C\n\n## Decision\n\nUse adapter.\n"
VAULT_NOTES = {f"{DEMO}/a.md": A_TEXT, f"{DEMO}/b.md": B_TEXT, f"{DEMO}/c.md": C_TEXT}


def vault_graph(notes=None, schema="okf-derived-graph.v2"):
    notes = notes or VAULT_NOTES
    return graph_for(
        notes,
        [("a", f"{DEMO}/a.md", {}), ("b", f"{DEMO}/b.md", {}), ("c", f"{DEMO}/c.md", {})],
        [("e0", "a", "b", "references", {}), ("e1", "b", "c", "references", {})],
        schema=schema,
    )


CANDIDATE = """---
title: Candidate decision
decision_status: candidate
recorded_by: ai
---
# Candidate decision

## Decision

Maybe use the local adapter.

## Rationale

The option was mentioned in a plan.

## Alternatives

Not recorded.
"""
ADOPTED = """---
title: Adopted decision
decision_status: adopted
---
# Adopted decision

## Decision

Use the local adapter.

## Rationale

It is read-only.

## Alternatives

Not recorded.
"""


def vault_cases():
    add(
        "vault-decision-packet-uses-two-hop-graph-and-citations",
        compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], vault_graph()),
    )
    add(
        "vault-invalid-query-fails-before-discovery",
        compile_input(VAULT_NOTES, [], None, query=" "),
    )
    add(
        "vault-invalid-namespace-fails-before-discovery",
        compile_input(VAULT_NOTES, [], None, query="x", namespace="project:missing"),
    )
    add(
        "vault-restricted-path-is-excluded",
        compile_input(
            {f"{DEMO}/secret-note.md": "# Secret\n\n## Decision\n\nNever emit.\n"},
            [f"{DEMO}/secret-note.md"],
            query="secret",
        ),
    )
    stale = vault_graph(schema="okf-derived-graph.v1")
    add(
        "vault-stale-or-v1-graph-falls-back-without-serving-it",
        compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], stale, query="local"),
    )
    candidate_notes = {f"{DEMO}/Decision/candidate.md": CANDIDATE}
    add(
        "vault-candidate-decision-is-filtered-from-current-scope",
        compile_input(candidate_notes, [f"{DEMO}/Decision/candidate.md"], query="candidate"),
    )
    add(
        "vault-candidate-decision-served-in-review-scope",
        compile_input(
            candidate_notes,
            [f"{DEMO}/Decision/candidate.md"],
            query="candidate",
            decision_scope="review",
        ),
    )
    add(
        "vault-candidate-does-not-consume-current-source-budget",
        compile_input(
            {
                f"{DEMO}/Decision/candidate.md": "---\ntitle: Candidate\ndecision_status: candidate\n---\n# Candidate\n\n## Decision\nMaybe.\n",
                f"{DEMO}/Decision/adopted.md": ADOPTED,
            },
            [f"{DEMO}/Decision/candidate.md", f"{DEMO}/Decision/adopted.md"],
            query="adapter",
            max_sources=1,
        ),
    )


# --- load_contract -----------------------------------------------------------------


def contract_cases():
    def load(name, text):
        add(f"contract-{name}", {"op": "load_contract", "text": text})

    load("ok-basic", STD)
    load(
        "ok-two-namespaces",
        contract_text(namespaces=((NS, (DEMO, "4_Project/Other"), "internal"), ("lane:two", ("2_Literature",), "private"))),
    )
    load("ok-crlf", STD.replace("\n", "\r\n"))
    load("ok-bom", "\ufeff" + STD)
    load("ok-lone-cr", STD.replace("\n", "\r"))
    load("fence-missing", "# Contract\n\nschema_version: okf-evidence-contract.v2\n")
    load("fence-unclosed", "```yaml\nschema_version: okf-evidence-contract.v2\n")
    load("fence-wrong-language", STD.replace("```yaml", "```json"))
    load("fence-empty", "```yaml\n```\n")
    load("v1-schema", contract_text(schema="okf-evidence-contract.v1"))
    load("schema-in-later-fence-only", "```yaml\nother: 1\n```\n" + STD)
    load("fixture-count-19", contract_text(fixtures="[" + ", ".join(f"Q{i:02d}" for i in range(1, 20)) + "]"))
    load("fixture-count-21", contract_text(fixtures="[" + ", ".join(f"Q{i:02d}" for i in range(1, 22)) + "]"))
    swapped = [f"Q{i:02d}" for i in range(1, 21)]
    swapped[0], swapped[1] = swapped[1], swapped[0]
    load("fixture-order-swapped", contract_text(fixtures="[" + ", ".join(swapped) + "]"))
    duplicate = [f"Q{i:02d}" for i in range(1, 21)]
    duplicate[19] = "Q05"
    load("fixture-duplicate-id", contract_text(fixtures="[" + ", ".join(duplicate) + "]"))
    load("fixture-ids-missing", contract_text(fixtures="[]"))
    load("fixture-ids-quoted-inline", contract_text(fixtures="[" + ", ".join(f"'Q{i:02d}'" if i % 2 else f'"Q{i:02d}"' for i in range(1, 21)) + "]"))
    block = "    fixture_ids:\n" + "\n".join(f"      - Q{i:02d}" for i in range(1, 21))
    load("fixture-ids-block-list", contract_text(fixtures_block=block))
    load(
        "fixture-ids-block-list-quoted",
        contract_text(fixtures_block="    fixture_ids:\n" + "\n".join(f"      - \"Q{i:02d}\"" for i in range(1, 21))),
    )
    load(
        "fixture-ids-inline-spread-over-lines",
        contract_text(fixtures_block="    fixture_ids: [" + ",\n      ".join(f"Q{i:02d}" for i in range(1, 21)) + "]"),
    )
    load(
        "fixture-ids-inline-after-newline",
        contract_text(fixtures_block="    fixture_ids:\n      [" + ", ".join(f"Q{i:02d}" for i in range(1, 21)) + "]"),
    )
    load(
        "fixture-ids-inline-blank-items",
        contract_text(fixtures="[" + ", , ".join(f"Q{i:02d}" for i in range(1, 21)) + ", ]"),
    )
    load("namespace-missing", contract_text(namespaces=None))
    load("namespace-registry-empty", contract_text(namespace_block="  namespace_registry:"))
    load("source-missing", contract_text(source=None))
    load("source-blank-value-spans-next-line", contract_text(source="\n    note: x"))
    load("source-with-trailing-spaces", contract_text(source="fixture.md   "))
    load("restricted-inline", contract_text(restricted_block="  restricted_path_fragments: [secret, 'token', \"Private\"]"))
    load("restricted-block-quoted", contract_text(restricted=("'secret'", '"Token"', "plain")))
    load("restricted-missing", contract_text(restricted=None))
    load("restricted-empty-inline", contract_text(restricted_block="  restricted_path_fragments: []"))
    load("restricted-empty-quoted-item-kept", contract_text(restricted_block="  restricted_path_fragments: [secret, '']"))
    load(
        "restricted-block-blank-line-before-first-item",
        contract_text(restricted_block="  restricted_path_fragments:\n\n    - secret\n    - token"),
    )
    load(
        "restricted-block-blank-line-between-items",
        contract_text(restricted_block="  restricted_path_fragments:\n    - secret\n\n    - token"),
    )
    load(
        "restricted-block-dash-without-indent",
        contract_text(restricted_block="  restricted_path_fragments:\n- secret"),
    )
    load(
        "restricted-block-empty-dash-swallows-next-line",
        contract_text(restricted_block="  restricted_path_fragments:\n    -   \n    - token\n    - last"),
    )
    load("restricted-block-no-space-after-dash", contract_text(restricted_block="  restricted_path_fragments:\n    -secret"))
    load("agent-runs-missing", contract_text(agent_runs=None))
    load("agent-runs-block-list", contract_text(agent_runs="\n      - Q18\n      - Q19"))
    load("agent-runs-duplicates", contract_text(agent_runs="[Q18, Q18, Q19]"))
    load("default-sensitivity-private", contract_text(namespaces=((NS, (DEMO,), "private"),)))
    load("default-sensitivity-padded", contract_text(namespaces=((NS, (DEMO,), "  public  "),)))
    load("namespace-name-padded", contract_text(namespaces=(("  project:demo  ", (DEMO,), "internal"),)))
    load("namespace-duplicate-later-wins", contract_text(namespaces=((NS, (DEMO,), "internal"), (NS, ("4_Project/Late",), "public"))))
    load("namespace-roots-blank-line", contract_text(namespace_block="  namespace_registry:\n    - namespace: project:demo\n      roots:\n\n        - 4_Project/Demo\n      default_sensitivity: internal"))
    load("namespace-roots-no-sensitivity", contract_text(namespace_block="  namespace_registry:\n    - namespace: project:demo\n      roots:\n        - 4_Project/Demo"))
    load("namespace-value-on-next-line", contract_text(namespace_block="  namespace_registry:\n    - namespace:\n      roots:\n        - 4_Project/Demo\n      default_sensitivity: internal"))
    load("namespace-roots-inline-not-parsed", contract_text(namespace_block="  namespace_registry:\n    - namespace: project:demo\n      roots: [4_Project/Demo]\n      default_sensitivity: internal"))
    load("japanese-values", contract_text(namespaces=(("project:日本語", ("4_Project/資料",), "internal"),), restricted=("秘密",)))
    load("fixture-key-prefix-not-matched", contract_text(fixtures="[]", agent_runs="[Q18]").replace("agent_run_fixture_ids", "xagent_run_fixture_ids"))


# --- validate_request --------------------------------------------------------------


def validate_cases():
    def validate(name, **overrides):
        add(
            f"request-{name}",
            {"op": "validate_request", "contract_text": STD, "request": std_request(**overrides)},
        )

    validate("ok-defaults")
    validate("ok-all-explicit", sensitivity_ceiling="private", max_sources=12, timeout_ms=30000, mode="graph_only", decision_scope="historical")
    validate("kind-agent-run", kind="AgentRun")
    validate("kind-invalid", kind="Other")
    validate("kind-lowercase-invalid", kind="decision")
    validate("kind-invalid-beats-query", kind="x", query=" ")
    validate("query-empty", query="")
    validate("query-whitespace-only", query=" \n\t ")
    validate("query-unicode-whitespace-only", query="\u3000\u00a0\u2003")
    validate("query-exactly-32kib", query=repeat("a", 32768))
    validate("query-over-32kib", query=repeat("a", 32769))
    validate("query-multibyte-within-limit", query=repeat("あ", 10922))
    validate("query-multibyte-over-limit", query=repeat("あ", 10923))
    validate("query-invalid-beats-namespace", query="", namespace="project:missing")
    validate("namespace-unknown", namespace="project:missing")
    validate("namespace-empty", namespace="")
    validate("namespace-case-sensitive", namespace="Project:Demo")
    validate("namespace-invalid-beats-sensitivity", namespace="x", sensitivity_ceiling="restricted")
    validate("sensitivity-public", sensitivity_ceiling="public")
    validate("sensitivity-internal", sensitivity_ceiling="internal")
    validate("sensitivity-private", sensitivity_ceiling="private")
    validate("sensitivity-restricted", sensitivity_ceiling="restricted")
    validate("sensitivity-unknown", sensitivity_ceiling="secret")
    validate("sensitivity-uppercase", sensitivity_ceiling="Internal")
    validate("limit-sources-zero", max_sources=0)
    validate("limit-sources-one", max_sources=1)
    validate("limit-sources-twelve", max_sources=12)
    validate("limit-sources-thirteen", max_sources=13)
    validate("limit-sources-negative", max_sources=-1)
    validate("limit-timeout-999", timeout_ms=999)
    validate("limit-timeout-1000", timeout_ms=1000)
    validate("limit-timeout-30000", timeout_ms=30000)
    validate("limit-timeout-30001", timeout_ms=30001)
    validate("limit-invalid-beats-mode", max_sources=0, mode="x")
    for mode in ("hybrid", "qmd_only", "graph_only"):
        validate(f"mode-{mode}", mode=mode)
    validate("mode-unknown", mode="graph")
    validate("mode-empty", mode="")
    for scope in ("current", "historical", "review"):
        validate(f"scope-{scope}", decision_scope=scope)
    validate("scope-unknown", decision_scope="all")
    validate("scope-checked-for-agent-run", kind="AgentRun", decision_scope="all")
    validate("mode-invalid-beats-scope", mode="x", decision_scope="y")


# --- qmd_path / path_allowed / node_serves_default --------------------------------


def qmd_cases():
    values = {
        "plain": "4_Project/Demo/a.md",
        "alias-fleeting": "1-Fleeting/x.md",
        "alias-literature": "2-Literature/x.md",
        "alias-permanent": "3-Permanent/x.md",
        "alias-project": "4-Project/Demo/a.md",
        "alias-structure": "5-Structure/x.md",
        "alias-not-prefix": "x/4-Project/a.md",
        "alias-needs-slash": "4-Project",
        "alias-underscore-untouched": "4_Project/Demo/a.md",
        "unknown-prefix-untouched": "9-Misc/x.md",
        "qmd-uri": "qmd://obsidian-note/4_Project/Demo/a.md",
        "qmd-uri-alias": "qmd://obsidian-note/4-Project/Demo/a.md",
        "qmd-uri-minimal": "qmd://a/b",
        "qmd-uri-deep": "qmd://c/d/e/f/g.md",
        "qmd-uri-empty-path": "qmd://a/b/",
        "qmd-uri-line-number": "qmd://obsidian-note/4_Project/Demo/a.md:42",
        "qmd-uri-percent": "qmd://obsidian-note/4_Project/Demo/%E3%81%82.md",
        "qmd-uri-uppercase-scheme-untouched": "QMD://a/b/c.md",
        "qmd-uri-encoded-scheme": "%71md://a/b/c.md",
        "qmd-uri-encoded-slashes": "qmd:%2F%2Fa/b/c.md",
        "percent-space": "4_Project/My%20Note.md",
        "percent-utf8-run": "4_Project/%E6%97%A5%E6%9C%AC.md",
        "percent-invalid-utf8": "4_Project/%FF.md",
        "percent-lone-percent": "4_Project/100%.md",
        "percent-bad-hex": "4_Project/%zz.md",
        "percent-truncated": "4_Project/a%2",
        "percent-lowercase-hex": "4_Project/%e3%81%82.md",
        "percent-slash": "4_Project%2FDemo/a.md",
        "percent-dash-alias": "4%2DProject/a.md",
        "percent-mixed-valid-invalid": "a%41%zz%42",
        "backslashes": "4_Project\\Demo\\a.md",
        "backslashes-alias": "4-Project\\Demo\\a.md",
        "backslash-leading": "\\4_Project\\a.md",
        "leading-slashes": "///4_Project/a.md",
        "leading-slash-alias": "/4-Project/a.md",
        "leading-only-slashes": "////",
        "trailing-line-number": "4_Project/a.md:7",
        "trailing-line-number-long": "4_Project/a.md:1234567890",
        "trailing-colon-only": "4_Project/a.md:",
        "trailing-colon-letters": "4_Project/a.md:abc",
        "two-line-numbers": "4_Project/a.md:1:2",
        "line-number-before-newline": "4_Project/a.md:12%0A",
        "line-number-then-text": "4_Project/a.md:12x",
        "digits-without-colon": "4_Project/a12",
        "colon-in-middle": "4_Project/a:5/b.md",
        "empty": "",
        "alias-then-line-number": "4-Project/a.md:3",
        "percent-then-alias-then-line": "%34-Project/a.md:9",
        "windows-drive-untouched": "C:/x/a.md",
        "dot-segments-untouched": "./4_Project/../a.md",
        "japanese": "4-Project/日本語/ノート.md:3",
    }
    for name, value in values.items():
        add(f"qmd-path-{name}", {"op": "qmd_path", "value": value})


def path_cases():
    def check(name, path, contract=STD, **overrides):
        add(
            f"path-{name}",
            {"op": "path_allowed", "path": path, "contract_text": contract, "request": std_request(**overrides)},
        )

    check("accepted", f"{DEMO}/a.md")
    check("accepted-root-exact", DEMO)
    check("accepted-nested", f"{DEMO}/x/y/z.md")
    check("accepted-agent-run-kind", f"{DEMO}/a.md", kind="AgentRun")
    check("root-prefix-without-slash", "4_Project/Demo2/a.md")
    check("root-prefix-partial", "4_Project/Dem")
    check("outside-namespace", "4_Project/Other/a.md")
    check("outside-case-sensitive", "4_project/demo/a.md")
    check("outside-leading-slash", f"/{DEMO}/a.md")
    check("outside-backslashes", "4_Project\\Demo\\a.md")
    check("outside-alias-not-applied", "4-Project/Demo/a.md")
    check("derived-hyphen", f"{DEMO}/data/okf-graph.json")
    check("derived-underscore", f"{DEMO}/data/okf_graph.json")
    check("derived-mixed-case", f"{DEMO}/DATA/OKF-Graph.json")
    check("derived-needs-leading-slash", "data/okf-graph.json")
    check("derived-other-name", f"{DEMO}/data/other.json")
    check("derived-beats-restricted", f"{DEMO}/data/okf-secret.json")
    check("derived-beats-outside", "elsewhere/data/okf-x.json")
    check("restricted-secret", f"{DEMO}/secret-note.md")
    check("restricted-token-uppercase", f"{DEMO}/TOKEN.md")
    check("restricted-mixed-case", f"{DEMO}/MySeCrEt/a.md")
    check("restricted-substring", f"{DEMO}/notokenizer.md")
    check("restricted-beats-outside", "elsewhere/secret.md")
    check("restricted-fragment-mixed-case-contract", f"{DEMO}/private-notes.md", contract=contract_text(restricted=("PrIvAtE",)))
    check("restricted-in-namespace-root-name", "secret/a.md", contract=contract_text(namespaces=((NS, ("secret",), "internal"),)))
    check("restricted-empty-fragment-blocks-all", f"{DEMO}/a.md", contract=contract_text(restricted_block="  restricted_path_fragments: [secret, '']"))
    check("no-restricted-fragments", f"{DEMO}/secret.md", contract=contract_text(restricted=None))
    check("two-roots-second", "4_Project/Other/a.md", contract=contract_text(namespaces=((NS, (DEMO, "4_Project/Other"), "internal"),)))
    check("two-roots-neither", "4_Project/Third/a.md", contract=contract_text(namespaces=((NS, (DEMO, "4_Project/Other"), "internal"),)))
    check("root-trailing-slash", f"{DEMO}/a.md", contract=contract_text(namespace_block=f"  namespace_registry:\n    - namespace: {NS}\n      roots:\n        - {DEMO}/\n      default_sensitivity: internal"))
    check("root-trailing-slash-exact-not-equal", DEMO, contract=contract_text(namespace_block=f"  namespace_registry:\n    - namespace: {NS}\n      roots:\n        - {DEMO}/\n      default_sensitivity: internal"))
    check("second-namespace", "2_Literature/a.md", contract=contract_text(namespaces=((NS, (DEMO,), "internal"), ("lane:two", ("2_Literature",), "private"))), namespace="lane:two")
    check("dot-segments-restricted", f"{DEMO}/./secret/../a.md")
    check("japanese-restricted", "4_Project/資料/秘密.md", contract=contract_text(namespaces=(("n", ("4_Project/資料",), "internal"),), restricted=("秘密",)), namespace="n")


def serves_cases():
    nodes = {
        "non-decision": {"type": "Concept", "status": "rejected"},
        "type-missing": {"status": "rejected"},
        "type-null": {"type": None, "status": "rejected"},
        "type-empty": {"type": "", "status": "rejected"},
        "type-padded-is-not-decision": {"type": "Decision ", "status": "rejected"},
        "type-lowercase-is-not-decision": {"type": "decision", "status": "rejected"},
        "decision-adopted-record-status": {"type": "Decision", "record_status": "adopted"},
        "decision-candidate-record-status": {"type": "Decision", "record_status": "candidate"},
        "decision-rejected": {"type": "Decision", "record_status": "rejected"},
        "decision-deferred": {"type": "Decision", "decision_status": "deferred"},
        "decision-superseded": {"type": "Decision", "status": "superseded"},
        "decision-adopted-decision-status": {"type": "Decision", "decision_status": "adopted"},
        "decision-adopted-status": {"type": "Decision", "status": "adopted"},
        "decision-record-status-wins": {"type": "Decision", "record_status": "adopted", "decision_status": "candidate", "status": "rejected"},
        "decision-record-status-candidate-wins": {"type": "Decision", "record_status": "candidate", "decision_status": "adopted", "status": "adopted"},
        "decision-decision-status-wins-over-status": {"type": "Decision", "decision_status": "candidate", "status": "adopted"},
        "decision-v1-no-status": {"type": "Decision"},
        "decision-v1-null-status": {"type": "Decision", "status": None},
        "decision-blank-status": {"type": "Decision", "status": ""},
        "decision-whitespace-status": {"type": "Decision", "status": "   "},
        "decision-empty-record-falls-through": {"type": "Decision", "record_status": "", "decision_status": "candidate"},
        "decision-null-record-falls-through": {"type": "Decision", "record_status": None, "status": "rejected"},
        "decision-all-blank-then-whitespace": {"type": "Decision", "record_status": "", "decision_status": "", "status": " "},
        "decision-mixed-case-adopted": {"type": "Decision", "status": " ADOPTED "},
        "decision-adopted-with-newline": {"type": "Decision", "status": "adopted\n"},
        "decision-unknown-status": {"type": "Decision", "status": "weird"},
        "decision-numeric-zero-status": {"type": "Decision", "status": 0},
        "decision-numeric-status": {"type": "Decision", "status": 7},
        "decision-false-status": {"type": "Decision", "status": False},
        "decision-true-status": {"type": "Decision", "status": True},
        "decision-zero-then-adopted": {"type": "Decision", "record_status": 0, "decision_status": "adopted"},
    }
    for name, node in nodes.items():
        add(f"serves-{name}", {"op": "node_serves_default", "node": node})


# --- graph_expand -------------------------------------------------------------------


def raw_graph(nodes, edges):
    """A graph for the `graph_expand` op (which does not validate it)."""
    out_nodes = []
    for node_id, path, extra in nodes:
        node = {"id": node_id, "type": "Concept", "source_path": path}
        node.update(extra)
        out_nodes.append(node)
    out_edges = []
    for edge in edges:
        edge_id, from_id, to_id = edge[0], edge[1], edge[2]
        relation = edge[3] if len(edge) > 3 else "references"
        extra = edge[4] if len(edge) > 4 else {}
        value = {
            "edge_id": edge_id,
            "from_id": from_id,
            "to_id": to_id,
            "relation_type": relation,
            "origin": "explicit",
            "review_status": "accepted",
        }
        value.update(extra)
        out_edges.append(value)
    return {"nodes": out_nodes, "edges": out_edges}


def chain(count, prefix="n"):
    nodes = [(f"{prefix}{i}", f"{DEMO}/{prefix}{i}.md", {}) for i in range(count)]
    edges = [(f"e{i}", f"{prefix}{i}", f"{prefix}{i + 1}") for i in range(count - 1)]
    return raw_graph(nodes, edges)


def expand_cases():
    def expand(name, graph, seeds, **kwargs):
        add(f"expand-{name}", {"op": "graph_expand", "graph": graph, "seeds": seeds, **kwargs})

    p = lambda name: f"{DEMO}/{name}.md"
    expand("one-hop-limit", chain(4), [p("n0")], max_hops=1)
    expand("zero-hops-seed-only", chain(4), [p("n0")], max_hops=0)
    expand("two-hops-default", chain(5), [p("n0")])
    expand("two-hops-from-middle", chain(5), [p("n2")])
    expand("three-hops-explicit", chain(5), [p("n0")], max_hops=3)
    expand("seed-not-in-graph", chain(3), [p("missing")])
    expand("no-seeds", chain(3), [])
    expand("empty-graph", {}, [p("n0")])
    expand("empty-lists-graph", {"nodes": [], "edges": []}, [p("n0")])
    expand("seed-alias-and-percent", chain(3), ["4-Project/Demo/n0.md", "qmd://c/4_Project/Demo/n2.md:5"])
    expand("duplicate-seeds", chain(3), [p("n0"), p("n0")])
    expand("two-seeds-breadth-order", chain(5), [p("n4"), p("n0")])
    cycle = raw_graph(
        [("a", p("a"), {}), ("b", p("b"), {}), ("c", p("c"), {})],
        [("e1", "a", "b"), ("e2", "b", "c"), ("e3", "c", "a")],
    )
    expand("cycle", cycle, [p("a")])
    star = raw_graph(
        [("hub", p("hub"), {})] + [(f"s{i}", p(f"s{i}"), {}) for i in range(5)],
        [(f"e{i}", "hub", f"s{i}", "references") for i in range(5)],
    )
    expand("fanout-not-exceeded", star, [p("hub")], fanout=5)
    expand("fanout-exceeded", star, [p("hub")], fanout=3)
    expand("fanout-one", star, [p("hub")], fanout=1)
    expand("fanout-zero", star, [p("hub")], fanout=0)
    expand("node-cap-limits-chain", chain(6), [p("n0")], max_nodes=2, max_hops=5)
    expand("node-cap-exact-fit", chain(3), [p("n0")], max_nodes=3, max_hops=5)
    expand("node-cap-one", chain(3), [p("n0")], max_nodes=1)
    expand("node-cap-zero", chain(3), [p("n0")], max_nodes=0)
    mixed = raw_graph(
        [("a", p("a"), {}), ("b", p("b"), {}), ("c", p("c"), {}), ("d", p("d"), {})],
        [
            ("e1", "a", "b", "references", {"origin": "inferred"}),
            ("e2", "a", "c", "references", {"review_status": "pending"}),
            ("e3", "a", "d", "references"),
            ("e4", "a", "ghost", "references"),
            ("e5", "ghost", "a", "references"),
            ("e6", "a", "d", "references", {"origin": None}),
            ("e7", "a", "c", "references", {"review_status": "Accepted"}),
        ],
    )
    expand("only-explicit-accepted-edges", mixed, [p("a")])
    sorted_graph = raw_graph(
        [("a", p("a"), {}), ("x", p("x"), {}), ("y", p("y"), {}), ("z", p("z"), {})],
        [
            ("e9", "a", "z", "b-type"),
            ("e1", "a", "y", "b-type"),
            ("e5", "a", "x", "a-type"),
            ("e2", "a", "y", "a-type"),
        ],
    )
    expand("links-sorted-by-relation-edge-neighbour", sorted_graph, [p("a")], max_hops=1)
    ties = raw_graph(
        [("a", p("a"), {}), ("m", p("m"), {}), ("k", p("k"), {})],
        [("e1", "a", "m", "r"), ("e1", "a", "k", "r")],
    )
    expand("links-tie-broken-by-neighbour-id", ties, [p("a")], max_hops=1)
    expand("duplicate-edge-id-last-value-wins", ties, [p("a")], max_hops=1)
    odd_relations = raw_graph(
        [("a", p("a"), {}), ("b", p("b"), {}), ("c", p("c"), {}), ("d", p("d"), {})],
        [
            ("e1", "a", "b", None),
            ("e2", "a", "c", "None"),
            ("e3", "a", "d", "A"),
        ],
    )
    expand("relation-type-null-sorts-as-None", odd_relations, [p("a")], max_hops=1)
    missing_relation = raw_graph(
        [("a", p("a"), {}), ("b", p("b"), {}), ("c", p("c"), {})],
        [("e1", "a", "b", "z"), ("e2", "a", "c")],
    )
    del missing_relation["edges"][1]["relation_type"]
    expand("relation-type-missing-sorts-first", missing_relation, [p("a")], max_hops=1)
    index_graph = raw_graph(
        [("idx", "index.md", {}), ("a", p("a"), {}), ("b", p("b"), {})],
        [("e1", "idx", "a"), ("e2", "a", "b")],
    )
    expand("index-md-skipped-but-traversed", index_graph, ["index.md"])
    expand("index-md-seed-alias", index_graph, ["/index.md"])
    expand("index-md-not-skipped-in-subdirectory", raw_graph([("i", p("index"), {})], []), [p("index")])
    duplicate_paths = raw_graph(
        [("a", p("a"), {}), ("b", p("a"), {}), ("c", p("c"), {})],
        [("e1", "a", "c"), ("e2", "b", "c")],
    )
    expand("two-nodes-same-path-later-wins-and-dedupes", duplicate_paths, [p("a")])
    nonserving = raw_graph(
        [
            ("a", p("a"), {"type": "Decision", "status": "adopted"}),
            ("b", p("b"), {"type": "Decision", "status": "candidate"}),
            ("c", p("c"), {"type": "Decision", "record_status": "adopted"}),
            ("d", p("d"), {"type": "Concept", "status": "rejected"}),
        ],
        [("e1", "a", "b"), ("e2", "a", "c"), ("e3", "a", "d"), ("e4", "c", "b")],
    )
    expand("non-serving-decision-edges-dropped", nonserving, [p("a")])
    expand("non-serving-decision-seed-visited-not-served", nonserving, [p("b")])
    no_path = raw_graph([("a", "", {}), ("b", p("b"), {})], [("e1", "a", "b")])
    expand("node-with-empty-source-path", no_path, [""])
    del_path = raw_graph([("a", p("a"), {}), ("b", p("b"), {})], [("e1", "a", "b")])
    del del_path["nodes"][0]["source_path"]
    expand("node-without-source-path", del_path, [p("b")])
    alias_graph = raw_graph([("a", "4-Project/Demo/a.md", {}), ("b", "qmd://v/4-Project/Demo/b.md:3", {})], [("e1", "a", "b")])
    expand("graph-paths-are-normalised", alias_graph, [p("a")])
    expand("numeric-ids", raw_graph([(1, p("a"), {}), (2, p("b"), {})], [("e1", 1, 2)]), [p("a")])
    expand("edge-ids-numeric-and-null", raw_graph([("a", p("a"), {}), ("b", p("b"), {}), ("c", p("c"), {})], [(1, "a", "b"), (None, "a", "c")]), [p("a")])
    expand("edge-extra-fields-passed-through", raw_graph([("a", p("a"), {}), ("b", p("b"), {})], [("e1", "a", "b", "references", {"weight": 1.5, "tags": ["x", 1], "meta": {"k": None}})]), [p("a")])
    expand("self-loop", raw_graph([("a", p("a"), {})], [("e1", "a", "a")]), [p("a")])
    big_chain = chain(104, "c")
    expand("default-node-cap-100", big_chain, [f"{DEMO}/c0.md"], max_hops=200)
    expand("default-node-cap-with-seeds-in-queue", big_chain, [f"{DEMO}/c0.md", f"{DEMO}/c50.md"], max_hops=200)
    many = raw_graph(
        [("hub", p("hub"), {})] + [(f"s{i:02d}", p(f"s{i:02d}"), {}) for i in range(22)],
        [(f"e{i:02d}", "hub", f"s{i:02d}") for i in range(22)],
    )
    expand("default-fanout-20-exceeded", many, [p("hub")])


# --- manifest_scan ------------------------------------------------------------------


def manifest_cases():
    def scan(name, notes, contract=STD, limit=None, **overrides):
        value = {
            "op": "manifest_scan",
            "contract_text": contract,
            "request": std_request(**overrides),
            "notes": [note(path, text) for path, text in notes.items()],
        }
        if limit is not None:
            value["limit"] = limit
        add(f"scan-{name}", value)

    scan("scores-by-term-count", {
        f"{DEMO}/one.md": "alpha",
        f"{DEMO}/two.md": "alpha beta",
        f"{DEMO}/three.md": "alpha beta gamma",
        f"{DEMO}/zero.md": "nothing",
    }, query="alpha beta gamma")
    scan("tie-broken-by-path", {f"{DEMO}/b.md": "hello", f"{DEMO}/a.md": "hello", f"{DEMO}/c/a.md": "hello"}, query="hello")
    scan("limit-keeps-best", {f"{DEMO}/n{i}.md": "term " * (i + 1) + "x" * 0 + " alpha" * (i % 3) for i in range(6)}, query="term alpha", limit=2)
    scan("default-limit-twelve", {f"{DEMO}/n{i:02d}.md": "hello" for i in range(15)}, query="hello")
    scan("duplicate-query-terms-count-twice", {f"{DEMO}/a.md": "hello", f"{DEMO}/b.md": "hello world"}, query="hello hello world")
    scan("short-terms-ignored", {f"{DEMO}/a.md": "ab cd"}, query="ab cd")
    scan("term-needs-three-chars-in-a-run", {f"{DEMO}/a.md": "ab cd abc"}, query="ab cd abc")
    scan("term-characters-dot-slash-dash-underscore", {f"{DEMO}/a.md": "see ./x-y_z/a.b", f"{DEMO}/b.md": "other"}, query="find ./x-y_z/a.b now")
    scan("non-ascii-query-has-no-terms", {f"{DEMO}/a.md": "日本語"}, query="日本語 検索")
    scan("case-insensitive", {f"{DEMO}/a.md": "HELLO World"}, query="hello WORLD")
    scan("stem-is-part-of-haystack", {f"{DEMO}/needle-title.md": "body"}, query="needle-title")
    scan("stem-with-extra-dots", {f"{DEMO}/a.b.md": "body"}, query="a.b")
    scan("text-after-32768-chars-ignored", {f"{DEMO}/a.md": "x" * 32768 + " needle", f"{DEMO}/b.md": "x" * 32760 + " needle"}, query="needle")
    scan("japanese-text-cut-by-characters", {f"{DEMO}/a.md": "あ" * 32768 + " needle", f"{DEMO}/b.md": "あ" * 100 + " needle"}, query="needle")
    scan("zero-score-skipped", {f"{DEMO}/a.md": "nothing"}, query="needle")
    scan("empty-note", {f"{DEMO}/a.md": ""}, query="needle")
    scan("oversize-note-skipped", {f"{DEMO}/big.md": repeat("a", 1048577), f"{DEMO}/ok.md": "alpha"}, query="alpha aaaa")
    scan("note-of-exactly-1mib-kept", {f"{DEMO}/big.md": repeat("a", 1048576), f"{DEMO}/ok.md": "alpha"}, query="alpha aaaa")
    scan("multibyte-size-counts-bytes", {f"{DEMO}/big.md": repeat("あ", 349526), f"{DEMO}/ok.md": "alpha"}, query="alpha")
    scan("restricted-path-skipped", {f"{DEMO}/secret.md": "needle", f"{DEMO}/ok.md": "needle"}, query="needle")
    scan("derived-artifact-skipped", {f"{DEMO}/data/okf-graph.md": "needle", f"{DEMO}/ok.md": "needle"}, query="needle")
    scan("outside-namespace-not-scanned", {"4_Project/Other/a.md": "needle", f"{DEMO}/ok.md": "needle"}, query="needle")
    scan("sibling-root-prefix-not-scanned", {"4_Project/Demo2/a.md": "needle", f"{DEMO}/ok.md": "needle"}, query="needle")
    scan("non-markdown-ignored", {f"{DEMO}/a.txt": "needle", f"{DEMO}/b.md": "needle", f"{DEMO}/c.markdown": "needle"}, query="needle")
    scan("nested-directories", {f"{DEMO}/x/y/z.md": "needle"}, query="needle")
    scan("root-is-a-file", {"4_Project/single.md": "needle", "4_Project/other.md": "needle"}, contract=contract_text(namespaces=((NS, ("4_Project/single.md",), "internal"),)), query="needle")
    scan("root-is-a-file-any-extension", {"4_Project/single.txt": "needle"}, contract=contract_text(namespaces=((NS, ("4_Project/single.txt",), "internal"),)), query="needle")
    scan("two-roots", {f"{DEMO}/a.md": "needle", "4_Project/Other/b.md": "needle"}, contract=contract_text(namespaces=((NS, (DEMO, "4_Project/Other"), "internal"),)), query="needle")
    scan("overlapping-roots-list-a-note-twice", {f"{DEMO}/a.md": "needle", f"{DEMO}/sub/b.md": "needle"}, contract=contract_text(namespaces=((NS, (DEMO, f"{DEMO}/sub"), "internal"),)), query="needle")
    scan("crlf-text", {f"{DEMO}/a.md": "line one\r\nneedle\r\n"}, query="needle")
    scan("bom-text", {f"{DEMO}/a.md": "\ufeffneedle"}, query="needle")
    scan("frontmatter-counts-as-text", {f"{DEMO}/a.md": "---\nkey: needle\n---\n"}, query="needle")
    scan("no-notes", {}, query="needle")
    scan("second-namespace", {"2_Literature/a.md": "needle", f"{DEMO}/b.md": "needle"}, contract=contract_text(namespaces=((NS, (DEMO,), "internal"), ("lane:two", ("2_Literature",), "private"))), namespace="lane:two", query="needle")
    scan("agent-run-kind", {f"{DEMO}/a.md": "needle"}, kind="AgentRun", query="needle")
    scan("japanese-path", {f"{DEMO}/資料.md": "needle"}, query="needle")


# --- split_note / extract_fields / decision_scope_allows ---------------------------


def split_cases():
    def split(name, text):
        add(f"split-{name}", {"op": "split_note", "text": text})

    split("empty", "")
    split("plain-body", "just text\nmore")
    split("frontmatter-basic", "---\ntitle: T\nStatus: Adopted\n---\n# H\n\nbody\n")
    split("frontmatter-crlf", "---\r\ntitle: T\r\n---\r\n# H\r\n\r\nbody\r\n")
    split("frontmatter-lone-cr", "---\rtitle: T\r---\r# H\rbody\r")
    split("frontmatter-unterminated", "---\ntitle: T\n# H\nbody\n")
    split("frontmatter-no-trailing-newline-after-closing", "---\ntitle: T\n---")
    split("frontmatter-empty", "---\n---\n# H\n")
    split("frontmatter-empty-line-only", "---\n\n---\n# H\n")
    split("frontmatter-not-at-start", "\n---\ntitle: T\n---\n# H\n")
    split("frontmatter-quotes-stripped", "---\na: 'x'\nb: \"y\"\nc: 'mixed\"\nd: '' \ne: \"\"\n---\n")
    split("frontmatter-empty-values-skipped", "---\na:\nb:   \nc: x\n---\n")
    split("frontmatter-keys-lowercased", "---\nTitle: T\nDECISION_STATUS: adopted\n---\n")
    split("frontmatter-duplicate-keys-last-wins", "---\na: 1\na: 2\n---\n")
    split("frontmatter-invalid-lines-ignored", "---\nnot a key\n- item\nkey with space: v\nok-key_1: v\n: v\n---\n")
    split("frontmatter-value-with-colons", "---\nurl: http://x/y:8\n---\n")
    split("frontmatter-indented-key-ignored", "---\n  indented: v\nplain: w\n---\n")
    split("frontmatter-japanese-value", "---\ntitle: 決定\n---\n")
    split("frontmatter-spaces-after-colon", "---\na:     spaced   value   \n---\n")
    split("frontmatter-inner-delimiter-splits-once", "---\na: 1\n---\nbody\n---\nb: 2\n---\n")
    split("frontmatter-form-feed-line-break", "---\na: 1\x0cb: 2\n---\n")
    split("headings-nested", "# A\ntext a\n## B\ntext b\n### C\ntext c\n## D\ntext d\n# E\ntext e\n")
    split("headings-repeated", "## X\none\n## X\ntwo\n")
    split("headings-deeper-then-shallower", "### Deep\nd\n# Top\nt\n")
    split("headings-level-seven-not-a-heading", "####### Seven\nbody\n")
    split("headings-no-space-not-a-heading", "#tag\n# Real\nbody\n")
    split("headings-trailing-hashes-kept", "# Title ##\nbody\n")
    split("headings-trailing-spaces", "#   Title   \nbody\n")
    split("headings-tab-after-hashes", "#\tTab\nbody\n")
    split("headings-text-on-later-line", "#\n\nLater\nbody\n")
    split("headings-empty-heading-borrows-next-line", "# \nNext\nbody\n")
    split("headings-hash-only-last-line", "# A\nbody\n#")
    split("headings-hash-space-last-line", "# A\nbody\n# ")
    split("headings-indented-not-a-heading", "  # Indented\nbody\n")
    split("headings-inside-code-fence-still-parsed", "# A\n```\n# Not code\n```\n")
    split("headings-japanese", "# 決定\n内容\n## 理由\n理由本文\n")
    split("headings-blank-lines-between", "# A\n\n\n\n## B\n\n\n")
    split("headings-content-stripped", "# A\n\n  body  \n\n")
    split("headings-after-frontmatter", "---\na: b\n---\n# A\nx\n")
    split("headings-crlf", "# A\r\nbody\r\n## B\r\nmore\r\n")
    split("headings-eight-hashes-then-six", "######## no\n###### six\nbody\n")
    split("headings-six-then-one", "###### six\ns\n# one\no\n")
    split("headings-same-level-sibling-ends-section", "## a\nx\n## b\ny\n")
    split("headings-trailing-blank-lines-eaten-by-heading", "# A   \n\n\n\nbody\n")


DECISION_FULL = """---
title: Full
decision_status: adopted
decision_kind: technical
recorded_by: ai
review_status: reviewed
adoption_mode: auto
impact: security
source_refs: docs/a.md
supersedes: old-1
---
# Full

## Decision

Use A.

## Rationale

Because.

## Alternatives

B.

## Consequences

Cost.
"""


def extract_cases():
    def extract(name, kind, text):
        add(f"extract-{name}", {"op": "extract_fields", "kind": kind, "text": text})

    extract("decision-full-frontmatter", "Decision", DECISION_FULL)
    extract("decision-minimal-defaults", "Decision", "# T\n\n## Decision\n\nUse it.\n")
    extract("decision-empty-note", "Decision", "")
    extract("decision-no-sections", "Decision", "---\ndecision_status: adopted\n---\n# T\n")
    extract("decision-alias-japanese-decision", "Decision", "# T\n\n## 決定\n\nDo it.\n")
    extract("decision-alias-rationale-why", "Decision", "# T\n\n## Why\n\nBecause.\n")
    extract("decision-alias-rationale-japanese-reason", "Decision", "# T\n\n## 理由\n\nBecause.\n")
    extract("decision-alias-rationale-background", "Decision", "# T\n\n## 背景\n\nBackground.\n")
    extract("decision-alias-rationale-context", "Decision", "# T\n\n## Context\n\nContext.\n")
    extract("decision-alias-alternatives-considered", "Decision", "# T\n\n## Alternatives Considered\n\nB.\n")
    extract("decision-alias-alternatives-japanese", "Decision", "# T\n\n## 代替案\n\nB.\n")
    extract("decision-alias-consequences-japanese", "Decision", "# T\n\n## 影響\n\nCost.\n")
    extract("decision-alias-case-insensitive", "Decision", "# T\n\n## DECISION\n\nUp.\n\n## rAtIoNaLe\n\nMixed.\n")
    extract("decision-first-nonempty-alias-wins", "Decision", "# T\n\n## Why\n\n## Rationale\n\nSecond.\n\n## Context\n\nThird.\n")
    extract("decision-empty-section-not-recorded", "Decision", "# T\n\n## Decision\n\n## Rationale\n\nR.\n")
    extract("decision-nested-heading-content-includes-subsections", "Decision", "# T\n\n## Decision\n\nTop.\n\n### Detail\n\nMore.\n")
    extract("decision-status-heading-fallback", "Decision", "# T\n\n## Decision\n\nD.\n\n## Status\n\nrejected\n")
    extract("decision-status-heading-multiline-content", "Decision", "# T\n\n## Status\n\nadopted\nwith notes\n")
    extract("decision-status-heading-case-insensitive", "Decision", "# T\n\n## STATUS\n\ncandidate\n")
    extract("decision-status-heading-empty-skipped", "Decision", "# T\n\n## Status\n\n## Decision\n\nD.\n")
    extract("decision-status-heading-second-used-when-first-empty", "Decision", "# T\n\n## Status\n\n## Other\n\nx\n\n### Status\n\ndeferred\n")
    extract("decision-status-heading-ignored-with-frontmatter-status", "Decision", "---\nstatus: rejected\n---\n# T\n\n## Status\n\nadopted\n")
    extract("decision-status-heading-ignored-with-decision-status", "Decision", "---\ndecision_status: deferred\n---\n# T\n\n## Status\n\nadopted\n")
    extract("decision-status-heading-used-when-frontmatter-status-quoted-empty", "Decision", "---\nstatus: ''\n---\n# T\n\n## Status\n\nrejected\n")
    extract("decision-status-heading-invalid-value", "Decision", "# T\n\n## Status\n\nnonsense words\n")
    for status, expected in (
        ("proposed", "candidate"),
        ("ready", "candidate"),
        ("approved", "adopted"),
        ("accepted", "adopted"),
        ("rejected", "rejected"),
        ("deferred", "deferred"),
        ("superseded", "superseded"),
        ("draft", "candidate"),
    ):
        extract(f"decision-legacy-status-{status}", "Decision", f"---\nstatus: {status}\n---\n# T\n\n## Decision\n\nD.\n")
    extract("decision-source-refs-scalar", "Decision", "---\nsource_refs: a.md\n---\n# T\n")
    extract("decision-source-refs-list-text", "Decision", "---\nsource_refs: [a.md, b.md]\n---\n# T\n")
    extract("decision-source-refs-blank-skipped", "Decision", "---\nsource_refs: ''\nsupersedes: ''\n---\n# T\n")
    extract("decision-supersedes-scalar", "Decision", "---\nsupersedes: old-1\n---\n# T\n")
    extract("decision-kind-none-dropped", "Decision", "---\ndecision_kind: none\n---\n# T\n")
    extract("decision-kind-hyphenated-token", "Decision", "---\ndecision_kind: non-goal\n---\n# T\n")
    extract("decision-recorded-by-human-defaults", "Decision", "---\nrecorded_by: human\n---\n# T\n")
    extract("decision-recorded-by-ai-defaults-unreviewed-auto", "Decision", "---\nrecorded_by: ai\n---\n# T\n")
    extract("decision-recorded-by-system-candidate", "Decision", "---\nrecorded_by: system\ndecision_status: candidate\n---\n# T\n")
    extract("decision-adoption-mode-human", "Decision", "---\nadoption_mode: human\n---\n# T\n")
    extract("decision-impact-values", "Decision", "---\nimpact: Paid\n---\n# T\n")
    extract("decision-frontmatter-sections", "Decision", "---\ndecision: From front\nrationale: Front why\nalternatives: Front alt\nconsequences: Front cost\n---\n# T\n\n## Decision\n\nFrom heading.\n\n## Rationale\n\nHeading why.\n")
    extract("decision-frontmatter-partial-then-headings", "Decision", "---\ndecision: From front\n---\n# T\n\n## Decision\n\nFrom heading.\n\n## Rationale\n\nHeading why.\n")
    extract("decision-frontmatter-empty-quoted-falls-to-heading", "Decision", "---\ndecision: ''\n---\n# T\n\n## Decision\n\nFrom heading.\n")
    extract("decision-frontmatter-value-not-truncated", "Decision", "---\ndecision: " + "y" * 9000 + "\n---\n# T\n")
    extract("decision-heading-cut-at-8192", "Decision", "# T\n\n## Decision\n\n" + "z" * 9000 + "\n")
    extract("decision-heading-cut-at-8192-multibyte", "Decision", "# T\n\n## Decision\n\n" + "あ" * 9000 + "\n")
    extract("decision-heading-exactly-8192", "Decision", "# T\n\n## Rationale\n\n" + "r" * 8192 + "\n")
    extract("decision-crlf", "Decision", "---\r\ndecision_status: adopted\r\n---\r\n# T\r\n\r\n## Decision\r\n\r\nUse it.\r\n")
    extract("decision-japanese-everything", "Decision", "---\ndecision_status: adopted\n---\n# 決定記録\n\n## 決定\n\nこれを使う。\n\n## 理由\n\n簡単。\n\n## 代替案\n\n別案。\n\n## 影響\n\n小さい。\n")
    errors = {
        "invalid-status": "decision_status: maybe",
        "invalid-status-hyphen": "decision_status: not-a-status",
        "invalid-kind": "decision_kind: galactic",
        "invalid-recorded-by": "recorded_by: robot",
        "invalid-review-status": "review_status: pending",
        "invalid-adoption-mode": "adoption_mode: maybe",
        "candidate-needs-candidate-mode": "decision_status: candidate\nadoption_mode: auto",
        "adopted-forbids-candidate-mode": "decision_status: adopted\nadoption_mode: candidate",
        "invalid-impact": "impact: huge",
    }
    for name, line in errors.items():
        extract(f"decision-error-{name}", "Decision", f"---\n{line}\n---\n# T\n\n## Decision\n\nD.\n")
    extract("decision-error-from-status-heading", "Decision", "# T\n\n## Status\n\nadopted\n\n## Decision\n\nD.\n\n")
    extract("decision-error-keeps-first-failure", "Decision", "---\ndecision_status: maybe\nimpact: huge\n---\n# T\n")
    # AgentRun
    extract("agent-run-frontmatter-full", "AgentRun", "---\nsource_issue: ISSUE-1\nrun_id: run-9\nartifact: pr-12\nstatus: done\n---\n# Run\n")
    extract("agent-run-issue-key-alias", "AgentRun", "---\nissue_key: ISSUE-2\n---\n# Run\n")
    extract("agent-run-source-issue-wins-over-issue-key", "AgentRun", "---\nissue_key: LATER\nsource_issue: FIRST\n---\n# Run\n")
    extract("agent-run-attempt-alias", "AgentRun", "---\nattempt: 3\n---\n# Run\n")
    extract("agent-run-run-id-wins-over-attempt", "AgentRun", "---\nattempt: 3\nrun_id: r-1\n---\n# Run\n")
    extract("agent-run-evidence-alias", "AgentRun", "---\nevidence: log.txt\n---\n# Run\n")
    extract("agent-run-artifact-wins-over-evidence", "AgentRun", "---\nevidence: log.txt\nartifact: pr-1\n---\n# Run\n")
    extract("agent-run-status-is-outcome", "AgentRun", "---\nstatus: blocked\n---\n# Run\n")
    extract("agent-run-empty-quoted-frontmatter-ignored", "AgentRun", "---\nrun_id: ''\n---\n# Run\n\n## Run\n\nrun-heading\n")
    extract("agent-run-heading-aliases", "AgentRun", "# Run\n\n## Issue\n\nISSUE-3\n\n## Run Id\n\nrun-3\n\n## Handoff\n\nhandoff-x\n\n## Result\n\nok\n")
    extract("agent-run-heading-source-issue", "AgentRun", "# Run\n\n## Source Issue\n\nISSUE-4\n")
    extract("agent-run-heading-run", "AgentRun", "# Run\n\n## Run\n\nrun-5\n")
    extract("agent-run-heading-attempt", "AgentRun", "# Run\n\n## Attempt\n\n2\n")
    extract("agent-run-heading-evidence-artifacts-artifact", "AgentRun", "# Run\n\n## Evidence\n\nE.\n\n## Artifacts\n\nA.\n\n## Artifact\n\nS.\n")
    extract("agent-run-heading-artifacts", "AgentRun", "# Run\n\n## Artifacts\n\nA.\n")
    extract("agent-run-heading-outcome", "AgentRun", "# Run\n\n## Outcome\n\nshipped\n")
    extract("agent-run-heading-status", "AgentRun", "# Run\n\n## Status\n\nin progress\n")
    extract("agent-run-frontmatter-wins-over-heading", "AgentRun", "---\nrun_id: front\n---\n# Run\n\n## Run\n\nheading\n")
    extract("agent-run-headings-fill-the-rest", "AgentRun", "---\nrun_id: front\n---\n# Run\n\n## Issue\n\nISSUE-5\n")
    extract("agent-run-heading-cut-at-8192", "AgentRun", "# Run\n\n## Outcome\n\n" + "o" * 9000 + "\n")
    extract("agent-run-frontmatter-not-truncated", "AgentRun", "---\nstatus: " + "s" * 9000 + "\n---\n")
    extract("agent-run-nothing-recorded", "AgentRun", "# Run\n\nSome text only.\n")
    extract("agent-run-invalid-decision-metadata-ignored", "AgentRun", "---\ndecision_status: maybe\n---\n# Run\n")
    extract("other-kind-takes-agent-run-branch", "Other", "---\nrun_id: r\n---\n# X\n\n## Decision\n\nD.\n")
    extract("other-kind-empty", "", "")


def scope_cases():
    statuses = ("candidate", "adopted", "rejected", "deferred", "superseded")
    for scope in ("current", "historical", "review"):
        for status in statuses:
            add(
                f"scope-{scope}-{status}",
                {"op": "decision_scope_allows", "fields": {"record_status": status}, "scope": scope},
            )
        add(f"scope-{scope}-missing-status-defaults-adopted", {"op": "decision_scope_allows", "fields": {}, "scope": scope})
        add(f"scope-{scope}-unknown-status", {"op": "decision_scope_allows", "fields": {"record_status": "weird"}, "scope": scope})
        add(f"scope-{scope}-uses-record-status-only", {"op": "decision_scope_allows", "fields": {"decision_status": "candidate"}, "scope": scope})
    add("scope-unknown-scope-allows-all-statuses", {"op": "decision_scope_allows", "fields": {"record_status": "candidate"}, "scope": "everything"})
    add("scope-unknown-scope-rejects-unknown-status", {"op": "decision_scope_allows", "fields": {"record_status": "weird"}, "scope": "everything"})
    add("scope-empty-status-string", {"op": "decision_scope_allows", "fields": {"record_status": ""}, "scope": "current"})


# --- compile_packet -----------------------------------------------------------------


def decision(title, body="Use it.", rationale=None, alternatives=None, **front):
    return decision_note(title, body, rationale, alternatives, front=front or None)


def compile_cases():
    p = lambda rel: f"{DEMO}/{rel}"
    complete = decision_note("Complete", "Use A.", "Because.", "B.", status="adopted")

    add("packet-complete-single-source", compile_input({p("a.md"): complete}, [p("a.md")]))
    add("packet-partial-decision-only", compile_input({p("a.md"): decision_note("A", "Use A.")}, [p("a.md")]))
    add("packet-no-seeds-no-evidence", compile_input({p("a.md"): complete}, []))
    add("packet-seed-without-note-is-skipped", compile_input({p("a.md"): complete}, [p("ghost.md"), p("a.md")]))
    add("packet-only-missing-notes", compile_input({}, [p("ghost.md")]))
    add("packet-conflicting-values-across-notes", compile_input(
        {p("a.md"): decision_note("A", "Use A.", "Why A.", "None.", status="adopted"), p("b.md"): decision_note("B", "Use B.", "Why A.", "None.", status="adopted")},
        [p("a.md"), p("b.md")],
    ))
    add("packet-same-values-differing-case-and-whitespace-are-supported", compile_input(
        {p("a.md"): decision_note("A", "Use   the\nlocal adapter.", "Why.", "Alt.", status="adopted"), p("b.md"): decision_note("B", "use THE local   adapter.", "WHY.", "alt.", status="adopted")},
        [p("a.md"), p("b.md")],
    ))
    add("packet-record-status-conflict-adopted-vs-candidate-historical", compile_input(
        {p("a.md"): decision_note("A", "X.", status="adopted"), p("b.md"): decision_note("B", "X.", status="candidate", front={"adoption_mode": "candidate"})},
        [p("a.md"), p("b.md")], decision_scope="historical",
    ))
    add("packet-claim-text-cut-at-500-characters", compile_input(
        {p("a.md"): decision_note("A", "d" * 700, status="adopted")}, [p("a.md")],
    ))
    add("packet-excerpt-prefers-decision-then-rationale-then-alternatives", compile_input(
        {p("a.md"): decision_note("A", None, "Only rationale.", "Alt.", status="adopted"), p("b.md"): decision_note("B", None, None, "Only alternatives.", status="adopted")},
        [p("a.md"), p("b.md")],
    ))
    add("packet-excerpt-falls-back-to-title", compile_input({p("a.md"): "---\ndecision_status: adopted\n---\n# Just a title\n\nBody.\n"}, [p("a.md")]))
    add("packet-excerpt-falls-back-to-title-after-frontmatter-hash-line", compile_input({p("a.md"): "---\ndecision_status: adopted\n---\nintro\n# Later title\n"}, [p("a.md")]))
    add("packet-excerpt-falls-back-to-file-stem", compile_input({p("my.note.md"): "no heading here\n"}, [p("my.note.md")]))
    add("packet-title-needs-single-hash-and-space", compile_input({p("stem-name.md"): "## Two hashes\n#nospace\n"}, [p("stem-name.md")]))
    add("packet-evidence-hashes-bom-and-crlf", compile_input(
        {p("a.md"): "\ufeff# A\r\n\r\n## Decision\r\n\r\nUse A.\r\n", p("b.md"): "# B\r\n\r\n## Decision\r\n\r\nUse A.\r\n"},
        [p("a.md"), p("b.md")],
    ))
    add("packet-japanese-content", compile_input({p("a.md"): "# 決定\n\n## 決定\n\n日本語で書く。\n\n## 理由\n\n簡単。\n\n## 代替案\n\n英語。\n"}, [p("a.md")]))
    add("packet-duplicate-seeds-duplicate-evidence", compile_input({p("a.md"): complete}, [p("a.md"), p("a.md")]))
    add("packet-seed-path-aliases-not-resolved", compile_input({p("a.md"): complete}, ["4-Project/Demo/a.md"]))
    add("packet-seed-path-with-dot-segments-reads-note", compile_input({p("a.md"): complete}, [f"{DEMO}/./a.md"]))
    add("packet-max-sources-truncates", compile_input({p(f"n{i}.md"): decision_note(f"N{i}", f"D{i}.", status="adopted") for i in range(5)}, [p(f"n{i}.md") for i in range(5)], max_sources=2))
    add("packet-oversize-note-skipped", compile_input({p("big.md"): "# Big\n\n## Decision\n\n" + "b" * 1048577, p("a.md"): complete}, [p("big.md"), p("a.md")]))
    add("packet-invalid-decision-record-skipped", compile_input(
        {p("bad.md"): "---\ndecision_status: maybe\n---\n# Bad\n\n## Decision\n\nX.\n", p("a.md"): complete},
        [p("bad.md"), p("a.md")],
    ))
    add("packet-sensitivity-from-namespace-default", compile_input({p("a.md"): complete}, [p("a.md")], contract=contract_text(namespaces=((NS, (DEMO,), "private"),))))
    add("packet-source-hash-over-supplied-text", compile_input({p("a.md"): complete + "\n"}, [p("a.md")]))
    add("packet-evidence-metadata-for-decision", compile_input({p("a.md"): DECISION_FULL}, [p("a.md")]))
    add("packet-evidence-record-status-defaults-adopted", compile_input({p("a.md"): "# A\n\n## Decision\n\nD.\n"}, [p("a.md")]))
    # kinds, scopes and modes
    add("packet-agent-run-complete", compile_input(
        {f"{DEMO}/Progress/run.md": "---\nsource_issue: ISSUE-1\nrun_id: run-1\nartifact: pr-1\nstatus: done\n---\n# Run\n"},
        [f"{DEMO}/Progress/run.md"], kind="AgentRun",
    ))
    add("packet-agent-run-partial", compile_input({p("run.md"): "---\nsource_issue: ISSUE-1\n---\n# Run\n"}, [p("run.md")], kind="AgentRun"))
    add("packet-agent-run-decision-scope-is-ignored", compile_input({p("run.md"): "# Run\n\n## Outcome\n\nok\n"}, [p("run.md")], kind="AgentRun", decision_scope="review"))
    add("packet-agent-run-candidate-note-not-filtered", compile_input({p("run.md"): "---\ndecision_status: candidate\nrecorded_by: ai\n---\n# Run\n\n## Outcome\n\nok\n"}, [p("run.md")], kind="AgentRun"))
    add("packet-scope-current-drops-candidate-and-rejected", compile_input(
        {p("a.md"): decision_note("A", "A.", status="adopted"), p("c.md"): decision_note("C", "C.", status="candidate", front={"adoption_mode": "candidate"}), p("r.md"): decision_note("R", "R.", status="rejected")},
        [p("a.md"), p("c.md"), p("r.md")],
    ))
    notes_all = {
        p("a.md"): decision_note("A", "A.", status="adopted"),
        p("c.md"): decision_note("C", "C.", status="candidate", front={"adoption_mode": "candidate"}),
        p("r.md"): decision_note("R", "R.", status="rejected"),
        p("d.md"): decision_note("D", "D.", status="deferred"),
        p("s.md"): decision_note("S", "S.", status="superseded"),
    }
    seeds_all = [p(name) for name in ("a.md", "c.md", "r.md", "d.md", "s.md")]
    add("packet-scope-historical-keeps-all-five", compile_input(notes_all, seeds_all, decision_scope="historical", max_sources=12))
    add("packet-scope-review-keeps-candidate-and-deferred", compile_input(notes_all, seeds_all, decision_scope="review", max_sources=12))
    add("packet-scope-review-nothing-matches", compile_input({p("a.md"): decision_note("A", "A.", status="adopted")}, [p("a.md")], decision_scope="review"))
    add("packet-non-serving-codes-merge-with-filter-codes", compile_input(
        {p("a.md"): decision_note("A", "A.", status="adopted"), p("c.md"): decision_note("C", "C.", status="candidate", front={"adoption_mode": "candidate"}), p("secret.md"): "# S\n", f"{DEMO}/data/okf-x.md": "# D\n", "elsewhere/x.md": "# E\n"},
        [p("a.md"), p("c.md"), p("secret.md"), f"{DEMO}/data/okf-x.md", "elsewhere/x.md"],
    ))
    add("packet-filter-reasons-sorted-and-deduped", compile_input({}, ["x/a.md", "x/b.md", p("secret-1.md"), p("secret-2.md"), "y/data/okf_z.md"]))
    # priority tiers
    tier_notes = {
        p("zz-other.md"): decision_note("Other", "O.", status="adopted"),
        p("Issues/i.md"): decision_note("Issue", "I.", status="adopted"),
        p("Research/r.md"): decision_note("Research", "R.", status="adopted"),
        p("Design/d.md"): decision_note("Design", "D.", status="adopted"),
        p("Docs/ADR/a.md"): decision_note("ADR", "A.", status="adopted"),
        p("Decision/x.md"): decision_note("Decision dir", "X.", status="adopted"),
        p("Decisions/y.md"): decision_note("Decisions dir", "Y.", status="adopted"),
        p("CONTEXT.md"): decision_note("Context", "C.", status="adopted"),
        p("sub/Context.md"): decision_note("Sub context", "SC.", status="adopted"),
        p("plain.md"): decision_note("Plain", "P.", status="adopted"),
    }
    tier_seeds = [p("zz-other.md"), p("Issues/i.md"), p("Research/r.md"), p("Design/d.md"), p("Docs/ADR/a.md"), p("Decision/x.md"), p("Decisions/y.md"), p("CONTEXT.md"), p("sub/Context.md"), p("plain.md")]
    add("packet-decision-source-priority-tiers", compile_input(tier_notes, tier_seeds, max_sources=12))
    add("packet-decision-source-priority-limits-budget", compile_input(tier_notes, tier_seeds, max_sources=3))
    add("packet-decision-priority-is-stable-within-tier", compile_input(tier_notes, list(reversed(tier_seeds)), max_sources=12))
    add("packet-decision-priority-case-insensitive-lowered-path", compile_input({p("DESIGN/up.md"): decision_note("Up", "U.", status="adopted"), p("a.md"): decision_note("A", "A.", status="adopted")}, [p("a.md"), p("DESIGN/up.md")]))
    run_notes = {
        p("rest.md"): "---\nrun_id: r0\n---\n# R\n",
        p("Progress/p.md"): "---\nrun_id: r1\n---\n# P\n",
        p("Issues/i.md"): "---\nrun_id: r2\n---\n# I\n",
        p("CONTEXT.md"): "---\nrun_id: r3\n---\n# C\n",
        p("Design/d.md"): "---\nrun_id: r4\n---\n# D\n",
        p("Research/r.md"): "---\nrun_id: r5\n---\n# Re\n",
    }
    run_seeds = [p("rest.md"), p("Research/r.md"), p("Design/d.md"), p("CONTEXT.md"), p("Issues/i.md"), p("Progress/p.md")]
    add("packet-agent-run-source-priority-tiers", compile_input(run_notes, run_seeds, kind="AgentRun", max_sources=12))
    # deadline
    add("packet-hard-timeout-after-one-source", compile_input(
        {p(f"n{i}.md"): decision_note(f"N{i}", f"D{i}.", status="adopted") for i in range(4)}, [p(f"n{i}.md") for i in range(4)], deadline=1,
    ))
    add("packet-hard-timeout-before-first-source", compile_input({p("a.md"): complete}, [p("a.md")], deadline=0))
    add("packet-hard-timeout-counts-skipped-sources", compile_input(
        {p("a.md"): complete, p("b.md"): decision_note("B", "B.", status="adopted")}, [p("ghost.md"), p("a.md"), p("b.md")], deadline=1,
    ))
    add("packet-hard-timeout-not-reached-when-budget-fills-first", compile_input(
        {p("a.md"): complete, p("b.md"): decision_note("B", "B.", status="adopted")}, [p("a.md"), p("b.md")], max_sources=1, deadline=1,
    ))
    add("packet-hard-timeout-keeps-existing-fallback", compile_input(
        {p("a.md"): complete, p("b.md"): decision_note("B", "B.", status="adopted")}, [p("a.md"), p("b.md")],
        discovery={"seeds": [], "error": "qmd_timeout"}, deadline=1,
    ))
    add("packet-deadline-larger-than-sources", compile_input({p("a.md"): complete}, [p("a.md")], deadline=9))
    # modes and discovery
    graph = vault_graph()
    add("packet-graph-two-hop-expansion-order", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], graph))
    add("packet-graph-expansion-from-middle-seed", compile_input(VAULT_NOTES, [f"{DEMO}/b.md"], graph))
    add("packet-graph-relations-listed", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], graph, max_sources=1))
    add("packet-qmd-only-ignores-graph", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], graph, mode="qmd_only"))
    add("packet-hybrid-without-graph-has-no-expand-stage", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], None))
    add("packet-graph-only-uses-override-seeds", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], graph, mode="graph_only"))
    add("packet-graph-only-without-seeds-falls-back", compile_input(VAULT_NOTES, [], graph, mode="graph_only"))
    add("packet-graph-only-without-seeds-or-graph", compile_input(VAULT_NOTES, None, None, mode="graph_only", discovery=None))
    add("packet-graph-only-ignores-discovery-outcome", compile_input(VAULT_NOTES, None, graph, mode="graph_only", discovery={"seeds": [f"{DEMO}/a.md"], "error": "qmd_timeout"}))
    add("packet-graph-only-with-unknown-seed-expands-nothing", compile_input(VAULT_NOTES, [f"{DEMO}/ghost.md"], graph, mode="graph_only"))
    add("packet-discovery-success-adds-stage", compile_input(VAULT_NOTES, None, graph, discovery={"seeds": [f"{DEMO}/a.md"], "error": None, "reason_codes": []}))
    add("packet-discovery-relaxation-reason", compile_input(VAULT_NOTES, None, None, discovery={"seeds": [f"{DEMO}/a.md"], "error": None, "reason_codes": ["deterministic_lexical_relaxation"]}))
    add("packet-discovery-unavailable-uses-manifest-scan", compile_input(
        {p("alpha.md"): decision_note("Alpha", "Use alpha.", status="adopted"), p("other.md"): decision_note("Other", "Else.", status="adopted")},
        None, None, discovery={"seeds": [], "error": "qmd_unavailable:not_on_path"}, query="alpha",
    ))
    add("packet-discovery-timeout-manifest-scan-with-graph", compile_input(VAULT_NOTES, None, graph, discovery={"seeds": [], "error": "qmd_timeout"}, query="local JSON"))
    add("packet-discovery-protocol-error-code-before-colon", compile_input(VAULT_NOTES, None, None, discovery={"seeds": [], "error": "qmd_protocol_error:malformed_json"}, query="adapter"))
    add("packet-discovery-error-with-nothing-found", compile_input(VAULT_NOTES, None, None, discovery={"seeds": [], "error": "qmd_unavailable:x"}, query="zzzzz"))
    add("packet-discovery-error-seeds-are-replaced", compile_input(VAULT_NOTES, None, None, discovery={"seeds": [f"{DEMO}/c.md"], "error": "qmd_timeout"}, query="cache"))
    add("packet-graph-only-without-graph-expands-nothing", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], None, mode="graph_only"))
    # graph failures
    add("packet-graph-v1-schema-falls-back", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], vault_graph(schema="okf-derived-graph.v1")))
    changed = dict(VAULT_NOTES)
    changed[f"{DEMO}/b.md"] = B_TEXT + "\nedited\n"
    add("packet-graph-stale-source-hash", compile_input(changed, [f"{DEMO}/a.md"], graph))
    tampered = json.loads(json.dumps(graph))
    tampered["nodes"][0]["title"] = "tampered"
    add("packet-graph-hash-mismatch", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], tampered))
    counts = json.loads(json.dumps(graph))
    counts["node_count"] = 9
    add("packet-graph-count-mismatch", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], counts))
    warned = json.loads(json.dumps(graph))
    warned["warnings"] = ["w"]
    warned["warning_count"] = 1
    add("packet-graph-source-warnings-are-stale", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], warned))
    add("packet-graph-source-note-missing", compile_input({k: v for k, v in VAULT_NOTES.items() if not k.endswith("c.md")}, [f"{DEMO}/a.md"], graph))
    add("packet-graph-not-an-object", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], ["not", "a", "graph"]))
    add("packet-graph-is-a-string", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], "graph"))
    candidate_edge = graph_for(VAULT_NOTES, [("a", f"{DEMO}/a.md", {}), ("b", f"{DEMO}/b.md", {})], [("e0", "a", "b", "references", {"origin": "inferred"})])
    add("packet-graph-candidate-edge-is-unsafe", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], candidate_edge))
    unreviewed = graph_for(VAULT_NOTES, [("a", f"{DEMO}/a.md", {}), ("b", f"{DEMO}/b.md", {})], [("e0", "a", "b", "references", {"review_status": "pending"})])
    add("packet-graph-unreviewed-edge-is-unsafe", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], unreviewed))
    no_namespace = graph_for(VAULT_NOTES, [("a", f"{DEMO}/a.md", {"namespace": ""})], [])
    add("packet-graph-v2-node-without-namespace", compile_input(VAULT_NOTES, [f"{DEMO}/a.md"], no_namespace))
    add("packet-graph-failure-keeps-discovery-fallback-in-trace", compile_input(VAULT_NOTES, None, vault_graph(schema="okf-derived-graph.v1"), discovery={"seeds": [], "error": "qmd_timeout"}, query="adapter"))
    nonserving_graph = graph_for(
        {p("a.md"): decision_note("A", "A.", status="adopted"), p("b.md"): decision_note("B", "B.", status="adopted")},
        [("a", p("a.md"), {"record_status": "adopted"}), ("b", p("b.md"), {"record_status": "candidate"})],
        [],
    )
    add("packet-graph-candidate-node-is-not-expanded", compile_input({p("a.md"): decision_note("A", "A.", status="adopted"), p("b.md"): decision_note("B", "B.", status="adopted")}, [p("a.md")], nonserving_graph))
    # graph limited
    hub_notes = {p("hub.md"): decision_note("Hub", "H.", status="adopted")}
    hub_nodes = [("hub", p("hub.md"), {})]
    hub_edges = []
    for i in range(22):
        hub_notes[p(f"s{i:02d}.md")] = decision_note(f"S{i}", f"D{i}.", status="adopted")
        hub_nodes.append((f"s{i:02d}", p(f"s{i:02d}.md"), {}))
        hub_edges.append((f"e{i:02d}", "hub", f"s{i:02d}", "references", {}))
    hub = graph_for(hub_notes, hub_nodes, hub_edges)
    add("packet-graph-fanout-exceeded-reports-expansion-limited", compile_input(hub_notes, [p("hub.md")], hub, max_sources=12))
    # claims
    add("packet-all-claims-unresolved", compile_input({p("a.md"): "# Nothing recorded\n"}, [p("a.md")]))
    add("packet-complete-has-four-supported-claims", compile_input({p("a.md"): complete, p("b.md"): complete.replace("# Complete", "# Complete B")}, [p("a.md"), p("b.md")]))
    add("packet-evidence-refs-deduped-for-repeated-path", compile_input({p("a.md"): complete}, [p("a.md"), p("a.md"), p("a.md")]))
    add("packet-claim-values-use-first-evidence", compile_input({p("a.md"): decision_note("A", "First value.", "R.", "A.", status="adopted"), p("b.md"): decision_note("B", "Second value.", "R.", "A.", status="adopted")}, [p("b.md"), p("a.md")]))
    # errors
    add("packet-error-invalid-kind", compile_input({}, [], kind="Other"))
    add("packet-error-invalid-limit", compile_input({}, [], max_sources=13))
    add("packet-error-invalid-mode", compile_input({}, [], mode="x"))
    add("packet-error-invalid-scope", compile_input({}, [], decision_scope="x"))
    add("packet-error-invalid-sensitivity", compile_input({}, [], sensitivity_ceiling="restricted"))
    add("packet-error-invalid-contract", compile_input({}, [], contract="no yaml here"))
    # durations and timestamps
    add("packet-duration-and-timestamp-inputs", compile_input({p("a.md"): complete}, [p("a.md")], duration_ms=123456))
    add("packet-duration-zero", compile_input({p("a.md"): complete}, [p("a.md")], duration_ms=0))
    truncation_cases(compile_input, hub_notes, hub)


def truncation_cases(compile_input_fn, hub_notes, hub):
    import importlib

    compiler = importlib.import_module("okf_evidence_compiler")

    def notes_for(count, unit, length, status=True):
        out = {}
        for index in range(count):
            head = f"---\ndecision_status: adopted\n---\n# T{index}\n\n## Decision\n\n" if status else f"# T{index}\n\n## Decision\n\n"
            out[f"{DEMO}/t{index:02d}.md"] = head + unit * length + "\n"
        return out

    def case_for(count, unit, length, **extra):
        notes = notes_for(count, unit, length)
        return compile_input_fn(notes, list(notes), max_sources=count, **extra)

    add("packet-truncation-twelve-excerpts-halved-once", case_for(12, "a", 8192))
    add("packet-truncation-twelve-multibyte-excerpts-halved-three-times", case_for(12, "あ", 8192))
    add("packet-truncation-keeps-existing-fallback-reason", case_for(12, "a", 8192, discovery={"seeds": [f"{DEMO}/t{i:02d}.md" for i in range(12)], "error": "qmd_timeout"}, query="decision"))
    add("packet-truncation-not-needed-for-small-packet", case_for(3, "a", 8192))

    def raw_size(length, count=12, unit="a"):
        notes = notes_for(count, unit, length)
        value = compile_input_fn(notes, list(notes), max_sources=count)
        import tempfile
        from pathlib import Path as P
        import generate_expected as gen

        with tempfile.TemporaryDirectory() as directory:
            original = compiler.MAX_PACKET_BYTES
            compiler.MAX_PACKET_BYTES = 10**9
            try:
                packet = gen.run_compile(compiler, gen.expand(value), directory)
            finally:
                compiler.MAX_PACKET_BYTES = original
        return len(json.dumps(packet, ensure_ascii=False).encode("utf-8"))

    low, high = 1, 8192
    while low < high:
        middle = (low + high) // 2
        if raw_size(middle) > 65536:
            high = middle
        else:
            low = middle + 1
    over = low
    add("packet-truncation-boundary-just-under-limit", case_for(12, "a", over - 1))
    add("packet-truncation-boundary-just-over-limit", case_for(12, "a", over))

    # A relation whose passthrough text alone exceeds 64 KiB: every excerpt ends
    # up empty and the loop stops.
    notes = {f"{DEMO}/a.md": decision_note("A", "A." * 100, status="adopted"), f"{DEMO}/b.md": decision_note("B", "B." * 100, status="adopted")}
    huge = graph_for(
        notes,
        [("a", f"{DEMO}/a.md", {}), ("b", f"{DEMO}/b.md", {})],
        [("e0", "a", "b", "references", {"source_path": repeat("p", 70000)})],
    )
    add("packet-truncation-single-large-relation-empties-every-excerpt", compile_input_fn(notes, [f"{DEMO}/a.md"], huge))
    escaped = {}
    for index in range(12):
        escaped[f"{DEMO}/q{index:02d}.md"] = decision_note(f"Q{index}", ('He said "x"\\y\t' * 600), status="adopted")
    add("packet-truncation-counts-json-escapes", compile_input_fn(escaped, list(escaped), max_sources=12))


# --- driver -------------------------------------------------------------------------


def build_all():
    vault_cases()
    contract_cases()
    validate_cases()
    qmd_cases()
    path_cases()
    serves_cases()
    expand_cases()
    manifest_cases()
    split_cases()
    extract_cases()
    scope_cases()
    compile_cases()


def main():
    global artifact
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scripts", nargs="?", type=Path, default=DEFAULT_SCRIPTS)
    args = parser.parse_args()
    sys.path.insert(0, str(args.scripts.resolve()))
    sys.path.insert(0, str(TESTDATA))
    artifact = importlib.import_module("okf_artifact_contract")
    build_all()
    for stale in TESTDATA.glob("*.input.json"):
        stale.unlink()
    for name, value in sorted(CASES.items()):
        (TESTDATA / f"{name}.input.json").write_text(
            json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
            newline="\n",
        )
    print(f"wrote {len(CASES)} inputs")


if __name__ == "__main__":
    main()
