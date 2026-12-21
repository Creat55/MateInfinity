// =====================================================================
//  app/src/lib.rs
//  ---------------------------------------------------------------------
//  MateInfinity 常驻任务栏监控主程序（纯 Rust + Win32 + CPU D2D 软件光栅化）。
//  完全不含 GPUI / D3D11 / DirectComposition，体积极小、编译极快、内存极低；
//  用户打开设置时按需拉起同级 `MateInfinitySettings.exe`。
// =====================================================================

pub use mateinfinity_core::{admin_launch, dialogs, error, i18n, t};

mod config;
mod ipc;
mod monitor;
mod state;
mod tray;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentProcess, OpenEventW, SetEvent, WaitForSingleObject,
    EVENT_MODIFY_STATE, INFINITE,
};

use crate::config::{load_settings, save_settings_to_disk};
use crate::monitor::plugin_manager::PluginManager;
use crate::state::{migrate_select_config_values, AppContext, RESTART_ELEVATED, RESTART_NORMAL};

const SINGLE_INSTANCE_MUTEX: windows::core::PCWSTR = w!("Local\\MateInfinity.SingleInstance");
const LEGACY_INSTANCE_MUTEX: windows::core::PCWSTR = w!("Local\\Mate8.SingleInstance");
const SHOW_WINDOW_EVENT: windows::core::PCWSTR = w!("Local\\MateInfinity.ShowWindow");
const LEGACY_SHOW_WINDOW_EVENT: windows::core::PCWSTR = w!("Local\\Mate8.ShowWindow");

struct SingleInstanceGuard {
    mutex: HANDLE,
    legacy_mutex: HANDLE,
    event: HANDLE,
}

unsafe impl Send for SingleInstanceGuard {}
unsafe impl Sync for SingleInstanceGuard {}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.event.is_invalid() && self.event.0 != 0 {
                let _ = CloseHandle(self.event);
            }
            if !self.legacy_mutex.is_invalid() && self.legacy_mutex.0 != 0 {
                let _ = CloseHandle(self.legacy_mutex);
            }
            if !self.mutex.is_invalid() && self.mutex.0 != 0 {
                let _ = CloseHandle(self.mutex);
            }
        }
    }
}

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
            mutex,
            legacy_mutex,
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

/// 启动后延迟回收一次性的冷初始化工作集页（如 NVML 驱动探测表、首帧字体/网络初始化缓冲等），
/// 仅释放不再访问的冷页，活跃热页（约 4~8 MB）仍留在物理内存，不影响任何 1Hz 采集或渲染性能。
fn spawn_startup_memory_trim() {
    let _ = std::thread::Builder::new()
        .name("ws-trim".into())
        .spawn(|| {
            for delay_secs in [4u64, 15u64] {
                std::thread::sleep(std::time::Duration::from_secs(delay_secs));
                unsafe {
                    let _ = K32EmptyWorkingSet(GetCurrentProcess());
                }
            }
        });
}

pub fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // 旧版 Tauri 遗留的 `Mate∞` 自启项会与本版本 `MateInfinity` 项同时拉起两个
    // 监控进程，后一个进程触发单实例“打开设置”信号，导致每次开机弹出设置窗口。
    // 启动时顺手清掉旧值，只保留 `MateInfinity` 一项（详见 core::autostart）。
    mateinfinity_core::autostart::cleanup_legacy_autostart();

    // 1. 一次性 UAC 助手模式（启用/关闭免 UAC 管理员启动计划任务）
    if args.iter().any(|a| a == "--enable-admin-launch") {
        if let Err(e) = admin_launch::run_elevated_enable_helper() {
            eprintln!("[admin-launch] enable failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if args.iter().any(|a| a == "--disable-admin-launch") {
        if let Err(e) = admin_launch::run_elevated_disable_helper() {
            eprintln!("[admin-launch] disable failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    // 2. 若已启用「免 UAC 管理员启动」且当前为普通权限：
    //    先检查是否已有运行中的实例（若已有则直接唤起设置页）；
    //    若无运行中实例，经计划任务免 UAC 拉起唯一的高权限 MateInfinity.exe 后静默退出！
    if !args.iter().any(|a| a == "--no-elevate") && !admin_launch::is_current_process_elevated() {
        let already_running = unsafe {
            match CreateMutexW(None, false, SINGLE_INSTANCE_MUTEX) {
                Ok(h) => {
                    let exists = GetLastError() == ERROR_ALREADY_EXISTS;
                    let _ = CloseHandle(h);
                    exists
                }
                Err(_) => false,
            }
        };
        if !already_running && admin_launch::try_relaunch_elevated_via_task() {
            return;
        }
    }

    // 3. 单实例控制
    let Some(instance_guard) = acquire_single_instance() else {
        return;
    };

    let mut initial_settings = load_settings();
    let (_, mut need_save) = i18n::init_from_saved_language(&initial_settings.language);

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

    spawn_single_instance_listener(ctx.clone(), instance_guard.event);
    ipc::spawn_ipc_server(ctx.clone(), ctx.ipc_stop.clone());
    spawn_startup_memory_trim();

    if let Err(e) = monitor::init_taskbar_monitor(ctx.clone(), pm) {
        let msg = t!("dialog.monitor_failed", e.localized_message());
        eprintln!("[monitor] {msg}");
        dialogs::show_error_box(&t!("dialog.crash_title"), &msg);
        ctx.request_quit();
        std::process::exit(1);
    }

    // 先释放单实例互斥锁，再按需重启（切换管理员/普通权限无缝交接）
    let restart_mode = ctx.pending_restart.load(Ordering::SeqCst);
    drop(instance_guard);

    match restart_mode {
        RESTART_ELEVATED => {
            let _ = admin_launch::try_relaunch_elevated_via_task();
        }
        RESTART_NORMAL => {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg("--no-elevate").spawn();
            }
        }
        _ => {}
    }
}
