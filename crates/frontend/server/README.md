# Hemulator Server

`hemu-server` plays packaged machines (`.hemupack`) on thin clients in the network. It has no window and needs no screen. The client shows the picture, plays the sound and sends back keys, mouse and gamepads. The protocol is the one of Moonlight, see [`emu_stream`](../../stream/README.md), so a Moonlight client works.

```
cargo run --release -p emu_server -- FOLDER
```

`FOLDER` holds the packages, in folders if you like. `--help` lists the options. The server is not in the releases yet.

## Pairing

A new client shows a PIN. Type it where the server runs, or send it from another terminal on the same computer:

```
hemu-server pin 1234
```

## What happens to a package

The package is never changed. The first time somebody starts it, it is unpacked in `server/machines` in the data folder, and from then on that machine is used, with all it has saved. When the file of the package is replaced by another one, it is unpacked again. The earlier machine stays in its folder.

One machine runs at a time. It pauses when the client leaves, and goes on when it comes back. Quitting in the client turns it off.

## Modules

| File | What it does |
|---|---|
| `arguments.rs`, `main.rs` | Command line, PIN and a clean end |
| `catalog.rs` | The packages in the folder and their machines |
| `machines.rs` | What the protocol asks for |
| `machine.rs` | The machine that runs, and its picture and sound for a client |
| `player.rs` | Keys, mouse and gamepads |
| `picture.rs` | Scales a frame to the size of the client |
| `encoder.rs` | Compresses the picture. More encoders can be added with the trait `Encoder` |
| `sound.rs` | 44.1 to 48 kHz |

## What is missing

- Encoding with the graphics card (#1483). OpenH264 on the processor is enough for 720p. 1080p takes up to 69 ms per picture for a picture where everything moves.
- A menu in the picture, covers, light guns, pens and typing of text from a client without a keyboard (#1484). The mouse only works for the PC.
- The [app for Samsung TVs](../../../clients/tizen/README.md) has not run on a TV yet. No real gamepad and no client other than Moonlight Embedded has been tried.

H.264 is covered by patents in some countries. The license that Cisco pays for covers only Cisco's own builds of OpenH264, not this one, which is built from source.

## References

- [OpenH264](https://github.com/cisco/openh264) (BSD 2-Clause), through the crate [openh264](https://crates.io/crates/openh264)
- [Virtual-Key Codes](https://learn.microsoft.com/windows/win32/inputdev/virtual-key-codes) and the [HID Usage Tables](https://usb.org/document-library/hid-usage-tables-15) for the keys
- ITU-R BT.601 and BT.709 for the colors
