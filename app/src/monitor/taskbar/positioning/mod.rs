// =====================================================================
//  taskbar/positioning/mod.rs
//  ---------------------------------------------------------------------
//  风格选择与可用区（AvailableZone）推导：决定监控条在任务栏中的水平安全区。
//
//  两种定位模式：
//    Icons → 图标区左侧（推荐 Win11 居中方案，或 StartAllBack 居中）
//    Tray  → 托盘区左侧（推荐 Win10 / 左对齐任务栏）
//
//  严格分流（不再被 Win11 遗留 MSTaskSwWClass 误导）：
//    1. 原生 Win11（存在 DesktopWindowContentBridge）：
//       - 优先用后台 PartsWatcher 的 RawView UIA 精确边界；
//       - UIA 首帧未就绪时用隐藏 Start 子窗 + 对称镜像零延迟兜底；
//       - 双向避让 Widgets（居中时在任务栏最左，左对齐时在托盘左侧）。
//    2. 经典任务栏（无 DesktopWindowContentBridge，如 Win10 / StartAllBack）：
//       - 避让 Win10 DynamicContent2（资讯和兴趣）与 Start 左侧可见控件（leading）；
//       - 当目标侧由 MSTaskSwWClass / MSTaskListWClass 铺满时，标记 narrows_classic=true，
//         交由 ClassicSpace 安全借空间并在隐藏/退出时精准归还。
// =====================================================================

pub mod parts;
pub mod win10;
pub mod win11;

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::monitor::taskbar::geometry::{DpiScale, PositionMode, BAR_CLASS_NAME};
use crate::monitor::trace;

pub use parts::PartsWatcher;
pub use win11::invalidate_uia_cache;

/// 无 UIA 时为 Win11 小组件按钮或副屏时钟预留的逻辑宽度（100% DPI）。
const WIDGETS_FALLBACK_LOGICAL: i32 = 160;
const SECONDARY_CLOCK_FALLBACK_LOGICAL: i32 = 160;

/// 首次启动自动检测定位模式。
pub fn detect_initial_position_mode() -> PositionMode {
    let (taskbar_hwnd, taskbar_rect) = unsafe {
        let taskbar_hwnd = FindWindowW(w!("Shell_TrayWnd"), None);
        if taskbar_hwnd.0 == 0 {
            return PositionMode::Tray;
        }
        let mut taskbar_rect = RECT::default();
        if GetWindowRect(taskbar_hwnd, &mut taskbar_rect).is_err() {
            return PositionMode::Tray;
        }
        (taskbar_hwnd, taskbar_rect)
    };

    if win11::has_content_bridge(taskbar_hwnd) {
        if win11::is_centered(taskbar_hwnd, &taskbar_rect) {
            return PositionMode::Icons;
        }
        return PositionMode::Tray;
    }

    if win10::is_centered(taskbar_hwnd, &taskbar_rect) {
        return PositionMode::Icons;
    }
    PositionMode::Tray
}

// =====================================================================
//  可用区（AvailableZone）
// =====================================================================

/// 窗口允许占据的水平区间（屏幕坐标）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AvailableZone {
    pub left: i32,
    pub right: i32,
    /// true 表示经典任务栏需由 ClassicSpace 缩窄任务按钮条以借出空间。
    pub narrows_classic: bool,
    /// true 表示监控条右沿对齐区间右端（靠托盘/靠图标左沿）；
    /// false 表示左沿对齐区间左端（经典左对齐任务栏 Icons 模式在 Start 右侧借空间）。
    pub align_right: bool,
}

impl AvailableZone {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }
}

/// 按定位模式推导可用区。`gap` 已按 DPI 缩放。
pub fn available_zone(
    mode: PositionMode,
    taskbar_hwnd: HWND,
    taskbar_rect: &RECT,
    gap: i32,
    dpi: DpiScale,
    is_primary: bool,
) -> Option<AvailableZone> {
    let is_win11 = win11::has_content_bridge(taskbar_hwnd);
    if is_win11 {
        match mode {
            PositionMode::Icons => win11_icons_zone(taskbar_hwnd, taskbar_rect, gap, dpi, is_primary),
            PositionMode::Tray => win11_tray_zone(taskbar_hwnd, taskbar_rect, gap, dpi, is_primary),
        }
    } else {
        match mode {
            PositionMode::Icons => classic_icons_zone(taskbar_hwnd, taskbar_rect, gap, dpi, is_primary),
            PositionMode::Tray => classic_tray_zone(taskbar_hwnd, taskbar_rect, gap, dpi, is_primary),
        }
    }
}

