# Hemulator for Samsung TVs

Plays the games of [`hemu-server`](../../crates/frontend/server/README.md) on a Samsung TV. The app is the web page of the server ([`crates/stream/web`](../../crates/stream/web)) and a file that makes it an app, so there is nothing to compile.

It is made for TVs from 2022 (Tizen 6.5) and later. It has been installed on one from 2025, which has Tizen 10 and Chromium 130. To try without installing anything, open the address of the server in the browser of the TV.

## Use

Start `hemu-server FOLDER` on a computer in the same network. Add its address in the app.

| Remote | In the menu | In a game |
|---|---|---|
| Arrows, OK | Choose, open | Arrow keys, Enter |
| Back | Go back | Menu: go on, leave or end the game |
| Play/Pause, channel up, channel down | | X, Z, Shift |
| Red, green, yellow, blue | | X, Z, Shift, Enter |

For a PC the arrows move the mouse, Play/Pause is the right button, and channel up opens a keyboard. Gamepads and keyboards connected to the TV work too. Select and Start together for a second open the menu.

## Install it on a TV

Only apps signed for your own TV can be installed. This needs a free Samsung account and [Tizen Studio](https://developer.samsung.com/smarttv/develop/getting-started/setting-up-sdk/installing-tv-sdk.html) with its command line tools, Certificate Manager and Samsung's certificate extension. The TV extension is not needed. Tried with Tizen Studio 6.1 and certificate extension 2.0.75.

1. Put the app together with `python clients/tizen/build.py`. It is then in `clients/tizen/build/app`.
2. On the TV: open Apps, go to App Settings and type 12345. Switch on Developer mode, type the address of your computer, and restart the TV.
3. Connect the computer to it: `sdb connect ADDRESS_OF_THE_TV`
4. Make a certificate profile of the type Samsung, TV, in Tizen Studio's Certificate Manager. It reads the ID of the connected TV. [Samsung's guide](https://developer.samsung.com/smarttv/develop/getting-started/setting-up-sdk/creating-certificates.html)
5. Sign and install, with the name of the profile, and the name of the TV from `sdb devices` (or `-s ADDRESS_OF_THE_TV:26101` instead of `-t`). The last line starts it:

```
tizen package -t wgt -s PROFILE -- clients/tizen/build/app
tizen install -n Hemulator.wgt -t NAME_OF_THE_TV -- clients/tizen/build/app
tizen run -p HemulatorT.Hemulator -t NAME_OF_THE_TV
```

To see its errors in Chromium on the computer, `sdb shell 0 debug HemulatorT.Hemulator` starts it and shows a port. After `sdb forward tcp:9223 tcp:PORT`, open `chrome://inspect` and add `localhost:9223`. Errors are also in the log of the server.

## References

Samsung's documentation: [config.xml](https://developer.samsung.com/smarttv/develop/guides/fundamentals/configuring-tv-applications.html), [remote control](https://developer.samsung.com/smarttv/develop/guides/user-interaction/remote-control.html) and [AppCommon](https://developer.samsung.com/smarttv/develop/api-references/samsung-product-api-references/appcommon-api.html)
