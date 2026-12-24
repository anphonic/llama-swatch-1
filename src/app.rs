//! App state, the glue between settings, keychain and the monitor, and the poll loop that
//! delivers background results to the view. Replaces the old Tauri `commands.rs` + `lib.rs`
//! glue and the frontend's `main.ts` boot sequence.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::{AppSpec, Tx};

use crate::api::ActivityRow;
use crate::client::{self, LlamaSwapClient, TestResult};
use crate::config::{self, load_settings, normalize_base_url, ConfigError, SecretStore, Settings};
use crate::monitor::Snapshot;
use crate::runtime::{self, MonitorConfig, MonitorHandle};
use crate::skins::{self, Layout, SkinList};
use crate::update::{self, UpdateInfo};

/// What the view is showing. The Mini strip replaces the whole window content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Setup,
    Dashboard,
    Mini,
}

/// The dashboard's Models / History switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewTab {
    #[default]
    Models,
    History,
}

/// Results of the async actions the view fires, drained by `poll`.
pub enum Msg {
    Load(String, Result<(), String>),
    Unload(String, Result<(), String>),
    Test(Result<TestResult, String>),
    Saved(Result<(Settings, Option<String>), String>),
    Update(Option<UpdateInfo>),
    Skins(Result<SkinList, String>),
    Activity(Result<Vec<ActivityRow>, String>),
}

/// Everything the monitor, settings file and keychain own. Shared with background threads.
pub struct Backend {
    pub config_path: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
    pub monitor: Option<MonitorHandle>,
    pub latest: Arc<Mutex<Option<Snapshot>>>,
    /// Bumped on every monitor restart so a stopping monitor can't publish stale data.
    pub generation: Arc<AtomicU64>,
    /// Set by the sink when a fresh snapshot is waiting in `latest`.
    pub dirty: Arc<AtomicBool>,
    pub inbox: Arc<Mutex<Vec<Msg>>>,
}

impl Backend {
    pub fn new(config_path: PathBuf, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            config_path,
            secrets,
            monitor: None,
            latest: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
            dirty: Arc::new(AtomicBool::new(false)),
            inbox: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Takes the pending snapshot, if the sink published one.
    pub fn take_snapshot(&self) -> Option<Snapshot> {
        if !self.dirty.swap(false, Ordering::SeqCst) {
            return None;
        }
        self.latest.lock().expect("latest poisoned").clone()
    }

    pub fn send(&self, msg: Msg) {
        self.inbox.lock().expect("inbox poisoned").push(msg);
    }

    pub fn drain(&self) -> Vec<Msg> {
        std::mem::take(&mut *self.inbox.lock().expect("inbox poisoned"))
    }
}

/// The setup form's fields, ported from `views/setup.ts`. Text fields are `TextEdit`s so the
/// view can hand them straight to `rune::text_input`.
#[derive(Clone, Default)]
pub struct Form {
    pub url: rune::TextEdit,
    pub key: rune::TextEdit,
    pub remove_key: bool,
    pub poll_s: rune::TextEdit,
    pub load_s: rune::TextEdit,
    pub stop_s: rune::TextEdit,
    pub first_byte_s: rune::TextEdit,
    pub stall_s: rune::TextEdit,
    pub check_updates: bool,
    pub theme: String,
    pub skin: String,
    pub mini_cycle: bool,
}

/// The History tab's state, ported from `views/history.ts`.
#[derive(Clone, Default)]
pub struct HistoryState {
    pub rows: Vec<ActivityRow>,
    /// The History filter: `None` is "All models", like the original <select>.
    pub model: Option<String>,
    pub swaps_only: bool,
    pub error: Option<String>,
    pub refreshed_at: f64,
}

pub struct State {
    pub backend: Backend,
    pub page: Page,
    pub view: ViewTab,
    /// The saved settings, once loaded; `None` until the first read answers.
    pub settings: Option<Settings>,
    pub has_key: bool,
    pub configured: bool,
    pub snapshot: Option<Snapshot>,
    /// The poll clock seconds when `snapshot` arrived, for ages that keep counting.
    pub snap_at: f64,
    pub skins: Option<SkinList>,
    pub skin_note: Option<String>,
    pub update: Option<UpdateInfo>,
    /// The newest release tag whose banner the user dismissed.
    pub update_dismissed: Option<String>,
    /// The one-time "this version checks for updates" notice is up.
    pub check_notice: bool,
    /// This launch's answer to that notice, while it is being saved.
    pub check_answer: Option<bool>,
    pub loaded_only: bool,
    pub compact: bool,
    pub pinned: bool,
    pub toast: Option<String>,
    pub toast_at: f64,
    pub busy: bool,
    pub form: Form,
    pub status: Option<(String, bool)>,
    pub history: HistoryState,
    /// Model ids with a load in flight.
    pub loading: HashSet<String>,
    /// The model the Mini strip is showing while cycling.
    pub mini_shown: Option<String>,
    pub mini_cycle_at: f64,
    pub last_tick: f64,
    pub update_checked: bool,
}

/// The config directory: `%APPDATA%\llama-swatch` on Windows, `~/.config/llama-swatch` on
/// Linux, `~/Library/Application Support/llama-swatch` on macOS.
fn config_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata).join("llama-swatch");
    }
    if let Ok(home) = std::env::var("HOME") {
        if cfg!(target_os = "macos") {
            return PathBuf::from(home).join("Library/Application Support/llama-swatch");
        }
        return PathBuf::from(home).join(".config/llama-swatch");
    }
    PathBuf::from("llama-swatch")
}

