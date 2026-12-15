// =====================================================================
//  taskbar/geometry.rs
//  ---------------------------------------------------------------------
//  任务栏子窗口（WS_CHILD）的几何规划、坐标转换与窗口工具集。
//
//  核心设计（基于 WS_CHILD | WS_EX_LAYERED 直接挂载到 Shell_TrayWnd）：
//    - 不再与 Shell_TrayWnd 争夺全局 WS_EX_TOPMOST 层：
//      * 全屏游戏/视频/F11 由 DWM 随 Shell_TrayWnd 自动遮挡，无需全屏轮询；
//      * 开始菜单、通知 Toast、IME、右键菜单天然位于 Shell_TrayWnd 之上；
//      * 自动隐藏任务栏随父窗口原生平滑滑出/滑入，收起时仅开启 WS_EX_TRANSPARENT 穿透。
//    - 仅在 Shell_TrayWnd 内部维护同级 Z 序：
//      GetWindow(host, GW_CHILD) == bar 时零操作，仅被内容桥盖住时 HWND_TOP 置顶于同级。
//    - 原子移动与缩放：
//      plan_placement() 只做纯几何计算（返回父客户区坐标 + 物理尺寸），不提前调
//      SetWindowPos / ShowWindow；调用方先完成 D2D 绘制，再由 UpdateLayeredWindow
//      单次提交位置、尺寸与像素，最后按需置顶同级并显示，彻底消除闪烁。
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
use crate::monitor::taskbar::engine::layout::ARROW_GUTTER_LOGICAL;
use crate::monitor::taskbar::positioning::{
    anchor_debug_enabled, available_zone, invalidate_uia_cache, AvailableZone,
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
/// 挂载在 Shell_TrayWnd 下的分层子窗口类名（仅负责呈现监控内容与指针交互）。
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
/// DPI 缩放比例（1.0 = 100%）。封装 scale 方法消除重复缩放代码。
#[derive(Clone, Copy, Debug)]
pub struct DpiScale(pub f64);

impl DpiScale {
    pub fn scale(&self, val: i32) -> i32 {
        (val as f64 * self.0) as i32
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
    pub position_mode: PositionMode,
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
            position_mode: self.position_mode,
        }
    }
}

// ---------------------------------------------------------------------
//  PagingMetrics & PlacementPlan
// ---------------------------------------------------------------------
/// 一轮排版/定位所需的几何输入。
pub struct PagingMetrics {
    pub taskbar_hwnd: HWND,
    pub taskbar_rect: RECT,
    pub edge: u32,
    pub zone: AvailableZone,
    /// 单元格宽度（物理像素）。
    pub cell_w: i32,
    /// 单元格水平间距（物理像素）。
    pub cell_gap: i32,
    /// 翻页箭头槽宽（单侧，物理像素）。
    pub gutter: i32,
}

impl PagingMetrics {
    pub fn avail(&self) -> i32 {
        self.zone.width()
    }
}

