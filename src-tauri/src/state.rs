use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use wizzard_core::colour::Hsv;
use wizzard_core::config::{
    AppConfig, BulbConfig, ConstantBrightnessConfig, DEFAULT_TICK_RATE_HZ, Settings,
    default_config_path, load_from_path, save_to_path,
};
use wizzard_core::discovery::{
    DiscoveredBulb, DiscoveryOptions, DiscoverySession, ResolveOptions, ResolvedBulb,
    apply_resolved_ips, normalise_mac, resolve_saved_bulbs,
};
use wizzard_core::engine::BulbRunner;

const DEFAULT_WIZ_PORT: u16 = 38899;
const DEFAULT_DISCOVERY_DURATION: Duration = Duration::from_secs(5);
pub const BULBS_RESOLVED_EVENT: &str = "bulbs-resolved";

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiscoveryEvent {
    Found { bulb: DiscoveredBulb },
    Finished,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ConnectBulbRequest {
    pub name: String,
    pub mac: String,
    pub ip: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub firmware: Option<String>,
}

struct DiscoveryHandle {
    scan_id: u64,
    cancel_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl DiscoveryHandle {
    async fn stop(mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.task.await;
    }
}

struct StartupResolveHandle {
    cancel_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl StartupResolveHandle {
    async fn stop(mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.task.await;
    }
}

struct InnerState {
    config: AppConfig,
    config_path: Option<PathBuf>,
    persistence_blocked: Option<String>,
    config_revision: u64,
    last_persisted_revision: u64,
    runners: HashMap<String, BulbRunner>,
    discovery: Option<DiscoveryHandle>,
    startup_resolve: Option<StartupResolveHandle>,
    shutting_down: bool,
    discovery_generation: u64,
    next_id: u64,
}

impl InnerState {
    fn new(
        config: AppConfig,
        config_path: Option<PathBuf>,
        persistence_blocked: Option<String>,
    ) -> Self {
        Self {
            config,
            config_path,
            persistence_blocked,
            config_revision: 0,
            last_persisted_revision: 0,
            runners: HashMap::new(),
            discovery: None,
            startup_resolve: None,
            shutting_down: false,
            discovery_generation: 0,
            next_id: 1,
        }
    }

    fn mark_dirty(&mut self) {
        self.config_revision = self.config_revision.saturating_add(1);
    }

    fn allocate_bulb_id(&mut self) -> String {
        let seq = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        format!("bulb-{millis}-{seq}")
    }

    fn saved_macs(&self) -> HashSet<String> {
        self.config
            .bulbs
            .iter()
            .map(|b| normalise_mac(&b.mac).unwrap_or_else(|| b.mac.to_ascii_lowercase()))
            .collect()
    }
}

#[derive(Clone)]
pub struct AppState {
    inner: Arc<Mutex<InnerState>>,
    persist_lock: Arc<Mutex<()>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::load_default()
    }
}

impl AppState {
    pub fn load_default() -> Self {
        match default_config_path() {
            Ok(path) => Self::from_path(Some(path)),
            Err(err) => {
                eprintln!("WiZzard: could not resolve config path ({err}); running in memory");
                Self::from_path(None)
            }
        }
    }

    pub fn from_path(config_path: Option<PathBuf>) -> Self {
        let (config, persistence_blocked) = match config_path.as_deref() {
            Some(path) => match load_from_path(path) {
                Ok(Some(loaded)) => (loaded, None),
                Ok(None) => (AppConfig::default(), None),
                Err(err) => {
                    let message = format!(
                        "failed to load config at {} ({err}); refusing to overwrite existing file",
                        path.display()
                    );
                    eprintln!("WiZzard: {message}");
                    (AppConfig::default(), Some(message))
                }
            },
            None => (AppConfig::default(), None),
        };

        Self {
            inner: Arc::new(Mutex::new(InnerState::new(
                config,
                config_path,
                persistence_blocked,
            ))),
            persist_lock: Arc::new(Mutex::new(())),
        }
    }

    async fn persist_latest(&self) -> Result<(), String> {
        let _persist_guard = self.persist_lock.lock().await;
        let (path, config, target_revision) = {
            let guard = self.inner.lock().await;
            if let Some(reason) = guard.persistence_blocked.as_ref() {
                return Err(reason.clone());
            }
            let Some(path) = guard.config_path.clone() else {
                return Ok(());
            };
            if guard.last_persisted_revision >= guard.config_revision {
                return Ok(());
            }
            (path, guard.config.clone(), guard.config_revision)
        };

        tokio::task::spawn_blocking(move || save_to_path(&path, &config))
            .await
            .map_err(|err| format!("config save task panicked: {err}"))?
            .map_err(|err| format!("failed to save config: {err}"))?;

        let mut guard = self.inner.lock().await;
        if target_revision > guard.last_persisted_revision {
            guard.last_persisted_revision = target_revision;
        }
        Ok(())
    }

    pub async fn start_saved_bulbs_and_resolve(&self, app_handle: AppHandle) {
        let (saved_bulbs, tick_rate_hz) = {
            let guard = self.inner.lock().await;
            (
                guard.config.bulbs.clone(),
                guard.config.settings.tick_rate_hz,
            )
        };

        if saved_bulbs.is_empty() {
            return;
        }

        // Connect saved bulbs immediately at their last-known IP so the common
        // unchanged-IP case starts streaming with zero startup delay.
        for bulb in &saved_bulbs {
            if self.inner.lock().await.shutting_down {
                return;
            }
            let Ok(ip) = bulb.ip.trim().parse::<IpAddr>() else {
                eprintln!(
                    "WiZzard: saved bulb {} has invalid IP {:?}; waiting for MAC resolution",
                    bulb.name, bulb.ip
                );
                continue;
            };
            let addr = SocketAddr::new(ip, DEFAULT_WIZ_PORT);
            match BulbRunner::connect(addr, bulb.clone(), tick_rate_hz).await {
                Ok(runner) => {
                    let mut guard = self.inner.lock().await;
                    let current = if guard.shutting_down {
                        None
                    } else {
                        guard.config.bulbs.iter().find(|b| b.id == bulb.id).cloned()
                    };
                    match current {
                        Some(latest) if !guard.runners.contains_key(&bulb.id) => {
                            if latest != *bulb {
                                runner.apply_config(latest);
                            }
                            guard.runners.insert(bulb.id.clone(), runner);
                        }
                        _ => {
                            drop(guard);
                            runner.shutdown().await;
                        }
                    }
                }
                Err(err) => {
                    eprintln!(
                        "WiZzard: failed to open socket for saved bulb {} ({addr}): {err}",
                        bulb.name
                    );
                }
            }
        }

        if self.inner.lock().await.shutting_down {
            return;
        }

        // Kick off a bounded MAC-based IP re-resolution sweep in the background
        // to heal any bulb whose IP moved over DHCP.
        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        let state = self.clone();
        let task = tokio::spawn(async move {
            let resolved = tokio::select! {
                _ = &mut cancel_rx => return,
                result = resolve_saved_bulbs(&saved_bulbs, ResolveOptions::default()) => {
                    match result {
                        Ok(resolved) => resolved,
                        Err(err) => {
                            eprintln!("WiZzard: startup MAC IP resolution failed: {err}");
                            return;
                        }
                    }
                }
            };

            if !resolved.is_empty() {
                state.apply_resolutions(resolved, Some(&app_handle)).await;
            }
        });

        let previous = {
            let mut guard = self.inner.lock().await;
            if guard.shutting_down {
                drop(guard);
                let _ = cancel_tx.send(());
                let _ = task.await;
                return;
            }
            guard.startup_resolve.replace(StartupResolveHandle {
                cancel_tx: Some(cancel_tx),
                task,
            })
        };
        if let Some(prev) = previous {
            prev.stop().await;
        }
    }

    async fn apply_resolutions(&self, resolved: Vec<ResolvedBulb>, app_handle: Option<&AppHandle>) {
        let (changed, reconnect_targets, config_dirty) = {
            let mut guard = self.inner.lock().await;
            let before = guard.config.bulbs.clone();
            let changed = apply_resolved_ips(&mut guard.config.bulbs, &resolved);
            let config_dirty = guard.config.bulbs != before;
            if config_dirty {
                guard.mark_dirty();
            }

            let changed_ids: HashSet<String> = changed.iter().map(|c| c.id.clone()).collect();
            let tick_rate_hz = guard.config.settings.tick_rate_hz;
            let mut reconnect_targets = Vec::new();
            for entry in &resolved {
                let needs_connect =
                    changed_ids.contains(&entry.id) || !guard.runners.contains_key(&entry.id);
                if !needs_connect {
                    continue;
                }
                let Some(addr) = entry.socket_addr() else {
                    continue;
                };
                if let Some(bulb_cfg) = guard
                    .config
                    .bulbs
                    .iter()
                    .find(|b| b.id == entry.id)
                    .cloned()
                {
                    reconnect_targets.push((bulb_cfg, addr, tick_rate_hz));
                }
            }

            (changed, reconnect_targets, config_dirty)
        };

        if config_dirty && let Err(err) = self.persist_latest().await {
            eprintln!("WiZzard: failed to persist resolved bulb IPs: {err}");
        }

        for (bulb_cfg, addr, tick_rate_hz) in reconnect_targets {
            match BulbRunner::connect(addr, bulb_cfg.clone(), tick_rate_hz).await {
                Ok(new_runner) => {
                    let old_runner = {
                        let mut guard = self.inner.lock().await;
                        match guard
                            .config
                            .bulbs
                            .iter()
                            .find(|b| b.id == bulb_cfg.id)
                            .cloned()
                        {
                            Some(latest) => {
                                if latest != bulb_cfg {
                                    new_runner.apply_config(latest);
                                }
                                guard.runners.insert(bulb_cfg.id.clone(), new_runner)
                            }
                            None => {
                                drop(guard);
                                new_runner.shutdown().await;
                                continue;
                            }
                        }
                    };
                    if let Some(old) = old_runner {
                        old.shutdown().await;
                    }
                }
                Err(err) => {
                    eprintln!(
                        "WiZzard: failed to reconnect bulb {} at {addr}: {err}",
                        bulb_cfg.name
                    );
                }
            }
        }

        if !changed.is_empty()
            && let Some(handle) = app_handle
        {
            let _ = handle.emit(BULBS_RESOLVED_EVENT, &changed);
        }
    }

    pub async fn get_config(&self) -> AppConfig {
        self.inner.lock().await.config.clone()
    }

    pub async fn start_discovery(
        &self,
        app_handle: AppHandle,
        on_event: Channel<DiscoveryEvent>,
        duration_ms: Option<u64>,
    ) -> Result<u64, String> {
        let (scan_id, prev, saved_macs) = {
            let mut guard = self.inner.lock().await;
            guard.discovery_generation = guard.discovery_generation.saturating_add(1);
            let scan_id = guard.discovery_generation;
            (scan_id, guard.discovery.take(), guard.saved_macs())
        };
        if let Some(handle) = prev {
            handle.stop().await;
        }

        let mut session = DiscoverySession::start(DiscoveryOptions {
            saved_macs,
            ..DiscoveryOptions::default()
        })
        .await
        .map_err(|err| err.to_string())?;

        // A newer start_discovery or stop_discovery superseded us while the
        // UDP socket was being set up; drop the session cleanly without
        // clobbering the newer scan.
        {
            let guard = self.inner.lock().await;
            if guard.discovery_generation != scan_id {
                return Ok(scan_id);
            }
        }

        let duration = duration_ms
            .filter(|&ms| ms > 0)
            .map_or(DEFAULT_DISCOVERY_DURATION, Duration::from_millis);
        let deadline = Instant::now() + duration;

        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        let state = self.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut cancel_rx => break,
                    _ = tokio::time::sleep_until(deadline) => break,
                    item = session.recv() => {
                        let Some(bulb) = item else {
                            break;
                        };
                        if bulb.already_saved {
                            state.heal_saved_bulb_if_moved(&bulb, &app_handle).await;
                        }
                        if on_event.send(DiscoveryEvent::Found { bulb }).is_err() {
                            break;
                        }
                    }
                }
            }
            drop(session);
            let _ = on_event.send(DiscoveryEvent::Finished);
            let mut guard = state.inner.lock().await;
            if guard
                .discovery
                .as_ref()
                .is_some_and(|h| h.scan_id == scan_id)
            {
                guard.discovery = None;
            }
        });

        let mut guard = self.inner.lock().await;
        if guard.discovery_generation != scan_id {
            drop(guard);
            let _ = cancel_tx.send(());
            let _ = task.await;
            return Ok(scan_id);
        }
        let older = guard.discovery.replace(DiscoveryHandle {
            scan_id,
            cancel_tx: Some(cancel_tx),
            task,
        });
        drop(guard);
        if let Some(older) = older {
            older.stop().await;
        }
        Ok(scan_id)
    }

    async fn heal_saved_bulb_if_moved(&self, discovered: &DiscoveredBulb, app_handle: &AppHandle) {
        let maybe_resolved = {
            let guard = self.inner.lock().await;
            guard
                .config
                .bulbs
                .iter()
                .find(|saved| {
                    normalise_mac(&saved.mac)
                        .as_deref()
                        .unwrap_or(saved.mac.as_str())
                        == discovered.mac
                        && saved.ip != discovered.ip
                })
                .map(|saved| ResolvedBulb {
                    id: saved.id.clone(),
                    mac: discovered.mac.clone(),
                    previous_ip: saved.ip.clone(),
                    current_ip: discovered.ip.clone(),
                    port: discovered.port,
                    model: discovered.model.clone(),
                    firmware: discovered.firmware.clone(),
                })
        };

        if let Some(resolved) = maybe_resolved {
            self.apply_resolutions(vec![resolved], Some(app_handle))
                .await;
        }
    }

    pub async fn stop_discovery(&self, scan_id: Option<u64>) {
        let handle = {
            let mut guard = self.inner.lock().await;
            match scan_id {
                None => {
                    guard.discovery_generation = guard.discovery_generation.saturating_add(1);
                    guard.discovery.take()
                }
                Some(target_id) => {
                    if guard.discovery_generation == target_id {
                        guard.discovery_generation = guard.discovery_generation.saturating_add(1);
                    }
                    if guard
                        .discovery
                        .as_ref()
                        .is_some_and(|h| h.scan_id == target_id)
                    {
                        guard.discovery.take()
                    } else {
                        None
                    }
                }
            }
        };
        if let Some(handle) = handle {
            handle.stop().await;
        }
    }

    pub async fn connect_bulb(&self, request: ConnectBulbRequest) -> Result<BulbConfig, String> {
        let name = request.name.trim();
        if name.is_empty() {
            return Err("bulb name cannot be empty".to_owned());
        }
        let mac = normalise_mac(&request.mac)
            .ok_or_else(|| format!("invalid MAC address: {}", request.mac))?;
        let ip: IpAddr = request
            .ip
            .trim()
            .parse()
            .map_err(|_| format!("invalid IP address: {}", request.ip))?;
        let port = request.port.unwrap_or(DEFAULT_WIZ_PORT);
        let addr = SocketAddr::new(ip, port);

        let (bulb_cfg, tick_rate_hz) = {
            let mut guard = self.inner.lock().await;
            if guard
                .config
                .bulbs
                .iter()
                .any(|b| normalise_mac(&b.mac).as_deref().unwrap_or(b.mac.as_str()) == mac)
            {
                return Err(format!("bulb with MAC {mac} is already saved"));
            }
            let id = guard.allocate_bulb_id();
            let mut bulb_cfg = BulbConfig::new(id, name, mac, ip.to_string());
            bulb_cfg.model = request.model.filter(|m| !m.trim().is_empty());
            bulb_cfg.firmware = request.firmware.filter(|f| !f.trim().is_empty());
            (bulb_cfg, guard.config.settings.tick_rate_hz)
        };

        let runner = BulbRunner::connect(addr, bulb_cfg.clone(), tick_rate_hz)
            .await
            .map_err(|err| format!("failed to connect to bulb at {addr}: {err}"))?;

        {
            let mut guard = self.inner.lock().await;
            if guard
                .config
                .bulbs
                .iter()
                .any(|b| normalise_mac(&b.mac).as_deref().unwrap_or(b.mac.as_str()) == bulb_cfg.mac)
            {
                drop(guard);
                runner.shutdown().await;
                return Err(format!("bulb with MAC {} is already saved", bulb_cfg.mac));
            }
            guard.runners.insert(bulb_cfg.id.clone(), runner);
            guard.config.bulbs.push(bulb_cfg.clone());
            guard.mark_dirty();
        }

        self.persist_latest().await?;
        Ok(bulb_cfg)
    }

    pub async fn rename_bulb(&self, id: &str, name: &str) -> Result<BulbConfig, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("bulb name cannot be empty".to_owned());
        }
        let updated = {
            let mut guard = self.inner.lock().await;
            let bulb = guard
                .config
                .bulbs
                .iter_mut()
                .find(|b| b.id == id)
                .ok_or_else(|| format!("unknown bulb id: {id}"))?;
            bulb.name = trimmed.to_owned();
            let cloned = bulb.clone();
            guard.mark_dirty();
            cloned
        };
        self.persist_latest().await?;
        Ok(updated)
    }

    pub async fn forget_bulb(&self, id: &str) -> Result<(), String> {
        let runner = {
            let mut guard = self.inner.lock().await;
            let before = guard.config.bulbs.len();
            guard.config.bulbs.retain(|b| b.id != id);
            if guard.config.bulbs.len() == before {
                return Err(format!("unknown bulb id: {id}"));
            }
            guard.mark_dirty();
            guard.runners.remove(id)
        };
        if let Some(runner) = runner {
            runner.shutdown().await;
        }
        self.persist_latest().await?;
        Ok(())
    }

    pub async fn set_bulb_enabled(&self, id: &str, enabled: bool) -> Result<BulbConfig, String> {
        let updated = {
            let mut guard = self.inner.lock().await;
            let updated = {
                let bulb = guard
                    .config
                    .bulbs
                    .iter_mut()
                    .find(|b| b.id == id)
                    .ok_or_else(|| format!("unknown bulb id: {id}"))?;
                bulb.enabled = enabled;
                bulb.clone()
            };
            if let Some(runner) = guard.runners.get(id) {
                runner.set_enabled(enabled);
            }
            guard.mark_dirty();
            updated
        };
        self.persist_latest().await?;
        Ok(updated)
    }

    pub async fn set_constant_colour(&self, id: &str, colour: Hsv) -> Result<BulbConfig, String> {
        let normalised = Hsv::new(colour.h, colour.s, colour.v);
        let updated = {
            let mut guard = self.inner.lock().await;
            let updated = {
                let bulb = guard
                    .config
                    .bulbs
                    .iter_mut()
                    .find(|b| b.id == id)
                    .ok_or_else(|| format!("unknown bulb id: {id}"))?;
                bulb.colour.constant.colour = normalised;
                bulb.clone()
            };
            if let Some(runner) = guard.runners.get(id) {
                runner.set_constant_colour(normalised);
            }
            guard.mark_dirty();
            updated
        };
        self.persist_latest().await?;
        Ok(updated)
    }

    pub async fn set_constant_brightness(
        &self,
        id: &str,
        value: f32,
    ) -> Result<BulbConfig, String> {
        let clamped = ConstantBrightnessConfig::new(value);
        let updated = {
            let mut guard = self.inner.lock().await;
            let updated = {
                let bulb = guard
                    .config
                    .bulbs
                    .iter_mut()
                    .find(|b| b.id == id)
                    .ok_or_else(|| format!("unknown bulb id: {id}"))?;
                bulb.brightness.constant = clamped;
                bulb.clone()
            };
            if let Some(runner) = guard.runners.get(id) {
                runner.set_constant_brightness(clamped.value);
            }
            guard.mark_dirty();
            updated
        };
        self.persist_latest().await?;
        Ok(updated)
    }

    pub async fn add_favourite_colour(&self, hex: &str) -> Result<Vec<String>, String> {
        let (favourites, changed) = {
            let mut guard = self.inner.lock().await;
            let before = guard.config.favourite_colours.len();
            guard
                .config
                .add_favourite_colour(hex)
                .map_err(|err| err.to_string())?;
            let changed = guard.config.favourite_colours.len() != before;
            if changed {
                guard.mark_dirty();
            }
            (guard.config.favourite_colours.clone(), changed)
        };
        if changed {
            self.persist_latest().await?;
        }
        Ok(favourites)
    }

    pub async fn remove_favourite_colour(&self, hex: &str) -> Result<Vec<String>, String> {
        let (favourites, removed) = {
            let mut guard = self.inner.lock().await;
            let removed = guard
                .config
                .remove_favourite_colour(hex)
                .map_err(|err| err.to_string())?;
            if removed {
                guard.mark_dirty();
            }
            (guard.config.favourite_colours.clone(), removed)
        };
        if removed {
            self.persist_latest().await?;
        }
        Ok(favourites)
    }

    pub async fn update_settings(&self, mut settings: Settings) -> Result<Settings, String> {
        if settings.tick_rate_hz == 0 {
            settings.tick_rate_hz = DEFAULT_TICK_RATE_HZ;
        }
        let (tick_rate_changed, bulbs) = {
            let mut guard = self.inner.lock().await;
            let tick_rate_changed = guard.config.settings.tick_rate_hz != settings.tick_rate_hz;
            if guard.config.settings != settings {
                guard.config.settings = settings;
                guard.mark_dirty();
            }
            (tick_rate_changed, guard.config.bulbs.clone())
        };

        self.persist_latest().await?;

        if tick_rate_changed {
            for bulb in bulbs {
                let Ok(ip) = bulb.ip.trim().parse::<IpAddr>() else {
                    continue;
                };
                let addr = SocketAddr::new(ip, DEFAULT_WIZ_PORT);
                if let Ok(new_runner) =
                    BulbRunner::connect(addr, bulb.clone(), settings.tick_rate_hz).await
                {
                    let old_runner = {
                        let mut guard = self.inner.lock().await;
                        match guard.config.bulbs.iter().find(|b| b.id == bulb.id).cloned() {
                            Some(latest) => {
                                if latest != bulb {
                                    new_runner.apply_config(latest);
                                }
                                guard.runners.insert(bulb.id.clone(), new_runner)
                            }
                            None => {
                                drop(guard);
                                new_runner.shutdown().await;
                                continue;
                            }
                        }
                    };
                    if let Some(old) = old_runner {
                        old.shutdown().await;
                    }
                }
            }
        }

        Ok(settings)
    }

    pub async fn shutdown_all(&self) {
        let (startup_resolve, discovery, runners) = {
            let mut guard = self.inner.lock().await;
            guard.shutting_down = true;
            guard.discovery_generation = guard.discovery_generation.saturating_add(1);
            let startup_resolve = guard.startup_resolve.take();
            let discovery = guard.discovery.take();
            let runners: Vec<BulbRunner> = guard.runners.drain().map(|(_, r)| r).collect();
            (startup_resolve, discovery, runners)
        };
        if let Some(handle) = startup_resolve {
            handle.stop().await;
        }
        if let Some(handle) = discovery {
            handle.stop().await;
        }
        if let Err(err) = self.persist_latest().await {
            eprintln!("WiZzard: failed to flush config during shutdown: {err}");
        }
        for runner in runners {
            runner.shutdown().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempConfigPath {
        dir: PathBuf,
        file: PathBuf,
    }

    impl TempConfigPath {
        fn new(prefix: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "wizzard-state-test-{prefix}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let file = dir.join("config.json");
            Self { dir, file }
        }
    }

    impl Drop for TempConfigPath {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[tokio::test]
    async fn mutations_persist_atomically_across_restarts_and_resolution_updates_ip() {
        let tmp = TempConfigPath::new("restart");

        let state = AppState::from_path(Some(tmp.file.clone()));
        let added = state
            .connect_bulb(ConnectBulbRequest {
                name: "Lamp 1".into(),
                mac: "98:77:D5:23:0F:0A".into(),
                ip: "127.0.0.1".into(),
                port: Some(38899),
                model: Some("ESP25_SHRGB_01".into()),
                firmware: Some("1.38.0".into()),
            })
            .await
            .unwrap();

        state.rename_bulb(&added.id, "Living Room").await.unwrap();
        state
            .set_constant_colour(&added.id, Hsv::new(280.0, 0.9, 1.0))
            .await
            .unwrap();
        state.set_constant_brightness(&added.id, 0.6).await.unwrap();
        state.set_bulb_enabled(&added.id, false).await.unwrap();

        let favs = state.add_favourite_colour("A855F7").await.unwrap();
        assert_eq!(favs, vec!["#a855f7"]);
        let favs = state.add_favourite_colour("#22d3ee").await.unwrap();
        assert_eq!(favs, vec!["#a855f7", "#22d3ee"]);
        let favs = state.remove_favourite_colour("#a855f7").await.unwrap();
        assert_eq!(favs, vec!["#22d3ee"]);

        let mut settings = state.get_config().await.settings;
        settings.tick_rate_hz = 10;
        state.update_settings(settings).await.unwrap();

        // Simulate a MAC→IP re-resolution healing the bulb's IP.
        state
            .apply_resolutions(
                vec![ResolvedBulb {
                    id: added.id.clone(),
                    mac: "9877d5230f0a".into(),
                    previous_ip: "127.0.0.1".into(),
                    current_ip: "127.0.0.2".into(),
                    port: 38899,
                    model: Some("ESP25_SHRGB_01".into()),
                    firmware: Some("1.39.0".into()),
                }],
                None,
            )
            .await;

        state.shutdown_all().await;

        // Reload into a brand-new AppState and assert every mutation survived.
        let reloaded = AppState::from_path(Some(tmp.file.clone()));
        let cfg = reloaded.get_config().await;
        assert_eq!(cfg.bulbs.len(), 1);
        assert_eq!(cfg.bulbs[0].id, added.id);
        assert_eq!(cfg.bulbs[0].name, "Living Room");
        assert_eq!(cfg.bulbs[0].ip, "127.0.0.2");
        assert_eq!(cfg.bulbs[0].firmware.as_deref(), Some("1.39.0"));
        assert!(!cfg.bulbs[0].enabled);
        assert_eq!(
            cfg.bulbs[0].colour.constant.colour,
            Hsv::new(280.0, 0.9, 1.0)
        );
        assert!((cfg.bulbs[0].brightness.constant.value - 0.6).abs() < 1e-6);
        assert_eq!(cfg.favourite_colours, vec!["#22d3ee"]);
        assert_eq!(cfg.settings.tick_rate_hz, 10);
        reloaded.shutdown_all().await;
    }

    #[tokio::test]
    async fn future_schema_file_is_not_overwritten_on_mutation() {
        let tmp = TempConfigPath::new("future");
        let original = r#"{"schema_version": 99, "bulbs": []}"#;
        fs::write(&tmp.file, original).unwrap();

        let state = AppState::from_path(Some(tmp.file.clone()));
        assert!(state.get_config().await.bulbs.is_empty());

        let err = state.add_favourite_colour("#a855f7").await.unwrap_err();
        assert!(
            err.contains("refusing to overwrite"),
            "unexpected err: {err}"
        );
        assert_eq!(fs::read_to_string(&tmp.file).unwrap(), original);
        state.shutdown_all().await;
    }
}
