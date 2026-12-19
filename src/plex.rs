//! Plex Media Server HTTP API client and real-time WebSocket notification listener.

use crate::bridge::Bridge;
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, error, info, warn};

#[derive(Debug, Clone, Serialize)]
pub struct PlexSession {
    pub media_type: String,
    pub show_title: String,
    pub episode_title: String,
    pub season: u32,
    pub episode: u32,
    pub duration: u64,
    pub view_offset: u64,
    pub player_title: Option<String>,
    pub state: Option<String>,
}

impl PlexSession {
    pub fn progress(&self) -> f64 {
        if self.duration == 0 {
            0.0
        } else {
            (self.view_offset as f64) / (self.duration as f64)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsEvent {
    pub rating_key: String,
    pub view_offset: Option<u64>,
}

fn value_as_u64(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::Number(n) => n.as_u64().or_else(|| n.as_i64().and_then(|i| u64::try_from(i).ok())),
        Value::String(s) => s.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn value_as_u32(v: Option<&Value>) -> Option<u32> {
    value_as_u64(v).and_then(|n| u32::try_from(n).ok())
}

fn value_as_string(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn parse_plex_item(item: &Value) -> Option<PlexSession> {
    let media_type = value_as_string(item.get("type")).unwrap_or_default();
    let show_title = value_as_string(item.get("grandparentTitle")).unwrap_or_default();
    let episode_title = value_as_string(item.get("title")).unwrap_or_default();
    let season = value_as_u32(item.get("parentIndex")).unwrap_or(1);
    let episode = value_as_u32(item.get("index")).unwrap_or(1);
    let duration = value_as_u64(item.get("duration")).unwrap_or(0);
    let view_offset = value_as_u64(item.get("viewOffset")).unwrap_or(0);

    let player = item.get("Player");
    let player_title = player.and_then(|p| value_as_string(p.get("title")));
    let state = player.and_then(|p| value_as_string(p.get("state")));

    Some(PlexSession {
        media_type,
        show_title,
        episode_title,
        season,
        episode,
        duration,
        view_offset,
        player_title,
        state,
    })
}

pub fn parse_ws_notification(text: &str) -> Vec<WsEvent> {
    let Ok(data) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let Some(container) = data.get("NotificationContainer") else {
        return Vec::new();
    };
    let ntype = container
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();

    let mut events = Vec::new();

    match ntype {
        "playing" => {
            if let Some(items) = container
                .get("PlaySessionStateNotification")
                .and_then(Value::as_array)
            {
                for item in items {
                    if let Some(rk) = value_as_string(item.get("ratingKey")) {
                        events.push(WsEvent {
                            rating_key: rk,
                            view_offset: value_as_u64(item.get("viewOffset")),
                        });
                    }
                }
            }
        }
        "timeline" => {
            if let Some(items) = container.get("TimelineEntry").and_then(Value::as_array) {
                for item in items {
                    if let Some(rk) = value_as_string(item.get("itemID")) {
                        events.push(WsEvent {
                            rating_key: rk,
                            view_offset: value_as_u64(item.get("time")),
                        });
                    }
                }
            }
        }
        _ => {}
    }

    events
}

pub struct PlexClient<'a> {
    base_url: String,
    token: String,
    http: &'a reqwest::Client,
}

impl<'a> PlexClient<'a> {
    pub fn new(base_url: &str, token: &str, http: &'a reqwest::Client) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            http,
        }
    }

    pub async fn get_active_sessions(&self) -> Result<Vec<PlexSession>, String> {
        let url = format!("{}/status/sessions", self.base_url);
        let resp = self
            .http
            .get(&url)
            .header("X-Plex-Token", &self.token)
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Plex sessions request failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("Plex sessions returned HTTP {}", resp.status()));
        }

        let data: Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed parsing Plex sessions JSON: {e}"))?;

        let items = data
            .get("MediaContainer")
            .and_then(|c| c.get("Metadata"))
            .and_then(Value::as_array);

        let sessions = match items {
            Some(arr) => arr.iter().filter_map(parse_plex_item).collect(),
            None => Vec::new(),
        };

        Ok(sessions)
    }

    pub async fn get_metadata(&self, rating_key: &str) -> Result<Option<PlexSession>, String> {
        let url = format!("{}/library/metadata/{rating_key}", self.base_url);
        let resp = self
            .http
            .get(&url)
            .header("X-Plex-Token", &self.token)
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Plex metadata request failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("Plex metadata returned HTTP {}", resp.status()));
        }

        let data: Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed parsing Plex metadata JSON: {e}"))?;

        let first = data
            .get("MediaContainer")
            .and_then(|c| c.get("Metadata"))
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(parse_plex_item);

        Ok(first)
    }
}

