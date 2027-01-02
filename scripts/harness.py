#!/usr/bin/env python3
"""Test, measure, review, merge and release Blitz, each step only after the ones before it passed.

Results belong to one commit and are kept in target/harness/<commit>.json. A new commit, or a change
that is not committed, has to pass again.

    scripts/harness.py check               # format, lint, tests, smoke check (scripts/check.sh)
    scripts/harness.py build               # release build
    scripts/harness.py page                # what web pages can do, against harness/expected.json
    scripts/harness.py memory              # memory, against the limits in harness/budgets.json
    scripts/harness.py verify              # all of the above
    scripts/harness.py review pass "..."   # write down the verdict of a code review (or: fail)
    scripts/harness.py status              # what this commit has passed
    scripts/harness.py merge 14            # merge a pull request that passed everything
    scripts/harness.py release v0.2.0      # tag main, which makes GitHub publish a release

merge and release change what other people get. Run them only when the owner asks for it.
"""

import argparse
import http.server
import json
import pathlib
import re
import statistics
import subprocess
import sys
import threading
import time

from memory import NEW_TAB, ROOT, browser_on, measure

HARNESS = ROOT / "harness"
RECORDS = ROOT / "target/harness"
GATES = ["check", "build", "page", "memory", "review"]
CI_JOBS = 3  # How many jobs .github/workflows/ci.yml runs. Fewer means that some did not start.


def output(*command):
    return subprocess.run(command, cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()


def run(*command):
    print("==>", " ".join(command), flush=True)
    return subprocess.run(command, cwd=ROOT).returncode == 0


def clean():
    return not output("git", "status", "--porcelain")


def record_of(commit):
    path = RECORDS / f"{commit}.json"
    return json.loads(path.read_text()) if path.is_file() else {}


def save(gate, commit, passed, details):
    """Keep a result, unless the files are not those of the commit."""
    print(f"{gate}: {'passed' if passed else 'FAILED'}", flush=True)
    if commit != output("git", "rev-parse", "HEAD") or not clean():
        print("  not recorded: there are changes that are not committed")
        return
    RECORDS.mkdir(parents=True, exist_ok=True)
    record = record_of(commit)
    record[gate] = {"passed": passed, "details": details, "at": time.strftime("%F %T")}
    (RECORDS / f"{commit}.json").write_text(json.dumps(record, indent=2) + "\n")


class Site:
    """Serves harness/page.html on a free port, and waits for what the page finds out."""

    def __enter__(self):
        self.results, self.arrived = None, threading.Event()
        site = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def answer(self, body, kind):
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                if self.path == "/ping":
                    self.answer(b"pong", "text/plain")
                else:
                    self.answer((HARNESS / "page.html").read_bytes(), "text/html; charset=utf-8")

            def do_POST(self):
                site.results = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                self.answer(b"", "text/plain")
                site.arrived.set()

            def log_message(self, *_):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_port}/"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        return self

    def __exit__(self, *_):
        self.server.shutdown()
        self.server.server_close()


def check(_):
    return run("./scripts/check.sh"), None


def build(_):
    return run("cargo", "build", "--release", "--locked", "-p", "blitz-app"), None


def page(options):
    with Site() as site, browser_on(options.binary, site.url) as (browser, log):
        deadline = time.time() + 60
        while not site.arrived.wait(0.5):
            if browser.poll() is not None or time.time() > deadline:
                print("the page never answered; Blitz said:\n" + log.read_text()[-2000:])
                return False, "no answer"
    expected = json.loads((HARNESS / "expected.json").read_text())
    passed = True
    for name in sorted(expected.keys() | site.results.keys()):
        found, wanted = site.results.get(name), expected.get(name)
        note = "" if found == wanted else "   <-- expected " + ("yes" if wanted else "no")
        passed &= found == wanted
        print(f"  {name:<16}{'yes' if found else 'no'}{note}")
    if not passed:
        print("  Fix what broke. If a feature is new, or gone on purpose, change harness/expected.json.")
    return passed, site.results


def memory(options):
    system = {"darwin": "macos", "linux": "linux"}.get(sys.platform)
    if system is None:
        sys.exit("error: memory can only be measured on macOS and Linux")
    limits = json.loads((HARNESS / "budgets.json").read_text())[system]
    found, passed = {}, True
    with Site() as site:
        for name, address in (("new tab", NEW_TAB), ("test page", site.url)):
            runs = [measure(options.binary, address, options.wait) for _ in range(options.runs)]
            found[name] = [round(run) for run in runs]
            middle = statistics.median(runs)
            passed &= middle <= limits[name]
            print(f"  {name:<10}{middle:>5.0f} MB, limit {limits[name]} MB, runs {found[name]}", flush=True)
    return passed, found


