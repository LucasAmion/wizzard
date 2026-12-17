//! Versioned application configuration schema, migrations, and atomic persistence.
//!
//! All configuration types and schema migrations are pure data owned by
//! `wizzard-core` so they stay usable in headless tools and `wasm32` builds.
//! On native targets, atomic JSON persistence writes to a sibling temporary
//! file, syncs it to disk, and renames it over `config.json` inside the OS
//! configuration directory. Every mode retains its own settings when inactive
//! so switching modes is lossless.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::colour::{ColourError, Hsv, Rgb, clamp_unit};

/// Current on-disk configuration schema version.
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

/// Default engine tick rate in Hz.
///
/// Matches the measured 5 Hz (200 ms) zero-skip optical ceiling of WiZ bulbs'
/// internal ~300 ms cross-fade ramp.
pub const DEFAULT_TICK_RATE_HZ: u16 = 5;

/// Errors produced when loading, validating, migrating, or saving [`AppConfig`].
#[derive(Debug, Error)]
pub enum ConfigError {
    /// Could not resolve the OS configuration directory.
    #[error("could not determine OS configuration directory")]
    NoConfigDir,
    /// Filesystem I/O failure while reading or writing the config file.
    #[error("config I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The config file was not valid JSON or did not match the schema.
    #[error("invalid config JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// Root JSON value was not an object.
    #[error("config root must be a JSON object")]
    NotAnObject,
    /// `schema_version` was missing or not a positive 32-bit integer.
    #[error("invalid or missing schema_version")]
    InvalidSchemaVersion,
    /// On-disk `schema_version` is newer than [`CURRENT_SCHEMA_VERSION`].
    #[error("unsupported config schema_version {found} (newest supported is {supported})")]
    UnsupportedFutureVersion {
        /// The schema version found in the config document.
        found: u32,
        /// The newest schema version supported by this build.
        supported: u32,
    },
    /// A migration step failed to transform a historical schema document.
    #[error("failed to migrate config from schema_version {from} to {to}: {message}")]
    MigrationFailed {
        /// Source schema version.
        from: u32,
        /// Target schema version.
        to: u32,
        /// Explanation of why migration failed.
        message: String,
    },
}

/// A single forward schema migration step from `from_version` to `from_version + 1`.
#[derive(Clone, Copy, Debug)]
pub struct SchemaMigration {
    /// Schema version this step migrates from.
    pub from_version: u32,
    /// Pure JSON transformation updating the root object in place for `from_version + 1`.
    pub migrate: fn(&mut Map<String, Value>) -> Result<(), String>,
}

/// Ordered registry of historical schema migrations up to [`CURRENT_SCHEMA_VERSION`].
///
/// Schema version `1` is the initial format, so no historical migrations exist yet.
/// Future schema bumps append a [`SchemaMigration`] for `from_version = N` to `N + 1`.
pub const MIGRATIONS: &[SchemaMigration] = &[];

/// Validates `schema_version` on a raw JSON document and runs sequential
/// migrations from `migrations` until it reaches `target_version`.
///
/// # Errors
///
/// Returns:
/// - [`ConfigError::NotAnObject`] if `value` is not a JSON object.
/// - [`ConfigError::InvalidSchemaVersion`] if `schema_version` is missing, zero,
///   negative, non-integer, or overflows `u32`.
/// - [`ConfigError::UnsupportedFutureVersion`] if `schema_version > target_version`.
/// - [`ConfigError::MigrationFailed`] if an intermediate migration step is
///   missing or returns an error.
pub fn migrate_value(
    value: Value,
    target_version: u32,
    migrations: &[SchemaMigration],
) -> Result<Value, ConfigError> {
    let Value::Object(mut map) = value else {
        return Err(ConfigError::NotAnObject);
    };

    let raw_version = map
        .get("schema_version")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v >= 1)
        .ok_or(ConfigError::InvalidSchemaVersion)?;

    if raw_version > target_version {
        return Err(ConfigError::UnsupportedFutureVersion {
            found: raw_version,
            supported: target_version,
        });
    }

    let mut version = raw_version;
    while version < target_version {
        let next = version + 1;
        let step = migrations
            .iter()
            .find(|m| m.from_version == version)
            .ok_or_else(|| ConfigError::MigrationFailed {
                from: version,
                to: next,
                message: "no migration registered".to_owned(),
            })?;

        (step.migrate)(&mut map).map_err(|message| ConfigError::MigrationFailed {
            from: version,
            to: next,
            message,
        })?;

        version = next;
        map.insert("schema_version".to_owned(), Value::from(version));
    }

    Ok(Value::Object(map))
}

