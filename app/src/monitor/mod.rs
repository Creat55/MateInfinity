// =====================================================================
//  monitor/mod.rs
//  ---------------------------------------------------------------------
//  任务栏监控核心（由纯 Rust 宿主启动）。
//
//  双窗口子窗架构（彻底消除闪烁与 Z-order 错乱）：
//    1. ControlWindow（隐藏顶层 WS_POPUP，0×0，句柄存入 MONITOR_HWND）：
//       - 承接 TaskbarCreated / WM_SETTINGCHANGE / WM_DISPLAYCHANGE 等顶层广播
//         （经 ChangeWindowMessageFilterEx 放行，管理员权限下同样可收）；
//       - 宿主全局键盘钩子 / 剪贴板监听（input::install），Explorer 重启不断流；
//       - 宿主右键菜单 TrackPopupMenuEx（菜单天然位于 Shell_TrayWnd 之上）；
//       - 宿主 500ms 轻量看门狗定时器与 RenderScheduler 唤醒消息。
//    2. BarWindow（WS_CHILD | WS_CLIPSIBLINGS，WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY）：
//       - 直接挂载为 Shell_TrayWnd 的子窗口，创建后立即 AttachThreadInput(..., FALSE)
//         断开跨线程输入队列绑定；
//       - 不使用 WS_EX_TOPMOST，不与 Shell_TrayWnd 争夺全局置顶层：
//         * 全屏应用由 DWM 自动遮挡 Shell_TrayWnd 及其子窗；
//         * 开始菜单 / 通知 / IME / 右键菜单天然位于其上方；
//         * 自动隐藏任务栏随父窗口原生平滑滑入滑出，收起时切 WS_EX_TRANSPARENT 穿透；
//       - 仅在 D2D 绘制完成并经 UpdateLayeredWindow 原子提交位置+尺寸+像素之后，
//         按需把 BarWindow 置为 Shell_TrayWnd 同级最前子窗，零中间空白帧。
// =====================================================================

pub mod input;
pub mod plugin_manager;
pub mod taskbar;
pub mod trace;
pub mod wm;

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{save_settings_to_disk, MetricEnabledState};
use crate::error::AppError;
use crate::monitor::taskbar::engine::render::d2d::D2dRenderer;
use crate::monitor::taskbar::engine::render::Renderer;
use crate::monitor::taskbar::engine::scheduler::{self, RenderReason};
use crate::monitor::taskbar::engine::{Align, Tile, TileContent};
use crate::monitor::wm::*;
use crate::state::AppContext;

/// 轻量看门狗间隔（ms）：快路径仅校验宿主 HWND / rect / DPI 与同级 Z 序，不触发 UIA 或 D2D。
const WATCHDOG_INTERVAL_MS: u32 = 500;

/// 插件采集线程周期（ms）。
const UPDATE_INTERVAL_MS: u64 = 1000;

/// 全局存储 ControlWindow HWND，供 RenderScheduler / input / Tauri 命令线程 PostMessage 用。
/// ControlWindow 跨 Explorer 重启存活，外部调用方无需感知 BarWindow 的重建。
pub static MONITOR_HWND: AtomicIsize = AtomicIsize::new(0);

// =====================================================================
//  AppState（归属 ControlWindow）
// =====================================================================
struct AppState {
    hinstance: HINSTANCE,
    control_hwnd: HWND,
    /// 当前挂载在 Shell_TrayWnd 下的分层子窗口（Explorer 重启期间可能短暂为 None）。
    bar_hwnd: Option<HWND>,
    /// BarWindow 当前挂载的父任务栏窗口（Shell_TrayWnd）。
    attached_host: Option<HWND>,
    /// RegisterWindowMessageW("TaskbarCreated") 返回的动态消息号。
    taskbar_created_msg: u32,
    /// 后台 Win11 UIA + 注册表监听线程（退出时有序停止并 join）。
    parts_watcher: Option<taskbar::PartsWatcher>,

    monitor_data: Arc<Mutex<Vec<Tile>>>,
    renderer: D2dRenderer,
    running: Arc<AtomicBool>,
    geometry: taskbar::GeometryManager,
    last_data_fingerprint: Arc<Mutex<(usize, u64, u64, u64)>>,
    ctx: Arc<AppContext>,
    plugins: Arc<plugin_manager::PluginManager>,

    page_index: usize,
    last_page_count: usize,
    last_paging: Option<taskbar::engine::layout::PagingParams>,
    monitor_visible: bool,
    has_content: bool,
    wheel_accum: i32,
}

const MENU_SETTINGS: usize = 1;
const MENU_TOGGLE_BAR: usize = 2;
const MENU_QUIT: usize = 3;

unsafe fn get_control_state(control_hwnd: HWND) -> Option<&'static mut AppState> {
    if control_hwnd.0 == 0 || !IsWindow(control_hwnd).as_bool() {
        return None;
    }
    let ptr = GetWindowLongPtrW(control_hwnd, GWLP_USERDATA) as *mut AppState;
    if ptr.is_null() {
        None
    } else {
        Some(&mut *ptr)
    }
}

