// =====================================================================
//  app/src/dialogs.rs
//  ---------------------------------------------------------------------
//  Windows 原生系统弹窗、目录选择器（IFileOpenDialog）与资源管理器打开工具。
// =====================================================================

use std::path::Path;

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, FOS_FORCEFILESYSTEM,
    FOS_NOCHANGEDIR, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND,
};

use crate::error::AppError;

/// 弹出 Windows 原生错误提示框（用于启动失败 / 监控服务崩溃等严重错误）。
pub fn show_error_box(title: &str, message: &str) {
    unsafe {
        let title_w = HSTRING::from(title);
        let msg_w = HSTRING::from(message);
        MessageBoxW(None, &msg_w, &title_w, MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
    }
}

/// 同步弹出 Windows 原生目录选择对话框（应在后台线程调用，避免阻塞 UI 渲染线程）。
///
/// 在独立 STA 线程/套间中运行 `IFileOpenDialog`，避免与主线程/工作线程 COM 模式冲突。
pub fn pick_directory(title: &str, initial_dir: Option<&str>) -> Option<String> {
    let title = title.to_string();
    let initial_dir = initial_dir.map(|s| s.to_string());

    std::thread::spawn(move || unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let should_uninit = hr.is_ok();

        let selected = (|| -> Option<String> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let mut opts = dialog.GetOptions().ok()?;
            opts |= FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR;
            dialog.SetOptions(opts).ok()?;

            if !title.is_empty() {
                let title_w = HSTRING::from(title.as_str());
                let _ = dialog.SetTitle(&title_w);
            }

            if let Some(dir) = initial_dir.as_deref().filter(|d| !d.is_empty() && Path::new(d).is_dir()) {
                let dir_w = HSTRING::from(dir);
                if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&dir_w, None) {
                    let _ = dialog.SetFolder(&item);
                }
            }

            dialog.Show(None).ok()?;
            let result = dialog.GetResult().ok()?;
            let pwstr = result.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0 as *const std::ffi::c_void));
            path
        })();

        if should_uninit {
            CoUninitialize();
        }
        selected
    })
    .join()
    .ok()
    .flatten()
}

/// 用 Windows 资源管理器打开指定目录。
pub fn open_in_explorer(dir: &Path) -> Result<(), AppError> {
    std::process::Command::new("explorer.exe")
        .arg(dir)
        .spawn()
        .map_err(|e| AppError::BusinessLogic(crate::t!("error.open_dir_failed", e)))?;
    Ok(())
}

/// 从 `PCWSTR` 读取 UTF-8 字符串的辅助（占位导出避免未使用警告）。
#[allow(dead_code)]
pub(crate) unsafe fn pcwstr_to_string(ptr: PCWSTR) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        ptr.to_string().unwrap_or_default()
    }
}