/// Root configuration document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    /// Explicit schema version for forward-compatible migrations.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Saved bulbs, in sidebar display order.
    #[serde(default)]
    pub bulbs: Vec<BulbConfig>,
    /// User-saved hex favourite colours (`#rrggbb`).
    #[serde(default)]
    pub favourite_colours: Vec<String>,
    /// Global application settings.
    #[serde(default)]
    pub settings: Settings,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            bulbs: Vec::new(),
            favourite_colours: Vec::new(),
            settings: Settings::default(),
        }
    }
}

impl AppConfig {
    /// Validates `schema_version`, applies any registered migrations, and
    /// deserialises an [`AppConfig`] from a JSON string.
    ///
    /// Unlike raw `serde_json::from_str`, this rejects documents with a missing,
    /// invalid, or future `schema_version`.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if the JSON is malformed, fails `schema_version`
    /// validation or migration, or cannot be deserialised into [`AppConfig`].
    ///
    /// ```
    /// use wizzard_core::config::AppConfig;
    ///
    /// let cfg = AppConfig::from_json_str(r#"{"schema_version": 1}"#)?;
    /// assert_eq!(cfg, AppConfig::default());
    /// # Ok::<(), wizzard_core::config::ConfigError>(())
    /// ```
    pub fn from_json_str(input: &str) -> Result<Self, ConfigError> {
        let value: Value = serde_json::from_str(input)?;
        Self::from_json_value(value)
    }

    /// Validates `schema_version`, applies any registered migrations, and
    /// deserialises an [`AppConfig`] from a [`serde_json::Value`].
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if `value` fails validation, migration, or
    /// deserialisation.
    pub fn from_json_value(value: Value) -> Result<Self, ConfigError> {
        let migrated = migrate_value(value, CURRENT_SCHEMA_VERSION, MIGRATIONS)?;
        let config: Self = serde_json::from_value(migrated)?;
        Ok(config)
    }

    /// Validates and adds a favourite colour as canonical lowercase `#rrggbb`.
    ///
    /// If the colour is already present (matched case-insensitively), the list
    /// is left unchanged and the canonical hex string is returned.
    ///
    /// # Errors
    ///
    /// Returns [`ColourError::InvalidHex`] if `hex` is not a valid 6-digit hex
    /// sRGB colour.
    ///
    /// ```
    /// use wizzard_core::config::AppConfig;
    ///
    /// let mut cfg = AppConfig::default();
    /// assert_eq!(cfg.add_favourite_colour("A855F7")?, "#a855f7");
    /// assert_eq!(cfg.add_favourite_colour("#a855f7")?, "#a855f7");
    /// assert_eq!(cfg.favourite_colours, vec!["#a855f7"]);
    /// # Ok::<(), wizzard_core::colour::ColourError>(())
    /// ```
    pub fn add_favourite_colour(&mut self, hex: &str) -> Result<String, ColourError> {
        let canonical = Rgb::from_hex(hex)?.to_hex();
        let already_present = self.favourite_colours.iter().any(|existing| {
            Rgb::from_hex(existing).map(Rgb::to_hex).map_or_else(
                |_| existing.eq_ignore_ascii_case(&canonical),
                |h| h == canonical,
            )
        });
        if !already_present {
            self.favourite_colours.push(canonical.clone());
        }
        Ok(canonical)
    }

