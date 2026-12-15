// =====================================================================
//  taskbar/positioning/parts.rs
//  ---------------------------------------------------------------------
//  Win11 任务栏控件边界的后台异步探测线程（UIA + 注册表监听）。
//
//  为什么必须放到后台线程：
//    - 过去在 monitor UI 线程同步调 CUIAutomation（无超时）并在每次 WinEvent
//      清空缓存重查，导致任务栏动画/高负载期间卡住渲染线程 10~50ms 并引发闪烁。
//    - 本模块用独立线程持有 CUIAutomation8（IUIAutomation2，1000ms 超时），
//      只查询 DesktopWindowContentBridge 子树并缓存 IUIAutomationElement 句柄；
//      同时用 RegNotifyChangeKeyValue 监听 TaskbarAl / TaskbarDa 注册表变化。
//    - 仅在边界或对齐状态【真正变化】时才 PostMessage(WM_TASKBAR_PARTS_CHANGED)
//      唤醒 monitor 线程，彻底消灭全桌面 WinEvent 风暴与同步 UIA 阻塞。
// =====================================================================

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use windows::core::{w, BSTR, VARIANT};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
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
    /// Start / Search / TaskbarFrameRepeater 中最左端元素的左沿（屏幕坐标）。
    pub icons_left: Option<i32>,
    /// 应用图标区右沿（优先 TaskbarFrameRepeater.right，回退 TaskbarFrame.right）。
    pub icons_right: Option<i32>,
    /// 图标条顶边（屏幕坐标）。
    pub frame_top: i32,
    /// 图标条底边（屏幕坐标）。
    pub frame_bottom: i32,
    /// 左侧 Widgets 按钮右沿（屏幕坐标，用于在 Icons 模式下让开小组件入口）。
    pub widgets_right: Option<i32>,
    /// 系统托盘区左沿（来自 UIA SystemTrayIcon / NotifyItemIcon）。
    pub tray_left: Option<i32>,
    /// 注册表 TaskbarAl：Some(true)=居中，Some(false)=左对齐。
    pub centered: Option<bool>,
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
    wake_event: Arc<SyncEvent>,
    join: Option<JoinHandle<()>>,
}

