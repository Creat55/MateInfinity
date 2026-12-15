// =====================================================================
//  taskbar/geometry.rs
//  ---------------------------------------------------------------------
//  任务栏子窗口（WS_CHILD）的几何规划、多屏任务栏发现、坐标转换与窗口工具集。
//
//  核心设计（基于 WS_CHILD | WS_EX_LAYERED 直接挂载到目标任务栏）：
//    - 支持主屏 `Shell_TrayWnd` 与副屏 `Shell_SecondaryTrayWnd`（目标屏拔出时平滑回退主屏）；
//    - 不再与任务栏争夺全局 WS_EX_TOPMOST 层：
//      * 全屏应用由 DWM 随父任务栏自动遮挡；
//      * 开始菜单、通知 Toast、IME、右键菜单天然位于任务栏之上；
//      * 自动隐藏任务栏随父窗口原生平滑滑出/滑入，收起时仅开启 WS_EX_TRANSPARENT 穿透。
//    - 经典任务栏（Win10 / StartAllBack）借用 `ClassicSpace` 缩窄任务按钮条并在隐藏/退出时归还；
//    - 原子上屏 + 双重落位保障（ensure_bar_placed）：
//      UpdateLayeredWindow 原子提交位置/尺寸/像素，随后核验同级 Z 序与实际窗口矩形，
//      仅在位置/尺寸未同步时由 SetWindowPos 兜底，零闪烁且绝不脱节。
// =====================================================================

use std::sync::RwLock;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::monitor;
use crate::monitor::taskbar::classic::ClassicSpace;
use crate::monitor::taskbar::engine::layout::ARROW_GUTTER_LOGICAL;
use crate::monitor::taskbar::positioning::{
    anchor_debug_enabled, available_zone, invalidate_uia_cache, win10, AvailableZone,
};
use crate::monitor::trace;

// ---------------------------------------------------------------------
//  常量
// ---------------------------------------------------------------------
const ABE_LEFT: u32 = 0;
const ABE_TOP: u32 = 1;
const ABE_RIGHT: u32 = 2;
const ABE_BOTTOM: u32 = 3;

/// 隐藏顶层控制窗口类名（承接系统广播、钩子、右键菜单、定时器，跨 Explorer 重启存活）。
pub const CONTROL_CLASS_NAME: PCWSTR = w!("MateInfinityTaskbarControl");
/// 挂载在任务栏下的分层子窗口类名（仅负责呈现监控内容与指针交互）。
pub const BAR_CLASS_NAME: PCWSTR = w!("MateInfinityTaskbarBar");

// ---------------------------------------------------------------------
//  PositionMode：任务栏定位模式
// ---------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PositionMode {
    Icons,
    Tray,
}

impl PositionMode {
    pub fn from_str(s: &str) -> Self {
        match s {
            "icons" => PositionMode::Icons,
            _ => PositionMode::Tray,
        }
    }
}

// ---------------------------------------------------------------------
//  DpiScale：DPI 缩放新类型
// ---------------------------------------------------------------------
#[derive(Clone, Copy, Debug)]
pub struct DpiScale(pub f64);

impl DpiScale {
    pub fn scale(&self, val: i32) -> i32 {
        (val as f64 * self.0).round() as i32
    }

    /// 从窗口句柄获取 DPI（失败回退系统 DPI，再失败回退 100%）。
    pub fn from_hwnd(hwnd: Option<HWND>) -> Self {
        let dpi = unsafe {
            match hwnd {
                Some(h) if h.0 != 0 => {
                    let d = GetDpiForWindow(h);
                    if d == 0 {
                        GetDpiForSystem()
                    } else {
                        d
                    }
                }
                _ => GetDpiForSystem(),
            }
        };
        Self(dpi.max(96) as f64 / 96.0)
    }

    pub fn raw_dpi(&self) -> u32 {
        (self.0 * 96.0).round() as u32
    }
}

// ---------------------------------------------------------------------
//  MonitorInfo：显示器枚举与多屏任务栏发现
// ---------------------------------------------------------------------
#[derive(Clone, Debug)]
pub struct MonitorInfo {
    /// Windows 显示设备名（如 `\\.\DISPLAY1`）。
    pub device_name: String,
    pub is_primary: bool,
    pub hmonitor: isize,
}

