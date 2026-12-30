# Connect a CueThread developer build to Chrome

The optional helper registers a Native Messaging host for **Google Chrome stable and the current OS user**. Running a normal build, installing the extension, or printing the origin leaves Chrome’s host settings unchanged. Run these commands from the repository root with Python 3.9 or later.

## Build and register

The helper computes the extension ID from the public key in `extension/manifest.json`. Use that same origin when compiling the app. The host checks the exact origin passed by Chrome and rejects connections in builds with the `private-cli` feature.

On macOS, build an app bundle and register its executable. Keep the bundle in place after registration.

```sh
export CUE_CHROME_ORIGIN="$(python3 support/chrome-host.py origin)"
CUETHREAD_APP_OUTPUT=dist/CueThread-Chrome.app bash support/build-app.sh
python3 support/chrome-host.py install "$PWD/dist/CueThread-Chrome.app/Contents/MacOS/CueThread"
unset CUE_CHROME_ORIGIN
```

On Linux, set the same environment variable before building. Register the executable from the build you intend to use. For example, for a developer checkout with the desktop dependencies installed, run

```sh
CUE_CHROME_ORIGIN="$(python3 support/chrome-host.py origin)" cargo build --locked --bin cue-thread
python3 support/chrome-host.py install "$PWD/target/debug/cue-thread"
```

On Windows, use PowerShell. Keep the executable with its required resources.

```powershell
$env:CUE_CHROME_ORIGIN = (py -3 support/chrome-host.py origin)
cargo build --locked --bin cue-thread
py -3 support/chrome-host.py install .\target\debug\cue-thread.exe
Remove-Item Env:CUE_CHROME_ORIGIN
```

Only register a trusted CueThread executable. The helper checks that the file exists and is executable. It does not launch it. A later rebuild at the same path can change which binary Chrome launches. Rebuild with the origin set to keep pairing available.

## Verify the connection

1. Load the unpacked `extension/` directory in `chrome://extensions`. Its ID should match the ID printed by `python3 support/chrome-host.py origin`.
2. In CueThread’s side panel, open **Settings** and choose **Connect** next to **Desktop app**. Grant Chrome’s optional Native Messaging permission. The extension checks the host handshake.
3. For desktop-first sharing, start a live translation in this same build. Choose **Share with Chrome**, then **Follow session** in the side panel within 90 seconds. The app shares new captions, including microphone captions when enabled. Stop sharing or end the session to disconnect.
4. To translate a tab with the Mac app, enable **Translate with the app** and start translation in the side panel. The host uses the desktop app’s saved models, including a compatible quick selection, and its speaker label setting. It checks the selected pair for automatic recognition and the requested translation language before receiving audio. It needs no Chrome speech model or translation pack. To switch models, stop translation, change the selection in the app and start again. The host shares model files with the desktop app. A second translation session uses separate memory.
5. Turn off **Translate with the app** to process audio in Chrome and mirror the text in CueThread. This is also how tab translation works on Windows and Linux. Closing the mirror leaves Chrome running. Closing the window that processes audio ends that session.

In the paired window, microphone capture is off by default and available only with desktop recognition. Stop the session, then choose **Save** to keep a text record. Closing the connection discards the unsaved desktop draft.

## Remove the registration

Disconnect in the side panel to revoke the extension permission. Close any active paired window and run the following command to unregister the host. On Windows, substitute `py -3` for `python3`.

```sh
python3 support/chrome-host.py remove
```

Removal preserves CueThread, the extension, saved sessions, and models. To switch binaries or change the extension public key, remove the previous registration first. If an existing manifest or Windows key differs from the helper’s expected registration, the helper refuses to replace or delete it.

## Registration locations

The helper follows [Chrome’s Native Messaging registration rules](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging). It writes `com.cuethread.chrome.json` with one allowed extension origin and an absolute executable path.

| Platform | Manifest directory |
| --- | --- |
| macOS | `~/Library/Application Support/Google/Chrome/NativeMessagingHosts` |
| Linux | `$XDG_CONFIG_HOME/google-chrome/NativeMessagingHosts` or `~/.config/google-chrome/NativeMessagingHosts` |
| Windows | `%LOCALAPPDATA%\CueThread\NativeMessagingHosts` |

On Windows the default value of `HKCU\Software\Google\Chrome\NativeMessagingHosts\com.cuethread.chrome` points to the manifest. System-wide Chrome settings and other browsers are untouched.

Run `python3 tests/test_chrome_host.py` for isolated registration tests. They use temporary directories and a simulated Windows registry.

On macOS, the following check launches the paired build in a temporary home directory and closes it from each end of the connection. It runs without Chrome, model downloads or audio capture.

```sh
xcrun swift tests/chrome/lifecycle.swift dist/CueThread-Chrome.app/Contents/MacOS/CueThread "$(python3 support/chrome-host.py origin)"
```
