// =====================================================================
//  app/src/ipc.rs
//  ---------------------------------------------------------------------
//  常驻监控进程（Monitor）与按需启动的 GPUI 设置子进程（--settings）之间的
//  轻量级 Windows 命名管道 IPC。
//
//  设计要点：
//    - 管道名：`\\.\pipe\MateInfinity.Control.v1`
//    - 仅允许本机连接（PIPE_REJECT_REMOTE_CLIENTS），默认继承当前用户安全上下文；
//    - 帧格式：4 字节小端长度 + UTF-8 JSON 负载（单帧上限 4MB）；
//    - 常驻进程平时阻塞在 ConnectNamedPipe（0% CPU），打开设置窗后单次请求 <0.5ms；
//    - 设置窗关闭时 `--settings` 子进程彻底退出，OS 立即回收 100% GPUI/D3D11/字体缓存。
// =====================================================================

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE,
    HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};

use crate::config::{app_config_dir, DisplayState};
use crate::error::AppError;
use crate::monitor::plugin_manager::plugin_handle::SafePluginInfo;
use crate::state::{AppContext, AppInfo};

const CONTROL_PIPE_NAME: &str = r"\\.\pipe\MateInfinity.Control.v1";
const MAX_FRAME_LEN: usize = 4 * 1024 * 1024;

pub const FOCUS_SETTINGS_EVENT: PCWSTR = w!("Local\\MateInfinity.FocusSettings");
pub const REFRESH_ERRORS_EVENT: PCWSTR = w!("Local\\MateInfinity.RefreshErrors");
pub const CLOSE_SETTINGS_EVENT: PCWSTR = w!("Local\\MateInfinity.CloseSettings");
pub const SETTINGS_WINDOW_MUTEX: PCWSTR = w!("Local\\MateInfinity.SettingsWindow");

#[derive(Debug, Serialize, Deserialize)]
enum IpcRequest {
    GetPluginsLocalized,
    GetPluginLoadErrors,
    GetMetrics,
    SaveMetrics(IndexMap<String, bool>),
    GetDisplayState,
    SaveDisplayState(DisplayState),
    GetPluginConfigs,
    SetPluginConfig {
        plugin_id: String,
        key: String,
        value: String,
    },
    GetPluginAlignments,
    SetPluginAlignment {
        plugin_id: String,
        align: String,
    },
    SetLanguage(String),
    GetTheme,
    SetTheme(String),
}

#[derive(Debug, Serialize, Deserialize)]
enum IpcResponse {
    Ok,
    Error(String),
    Plugins(Vec<SafePluginInfo>),
    Errors(Vec<String>),
    Metrics(IndexMap<String, bool>),
    Display(DisplayState),
    PluginConfigs(HashMap<String, HashMap<String, String>>),
    PluginAlignments(HashMap<String, String>),
    StringVal(String),
}

// =====================================================================
//  常驻进程：命名事件触发与 IPC 服务端
// =====================================================================

/// 尝试触发一个命名事件（目标进程不存在时静默返回 false）。
pub fn pulse_named_event(name: PCWSTR) -> bool {
    unsafe {
        if let Ok(h) = OpenEventW(EVENT_MODIFY_STATE, false, name) {
            let _ = SetEvent(h);
            let _ = CloseHandle(h);
            return true;
        }
    }
    false
}

/// 打开或置前 GPUI 设置子进程：
/// - 若 `--settings` 子进程已在运行，发事件让其窗口置前；
/// - 否则按需拉起一个新的 `mateinfinity.exe --settings` 子进程。
pub fn open_or_focus_settings_subprocess() {
    if pulse_named_event(FOCUS_SETTINGS_EVENT) {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--settings").spawn();
    }
}

/// 通知已打开的设置子进程刷新插件错误列表（未打开时无操作）。
pub fn notify_settings_errors() {
    let _ = pulse_named_event(REFRESH_ERRORS_EVENT);
}

