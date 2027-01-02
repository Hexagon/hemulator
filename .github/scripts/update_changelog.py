#!/usr/bin/env python3
"""Prepend a release section to CHANGELOG.md.

Usage: update_changelog.py CHANGELOG.md <tag> <YYYY-MM-DD> <notes.md>

Only regular releases get a section. A pre-release, such as v0.0.40-1, changes
nothing: its changes are in the notes of the regular release that follows it.

Idempotent: if a section for <tag> already exists, nothing is changed.
"""
import pathlib
import re
import sys

HEADER = (
    "# Changelog\n\n"
    "All notable changes to Hemulator are documented here. "
    "This file is updated automatically by the release workflow.\n\n"
    "Only regular releases are listed. The changes of a pre-release are listed "
    "under the regular release that follows it.\n"
)


def main() -> int:
    changelog_path, tag, date, notes_path = sys.argv[1:5]
    if not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
        print(f"{tag} is not a regular release, {changelog_path} is not changed")
        return 0

    changelog = pathlib.Path(changelog_path)
    notes = pathlib.Path(notes_path).read_text(encoding="utf-8").strip()

    existing = changelog.read_text(encoding="utf-8") if changelog.exists() else HEADER
    heading = f"## [{tag}]"
    if any(line.startswith(heading) for line in existing.splitlines()):
        print(f"{tag} already present in {changelog_path}")
        return 0

    # Shift headings in the generated notes so the top level becomes ###,
    # nesting them under the "## [tag]" release heading.
    lines = [line.rstrip() for line in notes.splitlines()]
    levels = [len(l) - len(l.lstrip("#")) for l in lines if l.startswith("#")]
    shift = 3 - min(levels) if levels else 0
    if shift > 0:
        lines = ["#" * shift + l if l.startswith("#") else l for l in lines]
    # Collapse runs of blank lines.
    lines = [l for i, l in enumerate(lines) if l or (i > 0 and lines[i - 1])]
    body = "\n".join(lines) if lines else "_No changes listed._"

    url = f"https://github.com/Hexagon/hemulator/releases/tag/{tag}"
    section = f"{heading}({url}) - {date}\n\n{body}\n"

    # Insert after the header (everything before the first release section).
    marker = "\n## ["
    idx = existing.find(marker)
    if idx == -1:
        new = existing.rstrip("\n") + "\n\n" + section
    else:
        new = existing[: idx + 1] + section + "\n" + existing[idx + 1 :]
    changelog.write_text(new, encoding="utf-8")
    print(f"Added {tag} to {changelog_path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
