<div align="center">

<img src="app/icons/icon.png" alt="Mate∞ Logo" width="84" />

# Mate∞（MateInfinity）

**100% 纯 Rust 打造的极致轻量 Windows 任务栏实时监控与效率工具栏**

零 Node.js · 零 WebView · 原生嵌入 Win11 开始按钮左侧 · 插件热插拔 · 稳态内存 ~4.6 MB

[![Release](https://img.shields.io/github/v/release/Creat55/MateInfinity?style=flat-square&color=18a058)](https://github.com/Creat55/MateInfinity/releases)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011-0078D6?style=flat-square&logo=windows)](https://github.com/Creat55/MateInfinity/releases)
[![Rust](https://img.shields.io/badge/100%25%20Pure-Rust%20%2B%20GPUI-DEA584?style=flat-square&logo=rust)](https://www.rust-lang.org/)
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

## 架构亮点

Mate∞ 从底层架构到构建体系均为 Windows 桌面常驻场景深度打磨，彻底摒弃传统 Electron / Tauri / WebView 方案的沉重负担：

1. **三 Crate 极简拆分 & 进程级资源隔离**
   - **`core/`（`mateinfinity_core`）**：共享配置持久化、统一 Rust `i18n`、开机自启、免 UAC 任务计划程序、命名管道 IPC 协议与原生对话框。
   - **`app/`（`MateInfinity.exe`，常驻监控，仅 1.10 MB）**：**零 GPUI、零 WebView 依赖**，仅依赖 7 个基础 crate，常驻进程体积极致精简、增量 Release 编译仅需约 4 秒。
   - **`settings-ui/`（`MateInfinitySettings.exe`，独立设置中心）**：基于官方 **GPUI** 构建，仅在用户打开设置时按需拉起，**关闭窗口即进程彻底退出，100% 归还系统内存与 GPU 显存**。
2. **原生 Win32 任务栏子窗口嵌入（Win11 开始按钮左侧）**
   - 直接以 Win32 子窗口挂载至 `Shell_TrayWnd`，彻底消灭独立悬浮窗常见的闪烁、全屏遮挡与 Z-Index 错乱问题。
   - 自动探测任务栏可用空白区：Windows 11 居中任务栏下精准贴靠在 **Windows 开始按钮左侧**（`icons` 模式），传统/左对齐任务栏下自动贴靠托盘左侧（`tray` 模式），由 WinEvent 实时响应分辨率、DPI、多显示器与任务栏布局变化。
3. **纯软件光栅 Direct2D + 启动冷页工作集回收**
   - 任务栏渲染引擎显式采用 `D2D1_RENDER_TARGET_TYPE_SOFTWARE`，避免常驻监控进程加载动辄 180 MB+ 的显卡 D3D11 着色器驱动（如 `nvwgf2umx.dll` / `nvgpucomp64.dll`）。
   - 启动稳态后自动执行一次性 `K32EmptyWorkingSet` 回收驱动探测等冷初始化页，活跃热页常驻物理内存，将任务管理器内存从 60+ MB 压降至 **~4.6 MB**。
4. **单进程免 UAC 提权机制（零额外后台服务）**
   - 无需像传统监控工具那样常驻额外的 Windows 后台服务进程；在 **设置 → 关于** 一键开启「管理员权限启动（免 UAC）」后，通过 Windows 任务计划程序注册高权限交互任务——**首次授权一次 UAC，此后永久静默单进程高权限运行**，直连 PawnIO 读取 CPU 封装温度与功耗。
5. **高可靠持久化命名管道 IPC + 跨完整性权限通信**
   - 监控进程与设置中心通过持久复用的本地命名管道通信（`PIPE_REJECT_REMOTE_CLIENTS` 杜绝远程访问），服务端配置 SDDL 允许同用户中等完整性设置进程无障碍连接高权限监控宿主，消除短连接重建空窗竞态。
6. **100% 纯 Rust 工程化（零 Node.js / 零前端工具链）**
   - 通过内置 `xtask` 工作区工具接管插件自动发现、编译、SHA-256 清单校验与便携发行包打包，仅需 Rust 工具链即可完成从开发到发版全流程。
   - 维护**唯一一份 Rust `i18n` 多语言体系**（简体中文 / English），主程序、设置界面与全部插件共享语言切换、实时生效。

---

## 极客级性能与资源占用

> 实测环境：Windows 11 x64（AMD Ryzen 7 5700X 16 线程 + RTX 2070 SUPER），同时启用 `sysinfo` + `nvml` + `weather` + `clipboard` + `music_player` 全部核心插件。

| 指标 | 常驻监控待机 | 播放无损音乐 + 30fps 实时频谱 | 设置窗口关闭时 |
| --- | :---: | :---: | :---: |
| **CPU 占用** | **~0.1%** | **~0.6%**（峰值 < 0.9%） | **0.0%** |
| **任务管理器内存（Private WS）** | **~4.6 MB** | **~13.7 MB** | **0.0 MB** |
| **磁盘 I/O** | **0 KB/s** | 256 KB 顺序预读，每数秒突发一次 | **0 KB/s** |
| **可执行文件体积** | **1.10 MB**（`MateInfinity.exe`） | — | 按需启动（`MateInfinitySettings.exe`） |

---

## 插件化体系亮点

Mate∞ 的所有监控与效率能力均由独立编译为动态链接库（`.dll`）的插件提供，宿主不硬编码任何具体硬件或业务指标：

- **三代并存的稳定 C ABI（`monitor_plugin_abi`）**
  - **ABI v1（结构化指标模式）**：`label + value + unit` + 告警级别，适合 CPU / GPU / 网络 / 磁盘等数值监控。
  - **ABI v2（富文本与配置模式）**：整行多格文本（支持 Emoji 与对齐控制）、告警着色、自定义 `m×n` 网格、配置项声明与按需隐藏（返回 `null` 即隐藏，如隐私设备告警）。
  - **ABI v3（区域自绘与输入事件模式）**：宿主提供 Direct2D 渲染函数表（文字/矩形/线条/裁剪/位图）以及全局键盘钩子、剪贴板变更事件订阅，让剪贴板预览、音乐示波器/频谱等复杂交互原生融入任务栏。
- **二进制向后兼容与长度协商**
  - ABI 结构体遵循「只允许在末尾追加字段」约定，宿主通过可选导出 `plugin_info_size()` 动态协商结构体大小，彻底杜绝新旧版本混用导致的越界读取。
- **真正运行期热插拔与资源零残留**
  - 当某个插件的全部指标被关闭时，后台热插拔状态机自动调用 `plugin_shutdown` 并 `FreeLibrary` 卸载 DLL、释放其全部工作线程与内存；重新开启时即时热加载，全程无需重启主程序。
- **按需输入钩子与故障隔离熔断**
  - 只有当前已启用且声明了 `INPUT_KEYBOARD` / `INPUT_CLIPBOARD` 的插件，宿主才会安装对应的系统级钩子，零多余系统监听开销。
  - 每个插件出口均有 `catch_unwind` FFI 安全边界，并配备宿主侧失败隔离门控（LIVE 句柄门），单个插件异常时自动熔断并向设置页上报，绝不拖垮主任务栏进程。
- **清单驱动与 SHA-256 一致性校验**
  - `cargo xtask` 自动从 `cargo metadata` 推导插件并生成 `resources/plugins.json`（含版本号、大小、SHA-256 与构建 Profile），严格防止 Debug/Release 混包或历史残留 DLL 污染发行包。

---

## 内置插件与各插件亮点（v1.0.3 发行版）

v1.0.3 便携发行包默认内置 **6 款经过深度打磨的稳定插件**（源码仓另保留 `email_monitor_plugin` 与 `smzdm_plugin` 两个实验性插件，可按需通过 `--all` 编译）：

> v1.0.3 更新：设置界面迁回官方 GPUI 0.3.0（需 Rust 1.100+）；修复旧版遗留 `Mate∞` 自启项导致每次开机弹出设置窗口。

| 插件 | 默认状态 | 一句话定位 |
| --- | :---: | --- |
| `sysinfo_plugin` | 默认启用 | 系统核心指标与 PawnIO 硬件温度/功耗监控 |
| `nvml_plugin` | 默认启用 | NVIDIA 多显卡温度、功耗、显存与使用率监控 |
| `clipboard_plugin` | 默认启用 | 无弹窗任务栏原位 `Ctrl+V` 加强型 LIFO 剪贴板 |
| `music_player_plugin` | 默认启用 | 支持本地无损 + Bilibili 在线纯音频播放列表的流式播放器 + 实时频谱 |
| `weather_plugin` | 默认启用 | Open-Meteo / wttr.in 双源多日天气滚动预报 |
| `mic_camera_monitor` | 按需开启 | 不亮灯、零僵尸误报的麦克风/摄像头隐私占用告警 |

### 1. 系统与硬件传感器插件（`sysinfo_plugin`）
- **全指标覆盖**：支持 CPU 使用率、封装温度、RAPL 功耗、实时主频，内存已用/总量/占比，网络实时上下行速率（自适应 B/KB/MB 单位），以及磁盘读写速率与硬盘温度。
- **净室 PawnIO 内核温度接入**：纯 Win32 IOCTL 接入官方 PawnIO 驱动，外部加载 `resources/pawnio/` 下的 LGPL-2.1 官方签名模块（加载前强制 FIPS 180-4 SHA-256 校验），原生覆盖 **Intel Family 6** 与 **AMD Family 0x10–0x1A（Zen 1–5 / Ryzen 5000·7000·9000）**。
- **工业级防御设计**：硬件不可用时优雅降级省略显示、绝不伪造 `0°C`；RAPL 32 位能量计数器自动处理回绕与休眠唤醒跨度；硬盘温度采用控制器白名单防唤醒/防蓝屏。

### 2. NVIDIA 显卡监控插件（`nvml_plugin`）
- **优先直连真实驱动库，支持真正热卸载**：绕开新版驱动 `System32\nvml.dll` 引导 stub 会把自己钉死在进程内无法卸载的缺陷，优先解析 `DriverStore` 中的真实 `nvml.dll`，关闭显卡指标后可真正释放模块与工作集。
- **多卡与异常数据清洗**：单卡/多卡（最多 5 张 GPU）自动编号；自动清洗驱动异常或掉卡时的 `u32::MAX` 哨兵值与越界读数；错误日志按 GPU 变体去重，绝不 1Hz 刷屏。

### 3. 加强型剪贴板（`clipboard_plugin`）
- **任务栏原位 `Ctrl+V` 连续遍历，零弹窗不打断焦点**：平时隐身不占任务栏；按住 `Ctrl` 连按 `V` 直接在任务栏内原位翻阅历史（`1/N → 2/N → …`），`Shift+V` 回溯，`Esc` 取消，松开 `Ctrl` 瞬间粘贴。
- **严格 LIFO（后进先出）栈永不乱序**：栈顶永远是最新复制项；翻出并粘贴较早的历史项**绝不改变栈内原有顺序**，只有用户真正重新 `Ctrl+C` 才会去重并提升至栈顶。默认保留 30 条（5~100 可配）与字节预算淘汰（16~256 MiB）。
- **多格式原生保留 + 任务栏实时图片缩略图**：完整保留纯文本、HTML/RTF 富文本、文件列表（`CF_HDROP`）与图片（`CF_DIB` / `CF_DIBV5`），遍历到截图时直接在任务栏实时渲染等比缩略图。
- **智能剪切识别**：精准捕获 `Ctrl+X` 与系统 `Preferred DropEffect (MOVE)`，以 `✂` 图标高亮标注剪切项，可选粘贴剪切文件后安全移入系统回收站（可撤销）。
- **RDP 远程桌面与隐私兼容**：严格白名单读取不触发未知 OLE 延迟渲染，完美兼容 `rdpclip`；系统已持有目标内容时不调 `EmptyClipboard`；自动跳过密码管理器隐私标记；启停双向交接系统剪贴板，内容不丢失。

### 4. 低内存流式音乐播放器（`music_player_plugin` v1.1.0）
- **本地 + Bilibili 在线纯音频多源融合（v1.0.2 新增）**：
  - 支持同时开启本地目录与多个 Bilibili 播放列表（覆盖多 P 分集视频、视频合集 `ugc_season`、单 P 视频、裸 BV 号与 `b23.tv` 短链），在设置页提供专用播放列表链接管理控件（支持增删、逐条开关、自动规范化与去重），统一队列无缝顺序/随机切歌。
  - **纯原生 WinHTTP 流式拉取纯音频 DASH 流（0 磁盘临时文件）**：免登录自动选最高码率 AAC，可选填入 `SESSDATA` 解锁大会员 Hi-Res 无损 FLAC（异常自动回退 AAC）；采用 **256 KiB 分块 HTTP 206 Range + 6 槽 LRU 内存缓存（≤ 1.5 MiB）**、**官方 UPOS CDN 优先**（自动避开易超时的 PCDN 节点）、**下一首静默预解析 + 48 条 PlayURL 缓存** 与长暂停 CDN 签名过期自动续播。
  - **智能标题清洗**：自动剔除 `001_`、`01.`、`P12`、`【Hi-Res】`、`(4K高清)` 等前导序号与营销噪声，统一分隔符为 ` - `，同时保留 `(Live)`、`(DJ版)`、`(粤语)` 等有效版本标注，并保护 `2002年的第一场雪` 等年份开头歌名。
- **~2.3 MB 恒定低内存，无损长曲零截断**：放弃整曲全量解码（动辄 100~300 MB），采用固定 **2.0 MiB 无锁 SPSC 环形缓冲**（约 5.9 秒缓冲），哪怕播放 2 小时无损 FLAC 内存依然恒定，本地切歌首音延迟 `< 20ms`。
- **低磁盘唤醒与省电策略**：`256 KiB` 大块顺序预读 + 高低水位批量解码节流，播放时每数秒才集中顺序读盘/拉块一次，暂停时 **0 磁盘 I/O、0 网络流量、0 CPU**；惰性创建 WASAPI 音频流，连续暂停 10 秒自动释放声卡会话。
- **发烧级音频链路与可视化**：
  - 增量流式 32/48 抽头 Blackman 窗多相 Sinc 抗混叠重采样（下采样阻带 `-80 dB`），RDP / 蓝牙耳机换卡采样率变化时自动 Seek 无缝续播不变调。
  - 优先读取 ID3 / FLAC / VorbisComment / MP4 内嵌「歌手 - 歌名」标签；多轨容器 `track_id` 严格过滤；5.1 声道 ITU 缩混；软削波防爆音与 6ms 斜坡淡入淡出。
  - 32 段对数频谱（+4.5 dB/oct 显示倾斜 + Peak Hold 峰值悬停）与迟滞锁相真实波形双模式示波器，支持 `mp3 / wav / flac / ogg / oga / m4a / aac` 及随机播完一轮防连续重播洗牌。

### 5. 麦克风 / 摄像头隐私监控（`mic_camera_monitor`）
- **纯注册表只读监测，绝不点亮指示灯**：基于 Windows `CapabilityAccessManager` 只读检测，全程不打开音视频硬件，无占用时完全隐身。
- **惰性进程快照消除「僵尸占用」误报**：同时校验 `LastUsedTimeStart > 0 && LastUsedTimeStop == 0` 与子键级权限，仅在检测到活跃 Win32 条目时惰性拍一次 `TH32CS_SNAPPROCESS` 进程快照确认进程存活，彻底杜绝应用崩溃或被强杀后任务栏永久残留占用的行业通病。
- **双设备合并 + 风险分级告警**：同一应用同时占用摄像头与麦克风时自动合并为单条 `📷🎤` 并置顶；摄像头占用标红（`level = 2`）、仅麦克风标橙（`level = 1`），多应用占用自动轮播并显示页码 `(1/N)`。

### 6. 多源天气滚动插件（`weather_plugin`）
- **Open-Meteo + wttr.in 双源容灾**：内置两套免 API Key 天气数据源自由切换，自动滚动展示当前天气、今日时段预报与未来多日预报，支持自定义城市与文字左/中/右对齐。
- **轻量抗畸形数据**：对缺失字段与异常网络响应全面优雅降级，不阻塞任务栏主刷新循环。

---

## 快速上手

### 1. 下载即用（安装版 / 绿色便携版）

1. 前往 [Releases](https://github.com/Creat55/MateInfinity/releases) 下载：
   - **安装版（推荐）**：`MateInfinity-v1.0.3-windows-x64-setup.exe`（中英双语高 DPI 向导，默认当前用户免 UAC 安装，自动配置开始菜单快捷方式与可选开机自启，卸载时自动清理自启与计划任务）
   - **绿色便携版**：`MateInfinity-v1.0.3-windows-x64.zip`（解压至任意目录，保持 `MateInfinity.exe`、`MateInfinitySettings.exe` 与 `resources/` 同级）
2. 启动 **`MateInfinity.exe`**，任务栏开始按钮左侧即刻出现监控条，系统托盘同步常驻图标。

### 2. 开启 CPU 温度显示（可选）

1. 安装 [PawnIO](https://pawnio.eu/) 驱动（`>= 2.2.0`）。
2. 右键任务栏监控条或托盘图标 → **打开设置** → **关于** → 开启 **管理员权限启动（免 UAC）**。
3. 首次确认一次 UAC 授权后，`MateInfinity.exe` 自动切换为单进程高权限运行并立即显示 CPU 温度，此后开机自启与日常启动均不再弹 UAC。

### 3. 交互与默认快捷键

- **任务栏交互**：右键打开原生菜单（打开设置 / 隐藏显示 / 退出）；内容超宽时支持鼠标滚轮翻页或点击两侧 `<` / `>` 箭头翻页。
- **加强型剪贴板**：正常 `Ctrl+C` / `Ctrl+X`；按住 `Ctrl` 连按 `V` 向下翻阅、`Shift+V` 回溯、`Esc` 取消、松开 `Ctrl` 粘贴。
- **流式音乐播放器**（可在设置中自定义目录与快捷键）：
  - `Ctrl + Shift + P`：播放 / 暂停（暂停后任务栏自动隐藏，空闲 10s 自动释放声卡会话）
  - `Ctrl + Shift + N`：下一首
  - `Ctrl + Shift + B`：上一首

---

## 从源码构建（100% 纯 Rust）

### 环境要求

- Windows 10 / 11（x64）
- Rust 1.100.0+ 稳定版工具链（官方 GPUI 0.3.0 要求，支持 `edition 2024`）—— **零 Node.js、零 npm、零 WebView2**

### 克隆仓库

```powershell
# 克隆主仓与全部插件子模块
git clone --recurse-submodules https://github.com/Creat55/MateInfinity.git
cd MateInfinity

# 已有仓库拉取更新后同步子模块指针
git pull
git submodule update --init --recursive
```

### 常用构建与打包指令

| 场景 | 指令 | 说明 |
| --- | --- | --- |
| **一键构建并打包发行版（安装版 + 便携版）** | `cargo xtask package` | 构建 6 款发行插件 + `MateInfinity.exe` + `MateInfinitySettings.exe`，输出 `dist/MateInfinity-v1.0.3-windows-x64-setup.exe`（需 Inno Setup 6）与 `.zip` 及 SHA-256（加 `--skip-installer` 可仅打 ZIP） |
| **全工作区编译检查** | `cargo check --workspace` | 快速验证 `core` / `app` / `settings-ui` / `xtask` 与全部插件 |
| **全工作区单元测试** | `cargo test --workspace` | 运行全部核心逻辑与插件单元测试 |
| **构建并同步插件（Release）** | `cargo xtask plugins build release` | 编译默认 6 款发行插件，写入并校验 `app/resources/plugins.json`（同步至 `target/release/resources/`） |
| **构建并同步插件（Debug）** | `cargo xtask plugins build debug` | 调试开发用插件构建与同步 |
| **包含实验性插件全量构建** | `cargo xtask plugins build release --all` | 额外包含 `email_monitor_plugin` 与 `smzdm_plugin`（`package` 同样支持 `--all`） |
| **仅构建主程序与设置界面** | `cargo build --release -p mateinfinity -p mateinfinity_settings` | 日常修改宿主/UI 增量构建（`mateinfinity` 增量仅 ~4s） |
| **校验插件清单完整性** | `cargo xtask plugins verify release` | 断言 `resources/` 下的 DLL、大小、SHA-256 与 `cargo metadata` 严格一致 |
| **查看推导出的插件清单** | `cargo xtask plugins list` | 打印当前生效的插件 crate 与 DLL 列表 |

> **提示**：执行 `cargo xtask package` 或重新编译 `MateInfinity.exe` 前，若当前任务栏正在运行 `target\release\MateInfinity.exe`，请先右键托盘退出，避免 Windows 文件锁阻止覆盖可执行文件。

---

## 仓库结构

```text
core/                 mateinfinity_core：共享配置、统一 Rust i18n、自启动、免 UAC 任务计划、IPC 协议、原生对话框
app/                  MateInfinity.exe：零 GPUI 常驻任务栏监控宿主（Win32 子窗口、软件光栅 D2D、托盘、插件宿主）
settings-ui/          MateInfinitySettings.exe：按需启动的 GPUI 独立设置中心进程
xtask/                纯 Rust 构建与打包工具（插件编译/同步/SHA-256 校验与安装版/便携版打包）
installer/            Inno Setup 6 双语安装包脚本（`MateInfinity.iss` + 简体中文语言包）
monitor_plugin_abi/   宿主与插件共用的向后兼容 C ABI（v1 / v2 / v3）
plugins/*             独立子模块业务插件（编译为运行时动态加载的 cdylib DLL）
lang/                 统一多语言 JSON（按主程序与各插件分目录，编译自动同步）
docs/                 设计文档、架构演进记录与展示截图
```

---

## 排障与开源致谢

- **受控诊断日志**：设置环境变量 `MATEINFINITY_TRACE=1` 后启动，日志将写入同目录 `monitor-trace.log`（超过 2 MiB 自动轮换，可通过 `MATEINFINITY_TRACE_FILE` 自定义路径）；默认关闭，零磁盘日志开销。
- **开源致谢**：
  - [GPUI](https://gpui.rs/)：高性能 Rust 原生桌面 UI 框架
  - [PawnIO](https://pawnio.eu/)：官方签名内核硬件传感器模块（LGPL-2.1-or-later，存放于 `resources/pawnio/` 动态加载）
  - [Symphonia](https://github.com/pdeljanov/Symphonia)（MPL-2.0）、[cpal](https://github.com/RustAudio/cpal)、[rustfft](https://github.com/ejmahler/RustFFT)、[windows-rs](https://github.com/microsoft/windows-rs)
