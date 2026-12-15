// =====================================================================
//  app/src/state.rs
//  ---------------------------------------------------------------------
//  纯 Rust 应用共享上下文（AppContext）与全部业务操作入口。
//  取代原有的 Tauri State + IPC Commands，供 GPUI 界面、任务栏监控线程、
//  系统托盘与单实例监听器直接共享调用，零序列化开销。
// =====================================================================

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use indexmap::IndexMap;
use monitor_plugin_abi::v2::CONFIG_KIND_SELECT;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

use crate::config::{
    app_config_dir, save_settings_to_disk, DisplayState, MetricEnabledState, PersistenceState,
    PluginConfigs,
};
use crate::error::AppError;
use crate::monitor::plugin_manager::plugin_handle::SafePluginInfo;
use crate::monitor::plugin_manager::PluginManager;
use crate::monitor::taskbar::engine::Align;
use crate::monitor::wm::{WM_DISPLAY_CHANGED, WM_TRAY_REFRESH};

/// 后台线程（托盘 / 任务栏右键菜单 / 单实例监听 / 插件管理器）发给 GPUI 主线程的命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiCommand {
    /// 打开或置前 GPUI 设置窗口。
    ShowSettings,
    /// 插件加载/运行错误队列更新，通知已打开窗口展示或刷新。
    PluginErrorsUpdated,
    /// 退出整个应用程序。
    Quit,
}

/// 关于页展示的应用元信息。
#[derive(Debug, Clone)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: String,
}

/// 进程级共享上下文。
pub struct AppContext {
    pub display: Mutex<DisplayState>,
    pub metric: Mutex<MetricEnabledState>,
    pub plugin_configs: Mutex<PluginConfigs>,
    pub theme: Mutex<String>,
    pub plugin_manager: OnceLock<Arc<PluginManager>>,
    ui_tx: Mutex<Option<Sender<UiCommand>>>,
}

impl AppContext {
    pub fn new(initial: PersistenceState) -> Arc<Self> {
        Arc::new(Self {
            display: Mutex::new(initial.display),
            metric: Mutex::new(initial.metric),
            plugin_configs: Mutex::new(initial.plugin_configs),
            theme: Mutex::new(initial.theme),
            plugin_manager: OnceLock::new(),
            ui_tx: Mutex::new(None),
        })
    }

    /// 绑定 GPUI 主线程的唤醒通道。
    pub fn bind_ui_channel(&self, tx: Sender<UiCommand>) {
        if let Ok(mut guard) = self.ui_tx.lock() {
            *guard = Some(tx);
        }
    }

