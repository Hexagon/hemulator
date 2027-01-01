#!/usr/bin/env python3
"""Plays a test picture and a tone from a real server with the client for the terminal.

    with_server.py SERVER CLIENT

SERVER is the example `pattern` of emu_stream, and CLIENT is hemu-client. Nothing else may
use the ports of a server on this computer.
"""

import array
import math
import pathlib
import re
import subprocess
import sys
import tempfile
import time

PIN = "4321"


def tone(samples, hertz, rate=48000):
    """How much of the sound is a tone: 1 is all of it."""
    step = 2 * math.pi * hertz / rate
    real = sum(s * math.cos(step * i) for i, s in enumerate(samples))
    imaginary = sum(s * math.sin(step * i) for i, s in enumerate(samples))
    power = sum(s * s for s in samples)
    return 2 * (real**2 + imaginary**2) / (len(samples) * power) if power else 0


def main():
    server_program, client_program = (str(pathlib.Path(p).resolve()) for p in sys.argv[1:3])
    with tempfile.TemporaryDirectory() as folder:
        folder = pathlib.Path(folder)
        (folder / "server").mkdir()
        log = (folder / "log").open("w+")
        server = subprocess.Popen(
            [server_program, str(folder / "server")], stdin=subprocess.PIPE, stdout=log, text=True
        )

        def client(*words):
            return subprocess.Popen(
                [client_program, str(folder), "127.0.0.1", *words],
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            )

        def answer(process, seconds=30):
            return process.communicate(timeout=seconds)[0].strip()

        try:
            time.sleep(1)
            assert answer(client("list")) == "Pair with the server first"
            for typed, expected in (("1111", "The PIN was wrong"), (PIN, "Paired")):
                pairing = client("pair", PIN)
                time.sleep(2)
                server.stdin.write(typed + "\n")
                server.stdin.flush()
                result = answer(pairing)
                assert result == expected, result
            assert answer(client("list")) == "1 Pattern"

            # 65 is the key A
            result = answer(client("play", "Pattern", "4", "65"))
            print(result)
            pictures, keys, sound = map(int, re.search(
                r"(\d+) pictures, (\d+) of them key frames, (\d+) ms of sound", result).groups())
            # A busy computer may not manage all
            assert pictures > 100 and keys >= 1 and sound > 2000
            assert "rumble 0 " in result
            samples = array.array("h", (folder / "audio.raw").read_bytes())[::2]
            part = samples[48000:72000]
            assert tone(part, 440) > 0.9 and tone(part, 600) < 0.1, tone(part, 440)
            assert (folder / "video.h264").read_bytes()[:4] == b"\0\0\0\1"

            # It is resumed, and then ended
            assert "pictures" in answer(client("play", "Pattern", "1"))
            assert answer(client("quit")) == ""
            log.seek(0)
            seen = log.read()
            for event in ("code: 65, down: true", "code: 65, down: false", "Pad(", "The client left"):
                assert event in seen, event + " is missing in:\n" + seen
        finally:
            server.terminate()
            server.wait()
    print("The client works with the server")


if __name__ == "__main__":
    main()
