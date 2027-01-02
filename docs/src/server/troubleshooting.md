---
title: "Troubleshooting"
seo_title: "Hemulator Server Troubleshooting: Connection, Lag, Sound"
description: "Solve problems with Hemulator Server: the device cannot connect, the browser blocks the app, gaps in the sound, slow games, and gamepads that do nothing."
parent: "Game Server"
nav_order: 5
---

# Game Server Troubleshooting

The window where the server runs shows when a device comes and goes, and why. Look there first.

## The Device Cannot Connect

- Is the server still running, and is the address the one that it shows? It can change when the computer starts again. An app that has been connected before looks for the server at other addresses by itself. If it does not find it, or if you play in an ordinary browser, type the new address. Most routers can give a computer a fixed one, often under DHCP or address reservation.
- Are both in the same network? A phone must use Wi-Fi, not mobile data, and a guest network often keeps devices apart.
- **Windows**: allow `hemu-server` for private networks under **Windows Security > Firewall & network protection > Allow an app through firewall**. Your network also has to be set as private in the network settings of Windows.
- **Linux with a firewall**: open TCP port 8640, such as with `sudo ufw allow 8640/tcp`.
- **The app in the browser**: open the site permissions beside the address, and allow it to reach the local network.

## "The server did not start: Address already in use"

Another program has the port, most often a server that already runs. End that one, or start with another port, such as `--port 8641`. Then type the port after the address: `192.168.1.20:8641`.

## It Asks for a Code

The server was started with `--code`, or it does not take your device for one in the local network. That can happen through a VPN. Type the code that the server shows. You only do it once on each device.

## "This device did not show the picture in time"

The server ended the connection because nothing was shown for 10 seconds. Choose the game again: it goes on where it was. If it comes back, the network is too slow or breaks, or the browser is too old.

## There Is No List of Games

The server found no `.hemupack` files in the folder. It opens packages only, not plain ROM files: [make packages first](start.md#2-make-packages-of-your-games).

## The Picture Is Slow, or the Sound Has Gaps

Choose **Show numbers** in the menu, and try the same game in Hemulator on the server itself.

- **It is slow there too**: the computer is too slow for that game. Lower the resolution for the N64, or choose a lower CPU speed for [a PC](../user/systems/pc.md) in Hemulator and make its package again.
- **Game at** less than 97 %: the server is too slow for the game, or runs something else that needs the processor or the graphics card. Then the sound has gaps too. End other programs there.
- **It is only slow on the device**: it is most likely the network. Use a cable for the server, and 5 GHz Wi-Fi close to the router for the device.
- **Skipped** pictures were held up by the network. Pictures that are **the same** as the one before are not sent, so a game that stands still has few pictures per second, and nothing is wrong.
- **Rough** pictures have parts with less detail and slightly wrong colors, as there was too little room in the network. They get sharp when the picture stands still.
- **Another way to send the picture** can suit your network or TV better: try the choices for [Picture](playing.md#how-the-picture-is-sent) in the menu.
- **Longest pause** is the longest time between two pictures in the last second. Much more than 30 ms, again and again, is a network that delivers unevenly. The page lets the picture and the sound wait a little to even that out. A phone that saves power can be the reason: charge it, or switch off its power saving.
- **Short stops when the monitor of the server turns on**: some graphics cards stand still for a moment then. On Windows the server keeps the monitor on, and the computer awake, while somebody plays. If the monitor was off already, it stays off until something wakes it.
- On a TV, choose its game mode if the controls feel late.

## There Is No Sound

- Browsers play no sound until you have pressed something. Press a key or tap the picture.
- Check the volume of the device, and that the tab is not muted.

## The Gamepad Does Nothing

- Press a button on it after the game has started, as browsers do not show it before that.
- Use Chrome or Edge. Firefox has no gamepads on a page like this one.
- On a TV, choose **Show numbers** in the menu. The line then ends with the gamepads and keys that the TV gives the app. Include it if you report a problem.

## Something Else

[Report it](https://github.com/Hexagon/hemulator/issues/new?template=bug_report.yml), with the device, the browser, the game and what the window of the server shows.
