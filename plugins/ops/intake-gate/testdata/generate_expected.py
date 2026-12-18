"""Generate parity fixtures from the owner vault's intake-gate.py.

Each `<name>.input.json` is a stdio request with an `op` field. This script
runs the real `IntakeGate` (or the module helper the op names) against fake
`api` / `gh` callables that replay the request's scripted reads and write
outcomes, and writes `<name>.expected.json`. It never runs a Multica or GitHub
command, never reads or writes the vault's state or config files and never
touches the vault's `mise` pin.

    python generate_expected.py [source]        rewrite the expected files
    python generate_expected.py --write-inputs  rewrite the inputs first

`--write-inputs` rebuilds the synthetic inputs from `scenarios()` below; several
scenarios feed the Python output of an earlier pass into the next request.
The vault's `test_intake_gate.py` cases are listed in `testdata/README.md`.
"""

import argparse
import copy
import importlib.util
import json
import sys
from datetime import datetime
from pathlib import Path

TESTDATA = Path(__file__).resolve().parent
SCRIPTS = (
    Path.home()
    / "Projects"
    / "Notes"
    / "obsidian-note"
    / "4_Project"
    / "Multica-Agent-Strategy"
    / "Scripts"
)
NOW = "2026-12-05T10:00:00+00:00"
CFG = {
    "enabled": True,
    "title_prefix": "V2 intake - ",
    "dependency_pr_authors": ["app/dependabot"],
    "repo_cache_hours": 24,
    "max_changes_per_run": 60,
}


def load_module(scripts):
    # intake-gate.py imports its sibling pi_maintenance module.
    sys.path.insert(0, str(scripts))
    spec = importlib.util.spec_from_file_location("intake_gate", scripts / "intake-gate.py")
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module in: {scripts}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


# ---- the scripted fake Multica / GitHub -----------------------------------------


def truthy(value):
    return bool(value)


class Fake:
    """Replays the request's scripted reads and trigger outcomes, logging every call."""

    def __init__(self, request):
        self.reads = request.get("reads") or {}
        self.live = {k: copy.deepcopy(v) for k, v in (request.get("triggers") or {}).items()}
        self.scripts = request.get("trigger_scripts") or {}
        self.list_errors = request.get("trigger_list_errors") or {}
        self.pending = set()
        self.page = 0
        self.calls = []

    @staticmethod
    def respond(response):
        if "error" in response:
            raise RuntimeError(response["error"])
        return copy.deepcopy(response["ok"])

    def script(self, tid):
        return self.scripts.get(tid) or {}

    def api(self, argv):
        self.calls.append({"tool": "api", "argv": list(argv)})
        head = tuple(argv[:2])
        if head == ("autopilot", "list"):
            return self.respond(self.reads["autopilots"])
        if head == ("issue", "list"):
            page, self.page = self.page, self.page + 1
            return self.respond(self.reads["backlog_pages"][page])
        if head == ("project", "resource"):
            return self.respond(self.reads["resources"][argv[3]])
        if head == ("autopilot", "trigger-list"):
            return self.trigger_list(argv[2])
        if head == ("autopilot", "trigger-update"):
            return self.trigger_update(argv)
        raise AssertionError(argv)

    def gh(self, argv):
        self.calls.append({"tool": "gh", "argv": list(argv)})
        owner, author = argv[argv.index("--owner") + 1], argv[argv.index("--author") + 1]
        return self.respond(self.reads["dependency_searches"][owner][author])

    def trigger_list(self, aid):
        if aid in self.list_errors:
            raise RuntimeError(str(self.list_errors[aid]))
        live = self.live[aid]
        for trigger in live:
            tid = trigger["id"]
            if tid in self.pending and isinstance(self.script(tid).get("readback_error"), str):
                self.pending.discard(tid)
                raise RuntimeError(self.script(tid)["readback_error"])
        view = []
        for trigger in list(live):
            tid = trigger["id"]
            if tid in self.pending:
                self.pending.discard(tid)
                script = self.script(tid)
                if truthy(script.get("readback_missing")):
                    live.remove(trigger)
                    continue
                shown = dict(trigger)
                for source, target in (("readback_cron_expression", "cron_expression"),
                                       ("readback_timezone", "timezone")):
                    if source in script:
                        shown[target] = script[source]
                view.append(copy.deepcopy(shown))
            else:
                view.append(copy.deepcopy(trigger))
        return {"triggers": view}

    def trigger_update(self, argv):
        aid, tid, flag = argv[2], argv[3], argv[4]
        cron = "--cron" in argv
        script = self.script(tid)
        message = script.get("cron_update_error" if cron else "update_error")
        if isinstance(message, str):
            raise RuntimeError(message)
        trigger = next(t for t in self.live[aid] if t["id"] == tid)
        if truthy(script.get("update_applies", True)):
            trigger["enabled"] = flag == "--enabled=true"
        if not cron:
            self.pending.add(tid)
        return copy.deepcopy(trigger)


