# AgentMesh — Phase 0 Contract + Phase 1.0 Shadow Adapter

Temporary private name: **agentmesh**. Final naming is deferred until the public-release gate.

## What this is

Phase 0 proves a **stable host ↔ plugin contract**:

- strict JSON-RPC 2.0 over LSP-style `Content-Length` framing
- one-shot initialize → run → close lifecycle
- exactly one compact JSON object on stdout
- bounded, potentially-sensitive audit sidecar on the local filesystem
- deterministic primary/secondary failure classification

Phase 1.0 adds a **shadow-mode Multica selector adapter skeleton** (`agentmesh-multica-selector-shadow`): recorded backlog listing → opaque plugin payload shaped like the Python compact selector contract. Sidecar remains audit evidence only; this is **not** production cutover.

Phase 1.0+ **local production control** adds bounded plugin-owned components for scheduled one-shot Apps on an existing Windows PC: pinned Multica CLI adapter (`agentmesh-multica-cli-adapter`), app-local SQLite control ledger (`agentmesh-local-control-ledger`), observer wiring (`agentmesh-production-controller-observer`), authority modes through `todo_runner` (`agentmesh-production-authority`), and evaluation reporting (`agentmesh-production-evaluation-report`). Live Multica mutation and Task Scheduler activation remain operator-owned; CI uses synthetic/fake CLI contract tests only.

The Markdown request validator App (`agentmesh-markdown-request-validator`) is tool-neutral: it accepts a bounded Markdown request document and emits compact JSON another orchestrator can consume without Multica fields, credentials, or domain types.

The request Markdown normalizer App (`agentmesh-request-markdown-normalizer`) emits canonical request projections with deterministic section order, normalized bullets/whitespace, canonical requirement ordering, and stable title-derived slug metadata for local runners.

The request canonical summary manifest App (`agentmesh-request-canonical-summary-manifest`) emits one deterministic, bounded summary digest contract for downstream adapter-neutral admission, receipt, lineage, replay, and materialization checks without exposing request prose or tracker metadata.

The request Markdown renderer App (`agentmesh-request-markdown-renderer`) renders one validated canonical request summary back into canonical `agentmesh-request.v0` Markdown, reports normalized adapter-owned diagnostics instead of embedding them, and proves round-trip fidelity with an explicit canonical digest comparison.

The request acceptance evidence coverage App (`agentmesh-request-acceptance-evidence-coverage`) maps bounded evidence references onto each criterion in a validated canonical request summary and returns a deterministic report with uncovered ordinals and normalized findings.

The request materialization receipt App (`agentmesh-request-materialization-receipt`) emits a bounded deterministic post-write receipt comparing admission, canonical request, and adapter-recorded artifact digests without exposing request text or tracker metadata.

The request re-materialization decision App (`agentmesh-request-rematerialization-decision`) joins supplied admission, receipt, and revision-lineage verdicts into a deterministic regenerate/skip/hold result with bounded input digests and no source or tracker data.

The request revision delta App (`agentmesh-request-revision-delta`) compares two canonical request summaries for one scope and emits a deterministic field-level delta that separates contract-affecting canonical changes from adapter-owned extras, without exposing adapter values or tracker data.

The Markdown adapter replay fixture App (`agentmesh-markdown-adapter-replay-fixture`) replays one validated request Markdown document against a declared adapter fixture and expected canonical result, emitting deterministic pass or mismatch diagnostics for local adapter regression replay.

The adapter metadata canonicalizer App (`agentmesh-adapter-metadata-canonicalizer`) compares two adapter request metadata payloads, promotes only equal stable fields into a deterministic canonical subset, and preserves adapter-specific extensions separately.

The adapter parity report App (`agentmesh-adapter-parity-report`) compares two validated adapter result payloads for one request and separates canonical-field drift, adapter extension drift, and normalized error-class drift in a compact deterministic report.

The adapter evidence envelope App (`agentmesh-adapter-evidence-envelope`) normalizes validation/execution evidence into stable request id, capability hash, adapter identity, result class, diagnostics, and replay transcript digest fields.

The adapter evidence traceability App (`agentmesh-adapter-evidence-traceability`) emits a deterministic request → parser → adapter → evidence correlation graph with canonical stage digests, artifact references, and explicit missing-data conditions.

