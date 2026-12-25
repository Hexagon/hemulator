#!/usr/bin/env python3
"""Writes THIRD-PARTY-LICENSES.txt, which goes into every release package.

It is third-party.txt (what is built into Hemulator by hand) followed by the
licenses of the Rust libraries, which cargo-about finds. Fails if a library has a
license that is not accepted in about.toml. Runs on 64-bit Linux:

    python3 packaging/licenses/make.py THIRD-PARTY-LICENSES.txt
"""

import hashlib
import io
import json
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from pathlib import Path

VERSION = "0.9.3"
SHA256 = "3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4"
NAME = f"cargo-about-{VERSION}-x86_64-unknown-linux-musl"
URL = f"https://github.com/EmbarkStudios/cargo-about/releases/download/{VERSION}/{NAME}.tar.gz"

HERE = Path(__file__).resolve().parent
LINE = "-" * 80


def cargo_about(folder):
    data = urllib.request.urlopen(URL).read()
    if hashlib.sha256(data).hexdigest() != SHA256:
        sys.exit("cargo-about: wrong checksum")
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        program = Path(folder) / "cargo-about"
        program.write_bytes(archive.extractfile(f"{NAME}/cargo-about").read())
    program.chmod(0o755)
    return program


def libraries():
    """The license texts of the Rust libraries, each with the libraries that use it."""
    with tempfile.TemporaryDirectory() as folder:
        output = Path(folder) / "licenses.json"
        subprocess.run(
            [
                cargo_about(folder), "generate", "--locked", "--fail", "--format", "json",
                "-m", HERE / "../../crates/frontend/gui/Cargo.toml",
                "-c", HERE / "about.toml", "-o", output,
            ],
            check=True,
        )
        return json.loads(output.read_text(encoding="utf-8"))["licenses"]


def main():
    parts = [(HERE / "third-party.txt").read_text(encoding="utf-8").rstrip()]
    for license in libraries():
        # The notice of SDL is in third-party.txt. cargo-about finds it again at the
        # start of each source file.
        if "Simple DirectMedia Layer" in license["text"]:
            continue
        users = []
        for user in license["used_by"]:
            crate = user["crate"]
            source = crate.get("repository") or f"https://crates.io/crates/{crate['name']}"
            users.append(f"- {crate['name']} {crate['version']}, {source}")
        parts.append("\n".join([LINE, license["name"], "", "Used by:", *users, "", license["text"].strip()]))
    Path(sys.argv[1]).write_text("\n\n".join(parts) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
