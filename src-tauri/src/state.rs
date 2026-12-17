use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use wizzard_core::colour::{Hsv, Rgb};
use wizzard_core::config::{
    AppConfig, BulbConfig, ConstantBrightnessConfig, DEFAULT_TICK_RATE_HZ, Settings,
    default_config_path, load_from_path, save_to_path,
};
use wizzard_core::discovery::{
    DiscoveredBulb, DiscoveryOptions, DiscoverySession, ResolveOptions, ResolvedBulb,
    apply_resolved_ips, normalise_mac, resolve_saved_bulbs,
};
use wizzard_core::engine::{BulbReachability, BulbRunner, PreviewSnapshot};
use wizzard_core::liveness::{LivenessConfig, LivenessEvent, LivenessMonitor, WatchedBulb};

const DEFAULT_WIZ_PORT: u16 = 38899;
const DEFAULT_DISCOVERY_DURATION: Duration = Duration::from_secs(5);
/// Minimum interval between preview frames emitted over Tauri's IPC `Channel`
/// (20 Hz maximum rate to avoid high-frequency event instability).
pub const PREVIEW_MIN_INTERVAL: Duration = Duration::from_millis(50);
/// Window after a local write during which external `syncPilot` power fields
/// are ignored so in-flight commands do not fight stale push echoes.
const LOCAL_WRITE_GRACE: Duration = Duration::from_millis(2_500);

