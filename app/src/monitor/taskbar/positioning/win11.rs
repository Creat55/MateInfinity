// =====================================================================
//  Win11 任务栏策略
//  ---------------------------------------------------------------------
//  Win11 任务栏窗口层次（底部为例）：
//    Shell_TrayWnd / Shell_SecondaryTrayWnd
//      ├─ Windows.UI.Composition.DesktopWindowContentBridge  ← XAML 现代内容层
//      ├─ Start                                              ← 隐藏但保持真实开始按钮坐标的兼容子窗
//      ├─ TrayNotifyWnd                                      ← 系统托盘（仅主屏）
//      └─ ReBarWindow32 → MSTaskSwWClass                     ← 遗留兼容子窗（宽度不准确！）
//
//  ★ 关键分水岭（必须先判 DesktopWindowContentBridge）：
//    - 存在 DesktopWindowContentBridge → 原生 Win11 任务栏：
//      1) 优先使用后台 PartsWatcher 的 RawView UIA 精确边界（已剔除 WidgetsButton）；
//      2) 首帧 UIA 尚未返回或系统禁用 UIA 时，使用隐藏的 Start 子窗 + 居中对称镜像
//         （after.start = bar_left + bar_right - start.left）零延迟兜底，绝不退回遗留 MSTaskSwWClass！
//    - 不存在 DesktopWindowContentBridge → 经典任务栏（Win10 / StartAllBack）：
//      交给 win10 路径与 ClassicSpace 处理。
// =====================================================================

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::{parts, win10};

/// 判断给定任务栏窗口是否为原生 Win11 现代任务栏（存在 DesktopWindowContentBridge）。
pub fn has_content_bridge(taskbar_hwnd: HWND) -> bool {
    parts::find_content_bridge(taskbar_hwnd).0 != 0
}

/// 读取任务栏直接子窗口 `Start` 的屏幕坐标（原生 Win11 下即便不可见也保持真实开始按钮位置）。
pub fn find_start_button_rect(taskbar_hwnd: HWND, taskbar_rect: &RECT) -> Option<RECT> {
    unsafe {
        let start = FindWindowExW(taskbar_hwnd, None, w!("Start"), None);
        if start.0 == 0 {
            return None;
        }
        let mut rc = RECT::default();
        if GetWindowRect(start, &mut rc).is_err() {
            return None;
        }
        if rc.right > rc.left && rc.left >= taskbar_rect.left && rc.left < taskbar_rect.right {
            Some(rc)
        } else {
            None
        }
    }
}

/// 判断原生 Win11 任务栏图标是否居中。
///
/// 判定优先级：
///   1) 后台快照 / 注册表 TaskbarAl（最快最稳，未设置时 Win11 默认居中）
///   2) 图标区中心 vs 任务栏中心几何回退
pub fn is_centered(taskbar_hwnd: HWND, taskbar_rect: &RECT) -> bool {
    if let Some(p) = parts::latest_parts(taskbar_hwnd) {
        if let Some(c) = p.centered {
            return c;
        }
    }
    if let Some(al) = parts::read_taskbar_al_registry() {
        return al != 0;
    }

    let taskbar_total_width = taskbar_rect.right - taskbar_rect.left;
    if taskbar_total_width <= 0 {
        return has_content_bridge(taskbar_hwnd);
    }

    if let Some((icons_rect, _)) = find_icons_area_with_source(taskbar_hwnd, taskbar_rect) {
        let icons_center = (icons_rect.left + icons_rect.right) / 2;
        let taskbar_center = (taskbar_rect.left + taskbar_rect.right) / 2;
        let threshold = taskbar_total_width / 16;
        return (icons_center - taskbar_center).abs() < threshold;
    }

    has_content_bridge(taskbar_hwnd)
}

/// 清空后台 UIA 图标区快照（Explorer 重启 / 显示器变更时调用）。
pub fn invalidate_uia_cache() {
    parts::clear_latest_parts();
}

/// 找到应用图标区的屏幕坐标及其探测来源（纯非阻塞，绝不在 UI 线程调 UIA）。
pub fn find_icons_area_with_source(taskbar_hwnd: HWND, taskbar_rect: &RECT) -> Option<(RECT, &'static str)> {
    // 1. 原生 Win11 路径（存在 DesktopWindowContentBridge）：绝不被遗留 MSTaskSwWClass 截胡
    if has_content_bridge(taskbar_hwnd) {
        let start_rect = find_start_button_rect(taskbar_hwnd, taskbar_rect);
        let centered = parts::latest_parts(taskbar_hwnd)
            .and_then(|p| p.centered)
            .or_else(|| parts::read_taskbar_al_registry().map(|v| v != 0))
            .unwrap_or(true);

        // 1a. 首选后台 RawView UIA 精确边界
        if let Some(p) = parts::latest_parts(taskbar_hwnd) {
            if let Some(mut rect) = p.icons_rect() {
                // 若隐藏 Start 子窗左沿更靠左，收窄左界避免贴边误差
                if let Some(st) = start_rect {
                    rect.left = rect.left.min(st.left);
                }
                return Some((rect, "UIA:parts-worker"));
            }
        }

        // 1b. 首帧 UIA 尚未返回 / UIA 不可用时的零延迟几何兜底：
        //     居中任务栏利用隐藏 Start 子窗做左右对称镜像，左对齐则以 Start 右沿为起点。
        if let Some(st) = start_rect {
            if centered {
                let mirrored_right = (taskbar_rect.left + taskbar_rect.right - st.left)
                    .clamp(st.right, taskbar_rect.right);
                return Some((
                    RECT {
                        left: st.left,
                        top: taskbar_rect.top,
                        right: mirrored_right,
                        bottom: taskbar_rect.bottom,
                    },
                    "WIN11:start-mirror",
                ));
            }
            return Some((st, "WIN11:start-hwnd"));
        }

        return None;
    }

    // 2. 经典任务栏路径（无 DesktopWindowContentBridge，如 Win10 / StartAllBack）
    win10::find_icons_area(taskbar_hwnd).map(|r| (r, "HWND:classic"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn centered_mirror_matches_symmetric_span() {
        let bar_left = 0;
        let bar_right = 3840;
        let start_left = 1490;
        let start_right = 1557;
        let mirrored_right = (bar_left + bar_right - start_left).clamp(start_right, bar_right);
        assert_eq!(mirrored_right, 2350);
    }
}
