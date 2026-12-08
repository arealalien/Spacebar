# Spacebar

Spacebar is a customizable Windows 11 dock built with React, TypeScript, Tauri v2, and Rust. It runs on the primary monitor and hides the Windows taskbar while it is open by default.

## Run on Windows

The project needs Node.js, the Rust MSVC toolchain, Microsoft C++ Build Tools with **Desktop development with C++**, and Microsoft Edge WebView2. See the [Tauri Windows prerequisites](https://v2.tauri.app/start/prerequisites/#windows).

From this directory in PowerShell:

```powershell
npm.cmd ci
npm.cmd run tauri dev
```

The launcher detects the local Rust toolchain in `.toolchain` if present. Otherwise it uses Cargo from your `PATH`.

To try the settings and a sample dock in the browser, run `npm.cmd run dev` and open `http://127.0.0.1:1420`. To create a Windows installer, run `npm.cmd run tauri build`. Tauri writes the NSIS installer under `src-tauri/target/release/bundle/nsis/`.

## Try hand gestures on Windows

The optional prototype processes video locally with MediaPipe Hand Landmarker. Prepare it from the repository with Python 3.10 or newer and PowerShell. [MediaPipe hand tracking](https://developers.google.com/edge/mediapipe/solutions/vision/hand_landmarker?tab=Python)

```powershell
py -3 scripts/setup_hand_gestures.py
```

Setup installs the camera packages in a local `.venv` and downloads the tracking model. It checks the model without opening the camera. For an installed Spacebar release, extract its **Source code** archive and run `py -3 scripts/setup_hand_gestures.py --installed` from the extracted folder.

Open **Settings → Gestures**, choose a **Camera source**, and select **Start camera**. The mirrored live preview shows the tracked hand, pointer, and gesture state. Hiding the preview or closing Settings stops the preview while gesture tracking continues.

Choose **Dock** under **Control mode** to navigate apps. Hold a peace sign for about half a second to reveal the dock, then move your index finger along the dock to browse apps. Relax your hand and point again to reposition. After highlighting an app, hold an open palm to show its open windows when **Window previews** is enabled. Point again or lower your hand to close the preview. Pinch and release to open the highlighted app.

Choose **Mouse** to control the Windows pointer across the display it is on when you hold a peace sign. Point with your index finger and move your hand in both directions to steer. Pinch and release to click, then point again to keep moving. Lower your hand or move your mouse to stop gesture control. The **Gesture cursor** switch controls the white blob and fading trail at the pointer in Mouse mode.

Select **Start calibration** to teach Spacebar a comfortable pointing range. In Mouse mode, calibrate **Horizontal** and **Vertical** separately. Practice stays inside Settings and saves ranges per camera source. Use **Reset range** to restore default sensitivity. Choose **Stop camera** to switch off the webcam. Start it again after a Windows lock or an app restart.

To test the gesture logic without a webcam, run `py -3 -m unittest discover -s scripts -p test_hand_gestures.py`.

## Install and update Spacebar

Download the Windows x64 setup `.exe` from the [latest Spacebar release](https://github.com/arealalien/Spacebar/releases/latest) and run it. Spacebar 0.6.8 and later check for updates without a GitHub account or token. If you use an earlier version, run the latest installer once to switch to the public update feed.

Spacebar checks the latest published release when it starts, even when it starts into the dock at sign-in. When a newer version is available, a notice with a **Download** button appears above the version label in Settings. Once the download has passed signature verification, **Install update** starts the installer and restarts Spacebar.

After an in-app update, Settings shows a versioned **What’s new** tab until you dismiss it. The Windows release workflow bundles the notes from the matching GitHub draft. When creating a draft, it uses a bullet list in `release-notes/vX.Y.Z.md` if available, or GitHub’s generated notes.
