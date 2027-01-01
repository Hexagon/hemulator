# emu_stream

Shows pictures and plays sound in a browser on the network, and takes its input. The client is a web page that the server itself has (`web/`), so any device with a browser can play.

It knows nothing about emulators. A `Host` has the apps to choose from, and gets a `Stream` when a client is ready: give it pictures of any size and stereo sound, and read what the player does.

All of it goes over one TCP port, 8640 if nothing else is chosen: the page, a few requests with JSON, and a WebSocket each for picture with input and for sound. `http.rs` has the list.

The working protocol documentation is [HemuLink](HEMULINK.md). It describes the current wire format and open performance questions; it is a WIP, not yet a compatibility promise.

## The picture

No video codec: the picture is sent as the machine made it, in its own resolution, and the device scales it. `picture.rs` describes the format.

- Only what has changed is sent, in tiles of 32 x 32 pixels. Areas that moved are found again and not sent, so scrolling and windows cost little. This is exact, to the last bit.
- When that is more than the connection carries in time, the heaviest tiles are sent as JPEG, with a quality that follows the connection. They are sent once more, exactly, when they stand still.
- The client tells which pictures it has shown. `pace.rs` measures the speed with that, and leaves pictures out rather than let them wait in a queue.

Measured on a server with four cores at 2.1 GHz and Chromium on the same computer:

| Picture | Mbit/s | Pack, ms |
| --- | --- | --- |
| NES, text | under 1 | 0.2 |
| SNES, the whole picture turns | 8 | 0.6 |
| Desktop 1024 x 768, a window is dragged | 13 | 3 |
| 3D game 640 x 480 | 9 to 31 | 5 |
| 3D game 1024 x 768 | 19 to 27 | 6 |

The page takes 0.1 to 6 ms to show one of them.

## Who may play

A device in the local network comes straight in, if the page that asks is the one of the server itself (`neighbor.rs`). All others, or all with `Options::code`, type the code of six digits that the server shows, and get a key of their own, which they keep. Nothing is encrypted, so use it in a network that you trust. One client plays at a time.

## Testing

`cargo test -p emu_stream` plays over a real connection, and runs parts of the page in Node.js: what unpacks the picture, the keys and the touch screen.

## References

- [RFC 6455](https://www.rfc-editor.org/rfc/rfc6455), the WebSocket protocol
- [The QOI format](https://qoiformat.org) by Dominic Szablewski (the specification is in the public domain), for the idea of short steps from the color before
- [jpeg-encoder](https://crates.io/crates/jpeg-encoder) (MIT or Apache-2.0, and the IJG license)
- [Gamepad API](https://www.w3.org/TR/gamepad/) and [Web Audio API](https://www.w3.org/TR/webaudio/)
- [Pointer Events](https://www.w3.org/TR/pointerevents/)
