# Clients

Programs that play what [`hemu-server`](../crates/frontend/server/README.md) streams: they show the picture, play the sound and send back the controls. They are not part of the Cargo workspace, since each device has its own tools.

| Folder | What it is |
|---|---|
| [`core`](core/) | The protocol in C++, the same for all devices |
| [`tizen`](tizen/) | The app for Samsung TVs |

`.github/workflows/clients.yml` builds and tests them when they or `crates/stream` change.