unsafe fn bar_owner_state(bar_hwnd: HWND) -> Option<(HWND, &'static mut AppState)> {
    let raw = GetWindowLongPtrW(bar_hwnd, GWLP_USERDATA);
    if raw == 0 {
        return None;
    }
    let control_hwnd = HWND(raw);
    let state = get_control_state(control_hwnd)?;
    Some((control_hwnd, state))
}

/// 当前是否允许接收鼠标：用户可见 + 有内容 + 子窗口可见。
unsafe fn mouse_hittable(state: &AppState, bar_hwnd: HWND) -> bool {
    state.monitor_visible && state.has_content && IsWindowVisible(bar_hwnd).as_bool()
}

unsafe fn point_in_client(hwnd: HWND, x: i32, y: i32) -> bool {
    let mut rc = RECT::default();
    if GetClientRect(hwnd, &mut rc).is_err() {
        return false;
    }
    x >= 0 && y >= 0 && x < rc.right && y < rc.bottom
}

unsafe fn screen_hit(state: &AppState, bar_hwnd: HWND, lparam: LPARAM) -> bool {
    if !mouse_hittable(state, bar_hwnd) {
        return false;
    }
    let mut pt = POINT { x: (lparam.0 as i16) as i32, y: ((lparam.0 >> 16) as i16) as i32 };
    if !ScreenToClient(bar_hwnd, &mut pt).as_bool() {
        return false;
    }
    point_in_client(bar_hwnd, pt.x, pt.y)
}

unsafe fn client_hit(state: &AppState, bar_hwnd: HWND, lparam: LPARAM) -> bool {
    if !mouse_hittable(state, bar_hwnd) {
        return false;
    }
    point_in_client(bar_hwnd, (lparam.0 as i16) as i32, ((lparam.0 >> 16) as i16) as i32)
}

/// 隐藏子窗口、开启跨线程穿透，并归还经典任务栏可能借用的按钮区宽度。
unsafe fn hide_bar(state: &mut AppState) {
    state.geometry.restore_classic();
    if let Some(bar) = state.bar_hwnd {
        if IsWindow(bar).as_bool() {
            taskbar::set_click_through(bar, true);
            if IsWindowVisible(bar).as_bool() {
                let _ = ShowWindow(bar, SW_HIDE);
            }
        }
    }
}

/// 销毁旧 BarWindow（若仍存活）、彻底归还经典任务栏空间并清空挂载状态。
unsafe fn detach_bar(state: &mut AppState) {
    state.geometry.clear_classic();
    if let Some(bar) = state.bar_hwnd.take() {
        if IsWindow(bar).as_bool() {
            let _ = DestroyWindow(bar);
        }
    }
    state.attached_host = None;
    state.renderer.set_hwnd(HWND(0));
    state.geometry.invalidate_cache();
}

/// 确保 BarWindow 已挂载到指定的 `taskbar_hwnd`（Shell_TrayWnd）。
///
/// 挂载为 `WS_CHILD | WS_CLIPSIBLINGS` + `WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY`，
/// 初始不带 `WS_VISIBLE`，并在创建后立刻断开跨线程输入队列绑定（AttachThreadInput FALSE）。
unsafe fn ensure_attached(state: &mut AppState, taskbar_hwnd: HWND) -> Option<HWND> {
    if taskbar_hwnd.0 == 0 || !IsWindow(taskbar_hwnd).as_bool() {
        return None;
    }
    if let Some(bar) = state.bar_hwnd {
        if state.attached_host == Some(taskbar_hwnd) && IsWindow(bar).as_bool() {
            return Some(bar);
        }
    }

    detach_bar(state);

    let bar = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY,
        taskbar::BAR_CLASS_NAME,
        w!("MateInfinity"),
        WS_CHILD | WS_CLIPSIBLINGS,
        0,
        0,
        1,
        1,
        taskbar_hwnd,
        None,
        state.hinstance,
        None,
    );
    if bar.0 == 0 {
        let err = GetLastError();
        eprintln!("[monitor] 创建任务栏子窗口 BarWindow 失败: win32_err={}", err.0);
        return None;
    }

    // 关键：立刻解除与 Explorer 任务栏线程的输入队列隐式绑定
    taskbar::untie_thread_input(taskbar_hwnd);

    SetWindowLongPtrW(bar, GWLP_USERDATA, state.control_hwnd.0 as isize);
    state.bar_hwnd = Some(bar);
    state.attached_host = Some(taskbar_hwnd);
    state.renderer.set_hwnd(bar);
    state.geometry.invalidate_cache();
    if let Some(ref watcher) = state.parts_watcher {
        watcher.set_target_host(taskbar_hwnd);
    }

    if trace::enabled() {
        trace::log_change(
            "attach",
            &format!("host={} bar={}", taskbar_hwnd.0, bar.0),
            &format!("attached WS_CHILD bar={} to host={}", bar.0, taskbar_hwnd.0),
        );
    }
    Some(bar)
}

/// 翻一页（delta = -1 上一页 / +1 下一页），夹紧后 render_only。
unsafe fn change_page(state: &mut AppState, delta: isize) {
    let max_page = state.last_page_count.saturating_sub(1);
    let target = (state.page_index as isize + delta).clamp(0, max_page as isize) as usize;
    if target == state.page_index {
        return;
    }
    state.page_index = target;
    let cells = state.monitor_data.lock().map(|d| d.clone()).unwrap_or_default();
    render_only(state, &cells, RenderReason::LayoutChanged);
}

