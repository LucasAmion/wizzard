use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use wizzard_core::colour::Hsv;
use wizzard_core::config::{AppConfig, BulbConfig, ConstantBrightnessConfig};
use wizzard_core::discovery::{DiscoveredBulb, DiscoveryOptions, DiscoverySession, normalise_mac};
use wizzard_core::engine::BulbRunner;

const DEFAULT_WIZ_PORT: u16 = 38899;
const DEFAULT_DISCOVERY_DURATION: Duration = Duration::from_secs(8);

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

struct InnerState {
    config: AppConfig,
    runners: HashMap<String, BulbRunner>,
    discovery: Option<DiscoveryHandle>,
    discovery_generation: u64,
    next_id: u64,
}

impl InnerState {
    fn new() -> Self {
        Self {
            config: AppConfig::default(),
            runners: HashMap::new(),
            discovery: None,
            discovery_generation: 0,
            next_id: 1,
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
            .map(|b| b.mac.to_ascii_lowercase())
            .collect()
    }
}

#[derive(Clone)]
pub struct AppState {
    inner: Arc<Mutex<InnerState>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(InnerState::new())),
        }
    }

    pub async fn get_config(&self) -> AppConfig {
        self.inner.lock().await.config.clone()
    }

    pub async fn start_discovery(
        &self,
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
        let inner = Arc::clone(&self.inner);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut cancel_rx => break,
                    _ = tokio::time::sleep_until(deadline) => break,
                    item = session.recv() => {
                        let Some(bulb) = item else {
                            break;
                        };
                        if on_event.send(DiscoveryEvent::Found { bulb }).is_err() {
                            break;
                        }
                    }
                }
            }
            drop(session);
            let _ = on_event.send(DiscoveryEvent::Finished);
            let mut guard = inner.lock().await;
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
            if guard.config.bulbs.iter().any(|b| b.mac == mac) {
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

        let mut guard = self.inner.lock().await;
        if guard.config.bulbs.iter().any(|b| b.mac == bulb_cfg.mac) {
            drop(guard);
            runner.shutdown().await;
            return Err(format!("bulb with MAC {} is already saved", bulb_cfg.mac));
        }
        guard.runners.insert(bulb_cfg.id.clone(), runner);
        guard.config.bulbs.push(bulb_cfg.clone());
        Ok(bulb_cfg)
    }

    pub async fn rename_bulb(&self, id: &str, name: &str) -> Result<BulbConfig, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("bulb name cannot be empty".to_owned());
        }
        let mut guard = self.inner.lock().await;
        let bulb = guard
            .config
            .bulbs
            .iter_mut()
            .find(|b| b.id == id)
            .ok_or_else(|| format!("unknown bulb id: {id}"))?;
        bulb.name = trimmed.to_owned();
        Ok(bulb.clone())
    }

    pub async fn forget_bulb(&self, id: &str) -> Result<(), String> {
        let runner = {
            let mut guard = self.inner.lock().await;
            let before = guard.config.bulbs.len();
            guard.config.bulbs.retain(|b| b.id != id);
            if guard.config.bulbs.len() == before {
                return Err(format!("unknown bulb id: {id}"));
            }
            guard.runners.remove(id)
        };
        if let Some(runner) = runner {
            runner.shutdown().await;
        }
        Ok(())
    }

    pub async fn set_bulb_enabled(&self, id: &str, enabled: bool) -> Result<BulbConfig, String> {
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
        Ok(updated)
    }

    pub async fn set_constant_colour(&self, id: &str, colour: Hsv) -> Result<BulbConfig, String> {
        let normalised = Hsv::new(colour.h, colour.s, colour.v);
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
        Ok(updated)
    }

    pub async fn set_constant_brightness(
        &self,
        id: &str,
        value: f32,
    ) -> Result<BulbConfig, String> {
        let clamped = ConstantBrightnessConfig::new(value);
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
        Ok(updated)
    }

    pub async fn shutdown_all(&self) {
        let (discovery, runners) = {
            let mut guard = self.inner.lock().await;
            guard.discovery_generation = guard.discovery_generation.saturating_add(1);
            let discovery = guard.discovery.take();
            let runners: Vec<BulbRunner> = guard.runners.drain().map(|(_, r)| r).collect();
            (discovery, runners)
        };
        if let Some(handle) = discovery {
            handle.stop().await;
        }
        for runner in runners {
            runner.shutdown().await;
        }
    }
}
