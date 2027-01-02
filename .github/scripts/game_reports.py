#!/usr/bin/env python3
"""Move game reports from GitHub issues to the compatibility list on the site.

  game_reports.py list                      Show the open reports and what each needs
  game_reports.py add ISSUE [--title NAME]  Add a report of a working game to the list
                  [--rename OLD=NEW ...]    The same for the games of a batch report
  game_reports.py sync                      Hide games with a newer open report of problems
  game_reports.py render                    Write the pages of the list from the data
  game_reports.py check                     Fail if data, pages and issue forms disagree

Issues are written by anyone. Only fixed fields are taken from them: the system, result
and performance must be one of the choices in the form, the version must look like one,
and the name may only have characters that are harmless in HTML, markdown and templates.
Text from the free fields is never printed or stored; `list` only says if it is there.

A maintainer can report many games that work equally well in one issue: the headings of the
form, with "### Games" and a line "- Name" for each game in place of "### Game". Games with
problems always get a report each.
"""
import argparse
import json
import pathlib
import re
import subprocess
import sys
import unicodedata

ROOT = pathlib.Path(__file__).resolve().parents[2]
DATA = ROOT / "docs/game-reports.json"
LIST = ROOT / "docs/src/compatibility"
OS_PAGE = "operating-systems.md"  # In the same folder, written by os_reports.py
SYSTEM_PAGES = ROOT / "docs/src/user/systems"
FORMS = ROOT / ".github/ISSUE_TEMPLATE"
REPO = "Hexagon/hemulator"
LABEL = "game report"
NEW_REPORT = f"https://github.com/{REPO}/issues/new?template=game_report.yml"
BEGIN = "<!-- game reports: written by .github/scripts/game_reports.py -->"
END = "<!-- end of game reports -->"

# In the order of the list, with the page about each. The names are those in the issue forms.
SYSTEMS = {
    "NES": "nes",
    "SNES": "snes",
    "Nintendo 64": "n64",
    "Game Boy": "game-boy",
    "Game Boy Color": "game-boy",
    "Game Boy Advance": "gba",
    "Nintendo DS": "nintendo-ds",
    "Game & Watch": "game-and-watch",
    "Master System": "sms",
    "Game Gear": "sms",
    "SG-1000 / SC-3000": "sg-1000",
    "Mega Drive / Genesis": "mega-drive",
    "Saturn": "saturn",
    "Atari 2600": "atari-2600",
    "Atari 5200": "atari-5200",
    "Atari 7800": "atari-7800",
    "Atari 400/800, XL and XE": "atari-800",
    "PlayStation": "playstation",
    "PC Engine / TurboGrafx-16": "pc-engine",
    "ColecoVision": "colecovision",
    "Commodore 64": "c64",
    "MSX / MSX2": "msx",
    "PC (DOS and Windows)": "pc",
    "PC (64-bit)": "pc-64-bit",
    "CHIP-8": "chip-8",
}
WORKS = "Works, no problems noticed"
RESULTS = [WORKS, "Works, but with problems", "Does not work"]
GOOD_SPEEDS = ["Full speed", "Small slowdowns"]
MAINTAINERS = {"OWNER", "MEMBER", "COLLABORATOR"}
MAX_BATCH = 100
SPEEDS = GOOD_SPEEDS + ["Too slow to play", "Cannot tell, it does not start"]
VERSION = re.compile(r"(?<![\w.])v?(\d+\.\d+\.\d+(?:-\d+)?)(?![\w.])")
COMMIT = re.compile(r"[0-9a-f]{7,40}")
# What people write instead of leaving the field empty
NOTHING = {"", "no response", "none", "no", "nothing", "n/a", "na", "-"}


class Invalid(Exception):
    pass


def clean_title(text):
    text = unicodedata.normalize("NFC", text).replace("\u2019", "'").replace("\u2013", "-")
    text = " ".join(text.split())
    if not 1 <= len(text) <= 80:
        raise Invalid("the name is empty or longer than 80 characters")
    if not all(c in " -':!?.,&+()/*" or unicodedata.category(c)[0] in "LN" for c in text):
        raise Invalid("the name has characters that are not allowed")
    if not any(c.isalnum() for c in text):
        raise Invalid("the name has no letters or digits")
    if "//" in text or re.search(r"www\.|\w\.[a-z]{2,}", text):
        raise Invalid("the name looks like a link")
    return text