    /// Removes a favourite colour matching `hex` (case-insensitively, with or
    /// without a leading `#`).
    ///
    /// Returns `true` if at least one entry was removed, or `false` if the
    /// colour was not present.
    ///
    /// # Errors
    ///
    /// Returns [`ColourError::InvalidHex`] if `hex` is not a valid 6-digit hex
    /// sRGB colour.
    pub fn remove_favourite_colour(&mut self, hex: &str) -> Result<bool, ColourError> {
        let canonical = Rgb::from_hex(hex)?.to_hex();
        let before = self.favourite_colours.len();
        self.favourite_colours.retain(|existing| {
            let matches = Rgb::from_hex(existing).map(Rgb::to_hex).map_or_else(
                |_| existing.eq_ignore_ascii_case(&canonical),
                |h| h == canonical,
            );
            !matches
        });
        Ok(self.favourite_colours.len() != before)
    }
}

/// Persisted configuration for one saved bulb.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BulbConfig {
    /// Stable application-assigned identifier.
    pub id: String,
    /// User-facing bulb name.
    pub name: String,
    /// Hardware MAC address (12 lowercase hex digits, no separators).
    pub mac: String,
    /// Last-known LAN IP address (re-resolved by MAC on startup).
    pub ip: String,
    /// WiZ `moduleName`, if reported by `getSystemConfig`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Bulb firmware version string, if reported by `getSystemConfig`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware: Option<String>,
    /// Whether the bulb is currently powered on.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Colour pipeline configuration.
    #[serde(default)]
    pub colour: ColourConfig,
    /// Brightness pipeline configuration.
    #[serde(default)]
    pub brightness: BrightnessConfig,
}

impl BulbConfig {
    /// Creates a new saved bulb config with default constant colour and full brightness.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        mac: impl Into<String>,
        ip: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            mac: mac.into(),
            ip: ip.into(),
            model: None,
            firmware: None,
            enabled: true,
            colour: ColourConfig::default(),
            brightness: BrightnessConfig::default(),
        }
    }
}

/// Active colour mode for a bulb.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColourModeKind {
    /// Fixed colour value.
    #[default]
    Constant,
}

/// Colour configuration for a bulb, preserving each mode's settings when inactive.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ColourConfig {
    /// Currently active colour mode.
    #[serde(default)]
    pub mode: ColourModeKind,
    /// Settings for [`ColourModeKind::Constant`].
    #[serde(default)]
    pub constant: ConstantColourConfig,
}

/// Settings for constant colour mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConstantColourConfig {
    /// Target HSV colour.
    #[serde(default)]
    pub colour: Hsv,
}

/// Active brightness mode for a bulb.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrightnessModeKind {
    /// Fixed brightness scalar.
    #[default]
    Constant,
}

/// Brightness configuration for a bulb, preserving each mode's settings when inactive.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrightnessConfig {
    /// Currently active brightness mode.
    #[serde(default)]
    pub mode: BrightnessModeKind,
    /// Settings for [`BrightnessModeKind::Constant`].
    #[serde(default)]
    pub constant: ConstantBrightnessConfig,
}

/// Settings for constant brightness mode.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConstantBrightnessConfig {
    /// Scalar brightness in `0.0..=1.0`.
    #[serde(default = "default_one")]
    pub value: f32,
}

impl Default for ConstantBrightnessConfig {
    fn default() -> Self {
        Self { value: 1.0 }
    }
}

impl ConstantBrightnessConfig {
    /// Creates a constant brightness config clamped into `0.0..=1.0`.
    #[must_use]
    pub fn new(value: f32) -> Self {
        Self {
            value: clamp_unit(value),
        }
    }
}

/// UI theme preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    /// Dark theme with purple accents.
    #[default]
    Dark,
}

/// What the engine does to bulbs when the application quits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnQuitBehaviour {
    /// Stop cleanly on a frame boundary so bulbs retain their last sent colour.
    #[default]
    KeepLastColour,
}

/// Global application settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// UI theme.
    #[serde(default)]
    pub theme: Theme,
    /// Per-bulb render tick rate in Hz (default [`DEFAULT_TICK_RATE_HZ`]).
    #[serde(default = "default_tick_rate_hz")]
    pub tick_rate_hz: u16,
    /// Behaviour when the application exits.
    #[serde(default)]
    pub on_quit: OnQuitBehaviour,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            tick_rate_hz: DEFAULT_TICK_RATE_HZ,
            on_quit: OnQuitBehaviour::KeepLastColour,
        }
    }
}

const fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

const fn default_true() -> bool {
    true
}

const fn default_one() -> f32 {
    1.0
}

const fn default_tick_rate_hz() -> u16 {
    DEFAULT_TICK_RATE_HZ
}

#[cfg(not(target_arch = "wasm32"))]
mod persistence {
    use std::ffi::OsString;
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, Write};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{AppConfig, CURRENT_SCHEMA_VERSION, ConfigError};

    /// Application directory name inside the OS configuration root.
    pub const CONFIG_DIR_NAME: &str = "wizzard";

    /// Configuration file name inside [`default_config_dir`].
    pub const CONFIG_FILE_NAME: &str = "config.json";

    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Returns the OS-specific WiZzard configuration directory:
    ///
    /// - macOS: `~/Library/Application Support/wizzard`
    /// - Windows: `%APPDATA%\wizzard`
    /// - Linux / Unix: `$XDG_CONFIG_HOME/wizzard` or `~/.config/wizzard`
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::NoConfigDir`] if the OS config directory cannot
    /// be determined.
    pub fn default_config_dir() -> Result<PathBuf, ConfigError> {
        dirs::config_dir()
            .map(|dir| dir.join(CONFIG_DIR_NAME))
            .ok_or(ConfigError::NoConfigDir)
    }

    /// Returns the default on-disk path for `config.json`.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::NoConfigDir`] if the OS config directory cannot
    /// be determined.
    pub fn default_config_path() -> Result<PathBuf, ConfigError> {
        Ok(default_config_dir()?.join(CONFIG_FILE_NAME))
    }

    /// Loads, validates, and migrates [`AppConfig`] from `path`.
    ///
    /// Returns `Ok(None)` if `path` does not exist yet.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if reading fails (other than `NotFound`), the
    /// file contains invalid JSON, `schema_version` is invalid or newer than
    /// [`CURRENT_SCHEMA_VERSION`], or a migration fails.
    pub fn load_from_path(path: &Path) -> Result<Option<AppConfig>, ConfigError> {
        match fs::read_to_string(path) {
            Ok(contents) => AppConfig::from_json_str(&contents).map(Some),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(ConfigError::Io(err)),
        }
    }

    /// Loads [`AppConfig`] from `path`, returning [`AppConfig::default`] when
    /// the file does not exist yet.
    ///
    /// Corrupt files or documents with an unsupported future `schema_version`
    /// still return an error rather than silently falling back to defaults.
    ///
    /// # Errors
    ///
    /// Propagates any [`ConfigError`] from [`load_from_path`].
    pub fn load_or_default_from_path(path: &Path) -> Result<AppConfig, ConfigError> {
        Ok(load_from_path(path)?.unwrap_or_default())
    }

    /// Atomically persists `config` as pretty-printed JSON at `path`.
    ///
    /// Creates parent directories if missing, writes to a unique sibling
    /// temporary file, flushes data to disk with [`File::sync_all`], closes
    /// the handle, and atomically renames the temporary file over `path`.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::InvalidSchemaVersion`] if `config.schema_version == 0`,
    /// [`ConfigError::UnsupportedFutureVersion`] if `config.schema_version` exceeds
    /// [`CURRENT_SCHEMA_VERSION`], or [`ConfigError::Io`] / [`ConfigError::Json`]
    /// on filesystem or serialisation failures.
    pub fn save_to_path(path: &Path, config: &AppConfig) -> Result<(), ConfigError> {
        if config.schema_version == 0 {
            return Err(ConfigError::InvalidSchemaVersion);
        }
        if config.schema_version > CURRENT_SCHEMA_VERSION {
            return Err(ConfigError::UnsupportedFutureVersion {
                found: config.schema_version,
                supported: CURRENT_SCHEMA_VERSION,
            });
        }

        let file_name = path.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "config path has no file name")
        })?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;

        let mut payload = serde_json::to_vec_pretty(config)?;
        payload.push(b'\n');

        let (tmp_path, mut tmp_file) = create_sibling_temp_file(parent, file_name)?;
        let write_result = (|| -> io::Result<()> {
            tmp_file.write_all(&payload)?;
            tmp_file.sync_all()?;
            drop(tmp_file);
            fs::rename(&tmp_path, path)?;
            #[cfg(unix)]
            if let Ok(dir) = File::open(parent) {
                let _ = dir.sync_all();
            }
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(ConfigError::Io(err));
        }

        Ok(())
    }

    /// Loads [`AppConfig`] from [`default_config_path`], returning `Ok(None)` if
    /// no config file has been saved yet.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if the config directory cannot be resolved or
    /// loading/validation fails.
    pub fn load_default() -> Result<Option<AppConfig>, ConfigError> {
        let path = default_config_path()?;
        load_from_path(&path)
    }

    /// Loads [`AppConfig`] from [`default_config_path`], or returns
    /// [`AppConfig::default`] if no config file exists yet.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if the config directory cannot be resolved or
    /// an existing config file is corrupt or unsupported.
    pub fn load_or_default() -> Result<AppConfig, ConfigError> {
        let path = default_config_path()?;
        load_or_default_from_path(&path)
    }

    /// Atomically saves `config` to [`default_config_path`].
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if the config directory cannot be resolved or
    /// writing fails.
    pub fn save_default(config: &AppConfig) -> Result<(), ConfigError> {
        let path = default_config_path()?;
        save_to_path(&path, config)
    }

    fn create_sibling_temp_file(
        parent: &Path,
        file_name: &std::ffi::OsStr,
    ) -> io::Result<(PathBuf, File)> {
        let pid = std::process::id();
        loop {
            let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let mut tmp_name = OsString::from(".");
            tmp_name.push(file_name);
            tmp_name.push(format!(".{pid}.{seq}.tmp"));
            let tmp_path = parent.join(tmp_name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)
            {
                Ok(file) => return Ok((tmp_path, file)),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use persistence::{
    CONFIG_DIR_NAME, CONFIG_FILE_NAME, default_config_dir, default_config_path, load_default,
    load_from_path, load_or_default, load_or_default_from_path, save_default, save_to_path,
};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_and_json_round_trip() {
        let mut config = AppConfig::default();
        assert_eq!(config.schema_version, 1);
        assert_eq!(config.settings.tick_rate_hz, 5);
        assert_eq!(config.settings.on_quit, OnQuitBehaviour::KeepLastColour);

        let mut bulb = BulbConfig::new("bulb-1", "Living Room", "9877d5230f0a", "192.168.0.7");
        bulb.model = Some("ESP25_SHRGB_01".into());
        bulb.firmware = Some("1.38.0".into());
        bulb.colour.constant.colour = Hsv::new(280.0, 0.9, 1.0);
        bulb.brightness.constant = ConstantBrightnessConfig::new(0.75);
        config.bulbs.push(bulb);
        config.favourite_colours.push("#a855f7".into());

        let json = serde_json::to_string_pretty(&config).unwrap();
        let parsed = AppConfig::from_json_str(&json).unwrap();
        assert_eq!(parsed, config);
    }

    #[test]
    fn minimal_json_fills_defaults() {
        let parsed: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, AppConfig::default());
    }

    #[test]
    fn validated_loader_rejects_corrupt_missing_invalid_and_future_schema_versions() {
        assert!(matches!(
            AppConfig::from_json_str("{not valid json"),
            Err(ConfigError::Json(_))
        ));
        assert!(matches!(
            AppConfig::from_json_str("[]"),
            Err(ConfigError::NotAnObject)
        ));
        assert!(matches!(
            AppConfig::from_json_str("{}"),
            Err(ConfigError::InvalidSchemaVersion)
        ));
        assert!(matches!(
            AppConfig::from_json_str(r#"{"schema_version": 0}"#),
            Err(ConfigError::InvalidSchemaVersion)
        ));
        assert!(matches!(
            AppConfig::from_json_str(r#"{"schema_version": -1}"#),
            Err(ConfigError::InvalidSchemaVersion)
        ));
        assert!(matches!(
            AppConfig::from_json_str(r#"{"schema_version": "1"}"#),
            Err(ConfigError::InvalidSchemaVersion)
        ));
        assert!(matches!(
            AppConfig::from_json_str(r#"{"schema_version": 2}"#),
            Err(ConfigError::UnsupportedFutureVersion {
                found: 2,
                supported: 1
            })
        ));
        assert!(matches!(
            AppConfig::from_json_str(r#"{"schema_version": 99}"#),
            Err(ConfigError::UnsupportedFutureVersion {
                found: 99,
                supported: 1
            })
        ));
    }

    #[test]
    fn migration_harness_applies_sequential_steps_and_updates_version() {
        fn v1_to_v2(map: &mut Map<String, Value>) -> Result<(), String> {
            map.insert("added_in_v2".to_owned(), Value::Bool(true));
            Ok(())
        }

        fn v2_to_v3(map: &mut Map<String, Value>) -> Result<(), String> {
            let migrated_from_v2 = map
                .get("added_in_v2")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !migrated_from_v2 {
                return Err("expected v2 field to exist".to_owned());
            }
            map.insert("added_in_v3".to_owned(), json!("ok"));
            Ok(())
        }

        let migrations = [
            SchemaMigration {
                from_version: 1,
                migrate: v1_to_v2,
            },
            SchemaMigration {
                from_version: 2,
                migrate: v2_to_v3,
            },
        ];

        let migrated = migrate_value(
            json!({
                "schema_version": 1,
                "favourite_colours": ["#a855f7"]
            }),
            3,
            &migrations,
        )
        .unwrap();

        assert_eq!(migrated["schema_version"], json!(3));
        assert_eq!(migrated["added_in_v2"], json!(true));
        assert_eq!(migrated["added_in_v3"], json!("ok"));
        assert_eq!(migrated["favourite_colours"], json!(["#a855f7"]));
    }

    #[test]
    fn migration_harness_reports_missing_or_failing_steps() {
        fn failing_step(_map: &mut Map<String, Value>) -> Result<(), String> {
            Err("boom".to_owned())
        }

        let missing_err = migrate_value(json!({ "schema_version": 1 }), 2, &[]).unwrap_err();
        assert!(matches!(
            missing_err,
            ConfigError::MigrationFailed { from: 1, to: 2, .. }
        ));

        let failing_err = migrate_value(
            json!({ "schema_version": 1 }),
            2,
            &[SchemaMigration {
                from_version: 1,
                migrate: failing_step,
            }],
        )
        .unwrap_err();
        assert!(matches!(
            failing_err,
            ConfigError::MigrationFailed {
                from: 1,
                to: 2,
                ref message
            } if message == "boom"
        ));
    }

    #[test]
    fn favourite_colours_normalise_deduplicate_and_remove() {
        let mut cfg = AppConfig::default();

        assert_eq!(cfg.add_favourite_colour(" A855F7 ").unwrap(), "#a855f7");
        assert_eq!(cfg.add_favourite_colour("#a855f7").unwrap(), "#a855f7");
        assert_eq!(cfg.add_favourite_colour("#22D3EE").unwrap(), "#22d3ee");
        assert_eq!(cfg.favourite_colours, vec!["#a855f7", "#22d3ee"]);

        assert!(cfg.add_favourite_colour("#fff").is_err());
        assert!(cfg.remove_favourite_colour("not-hex").is_err());

        assert!(cfg.remove_favourite_colour("A855F7").unwrap());
        assert!(!cfg.remove_favourite_colour("#a855f7").unwrap());
        assert_eq!(cfg.favourite_colours, vec!["#22d3ee"]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    mod fs_tests {
        use super::*;
        use std::fs;
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU64, Ordering};

        static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

        struct TempTestDir {
            path: PathBuf,
        }

        impl TempTestDir {
            fn new(prefix: &str) -> Self {
                let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "wizzard-config-test-{prefix}-{}-{seq}",
                    std::process::id()
                ));
                let _ = fs::remove_dir_all(&path);
                fs::create_dir_all(&path).unwrap();
                Self { path }
            }
        }

        impl Drop for TempTestDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.path);
            }
        }

        #[test]
        fn default_config_paths_end_in_wizzard_config_json() {
            let dir = default_config_dir().unwrap();
            assert_eq!(dir.file_name().and_then(|n| n.to_str()), Some("wizzard"));
            let file = default_config_path().unwrap();
            assert_eq!(
                file.file_name().and_then(|n| n.to_str()),
                Some("config.json")
            );
            assert_eq!(file.parent(), Some(dir.as_path()));
        }

        #[test]
        fn atomic_save_load_round_trip_and_overwrite_leaves_no_temp_files() {
            let root = TempTestDir::new("roundtrip");
            let path = root.path.join("nested").join("wizzard").join("config.json");

            assert!(load_from_path(&path).unwrap().is_none());
            assert_eq!(
                load_or_default_from_path(&path).unwrap(),
                AppConfig::default()
            );

            let mut first = AppConfig::default();
            let mut bulb = BulbConfig::new("bulb-1", "Living Room", "9877d5230f0a", "192.168.0.7");
            bulb.model = Some("ESP25_SHRGB_01".into());
            bulb.firmware = Some("1.38.0".into());
            bulb.colour.constant.colour = Hsv::new(280.0, 0.9, 1.0);
            bulb.brightness.constant = ConstantBrightnessConfig::new(0.65);
            first.bulbs.push(bulb);
            first.add_favourite_colour("#a855f7").unwrap();
            first.settings.tick_rate_hz = 10;

            save_to_path(&path, &first).unwrap();
            assert_eq!(load_from_path(&path).unwrap(), Some(first.clone()));

            // Overwrite atomically and verify the new contents replace the old ones cleanly.
            let mut second = first;
            second.bulbs[0].name = "Desk Lamp".into();
            second.bulbs[0].ip = "192.168.0.14".into();
            second.add_favourite_colour("#22d3ee").unwrap();
            save_to_path(&path, &second).unwrap();
            assert_eq!(load_or_default_from_path(&path).unwrap(), second);

            let entries: Vec<_> = fs::read_dir(path.parent().unwrap())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(entries, vec![std::ffi::OsString::from("config.json")]);
        }

        #[test]
        fn load_from_path_rejects_corrupt_and_future_schema_files() {
            let root = TempTestDir::new("invalid");
            let corrupt_path = root.path.join("corrupt.json");
            fs::write(&corrupt_path, "{broken").unwrap();
            assert!(matches!(
                load_from_path(&corrupt_path),
                Err(ConfigError::Json(_))
            ));
            assert!(matches!(
                load_or_default_from_path(&corrupt_path),
                Err(ConfigError::Json(_))
            ));

            let future_path = root.path.join("future.json");
            fs::write(&future_path, r#"{"schema_version": 99}"#).unwrap();
            assert!(matches!(
                load_from_path(&future_path),
                Err(ConfigError::UnsupportedFutureVersion {
                    found: 99,
                    supported: 1
                })
            ));

            let missing_version_path = root.path.join("no-version.json");
            fs::write(&missing_version_path, "{}").unwrap();
            assert!(matches!(
                load_from_path(&missing_version_path),
                Err(ConfigError::InvalidSchemaVersion)
            ));
        }

        #[test]
        fn save_to_path_rejects_invalid_schema_version_without_clobbering_existing() {
            let root = TempTestDir::new("badsave");
            let path = root.path.join("config.json");
            let valid = AppConfig::default();
            save_to_path(&path, &valid).unwrap();

            let future = AppConfig {
                schema_version: CURRENT_SCHEMA_VERSION + 1,
                ..AppConfig::default()
            };
            assert!(matches!(
                save_to_path(&path, &future),
                Err(ConfigError::UnsupportedFutureVersion { .. })
            ));
            assert_eq!(load_from_path(&path).unwrap(), Some(valid));
        }
    }
}