The local tracker adapter App (`agentmesh-local-tracker-adapter`) is a second concrete non-Multica request target: it maps `agentmesh-request.v0` sources into deterministic local taskfile payloads, keeps stable canonical fields separate from adapter extensions, and emits schema-stable validation errors.

The local runner adapter App (`agentmesh-local-runner-adapter`) emits a deterministic runner-focused envelope for non-Multica local execution and dry-run preview. It reports missing, extra, and incompatible request fields with stable rerun diagnostics while keeping adapter-only passthrough metadata outside canonical request fields.

The public 0.x rollback replay App (`agentmesh-public-0x-rollback-replay`) consumes shared parser output plus retained adapter/protocol artifacts and emits a stable rollback evidence bundle for non-Multica runners.

The public 0.x readiness report App (`agentmesh-public-0x-readiness-report`) consumes retained request evidence digests and adapter evidence envelopes after dogfood/repair cycles, then emits a deterministic coverage/freshness/adapter-consistency report for local and non-Multica workflows.

Still out of scope: Todo Runner parity, live Multica credentials/production cutover (foundation uses fakes for CLI contract tests), daemon/TUI, WorkItem promotion into core, polyglot evidence.

## Python port workspace (plugins/ops)

The crates under [`plugins/ops/`](plugins/ops) are deterministic Rust ports of the vault's Python controller modules. One Python module (or one function group of a large module) becomes one crate `plugins/ops/<module-kebab>/`. Python stays authoritative; no controller has switched authority.

Crate layout, stdio JSON shape, parity fixtures and checks are in [`docs/python-migration-v0.md`](docs/python-migration-v0.md); the shared harness is [`plugins/ops/kit`](plugins/ops/kit).

Parallel rule: a port PR touches only its own `plugins/ops/<crate>/` plus its own `Cargo.lock` entries; root `Cargo.toml`, `deny.toml`, CI workflows, `docs/` and `plugins/ops/kit` are serial changes.

Every crate is `publish = false` and is reached through the vault dispatcher later, so nothing here is published to crates.io.

## Supported targets (exact)

| Target | Required |
|---|---|
| `x86_64-pc-windows-msvc` | full tests + artifact smoke |
| `x86_64-unknown-linux-gnu` | full tests + artifact smoke |
| `aarch64-apple-darwin` | full tests + artifact smoke |

All other OS/arch combinations are unsupported in Phase 0.

## Five-minute local roundtrip (from source)

```bash
cargo build --release -p agentmesh-cli -p agentmesh-fixture-echo

# Windows example (adjust path separators / EXE suffix)
./target/release/agentmesh run \
  --plugin "$(pwd)/target/release/agentmesh-fixture-echo.exe" \
  --input ./examples/echo-input.json \
  --sidecar-dir ./.agentmesh/runs
```

Phase 1.0 shadow adapter (offline recorded listing; absolute plugin path required):

```bash
cargo build --release -p agentmesh-cli -p agentmesh-multica-selector-shadow

./target/release/agentmesh run \
  --plugin "$(pwd)/target/release/agentmesh-multica-selector-shadow.exe" \
  --input ./plugins/multica-selector-shadow/testdata/recorded_empty_backlog_input.json \
  --sidecar-dir ./.agentmesh/runs
```

Evidence Compiler (all QMD streams, read-only canonical source inspection):

```bash
cargo build --release -p agentmesh-cli

./target/release/agentmesh evidence health \
  --root C:/vault/obsidian-note \
  --contract 4_Project/Multica-Agent-Strategy/Research/okf-evidence-compiler-contract-v2.md \
  --graph 4_Project/Multica-Agent-Strategy/Data/okf-evidence-derived-graph-v2.json
```

See [`docs/evidence-compiler-v0.md`](docs/evidence-compiler-v0.md) for compile,
evaluation, QMD version, privacy, and rollback contracts.

Coding agents can discover the documentation embedded in the installed binary without
repository or network access:

```bash
agentmesh docs list
agentmesh docs show protocol-v0
```

Use exact names from `docs list`. `docs show` returns one compact JSON object whose
`content` field contains the embedded Markdown verbatim; names are never filesystem paths.

Stdout is exactly one compact JSON envelope. The audit sidecar is written under:

```text
.agentmesh/runs/YYYY-MM-DD/<run-id>/full.json
```