/// 原生 Win11 托盘侧可用区：[图标区右沿 + gap, 托盘/小组件左沿 - gap]。
fn win11_tray_zone(
    taskbar_hwnd: HWND,
    taskbar_rect: &RECT,
    gap: i32,
    dpi: DpiScale,
    is_primary: bool,
) -> Option<AvailableZone> {
    let (icons_rect, source) = win11::find_icons_area_with_source(taskbar_hwnd, taskbar_rect)?;
    let parts = parts::latest_parts(taskbar_hwnd);
    let centered = parts
        .and_then(|p| p.centered)
        .or_else(|| parts::read_taskbar_al_registry().map(|v| v != 0))
        .unwrap_or(true);
    let widgets_enabled = is_primary
        && parts
            .map(|p| p.widgets_enabled)
            .unwrap_or_else(parts::widgets_shown);

    let tray_left = resolve_tray_left(taskbar_hwnd, taskbar_rect, Some(&icons_rect), dpi)?;
    let left = icons_rect.right + gap;
    let mut right = tray_left - gap;

    // 避让右侧 Widgets：当 UIA 报告的 Widgets 在图标区右侧（左对齐任务栏）时直接让开；
    // 若 UIA 尚未返回且左对齐模式开启了小组件，则预留标准宽度防止首帧重叠。
    if let Some(wdg) = parts.and_then(|p| p.widgets_rect) {
        if wdg.left >= icons_rect.right && wdg.left < tray_left {
            right = right.min(wdg.left - gap);
        }
    } else if widgets_enabled && !centered {
        right = right.min(tray_left - gap - dpi.scale(WIDGETS_FALLBACK_LOGICAL));
    }

    let right = right.max(left);
    log_zone_debug("Tray", source, taskbar_hwnd, taskbar_rect, &icons_rect, "", tray_left, left, right);

    Some(AvailableZone {
        left,
        right,
        narrows_classic: false,
        align_right: true,
    })
}

/// 原生 Win11 图标左侧可用区：[任务栏左沿/Widgets右沿 + gap, 图标簇左沿 - gap]。
fn win11_icons_zone(
    taskbar_hwnd: HWND,
    taskbar_rect: &RECT,
    gap: i32,
    dpi: DpiScale,
    is_primary: bool,
) -> Option<AvailableZone> {
    let (icons_rect, source) = win11::find_icons_area_with_source(taskbar_hwnd, taskbar_rect)?;
    let parts = parts::latest_parts(taskbar_hwnd);
    let centered = parts
        .and_then(|p| p.centered)
        .or_else(|| parts::read_taskbar_al_registry().map(|v| v != 0))
        .unwrap_or(true);
    let widgets_enabled = is_primary
        && parts
            .map(|p| p.widgets_enabled)
            .unwrap_or_else(parts::widgets_shown);

    let mut left = taskbar_rect.left + gap;
    let right = icons_rect.left - gap;

    // 避让左侧 Widgets：居中任务栏时小组件位于最左端
    if let Some(wdg) = parts.and_then(|p| p.widgets_rect) {
        if wdg.right > taskbar_rect.left && wdg.right <= icons_rect.left {
            left = left.max(wdg.right + gap);
        }
    } else if widgets_enabled && centered {
        left = left.max(taskbar_rect.left + gap + dpi.scale(WIDGETS_FALLBACK_LOGICAL));
    }

    let right = right.max(left);
    let tray_left = resolve_tray_left(taskbar_hwnd, taskbar_rect, Some(&icons_rect), dpi).unwrap_or(0);
    log_zone_debug("Icons", source, taskbar_hwnd, taskbar_rect, &icons_rect, "", tray_left, left, right);

    Some(AvailableZone {
        left,
        right,
        narrows_classic: false,
        align_right: true,
    })
}

