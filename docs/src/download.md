---
title: "Download & Install"
seo_title: "Download Hemulator for Windows, Linux and Raspberry Pi"
description: "Download Hemulator for Windows (64/32-bit), Linux (x86-64, i686) and ARM64 such as Raspberry Pi 5. Free and open source, no installer needed."
nav_order: 2
---

# Download Hemulator

Hemulator is free and open source. There is no installer: unpack the file and start it.

**[📦 Go to the downloads on GitHub](https://github.com/Hexagon/hemulator/releases)**

Take the **topmost** version in the list. New versions are marked "Pre-release" while Hemulator is under development, and GitHub's "Latest" label can point to a much older one.

## Which File?

| Your computer | File |
|---------------|------|
| Windows, 64-bit | `hemu-{version}-windows-x86_64.zip` |
| Windows, 32-bit | `hemu-{version}-windows-i686.zip` |
| Debian, Ubuntu, Mint (64-bit) | `hemu_{version}_amd64.deb` |
| Debian (32-bit) | `hemu_{version}_i386.deb` |
| Other Linux, 64-bit | `hemu-{version}-linux-x86_64.tar.gz` |
| Other Linux, 32-bit | `hemu-{version}-linux-i686.tar.gz` |
| Raspberry Pi 5 and other ARM64, Debian-based | `hemu_{version}_arm64.deb` |
| Raspberry Pi 5 and other ARM64 | `hemu-{version}-linux-aarch64.tar.gz` |

There is no ready-made version for macOS. You can [build it from source](#build-from-source), but it is not tested regularly.

### Windows

1. Unpack the zip file. Keep `SDL2.dll` in the same folder as `hemu.exe`.
2. Start `hemu.exe`.

### Linux

```bash
# Debian, Ubuntu, Raspberry Pi OS
sudo apt install ./hemu_{version}_amd64.deb
hemu

# Other distributions
tar -xzf hemu-{version}-linux-x86_64.tar.gz
./hemu
```

The Linux files are built on a current Ubuntu. If you get an error about `GLIBC`, your distribution is older than that: build from source instead.

## System Requirements

- **Windows** 10 or later, or a current **Linux** distribution
- **Graphics** with OpenGL 3.2
- **Processor**: any recent one for the 8- and 16-bit systems. N64 and PS1 need a fast one, and heavy N64 scenes are still below full speed

## Start Your First Game

1. Start Hemulator.
2. Press **Ctrl+O** and choose a game file. See [which file types work](user/getting-started.md).
3. Play with the arrow keys, Z, X and Enter, or a gamepad. See [Controls](user/controls.md).

Hemulator comes without games. Use dumps of games that you own, or homebrew.

## Build from Source

You need [Rust](https://rustup.rs/) and, on Linux, `libasound2-dev cmake pkg-config`.

```bash
git clone https://github.com/Hexagon/hemulator.git
cd hemulator
cargo build --profile release-quick
cargo run --profile release-quick -p emu_gui -- path/to/game.nes
```

More in the [README](https://github.com/Hexagon/hemulator/blob/main/README.md) and the [Contributing Guide](developer/contributing.md).

## Need Help?

- [Troubleshooting](user/troubleshooting.md)
- [Report a problem](https://github.com/Hexagon/hemulator/issues/new?template=bug_report.yml)
