#!/usr/bin/env python3
"""Write the list of operating systems for the PC on the site, and add reports to it.

  os_reports.py list                      Show the open reports and what each needs
  os_reports.py add ISSUE [--name NAME]   Add a report of a system that works to the list
  os_reports.py render                    Write the page from the data
  os_reports.py check                     Fail if data, page, issue form and emulator disagree

The data is docs/os-reports.json, in the order of the page. For each system: `needs`, what
kind of PC it takes, `unfit`, the motherboards that are too old for it, and `types`, what is known
for each motherboard. One in neither has not been tried. Maintainers can edit the data for
what they have tested themselves. The answers of an issue are checked as in game_reports.py,
and text from its free fields is never printed or stored.
"""
import argparse
import json
import re
import sys

import game_reports as g
from game_reports import Invalid

DATA = g.ROOT / "docs/os-reports.json"
PAGE = g.LIST / g.OS_PAGE
FORM = g.FORMS / "os_report.yml"
MACHINES = g.ROOT / "crates/systems/pc/src/machine.rs"
LABEL = "os report"
NEW_REPORT = f"https://github.com/{g.REPO}/issues/new?template=os_report.yml"
OPEN_REPORTS = (f"https://github.com/{g.REPO}/issues?q=is%3Aissue+is%3Aopen+"
                "label%3A%22os+report%22")

# The names in the emulator, with what is special about each
TYPES = {
    "IBM XT (8088)": "8088 and up to 640 KB of memory, for DOS.",
    "IBM AT (80286)": "80286 and up to 16 MB of memory. It cannot start from a CD.",
    "386 ISA": "80386 and up to 16 MB of memory. It cannot start from a CD.",
    "420ZX (486)": "486 and up to 128 MB of memory. The presets for Windows 3.1 and "
                   "Windows 95 use it.",
    "486 PCI": "486 and up to 64 MB of memory. Only projects from v0.0.48 and earlier have it: "
               "**420ZX (486)** took its place.",
    "430VX (Pentium)": "Pentium, Pentium MMX or AMD K6-2 and up to 128 MB of memory.",
    "430TX (Pentium, ACPI)": "Pentium, Pentium MMX or AMD K6-2 and up to 256 MB of memory. The "
                             "choice for the newest systems.",
    "440FX (external BIOS)": "Pentium, Pentium MMX or Pentium II, up to 256 MB of memory and SVGA. The choice "
                             "for SeaBIOS instead of the built-in BIOS.",
    "440BX (Pentium II and III, AGP)": "Pentium II or Pentium III and up to 1 GB of memory, as in "
                                       "most PCs from 1998 to 2000.",
    "Generic (no limits)": "Any processor with any parts. Projects from before there was a "
                           "choice of motherboard open with it.",
}
STATUS = {"works": "✅ Works", "partly": "🟡 Partly", "fails": "❌ Does not start"}
WAYS = {
    "Installed on the hard disk": "Installed on the hard disk",
    "Started from a CD or floppy, not installed": "Runs from CD or floppy",
}


def read_report(issue):
    """The checked fields of an issue. Raises Invalid if one is not usable."""
    answers = g.fields(issue.get("body") or "")
    get = lambda name: answers.get(name, "")
    report = {
        "name": g.clean_title(get("Operating system")),
        "type": g.choice(get("Motherboard"), TYPES, "the motherboard"),
        "way": g.choice(get("How do you run it?"), WAYS, "the way to run it"),
        "result": g.choice(get("Does it work?"), g.RESULTS, "the result"),
        "version": g.clean_version(get("Hemulator version")),
        "describes_problems": not g.is_empty(get("Problems")),
    }
    report["good"] = report["result"] == g.WORKS and not report["describes_problems"]
    return report


def load():
    return json.loads(DATA.read_text(encoding="utf-8"))


