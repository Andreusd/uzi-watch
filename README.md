# UziWatch

Native Rust Plex Media Server stream monitor, automatic **qBittorrent** next-episode queue advancer, and GNOME D-Bus system tray daemon (formerly **UziPlex**).

Modeled after **UziDrive** and **UziGamepad** using the same lightweight pure-Rust `zbus` (`StatusNotifierItem` + `DBusMenu`) + `tokio` architecture.

---

## ⚙️ Features

- **Real-Time Plex Monitoring**: Listens to Plex Media Server via WebSocket notifications (`playing` / `timeline`) plus a resilient periodic `/status/sessions` polling fallback.
- **Automatic Next-Episode Queueing**: When any device (Smart TV, phone, browser) reaches ≥90% of an episode, UziWatch automatically sets priority `1` on the next `ahead_count` episodes (default: 2) in qBittorrent and resumes/starts the torrent.
- **Native Rust System Tray (`uziwatch.service`)**:
  - Pure-Rust `zbus` `StatusNotifierItem` + `DBusMenu` with automatic re-registration when GNOME Shell restarts or unlocks.
  - Displays live playback progress, last queued episodes, config summary, quick link to Plex Web, live logs, config editor, and service controls.
  - Status icon variants: idle (`uziwatch`), watching (`uziwatch-active`), queueing (`uziwatch-downloading`), and offline (`uziwatch-error`).
- **Desktop & Telegram Notifications**: Sends native `notify-send` alerts and optional Telegram Bot messages whenever upcoming episodes are queued.
- **CLI Utilities**: Built-in `status`, `check`, `queue`, and `config-path` subcommands with optional `--json` output.

---

## 🚀 Quick Setup

Run the installer (generates tray icons, builds the Rust release binary, installs `~/.local/bin/uziwatch`, migrates any existing `~/.config/uziplex/config.json`, replaces legacy `uziplex.service`, and enables `uziwatch.service`):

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
uziwatch run                         # Run daemon + system tray in foreground
uziwatch run --no-tray               # Run daemon without system tray
uziwatch status                      # Show active Plex sessions & qBittorrent status
uziwatch status --json               # Structured JSON status output
uziwatch check                       # Verify config, Plex, and qBittorrent connectivity
uziwatch queue "Dexter" 1 3          # Manually queue next episodes after S01E03
uziwatch config-path                 # Print config.json path
```

---

## 🔧 Configuration

Stored at `~/.config/uziwatch/config.json` (automatically migrated from `~/.config/uziplex/config.json` if present, and hot-reloaded on changes):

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
  "telegram_chat_id": ""
}
```
