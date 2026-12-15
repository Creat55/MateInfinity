// =====================================================================
//  app/src/i18n.rs
//  ---------------------------------------------------------------------
//  全应用唯一的多语言管理器（I18nManager）+ t! 宏。
//  GPUI 设置界面、任务栏监控条、系统托盘、系统弹窗、错误提示与所有插件
//  全部共用这一份 Rust 内存翻译表，零同步、零重复维护。
//
//  设计要点：
//  1. 单例模式（OnceLock），整个进程共享一份翻译数据
//  2. RwLock 保护，读多写少（翻译查询是高频操作，只在启动/切换语言时写）
//  3. 降级链：当前语言 → 系统语言 → en-us → key 本身
//  4. 插件维度隔离：每个插件（含 "main"）有独立的翻译表
//  5. JSON 扁平化：加载时把嵌套 JSON {"a":{"b":"v"}} → {"a.b":"v"}
//  6. 大小写不敏感：locale 统一转小写存储和查找
//
//  t! 宏用法：
//    t!("common.save")              → main 插件，无参数
//    t!("toast.saved", 5)           → main 插件，带 format 参数
//    t!(weather_plugin, "misc.weekday_0")  → 指定插件，无参数
//    t!(weather_plugin, "misc.period", x)  → 指定插件，带参数
// =====================================================================

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use serde_json::Value;

/// 回退语言（最终兜底）
const FALLBACK_LOCALE: &str = "en-us";

/// I18n 全局单例管理器
pub struct I18nManager {
    /// plugin_name → locale(小写) → (扁平 key → 翻译值)
    bundles: RwLock<HashMap<String, HashMap<String, HashMap<String, String>>>>,
    /// 当前语言（小写，如 "zh-cn"）
    current_locale: RwLock<String>,
    /// 系统语言（小写，首次启动时检测）
    system_locale: String,
}

impl I18nManager {
    /// 获取全局单例
    pub fn instance() -> &'static I18nManager {
        static INSTANCE: OnceLock<I18nManager> = OnceLock::new();
        INSTANCE.get_or_init(|| I18nManager {
            bundles: RwLock::new(HashMap::new()),
            current_locale: RwLock::new(String::new()),
            system_locale: detect_system_locale(),
        })
    }

    /// 设置当前语言（标准化并小写存储）
    pub fn set_locale(&self, locale: &str) {
        *self.current_locale.write().unwrap() = normalize_locale(locale);
    }

    /// 获取当前语言
    pub fn current_locale() -> String {
        Self::instance().current_locale.read().unwrap().clone()
    }

    /// 获取系统语言
    pub fn system_locale() -> &'static str {
        &Self::instance().system_locale
    }

    /// 遍历所有已加载插件，收集出现过的所有 locale（去重 + 排序）。
    ///
    /// 用于语言选择器：只显示 `lang/` 目录里实际存在的语言。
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

    /// 从指定目录加载所有语言文件。
    ///
    /// 目录结构：
    ///   {lang_dir}/
    ///     main/
    ///       zh-cn.json
    ///       en-us.json
    ///     weather_plugin/
    ///       zh-cn.json
    ///     ...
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
            let plugin_name = match path.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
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

    /// 翻译查询（核心方法，被 `t!` 宏与 UI/任务栏/托盘/插件共用）。
    ///
    /// 降级链：current_locale → system_locale → "en-us" → 返回 key 本身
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

    /// 判断 `value` 是否等于指定插件的 `key` 在任一已加载语言下的翻译结果。
    ///
    /// 仅用于历史 SELECT 配置值的反解迁移（零批量克隆）。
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

/// 获取 locale 的原生显示名称（每种语言用自身文字书写；未命中返回原 code）。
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

// ---------------------------------------------------------------------
// t! 宏
// ---------------------------------------------------------------------

/// 多语言翻译宏。
///
/// # 用法
///   `t!("common.save")`                     → main 插件，无参数
///   `t!("toast.saved", 5)`                  → main 插件，带参数（替换 `{0}`）
///   `t!(weather_plugin, "misc.weekday_0")`  → 指定插件，无参数
///   `t!(weather_plugin, "misc.period", x)`  → 指定插件，带参数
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

/// 运行时格式化翻译模板：将 `{0}`, `{1}`, ... 替换为实际参数。
pub fn translate_formatted(plugin: &str, key: &str, args: &[String]) -> String {
    let mut result = I18nManager::translate(plugin, key);
    for (i, arg) in args.iter().enumerate() {
        result = result.replace(&format!("{{{}}}", i), arg);
    }
    result
}

/// 翻译可能带管道分隔参数的 key（格式：`"key|arg0|arg1|..."`）。
pub fn translate_with_pipe(plugin: &str, key_with_args: &str) -> String {
    if let Some(pipe_pos) = key_with_args.find('|') {
        let (key, args_str) = key_with_args.split_at(pipe_pos);
        let args: Vec<String> = args_str[1..].split('|').map(|s| s.to_string()).collect();
        translate_formatted(plugin, key, &args)
    } else {
        I18nManager::translate(plugin, key_with_args)
    }
}

// ---------------------------------------------------------------------
// 内部工具函数
// ---------------------------------------------------------------------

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

/// 将操作系统或配置返回的各平台语言代码（如 Windows 的 `zh-Hans-CN`、`zh_CN`）
/// 标准化为规范 locale 键名（如 `zh-cn`、`zh-tw`、`en-us`）。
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

/// 查找 `lang` 目录路径。
///
/// 适配开机自启动（CWD 为 `C:\Windows\system32`）、便携部署、安装包与开发模式：
/// 1. `<exe_dir>/resources/lang` 或 `<exe_dir>/lang`
/// 2. `<exe_dir>` 向上回溯（`target/{debug,release}` → 仓库根）寻找 `lang/`、`app/resources/lang/`、`resources/lang/`
/// 3. 当前工作目录 `lang/` 兜底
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
