#!/usr/bin/env python3
"""Check only what a change can affect, instead of the whole workspace.

Usage: check.py [--own] [--list] [module ...]

Without modules, it takes the files that differ from origin/main, also those
that are not committed. A module is named like its place in the repository:

    nes               a system, as its folder in crates/systems
    pc/disk_image      a module in a system
    core/cpu_6502     a module in emu_core
    core/apu/pokey    a module in a group of emu_core
    frontend, gui, nat, bridge, dialup, gpu, stream, server, core
                      the other crates

It runs rustfmt, Clippy and the tests of the modules. For a module in emu_core
that also means the modules and systems that use it. The code is searched for
that, so there is no list to keep up to date.

    --own    leave out what only uses the modules
    --list   show the commands without running them
"""

import argparse
import pathlib
import re
import subprocess
import sys
import time
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
FOLDERS = {
    "core": "crates/core",
    "dialup": "crates/dialup",
    "gpu": "crates/gpu",
    "hypervisor": "crates/hypervisor",
    "stream": "crates/stream",
    "video": "crates/video",
    "nat": "crates/nat",
    "bridge": "crates/bridge",
    "frontend": "crates/frontend/common",
    "gui": "crates/frontend/gui",
    "server": "crates/frontend/server",
}
# The recompilers and the graphics card drawing of emu_core are only built with these
CORE_FEATURES = "emu_core/x86-jit,emu_core/vr4300-jit,emu_core/gpu"
EVERYTHING = ("Cargo.toml", "Cargo.lock", ".cargo/config.toml")
# Files of the systems that emu_core and the frontend test with too
SHARED_TEST_FILES = "test_roms/"


def package(folder: str) -> str:
    with (ROOT / folder / "Cargo.toml").open("rb") as file:
        return tomllib.load(file)["package"]["name"]


def folders() -> dict[str, str]:
    """The folder of each crate, by the name it has here."""
    systems = sorted((ROOT / "crates/systems").glob("*/Cargo.toml"))
    return FOLDERS | {m.parent.name: f"crates/systems/{m.parent.name}" for m in systems}


def without_comments(code: str) -> str:
    return re.sub(r"//.*", "", code)


def module_of(path: pathlib.PurePath) -> str:
    """`apu/pokey.rs` is `apu/pokey`, and `x87/mod.rs` is `x87`."""
    path = path.with_suffix("")
    if path.name == "mod":
        path = path.parent
    return path.as_posix()


class Core:
    """The modules of emu_core, and who uses them."""

    def __init__(self, source: pathlib.Path):
        self.code = {}
        for file in sorted(source.rglob("*.rs")):
            name = module_of(file.relative_to(source))
            self.code[name] = self.code.get(name, "") + without_comments(file.read_text("utf-8"))
        self.top = set(re.findall(r"^\s*(?:pub(?:\([a-z]+\))? )?mod (\w+)", self.code["lib"], re.M))

    def groups(self) -> set[str]:
        """Folders of parts that have little to do with each other. Such a
        `mod.rs` hands out what is in the files, by name."""
        return {"apu", "atari8", "commodore", "graphics", "ppu"} & self.top

    def unit(self, module: str) -> str:
        """The part to test for a file: a module of its own or in a group."""
        first, *rest = module.split("/")
        if first in self.groups() and rest:
            return f"{first}/{rest[0]}"
        if first not in self.top and first != "lib":
            # Such as `ultrasound_tests.rs`, which is a part of `ultrasound`
            for top in sorted(self.top, key=len, reverse=True):
                if first.startswith(f"{top}_"):
                    return top
            return "lib"
        return first

    def uses(self, code: str, module: str, of: str) -> bool:
        """Whether `code` uses `module`. `of` is a pattern for the crate."""
        top, _, part = module.partition("/")
        lists = re.findall(rf"\b(?:{of})::\{{(.*?)\}};", code, re.S)
        if not re.search(rf"\b(?:{of})::{top}\b", code) and not any(re.search(rf"\b{top}\b", x) for x in lists):
            return False
        if not part:
            return True
        names = re.findall(r"^pub (?:const fn|unsafe fn|\w+) (\w+)", self.code[module], re.M)
        return any(re.search(rf"\b{name}\b", code) for name in [part, *names])

    def users(self, modules: set[str]) -> set[str]:
        """These modules, and those in emu_core that use them."""
        found, new = set(modules), set(modules)
        while new:
            new = {
                unit
                for name, code in self.code.items()
                if (unit := self.unit(name)) not in found | {"lib"} | self.groups()
                and any(self.uses(code, module, "crate|super") for module in new)
            }
            found |= new
        return found


class Plan:
    """What to test: None stands for a whole crate, a set for its modules."""

    def __init__(self):
        self.crates: dict[str, set[str] | None] = {}
        self.whole = False

    def add(self, crate: str, module: str | None = None):
        if module is None or self.crates.get(crate, set()) is None:
            self.crates[crate] = None
        else:
            self.crates.setdefault(crate, set()).add(module)