/// 退出主程序时通知已打开的设置子进程一并关闭。
pub fn close_settings_subprocess() {
    let _ = pulse_named_event(CLOSE_SETTINGS_EVENT);
}

/// 在常驻监控进程中启动轻量级命名管道 IPC 服务线程。
pub fn spawn_ipc_server(ctx: Arc<AppContext>, stop: Arc<AtomicBool>) {
    std::thread::Builder::new()
        .name("settings-ipc-server".into())
        .spawn(move || {
            let pipe_h = HSTRING::from(CONTROL_PIPE_NAME);
            while !stop.load(Ordering::SeqCst) {
                let pipe = unsafe {
                    CreateNamedPipeW(
                        &pipe_h,
                        PIPE_ACCESS_DUPLEX,
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                        4,
                        65536,
                        65536,
                        1000,
                        None,
                    )
                };
                if pipe == INVALID_HANDLE_VALUE || pipe.is_invalid() {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    continue;
                }

                let connected = unsafe {
                    match ConnectNamedPipe(pipe, None) {
                        Ok(()) => true,
                        Err(_) => GetLastError() == ERROR_PIPE_CONNECTED,
                    }
                };

                if connected && !stop.load(Ordering::SeqCst) {
                    if let Some(req_bytes) = read_frame(pipe) {
                        let resp = match serde_json::from_slice::<IpcRequest>(&req_bytes) {
                            Ok(req) => dispatch_request(&ctx, req),
                            Err(e) => IpcResponse::Error(format!("IPC decode failed: {e}")),
                        };
                        if let Ok(out_bytes) = serde_json::to_vec(&resp) {
                            let _ = write_frame(pipe, &out_bytes);
                        }
                    }
                }

                unsafe {
                    let _ = FlushFileBuffers(pipe);
                    let _ = DisconnectNamedPipe(pipe);
                    let _ = CloseHandle(pipe);
                }
            }
        })
        .ok();
}

/// 唤醒阻塞中的 IPC 服务线程以便优雅退出。
pub fn wake_ipc_server() {
    let pipe_h = HSTRING::from(CONTROL_PIPE_NAME);
    unsafe {
        if let Ok(h) = CreateFileW(
            &pipe_h,
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        ) {
            let _ = CloseHandle(h);
        }
    }
}

fn dispatch_request(ctx: &AppContext, req: IpcRequest) -> IpcResponse {
    match req {
        IpcRequest::GetPluginsLocalized => IpcResponse::Plugins(ctx.get_plugins_localized()),
        IpcRequest::GetPluginLoadErrors => IpcResponse::Errors(ctx.get_plugin_load_errors()),
        IpcRequest::GetMetrics => IpcResponse::Metrics(ctx.get_metrics()),
        IpcRequest::SaveMetrics(m) => match ctx.save_metrics(m) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error(e.localized_message()),
        },
        IpcRequest::GetDisplayState => IpcResponse::Display(ctx.get_display_state()),
        IpcRequest::SaveDisplayState(d) => match ctx.save_display_state(d) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error(e.localized_message()),
        },
        IpcRequest::GetPluginConfigs => IpcResponse::PluginConfigs(ctx.get_plugin_configs()),
        IpcRequest::SetPluginConfig {
            plugin_id,
            key,
            value,
        } => match ctx.set_plugin_config(&plugin_id, &key, &value) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error(e.localized_message()),
        },
        IpcRequest::GetPluginAlignments => {
            IpcResponse::PluginAlignments(ctx.get_plugin_alignments())
        }
        IpcRequest::SetPluginAlignment { plugin_id, align } => {
            match ctx.set_plugin_alignment(&plugin_id, &align) {
                Ok(()) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error(e.localized_message()),
            }
        }
        IpcRequest::SetLanguage(loc) => match ctx.set_language(&loc) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error(e.localized_message()),
        },
        IpcRequest::GetTheme => IpcResponse::StringVal(ctx.get_theme()),
        IpcRequest::SetTheme(theme) => match ctx.set_theme(&theme) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error(e.localized_message()),
        },
    }
}

