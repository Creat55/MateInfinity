// =====================================================================
//  core/src/lib.rs
//  ---------------------------------------------------------------------
//  Mate∞ 共享核心库（纯 Rust + Win32 原生 API，零 GPUI 依赖，编译 < 1 秒）。
//  常驻监控进程（MateInfinity.exe）与按需设置的 GPUI 进程（MateInfinitySettings.exe）
//  共用同一套配置、同一套唯一 Rust I18nManager、同一套 IPC 协议与系统能力。
// =====================================================================

pub mod admin_launch;
pub mod autostart;
pub mod config;
pub mod dialogs;
pub mod error;
pub mod i18n;
pub mod ipc_types;
