<div align="center">

<img src="app/icons/icon.png" alt="Mate∞ Logo" width="84" />

# Mate∞（MateInfinity）

**极致轻量的纯 Rust Windows 任务栏实时监控与效率工具栏**

零 WebView · 原生嵌入 Win11 开始按钮左侧 · 插件热插拔 · 稳态内存 ~4.6 MB

[![Release](https://img.shields.io/github/v/release/Creat55/MateInfinity?style=flat-square&color=18a058)](https://github.com/Creat55/MateInfinity/releases)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011-0078D6?style=flat-square&logo=windows)](https://github.com/Creat55/MateInfinity/releases)
[![Rust](https://img.shields.io/badge/Built%20with-Pure%20Rust%20%2B%20GPUI--CE-DEA584?style=flat-square&logo=rust)](https://www.rust-lang.org/)
[![Memory](https://img.shields.io/badge/Idle%20Memory-~4.6%20MB-63e2b7?style=flat-square)](#极客级性能与资源占用)

**简体中文** | [English](README_EN.md)

</div>

---

## 运行效果

<div align="center">
  <img src="docs/images/preview.jpg" alt="Mate∞ Windows 11 任务栏嵌入效果" width="100%" />
  <br />
  <sub>
    <b>难得的 Win11 原生体验</b>：在 Windows 11 居中任务栏下，Mate∞ 以原生子窗口直接嵌入在 <b>Windows 开始按钮左侧</b>，透明融合、零闪烁、不遮挡图标区与系统托盘，同屏呈现 CPU 温度/占用、GPU 温度/功耗、实时网速、流式音乐频谱与天气预报。
  </sub>
</div>

---

## 为什么选择 Mate∞？

- **原生嵌入 Windows 开始按钮左侧（Win11 居中任务栏专属亮点）**
  - 市面上绝大多数任务栏监控只能挤在右下角托盘旁，或用独立悬浮窗盖在任务栏上导致全屏遮挡、闪烁、Z-Index 错乱。
  - Mate∞ 以 Win32 原生子窗口直接嵌入 `Shell_TrayWnd`，在 Windows 11 居中任务栏下**精准贴靠在 Windows 开始按钮左侧空白区**（`icons` 模式），同时完美兼容传统/左对齐任务栏（`tray` 模式），自动响应 DPI、显示器与任务栏尺寸变化。
- **极致轻量的纯 Rust 三 Crate 架构**
  - 彻底告别 Electron / Tauri / WebView2：常驻监控进程 `MateInfinity.exe` **零 GPUI 依赖、体积极简（1.10 MB）**，采用纯软件光栅 Direct2D 绘制（不拉起动辄 180 MB 的显卡着色器驱动）。
  - 设置中心 `MateInfinitySettings.exe` 基于 **GPUI-CE** 独立进程构建：点击「打开设置」时秒级拉起，关闭窗口即进程彻底退出，**100% 归还系统内存与显存**。
- **单进程免 UAC 硬件温度读取（PawnIO）**
  - 集成官方签名 PawnIO（LGPL-2.1）模块并做 SHA-256 严格校验，支持 Intel 与 AMD Zen 1–5（含 Ryzen 5000/7000/9000）精确读取 CPU 封装温度与功耗。
  - 在 **设置 → 关于** 一键开启 **管理员权限启动（免 UAC）** 后，通过 Windows 任务计划程序实现**唯一单进程、零多余后台服务、首次一次 UAC 授权后永久静默提权**。
- **动态热插拔插件体系 & 统一多语言**
  - 某插件的全部指标关闭时，后台自动卸载对应 DLL 与线程、即时释放资源；重新打开即热加载，无需重启。
  - 内置统一 Rust `i18n`（简体中文 / English），语言切换全局即时生效。

---

## 极客级性能与资源占用

> 实测环境：Windows 11 x64（Ryzen 7 5700X 16 线程 + RTX 2070 SUPER），同时启用 `sysinfo` + `nvml` + `weather` + `clipboard` + `music_player` 全部 5 款核心插件。

| 指标 | 常驻监控待机 | 播放无损音乐 + 30fps 实时频谱 | 设置窗口关闭时 |
| --- | :---: | :---: | :---: |
| **CPU 占用** | **~0.1%** | **~0.6%**（峰值 < 0.9%） | **0.0%** |
| **任务管理器内存（Private WS）** | **~4.6 MB** | **~13.7 MB** | **0.0 MB** |
| **磁盘 I/O** | **0 KB/s** | 256 KB 顺序预读，每数秒突发一次 | **0 KB/s** |
| **可执行文件体积** | **1.10 MB**（`MateInfinity.exe`） | — | 按需启动（`MateInfinitySettings.exe`） |

---

## 特色亮点：加强型剪贴板（`clipboard_plugin`）

不同于传统需要弹出硕大历史浮窗、打断输入焦点的剪贴板工具，Mate∞ 将剪贴板历史直接融入任务栏本身，做到**无弹窗、零打断、贴近 Windows 原生**：

- **任务栏原位 `Ctrl+V` 连续遍历粘贴**
  - 正常 `Ctrl+C` / `Ctrl+X` 自动入栈；平时完全隐身不占任务栏空间。
  - 按住 `Ctrl` 连续点按 `V` 即可在任务栏原位滚动浏览历史条目（`1/N → 2/N → 3/N …`），`Shift+V` 向上回溯，`Esc` 取消，松开 `Ctrl` 瞬间完成粘贴——视线无需离开当前编辑区。
- **严格 LIFO（后进先出）历史栈**
  - 栈顶永远是最新复制的内容；翻阅并粘贴靠后的历史项**绝不打乱原有栈顺序**，只有真正重新执行 `Ctrl+C` 才会去重并提升至栈顶。
  - 默认保留 30 条（支持 5~100 条）与可配置字节预算（16~256 MiB），按预算自动从栈底淘汰，防止大图撑爆内存。
- **多格式原生保留 & 任务栏实时图片缩略图**
  - 原生支持纯文本、HTML / RTF 富文本、文件列表（`CF_HDROP`）以及位图图像（`CF_DIB` / `CF_DIBV5`）。
  - 遍历到截图或图片条目时，直接在任务栏内实时渲染等比缩放缩略图，一眼辨认内容。
- **智能剪切 / 复制识别**
  - 精准监听 `Ctrl+X` 与系统 `Preferred DropEffect (MOVE)`，剪切条目在任务栏高亮展示 `✂` 标记，并支持开启粘贴剪切文件后安全移入系统回收站（可撤销、防重复删除）。
- **深度兼容原生体验、RDP 远程桌面与隐私保护**
  - 严格白名单格式读取，绝不触发未知 OLE 延迟渲染，完美兼容 **RDP 远程桌面连接（`rdpclip`）**。
  - 若系统剪贴板已持有目标内容，直接放行原生粘贴而不调用 `EmptyClipboard`，保留宿主原始句柄上下文。
  - 自动尊重密码管理器隐私标记（如 `ExcludeClipboardContentFromMonitorProcessing`、`CanIncludeInClipboardHistory = 0`），敏感密码不入历史栈。
  - 启动时自动继承系统剪贴板作为首条，退出时自动将栈顶交回系统剪贴板，内容永不丢失。

---

## 内置插件一览（v1.0 发行版）

v1.0 便携发行包默认内置 **7 款精选稳定插件**（源码仓中另保留 `email_monitor_plugin` 与 `smzdm_plugin` 两款实验性插件，可按需通过 `--all` 编译）：

| 插件 | 默认状态 | 核心能力 |
| --- | :---: | --- |
| `sysinfo_plugin` | 默认启用 | CPU 占用 / 封装温度 / 功耗 / 频率、内存占用、实时网络上下行速率、磁盘读写与温度（PawnIO 硬件传感器） |
| `nvml_plugin` | 默认启用 | NVIDIA 显卡温度、功耗、使用率、显存占用（支持多 GPU） |
| `amdgpu_plugin` | 自动探测 | AMD 显卡使用率、温度、显存、功耗（无 AMD 显卡自动静默跳过） |
| `weather_plugin` | 默认启用 | Open-Meteo / wttr.in 双数据源多日天气与时段预报滚动展示 |
| `clipboard_plugin` | 默认启用 | 加强型 LIFO 剪贴板历史栈、任务栏原位 `Ctrl+V` 遍历、实时图片缩略图、剪切识别与 RDP 兼容 |
| `music_player_plugin` | 默认启用 | **低内存流式音乐播放器**：固定 2 MiB 无锁环形缓冲 + 256 KiB 顺序磁盘预读 + 多相 Sinc 抗混叠重采样 + ID3/FLAC/MP4 元数据解析 + 32 段实时频谱/波形示波器（支持 mp3/wav/flac/ogg/m4a/aac） |
| `mic_camera_monitor` | 按需开启 | 麦克风/摄像头实时隐私占用告警（只读注册表不点亮指示灯，惰性进程快照剔除崩溃僵尸误报，双设备占用合并并按红/橙风险分级高亮） |

---

## 快速上手

### 1. 下载即用（绿色便携版）

1. 前往 [Releases](https://github.com/Creat55/MateInfinity/releases) 下载 `MateInfinity-v1.0.0-windows-x64.zip`。
2. 解压至任意目录（保持 `MateInfinity.exe`、`MateInfinitySettings.exe` 与 `resources/` 同级）。
3. 双击运行 **`MateInfinity.exe`**，任务栏开始按钮左侧即刻出现监控条，系统托盘同步常驻图标。

### 2. 开启 CPU 温度显示（可选）

1. 安装 [PawnIO](https://pawnio.eu/) 驱动（`>= 2.2.0`）。
2. 右键任务栏监控条或托盘图标 → **打开设置** → **关于** → 开启 **管理员权限启动（免 UAC）**。
3. 首次确认一次 UAC 授权后，`MateInfinity.exe` 自动切换为单进程高权限运行并立即显示 CPU 温度，此后开机自启与日常启动均不再弹 UAC。

### 3. 交互与默认快捷键

- **任务栏交互**：右键打开菜单（打开设置 / 隐藏显示 / 退出）；内容超宽时支持鼠标滚轮翻页或点击两侧 `<` / `>` 箭头翻页。
- **加强型剪贴板**：正常 `Ctrl+C` / `Ctrl+X` 复制剪切；按住 `Ctrl` 连按 `V` 向下翻阅、`Shift+V` 回溯、`Esc` 取消、松开 `Ctrl` 粘贴。
- **流式音乐播放器**（可在设置中自定义目录与快捷键）：
  - `Ctrl + Shift + P`：播放 / 暂停（暂停后任务栏自动隐藏，空闲 10s 自动释放声卡会话）
  - `Ctrl + Shift + N`：下一首
  - `Ctrl + Shift + B`：上一首

---

## 从源码构建

### 环境要求

- Windows 10 / 11（x64）
- Rust 稳定版工具链（支持 `edition 2024`）
- Node.js（仅用于运行 `scripts/plugins.mjs` 与打包脚本，无需安装 npm 依赖或 WebView2）

### 克隆与编译

```powershell
# 克隆主仓与全部插件子模块
git clone --recurse-submodules https://github.com/Creat55/MateInfinity.git
cd MateInfinity

# 全工作区检查与单元测试
cargo check --workspace
cargo test --workspace

# 一键编译 7 款发行版插件、主程序与设置中心，并生成便携压缩包
node scripts/package-release.mjs
# 输出：dist/MateInfinity-v1.0.0-windows-x64.zip
```

> 单独开发调试时，可执行 `node scripts/plugins.mjs build release`（加 `--all` 可包含实验性插件）与 `cargo build --release -p mateinfinity -p mateinfinity_settings`。

---

## 仓库结构

```text
core/                 mateinfinity_core：共享配置、统一 Rust i18n、自启动、免 UAC 任务计划、IPC 协议、原生对话框
app/                  MateInfinity.exe：零 GPUI 常驻任务栏监控宿主（Win32 子窗口、软件光栅 D2D、托盘、插件宿主）
settings-ui/          MateInfinitySettings.exe：按需启动的 GPUI-CE 独立设置中心进程
monitor_plugin_abi/   宿主与插件共用的向后兼容 C ABI（v1 / v2 / v3）
plugins/*             独立子模块业务插件（编译为运行时动态加载的 cdylib DLL）
lang/                 统一多语言 JSON（按主程序与各插件分目录，编译自动同步）
scripts/              插件构建校验（plugins.mjs）与一键发行打包（package-release.mjs）
docs/                 设计文档、架构演进记录与展示截图
```

---

## 排障与开源致谢

- **受控诊断日志**：设置环境变量 `MATEINFINITY_TRACE=1` 后启动，日志将写入同目录 `monitor-trace.log`（超过 2 MiB 自动轮换，可通过 `MATEINFINITY_TRACE_FILE` 自定义路径）；默认关闭，零磁盘日志开销。
- **开源致谢**：
  - [GPUI-CE](https://crates.io/crates/gpui-ce)：高性能 Rust 原生桌面 UI 框架
  - [PawnIO](https://pawnio.eu/)：官方签名内核硬件传感器模块（LGPL-2.1-or-later，存放于 `resources/pawnio/` 动态加载）
  - [Symphonia](https://github.com/pdeljanov/Symphonia)（MPL-2.0）、[cpal](https://github.com/RustAudio/cpal)、[rustfft](https://github.com/ejmahler/RustFFT)、[windows-rs](https://github.com/microsoft/windows-rs)
