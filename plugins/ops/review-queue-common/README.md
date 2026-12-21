# Review queue summary and scan-budget decisions (advisory)

The library and `agentmesh-ops-review-queue-common` stdio binary summarize
already classified rows without reordering them. `next_action` labels are only
reporting data; the crate does not classify, probe, schedule, or deliver work.

The binary reads one JSON request to EOF and emits one JSON result. The request
has `rows` plus optional `complete` (boolean, defaults to `true`) and `deferred`
(nonnegative integer, defaults to `0`). Each row has a `role` (`source` or
`child`), `project`, `key`, and `reason` (strings or null), and `issue_age_hours`
(number or null). Source rows also carry `status` (string or null). Optional
`deferral_budget` and `independent_reviewed` use Python truthiness. Other row
fields are retained, and any existing `next_action` is replaced in the result.

```bash
cargo run -q -p agentmesh-ops-review-queue-common < plugins/ops/review-queue-common/testdata/complete.input.json
```

## Scan-budget decisions

A request with an `op` field runs one scan-budget decision instead of a summary.
Nothing probes, approves, merges or mutates; the crate receives the ledger
document and the clock reading (`now`, an ISO timestamp) and never reads the
clock itself. Timestamps are shown in the controller's fixed `+09:00` offset.

| `op` | Request fields | Result |
| --- | --- | --- |
| `input_fingerprint` | `issue`, `view`, `runs`, `repairs` | `{"fingerprint"}`: digest of the real review inputs; it ignores approval bookkeeping and check order |
| `rejection_dedupe` | `issue`, `head`, `fingerprint`, `now` | `{"suppress", "basis"/"reason", "retry_after"}`: the six-hour quiet rule, which never approves; new evidence, legacy rejections and future/invalid/forged context are not suppressed |
| `estimate_scan_requests` | `rows`, optional `budget` (1-768) | `{"costs", "total", "budget", "within_budget"}` |
| `decayed_usage` | `entry`, `now` | `{"usage"}`: capped at 768 and halved every 6 hours; malformed history is neutral |
| `last_scan_age_hours` | `entry`, `now` | `{"hours", "never_scanned"}`; Python's `inf` is `hours: null` |
| `record_scan_usage` | `ledger`, `source`, `cost`, `now`, optional `charged` (default `true`) | the updated ledger; `charged: false` (a deferred source) returns it unchanged |
| `queue_row` | `issue`, `snap`, `now` | the classified queue row |
| `ordered_queue` | `rows`, optional `ledger`, `now` | the rows in rescan order |

`ordered_queue` compares rows by value where Python compares its
`(issue, snap, row)` triples, so identical rows are interchangeable.
