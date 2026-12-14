"""Generate expected disposable-baseline results from the Python predicate.

The vault module `vault-worktree-maintenance.py` reads Git through
`run_git`/`is_ancestor`. This generator replaces those two call sites with a
fake adapter that answers from the fixture request, so no Git repository is
created, read or mutated and no Multica resource is looked up. `maintain` and
`sync_and_prune` are never called.

The fake raises when Python asks for a value the fixture did not supply, so a
case that short-circuits earlier is proven to short-circuit rather than
tolerated.
"""

import importlib
import json
import sys
from pathlib import Path
from types import SimpleNamespace

TESTDATA = Path(__file__).resolve().parent


class FakeGit:
    """Answer the three Git reads `disposable_baseline` makes."""

    def __init__(self, request):
        self.subject = request["subject"]
        self.tree = request["tree"]
        self.parents = request["parents"]
        self.ancestor = request.get("parent_is_ancestor")
        self.parent_tree = request.get("parent_tree")

    def run_git(self, root, *args, check=True):
        if len(args) == 4 and args[:3] == ("show", "-s", "--format=%s%n%T%n%P"):
            stdout = "\n".join([self.subject, self.tree, " ".join(self.parents)])
            return SimpleNamespace(returncode=0, stdout=stdout, stderr="")
        if len(args) == 2 and args[0] == "rev-parse" and args[1].endswith("^{tree}"):
            if self.parent_tree is None:
                raise AssertionError(f"fixture reached {args} without parent_tree")
            return SimpleNamespace(returncode=0, stdout=self.parent_tree, stderr="")
        raise AssertionError(f"fixture reached an unhandled git call: {args}")

    def is_ancestor(self, root, ancestor, descendant):
        if self.ancestor is None:
            raise AssertionError("fixture reached is_ancestor without parent_is_ancestor")
        return self.ancestor


def main():
    scripts = Path(sys.argv[1]).resolve(strict=True)
    sys.path.insert(0, str(scripts))
    maintenance = importlib.import_module("vault-worktree-maintenance")

    for source in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(source.read_text(encoding="utf-8"))
        fake = FakeGit(request)
        maintenance.run_git = fake.run_git
        maintenance.is_ancestor = fake.is_ancestor
        result = maintenance.disposable_baseline(
            Path("fixture-root"), "fixture-tip", "refs/remotes/origin/main"
        )
        output = source.with_name(
            source.name.removesuffix(".input.json") + ".expected.json"
        )
        output.write_text(
            json.dumps(result) + "\n", encoding="utf-8", newline="\n"
        )
        print(output.name)


if __name__ == "__main__":
    main()
