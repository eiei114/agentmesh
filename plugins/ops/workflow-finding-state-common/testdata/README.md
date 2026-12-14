# Workflow-finding state parity fixtures

Expected JSON is generated from the authoritative vault Python implementation
and only synthetic findings/events. From this crate directory, regenerate with:

```powershell
python .\testdata\generate_expected.py --python-source "C:\Users\Keisu\Projects\Notes\obsidian-note\4_Project\Multica-Agent-Strategy\Scripts\workflow_finding_state_common.py"
```

The corpus reuses the Python tests' resolved-to-new, acknowledgement,
volatile-evidence fingerprint, and multi-month history-window cases. Additional
cases cover malformed timestamps and JSONL, Python's short timezone offset,
basic date/time spelling, space separator, hour 24 (with and without seconds),
second-qualified and negative offsets, comma fractions, fraction truncation to
microseconds, unrelated controllers, and duplicate fingerprints where the last
matching event wins. The hour-24 cases also pin Python's rollover order: a zero
day or a month's last day advances before the day is validated
(`2026-07-00T24:00:00+00:00`, `20260700T240000+0900`), a day past the month's
length and an out-of-range month are rejected (`2026-01-32T24:00:00+00:00`,
`2026-13-28T24:00:00+00:00`), and the last representable year rolls past
Python's range (`9999-12-31T24:00:00+00:00`). `day-zero-hour-24-window` folds
an event whose `24:00` timestamp Python rolls into the day before the `since`
bound, which the window then excludes. The timestamp cases also pin the rest of Python's ISO
grammar: one whitespace character (space, tab, newline) in front of an offset,
any single character between date and time including a digit, all-or-none
separators in the date, time and offset, ISO week dates (including a week 53
year and the years that have none), a multibyte date/time separator, and the
`astimezone()` range limits in the first and last representable years.
`offset-spelling-window` folds the same event corpus Python folds: an invalid
`ts` is never window-filtered, and a whitespace-offset timestamp lands in the
window at the instant Python computes for it. The generator loads
the target Python module with its event-directory dependency stubbed to a
synthetic relative path; event lines are written only to a temporary directory
by the Python oracle. The history fold receives caller-ordered lines
representing the sorted source files and their line order.

Every fixture timestamp carries an offset. Python reads an offset-free
timestamp in the process time zone through the platform local-time API, so such
a value has no machine-independent expected JSON (and the platform rejects some
out-of-range years outright). Offset-free values are covered by unit tests for
acceptance only, not by a fixture.
