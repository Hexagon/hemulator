# emu_stream

Streams picture and sound to clients on the network, and takes their input. It speaks the protocol of [Moonlight](https://moonlight-stream.org), so that Moonlight's own clients work too.

It knows nothing about emulators. A `Host` has the apps to choose from, and gets a `Stream` when a client is ready: give it H.264 and stereo sound with 48,000 frames per second, and read what the player does.

| What | How |
| --- | --- |
| Pairing, list of apps, launch | HTTP on port 47989, HTTPS with the certificate of the client on 47984 |
| Settings of the stream | RTSP on TCP port 48010 |
| Picture | H.264 in RTP on UDP port 47998, 20 % extra packets that replace lost ones |
| Sound | Opus, 128 kbit/s, in RTP on UDP port 48000, encrypted if the client wants, 2 extra packets for each 4 |
| Input and rumble | ENet on UDP port 47999, always encrypted |

The picture is not encrypted. One client at a time. No HEVC, AV1, HDR, surround sound, touch or motion yet, and clients do not find the server by themselves.

## Testing it with a Moonlight client

```text
cargo run -p emu_stream --example pattern -- keys
```

Add the computer in the client, and type its PIN in the terminal. The client shows colors with a line that moves and plays a tone, and the terminal shows what you press. Tried with Moonlight Embedded 2.7.1 on Linux: pairing, a wrong PIN, 720p and 1080p, keyboard and mouse, resume and quit, and lost packets (5 % of the picture, every third packet of the sound). Not tried: a real gamepad, and other clients.

## References

- [Protocol documentation of Wolf](https://games-on-whales.github.io/wolf/stable/protocols/index.html) (MIT)
- [Moonshine](https://github.com/hgaiser/moonshine) (BSD-2-Clause), for the facts that Wolf's documentation leaves out: the fields of the packets, and the matrix for the parity of the sound
- AES: NIST SP 800-38A and 800-38D. Certificates: RFC 5280

Moonlight and Sunshine have the GPL. Run them to compare, but never read their source code for this crate.