    /// 发送命令到 GPUI 主线程。
    pub fn send_ui_command(&self, cmd: UiCommand) {
        if let Ok(guard) = self.ui_tx.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(cmd);
            }
        }
    }

    /// 打开或激活设置窗口（供托盘、任务栏右键、单实例二次启动调用）。
    pub fn request_show_settings(&self) {
        self.send_ui_command(UiCommand::ShowSettings);
    }

    /// 通知 GPUI 主线程刷新插件错误弹窗。
    pub fn notify_plugin_errors(&self) {
        self.send_ui_command(UiCommand::PluginErrorsUpdated);
    }

    /// 统一优雅退出：卸载插件 → 关闭 ControlWindow（拆除托盘与 BarWindow）→ 通知 GPUI 退出。
    pub fn request_quit(&self) {
        if let Some(pm) = self.plugin_manager.get() {
            pm.shutdown_all(Duration::from_millis(1500));
        }
        let hwnd = HWND(crate::monitor::MONITOR_HWND.load(Ordering::Relaxed));
        if hwnd.0 != 0 {
            unsafe {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        self.send_ui_command(UiCommand::Quit);
    }

    // ==================== 业务操作 ====================

    /// 获取应用基本信息（从 Cargo 元数据读取，无需外部配置文件）。
    pub fn app_info(&self) -> AppInfo {
        let authors = env!("CARGO_PKG_AUTHORS")
            .split(':')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        AppInfo {
            name: "Mate∞".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            description: crate::t!("about.description"),
            authors,
        }
    }

    /// 返回按当前语言本地化后的所有插件元信息（含当前 metric 启用状态）。
    pub fn get_plugins_localized(&self) -> Vec<SafePluginInfo> {
        let Some(pm) = self.plugin_manager.get() else {
            return Vec::new();
        };
        let metric_enable_state = self.metric.lock().unwrap();
        let mut plugin_vec = Vec::new();
        for mut info in pm.plugin_infos() {
            let pid = info.id.clone();
            for m in info.metrics.iter_mut() {
                let key = MetricEnabledState::to_metric_key(&pid, &m.id);
                m.enabled = metric_enable_state.metrics.get(&key).copied().unwrap_or(false);
            }
            localize_plugin_info(&pid, &mut info);
            plugin_vec.push(info);
        }
        plugin_vec
    }

    /// 返回插件加载及运行期收集的错误信息。
    pub fn get_plugin_load_errors(&self) -> Vec<String> {
        self.plugin_manager
            .get()
            .map(|pm| pm.load_errors())
            .unwrap_or_default()
    }

    /// 读取当前指标开关表（含顺序）。
    pub fn get_metrics(&self) -> IndexMap<String, bool> {
        self.metric.lock().unwrap().metrics.clone()
    }

    /// 批量保存指标开关及显示顺序，立即热插拔插件并通知任务栏重排。
    pub fn save_metrics(&self, metrics: IndexMap<String, bool>) -> Result<(), AppError> {
        {
            let mut guard = self.metric.lock().unwrap();
            guard.metrics = metrics.clone();
        }
        if let Some(pm) = self.plugin_manager.get() {
            pm.apply_metric_state(&metrics);
            pm.update_order(&metrics);
        }
        crate::monitor::taskbar::engine::scheduler::invalidate_layout();
        save_settings_to_disk(self)
    }

    /// 读取当前显示设置。
    pub fn get_display_state(&self) -> DisplayState {
        self.display.lock().unwrap().clone()
    }

    /// 保存显示设置，同步到任务栏定位参数并通知 ControlWindow 实时重绘。
    pub fn save_display_state(&self, mut state: DisplayState) -> Result<(), AppError> {
        state.cell_width = state.label_width + state.label_gap + state.value_width;
        {
            let mut guard = self.display.lock().unwrap();
            *guard = state.clone();
        }
        crate::monitor::taskbar::set_params(crate::monitor::taskbar::TaskbarParams {
            window_height_offset: state.window_height_offset,
            window_x_offset: state.window_x_offset,
            window_y_offset: state.window_y_offset,
            tray_gap: 0,
            cell_width: state.cell_width as i32,
            cell_gap_x: state.cell_gap_x as i32,
            position_mode: crate::monitor::taskbar::PositionMode::from_str(&state.position_mode),
            target_monitor: state.target_monitor.clone(),
        });
        let hwnd = HWND(crate::monitor::MONITOR_HWND.load(Ordering::Relaxed));
        if hwnd.0 != 0 {
            unsafe {
                let _ = PostMessageW(hwnd, WM_DISPLAY_CHANGED, WPARAM(0), LPARAM(0));
            }
        }
        save_settings_to_disk(self)
    }

    /// 读取所有已保存的插件配置（过滤掉内部文字对齐键）。
    pub fn get_plugin_configs(&self) -> HashMap<String, HashMap<String, String>> {
        let guard = self.plugin_configs.lock().unwrap();
        guard
            .plugins
            .iter()
            .map(|(pid, map)| {
                let filtered = map
                    .iter()
                    .filter(|(k, _)| k.as_str() != PluginConfigs::ALIGNMENT_KEY)
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                (pid.clone(), filtered)
            })
            .collect()
    }

    /// 设置单个插件配置项：推送给已加载插件（卸载态仅持久化），并存盘。
    pub fn set_plugin_config(&self, plugin_id: &str, key: &str, value: &str) -> Result<(), AppError> {
        {
            let mut guard = self.plugin_configs.lock().unwrap();
            guard
                .plugins
                .entry(plugin_id.to_string())
                .or_default()
                .insert(key.to_string(), value.to_string());
        }
        if let Some(pm) = self.plugin_manager.get() {
            pm.push_config(plugin_id, key, value);
        }
        save_settings_to_disk(self)
    }

    /// 读取所有 v2 插件的文字对齐配置（plugin_id → "left"|"center"|"right"）。
    pub fn get_plugin_alignments(&self) -> HashMap<String, String> {
        let guard = self.plugin_configs.lock().unwrap();
        let mut result = HashMap::new();
        if let Some(pm) = self.plugin_manager.get() {
            for info in pm.plugin_infos() {
                if info.abi_version == 2 {
                    let align = match guard.alignment_of(&info.id) {
                        Align::Left => PluginConfigs::ALIGNMENT_LEFT,
                        Align::Center => PluginConfigs::ALIGNMENT_CENTER,
                        Align::Right => PluginConfigs::ALIGNMENT_RIGHT,
                    };
                    result.insert(info.id, align.to_string());
                }
            }
        }
        result
    }

    /// 更新指定 v2 插件的文字对齐配置并立即重绘任务栏。
    pub fn set_plugin_alignment(&self, plugin_id: &str, align_str: &str) -> Result<(), AppError> {
        let align = match align_str {
            PluginConfigs::ALIGNMENT_LEFT => Align::Left,
            PluginConfigs::ALIGNMENT_CENTER => Align::Center,
            PluginConfigs::ALIGNMENT_RIGHT => Align::Right,
            _ => Align::Center,
        };
        {
            let mut guard = self.plugin_configs.lock().unwrap();
            guard.set_alignment(plugin_id, align);
            if let Some(pm) = self.plugin_manager.get() {
                pm.update_alignments(&guard);
            }
        }
        crate::monitor::taskbar::engine::scheduler::invalidate_layout();
        save_settings_to_disk(self)
    }

    /// 切换界面语言：更新全局唯一 `I18nManager`、刷新托盘提示与任务栏渲染并落盘。
    pub fn set_language(&self, locale: &str) -> Result<(), AppError> {
        crate::i18n::I18nManager::instance().set_locale(locale);
        save_settings_to_disk(self)?;

        // 刷新任务栏内容（插件标签等随新语言实时更新）
        crate::monitor::taskbar::engine::scheduler::invalidate_layout();

        // 通知 ControlWindow 刷新系统托盘 Tooltip
        let hwnd = HWND(crate::monitor::MONITOR_HWND.load(Ordering::Relaxed));
        if hwnd.0 != 0 {
            unsafe {
                let _ = PostMessageW(hwnd, WM_TRAY_REFRESH, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }

    /// 获取当前主题偏好（"" / "light" / "dark"）。
    pub fn get_theme(&self) -> String {
        self.theme.lock().map(|g| g.clone()).unwrap_or_default()
    }

    /// 保存主题偏好到磁盘。
    pub fn set_theme(&self, theme: &str) -> Result<(), AppError> {
        if let Ok(mut guard) = self.theme.lock() {
            *guard = theme.to_string();
        }
        save_settings_to_disk(self)
    }

    /// 用系统资源管理器打开配置目录。
    pub fn open_config_dir(&self) -> Result<(), AppError> {
        let dir = app_config_dir()?;
        crate::dialogs::open_in_explorer(&dir)
    }
}

/// 将 `SafePluginInfo` 中的 i18n key 翻译为当前语言的显示文本。
///
/// 约定：SELECT 配置项的 `options` 保持原始机器标识不变，译文写入平行的 `option_labels`，
/// 保证用户保存下来的值跨语言切换仍然稳定有效。
pub fn localize_plugin_info(pid: &str, info: &mut SafePluginInfo) {
    info.name = crate::i18n::translate_with_pipe(pid, &info.name);
    info.description = crate::i18n::translate_with_pipe(pid, &info.description);
    for m in info.metrics.iter_mut() {
        m.name = crate::i18n::translate_with_pipe(pid, &m.name);
        m.description = crate::i18n::translate_with_pipe(pid, &m.description);
    }
    for c in info.config_items.iter_mut() {
        c.label = crate::i18n::translate_with_pipe(pid, &c.label);
        c.description = crate::i18n::translate_with_pipe(pid, &c.description);
        c.option_labels = c
            .options
            .iter()
            .map(|o| crate::i18n::translate_with_pipe(pid, o))
            .collect();
    }
}

/// 一次性迁移历史上被误存为译文的 SELECT 配置值。
pub fn migrate_select_config_values(cfg: &mut PluginConfigs, infos: &[SafePluginInfo]) -> bool {
    let mut changed = false;
    for info in infos {
        let Some(saved) = cfg.plugins.get_mut(&info.id) else {
            continue;
        };
        for item in &info.config_items {
            if item.kind != CONFIG_KIND_SELECT || item.options.is_empty() {
                continue;
            }
            let Some(value) = saved.get(&item.key) else {
                continue;
            };
            let value = value.clone();
            if item.options.iter().any(|o| o == &value) {
                continue;
            }
            let hits: Vec<&String> = item
                .options
                .iter()
                .filter(|o| option_matches_label(&info.id, o, &value))
                .collect();
            if hits.len() == 1 {
                saved.insert(item.key.clone(), hits[0].clone());
                changed = true;
            }
        }
    }
    changed
}

fn option_matches_label(pid: &str, opt: &str, value: &str) -> bool {
    if crate::i18n::translate_with_pipe(pid, opt) == value {
        return true;
    }
    crate::i18n::I18nManager::matches_any_locale_translation(pid, opt, value)
}

#[cfg(test)]
mod tests {
    use super::{localize_plugin_info, migrate_select_config_values};
    use crate::config::PluginConfigs;
    use crate::monitor::plugin_manager::plugin_handle::{SafeConfigItem, SafePluginInfo};
    use indexmap::IndexMap;

    static I18N_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn lang_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../lang")
    }

    fn music_player_info() -> SafePluginInfo {
        SafePluginInfo {
            id: "music_player".to_string(),
            name: "plugin.name".to_string(),
            version: "0.1.1".to_string(),
            author: "Creat.Wu".to_string(),
            description: "plugin.description".to_string(),
            abi_version: 3,
            metrics: Vec::new(),
            config_items: vec![SafeConfigItem {
                key: "show_oscilloscope".to_string(),
                label: "config.show_oscilloscope.label".to_string(),
                kind: 2,
                default_value: "wave".to_string(),
                options: vec!["off".to_string(), "wave".to_string(), "spectrum".to_string()],
                option_labels: Vec::new(),
                description: "config.show_oscilloscope.description".to_string(),
            }],
            input_mask: 0,
            display_mode: 0,
        }
    }

    #[test]
    fn select_options_keep_machine_values_and_labels_follow_locale() {
        let _guard = I18N_TEST_LOCK.lock().unwrap();
        let i18n = crate::i18n::I18nManager::instance();
        i18n.load_all(&lang_dir());

        i18n.set_locale("zh-cn");
        let mut info = music_player_info();
        localize_plugin_info("music_player", &mut info);
        let item = &info.config_items[0];
        assert_eq!(item.options, ["off", "wave", "spectrum"]);
        assert_eq!(item.option_labels, ["关闭", "波形", "频谱"]);

        let saved = "wave";
        i18n.set_locale("en-us");
        localize_plugin_info("music_player", &mut info);
        let item = &info.config_items[0];
        assert_eq!(item.options, ["off", "wave", "spectrum"]);
        assert_eq!(item.option_labels, ["Off", "Wave", "Spectrum"]);
        assert!(item.options.iter().any(|o| o.as_str() == saved));
    }

    #[test]
    fn migrate_legacy_translated_select_values() {
        let _guard = I18N_TEST_LOCK.lock().unwrap();
        let i18n = crate::i18n::I18nManager::instance();
        i18n.load_all(&lang_dir());
        i18n.set_locale("zh-cn");

        let info = music_player_info();
        let mut cfg = PluginConfigs::default();
        let mut saved = IndexMap::new();
        saved.insert("show_oscilloscope".to_string(), "频谱".to_string());
        cfg.plugins.insert("music_player".to_string(), saved);

        assert!(migrate_select_config_values(&mut cfg, std::slice::from_ref(&info)));
        assert_eq!(cfg.plugins["music_player"]["show_oscilloscope"], "spectrum");

        cfg.plugins
            .get_mut("music_player")
            .unwrap()
            .insert("show_oscilloscope".to_string(), "Wave".to_string());
        assert!(migrate_select_config_values(&mut cfg, std::slice::from_ref(&info)));
        assert_eq!(cfg.plugins["music_player"]["show_oscilloscope"], "wave");

        cfg.plugins
            .get_mut("music_player")
            .unwrap()
            .insert("show_oscilloscope".to_string(), "off".to_string());
        assert!(!migrate_select_config_values(&mut cfg, std::slice::from_ref(&info)));
        assert_eq!(cfg.plugins["music_player"]["show_oscilloscope"], "off");

        cfg.plugins
            .get_mut("music_player")
            .unwrap()
            .insert("show_oscilloscope".to_string(), "自定义".to_string());
        assert!(!migrate_select_config_values(&mut cfg, std::slice::from_ref(&info)));
        assert_eq!(cfg.plugins["music_player"]["show_oscilloscope"], "自定义");

        let mut ambiguous = info.clone();
        ambiguous.config_items[0].options = vec!["wave".to_string(), "wave".to_string()];
        cfg.plugins
            .get_mut("music_player")
            .unwrap()
            .insert("show_oscilloscope".to_string(), "波形".to_string());
        assert!(!migrate_select_config_values(&mut cfg, std::slice::from_ref(&ambiguous)));
        assert_eq!(cfg.plugins["music_player"]["show_oscilloscope"], "波形");

        let mut text_info = info.clone();
        text_info.config_items[0].kind = 0;
        cfg.plugins
            .get_mut("music_player")
            .unwrap()
            .insert("show_oscilloscope".to_string(), "频谱".to_string());
        assert!(!migrate_select_config_values(&mut cfg, std::slice::from_ref(&text_info)));
        assert_eq!(cfg.plugins["music_player"]["show_oscilloscope"], "频谱");
    }
}
