# Read-only issue capability inference

`agentmesh-ops-capability-routing-common` ports the inference slice of
`capability_routing_common.py`. Pass one JSON document on stdin, for example:

```json
{"issue":{"title":"Sample task","description":"Review the desktop UI","metadata":{"pr_required":true}},"registry":{}}
```

The result is a sorted, deduplicated JSON array (`["browser_ui","repository_implementation"]`
in this example). `issue` and `registry` are objects. Supply the issue body as
`description` with frontmatter already removed, and `metadata` as an object with
already-decoded values (e.g. `false`, not the wire string `"false"`). Missing or
null issue fields are treated as empty.

`registry.issue_capability_rules` accepts ordered rows with `match_metadata_key`,
`match_values` (an array of scalar match tokens), and `required_capabilities`.
`registry.autopilot_inventory` accepts ordered rows with `match_title` and
`required_capabilities`. The first case-insensitive title match wins, with
substring matching in either direction.

As in Python, an explicit nonempty capability string or nonempty set derived
from an array takes precedence over all other evidence. Capability labels are
not filtered against a fixed vocabulary. Capability arrays and match values use
scalar tokens, not nested containers. Numeric tokens follow Python's `str()`
form: `2` stays `"2"`, `2.0` becomes `"2.0"`, and a float is spelled with the
shortest decimal that decodes back to the same binary64 value (for example
`"5.684341886080802e-14"`), with an exact tie between two such spellings
resolved toward the even last digit. Absent evidence produces `[]`.

There is no registry loading, agent selection, or live operation. Python remains
the authority.