/// 子窗口（BarWindow）的原子放置规划（全为相对 Shell_TrayWnd 客户区的物理像素）。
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
    /// 上次探测到的任务栏 HWND（Explorer 重启替换句柄时清缓存）。
    last_taskbar_hwnd: Option<HWND>,
    /// 上次探测时的任务栏屏幕 rect（供 500ms 快路径检测是否发生移动/缩放）。
    last_taskbar_rect: Option<RECT>,
    /// 任务栏不可见时的隐藏原因。
    pending_hide_reason: Option<&'static str>,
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
            pending_hide_reason: None,
            params,
        }
    }

    /// 从全局 CONFIG 读取最新配置并更新实例（清放置缓存，强制重新定位）。
    pub fn sync_from_global(&mut self) {
        self.params = current_params();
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

    /// 清空全部几何缓存（Explorer 重启 / 宿主 HWND 变更时调用）。
    pub fn reset_for_new_host(&mut self) {
        self.last_client_rect = None;
        self.last_zone = None;
        self.last_taskbar_hwnd = None;
        self.last_taskbar_rect = None;
    }

    pub fn last_window_width(&self) -> Option<i32> {
        self.last_window_width
    }

    pub fn last_taskbar_rect(&self) -> Option<RECT> {
        self.last_taskbar_rect
    }

    pub fn take_hide_reason(&mut self) -> Option<&'static str> {
        self.pending_hide_reason.take()
    }

    /// 探测本轮排版/定位所需的几何输入（纯非阻塞，UIA 由后台 PartsWatcher 异步更新）。
    pub fn paging_metrics(&mut self) -> Option<PagingMetrics> {
        self.pending_hide_reason = None;
        let (taskbar_hwnd, taskbar_rect) = find_taskbar_and_rect()?;
        self.update_dpi(Some(taskbar_hwnd));

        if self.last_taskbar_hwnd != Some(taskbar_hwnd) {
            if self.last_taskbar_hwnd.is_some() {
                eprintln!(
                    "[geometry] 任务栏窗口变化 {:?} -> {:?}，清空几何/UIA 缓存",
                    self.last_taskbar_hwnd.map(|h| h.0),
                    taskbar_hwnd.0
                );
            }
            self.last_client_rect = None;
            self.last_zone = None;
            invalidate_uia_cache();
            self.last_taskbar_hwnd = Some(taskbar_hwnd);
        }
        self.last_taskbar_rect = Some(taskbar_rect);

        // 任务栏自身不可见时才隐藏；自动隐藏收起由子窗口随父窗口平滑滑出 + WS_EX_TRANSPARENT 处理。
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

        let zone = match available_zone(self.params.position_mode, taskbar_hwnd, &taskbar_rect, sp.tray_gap) {
            Some(zone) => {
                self.last_zone = Some((taskbar_rect, zone));
                zone
            }
            None => match self.last_zone {
                Some((last_rect, zone)) if rect_eq(&last_rect, &taskbar_rect) => zone,
                _ => return None,
            },
        };

        Some(PagingMetrics {
            taskbar_hwnd,
            taskbar_rect,
            edge,
            zone,
            cell_w: sp.cell_width,
            cell_gap: sp.cell_gap_x,
            gutter: self.dpi.scale(ARROW_GUTTER_LOGICAL),
        })
    }

    /// 纯几何计算：生成 BarWindow 的父客户区放置规划，绝不在此调用 SetWindowPos / ShowWindow。
    ///
    /// 返回 `None` 表示窗口宽度非法或超出可用区（调用方应隐藏子窗口）。
    pub fn plan_placement(
        &mut self,
        metrics: &PagingMetrics,
        window_width: i32,
        current_dib_size: (u32, u32),
    ) -> Option<PlacementPlan> {
        if window_width <= 0 || window_width > metrics.avail() {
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
        let h = ((metrics.taskbar_rect.bottom - metrics.taskbar_rect.top) - sp.window_height_offset).max(1);
        let (screen_x, screen_y) = target_position(sp, metrics, window_width, h);

        // 转为 Shell_TrayWnd 客户区坐标（WS_CHILD 的 UpdateLayeredWindow pptDst 使用父客户坐标）。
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

        // 尺寸严格一致校验（绝不做迟滞），杜绝 DIB 尺寸与 layout.window_width 脱节；
        // 仅对纯位置微抖做 4px 迟滞，吸收任务栏图标动画中的细微抖动。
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
                    "[anchor] child client=({},{}) size={}x{} screen=({},{}) mode={:?} zone=[{},{}] avail={}",
                    client_x,
                    client_y,
                    target_w,
                    target_h,
                    screen_x,
                    screen_y,
                    self.params.position_mode,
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
                        "client=({},{}) size={}x{} screen=({},{}) mode={:?} zone=[{},{}] avail={}",
                        client_x,
                        client_y,
                        target_w,
                        target_h,
                        screen_x,
                        screen_y,
                        self.params.position_mode,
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
fn target_position(sp: ScaledParams, metrics: &PagingMetrics, w: i32, h: i32) -> (i32, i32) {
    let zone = metrics.zone;
    let right_limit = (zone.right - w).max(zone.left);
    let x = (right_limit + sp.window_x_offset).clamp(zone.left, right_limit);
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
//  子窗口线程解耦 / 同级 Z 序 / 自动隐藏穿透工具
// ---------------------------------------------------------------------

/// 解除与 Shell_TrayWnd 线程的输入队列隐式绑定。
///
/// 在不同线程的父窗口下创建 WS_CHILD 会让 Windows 自动把两线程输入队列连在一起：
///   1) 任一侧短暂阻塞会互相卡住；
///   2) 若监控进程以管理员运行，UIPI 会阻止普通权限程序向任务栏发送输入。
/// 必须在 CreateWindowExW 后立刻调用 AttachThreadInput(..., FALSE) 断开绑定。
pub unsafe fn untie_thread_input(host: HWND) {
    let ours = GetCurrentThreadId();
    let theirs = GetWindowThreadProcessId(host, None);
    if theirs != 0 && theirs != ours {
        let _ = AttachThreadInput(ours, theirs, false);
    }
}

/// 保证 BarWindow 是 Shell_TrayWnd 的最顶层同级子窗口且已显示。
///
/// 对 WS_CHILD 调用 HWND_TOP 仅在父窗口（Shell_TrayWnd）的同级子窗口之间排序
/// （压在 DesktopWindowContentBridge / ReBarWindow32 之上），完全不触碰全局顶层 Z 序，
/// 因此绝不会盖住开始菜单、搜索、通知 Toast、IME、右键菜单或全屏应用。
pub unsafe fn ensure_bar_topmost_sibling(host: HWND, bar: HWND) {
    if host.0 == 0 || bar.0 == 0 {
        return;
    }
    let visible = IsWindowVisible(bar).as_bool();
    let on_top = GetWindow(host, GW_CHILD) == bar;
    if !visible || !on_top {
        let _ = SetWindowPos(
            bar,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// 切换 BarWindow 的 WS_EX_TRANSPARENT（跨线程鼠标穿透）。
///
/// 注意：HTTRANSPARENT 仅对同线程窗口生效；跨线程透传给 Explorer（自动隐藏收起
/// 停留在屏幕边缘 1~2px 时允许鼠标悬停唤出任务栏）必须使用 WS_EX_TRANSPARENT。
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

// ---------------------------------------------------------------------
//  共享工具函数
// ---------------------------------------------------------------------

pub fn find_taskbar_and_rect() -> Option<(HWND, RECT)> {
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

fn get_taskbar_edge(taskbar_hwnd: HWND, taskbar_rect: &RECT) -> u32 {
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
