---
title: "Start the Server"
seo_title: "Set Up a Retro Game Server at Home with Hemulator"
description: "Set up Hemulator Server on Windows or Linux, step by step: build it, make packages of your games, start it and let it through the firewall."
parent: "Game Server"
nav_order: 1
---

# Start the Server

Do this on the computer that will run the games.

## 1. Get the Server

The server is not in the releases yet, so you build it from the source code. That takes a while the first time.

1. Install [Rust](https://rustup.rs). On Windows, say yes when its installer offers the C++ tools from Visual Studio. On Linux you need a C compiler, such as the package `build-essential` in Debian and Ubuntu.
2. Get the source code with Git, or choose **Code > Download ZIP** on [its page](https://github.com/Hexagon/hemulator) and unpack it:

   ```bash
   git clone https://github.com/Hexagon/hemulator
   ```

3. Build the server in that folder:

   ```bash
   cd hemulator
   cargo build --release -p emu_server
   ```

The program is now `target/release/hemu-server`, with `.exe` at the end on Windows.

To update it later, run `git pull` and build again.

## 2. Make Packages of Your Games

The server plays packages (`.hemupack`): one file with a game or a whole PC, and its settings.

1. Open the game or the PC in [Hemulator](../download.md), and set it up as you want it.
2. Choose **File > Export as Package...**
3. Save it in a folder for the server, such as `C:\Games` or `~/games`. The name of the file is the name in the list. You can sort the packages in folders. With more than ten packages, the list has a heading for each system.

## 3. Start It

Give the server two folders: one where it keeps its data, and the one with the packages.

On Windows:

```
target\release\hemu-server.exe --data C:\HemuServer C:\Games
```

On Linux:

```bash
target/release/hemu-server --data ~/hemu-server ~/games
```

It has no window. It shows the address for the other devices:

```
7 packages
Open http://192.168.1.20:8640 in a browser. Ctrl+C ends the server.
```

If Windows asks whether the program may use the network, allow it for **private networks**.

Now [connect a phone, tablet or computer](browser.md), or [a Samsung TV](samsung-tv.md). Leave the server running while you play. **Ctrl+C** saves the game that runs, and ends the server.

## Options

| Option | |
|---|---|
| `--name NAME` | What the devices call this server, such as `--name "Living room"` |
| `--data DIR` | Where the server keeps its settings, the unpacked machines and what they save. Without it, a server that you have built uses the folder of the program, and `cargo clean` deletes that |
| `--port PORT` | Another port than 8640 |
| `--code` | Ask every new device for a code. See [Who can play](index.md#who-can-play) |

## Settings

The server has no settings of its own. It reads those of Hemulator, such as the resolution of the N64 and the keys, from `config.json` in the folder after `--data`. To use the same ones as in the window, copy that file there from the [data folder](../user/configuration.md#settings-file-config-json) of Hemulator (**Help > Open Data Folder**), and start the server again.

## What Happens to the Packages

A package is never changed. The first time you start it, the server unpacks it, and then uses that copy with everything you have saved in it. If you replace the package with a newer one, it is unpacked again, and starts without what you had saved on its disks. The earlier copy stays in its folder.
