//! CORSAIR IRONCLAW WIRELESS SE support ported from the icue-lite-switcher.
//!
//! The modules are:
//! * [`bragi`]: packet builders/parsers and state types of the Bragi protocol (64-byte packets).
//! * [`backend`]: the device trait and state (`ModeWatchStatus`, `SyncState`, `ConnectionKind`),
//!   a fail-loud disconnected backend, a dry-run backend, and the live backend built on
//!   `corsair::BragiDevice`.
//! * [`keys`]: Interface 2 button notifications to held keys (Windows `SendInput` through
//!   `softmacro::inject`), with release-all on profile switch and at shutdown.
//! * [`engine`]: the profile switcher (rules, debounce, manual lock, history) and the mode/DPI
//!   maintenance loop of the switcher's fix 3 (`verified` only after a real readback).

pub mod backend;
pub mod bragi;
pub mod engine;
pub mod keys;

use std::time::{SystemTime, UNIX_EPOCH};

pub use backend::{BatteryInfo, ConnectionKind, HardwareReadback, IronclawBackend, ModeWatchStatus, SyncState};
pub use bragi::{DeviceMode, MouseButton};

pub fn now_epoch_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}
