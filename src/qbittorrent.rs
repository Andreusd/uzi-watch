//! qBittorrent WebUI API v2 client, search engine wrapper, and episode management for UziWatch.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use tracing::{debug, info};

const DANGEROUS_EXTENSIONS: &[&str] = &[
    ".exe", ".scr", ".bat", ".cmd", ".com", ".vbs", ".vbe", ".js", ".jse", ".wsf", ".wsh", ".msc",
    ".msi", ".msp", ".hta", ".cpl", ".jar", ".iso", ".bin",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentInfo {
    pub hash: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub total_size: u64,
    #[serde(default)]
    pub downloaded: u64,
    #[serde(default)]
    pub dlspeed: u64,
    #[serde(default)]
    pub upspeed: u64,
    #[serde(default)]
    pub num_seeds: i64,
    #[serde(default)]
    pub num_leechs: i64,
    #[serde(default)]
    pub ratio: f64,
    #[serde(default)]
    pub eta: i64,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub save_path: String,
    #[serde(default)]
    pub added_on: i64,
    #[serde(default)]
    pub completion_on: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentFile {
    #[serde(default)]
    pub index: Option<usize>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub progress: f64,
}

impl TorrentFile {
    pub fn basename(&self) -> &str {
        self.name.rsplit('/').next().unwrap_or(&self.name)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentCategory {
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "savePath")]
    pub save_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchPlugin {
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "fullName")]
    pub full_name: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawSearchResult {
    #[serde(default, rename = "fileName")]
    pub file_name: String,
    #[serde(default, rename = "fileSize")]
    pub file_size: i64,
    #[serde(default, rename = "fileUrl")]
    pub file_url: String,
    #[serde(default, rename = "descrLink")]
    pub descr_link: String,
    #[serde(default, rename = "nbSeeders")]
    pub nb_seeders: i64,
    #[serde(default, rename = "nbLeechers")]
    pub nb_leechers: i64,
    #[serde(default, rename = "siteUrl")]
    pub site_url: String,
    #[serde(default, rename = "engineName")]
    pub engine_name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EnrichedSearchResult {
    pub name: String,
    pub size: u64,
    pub url: String,
    pub descr_link: String,
    pub seeders: i64,
    pub leechers: i64,
    pub tracker: String,
    pub kind: String, // "season_pack" | "single_episode" | "other"
    pub tags: Vec<String>,
    pub score: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchStatusResp {
    pub id: u64,
    pub status: String,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct EnrichedTorrentFile {
    pub index: usize,
    pub name: String,
    pub basename: String,
    pub size: u64,
    pub priority: i32,
    pub progress: f64,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub is_video: bool,
    pub on_disk: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum QueueOutcome {
    Queued {
        torrent_name: String,
        files: Vec<String>,
    },
    AlreadyHandled {
        torrent_name: String,
        already_active: usize,
    },
    NoMatchingTorrent,
    NoUpcomingFiles {
        torrent_name: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum FileSelection {
    ToQueue(Vec<(usize, String)>),
    AlreadyActiveOrDone(usize),
    NotPresentInSeasonPack,
    NoneRemaining,
}

pub fn clean_title(s: &str) -> String {
    static NON_ALNUM: OnceLock<Regex> = OnceLock::new();
    let re = NON_ALNUM.get_or_init(|| Regex::new(r"[^a-zA-Z0-9]+").expect("valid regex"));
    re.replace_all(s, " ").trim().to_ascii_lowercase()
}

pub fn extract_season_episode(name: &str) -> (Option<u32>, Option<u32>) {
    static SE_RE: OnceLock<Regex> = OnceLock::new();
    static X_RE: OnceLock<Regex> = OnceLock::new();
    static EP_RE: OnceLock<Regex> = OnceLock::new();

    let se = SE_RE.get_or_init(|| {
        Regex::new(r"(?i)\bs0?(\d{1,2})[._\s-]*e0?(\d{1,3})\b").expect("valid regex")
    });
    if let Some(c) = se.captures(name) {
        return (c[1].parse().ok(), c[2].parse().ok());
    }

    let xr = X_RE.get_or_init(|| Regex::new(r"(?i)\b0?(\d{1,2})x0?(\d{1,3})\b").expect("valid regex"));
    if let Some(c) = xr.captures(name) {
        return (c[1].parse().ok(), c[2].parse().ok());
    }

    let ep = EP_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:\b(?:ep|episode)[._\s-]*|\be)0?(\d{1,3})\b").expect("valid regex")
    });
    if let Some(c) = ep.captures(name) {
        return (None, c[1].parse().ok());
    }

    (None, None)
}

pub fn is_video_file(filename: &str) -> bool {
    let lower = filename.to_ascii_lowercase();
    [".mkv", ".mp4", ".avi", ".m4v", ".ts", ".webm"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

pub fn is_dangerous_torrent(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    DANGEROUS_EXTENSIONS
        .iter()
        .any(|ext| lower.ends_with(ext) || lower.contains(&format!("{ext}.")))
}

pub fn classify_torrent(name: &str, size_bytes: u64) -> &'static str {
    static SINGLE_EP: OnceLock<Regex> = OnceLock::new();
    static HAS_SEASON: OnceLock<Regex> = OnceLock::new();

    let lower = name.to_ascii_lowercase();
    let single_re = SINGLE_EP
        .get_or_init(|| Regex::new(r"s\d+e\d+|\be\d+\b|\b\d+x\d+\b").expect("valid regex"));
    let season_re = HAS_SEASON
        .get_or_init(|| Regex::new(r"\bs\d+\b|season\s*\d+|temporada\s*\d+").expect("valid regex"));

    let complete_kw = [
        "complete",
        "temporada completa",
        "full season",
        "season pack",
        "s01-",
        "s02-",
        "s03-",
        "s04-",
        "s05-",
        "s06-",
        "s07-",
        "s08-",
    ]
    .iter()
    .any(|kw| lower.contains(kw));

    if single_re.is_match(&lower) && !complete_kw {
        return "single_episode";
    }
    let size_gb = (size_bytes as f64) / (1024.0 * 1024.0 * 1024.0);
    if (season_re.is_match(&lower) && size_gb > 1.8) || complete_kw {
        return "season_pack";
    }
    "other"
}

pub fn extract_quality_tags(name: &str) -> Vec<String> {
    let lower = name.to_ascii_lowercase();
    let mut tags = Vec::new();
    if lower.contains("2160p") || lower.contains("4k") || lower.contains("uhd") {
        tags.push("4K".to_string());
    } else if lower.contains("1080p") {
        tags.push("1080p".to_string());
    } else if lower.contains("720p") {
        tags.push("720p".to_string());
    }

    if lower.contains("x265") || lower.contains("hevc") || lower.contains("h265") || lower.contains("h.265") {
        tags.push("HEVC".to_string());
    } else if lower.contains("x264") || lower.contains("h264") || lower.contains("h.264") {
        tags.push("x264".to_string());
    } else if lower.contains("av1") {
        tags.push("AV1".to_string());
    }

    if lower.contains("hdr") || lower.contains("dv") || lower.contains("dolby.vision") {
        tags.push("HDR".to_string());
    }
    if lower.contains("dublado") || lower.contains("dual") || lower.contains("pt-br") || lower.contains("ptbr") {
        tags.push("PT-BR".to_string());
    }
    tags
}

pub fn guess_category_from_query(query: &str) -> &'static str {
    static TV_RE: OnceLock<Regex> = OnceLock::new();
    let re = TV_RE.get_or_init(|| {
        Regex::new(r"(?i)\bs\d+|\bseason\b|\btemporada\b|\bep(?:isode)?\b|\be\d+\b|\b\d+x\d+\b")
            .expect("valid regex")
    });
    if re.is_match(query) {
        "Shows"
    } else {
        "Movies"
    }
}

pub fn extract_magnet_infohash(url: &str) -> Option<String> {
    static HASH_RE: OnceLock<Regex> = OnceLock::new();
    let re = HASH_RE.get_or_init(|| {
        Regex::new(r"(?i)btih:([a-f0-9]{40}|[a-z2-7]{32})").expect("valid regex")
    });
    re.captures(url).map(|c| c[1].to_ascii_lowercase())
}

pub fn enrich_search_results(query: &str, raw: Vec<RawSearchResult>) -> Vec<EnrichedSearchResult> {
    let is_tv = guess_category_from_query(query) == "Shows";
    let mut out = Vec::new();

    for r in raw {
        if r.file_name.trim().is_empty() || r.nb_seeders < 0 {
            continue;
        }
        let url_lower = r.file_url.to_ascii_lowercase();
        if !(url_lower.starts_with("magnet:")
            || url_lower.contains("torrent")
            || url_lower.contains("btih:")
            || url_lower.starts_with("http://")
            || url_lower.starts_with("https://"))
        {
            continue;
        }
        if is_dangerous_torrent(&r.file_name) {
            continue;
        }

        let size = u64::try_from(r.file_size).unwrap_or(0);
        let kind = classify_torrent(&r.file_name, size);
        let tags = extract_quality_tags(&r.file_name);

        let mut score: i64 = r.nb_seeders.min(500);
        if is_tv && kind == "season_pack" {
            score += 400;
        }
        if tags.iter().any(|t| t == "1080p") {
            score += 60;
        }
        if tags.iter().any(|t| t == "HEVC") {
            score += 50;
        }

        let tracker = if !r.engine_name.trim().is_empty() {
            r.engine_name.trim().to_string()
        } else {
            r.site_url
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .split('/')
                .next()
                .unwrap_or("tracker")
                .to_string()
        };

        out.push(EnrichedSearchResult {
            name: r.file_name,
            size,
            url: r.file_url,
            descr_link: r.descr_link,
            seeders: r.nb_seeders,
            leechers: r.nb_leechers.max(0),
            tracker,
            kind: kind.to_string(),
            tags,
            score,
        });
    }

    out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| b.seeders.cmp(&a.seeders)));
    out
}

/// Safely resolve `save_path / rel_file` preventing path traversal outside `save_path`.
pub fn safe_torrent_file_path(save_path: &str, rel_file: &str) -> Result<PathBuf, String> {
    if save_path.trim().is_empty() || rel_file.trim().is_empty() {
        return Err("Empty save_path or filename".to_string());
    }
    let rel = Path::new(rel_file);
    if rel.is_absolute() {
        return Err("Absolute relative path rejected".to_string());
    }
    for comp in rel.components() {
        if matches!(comp, Component::ParentDir | Component::RootDir | Component::Prefix(_)) {
            return Err("Path traversal component rejected".to_string());
        }
    }
    Ok(PathBuf::from(save_path).join(rel))
}

/// Find the best matching torrent for `show_title` and `season_num`.
/// Prioritizes torrents explicitly matching the season (`S01` / `Season 1`).
pub fn find_matching_torrent<'a>(
    torrents: &'a [TorrentInfo],
    show_title: &str,
    season_num: u32,
) -> Option<&'a TorrentInfo> {
    let clean_show = clean_title(show_title);
    if clean_show.is_empty() {
        return None;
    }

    let matched: Vec<&TorrentInfo> = torrents
        .iter()
        .filter(|t| clean_title(&t.name).contains(&clean_show))
        .collect();

    if matched.is_empty() {
        return None;
    }

    let s_pat = Regex::new(&format!(r"(?i)\bs0?{season_num}\b")).ok();
    let season_pat = Regex::new(&format!(r"(?i)\bseason\s*0?{season_num}\b")).ok();

    for t in &matched {
        let matches_season = s_pat.as_ref().is_some_and(|re| re.is_match(&t.name))
            || season_pat.as_ref().is_some_and(|re| re.is_match(&t.name));
        if matches_season {
            return Some(*t);
        }
    }

    Some(matched[0])
}

/// Select the next `ahead_count` episode files after `watched_ep` in `season_num`.
pub fn select_next_episode_files(
    files: &[TorrentFile],
    season_num: u32,
    watched_ep: u32,
    ahead_count: usize,
) -> FileSelection {
    let mut targets_to_queue: Vec<(usize, String)> = Vec::new();
    let mut already_active_or_done: usize = 0;

    for offset in 1..=(ahead_count as u32) {
        let target_ep = watched_ep.saturating_add(offset);
        let pattern = Regex::new(&format!(
            r"(?i)s0?{season_num}[._\s-]*[ex]0?{target_ep}\b|\b0?{season_num}x0?{target_ep}\b"
        ))
        .expect("valid episode regex");

        let found = files
            .iter()
            .enumerate()
            .find(|(_, f)| pattern.is_match(f.basename()));

        if let Some((pos, file)) = found {
            let file_idx = file.index.unwrap_or(pos);
            let fname = file.basename().to_string();
            if file.priority == 0 {
                info!(
                    "Next episode S{:02}E{:02} found (priority: 0): {}",
                    season_num, target_ep, fname
                );
                targets_to_queue.push((file_idx, fname));
            } else {
                info!(
                    "Next episode S{:02}E{:02} already marked/downloaded (priority: {}, progress: {:.1}%): {}",
                    season_num,
                    target_ep,
                    file.priority,
                    file.progress * 100.0,
                    fname
                );
                already_active_or_done += 1;
            }
        }
    }

    if !targets_to_queue.is_empty() {
        return FileSelection::ToQueue(targets_to_queue);
    }

    if already_active_or_done > 0 {
        return FileSelection::AlreadyActiveOrDone(already_active_or_done);
    }

    static STANDARD_EP: OnceLock<Regex> = OnceLock::new();
    let std_re = STANDARD_EP.get_or_init(|| {
        Regex::new(r"(?i)s\d+[._\s-]*[ex]\d+|\b\d+x\d+\b").expect("valid standard ep regex")
    });

    if files.iter().any(|f| std_re.is_match(&f.name)) {
        return FileSelection::NotPresentInSeasonPack;
    }

    let fallback: Vec<(usize, String)> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.priority == 0 && f.progress < 0.99)
        .take(ahead_count)
        .map(|(pos, f)| (f.index.unwrap_or(pos), f.basename().to_string()))
        .collect();

    if fallback.is_empty() {
        FileSelection::NoneRemaining
    } else {
        FileSelection::ToQueue(fallback)
    }
}