def verify(options):
    for gate in ("check", "build", "page", "memory"):
        if not step(gate, options):
            return False
    return True


def step(gate, options):
    commit = output("git", "rev-parse", "HEAD")
    passed, details = {"check": check, "build": build, "page": page, "memory": memory}[gate](options)
    save(gate, commit, passed, details)
    return passed


def review(options):
    if not clean():
        sys.exit("error: commit first; a review is about one commit")
    save("review", output("git", "rev-parse", "HEAD"), options.verdict == "pass", options.summary)
    return True


def missing(commit):
    record = record_of(commit)
    return [gate for gate in GATES if not record.get(gate, {}).get("passed")]


def status(_):
    commit = output("git", "rev-parse", "HEAD")
    record = record_of(commit)
    print(output("git", "log", "-1", "--format=%h %s"), "" if clean() else "(plus changes that are not committed)")
    for gate in GATES:
        result = record.get(gate)
        state = "not run" if result is None else "passed" if result["passed"] else "FAILED"
        print(f"  {gate:<8}{state:<9}{result['at'] if result else ''}")
    return True


def ci_problem(commit):
    """What keeps GitHub's checks of this commit from counting as passed, or None."""
    runs = json.loads(output("gh", "run", "list", "--workflow", "ci.yml", "--commit", commit,
                             "--json", "databaseId,status,conclusion"))
    if not runs:
        return "GitHub has not checked this commit"
    newest = max(runs, key=lambda run: run["databaseId"])
    if newest["status"] != "completed":
        return "GitHub is still checking this commit"
    if newest["conclusion"] != "success":
        return f"GitHub's checks ended with: {newest['conclusion']}"
    jobs = json.loads(output("gh", "run", "view", str(newest["databaseId"]), "--json", "jobs"))["jobs"]
    return None if len(jobs) >= CI_JOBS else "some of GitHub's jobs did not run"


def merge(options):
    pull = json.loads(output("gh", "pr", "view", str(options.number), "--json",
                             "headRefOid,isDraft,state,mergeable,baseRefName"))
    commit = pull["headRefOid"]
    problems = [f"{gate} has not passed for {commit[:7]}" for gate in missing(commit)]
    if pull["state"] != "OPEN" or pull["isDraft"]:
        problems.append("the pull request is a draft, or not open")
    if pull["baseRefName"] != "main" or pull["mergeable"] != "MERGEABLE":
        problems.append("the pull request cannot be merged into main as it is")
    if problem := ci_problem(commit):
        problems.append(problem)
    if problems:
        print("Not merged:\n  " + "\n  ".join(problems))
        return False
    return run("gh", "pr", "merge", str(options.number), "--merge", "--match-head-commit", commit)


def release(options):
    if not re.fullmatch(r"v\d+\.\d+\.\d+(-[\w.]+)?", options.tag):
        sys.exit("error: a tag looks like v1.2.3")
    output("git", "fetch", "origin", "main", "--tags")
    commit = output("git", "rev-parse", "origin/main")
    problem = ci_problem(commit)
    if output("git", "tag", "--list", options.tag):
        problem = f"{options.tag} exists already"
    if problem:
        print("Not released:", problem)
        return False
    if not (run("git", "tag", options.tag, commit) and run("git", "push", "origin", options.tag)):
        return False
    print(f"GitHub now builds Windows and Linux. For macOS: git checkout {options.tag} &&"
          f" ./scripts/release-macos.sh {options.tag}")
    return True


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    steps = parser.add_subparsers(dest="step", required=True, metavar="step")
    for name in ("check", "build", "page", "memory", "verify", "status"):
        command = steps.add_parser(name)
        if name in ("page", "memory", "verify"):
            command.add_argument("--binary", default=str(ROOT / "target/release/blitz"))
            command.add_argument("--runs", type=int, default=3)
            command.add_argument("--wait", type=float, default=15, help="seconds before measuring")
    command = steps.add_parser("review")
    command.add_argument("verdict", choices=["pass", "fail"])
    command.add_argument("summary")
    steps.add_parser("merge").add_argument("number", type=int)
    steps.add_parser("release").add_argument("tag")
    options = parser.parse_args()
    if "binary" in options and options.step != "verify" and not pathlib.Path(options.binary).is_file():
        sys.exit(f"error: {options.binary} is missing; build it first")
    others = {"verify": verify, "status": status, "review": review, "merge": merge, "release": release}
    action = others.get(options.step)
    sys.exit(0 if (action(options) if action else step(options.step, options)) else 1)


if __name__ == "__main__":
    main()
