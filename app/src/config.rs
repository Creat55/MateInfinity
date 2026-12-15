// =====================================================================
//  app/src/config.rs
//  ---------------------------------------------------------------------
//  复用 `mateinfinity_core::config`，补充常驻进程内存快照存盘与 Align 映射辅助。
// =====================================================================

pub use mateinfinity_core::config::{
    load_settings, DisplayState, MetricEnabledState, PersistenceState, PluginConfigs,
};

use crate::error::AppError;
use crate::monitor::taskbar::engine::Align;
use crate::state::AppContext;

/// 将 `PluginConfigs` 中的对齐字符串解析为渲染引擎的 `Align`。
pub fn alignment_of(cfg: &PluginConfigs, plugin_id: &str) -> Align {
    match cfg.alignment_str_of(plugin_id) {
        PluginConfigs::ALIGNMENT_LEFT => Align::Left,
        PluginConfigs::ALIGNMENT_CENTER => Align::Center,
        _ => Align::Right,
    }
}

/// 写入某 v2 插件的文字对齐。
pub fn set_alignment(cfg: &mut PluginConfigs, plugin_id: &str, align: Align) {
    let s = match align {
        Align::Left => PluginConfigs::ALIGNMENT_LEFT,
        Align::Center => PluginConfigs::ALIGNMENT_CENTER,
        Align::Right => PluginConfigs::ALIGNMENT_RIGHT,
    };
    cfg.set_alignment_str(plugin_id, s);
}

/// 把常驻进程内存中的全局状态保存到 `settings.json`。
pub fn save_settings_to_disk(ctx: &AppContext) -> Result<(), AppError> {
    let settings = PersistenceState {
        display: ctx.display.lock().unwrap().clone(),
        metric: ctx.metric.lock().unwrap().clone(),
        plugin_configs: ctx.plugin_configs.lock().map(|g| g.clone()).unwrap_or_default(),
        language: crate::i18n::I18nManager::current_locale(),
        theme: ctx.theme.lock().map(|g| g.clone()).unwrap_or_default(),
    };
    mateinfinity_core::config::save_persistence_state(&settings)
}
