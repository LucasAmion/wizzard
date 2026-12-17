#![doc = include_str!("../README.md")]
#![deny(missing_docs)]

use serde::{Deserialize, Serialize};

#[cfg(feature = "colour")]
pub mod colour;

#[cfg(feature = "colour")]
pub mod config;

#[cfg(feature = "engine")]
pub mod source;

#[cfg(feature = "engine")]
pub mod engine;

#[cfg(feature = "net")]
pub mod discovery;

#[cfg(feature = "net")]
pub mod liveness;

/// Network reachability state of a saved bulb.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BulbReachability {
    /// Initial startup probe is in progress.
    #[default]
    Checking,
    /// Bulb is reachable on the LAN and responding to pushes or probes.
    Online,
    /// Bulb stopped responding (for example, powered off at the wall switch).
    Offline,
}

/// Crate version string matching `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_is_non_empty() {
        assert!(!VERSION.is_empty());
    }
}