def save(systems):
    DATA.write_text(json.dumps(systems, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    PAGE.write_text(page(systems), encoding="utf-8")


def add(systems, number, report):
    """Add a report of a system that works. Earlier issue numbers are kept."""
    if any(number in t["reports"] for s in systems for t in s["types"].values()):
        raise Invalid(f"#{number} is in the list already")
    key = g.title_key(report["name"])
    system = next((s for s in systems if g.title_key(s["name"]) == key), None)
    if system is None:
        system = {"name": report["name"], "needs": "", "unfit": [], "types": {}}
        systems.append(system)
    if report["type"] in system["unfit"]:
        raise Invalid(f"{system['name']} should not run on {report['type']}: check `unfit`")
    known = system["types"].get(report["type"])
    new = {"status": "works", "version": report["version"], "note": WAYS[report["way"]],
           "reports": [number]}
    if known is None:
        system["types"][report["type"]] = new
        system["types"] = {t: system["types"][t] for t in TYPES if t in system["types"]}
        return
    if known["status"] != "works":
        known.update(status="works", version=new["version"], note=new["note"])
    elif g.is_release(new["version"]) or not g.is_release(known["version"]):
        known["version"] = new["version"]
    known["reports"] = sorted(known["reports"] + [number])


def cell(system, machine):
    if machine in system["types"]:
        return STATUS[system["types"][machine]["status"]].split()[0]
    return "–" if machine in system["unfit"] else "?"


def matrix(systems):
    out = ["| Operating system | " + " | ".join(TYPES) + " |",
           "|---|" + ":---:|" * len(TYPES)]
    for s in systems:
        out.append(f"| **{s['name']}** | " + " | ".join(cell(s, t) for t in TYPES) + " |")
    return "\n".join(out)


def names(systems):
    return ", ".join(f"{s['name']} ({s['needs']})" if s["needs"] else s["name"] for s in systems)


def section(machine, systems):
    rows = []
    for s in systems:
        if (t := s["types"].get(machine)) is None:
            continue
        links = ", ".join(f"[#{n}](https://github.com/{g.REPO}/issues/{n})" for n in t["reports"])
        notes = t["note"] + (f" ({links})" if links else "")
        rows.append(f"| {s['name']} | {STATUS[t['status']]} | {t['version']} | {notes} |")
    out = [f"## {machine}", "", TYPES[machine], ""]
    if rows:
        out += ['<div class="os-list">', "", "| Operating system | Result | Version | Notes |",
                "|---|---|---|---|", *rows, "", "</div>", ""]
    untried = [s["name"] for s in systems if cell(s, machine) == "?"]
    if untried:
        out += [f"**Not tested yet**: {', '.join(untried)}.", ""]
    if unfit := [s for s in systems if machine in s["unfit"]]:
        out += [f"**Needs a newer PC**: {names(unfit)}.", ""]
    return "\n".join(out)


def page(systems):
    return f"""---
title: "Operating Systems"
seo_title: "Operating Systems That Run on the PC | Hemulator"
description: "Which versions of DOS, Windows, Linux and other operating systems run in Hemulator's PC emulator, for each motherboard from the XT to Pentium."
parent: "Game Compatibility"
nav_order: {len(g.SYSTEMS) + 1}
edit_url: ""
---

<!-- Written by .github/scripts/os_reports.py from docs/os-reports.json. Do not edit. -->

# Operating Systems on the PC

What runs depends on the [motherboard](../user/systems/pc.md#motherboard), which is chosen in **File → New PC...** and **View → Machine**. Choose it before you install: an installed system may not start on another one.

**[Report an operating system]({NEW_REPORT})**, also when it runs well. Reports of problems [stay open]({OPEN_REPORTS}) until they are solved.

## Overview

<div class="os-overview">

{matrix(systems)}

</div>

✅ works · 🟡 runs, with problems or only partly tested · ❌ does not start · ? not tested yet · – needs a newer PC than this

**Version** below is the first version with that result, or the one in the newest report.

{chr(10).join(section(t, systems) for t in TYPES)}
Settings and known limitations are on the page about [the PC](../user/systems/pc.md), and the guide shows how to [install Windows 95 and 3.1](../guides/windows-95-3.1-emulator.md).
"""


def check():
    systems = load()
    seen = set()
    numbers = set()
    for s in systems:
        name = s.get("name")
        if set(s) != {"name", "needs", "unfit", "types"}:
            raise Invalid(f"wrong fields: {name}")
        if g.clean_title(name) != name or g.title_key(name) in seen:
            raise Invalid(f"the name is not in its clean form, or is in the list twice: {name}")
        seen.add(g.title_key(name))
        if [t for t in TYPES if t in s["types"]] != list(s["types"]):
            raise Invalid(f"{name}: a motherboard is unknown or not in order")
        if not set(s["unfit"]) <= set(TYPES) - set(s["types"]):
            raise Invalid(f"{name}: `unfit` has an unknown motherboard, or one with a result")
        if s["unfit"] and not s["needs"]:
            raise Invalid(f"{name}: `needs` does not say why some motherboards do not fit")
        for machine, t in s["types"].items():
            where = f"{name}, {machine}"
            if set(t) != {"status", "version", "note", "reports"}:
                raise Invalid(f"wrong fields: {where}")
            g.choice(t["status"], STATUS, f"{where}: the status")
            if g.clean_version(t["version"]) != t["version"] or not t["note"]:
                raise Invalid(f"no valid version or note: {where}")
            if t["reports"] != sorted(set(t["reports"])) or numbers & set(t["reports"]):
                raise Invalid(f"issue numbers are repeated or not in order: {where}")
            numbers |= set(t["reports"])
    if PAGE.read_text(encoding="utf-8") != page(systems):
        raise Invalid(f"the page does not match {DATA.name}: run os_reports.py render")
    form = FORM.read_text(encoding="utf-8")
    if re.findall(r"^        - ([^\n:]+)$", form, flags=re.M) != [*TYPES, *WAYS, *g.RESULTS]:
        raise Invalid(f"the choices in {FORM.name} are not those in os_reports.py")
    machines = re.findall(r'Self::\w+ => "([^"]+)"', MACHINES.read_text(encoding="utf-8"))
    if set(machines) != set(TYPES):
        raise Invalid("the motherboards are not those of the emulator")
    print(f"{len(systems)} operating systems, all in order")


def main():
    parser = argparse.ArgumentParser(description="Operating systems for the compatibility list")
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("list", "render", "check"):
        sub.add_parser(name)
    adder = sub.add_parser("add")
    adder.add_argument("issue", type=int)
    adder.add_argument("--name", help="the name with its spelling corrected")
    args = parser.parse_args()
    try:
        if args.command == "list":
            listed = {n for s in load() for t in s["types"].values() for n in t["reports"]}
            g.list_issues(LABEL, read_report, listed)
        elif args.command == "render":
            save(load())
        elif args.command == "check":
            check()
        else:
            issue = g.gh(f"repos/{g.REPO}/issues/{args.issue}")
            if not g.is_report(issue, LABEL):
                raise Invalid(f"#{args.issue} is not a report of an operating system")
            report = read_report(issue)
            if not report["good"]:
                raise Invalid(f"#{args.issue} is not a report of a system that works")
            if args.name:
                report["name"] = g.clean_title(args.name)
            systems = load()
            add(systems, args.issue, report)
            save(systems)
            print(f"Added #{args.issue} ({report['type']}): {report['name']}")
    except Invalid as e:
        sys.exit(f"error: {e}")


if __name__ == "__main__":
    main()
