// =====================================================================
//  taskbar/positioning/parts.rs
//  ---------------------------------------------------------------------
//  Win11 任务栏控件边界的后台异步探测线程（UIA RawView + 注册表监听）。
//
//  设计要点：
//    1. 独立后台线程持有 CUIAutomation8（IUIAutomation2，1000ms 超时），
//       通过 IUIAutomationCacheRequest + RawViewCondition 查 DesktopWindowContentBridge
//       子树（Win11 的 TaskbarFrameRepeater 不在默认 ControlView 中）；
//    2. 仅以 DesktopWindowContentBridge 是否存在作为原生 Win11 分水岭——
//       原生 Win11 仍保留了遗留的 ReBarWindow32/MSTaskSwWClass 子窗，绝不能被其误导而跳过 UIA；
//    3. 通过 RawViewWalker 剔除 TaskbarFrameRepeater 内部的 WidgetsButton，
//       准确区分应用图标簇与小组件按钮；
//    4. 同步通过 RegNotifyChangeKeyValue 监听 TaskbarAl / TaskbarDa 注册表变化，
//       并联合组策略 AllowNewsAndInterests 与 WebExperience 包存在性判断小组件开关；
//    5. 支持主屏 Shell_TrayWnd 与副屏 Shell_SecondaryTrayWnd（由宿主通过 set_target_host 更新），
//       仅在快照真正变化时 PostMessage(WM_TASKBAR_PARTS_CHANGED)。
// =====================================================================

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;

use windows::core::{w, BSTR, PCWSTR, VARIANT};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationCondition,
    IUIAutomationElement, IUIAutomationTreeWalker, TreeScope, TreeScope_Children,
    TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_ClassNamePropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::monitor::wm::WM_TASKBAR_PARTS_CHANGED;

/// UIA 轮询周期（ms）：仅对已缓存元素调 CurrentBoundingRectangle，耗时 < 1ms。
const POLL_INTERVAL_MS: u32 = 1000;
/// UIA 超时上限（ms）：防止 Explorer 瞬时无响应拖死探测线程。
const UIA_TIMEOUT_MS: u32 = 1000;
/// 每隔多少轮强制重新搜索一次元素句柄（覆盖动态新增/销毁的按钮，如 Widgets 开关）。
const RESEARCH_EVERY_TICKS: u32 = 30;

/// Win11 任务栏控件的屏幕坐标快照。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaskbarParts {
    /// Start / Search / TaskbarFrameRepeater（剔除 Widgets 后）中最左端元素的左沿（屏幕坐标）。
    pub icons_left: Option<i32>,
    /// 应用图标区右沿（剔除 Widgets 后的 TaskbarFrameRepeater.right，回退 TaskbarFrame.right）。
    pub icons_right: Option<i32>,
    /// 图标条顶边（屏幕坐标）。
    pub frame_top: i32,
    /// 图标条底边（屏幕坐标）。
    pub frame_bottom: i32,
    /// Widgets 按钮屏幕矩形（居中时在任务栏最左，左对齐时在托盘左侧）。
    pub widgets_rect: Option<RECT>,
    /// 系统托盘区左沿（来自 UIA SystemTrayIcon / NotifyItemIcon）。
    pub tray_left: Option<i32>,
    /// 注册表 TaskbarAl：Some(true)=居中，Some(false)=左对齐。
    pub centered: Option<bool>,
    /// 系统设置 + 组策略 + 包安装综合判定：主任务栏是否开启了小组件按钮。
    pub widgets_enabled: bool,
}

impl TaskbarParts {
    /// 组装为供可用区推导使用的图标区 RECT（需同时具备有效左右沿）。
    pub fn icons_rect(&self) -> Option<RECT> {
        let left = self.icons_left?;
        let right = self.icons_right?;
        if right <= left {
            return None;
        }
        Some(RECT {
            left,
            top: self.frame_top,
            right,
            bottom: self.frame_bottom,
        })
    }
}

