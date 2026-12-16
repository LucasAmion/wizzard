//! Live LAN discovery orchestration for Philips WiZ bulbs.
//!
//! Wraps [`wizlight::Discovery::stream`] with automatic multi-subnet IPv4
//! broadcast target detection, follow-up `getSystemConfig` enrichment, hardware
//! capability derivation via [`wizlight::ModuleName`], and saved-MAC tagging.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use if_addrs::IfAddr;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use wizlight::{
    BROADCAST, DEFAULT_INTERVAL, Discovered, Discovery, DiscoveryStream, Features, Heads,
    ModuleName, PORT, RetryPolicy, SystemConfig,
};

/// Default per-attempt timeout for follow-up `getSystemConfig` requests during
/// discovery — more patient than `wizlight`'s close-range 500 ms default so
/// bulbs on weaker Wi-Fi links still report their model and firmware.
const DISCOVERY_CONFIG_TIMEOUT: Duration = Duration::from_millis(1_500);

/// Default time budget for a startup MAC-to-IP re-resolution sweep.
pub const DEFAULT_RESOLVE_TIMEOUT: Duration = Duration::from_secs(3);

/// Default delay between repeated `registration` broadcasts during MAC
/// re-resolution.
pub const DEFAULT_RESOLVE_INTERVAL: Duration = Duration::from_millis(500);

/// Errors returned when starting a LAN discovery scan.
#[derive(Debug, Error)]
pub enum DiscoveryError {
    /// Underlying WiZ discovery or socket failure.
    #[error("discovery failed: {0}")]
    Wiz(#[from] wizlight::Error),
}

/// Normalises a MAC address to 12 lowercase hexadecimal digits with separators
/// (`:` or `-`) removed, returning `None` if the input is not a valid MAC.
///
/// ```
/// use wizzard_core::discovery::normalise_mac;
///
/// assert_eq!(normalise_mac("98:77:D5:23:0F:0A").as_deref(), Some("9877d5230f0a"));
/// assert_eq!(normalise_mac("9877d5230f0a").as_deref(), Some("9877d5230f0a"));
/// assert_eq!(normalise_mac("not-a-mac"), None);
/// ```
#[must_use]
pub fn normalise_mac(input: &str) -> Option<String> {
    let digits: String = input
        .trim()
        .chars()
        .filter(|c| !matches!(c, ':' | '-'))
        .collect();
    (digits.len() == 12 && digits.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| digits.to_ascii_lowercase())
}

/// A WiZ bulb discovered on the local network, enriched with model and
/// capability metadata when `getSystemConfig` succeeded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredBulb {
    /// Hardware MAC address (12 lowercase hex digits, no separators).
    pub mac: String,
    /// IP address the bulb replied from.
    pub ip: String,
    /// UDP port the bulb replied from (normally `38899`).
    pub port: u16,
    /// Reported `moduleName`, e.g. `ESP25_SHRGB_01`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Reported firmware version, e.g. `1.38.0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware: Option<String>,
    /// Derived device class token (`RGB`, `TW`, `DW`, `SOCKET`, `FANDIM`, `FANTW`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bulb_class: Option<String>,
    /// Whether the derived hardware class supports RGB colour.
    pub supports_colour: bool,
    /// Whether the derived hardware class supports tunable white (Kelvin).
    pub supports_kelvin: bool,
    /// Whether this bulb's MAC is already present in the saved configuration.
    pub already_saved: bool,
}