// =====================================================================
//  --settings 子进程客户端（SettingsClient）
// =====================================================================

/// GPUI 设置子进程使用的轻量级客户端，接口与 `AppContext` 保持一致。
pub struct SettingsClient;

impl SettingsClient {
    pub fn new() -> Arc<Self> {
        Arc::new(Self)
    }

    fn call(&self, req: &IpcRequest) -> Result<IpcResponse, String> {
        let pipe_h = HSTRING::from(CONTROL_PIPE_NAME);
        let pipe = open_client_pipe(&pipe_h)?;
        let payload = serde_json::to_vec(req).map_err(|e| e.to_string())?;
        let res = (|| -> Result<IpcResponse, String> {
            write_frame(pipe, &payload)?;
            let resp_bytes = read_frame(pipe).ok_or_else(|| "IPC response truncated".to_string())?;
            serde_json::from_slice::<IpcResponse>(&resp_bytes).map_err(|e| e.to_string())
        })();
        unsafe {
            let _ = CloseHandle(pipe);
        }
        res
    }

    pub fn app_info(&self) -> AppInfo {
        let authors = env!("CARGO_PKG_AUTHORS")
            .split(':')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        AppInfo {
            name: "Mate∞".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            description: crate::t!("about.description"),
            authors,
        }
    }

    pub fn get_plugins_localized(&self) -> Vec<SafePluginInfo> {
        match self.call(&IpcRequest::GetPluginsLocalized) {
            Ok(IpcResponse::Plugins(v)) => v,
            _ => Vec::new(),
        }
    }

    pub fn get_plugin_load_errors(&self) -> Vec<String> {
        match self.call(&IpcRequest::GetPluginLoadErrors) {
            Ok(IpcResponse::Errors(v)) => v,
            _ => Vec::new(),
        }
    }

    pub fn get_metrics(&self) -> IndexMap<String, bool> {
        match self.call(&IpcRequest::GetMetrics) {
            Ok(IpcResponse::Metrics(m)) => m,
            _ => crate::config::load_settings().metric.metrics,
        }
    }

    pub fn save_metrics(&self, metrics: IndexMap<String, bool>) -> Result<(), String> {
        match self.call(&IpcRequest::SaveMetrics(metrics))? {
            IpcResponse::Ok => Ok(()),
            IpcResponse::Error(e) => Err(e),
            _ => Err("Unexpected IPC response".to_string()),
        }
    }

    pub fn get_display_state(&self) -> DisplayState {
        match self.call(&IpcRequest::GetDisplayState) {
            Ok(IpcResponse::Display(d)) => d,
            _ => crate::config::load_settings().display,
        }
    }

    pub fn save_display_state(&self, state: DisplayState) -> Result<(), String> {
        match self.call(&IpcRequest::SaveDisplayState(state))? {
            IpcResponse::Ok => Ok(()),
            IpcResponse::Error(e) => Err(e),
            _ => Err("Unexpected IPC response".to_string()),
        }
    }

    pub fn get_plugin_configs(&self) -> HashMap<String, HashMap<String, String>> {
        match self.call(&IpcRequest::GetPluginConfigs) {
            Ok(IpcResponse::PluginConfigs(c)) => c,
            _ => HashMap::new(),
        }
    }

    pub fn set_plugin_config(&self, plugin_id: &str, key: &str, value: &str) -> Result<(), String> {
        match self.call(&IpcRequest::SetPluginConfig {
            plugin_id: plugin_id.to_string(),
            key: key.to_string(),
            value: value.to_string(),
        })? {
            IpcResponse::Ok => Ok(()),
            IpcResponse::Error(e) => Err(e),
            _ => Err("Unexpected IPC response".to_string()),
        }
    }

    pub fn get_plugin_alignments(&self) -> HashMap<String, String> {
        match self.call(&IpcRequest::GetPluginAlignments) {
            Ok(IpcResponse::PluginAlignments(a)) => a,
            _ => HashMap::new(),
        }
    }

