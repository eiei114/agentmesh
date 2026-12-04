# Review guardrail classifier

This crate ports `review_guardrails.py`: the deterministic CodeRabbit finding
normalizer and guardrail classifier that five live vault scripts share
(`collect-review-signals.py`, `collect-review-lessons.py`,
`backfill-review-guardrail-evidence.py`,
`reclassify-review-guardrail-evidence.py`, `preview_reclassify.py`). Python
remains authoritative until a separate owner decision switches a collector to
this build.

Ported:

- `GUARDRAIL_RULES`, `IMMEDIATE_RISK_TERMS`, `PATH_HINT_RULES`, the three
  header regexes and the emoji classes, with the module's order;
- `_strip_coderabbit_header`, `normalize_finding_text`, `classify_guardrail`,
  `evidence_id` and `build_evidence_record`.

Not ported: the collectors, the record writer, the ledger and the registry
report. They stay in the vault.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `normalize_finding_text` | `values` (array) | the normalized string |
| `classify_guardrail` | `values` (array) | the classification document |
| `evidence_id` | `record` (object) | the `sha256:` id string |
| `build_evidence_record` | `finding` (object), `observed_at`, `repo`, `pr_url`, `pr_number`, `source_issue_key` | the evidence record |

`values` is the Python call's positional argument list, in the same order:
`classify_guardrail(title, summary, path, category)`. Field names match the
Python dict keys, so a shadow comparison is a plain JSON comparison.

A request that is not an object, an unknown or missing `op`, a missing field, a
`values` entry that is not a string/integer/boolean, a `finding` or `record`
that is not an object, or a non-integral number returns
`{"error": {"kind": "invalid_request", "message": ...}}` with exit code 2.

## Classification

Terms are matched as plain substrings of the normalized, lowercased text, so
the port needs no pattern engine for them. A string value is normalized by
`_strip_coderabbit_header`, which removes, in this order:

1. the leading emoji/whitespace run (`LEADING_EMOJI_RE`);
2. the single-line CodeRabbit header (`CODERABBIT_HEADER_RE`): an optional
   emoji-variant prefix, one of `Potential issue` / `Refactor suggestion` /
   `Verification inconclusive` / `Nitpick`, anything up to the first `|`, then
   an optional emoji prefix and an optional severity word;
3. repeated `HEADER_SEGMENT_RES` segments — the header type, its memoji
   category names (`Stability & Availability`, `Data Integrity & Integration`,
   …), the severity, `Quick win` / `Heavy lift` / `Analysis chain` /
   `Web query` / `Script executed` / `CodeRabbit review`, and the
   `Repository:` / `Length of output:` / `-------` metadata prefix — each
   followed by an optional `|`, with a `| `-and-whitespace strip between
   passes, until a pass changes nothing;
4. complete HTML tags (`<[^>]+>`, so `<>` is not a tag), then CodeRabbit's
   truncated tags such as `<details <summary` (no closing `>`);
5. its memoji glyphs (`🧩 🌐 🏁 ⚡ 🩺`), then `script executed:` / `web query:` /
   `analysis chain:` / `length of output:`, then a leading `repository:`
   prefix, then `---` runs of three or more;
6. whitespace runs, then `" -|"` from both ends.

Identical cleaned values collapse to one part; parts are joined with a space,
collapsed, stripped and lowercased.

The winning key is the rule with the most matching terms; a tie goes to the
lowest table index. `testdata/classify-tie-lowest-table-index-wins` pins that:
`version` (G1) and `fallback` (G5) each match once and G1 wins.

When no term matches anywhere, the path hints decide: the first string value
that names a path is normalized (`\` → `/`, stripped, lowercased) and checked
against `PATH_HINT_RULES` in order, and its key is reported with a
`path:<normalized path>` match. With no term and no hint the key is
`unclassified`.

`immediate_candidate` is `true` when any `IMMEDIATE_RISK_TERMS` entry is
present, independent of the threshold.

## Evidence

`evidence_id` is `sha256:` plus the digest of Python's
`json.dumps(identity, ensure_ascii=False, sort_keys=True,
separators=(",", ":"))` over exactly `repo`, `pr_url`, `finding_url`,
`comment_id`, `path`, `title` and `summary`, with `null` for a missing field.
The payload is built in sorted key order and each value is serialized on its
own, so the digest never depends on map ordering. A non-ASCII field
contributes literal UTF-8 bytes: `testdata/record-non-ascii-title` pins
`sha256:3dcb31fb…`, which differs from the `\u`-escaped digest.

`build_evidence_record` classifies `title`, `summary`, `path` and `category`,
copies `category` (falling back to `classification` when `category` is falsy),
sets `source` to `coderabbit-monitor` and `schema_version` to `1`, and stamps
the id last.

## Differences recorded

- Python's header regexes are reproduced with fixed tables and linear matchers
  rather than a regex dependency: every pattern is anchored, every alternative
  is a literal, and the only repetition is over whitespace, word and emoji
  classes, so there is no backtracking to mimic.
- `\s`, and Python's `str.strip()`, include `U+001C`-`U+001F`, which Rust's
  `char::is_whitespace` omits; `is_space` adds them back.
- `\d` in `Length of output:` is matched as ASCII digits only, and `\w` as
  `is_alphanumeric() || '_'`. Both are machine-generated fields.
- Case-insensitive literal matching folds ASCII only. A non-ASCII letter whose
  simple case folding differs is not expected in an issue title.
- A `values` entry that is an object, an array or a non-integral number is
  rejected rather than stringified: Python classifies it from `repr`, which
  this port does not reproduce. `null`, `false` and `""` are skipped exactly as
  Python's `if not value` skips them, and `true` becomes `"True"`.
- Python lowercases the whole normalized text with `str.lower()` and this port
  uses `str::to_lowercase()`; both are full Unicode lowercase mappings.
- Python encodes the digest payload with `errors="replace"`; a Rust `String`
  cannot carry a lone surrogate, so there is nothing to replace.
- The export shape of `evidence_id` returns the id as a JSON string and the
  binary writes it as the response document, matching the Python return value.

The library and binary are pure: no file, shell, network, Multica or Git access.
