// =====================================================================
//  app/src/state.rs
//  ---------------------------------------------------------------------
//  常驻监控进程（MateInfinity.exe）的共享上下文（零 GPUI 依赖）。
// =====================================================================

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use indexmap::IndexMap;
use monitor_plugin_abi::v2::CONFIG_KIND_SELECT;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

use crate::config::{
    alignment_of, save_settings_to_disk, set_alignment, DisplayState, MetricEnabledState,
    PersistenceState, PluginConfigs,
};
use crate::error::AppError;
use crate::monitor::plugin_manager::plugin_handle::SafePluginInfo;
use crate::monitor::plugin_manager::PluginManager;
use crate::monitor::taskbar::engine::Align;
use crate::monitor::wm::{WM_DISPLAY_CHANGED, WM_TRAY_REFRESH};

/// 退出后是否自动重启的标记：0=正常退出，1=普通重启，2=免 UAC 管理员任务重启。
pub const RESTART_NONE: u8 = 0;
pub const RESTART_NORMAL: u8 = 1;
pub const RESTART_ELEVATED: u8 = 2;

pub struct AppContext {
    pub display: Mutex<DisplayState>,
    pub metric: Mutex<MetricEnabledState>,
    pub plugin_configs: Mutex<PluginConfigs>,
    pub theme: Mutex<String>,
    pub plugin_manager: OnceLock<Arc<PluginManager>>,
    pub ipc_stop: Arc<AtomicBool>,
    pub pending_restart: AtomicU8,
}

impl AppContext {
    pub fn new(initial: PersistenceState) -> Arc<Self> {
        Arc::new(Self {
            display: Mutex::new(initial.display),
            metric: Mutex::new(initial.metric),
            plugin_configs: Mutex::new(initial.plugin_configs),
            theme: Mutex::new(initial.theme),
            plugin_manager: OnceLock::new(),
            ipc_stop: Arc::new(AtomicBool::new(false)),
            pending_restart: AtomicU8::new(RESTART_NONE),
        })
    }

    /// 按需打开或置前独立的 GPUI 设置进程 `MateInfinitySettings.exe`。
    pub fn request_show_settings(&self) {
        crate::ipc::open_or_focus_settings_app();
    }

    pub fn notify_plugin_errors(&self) {
        crate::ipc::notify_settings_errors();
    }

    /// 优雅退出主监控进程。
    pub fn request_quit(&self) {
        crate::ipc::close_settings_app();
        self.shutdown_monitor_loop();
    }

    /// 有序退出监控循环并在释放单实例锁后按目标权限重启（保持设置窗口不关闭）。
    pub fn request_restart(&self, elevated: bool) {
        self.pending_restart.store(
            if elevated { RESTART_ELEVATED } else { RESTART_NORMAL },
            Ordering::SeqCst,
        );
        self.shutdown_monitor_loop();
    }

    fn shutdown_monitor_loop(&self) {
        self.ipc_stop.store(true, Ordering::SeqCst);
        crate::ipc::wake_ipc_server();

        if let Some(pm) = self.plugin_manager.get() {
            pm.shutdown_all(Duration::from_millis(1500));
        }
        let hwnd = HWND(crate::monitor::MONITOR_HWND.load(Ordering::Relaxed));
        if hwnd.0 != 0 {
            unsafe {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }

    // ==================== 业务操作 ====================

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

    pub fn get_plugin_load_errors(&self) -> Vec<String> {
        self.plugin_manager
            .get()
            .map(|pm| pm.load_errors())
            .unwrap_or_default()
    }

    pub fn get_metrics(&self) -> IndexMap<String, bool> {
        self.metric.lock().unwrap().metrics.clone()
    }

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

    pub fn get_display_state(&self) -> DisplayState {
        self.display.lock().unwrap().clone()
    }

    pub fn save_display_state(&self, mut state: DisplayState) -> Result<(), AppError> {
        state.cell_width = state.label_width + state.label_gap + state.value_width;
        {
            let mut guard = self.display.lock().unwrap();
            *guard = state.clone();
        }
        let mut params = crate::monitor::taskbar::current_params();
        params.window_height_offset = state.window_height_offset;
        params.window_x_offset = state.window_x_offset;
        params.window_y_offset = state.window_y_offset;
        params.cell_width = state.cell_width as i32;
        params.cell_gap_x = state.cell_gap_x as i32;
        params.position_mode = crate::monitor::taskbar::PositionMode::from_str(&state.position_mode);
        crate::monitor::taskbar::set_params(params);

        let hwnd = HWND(crate::monitor::MONITOR_HWND.load(Ordering::Relaxed));
        if hwnd.0 != 0 {
            unsafe {
                let _ = PostMessageW(hwnd, WM_DISPLAY_CHANGED, WPARAM(0), LPARAM(0));
            }
        }
        save_settings_to_disk(self)
    }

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

    pub fn get_plugin_alignments(&self) -> HashMap<String, String> {
        let guard = self.plugin_configs.lock().unwrap();
        let mut result = HashMap::new();
        if let Some(pm) = self.plugin_manager.get() {
            for info in pm.plugin_infos() {
                if info.abi_version == 2 {
                    let align = match alignment_of(&guard, &info.id) {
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

    pub fn set_plugin_alignment(&self, plugin_id: &str, align_str: &str) -> Result<(), AppError> {
        let align = match align_str {
            PluginConfigs::ALIGNMENT_LEFT => Align::Left,
            PluginConfigs::ALIGNMENT_CENTER => Align::Center,
            PluginConfigs::ALIGNMENT_RIGHT => Align::Right,
            _ => Align::Center,
        };
        {
            let mut guard = self.plugin_configs.lock().unwrap();
            set_alignment(&mut guard, plugin_id, align);
            if let Some(pm) = self.plugin_manager.get() {
                pm.update_alignments(&guard);
            }
        }
        crate::monitor::taskbar::engine::scheduler::invalidate_layout();
        save_settings_to_disk(self)
    }

    pub fn set_language(&self, locale: &str) -> Result<(), AppError> {
        crate::i18n::I18nManager::instance().set_locale(locale);
        save_settings_to_disk(self)?;

        crate::monitor::taskbar::engine::scheduler::invalidate_layout();

        let hwnd = HWND(crate::monitor::MONITOR_HWND.load(Ordering::Relaxed));
        if hwnd.0 != 0 {
            unsafe {
                let _ = PostMessageW(hwnd, WM_TRAY_REFRESH, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }

    pub fn get_theme(&self) -> String {
        self.theme.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn set_theme(&self, theme: &str) -> Result<(), AppError> {
        if let Ok(mut guard) = self.theme.lock() {
            *guard = theme.to_string();
        }
        save_settings_to_disk(self)
    }
}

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
