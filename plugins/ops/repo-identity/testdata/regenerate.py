"""Generate synthetic parity fixtures by executing only `repo_identity.py`.

The generator imports the module by path with `importlib`, so no controller,
selector, PR heal or Multica call runs. Every expected file is the module
function's own return value for the matching request, plus
`dict(mod.RENAMED_REPOS)` for the registry op (which has no Python function).

Inputs are synthetic: the renamed slug pair the registry already holds, PR path
segments, and `?diff=split#file-x` style suffixes. No real PR number, issue id,
agent name or vault path appears in a fixture.
"""

import argparse
import importlib.util
import json
from pathlib import Path

OUTPUT = Path(__file__).resolve().parent

OLD = "eiei114/agentmesh-private"
NEW = "eiei114/agentmesh"
HTTPS = "https://github.com/"
SSH = "git@github.com:"


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def cases(mod):
    """Yield `(name, request, expected)` triples."""

    def slug(value):
        return ({"op": "canonical_repo_slug", "slug": value}, mod.canonical_repo_slug(value))

    def url(value):
        return ({"op": "canonical_github_url", "url": value}, mod.canonical_github_url(value))

    def same(a, b):
        return ({"op": "same_repo", "a": a, "b": b}, mod.same_repo(a, b))

    def same_url(a, b):
        return ({"op": "same_repo_url", "a": a, "b": b}, mod.same_repo_url(a, b))

    def equivalent(value):
        return (
            {"op": "equivalent_github_urls", "url": value},
            mod.equivalent_github_urls(value),
        )

    # --- test_slug --------------------------------------------------------
    yield ("slug-renames-old", *slug(OLD))
    yield ("slug-current-unchanged", *slug(NEW))
    yield ("slug-uppercase-old", *slug("EIEI114/AgentMesh-Private"))
    yield ("slug-other-repo-unchanged", *slug("eiei114/other"))
    yield ("slug-prefixed-name-unchanged", *slug("eiei114/agentmesh-private-x"))
    yield ("slug-other-owner-unchanged", *slug("someone/agentmesh-private"))

    # --- test_https_forms -------------------------------------------------
    yield ("https-bare", *url(HTTPS + OLD))
    yield ("https-dot-git", *url(HTTPS + OLD + ".git"))
    yield ("https-trailing-slash", *url(HTTPS + OLD + "/"))
    yield ("https-current-unchanged", *url(HTTPS + NEW))

    # --- test_pr_paths ----------------------------------------------------
    yield ("https-pr-path", *url(HTTPS + OLD + "/pull/12"))
    yield ("https-pr-files-fragment", *url(HTTPS + OLD + "/pull/12/files#x"))

    # --- test_ssh ---------------------------------------------------------
    yield ("ssh-bare", *url(SSH + OLD))
    yield ("ssh-dot-git", *url(SSH + OLD + ".git"))

    # --- test_case --------------------------------------------------------
    yield ("https-uppercase-path", *url(HTTPS + "EIEI114/AgentMesh-Private/pull/3"))

    # --- test_unknown_unchanged -------------------------------------------
    yield ("url-other-repo-unchanged", *url(HTTPS + "eiei114/other/pull/1"))
    yield ("url-prefixed-name-unchanged", *url(HTTPS + OLD + "-x"))
    yield ("url-foreign-host-unchanged", *url("https://example.com/" + OLD))
    yield ("url-http-scheme-unchanged", *url("http://github.com/" + OLD))
    yield ("url-empty-unchanged", *url(""))
    yield ("url-not-a-url-unchanged", *url("not a url"))
    yield ("url-null-unchanged", *url(None))

    # --- test_same --------------------------------------------------------
    yield ("same-repo-renamed-pair", *same(OLD, NEW))
    yield ("same-repo-other-repo", *same(OLD, "eiei114/other"))
    yield ("same-repo-url-pull-path", *same_url(HTTPS + OLD + "/pull/1", HTTPS + NEW + "/pull/1"))
    yield (
        "same-repo-url-other-repo",
        *same_url(HTTPS + OLD + "/pull/1", HTTPS + "eiei114/other/pull/1"),
    )
    yield (
        "same-repo-url-other-number",
        *same_url(HTTPS + OLD + "/pull/1", HTTPS + NEW + "/pull/2"),
    )

    # --- test_equivalent_urls ---------------------------------------------
    yield ("equivalent-urls-current", *equivalent(HTTPS + NEW + "/pull/7"))
    yield ("equivalent-urls-old", *equivalent(HTTPS + OLD + "/pull/7"))
    yield ("equivalent-urls-other-repo", *equivalent(HTTPS + "eiei114/other/pull/7"))
    # Mixed case: Python's `sorted` puts the uppercase spelling first, so the
    # three members are pinned in code point order, not in insertion order.
    yield ("equivalent-urls-mixed-case", *equivalent(HTTPS + "EIEI114/AgentMesh-Private/pull/7"))

    # --- branches the Python tests do not cover ---------------------------
    yield ("slug-null-unchanged", *slug(None))
    yield ("slug-number-unchanged", *slug(7))
    yield ("url-number-unchanged", *url(42))
    yield ("url-query-and-fragment", *url(HTTPS + OLD + "/pull/12?diff=split#file-x"))
    yield ("url-bare-issues-remainder", *url(HTTPS + OLD + "/issues"))
    yield ("url-uppercase-dot-git", *url(HTTPS + OLD + ".GIT"))
    yield ("url-trailing-newline", *url(HTTPS + OLD + "\n"))
    yield ("equivalent-urls-non-string", *equivalent(None))
    yield ("same-repo-null-pair", *same(None, None))

    yield ("renamed-repos", {"op": "renamed_repos"}, dict(mod.RENAMED_REPOS))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", help="path to repo_identity.py")
    args = parser.parse_args()
    module = load_module("repo_identity", Path(args.module).resolve())

    names = []
    for name, request, expected in cases(module):
        assert name not in names, f"duplicate case {name}"
        names.append(name)
        for suffix, document in (("input", request), ("expected", expected)):
            target = OUTPUT / f"{name}.{suffix}.json"
            text = json.dumps(document, ensure_ascii=False)
            target.write_text(text + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {len(names)} cases to {OUTPUT}")


if __name__ == "__main__":
    main()
