//! 多國語言（i18n）載入、系統語言自動偵測與文字查詢模組。
//!
//! - 內建支援：`en`（英文，預設回退）、`zh-TW`（繁體中文）、`ja`（日文）。
//! - 啟動時優先讀取環境變數 `INSV_LANG` 或設定檔 `language`，若為 `"auto"` 則自動偵測作業系統語言。
//! - 優先從執行檔旁的 `locales/<lang>.json` 或目前工作目錄的 `locales/<lang>.json` 載入外部語言檔；
//!   若外部檔案不存在或缺少特定鍵值，則自動回退至編譯期內建的語言檔與英文預設值。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

const EMBEDDED_EN: &str = include_str!("../locales/en.json");
const EMBEDDED_ZH_TW: &str = include_str!("../locales/zh-TW.json");
const EMBEDDED_JA: &str = include_str!("../locales/ja.json");

/// 支援的介面語言。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    En,
    ZhTw,
    Ja,
}

impl Language {
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub const ALL: &'static [Language] = &[Language::En, Language::ZhTw, Language::Ja];

    /// 對應的語言檔案代碼（BCP 47）。
    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::ZhTw => "zh-TW",
            Language::Ja => "ja",
        }
    }

    /// 顯示於語言切換選單的原生名稱。
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn native_name(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::ZhTw => "繁體中文",
            Language::Ja => "日本語",
        }
    }

    fn embedded_json(self) -> &'static str {
        match self {
            Language::En => EMBEDDED_EN,
            Language::ZhTw => EMBEDDED_ZH_TW,
            Language::Ja => EMBEDDED_JA,
        }
    }
}

struct I18nState {
    lang: Language,
    catalog: BTreeMap<String, String>,
    fallback: BTreeMap<String, String>,
}

fn global_state() -> &'static RwLock<I18nState> {
    static STATE: OnceLock<RwLock<I18nState>> = OnceLock::new();
    STATE.get_or_init(|| {
        let fallback = load_catalog(Language::En);
        let lang = detect_initial_language(None);
        let catalog = if lang == Language::En {
            fallback.clone()
        } else {
            load_catalog(lang)
        };
        RwLock::new(I18nState {
            lang,
            catalog,
            fallback,
        })
    })
}

/// 解析語言代碼（如 `"en"`, `"zh-TW"`, `"zh_HK"`, `"ja-JP"`）。
/// 不認識或非支援的語言一律回傳 `None`。
pub fn parse_language_tag(raw: &str) -> Option<Language> {
    let cleaned = raw
        .trim()
        .split('.')
        .next()
        .unwrap_or("")
        .split('@')
        .next()
        .unwrap_or("")
        .replace('_', "-")
        .to_ascii_lowercase();
    if cleaned.is_empty() || cleaned == "auto" || cleaned == "c" || cleaned == "posix" {
        return None;
    }
    if cleaned == "en" || cleaned.starts_with("en-") {
        return Some(Language::En);
    }
    if cleaned == "ja" || cleaned.starts_with("ja-") {
        return Some(Language::Ja);
    }
    if matches!(
        cleaned.as_str(),
        "zh-tw" | "zh-hk" | "zh-mo" | "zh-hant"
    ) || cleaned.starts_with("zh-hant-")
        || cleaned.starts_with("zh-tw-")
        || cleaned.starts_with("zh-hk-")
        || cleaned.starts_with("zh-mo-")
    {
        return Some(Language::ZhTw);
    }
    None
}

