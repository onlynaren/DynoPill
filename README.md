# DynoPill

A lightweight, **100% offline** dynamic island for Windows built in Rust. Pure-black collapsible pill with low idle RAM, zero cloud services, and zero telemetry.

<p align="center">
  <img src="assets/github/hero.png" alt="DynoPill hero preview" width="880" />
</p>

## Download

1. Open the [**Latest Release**](../../releases/latest).
2. Download `dynopill.exe` under **Assets**.
3. Run `dynopill.exe` directly — no installer required.

> Note: Unsigned build. If Windows SmartScreen appears, click **More info → Run anyway** only if you trust the release.

## Features

- **Collapsed Pill & System Alerts** — expands smoothly on hover with spring-tuned pop notifications for **Caps Lock**, **Mute / Unmute**, **Volume**, **Brightness**, **Wi-Fi On / Off**, **Airplane Mode**, **Charger connect/remove**, **Battery 40% / 100%**, **Bluetooth**, and **Word / PDF / Markdown ready**. Displays a live countdown ring while a timer runs and pulsing monochrome bars while media plays.
- **Home** — compact 4-card row (`Clock`, `Now Playing` with artwork, `Controls` for Volume & direct-WMI Brightness, and `Bluetooth`) in a neutral charcoal palette. **Bluetooth** scans nearby devices, lets you connect/disconnect/pair inline, and prioritizes **connected → paired → most connected → recently connected** devices (saved locally in `bt_history.tsv`).
- **Clipboard & Shelf** — two-column view with translucent count badges, highlighted newest copy, rounded `24×24` screenshot thumbnails cached under `%LOCALAPPDATA%\DynoPill\cache\` (low RAM, auto-cleaned on startup), drag-and-drop **Shelf**, and a **macOS Spotlight** search bar with embedded `×` clear button and vector Undo arrow. Press `Space` while hovering an image for Quick Look preview.
- **Documents Converter** — offline **Word → PDF**, **PDF → Word**, and **PDF → `.md`** saved next to the original file, with a compact inline `RECENT` chip strip, ClearType Fluent icons, and LibreOffice fallback. Word COM automation runs in a short-lived `--word` child process so `.NET` never stays resident in memory.
- **Timer** — compact `222 px` layout (idle and active) with optional name input, `5 / 15 / 25 min` presets, custom stepper, macOS amber-glass `Start` button, stopwatch, and glowing countdown ring.
- **System Controls** — compact `2×2` dashboard showing **Memory** (click for top apps), **Storage (`C:`)**, **Battery**, and **Network** speed with live sparkline.
- **Hover-Peek Notch & Drag-Near-Notch** — rounded pill hover highlights with crisp ClearType Fluent icons, plus automatic **Clipboard / Shelf** (with live count badge) and **Doc Converter** drop zones when dragging files from Explorer. The dashboard closes immediately when you move your mouse off it, even while scanning Bluetooth in the background.
- **Low-RAM Native Architecture** — main `dynopill.exe` never loads the `.NET` CLR. Brightness uses direct Rust WMI, Bluetooth uses native WinRT/SetupAPI, Settings runs in a separate `--settings` child process that exits when closed, and Word conversions run in a short-lived `--word` child process.
- **Click-Through & Privacy** — press `Ctrl + Space` to toggle hover/click-through behind the notch. Press `Ctrl + Alt + P` (or use the tray menu) to pause tracking and clear in-memory items.

<p align="center">
  <img src="assets/github/showcase.png" alt="DynoPill Clipboard, Documents, Timer, and System tabs" width="920" />
</p>

## Shortcuts

| Action | Shortcut |
|---|---|
| Toggle hover / click-through behind notch | `Ctrl + Space` |
| Open or dismiss island | `Ctrl + Alt + I` |
| Privacy mode / resume | `Ctrl + Alt + P` |
| Open settings | `Ctrl + Alt + ,` |
| Preview copied image / screenshot | `Space` (while hovering image) |

## Build & Test

Requires Windows x64 and Rust (`cargo`).

```powershell
cargo build --release --locked
cargo test --release --locked -- --test-threads=1
```

Compiled binary: `target\release\dynopill.exe`.

## Project Layout

```text
src/
  main.rs          App entry, CLI helpers (--settings, --word), tray & pill rendering
  dashboard.rs     Expanded island UI, tab slider, Spotlight search, Timer & System tabs
  home.rs          Home tab cards, Audio Output Switcher, Bluetooth controls
  status_pill.rs   Collapsed system pop pills (Caps Lock, Mute, Wi-Fi, Airplane, Volume)
  docs.rs          Local Word/PDF/Markdown pipeline (--word child + LibreOffice fallback)
  history.rs       Clipboard history, disk-cached screenshots & 24×24 thumbnails
  sysctrl.rs       Core Audio, Audio Output Switcher, native WMI brightness & SetupAPI BT
  settings.rs      Settings persistence, --settings / --word child process launchers
  desktop.rs       Windows media sessions & screen helpers
  layered.rs       Antialiased layered window rounding
  incoming.rs      Drag-near-notch file detection
  notch.rs         Notch geometry helpers
  tools.rs         Timer, stopwatch & utility helpers
assets/
  dynopill.ico     Embedded multi-size Windows icon
  github/          Metadata-free README showcase images
settings.cs        Embedded .NET WPF Settings window (runs in --settings child process)
windows-services.cs Word COM helper (runs in --word child process)
build.rs           Compiles settings helper DLL & Windows icon resource
```

## Notes

- Works 100% offline — no telemetry, no updater, no cloud accounts.
- Settings and cache live locally under `%LOCALAPPDATA%\DynoPill\`.
- Unsigned release build — test with disposable documents.

## License

[Custom MIT License](LICENSE) — free to use, modify, and redistribute with clear credit to **`@onlynaren`**.
