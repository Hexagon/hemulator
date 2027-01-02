# HemuLink

HemuLink is the working name for Hemulator's client/server stream protocol.

This document describes the current implementation and records open design questions. It is not
yet a stable public standard. Wire compatibility must not be assumed until a protocol version
and conformance tests have been defined. The code decides where the two differ: `src/http.rs`,
`src/session.rs`, `src/input.rs`, `src/picture.rs` and, for the client, `web/`.

What is said about behavior is marked: *measured* with the way it was done, or *not proven*.

## Goals

HemuLink targets interactive play on a trusted local network:

- keep input-to-display latency low;
- avoid a queue of obsolete pictures;
- preserve exact pixels when the connection can carry them;
- work in browsers and in apps that have the same page (Samsung TV, and the Android app in PR #1506);
- keep the server independent of the emulated system;
- never require a video codec, but use the one of the graphics chip where both sides have it.

The server uses one TCP port, normally 8640. HTTP serves the client and JSON API.
Two WebSocket connections carry the live session:

- `/play`: picture data from server to client and JSON control messages in both directions;
- `/sound`: audio data from server to client, after a JSON message with the sample rate.

## Who may connect

Nothing is encrypted, so HemuLink is for a network that you trust.

A client comes straight in, without a code, when all of this is true (`src/neighbor.rs`):

- its address is a private, link-local or loopback one;
- `Host` is an IP address or a local name: one without a dot, or in `.local`, `.lan`, `.home` or `.internal`;
- `Origin` is missing, is the server itself, is the trusted page (`https://hemulator.56k.guru`), or is `file://`.

`Origin` keeps out other web pages that are open in the same browser. `file://` is what the WebSockets of an installed app on a Samsung TV send (*measured* on a TV from 2025 with Tizen 10). Pages without an address of their own send `null`, which is not let in.

All others need a token, and so does everybody when the server runs with `--code`. This includes an app whose page has another origin, such as `https://appassets.androidplatform.net` in PR #1506. The client sends the six digits that the server shows to `POST /api/pair` and gets a token, which it keeps. The server stores only a hash of it. The code is another one after each use and after five wrong tries.

## HTTP API

Requests and answers are JSON. An error has a status of 400 or more, and its body is text for the player. The token is sent as `Authorization: Bearer TOKEN`.

| Request | Body | Answer |
| --- | --- | --- |
| `GET /api/server` | | `{"name", "id"}`. For everybody |
| `POST /api/pair` | `{"code"}` | `{"token"}`, or 403. For everybody |
| `GET /api/apps` | | `{"apps": [{"id", "title", "cover", "group"}], "running": id or null, "playing": bool}`. `cover` is a text that changes with the picture of the app, and is missing without one. `group` is the heading that the app belongs under in a long list, such as the system of a game |
| `GET /api/cover/ID` | | The picture: PNG, JPEG or WebP, of any size. 404 if there is none |
| `POST /api/start` | `{"app": id}` | Starts an app and ends another that runs, or goes on with it |
| `GET /api/controls` | | What to show on a touch screen and what the app takes (`src/touch.rs`), see [below](#what-an-app-takes) |
| `GET /api/menu` | | `{"choices": [{"id", "title", "note", "choices"}]}` of the app that runs |
| `POST /api/choose` | `{"id"}` | `{"text"}` for the player, or 409 |
| `POST /api/quit` | | Ends the app that runs |

401 says that a token is needed.

`id` is newer than the rest, and missing in older servers. The server makes it once and keeps it, so that a client knows the server again at another address. It is no secret, and proves nothing: whoever has the same id gets the token that the client has kept. The apps look for the id at the addresses beside the last one (`web/finder.js`).

`cover`, `group` and `/api/cover/ID` are newer than PR #1515. The image needs the token too, so a page has to fetch it rather than name it in `<img>`.

### What an app takes

`/api/controls` has the `groups` of buttons for a touch screen, and:

| Field | Meaning |
| --- | --- |
| `pointer` | The app has a mouse, or a paddle or ball that a mouse moves: send `mouseMove`, `mouseButton` and `wheel`. Older servers only say so for a PC |
| `aim` | The app has a light gun or a pen: send `aim`. Missing on older servers |
| `keyboard` | The app is for a keyboard |

How a client without a mouse or a keyboard makes these messages is its own business. The web page moves the mouse with the arrows of a remote or a stick, and has a keyboard on the screen (`web/pointer.js`, `web/keyboard.js`).

## A session

1. The client asks for `/api/apps`. If `playing` is true, somebody else plays, and the client asks the player before it goes on.
2. `POST /api/start`.
3. The client opens `/play` and sends `{"token": "..."}` first, or `{}` if it has none.
4. When the first picture arrives, it opens `/sound` in the same way. The server takes the sound only from the address that plays.
5. The client sends something at least once a second, `{}` if there is nothing to say. The server lets it go after 6 seconds of silence, or when a picture has not been ready for 10 seconds.
6. When the client leaves, the game pauses and keeps its state until somebody starts it again or calls `/api/quit`.

One client plays at a time. A new one on `/play` takes over at once, and the one before it gets `{"kind": "end", "reason": "Another device plays now"}`. The server does not ask, so step 1 is up to the client. The same app goes on as it was. Starting another one ends the app that runs, and what is not saved is lost.

## Picture stream

A picture is a binary message, with the lowest byte first:

| Bytes | Field |
| --- | --- |
| 1 | Message kind, `PICTURE = 1` |
| 1 | 1 if a tile looks at the last picture with an offset, so that the client has to keep a copy |
| 2, 2 | Width and height. A new size starts with a black picture |
| 4 | Pixel aspect ratio, width divided by height (`f32`) |
| 4 | Picture number. It starts again at 0 after the highest one |
| 4, n | Length, and the exact tiles |
| 1 | Number of JPEG images, each with: |
| 2, 2n | number of tiles, and their numbers |
| 4, n | length, and the image |
| 4 | When the picture was made, in milliseconds. Only differences count |

Servers before PR #1511 do not send the time. A client takes it as missing if the message ends before it, and ignores what may follow it.

The picture is divided into 32 x 32 pixel tiles, numbered from the left and then down. Those at the right and bottom edge are cut off. Every picture is made from the one before it, so a client must unpack all of them, in order, also those that it does not show.

### Exact tiles

A tile starts with one of these bytes:

| Byte | Meaning |
| --- | --- |
| 0 to 250 | Pass so many tiles, which stay as they are |
| 0xFB | Steps follow, without the last picture |
| 0xFC | The whole tile is in the last picture, at the current offset |
| 0xFD | Steps follow, with the current offset |
| 0xFE | A new offset, x and y (`i16` each), and then steps |
| 0xFF | The end |

The offset is 0, 0 at the start of a picture. It is added to the place of a pixel to find the one in the last picture.

The steps fill the tile row by row. "The last color" is that of the pixel before, and black at the start of a tile. The client keeps 64 recent colors, all black at the start of a picture.

| Byte | Meaning |
| --- | --- |
| 0x00 to 0x3F | The recent color with this number |
| 0x40 to 0x7F | The last color, with two bits each for red, green and blue, less 2, added |
| 0x80 to 0xBF | Green: the lowest six bits, less 32, added. The next byte has how much more is added to red (high four bits, less 8) and to blue (low four bits, less 8) |
| 0xC0 to 0xDF | A run of 1 to 32 pixels from the last picture, at the offset |
| 0xE0 to 0xEF | A run of 1 to 16 pixels of the last color |
| 0xF0 to 0xFB | A run of 1 to 12 pixels, each as the one above it |
| 0xFE | Red, green and blue follow |

Sums are kept to 8 bits. The longest run of each kind is followed by a byte to add to it. If that is 255, two more bytes have the number to add instead. Runs go on in the next row of the tile.

A color from 0x40 to 0xBF or 0xFE is stored among the recent ones, at the highest six bits of `color * 0x9E3779B1`, kept to 32 bits. `color` has red in the lowest byte, then green and blue.

### Rough tiles

When the exact tiles are more than the connection carries in time, the heaviest ones are sent as JPEG, all in one image. Clients take several, as older servers send up to four. The image has the tiles side by side, in rows of as many as the screen has columns, or as there are tiles if they are fewer. The server makes the quality follow the connection (20 to 90), and sends such a tile again exactly when it has stood still for a few pictures. Until then it has less detail and slightly wrong colors. While there are such tiles, the server tries every 15 pictures whether all fits exactly again, with a quarter to spare.

From quality 55 to 75 on, the image has a color for each pixel (4:4:4), and below that one for four (4:2:0). Tiles that are not neighbours on the screen lie beside each other in the image, and a decoder mixes the colors of neighbours when it makes them larger. So with 4:2:0 thin lines of a wrong color show between tiles, which were seen on a TV. But 4:4:4 is twice as much to unpack: the same TV needed 14 to 20 ms in a game, and 6 before with 4:2:0 and lower quality. *Not proven*: how much of that is the colors. So a client that needs more than 11 ms to unpack and draw gets 4:2:0 for the rest of the session.

The server does not refer to rough tiles in later pictures with an offset.

Several threads on the server make a part of the image each, and restart markers join them. One image is unpacked sooner than several on a TV. *Measured* on one Samsung TV from 2025, idle, 51 KB in 640 x 480, in ms as the mean, and the mean with three pictures at once:

| Images | `createImageBitmap` | `ImageDecoder` |
| --- | --- | --- |
| 4 | 12.2, 10.4 | 10.7, 10.4 |
| 1 | 14.9, 10.0 | 10.5, 6.0 |

So the web page uses `ImageDecoder` where there is one. Browsers have it only on secure pages: the TV app and the installable web app, but not a page that the server itself sends over http. *Not proven*: how much more evenly a game runs on the TV with it.

### Pictures that are larger than what was drawn

Many consoles draw 240 rows, and what shows them doubles each. When every row has been there twice for 10 pictures, the server sends every other row only, with half the height and half the pixel aspect ratio. It sends all rows again with the first picture that needs them, and then waits twice as long before it tries again. Nothing is lost, but the client does the scaling, so the edges between rows are a little softer. The rows may also be doubled from the second one on, below one that has a single color, as many N64 games have them.

The N64 puts a column halfway between each two that the game drew. The server leaves those out in the same way, and doubles the pixel aspect ratio. A client that makes the picture larger with smoothing shows the same. So an N64 picture of 640 x 480 is mostly sent as 320 x 240. *Measured* with an N64 game on the same computer, without JPEG in either: 11.8 Mbit/s with every other row, and 8.3 with every other column too, in the middle.

*Measured* with three free N64 programs: two with 640 x 480 and one with 640 x 576 became half as high. A 3D game with interlaced 640 x 480 did not.

### Noise

The N64 adds noise to each picture when a game asks for it. Then every pixel is new in each picture, also when nothing moves or the game draws only 30 pictures a second. The server leaves the noise out. *Measured* with a free N64 program through a simulated network: 25.6 Mbit/s with every picture rough became less than 0.1 Mbit/s with every picture exact.

### Pacing

The client answers each picture with its number when it is unpacked and can be shown, not when it is on the screen:

```json
{"shown": 42, "unpacked": 3.2, "drawn": 1.4}
```

`unpacked` is how many milliseconds its JPEG images took, and is left out if there were none. `drawn` is how many it took to draw the picture before. Older clients leave them out.

The time to unpack is not the network's fault, so the server takes it off before it estimates the speed. Until then a TV that took 5 to 14 ms to unpack looked like a slow network, and got JPEG with low quality through a network that answered in 2 ms. Only when a client needs more than 14 ms for a picture does it get fewer bytes, and never fewer than 40 KB for that reason.

The name `shown` is from before PR #1511, when it was sent after showing. The time that a picture waits to be shown evenly must not count, or the server takes the client for a slow one.

The server measures the way there and back with a WebSocket ping about every 250 ms, when no picture is on its way, or else every second. What an uneven network adds to each picture has nothing to do with its size, so the server adds up many pictures, and takes off what the pings took. From both it estimates how much can be on its way: about what the next two pictures take, at most six pictures more, and never more than 16. It skips a new picture when there is no room, rather than let it wait in a queue (`src/pace.rs`). Once a picture is sent, nothing drops it.

A picture may take about half of the time until the next one, which is longer for a game that draws 30 a second than for one with 60, and at most as much as 75 Mbit/s. One that is overdue by more than 30 ms says that the network has become slower before the answer does.

*Measured* with an N64 game through a simulated network of 100 Mbit/s, uneven by 4 ms, and a client that takes 3 to 14 ms more to unpack JPEG, as on a TV. In the middle of 20 s, before PR #1536, with it, and after this:

| | Before | #1536 | After |
| --- | --- | --- | --- |
| Budget | 24 KB | 16 KB | 132 KB |
| Rough pictures a second | 33 | 30 | 0 |
| Mbit/s | 4.7 | 4.4 | 6.8 |

Before this, an uneven network was taken for a slow one, and most pictures of a 3D game had the lowest quality. *Measured* with Chromium through a simulated network that adds 2 to 10 ms or more each way, an N64 game in 640 x 480. The budget is how many bytes a picture may have, in the middle:

| Network | Budget that fits | Before | After |
| --- | --- | --- | --- |
| 30 Mbit/s | 34 KB | 24 KB, the least there was then | 36 KB |
| 100 Mbit/s | 112 KB | 26 KB | 98 KB |
| 300 Mbit/s | 337 KB | 24 KB | 82 KB |

JPEG in the worst tenth of the pictures went from quality 40 to 68 at 30 Mbit/s, and to 80 at the other two. The number of pictures and the sound stayed the same. *Not proven*: how much of it is seen on a real phone over Wi-Fi.

### Showing it

- Show a picture only when it is complete. The web page drew its canvas with `desynchronized: true`, and a phone then showed half-drawn pictures: torn sideways, or with the colors of two pictures. It is off since PR #1511, except on TVs, where it was not tried without. *Measured*: 3,105 pictures that were sent exactly were the same on the canvas as on the server, to the pixel. A screen recording shows single half-drawn pictures before the change, and the player saw none after it.
- Let pictures wait a little, see [uneven networks](#uneven-networks).

## Video

A picture can also go as H.264. It is a message of its own, in place of a picture:

| Bytes | Field |
| --- | --- |
| 1 | Message kind, `VIDEO = 2` |
| 1 | 1 if it can be shown without the ones before it |
| 2, 2 | Width and height |
| 4 | Pixel aspect ratio (`f32`) |
| 4 | Picture number, in one row with the exact pictures |
| 4, n | Length, and the picture as H.264 in Annex B, with SPS and PPS when it is a whole one |
| 4 | When the picture was made, in milliseconds |

The colors are BT.709 with limited range. Each picture needs the one before it only, and none wait for a later one. A client answers them like the others, with the time to unpack in `unpacked`.

The client forgets its exact picture when it gets video, and the next exact one has all tiles. After exact pictures, video goes on from the last one that was video, so the client keeps its decoder. Another size begins with a whole picture.

The server sends video only to a client that says `"video": true` in its first message. One whose decoder fails later sends `{"video": false}`, and gets exact pictures from then on. The same happens if the encoder of the server fails, so the game goes on in both cases.

There is no encoder in Hemulator, and none comes with it. The server uses the one of the graphics chip through its driver (`crates/video`): on Windows through Media Foundation, and elsewhere not yet. The page uses the decoder of the device through WebCodecs, which browsers have only on secure pages: the TV app and the installable web app, but not a page that the server itself sends over http.

### When it is used

`Screen::set_way` chooses, in Hemulator by the menu of each machine:

| Way | |
| --- | --- |
| Automatic | Exact pictures, until most are larger than 16 KB at 60 a second (8 Mbit/s), or need JPEG. Then video |
| Video | Video for all that moves |
| Exact | Never video |

Video is never exact. When the same picture has come 12 times, it is sent exactly and stays so until something moves. H.264 has one color for four pixels, so a picture that is at most 400 wide is doubled first. 640 x 480 gets 10 Mbit/s, and less when the network takes less.

Another program on the server can need the graphics chip. When a picture takes more than 14 ms to encode for a while, Automatic does without video for 30 seconds.

*Measured*, in the middle:

| | 640 x 480 | 1024 x 768 | 1280 x 960 |
| --- | --- | --- | --- |
| Encode, GeForce GTX 1660, with the copy and the colors | 3.6 ms | 5.6 ms | 7.1 ms |
| Decode, Samsung TV from 2025, its chip | 6 to 7 ms | | |
| Decode, the same TV, in software | 3 ms | | |

*Not proven*: how a game looks and feels this way on a real TV. The whole way was tried with Chromium and another encoder in place of a chip's, also with a decoder that broke in the middle of a game.

## Sound stream

The server first sends a JSON message such as `{"rate": 48000}`. Binary messages follow, each with about as much sound as one picture takes: interleaved stereo, signed 16-bit PCM, lowest byte first. If the client does not take them, up to 30 wait, and more are left out.

There is no negotiated codec, channel layout or sample format, and no time or number. The client counts the samples instead to know when a part was made. It cannot see that a part was left out.

The web page plays each part where the one before it ends. It changes the speed by at most 0.5 %, or 1.2 % when much is missing or too much waits, as the clocks of the server and the sound card are never quite the same.

## Messages on `/play`

From the client, as JSON text. Those with a `kind` are input (`src/input.rs`):

| Message | Meaning |
| --- | --- |
| `{"token", "video"}` | The first message. `video` is true if the client shows H.264. Older clients leave it out |
| `{"video": false}` | It cannot show video after all |
| `{"shown": number, "unpacked": milliseconds, "drawn": milliseconds}` | A picture is ready. The last two are optional |
| `{"gaps": number, "wait": milliseconds}` | Each second: how often there was no sound in time, and how much of it should wait now. Only for the log of the server |
| `{"problem": text}` | For the log of the server, at most 300 characters. A TV shows no errors |
| `{"kind": "key", "code", "down"}` | `code` is a virtual key of Windows, by its place on a US keyboard |
| `{"kind": "mouseMove", "x", "y"}` | How far, right and down are positive |
| `{"kind": "mouseButton", "button", "down"}` | 1 left, 2 middle, 3 right |
| `{"kind": "wheel", "steps"}` | Up is positive |
| `{"kind": "aim", "at", "down"}` | Where the light gun or the pen is: `[x, y]` from 0 to 1 in the picture, from the left and the top, or `null` beside it. `down` is the trigger, or the pen on the screen. Keep `at` for a moment after a shot, as games look for the light then. Older servers ignore it |
| `{"kind": "pad", "index", "connected", "buttons", "triggers", "sticks"}` | All of a gamepad. `connected` has a bit for each gamepad, `triggers` are 0 to 255, and `sticks` are -32768 to 32767 with right and up positive |
| `{"kind": "hold", "values": {id: 0 to 1}}` | All that is held on the touch screen, by the `id` from `/api/controls`. What is not there is released |

JSON that is none of these says that the client is still there.

From the server:

| Message | Meaning |
| --- | --- |
| `{"kind": "rumble", "pad", "slow", "fast"}` | The two motors, 0 to 65535 |
| `{"kind": "facts", "skipped", "same", "rough", "trip", "pack", "send", "quality", "budget", "pause", "video", "speed"}` | Each second: how many pictures were skipped, unchanged and rough, and the way there and back in ms. Then how many ms the server took to pack and to send a picture, the JPEG quality or 0 without JPEG, how many bytes a picture may have, and the longest time in ms between two parts of sound from the machine, how many pictures went as video, and how fast the machine ran, in percent. Older servers have the first ones only |
| `{"kind": "end", "reason"}` | It ends, with text for the player |

A client should ignore kinds that it does not know. The vocabulary follows what the web page needs, and has no version.

### Gamepads on a TV

Samsung describes [two modes](https://developer.samsung.com/smarttv/accessory/gamepad.html): in one a gamepad acts as a remote control, with A as Enter and B as Return, and in the other, for games, the app gets all buttons. With an Xbox controller on a TV with Tizen 10, B opened the menu of Hemulator, X the quick settings of the TV, and most other buttons did nothing. So that looks like the first mode.

*Not proven*: whether the Gamepad API gives the app the controller at all there, and how an app gets the mode for games, which Samsung does not say. Since PR #1511 the page leaves out keys that a gamepad it can read also causes, gives no player to devices that nobody uses, and reports what the TV gives it. See issue #1512.

## Uneven networks

Wi-Fi delivers in bunches. TCP keeps the order, so what is lost or late also holds up all that comes after it. Picture and sound have a connection each, but go through the same air, so they stop together. That is why both lagged at once in the first trial on a phone, where pictures were shown as they arrived and only 45 to 110 ms of sound waited.

The client evens it out (`web/delivery.js`). It compares when a part arrived with when it was made, and remembers the last 8 seconds:

- Pictures wait as long as is enough for 80 % of that time, 50 ms at most. On an even network that is a few milliseconds. The time is taken when a picture is unpacked, so that an uneven decoder is evened out too.
- Pictures are drawn when the screen is. If two are due at once, both are drawn, as the second is made from the first. One that is due within 4 ms is drawn already.
- Sound waits as long as is enough for all of it and 20 ms more, from 45 to 200 ms.

A machine that stops for a moment, or runs at 99 % of its speed, makes less sound than the clock says. That looks like a network that gets slower and slower. So how late a part is, is compared with the last second only. *Measured* in a simulation of 20 s with the code of the page, gaps before and after that:

| | Before | After |
| --- | --- | --- |
| The machine loses 60 ms every 4 s | 5 | 1 |
| It runs at 99.5 % | 3 | 0 |
| At 99 % | 8 | 0 |
| At 98 % | 20 | 1 |
| The network stops for 300 ms every second | 19 | 19 |

This is not synchronization: picture and sound are not held together.

*Measured* with Chromium through a simulated network, a SNES game where the whole picture turns, before and after PR #1511:

| Network | Pictures/s that are seen | Gaps in the sound in 20 s |
| --- | --- | --- |
| Uneven by 4 ms | 52 → 59 | 0 → 0 |
| Also stops of 30 to 120 ms, about once a second | 49 → 55 | 2 → 1 at most |
| Stops of 40 to 220 ms, twice a second | 35 → 43 | 15 → 1 |
| Even, but 66 ms there and back | 25 → 59 | 0 → 0 |

*Measured* in the same way with a moving 3D scene in 640 x 480 and 59 pictures a second, before and after pictures were drawn with the screen, more could be on its way, and JPEG could go down to quality 20 instead of 40. The delay is from when a picture is made until the page has it when the screen is drawn, in the middle:

| Network | Pictures/s that are seen | Delay | Stood still for over 50 ms |
| --- | --- | --- | --- |
| Cable | 59 → 59 | 12 → 13 ms | 0 → 0 |
| Uneven by 2 ms, and 6 to 17 ms to unpack as on a TV | 54 → 59 | 25 → 30 ms | 0 → 0 |
| Uneven, with stops of 30 to 80 ms | 53 → 56 | 61 → 56 ms | 15 → 7 in 15 s |
| 10 Mbit/s | 44 → 59 | 53 → 34 ms | 2 → 0 |
| 100 Mbit/s, and 10 for every other 3 s | 47 → 54 | 58 → 49 ms | 8 → 8 in 18 s |

In the last one the slowest pictures take longer, 145 ms instead of 108 in the worst hundredth. Gaps in the sound were the same, 0 to 2. *Not proven*: how much is seen on a real TV or phone.

*Measured* on an Android phone over Wi-Fi, a NES game for 146 seconds: 7,917 pictures, 4 skipped, 863 unchanged, no sound left out. The longest wait was 120 ms for a picture and 63 ms for an answer to a ping. The player found picture, sound and controls smooth. *Not proven*: how much of that is from a better network, as the phone had another address than in the first trial.

### What the numbers say

"Show numbers" in the menu has them for each second, and the server logs the sums when a client leaves.

| Number | Meaning |
| --- | --- |
| Skipped | There was no room on the way. The network or the client is too slow |
| The same, unchanged | The picture was like the one before and was not sent. Nothing is wrong, so a low number of pictures per second alone says little |
| Rough | At least one tile was not exact on the client after it |
| Longest pause | Between two pictures that arrive, in the page |
| Gaps | The sound ran out |
| Server | How long it took to pack a picture, JPEG included, and to hand it to the network. Then the JPEG quality, "H.264" or "exact", and how much a picture may have |
| Longest pause of the server | Between two parts of the sound from the machine. Much more than 17 ms means that the computer is too slow for the game |
| Game at | How fast the machine runs. Less than about 97 % means that the computer is too slow for the game, or does something else, and then the sound has gaps too |

## Current transport choice

WebSocket is a good compatibility baseline:

- browsers support it without a native extension;
- Android WebView should be able to use the same client, *not proven* (PR #1506);
- it provides ordered, reliable messages over TCP;
- text and binary messages can share one connection;
- HTTP discovery and streaming use one port.

WebSocket is not assumed to be optimal for every future workload. Its TCP foundation means that
loss or congestion can delay later data. The pacing skips pictures before they are sent, and the
client evens out short stops, but neither removes transport head-of-line blocking.

## Performance work in progress

These questions are deliberately open. Experiments must use the same content, connection and
devices rather than judging from codec names alone.

### Picture representation

- Is the current exact tile coder faster end-to-end than LZ4 or another lossless block format?
- Does a fast lossless codec reduce total latency on LAN and Wi-Fi despite sending more bytes?
- What is the crossover point where JPEG encoding is cheaper than transmitting exact tiles?
- Would WebP lossless improve the total of encode, transfer and decode time?
- Should the server choose a codec per tile using a measured cost model?
- How much does tile size affect CPU, bandwidth and canvas upload cost: 16, 32, 64 or adaptive?
- Can the client decode exact tiles off the main thread without increasing presentation delay?
- How much delay does a canvas without `desynchronized` add on a TV, and does a TV show half-drawn pictures with it?

### Audio

- Should sound chunks carry timestamps or sequence numbers, so that a part that was left out is noticed?
- The wait follows the network since PR #1511. Is its delay acceptable on a real TV, and should picture and sound be held together?
- Is raw PCM still the right default for local play, or should a low-latency codec be optional?
- Should audio and picture share one congestion controller?

### Transport

- Does one WebSocket for picture/input and one for sound remain the best arrangement?
- Would one WebSocket with explicit stream IDs reduce overhead or worsen congestion?
- Would raw TCP materially improve performance? The expected gain is small because WebSocket
  framing is small compared with picture payloads, but raw TCP would remove browser compatibility.
- Could WebTransport over QUIC provide useful unreliable datagrams for obsolete pictures while
  retaining reliable streams for controls and audio?
- Would WebRTC data channels help on difficult networks, or add too much setup and platform
  complexity for a local-only server?
- Is a custom UDP mode worth the loss, reordering and recovery work?
- How do these choices behave in Android WebView, desktop Chromium, Firefox, Tizen and with
  Bluetooth gamepads?

### Measurement

Every transport or codec experiment should report:

- server encode time;
- client decode and canvas upload time;
- bytes per displayed picture;
- displayed pictures per second;
- input-to-display latency;
- audio underruns and jitter;
- CPU usage on server and client;
- behavior on a quiet LAN and a constrained Wi-Fi link.

The first benchmark corpus should contain a text-heavy NES frame, a scrolling SNES frame, a
moving desktop window and a continuously changing 3D frame.

## Compatibility direction

Before calling HemuLink stable, the project should add:

1. a protocol version and capability negotiation;
2. negotiated sample formats;
3. sequence numbers and error behavior for every stream;
4. normative limits for message sizes and tile counts;
5. conformance vectors for picture decoding and control messages;
6. a compatibility policy for old clients;
7. a security decision for encrypted transport and pairing-token lifetime.

Until then, this file is an implementation note and a WIP decision record. Old and new pages and
servers do meet already, since installed apps have a page of their own. So only add to the
messages: new fields at the end of a picture, and new kinds of JSON, which the other side ignores.