/// 枚举当前所有活动显示器（主屏排在最前）。
pub fn list_monitors() -> Vec<MonitorInfo> {
    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let out = &mut *(lparam.0 as *mut Vec<MonitorInfo>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info.monitorInfo).as_bool() {
            let len = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let device_name = String::from_utf16_lossy(&info.szDevice[..len]);
            let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
            out.push(MonitorInfo {
                device_name,
                is_primary,
                hmonitor: hmon.0,
            });
        }
        TRUE
    }

    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_proc),
            LPARAM(&mut monitors as *mut Vec<MonitorInfo> as isize),
        );
    }
    monitors.sort_by_key(|m| (!m.is_primary, m.device_name.clone()));
    monitors
}

/// 目标任务栏发现结果。
#[derive(Clone, Copy, Debug)]
pub struct TaskbarTarget {
    pub hwnd: HWND,
    pub rect: RECT,
    pub is_primary: bool,
    /// 目标副屏离线或未启用副屏任务栏时，临时回退到主屏 `Shell_TrayWnd`。
    pub is_fallback: bool,
}

/// 按显示器设备名查找目标任务栏：
/// - `target_monitor` 为空或命中主屏 → 返回 `Shell_TrayWnd`；
/// - 命中副屏 → 遍历 `Shell_SecondaryTrayWnd` 并通过 `MonitorFromWindow` 匹配目标屏；
/// - 目标副屏暂不可用 → 平滑回退主屏（标记 `is_fallback = true`，待显示器恢复后自动迁回）。
pub fn find_taskbar_for_monitor(target_monitor: &str) -> Option<TaskbarTarget> {
    let primary = find_primary_taskbar();
    if target_monitor.is_empty() {
        return primary.map(|(hwnd, rect)| TaskbarTarget {
            hwnd,
            rect,
            is_primary: true,
            is_fallback: false,
        });
    }

    let monitors = list_monitors();
    let Some(mon) = monitors.iter().find(|m| m.device_name.eq_ignore_ascii_case(target_monitor)) else {
        return primary.map(|(hwnd, rect)| TaskbarTarget {
            hwnd,
            rect,
            is_primary: true,
            is_fallback: true,
        });
    };

    if mon.is_primary {
        return primary.map(|(hwnd, rect)| TaskbarTarget {
            hwnd,
            rect,
            is_primary: true,
            is_fallback: false,
        });
    }

    // 枚举所有副屏任务栏窗口，匹配落在目标 HMONITOR 上的那一个
    unsafe {
        let mut after = HWND(0);
        loop {
            let hwnd = FindWindowExW(HWND(0), after, w!("Shell_SecondaryTrayWnd"), None);
            if hwnd.0 == 0 {
                break;
            }
            if MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL).0 == mon.hmonitor {
                let mut rect = RECT::default();
                if GetWindowRect(hwnd, &mut rect).is_ok() {
                    return Some(TaskbarTarget {
                        hwnd,
                        rect,
                        is_primary: false,
                        is_fallback: false,
                    });
                }
            }
            after = hwnd;
        }
    }

    primary.map(|(hwnd, rect)| TaskbarTarget {
        hwnd,
        rect,
        is_primary: true,
        is_fallback: true,
    })
}

fn find_primary_taskbar() -> Option<(HWND, RECT)> {
    unsafe {
        let hwnd = FindWindowW(w!("Shell_TrayWnd"), None);
        if hwnd.0 == 0 {
            return None;
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return None;
        }
        Some((hwnd, rect))
    }
}

// ---------------------------------------------------------------------
//  TaskbarParams + ScaledParams
// ---------------------------------------------------------------------
#[derive(Clone)]
pub struct TaskbarParams {
    pub window_height_offset: i32,
    pub window_x_offset: i32,
    pub window_y_offset: i32,
    pub tray_gap: i32,
    pub cell_width: i32,
    pub cell_gap_x: i32,
    pub position_mode: PositionMode,
    /// 目标显示器设备名（空字符串 = 主显示器）。
    pub target_monitor: String,
}

impl TaskbarParams {
    const fn default_const() -> Self {
        Self {
            window_height_offset: 0,
            window_x_offset: 0,
            window_y_offset: 0,
            tray_gap: 0,
            cell_width: 96,
            cell_gap_x: 4,
            position_mode: PositionMode::Tray,
            target_monitor: String::new(),
        }
    }
}

