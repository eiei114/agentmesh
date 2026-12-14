# Blocked-sweep parity fixtures

Expected JSON is generated from the authoritative vault Python implementation
(`4_Project/Multica-Agent-Strategy/Scripts/sweep-blocked-issues.py`) and only
synthetic, Multica-shaped data. From this crate directory, regenerate with:

```powershell
python .\testdata\generate_expected.py --python-source "C:\Users\Keisu\Projects\Notes\obsidian-note\4_Project\Multica-Agent-Strategy\Scripts\sweep-blocked-issues.py"
```

The oracle is the Python module itself. Its module-level imports reach the rest
of the vault controller suite (Multica and GitHub clients, the state directory,
lane provisioning), so the generator replaces those imports with empty
stand-ins and rebuilds the two helpers this slice actually reads from the real
source text: `lane_health.parse` / `lane_health.TERMINAL` and
`autopilot_common.parse_metadata_value` / `metadata` / `as_list`. No oracle run
touches the network, the vault state directory, or a real Multica id.

Each `*.input.json` is one request; `op` selects the ported function and the
named fields carry the data Python would have loaded. `*.expected.json` is
Python's answer, projected where Python returns a non-JSON value:

| Python returns | Fixture projection |
|---|---|
| a `datetime` (`stamp`) | `datetime.isoformat()` |
| a `set` (`urls`) | `sorted(set)` |
| a `(tier, hold, failures)` tuple (`escalation`) | `{"tier", "hold", "failures"}` |

The corpus reuses the vault's `Scripts/test-blocked-sweep.py` cases where they
cover the same helper: the six-step escalation ladder, the
`awaiting_dispatch_or_result` hold, the six-hour cooldown, the carried
`legacy_attempts` budget, the latest-member-directive rule with its prose and
length exclusions plus its case-insensitive `re.I` directive heads (`DONE`,
`Cancel`, `CLOSE`, `Done!`), and the review-repair child shapes. It adds the remaining
acceptance cases: every escalation tier transition, publication gate kinds and
both authorization wordings, each explicit human gate kind plus the title and
blocked-reason regexes, the device-summary exclusion, all four owner-question
templates, `stamp` for a naive and an unparsable timestamp, and `latest` over an
empty terminal list.

`digest` fixtures cover strings, integers, booleans, nulls, nested containers
and non-ASCII text. They do not cover floats: Python's `repr` and Rust's
shortest-form printer still disagree on some exponents, which
`python_dumps` documents rather than hides.

Every path and identifier in the corpus is synthetic (`example/repo`, `i1`,
`DOT-i1`, `c1`); no fixture carries a real issue id, account, vault path or
secret.