def clean_version(text):
    text = text.strip()
    if match := VERSION.search(text):
        return match[1]
    if COMMIT.fullmatch(text.lower()):
        return text.lower()[:7]
    raise Invalid("the version is not a version number or commit")


def choice(text, choices, name):
    if text not in choices:
        raise Invalid(f"{name} is not one of the choices in the form")
    return text


def fields(body):
    """The answers in an issue made from the form, by heading.

    The first of two equal headings counts: the free fields are last in the form, so text
    in them cannot replace an answer.
    """
    parts = re.split(r"^### (.+?)[ \t]*$", body.replace("\r\n", "\n"), flags=re.M)
    result = {}
    for heading, text in zip(parts[1::2], parts[2::2]):
        result.setdefault(heading, text.strip())
    return result


def is_empty(text):
    return text.strip().strip("_.!").lower() in NOTHING


def read_titles(issue, answers):
    if "Games" not in answers:
        return [clean_title(answers.get("Game", ""))]
    if issue.get("author_association") not in MAINTAINERS:
        raise Invalid("only maintainers can report several games in one issue")
    lines = [line.strip() for line in answers["Games"].splitlines() if line.strip()]
    if not 1 <= len(lines) <= MAX_BATCH:
        raise Invalid(f"a batch has 1 to {MAX_BATCH} games")
    titles = []
    for number, line in enumerate(lines, 1):
        try:
            if not line.startswith("- "):
                raise Invalid("the line does not start with '- '")
            titles.append(clean_title(line[2:]))
        except Invalid as e:
            raise Invalid(f"game {number} of {len(lines)}: {e}") from None
    if len({title_key(t) for t in titles}) != len(titles):
        raise Invalid("a game is in the batch twice")
    return titles


def read_report(issue):
    """The checked fields of an issue. Raises Invalid if one is not usable."""
    answers = fields(issue.get("body") or "")
    get = lambda name: answers.get(name, "")
    report = {
        "system": choice(get("System"), SYSTEMS, "the system"),
        "titles": read_titles(issue, answers),
        "result": choice(get("Does it work?"), RESULTS, "the result"),
        "speed": choice(get("Performance"), SPEEDS, "the performance"),
        "version": clean_version(get("Hemulator version")),
        "describes_problems": not is_empty(get("Problems")),
    }
    report["good"] = (
        report["result"] == WORKS
        and report["speed"] in GOOD_SPEEDS
        and not report["describes_problems"]
    )
    return report


def gh(path):
    run = subprocess.run(["gh", "api", path], capture_output=True, text=True)
    if run.returncode:
        sys.exit(f"gh api {path}: {run.stderr.strip()}")
    return json.loads(run.stdout)


def is_report(issue, label=LABEL):
    return "pull_request" not in issue and any(l["name"] == label for l in issue["labels"])


def list_pages():
    return {path for path in LIST.glob("*.md") if path.name != OS_PAGE}


def title_key(title):
    return "".join(c for c in title.casefold() if c.isalnum())


def key(entry):
    return entry["system"], title_key(entry["title"])


def load():
    return json.loads(DATA.read_text(encoding="utf-8"))


