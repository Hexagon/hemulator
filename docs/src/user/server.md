---
title: "Hemulator Server"
seo_title: "Hemulator Server: Play on Your Phone, Tablet or TV"
description: "Let one computer run the games and old PCs, and play them on a phone, tablet, laptop or TV in your home network. Start, connect, controls and limits."
parent: "User Manual"
nav_order: 8
---

# Hemulator Server

Hemulator Server runs the machines on one computer, and you play them on another device in your home network. That device only shows the picture, plays the sound and sends back what you press, so a phone is enough for an N64 game or for Windows XP.

> **Not in the releases yet.** For now you build it from the source code, as described below. It works, but it is new: see [Known limits](#known-limits).

## What You Need

- **A computer that runs the machine at full speed in Hemulator itself.** The server needs some of the processor besides, most for 3D games in high resolution. Four cores are a good start.
- **A device with a modern browser**: Chrome, Edge or another one built on Chromium is best tested.
- **A network at home.** Use a cable for the server if you can, and Wi-Fi on 5 GHz or faster for the other device. Simple games need less than 10 Mbit/s, and 3D games up to about 30.
- **Packages** (`.hemupack`). Open a game or a PC in Hemulator, set it up as you want it, and choose **File > Export as Package...**

## Start the Server

Put the packages in a folder. Folders in it are searched too. Then, with [Rust](https://rustup.rs) and the [source code](https://github.com/Hexagon/hemulator):

```bash
cargo run --release -p emu_server -- FOLDER
```

It has no window. It shows the address to open on the other device, such as `http://192.168.1.20:8640`. Ctrl+C saves the machine that runs and ends the server. If Windows asks whether the program may use the network, allow it for private networks.

| Option | |
|---|---|
| `--name NAME` | What the devices call this server |
| `--port PORT` | Another port than 8640 |
| `--data DIR` | Where the machines and what they save are kept |
| `--code` | Ask every new device for a code |

The settings of Hemulator on that computer, such as the resolution of the N64 and the keys, are used here too.

## Connect

**In a browser**, on a phone, tablet or computer: open the address, and choose a game.

**As an app**, in Chrome or Edge on Android, Windows or Linux: open the address, and choose **Install as an app**. That opens the app at `https://hemulator.56k.guru/play/`, which connects to your server. Allow it to reach devices in your local network when the browser asks, and then press **Install**, or choose **Add to Home screen** in the menu of the browser. The app comes from this site, but the game goes straight between your device and your server.

**On a Samsung TV**: there is [an app](https://github.com/Hexagon/hemulator/tree/main/clients/tizen), which you have to sign and install yourself.

One device plays at a time. If another one wants to, it is asked whether to take over. The machine pauses when you leave, and goes on where you were when you come back. **End the game** in the menu turns it off.

## Controls

| | |
|---|---|
| Keys and gamepads | The same as [in the window](controls.md) |
| Mouse, for a PC | Click in the picture to give it to the machine. Esc takes it back. |
| Menu | Ctrl+Alt+M, Select and Start together for a second, or **Menu** on a touch screen |

The menu saves and loads states, changes disks for others in the package, and starts the machine again.

### On a touch screen

The buttons of the system lie over the picture, or below it when you hold the phone upright. Slide a finger to go from one button to the next. Between two buttons it holds both, such as Z and A on the N64. The analog stick starts where your finger comes down. The buttons go away when you use a gamepad.

For a PC the whole screen is like the pad of a laptop:

- Drag to move the mouse, and tap to click
- Tap, and then drag at once, to drag something
- Tap with two fingers for the right button, and drag with two fingers for the wheel
- **Keyboard** opens the keyboard of the phone, with Esc, Ctrl, the arrows and F1 to F12 above it

## Who Can Play

Every device in your home network can, without a password. Someone outside it cannot, and neither can another web page that you have open. Start the server with `--code` if you share the network with others: a new device then has to type the code that the server shows, once. A device from outside the network only gets in that way.

What is sent is not encrypted. Do not open the port to the internet in your router.

## What Happens to the Packages

A package is never changed. The first time you start it, the server unpacks it, and then uses that copy with everything you have saved in it. If you replace the package with a newer one, it is unpacked again, and starts without what you had saved. The earlier copy stays in its folder.

## Known Limits

- A machine that the computer cannot run at full speed has gaps in the sound
- The mouse, and the pad on a touch screen, only work for the PC. Light guns and the touch screen of the Nintendo DS do not work
- On the keyboard of a phone, signs are typed as on a US keyboard, and å, ä and ö as on a Swedish one
- Firefox has no gamepads on a page like this one, and Safari cannot use the app. Both have the page of the server
- There is no app for Android TV yet ([#1485](https://github.com/Hexagon/hemulator/issues/1485))
