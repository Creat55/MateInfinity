// =====================================================================
//  core/src/admin_launch.rs
//  ---------------------------------------------------------------------
//  单进程免 UAC 管理员启动方案（Windows 任务计划程序 HighestAvailable）。
//
//  相比独立 Windows 服务（会多出一个常驻服务进程），本方案：
//    - 仅在用户于「设置 → 关于」开启开关时弹出 **一次** UAC；
//    - 注册属于当前交互用户的计划任务 `\MateInfinity\LaunchElevated`（RUNLEVEL HIGHEST）；
//    - 之后无论是双击启动还是开机自启，普通权限入口调用 `schtasks /Run` 无弹窗拉起
//      高权限 `MateInfinity.exe` 后自身立刻退出，系统中始终只有 **唯一一个** `MateInfinity.exe` 进程；
//    - PawnIO 内核设备可直接打开，AMD/Intel CPU 温度与 RAPL 功耗即刻生效；
//    - 开启或关闭时会自动清理旧版残留的 `MateInfinitySensor` Windows 服务。
// =====================================================================

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use serde::{Deserialize, Serialize};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_SERVICE_DOES_NOT_EXIST, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, DeleteService, OpenSCManagerW, OpenServiceW,
    QueryServiceStatus, SC_MANAGER_ALL_ACCESS, SERVICE_ALL_ACCESS, SERVICE_CONTROL_STOP,
    SERVICE_STATUS, SERVICE_STOPPED,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject, INFINITE,
};
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, SHGetKnownFolderPath, ShellExecuteExW, KF_FLAG_DEFAULT,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::error::AppError;

pub const ELEVATED_TASK_NAME: &str = r"\MateInfinity\LaunchElevated";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 管理员免 UAC 启动状态（供设置界面展示）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminLaunchStatus {
    /// 计划任务是否已注册
    pub task_installed: bool,
    /// 当前常驻监控进程是否已处于管理员权限
    pub monitor_elevated: bool,
}