def save(entries):
    order = list(SYSTEMS)
    entries.sort(key=lambda e: (order.index(e["system"]), e["title"].casefold()))
    DATA.write_text(json.dumps(entries, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    wanted = pages(entries)
    for path in list_pages() - set(wanted):
        path.unlink()
    for path, text in wanted.items():
        path.write_text(text, encoding="utf-8")


def is_release(version):
    return "." in version  # Otherwise a commit


def replaces(number, version, entry):
    """If a report's result goes before the one in the list.

    That of a released version goes before that of a commit, else the newest does.
    """
    if is_release(version) != is_release(entry["version"]):
        return is_release(version)
    return number > max(entry["reports"])


def add(entries, number, report):
    """Add the games of a report. One that is there already keeps all its issue numbers."""
    if any(number in e["reports"] for e in entries):
        raise Invalid(f"#{number} is in the list already")
    known = {key(e): e for e in entries}
    for title in report["titles"]:
        new = {"system": report["system"], "title": title, "speed": report["speed"],
               "version": report["version"], "reports": [number]}
        entry = known.get(key(new))
        if entry is None:
            entries.append(new)
            continue
        if number > entry.get("problem", number):
            del entry["problem"]
        if replaces(number, report["version"], entry):
            entry.update(speed=report["speed"], version=report["version"])
        entry["reports"] = sorted(entry["reports"] + [number])


def sync(entries, reports):
    """Mark the games that have a newer open report of problems, which hides them.

    `reports` has the number and the checked fields of the open reports. A game is shown
    again when its report is closed. Returns what changed.
    """
    newest = {}
    for number, report in reports:
        if not report["good"]:
            for title in report["titles"]:
                name = report["system"], title_key(title)
                newest[name] = max(number, newest.get(name, 0))
    changes = []
    for entry in entries:
        old, new = entry.pop("problem", None), newest.get(key(entry), 0)
        if new > max(entry["reports"]):
            entry["problem"] = new
        if entry.get("problem") != old:
            what = f"hidden, see #{new}" if "problem" in entry else "shown again"
            changes.append(f"{entry['title']} ({entry['system']}): {what}")
    return changes


def rename(report, renames):
    """Correct the spelling of names, given as OLD=NEW."""
    for text in renames:
        old, separator, new = text.partition("=")
        if not separator or old not in report["titles"]:
            raise Invalid(f"no game in the report for {text!r}")
        report["titles"][report["titles"].index(old)] = clean_title(new)
    if len({title_key(t) for t in report["titles"]}) != len(report["titles"]):
        raise Invalid("two games have the same name")


def slug(system):
    """The name of the system's page in the compatibility list."""
    return {"Game Boy Color": "game-boy-color", "Game Gear": "game-gear"}.get(
        system, SYSTEMS[system])


def overview(entries):
    out = ["| System | Working games | More |",
           "|--------|---------------|------|"]
    for system, page in SYSTEMS.items():
        count = sum(e["system"] == system for e in entries)
        name = f"**[{system}]({slug(system)}.md)**" if count else system
        out.append(f"| {name} | {count or 'No reports yet'} | "
                   f"[About the emulation](../user/systems/{page}.md) |")
    return "\n".join(out)


def system_page(system, order, entries):
    rows = []
    for e in entries:
        title = e["title"].replace("*", r"\*")
        links = ", ".join(f"[#{n}](https://github.com/{REPO}/issues/{n})" for n in e["reports"])
        rows.append(f"| {title} | {e['speed']} | {e['version']} | {links} |")
    more = (f" Which versions of DOS, Windows and Linux run is on the page about "
            f"[operating systems]({OS_PAGE})." if slug(system) == "pc" else "")
    return f"""---
title: "{system}"
seo_title: "{system} Game Compatibility | Hemulator"
description: "{system} games and programs that players have reported as working in Hemulator, with performance and tested version."
parent: "Game Compatibility"
nav_order: {order}
edit_url: ""
---

<!-- Written by .github/scripts/game_reports.py. Do not edit. -->

# {system} Game Compatibility

These work according to the people who played them. A game that is not here may work just as well: **[report how it runs]({NEW_REPORT})**.

What is emulated, and what is missing, is on the page [about the emulation](../user/systems/{SYSTEMS[system]}.md).{more}

<div class="game-list">

| Game | Performance | Tested version | Reports |
|------|-------------|----------------|---------|
{chr(10).join(rows)}

</div>
"""


def pages(entries):
    """What the files of the list should contain, by path."""
    entries = [e for e in entries if "problem" not in e]
    head, rest = (LIST / "index.md").read_text(encoding="utf-8").split(BEGIN)
    _, tail = rest.split(END)
    result = {LIST / "index.md": f"{head}{BEGIN}\n\n{overview(entries)}\n\n{END}{tail}"}
    for order, system in enumerate(SYSTEMS, 1):
        if games := [e for e in entries if e["system"] == system]:
            result[LIST / f"{slug(system)}.md"] = system_page(system, order, games)
    return result


def check():
    entries = load()
    seen = set()
    systems = {}
    for e in entries:
        if set(e) - {"problem"} != {"system", "title", "speed", "version", "reports"}:
            raise Invalid(f"wrong fields: {e}")
        choice(e["system"], SYSTEMS, "the system")
        choice(e["speed"], GOOD_SPEEDS, "the performance")
        if clean_title(e["title"]) != e["title"] or clean_version(e["version"]) != e["version"]:
            raise Invalid(f"name or version is not in its clean form: {e}")
        if key(e) in seen:
            raise Invalid(f"in the list twice: {e['title']}")
        seen.add(key(e))
        if not e["reports"] or not all(type(n) is int and n > 0 for n in e["reports"]):
            raise Invalid(f"no valid issue numbers: {e['title']}")
        if e["reports"] != sorted(set(e["reports"])):
            raise Invalid(f"issue numbers are repeated or not in order: {e['title']}")
        problem = e.get("problem")
        if problem is not None and not (type(problem) is int and problem > max(e["reports"])):
            raise Invalid(f"the report of problems is not the newest: {e['title']}")
        for n in e["reports"]:  # A batch report has many games, but of one system
            if systems.setdefault(n, e["system"]) != e["system"]:
                raise Invalid(f"#{n} is used for more than one system")
    if {p: p.read_text(encoding="utf-8") for p in list_pages()} != pages(entries):
        raise Invalid(f"the pages do not match {DATA.name}: run game_reports.py render")
    form = (FORMS / "game_report.yml").read_text(encoding="utf-8")
    options = re.findall(r"^        - (.+)$", form[form.index("options:"):], flags=re.M)
    expected = list(SYSTEMS) + RESULTS + SPEEDS
    if options[: len(expected)] != expected:
        raise Invalid("the choices in game_report.yml are not those in game_reports.py")
    for name in ("bug_report.yml", "feature_request.yml"):
        text = (FORMS / name).read_text(encoding="utf-8")
        if missing := [s for s in SYSTEMS if f"        - {s}\n" not in text]:
            raise Invalid(f"{name} lacks {', '.join(missing)}")
    for system, page in SYSTEMS.items():
        if not (SYSTEM_PAGES / f"{page}.md").exists():
            raise Invalid(f"{system} has no page")
    if len({slug(s) for s in SYSTEMS}) != len(SYSTEMS):
        raise Invalid("two systems have the same page in the list")
    print(f"{len(entries)} games, all in order")


def open_issues(label):
    page = 1
    while True:
        issues = gh(f"repos/{REPO}/issues?labels={label.replace(' ', '%20')}"
                    f"&state=open&per_page=100&page={page}")
        yield from (i for i in issues if is_report(i, label))
        if len(issues) < 100:
            return
        page += 1


def list_issues(label, read, listed):
    """Print the open issues with the label, one JSON object on each line."""
    for issue in open_issues(label):
        row = {"issue": issue["number"], "by": issue["user"]["login"],
               "created": issue["created_at"], "listed": issue["number"] in listed}
        try:
            row |= read(issue)
        except Invalid as e:
            row |= {"good": False, "unusable": str(e)}
        print(json.dumps(row, ensure_ascii=False))


def usable_reports():
    for issue in open_issues(LABEL):
        try:
            yield issue["number"], read_report(issue)
        except Invalid:
            pass


def main():
    parser = argparse.ArgumentParser(description="Game reports for the compatibility list")
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("list", "sync", "render", "check"):
        sub.add_parser(name)
    adder = sub.add_parser("add")
    adder.add_argument("issue", type=int)
    adder.add_argument("--title", help="the name with its spelling corrected")
    adder.add_argument("--rename", action="append", default=[], metavar="OLD=NEW",
                       help="correct the spelling of one name in a batch report")
    args = parser.parse_args()
    try:
        if args.command == "list":
            list_issues(LABEL, read_report, {n for e in load() for n in e["reports"]})
        elif args.command == "sync":
            entries = load()
            changes = sync(entries, usable_reports())
            save(entries)
            print("\n".join(changes) or "No changes")
        elif args.command == "render":
            save(load())
        elif args.command == "check":
            check()
        else:
            issue = gh(f"repos/{REPO}/issues/{args.issue}")
            if not is_report(issue):
                raise Invalid(f"#{args.issue} is not a game report")
            report = read_report(issue)
            if not report["good"]:
                raise Invalid(f"#{args.issue} is not a report of a working game")
            if args.title:
                if len(report["titles"]) != 1:
                    raise Invalid("--title is for one game; use --rename OLD=NEW")
                report["titles"] = [clean_title(args.title)]
            rename(report, args.rename)
            entries = load()
            add(entries, args.issue, report)
            save(entries)
            print(f"Added #{args.issue} ({report['system']}): {'; '.join(report['titles'])}")
    except Invalid as e:
        sys.exit(f"error: {e}")


if __name__ == "__main__":
    main()