/// 全局最新快照：(taskbar_hwnd.0, TaskbarParts)。
/// monitor 线程只做 O(1) 读锁，永不阻塞在 UIA 上。
static LATEST_PARTS: Mutex<Option<(isize, TaskbarParts)>> = Mutex::new(None);

/// 读取最新后台探测到的 Win11 任务栏控件快照（仅当句柄匹配时返回）。
pub fn latest_parts(taskbar_hwnd: HWND) -> Option<TaskbarParts> {
    let guard = LATEST_PARTS.lock().unwrap_or_else(|e| e.into_inner());
    match *guard {
        Some((h, parts)) if h == taskbar_hwnd.0 => Some(parts),
        _ => None,
    }
}

/// 清空后台快照（如 Explorer 重启或显示器切换后主动重查）。
pub fn clear_latest_parts() {
    if let Ok(mut guard) = LATEST_PARTS.lock() {
        *guard = None;
    }
}

/// 持有 Win32 事件句柄的 Send 封装（用于跨线程唤醒/停止后台线程）。
struct SyncEvent(HANDLE);
unsafe impl Send for SyncEvent {}
unsafe impl Sync for SyncEvent {}

impl SyncEvent {
    fn new(manual_reset: bool) -> Option<Self> {
        let h = unsafe { CreateEventW(None, manual_reset, false, None).ok()? };
        Some(Self(h))
    }

