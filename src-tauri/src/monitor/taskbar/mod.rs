// =====================================================================
//  taskbar/mod.rs
//  ---------------------------------------------------------------------
//  任务栏子窗口注入、布局排版、D2D 渲染与 Win10/Win11 定位模块。
//
//  模块划分（三块）：
//    1. engine/      — D2D 渲染引擎（排版 + 渲染，纯图形层）
//    2. positioning/ — 风格选择（Icons/Tray 定位模式 + 后台 UIA 探测）
//    3. geometry.rs  — 尺寸与父客户坐标计算、子窗口管理、同级 Z 序与自动隐藏穿透
// =====================================================================

pub mod engine;
pub mod geometry;
pub mod positioning;

// ---- （尺寸/位置/窗口管理）----
pub use geometry::{
    current_params, ensure_bar_topmost_sibling, find_taskbar_and_rect, is_taskbar_tucked,
    register_window_classes, set_click_through, set_params, untie_thread_input, DpiScale,
    GeometryManager, PagingMetrics, PlacementPlan, PositionMode, ScaledParams, TaskbarParams,
    BAR_CLASS_NAME, CONTROL_CLASS_NAME,
};

// ---- （风格选择/探测）----
pub use positioning::{detect_initial_position_mode, invalidate_uia_cache, PartsWatcher};
