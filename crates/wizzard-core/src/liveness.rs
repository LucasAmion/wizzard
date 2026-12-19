//! Bulb reachability monitoring, push subscriptions, and reboot recovery.
//!
//! [`LivenessMonitor`] tracks whether saved WiZ bulbs are reachable on the LAN
//! using an asymmetric, zero-flap state machine:
//!
//! - **Fast path (UDP `:38900` via [`wizlight::PushManager`]):** listens for
//!   `syncPilot` updates (including periodic ~5 s `"src": "hb"` heartbeats and
//!   external state changes) plus unsolicited `firstBeat` boot broadcasts.
//! - **Confirmation before marking offline:** after a bulb misses a heartbeat
//!   (or an interactive write goes unacknowledged), a unicast `getPilot` probe
//!   with patient retries confirms the outage before transitioning to
//!   [`BulbReachability::Offline`].
//! - **Automatic polling fallback:** if UDP `:38900` is unavailable
//!   ([`wizlight::PushUnavailable::PortInUse`]), the monitor falls back cleanly
//!   to periodic unicast `getPilot` probes.
//! - **Eager recovery:** a single `firstBeat`, `syncPilot`, or `getPilot` reply
//!   immediately transitions an offline bulb back to
//!   [`BulbReachability::Online`] so the caller can re-sync its configured
//!   lighting state.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior, interval};
pub use wizlight::Pilot;
use wizlight::{
    Bulb, Error as WizError, PUSH_PORT, PushEvent, PushManager, PushSubscription, PushUnavailable,
    RetryPolicy,
};

pub use crate::BulbReachability;
use crate::discovery::normalise_mac;

/// Silence window past one ~5 s `"src": "hb"` heartbeat before confirming with
/// a unicast `getPilot` probe.
pub const DEFAULT_HEARTBEAT_SILENCE: Duration = Duration::from_secs(6);

/// Number of unicast `getPilot` attempts before marking a silent bulb offline.
pub const DEFAULT_CONFIRM_ATTEMPTS: u32 = 2;

/// Per-attempt timeout for `getPilot` confirmation probes (sized above the
/// ~1 s worst-case weak-link RTT so single spikes do not flap offline).
pub const DEFAULT_CONFIRM_TIMEOUT: Duration = Duration::from_secs(1);

/// Probe cadence for online bulbs when UDP `:38900` push is unavailable.
pub const DEFAULT_FALLBACK_POLL_INTERVAL: Duration = Duration::from_secs(5);

/// Probe cadence for offline bulbs waiting to come back online.
pub const DEFAULT_OFFLINE_PROBE_INTERVAL: Duration = Duration::from_secs(3);

/// Debounce window covering a bulb's ~30 s `firstBeat` boot broadcast burst.
pub const DEFAULT_FIRST_BEAT_DEBOUNCE: Duration = Duration::from_secs(35);

/// Delay after an interactive write before confirming reachability if no
/// `"src": "udp"` push echo arrives.
pub const DEFAULT_INTERACTIVE_ECHO_TIMEOUT: Duration = Duration::from_millis(1_500);

/// Timing and transport parameters for [`LivenessMonitor`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LivenessConfig {
    /// Local UDP address to bind [`PushManager`] on. Set to `None` to disable
    /// push and run purely in polling fallback mode.
    pub push_bind_addr: Option<SocketAddr>,
    /// How long an online bulb may go without any push before a confirmation
    /// `getPilot` probe is sent.
    pub heartbeat_silence: Duration,
    /// Retry policy for unicast `getPilot` liveness probes.
    pub confirm_policy: RetryPolicy,
    /// Probe interval for online bulbs when push is unavailable.
    pub fallback_poll_interval: Duration,
    /// Probe interval for offline bulbs waiting to reconnect.
    pub offline_probe_interval: Duration,
    /// Debounce window deduplicating repeated `firstBeat` packets within one
    /// boot burst.
    pub first_beat_debounce: Duration,
    /// How long to wait for a `syncPilot` echo after an interactive write
    /// before triggering an early confirmation probe.
    pub interactive_echo_timeout: Duration,
}

impl Default for LivenessConfig {
    fn default() -> Self {
        Self {
            push_bind_addr: Some(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                PUSH_PORT,
            )),
            heartbeat_silence: DEFAULT_HEARTBEAT_SILENCE,
            confirm_policy: RetryPolicy {
                attempts: DEFAULT_CONFIRM_ATTEMPTS,
                attempt_timeout: DEFAULT_CONFIRM_TIMEOUT,
                ..RetryPolicy::default()
            },
            fallback_poll_interval: DEFAULT_FALLBACK_POLL_INTERVAL,
            offline_probe_interval: DEFAULT_OFFLINE_PROBE_INTERVAL,
            first_beat_debounce: DEFAULT_FIRST_BEAT_DEBOUNCE,
            interactive_echo_timeout: DEFAULT_INTERACTIVE_ECHO_TIMEOUT,
        }
    }
}

