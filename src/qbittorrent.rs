//! qBittorrent WebUI API v2 client and episode matching logic for UziWatch.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use std::time::Duration;
use tracing::{debug, info};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentInfo {
    pub hash: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub progress: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentFile {
    #[serde(default)]
    pub index: Option<usize>,
    #[serde(default)]
    pub name: String,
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

    // Target episodes weren't found. Check if torrent uses standard SxxExx / NxNN naming.
    static STANDARD_EP: OnceLock<Regex> = OnceLock::new();
    let std_re = STANDARD_EP.get_or_init(|| {
        Regex::new(r"(?i)s\d+[._\s-]*[ex]\d+|\b\d+x\d+\b").expect("valid standard ep regex")
    });

    if files.iter().any(|f| std_re.is_match(&f.name)) {
        return FileSelection::NotPresentInSeasonPack;
    }

    // Fallback only for torrents without any recognizable SxxExx naming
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

    /// Unpause torrent so download starts if paused/completed (qBittorrent v5 `start` or v4 `resume`).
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_torrent(hash: &str, name: &str) -> TorrentInfo {
        TorrentInfo {
            hash: hash.to_string(),
            name: name.to_string(),
            state: None,
            progress: None,
        }
    }

    fn mk_file(index: usize, name: &str, priority: i32, progress: f64) -> TorrentFile {
        TorrentFile {
            index: Some(index),
            name: name.to_string(),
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
}
