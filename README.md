# DynoPill

A lightweight, local dynamic island for Windows. Built in Rust with a pure-black pill aesthetic, smooth tab transitions, and zero cloud dependencies.

<p align="center">
  <img src="assets/github/hero.png" alt="DynoPill hero preview" width="880" />
</p>

## Download

1. Open the [**Latest Release**](../../releases/latest).
2. Download `dynopill.exe` under **Assets**.
3. Run `dynopill.exe` directly — no installer required.

> Note: This is an unsigned development build. If Windows SmartScreen appears, click **More info → Run anyway** (only if you trust the release).

## Features

- **Collapsed Clock Pill** — minimal always-on-top pill that expands smoothly on hover and collapses cleanly when you move away. Shows live pop notifications for charger connect/remove, low battery (`40%`), full battery (`100%`), Bluetooth device connect/disconnect, and completed document conversions.
- **Home** — clock & date card, Now Playing media controls, Volume & Brightness sliders, and connected Bluetooth devices (filtered to currently connected devices).
- **Clipboard & Shelf** — two-column view with local clipboard history (`COPIED`, including text and images/screenshots, on by default with a 2-day lifetime) and a drag-and-drop file shelf (`SHELF`) with large icons. Press `Space` while hovering an image entry for Quick Look preview.
- **Documents Converter** — 100% local offline conversions directly inside the island: **Word → PDF**, **PDF → Word**, and **PDF → `.md`**, saving next to the original file with a completion pop notification.
- **Timer** — quick presets (`5 min`, `15 min`, `25 min`), custom duration picker, and stopwatch.
- **System Controls** — live Memory, Storage, Battery, and Network speed readout.
- **Drag-Near-Notch** — dragging a file from Explorer toward the pill reveals **Clipboard / Shelf** and **Doc Converter** drop zones without false triggers from ordinary left-click drags.
- **Click-Through Mode** — press `Ctrl + Space` to disable hover and click straight through the notch; press `Ctrl + Space` again to re-enable.
- **Embedded Settings** — native Windows `.NET Framework` settings window (`Ctrl + Alt + ,` or tray menu) saved locally to `%LOCALAPPDATA%\DynoPill\`.
- **Privacy First** — works offline. Press `Ctrl + Alt + P` (or use the tray menu) to pause tracking and clear in-memory shelf/clipboard items.

<p align="center">
  <img src="assets/github/showcase.png" alt="DynoPill tabs showcase" width="920" />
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

Requires Windows x64, Rust (`cargo`), and Node.js (`npm`).

```powershell
cargo build --release --locked
cargo test --release --locked
```

Optional Document Studio bundle & browser tests (requires Chrome):

```powershell
npm.cmd ci --ignore-scripts
npm.cmd run build
node studio.test.mjs
```

The compiled binary is written to `target\release\dynopill.exe`.

## Project Layout

```text
src/
  main.rs          App entry, window setup, tray & embedded icon
  dashboard.rs     Expanded island UI, tab slider, rendering
  status_pill.rs   Collapsed pill & pop notification animations
  docs.rs          Local Word/PDF/Markdown conversion pipeline
  history.rs       Local clipboard history (text & images)
  sysctrl.rs       Volume, brightness, battery, network, Bluetooth
  settings.rs      Settings persistence & embedded settings bridge
  desktop.rs       Windows media/desktop helpers
  layered.rs       Layered window & smooth rounded corners
  incoming.rs      Drag-near-notch file detection
  home.rs          Home tab layout helpers
  notch.rs         Notch geometry helpers
  tools.rs         Shared UI/utility helpers
assets/
  logo.png         App logo (1024x1024)
  dynopill.ico   Embedded multi-size Windows icon
  github/          README showcase images (metadata stripped)
settings.cs        Embedded .NET settings window
build.rs           Build script
```

## Notes

- Unsigned development build — test with disposable documents.
- No telemetry, no updater, and no cloud services.

## License

[MIT](LICENSE) — free to use, modify, and share with credit to `@onlynaren`.
