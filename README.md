# UziWatch

Native Rust Plex Media Server stream monitor, automatic **qBittorrent** next-episode queue advancer, embedded **HTTPS LAN Torrent WebApp (PWA)**, and GNOME D-Bus system tray daemon (formerly **UziPlex**).

Modeled after **UziDrive**, **UziMonitor**, and **UziGamepad** using the same lightweight pure-Rust `axum` + `rustls` + `zbus` + `tokio` architecture.

---

## ⚙️ Features

- **Embedded Mobile-First WebApp (`https://<LAN_IP>:8004`)**:
  - HTTPS (TLS 1.3 self-signed ECDSA P-256) with automatic `http://` → `https://` redirect on the same port and **6-digit PIN authentication** (`HttpOnly; Secure` cookie + brute-force lockout).
  - **Torrent Search**: searches across all enabled qBittorrent plugins (Jackett, 1337x, EZTV, YTS, PirateBay, etc.) with automatic anti-malware filtering (`.exe`, `.scr`, `.iso`, etc.), Season Pack / Episode / 1080p / HEVC tagging, smart ranking, and one-tap **Season Pack mode** (downloads first N episodes, leaves rest at Priority 0 for UziWatch auto-queueing). Also supports manual Magnet / `.torrent` links.
  - **Library & Episode Manager**: browse/filter torrents, pause/resume, delete (list-only or delete files), inspect Season Pack episodes sorted by `SxxExx`, queue next episodes in one tap, toggle individual episodes, and **clean watched episodes from disk** (Priority 0 + file removal).
  - **Plex & Automation Status**: live active Plex playback progress with threshold marker, recent auto-queue history, and live settings editor.
- **Real-Time Plex Monitoring**: WebSocket notifications (`playing` / `timeline`) plus resilient periodic `/status/sessions` polling fallback.
- **Automatic Next-Episode Queueing**: When any device reaches ≥90% of an episode, automatically marks the next `ahead_count` episodes (default: 2) in qBittorrent and resumes/starts the torrent.
- **Native Rust System Tray (`uziwatch.service`)**:
  - Pure-Rust `zbus` `StatusNotifierItem` + `DBusMenu` with automatic re-registration on GNOME Shell restart/unlock.
  - Shows live playback progress, last queued episodes, **🌐 Open UziWatch Web**, live **🔑 Pairing PIN**, **♻️ Reset Pairing PIN**, Plex Web link, logs, config editor, and service controls.
- **Desktop & Telegram Notifications**: Native `notify-send` alerts and optional Telegram Bot messages.

---

## 🚀 Quick Setup

```bash
~/Documents/Projects/UziWatch/scripts/install.sh
```

Follow live logs:
```bash
journalctl --user -u uziwatch.service -f
```

---

## 💻 CLI Usage

```bash
uziwatch run                         # Run daemon + WebApp + system tray in foreground
uziwatch run --no-tray               # Run without system tray
uziwatch run --no-web                # Run without WebApp server
uziwatch pin                         # Show WebApp HTTPS URL and 6-digit pairing PIN
uziwatch reset-pin                   # Rotate pairing PIN and revoke all paired sessions
uziwatch status [--json]             # Show active Plex sessions & qBittorrent status
uziwatch check [--json]              # Verify config, Plex, and qBittorrent connectivity
uziwatch queue "Dexter" 1 3          # Manually queue next episodes after S01E03
uziwatch config-path                 # Print config.json path
```

---

## 🔧 Configuration

Stored at `~/.config/uziwatch/config.json` (hot-reloaded on changes):

```json
{
  "plex_url": "http://127.0.0.1:32400",
  "plex_token": "YOUR_PLEX_TOKEN",
  "qbittorrent_url": "http://localhost:8080",
  "ahead_count": 2,
  "watched_threshold": 0.90,
  "poll_interval_sec": 8,
  "notify_desktop": true,
  "enable_tray": true,
  "telegram_token": "",
  "telegram_chat_id": "",
  "web_enabled": true,
  "web_bind": "0.0.0.0",
  "web_port": 8004,
  "web_tls": true,
  "web_require_pin": true,
  "default_shows_path": "/home/andreusd/Documents/Torrent/Shows",
  "default_movies_path": "/home/andreusd/Documents/Torrent/Movies"
}
```
