//! Core playback-to-qBittorrent bridge state and polling loop for UziWatch.

use crate::config::{AppConfig, config_path, load_config, save_config};
use crate::notifications::send_notification;
use crate::plex::{PlexClient, PlexSession};
use crate::qbittorrent::{
    FileSelection, QBittorrentClient, QueueOutcome, find_matching_torrent,
    select_next_episode_files,
};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Notify, watch};
use tracing::{debug, error, info, warn};

const HANDLED_TTL: Duration = Duration::from_secs(7200); // 2 hours
const PLAYBACK_STALE_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOADING_BADGE_DURATION: Duration = Duration::from_secs(15);
const MAX_QUEUE_HISTORY: usize = 20;

#[derive(Debug, Clone, Serialize)]
pub struct PlaybackSnapshot {
    pub show: String,
    pub season: u32,
    pub ep: u32,
    pub progress_pct: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueueHistoryEntry {
    pub timestamp: u64,
    pub show: String,
    pub season: u32,
    pub files: Vec<String>,
    pub source: String, // "auto" | "manual"
}

#[derive(Debug, Clone)]
pub struct BridgeSnapshot {
    pub plex_online: bool,
    pub current_playback: Option<PlaybackSnapshot>,
    pub active_sessions: Vec<PlexSession>,
    pub last_queued: Option<String>,
    pub queue_history: Vec<QueueHistoryEntry>,
    pub recently_queued: bool,
    pub ahead_count: usize,
    pub watched_threshold: f64,
    pub plex_web_url: String,
}

struct PlaybackInfo {
    show: String,
    season: u32,
    ep: u32,
    progress_pct: f64,
    updated_at: Instant,
}

struct BridgeState {
    handled_episodes: HashMap<(String, u32, u32), Instant>,
    current_playback: Option<PlaybackInfo>,
    active_sessions: Vec<PlexSession>,
    last_queued: Option<String>,
    last_queued_at: Option<Instant>,
    queue_history: VecDeque<QueueHistoryEntry>,
    plex_online: bool,
    cfg_mtime: Option<SystemTime>,
}

pub struct Bridge {
    config: StdMutex<AppConfig>,
    http: reqwest::Client,
    state: StdMutex<BridgeState>,
    tray_notify: Arc<Notify>,
}

fn read_cfg_mtime() -> Option<SystemTime> {
    fs::metadata(config_path())
        .ok()
        .and_then(|m| m.modified().ok())
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Bridge {
    pub fn new(config: AppConfig) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("UziWatch/", env!("CARGO_PKG_VERSION")))
            .cookie_store(true)
            .build()
            .expect("valid reqwest client");

        Self {
            config: StdMutex::new(config),
            http,
            state: StdMutex::new(BridgeState {
                handled_episodes: HashMap::new(),
                current_playback: None,
                active_sessions: Vec::new(),
                last_queued: None,
                last_queued_at: None,
                queue_history: VecDeque::with_capacity(MAX_QUEUE_HISTORY),
                plex_online: true,
                cfg_mtime: read_cfg_mtime(),
            }),
            tray_notify: Arc::new(Notify::new()),
        }
    }

    pub fn config(&self) -> AppConfig {
        self.config.lock().unwrap().clone()
    }

