mod autostart;
mod config;
mod dialogs;
mod error;
mod i18n;
mod monitor;
mod state;
mod tray;
mod ui;

use std::sync::Arc;

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject,
    EVENT_MODIFY_STATE, INFINITE,
};

use crate::config::{load_settings, save_settings_to_disk};
use crate::monitor::plugin_manager::PluginManager;
use crate::state::{migrate_select_config_values, AppContext};

// =====================================================================
//  单实例控制（Windows 命名 Mutex + 命名 Event）
//
//  机制：
//    - 首个实例创建命名 Mutex（Local\MateInfinity.SingleInstance）和命名 Event
//      （Local\MateInfinity.ShowWindow），并启动后台监听线程等待 Event。
//    - 重复启动的实例检测到 ERROR_ALREADY_EXISTS，OpenEvent + SetEvent 唤醒已有实例
//      弹出设置窗口，随后静默退出（零 GPUI 窗口或插件初始化开销）。
//    - 兼容旧版 Mate8 的单实例互斥名，避免新旧版本双开冲突。
// =====================================================================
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

/// 应用程序总入口（由 `main.rs` 调用）。
pub fn run() {
    // 1. 单实例检查（在任何 UI / 插件初始化之前完成）
    let Some(instance_guard) = acquire_single_instance() else {
        return;
    };

    // 2. 加载持久化配置
    let mut initial_settings = load_settings();

    // 3. 初始化全应用唯一 Rust I18nManager（UI、任务栏、托盘、弹窗、插件共用）
    let i18n = i18n::I18nManager::instance();
    if let Some(lang_dir) = i18n::find_lang_dir() {
        i18n.load_all(&lang_dir);
    } else {
        eprintln!("[i18n] 警告：未找到 lang 目录，将使用原始 key");
    }

    let mut need_save = false;
    let initial_locale = if initial_settings.language.is_empty() {
        need_save = true;
        i18n::I18nManager::system_locale().to_string()
    } else {
        let normalized = i18n::normalize_locale(&initial_settings.language);
        if normalized != initial_settings.language {
            need_save = true;
        }
        normalized
    };
    i18n.set_locale(&initial_locale);

    // 4. 首次启动自动检测任务栏定位模式（Win11 居中 → icons，其它 → tray）
    if initial_settings.display.position_mode.is_empty() {
        let detected = monitor::taskbar::detect_initial_position_mode();
        initial_settings.display.position_mode = match detected {
            monitor::taskbar::PositionMode::Icons => "icons",
            monitor::taskbar::PositionMode::Tray => "tray",
        }
        .to_string();
        need_save = true;
    }

    // 5. 创建全局共享上下文
    let ctx = AppContext::new(initial_settings);
    if need_save {
        let _ = save_settings_to_disk(&ctx);
    }

    // 6. 自动发现并加载所有插件 DLL
    let pm = match PluginManager::new(ctx.clone()) {
        Ok(pm) => Arc::new(pm),
        Err(e) => {
            let msg = t!("dialog.plugin_init_failed", e.localized_message());
            eprintln!("[app] {msg}");
            dialogs::show_error_box(&t!("dialog.fatal_title"), &msg);
            std::process::exit(1);
        }
    };

    // 7. 一次性迁移历史 SELECT 译文配置值，并将已保存配置推送给所有已加载插件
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

    // 8. 启动单实例唤醒监听线程（二次启动直接唤起 GPUI 设置窗口）
    spawn_single_instance_listener(ctx.clone(), instance_guard.event);

    // 9. 启动任务栏常驻监控 + 原生系统托盘线程
    let ctx_monitor = ctx.clone();
    let pm_monitor = pm.clone();
    std::thread::Builder::new()
        .name("taskbar-monitor".into())
        .spawn(move || {
            if let Err(e) = monitor::init_taskbar_monitor(ctx_monitor.clone(), pm_monitor) {
                let msg = t!("dialog.monitor_failed", e.localized_message());
                eprintln!("[monitor] {msg}");
                dialogs::show_error_box(&t!("dialog.crash_title"), &msg);
                ctx_monitor.request_quit();
            }
        })
        .expect("启动任务栏监控线程失败");

    // 10. 在主线程运行 GPUI Community Edition 应用循环（QuitMode::Explicit，默认静默驻留后台）
    ui::run_gpui_app(ctx);

    // 保持单实例句柄存活至整个进程退出
    drop(instance_guard);
}
