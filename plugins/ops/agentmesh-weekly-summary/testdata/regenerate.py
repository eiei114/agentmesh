"""Generate synthetic parity fixtures by executing only the weekly-summary helpers.

The generator imports nothing but `agentmesh_weekly_summary.py`; no controller,
ledger writer, exit verifier or Multica call runs. Every `.expected.json` file is
the module's own return value for the matching call: an `iso_week_id` request
becomes that function's `day`, a `summarize_events` request becomes its keyword
arguments (minus `op`), and a `render_weekly_markdown` request becomes its
`summary`. A Rust result that differs from Python therefore fails the suite
instead of quietly agreeing with a hand-written expectation.

Render cases and the summarize cases marked below also get a `.expected.md`
file: the exact text `render_weekly_markdown` returns, written with
`newline=""` so the fixture holds Python's LF text byte for byte.

Inputs are synthetic: `synthetic-feedback-events.jsonl` source names, `AM-nnn`
candidate keys and `v0.2.0-dev.n` toolchain tags. No real ledger line, snapshot
hash, issue id or agent name appears in a fixture.
"""

import argparse
import importlib.util
import json
from pathlib import Path

OUTPUT = Path(__file__).resolve().parent

TAG = "v0.2.0-dev.1"
OTHER_TAG = "v0.2.0-dev.2"
MATCH = "agentmesh_shadow_match"
MISMATCH = "agentmesh_shadow_mismatch"
CANARY_FALLBACK = "agentmesh_canary_mismatch_fallback"


def load_module(path):
    spec = importlib.util.spec_from_file_location("agentmesh_weekly_summary", path)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def event(
    kind,
    *,
    ts="2026-11-30T09:00:00+00:00",
    latency=10,
    run_source="autopilot",
    toolchain_tag=TAG,
    failure=None,
    synthetic=None,
):
    document = {
        "schema_version": "agentmesh-feedback-event.v0",
        "ts": ts,
        "feedback_version": 1,
        "event_type": "agentmesh_shadow_observation",
        "event_kind": kind,
        "failure_code": failure,
        "shadow_latency_ms": latency,
        "run_source": run_source,
        "toolchain_tag": toolchain_tag,
        "python_candidate_keys": ["AM-001"],
        "agentmesh_candidate_keys": ["AM-001"],
        "apply_both_forbidden": True,
        "_source_file": "synthetic-feedback-events.jsonl",
        "_source_line": 1,
    }
    if synthetic is not None:
        document["synthetic"] = synthetic
    return document


def summarize(events, **overrides):
    request = {
        "op": "summarize_events",
        "events": events,
        "week_id": None,
        "authority_mode": "python",
        "current_tag": TAG,
        "previous_tag": "",
        "live_only": True,
    }
    request.update(overrides)
    return request


def week_request(day):
    return {"op": "iso_week_id", "day": day}


def render_request(summary):
    return {"op": "render_weekly_markdown", "summary": summary}


