---
title: "Playing"
seo_title: "Hemulator Server: Controls, Touch and Save States"
description: "Hemulator Server: keyboard, gamepad, mouse, light gun and touch controls, save states and disks, and how to go on with a game on another device."
parent: "Game Server"
nav_order: 4
---

# Playing

## Controls

| | |
|---|---|
| Keys and gamepads | The same as [in the window of Hemulator](../user/controls.md) |
| Mouse, for a PC and other systems with a mouse, paddle or trackball | Click in the picture to give it to the machine. Esc takes it back. |
| Light guns, and the pen of the Nintendo DS | Point with the mouse or a finger. The left button shoots or presses. |
| Without a mouse or a keyboard | See [below](#without-a-mouse-or-a-keyboard) |
| Remote of a TV | See [Samsung TV](samsung-tv.md#the-remote) |
| Menu | **Ctrl+Alt+M** on a keyboard, **Select and Start** together for a second on a gamepad, **Menu** on a touch screen, **Back** on a TV |

Some combinations of keys, such as Ctrl+W, belong to the browser.

## On a Touch Screen

The buttons of the system lie over the picture, or below it when you hold the phone upright.

<p align="center">
<img src="/img/server-phone-upright.png" alt="A NES game on a phone that is held upright, with the buttons below the picture" width="270">
</p>

- Slide a finger to go from one button to the next
- Between two buttons it holds both, such as Z and A on the N64
- The analog stick starts where your finger comes down
- The buttons go away when you use a gamepad

For a light gun or the Nintendo DS, tap or draw right in the picture.

For a PC, and other systems with a mouse, the whole screen is like the pad of a laptop:

- Drag to move the mouse, and tap to click
- Tap, and then drag at once, to drag something
- Tap with two fingers for the right button, and drag with two fingers for the wheel
- **Keyboard** opens the keyboard of the phone, with Esc, Ctrl, the arrows and F1 to F12 above it

## Without a Mouse or a Keyboard

A remote or a gamepad is enough to start Windows, use it and shut it down. On a TV this is on from the start for a PC. Elsewhere, choose **Steer the mouse without a mouse** in the menu. The server's page remembers it for each game.

| | Remote | Gamepad |
|---|---|---|
| Move the mouse | Arrows. Hold for more speed | Left stick |
| Click | OK | A |
| Right button | Play/Pause, or red | B |
| Drag | Hold OK until the TV says that the button is held, move, and press OK to let go. Yellow or channel down does the same | Hold A |
| Wheel | | Right stick |
| Keyboard on the screen | Channel up, or green | Y |
| Arrow keys, Enter, Esc | On the keyboard | Cross, X, L1 |
| Menu | Back, which also shows these keys | Select and Start for a second |

A game that wants the arrow keys or the gamepad itself gets them back with **Stop steering the mouse** in the menu.

![A desktop on the TV with a keyboard below it](/img/server-keyboard.png)

The keyboard is also in the menu, for every system that has one. Walk over the keys with the arrows or the cross, and press with OK or A. Ctrl, Alt, Shift and Win stay down until the next key, so Ctrl, Alt and then Del works. For Win alone, press it twice. The line below the keys shows the shortcuts for delete, space and Enter. The signs are those of a US keyboard, so with another layout in the machine some keys give something else.

**Light guns and the pen of the Nintendo DS:** the right stick of a gamepad aims, and the right trigger shoots or presses. With a remote, choose **Aim with the arrows** in the menu.

## Covers

The list shows each game as it was when you last left it. To choose a picture yourself, put an image with the same name beside the package on the server, such as `Racing.png` beside `Racing.hemupack`. PNG, JPEG and WebP work, up to 4 MB.

Everybody who can open the server sees these pictures, also the last one of a desktop.

## The Menu

![The menu over a game: Go on, Save state, Restart, Full screen, Show numbers, Leave](/img/server-menu.png)

The game goes on behind the menu. Use the pause of the game itself if it has one.

| | |
|---|---|
| Go on | Close the menu |
| Save state, Load state | Keep the exact moment, and go back to it. See [Save States](../user/save-states.md) |
| The drives of a computer | Change to another disk in the same package |
| Ctrl+Alt+Delete | For a PC |
| Power button | For a PC whose system shuts down by it |
| Restart | Start the machine again. What is not saved is lost |
| Picture | How the picture is sent, see [below](#how-the-picture-is-sent) |
| Show numbers | Pictures per second, and how the network and the sound are doing. See [Troubleshooting](troubleshooting.md#the-picture-is-slow-or-the-sound-has-gaps) |
| Leave | Back to the list. The game pauses until you come back |
| End the game | Turn the machine off |

## How the Picture Is Sent

**Picture** in the menu is kept for each machine on the server:

| | |
|---|---|
| Automatic | Simple pictures exactly, pixel for pixel, and heavy ones such as fast 3D as H.264. This is on from the start |
| H.264 | Video for all that moves. It needs the same room in the network whatever happens in the game, but thin lines and strong colors are a little softer |
| Exact | Never video. When the network is too slow, parts of the picture are sent as JPEG |

With all of them, a picture that stands still gets exact after a moment.

H.264 needs a server on Windows whose graphics chip can encode it, as almost all can, and the app on the TV or [the installed app](browser.md) on the other side. Without that, the picture is sent as with **Exact**. **Show numbers** tells which way is in use.

## Go On with the Game on Another Device

One device plays at a time, and one game runs at a time. When you leave, or close the browser, the game pauses. Open it on any device, and it goes on where you were.

If somebody plays already, you are asked first:

![The question before taking over: Rooftop Run is being played on another device. It ends there. What is not saved is lost.](/img/server-take-over.png)

**Play here instead** moves the same game to your device, just as it is. If you chose another game, the one that runs is turned off, so let the other player save first.

What you save in a game itself, on its cartridge, memory card or disk, is kept by the server, whichever device you use.
