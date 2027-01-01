# The app for phones and computers

The web page of [`hemu-server`](../../crates/frontend/server/README.md) ([`crates/stream/web`](../../crates/stream/web)) as an app that a browser can install. It is at https://hemulator.56k.guru/play/, and `pages.yml` puts it there with the site.

Browsers only install apps from addresses with https. A server at home has none, and a certificate of its own would have to be installed on each device first. So the app comes from the site, and the page in it talks to the server at home. Chromium allows that since version 147, for addresses like 192.168.1.20 and names that end with `.local`, when the player allows the app to reach the local network. Safari and Firefox do not.

The server accepts the app without a code, as its own page: see `neighbor.rs`. It checks the address of the page, which a browser does not let others claim.

| File | What it does |
|---|---|
| `app.webmanifest` | Name, icons and full screen |
| `worker.js` | Starts the app when there is no internet |
| `build.py` | Puts the app together |

The app is newer than the server when that is not updated. It has to work with every released version of it.

## Testing

`build.py FOLDER`, and serve the folder with https. Chromium takes a server on the same computer for one on the internet with `--ip-address-space-overrides=127.0.0.1:443=public`, and then asks as it does on a phone.

## References

- [Local Network Access](https://developer.chrome.com/docs/modern-web-guidance/guides/security/local-network-access), and [the one for WebSockets](https://groups.google.com/a/chromium.org/g/blink-dev/c/O6GMKt44Ups)
- [What it takes to be installable](https://web.dev/articles/install-criteria)
- [Web Application Manifest](https://www.w3.org/TR/appmanifest/)
