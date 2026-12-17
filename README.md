# MWallpaper

Lightweight, event-driven per-desktop & per-monitor wallpaper manager for Windows 11.

![MWallpaper Preview](Vorschau.png)

## Features
- Assign individual wallpapers or solid colors per virtual desktop and per display
- Live spatial multi-monitor preview with drag-and-drop image support
- Instant switching via Windows kernel registry notifications (`RegNotifyChangeKeyValue`) + warm `IDesktopWallpaper` COM session
- Minimal tray footprint: preview bitmaps and working set are automatically trimmed when hidden in the system tray
- Self-contained per-user Windows installer (`MWallpaper-Setup.exe`) and uninstaller (`MWallpaper-Uninstall.exe`)

## Build
Requires Windows with .NET Framework 4.x (`csc.exe` built into Windows):

```powershell
.\build.ps1
```