impl State {
    pub fn init() -> Self {
        let backend = Backend::new(config_dir().join("settings.json"), Arc::new(config::KeyringStore));
        let mut s = Self {
            backend,
            page: Page::Setup,
            view: ViewTab::Models,
            settings: None,
            has_key: false,
            configured: false,
            snapshot: None,
            snap_at: 0.0,
            skins: None,
            skin_note: None,
            update: None,
            update_dismissed: None,
            check_notice: false,
            check_answer: None,
            loaded_only: false,
            compact: false,
            pinned: false,
            toast: None,
            toast_at: 0.0,
            busy: false,
            form: Form::default(),
            status: None,
            history: HistoryState::default(),
            loading: HashSet::new(),
            mini_shown: None,
            mini_cycle_at: 0.0,
            last_tick: 0.0,
            update_checked: false,
        };
        s.load_settings_view();
        s.skins = Some(skins::list(
            &s.backend.config_path.parent().unwrap_or(std::path::Path::new(".")).join("skins"),
        ));
        if s.configured {
            s.page = Page::Dashboard;
            s.apply_skin();
            s.start_monitor();
            if s.settings.as_ref().is_some_and(|st| st.check_for_updates != Some(false)) {
                s.check_notice = s.settings.as_ref().is_some_and(|st| st.check_for_updates.is_none());
                s.fire_update_check();
            }
        }
        s
    }

    /// Loads settings and the saved-key flag, filling the form from them.
    fn load_settings_view(&mut self) {
        let current = load_settings(&self.backend.config_path);
        self.has_key = current
            .as_ref()
            .map(|s| matches!(self.backend.secrets.get(&s.base_url), Ok(Some(_))))
            .unwrap_or(false);
        self.configured = current.is_some();
        if let Some(s) = current {
            self.form = Form {
                url: rune::TextEdit::new(s.base_url.clone()),
                key: rune::TextEdit::default(),
                remove_key: false,
                poll_s: rune::TextEdit::new(format!("{}", s.poll_interval_ms as f64 / 1000.0)),
                load_s: rune::TextEdit::new(format!("{}", s.thresholds.load_timeout_s)),
                stop_s: rune::TextEdit::new(format!("{}", s.thresholds.stop_timeout_s)),
                first_byte_s: rune::TextEdit::new(format!("{}", s.thresholds.first_byte_timeout_s)),
                stall_s: rune::TextEdit::new(format!("{}", s.thresholds.stream_stall_timeout_s)),
                check_updates: s.check_for_updates.unwrap_or(true),
                theme: theme_to_str(s.theme).to_string(),
                skin: s.skin.clone(),
                mini_cycle: s.mini_cycle,
            };
            self.pinned = s.always_on_top;
            self.settings = Some(s);
        }
    }

    /// The skin in effect, falling back to Standard.
    pub fn skin(&self) -> Option<&skins::Skin> {
        let list = self.skins.as_ref()?;
        let id = self.settings.as_ref().map(|s| s.skin.as_str()).unwrap_or(skins::STANDARD_ID);
        list.skins.iter().find(|k| k.id == id).or_else(|| list.skins.iter().find(|k| k.id == skins::STANDARD_ID))
    }

