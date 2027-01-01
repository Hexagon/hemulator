# HemuLink

HemuLink is the working name for Hemulator's client/server stream protocol.

This document describes the current implementation and records open design questions. It is not
yet a stable public standard. Wire compatibility must not be assumed until a protocol version
and conformance tests have been defined.

## Goals

HemuLink targets interactive play on a trusted local network:

- keep input-to-display latency low;
- avoid a queue of obsolete pictures;
- preserve exact pixels when the connection can carry them;
- work in browsers and the shared Android/Android TV app;
- keep the server independent of the emulated system;
- avoid requiring a video codec for the baseline implementation.

The current server uses one TCP port, normally 8640. HTTP serves the client and JSON API.
Two WebSocket connections carry the live session:

- `/play`: picture data from server to client and JSON control messages in both directions;
- `/sound`: audio data from server to client, with a JSON message announcing the sample rate.

## Session and HTTP API

A client discovers the server with `GET /api/server`. A new client pairs with
`POST /api/pair` and a JSON body containing the six-digit code. The response contains a
client token, which subsequent requests send as `Authorization: Bearer <token>`.

The current JSON API is:

| Request | Purpose |
| --- | --- |
| `GET /api/server` | Server name |
| `POST /api/pair` | Exchange the pairing code for a token |
| `GET /api/apps` | List applications and session state |
| `POST /api/start` | Start or resume an application |
| `GET /api/controls` | Describe touch controls |
| `GET /api/menu` | Get menu choices |
| `POST /api/choose` | Select a menu choice |
| `POST /api/quit` | Stop the running application |

The current implementation is intended for a trusted local network. HTTP and WebSocket traffic
is not encrypted by the server.

## Picture stream

A picture message is binary and little-endian. The first byte is the message kind
(`PICTURE = 1`). The current header is:

| Bytes | Field |
| --- | --- |
| 1 | Message kind |
| 1 | Whether moved tiles may refer to the previous picture |
| 2 | Width |
| 2 | Height |
| 4 | Pixel aspect ratio as an IEEE-754 `f32` |
| 4 | Picture number |
| 4 | Length of the exact-tile section |
| n | Exact-tile section |
| 1 | Number of JPEG image groups |
| ... | JPEG tile groups |

The picture is divided into 32 x 32 pixel tiles. The exact section can skip unchanged tiles, copy
tiles from the previous picture, use moved areas, and encode pixels using recent colors, nearby
colors, runs and the pixel above.

When the exact representation would exceed the current connection budget, heavy tiles may be
placed in JPEG image groups. Those tiles are approximate until a later exact picture repairs
them. The server adapts JPEG quality to the measured budget.

The client sends a JSON message after displaying a picture:

```json
{"shown":42}
```

This acknowledgement is part of pacing. The server uses it to estimate what the client can
display in time and drops obsolete pictures instead of building latency.

## Sound stream

The server first sends a JSON message such as `{"rate":48000}`. Following binary WebSocket
messages are interleaved stereo signed 16-bit PCM samples. The client schedules each chunk with
Web Audio and applies a very small playback-rate correction to follow the server clock.

There is currently no negotiated codec, channel layout, sample format, timestamp, or explicit
sequence number.

## Control messages

Controls are JSON messages on `/play`. Current message kinds include:

- `key`: key code and press/release state;
- `mouseMove`: relative movement;
- `mouseButton`: button press/release;
- `wheel`: wheel steps;
- `pad`: connected gamepads, buttons, triggers and sticks;
- `rumble`: vibration request from server to client;
- `problem`: client-side diagnostic text;
- `shown`: picture display acknowledgement.

The control vocabulary currently follows the browser client's needs rather than a separately
versioned controller model.

## Current transport choice

WebSocket is a good compatibility baseline:

- browsers support it without a native extension;
- Android WebView can use the same client;
- it provides ordered, reliable messages over TCP;
- text and binary messages can share one session;
- HTTP discovery and streaming use one port.

WebSocket is not assumed to be optimal for every future workload. Its TCP foundation means that
loss or congestion can delay later data. Current picture pacing reduces the effect by discarding
obsolete pictures, but does not remove transport head-of-line blocking.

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

### Audio

- Should sound chunks carry timestamps or sequence numbers?
- Would a small jitter buffer improve Wi-Fi playback without unacceptable latency?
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
2. explicit byte order and sample format definitions;
3. sequence numbers and error behavior for every stream;
4. normative limits for message sizes and tile counts;
5. conformance vectors for picture decoding and control messages;
6. a compatibility policy for old clients;
7. a security decision for encrypted transport and pairing-token lifetime.

Until then, this file is an implementation note and a WIP decision record.
