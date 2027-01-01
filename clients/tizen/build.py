#!/usr/bin/env python3
"""Puts the app together: the web page of hemu-server, and what makes it an app for a TV.

Usage: build.py [FOLDER]     (default: build/app beside this file)
"""

import pathlib
import shutil
import sys

HERE = pathlib.Path(__file__).resolve().parent
WEB = HERE.parents[1] / "crates/stream/web"
# What a TV can do besides a browser, such as keeping the screen saver away
TV = '<script src="$WEBAPIS/webapis/webapis.js"></script>\n'


def main() -> None:
    app = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else HERE / "build/app"
    app.mkdir(parents=True, exist_ok=True)
    for file in [*WEB.iterdir(), HERE / "config.xml", HERE.parents[1] / "LICENSE"]:
        shutil.copyfile(file, app / file.name)
    page = (WEB / "index.html").read_text(encoding="utf-8")
    first = page.index("<script")
    (app / "index.html").write_text(page[:first] + TV + page[first:], encoding="utf-8")
    print(f"The app is in {app}")


if __name__ == "__main__":
    main()
