# Mate∞（MateInfinity）

> 极致轻量的纯 Rust Windows 任务栏实时监控与效率工具栏 —— 零 WebView、无闪烁任务栏原生嵌入、插件热插拔、稳态内存低至 ~5 MB。

Mate∞ 将 CPU、GPU、网络速率、天气、剪贴板历史、流式音乐播放器与隐私设备告警以精致单元格直接嵌入 Windows 任务栏空白区，常驻显示、不抢焦点、不遮挡图标与托盘，所有监控与交互能力均通过独立 C ABI 插件 DLL 按需加载。

---

## 核心特性

- **极致轻量与零 WebView 架构**：
  - 彻底移除 Tauri / WebView2 / Electron，采用 **纯 Rust 三 Crate 拆分架构**：
    - `MateInfinity.exe`（常驻监控宿主）：零 GPUI 依赖，仅约 **1.1 MB**；纯软件光栅 Direct2D 渲染（不拉起庞大显卡着色器驱动），全套核心插件常驻稳态物理内存仅约 **5 MB**。
    - `MateInfinitySettings.exe`（GPUI-CE 独立设置中心）：打开设置时按需拉起，关闭窗口即进程彻底退出，**100% 归还内存与显存**。
- **原生 Win32 任务栏子窗口嵌入**：
  - 以原生任务栏子窗口嵌入 `Shell_TrayWnd`，彻底告别悬浮窗闪烁、全屏遮挡与 Z-Index 错乱。
  - 自动适配 Windows 11 居中任务栏（`icons` 图标区左侧）与传统/左对齐任务栏（`tray` 托盘区左侧），自动监听任务栏尺寸、DPI 与显示器变化。
- **单进程免 UAC 硬件传感器支持（PawnIO）**：
  - 内置官方签名 PawnIO LGPL-2.1 模块（SHA-256 严格校验），支持 Intel 与 AMD Zen 1–5（含 Ryzen 5000/7000/9000）精确读取 CPU 封装温度与功耗。
  - 在 **设置 → 关于** 一键开启 **管理员权限启动（免 UAC）** 后，通过 Windows 任务计划程序实现**单进程、零额外后台服务、后续无 UAC 弹窗**的透明高权限启动。
- **动态热插拔插件体系**：
  - 某个插件的全部指标被关闭时，后台自动卸载对应 DLL 与线程、释放全部资源；重新开启即热加载，无需重启程序。
  - 统一 Rust `i18n` 多语言引擎（简体中文 / English），语言切换全局即时生效。

---

## 内置插件一览（v1.0 发行版）

v1.0.0 发行版默认附带以下 **7 款精选稳定插件**（源码仓中仍保留 `email_monitor_plugin` 与 `smzdm_plugin` 两个实验性插件供按需编译）：

| 插件 | 默认状态 | 核心能力 |
| --- | :---: | --- |
| `sysinfo_plugin` | 已启用 | CPU 使用率 / 温度 / 功耗 / 频率、内存占用、实时网络上下行速率、磁盘读写与温度（PawnIO 硬件传感器） |
| `nvml_plugin` | 已启用 | NVIDIA 显卡温度、功耗、使用率、显存占用（支持多 GPU） |
| `amdgpu_plugin` | 自动探测 | AMD 显卡使用率、温度、显存、功耗（无 AMD 显卡时自动静默跳过） |
| `weather_plugin` | 已启用 | Open-Meteo / wttr.in 双数据源多日天气与时段预报滚动展示 |
| `clipboard_plugin` | 已启用 | 严格 LIFO 剪贴板历史栈、`Ctrl+V` 连续遍历粘贴、剪切/复制识别与 RDP 远程桌面兼容 |
| `music_player_plugin` | 已启用 | **低内存流式音乐播放器**：固定 2 MiB 无锁环形缓冲 + 256 KiB 顺序磁盘预读 + 多相 Sinc 抗混叠重采样 + 内嵌标签标题解析 + 任务栏实时频谱/波形示波器（支持 mp3/wav/flac/ogg/m4a/aac） |
| `mic_camera_monitor` | 按需开启 | 麦克风/摄像头实时隐私占用告警（只读注册表不点亮指示灯，结合进程快照消除崩溃僵尸误报，双设备占用自动合并并按风险等级红/橙高亮） |

---

## 快速上手

### 1. 下载与运行（绿色便携版）

