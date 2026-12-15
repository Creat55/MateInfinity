// =====================================================================
//  Win11 任务栏策略
//  ---------------------------------------------------------------------
//  Win11 任务栏窗口层次（底部为例）：
//    Shell_TrayWnd
//      ├─ Windows.UI.Composition.DesktopWindowContentBridge  ← 背景层（≈屏宽）
//      ├─ TrayNotifyWnd                                      ← 系统托盘
//      └─ ...
//
//  ★ 探测策略（按可靠性排序，HWND 优先，UIA 备选）：
//
//  1) HWND 路径（主路径，微秒级，修改前已验证可用）：
//       Shell_TrayWnd → ReBarWindow32 → MSTaskSwWClass
//     适用：Win10、旧版 Win11、装了 StartAllBack 等第三方工具的 Win11。
//     MSTaskSwWClass 的 rect 就是"应用图标区"的精确边界（不含 Start 按钮）。
//
//  2) UIA 路径（备选，仅在 HWND 路径失败时使用）：
//     Win11 22H2+ 原生任务栏没有 ReBarWindow32/MSTaskSwWClass HWND，
//     图标由 Windows.UI.Composition 现代图层渲染。此时用 UIA：
//       ElementFromHandle(Shell_TrayWnd)
//         → FindFirst(AutomationId="TaskbarFrame")        ← 整个图标条（含 Start）
//         → FindFirst(子元素 AutomationId="StartButton")  ← Start 按钮
//       图标区左边界 = StartButton.right（Start 按钮右边 = 图标区起点）
//     ★ 不能直接用 TaskbarFrame.rect：它包含 Start 按钮，left≈屏幕左边，
//       会导致 x = left - window_width - gap - start_reserved < 0，误回退到托盘区。
//
//  ★★ 居中判断 —— 优先读注册表 TaskbarAl（最快最稳，不依赖 UIA）：
//       HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\TaskbarAl
//         0 = 左对齐
//         1 = 居中
//
//  关于 Start 按钮：
//  可用区由 positioning::available_zone 用实际控件 rect 推导（Start/Search 右沿 +
//  图标区边界），不再使用固定宽度预留。
//  =====================================================================

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::parts;

// =====================================================================
//  居中判断：注册表优先，后台 UIA 快照回退
// =====================================================================

/// 判断 Win11 任务栏图标是否居中。
///
/// 判定优先级：
///   1) 注册表 TaskbarAl（最快最稳，RDP / 多语言 / 多显示器均可靠）
///   2) 后台 UIA 快照几何计算：图标区中心 vs 任务栏中心，距离 < 宽度 1/16 → 居中
///   3) 都失败 → 默认 false
pub fn is_centered(taskbar_hwnd: HWND, taskbar_rect: &RECT) -> bool {
    // 1) 注册表优先
    if let Some(al) = parts::read_taskbar_al_registry() {
        return al != 0;
    }

    // 2) 回退到后台 UIA 快照几何计算
    let taskbar_total_width = taskbar_rect.right - taskbar_rect.left;
    if taskbar_total_width <= 0 {
        return false;
    }

    let icons_rect = match find_icons_area(taskbar_hwnd) {
        Some(r) => r,
        None => return false,
    };

    let icons_center = (icons_rect.left + icons_rect.right) / 2;
    let taskbar_center = (taskbar_rect.left + taskbar_rect.right) / 2;

    let threshold = taskbar_total_width / 16;
    (icons_center - taskbar_center).abs() < threshold
}

// =====================================================================
//  图标区定位（非阻塞：HWND 优先，后台 UIA 快照备选）
// =====================================================================

/// 清空后台 UIA 图标区快照（Explorer 重启 / 显示器变更时调用）。
pub fn invalidate_uia_cache() {
    parts::clear_latest_parts();
}

/// 找到"应用图标区"的屏幕坐标（纯非阻塞，绝不在 UI 线程调 UIA）。
pub fn find_icons_area(taskbar_hwnd: HWND) -> Option<RECT> {
    find_icons_area_with_source(taskbar_hwnd).map(|(rect, _)| rect)
}

/// 与 `find_icons_area` 相同，同时返回探测来源（供 [anchor] 调试日志使用）。
pub fn find_icons_area_with_source(taskbar_hwnd: HWND) -> Option<(RECT, &'static str)> {
    // 1. HWND 路径（Win10 / StartAllBack，微秒级）
    if let Some(rect) = find_icons_area_hwnd(taskbar_hwnd) {
        return Some((rect, "HWND:MSTaskSwWClass"));
    }

    // 2. Win11 后台 UIA 快照（O(1) 读缓存，绝不阻塞 UI 线程）
    if let Some(p) = parts::latest_parts(taskbar_hwnd) {
        if let Some(rect) = p.icons_rect() {
            return Some((rect, "UIA:parts-worker"));
        }
    }

    None
}

/// HWND 路径：Shell_TrayWnd → ReBarWindow32 → MSTaskSwWClass
///
/// 适用：Win10、旧版 Win11、装了 StartAllBack 等第三方工具的 Win11。
/// MSTaskSwWClass 的 rect 是"应用图标区"的精确边界（不含 Start 按钮）。
fn find_icons_area_hwnd(taskbar_hwnd: HWND) -> Option<RECT> {
    unsafe {
        let rebar = FindWindowExW(taskbar_hwnd, None, w!("ReBarWindow32"), None);
        if rebar.0 == 0 {
            return None;
        }
        let task_sw = FindWindowExW(rebar, None, w!("MSTaskSwWClass"), None);
        if task_sw.0 == 0 {
            return None;
        }
        let mut rect = RECT::default();
        let _ = GetWindowRect(task_sw, &mut rect);
        Some(rect)
    }
}
