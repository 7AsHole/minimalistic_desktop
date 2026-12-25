# Minimalistic Desktop

A customizable Windows desktop and auto-hiding dock built with Rust and GPUI. Keep Spotify controls, notes, shortcuts and a looping ASCII animation on your desktop. Hover at the bottom edge to see running apps and system controls.

**[Download the Windows x64 beta](https://github.com/7AsHole/minimalistic_desktop/releases/download/v0.1.0-beta.1/Minimalistic-Desktop-v0.1.0-beta.1-windows-x64.zip)** · [Release notes and checksums](https://github.com/7AsHole/minimalistic_desktop/releases) · [Report a bug](https://github.com/7AsHole/minimalistic_desktop/issues/new)

## Try it on Windows

This is an unsigned test build for 64-bit Windows. You don't need Rust, Python or an installer.

1. Download the **windows-x64.zip** asset. The GitHub source archives contain code only.
2. Extract the whole ZIP to a writable folder. Keep **Minimalistic Desktop.exe** and **minimalistic_taskbar_restore.exe** together.
3. Double-click **Preview.cmd** to see the desktop for about 14 seconds with the Windows taskbar and normal shortcuts left alone. Let the preview close before starting the full app.
4. Launch **Minimalistic Desktop.exe** for the full experience. The dock temporarily hides the primary Windows taskbar. Tap **Win** for the custom Start panel or **Ctrl+Esc** for Windows Start.

To keep the Windows taskbar during a longer test, open PowerShell in the extracted folder and run

~~~powershell
& '.\Minimalistic Desktop.exe' --keep-taskbar
~~~

If Windows reports a missing `VCRUNTIME140.dll`, install the [Microsoft Visual C++ x64 Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe). If a device is managed by your organization, follow its software policies. The beta is unsigned and Windows may show a publisher warning.

## Controls

| Action | Control |
| --- | --- |
| Show the dock | Hover at the bottom edge outside fullscreen apps |
| Open or close Start | Win, Alt+S or the Windows logo on the left |
| Search or pin apps | Type in Start, or right-click an app under All apps |
| Open the volume mixer | Alt+V, even with the dock hidden |
| Toggle microphone mute | Alt+M and check the confirmation popup |
| Open Control Centre | Click volume on the right island |
| Open the calendar | Click the clock |
| Preview windows | Hover over a running app, then click a preview to switch |
| Customize widgets | Right-click the desktop, adjust a widget and click Done |
| Control Spotify | Drag the progress and volume bars, or use the playback buttons |
| Quit | Click volume, then **Quit app** |

**Taskbar recovery** — Quitting restores the Windows taskbar. The separate helper also restores it if the app crashes. If both processes have stopped and the taskbar is still missing, run `minimalistic_taskbar_restore.exe` directly.

## Make it yours

- **ASCII hero** — Try the built-in jellyfish or import a PNG, JPEG or GIF. For video import, install [FFmpeg](https://ffmpeg.org/download.html) separately and put `ffmpeg.exe` beside the app or on PATH. Size changes the widget dimensions. Detail changes the number of characters. Click **Done** to save.
- **Spotify** — Start playback in Spotify so Windows exposes the media and audio sessions.
- **Profiles** — Layout, imported artwork and Start pins live under `%LOCALAPPDATA%\MinimalisticDesktop`. Keep a copy of `saved_note.txt` and `pins.json` when replacing the extracted folder. For a separate profile, set `MD_DESKTOP_DIR` to an absolute writable directory before launch. `MD_PINS` overrides the pins path.
- **Updates and removal** — Quit before replacing files. Extract updates to a fresh folder and keep the recovery helper from the same ZIP. To uninstall, quit and remove the extracted folder after backing up your notes and pins. The local profile remains available for future runs.

## Help test the beta

Try opening Start while a fullscreen game is running, then switch to Windows Start with Ctrl+Esc. A brief overlap has occurred during fast focus changes. The latest timing fix still needs in-game verification. Also check Win+R, the mixer, widget positions after restart and taskbar restoration on quit. Wi-Fi discovery and Bluetooth controls depend on Windows permissions, the adapter and the device.

[Open an issue](https://github.com/7AsHole/minimalistic_desktop/issues/new) with the release version, Windows build, display scaling, steps to reproduce, what you expected and what happened. For game-related issues, include the window mode. Crop out private notes, account details and network names from screenshots.

## Build from source

Install Rust with the Windows MSVC toolchain, Visual Studio C++ Build Tools and the Windows SDK. Close any running copy before rebuilding. From the repository root in PowerShell, run

~~~powershell
.\build.ps1 -Release
cargo test --locked --manifest-path .\minimalistic_gpui\Cargo.toml
~~~

The script prints the executable path and respects `CARGO_TARGET_DIR`. Omit `-Release` for the development build. See the [desktop guide](https://github.com/7AsHole/minimalistic_desktop/blob/main/minimalistic_gpui/README.md) for more controls and testing options. The [prototype branch](https://github.com/7AsHole/minimalistic_desktop/tree/prototype) preserves the original Python implementation.
