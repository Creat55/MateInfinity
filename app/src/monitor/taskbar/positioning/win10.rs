// =====================================================================
//  Win10 / 经典任务栏策略
//  ---------------------------------------------------------------------
//  经典任务栏窗口层次（主屏 / 副屏）：
//    Shell_TrayWnd（主屏）
//      ├─ ReBarWindow32          ← 工具条容器
//      │    └─ MSTaskSwWClass    ← 运行中的程序图标区
//      ├─ TrayNotifyWnd          ← 系统托盘（时钟、网络、音量）
//      ├─ DynamicContent2        ← Win10 资讯和兴趣按钮（可选）
//      └─ Start / Search 等
//    Shell_SecondaryTrayWnd（副屏）
//      └─ WorkerW
//           └─ MSTaskListWClass  ← 副屏程序图标区
// =====================================================================

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// 查找经典任务栏的 `(strip_hwnd, tasks_hwnd)` 容器对（供 ClassicSpace 借空间使用）。
/// 主屏查找 `ReBarWindow32 -> MSTaskSwWClass`，副屏查找 `WorkerW -> MSTaskListWClass`。
pub fn find_classic_task_buttons(taskbar_hwnd: HWND, is_primary: bool) -> Option<(HWND, HWND)> {
    unsafe {
        let (strip_cls, tasks_cls) = if is_primary {
            (w!("ReBarWindow32"), w!("MSTaskSwWClass"))
        } else {
            (w!("WorkerW"), w!("MSTaskListWClass"))
        };
        let strip = FindWindowExW(taskbar_hwnd, None, strip_cls, None);
        if strip.0 == 0 {
            return None;
        }
        let tasks = FindWindowExW(strip, None, tasks_cls, None);
        if tasks.0 == 0 {
            return None;
        }
        Some((strip, tasks))
    }
}

/// 判断经典任务栏图标是否居中（兼容 StartAllBack 等第三方居中工具）。
pub fn is_centered(taskbar_hwnd: HWND, taskbar_rect: &RECT) -> bool {
    let Some(icons_rect) = find_icons_area(taskbar_hwnd) else {
        return false;
    };

    let taskbar_width = taskbar_rect.right - taskbar_rect.left;
    if taskbar_width <= 0 {
        return false;
    }

    // 经典左对齐时任务栏按钮区紧贴左端（在开始按钮之后）
    if icons_rect.left < taskbar_rect.left + taskbar_width / 8 {
        return false;
    }

    let taskbar_center = taskbar_rect.left + taskbar_width / 2;
    let icons_center = icons_rect.left + (icons_rect.right - icons_rect.left) / 2;
    (icons_center - taskbar_center).abs() < taskbar_width / 5
}

/// 找到经典任务栏应用图标区的屏幕坐标（同时兼容主屏与副屏经典结构）。
pub fn find_icons_area(taskbar_hwnd: HWND) -> Option<RECT> {
    let (_, tasks) = find_classic_task_buttons(taskbar_hwnd, true)
        .or_else(|| find_classic_task_buttons(taskbar_hwnd, false))?;
    unsafe {
        let mut rect = RECT::default();
        if GetWindowRect(tasks, &mut rect).is_ok() && rect.right > rect.left {
            Some(rect)
        } else {
            None
        }
    }
}