impl Default for TaskbarParams {
    fn default() -> Self {
        Self::default_const()
    }
}

/// TaskbarParams 缩放后的快照。一轮定位中只算一次，所有函数共用。
pub struct ScaledParams {
    pub window_height_offset: i32,
    pub window_x_offset: i32,
    pub window_y_offset: i32,
    pub tray_gap: i32,
    pub cell_width: i32,
    pub cell_gap_x: i32,
}

impl TaskbarParams {
    pub fn scaled(&self, dpi: DpiScale) -> ScaledParams {
        ScaledParams {
            window_height_offset: dpi.scale(self.window_height_offset),
            window_x_offset: dpi.scale(self.window_x_offset),
            window_y_offset: dpi.scale(self.window_y_offset),
            tray_gap: dpi.scale(self.tray_gap),
            cell_width: dpi.scale(self.cell_width),
            cell_gap_x: dpi.scale(self.cell_gap_x),
        }
    }
}

// ---------------------------------------------------------------------
//  PagingMetrics & PlacementPlan
// ---------------------------------------------------------------------
pub struct PagingMetrics {
    pub taskbar_hwnd: HWND,
    pub taskbar_rect: RECT,
    pub is_primary: bool,
    pub edge: u32,
    pub zone: AvailableZone,
    /// 本轮可用于排版的物理像素宽度（经典模式下已扣减 Explorer 最小按钮区宽度）。
    pub avail_width: i32,
    /// 单元格宽度（物理像素）。
    pub cell_w: i32,
    /// 单元格水平间距（物理像素）。
    pub cell_gap: i32,
    /// 翻页箭头槽宽（单侧，物理像素）。
    pub gutter: i32,
}

impl PagingMetrics {
    pub fn avail(&self) -> i32 {
        self.avail_width
    }
}

/// 子窗口（BarWindow）的原子放置规划（全为相对父任务栏客户区的物理像素）。
#[derive(Clone, Copy, Debug)]
pub struct PlacementPlan {
    pub client_x: i32,
    pub client_y: i32,
    pub width: u32,
    pub height: u32,
    /// DIB 尺寸是否变化（尺寸只要变化哪怕 1px 都必须 resize，杜绝旧 DIB 与新 layout 错位）。
    pub size_changed: bool,
    /// 位置或尺寸是否需要通过 UpdateLayeredWindow(pptDst) 原子提交。
    pub moved_or_resized: bool,
}

// ---------------------------------------------------------------------
//  全局配置中转（跨线程）
// ---------------------------------------------------------------------
static CONFIG: RwLock<TaskbarParams> = RwLock::new(TaskbarParams::default_const());

pub fn set_params(params: TaskbarParams) {
    *CONFIG.write().unwrap() = params;
}

pub fn current_params() -> TaskbarParams {
    CONFIG.read().unwrap().clone()
}

// ---------------------------------------------------------------------
//  GeometryManager：实例化状态
// ---------------------------------------------------------------------
pub struct GeometryManager {
    dpi: DpiScale,
    /// 上次提交给 BarWindow 的父客户区矩形（用于分离尺寸相等与位置迟滞）。
    last_client_rect: Option<RECT>,
    /// 上次规划出的窗口宽度（物理像素）。
    last_window_width: Option<i32>,
    /// 上次探测成功的可用区（连同当时的任务栏 rect）。探测失败时用于同 rect 降级。
    last_zone: Option<(RECT, AvailableZone)>,
    /// 上次探测到的任务栏 HWND（Explorer 重启或切换显示器时清缓存）。
    last_taskbar_hwnd: Option<HWND>,
    /// 上次探测时的任务栏屏幕 rect（供 500ms 快路径检测是否发生移动/缩放）。
    last_taskbar_rect: Option<RECT>,
    /// 上次是否处于目标副屏离线回退主屏状态。
    last_is_fallback: bool,
    /// 任务栏不可见时的隐藏原因。
    pending_hide_reason: Option<&'static str>,
    /// 经典任务栏按钮区空间借用器（Win10 / StartAllBack）。
    classic: ClassicSpace,
    params: TaskbarParams,
}

