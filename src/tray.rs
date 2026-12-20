//! Native Linux system tray indicator (StatusNotifierItem + DBusMenu) in pure Rust via `zbus`.

use crate::auth::AuthManager;
use crate::bridge::{Bridge, BridgeSnapshot};
use crate::config::{config_path, icons_dir, load_config, project_root};
use crate::notifications::send_notification;
use crate::tls::detect_lan_ip;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tracing::{debug, info, warn};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Str, StructureBuilder, Value};
use zbus::{Connection, interface};

// Stable, non-overlapping DBusMenu item IDs so GNOME AppIndicator never recycles a
// separator widget for a clickable action when optional rows (Watching / Queued) appear.
const ID_HEADER: i32 = 1;
const ID_STATUS: i32 = 2;
const ID_WATCHING: i32 = 3;
const ID_QUEUED: i32 = 4;
const ID_CONFIG: i32 = 5;
const ID_SEP_APP: i32 = 6;
const ID_OPEN_PLEX: i32 = 7;
const ID_SEP_WEB: i32 = 8;
const ID_TOGGLE_WEB: i32 = 18;
const ID_OPEN_WEB: i32 = 9;
const ID_PAIR_PIN: i32 = 10;
const ID_RESET_PIN: i32 = 11;
const ID_SEP_ACTIONS: i32 = 12;
const ID_VIEW_LOGS: i32 = 13;
const ID_EDIT_CONFIG: i32 = 14;
const ID_AUTOSTART: i32 = 15;
const ID_RESTART: i32 = 16;
const ID_STOP: i32 = 17;

#[derive(Clone, Debug)]
enum TrayAction {
    ToggleWeb,
    OpenWeb,
    CopyPin,
    ResetPin,
    OpenPlex,
    ViewLogs,
    EditConfig,
    ToggleAutostart,
    RestartService,
    StopService,
}

#[derive(Clone)]
struct MenuItemSpec {
    id: i32,
    is_separator: bool,
    label: String,
    enabled: bool,
    toggle_checked: Option<bool>,
}

#[derive(PartialEq, Eq)]
struct MenuSignature {
    plex_online: bool,
    watching: Option<(String, u32, u32, i32)>,
    last_queued: Option<String>,
    ahead_count: usize,
    threshold_pct: i32,
    web_enabled: bool,
    pin: String,
    autostart_enabled: bool,
}

struct TrayShared {
    icon_name: String,
    title: String,
    status: String,
    icons_dir: String,
    revision: u32,
    autostart_enabled: bool,
    current_pin: String,
    menu_items: Vec<MenuItemSpec>,
    callbacks: HashMap<i32, TrayAction>,
    plex_web_url: String,
    uziwatch_web_url: String,
}

impl TrayShared {
    fn new(
        snap: &BridgeSnapshot,
        icons_dir: String,
        web_enabled: bool,
        uziwatch_web_url: String,
        pin: &str,
    ) -> Self {
        let mut s = Self {
            icon_name: "uziwatch".to_string(),
            title: "UziWatch: Active".to_string(),
            status: "Active".to_string(),
            icons_dir,
            revision: 1,
            autostart_enabled: is_linux_autostart_enabled(),
            current_pin: pin.to_string(),
            menu_items: Vec::new(),
            callbacks: HashMap::new(),
            plex_web_url: snap.plex_web_url.clone(),
            uziwatch_web_url,
        };
        s.rebuild_menu(snap, web_enabled, pin);
        s
    }

