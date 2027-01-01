#!/usr/bin/env python3
"""Puts the app for phones and computers together: the web page of hemu-server, and what makes
it an app that can be installed.

Usage: build.py [FOLDER]     (default: build beside this file)
"""

import pathlib
import shutil
import sys

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[1]
WEB = ROOT / "crates/stream/web"
HEAD = """<link rel="manifest" href="app.webmanifest">
<meta name="theme-color" content="#15181C">
<meta name="description" content="Plays games and computers that run on your own Hemulator Server.">
"""


def main() -> None:
    app = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else HERE / "build"
    app.mkdir(parents=True, exist_ok=True)
    own = [HERE / "app.webmanifest", HERE / "worker.js", ROOT / "assets/icon_256.png"]
    for file in [*WEB.iterdir(), *own]:
        shutil.copyfile(file, app / file.name)
    page = (WEB / "index.html").read_text(encoding="utf-8")
    # The page asks for the address of a server instead of taking its own
    for old, new in [("<html ", '<html data-app="true" '), ("</head>", HEAD + "</head>")]:
        if page.count(old) != 1:
            sys.exit(f"index.html has no single {old}")
        page = page.replace(old, new)
    (app / "index.html").write_text(page, encoding="utf-8")
    print(f"The app is in {app}")


if __name__ == "__main__":
    main()