    pub fn update_config(&self, new_cfg: AppConfig) -> std::io::Result<()> {
        save_config(&new_cfg)?;
        *self.config.lock().unwrap() = new_cfg;
        self.state.lock().unwrap().cfg_mtime = read_cfg_mtime();
        self.tray_notify.notify_one();
        Ok(())
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn tray_notify(&self) -> Arc<Notify> {
        self.tray_notify.clone()
    }

    pub fn reload_config_if_changed(&self) {
        let mtime = read_cfg_mtime();
        let changed = {
            let mut st = self.state.lock().unwrap();
            if st.cfg_mtime != mtime {
                st.cfg_mtime = mtime;
                true
            } else {
                false
            }
        };

        if changed {
            let fresh = load_config();
            info!(
                "Reloaded configuration (ahead_count={}, watched_threshold={:.0}%)",
                fresh.ahead_count,
                fresh.watched_threshold * 100.0
            );
            *self.config.lock().unwrap() = fresh;
            self.tray_notify.notify_one();
        }
    }

    pub fn set_plex_online(&self, online: bool) {
        let changed = {
            let mut st = self.state.lock().unwrap();
            if st.plex_online != online {
                st.plex_online = online;
                if !online {
                    st.active_sessions.clear();
                }
                true
            } else {
                false
            }
        };
        if changed {
            self.tray_notify.notify_one();
        }
    }

    pub fn set_active_sessions(&self, sessions: Vec<PlexSession>) {
        self.state.lock().unwrap().active_sessions = sessions;
    }

    pub fn record_queue_event(&self, show: String, season: u32, files: Vec<String>, source: &str) {
        let summary = if season > 0 {
            format!("{show} S{season:02} ({} eps)", files.len())
        } else {
            format!("{show} ({} eps)", files.len())
        };
        let entry = QueueHistoryEntry {
            timestamp: now_unix_secs(),
            show,
            season,
            files,
            source: source.to_string(),
        };
        {
            let mut st = self.state.lock().unwrap();
            st.last_queued = Some(summary);
            st.last_queued_at = Some(Instant::now());
            st.queue_history.push_front(entry);
            while st.queue_history.len() > MAX_QUEUE_HISTORY {
                st.queue_history.pop_back();
            }
        }
        self.tray_notify.notify_one();
    }

    pub fn snapshot(&self) -> BridgeSnapshot {
        let cfg = self.config();
        let st = self.state.lock().unwrap();
        let now = Instant::now();

        let current_playback = st.current_playback.as_ref().and_then(|p| {
            if now.duration_since(p.updated_at) <= PLAYBACK_STALE_TIMEOUT {
                Some(PlaybackSnapshot {
                    show: p.show.clone(),
                    season: p.season,
                    ep: p.ep,
                    progress_pct: p.progress_pct,
                })
            } else {
                None
            }
        });

        let recently_queued = st
            .last_queued_at
            .is_some_and(|t| now.duration_since(t) <= DOWNLOADING_BADGE_DURATION);

        BridgeSnapshot {
            plex_online: st.plex_online,
            current_playback,
            active_sessions: st.active_sessions.clone(),
            last_queued: st.last_queued.clone(),
            queue_history: st.queue_history.iter().cloned().collect(),
            recently_queued,
            ahead_count: cfg.ahead_count,
            watched_threshold: cfg.watched_threshold,
            plex_web_url: cfg.plex_web_url(),
        }
    }

    pub fn clean_old_handled(&self) {
        let now = Instant::now();
        let cleared_playback = {
            let mut st = self.state.lock().unwrap();
            st.handled_episodes
                .retain(|_, ts| now.duration_since(*ts) < HANDLED_TTL);

            if st
                .current_playback
                .as_ref()
                .is_some_and(|p| now.duration_since(p.updated_at) > PLAYBACK_STALE_TIMEOUT)
            {
                st.current_playback = None;
                true
            } else {
                false
            }
        };

        if cleared_playback {
            self.tray_notify.notify_one();
        }
    }

    /// Process a single Plex playback session.
    pub async fn handle_session(&self, session: PlexSession) {
        if session.media_type != "episode" {
            return;
        }
        if session.show_title.is_empty() || session.duration == 0 {
            return;
        }

        let progress = session.progress();
        let pct = progress * 100.0;
        let cfg = self.config();
        let key = (
            session.show_title.to_lowercase(),
            session.season,
            session.episode,
        );

        let (should_notify_tray, should_trigger) = {
            let mut st = self.state.lock().unwrap();
            let now = Instant::now();
            let mut tray_dirty = false;

            if progress < 0.99 {
                let prev_same = st.current_playback.as_ref().is_some_and(|p| {
                    p.show == session.show_title
                        && p.season == session.season
                        && p.ep == session.episode
                        && (p.progress_pct.round() as i32) == (pct.round() as i32)
                });
                st.current_playback = Some(PlaybackInfo {
                    show: session.show_title.clone(),
                    season: session.season,
                    ep: session.episode,
                    progress_pct: pct,
                    updated_at: now,
                });
                if !prev_same {
                    tray_dirty = true;
                }
            }

            let trigger = if progress >= cfg.watched_threshold {
                if let std::collections::hash_map::Entry::Vacant(e) = st.handled_episodes.entry(key)
                {
                    e.insert(now);
                    true
                } else {
                    false
                }
            } else {
                false
            };

            (tray_dirty, trigger)
        };

        if should_notify_tray {
            self.tray_notify.notify_one();
        }

        if should_trigger {
            if let Err(err) = self
                .trigger_next_episodes(&session.show_title, session.season, session.episode)
                .await
            {
                error!("Error advancing next episodes in qBittorrent: {}", err);
            }
        }
    }

    /// Find matching torrent and queue the next upcoming episodes in qBittorrent.
    pub async fn trigger_next_episodes(
        &self,
        show_title: &str,
        season_num: u32,
        watched_ep: u32,
    ) -> Result<QueueOutcome, String> {
        let cfg = self.config();
        info!(
            "Watched threshold reached: '{}' S{:02}E{:02}. Checking qBittorrent for next episodes...",
            show_title, season_num, watched_ep
        );

        let qb = QBittorrentClient::new(cfg.qb_base_url(), &self.http);

        let torrents = qb.get_torrents().await?;
        let Some(target_torrent) = find_matching_torrent(&torrents, show_title, season_num) else {
            warn!(
                "No torrent found in qBittorrent matching show '{}'",
                show_title
            );
            return Ok(QueueOutcome::NoMatchingTorrent);
        };

        let thash = target_torrent.hash.clone();
        let tname = target_torrent.name.clone();
        info!("Matched torrent: '{}' ({})", tname, thash);

        let files = qb.get_torrent_files(&thash).await?;
        let selection = select_next_episode_files(&files, season_num, watched_ep, cfg.ahead_count);

        let targets = match selection {
            FileSelection::ToQueue(list) => list,
            FileSelection::AlreadyActiveOrDone(count) => {
                info!(
                    "All upcoming episodes for S{:02} are already marked/downloaded ({} active).",
                    season_num, count
                );
                return Ok(QueueOutcome::AlreadyHandled {
                    torrent_name: tname,
                    already_active: count,
                });
            }
            FileSelection::NotPresentInSeasonPack => {
                info!(
                    "Upcoming episodes after E{:02} not found in torrent '{}' (season ended or files not present).",
                    watched_ep, tname
                );
                return Ok(QueueOutcome::NoUpcomingFiles {
                    torrent_name: tname,
                });
            }
            FileSelection::NoneRemaining => {
                info!("All upcoming episodes are already downloading or downloaded!");
                return Ok(QueueOutcome::NoUpcomingFiles {
                    torrent_name: tname,
                });
            }
        };

        let indices: Vec<usize> = targets.iter().map(|(idx, _)| *idx).collect();
        qb.set_file_priority(&thash, &indices, 1).await?;
        qb.start_or_resume_torrent(&thash).await;

        let mut ep_names = Vec::with_capacity(targets.len());
        for (idx, fname) in &targets {
            info!("--> Queued for download: [{}] {}", idx, fname);
            ep_names.push(fname.clone());
        }

        self.record_queue_event(show_title.to_string(), season_num, ep_names.clone(), "auto");

        let bullets = ep_names
            .iter()
            .map(|n| format!("• {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let notif_msg = format!("📥 Baixando os próximos episódios:\n{bullets}");
        send_notification(
            &cfg,
            &self.http,
            &format!("UziWatch: {show_title}"),
            &notif_msg,
        )
        .await;

        Ok(QueueOutcome::Queued {
            torrent_name: tname,
            files: ep_names,
        })
    }
}

/// Fallback loop that polls Plex `/status/sessions` periodically.
pub async fn poll_sessions_loop(bridge: Arc<Bridge>, mut shutdown_rx: watch::Receiver<bool>) {
    let initial_interval = bridge.config().poll_interval_sec.max(2);
    info!(
        "Started Plex sessions polling loop ({}s interval).",
        initial_interval
    );

    loop {
        if *shutdown_rx.borrow() {
            break;
        }

        bridge.reload_config_if_changed();
        bridge.clean_old_handled();

        let cfg = bridge.config();
        let plex = PlexClient::new(cfg.plex_base_url(), &cfg.plex_token, bridge.http());
        match plex.get_active_sessions().await {
            Ok(sessions) => {
                bridge.set_plex_online(true);
                bridge.set_active_sessions(sessions.clone());
                for s in sessions {
                    bridge.handle_session(s).await;
                }
            }
            Err(err) => {
                debug!("Failed to query sessions: {}", err);
                bridge.set_plex_online(false);
            }
        }

        let interval = Duration::from_secs(cfg.poll_interval_sec.max(2));
        tokio::select! {
            _ = tokio::time::sleep(interval) => {}
            _ = shutdown_rx.changed() => break,
        }
    }
}
