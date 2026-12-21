// =====================================================================
//  core/src/autostart.rs
//  ---------------------------------------------------------------------
//  Windows 原生开机自启管理（HKCU\Software\Microsoft\Windows\CurrentVersion\Run）。
//  指向常驻主程序 MateInfinity.exe；若已启用免 UAC 管理员计划任务，登录后
//  MateInfinity.exe 会自动免弹窗拉起高权限实例并退出，零多余进程。
// =====================================================================

use std::path::Path;

use windows::core::w;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE,
};

use crate::error::AppError;

const RUN_SUBKEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE_NAME: windows::core::PCWSTR = w!("MateInfinity");
/// 旧版 Tauri 的自动启动插件按产品名写入的遗留值名。
const LEGACY_VALUE_NAME: windows::core::PCWSTR = w!("Mate∞");
const STARTUP_APPROVED_RUN_SUBKEY: windows::core::PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");

/// 清理旧版 Tauri 安装遗留的 `Mate∞` 开机自启项。
///
/// 旧值与新值 `MateInfinity` 同时存在时，登录会先后启动两个 MateInfinity.exe：
/// 后一个进程走单实例逻辑并发出“打开设置”信号，于是每次开机都弹出设置窗口。
/// 新版本的运行路径只保留 `MateInfinity` 一项，返回是否删除了遗留值。
pub fn cleanup_legacy_autostart() -> bool {
    let mut removed = false;
    unsafe {
        for subkey in [RUN_SUBKEY, STARTUP_APPROVED_RUN_SUBKEY] {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, 0, KEY_SET_VALUE, &mut hkey) == ERROR_SUCCESS
            {
                if RegDeleteValueW(hkey, LEGACY_VALUE_NAME) == ERROR_SUCCESS {
                    removed = true;
                }
                let _ = RegCloseKey(hkey);
            }
        }
    }
    removed
}

/// 查询当前用户是否已配置开机自启。
pub fn is_enabled() -> Result<bool, AppError> {
    unsafe {
        let mut hkey = HKEY::default();
        let status = RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_QUERY_VALUE, &mut hkey);
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if status != ERROR_SUCCESS {
            return Err(AppError::WinApi(windows::core::Error::from(status)));
        }

        let mut val_type = REG_VALUE_TYPE::default();
        let mut data_len: u32 = 0;
        let query_status = RegQueryValueExW(
            hkey,
            VALUE_NAME,
            None,
            Some(&mut val_type),
            None,
            Some(&mut data_len),
        );
        let _ = RegCloseKey(hkey);

        match query_status {
            ERROR_SUCCESS => Ok(data_len > 2),
            ERROR_FILE_NOT_FOUND => Ok(false),
            other => Err(AppError::WinApi(windows::core::Error::from(other))),
        }
    }
}

/// 开启或关闭开机自启（传入常驻主程序 `MateInfinity.exe` 路径）。
pub fn set_enabled_for_exe(enabled: bool, monitor_exe: &Path) -> Result<(), AppError> {
    // 顺带清除旧版遗留的 `Mate∞` 重复自启项，避免它与新值并存导致登录时弹设置窗口。
    cleanup_legacy_autostart();
    unsafe {
        let mut hkey = HKEY::default();
        let status = RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_SET_VALUE, &mut hkey);
        if status != ERROR_SUCCESS {
            return Err(AppError::WinApi(windows::core::Error::from(status)));
        }

        let result = if enabled {
            let quoted = format!("\"{}\"", monitor_exe.display());
            let wide: Vec<u16> = quoted.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            let set_status = RegSetValueExW(hkey, VALUE_NAME, 0, REG_SZ, Some(bytes));
            if set_status == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(AppError::WinApi(windows::core::Error::from(set_status)))
            }
        } else {
            let del_status = RegDeleteValueW(hkey, VALUE_NAME);
            if del_status == ERROR_SUCCESS || del_status == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(AppError::WinApi(windows::core::Error::from(del_status)))
            }
        };

        let _ = RegCloseKey(hkey);
        result
    }
}
