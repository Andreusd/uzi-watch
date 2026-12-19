//! Configuration management for UziWatch.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

fn default_plex_url() -> String {
    "http://127.0.0.1:32400".to_string()
}

fn default_qbittorrent_url() -> String {
    "http://localhost:8080".to_string()
}

fn default_ahead_count() -> usize {
    2
}

fn default_watched_threshold() -> f64 {
    0.90
}

fn default_poll_interval_sec() -> u64 {
    8
}

fn default_true() -> bool {
    true
}

fn default_web_bind() -> String {
    "0.0.0.0".to_string()
}

fn default_web_port() -> u16 {
    8004
}

fn default_shows_path() -> String {
    home_dir()
        .join("Documents")
        .join("Torrent")
        .join("Shows")
        .to_string_lossy()
        .to_string()
}

fn default_movies_path() -> String {
    home_dir()
        .join("Documents")
        .join("Torrent")
        .join("Movies")
        .to_string_lossy()
        .to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_plex_url")]
    pub plex_url: String,
    #[serde(default)]
    pub plex_token: String,
    #[serde(default = "default_qbittorrent_url")]
    pub qbittorrent_url: String,
    #[serde(default = "default_ahead_count")]
    pub ahead_count: usize,
    #[serde(default = "default_watched_threshold")]
    pub watched_threshold: f64,
    #[serde(default = "default_poll_interval_sec")]
    pub poll_interval_sec: u64,
    #[serde(default = "default_true")]
    pub notify_desktop: bool,
    #[serde(default = "default_true")]
    pub enable_tray: bool,
    #[serde(default)]
    pub telegram_token: String,
    #[serde(default)]
    pub telegram_chat_id: String,
    #[serde(default = "default_true")]
    pub web_enabled: bool,
    #[serde(default = "default_web_bind")]
    pub web_bind: String,
    #[serde(default = "default_web_port")]
    pub web_port: u16,
    #[serde(default = "default_true")]
    pub web_tls: bool,
    #[serde(default = "default_true")]
    pub web_require_pin: bool,
    #[serde(default = "default_shows_path")]
    pub default_shows_path: String,
    #[serde(default = "default_movies_path")]
    pub default_movies_path: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            plex_url: default_plex_url(),
            plex_token: String::new(),
            qbittorrent_url: default_qbittorrent_url(),
            ahead_count: default_ahead_count(),
            watched_threshold: default_watched_threshold(),
            poll_interval_sec: default_poll_interval_sec(),
            notify_desktop: default_true(),
            enable_tray: default_true(),
            telegram_token: String::new(),
            telegram_chat_id: String::new(),
            web_enabled: default_true(),
            web_bind: default_web_bind(),
            web_port: default_web_port(),
            web_tls: default_true(),
            web_require_pin: default_true(),
            default_shows_path: default_shows_path(),
            default_movies_path: default_movies_path(),
        }
    }
}

impl AppConfig {
    pub fn plex_base_url(&self) -> &str {
        self.plex_url.trim_end_matches('/')
    }

    pub fn qb_base_url(&self) -> &str {
        self.qbittorrent_url.trim_end_matches('/')
    }

    pub fn plex_web_url(&self) -> String {
        let base = self.plex_base_url();
        if base.is_empty() {
            return "http://127.0.0.1:32400/web".to_string();
        }
        if base.ends_with("/web") {
            base.to_string()
        } else {
            format!("{base}/web")
        }
    }

    pub fn plex_ws_url(&self) -> String {
        let base = self.plex_base_url();
        let ws_base = if let Some(rest) = base.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = base.strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            format!("ws://{base}")
        };
        format!(
            "{ws_base}/:/websockets/notifications?X-Plex-Token={}",
            self.plex_token
        )
    }

    pub fn web_scheme(&self) -> &'static str {
        if self.web_tls { "https" } else { "http" }
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn config_dir() -> PathBuf {
    home_dir().join(".config").join("uziwatch")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn legacy_config_paths() -> Vec<PathBuf> {
    let base = home_dir().join(".config");
    vec![
        base.join("uziplex").join("config.json"),
        base.join("plex-stream-monitor").join("config.json"),
        base.join("plex-auto-downloader").join("config.json"),
    ]
}

pub fn project_root() -> PathBuf {
    if let Ok(env_root) = std::env::var("UZIWATCH_PROJECT_ROOT")
        && !env_root.trim().is_empty()
    {
        return PathBuf::from(env_root);
    }

    let default_proj = home_dir()
        .join("Documents")
        .join("Projects")
        .join("UziWatch");
    if default_proj.join("icons").is_dir() {
        return default_proj;
    }

    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1) {
            if ancestor.join("icons").is_dir() {
                return ancestor.to_path_buf();
            }
        }
    }

    default_proj
}

pub fn icons_dir() -> PathBuf {
    project_root().join("icons")
}

