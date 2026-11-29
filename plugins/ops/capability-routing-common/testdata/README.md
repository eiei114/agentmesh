# Python parity fixtures

From the repository root, set `VAULT_SCRIPTS` to the directory containing
`capability_routing_common.py` in a local vault checkout, then run this command
in Bash. It imports the original function and passes only the synthetic fixture
data; it does not load a live registry. Sorting converts the Python set into the
binary's JSON array.

`explicit-numeric-tokens` covers Python scalar spelling (integer versus float,
signed zero, exponent thresholds and padding, and shortest-decimal rounding).
`rule-numeric-token` verifies that a numeric metadata value matches the
Python-spelled string in a rule.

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
