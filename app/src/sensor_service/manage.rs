// =====================================================================
//  app/src/sensor_service/manage.rs
//  ---------------------------------------------------------------------
//  PawnIO 传感器服务的状态探测、一次性 UAC 授权安装与卸载管理。
//
//  安全设计：
//    - 服务副本与官方签名 PawnIO 模块（.bin）复制到管理员独占可写目录
//      `%ProgramFiles%\MateInfinity Sensor\`，防止普通用户进程篡改服务程序；
//    - 仅在用户于设置页显式点击「安装/卸载」时通过 ShellExecuteExW("runas")
//      弹出一次 UAC；安装完成后，主程序始终以普通标准用户运行（含开机自启）。
// =====================================================================

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST,
    ERROR_SUCCESS,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
    StartServiceW, SC_MANAGER_ALL_ACCESS, SC_MANAGER_CONNECT, SERVICE_ALL_ACCESS,
    SERVICE_AUTO_START, SERVICE_CONFIG_DESCRIPTION, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW,
    SERVICE_ERROR_NORMAL, SERVICE_NO_CHANGE, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
    SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, SHGetKnownFolderPath, ShellExecuteExW, KF_FLAG_DEFAULT,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::error::AppError;

pub const SERVICE_NAME: &str = "MateInfinitySensor";
const SERVICE_DISPLAY_NAME: &str = "MateInfinity Hardware Sensor Service";
const SERVICE_DESC_TEXT: &str =
    "Read-only PawnIO CPU temperature and power sensor service for MateInfinity.";
const PROTECTED_DIR_NAME: &str = "MateInfinity Sensor";
const SERVICE_EXE_NAME: &str = "mateinfinity-sensor.exe";
const PAWNIO_MODULES: &[&str] = &["IntelMSR.bin", "AMDFamily17.bin", "AMDFamily10.bin"];

/// 传感器服务当前状态（跨进程 IPC 与 UI 共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServiceStatus {
    /// 未安装 PawnIO 驱动（用户需先安装官方 PawnIO 驱动）
    DriverMissing,
    /// PawnIO 驱动已装，传感器服务尚未安装
    NotInstalled,
    /// 服务已安装且正在运行（普通用户零 UAC 可读温度/功耗）
    Running,
    /// 服务已安装但已停止
    Stopped,
}

/// 以只读权限检测 PawnIO 驱动是否已安装（普通用户可调用，零 UAC）。
pub fn detect_pawnio_driver_installed() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let ok = RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Services\PawnIO"),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        ) == ERROR_SUCCESS;
        if ok {
            let _ = RegCloseKey(hkey);
            return true;
        }
        false
    }
}

/// 查询传感器服务运行状态（普通用户只读查询，零 UAC）。
pub fn query_status() -> ServiceStatus {
    if !detect_pawnio_driver_installed() {
        return ServiceStatus::DriverMissing;
    }

    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) else {
            return ServiceStatus::NotInstalled;
        };
        let svc_name = HSTRING::from(SERVICE_NAME);
        let svc = OpenServiceW(scm, &svc_name, SERVICE_QUERY_STATUS);
        let status = match svc {
            Ok(h) => {
                let mut st = SERVICE_STATUS::default();
                let res = if QueryServiceStatus(h, &mut st).is_ok() {
                    if st.dwCurrentState == SERVICE_RUNNING {
                        ServiceStatus::Running
                    } else {
                        ServiceStatus::Stopped
                    }
                } else {
                    ServiceStatus::Stopped
                };
                let _ = CloseServiceHandle(h);
                res
            }
            Err(_) => ServiceStatus::NotInstalled,
        };
        let _ = CloseServiceHandle(scm);
        status
    }
}

/// 从普通用户进程拉起一次性 UAC 助手安装/更新并启动传感器服务。
pub fn trigger_install_uac() -> Result<(), AppError> {
    run_uac_helper("--install-sensor-service")
}

/// 从普通用户进程拉起一次性 UAC 助手停止并卸载传感器服务。
pub fn trigger_uninstall_uac() -> Result<(), AppError> {
    run_uac_helper("--uninstall-sensor-service")
}

fn run_uac_helper(arg: &str) -> Result<(), AppError> {
    let exe = std::env::current_exe()?;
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
                    "Sensor service helper exited with code {code}"
                )));
            }
        }
    }
    Ok(())
}

/// 受保护安装目录：`%ProgramFiles%\MateInfinity Sensor`。
fn protected_service_dir() -> Result<PathBuf, AppError> {
    unsafe {
        let pwstr = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None)?;
        let base = pwstr.to_string().unwrap_or_default();
        CoTaskMemFree(Some(pwstr.0 as *const std::ffi::c_void));
        if base.is_empty() {
            return Err(AppError::BusinessLogic(
                "Cannot resolve Program Files directory".to_string(),
            ));
        }
        Ok(PathBuf::from(base).join(PROTECTED_DIR_NAME))
    }
}

