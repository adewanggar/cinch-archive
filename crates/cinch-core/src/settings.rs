use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;

use crate::model::{
    ActivityLogEntry, AppSettings, ArchiveFormat, CompressionLevel, CompressionProfile,
    FavoriteEntry, PasswordPreset, ZipMethod,
};

pub fn config_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("Cinch");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn load_settings() -> AppSettings {
    let path = config_dir().join("settings.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(s) = serde_json::from_str(&raw) {
            return s;
        }
    }
    AppSettings::default()
}

pub fn save_settings(settings: &AppSettings) -> Result<(), String> {
    let path = config_dir().join("settings.json");
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

pub fn export_settings(dest: &Path) -> Result<(), String> {
    let s = load_settings();
    let json = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?;
    fs::write(dest, json).map_err(|e| e.to_string())
}

pub fn import_settings(src: &Path) -> Result<AppSettings, String> {
    let raw = fs::read_to_string(src).map_err(|e| e.to_string())?;
    let s: AppSettings = serde_json::from_str(&raw).map_err(|e| format!("Invalid settings JSON: {e}"))?;
    save_settings(&s)?;
    Ok(s)
}

pub fn default_profiles() -> Vec<CompressionProfile> {
    vec![
        CompressionProfile {
            id: "default-zip".into(),
            name: "Standard ZIP (Balanced)".into(),
            is_default: true,
            format: ArchiveFormat::Zip,
            compression_level: CompressionLevel::Normal,
            zip_method: ZipMethod::Deflate,
            solid: false,
            recovery_percent: 0,
            create_sfx: false,
            lock_archive: false,
            test_after: false,
            split_volume_bytes: None,
        },
        CompressionProfile {
            id: "cinch-shield".into(),
            name: "Cinch Shield (LZMA + 5% Recovery)".into(),
            is_default: false,
            format: ArchiveFormat::Cinch,
            compression_level: CompressionLevel::Good,
            zip_method: ZipMethod::Lzma,
            solid: false,
            recovery_percent: 5,
            create_sfx: false,
            lock_archive: false,
            test_after: true,
            split_volume_bytes: None,
        },
        CompressionProfile {
            id: "max-7z".into(),
            name: "Ultra 7Z (Solid LZMA2)".into(),
            is_default: false,
            format: ArchiveFormat::SevenZ,
            compression_level: CompressionLevel::Best,
            zip_method: ZipMethod::Lzma,
            solid: true,
            recovery_percent: 0,
            create_sfx: false,
            lock_archive: false,
            test_after: false,
            split_volume_bytes: None,
        },
        CompressionProfile {
            id: "fast-store".into(),
            name: "Store Only (Zero Compression)".into(),
            is_default: false,
            format: ArchiveFormat::Zip,
            compression_level: CompressionLevel::Store,
            zip_method: ZipMethod::Store,
            solid: false,
            recovery_percent: 0,
            create_sfx: false,
            lock_archive: false,
            test_after: false,
            split_volume_bytes: None,
        },
        CompressionProfile {
            id: "split-10mb".into(),
            name: "Split 10 MB Volumes (ZIP)".into(),
            is_default: false,
            format: ArchiveFormat::Zip,
            compression_level: CompressionLevel::Normal,
            zip_method: ZipMethod::Deflate,
            solid: false,
            recovery_percent: 0,
            create_sfx: false,
            lock_archive: false,
            test_after: false,
            split_volume_bytes: Some(10 * 1024 * 1024),
        },
    ]
}

pub fn load_profiles() -> Vec<CompressionProfile> {
    let path = config_dir().join("profiles.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(p) = serde_json::from_str::<Vec<CompressionProfile>>(&raw) {
            if !p.is_empty() {
                return p;
            }
        }
    }
    default_profiles()
}

pub fn save_profiles(profiles: &[CompressionProfile]) -> Result<(), String> {
    let path = config_dir().join("profiles.json");
    let json = serde_json::to_string_pretty(profiles).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

pub fn load_favorites() -> Vec<FavoriteEntry> {
    let path = config_dir().join("favorites.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(f) = serde_json::from_str(&raw) {
            return f;
        }
    }
    let mut defaults = Vec::new();
    if let Some(dl) = dirs::download_dir() {
        defaults.push(FavoriteEntry {
            id: "fav-downloads".into(),
            name: "Downloads".into(),
            path: dl.to_string_lossy().to_string(),
            description: "User downloads folder".into(),
        });
    }
    if let Some(doc) = dirs::document_dir() {
        defaults.push(FavoriteEntry {
            id: "fav-documents".into(),
            name: "Documents".into(),
            path: doc.to_string_lossy().to_string(),
            description: "User documents folder".into(),
        });
    }
    if let Some(desk) = dirs::desktop_dir() {
        defaults.push(FavoriteEntry {
            id: "fav-desktop".into(),
            name: "Desktop".into(),
            path: desk.to_string_lossy().to_string(),
            description: "Desktop folder".into(),
        });
    }
    defaults
}

pub fn save_favorites(favs: &[FavoriteEntry]) -> Result<(), String> {
    let path = config_dir().join("favorites.json");
    let json = serde_json::to_string_pretty(favs).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

pub fn load_passwords() -> Vec<PasswordPreset> {
    let path = config_dir().join("passwords.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(p) = serde_json::from_str(&raw) {
            return p;
        }
    }
    Vec::new()
}

pub fn save_passwords(pwds: &[PasswordPreset]) -> Result<(), String> {
    let path = config_dir().join("passwords.json");
    let json = serde_json::to_string_pretty(pwds).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

pub fn append_log(level: &str, operation: &str, message: &str) {
    let path = config_dir().join("activity_log.json");
    let mut entries = load_log();
    entries.push(ActivityLogEntry {
        timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        level: level.to_string(),
        operation: operation.to_string(),
        message: message.to_string(),
    });
    if entries.len() > 500 {
        let drain = entries.len() - 500;
        entries.drain(0..drain);
    }
    if let Ok(json) = serde_json::to_string_pretty(&entries) {
        let _ = fs::write(path, json);
    }
}

pub fn load_log() -> Vec<ActivityLogEntry> {
    let path = config_dir().join("activity_log.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(v) = serde_json::from_str(&raw) {
            return v;
        }
    }
    Vec::new()
}

pub fn clear_log() -> Result<(), String> {
    let path = config_dir().join("activity_log.json");
    fs::write(path, "[]").map_err(|e| e.to_string())
}

pub fn push_recent_archive(archive_path: &str) {
    let mut s = load_settings();
    s.recent_archives.retain(|p| !p.eq_ignore_ascii_case(archive_path));
    s.recent_archives.insert(0, archive_path.to_string());
    s.recent_archives.truncate(15);
    let _ = save_settings(&s);
}