    fn signal(&self) {
        unsafe {
            let _ = SetEvent(self.0);
        }
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for SyncEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// 后台 Win11 UIA + 注册表监听器。由 ControlWindow 持有并在退出时有序停止。
pub struct PartsWatcher {
    stop: Arc<AtomicBool>,
    research: Arc<AtomicBool>,
    target_host: Arc<AtomicIsize>,
    wake_event: Arc<SyncEvent>,
    join: Option<JoinHandle<()>>,
}

impl PartsWatcher {
    /// 启动后台监听线程。边界实际变化时会向 `notify_hwnd` 投递 `WM_TASKBAR_PARTS_CHANGED`。
    pub fn start(notify_hwnd: HWND) -> Option<Self> {
        let wake_event = Arc::new(SyncEvent::new(false)?);
        let stop = Arc::new(AtomicBool::new(false));
        let research = Arc::new(AtomicBool::new(true));
        let target_host = Arc::new(AtomicIsize::new(0));

        let notify_raw = notify_hwnd.0;
        let stop_bg = stop.clone();
        let research_bg = research.clone();
        let target_bg = target_host.clone();
        let wake_bg = wake_event.clone();

        let handle = std::thread::Builder::new()
            .name("mate-taskbar-parts".to_string())
            .spawn(move || worker_main(HWND(notify_raw), stop_bg, research_bg, target_bg, wake_bg))
            .ok()?;

        Some(Self {
            stop,
            research,
            target_host,
            wake_event,
            join: Some(handle),
        })
    }

    /// 指定当前监控的目标任务栏句柄（主屏 Shell_TrayWnd 或副屏 Shell_SecondaryTrayWnd）。
    /// 句柄变化时立即唤醒后台线程重新搜索。
    pub fn set_target_host(&self, host: HWND) {
        let prev = self.target_host.swap(host.0, Ordering::AcqRel);
        if prev != host.0 {
            self.research.store(true, Ordering::Release);
            self.wake_event.signal();
        }
    }

    /// 主动唤醒后台线程立即重新搜索元素并探测（用于 TaskbarCreated / DISPLAYCHANGE / SETTINGCHANGE）。
    pub fn poke(&self) {
        self.research.store(true, Ordering::Release);
        self.wake_event.signal();
    }

    /// 有序停止后台线程并等待其退出。
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.wake_event.signal();
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PartsWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 预构建的 UIA 原始视图查询上下文（仅初始化一次）。
///
/// 关键：Win11 的 `TaskbarFrameRepeater` 不属于 UIA 默认的 ControlView，
/// 必须使用 `RawViewCondition` 配合 `FindFirstBuildCache` 才能命中。
struct UiaQuery {
    uia: IUIAutomation2,
    raw_cache: IUIAutomationCacheRequest,
    raw_walker: IUIAutomationTreeWalker,
    cond_repeater: IUIAutomationCondition,
    cond_frame: IUIAutomationCondition,
    cond_start: IUIAutomationCondition,
    cond_search: IUIAutomationCondition,
    cond_widgets: IUIAutomationCondition,
    cond_input_site: IUIAutomationCondition,
    cond_tray: IUIAutomationCondition,
}

impl UiaQuery {
    unsafe fn new() -> Option<Self> {
        let uia: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = uia.SetConnectionTimeout(UIA_TIMEOUT_MS);
        let _ = uia.SetTransactionTimeout(UIA_TIMEOUT_MS);

        let raw_cache = uia.CreateCacheRequest().ok()?;
        raw_cache.SetTreeFilter(&uia.RawViewCondition().ok()?).ok()?;
        let raw_walker = uia.RawViewWalker().ok()?;

        let by_id = |id: &str| {
            let var = VARIANT::from(BSTR::from(id));
            uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &var)
        };
        let cond_repeater = by_id("TaskbarFrameRepeater").ok()?;
        let cond_frame = by_id("TaskbarFrame").ok()?;
        let cond_start = by_id("StartButton").ok()?;
        let cond_search = by_id("SearchButton").ok()?;
        let cond_widgets = by_id("WidgetsButton").ok()?;
        let cond_input_site = uia
            .CreatePropertyCondition(
                UIA_ClassNamePropertyId,
                &VARIANT::from(BSTR::from("Windows.UI.Input.InputSite.WindowClass")),
            )
            .ok()?;
        let cond_tray = uia
            .CreateOrCondition(&by_id("SystemTrayIcon").ok()?, &by_id("NotifyItemIcon").ok()?)
            .ok()?;

        Some(Self {
            uia,
            raw_cache,
            raw_walker,
            cond_repeater,
            cond_frame,
            cond_start,
            cond_search,
            cond_widgets,
            cond_input_site,
            cond_tray,
        })
    }

    unsafe fn find_first(
        &self,
        within: &IUIAutomationElement,
        scope: TreeScope,
        cond: &IUIAutomationCondition,
    ) -> Option<IUIAutomationElement> {
        within.FindFirstBuildCache(scope, cond, &self.raw_cache).ok()
    }
}

/// 缓存的 UIA 元素句柄，避免每秒重复遍历整棵 UIA 树。
#[derive(Default)]
struct CachedElements {
    host: isize,
    bridge: isize,
    input_site: Option<IUIAutomationElement>,
    repeater: Option<IUIAutomationElement>,
    frame: Option<IUIAutomationElement>,
    start: Option<IUIAutomationElement>,
    search: Option<IUIAutomationElement>,
    widgets: Option<IUIAutomationElement>,
    tray: Option<IUIAutomationElement>,
}

impl CachedElements {
    fn clear(&mut self) {
        self.host = 0;
        self.bridge = 0;
        self.input_site = None;
        self.repeater = None;
        self.frame = None;
        self.start = None;
        self.search = None;
        self.widgets = None;
        self.tray = None;
    }
}

/// 后台线程主循环：COM 初始化 → 注册表监听 → 定时/事件驱动探测。
fn worker_main(
    notify_hwnd: HWND,
    stop: Arc<AtomicBool>,
    research: Arc<AtomicBool>,
    target_host: Arc<AtomicIsize>,
    wake_event: Arc<SyncEvent>,
) {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let com_inited = hr.is_ok();

        let uia = UiaQuery::new();

        // 打开注册表键并注册异步变更事件（监听 TaskbarAl / TaskbarDa 变化）
        let mut reg_key = HKEY::default();
        let reg_open_ok = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            0,
            KEY_NOTIFY | KEY_READ,
            &mut reg_key,
        ) == ERROR_SUCCESS;

        let reg_event = if reg_open_ok { SyncEvent::new(false) } else { None };
        let mut reg_armed = false;
        if let Some(ref ev) = reg_event {
            reg_armed = arm_registry_watch(reg_key, ev.raw());
        }

        let mut cache = CachedElements::default();
        let mut last_published: Option<(isize, TaskbarParts)> = None;
        let mut ticks: u32 = 0;

        while !stop.load(Ordering::Acquire) {
            let force_research = research.swap(false, Ordering::AcqRel) || ticks % RESEARCH_EVERY_TICKS == 0;
            ticks = ticks.wrapping_add(1);

            let desired = HWND(target_host.load(Ordering::Acquire));
            let taskbar_hwnd = if desired.0 != 0 && IsWindow(desired).as_bool() {
                desired
            } else {
                FindWindowW(w!("Shell_TrayWnd"), None)
            };

            if taskbar_hwnd.0 != 0 {
                // 关键分水岭：仅以 DesktopWindowContentBridge 是否存在判定原生 Win11 任务栏！
                // 原生 Win11 仍保留了遗留的 ReBarWindow32/MSTaskSwWClass，不可用它们跳过 UIA。
                let bridge = find_content_bridge(taskbar_hwnd);
                let mut parts = TaskbarParts {
                    centered: read_taskbar_al_registry().map(|v| v != 0),
                    widgets_enabled: widgets_shown(),
                    ..Default::default()
                };

                if bridge.0 != 0 {
                    if let Some(ref u) = uia {
                        if let Some(uia_parts) = probe_win11_uia(u, taskbar_hwnd, bridge, &mut cache, force_research) {
                            parts.icons_left = uia_parts.icons_left;
                            parts.icons_right = uia_parts.icons_right;
                            parts.frame_top = uia_parts.frame_top;
                            parts.frame_bottom = uia_parts.frame_bottom;
                            parts.widgets_rect = uia_parts.widgets_rect;
                            parts.tray_left = uia_parts.tray_left;
                        }
                    }
                } else {
                    cache.clear();
                }

                let current = (taskbar_hwnd.0, parts);
                if last_published != Some(current) {
                    last_published = Some(current);
                    if let Ok(mut guard) = LATEST_PARTS.lock() {
                        *guard = Some(current);
                    }
                    if notify_hwnd.0 != 0 && IsWindow(notify_hwnd).as_bool() {
                        let _ = PostMessageW(notify_hwnd, WM_TASKBAR_PARTS_CHANGED, WPARAM(0), LPARAM(0));
                    }
                }
            } else {
                cache.clear();
            }

            if stop.load(Ordering::Acquire) {
                break;
            }

            // 等待：唤醒事件（stop/poke/target 变更）或注册表事件或 1000ms 超时
            if let Some(ref ev) = reg_event {
                if !reg_armed {
                    reg_armed = arm_registry_watch(reg_key, ev.raw());
                }
                let handles = [wake_event.raw(), ev.raw()];
                let wait = WaitForMultipleObjects(&handles, false, POLL_INTERVAL_MS);
                if wait == WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
                    // 注册表变更：先重新武装监听（避免漏掉读值期间的二次修改），再强制下一轮重搜 UIA
                    reg_armed = arm_registry_watch(reg_key, ev.raw());
                    research.store(true, Ordering::Release);
                }
            } else {
                let handles = [wake_event.raw()];
                let _ = WaitForMultipleObjects(&handles, false, POLL_INTERVAL_MS);
            }
        }