    pub fn is_mini(&self) -> bool {
        self.page == Page::Mini || self.skin().is_some_and(|k| k.layout == Layout::Mini)
    }

    fn apply_skin(&mut self) {
        if let (Some(list), Some(s)) = (self.skins.as_ref(), self.settings.as_ref()) {
            self.skin_note = if s.skin == skins::STANDARD_ID {
                None
            } else {
                list.skins.iter().find(|k| k.id == s.skin).map(|_| ()).map(|()| String::new()).or_else(|| {
                    Some(format!("Skin \"{}\" not found, using Standard", s.skin.trim_start_matches("file:")))
                })
            };
        }
    }

    /// Starts (or restarts) the monitor for the saved settings and key.
    fn start_monitor(&mut self) {
        let Some(settings) = self.settings.clone() else { return };
        if let Some(mut old) = self.backend.monitor.take() {
            old.stop();
        }
        let mine = {
            let mut guard = self.backend.latest.lock().expect("latest poisoned");
            *guard = None;
            self.backend.generation.fetch_add(1, Ordering::SeqCst) + 1
        };
        self.backend.dirty.store(false, Ordering::SeqCst);
        let key = self.backend.secrets.get(&settings.base_url).ok().flatten();
        let sink = Arc::new(BusSink {
            latest: self.backend.latest.clone(),
            generation: self.backend.generation.clone(),
            dirty: self.backend.dirty.clone(),
            mine,
        });
        match runtime::start(
            MonitorConfig {
                base_url: settings.base_url.clone(),
                api_key: key,
                poll_interval: Duration::from_millis(settings.poll_interval_ms),
                version_retry: runtime::MODELS_REFRESH,
                thresholds: settings.thresholds,
            },
            sink,
        ) {
            Ok(handle) => self.backend.monitor = Some(handle),
            Err(e) => self.toast = Some(format!("monitor failed to start: {e}")),
        }
    }

    fn fire_update_check(&mut self) {
        if self.update_checked {
            return;
        }
        self.update_checked = true;
        let backend = Backend::clone_handles(&self.backend);
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
            let info = match rt {
                Ok(rt) => rt.block_on(update::check(update::GITHUB_API, env!("CARGO_PKG_VERSION"))).ok().flatten(),
                Err(_) => None,
            };
            backend.send(Msg::Update(info));
        });
    }

    fn fire_activity(&mut self) {
        let Some(settings) = self.settings.clone() else { return };
        let backend = Backend::clone_handles(&self.backend);
        std::thread::spawn(move || {
            let key = backend.secrets.get(&settings.base_url).ok().flatten();
            let result = match LlamaSwapClient::new(&settings.base_url, key) {
                Ok(client) => {
                    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
                    match rt {
                        Ok(rt) => rt
                            .block_on(client.activity(200))
                            .map_err(|e| e.to_string())
                            .map(|rows| rows.iter().map(ActivityRow::from).collect::<Vec<ActivityRow>>()),
                        Err(e) => Err(e.to_string()),
                    }
                }
                Err(e) => Err(e.to_string()),
            };
            backend.send(Msg::Activity(result));
        });
    }
}

impl Backend {
    /// Clones the shared handles so a spawned thread can send results back.
    fn clone_handles(&self) -> Arc<Backend> {
        // The inbox, latest, generation and dirty are already shared; the monitor handle and
        // config path are not needed by senders, so this rebuilds a sender-only Backend.
        Arc::new(Backend {
            config_path: self.config_path.clone(),
            secrets: self.backend_secrets(),
            monitor: None,
            latest: self.latest.clone(),
            generation: self.generation.clone(),
            dirty: self.dirty.clone(),
            inbox: self.inbox.clone(),
        })
    }

    fn backend_secrets(&self) -> Arc<dyn SecretStore> {
        self.secrets.clone()
    }
}

/// The sink the monitor publishes through: generation-checked write into `latest` plus a dirty
/// flag `poll` picks up.
struct BusSink {
    latest: Arc<Mutex<Option<Snapshot>>>,
    generation: Arc<AtomicU64>,
    dirty: Arc<AtomicBool>,
    mine: u64,
}

