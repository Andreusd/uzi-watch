//! UziWatch — Native Rust Plex stream monitor, qBittorrent next-episode queue advancer,
//! and GNOME D-Bus system tray daemon.

mod bridge;
mod config;
mod notifications;
mod plex;
mod qbittorrent;
mod tray;

use bridge::{Bridge, poll_sessions_loop};
use clap::{Parser, Subcommand};
use config::{config_path, load_config};
use plex::{PlexClient, websocket_loop};
use qbittorrent::{QBittorrentClient, QueueOutcome};
use serde_json::json;
use std::process::ExitCode;
use std::sync::Arc;
use tokio::sync::watch;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "uziwatch",
    version,
    about = "UziWatch — Plex stream monitor, qBittorrent next-episode queue advancer, and GNOME system tray daemon."
)]
struct Cli {
    /// Output structured JSON (for status / check / queue commands)
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the UziWatch daemon (WebSocket listener, session poller, and system tray)
    Run {
        /// Disable the system tray indicator even if enabled in config.json
        #[arg(long)]
        no_tray: bool,
    },
    /// Show current Plex playback sessions and qBittorrent status
    Status,
    /// Check configuration, Plex Media Server, and qBittorrent connectivity
    Check,
    /// Manually queue the next upcoming episodes in qBittorrent for a show/season/episode
    Queue {
        /// TV show title (e.g. "Dexter")
        show: String,
        /// Season number (e.g. 1)
        season: u32,
        /// Last watched episode number (e.g. 3 queues E04, E05...)
        episode: u32,
    },
    /// Print path to config.json
    #[command(name = "config-path")]
    ConfigPath,
}

fn init_logging() {
    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_target(true)
        .init();
}

async fn run_daemon(no_tray: bool) -> ExitCode {
    init_logging();

    let cfg = load_config();
    let enable_tray = cfg.enable_tray && !no_tray;
    info!(
        "Starting UziWatch v{} (ahead_count={}, threshold={:.0}%, tray={})...",
        env!("CARGO_PKG_VERSION"),
        cfg.ahead_count,
        cfg.watched_threshold * 100.0,
        enable_tray
    );

    let bridge = Arc::new(Bridge::new(cfg));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let poll_handle = tokio::spawn(poll_sessions_loop(bridge.clone(), shutdown_rx.clone()));
    let ws_handle = tokio::spawn(websocket_loop(bridge.clone(), shutdown_rx.clone()));
    let tray_handle = if enable_tray {
        Some(tokio::spawn(tray::run_tray(
            bridge.clone(),
            shutdown_rx.clone(),
        )))
    } else {
        None
    };

    let mut sigterm =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            info!("Received SIGINT, shutting down UziWatch.");
        }
        _ = async {
            if let Some(ref mut s) = sigterm {
                s.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        } => {
            info!("Received SIGTERM, shutting down UziWatch.");
        }
    }

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        let _ = poll_handle.await;
        let _ = ws_handle.await;
        if let Some(th) = tray_handle {
            let _ = th.await;
        }
    })
    .await;

    ExitCode::SUCCESS
}