pub const BULBS_RESOLVED_EVENT: &str = "bulbs-resolved";
pub const BULB_POWER_SYNCED_EVENT: &str = "bulb-power-synced";

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiscoveryEvent {
    Found { bulb: DiscoveredBulb },
    Finished,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BulbPowerSynced {
    pub id: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BulbPreview {
    pub id: String,
    pub reachability: BulbReachability,
    pub enabled: bool,
    pub colour: Hsv,
    pub brightness: f32,
    pub effective_v: f32,
    pub rgb: Rgb,
    pub hex: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rssi: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PreviewBatch {
    pub bulbs: Vec<BulbPreview>,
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

struct PreviewSubscriptionHandle {
    sub_id: u64,
    cancel_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl PreviewSubscriptionHandle {
    async fn stop(mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.task.await;
    }
}

struct LivenessHandle {
    monitor: Option<LivenessMonitor>,
    event_task: JoinHandle<()>,
}

impl LivenessHandle {
    async fn stop(mut self) {
        if let Some(monitor) = self.monitor.take() {
            monitor.shutdown().await;
        }
        let _ = self.event_task.await;
    }
}

struct InnerState {
    config: AppConfig,
    config_path: Option<PathBuf>,
    persistence_blocked: Option<String>,
    config_revision: u64,
    last_persisted_revision: u64,
    runners: HashMap<String, BulbRunner>,
    reachability: HashMap<String, BulbReachability>,
    rssi: HashMap<String, i32>,
    live_snapshots: HashMap<String, PreviewSnapshot>,
    last_local_write: HashMap<String, Instant>,
    preview_tx: watch::Sender<PreviewBatch>,
    preview_subscription: Option<PreviewSubscriptionHandle>,
    preview_generation: u64,
    liveness: Option<LivenessHandle>,
    app_handle: Option<AppHandle>,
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
        let mut reachability = HashMap::with_capacity(config.bulbs.len());
        let mut live_snapshots = HashMap::with_capacity(config.bulbs.len());
        for bulb in &config.bulbs {
            reachability.insert(bulb.id.clone(), BulbReachability::Checking);
            live_snapshots.insert(bulb.id.clone(), PreviewSnapshot::from_config(bulb));
        }

        let initial_batch = build_preview_batch(
            &config.bulbs,
            &reachability,
            &HashMap::new(),
            &live_snapshots,
        );
        let (preview_tx, _preview_rx) = watch::channel(initial_batch);

        Self {
            config,
            config_path,
            persistence_blocked,
            config_revision: 0,
            last_persisted_revision: 0,
            runners: HashMap::new(),
            reachability,
            rssi: HashMap::new(),
            live_snapshots,
            last_local_write: HashMap::new(),
            preview_tx,
            preview_subscription: None,
            preview_generation: 0,
            liveness: None,
            app_handle: None,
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

    fn publish_preview(&self) {
        let batch = build_preview_batch(
            &self.config.bulbs,
            &self.reachability,
            &self.rssi,
            &self.live_snapshots,
        );
        self.preview_tx.send_if_modified(|current| {
            if *current == batch {
                false
            } else {
                *current = batch;
                true
            }
        });
    }

    fn watch_in_liveness(&self, bulb: &BulbConfig, initial_reachability: BulbReachability) {
        let Some(monitor) = self.liveness.as_ref().and_then(|h| h.monitor.as_ref()) else {
            return;
        };
        let Ok(ip) = bulb.ip.trim().parse::<IpAddr>() else {
            return;
        };
        monitor.watch_bulb(WatchedBulb {
            id: bulb.id.clone(),
            mac: bulb.mac.clone(),
            addr: SocketAddr::new(ip, DEFAULT_WIZ_PORT),
            initial_reachability,
        });
    }

    fn unwatch_in_liveness(&self, id: &str) {
        if let Some(monitor) = self.liveness.as_ref().and_then(|h| h.monitor.as_ref()) {
            monitor.unwatch_bulb(id);
        }
    }

    fn notify_liveness_command(&self, id: &str) {
        if let Some(monitor) = self.liveness.as_ref().and_then(|h| h.monitor.as_ref()) {
            monitor.notify_command_sent(id);
        }
    }

    fn refresh_liveness_push(&self) {
        if let Some(monitor) = self.liveness.as_ref().and_then(|h| h.monitor.as_ref()) {
            monitor.refresh_push();
        }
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

fn build_preview_batch(
    bulbs: &[BulbConfig],
    reachability: &HashMap<String, BulbReachability>,
    rssi: &HashMap<String, i32>,
    live_snapshots: &HashMap<String, PreviewSnapshot>,
) -> PreviewBatch {
    let items = bulbs
        .iter()
        .map(|bulb| {
            let status = reachability
                .get(&bulb.id)
                .copied()
                .unwrap_or(BulbReachability::Checking);
            let snap = live_snapshots
                .get(&bulb.id)
                .copied()
                .unwrap_or_else(|| PreviewSnapshot::from_config(bulb));
            BulbPreview {
                id: bulb.id.clone(),
                reachability: status,
                enabled: snap.enabled,
                colour: snap.colour,
                brightness: snap.brightness,
                effective_v: snap.effective_v,
                rgb: snap.rgb,
                hex: snap.rgb.to_hex(),
                rssi: rssi.get(&bulb.id).copied(),
            }
        })
        .collect();
    PreviewBatch { bulbs: items }
}

async fn drive_preview_stream<F>(
    mut rx: watch::Receiver<PreviewBatch>,
    mut cancel_rx: oneshot::Receiver<()>,
    min_interval: Duration,
    mut emit: F,
) where
    F: FnMut(PreviewBatch) -> bool,
{
    let initial = rx.borrow_and_update().clone();
    if !emit(initial.clone()) {
        return;
    }
    let mut last_sent = Instant::now();
    let mut last_payload = initial;

    loop {
        tokio::select! {
            _ = &mut cancel_rx => break,
            changed = rx.changed() => {
                if changed.is_err() {
                    break;
                }
            }
        }

        let elapsed = last_sent.elapsed();
        if elapsed < min_interval {
            tokio::select! {
                _ = &mut cancel_rx => break,
                _ = tokio::time::sleep(min_interval - elapsed) => {}
            }
        }

        let latest = rx.borrow_and_update().clone();
        if latest == last_payload {
            continue;
        }
        if !emit(latest.clone()) {
            break;
        }
        last_sent = Instant::now();
        last_payload = latest;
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

    fn spawn_runner_preview_watcher(&self, id: String, mut rx: watch::Receiver<PreviewSnapshot>) {
        let state = self.clone();
        tokio::spawn(async move {
            loop {
                if rx.changed().await.is_err() {
                    break;
                }
                let snap = *rx.borrow_and_update();
                let mut guard = state.inner.lock().await;
                if guard.shutting_down {
                    break;
                }
                if !guard.runners.contains_key(&id) {
                    break;
                }
                guard.live_snapshots.insert(id.clone(), snap);
                guard.publish_preview();
            }
        });
    }

    async fn ensure_runner_connected(
        &self,
        bulb_cfg: &BulbConfig,
        addr: SocketAddr,
        tick_rate_hz: u16,
        replace_existing: bool,
    ) {
        if !replace_existing {
            let guard = self.inner.lock().await;
            if let Some(existing) = guard.runners.get(&bulb_cfg.id) {
                existing.force_resend();
                return;
            }
        }

        let new_runner = match BulbRunner::connect(addr, bulb_cfg.clone(), tick_rate_hz).await {
            Ok(runner) => runner,
            Err(err) => {
                eprintln!(
                    "WiZzard: failed to open socket for bulb {} ({addr}): {err}",
                    bulb_cfg.name
                );
                return;
            }
        };

        let preview_rx = new_runner.subscribe_preview();
        let initial_snap = new_runner.preview();

        let old_runner = {
            let mut guard = self.inner.lock().await;
            if guard.shutting_down {
                drop(guard);
                new_runner.shutdown().await;
                return;
            }
            let current = guard
                .config
                .bulbs
                .iter()
                .find(|b| b.id == bulb_cfg.id)
                .cloned();
            match current {
                Some(latest) => {
                    if latest != *bulb_cfg {
                        new_runner.apply_config(latest);
                    }
                    guard
                        .live_snapshots
                        .insert(bulb_cfg.id.clone(), initial_snap);
                    let old = guard.runners.insert(bulb_cfg.id.clone(), new_runner);
                    guard.publish_preview();
                    old
                }
                None => {
                    drop(guard);
                    new_runner.shutdown().await;
                    return;
                }
            }
        };

        self.spawn_runner_preview_watcher(bulb_cfg.id.clone(), preview_rx);

        if let Some(old) = old_runner {
            old.shutdown().await;
        }
    }

    pub async fn start_saved_bulbs_and_resolve(&self, app_handle: AppHandle) {
        let (monitor, mut liveness_rx) = LivenessMonitor::start(LivenessConfig::default()).await;
        let event_state = self.clone();
        let event_task = tokio::spawn(async move {
            while let Some(event) = liveness_rx.recv().await {
                event_state.handle_liveness_event(event).await;
            }
        });

        let saved_bulbs = {
            let mut guard = self.inner.lock().await;
            if guard.shutting_down {
                drop(guard);
                monitor.shutdown().await;
                let _ = event_task.await;
                return;
            }
            guard.app_handle = Some(app_handle.clone());
            guard.liveness = Some(LivenessHandle {
                monitor: Some(monitor),
                event_task,
            });
            let saved = guard.config.bulbs.clone();
            for bulb in &saved {
                guard
                    .reachability
                    .insert(bulb.id.clone(), BulbReachability::Checking);
                guard.watch_in_liveness(bulb, BulbReachability::Checking);
            }
            guard.publish_preview();
            saved
        };

        if saved_bulbs.is_empty() {
            return;
        }

        // Kick off a bounded MAC-based IP re-resolution sweep in the background
        // to heal any bulb whose IP moved over DHCP while offline.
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

            // Discovery uses `register: false`, which clears existing push
            // registrations on the bulb; restore them immediately.
            state.inner.lock().await.refresh_liveness_push();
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

    async fn handle_liveness_event(&self, event: LivenessEvent) {
        match event {
            LivenessEvent::ReachabilityChanged {
                id,
                reachability,
                pilot,
            } => {
                let mut runner_to_shutdown: Option<BulbRunner> = None;
                let mut connect_target: Option<(BulbConfig, SocketAddr, u16)> = None;
                let mut synced_power: Option<(AppHandle, BulbPowerSynced)> = None;
                let mut need_persist = false;

                {
                    let mut guard = self.inner.lock().await;
                    if guard.shutting_down {
                        return;
                    }
                    let Some(idx) = guard.config.bulbs.iter().position(|b| b.id == id) else {
                        return;
                    };
                    let previous = guard
                        .reachability
                        .insert(id.clone(), reachability)
                        .unwrap_or(BulbReachability::Checking);

                    if let Some(rssi) = pilot.as_ref().and_then(|p| p.rssi) {
                        guard.rssi.insert(id.clone(), rssi);
                    }

                    match reachability {
                        BulbReachability::Online => {
                            // On initial startup probe (`Checking -> Online`),
                            // respect an already soft-off bulb (`state: false`)
                            // so launching WiZzard does not wake up a turned-off
                            // lamp. On `Offline -> Online` (wall power back on),
                            // keep WiZzard's configured `enabled` and restore
                            // the configured colour immediately.
                            if previous == BulbReachability::Checking
                                && pilot.as_ref().and_then(|p| p.state) == Some(false)
                                && guard.config.bulbs[idx].enabled
                            {
                                guard.config.bulbs[idx].enabled = false;
                                guard.mark_dirty();
                                need_persist = true;
                                let snap = PreviewSnapshot::from_config(&guard.config.bulbs[idx]);
                                guard.live_snapshots.insert(id.clone(), snap);
                                if let Some(handle) = guard.app_handle.clone() {
                                    synced_power = Some((
                                        handle,
                                        BulbPowerSynced {
                                            id: id.clone(),
                                            enabled: false,
                                        },
                                    ));
                                }
                            }

                            let bulb_cfg = guard.config.bulbs[idx].clone();
                            let tick_rate_hz = guard.config.settings.tick_rate_hz;
                            if let Ok(ip) = bulb_cfg.ip.trim().parse::<IpAddr>() {
                                connect_target = Some((
                                    bulb_cfg,
                                    SocketAddr::new(ip, DEFAULT_WIZ_PORT),
                                    tick_rate_hz,
                                ));
                            }
                        }
                        BulbReachability::Offline => {
                            runner_to_shutdown = guard.runners.remove(&id);
                            let snap = PreviewSnapshot::from_config(&guard.config.bulbs[idx]);
                            guard.live_snapshots.insert(id.clone(), snap);
                        }
                        BulbReachability::Checking => {}
                    }

                    guard.publish_preview();
                }

                if let Some(runner) = runner_to_shutdown {
                    runner.shutdown().await;
                }
                if need_persist && let Err(err) = self.persist_latest().await {
                    eprintln!("WiZzard: failed to persist synced bulb power state: {err}");
                }
                if let Some((handle, payload)) = synced_power {
                    let _ = handle.emit(BULB_POWER_SYNCED_EVENT, &payload);
                }
                if let Some((bulb_cfg, addr, tick_rate_hz)) = connect_target {
                    self.ensure_runner_connected(&bulb_cfg, addr, tick_rate_hz, false)
                        .await;
                }
            }
            LivenessEvent::Rebooted { id, addr } => {
                let mut ip_resolution: Option<(ResolvedBulb, Option<AppHandle>)> = None;
                let mut connect_same_ip: Option<(BulbConfig, SocketAddr, u16)> = None;

                {
                    let mut guard = self.inner.lock().await;
                    if guard.shutting_down {
                        return;
                    }
                    let Some(bulb) = guard.config.bulbs.iter().find(|b| b.id == id).cloned() else {
                        return;
                    };
                    guard
                        .reachability
                        .insert(id.clone(), BulbReachability::Online);
                    guard.publish_preview();

                    let observed_ip = addr.ip().to_string();
                    if bulb.ip != observed_ip {
                        ip_resolution = Some((
                            ResolvedBulb {
                                id: bulb.id.clone(),
                                mac: normalise_mac(&bulb.mac)
                                    .unwrap_or_else(|| bulb.mac.to_ascii_lowercase()),
                                previous_ip: bulb.ip,
                                current_ip: observed_ip,
                                port: addr.port(),
                                model: bulb.model,
                                firmware: bulb.firmware,
                            },
                            guard.app_handle.clone(),
                        ));
                    } else if let Some(runner) = guard.runners.get(&id) {
                        runner.force_resend();
                    } else {
                        connect_same_ip = Some((bulb, addr, guard.config.settings.tick_rate_hz));
                    }
                }

                if let Some((resolved, handle)) = ip_resolution {
                    self.apply_resolutions(vec![resolved], handle.as_ref())
                        .await;
                } else if let Some((bulb_cfg, addr, tick_rate_hz)) = connect_same_ip {
                    self.ensure_runner_connected(&bulb_cfg, addr, tick_rate_hz, false)
                        .await;
                }
            }
            LivenessEvent::ExternalPilot { id, pilot } => {
                let mut synced_power: Option<(AppHandle, BulbPowerSynced)> = None;
                let mut need_persist = false;

                {
                    let mut guard = self.inner.lock().await;
                    if guard.shutting_down {
                        return;
                    }
                    let Some(idx) = guard.config.bulbs.iter().position(|b| b.id == id) else {
                        return;
                    };

                    if let Some(rssi) = pilot.rssi {
                        guard.rssi.insert(id.clone(), rssi);
                    }

                    let within_local_grace = guard
                        .last_local_write
                        .get(&id)
                        .is_some_and(|t| t.elapsed() < LOCAL_WRITE_GRACE);

                    if !within_local_grace
                        && let Some(external_state) = pilot.state
                        && guard.config.bulbs[idx].enabled != external_state
                    {
                        guard.config.bulbs[idx].enabled = external_state;
                        guard.mark_dirty();
                        need_persist = true;
                        let snap = PreviewSnapshot::from_config(&guard.config.bulbs[idx]);
                        guard.live_snapshots.insert(id.clone(), snap);
                        if let Some(runner) = guard.runners.get(&id) {
                            runner.set_enabled(external_state);
                        }
                        if let Some(handle) = guard.app_handle.clone() {
                            synced_power = Some((
                                handle,
                                BulbPowerSynced {
                                    id: id.clone(),
                                    enabled: external_state,
                                },
                            ));
                        }
                    }

                    guard.publish_preview();
                }

                if need_persist && let Err(err) = self.persist_latest().await {
                    eprintln!("WiZzard: failed to persist external power change: {err}");
                }
                if let Some((handle, payload)) = synced_power {
                    let _ = handle.emit(BULB_POWER_SYNCED_EVENT, &payload);
                }
            }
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
                let ip_moved = changed_ids.contains(&entry.id);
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
                    if ip_moved {
                        guard
                            .reachability
                            .insert(entry.id.clone(), BulbReachability::Online);
                        guard.watch_in_liveness(&bulb_cfg, BulbReachability::Online);
                        reconnect_targets.push((bulb_cfg, addr, tick_rate_hz, true));
                    } else if !guard.runners.contains_key(&entry.id) {
                        guard
                            .reachability
                            .insert(entry.id.clone(), BulbReachability::Online);
                        reconnect_targets.push((bulb_cfg, addr, tick_rate_hz, false));
                    }
                }
            }

            guard.publish_preview();
            (changed, reconnect_targets, config_dirty)
        };

        if config_dirty && let Err(err) = self.persist_latest().await {
            eprintln!("WiZzard: failed to persist resolved bulb IPs: {err}");
        }

        for (bulb_cfg, addr, tick_rate_hz, replace_existing) in reconnect_targets {
            self.ensure_runner_connected(&bulb_cfg, addr, tick_rate_hz, replace_existing)
                .await;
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

    pub async fn subscribe_previews(&self, on_event: Channel<PreviewBatch>) -> u64 {
        let (sub_id, rx, previous) = {
            let mut guard = self.inner.lock().await;
            guard.preview_generation = guard.preview_generation.saturating_add(1);
            let sub_id = guard.preview_generation;
            let rx = guard.preview_tx.subscribe();
            (sub_id, rx, guard.preview_subscription.take())
        };

        if let Some(prev) = previous {
            prev.stop().await;
        }

        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        let state = self.clone();
        let task = tokio::spawn(async move {
            drive_preview_stream(rx, cancel_rx, PREVIEW_MIN_INTERVAL, move |batch| {
                on_event.send(batch).is_ok()
            })
            .await;

            let mut guard = state.inner.lock().await;
            if guard
                .preview_subscription
                .as_ref()
                .is_some_and(|h| h.sub_id == sub_id)
            {
                guard.preview_subscription = None;
            }
        });

        let mut guard = self.inner.lock().await;
        if guard.shutting_down || guard.preview_generation != sub_id {
            drop(guard);
            let _ = cancel_tx.send(());
            let _ = task.await;
            return sub_id;
        }
        let older = guard
            .preview_subscription
            .replace(PreviewSubscriptionHandle {
                sub_id,
                cancel_tx: Some(cancel_tx),
                task,
            });
        drop(guard);
        if let Some(older) = older {
            older.stop().await;
        }
        sub_id
    }

    pub async fn unsubscribe_previews(&self, subscription_id: Option<u64>) {
        let handle = {
            let mut guard = self.inner.lock().await;
            match subscription_id {
                None => {
                    guard.preview_generation = guard.preview_generation.saturating_add(1);
                    guard.preview_subscription.take()
                }
                Some(target_id) => {
                    if guard.preview_generation == target_id {
                        guard.preview_generation = guard.preview_generation.saturating_add(1);
                    }
                    if guard
                        .preview_subscription
                        .as_ref()
                        .is_some_and(|h| h.sub_id == target_id)
                    {
                        guard.preview_subscription.take()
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
            // Restore push registrations cleared by discovery's `register: false`.
            guard.refresh_liveness_push();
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
        self.inner.lock().await.refresh_liveness_push();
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
        let preview_rx = runner.subscribe_preview();
        let initial_snap = runner.preview();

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
            guard
                .reachability
                .insert(bulb_cfg.id.clone(), BulbReachability::Online);
            guard
                .live_snapshots
                .insert(bulb_cfg.id.clone(), initial_snap);
            guard.config.bulbs.push(bulb_cfg.clone());
            guard.mark_dirty();
            guard.watch_in_liveness(&bulb_cfg, BulbReachability::Online);
            guard.publish_preview();
        }

        self.spawn_runner_preview_watcher(bulb_cfg.id.clone(), preview_rx);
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
            guard.unwatch_in_liveness(id);
            guard.reachability.remove(id);
            guard.rssi.remove(id);
            guard.live_snapshots.remove(id);
            guard.last_local_write.remove(id);
            guard.mark_dirty();
            let runner = guard.runners.remove(id);
            guard.publish_preview();
            runner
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
            guard.last_local_write.insert(id.to_owned(), Instant::now());
            guard
                .live_snapshots
                .insert(id.to_owned(), PreviewSnapshot::from_config(&updated));
            if let Some(runner) = guard.runners.get(id) {
                runner.set_enabled(enabled);
            }
            guard.notify_liveness_command(id);
            guard.mark_dirty();
            guard.publish_preview();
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
            guard.last_local_write.insert(id.to_owned(), Instant::now());
            guard
                .live_snapshots
                .insert(id.to_owned(), PreviewSnapshot::from_config(&updated));
            if let Some(runner) = guard.runners.get(id) {
                runner.set_constant_colour(normalised);
            }
            if updated.enabled {
                guard.notify_liveness_command(id);
            }
            guard.mark_dirty();
            guard.publish_preview();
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
            guard.last_local_write.insert(id.to_owned(), Instant::now());
            guard
                .live_snapshots
                .insert(id.to_owned(), PreviewSnapshot::from_config(&updated));
            if let Some(runner) = guard.runners.get(id) {
                runner.set_constant_brightness(clamped.value);
            }
            if updated.enabled {
                guard.notify_liveness_command(id);
            }
            guard.mark_dirty();
            guard.publish_preview();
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
        let (tick_rate_changed, online_bulbs) = {
            let mut guard = self.inner.lock().await;
            let tick_rate_changed = guard.config.settings.tick_rate_hz != settings.tick_rate_hz;
            if tick_rate_changed || guard.config.settings != settings {
                guard.config.settings = settings;
                guard.mark_dirty();
            }
            let online_bulbs: Vec<BulbConfig> = guard
                .config
                .bulbs
                .iter()
                .filter(|b| guard.runners.contains_key(&b.id))
                .cloned()
                .collect();
            (tick_rate_changed, online_bulbs)
        };

        self.persist_latest().await?;

        if tick_rate_changed {
            for bulb in online_bulbs {
                let Ok(ip) = bulb.ip.trim().parse::<IpAddr>() else {
                    continue;
                };
                let addr = SocketAddr::new(ip, DEFAULT_WIZ_PORT);
                self.ensure_runner_connected(&bulb, addr, settings.tick_rate_hz, true)
                    .await;
            }
        }

        Ok(settings)
    }

    pub async fn shutdown_all(&self) {
        let (preview_sub, liveness, startup_resolve, discovery, runners) = {
            let mut guard = self.inner.lock().await;
            guard.shutting_down = true;
            guard.discovery_generation = guard.discovery_generation.saturating_add(1);
            guard.preview_generation = guard.preview_generation.saturating_add(1);
            let preview_sub = guard.preview_subscription.take();
            let liveness = guard.liveness.take();
            let startup_resolve = guard.startup_resolve.take();
            let discovery = guard.discovery.take();
            let runners: Vec<BulbRunner> = guard.runners.drain().map(|(_, r)| r).collect();
            (preview_sub, liveness, startup_resolve, discovery, runners)
        };
        if let Some(handle) = preview_sub {
            handle.stop().await;
        }
        if let Some(handle) = liveness {
            handle.stop().await;
        }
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

    #[tokio::test]
    async fn preview_stream_throttles_bursts_to_20hz_and_delivers_final_value() {
        let make_batch = |v: f32| PreviewBatch {
            bulbs: vec![BulbPreview {
                id: "b1".into(),
                reachability: BulbReachability::Online,
                enabled: true,
                colour: Hsv::new(280.0, 1.0, 1.0),
                brightness: v,
                effective_v: v,
                rgb: Hsv::new(280.0, 1.0, v).to_rgb(),
                hex: Hsv::new(280.0, 1.0, v).to_rgb().to_hex(),
                rssi: Some(-55),
            }],
        };

        let (tx, rx) = watch::channel(make_batch(0.1));
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let emitted = Arc::new(std::sync::Mutex::new(Vec::<(Instant, f32)>::new()));
        let emitted_clone = Arc::clone(&emitted);

        let task = tokio::spawn(async move {
            drive_preview_stream(rx, cancel_rx, PREVIEW_MIN_INTERVAL, move |batch| {
                emitted_clone
                    .lock()
                    .unwrap()
                    .push((Instant::now(), batch.bulbs[0].effective_v));
                true
            })
            .await;
        });

        // Allow initial snapshot to flush, then fire a 60-update burst inside ~15 ms.
        tokio::time::sleep(Duration::from_millis(15)).await;
        for step in 1u16..=60 {
            let _ = tx.send(make_batch(f32::from(step) / 100.0));
        }

        // Wait past one 50 ms throttle window for the coalesced final value.
        tokio::time::sleep(Duration::from_millis(90)).await;
        let _ = cancel_tx.send(());
        task.await.unwrap();

        let frames = emitted.lock().unwrap();
        assert!(
            frames.len() >= 2 && frames.len() <= 3,
            "expected 2..=3 throttled frames for burst, got {}",
            frames.len()
        );
        assert!((frames[0].1 - 0.1).abs() < 1e-6);
        assert!((frames.last().unwrap().1 - 0.6).abs() < 1e-6);
        for pair in frames.windows(2) {
            let gap = pair[1].0.saturating_duration_since(pair[0].0);
            assert!(
                gap >= Duration::from_millis(45),
                "emission interval {gap:?} violated 20 Hz cap"
            );
        }
    }

    #[tokio::test]
    async fn preview_stream_exits_cleanly_when_receiver_drops() {
        let (tx, rx) = watch::channel(PreviewBatch::default());
        let (_cancel_tx, cancel_rx) = oneshot::channel();
        let mut count = 0usize;

        let task = tokio::spawn(async move {
            drive_preview_stream(rx, cancel_rx, PREVIEW_MIN_INTERVAL, move |_| {
                count += 1;
                // Simulate a closed WebView Channel on the second emission.
                count == 1
            })
            .await;
        });

        tokio::time::sleep(Duration::from_millis(60)).await;
        let _ = tx.send(PreviewBatch {
            bulbs: vec![BulbPreview {
                id: "b1".into(),
                reachability: BulbReachability::Offline,
                enabled: true,
                colour: Hsv::new(0.0, 1.0, 1.0),
                brightness: 1.0,
                effective_v: 1.0,
                rgb: Rgb::new(255, 0, 0),
                hex: "#ff0000".into(),
                rssi: None,
            }],
        });

        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("preview task should exit promptly after closed channel")
            .unwrap();
    }
}