1. 前往 [Releases](https://github.com/Creat55/MateX/releases) 下载 `MateInfinity-v1.0.0-windows-x64.zip`。
2. 解压到任意目录（保持 `MateInfinity.exe`、`MateInfinitySettings.exe` 与 `resources/` 同级）。
3. 双击运行 **`MateInfinity.exe`**，任务栏将立即出现监控条，系统托盘同步显示图标。

### 2. 开启 CPU 温度读取（可选）

1. 安装 [PawnIO](https://pawnio.eu/) 驱动（`>= 2.2.0`）。
2. 右键任务栏监控条或系统托盘图标 → **打开设置** → **关于** → 开启 **管理员权限启动（免 UAC）**。
3. 首次授权一次 UAC 后，`MateInfinity.exe` 将自动切换为单进程高权限运行并立即显示 CPU 温度，此后开机自启与日常启动均不再弹 UAC。

### 3. 任务栏交互与常用快捷键

- **任务栏交互**：
  - **右键监控条 / 托盘图标**：打开设置、隐藏/显示监控条、退出程序。
  - **翻页**：内容超出任务栏可用区时，支持滚轮翻页或点击两侧 `<` / `>` 翻页槽。
- **剪贴板历史（`clipboard_plugin`）**：
  - 正常 `Ctrl+C` / `Ctrl+X` 自动压入 LIFO 历史栈。
  - 按住 `Ctrl` 连续点按 `V`（或 `Shift+V` 回溯）即可在任务栏实时预览并选择历史条目粘贴。
- **音乐播放器（`music_player_plugin`）**：
  - 在 **设置 → 插件配置 → 音乐播放器** 选择本地音乐目录。
  - 默认全局快捷键（可在设置中自定义）：
    - `Ctrl + Shift + P`：播放 / 暂停（暂停后任务栏自动隐藏播放器区块，空闲 10s 自动释放声卡会话）
    - `Ctrl + Shift + N`：下一首
    - `Ctrl + Shift + B`：上一首

---

## 从源码构建

### 环境要求

- Windows 10 / 11（x64）
- Rust 稳定版工具链（推荐 `1.85+` / `edition 2024` 支持）
- Node.js（用于运行 `scripts/plugins.mjs` 与打包脚本，无需任何 npm 依赖或前端工具链）

### 克隆仓库（必须包含子模块）

```powershell
git clone --recurse-submodules https://github.com/Creat55/MateX.git
cd MateX
```

拉取更新后同步子模块指针：

```powershell
git pull
git submodule update --init --recursive
```

### 编译与测试

```powershell
# 全工作区静态检查与单元测试
cargo check --workspace
cargo test --workspace

# 构建默认 7 个发行版插件并同步到 app/resources/ 与 target/release/resources/
node scripts/plugins.mjs build release
# （如需包含实验性插件 email_monitor_plugin / smzdm_plugin，可追加 --all）

# 构建主程序与设置界面 Release 可执行文件
cargo build --release -p mateinfinity -p mateinfinity_settings

# 一键构建并打包便携发布压缩包（输出至 dist/MateInfinity-v1.0.0-windows-x64.zip）
node scripts/package-release.mjs
```

---

## 仓库结构

```text
core/                 mateinfinity_core：共享配置持久化、统一 Rust i18n、自启动、免 UAC 任务计划、IPC 协议、原生对话框
app/                  MateInfinity.exe：零 GPUI 常驻任务栏监控宿主（Win32 任务栏子窗口、软件光栅 D2D、托盘、插件宿主）
settings-ui/          MateInfinitySettings.exe：按需启动的 GPUI-CE 独立设置中心进程
monitor_plugin_abi/   宿主与插件共用的稳定 C ABI crate（v1 / v2 / v3 长期向后兼容）
plugins/*             业务插件独立子模块（编译为运行时动态加载的 cdylib DLL）
lang/                 统一多语言 JSON（按主程序与各插件分目录，编译时自动同步）
scripts/              插件构建同步校验脚本（plugins.mjs）与 Release 打包脚本（package-release.mjs）
docs/                 设计文档与架构演进记录
```

---

## 插件 ABI 与排障

- **三代兼容 C ABI**（`monitor_plugin_abi`）：
  - **v1**：结构化 `label + value + unit` 指标模式（`sysinfo`、`nvml`、`amdgpu`）。
  - **v2**：整行文本 + 告警级别 + 自定义网格与配置项（`weather`、`mic_camera_monitor`）。
  - **v3**：区域自绘渲染函数表 + 全局键盘/剪贴板事件订阅（`clipboard`、`music_player`）。
- **受控诊断日志**：设置环境变量 `MATEINFINITY_TRACE=1` 后启动，日志写入同目录 `monitor-trace.log`（超过 2 MiB 自动轮换，可用 `MATEINFINITY_TRACE_FILE` 指定路径）；默认关闭时不产生磁盘日志 I/O。

---

## 开源致谢

- [GPUI-CE](https://crates.io/crates/gpui-ce)：高性能 Rust 原生桌面 UI 框架（设置中心进程）
- [PawnIO](https://pawnio.eu/)：官方签名内核硬件传感器模块（LGPL-2.1-or-later，存放于 `resources/pawnio/` 动态加载）
- [Symphonia](https://github.com/pdeljanov/Symphonia)（MPL-2.0）、[cpal](https://github.com/RustAudio/cpal)、[rustfft](https://github.com/ejmahler/RustFFT)、[windows-rs](https://github.com/microsoft/windows-rs)
