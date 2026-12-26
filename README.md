# MWallpaper

Minimalist, event-driven per-desktop & per-monitor wallpaper manager for Windows 11 — written in Rust as a single native [GPUI](https://www.gpui.rs/) binary.

![MWallpaper Preview](docs/preview.jpg)

## Features
- **Per-Desktop & Per-Monitor Control**: Assign individual images, looping videos, or solid colors to every display on every Windows 11 virtual desktop.
- **Spatial Multi-Monitor Preview**: Proportional live preview canvas with translucent glass hover controls (`Image`, `Video`, `Color`) and drag-and-drop support directly onto any display.
- **Hardware-Accelerated Video Wallpapers**: Plays muted, seamlessly looping `.mp4`, `.webm`, `.mkv`, `.mov`, `.wmv`, `.avi`, and `.m4v` backgrounds behind desktop icons via Windows Media Foundation (`mfplay.dll`) and `WorkerW` — zero external DLLs.
- **Minimalist Continuous HSV Color Picker**: Smooth 2D saturation/brightness canvas, slim hue slider, and direct `#RRGGBB` hex input with live preview.
- **Instant Virtual Desktop Switching**: Event-driven registry notifications (`RegNotifyChangeKeyValue`) paired with a warm dedicated STA `IDesktopWallpaper` COM worker thread.
- **Lightweight Tray Footprint**: Runs quietly in the Windows system tray, releases preview bitmaps when hidden, and supports Windows autostart (`--tray`).
- **Single Self-Contained Binary**: Zero runtime dependencies; automatically imports legacy `Profile.xml` profiles on first launch.

## Build

Requires Rust (`cargo`):

```powershell
cargo build --release
```

The standalone executable is produced at `target\release\MWallpaper.exe`.

### CLI Flags
- `--tray` (or `/tray`) — Start minimized in the system tray.

### Keyboard Shortcuts
- `Ctrl+S` — Save and apply pending changes
- `Ctrl+1..9` — Switch selected virtual desktop
- `Esc` — Close the color picker

## License

Licensed under the [MIT License (with No-Anthropic / No-Claude Restriction)](LICENSE).
