# Desktop and dock runtime measurements

The largest measured saving came from caching the widgets around the ASCII hero. The release profile, playback settings, Win key handler and taskbar guard are unchanged.

## Idle states

| Animation | Dock | CPU before → after | GPU 3D before → after | Working set, MiB | Private memory, MiB |
| --- | --- | ---: | ---: | ---: | ---: |
| Playing | Hidden | 1.97% → 0.94% | 2.66% → 2.31% | 101.1 → 90.5 | 49.7 → 46.2 |
| Paused | Hidden | 0.24% → 0.12% | 0.01% → 0.00% | 98.1 → 86.0 | 46.3 → 41.5 |
| Paused | Open | 0.53% → 0.14% | 0.03% → 0.00% | 102.8 → 89.1 | 50.4 → 44.2 |
| Playing | Open | 1.83% → 1.03% | 2.74% → 2.30% | 106.4 → 94.3 | 54.5 → 49.5 |

## Findings in priority order

1. **Desktop rendering.** The baseline rebuilt the desktop 206 times for 205 hero rasters in 12 seconds. GPUI still visits the window root. Separate cached layers keep the existing stacking order and reuse layout and paint for shortcuts, clock, Spotify and notes. Immediately after that change the shortcut list was built four times across 203 rasters. The note already cached text measurements. Editing and media changes still invalidate the layers.
2. **Image uploads.** Transparent margins accounted for about 42% of this clip's BGRA image bytes. Cropping on pixel-aligned boundaries reduced the average from 1.98 MiB to 1.14 MiB per frame. The visible grid and detail stay the same. Savings depend on the image and scale. An opaque animation can use the entire texture.
3. **Hidden dock.** The stationary hidden loop went from 238 to 39–40 iterations per 12 seconds. Mouse notifications interrupt the wait. The app does not inspect raw input data. Motion, the trigger strip, open dock, remote sessions, touch devices and registration failures use the original 50 ms polling path. Shell and taskbar checks still run about every 300 ms. The first trial woke too often near the deadline. Rounding waits up to whole milliseconds fixed that regression.
4. **Window enumeration.** One initial scan warms the icons. After that the worker sleeps while hidden and refreshes immediately on reveal, including Start. The final run recorded zero scans during both hidden intervals and ten scans in each open interval. The CPU difference from this change alone was small.
5. **Radio and image ownership.** Control Centre owns the device watcher. Closing it drops the receiver and stops the next polling cycle. Bluetooth inventory refresh requires an open picker. Wi-Fi scans and connection retries are on demand. No continuous radio subscription was added. Icons, decoded covers and rendered frames already use shared references. A 112 × 112 cover uses up to 49 KiB of decoded BGRA data and a 48 × 48 icon uses 9 KiB, excluding driver allocations. The 209-frame clip uses 18.60 MiB on disk and maps at most 12 RGB grids, about 1.07 MiB of source data, per playback window.

## Intermediate runs

Each row adds one change to the previous row. Values are means for the playing desktop with the dock hidden. The rejected early-wakeup trial is omitted.

| Change | CPU | GPU 3D | Working set, MiB | Rasters in 12 s |
| --- | ---: | ---: | ---: | ---: |
| Baseline | 1.966% | 2.664% | 101.09 | 205 |
| Cached layers | 1.155% | 2.597% | 90.25 | 203 |
| Mouse wake | 1.010% | 2.629% | 90.71 | 198 |
| Trim transparent margins | 0.988% | 2.408% | 90.56 | 200 |
| Suspend hidden window scans | 0.938% | 2.305% | 90.54 | 193 |

## Test conditions and limits

- The same local development profile was used throughout. A temporary instrumented preview ran beside the normal app with its own layout, no global hotkeys or taskbar ownership, and an empty note. The benchmark forced the dock state using simulated cursor coordinates. It disabled auto-pause and battery throttling only in the preview. It did not measure physical mouse latency.
- The imported source had 288 × 108 RGB cells. The layout used 250% detail, 250% size, contrast 0.75 and a 20 FPS setting. Actual raster counts varied across runs. The timings include normal Windows scheduling and desktop activity.
- Each run used a four-second warm-up and four 12-second phases in table order. Averages use the middle eight seconds of each phase, with seven or eight samples depending on counter timing. CPU is process time divided by elapsed time and eight logical processors. GPU is the Windows per-process 3D engine counter. Working set includes shared pages. Private memory measures committed private bytes.
- These are short observations on one PC. Small variations, particularly near zero, can be noise. For a longer live check, run `./monitor-memory.ps1 -IntervalSeconds 10 -Samples 360 | Export-Csv -NoTypeInformation idle.csv` in PowerShell with the app running. Keep the same clip, window coverage, power mode, playback rate and dock state when comparing builds.
- The standard suite passed 63 tests. A separate fixture test imported and reloaded a 30-frame GIF and a 450-frame video. Normal shutdown restored the native taskbar, and relaunch started the recovery helper. Forced termination and physical Win-key combinations were not exercised during profiling.
