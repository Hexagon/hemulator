# Hemulator for Samsung TVs

Plays the games of [`hemu-server`](../../crates/frontend/server/README.md) on a Samsung TV. The menu is a web page (`app/`), and the stream is C++ in WebAssembly (`src/` and [`core`](../core/README.md)) with Samsung's sockets and video player.

It is made for TVs from 2022 (Tizen 6.5) and later. **It has not run on a TV yet.** The menu is tested in Chromium, and the protocol against a real server on a computer.

## Use

Start `hemu-server FOLDER` on a computer in the same network. Add its address in the app, and type the PIN from the TV on the computer.

| Remote | In the menu | In a game |
|---|---|---|
| Arrows, OK | Choose, open | Arrow keys, Enter |
| Back | Go back | Menu: go on, leave or end the game |
| Red, green, yellow, blue | | X, Z, Shift, Enter |

Gamepads and keyboards connected to the TV work too. Select and Start together for a second open the menu.

## Install it on a TV

Only apps signed for your own TV can be installed. This needs a free Samsung account and [Tizen Studio](https://developer.samsung.com/smarttv/develop/getting-started/setting-up-sdk/installing-tv-sdk.html) with the TV extension, the certificate extension and the Web CLI.

1. Get the folder of the app: build it as below, or download `hemulator-tv` from the latest run of [Clients](https://github.com/Hexagon/hemulator/actions/workflows/clients.yml) and unpack it.
2. On the TV: open Apps, go to App Settings and type 12345. Switch on Developer mode, type the address of your computer, and restart the TV.
3. Connect the computer to it: `sdb connect ADDRESS_OF_THE_TV`
4. Make a certificate profile of the type Samsung, TV, in Tizen Studio's Certificate Manager. It reads the ID of the connected TV. [Samsung's guide](https://developer.samsung.com/smarttv/develop/getting-started/setting-up-sdk/creating-certificates.html)
5. Sign and install, with the name of the profile, and the name of the TV from `sdb devices`:

```
tizen package -t wgt -s PROFILE -- FOLDER_OF_THE_APP
tizen install -n Hemulator.wgt -t NAME_OF_THE_TV -- FOLDER_OF_THE_APP
```

## Build

Needs Linux, CMake 3.21, and [Samsung's Emscripten 1.39.4.7](https://developer.samsung.com/smarttv/develop/extension-libraries/webassembly/download.html). Ordinary Emscripten lacks the sockets and the player. It is from 2021 and needs the library `libxml2.so.2`, which Ubuntu has up to 24.04, and with Python 3.12 or later also `setuptools`.

```
(cd emsdk && ./emsdk activate latest-fastcomp)
clients/tizen/build.sh emsdk
```

The app is then in `clients/tizen/build/app`.

`node clients/tizen/tests/menu.js` goes through the menu in Chromium with Playwright. `tests/starts.js` starts the built app and lets it make its certificate.

## What is missing

- Games are found by address only, and it does not connect again by itself (#1484).
- H.264 only, up to 1080p with 60 pictures per second.

## References

- [Samsung's WebAssembly documentation](https://developer.samsung.com/smarttv/develop/extension-libraries/webassembly/overview.html): sockets, and the Elementary Media Stream Source
- [Gamepads](https://www.w3.org/TR/gamepad/) (W3C)
- Licenses of what the built app contains: `licenses.txt` in it, written by `build.sh`
