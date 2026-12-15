// =====================================================================
//  taskbar/mod.rs
//  ---------------------------------------------------------------------
//  任务栏子窗口注入、布局排版、D2D 渲染与 Win10/Win11 定位模块。
//
//  模块划分（四块）：
//    1. engine/      — D2D 渲染引擎（排版 + 渲染，纯图形层）
//    2. positioning/ — 风格选择（Win11/经典分流 + 后台 RawView UIA + 避让）
//    3. classic.rs   — 经典任务栏（Win10 / StartAllBack）按钮区空间借用与安全归还
//    4. geometry.rs  — 多屏任务栏发现、几何规划、子窗口管理与双重落位保障
// =====================================================================

pub mod classic;
pub mod engine;
pub mod geometry;
pub mod positioning;

pub use geometry::{
    current_params, ensure_bar_placed, find_taskbar_for_monitor, is_taskbar_tucked,
    register_window_classes, set_click_through, set_params, untie_thread_input, DpiScale,
    GeometryManager, PositionMode, TaskbarParams, BAR_CLASS_NAME, CONTROL_CLASS_NAME,
};

pub use positioning::{detect_initial_position_mode, invalidate_uia_cache, PartsWatcher};