/// 在顶层 ControlWindow 上弹出原生右键菜单。
///
/// 由于 BarWindow 是 Shell_TrayWnd 的非 TOPMOST 子窗，系统菜单（#32768）天然渲染在
/// 任务栏和监控条之上，不再需要任何轮询抬升线程、z_pause 或修改 BarWindow 样式。
unsafe fn show_context_menu(control_hwnd: HWND, state: &mut AppState) {
    use windows::core::HSTRING;

    let menu = match CreatePopupMenu() {
        Ok(m) => m,
        Err(_) => return,
    };

    let show_label = if state.monitor_visible {
        crate::t!("tray.hide_monitor")
    } else {
        crate::t!("tray.show_monitor")
    };
    let settings = HSTRING::from(crate::t!("tray.open_settings"));
    let toggle = HSTRING::from(show_label);
    let quit = HSTRING::from(crate::t!("tray.quit"));

    let _ = AppendMenuW(menu, MF_STRING, MENU_SETTINGS, &settings);
    let _ = AppendMenuW(menu, MF_STRING, MENU_TOGGLE_BAR, &toggle);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, &quit);

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);

    // 前台握手在隐藏的顶层 ControlWindow 上完成，点击菜单外部即可自然收起菜单，
    // 完全不改动 BarWindow 的样式或 Z 序。
    let prev_foreground = GetForegroundWindow();
    let _ = SetForegroundWindow(control_hwnd);

    let cmd = TrackPopupMenuEx(
        menu,
        (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_TOPALIGN).0,
        pt.x,
        pt.y,
        control_hwnd,
        None,
    )
    .0 as usize;

    let _ = PostMessageW(control_hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);

    if prev_foreground.0 != 0 && prev_foreground.0 != control_hwnd.0 && IsWindow(prev_foreground).as_bool() {
        let _ = SetForegroundWindow(prev_foreground);
    }

    match cmd {
        MENU_SETTINGS => state.ctx.request_show_settings(),
        MENU_TOGGLE_BAR => {
            state.monitor_visible = false;
            hide_bar(state);
        }
        MENU_QUIT => {
            state.ctx.request_quit();
        }
        _ => {}
    }
}

/// 重新定位并原子渲染。
unsafe fn reposition_and_render(state: &mut AppState, cells: &[Tile], reason: RenderReason) {
    plan_and_render(state, cells, reason, true);
}

/// 仅刷新内容（复用已有分页与位置；若宽度变化或尚未挂载则自动升级为重定位）。
unsafe fn render_only(state: &mut AppState, cells: &[Tile], reason: RenderReason) {
    plan_and_render(state, cells, reason, false);
}

