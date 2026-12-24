# Minimalistic Desktop

A lightweight Windows desktop overlay and three-island dock built in Rust with GPUI. Customize your desktop with shortcuts, notes, a clock, Spotify controls and a looping ASCII animation.

## Build on Windows

Install Rust with the MSVC toolchain, Visual Studio C++ Build Tools and the Windows SDK. Close any running copy before rebuilding. From a PowerShell prompt in this repository, run

~~~powershell
.\build.ps1
~~~

Launch **Minimalistic Desktop.exe** from the printed output folder. Keep `minimalistic_taskbar_restore.exe` next to it so Windows can restore your taskbar if the app exits unexpectedly. For video imports, place FFmpeg beside the app or on your PATH.

Use `.\build.ps1 -Release` for a release build. The script respects `CARGO_TARGET_DIR`. By default, the output folders are `minimalistic_gpui/target/debug` and `minimalistic_gpui/target/release`.

## Getting started

| Action | Control |
| --- | --- |
| Show the dock | Hover at the bottom of the screen |
| Toggle Start | Win, Alt+S or the left Windows button |
| Open the volume mixer | Alt+V |
| Toggle microphone mute | Alt+M |
| Customize widgets | Right-click the desktop |
| Control Centre or calendar | Click volume or the clock |
| Quit and restore the taskbar | Click volume and select Quit app |

See the [desktop guide](minimalistic_gpui/README.md) for customization, shortcuts and testing. The [prototype branch](https://github.com/7AsHole/minimalistic_desktop/tree/prototype) preserves the original Python implementation.