impl DiscoveredBulb {
    /// Builds a [`DiscoveredBulb`] from a raw [`wizlight::Discovered`] hit and
    /// the caller's set of already-saved normalised MAC addresses.
    #[must_use]
    pub fn from_wiz(raw: &Discovered, saved_macs: &HashSet<String>) -> Self {
        let sys_cfg: Option<SystemConfig> = raw
            .system_config
            .as_ref()
            .and_then(|resp| resp.parse_result::<SystemConfig>().ok());

        let model = sys_cfg
            .as_ref()
            .and_then(|cfg| cfg.module_name.clone())
            .filter(|name| !name.is_empty());
        let firmware = sys_cfg
            .as_ref()
            .and_then(|cfg| cfg.fw_version.clone())
            .filter(|fw| !fw.is_empty());

        let parsed_module = model
            .as_deref()
            .and_then(|name| ModuleName::parse(name).ok());
        let class = parsed_module.as_ref().map(ModuleName::class);
        let features = class.map(|c| {
            let dual_head = parsed_module
                .as_ref()
                .and_then(ModuleName::heads)
                .is_some_and(|h| h == Heads::Dual);
            Features::for_class(c, dual_head, true)
        });

        let mac = normalise_mac(&raw.mac).unwrap_or_else(|| raw.mac.to_ascii_lowercase());
        let already_saved = saved_macs.contains(&mac);

        Self {
            mac,
            ip: raw.ip().to_string(),
            port: raw.addr.port(),
            model,
            firmware,
            bulb_class: class.map(|c| c.to_string()),
            supports_colour: features.is_none_or(|f| f.color),
            supports_kelvin: features.is_none_or(|f| f.color_tmp),
            already_saved,
        }
    }
}

/// Configuration for a [`DiscoverySession`].
#[derive(Clone, Debug)]
pub struct DiscoveryOptions {
    /// Explicit broadcast or unicast targets. When empty, viable local IPv4
    /// subnet broadcasts are auto-detected via [`detect_broadcast_targets`].
    pub targets: Vec<SocketAddr>,
    /// Delay between repeated `registration` broadcasts (default 1 s).
    pub interval: Duration,
    /// Whether to query `getSystemConfig` for model and firmware (default `true`).
    pub system_config: bool,
    /// Retry policy for follow-up `getSystemConfig` requests.
    pub retry_policy: RetryPolicy,
    /// Normalised MAC addresses of bulbs already saved in the app configuration.
    pub saved_macs: HashSet<String>,
}

impl Default for DiscoveryOptions {
    fn default() -> Self {
        Self {
            targets: Vec::new(),
            interval: DEFAULT_INTERVAL,
            system_config: true,
            retry_policy: RetryPolicy {
                attempt_timeout: DISCOVERY_CONFIG_TIMEOUT,
                ..RetryPolicy::default()
            },
            saved_macs: HashSet::new(),
        }
    }
}

/// Active live discovery scan streaming [`DiscoveredBulb`] hits as bulbs answer.
///
/// Dropping the session cancels the underlying UDP broadcast task immediately.
pub struct DiscoverySession {
    stream: DiscoveryStream,
    saved_macs: HashSet<String>,
    seen: HashMap<String, SocketAddr>,
}

impl DiscoverySession {
    /// Starts a live discovery scan using `options`.
    ///
    /// # Errors
    ///
    /// Returns [`DiscoveryError`] if the UDP broadcast socket cannot be bound
    /// or the initial broadcast cannot be sent.
    pub async fn start(options: DiscoveryOptions) -> Result<Self, DiscoveryError> {
        let targets = if options.targets.is_empty() {
            detect_broadcast_targets()
        } else {
            options.targets
        };

        let mut discovery = Discovery::new()
            .interval(options.interval)
            .system_config(options.system_config)
            .policy(options.retry_policy);
        for target in targets {
            discovery = discovery.target(target);
        }

        let stream = discovery.stream().await?;
        let saved_macs = options
            .saved_macs
            .into_iter()
            .map(|mac| normalise_mac(&mac).unwrap_or_else(|| mac.to_ascii_lowercase()))
            .collect();

        Ok(Self {
            stream,
            saved_macs,
            seen: HashMap::new(),
        })
    }

    /// Waits for the next distinct bulb (or a previously seen bulb that moved
    /// to a new IP address).
    pub async fn recv(&mut self) -> Option<DiscoveredBulb> {
        while let Some(raw) = self.stream.recv().await {
            let bulb = DiscoveredBulb::from_wiz(&raw, &self.saved_macs);
            if self.seen.get(&bulb.mac) == Some(&raw.addr) {
                continue;
            }
            self.seen.insert(bulb.mac.clone(), raw.addr);
            return Some(bulb);
        }
        None
    }
}

