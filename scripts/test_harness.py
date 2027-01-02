"""Tests for harness.py. Nothing here reaches git, GitHub or cargo: both ways out are replaced.

python3 -m unittest discover scripts
"""

import json
import pathlib
import subprocess
import tempfile
import types
import unittest
from unittest import mock

import harness

HEAD, MAIN = "a" * 40, "b" * 40
GREEN = [{"conclusion": "success"}] * harness.CI_JOBS


class HarnessTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = pathlib.Path(folder.name)
        self.binary = self.folder / "blitz"
        self.binary.write_bytes(b"first build")
        self.did, self.dirty, self.ci = [], "", "success"
        self.jobs, self.tags, self.untested = GREEN, "", ""
        self.pull = {"headRefOid": HEAD, "isDraft": False, "state": "OPEN",
                     "mergeable": "MERGEABLE", "baseRefName": "main"}
        for name, value in {
            "RECORDS": self.folder, "BINARY": self.binary, "output": self.output,
            "run": lambda *command: self.did.append(command) or True,
            "contains": lambda commit, older: True,
        }.items():
            patch = mock.patch.object(harness, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        for target in (mock.patch("builtins.print"), mock.patch("time.sleep"),
                       mock.patch.object(subprocess, "run", side_effect=AssertionError("left the test"))):
            target.start()
            self.addCleanup(target.stop)

    def output(self, *command):
        answers = {
            ("git", "status"): self.dirty, ("git", "fetch"): "",
            ("git", "rev-parse"): MAIN if "origin/main" in command else HEAD,
            ("git", "rev-list"): f"{MAIN} {'c' * 40} {HEAD}", ("git", "diff"): self.untested,
            ("git", "ls-remote"): self.tags, ("gh", "pr"): json.dumps(self.pull),
            ("gh", "run"): json.dumps({"jobs": self.jobs}) if "view" in command else json.dumps(
                [{"databaseId": 1, "status": "completed", "conclusion": self.ci}]),
        }
        return answers[command[:2]]

    def pass_all(self, *but, commit=HEAD):
        record = {gate: {"passed": gate not in but, "details": None, "at": ""} for gate in harness.GATES}
        (self.folder / f"{commit}.json").write_text(json.dumps(record))

    def merge(self):
        return harness.merge(types.SimpleNamespace(number=1))

    def release(self, tag="v1.2.3"):
        return harness.release(types.SimpleNamespace(tag=tag))

    def measure(self, result, **changes):
        options = {"binary": str(self.binary), "runs": harness.RUNS, "wait": harness.WAIT, **changes}
        with mock.patch.object(harness, "memory", side_effect=[result]):
            harness.step("memory", types.SimpleNamespace(**options))
        return harness.record_of(HEAD).get("memory", {}).get("passed")

    def refuses(self, action):
        self.assertFalse(action())
        self.assertEqual(self.did, [])

    def test_merges_exactly_the_commit_that_passed(self):
        self.pass_all()
        self.assertTrue(self.merge())
        self.assertEqual(len(self.did), 1)
        self.assertEqual(self.did[0][-2:], ("--match-head-commit", HEAD))

    def test_every_gate_can_stop_a_merge_and_a_release(self):
        for gate in harness.GATES:
            self.pass_all(gate)
            self.refuses(self.merge)
            self.refuses(self.release)

    def test_merge_needs_an_open_up_to_date_pull_request(self):
        self.pass_all()
        for change in ({"isDraft": True}, {"state": "MERGED"}, {"mergeable": "CONFLICTING"},
                       {"mergeable": "UNKNOWN"}, {"baseRefName": "other"}):
            with mock.patch.dict(self.pull, change):
                self.refuses(self.merge)
        with mock.patch.object(harness, "contains", lambda commit, older: False):
            self.refuses(self.merge)

    def test_github_has_to_pass_with_all_jobs(self):
        self.pass_all()
        self.jobs = GREEN[1:] + [{"conclusion": "skipped"}]
        self.refuses(self.merge)
        self.jobs, self.ci = GREEN, "failure"
        self.refuses(self.merge)
        self.refuses(self.release)

    def test_release_needs_tested_files_and_a_new_tag(self):
        self.pass_all()
        self.untested = "crates/a.rs"
        self.refuses(self.release)
        self.untested, self.tags = "", "x refs/tags/v1.2.3"
        self.refuses(self.release)
        self.tags = ""
        self.assertTrue(self.release())
        self.assertEqual(self.did, [("git", "push", "origin", f"{MAIN}:refs/tags/v1.2.3")])
        with self.assertRaises(SystemExit):
            self.release("latest")

    def test_main_can_be_released_with_results_of_its_own(self):
        self.untested = "crates/a.rs"
        self.pass_all(commit=MAIN)
        self.assertTrue(self.release())

    def test_merge_waits_until_github_knows(self):
        self.pass_all()
        answers = [{**self.pull, "mergeable": "UNKNOWN"}, self.pull]
        with mock.patch.object(harness, "output", side_effect=lambda *command: json.dumps(
                answers.pop(0)) if command[:2] == ("gh", "pr") else self.output(*command)):
            self.assertTrue(self.merge())

    def test_memory_counts_only_for_the_build_of_this_commit(self):
        self.assertIsNone(self.measure((True, {})))
        harness.step("build", types.SimpleNamespace())
        self.assertIsNone(self.measure((True, {}), runs=1))
        self.assertIsNone(self.measure((True, {}), wait=0))
        self.assertIsNone(self.measure((True, {}), binary=__file__))
        self.assertTrue(self.measure((True, {})))
        self.binary.write_bytes(b"another build")
        self.assertIn("not from this commit", harness.obstacle_to_recording(
            HEAD, types.SimpleNamespace(binary=self.binary, runs=harness.RUNS, wait=harness.WAIT)))

    def test_a_crash_replaces_an_older_pass(self):
        harness.step("build", types.SimpleNamespace())
        self.assertTrue(self.measure((True, {})))
        for error in (RuntimeError("Blitz stopped"), ValueError("broken limits")):
            self.assertTrue(self.measure((True, {})))
            self.assertIs(self.measure(error), False)

    def test_uncommitted_changes_are_not_recorded(self):
        self.dirty = " M file"
        harness.step("build", types.SimpleNamespace())
        self.assertEqual(harness.record_of(HEAD), {})

        def put_away(_):
            self.dirty = ""
            return True, None

        with mock.patch.object(harness, "build", put_away):
            harness.step("build", types.SimpleNamespace())
        self.assertEqual(harness.record_of(HEAD), {})


if __name__ == "__main__":
    unittest.main()