/// 经典任务栏（Win10 / StartAllBack）托盘侧可用区：
/// 若存在 MSTaskSwWClass/MSTaskListWClass，标记 `narrows_classic=true` 由 ClassicSpace 借空间。
fn classic_tray_zone(
    taskbar_hwnd: HWND,
    taskbar_rect: &RECT,
    gap: i32,
    dpi: DpiScale,
    is_primary: bool,
) -> Option<AvailableZone> {
    let tray_left = resolve_tray_left(taskbar_hwnd, taskbar_rect, None, dpi)?;
    let right = tray_left - gap;

    if win10::find_classic_task_buttons(taskbar_hwnd, is_primary).is_some() {
        let start_right = win11::find_start_button_rect(taskbar_hwnd, taskbar_rect)
            .map(|r| r.right + gap)
            .unwrap_or(taskbar_rect.left + gap);
        let left = start_right.min(right);
        return Some(AvailableZone {
            left,
            right: right.max(left),
            narrows_classic: true,
            align_right: true,
        });
    }

    let icons_rect = win10::find_icons_area(taskbar_hwnd)?;
    let left = icons_rect.right + gap;
    Some(AvailableZone {
        left,
        right: right.max(left),
        narrows_classic: false,
        align_right: true,
    })
}

/// 经典任务栏（Win10 / StartAllBack）图标左侧可用区：
/// - 若 Start 按钮远离左端（如 StartAllBack 居中），直接占用 Start 左侧空白（避让天气等前导可见子窗），无需缩窄按钮条；
/// - 若 Start 紧贴左端（标准 Win10 左对齐），标记 `narrows_classic=true, align_right=false` 借用按钮条头部空间。
fn classic_icons_zone(
    taskbar_hwnd: HWND,
    taskbar_rect: &RECT,
    gap: i32,
    dpi: DpiScale,
    is_primary: bool,
) -> Option<AvailableZone> {
    let start_rect = win11::find_start_button_rect(taskbar_hwnd, taskbar_rect);
    let icons_rect = win10::find_icons_area(taskbar_hwnd);

    // 检查开始按钮左侧是否存在自由空白（如 StartAllBack 居中任务栏）
    if let Some(st) = start_rect {
        let leading_right = find_leading_child_right(taskbar_hwnd, taskbar_rect, st.left);
        let free_left = leading_right.map_or(taskbar_rect.left + gap, |r| r + gap);
        let free_right = st.left - gap;
        if free_right > free_left {
            let ref_icons = icons_rect.unwrap_or(st);
            let tray_left = resolve_tray_left(taskbar_hwnd, taskbar_rect, None, dpi).unwrap_or(0);
            log_zone_debug(
                "Icons",
                "HWND:classic-before-start",
                taskbar_hwnd,
                taskbar_rect,
                &ref_icons,
                "classic-free",
                tray_left,
                free_left,
                free_right,
            );
            return Some(AvailableZone {
                left: free_left,
                right: free_right,
                narrows_classic: false,
                align_right: true,
            });
        }
    }

    // Start 紧贴任务栏左端（标准 Win10）：若有经典任务按钮条则从其头部借空间
    if win10::find_classic_task_buttons(taskbar_hwnd, is_primary).is_some() {
        let tray_left = resolve_tray_left(taskbar_hwnd, taskbar_rect, None, dpi)?;
        let left = start_rect
            .map(|r| r.right + gap)
            .unwrap_or(taskbar_rect.left + gap);
        let right = (tray_left - gap).max(left);
        return Some(AvailableZone {
            left,
            right,
            narrows_classic: true,
            align_right: false,
        });
    }

    let icons = icons_rect?;
    let mut right = icons.left - gap;
    if let Some(st) = start_rect {
        if st.left < icons.left {
            right = right.min(st.left - gap);
        }
    }
    let left = taskbar_rect.left + gap;
    Some(AvailableZone {
        left,
        right: right.max(left),
        narrows_classic: false,
        align_right: true,
    })
}