        cache.clear();
        drop(uia);
        if reg_open_ok && !reg_key.is_invalid() {
            let _ = RegCloseKey(reg_key);
        }
        if com_inited {
            CoUninitialize();
        }
    }
}

unsafe fn arm_registry_watch(key: HKEY, event: HANDLE) -> bool {
    RegNotifyChangeKeyValue(key, false, REG_NOTIFY_CHANGE_LAST_SET, event, true) == ERROR_SUCCESS
}

/// 查找 Win11 XAML 内容桥接子窗口（主屏与副屏原生 Win11 任务栏均有此窗口）。
pub fn find_content_bridge(taskbar_hwnd: HWND) -> HWND {
    unsafe {
        FindWindowExW(
            taskbar_hwnd,
            None,
            w!("Windows.UI.Composition.DesktopWindowContentBridge"),
            None,
        )
    }
}

/// 探测 Win11 DesktopWindowContentBridge 内的 UIA 控件边界。
unsafe fn probe_win11_uia(
    query: &UiaQuery,
    taskbar_hwnd: HWND,
    bridge: HWND,
    cache: &mut CachedElements,
    force_research: bool,
) -> Option<TaskbarParts> {
    let need_search = force_research
        || cache.host != taskbar_hwnd.0
        || cache.bridge != bridge.0
        || (cache.repeater.is_none() && cache.frame.is_none())
        || (cache.start.is_none() && cache.search.is_none());

    if need_search {
        refresh_elements(query, taskbar_hwnd, bridge, cache);
    }

    let mut read_failed = false;

    let repeater_rc = read_element_rect(&cache.repeater, &mut read_failed);
    let frame_rc = read_element_rect(&cache.frame, &mut read_failed);
    let start_rc = read_element_rect(&cache.start, &mut read_failed);
    let search_rc = read_element_rect(&cache.search, &mut read_failed);
    let widgets_rc = read_element_rect(&cache.widgets, &mut read_failed);
    let tray_rc = read_element_rect(&cache.tray, &mut read_failed);

    let buttons = scan_repeater_buttons(query, cache.repeater.as_ref(), repeater_rc, widgets_rc, tray_rc);
    // 若 repeater 自身已包含 SystemTrayIcon（Win11 24H2/25H2），同时提取精确 tray_left
    let (buttons_rc, scanned_tray, scanned_widgets) = buttons;
    let final_tray = tray_rc.or(scanned_tray);
    let final_widgets = widgets_rc.or(scanned_widgets);

    // 任意已缓存句柄失效（Explorer 重建了 XAML 元素）：当轮立即重搜一次
    if read_failed && !need_search {
        refresh_elements(query, taskbar_hwnd, bridge, cache);
        let mut ignored = false;
        let rep = read_element_rect(&cache.repeater, &mut ignored);
        let frm = read_element_rect(&cache.frame, &mut ignored);
        let st = read_element_rect(&cache.start, &mut ignored);
        let srch = read_element_rect(&cache.search, &mut ignored);
        let wdg = read_element_rect(&cache.widgets, &mut ignored);
        let tr = read_element_rect(&cache.tray, &mut ignored);
        let (btn_rc, tr2, wdg2) = scan_repeater_buttons(query, cache.repeater.as_ref(), rep, wdg, tr);
        return build_parts(btn_rc, frm, st, srch, wdg.or(wdg2), tr.or(tr2));
    }

    build_parts(buttons_rc, frame_rc, start_rc, search_rc, final_widgets, final_tray)
}

