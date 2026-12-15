<div align="center">

<img src="app/icons/icon.png" alt="Mate∞ Logo" width="84" />

# Mate∞ (MateInfinity)

**An Ultra-Lightweight Pure-Rust Windows Taskbar Monitor & Productivity Bar**

Zero WebView · Native Win11 Start-Left Docking · Hot-Pluggable Plugins · ~4.6 MB Idle RAM

[![Release](https://img.shields.io/github/v/release/Creat55/MateInfinity?style=flat-square&color=18a058)](https://github.com/Creat55/MateInfinity/releases)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011-0078D6?style=flat-square&logo=windows)](https://github.com/Creat55/MateInfinity/releases)
[![Rust](https://img.shields.io/badge/Built%20with-Pure%20Rust%20%2B%20GPUI--CE-DEA584?style=flat-square&logo=rust)](https://www.rust-lang.org/)
[![Memory](https://img.shields.io/badge/Idle%20Memory-~4.6%20MB-63e2b7?style=flat-square)](#performance--resource-footprint)

[简体中文](README.md) | **English**

</div>

---

## Preview

<div align="center">
  <img src="docs/images/preview.jpg" alt="Mate∞ docked cleanly on the left of Windows 11 Start button" width="100%" />
  <br />
  <sub>
    <b>Rare Native Win11 Integration</b>: On a centered Windows 11 taskbar, Mate∞ embeds directly as a native child window <b>to the left of the Windows Start button</b> — translucent, zero flicker, zero Z-index glitches, displaying CPU usage & temp, GPU power & temp, live network speed, streaming music spectrum, and weather side by side.
  </sub>
</div>

---

## Why Mate∞?

- **Natively Docked to the Left of the Windows 11 Start Button**
  - Most Windows monitors either crowd the bottom-right system tray or float over the taskbar as a top-most overlay that flickers, breaks in full-screen apps, or fights Z-order.
  - Mate∞ attaches directly as a native Win32 child window inside `Shell_TrayWnd`, automatically anchoring **to the left of the centered Windows 11 Start button** (`icons` mode) while also supporting classic/left-aligned taskbars (`tray` mode) with full multi-DPI and display-change tracking.
- **Pure Rust Three-Crate Lightweight Architecture**
  - Zero Electron, zero Tauri, zero WebView2: the resident monitor `MateInfinity.exe` has **zero GPUI dependency** (**1.10 MB** binary) and uses software-rasterized Direct2D so it never pulls 180 MB+ GPU shader driver stacks into memory.
  - The Settings app (`MateInfinitySettings.exe`, powered by **GPUI-CE**) runs as an on-demand separate process — closing the settings window exits the process and **reclaims 100% of its RAM and VRAM**.
- **Single-Process UAC-Free CPU Temperature via PawnIO**
  - Dynamically loads SHA-256-verified official signed PawnIO (LGPL-2.1) modules supporting Intel and AMD Zen 1–5 (including Ryzen 5000/7000/9000) package temperature and RAPL power telemetry.
  - Enable **Elevated Launch (No UAC)** once in **Settings → About** to register a Windows Task Scheduler job: **one single process, zero extra background service, and zero UAC prompts thereafter**.
- **True Hot-Pluggable C ABI Plugins & Unified i18n**
  - Disabling all metrics of a plugin automatically unloads its DLL and worker threads on the fly; re-enabling hot-loads it without restarting.
  - Unified Rust `i18n` engine (English / 简体中文) with instant live language switching.

---

## Performance & Resource Footprint

> Measured via Windows Performance Counters on Windows 11 x64 (AMD Ryzen 7 5700X 16T + RTX 2070 SUPER) with all 5 core plugins active (`sysinfo`, `nvml`, `weather`, `clipboard`, `music_player`).

| Metric | Resident Idle | Streaming Lossless Music + 30fps FFT Spectrum | Settings Window Closed |
| --- | :---: | :---: | :---: |
| **CPU Usage** | **~0.1%** | **~0.6%** (peak < 0.9%) | **0.0%** |
| **Task Manager Memory (Private WS)** | **~4.6 MB** | **~13.7 MB** | **0.0 MB** |
| **Disk I/O** | **0 KB/s** | 256 KB sequential watermark bursts | **0 KB/s** |
| **Binary Size** | **1.10 MB** (`MateInfinity.exe`) | — | On-demand (`MateInfinitySettings.exe`) |

---

## Highlight: Enhanced Clipboard (`clipboard_plugin`)

Instead of popping up a huge modal window that steals focus and covers your editor, Mate∞ integrates a native, zero-interruption clipboard history right into the taskbar:

- **In-Place `Ctrl+V` Taskbar Browsing**
  - Regular `Ctrl+C` / `Ctrl+X` pushes entries silently in the background; completely hidden when idle.
  - Hold `Ctrl` and tap `V` repeatedly to cycle through history right on the taskbar (`1/N → 2/N → 3/N …`), tap `Shift+V` to step back, `Esc` to cancel, and release `Ctrl` to paste immediately — your eyes and focus never leave the active app.
- **Strict LIFO (Last-In, First-Out) Stack Semantics**
  - Index 0 is always your latest copy. Browsing and pasting older entries **never reorders or scrambles the stack**; only a real new `Ctrl+C` deduplicates and promotes an item to the top.
  - Configurable stack capacity (default 30, range 5–100) and byte budget (16–256 MiB) with automatic bottom eviction.
- **Multi-Format Fidelity & Live Taskbar Image Thumbnails**
  - Preserves plain text, HTML / RTF rich text, file lists (`CF_HDROP`), and bitmap images (`CF_DIB` / `CF_DIBV5`).
  - Image entries render crisp aspect-ratio-preserved live thumbnails directly inside the taskbar slot.
- **Smart Cut vs. Copy Detection**
  - Detects both `Ctrl+X` and `Preferred DropEffect (MOVE)`, highlighting cut items with a `✂` badge and accent color, with optional safe move-to-Recycle-Bin cleanup after pasting cut files.
- **Native Windows & RDP (`rdpclip`) Compatibility + Privacy Safeguards**
  - Strictly uses a safe format allow-list without enumerating unknown OLE delayed-rendering formats, ensuring seamless compatibility with **Remote Desktop (`mstsc` / `rdpclip`)**.
  - Skips `EmptyClipboard` when the system clipboard already holds the target entry, preserving native/RDP handles.
  - Respects password-manager privacy flags (`ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory = 0`).
  - Inherits the existing system clipboard on startup and hands the latest top entry back on shutdown so nothing is ever lost.

---

## Built-In Plugins (v1.0 Release)

The v1.0 portable release ships with **7 production-ready plugins** (two experimental plugins, `email_monitor_plugin` and `smzdm_plugin`, remain in source and can be opted in with `--all`):

| Plugin | Default | Capabilities |
| --- | :---: | --- |
| `sysinfo_plugin` | Enabled | CPU usage / package temp / power / frequency, RAM, live network up/down speed, disk I/O & temp (PawnIO sensors) |
| `nvml_plugin` | Enabled | NVIDIA GPU temperature, power, utilization, and VRAM (multi-GPU support) |
| `amdgpu_plugin` | Auto-detect | AMD GPU utilization, temperature, VRAM, and power (silently skipped when no AMD GPU is present) |
| `weather_plugin` | Enabled | Rolling multi-day & period weather forecast via Open-Meteo / wttr.in |
| `clipboard_plugin` | Enabled | Strict LIFO clipboard stack, in-place taskbar `Ctrl+V` browsing, live image thumbnails, cut detection, and RDP compatibility |
| `music_player_plugin` | Enabled | **Low-memory streaming audio player**: fixed 2 MiB lock-free SPSC ring buffer, 256 KiB sequential read-ahead, polyphase windowed-sinc anti-aliasing resampler, ID3/FLAC/MP4 tag parsing, and 32-band live spectrum/waveform visualizer (`mp3/wav/flac/ogg/m4a/aac`) |
| `mic_camera_monitor` | Opt-in | Real-time microphone & camera privacy indicator (registry-only without triggering hardware LEDs, lazy process-snapshot filtering against crashed zombie entries, merged dual-device `📷🎤` indicator with severity highlighting) |

---

## Quick Start

### 1. Download & Run (Portable)

1. Download `MateInfinity-v1.0.0-windows-x64.zip` from [Releases](https://github.com/Creat55/MateInfinity/releases).
2. Extract anywhere (keep `MateInfinity.exe`, `MateInfinitySettings.exe`, and `resources/` in the same folder).
3. Launch **`MateInfinity.exe`**. The monitor bar appears immediately to the left of your Windows 11 Start button, along with a system tray icon.

### 2. Enable CPU Temperature (Optional)

1. Install the [PawnIO](https://pawnio.eu/) driver (`>= 2.2.0`).
2. Right-click the taskbar bar or tray icon → **Settings** → **About** → enable **Elevated Launch (No UAC)**.
3. Approve the single one-time UAC prompt; `MateInfinity.exe` seamlessly relaunches as a single elevated process with live CPU temperature and never prompts UAC again.

### 3. Interactions & Default Hotkeys

- **Taskbar**: Right-click for the native menu (Settings / Hide / Quit); scroll mouse wheel or click `<` / `>` arrows to paginate when content overflows.
- **Enhanced Clipboard**: Copy/cut normally (`Ctrl+C` / `Ctrl+X`); hold `Ctrl` and tap `V` to browse (`Shift+V` to go back, `Esc` to cancel, release `Ctrl` to paste).
- **Music Player** (directory & hotkeys configurable in Settings):
  - `Ctrl + Shift + P`: Play / Pause (auto-hides on pause and releases the WASAPI session after 10s idle)
  - `Ctrl + Shift + N`: Next track
  - `Ctrl + Shift + B`: Previous track

---

## Building from Source

### Prerequisites

- Windows 10 / 11 (x64)
- Stable Rust toolchain (with Rust `edition 2024` support)
- Node.js (only for running `scripts/plugins.mjs` and the release packager — zero npm dependencies or WebView2 needed)

### Clone & Build

```powershell
# Clone repository with all plugin submodules
git clone --recurse-submodules https://github.com/Creat55/MateInfinity.git
cd MateInfinity

# Check and run full workspace unit tests
cargo check --workspace
cargo test --workspace

# Build all 7 release plugins + host + settings UI and create portable zip
node scripts/package-release.mjs
# Output: dist/MateInfinity-v1.0.0-windows-x64.zip
```

> For iterative builds, run `node scripts/plugins.mjs build release` (pass `--all` to include experimental plugins) and `cargo build --release -p mateinfinity -p mateinfinity_settings`.

---

## Repository Layout

```text
core/                 mateinfinity_core: shared config, unified Rust i18n, autostart, UAC-free task scheduler, IPC, native dialogs
app/                  MateInfinity.exe: GPUI-free resident taskbar monitor host (Win32 child window, software D2D, tray, plugin host)
settings-ui/          MateInfinitySettings.exe: on-demand GPUI-CE settings UI process
monitor_plugin_abi/   Backward-compatible C ABI shared by host and plugins (v1 / v2 / v3)
plugins/*             Independent submodule plugins compiled as runtime-loaded cdylib DLLs
lang/                 Unified i18n JSON files (auto-synced during build)
scripts/              Plugin build/verify script (plugins.mjs) and release packager (package-release.mjs)
docs/                 Architecture docs, troubleshooting notes, and preview screenshot
```

---

## Diagnostics & Open Source Acknowledgments

- **Diagnostic Tracing**: Set `MATEINFINITY_TRACE=1` before launching to log to `monitor-trace.log` next to the executable (2 MiB auto-rotation, override path via `MATEINFINITY_TRACE_FILE`); completely off by default with zero disk logging I/O.
- **Acknowledgments**:
  - [GPUI-CE](https://crates.io/crates/gpui-ce) — High-performance native Rust UI framework
  - [PawnIO](https://pawnio.eu/) — Official signed kernel hardware sensor modules (LGPL-2.1-or-later, dynamically loaded from `resources/pawnio/`)
  - [Symphonia](https://github.com/pdeljanov/Symphonia) (MPL-2.0), [cpal](https://github.com/RustAudio/cpal), [rustfft](https://github.com/ejmahler/RustFFT), [windows-rs](https://github.com/microsoft/windows-rs)