/// 综合推导系统托盘（或副屏时钟）左沿，同时避让 Win10 `DynamicContent2`（资讯和兴趣）。
fn resolve_tray_left(
    taskbar_hwnd: HWND,
    taskbar_rect: &RECT,
    icons_rect: Option<&RECT>,
    dpi: DpiScale,
) -> Option<i32> {
    let hwnd_left = find_tray(taskbar_hwnd)
        .map(|r| r.left)
        .filter(|&l| l > taskbar_rect.left && l <= taskbar_rect.right);

    // 校验 UIA 托盘左沿：必须位于任务栏范围内且不早于图标区右沿
    let uia_left = parts::latest_parts(taskbar_hwnd)
        .and_then(|p| p.tray_left)
        .filter(|&l| {
            l > taskbar_rect.left
                && l <= taskbar_rect.right
                && icons_rect.is_none_or(|ic| l >= ic.right)
        });

    let mut tray_left = match (hwnd_left, uia_left) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        // 副屏任务栏无 TrayNotifyWnd 且 UIA 尚未返回时钟坐标：预留标准时钟宽度
        (None, None) => {
            let fallback = taskbar_rect.right - dpi.scale(SECONDARY_CLOCK_FALLBACK_LOGICAL);
            if fallback > taskbar_rect.left {
                fallback
            } else {
                return None;
            }
        }
    };

    // 避让 Win10 「资讯和兴趣」按钮（DynamicContent2）
    if let Some(feeds_left) = find_win10_feeds_left(taskbar_hwnd, taskbar_rect, tray_left) {
        tray_left = tray_left.min(feeds_left);
    }

    Some(tray_left)
}

/// 查找 Win10 任务栏可见的「资讯和兴趣」按钮（DynamicContent2）左沿。
fn find_win10_feeds_left(taskbar_hwnd: HWND, taskbar_rect: &RECT, tray_left: i32) -> Option<i32> {
    unsafe {
        let feeds = FindWindowExW(taskbar_hwnd, None, w!("DynamicContent2"), None);
        if feeds.0 == 0 || !IsWindowVisible(feeds).as_bool() {
            return None;
        }
        let mut rc = RECT::default();
        if GetWindowRect(feeds, &mut rc).is_err() {
            return None;
        }
        if rc.left > taskbar_rect.left && rc.right > rc.left && rc.left < tray_left {
            Some(rc.left)
        } else {
            None
        }
    }
}

/// 扫描经典任务栏中位于 `before_x` 左侧的最后一个可见兄弟子窗右沿（跳过自身监控子窗）。
/// 用于 StartAllBack 等居中经典任务栏避让左侧天气/自定义按钮。
fn find_leading_child_right(taskbar_hwnd: HWND, taskbar_rect: &RECT, before_x: i32) -> Option<i32> {
    unsafe {
        let our_class = BAR_CLASS_NAME.as_wide();
        let mut buf = [0u16; 64];
        let mut last_right: Option<i32> = None;

        let mut child = GetWindow(taskbar_hwnd, GW_CHILD);
        while child.0 != 0 {
            let next = GetWindow(child, GW_HWNDNEXT);
            let style = GetWindowLongW(child, GWL_STYLE) as u32;
            let visible = (style & WS_VISIBLE.0) != 0;
            if visible {
                let len = GetClassNameW(child, &mut buf) as usize;
                if &buf[..len] != our_class {
                    let mut rc = RECT::default();
                    if GetWindowRect(child, &mut rc).is_ok()
                        && rc.left >= taskbar_rect.left
                        && rc.right > rc.left
                        && rc.right <= before_x
                    {
                        last_right = Some(last_right.map_or(rc.right, |cur| cur.max(rc.right)));
                    }
                }
            }
            child = next;
        }
        last_right
    }
}