/// Real-time Plex WebSocket notification loop with automatic reconnect and keepalive ping.
pub async fn websocket_loop(bridge: Arc<Bridge>, mut shutdown_rx: watch::Receiver<bool>) {
    loop {
        if *shutdown_rx.borrow() {
            break;
        }

        let cfg = bridge.config();
        let ws_url = cfg.plex_ws_url();
        info!("Connecting to Plex WebSocket: {}", cfg.plex_base_url());

        let connect_res = tokio::select! {
            res = tokio_tungstenite::connect_async(&ws_url) => res,
            _ = shutdown_rx.changed() => break,
        };

        match connect_res {
            Ok((ws_stream, _)) => {
                info!("Connected to Plex WebSocket successfully.");
                bridge.set_plex_online(true);

                let (mut writer, mut reader) = ws_stream.split();
                let mut ping_interval = tokio::time::interval(Duration::from_secs(20));
                ping_interval.tick().await; // consume immediate first tick
                let mut awaiting_pong = false;

                loop {
                    tokio::select! {
                        _ = shutdown_rx.changed() => {
                            let _ = writer.send(Message::Close(None)).await;
                            return;
                        }
                        _ = ping_interval.tick() => {
                            if awaiting_pong {
                                warn!("Plex WebSocket ping timeout (20s). Reconnecting...");
                                break;
                            }
                            if let Err(err) = writer.send(Message::Ping(Vec::new().into())).await {
                                warn!("Plex WebSocket ping send error: {}. Reconnecting...", err);
                                break;
                            }
                            awaiting_pong = true;
                        }
                        msg = reader.next() => {
                            match msg {
                                Some(Ok(Message::Text(text))) => {
                                    awaiting_pong = false;
                                    let events = parse_ws_notification(text.as_str());
                                    if !events.is_empty() {
                                        let cfg_now = bridge.config();
                                        let plex = PlexClient::new(
                                            cfg_now.plex_base_url(),
                                            &cfg_now.plex_token,
                                            bridge.http(),
                                        );
                                        for ev in events {
                                            match plex.get_metadata(&ev.rating_key).await {
                                                Ok(Some(mut meta)) => {
                                                    if let Some(offset) = ev.view_offset {
                                                        meta.view_offset = offset;
                                                    }
                                                    bridge.handle_session(meta).await;
                                                }
                                                Ok(None) => {}
                                                Err(err) => debug!(
                                                    "Failed to query metadata for {}: {}",
                                                    ev.rating_key, err
                                                ),
                                            }
                                        }
                                    }
                                }
                                Some(Ok(Message::Pong(_))) => {
                                    awaiting_pong = false;
                                }
                                Some(Ok(Message::Ping(payload))) => {
                                    let _ = writer.send(Message::Pong(payload)).await;
                                }
                                Some(Ok(Message::Close(_))) => {
                                    warn!("Plex WebSocket closed by server. Reconnecting in 10s...");
                                    break;
                                }
                                Some(Ok(_)) => {}
                                Some(Err(err)) => {
                                    warn!("Plex WebSocket error: {}. Reconnecting in 10s...", err);
                                    break;
                                }
                                None => {
                                    warn!("Plex WebSocket stream ended. Reconnecting in 10s...");
                                    break;
                                }
                            }
                        }
                    }
                }

                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                    _ = shutdown_rx.changed() => break,
                }
            }
            Err(err) => {
                error!("Plex WebSocket connection error: {}. Retrying in 15s...", err);
                bridge.set_plex_online(false);
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                    _ = shutdown_rx.changed() => break,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_playing_and_timeline_ws_notifications() {
        let playing = r#"{
            "NotificationContainer": {
                "type": "playing",
                "PlaySessionStateNotification": [
                    {"ratingKey": "42", "viewOffset": 1800000, "state": "playing"}
                ]
            }
        }"#;
        let evs = parse_ws_notification(playing);
        assert_eq!(
            evs,
            vec![WsEvent {
                rating_key: "42".to_string(),
                view_offset: Some(1800000),
            }]
        );

        let timeline = r#"{
            "NotificationContainer": {
                "type": "timeline",
                "TimelineEntry": [
                    {"itemID": 99, "time": "2500000"}
                ]
            }
        }"#;
        let evs = parse_ws_notification(timeline);
        assert_eq!(
            evs,
            vec![WsEvent {
                rating_key: "99".to_string(),
                view_offset: Some(2500000),
            }]
        );
    }

    #[test]
    fn parses_plex_episode_metadata_with_mixed_types() {
        let item = serde_json::json!({
            "type": "episode",
            "grandparentTitle": "Dexter",
            "title": "Crocodile",
            "parentIndex": "1",
            "index": 2,
            "duration": 3000000,
            "viewOffset": 2750000,
            "Player": { "title": "Samsung TV", "state": "playing" }
        });

        let sess = parse_plex_item(&item).unwrap();
        assert_eq!(sess.media_type, "episode");
        assert_eq!(sess.show_title, "Dexter");
        assert_eq!(sess.season, 1);
        assert_eq!(sess.episode, 2);
        assert!((sess.progress() - (2750000.0 / 3000000.0)).abs() < 1e-6);
        assert_eq!(sess.player_title.as_deref(), Some("Samsung TV"));
    }
}
