// =====================================================================
//  app/src/tray.rs
//  ---------------------------------------------------------------------
//  Windows 原生系统托盘（Shell_NotifyIconW），挂载在任务栏 ControlWindow 上。
//  优势：
//    - 复用 ControlWindow 消息循环，零额外线程；
//    - 收到 Explorer 重启广播（TaskbarCreated）自动重建托盘图标；
//    - 右键菜单每次弹出动态读取统一 Rust I18nManager（t!()），切换语言零延迟；
//    - 图标直接复用嵌入在 exe 资源 ID=1 的 icons/icon.ico。
// =====================================================================

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, PostMessageW,
    SetForegroundWindow, TrackPopupMenuEx, HICON, IDI_APPLICATION, MF_SEPARATOR, MF_STRING,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP,
};

use crate::monitor::wm::WM_TRAY_ICON;
use crate::state::AppContext;

const TRAY_UID: u32 = 1;
const TRAY_CMD_OPEN_SETTINGS: usize = 1001;
const TRAY_CMD_SHOW_MONITOR: usize = 1002;
const TRAY_CMD_QUIT: usize = 1003;

fn write_tip(buf: &mut [u16; 128], text: &str) {
    buf.fill(0);
    for (dst, src) in buf.iter_mut().zip(text.encode_utf16().take(127)) {
        *dst = src;
    }
}

unsafe fn load_app_icon(hinstance: HINSTANCE) -> HICON {
    // app/build.rs 将 icons/icon.ico 嵌入为资源 ID = 1
    LoadIconW(hinstance, PCWSTR(1 as *const u16))
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or_default()
}

/// 向系统托盘注册 Mate∞ 图标（Explorer 重启后可重复调用以重建）。
pub unsafe fn add_tray_icon(control_hwnd: HWND, hinstance: HINSTANCE) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: control_hwnd,
        uID: TRAY_UID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: load_app_icon(hinstance),
        ..Default::default()
    };
    write_tip(&mut nid.szTip, &crate::t!("tray.tooltip"));

    // 若已存在（如重入）则改为更新
    if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// 更新系统托盘悬停提示（语言切换时调用）。
pub unsafe fn update_tray_tooltip(control_hwnd: HWND) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: control_hwnd,
        uID: TRAY_UID,
        uFlags: NIF_TIP,
        ..Default::default()
    };
    write_tip(&mut nid.szTip, &crate::t!("tray.tooltip"));
    let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
}

/// 退出前从系统托盘移除图标。
pub unsafe fn remove_tray_icon(control_hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: control_hwnd,
        uID: TRAY_UID,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

/// 处理 `WM_TRAY_ICON` 回调消息。
pub unsafe fn handle_tray_message(
    control_hwnd: HWND,
    lparam: LPARAM,
    ctx: &AppContext,
    on_show_monitor: impl FnOnce(),
) {
    let event = (lparam.0 as u32) & 0xFFFF;
    match event {
        WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
            ctx.request_show_settings();
        }
        WM_RBUTTONUP => {
            show_tray_menu(control_hwnd, ctx, on_show_monitor);
        }
        _ => {}
    }
}

unsafe fn show_tray_menu(
    control_hwnd: HWND,
    ctx: &AppContext,
    on_show_monitor: impl FnOnce(),
) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };

    let open_label = HSTRING::from(crate::t!("tray.open_settings"));
    let show_label = HSTRING::from(crate::t!("tray.show_monitor"));
    let quit_label = HSTRING::from(crate::t!("tray.quit"));

    let _ = AppendMenuW(menu, MF_STRING, TRAY_CMD_OPEN_SETTINGS, &open_label);
    let _ = AppendMenuW(menu, MF_STRING, TRAY_CMD_SHOW_MONITOR, &show_label);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, TRAY_CMD_QUIT, &quit_label);

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);

    let _ = SetForegroundWindow(control_hwnd);
    let cmd = TrackPopupMenuEx(
        menu,
        (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_BOTTOMALIGN).0,
        pt.x,
        pt.y,
        control_hwnd,
        None,
    )
    .0 as usize;
    let _ = PostMessageW(control_hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);

    match cmd {
        TRAY_CMD_OPEN_SETTINGS => ctx.request_show_settings(),
        TRAY_CMD_SHOW_MONITOR => on_show_monitor(),
        TRAY_CMD_QUIT => ctx.request_quit(),
        _ => {}
    }
}
