<div align="center">

<img src="app/icons/icon.png" alt="Mate∞ Logo" width="84" />

# Mate∞ (MateInfinity)

**A 100% Pure-Rust Ultra-Lightweight Windows Taskbar Monitor & Productivity Bar**

Zero Node.js · Zero WebView · Native Win11 Start-Left Docking · Hot-Pluggable Plugins · ~4.6 MB Idle RAM

[![Release](https://img.shields.io/github/v/release/Creat55/MateInfinity?style=flat-square&color=18a058)](https://github.com/Creat55/MateInfinity/releases)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011-0078D6?style=flat-square&logo=windows)](https://github.com/Creat55/MateInfinity/releases)
[![Rust](https://img.shields.io/badge/100%25%20Pure-Rust%20%2B%20GPUI-DEA584?style=flat-square&logo=rust)](https://www.rust-lang.org/)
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

## Architecture Highlights

Engineered from the ground up in pure Rust for always-on Windows desktop residency, avoiding the memory and runtime bloat of Electron, Tauri, and WebView2:

1. **Three-Crate Lightweight Split & Process-Level Resource Isolation**
   - **`core/` (`mateinfinity_core`)**: Shared config persistence, unified Rust `i18n`, startup registration, UAC-free Task Scheduler elevation, Named Pipe IPC protocol, and native Windows dialogs.
   - **`app/` (`MateInfinity.exe`, resident monitor — 1.10 MB)**: **Zero GPUI and zero WebView dependencies** (only 7 direct crates), ultra-compact footprint and ~4s incremental release rebuilds.
   - **`settings-ui/` (`MateInfinitySettings.exe`, on-demand Settings UI)**: Powered by official **GPUI** as a separate process — spawned on demand when opening Settings and **exits cleanly on close, reclaiming 100% of RAM and VRAM**.
2. **Native Win32 Taskbar Child Window (Docked Left of the Win11 Start Button)**
   - Embeds directly inside `Shell_TrayWnd` as a native Win32 child window — eliminating floating-overlay flicker, full-screen overlap bugs, and Z-order fights.
   - Automatically detects free taskbar real estate: docks **directly to the left of the centered Windows 11 Start button** (`icons` mode) or left of the system tray on classic/left-aligned taskbars (`tray` mode), dynamically tracking DPI, monitor, and taskbar changes via WinEvent hooks.
3. **Software-Rasterized Direct2D + Startup Working-Set Trim**
   - Explicitly creates `ID2D1DCRenderTarget` with `D2D1_RENDER_TARGET_TYPE_SOFTWARE`, preventing the resident monitor from pulling 180 MB+ GPU shader driver stacks (`nvwgf2umx.dll` / `nvgpucomp64.dll`) into memory.
   - Performs a one-time post-startup `K32EmptyWorkingSet` trim to release cold driver-discovery pages while keeping hot rendering pages resident — slashing Task Manager memory from 60+ MB down to **~4.6 MB**.
4. **Single-Process UAC-Free Elevation (Zero Extra Background Service)**
   - No secondary Windows service process cluttering Task Manager. Enable **Elevated Launch (No UAC)** once in **Settings → About** to register a Windows Task Scheduler interactive job — **one single UAC prompt on setup, zero prompts thereafter**, granting direct PawnIO access for CPU temperature & power.
5. **Persistent Named Pipe IPC & Cross-Integrity Security**
   - Uses a persistent, reused local Named Pipe (`PIPE_REJECT_REMOTE_CLIENTS`) with a tailored SDDL security descriptor (`Medium+` integrity same-user access), allowing non-elevated and elevated processes to communicate reliably with zero pipe-recreation race gaps.
6. **100% Pure Rust Tooling (Zero Node.js / Zero Frontend Stack)**
   - Built-in Cargo `xtask` workspace binary handles plugin discovery, building, SHA-256 manifest verification, and portable zip packaging — only a Rust toolchain is needed from source to release.
   - Single unified Rust `i18n` engine (English / 简体中文) shared across host, settings UI, and all plugins with instant live switching.

---

## Performance & Resource Footprint

> Measured via Windows Performance Counters on Windows 11 x64 (AMD Ryzen 7 5700X 16T + RTX 2070 SUPER) with all core plugins active (`sysinfo`, `nvml`, `weather`, `clipboard`, `music_player`).

| Metric | Resident Idle | Streaming Lossless Music + 30fps FFT Spectrum | Settings Window Closed |
| --- | :---: | :---: | :---: |
| **CPU Usage** | **~0.1%** | **~0.6%** (peak < 0.9%) | **0.0%** |
| **Task Manager Memory (Private WS)** | **~4.6 MB** | **~13.7 MB** | **0.0 MB** |
| **Disk I/O** | **0 KB/s** | 256 KB sequential watermark bursts | **0 KB/s** |
| **Binary Size** | **1.10 MB** (`MateInfinity.exe`) | — | On-demand (`MateInfinitySettings.exe`) |

---

## Plugin System Highlights

Every monitoring and productivity feature lives in an independently compiled `cdylib` DLL — the host hardcodes zero hardware or feature logic:

- **Three Coexisting Stable C ABIs (`monitor_plugin_abi`)**
  - **ABI v1 (Structured Metrics)**: `label + value + unit` with severity levels for CPU / GPU / network / disk telemetry.
  - **ABI v2 (Rich Text & Configurable Cells)**: Multi-row text with emoji & alignment control, alert coloring, custom `m×n` grid requests, typed settings, and dynamic auto-hiding (returning `null` hides the tile).
  - **ABI v3 (Custom Direct2D Drawing & Input Subscriptions)**: Host-provided Direct2D render function table (text/rect/line/clip/bitmap) plus global keyboard hook and clipboard change subscriptions for rich taskbar experiences like live thumbnails and audio spectrum visualizers.
- **Forward/Backward Binary Compatibility via Size Negotiation**
  - Structs only append fields at the tail; optional `plugin_info_size()` export lets the host safely negotiate struct layouts across older/newer DLLs without out-of-bounds reads.
- **True Runtime Hot-Plug & Zero-Leak Unloading**
  - Toggling off all metrics of a plugin triggers background `plugin_shutdown` + `FreeLibrary`, immediately reclaiming its DLL memory and worker threads; toggling back on hot-loads it without restarting.
- **Declarative On-Demand Input Hooks & Fault Isolation**
  - Global keyboard/clipboard hooks are only installed when an active plugin declares `INPUT_KEYBOARD` / `INPUT_CLIPBOARD`.
  - Every `extern "C"` boundary is wrapped in `catch_unwind`, backed by a host-side LIVE dispatch gate that isolates faulty plugins automatically without crashing the taskbar monitor.
- **Manifest & SHA-256 Integrity Verification**
  - `cargo xtask` derives plugins directly from `cargo metadata` and generates `resources/plugins.json` with version, size, SHA-256, and build profile assertions — preventing debug/release mismatches or stale DLLs.

---

## Built-In Plugins & Highlights (v1.0.3 Release)

The v1.0.3 portable release includes **6 battle-tested production plugins** (two experimental plugins, `email_monitor_plugin` and `smzdm_plugin`, remain in source and can be opted in with `--all`):

> v1.0.3 update: settings UI migrated back to official GPUI 0.3.0 (requires Rust 1.100+); fixed a legacy `Mate∞` autostart entry that opened the settings window at every logon.

| Plugin | Default | Summary |
| --- | :---: | --- |
| `sysinfo_plugin` | Enabled | System telemetry & PawnIO CPU package temp/power sensors |
| `nvml_plugin` | Enabled | Multi-GPU NVIDIA temperature, power, VRAM & utilization |
| `clipboard_plugin` | Enabled | Focus-free in-place taskbar `Ctrl+V` LIFO clipboard stack |
| `music_player_plugin` | Enabled | Local lossless + Bilibili online audio-only streaming player + live FFT spectrum |
| `weather_plugin` | Enabled | Dual-source Open-Meteo / wttr.in rolling forecast |
| `mic_camera_monitor` | Opt-in | LED-free, zombie-filtered mic & camera privacy alert |

### 1. System & Hardware Sensors (`sysinfo_plugin`)
- **Complete Telemetry**: CPU usage, package temp, RAPL power, live clock frequency, RAM used/total/percent, auto-scaling network up/down speeds, plus disk I/O and drive temperature.
- **Clean-Room PawnIO Integration**: Pure Win32 IOCTL client loading official signed LGPL-2.1 modules from `resources/pawnio/` with strict FIPS 180-4 SHA-256 verification — covering **Intel Family 6** and **AMD Family 0x10–0x1A (Zen 1–5 / Ryzen 5000·7000·9000)**.
- **Graceful Degradation**: Never fabricates `0°C` when sensors are unavailable; handles 32-bit RAPL wraparound and sleep/resume gaps; controller allow-list protects drives during SMART temperature reads.

### 2. NVIDIA GPU Monitor (`nvml_plugin`)
- **True Unloadable DriverStore Loading**: Prefers the real `nvml.dll` inside Windows `DriverStore` over the `System32` stub (which pins itself permanently in memory), allowing clean `FreeLibrary` unloading when GPU metrics are turned off.
- **Multi-GPU & Robust Sanitization**: Supports up to 5 GPUs automatically; filters `u32::MAX` driver sentinels and out-of-range spikes; deduplicates fetch error logs per GPU.

### 3. Enhanced Clipboard (`clipboard_plugin`)
- **In-Place `Ctrl+V` Taskbar Browsing — Zero Modal Popups**: Completely hidden when idle; hold `Ctrl` and tap `V` repeatedly to browse history right inside the taskbar (`1/N → 2/N → …`), `Shift+V` to step back, `Esc` to cancel, and release `Ctrl` to paste without stealing focus.
- **Strict LIFO Stack That Never Scrambles**: Index 0 is always your latest copy; pasting an older item **never reorders the stack** — only an actual new `Ctrl+C` deduplicates and promotes it to the top. Configurable capacity (default 30, 5–100) and byte budget (16–256 MiB).
- **Multi-Format Fidelity + Live Taskbar Thumbnails**: Preserves plain text, HTML/RTF rich text, file lists (`CF_HDROP`), and images (`CF_DIB` / `CF_DIBV5`), rendering aspect-ratio-correct live thumbnails directly inside the taskbar.
- **Smart Cut vs. Copy Detection**: Tracks `Ctrl+X` and `Preferred DropEffect (MOVE)`, highlights cut items with `✂`, and optionally moves pasted cut source files safely to the Recycle Bin.
- **Native Windows, RDP (`rdpclip`) & Privacy Compatibility**: Allow-listed format reading avoids triggering unknown OLE delayed renders; skips `EmptyClipboard` when content already matches; respects password-manager exclusion flags; seamlessly hands off clipboard state on startup and shutdown.

### 4. Low-Memory Streaming Music Player (`music_player_plugin` v1.1.0)
- **Local + Bilibili Online Audio-Only Playlists (New in v1.0.2)**:
  - Combine local music directories with multiple Bilibili playlists (multi-P videos, `ugc_season` collections, single videos, bare BV IDs, and `b23.tv` short links) into one unified queue via a dedicated Settings URL-list manager (add, toggle individually, delete, auto-normalize & deduplicate).
  - **Zero-Temp-File Native WinHTTP DASH Audio Streaming**: Plays top-bitrate AAC anonymously or unlocks Hi-Res FLAC with an optional `SESSDATA` cookie (with automatic AAC fallback); features **256 KiB HTTP 206 Range + 6-slot LRU RAM cache (≤ 1.5 MiB)**, **official UPOS CDN prioritization** (avoiding sluggish PCDN nodes), **proactive next-track PlayURL prefetching + 48-entry cache**, and automatic URL-expiry recovery after long pauses.
  - **Smart Title Cleaner**: Strips leading track numbers (`001_`, `01.`, `P12`) and noise tags (`【Hi-Res】`, `(4K)`, `[Official MV]`), normalizes separators to ` - `, while preserving meaningful tags like `(Live)`, `(DJ版)`, `(粤语)` and year-prefixed song titles.
- **~2.3 MB Constant RAM (Down from 100 MB+)**: Replaces whole-track decoding with a fixed **2.0 MiB lock-free SPSC ring buffer** (~5.9s buffered). Plays 2-hour lossless FLAC tracks with zero truncation and `< 20ms` local track-switch latency.
- **Gentle Disk/Network I/O & Power Management**: `256 KiB` sequential pre-read + watermark burst decoding (**0 disk I/O, 0 network traffic, 0 CPU** when paused); lazy WASAPI stream creation with automatic session release after 10s idle.
- **Audiophile Pipeline & Visualizers**:
  - Streaming 32/48-tap Blackman-windowed polyphase sinc anti-aliasing resampler (`-80 dB` stopband) with seamless seek-and-resume across RDP/Bluetooth sample-rate switches.
  - Parses embedded ID3 / FLAC / VorbisComment / MP4 `Artist - Title` metadata; strict multi-track `track_id` filtering; ITU 5.1-to-stereo downmix; soft-knee peak limiter & 6ms click-free volume ramp.
  - 32-band tilted FFT spectrum with Peak Hold & hysteresis-locked real waveform oscilloscope; supports `mp3 / wav / flac / ogg / oga / m4a / aac` and no-immediate-repeat shuffle wraparound.

### 5. Microphone & Camera Privacy Monitor (`mic_camera_monitor`)
- **Registry-Only Monitoring (Never Triggers Camera LED)**: Reads Windows `CapabilityAccessManager` without opening any audio/video devices; stays completely invisible when no device is in use.
- **Lazy Process Snapshot Eliminates Zombie False Positives**: Validates `LastUsedTimeStart > 0 && LastUsedTimeStop == 0` plus per-app consent, and lazily checks `TH32CS_SNAPPROCESS` when a Win32 entry appears active — filtering out stale registry leftovers from crashed or force-killed apps.
- **Merged Dual-Device Alerts & Severity Coloring**: Merges simultaneous camera + mic usage by the same app into a single prioritized `📷🎤` alert; highlights camera usage in red (`level = 2`) and mic-only in amber (`level = 1`), with `(1/N)` pagination when multiple apps are active.

### 6. Multi-Source Weather (`weather_plugin`)
- **Open-Meteo + wttr.in Dual Sources**: API-key-free dual weather providers with rolling current, period, and multi-day forecasts, configurable city & text alignment, and resilient parsing that degrades gracefully on malformed responses.

---

## Quick Start

### 1. Download & Run (Installer / Portable)

1. Download from [Releases](https://github.com/Creat55/MateInfinity/releases):
- **Windows Installer (Recommended)**: `MateInfinity-v1.0.3-windows-x64-setup.exe` (bilingual high-DPI wizard, UAC-free per-user default with Start Menu shortcuts, optional autostart, and clean uninstaller)
- **Portable ZIP**: `MateInfinity-v1.0.3-windows-x64.zip` (extract anywhere keeping `MateInfinity.exe`, `MateInfinitySettings.exe`, and `resources/` together)
2. Launch **`MateInfinity.exe`**. The monitor bar appears immediately to the left of your Windows 11 Start button, along with a system tray icon.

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

## Building from Source (100% Pure Rust)

### Prerequisites

- Windows 10 / 11 (x64)
- Rust 1.100.0+ stable toolchain (required by official GPUI 0.3.0, with Rust `edition 2024` support) — **Zero Node.js, zero npm, zero WebView2**

### Clone Repository

```powershell
# Clone repository with all plugin submodules
git clone --recurse-submodules https://github.com/Creat55/MateInfinity.git
cd MateInfinity

# Sync submodules after pulling updates
git pull
git submodule update --init --recursive
```

### Build & Packaging Commands

| Task | Command | Notes |
| --- | --- | --- |
| **One-command release (Setup + ZIP)** | `cargo xtask package` | Builds all 6 release plugins + `MateInfinity.exe` + `MateInfinitySettings.exe` → `dist/MateInfinity-v1.0.3-windows-x64-setup.exe` (via Inno Setup 6) & `.zip` + SHA-256 (`--skip-installer` for ZIP only) |
| **Workspace type-check** | `cargo check --workspace` | Checks `core`, `app`, `settings-ui`, `xtask`, and all plugins |
| **Workspace unit tests** | `cargo test --workspace` | Runs all host and plugin unit tests |
| **Build & sync plugins (Release)** | `cargo xtask plugins build release` | Builds the 6 default release plugins and updates/verifies `app/resources/plugins.json` & `target/release/resources/` |
| **Build & sync plugins (Debug)** | `cargo xtask plugins build debug` | Debug plugin build & sync |
| **Include experimental plugins** | `cargo xtask plugins build release --all` | Also builds `email_monitor_plugin` & `smzdm_plugin` (`package` accepts `--all` too) |
| **Build host & settings only** | `cargo build --release -p mateinfinity -p mateinfinity_settings` | Fast iterative release build (~4s incremental for `mateinfinity`) |
| **Verify plugin manifest** | `cargo xtask plugins verify release` | Verifies DLLs, sizes, SHA-256, and profile match `cargo metadata` |
| **List derived plugins** | `cargo xtask plugins list` | Prints derived plugin crates and DLL names |

> **Note**: If `target\release\MateInfinity.exe` is currently running on your taskbar, exit it from the tray menu before running `cargo xtask package` so Windows releases the executable file lock.

---

## Repository Layout

```text
core/                 mateinfinity_core: shared config, unified Rust i18n, autostart, UAC-free task scheduler, IPC, native dialogs
app/                  MateInfinity.exe: GPUI-free resident taskbar monitor host (Win32 child window, software D2D, tray, plugin host)
settings-ui/          MateInfinitySettings.exe: on-demand GPUI settings UI process
xtask/                Pure-Rust build, plugin sync/verify, and installer/portable release packager
installer/            Bilingual Inno Setup 6 installer script (`MateInfinity.iss` + Simplified Chinese)
monitor_plugin_abi/   Backward-compatible C ABI shared by host and plugins (v1 / v2 / v3)
plugins/*             Independent submodule plugins compiled as runtime-loaded cdylib DLLs
lang/                 Unified i18n JSON files (auto-synced during build)
docs/                 Architecture docs, troubleshooting notes, and preview screenshot
```

---

## Diagnostics & Open Source Acknowledgments

- **Diagnostic Tracing**: Set `MATEINFINITY_TRACE=1` before launching to log to `monitor-trace.log` next to the executable (2 MiB auto-rotation, override path via `MATEINFINITY_TRACE_FILE`); completely off by default with zero disk logging I/O.
- **Acknowledgments**:
  - [GPUI](https://gpui.rs/) — High-performance native Rust UI framework
  - [PawnIO](https://pawnio.eu/) — Official signed kernel hardware sensor modules (LGPL-2.1-or-later, dynamically loaded from `resources/pawnio/`)
  - [Symphonia](https://github.com/pdeljanov/Symphonia) (MPL-2.0), [cpal](https://github.com/RustAudio/cpal), [rustfft](https://github.com/ejmahler/RustFFT), [windows-rs](https://github.com/microsoft/windows-rs)
