# Harness

`scripts/harness.py` takes a change from a commit to a release. Each result belongs to one commit, so a new commit starts again. Results are in `target/harness/`, on this computer only.

| Step | Command | Who |
|---|---|---|
| Format, lint, tests | `scripts/harness.py check` | `blitz-tester` |
| Release build | `scripts/harness.py build` | `blitz-tester` |
| What web pages can do | `scripts/harness.py page` | `blitz-tester` |
| Memory limits | `scripts/harness.py memory` | `blitz-memory` |
| Code review | `scripts/harness.py review pass "..."` | `blitz-reviewer` |
| Merge | `scripts/harness.py merge 14` | the owner |
| Release | `scripts/harness.py release v0.2.0` | the owner |

`verify` runs the first four, and `status` shows what is missing. `merge` refuses a pull request unless all five passed for its newest commit, and GitHub's checks did too. The branch also has to contain the newest `main`. `release` asks the same of the branch that was merged last. `page` and `memory` only count for the release build that the `build` step made from that commit. The script trusts the results on this computer. It is a guard against mistakes, not against someone who wants to get around it, and the merge button on GitHub does not ask it.

The agents are in `.claude/agents`. In Claude Code, ask for them by name: "use blitz-tester on this branch".

- **`expected.json`** is what `page.html` should find in Blitz. `false` is a known gap: video, audio and WebGL do not work yet. A gap that closes fails the step too, so that it is written down.
- **`budgets.json`** has the memory limits in MB. They are for a release build on macOS, and a debug build on GitHub's Linux. The new tab uses much less when its window has no focus, so its limit is for a window that has.

GitHub runs `page` and `memory` on Linux for every pull request. Windows is built and tested there, but no window is opened: its runners have no graphics driver for Blitz. Try the `blitz-windows-x86_64` download by hand before a release.
