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

Verify with `cargo test -p agentmesh-ops-direct-tick-common`; kit
`check_parity` compares the top-level fixtures as JSON values.

The stdio binary writes the captured JSON text instead of re-serializing a
`serde_json::Value`, so integers outside the i64/u64 range keep every digit.
Parsing through `Value` would round `18446744073709551617` to
`1.8446744073709552e+19` on both sides and hide the difference; the two
large-integer cases therefore compare the binary's number tokens directly with
the Python fixtures. Floats and strings are written as captured, which stays
equal as a JSON value to Python's re-serialization (`-2.5e1` is `-25.0`).
Python-specific extensions such as `NaN` and `Infinity` are not supported.