/// Bulb registration descriptor supplied to [`LivenessMonitor::watch_bulb`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchedBulb {
    /// Application-level bulb identifier.
    pub id: String,
    /// Hardware MAC address (normalised internally).
    pub mac: String,
    /// Bulb UDP control address (typically `<ip>:38899`).
    pub addr: SocketAddr,
    /// Starting reachability state (`Checking` for saved bulbs at startup,
    /// `Online` for a bulb just added via discovery).
    pub initial_reachability: BulbReachability,
}

/// Events emitted by [`LivenessMonitor`] as bulb reachability or external
/// state changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LivenessEvent {
    /// A bulb transitioned between [`BulbReachability`] states (or completed
    /// its initial startup probe).
    ReachabilityChanged {
        /// Application bulb identifier.
        id: String,
        /// New reachability state.
        reachability: BulbReachability,
        /// Latest pilot payload returned by the bulb, when available.
        pilot: Option<Pilot>,
    },
    /// A bulb broadcast `firstBeat` after cold-booting or reconnecting to
    /// Wi-Fi. `addr` carries the bulb's current IP paired with its control
    /// port (`38899`), not the ephemeral `firstBeat` source port.
    Rebooted {
        /// Application bulb identifier.
        id: String,
        /// Current bulb control address (`<ip>:<control_port>`).
        addr: SocketAddr,
    },
    /// A fresh `Pilot` snapshot arrived from an already-online bulb via push
    /// or a health probe.
    ExternalPilot {
        /// Application bulb identifier.
        id: String,
        /// Reported bulb state.
        pilot: Pilot,
    },
}

enum MonitorCommand {
    Watch(WatchedBulb),
    Unwatch { id: String },
    NotifyCommandSent { id: String },
    RefreshPush,
    Shutdown(oneshot::Sender<()>),
}

struct ProbeOutcome {
    id: String,
    generation: u64,
    started_at: Instant,
    result: Result<Pilot, String>,
}

struct ForwardedPush {
    id: String,
    generation: u64,
    event: PushEvent,
}

struct BulbEntry {
    id: String,
    mac: String,
    addr: SocketAddr,
    generation: u64,
    reachability: BulbReachability,
    last_seen: Instant,
    last_probe_finished: Option<Instant>,
    probe_in_flight: bool,
    interactive_deadline: Option<Instant>,
    last_first_beat: Option<Instant>,
    push_task: Option<PushWorker>,
}

struct PushWorker {
    cancel_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl PushWorker {
    async fn stop(mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.task.await;
    }
}

/// Background monitor tracking bulb reachability, push heartbeats, and cold
/// boot recovery.
pub struct LivenessMonitor {
    cmd_tx: mpsc::UnboundedSender<MonitorCommand>,
    push_local_addr: Option<SocketAddr>,
    task: Option<JoinHandle<()>>,
}

impl LivenessMonitor {
    /// Starts a new [`LivenessMonitor`] and returns its control handle plus
    /// the event receiver stream.
    ///
    /// If binding the configured push UDP port fails with
    /// [`PushUnavailable::PortInUse`], the monitor logs the fallback and runs
    /// purely in unicast `getPilot` polling mode.
    pub async fn start(config: LivenessConfig) -> (Self, mpsc::UnboundedReceiver<LivenessEvent>) {
        let (push_manager, push_unavailable, push_local_addr) = match config.push_bind_addr {
            Some(bind_addr) => match PushManager::bind_to(bind_addr).await {
                Ok(manager) => {
                    let actual = manager.local_addr();
                    (Some(manager), false, Some(actual))
                }
                Err(WizError::PushUnavailable(PushUnavailable::PortInUse { addr })) => {
                    eprintln!(
                        "WiZzard: UDP push port {addr} is in use; falling back to periodic getPilot polling"
                    );
                    (None, true, None)
                }
                Err(err) => {
                    eprintln!(
                        "WiZzard: could not bind UDP push listener ({err}); falling back to periodic getPilot polling"
                    );
                    (None, true, None)
                }
            },
            None => (None, true, None),
        };

        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(run_monitor(
            config,
            push_manager,
            push_unavailable,
            cmd_rx,
            event_tx,
        ));

        (
            Self {
                cmd_tx,
                push_local_addr,
                task: Some(task),
            },
            event_rx,
        )
    }

