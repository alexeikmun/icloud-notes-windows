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

On a private PC, leave **Keep me signed in** checked. The app selects it when it recognizes Apple's sign-in form, and always asks Apple for the extended login, including when you sign in another way such as a passkey. If Apple asks whether to trust this browser, choose **Trust** only on a PC you control.

After sign-in, the app checks for new session cookies every 15 seconds. It waits one extra check for sign-in to finish, then saves eligible session-only cookies in WebView2. Closing the window also triggers a save. The 399-day local storage limit applies only to those cookies. Apple’s explicit expiry dates still apply. A trusted browser can still require a fresh sign-in, including when [Advanced Data Protection](https://support.apple.com/en-us/102630) is enabled.

The app hides the iCloud toolbar. To revoke all web sessions, including this one, open iCloud.com in a browser and use [iCloud Settings → Sign Out Of All Browsers](https://support.apple.com/guide/icloud/sign-in-and-use-icloudcom-mm281e3e7d/icloud).

While open, even minimized, the app checks with Apple about every 45 minutes. It can check sooner when a login cookie is close to expiry and retries temporary connection failures after five minutes. Apple decides whether to renew the session.

The app exits when closed. Running the executable with `--refresh-session` checks an existing session in a hidden WebView2 window. Exit code 2 means no login was available. A successful validation alone does not prove Apple extended the login.

### Optional checks while closed

To opt in, create a UTF-8 text file without a BOM named `refresh.pending` under `%APPDATA%\io.github.taylorivanoff.icloud-notes`. Put the installed executable’s full path on its own line. Only that copy will act on the request.

After sign-in, the app compares the login cookie’s expiry before and after a successful check. It creates a Windows task only if Apple moves the expiry later and the login will last past the next check. The result is in `refresh-status.txt` beside the request. It contains timing information only, with no cookie values or account details.

The task runs every 45 minutes while you’re logged into Windows and online. It does not wake the PC. Sleep, network outages, or Apple’s session limits can still lead to sign-out. To cancel before activation, remove `refresh.pending`. After activation, delete **iCloud Notes - Session Refresh (your Windows username)** in Task Scheduler to stop checks, including before uninstalling.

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
