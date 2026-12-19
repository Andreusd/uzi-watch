//! Embedded HTTPS (TLS 1.3) + PIN-authenticated WebApp server for UziWatch.

use crate::auth::{AuthManager, PairResult};
use crate::bridge::Bridge;
use crate::notifications::send_notification;
use crate::qbittorrent::{
    QBittorrentClient, enrich_search_results, enrich_torrent_files, extract_magnet_infohash,
    extract_season_episode, guess_category_from_query, is_video_file, select_next_ignored_episodes,
};
use crate::tls::{detect_lan_ip, load_or_generate_tls_config, local_hostname};
use anyhow::{Context, Result};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::{delete, get, post};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use hyper_util::service::TowerToHyperService;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;
use tracing::{debug, info, warn};

const INDEX_HTML: &str = include_str!("../web/index.html");
const MANIFEST_JSON: &str = include_str!("../web/manifest.json");
const ICON_SVG: &str = include_str!("../web/icon.svg");
const SESSION_COOKIE: &str = "uziwatch_session";

struct SearchSession {
    client: reqwest::Client,
    query: String,
    created_at: Instant,
}

pub struct ServerContext {
    pub bridge: Arc<Bridge>,
    pub auth: Arc<AuthManager>,
    searches: StdMutex<HashMap<u64, SearchSession>>,
}

type Ctx = Arc<ServerContext>;

impl ServerContext {
    pub fn new(bridge: Arc<Bridge>, auth: Arc<AuthManager>) -> Self {
        Self {
            bridge,
            auth,
            searches: StdMutex::new(HashMap::new()),
        }
    }

    fn prune_stale_searches(&self) {
        let mut guard = self.searches.lock().unwrap();
        let now = Instant::now();
        guard.retain(|_, s| now.duration_since(s.created_at) < Duration::from_secs(600));
    }
}