/// Configuration for a bounded MAC-based IP re-resolution sweep.
#[derive(Clone, Debug)]
pub struct ResolveOptions {
    /// Explicit broadcast or unicast targets. When empty, viable local IPv4
    /// subnet broadcasts are auto-detected via [`detect_broadcast_targets`].
    pub targets: Vec<SocketAddr>,
    /// Maximum time to wait for saved bulbs to respond (default [`DEFAULT_RESOLVE_TIMEOUT`]).
    pub timeout: Duration,
    /// Delay between repeated `registration` broadcasts (default [`DEFAULT_RESOLVE_INTERVAL`]).
    pub interval: Duration,
    /// Whether to query `getSystemConfig` for model/firmware updates (default
    /// `false` so startup IP resolution finishes as soon as `registration`
    /// replies arrive).
    pub system_config: bool,
    /// Retry policy for optional `getSystemConfig` follow-up requests.
    pub retry_policy: RetryPolicy,
}

impl Default for ResolveOptions {
    fn default() -> Self {
        Self {
            targets: Vec::new(),
            timeout: DEFAULT_RESOLVE_TIMEOUT,
            interval: DEFAULT_RESOLVE_INTERVAL,
            system_config: false,
            retry_policy: RetryPolicy {
                attempt_timeout: DISCOVERY_CONFIG_TIMEOUT,
                ..RetryPolicy::default()
            },
        }
    }
}

/// Runs a bounded LAN discovery sweep and returns the latest [`DiscoveredBulb`]
/// seen for each MAC address present in `target_macs`.
///
/// Stops early as soon as every valid MAC in `target_macs` has responded, or
/// when `options.timeout` elapses. Returns an empty map immediately without
/// opening a socket if `target_macs` contains no valid MAC addresses.
///
/// # Errors
///
/// Returns [`DiscoveryError`] if the underlying UDP broadcast session fails to
/// start.
pub async fn resolve_mac_addresses(
    target_macs: &HashSet<String>,
    options: ResolveOptions,
) -> Result<HashMap<String, DiscoveredBulb>, DiscoveryError> {
    let wanted: HashSet<String> = target_macs
        .iter()
        .filter_map(|mac| normalise_mac(mac))
        .collect();
    if wanted.is_empty() {
        return Ok(HashMap::new());
    }

    let mut session = DiscoverySession::start(DiscoveryOptions {
        targets: options.targets,
        interval: options.interval,
        system_config: options.system_config,
        retry_policy: options.retry_policy,
        saved_macs: wanted.clone(),
    })
    .await?;

    let deadline = tokio::time::Instant::now() + options.timeout;
    let mut found = HashMap::with_capacity(wanted.len());

    loop {
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => break,
            item = session.recv() => {
                let Some(bulb) = item else {
                    break;
                };
                if wanted.contains(&bulb.mac) {
                    found.insert(bulb.mac.clone(), bulb);
                    if found.len() == wanted.len() {
                        break;
                    }
                }
            }
        }
    }

    Ok(found)
}

#[cfg(feature = "colour")]
mod saved_resolution {
    use std::collections::{HashMap, HashSet};
    use std::net::{IpAddr, SocketAddr};

    use serde::{Deserialize, Serialize};

    use super::{DiscoveryError, ResolveOptions, normalise_mac, resolve_mac_addresses};
    use crate::config::BulbConfig;

