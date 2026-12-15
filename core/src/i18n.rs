// =====================================================================
//  core/src/i18n.rs
//  ---------------------------------------------------------------------
//  全应用唯一的多语言管理器（I18nManager）+ t! 宏。
//  常驻监控进程、任务栏、托盘、插件与按需 GPUI 设置界面共用这一份实现与 lang/ 数据。
// =====================================================================

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use serde_json::Value;

const FALLBACK_LOCALE: &str = "en-us";

/// I18n 全局单例管理器
pub struct I18nManager {
    bundles: RwLock<HashMap<String, HashMap<String, HashMap<String, String>>>>,
    current_locale: RwLock<String>,
    system_locale: String,
}

impl I18nManager {
    pub fn instance() -> &'static I18nManager {
        static INSTANCE: OnceLock<I18nManager> = OnceLock::new();
        INSTANCE.get_or_init(|| I18nManager {
            bundles: RwLock::new(HashMap::new()),
            current_locale: RwLock::new(String::new()),
            system_locale: detect_system_locale(),
        })
    }

    pub fn set_locale(&self, locale: &str) {
        *self.current_locale.write().unwrap() = normalize_locale(locale);
    }

    pub fn current_locale() -> String {
        Self::instance().current_locale.read().unwrap().clone()
    }

    pub fn system_locale() -> &'static str {
        &Self::instance().system_locale
    }

    pub fn available_locales() -> Vec<String> {
        let mgr = Self::instance();
        let bundles = mgr.bundles.read().unwrap();
        let mut set: BTreeSet<String> = BTreeSet::new();
        for plugin_bundle in bundles.values() {
            for locale in plugin_bundle.keys() {
                set.insert(locale.clone());
            }
        }
        set.into_iter().collect()
    }

    pub fn load_all(&self, lang_dir: &Path) {
        let mut bundles = self.bundles.write().unwrap();
        bundles.clear();

        let Ok(entries) = std::fs::read_dir(lang_dir) else {
            eprintln!("[i18n] 语言目录不存在: {}", lang_dir.display());
            return;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(plugin_name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string)
            else {
                continue;
            };

            let Ok(lang_files) = std::fs::read_dir(&path) else {
                continue;
            };
            for lang_file in lang_files.flatten() {
                let lang_path = lang_file.path();
                let Some(stem) = lang_path.file_stem().and_then(|n| n.to_str()) else {
                    continue;
                };
                if lang_path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let locale = stem.to_lowercase();

                let Ok(content) = std::fs::read_to_string(&lang_path) else {
                    continue;
                };
                let Ok(json) = serde_json::from_str::<Value>(&content) else {
                    eprintln!("[i18n] JSON 解析失败: {}", lang_path.display());
                    continue;
                };

                let mut flat = HashMap::new();
                flatten_json(&json, "", &mut flat);

                bundles
                    .entry(plugin_name.clone())
                    .or_default()
                    .insert(locale, flat);
            }
        }
    }

    pub fn translate(plugin: &str, key: &str) -> String {
        let mgr = Self::instance();
        let bundles = mgr.bundles.read().unwrap();
        let current = mgr.current_locale.read().unwrap();

        for locale in [current.as_str(), mgr.system_locale.as_str(), FALLBACK_LOCALE] {
            if let Some(plugin_bundle) = bundles.get(plugin) {
                if let Some(locale_bundle) = plugin_bundle.get(locale) {
                    if let Some(value) = locale_bundle.get(key) {
                        return value.clone();
                    }
                }
            }
        }

        key.to_string()
    }

    pub fn matches_any_locale_translation(plugin: &str, key: &str, value: &str) -> bool {
        let mgr = Self::instance();
        let bundles = mgr.bundles.read().unwrap();
        let Some(plugin_bundle) = bundles.get(plugin) else {
            return false;
        };
        plugin_bundle
            .values()
            .any(|locale_map| locale_map.get(key).is_some_and(|v| v == value))
    }
}

pub fn locale_native_name(locale: &str) -> String {
    match locale.to_lowercase().as_str() {
        "zh-cn" => "简体中文".to_string(),
        "zh-tw" => "繁體中文".to_string(),
        "en-us" => "English".to_string(),
        "ja-jp" => "日本語".to_string(),
        "ko-kr" => "한국어".to_string(),
        "es-es" => "Español".to_string(),
        "fr-fr" => "Français".to_string(),
        "de-de" => "Deutsch".to_string(),
        "ru-ru" => "Русский".to_string(),
        "pt-br" => "Português".to_string(),
        _ => locale.to_string(),
    }
}