pub async fn run_web_server(
    bridge: Arc<Bridge>,
    auth: Arc<AuthManager>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<()> {
    let cfg = bridge.config();
    if !cfg.web_enabled {
        info!("UziWatch WebApp disabled in configuration.");
        return Ok(());
    }

    let tls_cfg = if cfg.web_tls {
        Some(load_or_generate_tls_config()?)
    } else {
        None
    };

    let addr = format!("{}:{}", cfg.web_bind, cfg.web_port);
    let listener = TcpListener::bind(&addr)
        .await
        .with_context(|| format!("Failed to bind UziWatch web server on {addr}"))?;

    let scheme = cfg.web_scheme();
    let lan_ip = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
    info!(
        "UziWatch WebApp listening on {scheme}://{lan_ip}:{} (TLS={}, PIN={})",
        cfg.web_port, cfg.web_tls, cfg.web_require_pin
    );

    let ctx = Arc::new(ServerContext::new(bridge, auth));
    let router = create_router(ctx);
    let acceptor = tls_cfg.map(TlsAcceptor::from);
    let port = cfg.web_port;

    loop {
        let accepted = tokio::select! {
            _ = shutdown_rx.changed() => {
                info!("Shutting down UziWatch WebApp server.");
                break;
            }
            res = listener.accept() => res,
        };

        let (stream, peer) = match accepted {
            Ok(pair) => pair,
            Err(e) => {
                warn!("Web accept error: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };

        let _ = stream.set_nodelay(true);
        let router_c = router.clone();
        let acceptor_c = acceptor.clone();

        tokio::spawn(async move {
            let service = TowerToHyperService::new(router_c);
            let builder = AutoServerBuilder::new(TokioExecutor::new());

            let Some(acceptor) = acceptor_c else {
                if let Err(e) = builder
                    .serve_connection_with_upgrades(TokioIo::new(stream), service)
                    .await
                {
                    debug!("HTTP connection error from {peer}: {e}");
                }
                return;
            };

            // Peek first byte: TLS ClientHello starts with 0x16.
            // Redirect plain HTTP hits on the same port cleanly to HTTPS.
            let mut first = [0u8; 1];
            match tokio::time::timeout(Duration::from_secs(5), stream.peek(&mut first)).await {
                Ok(Ok(1)) if first[0] != 0x16 => {
                    redirect_http_to_https(stream, port).await;
                    return;
                }
                Ok(Ok(1)) => {}
                _ => return,
            }

            let tls_stream =
                match tokio::time::timeout(Duration::from_secs(10), acceptor.accept(stream)).await
                {
                    Ok(Ok(s)) => s,
                    Ok(Err(err)) => {
                        debug!("TLS handshake error from {peer}: {err}");
                        return;
                    }
                    Err(_) => {
                        debug!("TLS handshake timed out from {peer}");
                        return;
                    }
                };

            if let Err(e) = builder
                .serve_connection_with_upgrades(TokioIo::new(tls_stream), service)
                .await
            {
                debug!("HTTPS connection error from {peer}: {e}");
            }
        });
    }

    Ok(())
}

async fn redirect_http_to_https(mut stream: TcpStream, port: u16) {
    let mut buf = [0u8; 2048];
    let n = match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await {
        Ok(Ok(n)) => n,
        _ => 0,
    };
    let req = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req.lines();
    let target = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .filter(|p| p.starts_with('/'))
        .unwrap_or("/");
    let host = lines
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.eq_ignore_ascii_case("host") {
                Some(v.trim().to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| {
            let ip = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
            format!("{ip}:{port}")
        });
    let location = format!("https://{host}{target}");
    let body = format!("Redirecting to {location}\n");
    let resp = format!(
        "HTTP/1.1 302 Found\r\n\
         Location: {location}\r\n\
         Content-Type: text/plain\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
    let _ = stream.shutdown().await;
}

fn create_router(ctx: Ctx) -> Router {
    Router::new()
        // Static embedded PWA assets
        .route("/", get(index_html))
        .route("/index.html", get(index_html))
        .route("/manifest.json", get(manifest_json))
        .route("/icon.svg", get(icon_svg))
        // Public API
        .route("/api/info", get(api_info))
        .route("/api/pair", post(api_pair))
        .route("/api/logout", post(api_logout))
        // Authenticated API
        .route("/api/auth/check", get(api_auth_check))
        .route("/api/overview", get(api_overview))
        .route("/api/settings", post(api_settings))
        // Search API
        .route("/api/search/plugins", get(api_search_plugins))
        .route("/api/search/start", post(api_search_start))
        .route("/api/search/{id}", get(api_search_poll))
        .route("/api/search/{id}", delete(api_search_delete))
        // Torrents & Episode Management API
        .route("/api/torrents", get(api_torrents))
        .route("/api/torrents/add", post(api_torrents_add))
        .route("/api/torrents/{hash}/pause", post(api_torrent_pause))
        .route("/api/torrents/{hash}/resume", post(api_torrent_resume))
        .route("/api/torrents/{hash}/delete", post(api_torrent_delete))
        .route("/api/torrents/{hash}/files", get(api_torrent_files))
        .route("/api/torrents/{hash}/files/prio", post(api_torrent_file_prio))
        .route(
            "/api/torrents/{hash}/files/delete",
            post(api_torrent_file_delete),
        )
        .route(
            "/api/torrents/{hash}/next-episode",
            post(api_torrent_next_episode),
        )
        .fallback(not_found)
        .method_not_allowed_fallback(not_found)
        .with_state(ctx)
}

// ---------- response & auth helpers ----------

fn bytes_response(
    code: StatusCode,
    content_type: &'static str,
    body: impl Into<Body>,
    cacheable: bool,
) -> Response {
    let cache_hdr = if cacheable {
        "public, max-age=3600"
    } else {
        "no-store"
    };
    let mut resp = Response::new(body.into());
    *resp.status_mut() = code;
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_hdr));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

fn json_response<T: Serialize>(code: StatusCode, val: &T) -> Response {
    let body = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    bytes_response(code, "application/json; charset=utf-8", body, false)
}

fn ok_json(val: serde_json::Value) -> Response {
    json_response(StatusCode::OK, &val)
}

fn err_json(code: StatusCode, msg: impl Into<String>) -> Response {
    json_response(code, &serde_json::json!({"ok": false, "error": msg.into()}))
}

fn unauthorized() -> Response {
    err_json(StatusCode::UNAUTHORIZED, "Unauthorized")
}

fn extract_token(headers: &HeaderMap) -> Option<String> {
    if let Some(tok) = headers
        .get_all(header::AUTHORIZATION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| v.trim().strip_prefix("Bearer ").map(|t| t.trim().to_string()))
        .next_back()
    {
        return Some(tok);
    }

    for hdr in headers.get_all(header::COOKIE) {
        if let Ok(raw) = hdr.to_str() {
            for part in raw.split(';') {
                if let Some((k, v)) = part.trim().split_once('=')
                    && k.trim() == SESSION_COOKIE
                    && !v.trim().is_empty()
                {
                    return Some(v.trim().to_string());
                }
            }
        }
    }

    None
}

fn is_authed(ctx: &ServerContext, headers: &HeaderMap) -> bool {
    let require_pin = ctx.bridge.config().web_require_pin;
    !require_pin
        || extract_token(headers)
            .as_deref()
            .is_some_and(|t| ctx.auth.verify_token(t))
}

macro_rules! require_auth {
    ($ctx:expr, $headers:expr) => {
        if !is_authed(&$ctx, &$headers) {
            return unauthorized();
        }
    };
}

// ---------- static assets ----------

async fn index_html() -> Response {
    bytes_response(StatusCode::OK, "text/html; charset=utf-8", INDEX_HTML, false)
}

async fn manifest_json() -> Response {
    bytes_response(
        StatusCode::OK,
        "application/manifest+json",
        MANIFEST_JSON,
        false,
    )
}

async fn icon_svg() -> Response {
    bytes_response(StatusCode::OK, "image/svg+xml", ICON_SVG, true)
}

async fn not_found(State(ctx): State<Ctx>, req: Request) -> Response {
    if req.uri().path().starts_with("/api/") {
        require_auth!(ctx, req.headers());
        return err_json(StatusCode::NOT_FOUND, "Not found");
    }
    bytes_response(StatusCode::NOT_FOUND, "text/plain", "Not Found", false)
}

// ---------- public API ----------

async fn api_info(State(ctx): State<Ctx>) -> Response {
    let cfg = ctx.bridge.config();
    ok_json(serde_json::json!({
        "name": "UziWatch",
        "version": env!("CARGO_PKG_VERSION"),
        "hostname": local_hostname(),
        "require_pin": cfg.web_require_pin,
    }))
}

async fn api_pair(State(ctx): State<Ctx>, body: Bytes) -> Response {
    #[derive(Deserialize)]
    struct PairReq {
        pin: String,
    }
    let Ok(req) = serde_json::from_slice::<PairReq>(&body) else {
        return err_json(StatusCode::BAD_REQUEST, "Invalid JSON");
    };

    match ctx.auth.pair_with_pin(&req.pin) {
        PairResult::Ok(token) => {
            let secure = if ctx.bridge.config().web_tls {
                "; Secure"
            } else {
                ""
            };
            let cookie = format!(
                "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000{secure}"
            );
            let mut resp = ok_json(serde_json::json!({
                "ok": true,
                "token": token,
            }));
            if let Ok(val) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().insert(header::SET_COOKIE, val);
            }
            resp
        }
        PairResult::InvalidPin => err_json(StatusCode::UNAUTHORIZED, "Invalid PIN"),
        PairResult::LockedOut { retry_after_secs } => json_response(
            StatusCode::TOO_MANY_REQUESTS,
            &serde_json::json!({
                "ok": false,
                "error": format!("Too many attempts. Try again in {retry_after_secs}s."),
                "retry_after_secs": retry_after_secs,
            }),
        ),
    }
}

async fn api_logout(State(ctx): State<Ctx>) -> Response {
    let secure = if ctx.bridge.config().web_tls {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}");
    let mut resp = ok_json(serde_json::json!({ "ok": true }));
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    resp
}

// ---------- authenticated API ----------

async fn api_auth_check(State(ctx): State<Ctx>, headers: HeaderMap) -> Response {
    require_auth!(ctx, headers);
    ok_json(serde_json::json!({ "ok": true }))
}

async fn disk_space_for(path: &str) -> Option<(u64, u64)> {
    let out = tokio::process::Command::new("df")
        .args(["-B1", "--output=avail,size", path])
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().nth(1)?.trim();
    let mut parts = line.split_whitespace();
    let avail = parts.next()?.parse::<u64>().ok()?;
    let total = parts.next()?.parse::<u64>().ok()?;
    Some((avail, total))
}

async fn api_overview(State(ctx): State<Ctx>, headers: HeaderMap) -> Response {
    require_auth!(ctx, headers);
    let cfg = ctx.bridge.config();
    let snap = ctx.bridge.snapshot();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), ctx.bridge.http());

    let (torrents_res, cats_res, disk) = tokio::join!(
        qb.get_torrents(),
        qb.get_categories(),
        disk_space_for(&cfg.default_shows_path)
    );

    let (qb_online, torrent_count, downloading_count, total_dl, total_ul) = match &torrents_res {
        Ok(list) => {
            let dl_cnt = list
                .iter()
                .filter(|t| {
                    matches!(
                        t.state.as_str(),
                        "downloading" | "forcedDL" | "metaDL" | "allocating"
                    )
                })
                .count();
            let dl_spd: u64 = list.iter().map(|t| t.dlspeed).sum();
            let ul_spd: u64 = list.iter().map(|t| t.upspeed).sum();
            (true, list.len(), dl_cnt, dl_spd, ul_spd)
        }
        Err(_) => (false, 0, 0, 0, 0),
    };

    let categories: Vec<_> = cats_res
        .map(|m| m.into_values().collect())
        .unwrap_or_default();

    ok_json(serde_json::json!({
        "ok": true,
        "plex": {
            "online": snap.plex_online,
            "web_url": snap.plex_web_url,
            "sessions": snap.active_sessions,
            "current_playback": snap.current_playback,
        },
        "qbittorrent": {
            "online": qb_online,
            "torrent_count": torrent_count,
            "downloading_count": downloading_count,
            "dlspeed": total_dl,
            "upspeed": total_ul,
            "categories": categories,
        },
        "disk": disk.map(|(avail, total)| serde_json::json!({ "avail": avail, "total": total })),
        "queue_history": snap.queue_history,
        "last_queued": snap.last_queued,
        "settings": {
            "ahead_count": cfg.ahead_count,
            "watched_threshold": cfg.watched_threshold,
            "poll_interval_sec": cfg.poll_interval_sec,
            "notify_desktop": cfg.notify_desktop,
            "default_shows_path": cfg.default_shows_path,
            "default_movies_path": cfg.default_movies_path,
        }
    }))
}

async fn api_settings(State(ctx): State<Ctx>, headers: HeaderMap, body: Bytes) -> Response {
    require_auth!(ctx, headers);
    #[derive(Deserialize)]
    struct SettingsPatch {
        ahead_count: Option<usize>,
        watched_threshold: Option<f64>,
        poll_interval_sec: Option<u64>,
        notify_desktop: Option<bool>,
    }

    let Ok(patch) = serde_json::from_slice::<SettingsPatch>(&body) else {
        return err_json(StatusCode::BAD_REQUEST, "Invalid JSON");
    };

    let mut cfg = ctx.bridge.config();
    if let Some(v) = patch.ahead_count {
        cfg.ahead_count = v.clamp(1, 10);
    }
    if let Some(v) = patch.watched_threshold {
        cfg.watched_threshold = v.clamp(0.50, 0.99);
    }
    if let Some(v) = patch.poll_interval_sec {
        cfg.poll_interval_sec = v.clamp(3, 60);
    }
    if let Some(v) = patch.notify_desktop {
        cfg.notify_desktop = v;
    }

    match ctx.bridge.update_config(cfg.clone()) {
        Ok(()) => ok_json(serde_json::json!({
            "ok": true,
            "settings": {
                "ahead_count": cfg.ahead_count,
                "watched_threshold": cfg.watched_threshold,
                "poll_interval_sec": cfg.poll_interval_sec,
                "notify_desktop": cfg.notify_desktop,
            }
        })),
        Err(e) => err_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed saving settings: {e}"),
        ),
    }
}

// ---------- search API ----------

async fn api_search_plugins(State(ctx): State<Ctx>, headers: HeaderMap) -> Response {
    require_auth!(ctx, headers);
    let cfg = ctx.bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), ctx.bridge.http());
    match qb.get_search_plugins().await {
        Ok(plugins) => ok_json(serde_json::json!({ "ok": true, "plugins": plugins })),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_search_start(State(ctx): State<Ctx>, headers: HeaderMap, body: Bytes) -> Response {
    require_auth!(ctx, headers);
    #[derive(Deserialize)]
    struct StartReq {
        query: String,
        #[serde(default)]
        plugins: Option<String>,
        #[serde(default)]
        category: Option<String>,
    }

    let Ok(req) = serde_json::from_slice::<StartReq>(&body) else {
        return err_json(StatusCode::BAD_REQUEST, "Invalid JSON");
    };
    let query = req.query.trim().to_string();
    if query.is_empty() {
        return err_json(StatusCode::BAD_REQUEST, "Query cannot be empty");
    }

    ctx.prune_stale_searches();

    let client = match reqwest::Client::builder()
        .user_agent(concat!("UziWatch/", env!("CARGO_PKG_VERSION")))
        .cookie_store(true)
        .build()
    {
        Ok(c) => c,
        Err(e) => return err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    let cfg = ctx.bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), &client);
    let plugins = req.plugins.as_deref().unwrap_or("all");
    let qb_cat = req.category.as_deref().unwrap_or("all");

    match qb.start_search(&query, plugins, qb_cat).await {
        Ok(id) => {
            let suggested_category = guess_category_from_query(&query);
            ctx.searches.lock().unwrap().insert(
                id,
                SearchSession {
                    client,
                    query: query.clone(),
                    created_at: Instant::now(),
                },
            );
            ok_json(serde_json::json!({
                "ok": true,
                "id": id,
                "query": query,
                "suggested_category": suggested_category,
            }))
        }
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_search_poll(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<u64>,
) -> Response {
    require_auth!(ctx, headers);
    let session_info = {
        let guard = ctx.searches.lock().unwrap();
        guard.get(&id).map(|s| (s.client.clone(), s.query.clone()))
    };
    let Some((client, query)) = session_info else {
        return err_json(StatusCode::NOT_FOUND, "Search session expired or not found");
    };

    let cfg = ctx.bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), &client);

    let (status_res, results_res) = tokio::join!(qb.search_status(id), qb.search_results(id, 300, 0));

    match results_res {
        Ok((res_status, res_total, raw)) => {
            let status = status_res
                .as_ref()
                .map(|s| s.status.clone())
                .unwrap_or(res_status);
            let total = status_res.as_ref().map(|s| s.total).unwrap_or(res_total);
            let results = enrich_search_results(&query, raw);
            ok_json(serde_json::json!({
                "ok": true,
                "id": id,
                "status": status,
                "total": total,
                "filtered_count": results.len(),
                "results": results,
            }))
        }
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_search_delete(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<u64>,
) -> Response {
    require_auth!(ctx, headers);
    let session = ctx.searches.lock().unwrap().remove(&id);
    if let Some(s) = session {
        let cfg = ctx.bridge.config();
        let qb = QBittorrentClient::new(cfg.qb_base_url(), &s.client);
        qb.delete_search(id).await;
    }
    ok_json(serde_json::json!({ "ok": true }))
}

// ---------- torrents & files API ----------

async fn api_torrents(State(ctx): State<Ctx>, headers: HeaderMap) -> Response {
    require_auth!(ctx, headers);
    let cfg = ctx.bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), ctx.bridge.http());

    let (torrents_res, cats_res, disk) = tokio::join!(
        qb.get_torrents(),
        qb.get_categories(),
        disk_space_for(&cfg.default_shows_path)
    );

    match torrents_res {
        Ok(mut torrents) => {
            torrents.sort_by(|a, b| b.added_on.cmp(&a.added_on));
            let categories: Vec<_> = cats_res
                .map(|m| m.into_values().collect())
                .unwrap_or_default();
            ok_json(serde_json::json!({
                "ok": true,
                "torrents": torrents,
                "categories": categories,
                "disk": disk.map(|(avail, total)| serde_json::json!({ "avail": avail, "total": total })),
            }))
        }
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_torrents_add(State(ctx): State<Ctx>, headers: HeaderMap, body: Bytes) -> Response {
    require_auth!(ctx, headers);
    #[derive(Deserialize)]
    struct AddReq {
        url: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        category: String,
        #[serde(default)]
        save_path: Option<String>,
        /// For Season Packs: download only the first N episodes (rest Priority 0).
        #[serde(default)]
        initial_episodes: Option<usize>,
    }

    let Ok(req) = serde_json::from_slice::<AddReq>(&body) else {
        return err_json(StatusCode::BAD_REQUEST, "Invalid JSON");
    };
    let raw_url = req.url.trim();
    if raw_url.is_empty() {
        return err_json(StatusCode::BAD_REQUEST, "Torrent URL / Magnet cannot be empty");
    }

    let cfg = ctx.bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), ctx.bridge.http());

    let category = req.category.trim().to_string();
    let effective_save_path = req
        .save_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            if category.eq_ignore_ascii_case("Shows") {
                Some(cfg.default_shows_path.clone())
            } else if category.eq_ignore_ascii_case("Movies") {
                Some(cfg.default_movies_path.clone())
            } else {
                None
            }
        });

    match qb
        .add_torrent(raw_url, &category, effective_save_path.as_deref())
        .await
    {
        Ok((added, resolved_url)) => {
            let label = req
                .name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Torrent")
                .to_string();

            let initial_eps = req.initial_episodes.filter(|&n| n > 0);
            let mut configuring_initial = false;

            if let Some(n) = initial_eps
                && let Some(infohash) = extract_magnet_infohash(&resolved_url)
            {
                configuring_initial = true;
                let bridge_c = ctx.bridge.clone();
                let label_c = label.clone();
                tokio::spawn(async move {
                    configure_initial_episodes_task(bridge_c, infohash, label_c, n).await;
                });
            } else {
                let cfg_n = cfg.clone();
                let http_n = ctx.bridge.http().clone();
                let cat_label = if category.is_empty() {
                    "qBittorrent".to_string()
                } else {
                    category.clone()
                };
                tokio::spawn(async move {
                    send_notification(
                        &cfg_n,
                        &http_n,
                        &format!("UziWatch: Novo Torrent ({cat_label})"),
                        &format!("📥 {label}"),
                    )
                    .await;
                });
            }

            ok_json(serde_json::json!({
                "ok": true,
                "added": added,
                "already_exists": !added,
                "configuring_initial": configuring_initial,
            }))
        }
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn configure_initial_episodes_task(
    bridge: Arc<Bridge>,
    infohash: String,
    label: String,
    initial_count: usize,
) {
    let cfg = bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), bridge.http());
    info!(
        "Waiting for magnet metadata ({}) to configure first {} episodes...",
        infohash, initial_count
    );

    let mut files = Vec::new();
    for _ in 0..45 {
        if let Ok(list) = qb.get_torrent_files(&infohash).await
            && !list.is_empty()
        {
            files = list;
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    if files.is_empty() {
        warn!(
            "Metadata did not resolve within 45s for '{}' ({}).",
            label, infohash
        );
        return;
    }

    let has_videos = files.iter().any(|f| is_video_file(f.basename()));
    let mut ranked: Vec<(u32, u32, usize, String)> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| !has_videos || is_video_file(f.basename()))
        .map(|(pos, f)| {
            let idx = f.index.unwrap_or(pos);
            let base = f.basename().to_string();
            let (s, e) = extract_season_episode(&base);
            (s.unwrap_or(0), e.unwrap_or(idx as u32 + 1000), idx, base)
        })
        .collect();
    ranked.sort_by_key(|(s, e, idx, _)| (*s, *e, *idx));

    let prio_1: Vec<usize> = ranked
        .iter()
        .take(initial_count)
        .map(|(_, _, idx, _)| *idx)
        .collect();
    let prio_1_names: Vec<String> = ranked
        .iter()
        .take(initial_count)
        .map(|(_, _, _, name)| name.clone())
        .collect();
    let prio_0: Vec<usize> = files
        .iter()
        .enumerate()
        .map(|(pos, f)| f.index.unwrap_or(pos))
        .filter(|idx| !prio_1.contains(idx))
        .collect();

    if !prio_0.is_empty() {
        let _ = qb.set_file_priority(&infohash, &prio_0, 0).await;
    }
    if !prio_1.is_empty() {
        let _ = qb.set_file_priority(&infohash, &prio_1, 1).await;
    }
    qb.start_or_resume_torrent(&infohash).await;

    info!(
        "Configured '{}' ({}): enabled {} initial ep(s), ignored {} remaining file(s).",
        label,
        infohash,
        prio_1.len(),
        prio_0.len()
    );

    bridge.record_queue_event(label.clone(), 0, prio_1_names.clone(), "manual");
    let bullets = prio_1_names
        .iter()
        .map(|n| format!("• {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    send_notification(
        &cfg,
        bridge.http(),
        &format!("UziWatch: {label}"),
        &format!(
            "📥 Baixando os primeiros {} episódios ({} em espera):\n{bullets}",
            prio_1.len(),
            prio_0.len()
        ),
    )
    .await;
}

async fn api_torrent_pause(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    AxumPath(hash): AxumPath<String>,
) -> Response {
    require_auth!(ctx, headers);
    let cfg = ctx.bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), ctx.bridge.http());
    match qb.pause_or_stop_torrent(&hash).await {
        Ok(()) => ok_json(serde_json::json!({ "ok": true })),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_torrent_resume(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    AxumPath(hash): AxumPath<String>,
) -> Response {
    require_auth!(ctx, headers);
    let cfg = ctx.bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), ctx.bridge.http());
    qb.start_or_resume_torrent(&hash).await;
    ok_json(serde_json::json!({ "ok": true }))
}