/// Select the next `count` ignored episodes (`priority == 0`, sorted by season/episode) in a torrent.
pub fn select_next_ignored_episodes(files: &[TorrentFile], count: usize) -> Vec<(usize, String)> {
    let mut candidates: Vec<(u32, u32, usize, String)> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.priority == 0 && f.progress < 0.999)
        .filter(|(_, f)| {
            // Prefer video files if any exist in the torrent
            is_video_file(f.basename()) || !files.iter().any(|x| is_video_file(x.basename()))
        })
        .map(|(pos, f)| {
            let idx = f.index.unwrap_or(pos);
            let base = f.basename().to_string();
            let (s, e) = extract_season_episode(&base);
            (s.unwrap_or(0), e.unwrap_or(idx as u32 + 1000), idx, base)
        })
        .collect();

    candidates.sort_by_key(|(s, e, idx, _)| (*s, *e, *idx));
    candidates
        .into_iter()
        .take(count)
        .map(|(_, _, idx, name)| (idx, name))
        .collect()
}

pub fn enrich_torrent_files(save_path: &str, files: &[TorrentFile]) -> Vec<EnrichedTorrentFile> {
    let mut out: Vec<EnrichedTorrentFile> = files
        .iter()
        .enumerate()
        .map(|(pos, f)| {
            let index = f.index.unwrap_or(pos);
            let basename = f.basename().to_string();
            let (season, episode) = extract_season_episode(&basename);
            let on_disk = safe_torrent_file_path(save_path, &f.name)
                .map(|p| p.exists() || PathBuf::from(format!("{}.!qB", p.display())).exists())
                .unwrap_or(false);
            EnrichedTorrentFile {
                index,
                name: f.name.clone(),
                basename: basename.clone(),
                size: f.size,
                priority: f.priority,
                progress: f.progress,
                season,
                episode,
                is_video: is_video_file(&basename),
                on_disk,
            }
        })
        .collect();

    out.sort_by_key(|f| {
        (
            !f.is_video,
            f.season.unwrap_or(999),
            f.episode.unwrap_or(9999),
            f.index,
        )
    });
    out
}

