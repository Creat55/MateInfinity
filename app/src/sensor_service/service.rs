// =====================================================================
//  app/src/sensor_service/service.rs
//  ---------------------------------------------------------------------
//  Windows LocalSystem SCM 服务主体（`MateInfinitySensor`）。
//  对外仅暴露只读命名管道 `\\.\pipe\MateInfinity.PawnIO.v1`：
//    - 启用 `PIPE_REJECT_REMOTE_CLIENTS`（禁止远程网络访问）；
//    - 仅接受固定 8 字节只读采样请求，返回固定 32 字节温/功快照；
//    - 收到 SCM STOP / SHUTDOWN 时通过唤醒本地客户端优雅退出。
// =====================================================================

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;

use windows::core::{w, HSTRING, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL,
    INVALID_HANDLE_VALUE, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
    SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_STOP_PENDING,
    SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};

use super::manage::SERVICE_NAME;
use super::pawnio_reader::PawnIoServiceReader;
use super::protocol::{
    SensorRequest, SensorResponse, REQ_SIZE, SENSOR_PIPE_NAME, STATUS_OK, STATUS_UNAVAILABLE,
};

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static STATUS_HANDLE_RAW: AtomicIsize = AtomicIsize::new(0);

/// 由 `--sensor-service` 启动参数调用，进入 Windows SCM 服务调度循环。
pub fn run_scm_service() {
    let mut name_wide: Vec<u16> = SERVICE_NAME.encode_utf16().chain(std::iter::once(0)).collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name_wide.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR::null(),
            lpServiceProc: None,
        },
    ];
    unsafe {
        let _ = StartServiceCtrlDispatcherW(table.as_ptr());
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let name_h = HSTRING::from(SERVICE_NAME);
    let Ok(status_handle) =
        RegisterServiceCtrlHandlerExW(&name_h, Some(service_ctrl_handler), None)
    else {
        return;
    };
    STATUS_HANDLE_RAW.store(status_handle.0, Ordering::SeqCst);
    STOP_REQUESTED.store(false, Ordering::SeqCst);

    report_status(status_handle, SERVICE_START_PENDING, 0, 3000);
    report_status(status_handle, SERVICE_RUNNING, 0, 0);

    serve_pipe_loop();

    report_status(status_handle, SERVICE_STOPPED, 0, 0);
}

unsafe extern "system" fn service_ctrl_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            STOP_REQUESTED.store(true, Ordering::SeqCst);
            let raw = STATUS_HANDLE_RAW.load(Ordering::SeqCst);
            if raw != 0 {
                report_status(SERVICE_STATUS_HANDLE(raw), SERVICE_STOP_PENDING, 0, 5000);
            }
            // 触发一次空连接以解除 ConnectNamedPipe 阻塞
            wake_pipe_listener();
            0
        }
        SERVICE_CONTROL_INTERROGATE => 0,
        _ => 120, // ERROR_CALL_NOT_IMPLEMENTED
    }
}

unsafe fn report_status(
    handle: SERVICE_STATUS_HANDLE,
    state: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE,
    exit_code: u32,
    wait_hint: u32,
) {
    let controls_accepted = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
    } else {
        0
    };
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: controls_accepted,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: wait_hint,
    };
    let _ = SetServiceStatus(handle, &status);
}

fn wake_pipe_listener() {
    let pipe_h = HSTRING::from(SENSOR_PIPE_NAME);
    unsafe {
        if let Ok(h) = CreateFileW(
            &pipe_h,
            GENERIC_READ.0 | GENERIC_WRITE.0,
            windows::Win32::Storage::FileSystem::FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        ) {
            let _ = CloseHandle(h);
        }
    }
}

fn serve_pipe_loop() {
    let reader = Mutex::new(PawnIoServiceReader::new());
    let pipe_name = HSTRING::from(SENSOR_PIPE_NAME);

    // 仅允许 SYSTEM、Administrators 与已登录本机用户（AU）读写此只读传感器管道；
    // 配合 PIPE_REJECT_REMOTE_CLIENTS 彻底隔绝网络侧访问。
    let sddl = w!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)");
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let has_sd = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl,
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .is_ok()
    };

    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let sa_ptr = if has_sd { Some(&sa as *const _) } else { None };

    while !STOP_REQUESTED.load(Ordering::SeqCst) {
        let pipe = unsafe {
            CreateNamedPipeW(
                &pipe_name,
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                4,
                256,
                256,
                1000,
                sa_ptr,
            )
        };
        if pipe == INVALID_HANDLE_VALUE || pipe.is_invalid() {
            std::thread::sleep(std::time::Duration::from_millis(200));
            continue;
        }

        let connected = unsafe {
            match ConnectNamedPipe(pipe, None) {
                Ok(()) => true,
                Err(_) => GetLastError() == ERROR_PIPE_CONNECTED,
            }
        };

        if connected && !STOP_REQUESTED.load(Ordering::SeqCst) {
            handle_client(pipe, &reader);
        }

        unsafe {
            let _ = FlushFileBuffers(pipe);
            let _ = DisconnectNamedPipe(pipe);
            let _ = CloseHandle(pipe);
        }
    }

    if has_sd && !sd.0.is_null() {
        unsafe {
            let _ = LocalFree(HLOCAL(sd.0));
        }
    }
}

fn handle_client(pipe: HANDLE, reader: &Mutex<PawnIoServiceReader>) {
    let mut req_buf = [0u8; REQ_SIZE];
    let mut bytes_read: u32 = 0;
    let read_ok = unsafe { ReadFile(pipe, Some(&mut req_buf), Some(&mut bytes_read), None).is_ok() };
    if !read_ok || bytes_read as usize != REQ_SIZE {
        return;
    }

    let Some(req) = SensorRequest::decode(&req_buf) else {
        return;
    };

    let resp = match reader
        .lock()
        .ok()
        .and_then(|mut r| r.sample(req.want_temp, req.want_power))
    {
        Some(reading) => SensorResponse {
            status: STATUS_OK,
            temp_c: reading.temp_c,
            power_w: reading.power_w,
        },
        None => SensorResponse {
            status: STATUS_UNAVAILABLE,
            temp_c: None,
            power_w: None,
        },
    };

    let out = resp.encode();
    let mut written: u32 = 0;
    unsafe {
        let _ = WriteFile(pipe, Some(&out), Some(&mut written), None);
    }
}
