# AGENTS.md

## 项目定位

MateX（产品名 MateInfinity / 品牌名 Mate∞）：纯 Rust + GPUI（社区版 `gpui-ce`）的 Windows 桌面任务栏监控工具，采用三 crate 轻量化拆分：
- `core/`（`mateinfinity_core`）：共享基础层（配置持久化、统一 Rust i18n、自启动、免 UAC 管理员任务计划、IPC 类型、原生对话框）。
- `app/`（`MateInfinity.exe`）：零 GPUI 依赖的常驻任务栏监控进程（Win32 任务栏子窗口、纯软件光栅 D2D 渲染、原生系统托盘、插件宿主、IPC 服务端）。
- `settings-ui/`（`MateInfinitySettings.exe`）：按需启动、关闭即彻底释放的 GPUI-CE 设置界面独立进程。
- `monitor_plugin_abi` 是宿主与插件共用的 ABI crate，插件以 DLL 形式在运行时加载。

## 构建与验证

- 主程序与设置 UI：仓库根目录执行 `cargo check --workspace` / `cargo test --workspace`（验证通过的最低标准）。
- 发布构建：`cargo build --release -p mateinfinity -p mateinfinity_settings`；插件构建与同步：`cargo xtask plugins build <debug|release>`（纯 Rust `xtask`，零 Node.js 依赖，将插件 DLL 与清单同步到 `app/resources` 及对应构建目录）；一键打包便携版：`cargo xtask package`。
- 资源同步：`app/build.rs` 负责把根目录 `lang/` 同步到 `app/resources/lang` 与 `<target>/<profile>/resources/lang`、嵌入 Windows 清单与应用图标，并在需要时兜底复制插件 DLL，均属构建产物。
- 验证只做必要范围，不为了让检查通过而放宽 lint/警告。

## 代码约定

- 只用 Windows 原生 API 实现任务栏能力，不引入跨平台替代层。
- 注释与文档使用中文；公共 API 保留英文命名。
- 插件 ABI 结构体只允许在末尾追加字段，不调整既有字段顺序/类型；删除能力时保留字段并降级为 no-op。
- 不擅自重构、不顺手改动无关文件；一次提交只做一件事，可独立回滚。

## 提交规则

- 每一轮修改完成后（编译/验证通过），必须提交并 push 到 GitHub 远端，不要攒批。

## 子模块约定

- 克隆主仓必须带 `--recurse-submodules`，否则插件目录为空。
- `git pull` 后执行 `git submodule update --init --recursive`，保持插件指针与主仓一致。
- 业务插件（`*_plugin`、`mic_camera_monitor`）是独立私有仓的子模块：改动先在插件仓提交并推送，
  再回主仓提交新的子模块指针，避免主仓指针指向不存在的 commit。
- 禁止在主仓根目录使用 `git add -A` / `git add .`：子模块内的构建产物（如 `target/`、`lang/`）
  和工作区临时文件会被误加入索引，只按需 `git add` 具体路径。