/// 排版 + 原子绘制 + 上屏 + 同级置顶的唯一入口。
///
/// 严格顺序（彻底消除闪烁）：
///   1. 排版 layout → 计算目标父客户坐标与物理尺寸（纯计算，不提前 SetWindowPos / ShowWindow）
///   2. 若尺寸变化 → renderer.resize(w, h) 重建 DIB
///   3. renderer.render() → D2D 绘制到 DIB，再经 UpdateLayeredWindow(pptDst, psize) 原子提交位置/尺寸/像素
///   4. 上屏完成后 → 按需更新 WS_EX_TRANSPARENT（自动隐藏穿透）并 ensure_bar_topmost_sibling（同级置顶 + 显示）
unsafe fn plan_and_render(
    state: &mut AppState,
    cells: &[Tile],
    reason: RenderReason,
    reposition_requested: bool,
) {
    use taskbar::engine::layout::{layout, PagingParams};

    if !state.monitor_visible {
        hide_bar(state);
        trace::log_change("hide", "reason=user-hidden", "reason=user-hidden (托盘菜单关闭)");
        return;
    }

    let need_probe = reposition_requested || state.last_paging.is_none() || state.bar_hwnd.is_none();
    let mut metrics = if need_probe { state.geometry.paging_metrics() } else { None };

    let params = match &metrics {
        Some(m) => PagingParams {
            avail: m.avail(),
            cell_w: m.cell_w,
            gap: m.cell_gap,
            gutter: m.gutter,
            page_index: state.page_index,
        },
        None => match state.last_paging {
            Some(p) => PagingParams { page_index: state.page_index, ..p },
            None => PagingParams::unbounded(),
        },
    };

    let layout = layout(cells, &params);
    state.page_index = layout.page_index;
    state.last_page_count = layout.page_count;
    state.has_content = layout.page_cols > 0 && layout.window_width > 0;

    if trace::enabled() {
        let (zone, taskbar_desc) = match &metrics {
            Some(m) => (
                format!("[{},{}]", m.zone.left, m.zone.right),
                format!("taskbar={} hwnd={}", trace::rect_str(&m.taskbar_rect), m.taskbar_hwnd.0),
            ),
            None => ("<沿用上次参数>".to_string(), "taskbar=<未探测>".to_string()),
        };
        trace::log_change(
            "layout",
            &format!("avail={} cols={} pages={} w={}", params.avail, layout.page_cols, layout.page_count, layout.window_width),
            &format!(
                "mode={:?} avail={} page_cols={} pages={} window_width={} has_content={} zone={} {}",
                state.geometry.params().position_mode,
                params.avail,
                layout.page_cols,
                layout.page_count,
                layout.window_width,
                state.has_content,
                zone,
                taskbar_desc
            ),
        );
    }

    let need_reposition = reposition_requested
        || state.bar_hwnd.is_none()
        || state.geometry.last_window_width() != Some(layout.window_width);

    if need_reposition && metrics.is_none() {
        metrics = state.geometry.paging_metrics();
    }

    if let Some(m) = &metrics {
        state.last_paging = Some(PagingParams {
            avail: m.avail(),
            cell_w: m.cell_w,
            gap: m.cell_gap,
            gutter: m.gutter,
            page_index: layout.page_index,
        });
    } else if let Some(p) = state.last_paging.as_mut() {
        p.page_index = layout.page_index;
    }

    // 确定目标宿主与子窗口
    let (host, taskbar_rect, plan) = if need_reposition {
        match &metrics {
            Some(m) => {
                let Some(bar) = ensure_attached(state, m.taskbar_hwnd) else {
                    return;
                };
                let _ = bar;
                let plan = state.geometry.plan_placement(m, layout.window_width, state.renderer.size());
                (m.taskbar_hwnd, m.taskbar_rect, plan)
            }
            None => {
                if let Some(reason_str) = state.geometry.take_hide_reason() {
                    state.has_content = false;
                    hide_bar(state);
                    trace::log_change("hide", &format!("reason={}", reason_str), reason_str);
                    return;
                }
                // 瞬时探测失败：若已挂载且曾有可用区，沿用当前位置继续刷新内容；否则隐藏等待后台 PartsWatcher 通知。
                if let (Some(host), Some(bar)) = (state.attached_host, state.bar_hwnd) {
                    if IsWindow(host).as_bool() && IsWindow(bar).as_bool() && state.last_paging.is_some() {
                        let rect = state.geometry.last_taskbar_rect().unwrap_or_default();
                        (host, rect, None)
                    } else {
                        state.has_content = false;
                        hide_bar(state);
                        return;
                    }
                } else {
                    state.has_content = false;
                    hide_bar(state);
                    return;
                }
            }
        }
    } else {
        let Some(host) = state.attached_host.filter(|h| IsWindow(*h).as_bool()) else {
            return;
        };
        let rect = state.geometry.last_taskbar_rect().unwrap_or_default();
        (host, rect, None)
    };

    let Some(bar_hwnd) = state.bar_hwnd.filter(|b| IsWindow(*b).as_bool()) else {
        return;
    };

    // 无内容或可用区放不下时隐藏子窗口（不留下不可见但吃鼠标的区域）
    let paging_known = metrics.is_some() || state.last_paging.is_some();
    if layout.window_width <= 0 || !paging_known || (need_reposition && metrics.is_some() && plan.is_none()) {
        state.has_content = false;
        hide_bar(state);
        return;
    }

    // 1. 仅在尺寸实际变化时重建 DIB（与位置迟滞解耦，确保 DIB 尺寸与 layout 严格同步）
    if let Some(p) = plan {
        if p.size_changed {
            let _ = state.renderer.resize(p.width, p.height);
        }
        if p.moved_or_resized {
            state.renderer.set_position(p.client_x, p.client_y);
        } else {
            state.renderer.clear_pending_move();
        }
    } else {
        state.renderer.clear_pending_move();
    }

    // 2. 先完成 D2D 绘制，再通过 UpdateLayeredWindow 原子提交新像素（及新位置/尺寸）
    if let Err(e) = state.renderer.render(cells, &layout, reason) {
        eprintln!("[monitor] 渲染 BarWindow 失败: {e}");
        return;
    }

    // 3. 上屏之后：更新自动隐藏穿透状态 + 同级置顶与坐标尺寸双保险
    let expected = plan
        .map(|p| (p.client_x, p.client_y, p.width as i32, p.height as i32))
        .or_else(|| {
            state
                .geometry
                .last_client_rect()
                .map(|r| (r.left, r.top, r.right - r.left, r.bottom - r.top))
        });
    let tucked = taskbar::is_taskbar_tucked(host, &taskbar_rect);
    taskbar::set_click_through(bar_hwnd, tucked || !state.has_content);
    taskbar::ensure_bar_placed(host, bar_hwnd, expected);
}

