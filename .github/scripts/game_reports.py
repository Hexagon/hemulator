#!/usr/bin/env python3
"""Move game reports from GitHub issues to the compatibility list on the site.

  game_reports.py list                      Show the open reports and what each needs
  game_reports.py add ISSUE [--title NAME]  Add a report of a working game to the list
  game_reports.py render                    Write the tables of the page from the data
  game_reports.py check                     Fail if data, page and issue forms disagree

Issues are written by anyone. Only fixed fields are taken from them: the system, result
and performance must be one of the choices in the form, the version must look like one,
and the name may only have characters that mean nothing in HTML, markdown or templates.
Text from the free fields is never printed or stored; `list` only says if it is there.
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
PAGE = ROOT / "docs/src/user/compatibility.md"
FORMS = ROOT / ".github/ISSUE_TEMPLATE"
REPO = "Hexagon/hemulator"
LABEL = "game report"
BEGIN = "<!-- game reports: written by .github/scripts/game_reports.py -->"
END = "<!-- end of game reports -->"

# In the order of the page. The names are those in the issue forms.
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
    "ColecoVision": "colecovision",
    "Commodore 64": "c64",
    "MSX / MSX2": "msx",
    "PC (DOS and Windows)": "pc",
    "CHIP-8": "chip-8",
}
WORKS = "Works, no problems noticed"
RESULTS = [WORKS, "Works, but with problems", "Does not work"]
GOOD_SPEEDS = ["Full speed", "Small slowdowns"]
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
    if not all(c in " -':!?.,&+()/" or unicodedata.category(c)[0] in "LN" for c in text):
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


def read_report(issue):
    """The checked fields of an issue. Raises Invalid if one is not usable."""
    answers = fields(issue.get("body") or "")
    get = lambda name: answers.get(name, "")
    report = {
        "system": choice(get("System"), SYSTEMS, "the system"),
        "title": clean_title(get("Game")),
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


def is_report(issue):
    return "pull_request" not in issue and any(l["name"] == LABEL for l in issue["labels"])


def key(entry):
    title = "".join(c for c in entry["title"].casefold() if c.isalnum())
    return entry["system"], title


def load():
    return json.loads(DATA.read_text(encoding="utf-8"))


def save(entries):
    order = list(SYSTEMS)
    entries.sort(key=lambda e: (order.index(e["system"]), e["title"].casefold()))
    DATA.write_text(json.dumps(entries, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    PAGE.write_text(with_tables(PAGE.read_text(encoding="utf-8"), entries), encoding="utf-8")


def add(entries, number, report):
    """Add a report. A game that is there already gets the newest report's result."""
    if any(number in e["reports"] for e in entries):
        raise Invalid(f"#{number} is in the list already")
    for entry in entries:
        if key(entry) == key(report):
            if number > max(entry["reports"]):
                entry.update(speed=report["speed"], version=report["version"])
            entry["reports"] = sorted(entry["reports"] + [number])
            return
    entries.append({k: report[k] for k in ("system", "title", "speed", "version")}
                   | {"reports": [number]})


def tables(entries):
    if not entries:
        return "No reports have been added yet. Yours can be the first."
    out = []
    for system, page in SYSTEMS.items():
        rows = [e for e in entries if e["system"] == system]
        if not rows:
            continue
        out += [f"## {system}", "", f"[About this system](systems/{page}.md)", "",
                "| Game | Performance | Tested version | Reports |",
                "|------|-------------|----------------|---------|"]
        for e in rows:
            links = ", ".join(f"[#{n}](https://github.com/{REPO}/issues/{n})" for n in e["reports"])
            out.append(f"| {e['title']} | {e['speed']} | {e['version']} | {links} |")
        out.append("")
    return "\n".join(out).rstrip()


def with_tables(page, entries):
    head, rest = page.split(BEGIN)
    _, tail = rest.split(END)
    return f"{head}{BEGIN}\n\n{tables(entries)}\n\n{END}{tail}"


def check():
    entries = load()
    seen = set()
    numbers = set()
    for e in entries:
        if set(e) != {"system", "title", "speed", "version", "reports"}:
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
        if numbers & set(e["reports"]) or len(set(e["reports"])) != len(e["reports"]):
            raise Invalid(f"a report is used twice: {e['title']}")
        numbers |= set(e["reports"])
    page = PAGE.read_text(encoding="utf-8")
    if page != with_tables(page, entries):
        raise Invalid(f"{PAGE.name} does not match {DATA.name}: run game_reports.py render")
    form = (FORMS / "game_report.yml").read_text(encoding="utf-8")
    options = re.findall(r"^        - (.+)$", form[form.index("options:"):], flags=re.M)
    expected = list(SYSTEMS) + RESULTS + SPEEDS
    if options[: len(expected)] != expected:
        raise Invalid("the choices in game_report.yml are not those in game_reports.py")
    for name in ("bug_report.yml", "feature_request.yml"):
        text = (FORMS / name).read_text(encoding="utf-8")
        if missing := [s for s in SYSTEMS if f"        - {s}\n" not in text]:
            raise Invalid(f"{name} lacks {', '.join(missing)}")
    for system, slug in SYSTEMS.items():
        if not (PAGE.parent / f"systems/{slug}.md").exists():
            raise Invalid(f"{system} has no page")
    print(f"{len(entries)} games, all in order")


def list_reports():
    listed = {n for e in load() for n in e["reports"]}
    page = 1
    while True:
        issues = gh(f"repos/{REPO}/issues?labels={LABEL.replace(' ', '%20')}"
                    f"&state=open&per_page=100&page={page}")
        for issue in filter(is_report, issues):
            row = {"issue": issue["number"], "by": issue["user"]["login"],
                   "created": issue["created_at"], "listed": issue["number"] in listed}
            try:
                row |= read_report(issue)
            except Invalid as e:
                row |= {"good": False, "unusable": str(e)}
            print(json.dumps(row, ensure_ascii=False))
        if len(issues) < 100:
            return
        page += 1


def main():
    parser = argparse.ArgumentParser(description="Game reports for the compatibility list")
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("list", "render", "check"):
        sub.add_parser(name)
    adder = sub.add_parser("add")
    adder.add_argument("issue", type=int)
    adder.add_argument("--title", help="the name with its spelling corrected")
    args = parser.parse_args()
    try:
        if args.command == "list":
            list_reports()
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
                report["title"] = clean_title(args.title)
            entries = load()
            add(entries, args.issue, report)
            save(entries)
            print(f"Added #{args.issue}: {report['title']} ({report['system']})")
    except Invalid as e:
        sys.exit(f"error: {e}")


if __name__ == "__main__":
    main()
