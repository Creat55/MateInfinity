// =====================================================================
//  app/src/ipc.rs
//  ---------------------------------------------------------------------
//  常驻监控进程（MateInfinity.exe）侧的命名管道 IPC 服务端与设置进程拉起控制。
// =====================================================================

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use mateinfinity_core::admin_launch::{is_admin_task_installed, is_current_process_elevated, AdminLaunchStatus};
use mateinfinity_core::ipc_types::{
    pulse_named_event, read_frame, write_frame, IpcRequest, IpcResponse, CLOSE_SETTINGS_EVENT,
    CONTROL_PIPE_NAME, FOCUS_SETTINGS_EVENT, REFRESH_ERRORS_EVENT,
};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_NO_DATA, ERROR_PIPE_CONNECTED, GENERIC_READ,
    GENERIC_WRITE, HLOCAL, INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};

use crate::state::AppContext;

/// 打开或置前独立的 GPUI 设置进程 `MateInfinitySettings.exe`。
pub fn open_or_focus_settings_app() {
    if pulse_named_event(FOCUS_SETTINGS_EVENT) {
        return;
    }
    if let Ok(mut exe) = std::env::current_exe() {
        exe.set_file_name("MateInfinitySettings.exe");
        if exe.is_file() {
            let _ = std::process::Command::new(exe).spawn();
        } else {
            eprintln!("[ipc] 未找到设置程序: {}", exe.display());
        }
    }
}

pub fn notify_settings_errors() {
    let _ = pulse_named_event(REFRESH_ERRORS_EVENT);
}

pub fn close_settings_app() {
    let _ = pulse_named_event(CLOSE_SETTINGS_EVENT);
}

/// 创建命名管道句柄：
///   - 附带 SDDL `D:(A;;GRGW;;;AU)S:(ML;;NW;;;ME)`，允许同机已认证用户的中等完整性进程
///     连接高权限常驻监控进程，同时用 `PIPE_REJECT_REMOTE_CLIENTS` 杜绝网络访问；
///   - 管道句柄在服务端线程整个生命周期内复用（仅 `DisconnectNamedPipe` 重置等待下一连接，
///     绝不每请求 `CloseHandle` + 重建），彻底消除两个连续请求之间的「零实例空窗」竞态。
fn create_control_pipe(pipe_h: &HSTRING) -> windows::Win32::Foundation::HANDLE {
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let has_sd = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:(A;;GRGW;;;AU)S:(ML;;NW;;;ME)"),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .is_ok();

        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let sa_ptr = if has_sd {
            Some(&sa as *const SECURITY_ATTRIBUTES)
        } else {
            None
        };

        let pipe = CreateNamedPipeW(
            pipe_h,
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            4,
            65536,
            65536,
            1000,
            sa_ptr,
        );

        if has_sd && !sd.0.is_null() {
            let _ = LocalFree(HLOCAL(sd.0));
        }
        pipe
    }
}

/// 在常驻监控进程中启动轻量级命名管道 IPC 服务线程。
pub fn spawn_ipc_server(ctx: Arc<AppContext>, stop: Arc<AtomicBool>) {
    std::thread::Builder::new()
        .name("settings-ipc-server".into())
        .spawn(move || {
            let pipe_h = HSTRING::from(CONTROL_PIPE_NAME);
            let mut pipe = INVALID_HANDLE_VALUE;

            while !stop.load(Ordering::SeqCst) {
                if pipe == INVALID_HANDLE_VALUE || pipe.is_invalid() {
                    pipe = create_control_pipe(&pipe_h);
                    if pipe == INVALID_HANDLE_VALUE || pipe.is_invalid() {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        continue;
                    }
                }

                let connected = unsafe {
                    match ConnectNamedPipe(pipe, None) {
                        Ok(()) => true,
                        Err(_) => {
                            let err = GetLastError();
                            if err == ERROR_PIPE_CONNECTED {
                                true
                            } else if err == ERROR_NO_DATA {
                                let _ = DisconnectNamedPipe(pipe);
                                false
                            } else {
                                // 异常句柄状态：重建管道实例
                                let _ = CloseHandle(pipe);
                                pipe = INVALID_HANDLE_VALUE;
                                false
                            }
                        }
                    }
                };

                if connected && !stop.load(Ordering::SeqCst) {
                    // 单次连接可处理一个或多个顺序帧，直到客户端主动关闭连接
                    while let Some(req_bytes) = read_frame(pipe) {
                        let resp = match serde_json::from_slice::<IpcRequest>(&req_bytes) {
                            Ok(req) => dispatch_request(&ctx, req),
                            Err(e) => IpcResponse::Error(format!("IPC decode failed: {e}")),
                        };
                        if let Ok(out_bytes) = serde_json::to_vec(&resp) {
                            if write_frame(pipe, &out_bytes).is_err() {
                                break;
                            }
                        }
                    }
                }

                if pipe != INVALID_HANDLE_VALUE && !pipe.is_invalid() {
                    unsafe {
                        let _ = FlushFileBuffers(pipe);
                        let _ = DisconnectNamedPipe(pipe);
                    }
                }
            }

            if pipe != INVALID_HANDLE_VALUE && !pipe.is_invalid() {
                unsafe {
                    let _ = CloseHandle(pipe);
                }
            }
        })
        .ok();
}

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
        IpcRequest::GetAdminLaunchStatus => IpcResponse::AdminStatus(AdminLaunchStatus {
            task_installed: is_admin_task_installed(),
            monitor_elevated: is_current_process_elevated(),
        }),
        IpcRequest::RestartMonitor { elevated } => {
            ctx.request_restart(elevated);
            IpcResponse::Ok
        }
    }
}
