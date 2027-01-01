# Hemulator Server

`hemu-server` plays packaged machines (`.hemupack`) on thin clients in the network. It has no window and needs no screen. The client shows the picture, plays the sound and sends back keys, mouse and gamepads. It is a web page, so any device with a browser will do.

```
cargo run --release -p emu_server -- FOLDER
```

`FOLDER` holds the packages, in folders if you like. The server shows an address, such as `http://192.168.1.20:8640`. Open it on the other device. `--help` lists the options. The server is not in the releases yet. The [guide on the site](https://hemulator.56k.guru/server/) is for players.

## Playing

| | |
|---|---|
| Menu | Ctrl+Alt+M, or Select and Start on a gamepad for a second |
| Mouse | Click in the picture to give it to the machine. Esc takes it back. |
| Keys and gamepads | As in the window of Hemulator |
| Touch screen | Buttons over the picture, laid out for each system |

The menu saves and loads states, changes floppy disks and discs for others in the package, sends Ctrl+Alt+Delete to a PC and starts the machine again.

Emulated 3D cards and the N64 use the graphics card of the server, unless it is turned off in the settings of Hemulator.

"Show numbers" in the menu shows pictures per second, the speed and how long the page needs for a picture.

Browsers only have gamepads on pages with https in some cases: Chrome has them here, Firefox does not. Some key combinations, such as Ctrl+W, belong to the browser.

On a touch screen a finger can slide from one button to the next, and between two it holds both. The analog stick starts where the finger comes down. For a PC the screen is like the pad of a laptop: drag to move, tap to click, tap and drag to drag, two fingers for the other button and the wheel. "Keyboard" opens the one of the phone, and has the keys that it lacks. Letters are typed as on a US keyboard, and å, ä and ö as on a Swedish one. The buttons go away when a gamepad is used.

## Who may play

Every device in the local network, without a code: anyone there can start and play the packages. Pages from elsewhere that are open in the same browser cannot, except the [app](../../../clients/web/README.md) on the site of Hemulator. With `--code` a new device has to type the code that the server shows, once. A device from outside the local network only comes in that way. Nothing is encrypted, so do not open the port to the internet.

## What happens to a package

The package is never changed. The first time somebody starts it, it is unpacked in `server/machines` in the data folder, and from then on that machine is used, with all it has saved. When the file of the package is replaced by another one, it is unpacked again. The earlier machine stays in its folder.

One machine runs at a time. It pauses when the client leaves, and goes on when it comes back. "End the game" turns it off.

## Modules

| File | What it does |
|---|---|
| `arguments.rs`, `main.rs` | Command line, address and code, and a clean end |
| `catalog.rs` | The packages in the folder and their machines |
| `machines.rs` | What [`emu_stream`](../../stream/README.md) asks for |
| `machine.rs` | The machine that runs, and its picture and sound for a client |
| `menu.rs` | States, disks and what else the menu has for the machine |
| `player.rs` | Keys, mouse, gamepads and touch |
| `touch.rs` | The buttons on a touch screen for each system |

## What is missing

- Covers, light guns and pens (#1484). The mouse only works for the PC.
- An app for Android TV (#1485). A WebView wrapper is in [clients/android-tv](../../../clients/android-tv/README.md), using the same page as the [app for Samsung TVs](../../../clients/tizen/README.md). It still needs a real TV or emulator test, a real gamepad and a delay measurement.

## References

[Virtual-Key Codes](https://learn.microsoft.com/windows/win32/inputdev/virtual-key-codes) and the [HID Usage Tables](https://usb.org/document-library/hid-usage-tables-15) for the keys