unsafe fn refresh_elements(
    query: &UiaQuery,
    taskbar_hwnd: HWND,
    root_hwnd: HWND,
    cache: &mut CachedElements,
) {
    cache.clear();
    cache.host = taskbar_hwnd.0;
    cache.bridge = root_hwnd.0;

    let Ok(root) = query.uia.ElementFromHandle(root_hwnd) else {
        return;
    };

    cache.input_site = query.find_first(&root, TreeScope_Children, &query.cond_input_site);
    cache.tray = cache
        .input_site
        .as_ref()
        .and_then(|site| query.find_first(site, TreeScope_Children, &query.cond_tray))
        .or_else(|| query.find_first(&root, TreeScope_Descendants, &query.cond_tray));

    cache.repeater = query.find_first(&root, TreeScope_Descendants, &query.cond_repeater);
    cache.frame = query.find_first(&root, TreeScope_Descendants, &query.cond_frame);

    let within_repeater = |cond: &IUIAutomationCondition| {
        cache
            .repeater
            .as_ref()
            .and_then(|rep| query.find_first(rep, TreeScope_Children, cond))
    };

    cache.start = within_repeater(&query.cond_start)
        .or_else(|| query.find_first(&root, TreeScope_Descendants, &query.cond_start));
    cache.search = within_repeater(&query.cond_search)
        .or_else(|| query.find_first(&root, TreeScope_Descendants, &query.cond_search));
    cache.widgets = within_repeater(&query.cond_widgets)
        .or_else(|| query.find_first(&root, TreeScope_Descendants, &query.cond_widgets));
}