async fn cmd_status(as_json: bool) -> ExitCode {
    let cfg = load_config();
    let bridge = Bridge::new(cfg.clone());
    let plex = PlexClient::new(cfg.plex_base_url(), &cfg.plex_token, bridge.http());
    let qb = QBittorrentClient::new(cfg.qb_base_url(), bridge.http());

    let (plex_res, qb_res) = tokio::join!(plex.get_active_sessions(), qb.get_torrents());

    if as_json {
        let out = json!({
            "plex_url": cfg.plex_base_url(),
            "plex_online": plex_res.is_ok(),
            "plex_error": plex_res.as_ref().err(),
            "sessions": plex_res.as_ref().ok().cloned().unwrap_or_default(),
            "qbittorrent_url": cfg.qb_base_url(),
            "qbittorrent_online": qb_res.is_ok(),
            "qbittorrent_torrents": qb_res.as_ref().ok().map(Vec::len),
            "qbittorrent_error": qb_res.as_ref().err(),
            "ahead_count": cfg.ahead_count,
            "watched_threshold": cfg.watched_threshold,
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        println!("UziWatch v{}", env!("CARGO_PKG_VERSION"));
        println!("  Config:       {}", config_path().display());
        println!(
            "  Settings:     ahead={} eps | threshold={:.0}% | poll={}s",
            cfg.ahead_count,
            cfg.watched_threshold * 100.0,
            cfg.poll_interval_sec
        );
        match &plex_res {
            Ok(sessions) => {
                println!("  Plex:         🟢 Online ({})", cfg.plex_base_url());
                if sessions.is_empty() {
                    println!("  Sessions:     None (Idle)");
                } else {
                    println!("  Sessions ({}):", sessions.len());
                    for s in sessions {
                        let pct = s.progress() * 100.0;
                        let player = s.player_title.as_deref().unwrap_or("Unknown player");
                        if s.media_type == "episode" {
                            println!(
                                "    📺 {} S{:02}E{:02} — {:.0}% ({})",
                                s.show_title, s.season, s.episode, pct, player
                            );
                        } else {
                            println!(
                                "    🎬 {} ({}) — {:.0}% ({})",
                                s.episode_title, s.media_type, pct, player
                            );
                        }
                    }
                }
            }
            Err(err) => println!("  Plex:         🔴 Offline ({err})"),
        }

        match &qb_res {
            Ok(torrents) => println!(
                "  qBittorrent:  🟢 Online ({}, {} torrents)",
                cfg.qb_base_url(),
                torrents.len()
            ),
            Err(err) => println!("  qBittorrent:  🔴 Offline ({err})"),
        }
    }

    if plex_res.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn cmd_check(as_json: bool) -> ExitCode {
    let cfg = load_config();
    let bridge = Bridge::new(cfg.clone());
    let plex = PlexClient::new(cfg.plex_base_url(), &cfg.plex_token, bridge.http());
    let qb = QBittorrentClient::new(cfg.qb_base_url(), bridge.http());

    let (plex_res, qb_res) = tokio::join!(plex.get_active_sessions(), qb.get_torrents());
    let token_set = !cfg.plex_token.trim().is_empty();
    let all_ok = token_set && plex_res.is_ok() && qb_res.is_ok();

    if as_json {
        let out = json!({
            "ok": all_ok,
            "config_path": config_path(),
            "plex_token_configured": token_set,
            "plex_ok": plex_res.is_ok(),
            "plex_error": plex_res.err(),
            "qbittorrent_ok": qb_res.is_ok(),
            "qbittorrent_error": qb_res.err(),
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        println!("UziWatch Health Check");
        println!(
            "  {} Config: {}",
            if config_path().exists() { "✓" } else { "✗" },
            config_path().display()
        );
        println!(
            "  {} Plex token: {}",
            if token_set { "✓" } else { "✗" },
            if token_set { "configured" } else { "missing" }
        );
        match &plex_res {
            Ok(s) => println!(
                "  ✓ Plex server reachable ({}, {} active sessions)",
                cfg.plex_base_url(),
                s.len()
            ),
            Err(e) => println!("  ✗ Plex server error: {e}"),
        }
        match &qb_res {
            Ok(t) => println!(
                "  ✓ qBittorrent reachable ({}, {} torrents)",
                cfg.qb_base_url(),
                t.len()
            ),
            Err(e) => println!("  ✗ qBittorrent error: {e}"),
        }
    }

    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn cmd_queue(show: String, season: u32, episode: u32, as_json: bool) -> ExitCode {
    if !as_json {
        init_logging();
    }
    let cfg = load_config();
    let bridge = Bridge::new(cfg);

    match bridge.trigger_next_episodes(&show, season, episode).await {
        Ok(outcome) => {
            if as_json {
                println!("{}", serde_json::to_string_pretty(&outcome).unwrap());
            } else {
                match outcome {
                    QueueOutcome::Queued {
                        torrent_name,
                        files,
                    } => {
                        println!("Queued {} file(s) from '{}':", files.len(), torrent_name);
                        for f in files {
                            println!("  • {f}");
                        }
                    }
                    QueueOutcome::AlreadyHandled {
                        torrent_name,
                        already_active,
                    } => {
                        println!(
                            "Upcoming episodes in '{}' are already queued/downloaded ({already_active}).",
                            torrent_name
                        );
                    }
                    QueueOutcome::NoMatchingTorrent => {
                        println!("No torrent found in qBittorrent matching '{show}'.");
                    }
                    QueueOutcome::NoUpcomingFiles { torrent_name } => {
                        println!("No upcoming files left to queue in '{torrent_name}'.");
                    }
                }
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "status": "error", "error": err }))
                        .unwrap()
                );
            } else {
                eprintln!("Error: {err}");
            }
            ExitCode::FAILURE
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        None => run_daemon(false).await,
        Some(Commands::Run { no_tray }) => run_daemon(no_tray).await,
        Some(Commands::Status) => cmd_status(cli.json).await,
        Some(Commands::Check) => cmd_check(cli.json).await,
        Some(Commands::Queue {
            show,
            season,
            episode,
        }) => cmd_queue(show, season, episode, cli.json).await,
        Some(Commands::ConfigPath) => {
            println!("{}", config_path().display());
            ExitCode::SUCCESS
        }
    }
}