    fn rebuild_menu(&mut self, snap: &BridgeSnapshot, web_enabled: bool, pin: &str) {
        self.current_pin = pin.to_string();
        let mut items: Vec<MenuItemSpec> = Vec::new();
        let mut callbacks: HashMap<i32, TrayAction> = HashMap::new();

        let mut add = |id: i32,
                       is_separator: bool,
                       label: String,
                       enabled: bool,
                       action: Option<TrayAction>| {
            if let Some(act) = action {
                callbacks.insert(id, act);
            }
            items.push(MenuItemSpec {
                id,
                is_separator,
                label,
                enabled,
                toggle_checked: None,
            });
        };

        // 1. Header
        add(
            ID_HEADER,
            false,
            "🎬 UziWatch - Plex & Torrents".to_string(),
            false,
            None,
        );

        // 2. Status details
        let (bullet, status_text) = if let Some(ref p) = snap.current_playback {
            ("🟢", format!("Monitoring ({:.0}%)", p.progress_pct))
        } else if snap.plex_online {
            ("🟢", "Monitoring (Idle)".to_string())
        } else {
            ("🔴", "Plex Offline".to_string())
        };
        add(
            ID_STATUS,
            false,
            format!("    {bullet} {status_text}"),
            false,
            None,
        );

        // Active playback row (optional, fixed ID)
        if let Some(ref p) = snap.current_playback {
            add(
                ID_WATCHING,
                false,
                format!(
                    "    📺 Watching: {} S{:02}E{:02} ({:.0}%)",
                    p.show, p.season, p.ep, p.progress_pct
                ),
                false,
                None,
            );
        }

        // Last queued row (optional, fixed ID)
        if let Some(ref queued) = snap.last_queued {
            add(
                ID_QUEUED,
                false,
                format!("    📥 Queued: {queued}"),
                false,
                None,
            );
        }

        // Config summary
        let threshold_pct = (snap.watched_threshold * 100.0).round() as i32;
        add(
            ID_CONFIG,
            false,
            format!(
                "    ⚙️ Ahead: {} eps | Threshold: {}%",
                snap.ahead_count, threshold_pct
            ),
            false,
            None,
        );

        // 3. App actions
        add(ID_SEP_APP, true, String::new(), true, None);
        add(
            ID_OPEN_PLEX,
            false,
            "🎬 Open Plex in Browser".to_string(),
            true,
            Some(TrayAction::OpenPlex),
        );

        // 4. WebApp & Pairing section
        add(ID_SEP_WEB, true, String::new(), true, None);
        add(
            ID_TOGGLE_WEB,
            false,
            "🌐 Web Interface".to_string(),
            true,
            Some(TrayAction::ToggleWeb),
        );
        if web_enabled {
            add(
                ID_OPEN_WEB,
                false,
                "↗️ Open UziWatch Web".to_string(),
                true,
                Some(TrayAction::OpenWeb),
            );
            if !pin.is_empty() {
                add(
                    ID_PAIR_PIN,
                    false,
                    format!("🔑 Pairing PIN: {pin} (Copy)"),
                    true,
                    Some(TrayAction::CopyPin),
                );
                add(
                    ID_RESET_PIN,
                    false,
                    "♻️ Reset Pairing PIN".to_string(),
                    true,
                    Some(TrayAction::ResetPin),
                );
            }
        }

        add(ID_SEP_ACTIONS, true, String::new(), true, None);

        // 5. Utility & Service actions
        add(
            ID_VIEW_LOGS,
            false,
            "📋 View Live Logs (Terminal)".to_string(),
            true,
            Some(TrayAction::ViewLogs),
        );
        add(
            ID_EDIT_CONFIG,
            false,
            "⚙️ Edit Configuration".to_string(),
            true,
            Some(TrayAction::EditConfig),
        );
        add(
            ID_AUTOSTART,
            false,
            "🚀 Start with Linux".to_string(),
            true,
            Some(TrayAction::ToggleAutostart),
        );
        add(
            ID_RESTART,
            false,
            "🔄 Restart Service".to_string(),
            true,
            Some(TrayAction::RestartService),
        );
        add(
            ID_STOP,
            false,
            "⏹️ Stop Service".to_string(),
            true,
            Some(TrayAction::StopService),
        );
        if let Some(it) = items.iter_mut().find(|m| m.id == ID_TOGGLE_WEB) {
            it.toggle_checked = Some(web_enabled);
        }
        if let Some(it) = items.iter_mut().find(|m| m.id == ID_AUTOSTART) {
            it.toggle_checked = Some(self.autostart_enabled);
        }

        self.menu_items = items;
        self.callbacks = callbacks;
        self.plex_web_url = snap.plex_web_url.clone();
    }
}

