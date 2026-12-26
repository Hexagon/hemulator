#!/usr/bin/env python3
"""Check that a change only adds to crates/frontend/gui/tests/packages/.

Usage: check_packages.py <commit to compare with>
"""

import subprocess
import sys

FOLDER = "crates/frontend/gui/tests/packages"


def git_diff(*arguments):
    command = ["git", "diff", "--no-renames", *arguments, sys.argv[1], "--", FOLDER]
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


problems = []
for line in git_diff("--numstat").splitlines():
    _, removed, name = line.split("\t")
    # A binary file has "-" for both counts, and may only be new.
    if removed not in ("0", "-"):
        problems.append(f"{name}: {removed} lines are changed or removed")
for line in git_diff("--name-status").splitlines():
    status, name = line.split("\t")
    if status == "D" or (status != "A" and name.endswith(".hemupack")):
        problems.append(f"{name}: samples are never changed or removed")

if problems:
    print("Projects and packages from earlier versions have to work forever.")
    print("See 'Project and Package Format' in AGENTS.md.")
    print("\n".join(problems))
    sys.exit(1)
