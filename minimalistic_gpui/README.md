# Minimalistic Desktop

A Windows desktop overlay and three-island dock built with Rust and GPUI. The desktop window stays behind normal applications. The dock temporarily hides the primary Windows taskbar. Explorer and Windows shortcuts remain available. Use `--keep-taskbar` to leave it visible.

## Start panel

Tap either **Win** key, click the Windows logo on the left island, or press **Alt+S** to toggle the custom Start panel. Win+R and other Windows key combinations pass through. Ctrl+Esc remains available for Windows Start. Type to search pinned shortcuts, Start Menu programs and packaged apps. Use **All apps** or Tab to switch views. Use the wheel, page dots, Page Up or Page Down to change pages, arrows to move and Enter to open. Escape clears search, goes back, then closes the panel. Click outside to dismiss.

Right-click an app in Pinned, All apps or search results to open its file location, pin or unpin it, run it as administrator, or delete it from Start. Windows Settings and packaged apps without a file have limited actions. **Delete from Start** hides the entry without deleting a file or uninstalling anything. Open **Hidden apps** and click an entry to restore it, including its previous pin. This list is saved in `start-hidden.json` beside the layout.

Start scans the current user and shared Windows Programs folders when opened. It recognizes `.lnk`, `.url`, `.exe` and `.appref-ms` files. After adding a program, reopen Start to refresh search. Start begins with your desktop pins and saves changes independently in `start-pins.json` alongside `desktop.json`. Recommended shows up to six recently opened local files. The account and gear buttons open Windows settings. Power actions require confirmation.

## Run

Run `..\build.ps1` from this folder to build **Minimalistic Desktop.exe** and its taskbar recovery helper. Keep `minimalistic_taskbar_restore.exe` beside the app. For development, `cargo build --locked` and `cargo run --locked` use the internal binary name `minimalistic_gpui`. Only one instance runs per Windows session.