fn item_props_map(spec: &MenuItemSpec) -> HashMap<String, OwnedValue> {
    let mut map = HashMap::new();
    if spec.is_separator {
        map.insert("type".to_string(), OwnedValue::from(Str::from("separator")));
        map.insert("label".to_string(), OwnedValue::from(Str::from("")));
        map.insert("visible".to_string(), OwnedValue::from(true));
    } else {
        map.insert("type".to_string(), OwnedValue::from(Str::from("standard")));
        map.insert(
            "label".to_string(),
            OwnedValue::from(Str::from(spec.label.clone())),
        );
        map.insert("enabled".to_string(), OwnedValue::from(spec.enabled));
        map.insert("visible".to_string(), OwnedValue::from(true));
        if let Some(checked) = spec.toggle_checked {
            map.insert(
                "toggle-type".to_string(),
                OwnedValue::from(Str::from("checkmark")),
            );
            map.insert(
                "toggle-state".to_string(),
                OwnedValue::from(if checked { 1i32 } else { 0i32 }),
            );
        }
    }
    map
}

fn item_node_as_variant(spec: &MenuItemSpec) -> OwnedValue {
    let props = item_props_map(spec);
    let empty_children: Vec<OwnedValue> = Vec::new();
    let structure = StructureBuilder::new()
        .add_field(spec.id)
        .add_field(props)
        .add_field(empty_children)
        .build()
        .expect("valid dbusmenu item struct");
    OwnedValue::try_from(Value::Structure(structure)).expect("valid OwnedValue")
}

// --- org.kde.StatusNotifierItem interface ---

