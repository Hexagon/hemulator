---
title: "Samsung TV"
seo_title: "Play Retro Games on a Samsung TV with Hemulator"
description: "Play games from Hemulator Server on a Samsung TV from 2022 or later: install the app with Tizen Studio, add your server, and use the remote or a gamepad."
parent: "Game Server"
nav_order: 3
---

# Play on a Samsung TV

There is an app for Samsung TVs from 2022 (Tizen 6.5) and later. It has been tried on a TV from 2025.

![A game on the whole screen of the TV](/img/server-tv-game.png)

The app is not in Samsung's store. You sign it for your own TV and install it from a computer, which takes some time the first time. To try without installing anything, open the address of the server in the browser of the TV.

## Install the App

You need a computer in the same network as the TV, with the [source code of Hemulator](start.md#1-get-the-server) and [Python](https://www.python.org/downloads/), and a free Samsung account.

### 1. Install Samsung's tools

Install [Tizen Studio](https://developer.samsung.com/smarttv/develop/getting-started/setting-up-sdk/installing-tv-sdk.html) with its command line tools. In its Package Manager, add the **Samsung Certificate Extension**. You do not need the large TV extension.

The commands `sdb` and `tizen` below are in the folders `tools` and `tools/ide/bin` of Tizen Studio.

### 2. Let the TV accept your computer

1. On the TV, open **Apps**, go to **App Settings**, and type **12345** with the remote.
2. Switch on **Developer mode**, and type the address of your computer.
3. Restart the TV. Hold the power button of the remote until it starts again.
4. On the computer, connect to the TV. Its address is in the network settings of the TV:

   ```
   sdb connect ADDRESS_OF_THE_TV
   ```

### 3. Make a certificate

In the **Certificate Manager** of Tizen Studio, make a new profile of the type **Samsung**, for **TV**. Sign in with your Samsung account when it asks. It reads the ID of the connected TV by itself. [Samsung's guide](https://developer.samsung.com/smarttv/develop/getting-started/setting-up-sdk/creating-certificates.html) has pictures of each step.

### 4. Build and install

Do this in the folder with the source code. `PROFILE` is the name you gave the certificate profile.

```
python clients/tizen/build.py
tizen package -t wgt -s PROFILE -- clients/tizen/build/app
tizen install -n Hemulator.wgt -s ADDRESS_OF_THE_TV:26101 -- clients/tizen/build/app
```

Hemulator is now among the apps on the TV.

## Add Your Server

1. [Start the server](start.md), and open Hemulator on the TV.
2. Choose **Add a server**, and type the address that the server shows, such as `192.168.1.20`.

   ![The page where you type the address of the server](/img/server-tv-add.png)

3. Choose **Connect**, and then a game.

   ![The list of games on the TV](/img/server-tv-list.png)

The app remembers the server until next time.

## The Remote

| Remote | In the menu | In a game |
|---|---|---|
| Arrows, OK | Choose, open. Left and right go to the next system in a long list | Arrow keys, Enter |
| Back | Go back | Opens the menu: go on, leave or end the game |
| Play/Pause, channel up, channel down | | X, Z, Shift |
| Red, green, yellow, blue | | X, Z, Shift, Enter |

On most consoles that is the direction pad, two buttons, Select and Start, unless you have changed [the keys](../user/controls.md).

For a PC the arrows move the mouse instead, Play/Pause is the right button, and channel up opens a keyboard. See [Without a Mouse or a Keyboard](playing.md#without-a-mouse-or-a-keyboard).

The remote is fine for simple games. For the others, connect a gamepad or a keyboard to the TV. With a gamepad, **Select and Start together** for a second open the menu (View and Menu on an Xbox controller).

Next: [how to play](playing.md)