def make_gate(module, request):
    fake = Fake(request)
    state = copy.deepcopy(request.get("state") or {})
    gated = state.get("gated") or {}
    if list(gated) != sorted(gated):
        raise AssertionError("fixture gated keys must already be sorted: the crate iterates in key order")
    gate = module.IntakeGate(
        fake.api,
        fake.gh,
        copy.deepcopy(request.get("cfg") or {}),
        state,
        datetime.fromisoformat(request["now"]),
        maintenance=copy.deepcopy(request.get("maintenance")) or None,
    )
    return fake, gate, state


def why_open_scenario(request):
    """Express a direct `why_open` question as a one-intake pass the gate decides."""
    project, key = request["project_id"], request.get("key", "")
    repos, deps, backlog = request.get("repos"), request.get("dependency_repos"), request.get("backlog")
    resources = {"error": "repos unreadable"} if repos is None else {
        "ok": [{"resource_type": "github_repo", "resource_ref": {"url": f"https://github.com/{n}"}} for n in repos]}
    owners = sorted({n.split("/")[0] for n in repos or []})
    prs = [{"repository": {"nameWithOwner": n}} for n in deps or []]
    return {
        "op": "run",
        "apply": False,
        "now": NOW,
        "cfg": CFG,
        "state": {"gated": {"ap-q": {"title": "V2 intake - " + key, "triggers": []}}},
        "maintenance": request.get("maintenance"),
        "reads": {
            "autopilots": {"ok": {"autopilots": [
                {"id": "ap-q", "title": "V2 intake - " + key, "status": "active", "project_id": project}]}},
            "backlog_pages": [{"error": "backlog unreadable"} if backlog is None else
                              {"ok": {"issues": [{"project_id": project, "assignee_type": None}
                                                 for _ in range(1) if project in backlog], "has_more": False}}],
            "resources": {project: resources},
            "dependency_searches": {o: {"app/dependabot": {"error": "gh unreadable"} if deps is None else {"ok": prs}}
                                    for o in owners},
        },
        "triggers": {"ap-q": []},
    }


def execute(module, request):
    op = request["op"]
    if op == "repo_name":
        return module.repo_name(request["url"])
    if op == "rows":
        return module.rows(request["value"], request["key"])
    if op == "why_open":
        out = execute(module, why_open_scenario(request))
        opened = out["result"]["opened"]
        return opened[0]["reason"] if opened else None
    fake, gate, state = make_gate(module, request)
    if op == "filter_intakes":
        return gate.intakes()
    if op == "backlog_projects":
        projects = gate.backlog_projects()
        return {"projects": None if projects is None else sorted(projects), "calls": fake.calls}
    if op == "project_repos":
        repos = gate.project_repos(request["project_id"])
        return {"repos": repos, "state": state, "calls": fake.calls}
    if op == "dependency_repos":
        repos = gate.dependency_repos(set(request["owners"]))
        return {"repos": None if repos is None else sorted(repos), "calls": fake.calls}
    if op == "run":
        result = gate.run(apply=request["apply"])
        return {"result": result, "state": state, "triggers": fake.live, "calls": fake.calls}
    raise RuntimeError(f"unknown op: {op}")


# ---- synthetic scenarios ----------------------------------------------------------


def trig(tid, cron="31 1,5,7,15 * * *", enabled=True, kind="schedule", tz="Asia/Tokyo"):
    return {"id": tid, "kind": kind, "cron_expression": cron, "timezone": tz, "enabled": enabled, "label": None}


def ap(aid, title, project, status="active"):
    return {"id": aid, "title": title, "status": status, "project_id": project}


def issue(project, assignee=None):
    return {"project_id": project, "assignee_type": assignee}


def ok(value):
    return {"ok": value}


def err(message):
    return {"error": message}


def repo_resource(owner_repo):
    return {"resource_type": "github_repo", "resource_ref": {"url": f"https://github.com/{owner_repo}"}}


