# Python parity fixtures

From the repository root, set `VAULT_SCRIPTS` to the directory containing
`capability_routing_common.py` in a local vault checkout, then run this command
in Bash. It imports the original function and passes only the synthetic fixture
data; it does not load a live registry. Sorting converts the Python set into the
binary's JSON array.

`explicit-numeric-tokens` covers Python scalar spelling (integer versus float,
signed zero, exponent thresholds and padding, and shortest-decimal rounding).
`explicit-numeric-token-tie` and `rule-numeric-token-tie` pin the two spellings
CPython keeps when a float's exact expansion is not itself a short decimal:
`2^-44` spells as `5.684341886080802e-14` even though `5.684341886080801e-14`
is nearer, because only the former decodes back to the same binary64.
`explicit-numeric-token-adjacent` repeats that check across powers of two from
the smallest subnormal to the largest finite value, with the `+-1` ulp
neighbours of each, and `rule-numeric-token-exact-tie` pins the opposite case: a
value exactly midway between two equal-length spellings, where CPython keeps
the even last digit (`1596976646697864.2`, not `...864.3`). `rule-numeric-token`
verifies that a numeric metadata value matches the Python-spelled string in a
rule.

Numeric parity applies to normalized `serde_json::Number` values: signed or
unsigned 64-bit integers and finite binary64 floats. The ops-kit parser does
not retain the original JSON lexeme (for example, a bare `-0` is decoded as
`-0.0`, and integers outside the native range can be decoded as floats).

```bash
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="$VAULT_SCRIPTS" python - <<'PY'
import json
from pathlib import Path

from capability_routing_common import infer_issue_required_capabilities

root = Path("plugins/ops/capability-routing-common/testdata")
for path in sorted(root.glob("*.input.json")):
    request = json.loads(path.read_text(encoding="utf-8"))
    result = sorted(infer_issue_required_capabilities(request["issue"], request["registry"]))
    expected = path.with_name(path.name.replace(".input.json", ".expected.json"))
    expected.write_text(json.dumps(result) + "\n", encoding="utf-8", newline="\n")
PY
cargo test -p agentmesh-ops-capability-routing-common
```