/// 500ms 看门狗快路径：任务栏未替换、位置/DPI 未变化且非副屏离线回退时，仅确认同级 Z 序与
/// 自动隐藏穿透（零 UIA、零 D2D、零 UpdateLayeredWindow）；发现宿主切换、副屏恢复、
/// 分辨率/DPI 变动或尚未挂载时，触发完整 reposition_and_render。
unsafe fn watchdog_tick(state: &mut AppState) {
    if !state.monitor_visible {
        hide_bar(state);
        return;
    }

    let Some(target) = taskbar::find_taskbar_for_monitor(&state.geometry.params().target_monitor) else {
        // Explorer 正在重启中，任务栏暂不存在
        if state.bar_hwnd.is_some() {
            detach_bar(state);
        }
        return;
    };
    let taskbar_hwnd = target.hwnd;
    let taskbar_rect = target.rect;

    let host_ok = state.attached_host == Some(taskbar_hwnd)
        && state.bar_hwnd.is_some_and(|b| IsWindow(b).as_bool())
        && target.is_fallback == state.geometry.is_fallback_host();
    let rect_same = state
        .geometry
        .last_taskbar_rect()
        .is_some_and(|r| taskbar::geometry::rect_eq(&r, &taskbar_rect));
    let cur_dpi = taskbar::DpiScale::from_hwnd(Some(taskbar_hwnd)).raw_dpi();
    let dpi_same = cur_dpi == state.geometry.dpi().raw_dpi();

    if host_ok && rect_same && dpi_same && state.last_paging.is_some() {
        if let Some(bar) = state.bar_hwnd {
            if state.has_content {
                let expected = state
                    .geometry
                    .last_client_rect()
                    .map(|r| (r.left, r.top, r.right - r.left, r.bottom - r.top));
                let tucked = taskbar::is_taskbar_tucked(taskbar_hwnd, &taskbar_rect);
                taskbar::set_click_through(bar, tucked);
                taskbar::ensure_bar_placed(taskbar_hwnd, bar, expected);
            } else {
                hide_bar(state);
            }
        }
        return;
    }

    // 任务栏句柄变化 / 副屏回归 / 移动缩放 / DPI 变化 / 尚未完成首次挂载 → 执行一次完整重定位
    if !host_ok {
        state.geometry.reset_for_new_host();
        state.last_paging = None;
        taskbar::invalidate_uia_cache();
        if let Some(ref watcher) = state.parts_watcher {
            watcher.set_target_host(taskbar_hwnd);
            watcher.poke();
        }
    }
    let cells = state.monitor_data.lock().map(|d| d.clone()).unwrap_or_default();
    reposition_and_render(state, &cells, RenderReason::Timer);
}