def world(**over):
    """The vault test's FakeMultica as one request."""
    request = {
        "op": "run",
        "apply": True,
        "now": NOW,
        "cfg": CFG,
        "state": {},
        "maintenance": None,
        "reads": {
            "autopilots": ok({"autopilots": [
                ap("ap-a", "V2 intake - pi-a", "p-a"),
                ap("ap-b", "V2 intake - pi-b", "p-b"),
                ap("ap-ops", "V2 intake - vault", "p-ops"),
                ap("ap-x", "Schedule - something else", "p-a"),
            ]}),
            "backlog_pages": [ok({"issues": [], "has_more": False})],
            "resources": {
                "p-a": ok([repo_resource("eiei114/pi-a")]),
                "p-b": ok([repo_resource("eiei114/pi-b")]),
                "p-ops": ok([]),
            },
            "dependency_searches": {"eiei114": {"app/dependabot": ok([])}},
        },
        "triggers": {
            "ap-a": [trig("t-a1"), trig("t-a2", enabled=False)],
            "ap-b": [trig("t-b1")],
            "ap-ops": [trig("t-o1")],
            "ap-x": [trig("t-x1")],
        },
        "trigger_scripts": {},
        "trigger_list_errors": {},
    }
    for key, value in over.items():
        request[key] = value
    return request


def with_backlog(request, *issues_):
    request["reads"]["backlog_pages"] = [ok({"issues": list(issues_), "has_more": False})]
    return request


def with_prs(request, *names):
    request["reads"]["dependency_searches"] = {
        "eiei114": {"app/dependabot": ok([{"repository": {"nameWithOwner": n}} for n in names])}}
    return request


def next_pass(module, first, **over):
    """A second pass over the first pass's final state and trigger snapshot."""
    out = execute(module, first)
    request = copy.deepcopy(first)
    request["state"] = out["state"]
    request["triggers"] = out["triggers"]
    request["trigger_scripts"] = {}
    request["trigger_list_errors"] = {}
    for key, value in over.items():
        request[key] = value
    return request