struct StatusNotifierItem {
    shared: Arc<StdMutex<TrayShared>>,
    action_tx: mpsc::UnboundedSender<TrayAction>,
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItem {
    #[zbus(property)]
    fn category(&self) -> &'static str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &'static str {
        "uziwatch"
    }

    #[zbus(property)]
    fn title(&self) -> String {
        self.shared.lock().unwrap().title.clone()
    }

    #[zbus(property)]
    fn status(&self) -> String {
        self.shared.lock().unwrap().status.clone()
    }

    #[zbus(property)]
    fn icon_name(&self) -> String {
        self.shared.lock().unwrap().icon_name.clone()
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> String {
        self.shared.lock().unwrap().icons_dir.clone()
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/MenuBar").expect("valid object path")
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    fn activate(&self, _x: i32, _y: i32) {
        let _ = self.action_tx.send(TrayAction::OpenWeb);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_title(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
}

// --- com.canonical.dbusmenu interface ---

struct DBusMenu {
    shared: Arc<StdMutex<TrayShared>>,
    action_tx: mpsc::UnboundedSender<TrayAction>,
}

type DBusMenuLayout = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));

#[interface(name = "com.canonical.dbusmenu")]
impl DBusMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &'static str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &'static str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        vec![self.shared.lock().unwrap().icons_dir.clone()]
    }

    fn get_layout(
        &self,
        parent_id: i32,
        _recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> DBusMenuLayout {
        let guard = self.shared.lock().unwrap();
        let rev = guard.revision;

        if parent_id != 0 {
            let props = guard
                .menu_items
                .iter()
                .find(|m| m.id == parent_id)
                .map(item_props_map)
                .unwrap_or_default();
            return (rev, (parent_id, props, Vec::new()));
        }

        let children: Vec<OwnedValue> = guard.menu_items.iter().map(item_node_as_variant).collect();
        let mut root_props = HashMap::new();
        root_props.insert(
            "children-display".to_string(),
            OwnedValue::from(Str::from("submenu")),
        );
        (rev, (0, root_props, children))
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedValue>)> {
        let guard = self.shared.lock().unwrap();
        let filter = !property_names.is_empty();
        let mut result = Vec::new();
        for id in ids {
            if let Some(spec) = guard.menu_items.iter().find(|m| m.id == id) {
                let mut props = item_props_map(spec);
                if filter {
                    props.retain(|k, _| property_names.iter().any(|p| p == k));
                }
                result.push((id, props));
            }
        }
        result
    }

    fn get_property(&self, id: i32, name: String) -> OwnedValue {
        let guard = self.shared.lock().unwrap();
        if let Some(spec) = guard.menu_items.iter().find(|m| m.id == id) {
            let mut props = item_props_map(spec);
            if let Some(val) = props.remove(&name) {
                return val;
            }
        }
        OwnedValue::from(Str::from(""))
    }

    fn about_to_show(&self, id: i32) -> bool {
        if id == 0 {
            let live = is_linux_autostart_enabled();
            let mut guard = self.shared.lock().unwrap();
            if guard.autostart_enabled != live {
                guard.autostart_enabled = live;
                if let Some(item) = guard.menu_items.iter_mut().find(|m| m.id == ID_AUTOSTART) {
                    item.toggle_checked = Some(live);
                }
                guard.revision = guard.revision.wrapping_add(1).max(1);
                return true;
            }
        }
        false
    }

    fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
        if event_id == "clicked" {
            let action = self.shared.lock().unwrap().callbacks.get(&id).cloned();
            if let Some(act) = action {
                let _ = self.action_tx.send(act);
            }
        }
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

// --- Tray Helpers ---

fn is_linux_autostart_enabled() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-enabled", "uziwatch.service"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn set_linux_autostart(enable: bool) -> bool {
    let action = if enable { "enable" } else { "disable" };
    let _ = Command::new("systemctl")
        .args(["--user", action, "uziwatch.service"])
        .status();
    is_linux_autostart_enabled()
}

fn copy_to_clipboard(text: &str) -> bool {
    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];
    for (bin, args) in candidates {
        if let Ok(mut child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                if stdin.write_all(text.as_bytes()).is_ok() {
                    drop(stdin);
                    if child.wait().map(|s| s.success()).unwrap_or(false) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn notify_clipboard_pin(pin: &str) {
    let _ = Command::new("notify-send")
        .args([
            "-a",
            "UziWatch",
            "-i",
            "uziwatch",
            "UziWatch Pairing PIN",
            &format!("PIN {pin} copied to clipboard"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn pick_icon_and_title(snap: &BridgeSnapshot) -> (&'static str, String) {
    if snap.recently_queued {
        let title = if let Some(ref q) = snap.last_queued {
            format!("UziWatch: Queued {q}")
        } else {
            "UziWatch: Downloading".to_string()
        };
        return ("uziwatch-downloading", title);
    }

    if let Some(ref p) = snap.current_playback {
        return (
            "uziwatch-active",
            format!("UziWatch: {} S{:02}E{:02}", p.show, p.season, p.ep),
        );
    }

    if !snap.plex_online {
        return ("uziwatch-error", "UziWatch: Plex Offline".to_string());
    }

    ("uziwatch", "UziWatch: Active".to_string())
}

fn signature_for(
    snap: &BridgeSnapshot,
    web_enabled: bool,
    pin: &str,
    autostart_enabled: bool,
) -> MenuSignature {
    MenuSignature {
        plex_online: snap.plex_online,
        watching: snap.current_playback.as_ref().map(|p| {
            (
                p.show.clone(),
                p.season,
                p.ep,
                p.progress_pct.round() as i32,
            )
        }),
        last_queued: snap.last_queued.clone(),
        ahead_count: snap.ahead_count,
        threshold_pct: (snap.watched_threshold * 100.0).round() as i32,
        web_enabled,
        pin: pin.to_string(),
        autostart_enabled,
    }
}

fn has_graphical_session() -> bool {
    std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
        || std::env::var_os("DISPLAY").is_some()
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

async fn register_tray(conn: &Connection) {
    for watcher_name in [
        "org.kde.StatusNotifierWatcher",
        "org.ayatana.StatusNotifierWatcher",
    ] {
        let res = conn
            .call_method(
                Some(watcher_name),
                "/StatusNotifierWatcher",
                Some(watcher_name),
                "RegisterStatusNotifierItem",
                &("/StatusNotifierItem",),
            )
            .await;
        if res.is_ok() {
            info!("Registered UziWatch tray with {}", watcher_name);
            return;
        }
    }
    debug!("StatusNotifierWatcher not found; relying on AppIndicator bus discovery.");
}

fn which_in_path(bin: &str) -> bool {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if dir.join(bin).is_file() {
                return true;
            }
        }
    }
    false
}

fn open_url_in_browser(url: &str) {
    info!("Opening URL in browser: {}", url);
    for (bin, args) in [("xdg-open", vec![url]), ("gio", vec!["open", url])] {
        if which_in_path(bin)
            && Command::new(bin)
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
        {
            return;
        }
    }
    warn!("Failed to open browser for URL: {}", url);
}

fn open_terminal_logs() {
    let cmd = ["journalctl", "--user", "-u", "uziwatch.service", "-f"];
    for term in ["ptyxis", "gnome-terminal", "xterm"] {
        if which_in_path(term) {
            let mut proc = Command::new(term);
            if term == "xterm" {
                proc.args(["-e", &cmd.join(" ")]);
            } else {
                proc.arg("--").args(cmd);
            }
            let _ = proc.stdout(Stdio::null()).stderr(Stdio::null()).spawn();
            return;
        }
    }
    let _ = Command::new(cmd[0])
        .args(&cmd[1..])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn open_config_file() {
    let _ = load_config();
    let path = config_path();
    if path.exists() {
        let _ = Command::new("xdg-open")
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

fn build_web_url(bridge: &Bridge) -> (bool, String) {
    let cfg = bridge.config();
    let host = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
    (
        cfg.web_enabled,
        format!("{}://{}:{}", cfg.web_scheme(), host, cfg.web_port),
    )
}

async fn sync_tray_state(
    conn: &Connection,
    shared: &Arc<StdMutex<TrayShared>>,
    bridge: &Bridge,
    auth: &AuthManager,
    last_sig: &mut Option<MenuSignature>,
    force_menu: bool,
) {
    let snap = bridge.snapshot();
    let cfg = bridge.config();
    let (web_enabled, web_url) = build_web_url(bridge);
    let pin = if web_enabled && cfg.web_require_pin {
        auth.pin()
    } else {
        String::new()
    };

    let (new_icon, new_title) = pick_icon_and_title(&snap);
    let autostart_enabled = is_linux_autostart_enabled();
    let sig = signature_for(&snap, web_enabled, &pin, autostart_enabled);
    let menu_changed = force_menu || last_sig.as_ref() != Some(&sig);

    let (icon_changed, title_changed, new_rev) = {
        let mut g = shared.lock().unwrap();
        g.uziwatch_web_url = web_url;
        g.autostart_enabled = autostart_enabled;
        let ic = g.icon_name != new_icon;
        let tc = g.title != new_title;
        if ic {
            g.icon_name = new_icon.to_string();
        }
        if tc {
            g.title = new_title;
        }
        let rev = if menu_changed {
            g.rebuild_menu(&snap, web_enabled, &pin);
            g.revision = g.revision.wrapping_add(1).max(1);
            Some(g.revision)
        } else {
            None
        };
        (ic, tc, rev)
    };

    if menu_changed {
        *last_sig = Some(sig);
    }

    if (icon_changed || title_changed)
        && let Ok(iface_ref) = conn
            .object_server()
            .interface::<_, StatusNotifierItem>("/StatusNotifierItem")
            .await
    {
        let emitter = iface_ref.signal_emitter();
        if icon_changed {
            let _ = StatusNotifierItem::new_icon(emitter).await;
        }
        if title_changed {
            let _ = StatusNotifierItem::new_title(emitter).await;
        }
    }

    if let Some(rev) = new_rev
        && let Ok(iface_ref) = conn
            .object_server()
            .interface::<_, DBusMenu>("/MenuBar")
            .await
    {
        let _ = DBusMenu::layout_updated(iface_ref.signal_emitter(), rev, 0).await;
    }
}

pub type WebServerSlot =
    Arc<tokio::sync::Mutex<Option<(watch::Sender<bool>, tokio::task::JoinHandle<()>)>>>;

pub async fn run_tray(
    bridge: Arc<Bridge>,
    auth: Arc<AuthManager>,
    web_handle: WebServerSlot,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    if !has_graphical_session() {
        info!("No graphical session detected; skipping system tray.");
        return;
    }

    let icons_path = icons_dir();
    if !icons_path.join("uziwatch.png").exists() {
        let gen_script = project_root().join("icons").join("generate_icons.py");
        if gen_script.exists() {
            let _ = Command::new("/usr/bin/python3").arg(gen_script).status();
        }
    }

    let initial_snap = bridge.snapshot();
    let cfg = bridge.config();
    let (web_enabled, web_url) = build_web_url(&bridge);
    let pin = if web_enabled && cfg.web_require_pin {
        auth.pin()
    } else {
        String::new()
    };

    let shared = Arc::new(StdMutex::new(TrayShared::new(
        &initial_snap,
        icons_path.to_string_lossy().to_string(),
        web_enabled,
        web_url,
        &pin,
    )));

    let (action_tx, mut action_rx) = mpsc::unbounded_channel::<TrayAction>();

    let session_conn = match Connection::session().await {
        Ok(c) => c,
        Err(err) => {
            warn!("Could not connect to session D-Bus (tray disabled): {}", err);
            return;
        }
    };

    let sni = StatusNotifierItem {
        shared: shared.clone(),
        action_tx: action_tx.clone(),
    };
    let menu = DBusMenu {
        shared: shared.clone(),
        action_tx,
    };

    if let Err(err) = session_conn.object_server().at("/MenuBar", menu).await {
        warn!("Failed exporting /MenuBar: {}", err);
        return;
    }
    if let Err(err) = session_conn
        .object_server()
        .at("/StatusNotifierItem", sni)
        .await
    {
        warn!("Failed exporting /StatusNotifierItem: {}", err);
        return;
    }

    let bus_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    if let Err(err) = session_conn.request_name(bus_name.as_str()).await {
        warn!("Failed requesting D-Bus name {}: {}", bus_name, err);
        return;
    }

    register_tray(&session_conn).await;

    let tray_notify = bridge.tray_notify();
    let mut last_sig: Option<MenuSignature> = None;
    sync_tray_state(&session_conn, &shared, &bridge, &auth, &mut last_sig, true).await;

    // Watch StatusNotifierWatcher restarts (e.g. GNOME Shell restart / unlock)
    {
        let watcher_conn = session_conn.clone();
        let watcher_notify = tray_notify.clone();
        let mut watcher_shutdown = shutdown_rx.clone();
        tokio::spawn(async move {
            if let Ok(dbus_proxy) = zbus::fdo::DBusProxy::new(&watcher_conn).await
                && let Ok(mut stream) = dbus_proxy.receive_name_owner_changed().await
            {
                loop {
                    tokio::select! {
                        _ = watcher_shutdown.changed() => break,
                        sig_opt = stream.next() => {
                            let Some(sig) = sig_opt else { break };
                            if let Ok(args) = sig.args() {
                                let name = args.name().as_str();
                                let new_owner = args.new_owner().as_ref().map(|o| o.as_str()).unwrap_or("");
                                if !new_owner.is_empty()
                                    && (name == "org.kde.StatusNotifierWatcher"
                                        || name == "org.ayatana.StatusNotifierWatcher")
                                {
                                    info!("Detected {} startup; re-registering UziWatch tray icon.", name);
                                    register_tray(&watcher_conn).await;
                                    watcher_notify.notify_one();
                                }
                            }
                        }
                    }
                }
            }
        });
    }

    info!("UziWatch native Rust D-Bus tray indicator started.");

    let mut periodic = tokio::time::interval(Duration::from_secs(5));
    periodic.tick().await;

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                debug!("Shutting down UziWatch tray indicator.");
                break;
            }
            _ = tray_notify.notified() => {
                sync_tray_state(&session_conn, &shared, &bridge, &auth, &mut last_sig, false).await;
            }
            _ = periodic.tick() => {
                sync_tray_state(&session_conn, &shared, &bridge, &auth, &mut last_sig, false).await;
            }
            Some(action) = action_rx.recv() => {
                match action {
                    TrayAction::ToggleWeb => {
                        let mut guard = web_handle.lock().await;
                        let now_enabled = if let Some((wtx, wh)) = guard.take() {
                            let _ = wtx.send(true);
                            let _ = tokio::time::timeout(Duration::from_secs(2), wh).await;
                            info!("UziWatch WebApp server stopped via tray.");
                            false
                        } else {
                            let (wtx, wrx) = watch::channel(false);
                            let b = bridge.clone();
                            let a = auth.clone();
                            let task = tokio::spawn(async move {
                                if let Err(err) = crate::server::run_web_server(b, a, wrx).await {
                                    warn!("UziWatch WebApp server error: {}", err);
                                }
                            });
                            *guard = Some((wtx, task));
                            info!("UziWatch WebApp server started via tray.");
                            true
                        };
                        drop(guard);
                        let mut new_cfg = bridge.config();
                        new_cfg.web_enabled = now_enabled;
                        if let Err(err) = bridge.update_config(new_cfg) {
                            warn!("Failed persisting web_enabled in UziWatch config: {}", err);
                        }
                        sync_tray_state(&session_conn, &shared, &bridge, &auth, &mut last_sig, true).await;
                    }
                    TrayAction::OpenWeb => {
                        let url = shared.lock().unwrap().uziwatch_web_url.clone();
                        open_url_in_browser(&url);
                    }
                    TrayAction::CopyPin => {
                        let pin = shared.lock().unwrap().current_pin.clone();
                        if !pin.is_empty() && copy_to_clipboard(&pin) {
                            info!("Copied UziWatch Pairing PIN to clipboard");
                            notify_clipboard_pin(&pin);
                        }
                    }
                    TrayAction::ResetPin => {
                        match auth.rotate() {
                            Ok(new_pin) => {
                                info!("Rotated UziWatch pairing PIN via tray.");
                                let cfg_n = bridge.config();
                                send_notification(
                                    &cfg_n,
                                    bridge.http(),
                                    "UziWatch: Novo PIN",
                                    &format!("🔑 Novo PIN de pareamento: {new_pin}\nTodas as sessões anteriores foram encerradas."),
                                ).await;
                                sync_tray_state(&session_conn, &shared, &bridge, &auth, &mut last_sig, true).await;
                            }
                            Err(err) => warn!("Failed rotating pairing PIN: {}", err),
                        }
                    }
                    TrayAction::OpenPlex => {
                        let url = shared.lock().unwrap().plex_web_url.clone();
                        open_url_in_browser(&url);
                    }
                    TrayAction::ViewLogs => open_terminal_logs(),
                    TrayAction::EditConfig => open_config_file(),
                    TrayAction::ToggleAutostart => {
                        let target = !shared.lock().unwrap().autostart_enabled;
                        let new_val = set_linux_autostart(target);
                        shared.lock().unwrap().autostart_enabled = new_val;
                        sync_tray_state(&session_conn, &shared, &bridge, &auth, &mut last_sig, true).await;
                    }
                    TrayAction::RestartService => {
                        info!("Tray clicked: Restarting uziwatch.service");
                        let _ = Command::new("systemctl")
                            .args(["--user", "restart", "uziwatch.service"])
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .spawn();
                    }
                    TrayAction::StopService => {
                        info!("Tray clicked: Stopping uziwatch.service");
                        let _ = Command::new("systemctl")
                            .args(["--user", "stop", "uziwatch.service"])
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .spawn();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::PlaybackSnapshot;
    use std::collections::HashSet;

    fn sample_snapshot(watching: bool, queued: bool) -> BridgeSnapshot {
        BridgeSnapshot {
            plex_online: true,
            current_playback: if watching {
                Some(PlaybackSnapshot {
                    show: "Dexter".to_string(),
                    season: 1,
                    ep: 3,
                    progress_pct: 64.0,
                })
            } else {
                None
            },
            active_sessions: Vec::new(),
            last_queued: if queued {
                Some("Dexter S01 (2 eps)".to_string())
            } else {
                None
            },
            queue_history: Vec::new(),
            recently_queued: false,
            ahead_count: 2,
            watched_threshold: 0.90,
            plex_web_url: "http://127.0.0.1:32400/web".to_string(),
        }
    }

    #[test]
    fn dbusmenu_ids_are_unique_and_serialize_cleanly() {
        let snap = sample_snapshot(true, true);
        let shared = TrayShared::new(
            &snap,
            "/tmp".to_string(),
            true,
            "https://127.0.0.1:8004".to_string(),
            "123456",
        );

        let ids: Vec<i32> = shared.menu_items.iter().map(|m| m.id).collect();
        let uniq: HashSet<i32> = ids.iter().copied().collect();
        assert_eq!(ids.len(), uniq.len(), "Menu item IDs must be unique");

        for item in &shared.menu_items {
            let _v = item_node_as_variant(item);
        }
    }

    #[test]
    fn icon_selection_covers_all_states() {
        let mut snap = sample_snapshot(false, false);
        assert_eq!(pick_icon_and_title(&snap).0, "uziwatch");

        snap.plex_online = false;
        assert_eq!(pick_icon_and_title(&snap).0, "uziwatch-error");

        snap = sample_snapshot(true, false);
        let (icon, title) = pick_icon_and_title(&snap);
        assert_eq!(icon, "uziwatch-active");
        assert_eq!(title, "UziWatch: Dexter S01E03");

        snap.recently_queued = true;
        snap.last_queued = Some("Dexter S01 (2 eps)".to_string());
        assert_eq!(pick_icon_and_title(&snap).0, "uziwatch-downloading");
    }
}
