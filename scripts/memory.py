#!/usr/bin/env python3
"""Measure how much memory Blitz uses on a fixed set of pages (macOS and Linux).

The number is what Activity Monitor calls Memory (on Linux, the proportional set size), added over all of Blitz's processes. Every run
starts a new browser with an empty profile and one tab, one browser at a time: a covered window
frees memory and would look better than it is. Pages are live, so compare builds measured in the
same hour, and look at the page yourself to see that it was drawn right.

    cargo build --release -p blitz-app
    scripts/memory.py                              # all pages, 3 runs each
    scripts/memory.py --save before.json           # keep the numbers
    scripts/memory.py --compare before.json        # show what changed
    scripts/memory.py --runs 1 https://example.com # one page, one run
"""

import argparse
import contextlib
import ctypes
import json
import os
import pathlib
import shutil
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
NEW_TAB = "about:newtab"
PAGES = [
    NEW_TAB,
    "https://example.com",
    "https://en.wikipedia.org/wiki/Web_browser",
    "https://github.com/servo/servo",
    "https://www.bbc.com/news",
]


class ResourceUsage(ctypes.Structure):
    """`rusage_info_v4` from <sys/resource.h>, up to the field we need."""

    _fields_ = [
        ("uuid", ctypes.c_uint8 * 16),
        ("before", ctypes.c_uint64 * 7),
        ("footprint", ctypes.c_uint64),
        ("after", ctypes.c_uint64 * 64),  # More than the rest of the structure.
    ]


def footprint(pid):
    if sys.platform == "linux":
        for line in pathlib.Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
            if line.startswith("Pss:"):
                return int(line.split()[1]) * 1024
        raise RuntimeError(f"could not read the memory of process {pid}")
    usage = ResourceUsage()
    libproc = ctypes.CDLL("/usr/lib/libproc.dylib")
    if libproc.proc_pid_rusage(pid, 4, ctypes.byref(usage)) != 0:
        raise RuntimeError(f"could not read the memory of process {pid}")
    return usage.footprint


def family(root):
    """The process and everything it started."""
    listing = subprocess.run(["ps", "-axo", "pid=,ppid="], capture_output=True, text=True, check=True)
    children = {}
    for line in listing.stdout.splitlines():
        pid, parent = map(int, line.split())
        children.setdefault(parent, []).append(pid)
    found, todo = [], [root]
    while todo:
        pid = todo.pop()
        found.append(pid)
        todo += children.get(pid, [])
    return found


@contextlib.contextmanager
def browser_on(binary, page):
    """Run a new browser with an empty profile on one page. Gives the process and its log file."""
    profile = pathlib.Path(tempfile.mkdtemp(prefix="blitz-memory-"))
    try:
        if page != NEW_TAB:
            # The page is opened the way a restored session is.
            session = sqlite3.connect(profile / "blitz.db")
            session.execute(
                "CREATE TABLE session_tabs (position INTEGER PRIMARY KEY, url TEXT NOT NULL,"
                " title TEXT NOT NULL, pinned INTEGER NOT NULL DEFAULT 0,"
                " scroll_y REAL NOT NULL DEFAULT 0.0, history_entries TEXT NOT NULL DEFAULT '',"
                " history_index INTEGER NOT NULL DEFAULT 0)"
            )
            session.execute(
                "INSERT INTO session_tabs (position, url, title, history_entries)"
                " VALUES (0, ?, 'Page', ?)",
                (page, page),
            )
            session.commit()
            session.close()
        with open(profile / "log", "w") as log:
            browser = subprocess.Popen(
                [binary], env={**os.environ, "BLITZ_PROFILE": str(profile)},
                stdout=log, stderr=log,
            )
        try:
            yield browser, profile / "log"
        finally:
            browser.terminate()
            try:
                browser.wait(10)
            except subprocess.TimeoutExpired:
                browser.kill()
                browser.wait()
    finally:
        shutil.rmtree(profile, ignore_errors=True)


def measure(binary, page, wait):
    """Open the page in a new browser and return the megabytes used after `wait` seconds."""
    with browser_on(binary, page) as (browser, log):
        time.sleep(wait)
        if browser.poll() is not None:
            raise RuntimeError(f"Blitz stopped on {page}:\n{log.read_text()[-2000:]}")
        return sum(footprint(pid) for pid in family(browser.pid)) / 2**20


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("pages", nargs="*", default=PAGES)
    parser.add_argument("--binary", default=str(ROOT / "target/release/blitz"))
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--wait", type=float, default=25, help="seconds before measuring")
    parser.add_argument("--save", help="write the numbers to this file")
    parser.add_argument("--compare", help="numbers saved earlier")
    options = parser.parse_args()
    if sys.platform not in ("darwin", "linux"):
        sys.exit("error: this only works on macOS and Linux")
    if not pathlib.Path(options.binary).is_file():
        sys.exit(f"error: {options.binary} is missing; build it first")

    before = json.loads(pathlib.Path(options.compare).read_text()) if options.compare else {}
    results = {}
    print(f"{'Page':<44}{'Middle':>8}{'Lowest':>8}{'Highest':>9}{'Before':>8}{'Change':>8}   MB")
    for page in options.pages:
        runs = [measure(options.binary, page, options.wait) for _ in range(options.runs)]
        results[page] = [round(run, 1) for run in runs]
        middle = statistics.median(runs)
        line = f"{page[:43]:<44}{middle:>8.0f}{min(runs):>8.0f}{max(runs):>9.0f}"
        if page in before:
            old = statistics.median(before[page])
            line += f"{old:>8.0f}{middle - old:>+8.0f}"
        print(line, flush=True)
    if options.save:
        pathlib.Path(options.save).write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
