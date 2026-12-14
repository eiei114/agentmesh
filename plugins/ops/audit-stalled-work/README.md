# Stalled work diagnostics

This crate ports the three deterministic helpers that explain an unfinished
issue in the vault's `audit-stalled-work.py`: `latest_run`,
`run_output_excerpt` and `infer_root_cause`.

The caller supplies synthetic issue and run records plus the finding reason that
the audit already computed. The port returns the selected run unchanged, the
normalized output excerpt and the diagnostic sentence. It does not collect
runs, call the Multica CLI, use git or the network, read or write files, change
a status, post a comment or reroute an issue: the controller keeps all of that.

The stdio process reads one JSON object and writes one JSON response:

```json
{"issue": {"id": "i-1", "assignee_id": "agent-a"}, "runs": [], "reason": "in_progress_without_runs"}
```

```json
{"latest_run": null, "output_excerpt": "", "root_cause": "statusはin_progressだがrun履歴がない。rerun起動またはrun記録の作成が失敗している。"}
```

Projection rules that follow Python:

- `latest_run` is `max(runs, key=...)` over `str(run["started_at"] or
  run["created_at"] or "")`, so an explicit JSON `null` or empty string falls
  through to the next key and the first run wins a tie. `null` means no runs.
- `output_excerpt` joins the normalized `result.output` and `result.stderr`
  with `" "`, after `strip()`, `\r\n` → `\n` and per-line `strip()`, so blank
  lines disappear. Python's `splitlines()` boundaries are reproduced, including
  `\v`, `\f`, `\x1c`-`\x1e`, `\x85`, U+2028 and U+2029; U+001F is not a line
  boundary. A non-object `result` yields an empty excerpt.
- Truncation is `combined[: limit - 1] + "…"`, counted in characters rather
  than bytes, so an astral character counts once. `limit` defaults to 240.
- `root_cause` keeps the controller's Japanese sentences verbatim and uses
  Python truthiness of `assignee_id` and of the stripped `error` text.

Known bounds: `str()` of a decoded value covers strings, integers, floats,
booleans and `null`. A non-empty list or object in `output`, `stderr`, `error`,
`started_at` or `created_at` is reported as `invalid_request` with
`unsupported text value` instead of reproducing Python's container `repr()`,
whose key order the port does not fix; an empty list or object is falsy and
becomes an empty string, as in Python. Values in other run fields are ignored,
and `status` is not read. `limit` must be an integer of at least 1.

`testdata/README.md` holds the fixture generation command and the covered
cases.