def scenarios(module):
    out = {}

    def add(name, request):
        out[name] = request

    # --- the vault's 14 cases ---
    add("run-empty-project-disables-only-enabled-schedule-triggers",
        with_backlog(world(), issue("p-b")))
    add("run-member-assigned-backlog-does-not-open",
        with_backlog(world(), issue("p-a", "member")))
    add("run-open-dependency-pr-keeps-oss-project-open", with_prs(world(), "eiei114/pi-a"))
    policy = {"schema_version": 1, "project_key_prefix": "pi-", "dependabot_weekly": {"enabled": True}}
    add("run-weekly-lane-ignores-dependency-prs-but-not-backlog",
        with_prs(with_backlog(world(maintenance=policy), issue("p-b")), "eiei114/pi-a", "eiei114/pi-b"))
    closed = world()
    add("run-reopened-project-gets-back-exactly-the-gated-triggers",
        next_pass(module, closed, reads=with_backlog(copy.deepcopy(closed), issue("p-a"))["reads"]))
    add("run-steady-state-makes-no-writes", next_pass(module, closed))
    add("run-dry-run-writes-nothing", world(apply=False))
    add("run-unreadable-backlog-reopens-everything-and-closes-nothing",
        next_pass(module, closed, reads={**closed["reads"], "backlog_pages": [err("boom issue list")]}))
    add("run-github-failure-opens-repo-projects-but-gates-ops-by-backlog",
        next_pass(module, closed, reads={**closed["reads"], "dependency_searches": {
            "eiei114": {"app/dependabot": err("gh down")}}}))
    add("run-unreadable-autopilot-list-changes-nothing",
        next_pass(module, closed, reads={**closed["reads"], "autopilots": err("boom autopilot list")}))
    add("run-disabled-policy-releases-everything",
        next_pass(module, closed, cfg={**CFG, "enabled": False}))
    paused = copy.deepcopy(closed["reads"])
    paused["autopilots"]["ok"]["autopilots"][0]["status"] = "paused"
    add("run-paused-intake-gets-its-triggers-back", next_pass(module, closed, reads=paused))
    renamed = copy.deepcopy(closed["reads"])
    renamed["autopilots"]["ok"]["autopilots"][0]["title"] = "Renamed - pi-a"
    add("run-renamed-intake-gets-its-triggers-back", next_pass(module, closed, reads=renamed))
    add("run-failed-disable-is-remembered",
        world(trigger_scripts={"t-a1": {"readback_error": "timeout"}}))
    for name, url in {
        "https-mixed-case": "https://github.com/eiei114/Pi-Lingua",
        "dot-git-suffix": "https://github.com/Gareji-AI/rbxoc.git",
        "non-github": "https://example.com/x",
        "ssh": "git@github.com:Owner/Repo.git",
        "trailing-slash": "https://github.com/owner/repo/",
        "dot-git-and-slash": "https://github.com/owner/repo.git/",
        "upper-dot-git": "https://github.com/Owner/Repo.GIT",
        "surrounding-whitespace": "  https://github.com/owner/repo \n",
        "query-string": "https://github.com/owner/repo?tab=readme",
        "fragment": "https://github.com/owner/repo#readme",
        "extra-path": "https://github.com/owner/repo/issues",
        "owner-only": "https://github.com/owner",
        "empty": "",
        "uppercase-host": "HTTPS://GITHUB.COM/Owner/Repo",
        "dotted-repo-name": "https://github.com/owner/repo.name",
        "second-host-occurrence": "https://example.com/github.com/owner/repo",
        "inner-space": "https://github.com/owner/re po",
    }.items():
        add(f"repo_name-{name}", {"op": "repo_name", "url": url})
    add("repo_name-null", {"op": "repo_name", "url": None})
    add("repo_name-number", {"op": "repo_name", "url": 5})

    # --- rows ---
    for name, value in {
        "dict-with-key": {"autopilots": [{"id": 1}, "x", None, {"id": 2}]},
        "bare-list": [{"id": 1}, 3, {"id": 2}],
        "missing-key": {"other": [{"id": 1}]},
        "null-value": None,
        "null-under-key": {"autopilots": None},
        "string": "abc",
    }.items():
        add(f"rows-{name}", {"op": "rows", "value": value, "key": "autopilots"})

    # --- title-prefix filtering ---
    add("filter_intakes-prefix-and-project", {
        "op": "filter_intakes", "now": NOW, "cfg": CFG,
        "reads": {"autopilots": ok({"autopilots": [
            ap("a1", "V2 intake - one", "p1"),
            ap("a2", "v2 intake - lowercase", "p2"),
            ap("a3", "V2 intake - no project", None),
            ap("a4", "V2 intake - empty project", ""),
            {"id": "a5", "status": "active", "project_id": "p5"},
            ap("a6", "Prefix V2 intake - inside", "p6"),
            ap("a7", "V2 intake - ", "p7"),
        ]})}})
    add("filter_intakes-custom-prefix", {
        "op": "filter_intakes", "now": NOW, "cfg": {**CFG, "title_prefix": "Gate: "},
        "reads": {"autopilots": ok([ap("a1", "Gate: x", "p1"), ap("a2", "V2 intake - y", "p2")])}})

    # --- backlog selection and pagination ---
    def pages(*items):
        return {"op": "backlog_projects", "now": NOW, "cfg": CFG, "reads": {"backlog_pages": list(items)}}

    add("backlog_projects-one-page", pages(ok({"issues": [
        issue("p1"), issue("p2", "member"), issue("p3", "agent"), issue(None), issue("p1", "agent")],
        "has_more": False})))
    add("backlog_projects-two-pages", pages(
        ok({"issues": [issue("p1"), issue("p2")], "has_more": True}),
        ok({"issues": [issue("p3")], "has_more": False})))
    add("backlog_projects-three-pages", pages(
        ok({"issues": [issue("p1")], "has_more": True}),
        ok({"issues": [issue("p2"), issue("p9", "member")], "has_more": True}),
        ok({"issues": [issue("p4")], "has_more": False})))
    add("backlog_projects-read-error-on-second-page", pages(
        ok({"issues": [issue("p1")], "has_more": True}), err("page two failed")))
    add("backlog_projects-first-page-error", pages(err("page one failed")))
    add("backlog_projects-empty-page-with-more-stops", pages(ok({"issues": [], "has_more": True})))
    add("backlog_projects-bare-list-page", pages(ok([issue("p1"), issue("p2", "member")])))

    # --- repo cache ---
    def repos_op(project="p-a", cache=None, resource=None, hours=None):
        cfg = dict(CFG)
        if hours is not None:
            cfg["repo_cache_hours"] = hours
        state = {} if cache is None else {"repos": {project: cache}}
        return {"op": "project_repos", "project_id": project, "now": NOW, "cfg": cfg, "state": state,
                "reads": {"resources": {project: resource if resource is not None else ok([
                    repo_resource("Eiei114/Pi-A"), repo_resource("eiei114/pi-a.git"), repo_resource("eiei114/pi-c"),
                    {"resource_type": "docs", "resource_ref": {"url": "https://github.com/x/y"}},
                    {"resource_type": "github_repo", "resource_ref": {"url": "https://example.com/x"}},
                    {"resource_type": "github_repo", "resource_ref": None},
                    {"resource_type": "github_repo"}])}}}

    add("project_repos-no-cache-normalises-dedupes-and-sorts", repos_op())
    add("project_repos-fresh-cache-skips-the-read", repos_op(cache={"at": "2026-12-05T02:00:00+00:00", "repos": ["cached/repo"]}))
    add("project_repos-expired-cache-reads-again", repos_op(cache={"at": "2026-12-04T09:59:59+00:00", "repos": ["old/repo"]}))
    add("project_repos-cache-exactly-at-ttl-reads-again", repos_op(cache={"at": "2026-12-04T10:00:00+00:00", "repos": ["old/repo"]}))
    add("project_repos-fresh-cache-in-another-timezone", repos_op(cache={"at": "2026-12-05T11:00:00+09:00", "repos": ["cached/repo"]}))
    add("project_repos-fresh-cache-with-fraction-and-z", repos_op(cache={"at": "2026-12-05T09:30:00.250000Z", "repos": ["cached/repo"]}))
    add("project_repos-invalid-cache-timestamp", repos_op(cache={"at": "yesterday", "repos": ["old/repo"]}))
    add("project_repos-naive-cache-timestamp", repos_op(cache={"at": "2026-12-05T09:00:00", "repos": ["old/repo"]}))
    add("project_repos-cache-without-repos", repos_op(cache={"at": "2026-12-05T09:00:00+00:00"}))
    add("project_repos-cache-without-at", repos_op(cache={"repos": ["old/repo"]}))
    add("project_repos-cache-not-an-object", repos_op(cache="oops"))
    add("project_repos-future-cache-is-fresh", repos_op(cache={"at": "2026-12-06T10:00:00+00:00", "repos": ["future/repo"]}))
    add("project_repos-short-ttl-expires", repos_op(cache={"at": "2026-12-05T08:00:00+00:00", "repos": ["old/repo"]}, hours=1))
    add("project_repos-fractional-ttl", repos_op(cache={"at": "2026-12-05T09:40:00+00:00", "repos": ["cached/repo"]}, hours=0.5))
    add("project_repos-zero-ttl-never-caches", repos_op(cache={"at": "2026-12-05T10:00:00+00:00", "repos": ["x/y"]}, hours=0))
    add("project_repos-read-error-leaves-cache-alone", repos_op(
        cache={"at": "2026-12-01T00:00:00+00:00", "repos": ["old/repo"]}, resource=err("resource list failed")))
    add("project_repos-resources-wrapped-in-object", repos_op(resource=ok({"resources": [repo_resource("a/b")]})))

    # --- dependency searches ---
    def deps_op(owners, searches, authors=None):
        cfg = dict(CFG)
        if authors is not None:
            cfg["dependency_pr_authors"] = authors
        return {"op": "dependency_repos", "owners": owners, "now": NOW, "cfg": cfg,
                "reads": {"dependency_searches": searches}}

    def pr(name):
        return {"repository": {"nameWithOwner": name}}

    add("dependency_repos-two-owners-lowercased", deps_op(["owner-b", "owner-a"], {
        "owner-a": {"app/dependabot": ok([pr("Owner-A/Repo-One"), pr("owner-a/repo-one")])},
        "owner-b": {"app/dependabot": ok([pr("owner-b/Repo-Two")])}}))
    add("dependency_repos-two-authors", deps_op(["o"], {"o": {
        "app/dependabot": ok([pr("o/one")]), "app/renovate": ok([pr("o/two")])}},
        authors=["app/dependabot", "app/renovate"]))
    add("dependency_repos-failed-search-makes-the-set-unreadable", deps_op(["o1", "o2"], {
        "o1": {"app/dependabot": ok([pr("o1/a")])}, "o2": {"app/dependabot": err("gh down")}}))
    add("dependency_repos-second-author-failure-stops-searching", deps_op(["o1", "o2"], {
        "o1": {"app/dependabot": ok([pr("o1/a")]), "app/renovate": err("gh down")},
        "o2": {"app/dependabot": ok([]), "app/renovate": ok([])}}, authors=["app/dependabot", "app/renovate"]))
    add("dependency_repos-ignores-malformed-entries", deps_op(["o"], {"o": {"app/dependabot": ok([
        None, {}, {"repository": None}, {"repository": {}}, {"repository": {"nameWithOwner": ""}},
        pr("o/kept"), {"repository": {"nameWithOwner": None}}])}}))
    add("dependency_repos-non-list-payload", deps_op(["o"], {"o": {"app/dependabot": ok({"items": []})}}))
    add("dependency_repos-no-authors", deps_op(["o"], {}, authors=[]))
    add("dependency_repos-no-owners", deps_op([], {}))

    # --- why_open: every reason and the exact check order ---
    def why(**kw):
        return {"op": "why_open", "project_id": "p", "key": "pi-a", "backlog": [], "repos": ["o/r"],
                "dependency_repos": [], "maintenance": None, **kw}

    weekly = {"schema_version": 1, "project_key_prefix": "pi-", "dependabot_weekly": {"enabled": True}}
    add("why_open-backlog-unreadable-wins", why(backlog=None, repos=None, dependency_repos=None))
    add("why_open-backlog", why(backlog=["p"], repos=None))
    add("why_open-backlog-beats-weekly-lane", why(backlog=["p"], maintenance=weekly))
    add("why_open-weekly-lane-closes-before-repo-check", why(maintenance=weekly, repos=None, dependency_repos=["o/r"]))
    add("why_open-weekly-lane-other-key-is-not-exempt", why(maintenance=weekly, key="vault", dependency_repos=["o/r"]))
    add("why_open-weekly-lane-disabled", why(maintenance={**weekly, "dependabot_weekly": {"enabled": False}},
                                             dependency_repos=["o/r"]))
    add("why_open-repo-unreadable", why(repos=None, dependency_repos=[]))
    add("why_open-dependency-unreadable", why(dependency_repos=None))
    add("why_open-repos-empty-ignore-unreadable-dependencies", why(repos=[], dependency_repos=None))
    add("why_open-dependency-pr", why(dependency_repos=["o/r"]))
    add("why_open-dependency-pr-other-repo", why(dependency_repos=["o/other"]))
    add("why_open-closed", why())
    add("why_open-closed-no-repos", why(repos=[]))

    # --- ordering and filtering over one pass ---
    shuffled = world()
    shuffled["reads"]["autopilots"] = ok({"autopilots": [
        ap("ap-z", "V2 intake - zeta", "p-z"),
        ap("ap-a", "V2 intake - alpha", "p-a"),
        ap("ap-m", "V2 intake - mu", "p-m"),
        ap("ap-b", "V2 intake - alpha", "p-b"),
    ]})
    shuffled["reads"]["resources"] = {p: ok([]) for p in ("p-z", "p-a", "p-m", "p-b")}
    shuffled["reads"]["dependency_searches"] = {}
    shuffled["triggers"] = {k: [trig("t-" + k)] for k in ("ap-z", "ap-a", "ap-m", "ap-b")}
    add("run-multiple-active-intakes-sorted-by-title", shuffled)
    add("run-duplicate-autopilot-id-keeps-first-position-last-value", world(reads={**world()["reads"], "autopilots": ok({
        "autopilots": [ap("ap-a", "V2 intake - pi-a", "p-a"), ap("ap-b", "V2 intake - pi-b", "p-b"),
                       ap("ap-a", "V2 intake - pi-a again", "p-a")]})}))
    add("run-non-schedule-and-disabled-triggers-are-never-touched", world(triggers={
        "ap-a": [trig("t-hook", kind="webhook"), trig("t-off", enabled=False), trig("t-on"), trig("t-api", kind="api")],
        "ap-b": [trig("t-b1")], "ap-ops": [trig("t-o1", enabled=False)], "ap-x": []}))
    add("run-no-enabled-schedule-trigger-reports-none", world(triggers={
        "ap-a": [trig("t-off", enabled=False)], "ap-b": [], "ap-ops": [trig("t-hook", kind="webhook")], "ap-x": []}))
    add("run-intake-sharing-a-project-reads-resources-twice", world(reads={**world()["reads"], "autopilots": ok({
        "autopilots": [ap("ap-a", "V2 intake - pi-a", "p-a"), ap("ap-c", "V2 intake - pi-a copy", "p-a")]}),
        "resources": {"p-a": err("resource list failed")}},
        triggers={"ap-a": [trig("t-a1")], "ap-c": [trig("t-c1")]}))
    add("run-repo-read-error-opens-that-project-only", world(reads={**world()["reads"], "resources": {
        "p-a": err("resource list failed"), "p-b": ok([repo_resource("eiei114/pi-b")]), "p-ops": ok([])}},
        state={"gated": {"ap-a": {"project_id": "p-a", "title": "V2 intake - pi-a", "since": "2026-12-04T00:00:00+00:00",
                                  "triggers": [trig("t-a1", enabled=False)]}}},
        triggers={"ap-a": [trig("t-a1", enabled=False)], "ap-b": [trig("t-b1")], "ap-ops": [trig("t-o1")], "ap-x": []}))
    add("run-fresh-repo-cache-skips-resource-reads", world(
        state={"repos": {"p-a": {"at": "2026-12-05T09:00:00+00:00", "repos": ["eiei114/pi-a"]},
                         "p-b": {"at": "2026-12-05T09:00:00+00:00", "repos": ["eiei114/pi-b"]}}},
        reads={**world()["reads"], "resources": {"p-ops": ok([])}}))
    add("run-expired-repo-cache-is-replaced", world(
        state={"repos": {"p-a": {"at": "2026-12-01T09:00:00+00:00", "repos": ["old/repo"]}}}))
    add("run-invalid-repo-cache-is-ignored", world(
        state={"repos": {"p-a": {"at": "not a time", "repos": ["old/repo"]},
                         "p-b": {"at": "2026-12-05T09:00:00", "repos": ["old/repo"]}}}))
    add("run-backlog-pagination-keeps-project-open", world(reads={**world()["reads"], "backlog_pages": [
        ok({"issues": [issue("p-x")] * 3, "has_more": True}),
        ok({"issues": [issue("p-a")], "has_more": False})]}))
    add("run-backlog-second-page-error-fails-open", next_pass(module, closed, reads={**closed["reads"], "backlog_pages": [
        ok({"issues": [issue("p-x")], "has_more": True}), err("page two failed")]}))
    add("run-dependency-pr-on-another-owner", world(
        reads={**world()["reads"], "resources": {
            "p-a": ok([repo_resource("eiei114/pi-a")]), "p-b": ok([repo_resource("Other-Org/Repo-B")]),
            "p-ops": ok([])},
            "dependency_searches": {
                "eiei114": {"app/dependabot": ok([])},
                "other-org": {"app/dependabot": ok([pr("Other-Org/Repo-B")])}}}))

    # --- non-active and unknown gated autopilots ---
    gated_entry = {"project_id": "p-gone", "title": "V2 intake - gone", "since": "2026-12-01T00:00:00+00:00",
                   "triggers": [trig("t-g1", enabled=False), trig("t-g2", cron="0 9 * * *", enabled=False)]}
    gone = world(state={"gated": {"ap-gone": gated_entry}},
                 triggers={**world()["triggers"], "ap-gone": [trig("t-g1", enabled=False),
                                                             trig("t-g2", cron="0 9 * * *", enabled=False)]})
    add("run-gated-autopilot-missing-from-list-is-released", gone)
    add("run-gated-non-active-release-dry-run", {**copy.deepcopy(gone), "apply": False})
    add("run-gated-release-when-trigger-listing-fails", {**copy.deepcopy(gone), "trigger_list_errors": {
        "ap-gone": "trigger list failed"}})
    add("run-disabled-policy-dry-run-reports-would-release", next_pass(module, closed, cfg={**CFG, "enabled": False}, apply=False))
    add("run-disabled-policy-with-nothing-gated", world(cfg={**CFG, "enabled": False}))
    add("run-disabled-policy-error-is-recorded-but-ok-stays-true",
        {**next_pass(module, closed, cfg={**CFG, "enabled": False}), "trigger_list_errors": {"ap-a": "listing failed"}})
    add("run-reopen-dry-run-keeps-state", next_pass(
        module, closed, apply=False, reads=with_backlog(copy.deepcopy(closed), issue("p-a"))["reads"]))

    # --- release edge cases ---
    held = {"project_id": "p-a", "title": "V2 intake - pi-a", "since": "2026-12-04T00:00:00+00:00", "triggers": [
        trig("t-1", enabled=False), trig("t-2", cron="0 9 * * *", enabled=False), trig("t-3", enabled=False),
        trig("t-4", enabled=False), {"label": "no id"}]}

    def release_world(**over):
        request = with_backlog(world(
            state={"gated": {"ap-a": copy.deepcopy(held)}},
            triggers={"ap-a": [trig("t-1", enabled=False), trig("t-2", cron="0 9 * * *", enabled=True),
                               trig("t-4", enabled=False)],
                      "ap-b": [trig("t-b1")], "ap-ops": [trig("t-o1")], "ap-x": []}), issue("p-a"), issue("p-b"), issue("p-ops"))
        for key, value in over.items():
            request[key] = value
        return request

    add("run-release-skips-deleted-and-already-enabled-triggers", release_world())
    add("run-release-budget-exhaustion-leaves-the-rest-held", release_world(cfg={**CFG, "max_changes_per_run": 1}))
    add("run-release-zero-budget-leaves-everything-held", release_world(cfg={**CFG, "max_changes_per_run": 0}))
    add("run-release-partial-when-update-raises", release_world(trigger_scripts={"t-1": {"update_error": "update failed"}}))
    add("run-release-partial-when-readback-raises", release_world(trigger_scripts={"t-1": {"readback_error": "readback failed"}}))
    add("run-release-partial-when-readback-shows-still-disabled", release_world(trigger_scripts={"t-1": {"update_applies": False}}))
    add("run-release-readback-trigger-gone-counts-as-released", release_world(trigger_scripts={"t-1": {"readback_missing": True}}))
    add("run-release-restores-schedule-when-readback-drifts", release_world(trigger_scripts={
        "t-1": {"readback_cron_expression": "* * * * *"}}))
    add("run-release-schedule-restore-failure-stays-held", release_world(trigger_scripts={
        "t-1": {"readback_timezone": "UTC", "cron_update_error": "restore failed"}}))
    add("run-release-uses-held-schedule-over-live", release_world(triggers={
        "ap-a": [trig("t-1", cron="1 1 * * *", enabled=False), trig("t-2", enabled=False), trig("t-4", enabled=False)],
        "ap-b": [trig("t-b1")], "ap-ops": [trig("t-o1")], "ap-x": []}))
    add("run-release-everything-gone-pops-the-entry", release_world(triggers={
        "ap-a": [], "ap-b": [trig("t-b1")], "ap-ops": [trig("t-o1")], "ap-x": []}))
    add("run-release-entry-without-triggers-key", release_world(state={"gated": {"ap-a": {"title": "V2 intake - pi-a"}}}))

    # --- close edge cases ---
    many = world(triggers={"ap-a": [trig("t-1"), trig("t-2"), trig("t-3")], "ap-b": [trig("t-b1"), trig("t-b2")],
                           "ap-ops": [trig("t-o1")], "ap-x": []})
    add("run-close-budget-stops-mid-autopilot", {**copy.deepcopy(many), "cfg": {**CFG, "max_changes_per_run": 2}})
    add("run-close-budget-shared-across-autopilots", {**copy.deepcopy(many), "cfg": {**CFG, "max_changes_per_run": 4}})
    add("run-close-zero-budget-records-nothing", {**copy.deepcopy(many), "cfg": {**CFG, "max_changes_per_run": 0}})
    add("run-close-budget-counts-only-successful-updates", {**copy.deepcopy(many), "cfg": {**CFG, "max_changes_per_run": 2},
        "trigger_scripts": {"t-1": {"update_error": "update failed"}}})
    add("run-close-update-raises-and-trigger-stays-remembered", world(trigger_scripts={"t-a1": {"update_error": "update failed"}}))
    add("run-close-readback-mismatch-forgets-the-trigger", world(trigger_scripts={"t-a1": {"update_applies": False}}))
    add("run-close-readback-trigger-gone-forgets-the-trigger", world(trigger_scripts={"t-a1": {"readback_missing": True}}))
    add("run-close-restores-schedule-when-readback-drifts", world(trigger_scripts={
        "t-a1": {"readback_cron_expression": "5 5 * * *", "readback_timezone": "UTC"}}))
    add("run-close-schedule-restore-failure-keeps-the-trigger-remembered", world(trigger_scripts={
        "t-a1": {"readback_cron_expression": "5 5 * * *", "cron_update_error": "restore failed"}}))
    add("run-close-trigger-listing-fails", world(trigger_list_errors={"ap-a": "trigger list failed"}))
    add("run-close-error-message-is-cut-at-200-characters", world(trigger_list_errors={
        "ap-a": "x" * 150 + "0123456789" * 10 + "TAIL"}))
    add("run-close-error-message-multibyte-cut", world(trigger_list_errors={"ap-a": "\u3042" * 250}))
    add("run-autopilot-list-error-message-is-cut-at-200-characters", world(reads={**world()["reads"], "autopilots": err(
        "y" * 120 + "0123456789" * 10 + "TAIL")}))
    add("run-autopilot-list-error-message-exactly-200", world(reads={**world()["reads"], "autopilots": err("z" * 200)}))
    add("run-close-first-error-does-not-stop-other-projects", world(trigger_list_errors={"ap-a": "listing failed"}))
    add("run-close-dry-run-lists-would-close-triggers", world(apply=False, triggers={
        "ap-a": [trig("t-1"), trig("t-2"), trig("t-3", enabled=False)], "ap-b": [trig("t-b1")],
        "ap-ops": [trig("t-o1")], "ap-x": []}))
    add("run-gate-state-keeps-unknown-keys", world(state={"note": {"keep": True}, "gated": {}, "repos": {}}))
    add("run-no-intakes-at-all", world(reads={**world()["reads"], "autopilots": ok({"autopilots": [
        ap("ap-x", "Schedule - something else", "p-a")]})}))
    add("run-offset-timezone-now", world(now="2026-12-05T19:00:00+09:00"))
    add("run-now-with-microseconds", world(now="2026-12-05T10:00:00.123456+00:00"))

    return out


def write_json(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
                    encoding="utf-8", newline="\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("source", nargs="?", type=Path, default=SCRIPTS / "intake-gate.py",
                        help="path to the vault's intake-gate.py")
    parser.add_argument("--write-inputs", action="store_true", help="rebuild the synthetic inputs first")
    args = parser.parse_args()
    module = load_module(args.source.resolve().parent)
    if args.write_inputs:
        for name, request in sorted(scenarios(module).items()):
            write_json(TESTDATA / f"{name}.input.json", request)
            print(f"wrote {name}.input.json")
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        output = execute(module, request)
        name = input_path.name.removesuffix(".input.json")
        write_json(TESTDATA / f"{name}.expected.json", output)
        print(f"generated {name}.expected.json")


if __name__ == "__main__":
    main()