    /// Returns the actual bound local UDP address of the push listener, or
    /// `None` if the monitor is running in polling fallback mode.
    #[must_use]
    pub const fn push_local_addr(&self) -> Option<SocketAddr> {
        self.push_local_addr
    }

    /// Begins monitoring `bulb` (or updates its address/MAC if already
    /// watched).
    pub fn watch_bulb(&self, bulb: WatchedBulb) {
        let _ = self.cmd_tx.send(MonitorCommand::Watch(bulb));
    }

    /// Stops monitoring the bulb with identifier `id`.
    pub fn unwatch_bulb(&self, id: impl Into<String>) {
        let _ = self.cmd_tx.send(MonitorCommand::Unwatch { id: id.into() });
    }

    /// Records that an interactive write was sent to an enabled bulb so that,
    /// when push is active, a missing `"src": "udp"` echo triggers an early
    /// reachability confirmation probe.
    pub fn notify_command_sent(&self, id: impl Into<String>) {
        let _ = self
            .cmd_tx
            .send(MonitorCommand::NotifyCommandSent { id: id.into() });
    }

    /// Re-sends `register: true` to every subscribed bulb (for example after a
    /// LAN discovery scan whose `register: false` cleared push registrations).
    pub fn refresh_push(&self) {
        let _ = self.cmd_tx.send(MonitorCommand::RefreshPush);
    }