impl GeometryManager {
    pub fn new(params: TaskbarParams) -> Self {
        Self {
            dpi: DpiScale(1.0),
            last_client_rect: None,
            last_window_width: None,
            last_zone: None,
            last_taskbar_hwnd: None,
            last_taskbar_rect: None,
            last_is_fallback: false,
            pending_hide_reason: None,
            classic: ClassicSpace::default(),
            params,
        }
    }

    /// 从全局 CONFIG 读取最新配置并更新实例（清放置缓存，重置经典最小宽度）。
    pub fn sync_from_global(&mut self) {
        self.params = current_params();
        self.classic.on_settings_changed();
        self.invalidate_cache();
    }

    pub fn update_dpi(&mut self, hwnd: Option<HWND>) {
        self.dpi = DpiScale::from_hwnd(hwnd);
    }

    pub fn dpi(&self) -> DpiScale {
        self.dpi
    }

    pub fn params(&self) -> &TaskbarParams {
        &self.params
    }

    /// 清空放置缓存，强制下一帧通过 UpdateLayeredWindow 重新提交位置与尺寸。
    pub fn invalidate_cache(&mut self) {
        self.last_client_rect = None;
    }

    /// 系统显示设置变化时同步通知经典空间借用器重置最小宽度。
    pub fn on_settings_changed(&mut self) {
        self.classic.on_settings_changed();
        self.invalidate_cache();
    }

    /// 隐藏监控条时归还经典任务栏按钮宽度。
    pub fn restore_classic(&mut self) {
        self.classic.restore();
    }

    /// 脱离宿主或退出程序时彻底归还并清空经典借用状态。
    pub fn clear_classic(&mut self) {
        self.classic.clear();
    }

    /// 清空全部几何缓存（Explorer 重启 / 宿主 HWND 变更时调用）。
    pub fn reset_for_new_host(&mut self) {
        self.classic.clear();
        self.last_client_rect = None;
        self.last_zone = None;
        self.last_taskbar_hwnd = None;
        self.last_taskbar_rect = None;
        self.last_is_fallback = false;
    }

    pub fn last_window_width(&self) -> Option<i32> {
        self.last_window_width
    }

    pub fn last_taskbar_rect(&self) -> Option<RECT> {
        self.last_taskbar_rect
    }

    pub fn last_client_rect(&self) -> Option<RECT> {
        self.last_client_rect
    }

    pub fn is_fallback_host(&self) -> bool {
        self.last_is_fallback
    }

