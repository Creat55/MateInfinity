use windows::Win32::UI::WindowsAndMessaging::WM_USER;

// 轻量看门狗定时器（500ms）：快路径仅校验子窗口宿主与同级 Z 序，零 UIA / 零重绘。
pub const WM_REPOSITION_TIMER: usize = (WM_USER + 2) as usize;
// 设置界面修改显示配置后发来：DisplayState 已变更，需更新 renderer + 重定位 + 重绘。
pub const WM_DISPLAY_CHANGED: u32 = WM_USER + 6;
// 后台 Win11 UIA / 注册表监听线程发来：任务栏控件边界或对齐状态实际发生变化。
pub const WM_TASKBAR_PARTS_CHANGED: u32 = WM_USER + 7;
// RenderScheduler 唤醒信号：采集线程 / 插件 / UI 线程标记 dirty 后
// PostMessage 此消息唤醒 monitor 线程 consume dirty + render。
pub const WM_HOST_COMMAND_WAKE: u32 = WM_USER + 8;
// 托盘「显示监控条」：恢复被右键菜单隐藏的监控条（会话级状态）。
pub const WM_SHOW_MONITOR: u32 = WM_USER + 9;
// 插件运行期才加载成功：按需补装全局键盘钩子（钩子只增不减，见 input::ensure_keyboard_hook）。
pub const WM_ENSURE_KEYBOARD_HOOK: u32 = WM_USER + 10;
// Windows 原生系统托盘图标回调消息（Shell_NotifyIconW）。
pub const WM_TRAY_ICON: u32 = WM_USER + 11;
// 语言切换后刷新系统托盘提示文案。
pub const WM_TRAY_REFRESH: u32 = WM_USER + 12;
