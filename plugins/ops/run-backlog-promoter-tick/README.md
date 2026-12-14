# Backlog promoter tick summary

This crate ports the compact step counts and outcome labels of `run_tick` in
the vault's `run-backlog-promoter-tick.py`, the controller that runs one
backlog-promoter tick. Python stays the authority; nothing here runs a step,
invokes the selector, tops up supply, promotes an issue or writes state.

The caller supplies what the controller would otherwise collect: one entry per
stage with the step's exit code and captured text, plus whether review drain
mode was active.

```json
{
  "drain_active": false,
  "steps": {
    "metadata_compact": {"exit": 0, "stdout": "{\"scanned\": 12, \"compacted\": [\"a\"], \"errors\": []}", "stderr": ""},
    "contract_normalize": {"exit": 0, "stdout": "{\"scanned\": 12, \"normalized\": 3, \"errors\": null}", "stderr": ""},
    "review_reconcile": {"exit": 0, "stdout": "{\"scanned\": 4, \"actions\": [], \"errors\": []}", "stderr": ""},
    "review_coverage": {"exit": 0, "stdout": "{\"gaps\": 2, \"streak\": 0, \"errors\": null}", "stderr": ""},
    "sdk_codemod": {"exit": 0, "stdout": "{\"candidates\": 3, \"done\": [], \"errors\": []}", "stderr": ""},
    "supply_topup": {"exit": 0, "stdout": "{\"decision\": \"top_up\", \"ready_ai\": 5, \"created\": [], \"errors\": null}", "stderr": ""},
    "selector": {"exit": 0, "stdout": "{\"decision\": \"hold\", \"promotion_candidates\": []}", "stderr": ""}
  }
}
```

```json
{
  "ok": true,
  "health": "no_candidate",
  "promoted": 0,
  "steps": {
    "metadata_compact": {"exit": 0, "scanned": 12, "compacted": 1, "errors": 0},
    "selector": {
      "decision": "hold",
      "reason": null,
      "special_only": false,
      "promotion_candidate_count": 0,
      "startable_todo_total": null,
      "min_startable_todo_target": null,
      "skipped_summary": null
    },
    "supply_topup": {"exit": 0, "decision": "top_up", "ready_ai": 5, "created": 0, "errors": null}
  }
}
```

Rules that follow Python:

- Stage names are the keys of Python's own `steps` dictionary, so the response
  is a plain JSON comparison with `run_tick`'s result. `STAGES` maps each one to
  the script the controller runs for it.
- A step's payload is Python's `json_output(stdout)`: the whole text as JSON
  when it parses, otherwise the last line that is a JSON object. Line breaks,
  the trailing `\r` of `\r\n`, the Unicode separators `str.splitlines()` honours
  and `str.strip()`'s whitespace set all follow Python rather than Rust's
  `lines`/`trim`.
- A payload that is not a JSON object, or that parses to `null`, an array, a
  string or a number, reads as `{"exit": code, "output": "unparsed"}`.
- Otherwise each key is counted when it holds a list or an object, passed
  through unchanged when it holds a scalar, and reported as `null` when the
  payload omits it. Different stage scripts report different keys; the big list
  is never copied.
- `drain_active` is the caller's read of the review drain marker. In drain mode
  the supply top-up stage is neither run nor reported, and it is never required
  in the request.
- The selector document is the text before the first `RUN_ONLY_RESULT_JSON:`
  marker, so a selector that prints its document and then the marker tail is
  read correctly, while a marker with nothing before it is a failure.
- `fast_exit` wins over the candidate count, and `decision: "stop"` labels the
  tick `fast_exit` too. With no promotion candidate the label is
  `no_candidate`, or `review_drain_mode` in drain mode.
- When promotions were applied the label is `promoted` (`review_drain_mode` in
  drain mode) and `ok` is `true` only when no promotion failed.
- A selector or apply step that exits non-zero, or prints no object, returns
  the `selector_failed` / `apply_failed` document with that stage's exit code and
  the last 400 characters of `stderr`, or of `stdout` when `stderr` is empty.
  The detail is already bounded, so a caller can publish it as data.
- A stage the tick reaches must be present in the request; a missing stage is
  `invalid_request`. A stage the tick never reaches is never decoded, so
  `apply` may be absent whenever the selector stops the tick.

The `steps` object is abridged in the example above; a real result carries one
entry per stage the tick ran.

Known bounds: the request carries `exit` codes rather than waiting on steps, and
`drain_active` rather than reading the marker file, because both live outside
the deterministic core. A step result whose shape the controller could not
produce (a non-integer exit, a non-string stream, a numeric
`promotion_candidates`, a truthy non-object `promotions`/`age_boost`/`cap_state`)
is rejected as `invalid_request`; Python would raise instead of returning a
document. See `testdata/README.md` for fixture generation and coverage.