#[allow(clippy::too_many_arguments)]
fn log_zone_debug(
    mode_name: &str,
    source: &str,
    taskbar_hwnd: HWND,
    taskbar_rect: &RECT,
    icons_rect: &RECT,
    guarded: &str,
    tray_left: i32,
    left: i32,
    right: i32,
) {
    let debug = anchor_debug_enabled();
    let tracing = trace::enabled();
    if !debug && !tracing {
        return;
    }
    let monitor_rect = monitor_rect_of(taskbar_hwnd);
    if debug {
        eprintln!(
            "[anchor] mode={} source={} taskbar=({},{})-({},{}) monitor=({},{})-({},{}) icons=[{},{}] {} tray.left={} zone=[{},{}] w={}",
            mode_name,
            source,
            taskbar_rect.left, taskbar_rect.top, taskbar_rect.right, taskbar_rect.bottom,
            monitor_rect.left, monitor_rect.top, monitor_rect.right, monitor_rect.bottom,
            icons_rect.left, icons_rect.right, guarded, tray_left,
            left, right, (right - left).max(0),
        );
    }
    if tracing {
        trace::log_change(
            "probe",
            &format!("mode={} src={} zone=[{},{}]", mode_name, source, left, right),
            &format!(
                "mode={} source={} taskbar={} monitor={} icons={} tray.left={} zone=[{},{}] avail={}",
                mode_name,
                source,
                trace::rect_str(taskbar_rect),
                trace::rect_str(&monitor_rect),
                trace::rect_str(icons_rect),
                tray_left,
                left,
                right,
                (right - left).max(0),
            ),
        );
    }
}

/// [anchor] 受控调试日志开关：debug 构建默认开启；release 需显式设置 `MATEINFINITY_ANCHOR_DEBUG=1`。
pub fn anchor_debug_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        cfg!(debug_assertions)
            || std::env::var_os("MATEINFINITY_ANCHOR_DEBUG").is_some()
            || std::env::var_os("MATEX_ANCHOR_DEBUG").is_some()
    })
}

fn monitor_rect_of(hwnd: HWND) -> RECT {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    unsafe {
        let mut info = MONITORINFO::default();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            info.rcMonitor
        } else {
            RECT::default()
        }
    }
}

/// 在指定任务栏窗口内查找系统托盘（TrayNotifyWnd）的屏幕坐标。
fn find_tray(taskbar: HWND) -> Option<RECT> {
    if taskbar.0 == 0 {
        return None;
    }
    unsafe {
        let tray = FindWindowExW(taskbar, None, w!("TrayNotifyWnd"), None);
        if tray.0 != 0 {
            let mut rect = RECT::default();
            if GetWindowRect(tray, &mut rect).is_ok() && rect.right > rect.left {
                return Some(rect);
            }
        }
        if let Some(h) = find_child_recursive(taskbar, "TrayNotifyWnd") {
            let mut rect = RECT::default();
            if GetWindowRect(h, &mut rect).is_ok() && rect.right > rect.left {
                return Some(rect);
            }
        }
        if let Some(parent) = find_child_class_and_get_parent(taskbar, "TrayClockWClass") {
            let mut rect = RECT::default();
            if GetWindowRect(parent, &mut rect).is_ok() && rect.right > rect.left {
                return Some(rect);
            }
        }
        None
    }
}

fn find_child_recursive(parent: HWND, class_name: &str) -> Option<HWND> {
    unsafe {
        let mut buf = [0u16; 128];
        let mut child = FindWindowExW(parent, None, None, None);
        while child.0 != 0 {
            let len = GetClassNameW(child, &mut buf);
            let name = String::from_utf16_lossy(&buf[..len as usize]);
            if name == class_name {
                return Some(child);
            }
            if let Some(found) = find_child_recursive(child, class_name) {
                return Some(found);
            }
            child = FindWindowExW(parent, child, None, None);
        }
        None
    }
}

fn find_child_class_and_get_parent(parent: HWND, class_name: &str) -> Option<HWND> {
    unsafe {
        let mut buf = [0u16; 128];
        let mut child = FindWindowExW(parent, None, None, None);
        while child.0 != 0 {
            let len = GetClassNameW(child, &mut buf);
            let name = String::from_utf16_lossy(&buf[..len as usize]);
            if name == class_name {
                let p = GetParent(child);
                if p.0 != 0 {
                    return Some(p);
                }
            }
            if let Some(found) = find_child_class_and_get_parent(child, class_name) {
                return Some(found);
            }
            child = FindWindowExW(parent, child, None, None);
        }
        None
    }
}