pub fn notification_icon_path() -> String {
    let cfg_base = home_dir().join(".config");
    let candidates = [
        cfg_base.join("uziwatch").join("plex-icon.png"),
        icons_dir().join("uziwatch.png"),
        cfg_base.join("uziplex").join("plex-icon.png"),
        cfg_base.join("plex-stream-monitor").join("plex-icon.png"),
        cfg_base.join("plex-auto-downloader").join("plex-icon.png"),
    ];

    for path in candidates {
        if path.is_file() {
            return path.to_string_lossy().to_string();
        }
    }

    "qbittorrent".to_string()
}

pub fn load_config() -> AppConfig {
    let primary = config_path();
    let legacy = legacy_config_paths();
    load_config_with_fallbacks(&primary, &legacy)
}

pub fn load_config_with_fallbacks(primary: &Path, legacy_paths: &[PathBuf]) -> AppConfig {
    if primary.exists() {
        return read_config_file(primary).unwrap_or_default();
    }

    for legacy in legacy_paths {
        if legacy.exists()
            && let Some(cfg) = read_config_file(legacy)
        {
            info!(
                "Migrating legacy config from {} to {}",
                legacy.display(),
                primary.display()
            );
            if let Err(err) = save_config_to(&cfg, primary) {
                warn!(
                    "Could not write migrated config to {}: {}",
                    primary.display(),
                    err
                );
            }
            if let (Some(src_dir), Some(dst_dir)) = (legacy.parent(), primary.parent()) {
                let src_icon = src_dir.join("plex-icon.png");
                let dst_icon = dst_dir.join("plex-icon.png");
                if src_icon.is_file() && !dst_icon.exists() {
                    let _ = fs::copy(src_icon, dst_icon);
                }
            }
            return cfg;
        }
    }

    let cfg = AppConfig::default();
    let _ = save_config_to(&cfg, primary);
    cfg
}

fn read_config_file(path: &Path) -> Option<AppConfig> {
    match fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<AppConfig>(&raw) {
            Ok(cfg) => Some(cfg),
            Err(err) => {
                warn!("Failed to parse config {}: {}", path.display(), err);
                None
            }
        },
        Err(err) => {
            warn!("Failed to read config {}: {}", path.display(), err);
            None
        }
    }
}

pub fn save_config(cfg: &AppConfig) -> std::io::Result<()> {
    save_config_to(cfg, &config_path())
}

pub fn save_config_to(cfg: &AppConfig, path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut json = serde_json::to_string_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    json.push('\n');
    fs::write(path, json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn default_config_and_urls() {
        let cfg = AppConfig {
            plex_url: "http://127.0.0.1:32400/".to_string(),
            plex_token: "abc123".to_string(),
            qbittorrent_url: "http://localhost:8080/".to_string(),
            ..AppConfig::default()
        };

        assert_eq!(cfg.plex_base_url(), "http://127.0.0.1:32400");
        assert_eq!(cfg.qb_base_url(), "http://localhost:8080");
        assert_eq!(cfg.plex_web_url(), "http://127.0.0.1:32400/web");
        assert_eq!(cfg.web_port, 8004);
        assert!(cfg.web_tls);
        assert!(cfg.web_require_pin);
        assert_eq!(
            cfg.plex_ws_url(),
            "ws://127.0.0.1:32400/:/websockets/notifications?X-Plex-Token=abc123"
        );

        let tls_cfg = AppConfig {
            plex_url: "https://plex.example.com".to_string(),
            plex_token: "tok".to_string(),
            ..AppConfig::default()
        };
        assert_eq!(
            tls_cfg.plex_ws_url(),
            "wss://plex.example.com/:/websockets/notifications?X-Plex-Token=tok"
        );
    }

    #[test]
    fn migrates_legacy_config_automatically() {
        let tmp = TempDir::new().unwrap();
        let primary = tmp.path().join("uziwatch").join("config.json");
        let legacy = tmp.path().join("uziplex").join("config.json");

        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        fs::write(
            &legacy,
            r#"{
                "plex_url": "http://192.168.1.50:32400",
                "plex_token": "secret-token",
                "ahead_count": 3,
                "watched_threshold": 0.85
            }"#,
        )
        .unwrap();

        let cfg = load_config_with_fallbacks(&primary, std::slice::from_ref(&legacy));
        assert_eq!(cfg.plex_url, "http://192.168.1.50:32400");
        assert_eq!(cfg.plex_token, "secret-token");
        assert_eq!(cfg.ahead_count, 3);
        assert!((cfg.watched_threshold - 0.85).abs() < f64::EPSILON);
        assert!(cfg.enable_tray);
        assert!(cfg.notify_desktop);
        assert!(cfg.web_enabled);
        assert_eq!(cfg.web_port, 8004);
        assert!(primary.exists(), "Primary config should be created on migration");
    }
}