impl PartsWatcher {
    /// 启动后台监听线程。边界实际变化时会向 `notify_hwnd` 投递 `WM_TASKBAR_PARTS_CHANGED`。
    pub fn start(notify_hwnd: HWND) -> Option<Self> {
        let wake_event = Arc::new(SyncEvent::new(false)?);
        let stop = Arc::new(AtomicBool::new(false));
        let research = Arc::new(AtomicBool::new(true));

        let notify_raw = notify_hwnd.0;
        let stop_bg = stop.clone();
        let research_bg = research.clone();
        let wake_bg = wake_event.clone();

        let handle = std::thread::Builder::new()
            .name("mate-taskbar-parts".to_string())
            .spawn(move || worker_main(HWND(notify_raw), stop_bg, research_bg, wake_bg))
            .ok()?;

        Some(Self {
            stop,
            research,
            wake_event,
            join: Some(handle),
        })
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

            let taskbar_hwnd = FindWindowW(w!("Shell_TrayWnd"), None);
            if taskbar_hwnd.0 != 0 {
                // 仅在 Win11 现代任务栏（存在 DesktopWindowContentBridge 且无经典 MSTaskSwWClass）
                // 或需要注册表对齐状态时走 UIA；经典任务栏直接跳过 UIA 遍历以保持零开销。
                let has_classic = has_classic_tasklist(taskbar_hwnd);
                let mut parts = TaskbarParts {
                    centered: read_taskbar_al_registry().map(|v| v != 0),
                    ..Default::default()
                };

                if !has_classic {
                    if let Some(ref u) = uia {
                        if let Some(uia_parts) = probe_win11_uia(u, taskbar_hwnd, &mut cache, force_research) {
                            parts.icons_left = uia_parts.icons_left;
                            parts.icons_right = uia_parts.icons_right;
                            parts.frame_top = uia_parts.frame_top;
                            parts.frame_bottom = uia_parts.frame_bottom;
                            parts.widgets_right = uia_parts.widgets_right;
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

            // 等待：唤醒事件（stop/poke）或注册表事件或 1000ms 超时
            if let Some(ref ev) = reg_event {
                if !reg_armed {
                    reg_armed = arm_registry_watch(reg_key, ev.raw());
                }
                let handles = [wake_event.raw(), ev.raw()];
                let wait = WaitForMultipleObjects(&handles, false, POLL_INTERVAL_MS);
                if wait == WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
                    // 注册表变更：重新武装监听并强制下一轮重搜 UIA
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

/// 检查是否存在经典任务栏按钮列表（Win10 / StartAllBack 等），有则无需 UIA。
unsafe fn has_classic_tasklist(taskbar_hwnd: HWND) -> bool {
    let rebar = FindWindowExW(taskbar_hwnd, None, w!("ReBarWindow32"), None);
    if rebar.0 == 0 {
        return false;
    }
    let mstask = FindWindowExW(rebar, None, w!("MSTaskSwWClass"), None);
    if mstask.0 == 0 {
        return false;
    }
    let mut rc = RECT::default();
    GetWindowRect(mstask, &mut rc).is_ok() && (rc.right - rc.left) > 0
}

/// 探测 Win11 DesktopWindowContentBridge 内的 UIA 控件边界。
unsafe fn probe_win11_uia(
    query: &UiaQuery,
    taskbar_hwnd: HWND,
    cache: &mut CachedElements,
    force_research: bool,
) -> Option<TaskbarParts> {
    let bridge = FindWindowExW(
        taskbar_hwnd,
        None,
        w!("Windows.UI.Composition.DesktopWindowContentBridge"),
        None,
    );
    let root_hwnd = if bridge.0 != 0 { bridge } else { taskbar_hwnd };

    let need_search = force_research
        || cache.host != taskbar_hwnd.0
        || cache.bridge != root_hwnd.0
        || (cache.repeater.is_none() && cache.frame.is_none())
        || (cache.start.is_none() && cache.search.is_none());

    if need_search {
        refresh_elements(query, taskbar_hwnd, root_hwnd, cache);
    }

    let mut read_failed = false;

    let repeater_rc = read_element_rect(&cache.repeater, &mut read_failed);
    let frame_rc = read_element_rect(&cache.frame, &mut read_failed);
    let start_rc = read_element_rect(&cache.start, &mut read_failed);
    let search_rc = read_element_rect(&cache.search, &mut read_failed);
    let widgets_rc = read_element_rect(&cache.widgets, &mut read_failed);
    let tray_rc = read_element_rect(&cache.tray, &mut read_failed);

    // 任意已缓存句柄失效（Explorer 重建了 XAML 元素）：当轮立即重搜一次
    if read_failed && !need_search {
        refresh_elements(query, taskbar_hwnd, root_hwnd, cache);
        let mut ignored = false;
        let rep = read_element_rect(&cache.repeater, &mut ignored);
        let frm = read_element_rect(&cache.frame, &mut ignored);
        let st = read_element_rect(&cache.start, &mut ignored);
        let srch = read_element_rect(&cache.search, &mut ignored);
        let wdg = read_element_rect(&cache.widgets, &mut ignored);
        let tr = read_element_rect(&cache.tray, &mut ignored);
        let buttons = refine_repeater_without_widgets(query, cache.repeater.as_ref(), rep, st, wdg);
        return build_parts(buttons, frm, st, srch, wdg, tr);
    }

    let buttons = refine_repeater_without_widgets(query, cache.repeater.as_ref(), repeater_rc, start_rc, widgets_rc);
    build_parts(buttons, frame_rc, start_rc, search_rc, widgets_rc, tray_rc)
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

/// 当 WidgetsButton 位于 TaskbarFrameRepeater 内部时（如 Win11 居中任务栏且开启小组件），
/// TaskbarFrameRepeater 的外接矩形会跨越到最左端小组件按钮，从而吞掉左侧空白区。
/// 通过 RawViewWalker 剔除 WidgetsButton，还原真实应用按钮簇的精确区间。
unsafe fn refine_repeater_without_widgets(
    query: &UiaQuery,
    repeater_el: Option<&IUIAutomationElement>,
    repeater_rc: Option<RECT>,
    start_rc: Option<RECT>,
    widgets_rc: Option<RECT>,
) -> Option<RECT> {
    let (Some(rep_el), Some(rep_rc)) = (repeater_el, repeater_rc) else {
        return repeater_rc;
    };
    let Some(wdg_rc) = widgets_rc else {
        return Some(rep_rc);
    };
    // Widgets 不在 repeater 内部，无需裁剪
    if wdg_rc.right <= rep_rc.left || wdg_rc.left >= rep_rc.right {
        return Some(rep_rc);
    }

    let rect_eq = |a: RECT, b: RECT| {
        a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
    };

    // 最右端非 Widgets 子元素
    let mut last_el = query.raw_walker.GetLastChildElement(rep_el).ok();
    let mut last_rc = read_valid_rect(last_el.as_ref());
    if last_rc.is_some_and(|rc| rect_eq(rc, wdg_rc)) {
        last_el = last_el.and_then(|el| query.raw_walker.GetPreviousSiblingElement(&el).ok());
        last_rc = read_valid_rect(last_el.as_ref());
    }

    // 最左端非 Widgets 子元素（优先 StartButton，否则向后跳过 Widgets）
    let first_rc = start_rc.or_else(|| {
        let mut first_el = query.raw_walker.GetFirstChildElement(rep_el).ok();
        let mut rc = read_valid_rect(first_el.as_ref());
        if rc.is_some_and(|r| rect_eq(r, wdg_rc)) {
            first_el = first_el.and_then(|el| query.raw_walker.GetNextSiblingElement(&el).ok());
            rc = read_valid_rect(first_el.as_ref());
        }
        rc
    });

    match (first_rc, last_rc) {
        (Some(a), Some(b)) => Some(RECT {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        }),
        _ => Some(rep_rc),
    }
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
    // 图标簇左沿：取 Start / Search / TaskbarFrameRepeater 中最左端
    let mut icons_left: Option<i32> = None;
    for rc in [start, search, repeater].into_iter().flatten() {
        icons_left = Some(icons_left.map_or(rc.left, |cur| cur.min(rc.left)));
    }

    // 图标簇右沿：优先 TaskbarFrameRepeater.right（精确任务按钮右沿），其次 TaskbarFrame.right
    let icons_right = repeater.map(|r| r.right).or_else(|| frame.map(|r| r.right));

    let ref_rect = repeater.or(frame).or(start)?;
    let widgets_right = widgets.map(|r| r.right);
    let tray_left = tray.map(|r| r.left);

    Some(TaskbarParts {
        icons_left,
        icons_right,
        frame_top: ref_rect.top,
        frame_bottom: ref_rect.bottom,
        widgets_right,
        tray_left,
        centered: None,
    })
}

/// 读取 HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\TaskbarAl。
pub fn read_taskbar_al_registry() -> Option<u32> {
    unsafe {
        let mut value: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let result = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            w!("TaskbarAl"),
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