    /// Outcome of matching a saved [`BulbConfig`] against a live LAN discovery sweep.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ResolvedBulb {
        /// Stable application ID of the saved bulb.
        pub id: String,
        /// Normalised hardware MAC address (12 lowercase hex digits).
        pub mac: String,
        /// IP address previously stored in the saved configuration.
        pub previous_ip: String,
        /// Current IP address observed on the network.
        pub current_ip: String,
        /// UDP port the bulb replied from (normally `38899`).
        pub port: u16,
        /// Updated `moduleName`, if queried and reported during resolution.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub model: Option<String>,
        /// Updated firmware version, if queried and reported during resolution.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub firmware: Option<String>,
    }

    impl ResolvedBulb {
        /// Returns `true` if the bulb's network IP differs from its saved IP.
        #[must_use]
        pub fn ip_changed(&self) -> bool {
            self.previous_ip != self.current_ip
        }

        /// Parses `current_ip` and combines it with `port` into a [`SocketAddr`].
        #[must_use]
        pub fn socket_addr(&self) -> Option<SocketAddr> {
            self.current_ip
                .parse::<IpAddr>()
                .ok()
                .map(|ip| SocketAddr::new(ip, self.port))
        }
    }

    /// Runs a bounded discovery sweep to resolve the current IP addresses of
    /// saved `bulbs` by matching on their normalised MAC addresses.
    ///
    /// Stops early once every saved bulb has replied, or when `options.timeout`
    /// elapses. Saved bulbs that do not respond (for example, powered off) are
    /// omitted from the returned list.
    ///
    /// # Errors
    ///
    /// Returns [`DiscoveryError`] if the discovery broadcast socket cannot be
    /// started.
    pub async fn resolve_saved_bulbs(
        bulbs: &[BulbConfig],
        options: ResolveOptions,
    ) -> Result<Vec<ResolvedBulb>, DiscoveryError> {
        let target_macs: HashSet<String> = bulbs
            .iter()
            .filter_map(|bulb| normalise_mac(&bulb.mac))
            .collect();
        if target_macs.is_empty() {
            return Ok(Vec::new());
        }

        let found = resolve_mac_addresses(&target_macs, options).await?;
        let mut resolved = Vec::new();
        for bulb in bulbs {
            let Some(mac) = normalise_mac(&bulb.mac) else {
                continue;
            };
            if let Some(hit) = found.get(&mac) {
                resolved.push(ResolvedBulb {
                    id: bulb.id.clone(),
                    mac,
                    previous_ip: bulb.ip.clone(),
                    current_ip: hit.ip.clone(),
                    port: hit.port,
                    model: hit.model.clone(),
                    firmware: hit.firmware.clone(),
                });
            }
        }
        Ok(resolved)
    }

    /// Applies resolved network addresses (and any newly discovered model or
    /// firmware metadata) onto `bulbs` in place, returning the subset of
    /// entries whose IP address changed.
    #[must_use]
    pub fn apply_resolved_ips(
        bulbs: &mut [BulbConfig],
        resolved: &[ResolvedBulb],
    ) -> Vec<ResolvedBulb> {
        let by_id: HashMap<&str, &ResolvedBulb> = resolved
            .iter()
            .map(|entry| (entry.id.as_str(), entry))
            .collect();
        let mut changed = Vec::new();

        for bulb in bulbs {
            let Some(entry) = by_id.get(bulb.id.as_str()).copied() else {
                continue;
            };
            if let Some(model) = entry.model.as_ref() {
                bulb.model = Some(model.clone());
            }
            if let Some(firmware) = entry.firmware.as_ref() {
                bulb.firmware = Some(firmware.clone());
            }
            if bulb.ip != entry.current_ip {
                let previous_ip = std::mem::replace(&mut bulb.ip, entry.current_ip.clone());
                changed.push(ResolvedBulb {
                    previous_ip,
                    ..entry.clone()
                });
            }
        }

        changed
    }
}

#[cfg(feature = "colour")]
pub use saved_resolution::{ResolvedBulb, apply_resolved_ips, resolve_saved_bulbs};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InterfaceAddress {
    ip: Ipv4Addr,
    netmask: Ipv4Addr,
    up: bool,
    point_to_point: bool,
}

fn local_ipv4_interfaces() -> io::Result<Vec<InterfaceAddress>> {
    if_addrs::get_if_addrs().map(|interfaces| {
        interfaces
            .into_iter()
            .filter_map(|interface| {
                let up = interface.is_oper_up();
                let point_to_point = interface.is_p2p();
                match interface.addr {
                    IfAddr::V4(addr) => Some(InterfaceAddress {
                        ip: addr.ip,
                        netmask: addr.netmask,
                        up,
                        point_to_point,
                    }),
                    IfAddr::V6(_) => None,
                }
            })
            .collect()
    })
}

