# Python parity fixtures

From the AgentMesh repository root, with `SCRIPTS_DIR` set to the local
`4_Project/Multica-Agent-Strategy/Scripts` directory that contains
`review-thread-common.py`, run (Git Bash):

```sh
python -B plugins/ops/review-thread-common/testdata/generate_expected.py "$SCRIPTS_DIR"
```

This invokes only the four read-only Python functions. It regenerates the two
large multibyte input fixtures (131072 and 131073 decoded UTF-8 bytes) and all
expected documents. Rust parity tests do not require Python or vault access.
Every identifier, author and comment body in the fixtures is synthetic.
The `raw/` case uses the original input bytes to exercise integers that do not
fit in the ops kit's parsed `Value` representation.
