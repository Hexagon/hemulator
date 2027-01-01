# Hemulator for Android and Android TV

Plays packages from the Hemulator Server (crates/frontend/server) on Android phones, tablets and Android TV. The app is a small native wrapper around the existing client in crates/stream/web: picture deltas and JPEG tiles, Web Audio, WebSockets, pairing, menus and controller messages are not reimplemented.

The app targets Android devices with WebView and Android 8.0 (API 26) or later. It uses touch controls on phones and tablets, and TV navigation plus gamepads on Android TV. The device and server need to be on the same trusted local network.

## Build

Install Android Studio or a recent Android SDK and Gradle. The build uses Android Gradle Plugin 8.7.3 and compile SDK 35.

From the repository root:

    gradle -p clients/android-tv :app:assembleDebug

The Gradle task copies the current files from crates/stream/web into the APK assets before packaging. The debug APK is written to:

    clients/android-tv/app/build/outputs/apk/debug/app-debug.apk

Install it on a connected Android TV or emulator:

    adb install -r clients/android-tv/app/build/outputs/apk/debug/app-debug.apk

## Use

1. Start hemu-server FOLDER on a computer in the local network.
2. Start Hemulator on the TV.
3. Choose Add a server and enter the address shown by hemu-server.
4. Pair with the six-digit code when the server asks for one.
5. Choose a package and connect a gamepad to the TV.

The app allows cleartext HTTP and WebSocket connections because the server is intended for a trusted local network. The server must not be exposed directly to the Internet.

## Controls

The existing web client handles touch, Android TV remote and gamepad input. The activity maps Android gamepad buttons to the same keyboard fallback when WebView does not expose the Gamepad API. The same APK detects TV mode at runtime; there is no separate mobile APK.

## Verification

The build and asset packaging can be checked without a TV. Functional verification still requires an Android TV or Android TV emulator:

- play a package with the remote and a physical gamepad;
- verify picture, sound, rumble, menus, reconnect and server shutdown;
- try a high-resolution or 3D package;
- measure end-to-end delay with a physical display and a high-speed camera.

The issue is not complete until those checks have been done.