    pub fn set_plugin_alignment(&self, plugin_id: &str, align: &str) -> Result<(), String> {
        match self.call(&IpcRequest::SetPluginAlignment {
            plugin_id: plugin_id.to_string(),
            align: align.to_string(),
        })? {
            IpcResponse::Ok => Ok(()),
            IpcResponse::Error(e) => Err(e),
            _ => Err("Unexpected IPC response".to_string()),
        }
    }

    pub fn set_language(&self, locale: &str) -> Result<(), String> {
        // 同步更新本设置子进程内的唯一 Rust I18nManager 与常驻监控进程
        crate::i18n::I18nManager::instance().set_locale(locale);
        match self.call(&IpcRequest::SetLanguage(locale.to_string()))? {
            IpcResponse::Ok => Ok(()),
            IpcResponse::Error(e) => Err(e),
            _ => Err("Unexpected IPC response".to_string()),
        }
    }

    pub fn get_theme(&self) -> String {
        match self.call(&IpcRequest::GetTheme) {
            Ok(IpcResponse::StringVal(t)) => t,
            _ => crate::config::load_settings().theme,
        }
    }

    pub fn set_theme(&self, theme: &str) -> Result<(), String> {
        match self.call(&IpcRequest::SetTheme(theme.to_string()))? {
            IpcResponse::Ok => Ok(()),
            IpcResponse::Error(e) => Err(e),
            _ => Err("Unexpected IPC response".to_string()),
        }
    }

    pub fn open_config_dir(&self) -> Result<(), AppError> {
        let dir = app_config_dir()?;
        crate::dialogs::open_in_explorer(&dir)
    }
}

fn open_client_pipe(pipe_h: &HSTRING) -> Result<HANDLE, String> {
    for _ in 0..5 {
        let res = unsafe {
            CreateFileW(
                pipe_h,
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        };
        match res {
            Ok(h) if !h.is_invalid() && h != INVALID_HANDLE_VALUE => return Ok(h),
            _ => {
                let err = unsafe { GetLastError() };
                if err == ERROR_PIPE_BUSY {
                    unsafe {
                        let _ = WaitNamedPipeW(pipe_h, 500);
                    }
                } else {
                    return Err(format!("Cannot connect to monitor service (err={})", err.0));
                }
            }
        }
    }
    Err("Monitor IPC pipe busy".to_string())
}

fn read_exact_pipe(handle: HANDLE, mut buf: &mut [u8]) -> bool {
    while !buf.is_empty() {
        let mut n: u32 = 0;
        let ok = unsafe { ReadFile(handle, Some(buf), Some(&mut n), None).is_ok() };
        if !ok || n == 0 {
            return false;
        }
        buf = &mut buf[n as usize..];
    }
    true
}

fn write_all_pipe(handle: HANDLE, mut buf: &[u8]) -> Result<(), String> {
    while !buf.is_empty() {
        let mut n: u32 = 0;
        let ok = unsafe { WriteFile(handle, Some(buf), Some(&mut n), None).is_ok() };
        if !ok || n == 0 {
            return Err("IPC write failed".to_string());
        }
        buf = &buf[n as usize..];
    }
    Ok(())
}

fn read_frame(handle: HANDLE) -> Option<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    if !read_exact_pipe(handle, &mut len_buf) {
        return None;
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_LEN {
        return None;
    }
    let mut data = vec![0u8; len];
    if !read_exact_pipe(handle, &mut data) {
        return None;
    }
    Some(data)
}

fn write_frame(handle: HANDLE, data: &[u8]) -> Result<(), String> {
    if data.len() > MAX_FRAME_LEN {
        return Err("IPC frame too large".to_string());
    }
    let len_buf = (data.len() as u32).to_le_bytes();
    write_all_pipe(handle, &len_buf)?;
    write_all_pipe(handle, data)?;
    Ok(())
}