async fn api_torrent_delete(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    AxumPath(hash): AxumPath<String>,
    body: Bytes,
) -> Response {
    require_auth!(ctx, headers);
    #[derive(Deserialize)]
    struct DelReq {
        #[serde(default)]
        delete_files: bool,
    }
    let req = serde_json::from_slice::<DelReq>(&body).unwrap_or(DelReq {
        delete_files: false,
    });

    let cfg = ctx.bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), ctx.bridge.http());
    match qb.delete_torrent(&hash, req.delete_files).await {
        Ok(()) => ok_json(serde_json::json!({ "ok": true, "delete_files": req.delete_files })),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_torrent_files(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    AxumPath(hash): AxumPath<String>,
) -> Response {
    require_auth!(ctx, headers);
    let cfg = ctx.bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), ctx.bridge.http());

    let (torrents_res, files_res) = tokio::join!(qb.get_torrents(), qb.get_torrent_files(&hash));
    let save_path = torrents_res
        .ok()
        .and_then(|list| {
            list.into_iter()
                .find(|t| t.hash.eq_ignore_ascii_case(&hash))
                .map(|t| t.save_path)
        })
        .unwrap_or_default();

    match files_res {
        Ok(files) => {
            let enriched = enrich_torrent_files(&save_path, &files);
            ok_json(serde_json::json!({
                "ok": true,
                "hash": hash,
                "save_path": save_path,
                "files": enriched,
            }))
        }
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_torrent_file_prio(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    AxumPath(hash): AxumPath<String>,
    body: Bytes,
) -> Response {
    require_auth!(ctx, headers);
    #[derive(Deserialize)]
    struct PrioReq {
        indices: Vec<usize>,
        priority: u8,
    }
    let Ok(req) = serde_json::from_slice::<PrioReq>(&body) else {
        return err_json(StatusCode::BAD_REQUEST, "Invalid JSON");
    };
    if req.indices.is_empty() {
        return err_json(StatusCode::BAD_REQUEST, "indices cannot be empty");
    }

    let cfg = ctx.bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), ctx.bridge.http());
    match qb.set_file_priority(&hash, &req.indices, req.priority).await {
        Ok(()) => {
            if req.priority > 0 {
                qb.start_or_resume_torrent(&hash).await;
            }
            ok_json(serde_json::json!({ "ok": true }))
        }
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_torrent_file_delete(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    AxumPath(hash): AxumPath<String>,
    body: Bytes,
) -> Response {
    require_auth!(ctx, headers);
    #[derive(Deserialize)]
    struct FileDelReq {
        index: usize,
        #[serde(default = "default_true_bool")]
        delete_from_disk: bool,
    }
    fn default_true_bool() -> bool {
        true
    }

    let Ok(req) = serde_json::from_slice::<FileDelReq>(&body) else {
        return err_json(StatusCode::BAD_REQUEST, "Invalid JSON");
    };

    let cfg = ctx.bridge.config();
    let qb = QBittorrentClient::new(cfg.qb_base_url(), ctx.bridge.http());
    match qb
        .delete_episode_file(&hash, req.index, req.delete_from_disk)
        .await
    {
        Ok((filename, deleted_from_disk)) => {
            info!(
                "Episode file [{}] '{}' ignored (deleted_from_disk={})",
                req.index, filename, deleted_from_disk
            );
            ok_json(serde_json::json!({
                "ok": true,
                "filename": filename,
                "deleted_from_disk": deleted_from_disk,
            }))
        }
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_torrent_next_episode(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    AxumPath(hash): AxumPath<String>,
    body: Bytes,
) -> Response {
    require_auth!(ctx, headers);
    #[derive(Deserialize)]
    struct NextReq {
        #[serde(default)]
        count: Option<usize>,
    }
    let req = serde_json::from_slice::<NextReq>(&body).unwrap_or(NextReq { count: None });

    let cfg = ctx.bridge.config();
    let count = req.count.unwrap_or(cfg.ahead_count).clamp(1, 10);
    let qb = QBittorrentClient::new(cfg.qb_base_url(), ctx.bridge.http());

    let torrents = qb.get_torrents().await.unwrap_or_default();
    let torrent_name = torrents
        .iter()
        .find(|t| t.hash.eq_ignore_ascii_case(&hash))
        .map(|t| t.name.clone())
        .unwrap_or_else(|| hash.clone());

    let files = match qb.get_torrent_files(&hash).await {
        Ok(f) => f,
        Err(e) => return err_json(StatusCode::BAD_GATEWAY, e),
    };

    let picked = select_next_ignored_episodes(&files, count);
    if picked.is_empty() {
        return ok_json(serde_json::json!({
            "ok": true,
            "queued": [],
            "message": "Todos os episódios já estão marcados ou baixados.",
        }));
    }

    let indices: Vec<usize> = picked.iter().map(|(idx, _)| *idx).collect();
    let names: Vec<String> = picked.iter().map(|(_, n)| n.clone()).collect();

    if let Err(e) = qb.set_file_priority(&hash, &indices, 1).await {
        return err_json(StatusCode::BAD_GATEWAY, e);
    }
    qb.start_or_resume_torrent(&hash).await;
    ctx.bridge
        .record_queue_event(torrent_name.clone(), 0, names.clone(), "manual");

    let bullets = names
        .iter()
        .map(|n| format!("• {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    send_notification(
        &cfg,
        ctx.bridge.http(),
        &format!("UziWatch: {torrent_name}"),
        &format!("📥 Próximos episódios enfileirados:\n{bullets}"),
    )
    .await;

    ok_json(serde_json::json!({
        "ok": true,
        "queued": names,
    }))
}