    /// Stops the monitor and unregisters active push subscriptions cleanly.
    pub async fn shutdown(mut self) {
        let (done_tx, done_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(MonitorCommand::Shutdown(done_tx));
        let _ = done_rx.await;
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for LivenessMonitor {
    fn drop(&mut self) {
        let (done_tx, _done_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(MonitorCommand::Shutdown(done_tx));
    }
}

struct MonitorRuntime {
    config: LivenessConfig,
    push_manager: Option<PushManager>,
    push_unavailable: bool,
    entries: HashMap<String, BulbEntry>,
    next_generation: u64,
    probe_tx: mpsc::UnboundedSender<ProbeOutcome>,
    push_tx: mpsc::UnboundedSender<ForwardedPush>,
    event_tx: mpsc::UnboundedSender<LivenessEvent>,
}

impl MonitorRuntime {
    fn push_active(&self) -> bool {
        self.config.push_bind_addr.is_some() && !self.push_unavailable
    }

    async fn subscribe_push(
        &mut self,
        id: &str,
        generation: u64,
        mac: &str,
        addr: SocketAddr,
    ) -> Option<PushWorker> {
        if !self.push_active() {
            return None;
        }
        let bind_addr = self.config.push_bind_addr?;

        for attempt in 0..2 {
            if self.push_manager.is_none() {
                match PushManager::bind_to(bind_addr).await {
                    Ok(manager) => self.push_manager = Some(manager),
                    Err(WizError::PushUnavailable(PushUnavailable::PortInUse { .. })) => {
                        self.push_unavailable = true;
                        return None;
                    }
                    Err(_) => return None,
                }
            }

            let result = self
                .push_manager
                .as_ref()
                .expect("push manager initialised")
                .subscribe(mac, addr)
                .await;

            match result {
                Ok(subscription) => {
                    return Some(spawn_push_worker(
                        id.to_owned(),
                        generation,
                        subscription,
                        self.push_tx.clone(),
                    ));
                }
                Err(WizError::PushUnavailable(PushUnavailable::ListenerStopped))
                    if attempt == 0 =>
                {
                    self.push_manager = None;
                }
                Err(_) => return None,
            }
        }
        None
    }

    async fn refresh_all_push(&self) {
        if let Some(manager) = self.push_manager.as_ref() {
            let _ = manager.refresh().await;
        }
    }

    fn spawn_probe(&mut self, id: &str) {
        let Some(entry) = self.entries.get_mut(id) else {
            return;
        };
        if entry.probe_in_flight {
            return;
        }
        entry.probe_in_flight = true;
        entry.interactive_deadline = None;
        let addr = entry.addr;
        let generation = entry.generation;
        let policy = self.config.confirm_policy.clone();
        let probe_tx = self.probe_tx.clone();
        let bulb_id = entry.id.clone();
        let started_at = Instant::now();

        tokio::spawn(async move {
            let result = probe_pilot(addr, &policy).await;
            let _ = probe_tx.send(ProbeOutcome {
                id: bulb_id,
                generation,
                started_at,
                result,
            });
        });
    }

    async fn handle_watch(&mut self, bulb: WatchedBulb) {
        if let Some(old) = self.entries.remove(&bulb.id)
            && let Some(worker) = old.push_task
        {
            worker.stop().await;
        }

        let mac = normalise_mac(&bulb.mac).unwrap_or_else(|| bulb.mac.to_ascii_lowercase());
        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation;
        let now = Instant::now();

        let push_task = self
            .subscribe_push(&bulb.id, generation, &mac, bulb.addr)
            .await;

        let initial = bulb.initial_reachability;
        let id = bulb.id.clone();
        self.entries.insert(
            bulb.id,
            BulbEntry {
                id: id.clone(),
                mac,
                addr: bulb.addr,
                generation,
                reachability: initial,
                last_seen: now,
                last_probe_finished: None,
                probe_in_flight: false,
                interactive_deadline: None,
                last_first_beat: None,
                push_task,
            },
        );

        if initial == BulbReachability::Checking {
            self.spawn_probe(&id);
        }
    }

    async fn handle_unwatch(&mut self, id: &str) {
        if let Some(entry) = self.entries.remove(id)
            && let Some(worker) = entry.push_task
        {
            worker.stop().await;
        }
    }

    fn handle_notify_command_sent(&mut self, id: &str) {
        if !self.push_active() {
            return;
        }
        let Some(entry) = self.entries.get_mut(id) else {
            return;
        };
        if entry.reachability != BulbReachability::Online || entry.probe_in_flight {
            return;
        }
        let deadline = Instant::now() + self.config.interactive_echo_timeout;
        if entry.interactive_deadline.is_none_or(|cur| deadline < cur) {
            entry.interactive_deadline = Some(deadline);
        }
    }

    async fn handle_push(&mut self, pushed: ForwardedPush) {
        let now = Instant::now();
        let Some(entry) = self.entries.get_mut(&pushed.id) else {
            return;
        };
        if entry.generation != pushed.generation {
            return;
        }

        match pushed.event {
            PushEvent::SyncPilot { pilot, .. } => {
                entry.last_seen = now;
                entry.interactive_deadline = None;
                if entry.reachability != BulbReachability::Online {
                    entry.reachability = BulbReachability::Online;
                    let _ = self.event_tx.send(LivenessEvent::ReachabilityChanged {
                        id: pushed.id,
                        reachability: BulbReachability::Online,
                        pilot: Some(pilot),
                    });
                } else {
                    let _ = self.event_tx.send(LivenessEvent::ExternalPilot {
                        id: pushed.id,
                        pilot,
                    });
                }
            }
            PushEvent::FirstBeat { addr, .. } => {
                // Real hardware sends `firstBeat` from an ephemeral source port
                // rather than 38899, so pair the observed IP with the bulb's
                // control port.
                let control_addr = SocketAddr::new(addr.ip(), entry.addr.port());
                let ip_changed = control_addr != entry.addr;
                let was_not_online = entry.reachability != BulbReachability::Online;
                let within_debounce = entry.last_first_beat.is_some_and(|prev| {
                    now.saturating_duration_since(prev) < self.config.first_beat_debounce
                });

                entry.last_seen = now;
                entry.interactive_deadline = None;

                if within_debounce && !was_not_online && !ip_changed {
                    return;
                }

                entry.last_first_beat = Some(now);
                entry.reachability = BulbReachability::Online;

                if ip_changed {
                    let mac = entry.mac.clone();
                    let old_worker = entry.push_task.take();
                    entry.addr = control_addr;
                    self.next_generation = self.next_generation.wrapping_add(1);
                    let new_gen = self.next_generation;
                    entry.generation = new_gen;
                    if let Some(worker) = old_worker {
                        worker.stop().await;
                    }
                    let new_worker = self
                        .subscribe_push(&pushed.id, new_gen, &mac, control_addr)
                        .await;
                    if let Some(e) = self.entries.get_mut(&pushed.id) {
                        e.push_task = new_worker;
                    }
                } else {
                    self.refresh_all_push().await;
                }

                if was_not_online {
                    let _ = self.event_tx.send(LivenessEvent::ReachabilityChanged {
                        id: pushed.id.clone(),
                        reachability: BulbReachability::Online,
                        pilot: None,
                    });
                }
                let _ = self.event_tx.send(LivenessEvent::Rebooted {
                    id: pushed.id,
                    addr: control_addr,
                });
            }
            _ => {}
        }
    }

    async fn handle_probe_outcome(&mut self, outcome: ProbeOutcome) {
        let now = Instant::now();
        let push_active = self.push_active();
        let mut need_push_refresh = false;
        let mut resubscribe: Option<(String, u64, String, SocketAddr, Option<PushWorker>)> = None;

        {
            let Some(entry) = self.entries.get_mut(&outcome.id) else {
                return;
            };
            if entry.generation != outcome.generation {
                return;
            }
            entry.probe_in_flight = false;
            entry.last_probe_finished = Some(now);

            match outcome.result {
                Ok(pilot) => {
                    entry.last_seen = now;
                    entry.interactive_deadline = None;
                    let push_missing_or_stopped = entry
                        .push_task
                        .as_ref()
                        .is_none_or(|worker| worker.task.is_finished());
                    if push_active && push_missing_or_stopped {
                        let dead_worker = entry.push_task.take();
                        resubscribe = Some((
                            outcome.id.clone(),
                            entry.generation,
                            entry.mac.clone(),
                            entry.addr,
                            dead_worker,
                        ));
                    }
                    if entry.reachability != BulbReachability::Online {
                        entry.reachability = BulbReachability::Online;
                        need_push_refresh = resubscribe.is_none();
                        let _ = self.event_tx.send(LivenessEvent::ReachabilityChanged {
                            id: outcome.id,
                            reachability: BulbReachability::Online,
                            pilot: Some(pilot),
                        });
                    } else {
                        let _ = self.event_tx.send(LivenessEvent::ExternalPilot {
                            id: outcome.id,
                            pilot,
                        });
                    }
                }
                Err(_) => {
                    // If a push arrived while this confirmation probe was in
                    // flight, treat the bulb as still alive.
                    let seen_during_probe = entry.last_seen >= outcome.started_at;
                    if !seen_during_probe && entry.reachability != BulbReachability::Offline {
                        entry.reachability = BulbReachability::Offline;
                        entry.interactive_deadline = None;
                        let _ = self.event_tx.send(LivenessEvent::ReachabilityChanged {
                            id: outcome.id,
                            reachability: BulbReachability::Offline,
                            pilot: None,
                        });
                    }
                }
            }
        }

        if let Some((id, generation, mac, addr, dead_worker)) = resubscribe {
            if let Some(worker) = dead_worker {
                worker.stop().await;
            }
            let new_worker = self.subscribe_push(&id, generation, &mac, addr).await;
            if let Some(entry) = self.entries.get_mut(&id)
                && entry.generation == generation
            {
                entry.push_task = new_worker;
            } else if let Some(worker) = new_worker {
                worker.stop().await;
            }
        } else if need_push_refresh {
            self.refresh_all_push().await;
        }
    }

    fn handle_tick(&mut self) {
        let now = Instant::now();
        let push_active = self.push_active();
        let mut to_probe = Vec::new();

        for entry in self.entries.values() {
            if entry.probe_in_flight {
                continue;
            }
            match entry.reachability {
                BulbReachability::Checking => {}
                BulbReachability::Online => {
                    let silence = now.saturating_duration_since(entry.last_seen);
                    let due = if push_active {
                        silence >= self.config.heartbeat_silence
                            || entry.interactive_deadline.is_some_and(|d| now >= d)
                    } else {
                        silence >= self.config.fallback_poll_interval
                    };
                    if due {
                        to_probe.push(entry.id.clone());
                    }
                }
                BulbReachability::Offline => {
                    let due = entry.last_probe_finished.is_none_or(|t| {
                        now.saturating_duration_since(t) >= self.config.offline_probe_interval
                    });
                    if due {
                        to_probe.push(entry.id.clone());
                    }
                }
            }
        }

        for id in to_probe {
            self.spawn_probe(&id);
        }
    }

    async fn shutdown(mut self) {
        let entries: Vec<BulbEntry> = self.entries.drain().map(|(_, e)| e).collect();
        for entry in entries {
            if let Some(worker) = entry.push_task {
                worker.stop().await;
            }
        }
        drop(self.push_manager);
    }
}

fn spawn_push_worker(
    id: String,
    generation: u64,
    mut subscription: PushSubscription,
    push_tx: mpsc::UnboundedSender<ForwardedPush>,
) -> PushWorker {
    let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut cancel_rx => break,
                event = subscription.recv() => {
                    let Some(event) = event else {
                        break;
                    };
                    if push_tx.send(ForwardedPush {
                        id: id.clone(),
                        generation,
                        event,
                    }).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = subscription.cancel().await;
    });

    PushWorker {
        cancel_tx: Some(cancel_tx),
        task,
    }
}

async fn probe_pilot(addr: SocketAddr, policy: &RetryPolicy) -> Result<Pilot, String> {
    let bulb = Bulb::connect_to(addr)
        .await
        .map_err(|err| err.to_string())?
        .with_policy(policy.clone());
    bulb.get_pilot().await.map_err(|err| err.to_string())
}

fn scheduler_period(config: &LivenessConfig) -> Duration {
    let smallest = config
        .heartbeat_silence
        .min(config.fallback_poll_interval)
        .min(config.offline_probe_interval)
        .min(config.interactive_echo_timeout);
    let quarter = smallest / 4;
    quarter.clamp(Duration::from_millis(20), Duration::from_millis(250))
}

async fn run_monitor(
    config: LivenessConfig,
    push_manager: Option<PushManager>,
    push_unavailable: bool,
    mut cmd_rx: mpsc::UnboundedReceiver<MonitorCommand>,
    event_tx: mpsc::UnboundedSender<LivenessEvent>,
) {
    let (probe_tx, mut probe_rx) = mpsc::unbounded_channel();
    let (push_tx, mut push_rx) = mpsc::unbounded_channel();

    let period = scheduler_period(&config);
    let mut ticker = interval(period);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let mut runtime = MonitorRuntime {
        config,
        push_manager,
        push_unavailable,
        entries: HashMap::new(),
        next_generation: 0,
        probe_tx,
        push_tx,
        event_tx,
    };

    let mut shutdown_ack: Option<oneshot::Sender<()>> = None;

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                runtime.handle_tick();
            }
            Some(pushed) = push_rx.recv() => {
                runtime.handle_push(pushed).await;
            }
            Some(outcome) = probe_rx.recv() => {
                runtime.handle_probe_outcome(outcome).await;
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(MonitorCommand::Watch(bulb)) => runtime.handle_watch(bulb).await,
                    Some(MonitorCommand::Unwatch { id }) => runtime.handle_unwatch(&id).await,
                    Some(MonitorCommand::NotifyCommandSent { id }) => runtime.handle_notify_command_sent(&id),
                    Some(MonitorCommand::RefreshPush) => runtime.refresh_all_push().await,
                    Some(MonitorCommand::Shutdown(ack)) => {
                        shutdown_ack = Some(ack);
                        break;
                    }
                    None => break,
                }
            }
        }
    }

