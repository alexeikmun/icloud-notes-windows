# iCloud Notes for Windows

[![Release](https://img.shields.io/github/v/release/taylorivanoff/icloud-notes-windows)](https://github.com/taylorivanoff/icloud-notes-windows/releases)
[![Downloads](https://img.shields.io/github/downloads/taylorivanoff/icloud-notes-windows/total)](https://github.com/taylorivanoff/icloud-notes-windows/releases)
[![License](https://img.shields.io/github/license/taylorivanoff/icloud-notes-windows)](LICENSE)

iCloud Notes desktop app for Windows. Loads [icloud.com/notes](https://www.icloud.com/notes) in a native **Tauri / WebView2** shell.

<img width="1282" height="832" alt="{AF701B39-BCA5-4E4B-88FA-26BFB678E257}" src="https://github.com/user-attachments/assets/38efb33b-0dfa-4502-9891-0ab7d6cf37bf" />

## Features

- **Safari user-agent** - Apple web session compatibility
- **Cookie persistence** - stay signed in across restarts
- **Deep link** - `icloud-notes://` protocol handler

## Installation

1. Download the latest installer from [Releases](https://github.com/taylorivanoff/icloud-notes-windows/releases)
2. Run the installer (WebView2 Runtime is used if already installed; otherwise the bootstrapper downloads it)
3. Sign in with your Apple ID

## Staying signed in

On a private PC, leave **Keep me signed in** checked. The app selects it when it recognizes Apple's sign-in form. If Apple asks whether to trust this browser, choose **Trust** only on a PC you control.

Closing the window keeps your session. The app can keep eligible session-only cookies locally for up to 399 days. Cookies with an explicit expiry keep that date. Apple can require sign-in or verification sooner, including when [Advanced Data Protection](https://support.apple.com/en-us/102630) is enabled.

The app hides the iCloud toolbar. To revoke all web sessions, including this one, open iCloud.com in a browser and use [iCloud Settings → Sign Out Of All Browsers](https://support.apple.com/guide/icloud/sign-in-and-use-icloudcom-mm281e3e7d/icloud).

While open, even minimized, the app checks the session about every 45 minutes and retries temporary connection failures after five minutes. Apple decides whether to renew it.

The app exits when closed. For an optional check while closed, run the installed executable with `--refresh-session`, for example as a daily Windows Task Scheduler action under your own account while logged in. This opens a hidden WebView2 window, checks an existing session, and exits. No scheduled task is installed automatically.

## Security & authentication

This app is **not affiliated with Apple**. It is an unofficial desktop wrapper around Apple’s web UI.

- You sign in on Apple’s own pages inside the WebView2 window
- Your Apple ID password is never collected by this app
- WebView2 stores cookies in the app’s profile under `%APPDATA%\io.github.taylorivanoff.icloud-notes\webview`. On upgrade, the app imports eligible cookies from the old `cookies.json` once and removes that plaintext backup after migration.

## Development

Requires Rust (MSVC), WebView2, and Node.js (or Bun).

```bash
npm install
npm run dev
```

### Release build

```bash
bun run release
```

Installer output: `src-tauri/target/release/bundle/nsis/`

## License

[MIT](LICENSE)