fn broadcast_targets_from_interfaces(interfaces: &[InterfaceAddress]) -> Vec<SocketAddr> {
    let targets: BTreeSet<SocketAddr> = interfaces
        .iter()
        .filter_map(|interface| {
            let mask = u32::from(interface.netmask);
            let host_mask = !mask;
            let host_bits = host_mask.count_ones();
            let contiguous = mask.leading_ones() + mask.trailing_zeros() == 32;
            let viable = interface.up
                && !interface.point_to_point
                && !interface.ip.is_loopback()
                && !interface.ip.is_link_local()
                && !interface.ip.is_unspecified()
                && !interface.ip.is_multicast()
                && interface.ip != Ipv4Addr::BROADCAST
                && contiguous
                && (2..32).contains(&host_bits);
            viable.then(|| {
                SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::from(u32::from(interface.ip) | host_mask)),
                    PORT,
                )
            })
        })
        .collect();

    if targets.is_empty() {
        vec![BROADCAST]
    } else {
        targets.into_iter().collect()
    }
}

/// Derives one UDP broadcast address per viable local IPv4 subnet on port
/// `38899`, falling back to `255.255.255.255:38899` if interface enumeration
/// fails or finds no viable subnet.
#[must_use]
pub fn detect_broadcast_targets() -> Vec<SocketAddr> {
    match local_ipv4_interfaces() {
        Ok(interfaces) => broadcast_targets_from_interfaces(&interfaces),
        Err(_) => vec![BROADCAST],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::net::UdpSocket;

    #[test]
    fn broadcast_detection_filters_and_deduplicates_subnets() {
        let interfaces = vec![
            // Viable LAN interface
            InterfaceAddress {
                ip: Ipv4Addr::new(192, 168, 0, 6),
                netmask: Ipv4Addr::new(255, 255, 255, 0),
                up: true,
                point_to_point: false,
            },
            // Duplicate subnet on second IP
            InterfaceAddress {
                ip: Ipv4Addr::new(192, 168, 0, 42),
                netmask: Ipv4Addr::new(255, 255, 255, 0),
                up: true,
                point_to_point: false,
            },
            // Second viable subnet
            InterfaceAddress {
                ip: Ipv4Addr::new(10, 0, 1, 5),
                netmask: Ipv4Addr::new(255, 255, 0, 0),
                up: true,
                point_to_point: false,
            },
            // Loopback, down, link-local, and point-to-point should all be excluded
            InterfaceAddress {
                ip: Ipv4Addr::LOCALHOST,
                netmask: Ipv4Addr::new(255, 0, 0, 0),
                up: true,
                point_to_point: false,
            },
            InterfaceAddress {
                ip: Ipv4Addr::new(172, 16, 0, 1),
                netmask: Ipv4Addr::new(255, 255, 255, 0),
                up: false,
                point_to_point: false,
            },
            InterfaceAddress {
                ip: Ipv4Addr::new(169, 254, 1, 2),
                netmask: Ipv4Addr::new(255, 255, 0, 0),
                up: true,
                point_to_point: false,
            },
            InterfaceAddress {
                ip: Ipv4Addr::new(100, 64, 0, 2),
                netmask: Ipv4Addr::new(255, 255, 255, 0),
                up: true,
                point_to_point: true,
            },
        ];

        let targets = broadcast_targets_from_interfaces(&interfaces);
        assert_eq!(
            targets,
            vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 255, 255)), PORT),
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 255)), PORT),
            ]
        );
    }

    #[test]
    fn broadcast_detection_falls_back_when_no_interface_is_viable() {
        let targets = broadcast_targets_from_interfaces(&[InterfaceAddress {
            ip: Ipv4Addr::LOCALHOST,
            netmask: Ipv4Addr::new(255, 0, 0, 0),
            up: true,
            point_to_point: false,
        }]);
        assert_eq!(targets, vec![BROADCAST]);
    }

    #[tokio::test]
    async fn discovery_session_enriches_and_marks_saved_bulbs_against_mock_udp() {
        let mock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mock_addr = mock.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            for _ in 0..4 {
                let Ok(Ok((len, peer))) =
                    tokio::time::timeout(Duration::from_secs(2), mock.recv_from(&mut buf)).await
                else {
                    break;
                };
                let req: serde_json::Value = serde_json::from_slice(&buf[..len]).unwrap();
                let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let reply = match method {
                    "registration" => json!({
                        "method": "registration",
                        "env": "pro",
                        "result": { "mac": "9877d5230f0a", "success": true }
                    }),
                    "getSystemConfig" => json!({
                        "method": "getSystemConfig",
                        "env": "pro",
                        "result": {
                            "mac": "9877d5230f0a",
                            "moduleName": "ESP25_SHRGB_01",
                            "fwVersion": "1.38.0"
                        }
                    }),
                    _ => continue,
                };
                let bytes = serde_json::to_vec(&reply).unwrap();
                let _ = mock.send_to(&bytes, peer).await;
            }
        });

        let mut saved_macs = HashSet::new();
        saved_macs.insert("98:77:D5:23:0F:0A".to_owned());

        let mut session = DiscoverySession::start(DiscoveryOptions {
            targets: vec![mock_addr],
            interval: Duration::from_millis(100),
            system_config: true,
            retry_policy: RetryPolicy::default(),
            saved_macs,
        })
        .await
        .unwrap();

        let found = tokio::time::timeout(Duration::from_secs(2), session.recv())
            .await
            .expect("timed out waiting for mock bulb")
            .expect("discovery stream ended unexpectedly");

        assert_eq!(found.mac, "9877d5230f0a");
        assert_eq!(found.ip, "127.0.0.1");
        assert_eq!(found.port, mock_addr.port());
        assert_eq!(found.model.as_deref(), Some("ESP25_SHRGB_01"));
        assert_eq!(found.firmware.as_deref(), Some("1.38.0"));
        assert_eq!(found.bulb_class.as_deref(), Some("RGB"));
        assert!(found.supports_colour);
        assert!(found.supports_kelvin);
        assert!(found.already_saved);

        drop(session);
        server.abort();
    }

    #[cfg(feature = "colour")]
    async fn spawn_mock_registration_bulb(
        mac: &'static str,
    ) -> (
        SocketAddr,
        tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
        tokio::task::JoinHandle<()>,
    ) {
        let mock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = mock.local_addr().unwrap();
        let (pilot_tx, pilot_rx) = tokio::sync::mpsc::unbounded_channel();

        let handle = tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            while let Ok(Ok((len, peer))) =
                tokio::time::timeout(Duration::from_secs(5), mock.recv_from(&mut buf)).await
            {
                let Ok(req) = serde_json::from_slice::<serde_json::Value>(&buf[..len]) else {
                    continue;
                };
                let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
                match method {
                    "registration" => {
                        let reply = json!({
                            "method": "registration",
                            "env": "pro",
                            "result": { "mac": mac, "success": true }
                        });
                        let bytes = serde_json::to_vec(&reply).unwrap();
                        let _ = mock.send_to(&bytes, peer).await;
                    }
                    "setPilot" => {
                        let _ = pilot_tx.send(req);
                    }
                    _ => {}
                }
            }
        });

        (addr, pilot_rx, handle)
    }

    #[cfg(feature = "colour")]
    #[tokio::test]
    async fn resolve_saved_bulbs_heals_stale_ips_and_preserves_offline_bulbs() {
        use crate::config::BulbConfig;

        let (mock1_addr, mut pilot1_rx, mock1_task) =
            spawn_mock_registration_bulb("9877d5230f0a").await;
        let (mock2_addr, _pilot2_rx, mock2_task) =
            spawn_mock_registration_bulb("9877d523a4da").await;
        let (unsaved_addr, _unsaved_rx, unsaved_task) =
            spawn_mock_registration_bulb("112233445566").await;

        let mut bulbs = vec![
            // Stale IP + colon-formatted uppercase MAC to verify normalisation.
            BulbConfig::new("b1", "Lamp 1", "98:77:D5:23:0F:0A", "192.168.0.5"),
            // Already up-to-date IP.
            BulbConfig::new("b2", "Lamp 2", "9877d523a4da", "127.0.0.1"),
            // Offline bulb that never answers discovery.
            BulbConfig::new("b3", "Offline", "aabbccddeeff", "192.168.0.9"),
        ];

        let resolved = resolve_saved_bulbs(
            &bulbs,
            ResolveOptions {
                targets: vec![mock1_addr, mock2_addr, unsaved_addr],
                timeout: Duration::from_millis(350),
                interval: Duration::from_millis(80),
                system_config: false,
                retry_policy: RetryPolicy::default(),
            },
        )
        .await
        .unwrap();

        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].id, "b1");
        assert_eq!(resolved[0].mac, "9877d5230f0a");
        assert_eq!(resolved[0].previous_ip, "192.168.0.5");
        assert_eq!(resolved[0].current_ip, "127.0.0.1");
        assert_eq!(resolved[0].port, mock1_addr.port());
        assert!(resolved[0].ip_changed());

        assert_eq!(resolved[1].id, "b2");
        assert_eq!(resolved[1].mac, "9877d523a4da");
        assert_eq!(resolved[1].current_ip, "127.0.0.1");
        assert!(!resolved[1].ip_changed());

        let changed = apply_resolved_ips(&mut bulbs, &resolved);
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].id, "b1");
        assert_eq!(changed[0].previous_ip, "192.168.0.5");
        assert_eq!(changed[0].current_ip, "127.0.0.1");

        assert_eq!(bulbs[0].ip, "127.0.0.1");
        assert_eq!(bulbs[1].ip, "127.0.0.1");
        assert_eq!(bulbs[2].ip, "192.168.0.9");

        // Verify a BulbRunner reconnected to the healed address drives the mock bulb.
        #[cfg(feature = "engine")]
        {
            use crate::engine::BulbRunner;
            let addr = changed[0].socket_addr().unwrap();
            let runner = BulbRunner::connect(addr, bulbs[0].clone(), 5)
                .await
                .unwrap();
            let pilot = tokio::time::timeout(Duration::from_secs(2), pilot1_rx.recv())
                .await
                .expect("timed out waiting for setPilot on healed bulb")
                .expect("pilot channel closed");
            assert_eq!(pilot["method"], json!("setPilot"));
            runner.shutdown().await;
        }
        #[cfg(not(feature = "engine"))]
        let _ = &mut pilot1_rx;

        mock1_task.abort();
        mock2_task.abort();
        unsaved_task.abort();
    }

    #[cfg(feature = "colour")]
    #[tokio::test]
    async fn resolve_saved_bulbs_stops_early_when_all_saved_bulbs_answer() {
        use crate::config::BulbConfig;

        let (mock_addr, _pilot_rx, mock_task) = spawn_mock_registration_bulb("9877d5230f0a").await;
        let bulbs = vec![BulbConfig::new(
            "b1",
            "Lamp 1",
            "9877d5230f0a",
            "192.168.0.5",
        )];

        let started = tokio::time::Instant::now();
        let resolved = resolve_saved_bulbs(
            &bulbs,
            ResolveOptions {
                targets: vec![mock_addr],
                timeout: Duration::from_secs(10),
                interval: Duration::from_millis(100),
                system_config: false,
                retry_policy: RetryPolicy::default(),
            },
        )
        .await
        .unwrap();

        assert_eq!(resolved.len(), 1);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "expected early exit once all bulbs answered, took {:?}",
            started.elapsed()
        );
        mock_task.abort();
    }

    #[cfg(feature = "colour")]
    #[tokio::test]
    async fn resolve_saved_bulbs_handles_empty_input_immediately() {
        let resolved = resolve_saved_bulbs(&[], ResolveOptions::default())
            .await
            .unwrap();
        assert!(resolved.is_empty());
    }
}