    pub fn take_hide_reason(&mut self) -> Option<&'static str> {
        self.pending_hide_reason.take()
    }

    /// 探测本轮排版/定位所需的几何输入（纯非阻塞，UIA 由后台 PartsWatcher 异步更新）。
    pub fn paging_metrics(&mut self) -> Option<PagingMetrics> {
        self.pending_hide_reason = None;
        let target = find_taskbar_for_monitor(&self.params.target_monitor)?;
        let taskbar_hwnd = target.hwnd;
        let taskbar_rect = target.rect;
        self.update_dpi(Some(taskbar_hwnd));

        if self.last_taskbar_hwnd != Some(taskbar_hwnd) {
            if self.last_taskbar_hwnd.is_some() {
                eprintln!(
                    "[geometry] 任务栏窗口变化 {:?} -> {:?}，清空几何/UIA/经典借用缓存",
                    self.last_taskbar_hwnd.map(|h| h.0),
                    taskbar_hwnd.0
                );
            }
            self.classic.clear();
            self.last_client_rect = None;
            self.last_zone = None;
            invalidate_uia_cache();
            self.last_taskbar_hwnd = Some(taskbar_hwnd);
        }
        self.last_taskbar_rect = Some(taskbar_rect);
        self.last_is_fallback = target.is_fallback;

        if !unsafe { IsWindowVisible(taskbar_hwnd).as_bool() } {
            self.pending_hide_reason = Some("taskbar-hidden");
            return None;
        }

        let sp = self.params.scaled(self.dpi);
        let edge = get_taskbar_edge(taskbar_hwnd, &taskbar_rect);
        if edge != ABE_TOP && edge != ABE_BOTTOM {
            self.pending_hide_reason = Some("vertical-taskbar");
            return None;
        }

        let gap = sp.tray_gap.max(self.dpi.scale(4));
        let zone = match available_zone(
            self.params.position_mode,
            taskbar_hwnd,
            &taskbar_rect,
            gap,
            self.dpi,
            target.is_primary,
        ) {
            Some(zone) => {
                self.last_zone = Some((taskbar_rect, zone));
                zone
            }
            None => match self.last_zone {
                Some((last_rect, zone)) if rect_eq(&last_rect, &taskbar_rect) => zone,
                _ => return None,
            },
        };

        // 经典任务栏需扣减 Explorer 最小按钮宽度，避免算出超出实际可借空间的列数
        let avail_width = if zone.narrows_classic {
            if let Some((strip, tasks)) = win10::find_classic_task_buttons(taskbar_hwnd, target.is_primary) {
                self.classic
                    .available_width(strip, tasks, zone, gap)
                    .unwrap_or(0)
            } else {
                zone.width()
            }
        } else {
            zone.width()
        };

        Some(PagingMetrics {
            taskbar_hwnd,
            taskbar_rect,
            is_primary: target.is_primary,
            edge,
            zone,
            avail_width,
            cell_w: sp.cell_width,
            cell_gap: sp.cell_gap_x,
            gutter: self.dpi.scale(ARROW_GUTTER_LOGICAL),
        })
    }

    /// 几何计算（并在经典借空间模式下同步缩窄 MSTaskSwWClass）：
    /// 生成 BarWindow 的父客户区放置规划，绝不在此调用 BarWindow 的 SetWindowPos / ShowWindow。
    pub fn plan_placement(
        &mut self,
        metrics: &PagingMetrics,
        window_width: i32,
        current_dib_size: (u32, u32),
    ) -> Option<PlacementPlan> {
        if window_width <= 0 || window_width > metrics.avail() {
            self.classic.restore();
            self.last_client_rect = None;
            self.last_window_width = Some(window_width);
            if anchor_debug_enabled() && window_width > metrics.avail() {
                eprintln!(
                    "[anchor] 窗口宽度 {} 超出可用区 {}，隐藏监控子窗口",
                    window_width,
                    metrics.avail()
                );
            }
            return None;
        }

        let sp = self.params.scaled(self.dpi);
        let gap = sp.tray_gap.max(self.dpi.scale(4));
        let h = ((metrics.taskbar_rect.bottom - metrics.taskbar_rect.top) - sp.window_height_offset).max(1);

        let (screen_x, screen_y) = if metrics.zone.narrows_classic {
            let (strip, tasks) = win10::find_classic_task_buttons(metrics.taskbar_hwnd, metrics.is_primary)?;
            let reserved_x = self.classic.reserve_width(strip, tasks, metrics.zone, window_width, gap)?;
            let y = match metrics.edge {
                ABE_TOP => metrics.taskbar_rect.bottom - h + sp.window_y_offset,
                _ => metrics.taskbar_rect.top + sp.window_y_offset,
            };
            (reserved_x, y)
        } else {
            // 自由空间模式：归还之前可能借用过的经典按钮宽度
            self.classic.clear();
            target_position(&sp, metrics, window_width, h)
        };

        // 转为父任务栏客户区坐标（WS_CHILD 的 UpdateLayeredWindow pptDst 使用父客户坐标）。
        let mut pt = POINT { x: screen_x, y: screen_y };
        let (client_x, client_y) = unsafe {
            if ScreenToClient(metrics.taskbar_hwnd, &mut pt).as_bool() {
                (pt.x, pt.y)
            } else {
                (screen_x - metrics.taskbar_rect.left, screen_y - metrics.taskbar_rect.top)
            }
        };

        self.last_window_width = Some(window_width);
        let target_w = window_width as u32;
        let target_h = h as u32;
        let new_rect = RECT {
            left: client_x,
            top: client_y,
            right: client_x + window_width,
            bottom: client_y + h,
        };

        // 尺寸严格一致校验（绝不做迟滞），仅对纯位置微抖做 4px 迟滞吸收动画抖动。
        const POS_HYSTERESIS: i32 = 4;
        let size_changed = current_dib_size != (target_w, target_h);
        let pos_changed = match self.last_client_rect {
            Some(old) => {
                (old.left - new_rect.left).abs() > POS_HYSTERESIS
                    || (old.top - new_rect.top).abs() > POS_HYSTERESIS
            }
            None => true,
        };
        let moved_or_resized = size_changed || pos_changed;

        let (final_x, final_y) = if moved_or_resized {
            self.last_client_rect = Some(new_rect);
            if anchor_debug_enabled() {
                eprintln!(
                    "[anchor] child client=({},{}) size={}x{} screen=({},{}) mode={:?} classic={} zone=[{},{}] avail={}",
                    client_x,
                    client_y,
                    target_w,
                    target_h,
                    screen_x,
                    screen_y,
                    self.params.position_mode,
                    metrics.zone.narrows_classic,
                    metrics.zone.left,
                    metrics.zone.right,
                    metrics.avail()
                );
            }
            if trace::enabled() {
                trace::log_change(
                    "plan",
                    &format!("cx={} cy={} w={} h={}", client_x, client_y, target_w, target_h),
                    &format!(
                        "client=({},{}) size={}x{} screen=({},{}) mode={:?} classic={} zone=[{},{}] avail={}",
                        client_x,
                        client_y,
                        target_w,
                        target_h,
                        screen_x,
                        screen_y,
                        self.params.position_mode,
                        metrics.zone.narrows_classic,
                        metrics.zone.left,
                        metrics.zone.right,
                        metrics.avail()
                    ),
                );
            }
            (client_x, client_y)
        } else {
            let old = self.last_client_rect.unwrap_or(new_rect);
            (old.left, old.top)
        };

        Some(PlacementPlan {
            client_x: final_x,
            client_y: final_y,
            width: target_w,
            height: target_h,
            size_changed,
            moved_or_resized,
        })
    }
}

