# Qoder patch

This crate ports the pure core of `qoder-patch.py`: the parser that reads a
Qoder Cloud final response and the classifier that decides whether it carries
a usable, hash-declared patch. Python remains authoritative until a separate
owner decision switches the workflow.

Ported: `BEGIN`, `END`, `FIELDS`, `SHA_LINE`, `FENCE`, `comment_text`, `parse`,
`latest` and `usable_reasons`.

Not ported, and absent from the crate: `multica`, `fetch_comments`,
`final_messages`, `git`, `staged_sha256`, `adopt_branch`, `apply` and `main`.
Branch adoption, `git apply --3way`, file-hash verification against a checkout
and Multica comment reads stay in the vault wrapper, which supplies the text or
the comments array. The library and binary make no file, git, process, Multica
or network call.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `parse` | `text` (string) | the parsed response, or `null` without `QODER_PATCH_BEGIN` |
| `latest` | `comments` (array of objects) | the newest parsed response plus `comment_id` and `comment_at`, or `null` |
| `usable_reasons` | `parsed` (object or `null`) | the reasons list, empty when usable |
| `evaluate_latest` | `comments` (array of objects) | `{"parsed", "reasons", "usable"}` for `latest` then `usable_reasons` |

`evaluate_latest` is a convenience that composes the two Python functions the
way the module's `main` builds its report (`usable` is `not reasons`).

A parsed response has `closed`, `qoder_result`, `repository`, `base_branch`,
`base_sha`, `branch`, `head_sha`, `pr_url` (strings or `null`), `file_sha256`
(filename to hash), `patch` (empty, or ending in a newline) and `pushed`.
Names match the Python dict keys, so a shadow comparison is a plain JSON
comparison. A request that is not an object, an unknown `op`, a missing or
mistyped field, or a comment or parsed value of the wrong type returns
`{"error": {"kind": "invalid_request", "message": ...}}`.

## Parsing

- CRLF becomes LF. Text without `QODER_PATCH_BEGIN` is not a response.
- Fields are read from the text before the first `QODER_PATCH_BEGIN`, with
  optional `**` bold and backticks. As in Python, whitespace may span lines, so
  an empty `FIELD:` takes the next non-blank line.
- `FILE_SHA256:` must end its line; entries follow until the next uppercase
  `KEY:` line. A hash line is 64 lowercase hex digits, whitespace, an optional
  `*`, and a filename.
- The patch is the text up to the first `QODER_PATCH_END` (`closed` says whether
  it was present), with surrounding blank lines and one fence line at each end
  removed.
- `branch`, `head_sha` and `pr_url` of `none`, `n/a`, `-` or empty
  (case-insensitive) become `null`. `pushed` needs a branch and a 40-character
  lowercase hex `head_sha`.

## Usability

`usable_reasons` returns, in this order: `no_qoder_patch_comment` for `null`;
otherwise `qoder_result:<value>` unless the result is `success`
(case-insensitive), `patch_not_closed`, then, unless `pushed`, `empty_patch` or
`not_a_git_diff` (no `diff --git ` text), and `missing_base_sha`.

## Differences recorded

- The patterns are reproduced by hand rather than with a regex engine, so the
  crate adds no dependency. 120 parity fixtures plus a 600-case randomized
  comparison against Python (not committed) pin the behaviour.
- `\s` and `str.strip()` follow Python, including `\x1c`-`\x1f`, which Rust's
  `char::is_whitespace` omits. `\w` in the fence pattern uses
  `char::is_alphanumeric` and `_`.
- A comment's `created_at`, `content` and `body` are stringified like Python's
  `str()` for strings, integers and booleans. A float's exponent form and an
  array or object value are not reproduced; an array or object is rejected as
  `invalid_request`. Multica comments carry strings here.