impl runtime::SnapshotSink for BusSink {
    fn emit(&self, snapshot: &Snapshot) {
        let mut guard = self.latest.lock().expect("latest poisoned");
        if self.generation.load(Ordering::SeqCst) != self.mine {
            return;
        }
        *guard = Some(snapshot.clone());
        self.dirty.store(true, Ordering::SeqCst);
    }
}

/// The poll loop: drains background results, picks up snapshots, ticks the ages.
fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    for msg in s.backend.drain() {
        apply_msg(s, msg);
        changed = true;
    }
    if let Some(snap) = s.backend.take_snapshot() {
        s.snapshot = Some(snap);
        s.snap_at = now;
        changed = true;
    }
    if s.page != Page::Setup {
        // Ages ("last seen … ago", busy cards' "last output … ago") keep counting between
        // snapshots, as in the web frontend's one-second re-render.
        if now - s.last_tick >= 1.0 {
            s.last_tick = now;
            changed = true;
        }
        if let Some(at) = s.toast.as_ref().map(|_| s.toast_at) {
            if now - at >= 4.0 {
                s.toast = None;
                changed = true;
            }
        }
        if let Some(answer) = s.check_answer.take() {
            if let Some(st) = s.settings.as_mut() {
                st.check_for_updates = Some(answer);
            }
            if let Some(settings) = s.settings.clone() {
                let path = s.backend.config_path.clone();
                std::thread::spawn(move || {
                    let _ = config::write_settings(&path, &settings);
                });
            }
            changed = true;
        }
        if s.page == Page::Dashboard && s.view == ViewTab::History && now - s.history.refreshed_at >= 5.0 {
            s.history.refreshed_at = now;
            s.fire_activity();
        }
        if s.page == Page::Mini
            && s.settings.as_ref().is_some_and(|st| st.mini_cycle)
            && now - s.mini_cycle_at >= 4.0
        {
            s.mini_cycle_at = now;
            if let Some(snap) = &s.snapshot {
                if snap.mini_order.len() >= 2 {
                    let idx = s
                        .mini_shown
                        .as_ref()
                        .and_then(|id| snap.mini_order.iter().position(|m| m == id))
                        .unwrap_or(0);
                    s.mini_shown = Some(snap.mini_order[(idx + 1) % snap.mini_order.len()].clone());
                    changed = true;
                }
            }
        }
        tx.wake_after(Duration::from_millis(250));
    }
    changed
}

fn apply_msg(s: &mut State, msg: Msg) {
    match msg {
        Msg::Load(id, result) => {
            s.loading.remove(&id);
            if let Err(e) = result {
                s.toast = Some(format!("Could not load {id}: {e}"));
                s.toast_at = s.last_tick;
            }
        }
        Msg::Unload(id, result) => {
            if let Err(e) = result {
                s.toast = Some(format!("Could not unload {id}: {e}"));
                s.toast_at = s.last_tick;
            }
        }
        Msg::Test(result) => {
            s.busy = false;
            s.status = Some(match result {
                Ok(r) => describe_test(r),
                Err(e) => (e, false),
            });
        }
        Msg::Saved(result) => {
            s.busy = false;
            match result {
                Ok((settings, _key)) => {
                    s.settings = Some(settings.clone());
                    s.configured = true;
                    s.page = Page::Dashboard;
                    s.apply_skin();
                    s.start_monitor();
                    s.skins = Some(skins::list(
                        &s.backend.config_path.parent().unwrap_or(std::path::Path::new(".")).join("skins"),
                    ));
                }
                Err(e) => s.status = Some((e, false)),
            }
        }
        Msg::Update(info) => s.update = info,
        Msg::Skins(result) => {
            s.busy = false;
            match result {
                Ok(list) => {
                    s.skins = Some(list);
                    s.apply_skin();
                }
                Err(e) => s.status = Some((e, false)),
            }
        }
        Msg::Activity(result) => {
            match result {
                Ok(mut rows) => {
                    rows.sort_by(|a, b| b.id.cmp(&a.id));
                    s.history.rows = rows;
                    s.history.error = None;
                }
                Err(e) => s.history.error = Some(e),
            }
        }
    }
}