/// 遍历 `TaskbarFrameRepeater` 的直接子元素（RawViewWalker），精确分离：
///   1. 真正的任务栏按钮簇（Start / Search / TaskView / App 按钮等）；
///   2. `WidgetsButton`（居中时在最左端，左对齐时在托盘旁）；
///   3. `SystemTrayIcon` / `NotifyItemIcon` / `SystemTray.*`（Win11 24H2/25H2 会直接放在
///      `TaskbarFrameRepeater` 内部，导致容器自身 BoundingRectangle 拉满到屏幕最右沿）。
///
/// 返回 `(buttons_rect, tray_rect_if_found, widgets_rect_if_found)`。
unsafe fn scan_repeater_buttons(
    query: &UiaQuery,
    repeater_el: Option<&IUIAutomationElement>,
    repeater_rc: Option<RECT>,
    known_widgets: Option<RECT>,
    known_tray: Option<RECT>,
) -> (Option<RECT>, Option<RECT>, Option<RECT>) {
    let Some(rep_el) = repeater_el else {
        return (repeater_rc, known_tray, known_widgets);
    };

    let mut btn_union: Option<RECT> = None;
    let mut tray_first: Option<RECT> = None;
    let mut widgets_found: Option<RECT> = None;

    let mut child = query.raw_walker.GetFirstChildElement(rep_el).ok();
    let mut count = 0usize;
    while let Some(el) = child {
        if count >= 128 {
            break;
        }
        count += 1;

        if let Some(rc) = read_valid_rect(Some(&el)) {
            let aid = el
                .CurrentAutomationId()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let cls = el
                .CurrentClassName()
                .map(|b| b.to_string())
                .unwrap_or_default();

            let is_widget = aid == "WidgetsButton";
            let is_tray = aid == "SystemTrayIcon"
                || aid == "NotifyItemIcon"
                || cls.starts_with("SystemTray.");

            if is_widget {
                widgets_found = Some(rc);
            } else if is_tray {
                tray_first = Some(match tray_first {
                    Some(cur) if cur.left <= rc.left => cur,
                    _ => rc,
                });
            } else {
                btn_union = Some(match btn_union {
                    Some(cur) => RECT {
                        left: cur.left.min(rc.left),
                        top: cur.top.min(rc.top),
                        right: cur.right.max(rc.right),
                        bottom: cur.bottom.max(rc.bottom),
                    },
                    None => rc,
                });
            }
        }

        child = query.raw_walker.GetNextSiblingElement(&el).ok();
    }

    // 若成功扫出真实按钮并集，直接使用；否则回退容器外接矩形
    let final_btn = btn_union.or(repeater_rc);
    (final_btn, tray_first.or(known_tray), widgets_found.or(known_widgets))
}

unsafe fn read_valid_rect(el: Option<&IUIAutomationElement>) -> Option<RECT> {
    let rc = el?.CurrentBoundingRectangle().ok()?;
    (rc.right > rc.left && rc.bottom > rc.top).then_some(rc)
}

unsafe fn read_element_rect(
    slot: &Option<IUIAutomationElement>,
    failed: &mut bool,
) -> Option<RECT> {
    let el = slot.as_ref()?;
    match el.CurrentBoundingRectangle() {
        Ok(rc) if rc.right > rc.left && rc.bottom > rc.top => Some(rc),
        Ok(_) => None,
        Err(_) => {
            *failed = true;
            None
        }
    }
}