/// 计算窗口在可用区内的屏幕坐标。
fn target_position(sp: &ScaledParams, metrics: &PagingMetrics, w: i32, h: i32) -> (i32, i32) {
    let zone = metrics.zone;
    let right_limit = (zone.right - w).max(zone.left);
    let base_x = if zone.align_right { right_limit } else { zone.left };
    let x = (base_x + sp.window_x_offset).clamp(zone.left, right_limit);
    let y = match metrics.edge {
        ABE_TOP => metrics.taskbar_rect.bottom - h + sp.window_y_offset,
        _ => metrics.taskbar_rect.top + sp.window_y_offset,
    };
    (x, y)
}

pub fn rect_eq(a: &RECT, b: &RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

// ---------------------------------------------------------------------
//  双窗口类注册（ControlWindow + BarWindow）
// ---------------------------------------------------------------------
pub unsafe fn register_window_classes(hinstance: HINSTANCE) {
    let control_wc = WNDCLASSW {
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(monitor::control_window_proc),
        hInstance: hinstance,
        lpszClassName: CONTROL_CLASS_NAME,
        hbrBackground: HBRUSH::default(),
        ..Default::default()
    };
    let _ = RegisterClassW(&control_wc);

    let bar_wc = WNDCLASSW {
        // 不设 CS_HREDRAW | CS_VREDRAW：分层窗口由 UpdateLayeredWindow 原子上屏，无需 GDI 重绘失效。
        style: CS_DBLCLKS,
        lpfnWndProc: Some(monitor::bar_window_proc),
        hInstance: hinstance,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: BAR_CLASS_NAME,
        hbrBackground: HBRUSH::default(),
        ..Default::default()
    };
    let _ = RegisterClassW(&bar_wc);
}

// ---------------------------------------------------------------------
//  子窗口线程解耦 / 同级 Z 序与落位双保险 / 自动隐藏穿透工具
// ---------------------------------------------------------------------

/// 解除与父任务栏线程的输入队列隐式绑定。
pub unsafe fn untie_thread_input(host: HWND) {
    let ours = GetCurrentThreadId();
    let theirs = GetWindowThreadProcessId(host, None);
    if theirs != 0 && theirs != ours {
        let _ = AttachThreadInput(ours, theirs, false);
    }
}

/// 保证 BarWindow 是父任务栏的最顶层同级子窗口、已显示、且坐标尺寸与期望值一致。
///
/// 双保险设计：
/// - 正常情况下 `UpdateLayeredWindow(pptDst, psize)` 已原子更新了位置与尺寸，此时检测
///   实际父客户矩形已吻合，仅在 `!visible || !on_top` 时带 `SWP_NOMOVE | SWP_NOSIZE` 置顶显示；
/// - 若实际矩形与 `expected` 不一致（例如某帧 `UpdateLayeredWindow` 未携带移动或跳过），
///   则由 `SetWindowPos` 补齐 `(cx, cy, w, h)`，杜绝窗口停留在 1×1 或陈旧坐标。
pub unsafe fn ensure_bar_placed(
    host: HWND,
    bar: HWND,
    expected: Option<(i32, i32, i32, i32)>,
) {
    if host.0 == 0 || bar.0 == 0 {
        return;
    }
    let visible = IsWindowVisible(bar).as_bool();
    let on_top = GetWindow(host, GW_CHILD) == bar;

    let mut need_move_size = false;
    let (mut tx, mut ty, mut tw, mut th) = (0, 0, 0, 0);
    if let Some((ex, ey, ew, eh)) = expected {
        tx = ex;
        ty = ey;
        tw = ew;
        th = eh;
        let mut rc = RECT::default();
        if GetWindowRect(bar, &mut rc).is_ok() {
            let mut pt = POINT { x: rc.left, y: rc.top };
            let cur_w = rc.right - rc.left;
            let cur_h = rc.bottom - rc.top;
            let pos_ok = ScreenToClient(host, &mut pt).as_bool() && pt.x == ex && pt.y == ey;
            if !pos_ok || cur_w != ew || cur_h != eh {
                need_move_size = true;
            }
        } else {
            need_move_size = true;
        }
    }

    if !visible || !on_top || need_move_size {
        let flags = if need_move_size {
            SWP_NOACTIVATE | SWP_SHOWWINDOW
        } else {
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW
        };
        let _ = SetWindowPos(bar, HWND_TOP, tx, ty, tw, th, flags);
    }
}

/// 切换 BarWindow 的 WS_EX_TRANSPARENT（跨线程鼠标穿透）。
pub unsafe fn set_click_through(bar: HWND, pass: bool) {
    if bar.0 == 0 {
        return;
    }
    let ex = GetWindowLongPtrW(bar, GWL_EXSTYLE);
    let bit = WS_EX_TRANSPARENT.0 as isize;
    let has = (ex & bit) != 0;
    if has == pass {
        return;
    }
    let next = if pass { ex | bit } else { ex & !bit };
    let _ = SetWindowLongPtrW(bar, GWL_EXSTYLE, next);
}

/// 判断任务栏是否处于「自动隐藏收起」状态（主体已滑出所在显示器 rcMonitor）。
pub fn is_taskbar_tucked(taskbar: HWND, taskbar_rect: &RECT) -> bool {
    let Some(monitor) = taskbar_monitor_rect(taskbar) else {
        return false;
    };
    taskbar_rect.left < monitor.left
        || taskbar_rect.top < monitor.top
        || taskbar_rect.right > monitor.right
        || taskbar_rect.bottom > monitor.bottom
}

fn get_taskbar_edge(taskbar_hwnd: HWND, taskbar_rect: &RECT) -> u32 {
    // 副屏任务栏 SHAppBarMessage 仅反映主屏停靠边，优先用自身所在显示器坐标判定
    if let Some(mon) = taskbar_monitor_rect(taskbar_hwnd) {
        let w = taskbar_rect.right - taskbar_rect.left;
        let h = taskbar_rect.bottom - taskbar_rect.top;
        if h > w {
            return if taskbar_rect.left <= mon.left + (mon.right - mon.left) / 2 {
                ABE_LEFT
            } else {
                ABE_RIGHT
            };
        }
        return if taskbar_rect.top <= mon.top + (mon.bottom - mon.top) / 2 {
            ABE_TOP
        } else {
            ABE_BOTTOM
        };
    }

    unsafe {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: taskbar_hwnd,
            ..Default::default()
        };
        let edge = SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) as u32;
        if edge != 0 && abd.uEdge <= ABE_BOTTOM {
            return abd.uEdge;
        }
    }
    let (screen_w, screen_h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    if taskbar_rect.top <= 0 {
        ABE_TOP
    } else if taskbar_rect.bottom >= screen_h {
        ABE_BOTTOM
    } else if taskbar_rect.left <= 0 {
        ABE_LEFT
    } else if taskbar_rect.right >= screen_w {
        ABE_RIGHT
    } else {
        ABE_BOTTOM
    }
}

fn taskbar_monitor_rect(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut info = MONITORINFO::default();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            Some(info.rcMonitor)
        } else {
            None
        }
    }
}
