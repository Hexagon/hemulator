---
title: "Download & Install"
seo_title: "Download Hemulator for Windows, Linux and Raspberry Pi"
description: "Download Hemulator for Windows (64/32-bit), Linux (x86-64, i686) and ARM64 such as Raspberry Pi 5. Free and open source."
nav_order: 2
---

# Download Hemulator

Hemulator is free and open source.

**[📦 Download for Windows (64-bit installer)](https://github.com/Hexagon/hemulator/releases/latest/download/hemu-windows-x86_64.msi)**

For 32-bit Windows, Linux or a portable copy, choose a file below from the [latest release](https://github.com/Hexagon/hemulator/releases/latest). Newer test versions, marked "Pre-release", are in the [list of all versions](https://github.com/Hexagon/hemulator/releases).

## Which File?

| Your computer | File |
|---------------|------|
| **Windows, 64-bit** | [`hemu-windows-x86_64.msi`](https://github.com/Hexagon/hemulator/releases/latest/download/hemu-windows-x86_64.msi) |
| Windows, 32-bit | [`hemu-windows-i686.msi`](https://github.com/Hexagon/hemulator/releases/latest/download/hemu-windows-i686.msi) |
| Windows, portable (64-bit) | [`hemu-v0.0.51-windows-x86_64.zip`](https://github.com/Hexagon/hemulator/releases/download/v0.0.51/hemu-v0.0.51-windows-x86_64.zip) |
| Windows, portable (32-bit) | [`hemu-v0.0.51-windows-i686.zip`](https://github.com/Hexagon/hemulator/releases/download/v0.0.51/hemu-v0.0.51-windows-i686.zip) |
| Debian, Ubuntu, Mint (64-bit) | [`hemu_0.0.51_amd64.deb`](https://github.com/Hexagon/hemulator/releases/download/v0.0.51/hemu_0.0.51_amd64.deb) |
| Debian (32-bit) | [`hemu_0.0.51_i386.deb`](https://github.com/Hexagon/hemulator/releases/download/v0.0.51/hemu_0.0.51_i386.deb) |
| Other Linux, 64-bit | [`hemu-v0.0.51-linux-x86_64.tar.gz`](https://github.com/Hexagon/hemulator/releases/download/v0.0.51/hemu-v0.0.51-linux-x86_64.tar.gz) |
| Other Linux, 32-bit | [`hemu-v0.0.51-linux-i686.tar.gz`](https://github.com/Hexagon/hemulator/releases/download/v0.0.51/hemu-v0.0.51-linux-i686.tar.gz) |
| Raspberry Pi 5 and other ARM64, Debian-based | [`hemu_0.0.51_arm64.deb`](https://github.com/Hexagon/hemulator/releases/download/v0.0.51/hemu_0.0.51_arm64.deb) |
| Raspberry Pi 5 and other ARM64 | [`hemu-v0.0.51-linux-aarch64.tar.gz`](https://github.com/Hexagon/hemulator/releases/download/v0.0.51/hemu-v0.0.51-linux-aarch64.tar.gz) |

There is no ready-made version for macOS. You can [build it from source](#build-from-source), but it is not tested regularly.

### Windows

1. Open the `.msi` file and follow the installer. It needs no administrator rights. The file is not signed, so Windows may warn about it: choose **More info** and **Run anyway**.
2. Start Hemulator from the Start menu.

**To upgrade**, install a newer `.msi`. It replaces the old version and keeps your settings and saved games, and so does uninstalling: they are in a [folder of their own](user/configuration.md#settings-file-config-json).

**The portable version** is a zip file to unpack where you like. Start `hemu.exe`, and keep `SDL2.dll` in the same folder. Settings and saved games stay in that folder too.

### Linux

```bash
# Debian, Ubuntu, Raspberry Pi OS
sudo apt install ./hemu_0.0.51_amd64.deb
hemu

# Other distributions (install SDL2 first, for example: sudo dnf install SDL2)
tar -xzf hemu-v0.0.51-linux-x86_64.tar.gz
./hemu
```

Hemulator needs SDL2 on Linux. The `.deb` files install it for you.

All the Linux files need glibc 2.39 or later, as in Ubuntu 24.04, Linux Mint 22 and Debian 13. `ldd --version` shows what you have. If yours is older, you get an error about `GLIBC`: [build from source](#build-from-source) instead.

## System Requirements

- **Windows** 10 or later, or a current **Linux** distribution
- **Graphics** with OpenGL 3.2
- **Processor**: any recent one for the 8- and 16-bit systems. N64 and PS1 need a faster one

## Start Your First Game

1. Start Hemulator.
2. Press **Ctrl+O** and choose a game file. See [which file types work](user/getting-started.md).
3. Play with the arrow keys, Z, X and Enter, or a gamepad. See [Controls](user/controls.md).

Hemulator comes without games. Use dumps of games that you own, or homebrew.

## Build from Source

You need [Rust](https://rustup.rs/) and, on Linux, `build-essential libasound2-dev libwayland-dev cmake pkg-config`.

```bash
git clone https://github.com/Hexagon/hemulator.git
cd hemulator
cargo build --profile release-quick
cargo run --profile release-quick -p emu_gui -- path/to/game.nes
```

More in the [README](https://github.com/Hexagon/hemulator/blob/main/README.md) and the [Contributing Guide](developer/contributing.md).

## Need Help?

- [Troubleshooting](user/troubleshooting.md)
- [Report how a game runs](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml), good or bad
- [Report a problem](https://github.com/Hexagon/hemulator/issues/new?template=bug_report.yml)