/// 判断当前进程是否以管理员（提升令牌）运行。
pub fn is_current_process_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut ret_len: u32 = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut std::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// 查询 `\MateInfinity\LaunchElevated` 计划任务是否存在（普通用户只读查询，零 UAC）。
pub fn is_admin_task_installed() -> bool {
    Command::new("schtasks.exe")
        .args(["/Query", "/TN", ELEVATED_TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// 尝试通过已授权的计划任务免 UAC 拉起高权限 `MateInfinity.exe`。
///
/// 返回 `true` 表示任务已成功触发，调用方（普通权限入口）应立即静默退出，
/// 避免与新启动的管理员实例争抢单实例锁。
pub fn try_relaunch_elevated_via_task() -> bool {
    if is_current_process_elevated() || !is_admin_task_installed() {
        return false;
    }
    Command::new("schtasks.exe")
        .args(["/Run", "/TN", ELEVATED_TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// 从普通用户进程弹出一次性 UAC 启用免 UAC 管理员启动（并清理旧版传感器服务）。
pub fn trigger_enable_admin_launch_uac(monitor_exe: &std::path::Path) -> Result<(), AppError> {
    run_uac_helper(monitor_exe, "--enable-admin-launch")
}

/// 从普通用户进程弹出一次性 UAC 关闭免 UAC 管理员启动（并清理旧版传感器服务）。
pub fn trigger_disable_admin_launch_uac(monitor_exe: &std::path::Path) -> Result<(), AppError> {
    run_uac_helper(monitor_exe, "--disable-admin-launch")
}

fn run_uac_helper(exe: &std::path::Path, arg: &str) -> Result<(), AppError> {
    let exe_h = HSTRING::from(exe.as_os_str());
    let arg_h = HSTRING::from(arg);
    let verb = w!("runas");

    unsafe {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: verb,
            lpFile: PCWSTR(exe_h.as_ptr()),
            lpParameters: PCWSTR(arg_h.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };

        ShellExecuteExW(&mut info)?;

        if !info.hProcess.is_invalid() && info.hProcess.0 != 0 {
            let _ = WaitForSingleObject(info.hProcess, INFINITE);
            let mut code: u32 = 1;
            let _ = GetExitCodeProcess(info.hProcess, &mut code);
            let _ = CloseHandle(info.hProcess);
            if code != 0 {
                return Err(AppError::BusinessLogic(format!(
                    "Admin launch helper exited with code {code}"
                )));
            }
        }
    }
    Ok(())
}

/// 提权助手入口（`--enable-admin-launch`）：
/// 1. 清理历史残留的 `MateInfinitySensor` Windows 服务（消除多余进程）；
/// 2. 创建/更新当前交互用户的 `HighestAvailable` 计划任务 `\MateInfinity\LaunchElevated`。
pub fn run_elevated_enable_helper() -> Result<(), AppError> {
    cleanup_legacy_sensor_service();

    let exe = std::env::current_exe()?;
    let exe_escaped = escape_xml(&exe.to_string_lossy());
    let work_dir = exe
        .parent()
        .map(|p| escape_xml(&p.to_string_lossy()))
        .unwrap_or_default();

    // 使用 XML 定义计划任务：
    // - InteractiveToken + HighestAvailable：仅在当前用户交互桌面会话以最高权限启动，不保存密码；
    // - ExecutionTimeLimit = PT0S：常驻监控不设超时；
    // - AllowStartIfOnBatteries / DisallowStartIfOnBatteries=false：笔记本电池模式同样正常启动；
    // - MultipleInstancesPolicy = Parallel：若旧实例尚未退出，由新实例或重启流程接管。
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>MateInfinity</Author>
    <Description>Launch MateInfinity with elevated privileges for direct PawnIO hardware sensor access without UAC prompts.</Description>
  </RegistrationInfo>
  <Triggers />
  <Principals>
    <Principal id="Author">
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>false</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe_escaped}</Command>
      <WorkingDirectory>{work_dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#
    );

    // schtasks /Create /XML 需要 UTF-16LE + BOM 文件
    let tmp_path = std::env::temp_dir().join("mateinfinity_elevated_task.xml");
    let mut utf16_bytes = Vec::with_capacity(2 + xml.len() * 2);
    utf16_bytes.extend_from_slice(&[0xFF, 0xFE]);
    for unit in xml.encode_utf16() {
        utf16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::write(&tmp_path, utf16_bytes)?;

    let out = Command::new("schtasks.exe")
        .args([
            "/Create",
            "/TN",
            ELEVATED_TASK_NAME,
            "/XML",
            &tmp_path.to_string_lossy(),
            "/F",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;

    let _ = std::fs::remove_file(&tmp_path);

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(AppError::BusinessLogic(format!(
            "schtasks /Create failed: {} {}",
            stdout.trim(),
            stderr.trim()
        )));
    }

    Ok(())
}

/// 提权助手入口（`--disable-admin-launch`）：删除计划任务并清理旧版传感器服务。
pub fn run_elevated_disable_helper() -> Result<(), AppError> {
    cleanup_legacy_sensor_service();

    let out = Command::new("schtasks.exe")
        .args(["/Delete", "/TN", ELEVATED_TASK_NAME, "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;

    // 任务本就不存在也视为成功
    if !out.status.success() && is_admin_task_installed() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(AppError::BusinessLogic(format!(
            "schtasks /Delete failed: {}",
            stderr.trim()
        )));
    }
    Ok(())
}

/// 清理历史版本安装过的 `MateInfinitySensor` Windows 服务及 Program Files 副本，
/// 保证系统中彻底不再残留多余的后台服务进程。
pub fn cleanup_legacy_sensor_service() {
    unsafe {
        if let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) {
            let svc_name = HSTRING::from("MateInfinitySensor");
            match OpenServiceW(scm, &svc_name, SERVICE_ALL_ACCESS) {
                Ok(svc) => {
                    let mut st = SERVICE_STATUS::default();
                    let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut st);
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
                    while std::time::Instant::now() < deadline {
                        if QueryServiceStatus(svc, &mut st).is_ok()
                            && st.dwCurrentState == SERVICE_STOPPED
                        {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    let _ = DeleteService(svc);
                    let _ = CloseServiceHandle(svc);
                }
                Err(_) => {
                    let _ = GetLastError() == ERROR_SERVICE_DOES_NOT_EXIST;
                }
            }
            let _ = CloseServiceHandle(scm);
        }

        if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) {
            let base = pwstr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pwstr.0 as *const std::ffi::c_void));
            if !base.is_empty() {
                let dir = PathBuf::from(base).join("MateInfinity Sensor");
                if dir.is_dir() {
                    let _ = std::fs::remove_dir_all(dir);
                }
            }
        }
    }
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
