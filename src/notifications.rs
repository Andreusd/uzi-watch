//! Desktop and optional Telegram notifications for UziWatch.

use crate::config::{AppConfig, notification_icon_path};
use serde_json::json;
use std::process::{Command, Stdio};
use std::time::Duration;
use tracing::debug;

/// Send notifications via desktop `notify-send` and optionally Telegram Bot API.
pub async fn send_notification(
    cfg: &AppConfig,
    http: &reqwest::Client,
    title: &str,
    message: &str,
) {
    // 1. Desktop Notification
    if cfg.notify_desktop {
        let icon_path = notification_icon_path();
        let result = Command::new("notify-send")
            .args(["-a", "UziWatch", "-i", &icon_path, title, message])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();

        if let Err(err) = result {
            debug!("Desktop notification error: {}", err);
        }
    }

    // 2. Optional Telegram Notification
    let tg_token = cfg.telegram_token.trim();
    let tg_chat_id = cfg.telegram_chat_id.trim();
    if !tg_token.is_empty() && !tg_chat_id.is_empty() {
        let url = format!("https://api.telegram.org/bot{tg_token}/sendMessage");
        let payload = json!({
            "chat_id": tg_chat_id,
            "text": format!("*{title}*\n{message}"),
            "parse_mode": "Markdown",
        });

        match http
            .post(&url)
            .timeout(Duration::from_secs(10))
            .json(&payload)
            .send()
            .await
        {
            Ok(resp) if !resp.status().is_success() => {
                debug!("Telegram notification returned HTTP {}", resp.status());
            }
            Err(err) => {
                debug!("Telegram notification error: {}", err);
            }
            Ok(_) => {}
        }
    }
}
