# Offline decoder request and Python parity

The binary accepts a single JSON document with `operation` (`daemon_status`
or `local_runtime_online`), `exit_code` (integer), `stdout` (string), and
`stderr` (string). The operation result is returned directly. A failed
synthetic CLI probe is a successful decoder request; a malformed request
instead exits 2 with the ops kit's `invalid_request` document.

From the repository root (Git Bash), regenerate the expected files and run
the parity check with these exact commands:

```sh
python -B plugins/ops/repair-daemon-liveness/testdata/generate_expected.py "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/repair-daemon-liveness.py"
cargo test -p agentmesh-ops-repair-daemon-liveness --test parity
```

The generator imports the original vault Python script and replaces `run_cli`
with each fixture's result tuple before calling either decoder. It does not
invoke the script entrypoint, launch a process, or change the vault. All
fixtures are synthetic. The Rust test compares both output shapes using
`agentmesh_ops_kit::check_parity`.

The cases cover daemon status and PID verification (including Python's
boolean-as-int rule), optional fields, failure reason precedence and Unicode
truncation, malformed JSON and valid JSON of the wrong shape, and mixed and
empty runtime lists. The daemon decision values are case-sensitive; runtime
status counting is case-insensitive and counts skipped rows toward `total`.
Object-valued daemon status labels preserve Python's key insertion order,
including nested objects and duplicate keys (first position, last value).
Nested strings use Python repr escapes for nonprintable Unicode. The signed
integer token `-0` decodes to `0`; floating-point spellings like `-0.0` retain
their type and sign. The printable table is pinned to the oracle's CPython
3.14 / Unicode 16.0.0 classifications; regenerate it offline, without adding
a runtime dependency, with:

```sh
python -B plugins/ops/repair-daemon-liveness/testdata/generate_printable.py
```

Neither implementation is exercised against a real host by these tests.

The Rust decoder uses `serde_json` for normal CLI JSON. Python-only JSON
extensions (e.g., `NaN`) and numbers beyond the parser's representable range
are not an interoperability guarantee. Object-valued daemon `status` is a
diagnostic label, not a valid CLI status.