/// 偵測目前作業系統語言；若無法辨識或不在支援清單內，預設回退為英文（`Language::En`）。
pub fn detect_system_language() -> Language {
    #[cfg(target_os = "windows")]
    {
        if let Some(lang) = detect_windows_ui_language() {
            return lang;
        }
    }

    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(key) {
            if let Some(lang) = parse_language_tag(&val) {
                return lang;
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(lang) = detect_macos_ui_language() {
            return lang;
        }
    }

    Language::En
}

#[cfg(target_os = "windows")]
fn detect_windows_ui_language() -> Option<Language> {
    extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    let primary = lang_id & 0x03ff;
    match primary {
        0x09 => Some(Language::En),
        0x11 => Some(Language::Ja),
        0x04 => {
            // Traditional Chinese: TW (0x0404), HK (0x0c04), MO (0x1404)
            match lang_id {
                0x0404 | 0x0c04 | 0x1404 => Some(Language::ZhTw),
                _ => Some(Language::En),
            }
        }
        _ => None,
    }
}

#[cfg(target_os = "macos")]
fn detect_macos_ui_language() -> Option<Language> {
    let output = crate::process_util::command_no_window("defaults")
        .args(["read", "-g", "AppleLanguages"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        let trimmed = line.trim().trim_matches(|c| c == '"' || c == ',' || c == '(' || c == ')');
        if trimmed.is_empty() {
            continue;
        }
        if let Some(lang) = parse_language_tag(trimmed) {
            return Some(lang);
        }
        // 第一個明確的系統偏好語言不支援時直接回退英文
        return Some(Language::En);
    }
    None
}

/// 依 `INSV_LANG` 環境變數 → 設定檔 `language` → 作業系統語言的順序決定實際使用語言。
pub fn detect_initial_language(config_lang: Option<&str>) -> Language {
    if let Ok(env_val) = std::env::var("INSV_LANG") {
        if let Some(lang) = parse_language_tag(&env_val) {
            return lang;
        }
    }
    if let Some(cfg_val) = config_lang {
        if let Some(lang) = parse_language_tag(cfg_val) {
            return lang;
        }
    }
    detect_system_language()
}

/// 初始化或重設全域語言（支援 `"auto"`、`en`、`zh-TW`、`ja`）。
pub fn init_language(config_lang: Option<&str>) -> Language {
    let target = detect_initial_language(config_lang);
    set_language(target);
    target
}

/// 立即切換全域語言並載入對應語言檔。
pub fn set_language(lang: Language) {
    let fallback = load_catalog(Language::En);
    let catalog = if lang == Language::En {
        fallback.clone()
    } else {
        load_catalog(lang)
    };
    if let Ok(mut state) = global_state().write() {
        state.lang = lang;
        state.catalog = catalog;
        state.fallback = fallback;
    }
}

/// 取得目前啟用的語言。
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn current_language() -> Language {
    global_state()
        .read()
        .map(|s| s.lang)
        .unwrap_or(Language::En)
}

/// 依鍵值查詢翻譯字串；找不到時回退英文，再找不到則回傳鍵值本身。
pub fn t(key: &str) -> String {
    if let Ok(state) = global_state().read() {
        if let Some(val) = state.catalog.get(key) {
            return val.clone();
        }
        if let Some(val) = state.fallback.get(key) {
            return val.clone();
        }
    }
    key.to_string()
}

/// 依鍵值查詢翻譯字串並取代具名佔位符（例如 `{count}`）。
pub fn tf(key: &str, args: &[(&str, &str)]) -> String {
    let mut text = t(key);
    for (name, val) in args {
        text = text.replace(&format!("{{{name}}}"), val);
    }
    text
}

/// 載入指定語言的翻譯表：以編譯期內建 JSON 為基底，若有外部 `locales/<lang>.json` 則覆寫其鍵值。
pub fn load_catalog(lang: Language) -> BTreeMap<String, String> {
    let mut map: BTreeMap<String, String> =
        serde_json::from_str(lang.embedded_json()).unwrap_or_default();
    if let Some(ext_path) = find_external_locale_file(lang) {
        if let Ok(raw) = fs::read_to_string(&ext_path) {
            if let Ok(ext_map) = serde_json::from_str::<BTreeMap<String, String>>(&raw) {
                map.extend(ext_map);
            }
        }
    }
    map
}

fn find_external_locale_file(lang: Language) -> Option<PathBuf> {
    let file_name = format!("{}.json", lang.code());
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join("locales").join(&file_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let cwd_candidate = Path::new("locales").join(&file_name);
    if cwd_candidate.is_file() {
        return Some(cwd_candidate);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_language_tags_and_rejects_others() {
        assert_eq!(parse_language_tag("en"), Some(Language::En));
        assert_eq!(parse_language_tag("en_US.UTF-8"), Some(Language::En));
        assert_eq!(parse_language_tag("zh-TW"), Some(Language::ZhTw));
        assert_eq!(parse_language_tag("zh_HK.UTF-8"), Some(Language::ZhTw));
        assert_eq!(parse_language_tag("zh-Hant-TW"), Some(Language::ZhTw));
        assert_eq!(parse_language_tag("ja"), Some(Language::Ja));
        assert_eq!(parse_language_tag("ja_JP.UTF-8"), Some(Language::Ja));
        assert_eq!(parse_language_tag("auto"), None);
        assert_eq!(parse_language_tag("fr_FR.UTF-8"), None);
        assert_eq!(parse_language_tag("C"), None);
    }

    #[test]
    fn embedded_locales_parse_and_share_all_keys() {
        let en: BTreeMap<String, String> = serde_json::from_str(EMBEDDED_EN).expect("en.json valid");
        let zh: BTreeMap<String, String> =
            serde_json::from_str(EMBEDDED_ZH_TW).expect("zh-TW.json valid");
        let ja: BTreeMap<String, String> = serde_json::from_str(EMBEDDED_JA).expect("ja.json valid");

        for key in en.keys() {
            assert!(zh.contains_key(key), "zh-TW.json missing key: {key}");
            assert!(ja.contains_key(key), "ja.json missing key: {key}");
        }
    }

    #[test]
    fn tf_replaces_placeholders() {
        set_language(Language::En);
        let msg = tf("stitch.found_count", &[("count", "42")]);
        assert!(msg.contains("42"));
    }
}
