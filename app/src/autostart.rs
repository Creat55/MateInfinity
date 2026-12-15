// =====================================================================
//  app/src/autostart.rs
//  ---------------------------------------------------------------------
//  Windows 原生开机自启管理（注册表 HKCU\Software\Microsoft\Windows\CurrentVersion\Run）。
// =====================================================================

use windows::core::w;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE,
};

use crate::error::AppError;

const RUN_SUBKEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE_NAME: windows::core::PCWSTR = w!("MateInfinity");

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

/// 开启或关闭开机自启（写入或删除 Run 注册表项）。
pub fn set_enabled(enabled: bool) -> Result<(), AppError> {
    unsafe {
        let mut hkey = HKEY::default();
        let status = RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_SET_VALUE, &mut hkey);
        if status != ERROR_SUCCESS {
            return Err(AppError::WinApi(windows::core::Error::from(status)));
        }

        let result = if enabled {
            let exe = std::env::current_exe()?;
            let quoted = format!("\"{}\"", exe.display());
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
