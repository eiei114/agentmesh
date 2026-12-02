# Direct tick JSON decoding parity

Each synthetic request contains `text`, the captured stdout. The expected file
contains the return value of `direct_tick_common.json_output(text)` directly,
including bare scalars and `null`. No tick, ledger write, or Autopilot is run.

From the repository root in Bash, with `VAULT_SCRIPTS` set to the vault's
`4_Project/Multica-Agent-Strategy/Scripts` directory, regenerate the expected
files with:

```bash
PYTHONPATH="$VAULT_SCRIPTS" python -B - <<'PY'
import json
from pathlib import Path
from direct_tick_common import json_output

for path in sorted(Path("plugins/ops/direct-tick-common/testdata").glob("*.input.json")):
    request = json.loads(path.read_text(encoding="utf-8"))
    result = json_output(request["text"])
    expected = path.with_name(path.name.removesuffix(".input.json") + ".expected.json")
    expected.write_text(json.dumps(result, ensure_ascii=True, indent=2) + "\n",
                        encoding="utf-8", newline="\n")
PY
```

Verify with `cargo test -p agentmesh-ops-direct-tick-common --test parity`.
The wire result is standard JSON and uses the workspace `serde_json` value
model; Python-specific extensions such as `NaN` and `Infinity` are not supported.
