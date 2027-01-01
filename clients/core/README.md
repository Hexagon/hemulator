# The common part of the clients

The client side of the protocol that [`emu_stream`](../../crates/stream/README.md) speaks, which is the one of Moonlight. C++17 without exceptions. It knows nothing of screens: the device gives it an object that takes compressed pictures and decoded sound.

| File | What it does |
|---|---|
| `server.h` | Pairing, the list of games, start and quit |
| `stream.h` | A running game: starts the rest and ends it |
| `rtsp.h`, `control.h`, `input.h` | Agreement on the stream, the control channel, and controls |
| `video.h`, `audio.h`, `recovery.h` | Puts packets together, and repairs lost ones |
| `http.h`, `net.h`, `enet_sockets.cpp` | Requests, and sockets that also work on a TV |
| `crypto.h`, `bytes.h` | Certificates and ciphers, reading and writing of bytes |

## Build and test

Needs CMake 3.21, Ninja and a C++ compiler. It downloads its libraries, with fixed checksums.

```
cmake -S clients/core -B build/clients -G Ninja
cmake --build build/clients
build/clients/client_tests
cargo build -p emu_stream --example pattern
python3 clients/core/tests/with_server.py target/debug/examples/pattern build/clients/hemu-client
```

The last one pairs with a real server and plays from it. `hemu-client` (`tests/terminal.cpp`) also works by hand with `hemu-server`, and writes picture and sound to files.

## References

- [Mbed TLS](https://github.com/Mbed-TLS/mbedtls) (Apache 2.0 or GPL 2.0, used under Apache 2.0), [ENet](http://enet.bespin.org/) (MIT) and [Opus](https://opus-codec.org/) (BSD 3-Clause), downloaded by the build and not changed
- The protocol: the sources listed in [`emu_stream`](../../crates/stream/README.md)