    runtime.shutdown().await;
    if let Some(ack) = shutdown_ack {
        let _ = ack.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::net::UdpSocket;
    use tokio::time::timeout;
    use wizlight::mock::MockBulb;

    fn fast_push_config() -> LivenessConfig {
        LivenessConfig {
            push_bind_addr: Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)),
            heartbeat_silence: Duration::from_millis(120),
            confirm_policy: RetryPolicy {
                attempts: 2,
                attempt_timeout: Duration::from_millis(80),
                min_interval: Duration::from_millis(10),
            },
            fallback_poll_interval: Duration::from_millis(120),
            offline_probe_interval: Duration::from_millis(80),
            first_beat_debounce: Duration::from_millis(400),
            interactive_echo_timeout: Duration::from_millis(60),
        }
    }

    async fn next_event(rx: &mut mpsc::UnboundedReceiver<LivenessEvent>) -> LivenessEvent {
        timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("timed out waiting for liveness event")
            .expect("liveness channel closed")
    }

    #[tokio::test]
    async fn startup_probe_distinguishes_online_soft_off_and_offline_bulbs() {
        let online = MockBulb::builder()
            .mac("9877d5230f0a")
            .pilot(json!({"state": true, "dimming": 80}))
            .start()
            .await;
        let soft_off = MockBulb::builder()
            .mac("9877d523a4da")
            .pilot(json!({"state": false, "dimming": 50}))
            .start()
            .await;
        let dead_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead_sock.local_addr().unwrap();

        let (monitor, mut rx) = LivenessMonitor::start(LivenessConfig {
            push_bind_addr: None,
            ..fast_push_config()
        })
        .await;

        monitor.watch_bulb(WatchedBulb {
            id: "b-on".into(),
            mac: online.mac().into(),
            addr: online.addr(),
            initial_reachability: BulbReachability::Checking,
        });
        monitor.watch_bulb(WatchedBulb {
            id: "b-soft-off".into(),
            mac: soft_off.mac().into(),
            addr: soft_off.addr(),
            initial_reachability: BulbReachability::Checking,
        });
        monitor.watch_bulb(WatchedBulb {
            id: "b-dead".into(),
            mac: "112233445566".into(),
            addr: dead_addr,
            initial_reachability: BulbReachability::Checking,
        });

        let mut seen = HashMap::new();
        while seen.len() < 3 {
            if let LivenessEvent::ReachabilityChanged {
                id,
                reachability,
                pilot,
            } = next_event(&mut rx).await
            {
                seen.insert(id, (reachability, pilot));
            }
        }

        assert_eq!(seen["b-on"].0, BulbReachability::Online);
        assert_eq!(seen["b-on"].1.as_ref().and_then(|p| p.state), Some(true));
        assert_eq!(seen["b-soft-off"].0, BulbReachability::Online);
        assert_eq!(
            seen["b-soft-off"].1.as_ref().and_then(|p| p.state),
            Some(false)
        );
        assert_eq!(seen["b-dead"].0, BulbReachability::Offline);
        assert!(seen["b-dead"].1.is_none());

        monitor.shutdown().await;
    }

    #[tokio::test]
    async fn single_dropped_packet_does_not_flap_offline_and_outage_recovers() {
        let bulb = MockBulb::builder().mac("9877d5230f0a").start().await;

        let (monitor, mut rx) = LivenessMonitor::start(LivenessConfig {
            push_bind_addr: None,
            ..fast_push_config()
        })
        .await;

        monitor.watch_bulb(WatchedBulb {
            id: "lamp1".into(),
            mac: bulb.mac().into(),
            addr: bulb.addr(),
            initial_reachability: BulbReachability::Checking,
        });

        let first = next_event(&mut rx).await;
        assert!(matches!(
            first,
            LivenessEvent::ReachabilityChanged {
                ref id,
                reachability: BulbReachability::Online,
                ..
            } if id == "lamp1"
        ));

        // Dropping 1 packet must be absorbed by the 2-attempt confirmation policy.
        bulb.drop_next(1);
        let ev = next_event(&mut rx).await;
        assert!(
            matches!(ev, LivenessEvent::ExternalPilot { ref id, .. } if id == "lamp1"),
            "single dropped packet should not mark offline; got {ev:?}"
        );

        // Dropping enough packets to fail both confirmation attempts marks offline,
        // and once the bulb answers again it transitions right back to Online.
        bulb.drop_next(3);
        let mut saw_offline = false;
        let mut saw_online_again = false;
        for _ in 0..8 {
            match next_event(&mut rx).await {
                LivenessEvent::ReachabilityChanged {
                    id,
                    reachability: BulbReachability::Offline,
                    ..
                } if id == "lamp1" => {
                    saw_offline = true;
                }
                LivenessEvent::ReachabilityChanged {
                    id,
                    reachability: BulbReachability::Online,
                    ..
                } if id == "lamp1" && saw_offline => {
                    saw_online_again = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(saw_offline, "expected Offline transition");
        assert!(saw_online_again, "expected automatic Online recovery");

        monitor.shutdown().await;
    }

    #[tokio::test]
    async fn first_beat_recovers_offline_bulb_pairs_control_port_and_debounces_burst() {
        let bulb = MockBulb::builder().mac("9877d5230f0a").start().await;
        let (monitor, mut rx) = LivenessMonitor::start(fast_push_config()).await;
        let push_port = monitor.push_local_addr().expect("push port bound").port();
        bulb.set_push_port(push_port);

        // Start offline (bulb ignores initial startup probes).
        bulb.drop_next(10);
        monitor.watch_bulb(WatchedBulb {
            id: "lamp1".into(),
            mac: bulb.mac().into(),
            addr: bulb.addr(),
            initial_reachability: BulbReachability::Checking,
        });

        let first = next_event(&mut rx).await;
        assert!(matches!(
            first,
            LivenessEvent::ReachabilityChanged {
                ref id,
                reachability: BulbReachability::Offline,
                ..
            } if id == "lamp1"
        ));

        // Send a burst of three `firstBeat` packets from an ephemeral source
        // port, matching real ESP25_SHRGB_01 cold-boot captures.
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let ephemeral_port = sender.local_addr().unwrap().port();
        assert_ne!(ephemeral_port, bulb.port());
        let payload = json!({
            "method": "firstBeat",
            "env": "pro",
            "params": {
                "mac": bulb.mac(),
                "homeId": 19328771,
                "fwVersion": "1.38.0",
                "matterVersion": "v1.0",
                "productId": 8871
            }
        })
        .to_string();

        for _ in 0..3 {
            sender
                .send_to(payload.as_bytes(), monitor.push_local_addr().unwrap())
                .await
                .unwrap();
        }

        let mut saw_online = false;
        let mut reboot_addrs = Vec::new();
        while let Ok(Some(ev)) = timeout(Duration::from_millis(120), rx.recv()).await {
            match ev {
                LivenessEvent::ReachabilityChanged {
                    id,
                    reachability: BulbReachability::Online,
                    ..
                } if id == "lamp1" => saw_online = true,
                LivenessEvent::Rebooted { id, addr } if id == "lamp1" => {
                    reboot_addrs.push(addr);
                }
                _ => {}
            }
        }

        assert!(saw_online, "firstBeat should mark bulb Online immediately");
        assert_eq!(
            reboot_addrs,
            vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                bulb.port()
            )],
            "firstBeat burst must debounce to one Rebooted event using the control port"
        );

        monitor.shutdown().await;
    }

    #[tokio::test]
    async fn push_heartbeats_keep_bulb_online_and_port_in_use_falls_back_to_polling() {
        // Occupy a local port to simulate another process holding :38900.
        let occupied = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let occupied_addr = occupied.local_addr().unwrap();

        let bulb = MockBulb::builder().mac("9877d523a4da").start().await;
        let (monitor, mut rx) = LivenessMonitor::start(LivenessConfig {
            push_bind_addr: Some(occupied_addr),
            ..fast_push_config()
        })
        .await;

        assert!(
            monitor.push_local_addr().is_none(),
            "occupied push port must trigger polling fallback"
        );

        monitor.watch_bulb(WatchedBulb {
            id: "lamp2".into(),
            mac: bulb.mac().into(),
            addr: bulb.addr(),
            initial_reachability: BulbReachability::Checking,
        });

        let ev = next_event(&mut rx).await;
        assert!(matches!(
            ev,
            LivenessEvent::ReachabilityChanged {
                ref id,
                reachability: BulbReachability::Online,
                ..
            } if id == "lamp2"
        ));

        monitor.shutdown().await;
    }

    #[tokio::test]
    async fn online_probe_resubscribes_missing_push_worker() {
        let bulb = MockBulb::builder().mac("9877d5230f0a").start().await;
        let reserved = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let push_addr = reserved.local_addr().unwrap();
        drop(reserved);
        bulb.set_push_port(push_addr.port());

        let (probe_tx, _probe_rx) = mpsc::unbounded_channel();
        let (push_tx, mut push_rx) = mpsc::unbounded_channel();
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();

        let mut runtime = MonitorRuntime {
            config: LivenessConfig {
                push_bind_addr: Some(push_addr),
                ..fast_push_config()
            },
            push_manager: None,
            push_unavailable: false,
            entries: HashMap::new(),
            next_generation: 1,
            probe_tx,
            push_tx,
            event_tx,
        };

        let now = Instant::now();
        runtime.entries.insert(
            "lamp1".into(),
            BulbEntry {
                id: "lamp1".into(),
                mac: bulb.mac().into(),
                addr: bulb.addr(),
                generation: 1,
                reachability: BulbReachability::Offline,
                last_seen: now,
                last_probe_finished: Some(now),
                probe_in_flight: true,
                interactive_deadline: None,
                last_first_beat: None,
                push_task: None,
            },
        );

        let pilot: Pilot = serde_json::from_value(json!({
            "mac": bulb.mac(),
            "state": true,
            "dimming": 75,
            "rssi": -55
        }))
        .unwrap();

        runtime
            .handle_probe_outcome(ProbeOutcome {
                id: "lamp1".into(),
                generation: 1,
                started_at: now,
                result: Ok(pilot),
            })
            .await;

        let ev = next_event(&mut event_rx).await;
        assert!(matches!(
            ev,
            LivenessEvent::ReachabilityChanged {
                ref id,
                reachability: BulbReachability::Online,
                ..
            } if id == "lamp1"
        ));
        assert!(
            runtime.entries["lamp1"]
                .push_task
                .as_ref()
                .is_some_and(|w| !w.task.is_finished()),
            "successful probe must re-subscribe missing push worker"
        );

        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let sync_pilot = json!({
            "method": "syncPilot",
            "env": "pro",
            "params": {
                "mac": bulb.mac(),
                "state": false,
                "dimming": 40,
                "src": "hb"
            }
        })
        .to_string();
        sender
            .send_to(
                sync_pilot.as_bytes(),
                runtime.push_manager.as_ref().unwrap().local_addr(),
            )
            .await
            .unwrap();

        let pushed = timeout(Duration::from_secs(2), push_rx.recv())
            .await
            .expect("timed out waiting for push after resubscribe")
            .expect("push channel closed");
        assert_eq!(pushed.id, "lamp1");
        assert!(matches!(
            pushed.event,
            PushEvent::SyncPilot { ref pilot, .. } if pilot.state == Some(false)
        ));

        runtime.shutdown().await;
    }
}
