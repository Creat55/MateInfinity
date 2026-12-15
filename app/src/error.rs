use thiserror::Error;
use windows::core::Error as WinError;

/// 应用统一错误类型。
///
/// `#[error("...")]` 用于内部 stderr/日志输出；界面展示文案通过 [`AppError::localized_message`]
/// 走统一 Rust `I18nManager`（`t!()` 宏）按当前语言实时翻译。
#[derive(Debug, Error)]
pub enum AppError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Windows API Error: {0}")]
    WinApi(#[from] WinError),

    #[error("Startup failed: {0}")]
    StartupFailed(String),

    #[error("Business logic error: {0}")]
    BusinessLogic(String),

    #[error("Plugin error: {0}")]
    PluginError(String),

    #[error("Plugin load error: {0}")]
    PluginLoadError(#[from] libloading::Error),
}

impl AppError {
    /// 按当前界面语言返回面向用户的本地化错误说明。
    pub fn localized_message(&self) -> String {
        match self {
            AppError::Io(e) => crate::t!("error.io", e),
            AppError::Json(e) => crate::t!("error.io", e),
            AppError::WinApi(e) => crate::t!("error.windows_api", e),
            AppError::StartupFailed(s) => crate::t!("error.startup", s),
            AppError::BusinessLogic(s) => crate::t!("error.business", s),
            AppError::PluginError(s) => crate::t!("error.plugin", s),
            AppError::PluginLoadError(e) => crate::t!("error.plugin_load", e),
        }
    }
}