def add_file(plan: Plan, file: str, crates: dict[str, str], core: Core):
    if file in EVERYTHING:
        plan.whole = True
        return
    if file.startswith(SHARED_TEST_FILES):
        for crate, folder in crates.items():
            name = "/".join(file.split("/")[:2])
            if any(name in f.read_text("utf-8") for f in (ROOT / folder).rglob("*.rs")):
                plan.add(crate)
        return
    for crate, folder in crates.items():
        if not file.startswith(f"{folder}/") or file.endswith(".md"):
            continue
        path = pathlib.PurePosixPath(file).relative_to(folder)
        if crate == "core" and path.parts[0] == "src" and path.suffix == ".rs":
            unit = core.unit(module_of(path.relative_to("src")))
            plan.add(crate, None if unit == "lib" or unit in core.groups() else unit)
        else:
            plan.add(crate)


def add_module(plan: Plan, name: str, crates: dict[str, str], core: Core):
    crate, _, module = name.strip("/").removesuffix(".rs").partition("/")
    if crate not in crates:
        sys.exit(f"Unknown module: {name}. Crates: {', '.join(crates)}")
    source = ROOT / crates[crate] / "src"
    if module and not (source / f"{module}.rs").exists() and not (source / module).is_dir():
        sys.exit(f"Unknown module: {name}. There is no {module} in {crates[crate]}/src")
    if crate == "core" and module:
        module = core.unit(module)
        if module == "lib":
            module = ""
    plan.add(crate, module or None)


def add_users(plan: Plan, crates: dict[str, str], core: Core):
    """Add what uses the modules of emu_core, and the crates between."""
    modules = plan.crates.get("core", set())
    if modules is None:
        plan.whole = True
        return
    if modules:
        plan.crates["core"] = modules = core.users(modules)
        for crate, folder in crates.items():
            files = (ROOT / folder / "src").rglob("*.rs")
            code = [without_comments(f.read_text("utf-8")) for f in files] if crate != "core" else []
            # The frontend uses nearly everything, and CI tests it
            if crate not in ("frontend", "gui") and any(core.uses(c, m, "emu_core") for c in code for m in modules):
                plan.add(crate)
    for crate, users in {"nat": ["dialup", "pc"], "bridge": ["pc"], "dialup": ["pc"], "frontend": ["gui"]}.items():
        if crate in plan.crates:
            for user in users:
                plan.add(user)


def without_tests(plan: Plan, crates: dict[str, str]) -> list[str]:
    """Chosen modules that have no test of their own."""
    result = []
    for crate, modules in plan.crates.items():
        source = ROOT / crates[crate] / "src"
        for module in sorted(modules or ()):
            files = [source / f"{module}.rs", *(source / module).rglob("*.rs")]
            if not any("#[test]" in f.read_text("utf-8") for f in files if f.exists()):
                result.append(f"{crate}/{module}")
    return result


def commands(plan: Plan, crates: dict[str, str]) -> list[list[str]]:
    result = [["cargo", "fmt", "--all", "--", "--check"]]
    if plan.whole:
        return result + [
            ["cargo", "clippy", "--workspace", "--all-targets", "--", "-D", "warnings"],
            ["cargo", "test", "--workspace"],
        ]
    if not plan.crates:
        return result
    chosen = [part for crate in sorted(plan.crates) for part in ("-p", package(crates[crate]))]
    # The same for all commands, so that emu_core is only built once
    features = ["--features", CORE_FEATURES] if "core" in plan.crates else []
    result.append(["cargo", "clippy", *chosen, *features, "--all-targets", "--", "-D", "warnings"])
    whole = []
    for crate, modules in sorted(plan.crates.items()):
        if modules is None:
            whole += ["-p", package(crates[crate])]
        else:
            filters = [f"{m.replace('/', '::')}::" for m in sorted(modules)]
            result.append(["cargo", "test", "-p", package(crates[crate]), *features, "--lib", "--", *filters])
    if whole:
        result.append(["cargo", "test", *whole, *features])
        if any(crates[c].startswith("crates/systems") for c, m in plan.crates.items() if m is None):
            result.append(["cargo", "test", "-p", "emu_core", *features, "--test", "smoke_tests"])
    return result


def changed_files() -> list[str]:
    def git(*args: str) -> list[str]:
        return subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout.splitlines()

    base = git("merge-base", "HEAD", "origin/main")[0]
    # Without renames, so that both the old and the new place count
    return git("diff", "--name-only", "--no-renames", base) + git("ls-files", "--others", "--exclude-standard")


def make_plan(modules: list[str], own: bool, files: list[str] | None = None) -> Plan:
    crates, core, plan = folders(), Core(ROOT / "crates/core/src"), Plan()
    for name in modules:
        add_module(plan, name, crates, core)
    if not modules:
        for file in changed_files() if files is None else files:
            add_file(plan, file, crates, core)
    if not own:
        add_users(plan, crates, core)
    return plan


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("modules", nargs="*")
    parser.add_argument("--own", action="store_true")
    parser.add_argument("--list", action="store_true")
    args = parser.parse_args()
    plan = make_plan(args.modules, args.own)
    for module in without_tests(plan, folders()) if args.own else []:
        print(f"Note: {module} has no tests of its own. Leave out --own, or name what tests it.")
    failed = []
    for command in commands(plan, folders()):
        print("$", " ".join(command), flush=True)
        if args.list:
            continue
        start = time.monotonic()
        if subprocess.run(command, cwd=ROOT).returncode:
            failed.append(" ".join(command))
        print(f"  {time.monotonic() - start:.0f} s\n", flush=True)
    if failed:
        sys.exit("Failed:\n  " + "\n  ".join(failed))
    if not plan.whole and not args.list:
        print("Passed. CI tests the rest of what the title of the pull request asks for.")


if __name__ == "__main__":
    main()