// =====================================================================
//  暴露给宿主启动的任务栏监控初始化函数
// =====================================================================
pub fn init_taskbar_monitor(ctx: Arc<AppContext>, pm: Arc<plugin_manager::PluginManager>) -> Result<(), AppError> {
    trace::init();
    trace::set_trigger("init");

    let mut modified = false;
    {
        let mut metric_state = ctx.metric.lock().unwrap();
        for info in pm.plugin_infos() {
            let plugin_id = &info.id;
            for metric in &info.metrics {
                if plugin_manager::merge_metric_default(&mut metric_state.metrics, plugin_id, &metric.id, metric.enabled) {
                    modified = true;
                }
            }
        }
    }

    if modified {
        save_settings_to_disk(&ctx)?;
    }

    {
        let guard = ctx.metric.lock().unwrap();
        pm.apply_metric_state(&guard.metrics);
        pm.update_order(&guard.metrics);
    }

    {
        let guard = ctx.plugin_configs.lock().unwrap();
        pm.update_alignments(&guard);
    }

    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return Err(AppError::BusinessLogic(crate::t!("error.coinit", format!("0x{:08X}", hr.0 as u32))));
        }

        let hmodule = GetModuleHandleW(None)?;
        let hinstance = HINSTANCE(hmodule.0);

        let display_state = ctx.display.lock().unwrap().clone();

        taskbar::set_params(taskbar::TaskbarParams {
            window_height_offset: display_state.window_height_offset,
            window_x_offset: display_state.window_x_offset,
            window_y_offset: display_state.window_y_offset,
            tray_gap: 0,
            cell_width: display_state.cell_width as i32,
            cell_gap_x: display_state.cell_gap_x as i32,
            position_mode: taskbar::PositionMode::from_str(&display_state.position_mode),
            target_monitor: display_state.target_monitor.clone(),
        });

        // 构造初始占位 cells，供首帧排版使用
        let initial_cells = {
            let guard = ctx.metric.lock().unwrap();
            let mut cells: Vec<Tile> = Vec::new();
            for info in pm.plugin_infos() {
                if info.abi_version >= 3 {
                    continue;
                }
                let pid = info.id.as_str();
                let grid = pm.plugin_grid(pid).unwrap_or(monitor_plugin_abi::v2::GridRequest::CELL_2X2);
                for m in &info.metrics {
                    let key = MetricEnabledState::to_metric_key(pid, m.id.as_str());
                    if guard.metrics.get(&key).copied().unwrap_or(false) {
                        if info.abi_version >= 2 {
                            cells.push(Tile::v2(Vec::new(), grid, Align::default(), 0));
                        } else {
                            cells.push(Tile::v1("", 0.0, 0, "", 0));
                        }
                    }
                }
            }
            cells
        };

        // 注册 ControlWindow 与 BarWindow 两个窗口类
        taskbar::register_window_classes(hinstance);

        // 创建隐藏顶层 ControlWindow（0×0，永不显示，跨 Explorer 重启存活）。
        // 不设 WS_EX_NOACTIVATE：窗口永不显示，仅在右键菜单 TrackPopupMenuEx 时显式
        // SetForegroundWindow 握手，确保点击菜单外部可靠收起菜单。
        let control_hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            taskbar::CONTROL_CLASS_NAME,
            w!("MateInfinityControl"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        );
        if control_hwnd.0 == 0 {
            return Err(AppError::BusinessLogic(crate::t!("error.create_window")));
        }

        // 注册并放行 TaskbarCreated / WM_SETTINGCHANGE / WM_DISPLAYCHANGE（确保提权运行时也能收到 Explorer 重启广播）
        let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        for msg in [taskbar_created_msg, WM_SETTINGCHANGE, WM_DISPLAYCHANGE] {
            if msg != 0 {
                let _ = ChangeWindowMessageFilterEx(control_hwnd, msg, MSGFLT_ALLOW, None);
            }
        }

        // 全局 MONITOR_HWND 始终指向 ControlWindow
        MONITOR_HWND.store(control_hwnd.0 as isize, Ordering::Relaxed);

        let monitor_data: Arc<Mutex<Vec<Tile>>> = Arc::new(Mutex::new(initial_cells.clone()));
        let running = Arc::new(AtomicBool::new(true));
        let geometry = taskbar::GeometryManager::new(taskbar::current_params());
        let renderer = D2dRenderer::new(HWND(0), display_state)?;

        scheduler::init_scheduler();
        let last_data_fingerprint = Arc::new(Mutex::new((0, 0, 0, 0)));

        // 启动后台 Win11 UIA + 注册表监听线程（零主线程阻塞、零全桌面 WinEvent 风暴）
        let parts_watcher = taskbar::PartsWatcher::start(control_hwnd);

        let app_state = Box::new(AppState {
            hinstance,
            control_hwnd,
            bar_hwnd: None,
            attached_host: None,
            taskbar_created_msg,
            parts_watcher,
            monitor_data: monitor_data.clone(),
            renderer,
            running: running.clone(),
            geometry,
            last_data_fingerprint: last_data_fingerprint.clone(),
            ctx: ctx.clone(),
            plugins: pm.clone(),
            page_index: 0,
            last_page_count: 1,
            last_paging: None,
            monitor_visible: true,
            has_content: !initial_cells.is_empty(),
            wheel_accum: 0,
        });
        SetWindowLongPtrW(control_hwnd, GWLP_USERDATA, Box::into_raw(app_state) as isize);

        // 注册原生系统托盘图标（复用 ControlWindow 消息循环，Explorer 重启自动恢复）
        crate::tray::add_tray_icon(control_hwnd, hinstance);

        // 首次尝试挂载到 Shell_TrayWnd（若 Win11 UIA 首帧尚未返回，PartsWatcher 会在几毫秒后投递 WM_TASKBAR_PARTS_CHANGED）
        if let Some(state) = get_control_state(control_hwnd) {
            reposition_and_render(state, &initial_cells, RenderReason::LayoutChanged);
        }

        // ---- 启动数据采集线程 ----
        let monitor_data_bg = monitor_data.clone();
        let running_bg = running.clone();
        let pm_bg = pm.clone();
        let last_fp_bg = last_data_fingerprint.clone();

        std::thread::spawn(move || {
            let interval = Duration::from_millis(UPDATE_INTERVAL_MS);
            let mut next_tick = Instant::now();

            while running_bg.load(Ordering::Relaxed) {
                let cells = pm_bg.fetch_tiles();
                let fp = data_fingerprint(&cells);
                let (changed, layout_changed) = {
                    let mut last = last_fp_bg.lock().unwrap();
                    if *last != fp {
                        let prev_len = last.0;
                        *last = fp;
                        (true, prev_len != fp.0)
                    } else {
                        (false, false)
                    }
                };
                {
                    let mut data_guard = monitor_data_bg.lock().unwrap();
                    *data_guard = cells;
                }
                if changed {
                    if let Some(s) = scheduler::scheduler() {
                        if layout_changed {
                            s.mark_layout_dirty();
                        } else {
                            s.mark_dirty();
                        }
                    }
                }

                next_tick += interval;
                let now = Instant::now();
                if next_tick > now {
                    std::thread::sleep(next_tick - now);
                } else {
                    next_tick = now;
                }
            }
        });

        // ---- 500ms 轻量看门狗定时器（快路径零重绘）----
        SetTimer(control_hwnd, WM_REPOSITION_TIMER, WATCHDOG_INTERVAL_MS, None);

        // ---- 安装 v3 输入事件管道在 ControlWindow 上（跨 Explorer 重启不断流）----
        let (kb_ok, cb_ok, input_errors) = input::install(control_hwnd, pm.declares_keyboard(), pm.declares_clipboard());
        if kb_ok {
            eprintln!("[v3] 全局键盘钩子已安装");
        }
        if cb_ok {
            eprintln!("[v3] 剪贴板格式监听器已注册");
        }
        for error in input_errors {
            pm.report_error(error);
        }
        input::refresh_keyboard(pm.collect_keyboard_hooks());
        input::refresh_clipboard(pm.collect_clipboard_hooks());

        // ---- 消息循环（本线程独占）----
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

