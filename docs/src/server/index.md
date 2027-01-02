---
title: "Game Server"
seo_title: "Hemulator Server: Play on Your Phone, Tablet or TV"
description: "Let one computer run the games and old PCs, and play them on a phone, tablet, laptop or Samsung TV in your home network. What it does, and what you need."
has_children: true
nav_order: 4
aliases: [/user/server/]
---

# Hemulator Server

Hemulator Server runs the games on one computer, and you play them on another device in your home network. That device only shows the picture, plays the sound and sends back what you press. So a phone or a TV is enough for an N64 game, or for an old PC with Windows XP.

![A platform game for the SNES on a phone, with the buttons of the console on both sides of the picture](/img/server-phone.png)

> **Not in the releases yet.** For now you [build it from the source code](start.md#1-get-the-server). It works, but it is new: see [Known limits](#known-limits).

## The Guide

1. **[Start the server](start.md)** - get it, make packages of your games, and start it
2. Connect a device:
   - **[Phone, tablet or computer](browser.md)** - in the browser, or installed as an app
   - **[Samsung TV](samsung-tv.md)** - with an app that you install yourself
3. **[Play](playing.md)** - controls, touch screen, save states, and changing between devices

If something does not work, see [Troubleshooting](troubleshooting.md).

## What You Need

- **A computer that runs your games at full speed in Hemulator itself**, with Windows or Linux. The server needs some of the processor besides, most for 3D games in high resolution. Four cores are a good start. It needs no screen.
- **A device to play on.** Anything with a modern browser. Chrome, Edge and others built on Chromium are best tested.
- **A network at home.** Use a cable for the server if you can, and Wi-Fi on 5 GHz or faster for the other device. Simple games need less than 10 Mbit/s, and 3D games up to about 30.

## Who Can Play

Every device in your home network can, without a password. Someone outside it cannot, and neither can another web page that you have open. Start the server with `--code` if you share the network with others: a new device then has to type the code that the server shows, once. A device from outside the network only gets in that way.

What is sent is not encrypted. Do not open the port to the internet in your router.

## Known Limits

- One device plays at a time
- A machine that the computer cannot run at full speed has gaps in the sound
- On the keyboard of a phone, signs are typed as on a US keyboard, and å, ä and ö as on a Swedish one. The keyboard for remotes and gamepads is a US one
- Firefox has no gamepads on a page like this one, and Safari cannot use the app. Both have the page of the server
- There is no app for Android TV yet ([#1485](https://github.com/Hexagon/hemulator/issues/1485))

*The pictures in this guide show free games with open source code: [Rooftop Run](https://github.com/k0b3n4irb/opensnes) (MIT), [Thwaite](https://github.com/pinobatch/thwaite-nes) (GPL), [Attack on Voxelburg](https://github.com/MutantStargoat/voxelburg) (GPL) and [Lunar Assault 64](https://github.com/danbolt/LunarAssault64) (MPL). The systems are [FreeDOS](https://www.freedos.org) and [Tiny Core Linux](http://tinycorelinux.net).*
