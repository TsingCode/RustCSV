//! 用户设置（界面语言、深 / 浅主题），保存在系统的应用配置目录：
//! Windows `%APPDATA%\RustCSV\settings.ini`，macOS `~/Library/Application Support/RustCSV/settings.ini`，
//! Linux `~/.config/RustCSV/settings.ini`。格式为每行一个 `key=value`。

use std::path::PathBuf;

fn settings_path() -> Option<PathBuf> {
    let dir = if cfg!(target_os = "windows") {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(std::env::var_os("HOME")?).join("Library").join("Application Support")
    } else {
        match std::env::var_os("XDG_CONFIG_HOME") {
            Some(d) => PathBuf::from(d),
            None => PathBuf::from(std::env::var_os("HOME")?).join(".config"),
        }
    };
    Some(dir.join("RustCSV").join("settings.ini"))
}

fn read_all() -> Vec<(String, String)> {
    let Some(text) = settings_path().and_then(|p| std::fs::read_to_string(p).ok()) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

fn get(key: &str) -> Option<String> {
    read_all().into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// 更新一项设置，其余保持不变。
fn set(key: &str, value: &str) {
    let Some(p) = settings_path() else {
        return;
    };
    let mut all = read_all();
    match all.iter_mut().find(|(k, _)| k == key) {
        Some(e) => e.1 = value.to_string(),
        None => all.push((key.to_string(), value.to_string())),
    }
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text: String = all.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    let _ = std::fs::write(p, text);
}

// ---- 界面语言 ----------------------------------------------------

pub fn save_lang(en: bool) {
    set("lang", if en { "en" } else { "zh" });
}

/// 启动时的语言：RUSTCSV_LANG 环境变量 > 已保存的选择 > 系统语言（非中文系统默认英文）。
pub fn initial_lang_en() -> bool {
    if let Ok(v) = std::env::var("RUSTCSV_LANG") {
        return v.to_ascii_lowercase().starts_with("en");
    }
    match get("lang").as_deref() {
        Some("en") => return true,
        Some("zh") => return false,
        _ => {}
    }
    !sys_locale::get_locale().map(|l| l.to_ascii_lowercase().starts_with("zh")).unwrap_or(true)
}

// ---- 深 / 浅主题 --------------------------------------------------

pub fn save_theme(light: bool) {
    set("theme", if light { "light" } else { "dark" });
}

/// 启动时的主题：RUSTCSV_LIGHT 环境变量 > 已保存的选择 > 系统外观（system_light）。
pub fn initial_theme_light(system_light: bool) -> bool {
    if std::env::var("RUSTCSV_LIGHT").is_ok() {
        return true;
    }
    match get("theme").as_deref() {
        Some("light") => true,
        Some("dark") => false,
        _ => system_light,
    }
}