#[macro_export]
macro_rules! t {
    ($plugin:ident, $key:literal, $($arg:expr),+ $(,)?) => {
        $crate::i18n::translate_formatted(stringify!($plugin), $key, &[$($arg.to_string()),+])
    };
    ($plugin:ident, $key:literal) => {
        $crate::i18n::I18nManager::translate(stringify!($plugin), $key)
    };
    ($key:literal, $($arg:expr),+ $(,)?) => {
        $crate::i18n::translate_formatted("main", $key, &[$($arg.to_string()),+])
    };
    ($key:literal) => {
        $crate::i18n::I18nManager::translate("main", $key)
    };
}

pub fn translate_formatted(plugin: &str, key: &str, args: &[String]) -> String {
    let mut result = I18nManager::translate(plugin, key);
    for (i, arg) in args.iter().enumerate() {
        result = result.replace(&format!("{{{}}}", i), arg);
    }
    result
}

pub fn translate_with_pipe(plugin: &str, key_with_args: &str) -> String {
    if let Some(pipe_pos) = key_with_args.find('|') {
        let (key, args_str) = key_with_args.split_at(pipe_pos);
        let args: Vec<String> = args_str[1..].split('|').map(|s| s.to_string()).collect();
        translate_formatted(plugin, key, &args)
    } else {
        I18nManager::translate(plugin, key_with_args)
    }
}

fn flatten_json(value: &Value, prefix: &str, out: &mut HashMap<String, String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let new_prefix = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{}.{}", prefix, k)
                };
                flatten_json(v, &new_prefix, out);
            }
        }
        Value::String(s) => {
            out.insert(prefix.to_string(), s.clone());
        }
        Value::Number(n) => {
            out.insert(prefix.to_string(), n.to_string());
        }
        Value::Bool(b) => {
            out.insert(prefix.to_string(), b.to_string());
        }
        _ => {}
    }
}

pub fn normalize_locale(raw: &str) -> String {
    let lower = raw.to_lowercase().replace('_', "-");
    let trimmed = lower.trim();
    if trimmed.is_empty() {
        return "zh-cn".to_string();
    }
    if trimmed.starts_with("zh-hans")
        || trimmed == "zh-cn"
        || trimmed == "zh-sg"
        || trimmed == "zh"
    {
        return "zh-cn".to_string();
    }
    if trimmed.starts_with("zh-hant")
        || trimmed == "zh-tw"
        || trimmed == "zh-hk"
        || trimmed == "zh-mo"
    {
        return "zh-tw".to_string();
    }
    if trimmed.starts_with("en") {
        return "en-us".to_string();
    }
    if trimmed.starts_with("ja") {
        return "ja-jp".to_string();
    }
    if trimmed.starts_with("ko") {
        return "ko-kr".to_string();
    }
    if trimmed.starts_with("es") {
        return "es-es".to_string();
    }
    if trimmed.starts_with("fr") {
        return "fr-fr".to_string();
    }
    if trimmed.starts_with("de") {
        return "de-de".to_string();
    }
    if trimmed.starts_with("ru") {
        return "ru-ru".to_string();
    }
    if trimmed.starts_with("pt") {
        return "pt-br".to_string();
    }

    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() >= 2 {
        format!("{}-{}", parts[0], parts[parts.len() - 1])
    } else {
        trimmed.to_string()
    }
}

fn detect_system_locale() -> String {
    let raw = sys_locale::get_locale().unwrap_or_else(|| "zh-cn".to_string());
    normalize_locale(&raw)
}

pub fn find_lang_dir() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            for dir in [exe_dir.join("resources").join("lang"), exe_dir.join("lang")] {
                if dir.is_dir() {
                    return Some(dir);
                }
            }

            let mut current = exe_dir;
            for _ in 0..5 {
                for dir in [
                    current.join("lang"),
                    current.join("app").join("resources").join("lang"),
                    current.join("resources").join("lang"),
                ] {
                    if dir.is_dir() {
                        return Some(dir);
                    }
                }
                match current.parent() {
                    Some(p) => current = p,
                    None => break,
                }
            }
        }
    }

    let lang_dir = PathBuf::from("lang");
    if lang_dir.is_dir() {
        return Some(lang_dir);
    }

    None
}

/// 统一初始化 Rust I18nManager（返回规范化后的 locale 及是否需要回写磁盘）。
pub fn init_from_saved_language(saved_language: &str) -> (String, bool) {
    let mgr = I18nManager::instance();
    if let Some(lang_dir) = find_lang_dir() {
        mgr.load_all(&lang_dir);
    } else {
        eprintln!("[i18n] 警告：未找到 lang 目录，将使用原始 key");
    }

    let mut need_save = false;
    let locale = if saved_language.is_empty() {
        need_save = true;
        I18nManager::system_locale().to_string()
    } else {
        let normalized = normalize_locale(saved_language);
        if normalized != saved_language {
            need_save = true;
        }
        normalized
    };
    mgr.set_locale(&locale);
    (locale, need_save)
}
