# Python parity fixtures

From the repository root, set `VAULT_SCRIPTS` to the directory containing
`capability_routing_common.py` in a local vault checkout, then run this command
in Bash. It imports the original function and passes only the synthetic fixture
data; it does not load a live registry. Sorting converts the Python set into the
binary's JSON array.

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