// =====================================================================
//  ControlWindow 窗口过程（顶层隐藏控制窗：系统广播 / 调度 / 定时器 / 输入）
// =====================================================================
pub unsafe extern "system" fn control_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(state) = get_control_state(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };

    // Explorer 重启广播（动态消息号，无法写入 match 常量分支）
    if state.taskbar_created_msg != 0 && msg == state.taskbar_created_msg {
        trace::set_trigger("msg:taskbar-created");
        crate::tray::add_tray_icon(hwnd, state.hinstance);
        detach_bar(state);
        state.geometry.reset_for_new_host();
        state.last_paging = None;
        taskbar::invalidate_uia_cache();
        if let Some(ref watcher) = state.parts_watcher {
            watcher.poke();
        }
        let cells = state.monitor_data.lock().map(|d| d.clone()).unwrap_or_default();
        reposition_and_render(state, &cells, RenderReason::LayoutChanged);
        return LRESULT(0);
    }

    match msg {
        WM_TRAY_ICON => {
            let ctx = state.ctx.clone();
            crate::tray::handle_tray_message(hwnd, lparam, &ctx, || {
                request_show_monitor();
            });
            LRESULT(0)
        }
        WM_TRAY_REFRESH => {
            crate::tray::update_tray_tooltip(hwnd);
            LRESULT(0)
        }
        WM_SHOW_MONITOR => {
            trace::set_trigger("msg:show-monitor");
            state.monitor_visible = true;
            state.geometry.invalidate_cache();
            let cells = state.monitor_data.lock().map(|d| d.clone()).unwrap_or_default();
            reposition_and_render(state, &cells, RenderReason::LayoutChanged);
            LRESULT(0)
        }
        WM_ENSURE_KEYBOARD_HOOK => {
            trace::set_trigger("msg:ensure-keyboard-hook");
            let (ok, errors) = input::ensure_keyboard_hook();
            if ok {
                eprintln!("[v3] 全局键盘钩子已补装（插件运行期加载）");
            }
            for error in errors {
                state.plugins.report_error(error);
            }
            LRESULT(0)
        }
        WM_DISPLAY_CHANGED => {
            trace::set_trigger("cmd:display-changed");
            let new_display = state.ctx.display.lock().map(|g| g.clone()).unwrap_or_default();
            state.renderer.set_display(new_display);
            state.geometry.sync_from_global();
            let cells = state.monitor_data.lock().map(|d| d.clone()).unwrap_or_default();
            reposition_and_render(state, &cells, RenderReason::LayoutChanged);
            LRESULT(0)
        }
        WM_TASKBAR_PARTS_CHANGED => {
            trace::set_trigger("parts:changed");
            state.last_paging = None;
            let cells = state.monitor_data.lock().map(|d| d.clone()).unwrap_or_default();
            reposition_and_render(state, &cells, RenderReason::LayoutChanged);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == WM_REPOSITION_TIMER {
                trace::set_trigger("timer:watchdog");
                watchdog_tick(state);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            trace::set_trigger("msg:display-change");
            state.geometry.on_settings_changed();
            state.last_paging = None;
            taskbar::invalidate_uia_cache();
            if let Some(ref watcher) = state.parts_watcher {
                watcher.poke();
            }
            let cells = state.monitor_data.lock().map(|d| d.clone()).unwrap_or_default();
            reposition_and_render(state, &cells, RenderReason::LayoutChanged);
            LRESULT(0)
        }
        WM_WININICHANGE => {
            let _ = DefWindowProcW(hwnd, msg, wparam, lparam);
            trace::set_trigger("msg:settings-change");
            state.renderer.refresh_theme();
            state.geometry.on_settings_changed();
            state.last_paging = None;
            if let Some(ref watcher) = state.parts_watcher {
                watcher.poke();
            }
            let cells = state.monitor_data.lock().map(|d| d.clone()).unwrap_or_default();
            reposition_and_render(state, &cells, RenderReason::LayoutChanged);
            LRESULT(0)
        }
        WM_CLIPBOARDUPDATE => {
            input::dispatch_clipboard_event();
            LRESULT(0)
        }
        WM_HOST_COMMAND_WAKE => {
            trace::set_trigger("scheduler:wake");
            if let Some(reason) = scheduler::scheduler().and_then(|s| s.consume()) {
                match reason {
                    RenderReason::LayoutChanged => {
                        let cells = match state.plugins.try_fetch_tiles() {
                            Some(cells) => {
                                let fp = data_fingerprint(&cells);
                                { *state.monitor_data.lock().unwrap() = cells.clone(); }
                                { *state.last_data_fingerprint.lock().unwrap() = fp; }
                                cells
                            }
                            None => state.monitor_data.lock().map(|d| d.clone()).unwrap_or_default(),
                        };
                        reposition_and_render(state, &cells, RenderReason::LayoutChanged);
                    }
                    _ => {
                        let cells = state.monitor_data.lock().map(|d| d.clone()).unwrap_or_default();
                        render_only(state, &cells, reason);
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            crate::tray::remove_tray_icon(hwnd);
            input::uninstall(hwnd);
            if let Some(mut watcher) = state.parts_watcher.take() {
                watcher.stop();
            }
            detach_bar(state);
            state.running.store(false, Ordering::Relaxed);
            MONITOR_HWND.store(0, Ordering::Relaxed);
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
            if !ptr.is_null() {
                drop(Box::from_raw(ptr));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// =====================================================================
//  BarWindow 窗口过程（Shell_TrayWnd 分层子窗：仅指针交互与安全清理）
// =====================================================================
pub unsafe extern "system" fn bar_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            // 分层窗口由 UpdateLayeredWindow 原子上屏，WM_PAINT 仅确认有效区，不做冗余渲染。
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_NCHITTEST => {
            if let Some((_, state)) = bar_owner_state(hwnd) {
                if screen_hit(state, hwnd, lparam) {
                    return LRESULT(HTCLIENT as isize);
                }
            }
            LRESULT(HTTRANSPARENT as isize)
        }
        WM_SETCURSOR => {
            if (lparam.0 as u32 & 0xFFFF) == HTCLIENT as u32 {
                let _ = SetCursor(LoadCursorW(None, IDC_ARROW).unwrap_or_default());
                LRESULT(1)
            } else {
                LRESULT(0)
            }
        }
        WM_LBUTTONUP => {
            if let Some((_, state)) = bar_owner_state(hwnd) {
                if client_hit(state, hwnd, lparam) && state.last_page_count > 1 {
                    let gutter = state.last_paging.map(|p| p.gutter).unwrap_or(0);
                    if gutter > 0 {
                        let pt = POINT { x: (lparam.0 as i16) as i32, y: ((lparam.0 >> 16) as i16) as i32 };
                        let mut rc = RECT::default();
                        let _ = GetClientRect(hwnd, &mut rc);
                        if pt.x < gutter {
                            change_page(state, -1);
                        } else if pt.x >= rc.right - gutter {
                            change_page(state, 1);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Some((control_hwnd, state)) = bar_owner_state(hwnd) {
                if client_hit(state, hwnd, lparam) {
                    show_context_menu(control_hwnd, state);
                }
            }
            LRESULT(0)
        }
        // 显式吞掉双击与 WM_CONTEXTMENU：避免 DefWindowProcW 把它们冒泡给父窗口 Shell_TrayWnd，
        // 触发 Windows 任务栏自身的右键菜单或双击交互。
        WM_CONTEXTMENU | WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK => LRESULT(0),
        WM_MOUSEWHEEL => {
            if let Some((_, state)) = bar_owner_state(hwnd) {
                if !state.monitor_visible || !state.has_content || state.last_page_count <= 1 {
                    state.wheel_accum = 0;
                    return LRESULT(0);
                }
                let delta = ((wparam.0 >> 16) as i16) as i32;
                state.wheel_accum += delta;
                while state.wheel_accum >= 120 {
                    state.wheel_accum -= 120;
                    change_page(state, -1);
                }
                while state.wheel_accum <= -120 {
                    state.wheel_accum += 120;
                    change_page(state, 1);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // Explorer 崩溃/重启销毁 Shell_TrayWnd 时会连带销毁其子窗 BarWindow：
            // 这里只清空 bar_hwnd 指针，绝不 PostQuitMessage，ControlWindow 会继续存活并在
            // 收到 TaskbarCreated 或下一次看门狗时重新挂载到新 Shell_TrayWnd。
            if let Some((_, state)) = bar_owner_state(hwnd) {
                if state.bar_hwnd == Some(hwnd) {
                    state.bar_hwnd = None;
                    state.attached_host = None;
                    state.renderer.set_hwnd(HWND(0));
                }
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 计算数据指纹：用于判断数据是否真的变化，避免无意义重绘。
fn data_fingerprint(cells: &[Tile]) -> (usize, u64, u64, u64) {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let len = cells.len();
    let mut hasher = DefaultHasher::new();
    let mut level_sum: u64 = 0;
    let mut last_val_bits: u64 = 0;
    for cell in cells {
        match &cell.content {
            TileContent::V1Text { label, value, decimals, unit, level } => {
                label.hash(&mut hasher);
                value.to_bits().hash(&mut hasher);
                decimals.hash(&mut hasher);
                unit.hash(&mut hasher);
                hasher.write_u8(0);
                level_sum += *level as u64;
                last_val_bits = value.to_bits();
            }
            TileContent::V2Text { cells, align, level } => {
                cells.hash(&mut hasher);
                align.hash(&mut hasher);
                hasher.write_u8(0);
                level_sum += *level as u64;
            }
            TileContent::V3Custom { .. } => {
                hasher.write_u8(0);
            }
        }
    }
    let text_hash = hasher.finish();
    (len, text_hash, level_sum, last_val_bits)
}

/// 托盘「显示监控条」：向 ControlWindow 投递恢复消息（线程安全、无阻塞）。
pub fn request_show_monitor() {
    let monitor_hwnd = HWND(MONITOR_HWND.load(Ordering::Relaxed));
    if monitor_hwnd.0 != 0 {
        unsafe {
            let _ = PostMessageW(monitor_hwnd, WM_SHOW_MONITOR, WPARAM(0), LPARAM(0));
        }
    }
}
