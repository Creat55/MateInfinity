use std::{
    fs,
    path::{Path, PathBuf},
};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

use crate::error::AppError;
use crate::monitor::taskbar::engine::Align;

/// 与旧版 Tauri 保持 100% 一致的 `%APPDATA%` 子目录名，确保升级后配置无缝延续。
pub const APP_IDENTIFIER: &str = "com.creatwu.mateinfinity";

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct DisplayState {
    pub window_x: i32,
    pub window_y: i32,
    pub window_height: u32,

    pub font_size: u32,
    /// 字体族（如 "Microsoft YaHei" / "Consolas"），渲染时按此值重建字体
    pub font_family: String,
    pub text_color: String,
    pub label_color: String,
    pub warn_color: String,
    pub danger_color: String,

    pub warn_level: u32,
    pub danger_level: u32,

    // ---- 任务栏内位置偏移（逻辑像素，100% DPI）----
    /// 任务栏高度方向的"嵌入"偏移：window_height = taskbar_height - window_height_offset。
    pub window_height_offset: i32,
    /// 横向偏移：叠加到最终窗口 x 坐标，正值右移，负值左移。
    pub window_x_offset: i32,
    /// 纵向偏移：叠加到最终窗口 y 坐标，正值下移，负值上移。
    pub window_y_offset: i32,

    // ---- 单元格尺寸（逻辑像素，100% DPI，渲染时按 DPI 缩放）----
    /// 单元格内部固定三段：[label][label_gap][value+unit]
    /// cell_width = label_width + label_gap + value_width
    pub cell_width: u32,
    pub label_width: u32,
    pub label_gap: u32,
    pub value_width: u32,
    pub cell_height: u32,
    pub cell_gap_x: u32,
    pub cell_gap_y: u32,

    /// 任务栏定位模式：
    ///   ""      → 未初始化（首次启动时自动检测并写入 "icons" 或 "tray"）
    ///   "icons" → 图标区左侧（推荐 Win11 居中方案）
    ///   "tray"  → 托盘区左侧（推荐老版本 Windows 7/8/10）
    pub position_mode: String,

    /// 目标显示器设备名（如 `\\.\DISPLAY2`；空字符串表示跟随主显示器 `Shell_TrayWnd`）。
    /// 目标副屏离线或未开启副屏任务栏时自动回退到主屏，恢复后自动迁回。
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
            window_x_offset: 0,
            window_y_offset: 0,

            cell_width: 96,
            label_width: 36,
            label_gap: 4,
            value_width: 56,
            cell_height: 18,
            cell_gap_x: 4,
            cell_gap_y: 2,
            position_mode: String::new(),
            target_monitor: String::new(),
        }
    }
}

impl DisplayState {
    /// 将 "#RRGGBB" 转为 Win32 COLORREF（0x00BBGGRR）
    pub fn hex_to_colorref(hex: &str) -> u32 {
        let hex = hex.trim_start_matches('#');
        match u32::from_str_radix(hex, 16) {
            Ok(c) => {
                let r = (c >> 16) & 0xFF;
                let g = (c >> 8) & 0xFF;
                let b = c & 0xFF;
                (b << 16) | (g << 8) | r
            }
            Err(_) => 0x00FFFFFF,
        }
    }

    pub fn text_colorref(&self) -> u32 {
        Self::hex_to_colorref(&self.text_color)
    }
    pub fn label_colorref(&self) -> u32 {
        Self::hex_to_colorref(&self.label_color)
    }
    pub fn warn_colorref(&self) -> u32 {
        Self::hex_to_colorref(&self.warn_color)
    }
    pub fn danger_colorref(&self) -> u32 {
        Self::hex_to_colorref(&self.danger_color)
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct MetricEnabledState {
    /// metric 开关 + 渲染顺序（IndexMap 插入顺序即从左到右渲染顺序）。
    pub metrics: IndexMap<String, bool>,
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

/// v2/v3 插件配置存储：plugin_id → (config_key → value)。
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct PluginConfigs {
    pub plugins: IndexMap<String, IndexMap<String, String>>,
}

impl PluginConfigs {
    /// 文字对齐在 config 中占用的特殊 key（不推送给插件，仅宿主使用）。
    pub const ALIGNMENT_KEY: &'static str = "plugin_alignments";
    pub const ALIGNMENT_LEFT: &'static str = "left";
    pub const ALIGNMENT_RIGHT: &'static str = "right";
    pub const ALIGNMENT_CENTER: &'static str = "center";

    /// 读取某 v2 插件的文字对齐。未保存或值非法时回退到 Right。
    pub fn alignment_of(&self, plugin_id: &str) -> Align {
        self.plugins
            .get(plugin_id)
            .and_then(|m| m.get(Self::ALIGNMENT_KEY))
            .and_then(|v| match v.as_str() {
                Self::ALIGNMENT_LEFT => Some(Align::Left),
                Self::ALIGNMENT_CENTER => Some(Align::Center),
                Self::ALIGNMENT_RIGHT => Some(Align::Right),
                _ => None,
            })
            .unwrap_or(Align::Right)
    }

    /// 写入某 v2 插件的文字对齐。
    pub fn set_alignment(&mut self, plugin_id: &str, align: Align) {
        let v = match align {
            Align::Left => Self::ALIGNMENT_LEFT,
            Align::Center => Self::ALIGNMENT_CENTER,
            Align::Right => Self::ALIGNMENT_RIGHT,
        };
        self.plugins
            .entry(plugin_id.to_string())
            .or_default()
            .insert(Self::ALIGNMENT_KEY.to_string(), v.to_string());
    }
}

/// 持久化到 `settings.json` 的完整配置快照。
#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistenceState {
    pub display: DisplayState,
    pub metric: MetricEnabledState,
    pub plugin_configs: PluginConfigs,
    /// 当前界面语言（小写 locale，如 "zh-cn"）。空字符串表示首次启动，自动使用系统语言。
    pub language: String,
    /// 设置界面主题（"" 跟随系统，"light" 浅色，"dark" 深色）。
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

/// 旧版 identifier（`com.creatwu.mate8`）对应的配置目录名，仅用于一次性迁移。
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

/// 获取应用配置目录 `%APPDATA%\com.creatwu.mateinfinity`。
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

/// 获取 `settings.json` 完整路径。
pub fn get_config_path() -> Result<PathBuf, AppError> {
    Ok(app_config_dir()?.join("settings.json"))
}

/// 从磁盘加载配置（文件不存在或解析失败返回 Default）。
pub fn load_settings() -> PersistenceState {
    let load_task = || -> Option<PersistenceState> {
        let path = get_config_path().ok()?;
        let content = fs::read_to_string(&path).ok()?;
        serde_json::from_str::<PersistenceState>(&content).ok()
    };
    load_task().unwrap_or_default()
}

/// 把内存中的全局状态保存到 `settings.json`。
pub fn save_settings_to_disk(ctx: &crate::state::AppContext) -> Result<(), AppError> {
    let display = ctx.display.lock().unwrap().clone();
    let metric = ctx.metric.lock().unwrap().clone();
    let plugin_configs = ctx.plugin_configs.lock().map(|g| g.clone()).unwrap_or_default();
    let language = crate::i18n::I18nManager::current_locale();
    let theme = ctx.theme.lock().map(|g| g.clone()).unwrap_or_default();

    let settings = PersistenceState {
        display,
        metric,
        plugin_configs,
        language,
        theme,
    };

    let path = get_config_path()?;
    let json = serde_json::to_string_pretty(&settings)?;
    fs::write(path, json)?;
    Ok(())
}
