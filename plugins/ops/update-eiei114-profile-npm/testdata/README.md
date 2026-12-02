# Offline npm profile rendering parity

Each input is the JSON document passed on stdin. It carries `rows` in caller
order, `as_of` (`YYYY-MM-DD`), `maintainer`, `top_n` and `period`. A row has
`name`, `description`, `downloads` (a signed 64-bit integer or `null`) and
`published`. `top_n` is a signed 64-bit integer and uses Python slice semantics.
The successful stdout document is a JSON string containing the rendered Markdown
(including its final newline). Neither implementation sorts rows in this step.

From the repository root, run this exact command (point the last argument at the
source script in your checkout if the vault lives elsewhere):

```sh
python plugins/ops/update-eiei114-profile-npm/testdata/generate_expected.py "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/update-eiei114-profile-npm.py"
```

The generator loads the module without running its CLI and calls its original
`PackageRow` and `render_section` on synthetic data. No package collection,
network, profile writes or git operations are performed.

- `yearly`: yearly labels and badges, top-N clipping, scoped names, zero and
  missing counts, and an unpublished row with a count.
- `monthly`: monthly labels and badges, top-N beyond the row count, input order,
  UTF-8 percent encoding and a total exceeding the range of an individual count.
- `custom`: unknown period labels and default badge, negative slice end and
  signed comma-grouped counts.
- `empty`: zero top-N and no rows.

Verify against the committed expected values, without access to Python or the
source checkout:

```sh
cargo test -p agentmesh-ops-update-eiei114-profile-npm
```
