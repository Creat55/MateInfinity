use std::{
    fs,
    path::{Path, PathBuf},
};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

use crate::error::AppError;

pub const APP_IDENTIFIER: &str = "com.creatwu.mateinfinity";

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct DisplayState {
    pub window_x: i32,
    pub window_y: i32,
    pub window_height: u32,

    pub font_size: u32,
    pub font_family: String,
    pub text_color: String,
    pub label_color: String,
    pub warn_color: String,
    pub danger_color: String,

    pub warn_level: u32,
    pub danger_level: u32,

    pub window_height_offset: i32,
    pub window_x_offset: i32,
    pub window_y_offset: i32,

    pub cell_width: u32,
    pub label_width: u32,
    pub label_gap: u32,
    pub value_width: u32,
    pub cell_height: u32,
    pub cell_gap_x: u32,
    pub cell_gap_y: u32,

    pub position_mode: String,
    pub target_monitor: String,
}

impl Default for DisplayState {
    fn default() -> Self {
        Self {
            window_x: 0,
            window_y: 0,
            window_height: 48,
            font_size: 12,
            font_family: "Microsoft YaHei".into(),
            text_color: "#FFFFFF".into(),
            label_color: "#CCCCCC".into(),
            warn_color: "#FFA500".into(),
            danger_color: "#FF0000".into(),
            warn_level: 50,
            danger_level: 80,

            window_height_offset: 0,
            window_x_offset: -4,
            window_y_offset: 0,

            cell_width: 100,
            label_width: 36,
            label_gap: 2,
            value_width: 62,
            cell_height: 18,
            cell_gap_x: 4,
            cell_gap_y: 2,
            position_mode: String::new(),
            target_monitor: String::new(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MetricEnabledState {
    pub metrics: IndexMap<String, bool>,
}

impl Default for MetricEnabledState {
    /// 默认启用的插件、显示开关与指标展示顺序（直接对齐 v1.0 推荐布局）。
    fn default() -> Self {
        let mut metrics = IndexMap::new();
        for (k, v) in [
            ("sysinfo$cpu_usage", true),
            ("sysinfo$cpu_temp", true),
            ("nvidia_gpu$power", true),
            ("nvidia_gpu$temp", true),
            ("sysinfo$net_download", true),
            ("sysinfo$net_upload", true),
            ("clipboard$clipboard", true),
            ("music_player$music_player", true),
            ("weather$weather", true),
            ("sysinfo$cpu_power", false),
            ("sysinfo$mem_usage", false),
            ("mic_camera_monitor$mic_camera_monitor", false),
            ("nvidia_gpu$usage", false),
            ("nvidia_gpu$mem_used", false),
            ("nvidia_gpu$mem_total", false),
            ("nvidia_gpu$mem_usage", false),
            ("sysinfo$mem_used", false),
            ("sysinfo$mem_total", false),
            ("sysinfo$cpu_freq", false),
            ("sysinfo$disk_read", false),
            ("sysinfo$disk_write", false),
            ("sysinfo$disk_temp", false),
        ] {
            metrics.insert(k.to_string(), v);
        }
        Self { metrics }
    }
}

impl MetricEnabledState {
    pub fn to_metric_key(escaped_plugin: &str, escaped_metric: &str) -> String {
        format!("{}${}", escaped_plugin, escaped_metric)
    }
    pub fn parse_key(key: &str) -> Option<(&str, &str)> {
        let mut parts = key.split('$');
        Some((parts.next()?, parts.next()?))
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PluginConfigs {
    pub plugins: IndexMap<String, IndexMap<String, String>>,
}

impl Default for PluginConfigs {
    /// 通用插件默认配置（不含个人本地音乐路径与私人城市名）。
    fn default() -> Self {
        let mut plugins: IndexMap<String, IndexMap<String, String>> = IndexMap::new();

        let mut music = IndexMap::new();
        music.insert("include_subdirectories".into(), "1".into());
        music.insert("show_oscilloscope".into(), "spectrum".into());
        plugins.insert("music_player".into(), music);

        let mut weather = IndexMap::new();
        weather.insert(Self::ALIGNMENT_KEY.into(), Self::ALIGNMENT_RIGHT.into());
        weather.insert("source".into(), "open_meteo".into());
        plugins.insert("weather".into(), weather);

        let mut mic_cam = IndexMap::new();
        mic_cam.insert(Self::ALIGNMENT_KEY.into(), Self::ALIGNMENT_RIGHT.into());
        plugins.insert("mic_camera_monitor".into(), mic_cam);

        let mut clipboard = IndexMap::new();
        clipboard.insert("history_budget_mb".into(), "256".into());
        plugins.insert("clipboard".into(), clipboard);

        Self { plugins }
    }
}

impl PluginConfigs {
    pub const ALIGNMENT_KEY: &'static str = "plugin_alignments";
    pub const ALIGNMENT_LEFT: &'static str = "left";
    pub const ALIGNMENT_RIGHT: &'static str = "right";
    pub const ALIGNMENT_CENTER: &'static str = "center";

    /// 读取某 v2 插件对齐字符串（`"left"` / `"center"` / `"right"`，默认 `"right"`）。
    pub fn alignment_str_of(&self, plugin_id: &str) -> &'static str {
        match self
            .plugins
            .get(plugin_id)
            .and_then(|m| m.get(Self::ALIGNMENT_KEY))
            .map(String::as_str)
        {
            Some(Self::ALIGNMENT_LEFT) => Self::ALIGNMENT_LEFT,
            Some(Self::ALIGNMENT_CENTER) => Self::ALIGNMENT_CENTER,
            _ => Self::ALIGNMENT_RIGHT,
        }
    }

    pub fn set_alignment_str(&mut self, plugin_id: &str, align: &str) {
        let v = match align {
            Self::ALIGNMENT_LEFT => Self::ALIGNMENT_LEFT,
            Self::ALIGNMENT_CENTER => Self::ALIGNMENT_CENTER,
            _ => Self::ALIGNMENT_RIGHT,
        };
        self.plugins
            .entry(plugin_id.to_string())
            .or_default()
            .insert(Self::ALIGNMENT_KEY.to_string(), v.to_string());
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistenceState {
    pub display: DisplayState,
    pub metric: MetricEnabledState,
    pub plugin_configs: PluginConfigs,
    pub language: String,
    pub theme: String,
}

impl Default for PersistenceState {
    fn default() -> Self {
        Self {
            display: DisplayState::default(),
            metric: MetricEnabledState::default(),
            plugin_configs: PluginConfigs::default(),
            language: String::new(),
            theme: String::new(),
        }
    }
}

const LEGACY_CONFIG_DIR: &str = "com.creatwu.mate8";

fn migrate_legacy_config_dir(new_dir: &Path) {
    static MIGRATED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    MIGRATED.get_or_init(|| {
        if new_dir.exists() {
            return;
        }
        let Some(parent) = new_dir.parent() else {
            return;
        };
        let legacy = parent.join(LEGACY_CONFIG_DIR);
        if !legacy.is_dir() {
            return;
        }
        match copy_dir_recursive(&legacy, new_dir) {
            Ok(()) => eprintln!("[config] 已从旧配置目录迁移: {}", legacy.display()),
            Err(e) => eprintln!("[config] 旧配置迁移失败（将使用默认配置）: {e}"),
        }
    });
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

pub fn app_config_dir() -> Result<PathBuf, AppError> {
    let roaming = roaming_appdata_dir()
        .ok_or_else(|| AppError::BusinessLogic(crate::t!("error.config_dir")))?;
    let dir = roaming.join(APP_IDENTIFIER);
    migrate_legacy_config_dir(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn roaming_appdata_dir() -> Option<PathBuf> {
    unsafe {
        if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None) {
            let s = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0 as *const std::ffi::c_void));
            if let Some(path) = s.filter(|p| !p.is_empty()) {
                return Some(PathBuf::from(path));
            }
        }
    }
    std::env::var_os("APPDATA").map(PathBuf::from)
}

pub fn get_config_path() -> Result<PathBuf, AppError> {
    Ok(app_config_dir()?.join("settings.json"))
}

pub fn load_settings() -> PersistenceState {
    let load_task = || -> Option<PersistenceState> {
        let path = get_config_path().ok()?;
        let content = fs::read_to_string(&path).ok()?;
        serde_json::from_str::<PersistenceState>(&content).ok()
    };
    load_task().unwrap_or_default()
}

pub fn save_persistence_state(settings: &PersistenceState) -> Result<(), AppError> {
    let path = get_config_path()?;
    let json = serde_json::to_string_pretty(settings)?;
    fs::write(path, json)?;
    Ok(())
}