fn build_parts(
    repeater: Option<RECT>,
    frame: Option<RECT>,
    start: Option<RECT>,
    search: Option<RECT>,
    widgets: Option<RECT>,
    tray: Option<RECT>,
) -> Option<TaskbarParts> {
    // 图标簇左沿：取 Start / Search / 剔除 Widgets 后的 TaskbarFrameRepeater 中最左端
    let mut icons_left: Option<i32> = None;
    for rc in [start, search, repeater].into_iter().flatten() {
        icons_left = Some(icons_left.map_or(rc.left, |cur| cur.min(rc.left)));
    }

    // 图标簇右沿：优先剔除 Widgets 后的 TaskbarFrameRepeater.right，其次 TaskbarFrame.right
    let icons_right = repeater.map(|r| r.right).or_else(|| frame.map(|r| r.right));

    let ref_rect = repeater.or(frame).or(start)?;
    let tray_left = tray.map(|r| r.left);

    Some(TaskbarParts {
        icons_left,
        icons_right,
        frame_top: ref_rect.top,
        frame_bottom: ref_rect.bottom,
        widgets_rect: widgets,
        tray_left,
        centered: None,
        widgets_enabled: false,
    })
}

/// 读取任意注册表 DWORD 值（未设置返回 None）。
fn read_registry_dword(hive: HKEY, subkey: PCWSTR, value_name: PCWSTR) -> Option<u32> {
    unsafe {
        let mut value: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let result = RegGetValueW(
            hive,
            subkey,
            value_name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        );
        if result == ERROR_SUCCESS {
            Some(value)
        } else {
            None
        }
    }
}

/// 读取 HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\TaskbarAl。
pub fn read_taskbar_al_registry() -> Option<u32> {
    read_registry_dword(
        HKEY_CURRENT_USER,
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
        w!("TaskbarAl"),
    )
}

/// 判断小组件设置（TaskbarDa）与组策略（AllowNewsAndInterests）是否允许显示小组件按钮。
/// 组策略设为 0 时强制隐藏（即便用户注册表仍为 1）；未配置或非 0 时由用户设置决定。
pub fn widgets_allowed(setting: Option<u32>, policy: Option<u32>) -> bool {
    setting != Some(0) && policy != Some(0)
}

/// 综合判断当前系统主任务栏是否启用了 Win11 小组件按钮（TaskbarDa + 组策略 + WebExperience 包）。
pub fn widgets_shown() -> bool {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    let setting = read_registry_dword(
        HKEY_CURRENT_USER,
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
        w!("TaskbarDa"),
    );
    let policy = read_registry_dword(
        HKEY_LOCAL_MACHINE,
        w!("SOFTWARE\\Policies\\Microsoft\\Dsh"),
        w!("AllowNewsAndInterests"),
    );
    widgets_allowed(setting, policy)
        && *INSTALLED.get_or_init(|| {
            std::env::var_os("LOCALAPPDATA").is_some_and(|local| {
                std::path::Path::new(&local)
                    .join("Packages")
                    .read_dir()
                    .is_ok_and(|mut entries| {
                        entries.any(|e| {
                            e.is_ok_and(|entry| {
                                entry
                                    .file_name()
                                    .to_string_lossy()
                                    .starts_with("MicrosoftWindows.Client.WebExperience")
                            })
                        })
                    })
            })
        })
}

#[cfg(test)]
mod tests {
    use super::widgets_allowed;

    #[test]
    fn widgets_policy_and_setting_matrix() {
        assert!(widgets_allowed(None, None));
        assert!(widgets_allowed(Some(1), None));
        assert!(!widgets_allowed(Some(0), None));
        assert!(!widgets_allowed(None, Some(0)));
        assert!(!widgets_allowed(Some(1), Some(0)));
        assert!(widgets_allowed(None, Some(1)));
        assert!(widgets_allowed(Some(1), Some(1)));
        assert!(!widgets_allowed(Some(0), Some(1)));
    }
}