fn describe_test(r: TestResult) -> (String, bool) {
    match r {
        TestResult::Ok { version } => (format!("Connected — llama-swap {version}"), true),
        TestResult::Unreachable { message } => (format!("Can't reach that address: {message}"), false),
        TestResult::Redirect { message } => (format!("{message}. Edit the URL above and test again."), false),
        TestResult::Unauthorized => ("llama-swap needs a valid API key (see apiKeys in its config).".into(), false),
        TestResult::NotLlamaSwap { message } => (format!("That server doesn't look like llama-swap: {message}"), false),
    }
}

/// Actions the view fires. Each spawns a thread; the result comes back through the inbox.

pub fn load_model(s: &mut State, id: String) {
    if s.loading.contains(&id) {
        return;
    }
    s.loading.insert(id.clone());
    let backend = s.backend.clone_handles();
    std::thread::spawn(move || {
        let result = with_saved(&backend, |client| {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
            rt.map_err(|e| e.to_string())?.block_on(client.load_model(&id)).map_err(|e| e.to_string())
        });
        backend.send(Msg::Load(id, result));
    });
}

pub fn unload_model(s: &mut State, id: String) {
    let backend = s.backend.clone_handles();
    std::thread::spawn(move || {
        let result = with_saved(&backend, |client| {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
            rt.map_err(|e| e.to_string())?.block_on(client.unload_model(&id)).map_err(|e| e.to_string())
        });
        backend.send(Msg::Unload(id, result));
    });
}

pub fn test_connection(s: &mut State) {
    let form = s.form.clone();
    let backend = s.backend.clone_handles();
    let has_key = s.has_key;
    s.busy = true;
    std::thread::spawn(move || {
        let result = (|| -> Result<TestResult, String> {
            let url = normalize_base_url(&form.url.text).map_err(|e| e.to_string())?;
            let key = match (form.remove_key, form.key.text.trim()) {
                (_, k) if !k.is_empty() => Some(k.to_string()),
                (true, _) => None,
                (false, _) if has_key => backend.secrets.get(&url).ok().flatten(),
                (false, _) => None,
            };
            let client = LlamaSwapClient::new(&url, key).map_err(|e| e.to_string())?;
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
            Ok(rt.block_on(client::test_connection(&client)))
        })();
        backend.send(Msg::Test(result));
    });
}

pub fn save_settings(s: &mut State) {
    let form = s.form.clone();
    let backend = s.backend.clone_handles();
    let current = s.settings.clone();
    s.busy = true;
    std::thread::spawn(move || {
        let result = (|| -> Result<(Settings, Option<String>), ConfigError> {
            let mut settings = Settings {
                base_url: form.url.text.clone(),
                poll_interval_ms: (read_number(&form.poll_s.text, 2.0) * 1000.0).round() as u64,
                thresholds: crate::state::Thresholds {
                    load_timeout_s: read_u64(&form.load_s.text, 120),
                    stop_timeout_s: read_u64(&form.stop_s.text, 30),
                    first_byte_timeout_s: read_u64(&form.first_byte_s.text, 90),
                    stream_stall_timeout_s: read_u64(&form.stall_s.text, 30),
                },
                always_on_top: current.as_ref().is_some_and(|c| c.always_on_top),
                check_for_updates: Some(form.check_updates),
                theme: str_to_theme(&form.theme),
                skin: form.skin.clone(),
                last_full_skin: current.as_ref().map(|c| c.last_full_skin.clone()).unwrap_or_default(),
                mini_cycle: form.mini_cycle,
                full_bounds: current.as_ref().and_then(|c| c.full_bounds),
            };
            settings = settings.sanitized()?;
            let api_key = if form.remove_key {
                Some(String::new())
            } else if form.key.text.trim().is_empty() {
                None
            } else {
                Some(form.key.text.trim().to_string())
            };
            commands_apply(&backend, &current, settings, api_key)
        })();
        backend.send(Msg::Saved(result.map_err(|e| e.to_string())));
    });
}

/// The key rules from the old `commands.rs::apply_settings`, minus the Tauri glue.
fn commands_apply(
    backend: &Backend,
    current: &Option<Settings>,
    settings: Settings,
    api_key: Option<String>,
) -> Result<(Settings, Option<String>), ConfigError> {
    let _guard = config::lock_writes();
    let old_url = current.as_ref().map(|c| c.base_url.clone()).filter(|u| *u != settings.base_url);
    let key = match api_key {
        Some(k) if !k.trim().is_empty() => {
            backend.secrets.set(&settings.base_url, k.trim())?;
            Some(k.trim().to_string())
        }
        Some(_) => None,
        None if old_url.is_none() && current.is_some() => backend.secrets.get(&settings.base_url).ok().flatten(),
        None => None,
    };
    config::write_settings(&backend.config_path, &settings)?;
    if key.is_none() {
        let _ = backend.secrets.delete(&settings.base_url);
    }
    if let Some(old) = old_url {
        let _ = backend.secrets.delete(&old);
    }
    Ok((settings, key))
}