/// 查找源码/发布包内的 `pawnio/` 目录（供安装助手复制受保护副本）。
fn find_source_pawnio_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe_dir = exe.parent()?;
    let mut candidates = vec![
        exe_dir.join("resources").join("pawnio"),
        exe_dir.join("pawnio"),
    ];
    for ancestor in exe_dir.ancestors().skip(1).take(4) {
        candidates.push(ancestor.join("app").join("resources").join("pawnio"));
        candidates.push(ancestor.join("resources").join("pawnio"));
    }
    candidates.into_iter().find(|d| d.is_dir())
}

/// 提权助手入口（`--install-sensor-service`）：复制副本到 Program Files 并注册/启动服务。
pub fn run_elevated_install_helper() -> Result<(), AppError> {
    let target_dir = protected_service_dir()?;
    fs::create_dir_all(&target_dir)?;

    let target_exe = target_dir.join(SERVICE_EXE_NAME);
    let target_pawnio_dir = target_dir.join("pawnio");
    fs::create_dir_all(&target_pawnio_dir)?;

    // 若服务已在运行，先停止以释放正在映射的 exe
    stop_service_if_running();

    let current_exe = std::env::current_exe()?;
    copy_with_retry(&current_exe, &target_exe)?;

    if let Some(src_pawnio) = find_source_pawnio_dir() {
        for name in PAWNIO_MODULES {
            let src = src_pawnio.join(name);
            if src.is_file() {
                let _ = fs::copy(&src, target_pawnio_dir.join(name));
            }
        }
    }

    let bin_path = format!("\"{}\" --sensor-service", target_exe.display());
    register_and_start_service(&bin_path)?;
    Ok(())
}

/// 提权助手入口（`--uninstall-sensor-service`）：停止并删除服务，清理受保护目录。
pub fn run_elevated_uninstall_helper() -> Result<(), AppError> {
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS)?;
        let svc_name = HSTRING::from(SERVICE_NAME);
        match OpenServiceW(scm, &svc_name, SERVICE_ALL_ACCESS) {
            Ok(svc) => {
                stop_service_handle(svc);
                let _ = DeleteService(svc);
                let _ = CloseServiceHandle(svc);
            }
            Err(_) => {
                if GetLastError() != ERROR_SERVICE_DOES_NOT_EXIST {
                    let _ = CloseServiceHandle(scm);
                    return Err(AppError::BusinessLogic("OpenServiceW failed".to_string()));
                }
            }
        }
        let _ = CloseServiceHandle(scm);
    }

    if let Ok(dir) = protected_service_dir() {
        if dir.is_dir() {
            let _ = fs::remove_dir_all(&dir);
        }
    }
    Ok(())
}

fn copy_with_retry(src: &Path, dst: &Path) -> Result<(), AppError> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match fs::copy(src, dst) {
            Ok(_) => return Ok(()),
            Err(e) if Instant::now() < deadline => {
                let _ = e;
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => return Err(AppError::Io(e)),
        }
    }
}

fn stop_service_if_running() {
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) else {
            return;
        };
        let svc_name = HSTRING::from(SERVICE_NAME);
        if let Ok(svc) = OpenServiceW(scm, &svc_name, SERVICE_ALL_ACCESS) {
            stop_service_handle(svc);
            let _ = CloseServiceHandle(svc);
        }
        let _ = CloseServiceHandle(scm);
    }
}

unsafe fn stop_service_handle(svc: windows::Win32::Security::SC_HANDLE) {
    let mut status = SERVICE_STATUS::default();
    let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut status);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if QueryServiceStatus(svc, &mut status).is_ok() && status.dwCurrentState == SERVICE_STOPPED
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

fn register_and_start_service(bin_path: &str) -> Result<(), AppError> {
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS)?;
        let svc_name = HSTRING::from(SERVICE_NAME);
        let display_name = HSTRING::from(SERVICE_DISPLAY_NAME);
        let bin_h = HSTRING::from(bin_path);

        let svc = match OpenServiceW(scm, &svc_name, SERVICE_ALL_ACCESS) {
            Ok(existing) => {
                let _ = ChangeServiceConfigW(
                    existing,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    &bin_h,
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    &display_name,
                );
                existing
            }
            Err(_) => CreateServiceW(
                scm,
                &svc_name,
                &display_name,
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                &bin_h,
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
            )?,
        };

        // 写入服务描述
        let mut desc_wide: Vec<u16> = SERVICE_DESC_TEXT
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let desc = SERVICE_DESCRIPTIONW {
            lpDescription: windows::core::PWSTR(desc_wide.as_mut_ptr()),
        };
        let _ = ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_DESCRIPTION,
            Some(&desc as *const _ as *const std::ffi::c_void),
        );

        let _ = SERVICE_NO_CHANGE;
        if let Err(e) = StartServiceW(svc, None) {
            if GetLastError() != ERROR_SERVICE_ALREADY_RUNNING {
                let _ = CloseServiceHandle(svc);
                let _ = CloseServiceHandle(scm);
                return Err(AppError::WinApi(e));
            }
        }

        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
        Ok(())
    }
}
