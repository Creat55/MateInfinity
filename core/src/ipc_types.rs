// =====================================================================
//  core/src/ipc_types.rs
//  ---------------------------------------------------------------------
//  常驻监控进程（MateInfinity.exe）与按需 GPUI 设置进程（MateInfinitySettings.exe）
//  之间的命名管道 IPC 协议定义、帧收发辅助与设置端客户端（SettingsClient）。
// =====================================================================

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE,
    HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE, OPEN_EXISTING,
};
use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};

use crate::admin_launch::AdminLaunchStatus;
use crate::config::{app_config_dir, DisplayState};
use crate::error::AppError;

pub const CONTROL_PIPE_NAME: &str = r"\\.\pipe\MateInfinity.Control.v1";
pub const MAX_FRAME_LEN: usize = 4 * 1024 * 1024;

pub const FOCUS_SETTINGS_EVENT: PCWSTR = w!("Local\\MateInfinity.FocusSettings");
pub const REFRESH_ERRORS_EVENT: PCWSTR = w!("Local\\MateInfinity.RefreshErrors");
pub const CLOSE_SETTINGS_EVENT: PCWSTR = w!("Local\\MateInfinity.CloseSettings");
pub const SETTINGS_WINDOW_MUTEX: PCWSTR = w!("Local\\MateInfinity.SettingsWindow");

/// 关于页应用元信息。
#[derive(Debug, Clone)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafeMetricInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafeConfigItem {
    pub key: String,
    pub label: String,
    pub kind: u32,
    pub default_value: String,
    pub options: Vec<String>,
    pub option_labels: Vec<String>,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafePluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub abi_version: u32,
    pub metrics: Vec<SafeMetricInfo>,
    pub config_items: Vec<SafeConfigItem>,
    pub input_mask: u32,
    pub display_mode: u8,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum IpcRequest {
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
    GetAdminLaunchStatus,
    /// 请求常驻监控进程有序退出并按指定权限模式重启（供切换管理员模式后即时生效）
    RestartMonitor { elevated: bool },
}

#[derive(Debug, Serialize, Deserialize)]
pub enum IpcResponse {
    Ok,
    Error(String),
    Plugins(Vec<SafePluginInfo>),
    Errors(Vec<String>),
    Metrics(IndexMap<String, bool>),
    Display(DisplayState),
    PluginConfigs(HashMap<String, HashMap<String, String>>),
    PluginAlignments(HashMap<String, String>),
    StringVal(String),
    AdminStatus(AdminLaunchStatus),
}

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

pub fn read_exact_pipe(handle: HANDLE, mut buf: &mut [u8]) -> bool {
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

pub fn write_all_pipe(handle: HANDLE, mut buf: &[u8]) -> Result<(), String> {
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

pub fn read_frame(handle: HANDLE) -> Option<Vec<u8>> {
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

pub fn write_frame(handle: HANDLE, data: &[u8]) -> Result<(), String> {
    if data.len() > MAX_FRAME_LEN {
        return Err("IPC frame too large".to_string());
    }
    let len_buf = (data.len() as u32).to_le_bytes();
    write_all_pipe(handle, &len_buf)?;
    write_all_pipe(handle, data)?;
    Ok(())
}

/// 定位同级目录的常驻主程序 `MateInfinity.exe`。
pub fn find_monitor_exe() -> PathBuf {
    if let Ok(mut exe) = std::env::current_exe() {
        exe.set_file_name("MateInfinity.exe");
        if exe.is_file() {
            return exe;
        }
    }
    PathBuf::from("MateInfinity.exe")
}

/// GPUI 设置进程客户端。
pub struct SettingsClient;

impl SettingsClient {
    pub fn new() -> Arc<Self> {
        Arc::new(Self)
    }

    fn call(&self, req: &IpcRequest) -> Result<IpcResponse, String> {
        let pipe_h = HSTRING::from(CONTROL_PIPE_NAME);
        let payload = serde_json::to_vec(req).map_err(|e| e.to_string())?;
        let mut last_err = String::new();
        for attempt in 0..3 {
            let pipe = match open_client_pipe(&pipe_h) {
                Ok(h) => h,
                Err(e) => {
                    last_err = e;
                    continue;
                }
            };
            let res = (|| -> Result<IpcResponse, String> {
                write_frame(pipe, &payload)?;
                let resp_bytes =
                    read_frame(pipe).ok_or_else(|| "IPC response truncated".to_string())?;
                serde_json::from_slice::<IpcResponse>(&resp_bytes).map_err(|e| e.to_string())
            })();
            unsafe {
                let _ = CloseHandle(pipe);
            }
            match res {
                Ok(resp) => return Ok(resp),
                Err(e) => {
                    last_err = e;
                    if attempt < 2 {
                        std::thread::sleep(std::time::Duration::from_millis(15));
                    }
                }
            }
        }
        Err(last_err)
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
            Ok(_) => Vec::new(),
            Err(e) => {
                eprintln!("[ipc-client] GetPluginsLocalized failed: {e}");
                Vec::new()
            }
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

    pub fn get_admin_launch_status(&self) -> AdminLaunchStatus {
        match self.call(&IpcRequest::GetAdminLaunchStatus) {
            Ok(IpcResponse::AdminStatus(s)) => s,
            _ => AdminLaunchStatus {
                task_installed: crate::admin_launch::is_admin_task_installed(),
                monitor_elevated: crate::admin_launch::is_current_process_elevated(),
            },
        }
    }

    pub fn restart_monitor(&self, elevated: bool) {
        let _ = self.call(&IpcRequest::RestartMonitor { elevated });
    }

    pub fn open_config_dir(&self) -> Result<(), AppError> {
        let dir = app_config_dir()?;
        crate::dialogs::open_in_explorer(&dir)
    }
}

fn open_client_pipe(pipe_h: &HSTRING) -> Result<HANDLE, String> {
    let mut last_err = 0u32;
    for attempt in 0..25 {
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
                last_err = err.0;
                if err == ERROR_PIPE_BUSY {
                    unsafe {
                        let _ = WaitNamedPipeW(pipe_h, 500);
                    }
                } else if err == ERROR_FILE_NOT_FOUND {
                    // 宿主重启/初始化瞬间或极端调度间隙短暂退避重试，避免设置页空列表
                    let backoff_ms = if attempt < 5 { 10 } else { 25 };
                    std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
                } else {
                    return Err(format!("Cannot connect to monitor service (err={})", err.0));
                }
            }
        }
    }
    Err(format!("Monitor IPC pipe unavailable (last_err={last_err})"))
}