fn with_saved<F, R>(backend: &Backend, f: F) -> Result<R, String>
where
    F: FnOnce(&LlamaSwapClient) -> Result<R, String>,
{
    let settings = load_settings(&backend.config_path).ok_or("not configured".to_string())?;
    let key = backend.secrets.get(&settings.base_url).ok().flatten();
    let client = LlamaSwapClient::new(&settings.base_url, key).map_err(|e| e.to_string())?;
    f(&client)
}

fn read_number(s: &str, fallback: f64) -> f64 {
    s.trim().parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0).unwrap_or(fallback)
}

fn theme_to_str(t: config::Theme) -> &'static str {
    match t {
        config::Theme::Light => "light",
        config::Theme::Dark => "dark",
        config::Theme::System => "system",
    }
}

fn str_to_theme(s: &str) -> config::Theme {
    match s {
        "light" => config::Theme::Light,
        "dark" => config::Theme::Dark,
        _ => config::Theme::System,
    }
}

fn read_u64(s: &str, fallback: u64) -> u64 {
    s.trim().parse().ok().filter(|n| *n > 0).unwrap_or(fallback)
}

pub fn run() {
    rune::run(AppSpec::<State> {
        poll: Some(poll),
        scenes: &[
            ("setup", |s: &mut State| s.page = Page::Setup),
            ("dash", seed_demo),
            ("history", |s: &mut State| {
                s.view = ViewTab::History;
                seed_history(s);
            }),
        ],
        ..AppSpec::new("Llama Swatch", (481.0, 770.0), State::init, crate::ui::view)
    });
}

/// Fake snapshot for the `--scene dash` headless render.
fn seed_demo(s: &mut State) {
    s.snapshot = Some(crate::monitor::Snapshot {
        host: "https://llamaswap.example".into(),
        connection: crate::monitor::Connection::Connected { latency_ms: 1 },
        last_ok_ms: None,
        version: Some("249".into()),
        version_note: None,
        models: vec![
            crate::monitor::ModelCard {
                id: "qwen4-35b-a3b".into(),
                name: "qwen4-35b-a3b".into(),
                description: String::new(),
                state: crate::state::ModelState::Idle { uptime_s: 261 },
                ttl_s: None,
                ttl_remaining_s: None,
                tok_s_history: vec![180.0, 201.0, 210.0, 195.0, 188.0, 205.0],
                last_request_at_ms: None,
            },
            crate::monitor::ModelCard {
                id: "qwen36-27b".into(),
                name: "qwen36-27b".into(),
                description: String::new(),
                state: crate::state::ModelState::NotLoaded,
                ttl_s: None,
                ttl_remaining_s: None,
                tok_s_history: vec![],
                last_request_at_ms: None,
            },
        ],
        stats: None,
        stats_available: false,
        event_stream: crate::events::EventStream::Live,
        event_read_failed: false,
        last_request: None,
        streamed_bytes: None,
        mini_order: vec!["qwen4-35b-a3b".into()],
    });
}

/// Fake rows for the `--scene history` headless render, including a swap row.
fn seed_history(s: &mut State) {
    let now = chrono::Utc::now().timestamp_millis();
    let row = |id: i64, model: &str, cache: i64, tps: f64| crate::api::ActivityRow {
        id,
        timestamp_ms: Some(now - id * 60_000),
        model: model.into(),
        req_path: "/v1/chat/completions".into(),
        content_type: "text/event-stream".into(),
        status: 200,
        duration_ms: 4200,
        input_tokens: 1200,
        cache_tokens: cache,
        output_tokens: 340,
        tokens_per_second: tps,
    };
    s.history.rows = vec![
        row(3, "qwen4-35b-a3b", 0, 182.4),
        row(2, "qwen36-27b", 0, 95.2),
        row(1, "qwen4-35b-a3b", 900, 201.0),
    ];
}