pub struct QBittorrentClient<'a> {
    base_url: String,
    http: &'a reqwest::Client,
}

impl<'a> QBittorrentClient<'a> {
    pub fn new(base_url: &str, http: &'a reqwest::Client) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            http,
        }
    }

    pub async fn get_torrents(&self) -> Result<Vec<TorrentInfo>, String> {
        let url = format!("{}/api/v2/torrents/info", self.base_url);
        let resp = self
            .http
            .get(&url)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("qBittorrent request failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("qBittorrent returned HTTP {}", resp.status()));
        }

        resp.json::<Vec<TorrentInfo>>()
            .await
            .map_err(|e| format!("Failed to parse qBittorrent torrents JSON: {e}"))
    }

    pub async fn get_categories(&self) -> Result<BTreeMap<String, TorrentCategory>, String> {
        let url = format!("{}/api/v2/torrents/categories", self.base_url);
        let resp = self
            .http
            .get(&url)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("qBittorrent categories failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("qBittorrent categories HTTP {}", resp.status()));
        }
        resp.json::<BTreeMap<String, TorrentCategory>>()
            .await
            .map_err(|e| format!("Failed to parse categories JSON: {e}"))
    }

    pub async fn get_torrent_files(&self, hash: &str) -> Result<Vec<TorrentFile>, String> {
        let url = format!("{}/api/v2/torrents/files", self.base_url);
        let resp = self
            .http
            .get(&url)
            .query(&[("hash", hash)])
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("qBittorrent files request failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("qBittorrent files returned HTTP {}", resp.status()));
        }

        resp.json::<Vec<TorrentFile>>()
            .await
            .map_err(|e| format!("Failed to parse qBittorrent files JSON: {e}"))
    }

    pub async fn set_file_priority(
        &self,
        hash: &str,
        file_indices: &[usize],
        priority: u8,
    ) -> Result<(), String> {
        let ids_str = file_indices
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join("|");
        let prio_str = priority.to_string();
        let url = format!("{}/api/v2/torrents/filePrio", self.base_url);

        let resp = self
            .http
            .post(&url)
            .timeout(Duration::from_secs(10))
            .form(&[("hash", hash), ("id", &ids_str), ("priority", &prio_str)])
            .send()
            .await
            .map_err(|e| format!("qBittorrent filePrio request failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("qBittorrent filePrio returned HTTP {}", resp.status()));
        }
        Ok(())
    }

    /// Unpause torrent (qBittorrent v5 `start` or v4 `resume`).
    pub async fn start_or_resume_torrent(&self, hash: &str) {
        for endpoint in ["start", "resume"] {
            let url = format!("{}/api/v2/torrents/{endpoint}", self.base_url);
            match self
                .http
                .post(&url)
                .timeout(Duration::from_secs(10))
                .form(&[("hashes", hash)])
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => return,
                Ok(resp) => debug!("torrents/{} returned HTTP {}", endpoint, resp.status()),
                Err(err) => debug!("Failed to call torrents/{}: {}", endpoint, err),
            }
        }
    }

    /// Pause torrent (qBittorrent v5 `stop` or v4 `pause`).
    pub async fn pause_or_stop_torrent(&self, hash: &str) -> Result<(), String> {
        let mut last_err = String::from("Failed to pause torrent");
        for endpoint in ["stop", "pause"] {
            let url = format!("{}/api/v2/torrents/{endpoint}", self.base_url);
            match self
                .http
                .post(&url)
                .timeout(Duration::from_secs(10))
                .form(&[("hashes", hash)])
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => return Ok(()),
                Ok(resp) => last_err = format!("torrents/{endpoint} HTTP {}", resp.status()),
                Err(err) => last_err = format!("torrents/{endpoint} error: {err}"),
            }
        }
        Err(last_err)
    }

    pub async fn delete_torrent(&self, hash: &str, delete_files: bool) -> Result<(), String> {
        let url = format!("{}/api/v2/torrents/delete", self.base_url);
        let del = if delete_files { "true" } else { "false" };
        let resp = self
            .http
            .post(&url)
            .timeout(Duration::from_secs(15))
            .form(&[("hashes", hash), ("deleteFiles", del)])
            .send()
            .await
            .map_err(|e| format!("qBittorrent delete failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("qBittorrent delete HTTP {}", resp.status()));
        }
        Ok(())
    }

    /// Set a single file to priority 0 and optionally remove it from disk safely.
    pub async fn delete_episode_file(
        &self,
        hash: &str,
        file_index: usize,
        delete_from_disk: bool,
    ) -> Result<(String, bool), String> {
        let torrents = self.get_torrents().await?;
        let torrent = torrents
            .iter()
            .find(|t| t.hash.eq_ignore_ascii_case(hash))
            .ok_or_else(|| format!("Torrent not found: {hash}"))?;

        let files = self.get_torrent_files(hash).await?;
        let target = files
            .iter()
            .enumerate()
            .find(|(pos, f)| f.index.unwrap_or(*pos) == file_index)
            .map(|(_, f)| f)
            .ok_or_else(|| format!("File index {file_index} not found in torrent"))?;

        let basename = target.basename().to_string();

        // 1. Mark priority 0 (Ignored) in qBittorrent first
        self.set_file_priority(hash, &[file_index], 0).await?;

        // 2. Delete from disk if requested
        let mut deleted_file = false;
        if delete_from_disk {
            let full_path = safe_torrent_file_path(&torrent.save_path, &target.name)?;
            if full_path.is_file() {
                fs::remove_file(&full_path)
                    .map_err(|e| format!("Failed removing {}: {e}", full_path.display()))?;
                deleted_file = true;
            }
            let partial_path = PathBuf::from(format!("{}.!qB", full_path.display()));
            if partial_path.is_file() {
                fs::remove_file(&partial_path)
                    .map_err(|e| format!("Failed removing {}: {e}", partial_path.display()))?;
                deleted_file = true;
            }
        }

        Ok((basename, deleted_file))
    }

    /// Resolve an HTML description page to a magnet link if needed.
    pub async fn resolve_magnet(&self, url: &str) -> String {
        let trimmed = url.trim();
        if trimmed.starts_with("magnet:") || trimmed.ends_with(".torrent") {
            return trimmed.to_string();
        }
        if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
            return trimmed.to_string();
        }

        if let Ok(resp) = self
            .http
            .get(trimmed)
            .header("User-Agent", "Mozilla/5.0")
            .timeout(Duration::from_secs(10))
            .send()
            .await
            && let Ok(html) = resp.text().await
        {
            static MAG_RE: OnceLock<Regex> = OnceLock::new();
            let re = MAG_RE.get_or_init(|| {
                Regex::new(r#"href\s*=\s*["'](magnet:[^"']+)["']"#).expect("valid regex")
            });
            if let Some(cap) = re.captures(&html) {
                return cap[1].to_string();
            }
        }
        trimmed.to_string()
    }

    pub async fn add_torrent(
        &self,
        url: &str,
        category: &str,
        save_path: Option<&str>,
    ) -> Result<(bool, String), String> {
        let resolved = self.resolve_magnet(url).await;
        let endpoint = format!("{}/api/v2/torrents/add", self.base_url);
        let mut form: Vec<(&str, String)> = vec![("urls", resolved.clone())];
        if !category.trim().is_empty() {
            form.push(("category", category.trim().to_string()));
        }
        if let Some(sp) = save_path
            && !sp.trim().is_empty()
        {
            form.push(("savepath", sp.trim().to_string()));
        }

        let resp = self
            .http
            .post(&endpoint)
            .timeout(Duration::from_secs(15))
            .form(&form)
            .send()
            .await
            .map_err(|e| format!("qBittorrent add failed: {e}"))?;

        if resp.status().as_u16() == 409 {
            return Ok((false, resolved));
        }
        if !resp.status().is_success() {
            return Err(format!("qBittorrent add HTTP {}", resp.status()));
        }
        Ok((true, resolved))
    }

    // --- Search API (requires cookie-enabled reqwest::Client) ---

    pub async fn get_search_plugins(&self) -> Result<Vec<SearchPlugin>, String> {
        let url = format!("{}/api/v2/search/plugins", self.base_url);
        let resp = self
            .http
            .get(&url)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Search plugins request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Search plugins HTTP {}", resp.status()));
        }
        resp.json::<Vec<SearchPlugin>>()
            .await
            .map_err(|e| format!("Failed to parse search plugins: {e}"))
    }

    pub async fn start_search(
        &self,
        pattern: &str,
        plugins: &str,
        category: &str,
    ) -> Result<u64, String> {
        let url = format!("{}/api/v2/search/start", self.base_url);
        let resp = self
            .http
            .post(&url)
            .timeout(Duration::from_secs(15))
            .form(&[
                ("pattern", pattern),
                ("plugins", plugins),
                ("category", category),
            ])
            .send()
            .await
            .map_err(|e| format!("Search start failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Search start HTTP {}", resp.status()));
        }
        #[derive(Deserialize)]
        struct StartResp {
            id: u64,
        }
        let parsed = resp
            .json::<StartResp>()
            .await
            .map_err(|e| format!("Invalid search start response: {e}"))?;
        Ok(parsed.id)
    }

    pub async fn search_status(&self, id: u64) -> Result<SearchStatusResp, String> {
        let url = format!("{}/api/v2/search/status", self.base_url);
        let id_str = id.to_string();
        let resp = self
            .http
            .post(&url)
            .timeout(Duration::from_secs(10))
            .form(&[("id", id_str.as_str())])
            .send()
            .await
            .map_err(|e| format!("Search status failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Search status HTTP {}", resp.status()));
        }
        #[derive(Deserialize)]
        struct StatusItem {
            id: u64,
            status: String,
            total: usize,
        }
        let list = resp
            .json::<Vec<StatusItem>>()
            .await
            .map_err(|e| format!("Invalid search status JSON: {e}"))?;
        let item = list
            .into_iter()
            .next()
            .ok_or_else(|| "Empty search status list".to_string())?;
        Ok(SearchStatusResp {
            id: item.id,
            status: item.status,
            total: item.total,
        })
    }

    pub async fn search_results(
        &self,
        id: u64,
        limit: usize,
        offset: usize,
    ) -> Result<(String, usize, Vec<RawSearchResult>), String> {
        let url = format!("{}/api/v2/search/results", self.base_url);
        let id_str = id.to_string();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let resp = self
            .http
            .post(&url)
            .timeout(Duration::from_secs(15))
            .form(&[
                ("id", id_str.as_str()),
                ("limit", limit_str.as_str()),
                ("offset", offset_str.as_str()),
            ])
            .send()
            .await
            .map_err(|e| format!("Search results failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Search results HTTP {}", resp.status()));
        }
        #[derive(Deserialize)]
        struct ResResp {
            #[serde(default)]
            status: String,
            #[serde(default)]
            total: usize,
            #[serde(default)]
            results: Vec<RawSearchResult>,
        }
        let parsed = resp
            .json::<ResResp>()
            .await
            .map_err(|e| format!("Invalid search results JSON: {e}"))?;
        Ok((parsed.status, parsed.total, parsed.results))
    }

    pub async fn delete_search(&self, id: u64) {
        let url = format!("{}/api/v2/search/delete", self.base_url);
        let id_str = id.to_string();
        let _ = self
            .http
            .post(&url)
            .timeout(Duration::from_secs(10))
            .form(&[("id", id_str.as_str())])
            .send()
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_torrent(hash: &str, name: &str) -> TorrentInfo {
        TorrentInfo {
            hash: hash.to_string(),
            name: name.to_string(),
            state: "downloading".to_string(),
            progress: 0.0,
            size: 0,
            total_size: 0,
            downloaded: 0,
            dlspeed: 0,
            upspeed: 0,
            num_seeds: 0,
            num_leechs: 0,
            ratio: 0.0,
            eta: 0,
            category: String::new(),
            save_path: String::new(),
            added_on: 0,
            completion_on: 0,
        }
    }

    fn mk_file(index: usize, name: &str, priority: i32, progress: f64) -> TorrentFile {
        TorrentFile {
            index: Some(index),
            name: name.to_string(),
            size: 500_000_000,
            priority,
            progress,
        }
    }

    #[test]
    fn clean_title_normalizes_punctuation() {
        assert_eq!(clean_title("Dexter: New Blood!"), "dexter new blood");
        assert_eq!(clean_title("  Mr. Robot  "), "mr robot");
    }

    #[test]
    fn matches_exact_season_over_other_seasons() {
        let torrents = vec![
            mk_torrent("h1", "Dexter.S01.1080p.BluRay"),
            mk_torrent("h2", "Dexter.Season 2.1080p.BluRay"),
            mk_torrent("h3", "Breaking.Bad.S02.1080p"),
        ];

        let t2 = find_matching_torrent(&torrents, "Dexter", 2).unwrap();
        assert_eq!(t2.hash, "h2");

        let t1 = find_matching_torrent(&torrents, "Dexter", 1).unwrap();
        assert_eq!(t1.hash, "h1");

        assert!(find_matching_torrent(&torrents, "Unknown Show", 1).is_none());
    }

    #[test]
    fn selects_next_two_unmarked_episodes() {
        let files = vec![
            mk_file(0, "Show/Show.S01E01.mkv", 1, 1.0),
            mk_file(1, "Show/Show.S01E02.mkv", 1, 1.0),
            mk_file(2, "Show/Show.S01E03.mkv", 0, 0.0),
            mk_file(3, "Show/Show.S01E04.mkv", 0, 0.0),
            mk_file(4, "Show/Show.S01E05.mkv", 0, 0.0),
        ];

        let sel = select_next_episode_files(&files, 1, 2, 2);
        assert_eq!(
            sel,
            FileSelection::ToQueue(vec![
                (2, "Show.S01E03.mkv".to_string()),
                (3, "Show.S01E04.mkv".to_string()),
            ])
        );
    }

    #[test]
    fn handles_season_finale_without_fallback_false_positives() {
        let files = vec![
            mk_file(0, "Show.S01E11.mkv", 1, 1.0),
            mk_file(1, "Show.S01E12.mkv", 1, 1.0),
            mk_file(2, "Extras/BehindTheScenes.mkv", 0, 0.0),
        ];

        let sel = select_next_episode_files(&files, 1, 12, 2);
        assert_eq!(sel, FileSelection::NotPresentInSeasonPack);
    }

    #[test]
    fn reports_already_active_episodes() {
        let files = vec![
            mk_file(0, "Show.1x01.mkv", 1, 1.0),
            mk_file(1, "Show.1x02.mkv", 1, 0.5),
            mk_file(2, "Show.1x03.mkv", 1, 0.2),
        ];

        let sel = select_next_episode_files(&files, 1, 1, 2);
        assert_eq!(sel, FileSelection::AlreadyActiveOrDone(2));
    }

    #[test]
    fn fallback_works_when_no_standard_episode_names() {
        let files = vec![
            mk_file(0, "Episode_One.mkv", 1, 1.0),
            mk_file(1, "Episode_Two.mkv", 0, 0.0),
            mk_file(2, "Episode_Three.mkv", 0, 0.0),
        ];

        let sel = select_next_episode_files(&files, 1, 1, 2);
        assert_eq!(
            sel,
            FileSelection::ToQueue(vec![
                (1, "Episode_Two.mkv".to_string()),
                (2, "Episode_Three.mkv".to_string()),
            ])
        );
    }

    #[test]
    fn rejects_malware_and_path_traversal() {
        assert!(is_dangerous_torrent("Movie.2026.1080p.mkv.exe"));
        assert!(is_dangerous_torrent("Crack.iso"));
        assert!(!is_dangerous_torrent("Dexter.S01E01.1080p.x265.mkv"));

        assert!(safe_torrent_file_path("/mnt/Shows", "../etc/passwd").is_err());
        assert!(safe_torrent_file_path("/mnt/Shows", "/etc/passwd").is_err());
        assert_eq!(
            safe_torrent_file_path("/mnt/Shows", "Dexter/S01E01.mkv").unwrap(),
            PathBuf::from("/mnt/Shows/Dexter/S01E01.mkv")
        );
    }

    #[test]
    fn selects_next_ignored_episodes_sorted_by_ep_number() {
        let files = vec![
            mk_file(0, "Show.S01E04.mkv", 0, 0.0),
            mk_file(1, "Show.S01E01.mkv", 1, 1.0),
            mk_file(2, "Show.S01E03.mkv", 0, 0.0),
            mk_file(3, "Show.S01E02.mkv", 0, 0.0),
        ];
        let picked = select_next_ignored_episodes(&files, 2);
        assert_eq!(
            picked,
            vec![
                (3, "Show.S01E02.mkv".to_string()),
                (2, "Show.S01E03.mkv".to_string()),
            ]
        );
    }
}
