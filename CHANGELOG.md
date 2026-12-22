# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- Upgrade Tauri to 2.13 (`tauri 2.13.1`, `tauri-build 2.8.1`,
  `@tauri-apps/api 2.13.0`, `@tauri-apps/cli 2.13.1`), pulling in GTK 0.19
  (fixing the `glib::VariantStrIter` soundness advisory) and the new `pacman`
  bundle target for Arch Linux under `targets: "all"`, raise workspace
  `rust-version` to `1.92` to match, and configure bundle metadata
  (`licenseFile`, `homepage`, `category`, and `linux.pacman.pkgname = "wizzard-bin"`).
- Mark `wizzard-core` as `publish = false` (internal `wasm32`-clean workspace
  crate; the desktop app ships as native installers via GitHub Releases rather
  than publishing to crates.io), drop `docs.rs` metadata and the redundant
  version on `src-tauri`'s workspace path dependency, and remove the crates.io
  packaging dry-run and separate MSRV CI jobs.

### Added

- Two-column bulb configuration panel with constant HSV colour controls
  (swatch, `react-colorful` HSV popover, numeric H/S/V and hex inputs) and
  constant brightness controls (`0–1` slider + numeric input) driving live
  bulbs with latest-value coalesced IPC updates.
- Dark/purple desktop UI shell: sidebar with saved bulbs and `[+ Add bulb]`
  action, empty state, auto-selection of the first saved bulb, bulb header
  (inline rename, power toggle, confirmed forget), and live LAN Discovery panel
  with streaming arrivals, `Bulb N` naming, connect, and already-saved markers.
- Live LAN discovery orchestration (`wizzard-core::discovery`) with automatic
  multi-subnet IPv4 broadcast target detection, `getSystemConfig` model and
  capability enrichment, and saved-MAC tagging; plus the `src-tauri` `AppState`,
  command surface, graceful exit shutdown hook, and typed `src/lib/ipc.ts`
  frontend wrapper.
- `wizzard-core` foundational modules: HSV/RGB colour composition and wire
  mapping (`colour`), versioned `schema_version = 1` configuration types with a
  5 Hz default tick rate (`config`), `ColourSource` / `BrightnessSource` traits
  and constant sources (`source`), and the deterministic `BulbEngine` with
  pluggable clock/sink plus the Tokio/WiZ `BulbRunner` behind `net` (`engine`).
- Initial repository scaffold: Cargo workspace (`wizzard-core` + `src-tauri`),
  Tauri v2 desktop shell, and React 19 + Vite + TypeScript + Tailwind CSS v4 +
  shadcn/ui frontend setup.