The default launch opens both windows. Use `--dock-only` for just the dock. The original Python version lives on the [prototype branch](https://github.com/7AsHole/minimalistic_desktop/tree/prototype).

## Desktop

Right-click empty space to open **Customize desktop**. Drag a widget to move it or drag its lower-right corner to resize it. Shortcuts, Spotify and Notes have independent Width and Height controls in pixels. Choose the widget name to see these controls. Clock and ASCII hero scale proportionally. The guides snap to the center of the display. Drag the panel by its title if it covers the widget. Choose a widget name to change its size and opacity. Click **Shown** or **Hidden** to toggle visibility.

- Click **Done** to save the layout. **Layout saved** confirms the write. The app restores your last saved layout on launch. **Escape** or **Cancel** discards this edit session. **Reset** previews the defaults until you click Done.
- Settings live in `%LOCALAPPDATA%\MinimalisticDesktop\desktop.json`. Positions use a fraction of the space available after accounting for widget dimensions. This keeps widgets within the screen on a different resolution.
- Click a shortcut to launch it. Right-click a shortcut to pin or unpin it. Click the desktop and type a letter or digit to filter shortcuts by first character. The latest key replaces the previous one. Escape or Backspace clears the filter. It also clears after 10 seconds. The list returns to the top 10 seconds after the last scroll, including when the pointer stays over it.
- The Spotify player has playback buttons, a draggable seek bar and a vertical volume slider. Click to seek or drag to preview the time and release to seek. Playback and seeking depend on the Spotify desktop media session. Volume uses its Windows audio session.
- Click **⋯** to collapse Notes into a square button. Click again to restore the text and size. In Customize, select **Notes** to set the outer frame and inset fill separately. Spotify follows the Notes frame color by default. Select **Spotify** and choose a fill to override it, or click **Match Notes frame** to link the colors again. Notes grows with wrapped text and new lines up to 20 lines (428 px), then scrolls with the caret. Manual resizing sets a minimum height. Choose **Auto height** to clear the minimum. Click to place the caret, drag to select text, or extend a selection with Shift+click or Shift+arrow keys. Ctrl+A selects all, Ctrl+C copies and Ctrl+X cuts. Typing or pasting replaces the selection. Arrow keys move the caret, Home and End jump to the beginning or end, Ctrl+V pastes and Escape leaves editing. Enter evaluates a simple arithmetic line such as `4 + 3 * 2`. Shift+Enter inserts a line break. The desktop shares the original repository's `saved_note.txt` and `pins.json` while the source folder exists.
- Set `MD_DESKTOP_DIR` to an absolute directory for an isolated profile containing settings, artwork, notes and pins. An explicit `MD_PINS` path takes precedence for pins.

### ASCII hero

Select **ASCII hero** in Customize desktop. Use **Detail** with −/+, or scroll over that row, to change the character grid from 75% to 300% in 25% steps. Higher values fit more, smaller characters in the same widget. **Size** controls its dimensions independently up to 250%, constrained by available screen space. **Done** saves both. New imports store one high-resolution grid per frame. Reimport old sources once for full detail. Importing selects and shows the new artwork immediately. Click **Done** to save it. **Use jellyfish** and **Use import** switch sources. Choose color or monochrome, density, contrast, speed, playback direction, loop style and pause. Eco mode caps playback at 8 FPS on battery. Auto-pause uses a visibility check to stop advancing when other windows cover the desktop.

**Import file** converts images or animated GIFs locally. MP4, WebM, MOV, MKV and AVI import uses `ffmpeg.exe` beside the app or on PATH. Choose **Replace file** to load a different video. Clicking **Done** during conversion saves the replacement once it finishes. Failed conversions keep the previous animation. Video imports keep the first 30 seconds at 15 FPS (450 frames). GIFs keep up to 450 frames. Older caches play their first 450 frames. Playback speed changes the loop duration. New imports retain the source aspect ratio through resizing and restarts. Reimport older artwork once to recover its original proportions. Imported animations play at the selected rate. Done saves the converted grid in `desktop.ascii` beside the layout, so the original file is no longer needed for playback.

## Mouse wheel

Hover over any slider and scroll up to increase or forward, down to decrease or rewind. Scroll over the dock's volume button for master volume, or anywhere from the album cover through the playback controls for Spotify volume. Volume changes by two percentage points per step, brightness by five, and Spotify position by five seconds. Brightness applies after a short pause in scrolling. Desktop controls are inactive during layout editing.

## Dock

- Hover over a running app in the middle island for about a quarter second to preview its windows. Each window has its own title and close button. Use the arrows above large groups to change pages. Move onto the preview to keep it open. Click the preview to restore or focus that window, or click **×** to ask it to close. Windows may supply only the last frame for minimized windows or hide protected content.
- The dock starts hidden. Hover at the bottom of the primary display to reveal it. The trigger is 5 physical pixels high, or 2 when maximized. Crossing the Windows taskbar keeps the islands visible. After 350 ms away from the strip, the islands slide down. Move back to the edge to reverse the animation. Fullscreen and borderless foreground windows on the primary display suppress automatic reveal.
- Use the playback buttons for the Spotify desktop app. While the pointer is in the visible dock strip and Spotify has a media session, press comma for previous, period for next or Space for play/pause. These keys are released when you leave the strip or edit Wi-Fi credentials. Scroll over the cover, song or controls to see Spotify's volume percentage. Click the cover to show the slider without changing the volume. Click or drag the slider to adjust the level. Playback controls return 1.5 seconds after scrolling stops or you release the slider.
- The middle island combines existing pins from `pins.json` with app windows grouped by executable name. Minimized windows stay available. Windows hidden by the desktop compositor, shell panels and background tool windows are excluded. Click to launch, switch or minimize. Middle-click requests another instance. The final two icons open the Recycle Bin and Downloads.
- All three islands are 48 px tall. App buttons use original full-color Windows icons by default. A thin line marks running apps. Hover changes the background only. For two-letter labels, use `cargo run --locked -- --labels`.
- Click **volume** for Control Centre. Use the switch on the right of each tile to turn Wi-Fi or Bluetooth on or off. Click the icon or label to open Wi-Fi networks or paired devices. Turning a radio off disconnects devices using it. Windows may ask for permission on first use. A disabled or unavailable adapter cannot be switched from the dock. Use the Spotify buttons for playback. Click the speaker to mute and drag the volume track for master output. Expand the output name and select another device to change the Windows default for normal playback and media. The check mark follows the default output. Apps with their own output routing can continue using their previous device. The dock leaves the dedicated communications role alone. The brightness slider applies on release for WMI-compatible displays. Display settings are available when Windows cannot report brightness.
- The right island shows the battery level and percentage when available. A lightning bolt indicates external power.
- Click the **clock** for a Monday-first calendar. Use the arrows to change months, click a date to select it, or choose Today to return to the current date. The clock shows local time with seconds.
- Only one panel opens at a time. Click its trigger again, click outside it, use its close button, or press Escape to dismiss it.
- Press **Alt+V** to toggle the dedicated volume mixer. Alt+V works while hidden and opens the mixer alone. Drag or scroll over a bar to adjust just that channel. Scroll over the names or percentages to reach additional apps.
- Press **Alt+M** or click the microphone label to toggle the default microphone. A 2.5-second popup reports Mic Muted, Mic Active or Mic unavailable after Windows is queried. Alt+M works without revealing the dock. Repeated presses replace the popup and restart its timer. The output mute button in the mixer is separate.
- Click the **^** on the right island to open the native hidden tray icons above the dock. The dock stays visible until the tray closes. The button appears when Windows exposes the classic notification-area overflow control.
- Click the Windows logo on the left island or press Win to open Start. The dock stays visible while Start is open and hides when Start closes. Bottom-edge hover alone only reveals the dock. Spotify keyboard shortcuts pause while Start is open so you can type in Search. Click volume → **Quit app** to exit and restore the Windows taskbar. The separate taskbar helper restores the taskbar if the dock crashes or you end the dock in Task Manager. If the helper is missing, the taskbar stays visible. To recover after terminating both processes together, run `minimalistic_taskbar_restore.exe` directly. Close in the mixer collapses it.

The mixer groups non-expired sessions by executable on the default Windows output. An idle app can remain listed until Windows expires its session. Apps routed to other outputs and Spotify Connect on another device are outside this mixer.

## Bluetooth

Click **Bluetooth** to expand the paired-device list. If the radio is off, **Turn on** requests access from Windows and enables it. Click **Connect** or **Disconnect** beside a supported Bluetooth audio device. The dock waits for Windows to confirm the playback endpoint state. It does not unpair a device, disable its driver or explicitly change the default output.

The picker checks driver support for Windows Bluetooth audio reconnect and disconnect requests. Other accessories, such as keyboards and mice, show their pairing or connection status only. Use **Refresh** to update the list immediately. Automatic device refresh runs while the picker is open.

## Wi-Fi and playback

Click the Wi-Fi tile label to scan. Select a saved network to reuse its Windows profile, or select a nearby WPA2-Personal, WPA3-Personal or open network to join inside Control Centre. Use **Refresh** to rescan. The check mark indicates the current connection. Windows can restrict nearby results when location access is off. **Location access** opens Windows privacy settings. Until access is allowed, the list shows saved profiles, which may be out of range. **Join manually** accepts an exact network name and security type without a scan.

The password field masks input. The dock passes a temporary profile directly to Windows. **Save network in Windows** is optional and requests a per-user profile after a successful connection. Enterprise networks and captive portal sign-ins require separate setup.

Playback switching uses the undocumented Windows IPolicyConfig interface. If the interface is unavailable, the panel reports an error. Both pickers wait for Windows to report the change before marking a new row.

## Test

Use `cargo run --locked -- --desktop-preview` for a 14-second desktop preview with an empty note. This mode skips layout, note and pin writes.

To monitor a running desktop for a day, run `.\monitor-memory.ps1 | Export-Csv -NoTypeInformation memory.csv` from this directory. The monitor samples memory, CPU, handles and threads once a minute and exits when the app closes.

Run `cargo test --locked` to check desktop layout persistence, animation data, arithmetic, auto-hide, labels, layout, month grids, panel switching, sliders and shortcut routing. Use `cargo run --locked -- --smoke-test` for a 30-second preview. It reveals the dock, opens Control Centre and previews the output, Wi-Fi and Bluetooth pickers, switches to the calendar, previews microphone notifications and shows the mixer. The preview reads device information without registering hotkeys or changing device settings automatically.

Run "cargo test --locked -- --ignored" on a Windows PC with audio, Bluetooth and Wi-Fi to probe the switching interface and enumerate devices and profiles without switching either.