## Downloaded artifact smoke

CI uploads immutable zip/tar bundles containing:

- `agentmesh` / `agentmesh.exe`
- `agentmesh-fixture-echo` / `agentmesh-fixture-echo.exe`
- `manifest.json` with full commit SHA, protocol version, versions, toolchain, target triple, and SHA-256 for each binary

Verify:

```bash
# From the repository root, after extracting the matching binaries here
python scripts/verify_artifact_manifest.py ./manifest.json
plugin="$(pwd)/agentmesh-fixture-echo"
if [ -f "${plugin}.exe" ]; then plugin="${plugin}.exe"; fi
./agentmesh run --plugin "$plugin" --input ./examples/echo-input.json --sidecar-dir ./.agentmesh/runs
```

Rollback: choose a previous known-good workflow artifact by immutable name + manifest hashes. There is no mutable `latest` dependency. Source rollback is `git revert`.

## Trust boundary (Phase 0)

- Plugins are **trusted local absolute native executables** only. Relative paths, PATH lookup, command strings, shebangs, and shell wrappers are rejected.
- Host uses direct process APIs (`shell=false`); never constructs shell commands.
- Environment inheritance is cleared by default. Only a documented OS/runtime minimum is restored, plus explicitly allowlisted `--plugin-env KEY` names (values from parent env, never CLI values).
- This is **not a sandbox**. A trusted plugin may still read accessible files under inherited OS authority.
- Sidecars are **potentially sensitive** even with structured redaction. Do not attach them to public issues without inspection.
- Plugin stderr is hash/count-only by default. `--capture-plugin-stderr` stores bounded raw bytes and marks `sensitive_content=true`.
- Timeout / Ctrl-C terminate only the **directly managed child**. Grandchild containment is deferred.
- Sandboxing, signing, registry discovery, remote plugins: unsupported and deferred (see `docs/threat-model-v0.md`).

## Failure categories → operator action

| Exit | Category | Operator action |
|---:|---|---|
| 0 | success | continue |
| 2 | input | fix input path/JSON/size; no plugin spawn occurred |
| 10 | protocol | inspect framing/version/RPC/schema; check fixture health |
| 11 | plugin | check absolute path, spawn permissions, plugin application error |
| 12 | timeout / cancelled | increase timeout or stop interrupting; inspect hang |
| 13 | audit | fix sidecar directory permissions/space; never treat as success |
| 70 | internal | file bug with `run_id` / correlation from stderr |

## Explicit deferrals

- Backlog Promoter full parity / Todo Runner parity (later Phase 1+)
- Live Multica credentials / production cutover (shadow skeleton only in Phase 1.0)
- Non-Rust conformance claim
- Protocol notifications/progress/callbacks/shutdown/streaming/batching/cancellation
- Daemon / TUI / public scheduler activation / production SQLite in core (app-local SQLite lives in production-control plugins only)
- Public releases, crates.io, Homebrew/Scoop/Winget, auto-update
- Protocol `1.0` (needs Multica + Markdown adapters + migration policy)
- Final project/binary naming and public license

## Workspace crates

Production (`default-members`):

- `agentmesh-proto` — wire types, versions, JSON Schema
- `agentmesh-host` — process supervision, framing, lifecycle, sidecar
- `agentmesh-cli` — one-shot `run`, `app`, `toolchain`, and read-only `evidence` commands
- `agentmesh-app` — App manifest validation, toolchain install, and pinned run policy

Additional production workspace crates (not `default-members`):

- `agentmesh-evidence` — QMD fusion, namespace/sensitivity policy, graph traversal, and Evidence Packet assembly
- `agentmesh-timefmt` — RFC 3339 parse/format helpers shared by plugins (replaces chrono, keeps the previous timestamp text)

Apps / packaging (version-controlled, not `default-members`):