def cases(mod):
    """Yield (name, request, expected, with_markdown) tuples."""

    def summary_case(name, request, with_markdown=False):
        expected = mod.summarize_events(
            request["events"],
            week_id=request["week_id"],
            authority_mode=request["authority_mode"],
            current_tag=request["current_tag"],
            previous_tag=request["previous_tag"],
            live_only=request["live_only"],
        )
        return (name, request, expected, with_markdown)

    def week_case(name, day):
        return (name, week_request(day), mod.iso_week_id(date_from_iso(day)), False)

    # --- cases reused from test_agentmesh_weekly_exit_verifier.py -----------
    # test_fixtures_do_not_qualify_gate: 120 fixture runs never qualify the gate.
    yield summary_case(
        "fixtures-do-not-qualify-gate",
        summarize(
            [
                event(MATCH, latency=5 + i, run_source="fixture")
                for i in range(120)
            ]
        ),
        with_markdown=True,
    )

    # test_live_counts_and_thresholds: two live runs, one mismatch. The Python
    # test derives the timestamps from `now`; here they are pinned to one ISO
    # week so the fixture and its rendered text stay stable.
    yield summary_case(
        "live-counts-and-thresholds",
        summarize(
            [
                event(MATCH, ts="2026-11-30T09:00:00+00:00", latency=5),
                event(
                    MISMATCH,
                    ts="2026-12-01T10:30:00+00:00",
                    latency=8,
                    failure="shadow_mismatch",
                ),
            ],
            week_id="2026-W49",
        ),
        with_markdown=True,
    )

    # test_gate_evidence_is_scoped_to_current_pin: the previous pin's mismatch
    # stays in the weekly metrics and out of the current pin's gate evidence.
    yield summary_case(
        "gate-evidence-is-scoped-to-current-pin",
        summarize(
            [
                event(MISMATCH, failure="shadow_mismatch", toolchain_tag=TAG),
                event(MATCH, toolchain_tag=OTHER_TAG),
            ],
            current_tag=OTHER_TAG,
            previous_tag=TAG,
        ),
        with_markdown=True,
    )

    # --- synthetic cases the Python tests do not cover ----------------------
    # `synthetic: true` with a live-looking run_source: only `live_only` drops it.
    yield summary_case(
        "synthetic-autopilot-event-excluded-by-live-only",
        summarize(
            [
                event(MATCH, run_source="autopilot", synthetic=True),
                event(MATCH, run_source="autopilot"),
            ]
        ),
    )

    # A single latency sample short-circuits instead of interpolating.
    yield summary_case(
        "single-latency-sample-percentile",
        summarize([event(MATCH, latency=7)]),
    )

    # Every event carries a different toolchain_tag, so the gate scope is empty.
    yield summary_case(
        "gate-scope-empty-when-tags-differ",
        summarize(
            [
                event(MATCH, toolchain_tag=OTHER_TAG),
                event(MATCH, toolchain_tag="v0.2.0-dev.3"),
                event(MISMATCH, failure="shadow_mismatch", toolchain_tag="v0.2.0-dev.4"),
            ],
            current_tag=TAG,
        ),
        with_markdown=True,
    )

    # An unparseable or absent ts contributes to the counts but not to a day.
    yield summary_case(
        "unparseable-ts-dropped",
        summarize(
            [
                event(MATCH, ts="2026-12-01T00:00:00+00:00"),
                event(MATCH, ts="not-a-timestamp"),
                event(MATCH, ts="2026-02-30T00:00:00+00:00"),
                event(MATCH, ts=None),
            ]
        ),
    )

    # `None` applies no week filter.
    yield summary_case(
        "null-week-id-applies-no-week-filter",
        summarize(
            [
                event(MATCH, ts="2026-11-30T09:00:00+00:00"),
                event(MATCH, ts="2026-12-07T09:00:00+00:00"),
            ]
        ),
    )

    # The empty string is Python's other falsy week_id: no filter applied, and
    # the value is echoed as written rather than normalised to null.
    yield summary_case(
        "empty-string-week-id-applies-no-week-filter",
        summarize(
            [
                event(MATCH, ts="2026-11-30T09:00:00+00:00"),
                event(MATCH, ts="2026-12-07T09:00:00+00:00"),
            ],
            week_id="",
        ),
        with_markdown=True,
    )

    # The timestamp shapes `datetime.fromisoformat` takes beyond the extended
    # form a ledger writes: one separator character of any kind, comma
    # fractions, basic times, basic and week dates, an offset with seconds, and
    # a written hour of 24, which rolls the date into the next day.
    yield summary_case(
        "timestamp-forms-parsed-like-python",
        summarize(
            [
                event(MATCH, ts="2026-12-01X09:00:00", latency=1),
                event(MATCH, ts="2026-12-02T09:00:00,5", latency=2),
                event(MATCH, ts="2026-12-03T09:00:00+05:30:00", latency=3),
                event(MATCH, ts="2026-12-04T0900", latency=4),
                event(MATCH, ts="2026-12-05T09", latency=5),
                event(MATCH, ts="2026-12-06T24:00:00", latency=6),
                event(MATCH, ts="20261207T090000", latency=7),
                event(MATCH, ts="2026-W50-3", latency=8),
                event(MATCH, ts="2026-12-10T09:00:00.123456789", latency=9),
            ]
        ),
    )

    # The rolled hour and the week date change which week an event lands in.
    yield summary_case(
        "timestamp-forms-scope-the-week-like-python",
        summarize(
            [
                event(MATCH, ts="2026-12-06T09:00:00+00:00", latency=1),
                event(MATCH, ts="2026-12-06T24:00:00", latency=2),
                event(MATCH, ts="2026-W49-7T24:00:00", latency=3),
            ],
            week_id="2026-W49",
        ),
    )

    # filter_week keeps only the named ISO week.
    yield summary_case(
        "week-filter-drops-other-weeks",
        summarize(
            [
                event(MATCH, ts="2026-11-29T23:59:59+00:00"),
                event(MATCH, ts="2026-11-30T09:00:00+00:00"),
                event(MATCH, ts="2026-12-07T09:00:00+00:00"),
            ],
            week_id="2026-W49",
        ),
    )

    # --- float spelling ----------------------------------------------------
    # success_rate and parity_rate are Python floats: 1, not 1.0, fails parity.
    yield summary_case(
        "float-spelling-success-rate-one",
        summarize([event(MATCH, latency=12)]),
    )

    # Empty rates and percentiles are null, and the renderer prints `(none)`
    # for both counter tables.
    yield summary_case(
        "float-spelling-empty-rates-null",
        summarize([], previous_tag=""),
        with_markdown=True,
    )

    # rank = (2-1)*0.95 = 0.95, so p95 interpolates to 19.5 and p50 to 15.0.
    yield summary_case(
        "float-spelling-interpolated-percentile",
        summarize([event(MATCH, latency=10), event(MATCH, latency=20)]),
        with_markdown=True,
    )

    # A 17-digit latency: serde_json only parses it to the value Python reads
    # when `float_roundtrip` is on, and the JSON number is that value's repr.
    yield summary_case(
        "float-roundtrip-seventeen-digit-latency",
        summarize(
            [
                event(MATCH, latency=0.11538461538461539),
                event(MATCH, latency=0.11538461538461539),
            ]
        ),
        with_markdown=True,
    )

    # 1/3 spells the same digits Python's repr does.
    yield summary_case(
        "float-spelling-parity-rate-one-third",
        summarize(
            [
                event(MATCH, latency=1),
                event(MISMATCH, latency=2, failure="shadow_mismatch"),
                event(MISMATCH, latency=3, failure="shadow_mismatch"),
            ]
        ),
    )

    # --- renderer branches -------------------------------------------------
    # 100 live runs across seven days on one pin qualify the gate.
    qualified = []
    for day in range(1, 8):
        for index in range(15 if day < 7 else 10):
            qualified.append(
                event(
                    MATCH,
                    ts=f"2026-11-{day + 23:02d}T{index % 24:02d}:00:00+00:00",
                    latency=100 + index,
                )
            )
    yield summary_case("render-qualified-gate", summarize(qualified), with_markdown=True)

    # A gate-scoped run without a latency sample fails the p95 check instead of
    # being read as a qualified gate.
    yield summary_case(
        "gate-latency-absent-fails-p95-check",
        summarize(
            [
                event(MATCH, latency=None),
                event(CANARY_FALLBACK, latency=None, failure="shadow_mismatch"),
            ]
        ),
        with_markdown=True,
    )

    # authority_mode is echoed, not classified.
    yield summary_case(
        "authority-mode-echoed",
        summarize(
            [
                event(MATCH, ts="2026-11-30T09:00:00+00:00"),
                event(
                    CANARY_FALLBACK,
                    ts="2026-12-01T09:00:00+00:00",
                    failure="shadow_mismatch",
                ),
            ],
            week_id="2026-W49",
            authority_mode="canary",
        ),
    )

    # --- iso_week_id -------------------------------------------------------
    yield week_case("iso-week-id-year-boundary", "2026-12-31")
    yield week_case("iso-week-id-january-first-day", "2026-01-01")
    yield week_case("iso-week-id-last-week-of-previous-year", "2027-01-01")

    # --- a render-only request --------------------------------------------
    plain = mod.summarize_events(
        [event(MATCH, latency=5)],
        week_id=None,
        authority_mode="python",
        current_tag=TAG,
        previous_tag="",
        live_only=True,
    )
    yield (
        "render-summary-only",
        render_request(plain),
        mod.render_weekly_markdown(plain),
        True,
    )


def date_from_iso(text):
    from datetime import date

    return date.fromisoformat(text)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", help="path to agentmesh_weekly_summary.py")
    args = parser.parse_args()
    mod = load_module(Path(args.module).resolve())

    names = []
    markdown_count = 0
    for name, request, expected, with_markdown in cases(mod):
        assert name not in names, f"duplicate case {name}"
        names.append(name)
        for suffix, document in (("input", request), ("expected", expected)):
            path = OUTPUT / f"{name}.{suffix}.json"
            text = json.dumps(document, ensure_ascii=False)
            path.write_text(text + "\n", encoding="utf-8", newline="\n")
        summary = expected if request["op"] == "summarize_events" else request.get("summary")
        if with_markdown:
            rendered = mod.render_weekly_markdown(summary)
            (OUTPUT / f"{name}.expected.md").write_text(
                rendered, encoding="utf-8", newline=""
            )
            markdown_count += 1
    print(f"wrote {len(names)} cases ({markdown_count} markdown) to {OUTPUT}")


if __name__ == "__main__":
    main()
