mod autostart;
mod config;
mod dialogs;
mod error;
mod i18n;
mod ipc;
mod monitor;
mod sensor_service;
mod state;
mod tray;
mod ui;

use std::sync::Arc;

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE,
    INFINITE,
};

use crate::config::{load_settings, save_settings_to_disk};
use crate::monitor::plugin_manager::PluginManager;
use crate::state::{migrate_select_config_values, AppContext};

const SINGLE_INSTANCE_MUTEX: windows::core::PCWSTR = w!("Local\\MateInfinity.SingleInstance");
const LEGACY_INSTANCE_MUTEX: windows::core::PCWSTR = w!("Local\\Mate8.SingleInstance");
const SHOW_WINDOW_EVENT: windows::core::PCWSTR = w!("Local\\MateInfinity.ShowWindow");
const LEGACY_SHOW_WINDOW_EVENT: windows::core::PCWSTR = w!("Local\\Mate8.ShowWindow");

struct SingleInstanceGuard {
    _mutex: HANDLE,
    _legacy_mutex: HANDLE,
    event: HANDLE,
}

unsafe impl Send for SingleInstanceGuard {}
unsafe impl Sync for SingleInstanceGuard {}

fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    unsafe {
        let mutex = match CreateMutexW(None, false, SINGLE_INSTANCE_MUTEX) {
            Ok(h) => h,
            Err(_) => return None,
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(mutex);
            signal_existing_instance(SHOW_WINDOW_EVENT);
            return None;
        }

        let legacy_mutex = match CreateMutexW(None, false, LEGACY_INSTANCE_MUTEX) {
            Ok(h) => h,
            Err(_) => {
                let _ = CloseHandle(mutex);
                return None;
            }
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(legacy_mutex);
            let _ = CloseHandle(mutex);
            signal_existing_instance(LEGACY_SHOW_WINDOW_EVENT);
            return None;
        }

        let event = match CreateEventW(None, false, false, SHOW_WINDOW_EVENT) {
            Ok(h) => h,
            Err(_) => {
                let _ = CloseHandle(legacy_mutex);
                let _ = CloseHandle(mutex);
                return None;
            }
        };

        Some(SingleInstanceGuard {
            _mutex: mutex,
            _legacy_mutex: legacy_mutex,
            event,
        })
    }
}

unsafe fn signal_existing_instance(event_name: windows::core::PCWSTR) {
    if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, event_name) {
        let _ = SetEvent(event);
        let _ = CloseHandle(event);
    }
}

fn spawn_single_instance_listener(ctx: Arc<AppContext>, event: HANDLE) {
    let raw_handle = event.0 as usize;
    std::thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || {
            let event = HANDLE(raw_handle as isize);
            loop {
                let waited = unsafe { WaitForSingleObject(event, INFINITE) };
                if waited.0 != 0 {
                    break;
                }
                ctx.request_show_settings();
            }
        })
        .ok();
}

/// 统一初始化 Rust I18nManager（监控常驻进程与 `--settings` 子进程共用同一份语言文件）。
fn init_i18n_from_settings(saved_language: &str) -> (String, bool) {
    let i18n = i18n::I18nManager::instance();
    if let Some(lang_dir) = i18n::find_lang_dir() {
        i18n.load_all(&lang_dir);
    } else {
        eprintln!("[i18n] 警告：未找到 lang 目录，将使用原始 key");
    }

    let mut need_save = false;
    let locale = if saved_language.is_empty() {
        need_save = true;
        i18n::I18nManager::system_locale().to_string()
    } else {
        let normalized = i18n::normalize_locale(saved_language);
        if normalized != saved_language {
            need_save = true;
        }
        normalized
    };
    i18n.set_locale(&locale);
    (locale, need_save)
}

/// 应用程序总入口（由 `main.rs` 调用）。
///
/// 命令行模式分流（在单实例检查之前执行，避免被常驻进程吞掉）：
/// - `--sensor-service`：LocalSystem 只读 PawnIO 硬件传感器服务（SCM 调度）；
/// - `--install-sensor-service` / `--uninstall-sensor-service`：一次性 UAC 提权安装/卸载助手；
/// - `--settings`：按需启动的 GPUI 设置窗口子进程（关闭即退出，100% 释放 GPUI/D3D11 资源）；
/// - 无参数：常驻任务栏监控 + 原生系统托盘进程（不初始化 GPUI，极致轻量）。
pub fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--sensor-service") {
        sensor_service::service::run_scm_service();
        return;
    }

    if args.iter().any(|a| a == "--install-sensor-service") {
        if let Err(e) = sensor_service::run_elevated_install_helper() {
            eprintln!("[sensor-service] install failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if args.iter().any(|a| a == "--uninstall-sensor-service") {
        if let Err(e) = sensor_service::run_elevated_uninstall_helper() {
            eprintln!("[sensor-service] uninstall failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if args.iter().any(|a| a == "--settings") {
        let settings = load_settings();
        let _ = init_i18n_from_settings(&settings.language);
        ui::run_settings_subprocess();
        return;
    }

    // ==================== 默认模式：常驻任务栏监控 + 系统托盘（零 GPUI 开销） ====================
    let Some(instance_guard) = acquire_single_instance() else {
        return;
    };

    let mut initial_settings = load_settings();
    let (_, mut need_save) = init_i18n_from_settings(&initial_settings.language);

    if initial_settings.display.position_mode.is_empty() {
        let detected = monitor::taskbar::detect_initial_position_mode();
        initial_settings.display.position_mode = match detected {
            monitor::taskbar::PositionMode::Icons => "icons",
            monitor::taskbar::PositionMode::Tray => "tray",
        }
        .to_string();
        need_save = true;
    }

    let ctx = AppContext::new(initial_settings);
    if need_save {
        let _ = save_settings_to_disk(&ctx);
    }

    let pm = match PluginManager::new(ctx.clone()) {
        Ok(pm) => Arc::new(pm),
        Err(e) => {
            let msg = t!("dialog.plugin_init_failed", e.localized_message());
            eprintln!("[app] {msg}");
            dialogs::show_error_box(&t!("dialog.fatal_title"), &msg);
            std::process::exit(1);
        }
    };

    {
        let infos = pm.plugin_infos();
        let migrated = {
            let mut cfg = ctx.plugin_configs.lock().unwrap();
            let changed = migrate_select_config_values(&mut cfg, &infos);
            pm.push_all_configs(&cfg);
            changed
        };
        if migrated {
            let _ = save_settings_to_disk(&ctx);
        }
    }

    let _ = ctx.plugin_manager.set(pm.clone());

    // 启动单实例唤醒监听与轻量级命名管道 IPC 服务
    spawn_single_instance_listener(ctx.clone(), instance_guard.event);
    ipc::spawn_ipc_server(ctx.clone(), ctx.ipc_stop.clone());

    // 主线程直接运行 Win32 任务栏监控 + 系统托盘消息循环（完全不初始化 GPUI/D3D11）
    if let Err(e) = monitor::init_taskbar_monitor(ctx.clone(), pm) {
        let msg = t!("dialog.monitor_failed", e.localized_message());
        eprintln!("[monitor] {msg}");
        dialogs::show_error_box(&t!("dialog.crash_title"), &msg);
        ctx.request_quit();
        std::process::exit(1);
    }

    drop(instance_guard);
}