- `apps/backlog-promoter/` — reference `agentmesh-app.toml` for the Multica selector App
- `apps/markdown-request-validator/` — tool-neutral request validator manifest + IO schemas
- `apps/request-dry-run-summary/` — deterministic request dry-run Markdown preview + evidence schemas
- `apps/request-fingerprint-manifest/` — deterministic request fingerprint JSON/Markdown manifest + hash schemas
- `apps/request-canonical-summary-manifest/` — deterministic bounded request summary digest manifest + IO schemas
- `apps/request-materialization-audit/` — deterministic request materialization + same-scope dedupe audit manifest + IO schemas
- `apps/request-materialization-receipt/` — deterministic post-write request correspondence receipt manifest + IO schemas
- `apps/request-rematerialization-decision/` — deterministic request re-materialization decision manifest + IO schemas
- `apps/request-revision-delta/` — deterministic request revision delta manifest + IO schemas
- `apps/request-markdown-normalizer/` — deterministic request Markdown projection normalizer manifest + IO schemas
- `apps/request-markdown-renderer/` — deterministic canonical request Markdown renderer + round-trip digest manifest + IO schemas
- `apps/request-acceptance-evidence-coverage/` — deterministic per-criterion evidence coverage manifest + IO schemas
- `apps/markdown-adapter-replay-fixture/` — deterministic Markdown adapter replay fixture manifest + IO schemas
- `apps/non-multica-request-adapter/` — tracker-neutral request adapter manifest + IO schemas
- `apps/local-tracker-adapter/` — local taskfile tracker adapter manifest + IO schemas
- `apps/local-runner-adapter/` — deterministic local-runner compatibility envelope manifest + IO schemas
- `apps/adapter-metadata-canonicalizer/` — adapter metadata comparison/canonicalization manifest + IO schemas
- `apps/adapter-parity-report/` — deterministic adapter result parity report manifest + IO schemas
- `apps/adapter-capability-negotiation/` — deterministic common and adapter-specific capability negotiation manifest + IO schemas
- `apps/adapter-selection-decision-record/` — deterministic adapter selection decision record manifest + IO schemas
- `apps/adapter-projection-compatibility/` — deterministic selected adapter projection compatibility manifest + IO schemas
- `apps/lane-run-ledger/` — deterministic execution-run ledger record + orphan classification manifest + IO schemas
- `apps/adapter-evidence-envelope/` — deterministic adapter evidence envelope manifest + IO schemas
- `apps/adapter-evidence-traceability/` — deterministic adapter evidence traceability graph manifest + IO schemas
- `apps/adapter-error-contract/` — shared adapter error boundary contract manifest + IO schemas
- `apps/adapter-selection-preflight/` — deterministic adapter capability selection preflight manifest + IO schemas
- `apps/public-0x-readiness/` — public 0.x readiness evidence gate manifest + IO schemas
- `apps/public-0x-readiness-report/` — post-dogfood public 0.x readiness report manifest + IO schemas
- `apps/public-0x-rollback-replay/` — deterministic rollback replay evidence manifest + IO schemas
- `apps/multica-cli-adapter/` — pinned Multica CLI adapter manifest + IO schemas
- `apps/local-control-ledger/` — app-local SQLite control ledger manifest + IO schemas
- `apps/production-controller-observer/` — observer-mode one-shot wiring manifest + IO schemas
- `apps/production-authority/` — production authority modes, promotion gates, and Cursor recovery manifest + IO schemas
- `apps/production-evaluation-report/` — 7-day rollback / 30-day evaluation report manifest + IO schemas
- `apps/request-artifact-admission-gate/` — deterministic pre-materialization request admission gate manifest + IO schemas
- `apps/request-source-neutrality-gate/` — deterministic request source neutrality gate manifest + IO schemas
- `apps/request-revision-lineage-resolver/` — deterministic request revision lineage resolver manifest + IO schemas
- `toolchains/*.toml` — consumer pins for private prereleases (see `docs/private-prerelease-v0.md`)

Internal / test-only:

- `agentmesh-conformance` — reusable host-driven contract suite
- `agentmesh-request-evidence` — canonical request adapter evidence digest contract (shared by adapter plugins)
- `agentmesh-fixture-support` — fixture lifecycle helpers (depends on `proto` only)
- Fixture plugins under `plugins/fixtures/*`
- `agentmesh-multica-selector-shadow` — Phase 1.0 offline Multica selector adapter (plugin-owned types only)
- `agentmesh-markdown-request-validator` — deterministic Markdown App request validator (plugin-owned types only)
- `agentmesh-non-multica-request-adapter` — tracker-neutral request adapter contract (plugin-owned types only)
- `agentmesh-local-tracker-adapter` — local taskfile tracker adapter contract (plugin-owned types only)
- `agentmesh-local-runner-adapter` — local-runner compatibility envelope contract (plugin-owned types only)
- `agentmesh-adapter-metadata-canonicalizer` — deterministic adapter metadata drift comparison and canonical subset emitter (plugin-owned types only)
- `agentmesh-adapter-parity-report` — deterministic adapter result parity report binary (`adapter-metadata-canonicalizer` package)
- `agentmesh-adapter-evidence-envelope` — deterministic adapter evidence envelope binary (`adapter-metadata-canonicalizer` package)
- `agentmesh-adapter-evidence-traceability` — deterministic adapter evidence traceability binary (`adapter-metadata-canonicalizer` package)
- `agentmesh-adapter-error-contract` — shared adapter error boundary contract binary (`markdown-request-validator` package)
- `agentmesh-request-fingerprint-manifest` — deterministic request fingerprint manifest binary (`markdown-request-validator` package)
- `agentmesh-request-canonical-summary-manifest` — deterministic canonical request summary manifest binary (`markdown-request-validator` package)
- `agentmesh-request-materialization-audit` — deterministic request materialization + same-scope dedupe audit binary (`markdown-request-validator` package)
- `agentmesh-request-materialization-receipt` — deterministic post-write request correspondence receipt binary (`markdown-request-validator` package)
- `agentmesh-request-rematerialization-decision` — deterministic request re-materialization decision binary (`markdown-request-validator` package)
- `agentmesh-request-revision-delta` — deterministic request revision delta binary (`markdown-request-validator` package)
- `agentmesh-request-markdown-normalizer` — deterministic request Markdown projection normalizer binary (`markdown-request-validator` package)
- `agentmesh-request-markdown-renderer` — deterministic canonical request Markdown renderer binary (`markdown-request-validator` package)
- `agentmesh-request-acceptance-evidence-coverage` — deterministic per-criterion request evidence coverage binary (`markdown-request-validator` package)
- `agentmesh-markdown-adapter-replay-fixture` — deterministic Markdown adapter replay fixture binary (`markdown-request-validator` package)
- `agentmesh-public-0x-readiness` — public 0.x readiness evidence gate binary (`adapter-metadata-canonicalizer` package)
- `agentmesh-public-0x-readiness-report` — post-dogfood public 0.x readiness report binary (`adapter-metadata-canonicalizer` package)
- `agentmesh-public-0x-rollback-replay` — deterministic public 0.x rollback evidence bundle binary (`adapter-metadata-canonicalizer` package)
- `agentmesh-multica-cli-adapter` — pinned absolute Multica CLI adapter (plugin-owned types only)
- `agentmesh-local-control-ledger` — app-local SQLite control ledger (plugin-owned schema only)
- `agentmesh-production-controller-observer` — observer-mode one-shot production controller wiring (plugin-owned types only)
- `agentmesh-production-authority` — authority modes through todo_runner with promotion gates and allowed CLI argv (plugin-owned types only)
- `agentmesh-production-evaluation-report` — compact aggregate evaluation report for rollback/result windows (plugin-owned types only)
- `agentmesh-request-artifact-admission-gate` — deterministic pre-materialization admission record binary (`markdown-request-validator` package)
- `agentmesh-request-source-neutrality-gate` — deterministic request source neutrality report binary (`markdown-request-validator` package; contract in `docs/request-source-neutrality-gate-v0.md`)
- `agentmesh-request-revision-lineage-resolver` — deterministic request revision lineage and materialization staleness binary (`markdown-request-validator` package; contract in `docs/request-revision-lineage-resolver-v0.md`)

Every crate is `publish = false` during private Phase 0/1.0.

## Development checks

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Docs status

- `docs/protocol-v0.md` — **Accepted for Phase 0** (private 0.x; not protocol 1.0)
- `docs/threat-model-v0.md` — **Accepted for Phase 0**
- `docs/adr/0001-external-stdio-plugins.md` — **Accepted** (Phase 0 exit review)
- `docs/adr/0002-evidence-compiler-runtime-ownership.md` — **Accepted** (private Evidence Compiler ownership)
- `docs/adr/0003-local-production-control.md` — **Accepted** (bounded local production adapter foundation)
- `docs/evidence-compiler-v0.md` — **Conditional private pilot**
- `docs/local-production-control-v0.md` — **Accepted foundation** (observer slice; authority promotion deferred)
