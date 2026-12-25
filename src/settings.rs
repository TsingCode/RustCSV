//! 用户设置（目前只有界面语言），保存在系统的应用配置目录：
//! Windows `%APPDATA%\RustCSV\settings.ini`，macOS `~/Library/Application Support/RustCSV/settings.ini`，
//! Linux `~/.config/RustCSV/settings.ini`。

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

fn saved_lang() -> Option<bool> {
    let text = std::fs::read_to_string(settings_path()?).ok()?;
    text.lines().find_map(|l| match l.trim().strip_prefix("lang=")?.trim() {
        "en" => Some(true),
        "zh" => Some(false),
        _ => None,
    })
}

pub fn save_lang(en: bool) {
    if let Some(p) = settings_path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, format!("lang={}\n", if en { "en" } else { "zh" }));
    }
}

/// 启动时的语言：RUSTCSV_LANG 环境变量 > 已保存的选择 > 系统语言。
pub fn initial_lang_en() -> bool {
    if let Ok(v) = std::env::var("RUSTCSV_LANG") {
        return v.to_ascii_lowercase().starts_with("en");
    }
    if let Some(en) = saved_lang() {
        return en;
    }
    // 系统语言不是中文时默认英文
    !sys_locale::get_locale().map(|l| l.to_ascii_lowercase().starts_with("zh")).unwrap_or(true)
}
