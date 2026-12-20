//! Ironclaw profile engine and mode-maintenance loop.
//!
//! `ProfileSwitcher` is the switcher's `src/switcher.rs` state machine: rule evaluation, debounced
//! transitions, manual lock and history. `IronclawEngine` applies a profile and, on the 5-second
//! (configurable) readback, detects a drop out of Software Mode or a DPI mismatch and re-applies
//! Software Mode + the active profile, then reads back again before claiming `verified`. This is
//! the behavior of the switcher's fix 3, including the `ModeWatchStatus` counters and the
//! reapply-failure reporting.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::IronclawConfig;
use crate::ironclaw::backend::{
    BatteryInfo, ConnectionKind, HardwareReadback, IronclawBackend, ModeWatchStatus, SyncState,
};
use crate::ironclaw::bragi::{DPI_MAX, DPI_MIN, DeviceMode};
use crate::ironclaw::now_epoch_ms;
use crate::sync::LockExt;

const MAX_HISTORY: usize = 50;
const IRONCLAW_BATTERY_ID: &str = "corsair:2b32";
const IRONCLAW_NAME: &str = "CORSAIR IRONCLAW WIRELESS SE";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SwitchReason {
    StartupDefault,
    AutoRule { exe: String },
    FallbackDefault { exe: Option<String> },
    ManualTray,
    ManualHotkey,
    ManualMcp,
    AutoUnlocked,
}

impl fmt::Display for SwitchReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SwitchReason::StartupDefault => write!(f, "startup:default"),
            SwitchReason::AutoRule { exe } => write!(f, "auto:{exe}"),
            SwitchReason::FallbackDefault { exe: Some(e) } => write!(f, "fallback:default({e})"),
            SwitchReason::FallbackDefault { exe: None } => write!(f, "fallback:default"),
            SwitchReason::ManualTray => write!(f, "manual:tray"),
            SwitchReason::ManualHotkey => write!(f, "manual:hotkey"),
            SwitchReason::ManualMcp => write!(f, "manual:mcp"),
            SwitchReason::AutoUnlocked => write!(f, "auto:unlocked"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchEvent {
    pub from_profile: String,
    pub to_profile: String,
    pub reason: String,
    pub timestamp_epoch_ms: u64,
}

#[derive(Debug, Clone)]
struct PendingTransition {
    target_profile: String,
    reason: SwitchReason,
    since: Instant,
}

/// The switcher's profile state machine (without the backend): rule evaluation, debounce, manual
/// lock and the 50-entry history.
#[derive(Debug)]
pub struct ProfileSwitcher {
    active_profile: String,
    auto_switch_enabled: bool,
    manual_locked: bool,
    current_foreground_exe: Option<String>,
    pending: Option<PendingTransition>,
    last_reason: SwitchReason,
    history: Vec<SwitchEvent>,
}

pub fn extract_exe_basename(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed)
}

impl ProfileSwitcher {
    pub fn new(config: &IronclawConfig) -> Self {
        Self {
            active_profile: config.default_profile.clone(),
            auto_switch_enabled: config.auto_switch,
            manual_locked: false,
            current_foreground_exe: None,
            pending: None,
            last_reason: SwitchReason::StartupDefault,
            history: Vec::new(),
        }
    }

    pub fn active_profile(&self) -> &str {
        &self.active_profile
    }

    pub fn auto_switch_enabled(&self) -> bool {
        self.auto_switch_enabled
    }

    pub fn is_manual_locked(&self) -> bool {
        self.manual_locked
    }

    pub fn current_foreground_exe(&self) -> Option<&str> {
        self.current_foreground_exe.as_deref()
    }

    pub fn last_reason(&self) -> &SwitchReason {
        &self.last_reason
    }

    pub fn history(&self) -> &[SwitchEvent] {
        &self.history
    }

    pub fn has_pending_transition(&self) -> bool {
        self.pending.is_some()
    }

    /// How much time is left until a debounced transition is due, if one is waiting.
    pub fn pending_remaining(&self, config: &IronclawConfig, now: Instant) -> Option<Duration> {
        self.pending.as_ref().map(|pending| {
            Duration::from_millis(config.debounce_ms).saturating_sub(now.saturating_duration_since(pending.since))
        })
    }

    fn is_ignored_process(config: &IronclawConfig, exe_basename: &str) -> bool {
        config.ignored_processes.iter().any(|ignored| ignored.eq_ignore_ascii_case(exe_basename))
    }

    fn resolve_rule(config: &IronclawConfig, exe_basename: Option<&str>) -> (String, SwitchReason) {
        if let Some(exe) = exe_basename {
            for rule in &config.rules {
                let rule_base = extract_exe_basename(&rule.exe);
                if rule_base.eq_ignore_ascii_case(exe) {
                    return (rule.profile.clone(), SwitchReason::AutoRule { exe: exe.to_string() });
                }
            }
            return (config.default_profile.clone(), SwitchReason::FallbackDefault { exe: Some(exe.to_string()) });
        }
        (config.default_profile.clone(), SwitchReason::FallbackDefault { exe: None })
    }

    fn commit_switch(&mut self, to_profile: String, reason: SwitchReason) -> SwitchEvent {
        let from_profile = std::mem::replace(&mut self.active_profile, to_profile.clone());
        let event =
            SwitchEvent { from_profile, to_profile, reason: reason.to_string(), timestamp_epoch_ms: now_epoch_ms() };
        self.last_reason = reason;
        if self.history.len() >= MAX_HISTORY {
            self.history.remove(0);
        }
        self.history.push(event.clone());
        event
    }

    /// Processes a foreground window executable change. Returns `Some` for an immediate switch
    /// (`debounce_ms == 0`); otherwise schedules a debounced transition checked by
    /// [`Self::poll_debounce`].
    pub fn on_foreground_change(
        &mut self,
        config: &IronclawConfig,
        exe_raw: Option<&str>,
        now: Instant,
    ) -> Option<SwitchEvent> {
        let basename = exe_raw.map(extract_exe_basename).filter(|s| !s.is_empty());
        let exe = basename?;
        if Self::is_ignored_process(config, exe) {
            return None;
        }
        self.current_foreground_exe = Some(exe.to_string());

        if !self.auto_switch_enabled || self.manual_locked {
            self.pending = None;
            return None;
        }

        let (target, reason) = Self::resolve_rule(config, self.current_foreground_exe.as_deref());
        if target == self.active_profile {
            self.pending = None;
            return None;
        }

        if config.debounce_ms == 0 {
            self.pending = None;
            return Some(self.commit_switch(target, reason));
        }

        match &mut self.pending {
            Some(pending) if pending.target_profile == target => pending.reason = reason,
            _ => {
                self.pending = Some(PendingTransition { target_profile: target, reason, since: now });
            }
        }
        None
    }

    pub fn poll_debounce(&mut self, config: &IronclawConfig, now: Instant) -> Option<SwitchEvent> {
        if !self.auto_switch_enabled || self.manual_locked {
            self.pending = None;
            return None;
        }
        let debounce = Duration::from_millis(config.debounce_ms);
        let ready =
            self.pending.as_ref().is_some_and(|pending| now.saturating_duration_since(pending.since) >= debounce);
        if ready
            && let Some(pending) = self.pending.take()
            && pending.target_profile != self.active_profile
        {
            return Some(self.commit_switch(pending.target_profile, pending.reason));
        }
        None
    }

    pub fn manual_switch(
        &mut self,
        config: &IronclawConfig,
        profile: &str,
        lock: bool,
        reason: SwitchReason,
    ) -> Result<Option<SwitchEvent>, String> {
        if !config.profiles.contains_key(profile) {
            return Err(format!("unknown Ironclaw profile '{profile}'"));
        }
        self.manual_locked = lock;
        self.pending = None;
        if profile == self.active_profile {
            self.last_reason = reason;
            return Ok(None);
        }
        Ok(Some(self.commit_switch(profile.to_string(), reason)))
    }

    pub fn set_auto_switch(&mut self, config: &IronclawConfig, enabled: bool) -> Option<SwitchEvent> {
        self.auto_switch_enabled = enabled;
        self.pending = None;
        if enabled {
            self.manual_locked = false;
            let (target, reason) = Self::resolve_rule(config, self.current_foreground_exe.as_deref());
            if target != self.active_profile {
                return Some(self.commit_switch(target, reason));
            }
            self.last_reason = SwitchReason::AutoUnlocked;
        }
        None
    }

    pub fn toggle_auto_switch(&mut self, config: &IronclawConfig) -> (bool, Option<SwitchEvent>) {
        let next_enabled = !self.auto_switch_enabled || self.manual_locked;
        let event = self.set_auto_switch(config, next_enabled);
        (next_enabled, event)
    }
}

/// Public snapshot of the Ironclaw runtime, carried in `DeviceStatus`, `/health` and `get_status`.
#[derive(Debug, Clone, Serialize, Default)]
pub struct IronclawStatus {
    pub product_id: u16,
    pub model: String,
    pub connected: bool,
    pub dry_run: bool,
    pub connection: String,
    pub connection_error: Option<String>,
    pub endpoint: u8,
    pub firmware_version: Option<String>,
    pub active_profile: String,
    pub display_name: Option<String>,
    pub auto_switch: bool,
    pub manual_locked: bool,
    pub foreground_exe: Option<String>,
    pub last_switch_reason: String,
    pub recent_switches: Vec<SwitchEvent>,
    pub profile_dpi: Option<u16>,
    pub current_dpi: u16,
    pub polling_rate_hz: u16,
    pub active_key_mask: [u8; 10],
    pub battery: BatteryInfo,
    pub sync_state: SyncState,
    pub applied_verified: bool,
    pub last_verified_at_epoch_ms: Option<u64>,
    pub last_readback_at_epoch_ms: Option<u64>,
    pub observed_device_mode: Option<String>,
    pub observed_dpi_x: Option<u16>,
    pub observed_dpi_y: Option<u16>,
    pub mode_loss_count: u64,
    pub last_mode_loss_at_epoch_ms: Option<u64>,
    pub last_mode_loss_reason: Option<String>,
    pub reapply_error: Option<String>,
}

/// A host profile as listed by MCP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IronclawProfileSummary {
    pub id: String,
    pub display_name: Option<String>,
    pub dpi: u16,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IronclawDpiChange {
    pub profile: String,
    pub previous_dpi: u16,
    pub dpi: u16,
    pub applied_immediately: bool,
    pub applied_verified: bool,
    pub sync_state: String,
}

fn readback_matches(rb: &HardwareReadback, expected_dpi: u16) -> bool {
    rb.device_mode == Some(DeviceMode::Software) && rb.dpi_x == Some(expected_dpi) && rb.dpi_y == Some(expected_dpi)
}

fn format_readback_summary(rb: &HardwareReadback) -> String {
    let mode = rb.device_mode.map(|m| m.as_str()).unwrap_or("unknown");
    let dx = rb.dpi_x.map(|v| v.to_string()).unwrap_or_else(|| "none".into());
    let dy = rb.dpi_y.map(|v| v.to_string()).unwrap_or_else(|| "none".into());
    format!("mode={mode} dpi={dx}/{dy}")
}

pub struct IronclawEngine {
    config: Arc<Mutex<IronclawConfig>>,
    backend: Box<dyn IronclawBackend>,
    switcher: ProfileSwitcher,
    mode_watch: ModeWatchStatus,
    consecutive_reapply_failures: u32,
    status: Arc<Mutex<IronclawStatus>>,
    last_verify: Option<Instant>,
    last_heartbeat: Option<Instant>,
    last_battery: Option<Instant>,
    heartbeat_failures: u32,
    force_verify: bool,
}

impl IronclawEngine {
    pub fn new(backend: Box<dyn IronclawBackend>, config: Arc<Mutex<IronclawConfig>>) -> Self {
        let cfg = config.lock_recover().clone();
        let switcher = ProfileSwitcher::new(&cfg);
        let mode_watch = ModeWatchStatus::for_backend(backend.connection_kind());
        let engine = Self {
            config,
            backend,
            switcher,
            mode_watch,
            consecutive_reapply_failures: 0,
            status: Arc::new(Mutex::new(IronclawStatus::default())),
            last_verify: None,
            last_heartbeat: None,
            last_battery: None,
            heartbeat_failures: 0,
            force_verify: false,
        };
        engine.publish();
        engine
    }

    pub fn status_handle(&self) -> Arc<Mutex<IronclawStatus>> {
        Arc::clone(&self.status)
    }

    pub fn config_handle(&self) -> Arc<Mutex<IronclawConfig>> {
        Arc::clone(&self.config)
    }

    pub fn status(&self) -> IronclawStatus {
        self.status.lock_recover().clone()
    }

    pub fn mode_watch(&self) -> ModeWatchStatus {
        self.mode_watch.clone()
    }

    pub fn active_profile(&self) -> String {
        self.switcher.active_profile().to_string()
    }

    pub fn profiles(&self) -> Vec<IronclawProfileSummary> {
        let cfg = self.config.lock_recover().clone();
        let active = self.switcher.active_profile().to_string();
        cfg.profiles
            .iter()
            .map(|(id, profile)| IronclawProfileSummary {
                id: id.clone(),
                display_name: profile.display_name.clone(),
                dpi: profile.dpi,
                active: *id == active,
            })
            .collect()
    }

    pub fn publish(&self) {
        let cfg = self.config.lock_recover().clone();
        let active = self.switcher.active_profile().to_string();
        let display_name = cfg.profiles.get(&active).and_then(|profile| profile.display_name.clone());
        let profile_dpi = cfg.profiles.get(&active).map(|profile| profile.dpi);
        let status = IronclawStatus {
            product_id: crate::ironclaw::bragi::IRONCLAW_SE_PID,
            model: IRONCLAW_NAME.to_string(),
            connected: self.backend.is_live_connected(),
            dry_run: self.backend.is_dry_run(),
            connection: self.backend.connection_kind().as_str().to_string(),
            connection_error: self.backend.connection_error().map(str::to_string),
            endpoint: self.backend.endpoint(),
            firmware_version: self.backend.firmware_version(),
            active_profile: active,
            display_name,
            auto_switch: self.switcher.auto_switch_enabled(),
            manual_locked: self.switcher.is_manual_locked(),
            foreground_exe: self.switcher.current_foreground_exe().map(str::to_string),
            last_switch_reason: self.switcher.last_reason().to_string(),
            recent_switches: self.switcher.history().to_vec(),
            profile_dpi,
            current_dpi: self.backend.current_dpi(),
            polling_rate_hz: self.backend.current_polling_rate_hz(),
            active_key_mask: self.backend.current_key_mask(),
            battery: self.backend.cached_battery(),
            sync_state: self.mode_watch.sync_state,
            applied_verified: self.mode_watch.applied_verified,
            last_verified_at_epoch_ms: self.mode_watch.last_verified_at_epoch_ms,
            last_readback_at_epoch_ms: self.mode_watch.last_readback_at_epoch_ms,
            observed_device_mode: self.mode_watch.observed_device_mode.clone(),
            observed_dpi_x: self.mode_watch.observed_dpi_x,
            observed_dpi_y: self.mode_watch.observed_dpi_y,
            mode_loss_count: self.mode_watch.mode_loss_count,
            last_mode_loss_at_epoch_ms: self.mode_watch.last_mode_loss_at_epoch_ms,
            last_mode_loss_reason: self.mode_watch.last_mode_loss_reason.clone(),
            reapply_error: self.mode_watch.reapply_error.clone(),
        };
        *self.status.lock_recover() = status;
    }

    /// Called when a live device is opened: enter Software Mode and apply the active profile, or
    /// report why that failed. In read-only mode nothing is written; the state stays unverified
    /// while observed values, if readable, are shown honestly.
    pub fn start_session(&mut self) {
        let now = Instant::now();
        let live = self.backend.is_live_connected();
        if live && !crate::writes::read_only() {
            let result = self.backend.ensure_software_mode().and_then(|()| self.apply_active_profile_raw().map(|_| ()));
            match result {
                Ok(()) => {
                    self.verify_and_maintain_hardware_state();
                }
                Err(error) => {
                    log::error!("Ironclaw: initial Software Mode/profile apply failed: {error}");
                    self.mode_watch.sync_state = SyncState::ReapplyFailed;
                    self.mode_watch.applied_verified = false;
                    self.mode_watch.reapply_error = Some(error);
                    self.mode_watch.last_readback_at_epoch_ms = Some(now_epoch_ms());
                }
            }
        } else if live {
            self.mode_watch.sync_state = SyncState::Unverified;
            self.mode_watch.applied_verified = false;
            if let Ok(readback) = self.backend.read_hardware_state() {
                self.mode_watch.observed_device_mode = readback.device_mode.map(|m| m.as_str().to_string());
                self.mode_watch.observed_dpi_x = readback.dpi_x;
                self.mode_watch.observed_dpi_y = readback.dpi_y;
                self.mode_watch.last_readback_at_epoch_ms = Some(now_epoch_ms());
            }
        }
        let battery = self.backend.cached_battery();
        self.report_battery(&battery);
        self.last_verify = Some(now);
        self.last_heartbeat = Some(now);
        self.last_battery = Some(now);
        self.publish();
    }

    fn report_battery(&self, battery: &BatteryInfo) {
        let reading = battery.level_percent.map(|percent| {
            let charging = battery.charge_status == "charging";
            let full = battery.charge_status == "full";
            (percent, charging, full)
        });
        crate::battery::report(IRONCLAW_BATTERY_ID, IRONCLAW_NAME, reading);
    }

    fn expected_active_dpi(&self) -> u16 {
        let cfg = self.config.lock_recover().clone();
        cfg.profiles
            .get(self.switcher.active_profile())
            .map(|profile| profile.dpi)
            .unwrap_or_else(|| self.backend.current_dpi())
    }

    fn apply_active_profile_raw(&mut self) -> Result<u16, String> {
        let profile_name = self.switcher.active_profile().to_string();
        let cfg = self.config.lock_recover().clone();
        let profile = cfg
            .profiles
            .get(&profile_name)
            .ok_or_else(|| format!("active Ironclaw profile '{profile_name}' not found"))?;
        let dpi = profile.dpi;
        let polling = cfg.effective_polling_rate(&profile_name)?;
        let key_mask = cfg.effective_key_mask(&profile_name)?;
        let actions = cfg.effective_button_actions(&profile_name)?;
        self.backend.apply_profile(&profile_name, dpi, polling, key_mask, actions)?;
        Ok(dpi)
    }

    pub fn apply_active_profile(&mut self) -> Result<(), String> {
        if let Err(error) = self.apply_active_profile_raw() {
            if self.backend.is_live_connected() {
                self.mode_watch.applied_verified = false;
                self.mode_watch.sync_state = SyncState::ReapplyFailed;
                self.mode_watch.reapply_error = Some(error.clone());
            }
            self.publish();
            return Err(error);
        }
        if self.backend.is_live_connected() {
            self.verify_and_maintain_hardware_state();
        } else {
            self.publish();
        }
        Ok(())
    }

    /// Reads the actual mode and DPI, detects a drop out of Software Mode or a DPI mismatch,
    /// logs it, automatically re-applies Software Mode + the active profile, and reads back again
    /// before reporting `verified`. Mirrors the switcher's `verify_and_maintain_hardware_state`.
    pub fn verify_and_maintain_hardware_state(&mut self) -> ModeWatchStatus {
        let connection = self.backend.connection_kind();
        if connection == ConnectionKind::Disconnected {
            self.mode_watch.sync_state = SyncState::Disconnected;
            self.mode_watch.applied_verified = false;
            self.publish();
            return self.mode_watch.clone();
        }
        if self.backend.is_dry_run() {
            self.mode_watch.sync_state = SyncState::DryRun;
            self.mode_watch.applied_verified = false;
            self.publish();
            return self.mode_watch.clone();
        }

        let active_profile = self.switcher.active_profile().to_string();
        let expected_dpi = self.expected_active_dpi();
        let prev_state = self.mode_watch.sync_state;
        let prev_verified_at = self.mode_watch.last_verified_at_epoch_ms;
        let now = now_epoch_ms();

        let readback_res = self.backend.read_hardware_state();
        self.mode_watch.last_readback_at_epoch_ms = Some(now);

        match readback_res {
            Ok(readback) if readback_matches(&readback, expected_dpi) => {
                self.mode_watch.observed_device_mode = readback.device_mode.map(|m| m.as_str().to_string());
                self.mode_watch.observed_dpi_x = readback.dpi_x;
                self.mode_watch.observed_dpi_y = readback.dpi_y;
                self.mode_watch.sync_state = SyncState::Verified;
                self.mode_watch.applied_verified = true;
                self.mode_watch.last_verified_at_epoch_ms = Some(now);
                self.mode_watch.reapply_error = None;
                self.consecutive_reapply_failures = 0;
                if prev_state != SyncState::Verified {
                    if prev_state == SyncState::Unverified {
                        log::info!(
                            "Ironclaw hardware state verified: profile={active_profile} mode=software dpi={expected_dpi}/{expected_dpi}"
                        );
                    } else {
                        log::info!(
                            "Ironclaw hardware state recovered to verified (prev_state={}): profile={active_profile} mode=software dpi={expected_dpi}/{expected_dpi}",
                            prev_state.as_str()
                        );
                    }
                }
                self.publish();
                return self.mode_watch.clone();
            }
            Ok(readback) => {
                self.mode_watch.observed_device_mode = readback.device_mode.map(|m| m.as_str().to_string());
                self.mode_watch.observed_dpi_x = readback.dpi_x;
                self.mode_watch.observed_dpi_y = readback.dpi_y;
                let reason = format!(
                    "hardware state drift: observed {}, expected mode=software dpi={expected_dpi}/{expected_dpi}",
                    format_readback_summary(&readback)
                );
                self.handle_mode_loss_and_reapply(
                    &active_profile,
                    expected_dpi,
                    prev_state,
                    prev_verified_at,
                    now,
                    reason,
                );
            }
            Err(read_error) => {
                self.mode_watch.observed_device_mode = None;
                self.mode_watch.observed_dpi_x = None;
                self.mode_watch.observed_dpi_y = None;
                let reason = format!("hardware readback failed: {read_error}");
                self.handle_mode_loss_and_reapply(
                    &active_profile,
                    expected_dpi,
                    prev_state,
                    prev_verified_at,
                    now,
                    reason,
                );
            }
        }
        self.publish();
        self.mode_watch.clone()
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_mode_loss_and_reapply(
        &mut self,
        active_profile: &str,
        expected_dpi: u16,
        prev_state: SyncState,
        prev_verified_at: Option<u64>,
        detected_at_ms: u64,
        reason: String,
    ) {
        let is_new_loss = matches!(prev_state, SyncState::Verified | SyncState::Unverified);
        if is_new_loss {
            self.mode_watch.mode_loss_count = self.mode_watch.mode_loss_count.saturating_add(1);
            self.mode_watch.last_mode_loss_at_epoch_ms = Some(detected_at_ms);
            self.mode_watch.last_mode_loss_reason = Some(reason.clone());
        } else if self.mode_watch.last_mode_loss_reason.as_deref() != Some(reason.as_str()) {
            self.mode_watch.last_mode_loss_at_epoch_ms = Some(detected_at_ms);
            self.mode_watch.last_mode_loss_reason = Some(reason.clone());
        }

        self.mode_watch.sync_state = SyncState::ModeLost;
        self.mode_watch.applied_verified = false;

        let should_log = is_new_loss
            || self.consecutive_reapply_failures < 3
            || self.consecutive_reapply_failures.is_multiple_of(12);
        if should_log {
            log::warn!(
                "Ironclaw mode/DPI drift detected (profile={active_profile}, prev_state={}, prev_verified_at={prev_verified_at:?}, loss_count={}): {reason}. Attempting Software Mode + profile re-apply...",
                prev_state.as_str(),
                self.mode_watch.mode_loss_count
            );
        }

        self.mode_watch.sync_state = SyncState::Reapplying;
        self.publish();

        let reapply_res =
            self.backend.ensure_software_mode().and_then(|()| self.apply_active_profile_raw().map(|_| ()));
        match reapply_res {
            Ok(()) => {
                let verify_now = now_epoch_ms();
                let post_rb = self.backend.read_hardware_state();
                self.mode_watch.last_readback_at_epoch_ms = Some(verify_now);
                match post_rb {
                    Ok(readback) if readback_matches(&readback, expected_dpi) => {
                        self.mode_watch.observed_device_mode = readback.device_mode.map(|m| m.as_str().to_string());
                        self.mode_watch.observed_dpi_x = readback.dpi_x;
                        self.mode_watch.observed_dpi_y = readback.dpi_y;
                        self.mode_watch.sync_state = SyncState::Verified;
                        self.mode_watch.applied_verified = true;
                        self.mode_watch.last_verified_at_epoch_ms = Some(verify_now);
                        self.mode_watch.reapply_error = None;
                        self.consecutive_reapply_failures = 0;
                        log::info!(
                            "Ironclaw mode/DPI auto-reapply SUCCEEDED and verified: profile={active_profile} mode=software dpi={expected_dpi}/{expected_dpi} (loss_count={})",
                            self.mode_watch.mode_loss_count
                        );
                    }
                    Ok(readback) => {
                        self.mode_watch.observed_device_mode = readback.device_mode.map(|m| m.as_str().to_string());
                        self.mode_watch.observed_dpi_x = readback.dpi_x;
                        self.mode_watch.observed_dpi_y = readback.dpi_y;
                        let error = format!(
                            "post-reapply verification mismatch: observed {}, expected mode=software dpi={expected_dpi}/{expected_dpi}",
                            format_readback_summary(&readback)
                        );
                        self.mode_watch.sync_state = SyncState::ReapplyFailed;
                        self.mode_watch.applied_verified = false;
                        self.mode_watch.reapply_error = Some(error.clone());
                        self.consecutive_reapply_failures = self.consecutive_reapply_failures.saturating_add(1);
                        if should_log {
                            log::error!(
                                "Ironclaw mode/DPI auto-reapply FAILED verification (profile={active_profile}, consecutive_failures={}): {error}",
                                self.consecutive_reapply_failures
                            );
                        }
                    }
                    Err(read_error) => {
                        self.mode_watch.observed_device_mode = None;
                        self.mode_watch.observed_dpi_x = None;
                        self.mode_watch.observed_dpi_y = None;
                        let error = format!("post-reapply readback failed: {read_error}");
                        self.mode_watch.sync_state = SyncState::ReapplyFailed;
                        self.mode_watch.applied_verified = false;
                        self.mode_watch.reapply_error = Some(error.clone());
                        self.consecutive_reapply_failures = self.consecutive_reapply_failures.saturating_add(1);
                        if should_log {
                            log::error!(
                                "Ironclaw mode/DPI auto-reapply FAILED post-readback (profile={active_profile}, consecutive_failures={}): {error}",
                                self.consecutive_reapply_failures
                            );
                        }
                    }
                }
            }
            Err(apply_error) => {
                self.mode_watch.sync_state = SyncState::ReapplyFailed;
                self.mode_watch.applied_verified = false;
                self.mode_watch.reapply_error = Some(apply_error.clone());
                self.consecutive_reapply_failures = self.consecutive_reapply_failures.saturating_add(1);
                if should_log {
                    log::error!(
                        "Ironclaw mode/DPI auto-reapply FAILED (profile={active_profile}, consecutive_failures={}): {apply_error}",
                        self.consecutive_reapply_failures
                    );
                }
            }
        }
        self.publish();
    }

    pub fn on_foreground_change(&mut self, exe: Option<&str>) -> Result<Option<SwitchEvent>, String> {
        let cfg = self.config.lock_recover().clone();
        let event = self.switcher.on_foreground_change(&cfg, exe, Instant::now());
        self.publish();
        if let Some(event) = event {
            log::info!("Ironclaw profile switched: {} -> {} ({})", event.from_profile, event.to_profile, event.reason);
            self.apply_active_profile()?;
            return Ok(Some(event));
        }
        Ok(None)
    }

    pub fn manual_switch(
        &mut self,
        profile: &str,
        lock: bool,
        reason: SwitchReason,
    ) -> Result<Option<SwitchEvent>, String> {
        if self.backend.connection_kind() == ConnectionKind::Disconnected {
            return Err(format!(
                "Ironclaw device not connected: {}",
                self.backend.connection_error().unwrap_or("unknown")
            ));
        }
        let cfg = self.config.lock_recover().clone();
        let event = self.switcher.manual_switch(&cfg, profile, lock, reason)?;
        self.apply_active_profile()?;
        Ok(event)
    }

    pub fn set_auto_switch(&mut self, enabled: bool) -> Result<Option<SwitchEvent>, String> {
        let cfg = self.config.lock_recover().clone();
        let event = self.switcher.set_auto_switch(&cfg, enabled);
        if event.is_some() {
            self.apply_active_profile()?;
        } else {
            self.publish();
        }
        Ok(event)
    }

    /// Runtime DPI change for a host profile. The in-memory config is updated; with `persist`
    /// handled by the caller (not wired to config.json in this phase), only the active profile is
    /// sent to the mouse and verified right away.
    pub fn set_dpi(&mut self, dpi: u16, profile_opt: Option<&str>) -> Result<IronclawDpiChange, String> {
        if !(DPI_MIN..=DPI_MAX).contains(&dpi) {
            return Err(format!("DPI {dpi} is out of valid range ({DPI_MIN}..={DPI_MAX})"));
        }
        let target = profile_opt.map(str::to_string).unwrap_or_else(|| self.switcher.active_profile().to_string());
        let is_active = target == self.switcher.active_profile();
        let previous_dpi = {
            let Some(profile) = self.config.lock_recover().profiles.get(&target).cloned() else {
                return Err(format!("unknown Ironclaw profile '{target}'"));
            };
            let previous = profile.dpi;
            self.config.lock_recover().profiles.get_mut(&target).unwrap().dpi = dpi;
            previous
        };
        if is_active {
            if let Err(error) = self.backend.set_dpi(dpi) {
                if let Some(profile) = self.config.lock_recover().profiles.get_mut(&target) {
                    profile.dpi = previous_dpi;
                }
                if self.backend.is_live_connected() {
                    self.mode_watch.applied_verified = false;
                    self.mode_watch.sync_state = SyncState::ReapplyFailed;
                    self.mode_watch.reapply_error = Some(error.clone());
                }
                self.publish();
                return Err(error);
            }
            if self.backend.is_live_connected() {
                self.verify_and_maintain_hardware_state();
            } else {
                self.publish();
            }
        } else {
            self.publish();
        }
        Ok(IronclawDpiChange {
            profile: target,
            previous_dpi,
            dpi,
            applied_immediately: is_active,
            applied_verified: self.mode_watch.applied_verified,
            sync_state: self.mode_watch.sync_state.as_str().to_string(),
        })
    }

    pub fn read_battery(&mut self, refresh: bool) -> Result<BatteryInfo, String> {
        let info = self.backend.read_battery(refresh)?;
        self.report_battery(&info);
        self.publish();
        Ok(info)
    }

    /// Gives the mouse back to Hardware Mode and releases held keys; used on quit and before
    /// read-only mode goes on. The worker stays alive for a later [`Self::resume_session`].
    pub fn shutdown_to_hardware(&mut self) -> Result<(), String> {
        let result = self.backend.shutdown_to_hardware_mode();
        // The mouse was handed back, so the next readback has not confirmed Software Mode. Do not
        // keep showing the last verified state as if MonoHub were still driving the mouse.
        self.mode_watch.sync_state = SyncState::Unverified;
        self.mode_watch.applied_verified = false;
        self.mode_watch.observed_device_mode = None;
        self.mode_watch.observed_dpi_x = None;
        self.mode_watch.observed_dpi_y = None;
        self.publish();
        result
    }

    pub fn resume_session(&mut self) {
        self.force_verify = false;
        self.heartbeat_failures = 0;
        self.last_verify = None;
        self.last_heartbeat = None;
        self.last_battery = None;
        self.start_session();
    }

    /// The device-thread tick. Reads back at the mode-verify interval, sends heartbeats at the
    /// heartbeat interval, polls the battery at its interval, and commits debounced profile
    /// transitions. Returns the time until the next thing to do.
    pub fn tick_at(&mut self, now: Instant) -> Duration {
        let cfg = self.config.lock_recover().clone();
        let verify_every = Duration::from_secs(cfg.mode_verify_interval_secs.clamp(1, 300));
        let heartbeat_every = Duration::from_secs(cfg.heartbeat_interval_secs.clamp(2, 60));
        let battery_every = Duration::from_secs(cfg.battery_poll_interval_secs.max(5));
        let live = self.backend.is_live_connected();
        let dry = self.backend.is_dry_run();

        if live && !dry {
            if let Some(event) = self.switcher.poll_debounce(&cfg, now) {
                log::info!(
                    "Ironclaw profile switched: {} -> {} ({})",
                    event.from_profile,
                    event.to_profile,
                    event.reason
                );
                if let Err(error) = self.apply_active_profile() {
                    log::warn!("Ironclaw: profile apply failed: {error}");
                }
                self.last_verify = Some(now);
            }
            let reverify = self.backend.take_reverify_request() || self.force_verify;
            let verify_due =
                reverify || self.last_verify.is_none_or(|at| now.saturating_duration_since(at) >= verify_every);
            if verify_due {
                self.force_verify = false;
                self.verify_and_maintain_hardware_state();
                self.last_verify = Some(now);
            }
            if self.last_heartbeat.is_none_or(|at| now.saturating_duration_since(at) >= heartbeat_every) {
                self.last_heartbeat = Some(now);
                match self.backend.heartbeat() {
                    Ok(()) => {
                        if self.heartbeat_failures > 0 {
                            log::info!(
                                "Ironclaw: heartbeat recovered after {} consecutive failure(s); verifying hardware state",
                                self.heartbeat_failures
                            );
                            self.heartbeat_failures = 0;
                            self.force_verify = true;
                        }
                    }
                    Err(error) => {
                        self.heartbeat_failures = self.heartbeat_failures.saturating_add(1);
                        if matches!(self.heartbeat_failures, 1 | 3 | 10) || self.heartbeat_failures.is_multiple_of(30) {
                            log::warn!("Ironclaw: heartbeat failed (consecutive={}): {error}", self.heartbeat_failures);
                        }
                        if self.heartbeat_failures == 1 {
                            self.force_verify = true;
                        }
                    }
                }
            }
            if self.last_battery.is_none_or(|at| now.saturating_duration_since(at) >= battery_every) {
                self.last_battery = Some(now);
                if let Ok(info) = self.backend.read_battery(true) {
                    self.report_battery(&info);
                }
            }
        } else if dry && let Some(event) = self.switcher.poll_debounce(&cfg, now) {
            log::info!(
                "Ironclaw (dry-run) profile switched: {} -> {} ({})",
                event.from_profile,
                event.to_profile,
                event.reason
            );
            let _ = self.apply_active_profile();
        }

        self.publish();

        let mut wait = Duration::from_secs(60);
        if live && !dry {
            let remaining = |last: Option<Instant>, every: Duration| {
                last.map(|at| every.saturating_sub(now.saturating_duration_since(at))).unwrap_or(Duration::ZERO)
            };
            wait = wait.min(remaining(self.last_verify, verify_every));
            wait = wait.min(remaining(self.last_heartbeat, heartbeat_every));
            wait = wait.min(remaining(self.last_battery, battery_every));
        }
        if let Some(pending) = self.switcher.pending_remaining(&cfg, now) {
            wait = wait.min(pending);
        }
        if self.force_verify {
            wait = wait.min(Duration::from_millis(50));
        }
        wait.max(Duration::from_millis(50))
    }
}

/// The Ironclaw device-thread task. The manager owns the single `Worker<IronclawTask>`; the MCP
/// server, app rules and key maintenance all queue requests on it. Dropping the task gives the
/// mouse back to Hardware Mode and releases every held key.
pub struct IronclawTask {
    engine: IronclawEngine,
    released: bool,
}

impl IronclawTask {
    pub fn open_direct(
        dev: crate::corsair::BragiDevice,
        config: Arc<Mutex<IronclawConfig>>,
        listener: Option<Box<dyn crate::hidpp::Transport>>,
    ) -> std::result::Result<Self, String> {
        let backend = crate::ironclaw::backend::RealBragiBackend::open_direct(dev, listener)?;
        let mut engine = IronclawEngine::new(Box::new(backend), config);
        engine.start_session();
        Ok(Self { engine, released: false })
    }

    pub fn open_behind(
        dev: crate::corsair::BragiDevice,
        endpoint: u8,
        config: Arc<Mutex<IronclawConfig>>,
        listener: Option<Box<dyn crate::hidpp::Transport>>,
    ) -> std::result::Result<Self, String> {
        let backend = crate::ironclaw::backend::RealBragiBackend::open_behind(dev, endpoint, listener)?;
        let mut engine = IronclawEngine::new(Box::new(backend), config);
        engine.start_session();
        Ok(Self { engine, released: false })
    }

    pub fn status_handle(&self) -> Arc<Mutex<IronclawStatus>> {
        self.engine.status_handle()
    }

    pub fn status(&self) -> IronclawStatus {
        self.engine.status()
    }

    pub fn mode_watch(&self) -> ModeWatchStatus {
        self.engine.mode_watch()
    }

    pub fn profiles(&self) -> Vec<IronclawProfileSummary> {
        self.engine.profiles()
    }

    pub fn on_foreground_change(&mut self, exe: Option<String>) -> std::result::Result<(), String> {
        if self.released {
            return Ok(());
        }
        self.engine.on_foreground_change(exe.as_deref()).map(|_| ())
    }

    pub fn manual_switch(&mut self, profile: &str, lock: bool) -> std::result::Result<Option<SwitchEvent>, String> {
        if self.released {
            return Err("the Ironclaw was handed back to Hardware Mode".into());
        }
        self.engine.manual_switch(profile, lock, SwitchReason::ManualMcp)
    }

    pub fn set_auto_switch(&mut self, enabled: bool) -> std::result::Result<Option<SwitchEvent>, String> {
        self.engine.set_auto_switch(enabled)
    }

    pub fn set_dpi(&mut self, dpi: u16, profile: Option<&str>) -> std::result::Result<IronclawDpiChange, String> {
        if self.released {
            return Err("the Ironclaw was handed back to Hardware Mode".into());
        }
        self.engine.set_dpi(dpi, profile)
    }

    pub fn read_battery(&mut self, refresh: bool) -> std::result::Result<BatteryInfo, String> {
        self.engine.read_battery(refresh)
    }

    /// Gives the mouse back to Hardware Mode (quit, update, read-only mode). The worker stays
    /// alive; [`Self::resume`] takes the mouse again when read-only mode goes off.
    pub fn release_to_hardware_mode(&mut self) -> std::result::Result<(), String> {
        self.released = true;
        self.engine.shutdown_to_hardware()
    }

    pub fn resume(&mut self) {
        self.released = false;
        self.engine.resume_session();
    }
}

impl crate::worker::DeviceTask for IronclawTask {
    fn tick(&mut self) -> crate::error::Result<Duration> {
        if self.released {
            return Ok(Duration::from_secs(60));
        }
        Ok(self.engine.tick_at(Instant::now()))
    }
}

impl Drop for IronclawTask {
    fn drop(&mut self) {
        let _ = self.engine.shutdown_to_hardware();
        crate::battery::forget(IRONCLAW_BATTERY_ID);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, VecDeque};

    use super::*;
    use crate::ironclaw::backend::IronclawBackend;
    use crate::ironclaw::bragi::MouseButton;
    use crate::ironclaw::keys::ButtonAction;

    #[derive(Clone)]
    struct FakeBackend {
        state: Arc<Mutex<FakeState>>,
    }

    struct FakeState {
        mode: DeviceMode,
        dpi_x: u16,
        dpi_y: u16,
        polling_rate_hz: u16,
        key_mask: [u8; 10],
        battery: BatteryInfo,
        ensure_calls: u32,
        apply_calls: u32,
        heartbeat_calls: u32,
        ensure_fails: bool,
        apply_fails: bool,
        applied_profiles: Vec<String>,
        read_results: VecDeque<Result<HardwareReadback, String>>,
        reverify: bool,
    }

    impl FakeState {
        fn new(mode: DeviceMode, dpi: u16) -> Self {
            Self {
                mode,
                dpi_x: dpi,
                dpi_y: dpi,
                polling_rate_hz: 1000,
                key_mask: [1; 10],
                battery: BatteryInfo {
                    level_percent: Some(80),
                    charge_status: "discharging".into(),
                    updated_at_epoch_ms: None,
                },
                ensure_calls: 0,
                apply_calls: 0,
                heartbeat_calls: 0,
                ensure_fails: false,
                apply_fails: false,
                applied_profiles: Vec::new(),
                read_results: VecDeque::new(),
                reverify: false,
            }
        }
    }

    impl IronclawBackend for FakeBackend {
        fn connection_kind(&self) -> ConnectionKind {
            ConnectionKind::UsbDirect
        }
        fn is_dry_run(&self) -> bool {
            false
        }
        fn endpoint(&self) -> u8 {
            0x08
        }
        fn firmware_version(&self) -> Option<String> {
            Some("5.14.128".into())
        }
        fn apply_profile(
            &mut self,
            profile_name: &str,
            dpi: u16,
            polling_rate_hz: u16,
            key_mask: [u8; 10],
            _actions: BTreeMap<MouseButton, ButtonAction>,
        ) -> Result<(), String> {
            let mut state = self.state.lock().unwrap();
            state.apply_calls += 1;
            if state.apply_fails {
                return Err("apply failed".into());
            }
            state.applied_profiles.push(profile_name.to_string());
            state.dpi_x = dpi;
            state.dpi_y = dpi;
            state.polling_rate_hz = polling_rate_hz;
            state.key_mask = key_mask;
            Ok(())
        }
        fn set_dpi(&mut self, dpi: u16) -> Result<(), String> {
            let mut state = self.state.lock().unwrap();
            state.dpi_x = dpi;
            state.dpi_y = dpi;
            Ok(())
        }
        fn set_key_mask(
            &mut self,
            key_mask: [u8; 10],
            _actions: BTreeMap<MouseButton, ButtonAction>,
        ) -> Result<(), String> {
            let mut state = self.state.lock().unwrap();
            state.key_mask = key_mask;
            Ok(())
        }
        fn read_battery(&mut self, _: bool) -> Result<BatteryInfo, String> {
            Ok(self.state.lock().unwrap().battery.clone())
        }
        fn cached_battery(&self) -> BatteryInfo {
            self.state.lock().unwrap().battery.clone()
        }
        fn current_dpi(&self) -> u16 {
            self.state.lock().unwrap().dpi_x
        }
        fn current_polling_rate_hz(&self) -> u16 {
            self.state.lock().unwrap().polling_rate_hz
        }
        fn current_key_mask(&self) -> [u8; 10] {
            self.state.lock().unwrap().key_mask
        }
        fn read_hardware_state(&mut self) -> Result<HardwareReadback, String> {
            let mut state = self.state.lock().unwrap();
            if let Some(result) = state.read_results.pop_front() {
                return result;
            }
            Ok(HardwareReadback { device_mode: Some(state.mode), dpi_x: Some(state.dpi_x), dpi_y: Some(state.dpi_y) })
        }
        fn ensure_software_mode(&mut self) -> Result<(), String> {
            let mut state = self.state.lock().unwrap();
            state.ensure_calls += 1;
            if state.ensure_fails {
                return Err("ensure software mode failed".into());
            }
            state.mode = DeviceMode::Software;
            Ok(())
        }
        fn heartbeat(&mut self) -> Result<(), String> {
            self.state.lock().unwrap().heartbeat_calls += 1;
            Ok(())
        }
        fn take_reverify_request(&mut self) -> bool {
            std::mem::replace(&mut self.state.lock().unwrap().reverify, false)
        }
        fn shutdown_to_hardware_mode(&mut self) -> Result<(), String> {
            self.state.lock().unwrap().mode = DeviceMode::Hardware;
            Ok(())
        }
    }

    fn engine_with(state: &Arc<Mutex<FakeState>>, config: IronclawConfig) -> IronclawEngine {
        IronclawEngine::new(Box::new(FakeBackend { state: Arc::clone(state) }), Arc::new(Mutex::new(config)))
    }

    #[test]
    fn mode_drop_is_detected_reapplied_and_verified_again() {
        let state = Arc::new(Mutex::new(FakeState::new(DeviceMode::Hardware, 1500)));
        let mut engine = engine_with(&state, IronclawConfig::default());
        engine.start_session();
        assert_eq!(engine.mode_watch().sync_state, SyncState::Verified);
        assert_eq!(engine.mode_watch().mode_loss_count, 0);

        // The mouse falls back to Hardware Mode with its own 1500 DPI default.
        {
            let mut s = state.lock().unwrap();
            s.mode = DeviceMode::Hardware;
            s.dpi_x = 1500;
            s.dpi_y = 1500;
        }
        let watch = engine.verify_and_maintain_hardware_state();
        assert_eq!(watch.sync_state, SyncState::Verified, "re-applied and read back");
        assert!(watch.applied_verified);
        assert_eq!(watch.mode_loss_count, 1);
        assert_eq!(watch.observed_device_mode.as_deref(), Some("software"));
        assert_eq!((watch.observed_dpi_x, watch.observed_dpi_y), (Some(800), Some(800)));
        assert_eq!(watch.reapply_error, None);
        let s = state.lock().unwrap();
        assert_eq!(s.mode, DeviceMode::Software);
        assert_eq!((s.dpi_x, s.dpi_y), (800, 800));
        assert!(s.ensure_calls >= 2, "initial session + reapply");
        assert!(s.applied_profiles.iter().any(|p| p == "normal"));
    }

    #[test]
    fn a_readback_timeout_is_treated_as_a_mode_loss_and_retried() {
        let state = Arc::new(Mutex::new(FakeState::new(DeviceMode::Software, 800)));
        let mut engine = engine_with(&state, IronclawConfig::default());
        engine.start_session();
        assert_eq!(engine.mode_watch().sync_state, SyncState::Verified);

        state.lock().unwrap().read_results.push_back(Err("readback timed out".into()));
        let watch = engine.verify_and_maintain_hardware_state();
        assert_eq!(watch.sync_state, SyncState::Verified, "reapply recovered after the timeout");
        assert!(watch.applied_verified);
        assert_eq!(watch.mode_loss_count, 1);
        assert!(watch.last_mode_loss_reason.as_deref().unwrap().contains("readback timed out"));
        assert!(state.lock().unwrap().ensure_calls >= 2);
    }

    #[test]
    fn a_post_reapply_readback_failure_never_claims_verified() {
        let state = Arc::new(Mutex::new(FakeState::new(DeviceMode::Software, 800)));
        let mut engine = engine_with(&state, IronclawConfig::default());
        engine.start_session();
        assert_eq!(engine.mode_watch().sync_state, SyncState::Verified);

        {
            let mut s = state.lock().unwrap();
            s.mode = DeviceMode::Hardware;
            s.dpi_x = 1500;
            s.dpi_y = 1500;
            // First read sees the drift; the read after the reapply times out.
            s.read_results.push_back(Ok(HardwareReadback {
                device_mode: Some(DeviceMode::Hardware),
                dpi_x: Some(1500),
                dpi_y: Some(1500),
            }));
            s.read_results.push_back(Err("post-reapply readback timed out".into()));
        }
        let watch = engine.verify_and_maintain_hardware_state();
        assert_eq!(watch.sync_state, SyncState::ReapplyFailed);
        assert!(!watch.applied_verified);
        assert_eq!(watch.observed_device_mode, None);
        assert!(watch.reapply_error.as_deref().unwrap().contains("post-reapply readback failed"));
        let status = engine.status();
        assert_eq!(status.sync_state, SyncState::ReapplyFailed);
        assert!(!status.applied_verified);

        // The mouse itself was re-applied; only the confirmation timed out.
        {
            let s = state.lock().unwrap();
            assert_eq!(s.mode, DeviceMode::Software);
            assert_eq!((s.dpi_x, s.dpi_y), (800, 800));
        }
        let watch = engine.verify_and_maintain_hardware_state();
        assert_eq!(watch.sync_state, SyncState::Verified);
        assert!(watch.applied_verified);
        assert_eq!(watch.mode_loss_count, 1, "one drift, not a new loss while already failed");
    }

    #[test]
    fn a_failed_ensure_reports_reapply_failed_and_recovers_later() {
        let state = Arc::new(Mutex::new(FakeState::new(DeviceMode::Software, 800)));
        let mut engine = engine_with(&state, IronclawConfig::default());
        engine.start_session();
        {
            let mut s = state.lock().unwrap();
            s.mode = DeviceMode::Hardware;
            s.dpi_x = 1500;
            s.dpi_y = 1500;
            s.ensure_fails = true;
        }
        let watch = engine.verify_and_maintain_hardware_state();
        assert_eq!(watch.sync_state, SyncState::ReapplyFailed);
        assert!(!watch.applied_verified);
        assert_eq!(watch.observed_device_mode.as_deref(), Some("hardware"));
        assert_eq!(watch.observed_dpi_x, Some(1500));
        assert!(watch.reapply_error.as_deref().unwrap().contains("ensure software mode failed"));
        assert_eq!(engine.status().mode_loss_count, 1);

        state.lock().unwrap().ensure_fails = false;
        let watch = engine.verify_and_maintain_hardware_state();
        assert_eq!(watch.sync_state, SyncState::Verified);
        assert_eq!(watch.mode_loss_count, 1);
    }

    #[test]
    fn the_tick_loop_reads_back_at_the_configured_interval() {
        let state = Arc::new(Mutex::new(FakeState::new(DeviceMode::Software, 800)));
        let config = IronclawConfig { mode_verify_interval_secs: 2, ..IronclawConfig::default() };
        let mut engine = engine_with(&state, config);
        engine.start_session();
        {
            let mut s = state.lock().unwrap();
            s.mode = DeviceMode::Hardware;
            s.dpi_x = 1500;
            s.dpi_y = 1500;
        }
        let now = Instant::now();
        let wait = engine.tick_at(now);
        assert!(wait <= Duration::from_secs(2));
        // 3 seconds after start_session, the mode is verified again.
        engine.tick_at(now + Duration::from_secs(3));
        assert_eq!(engine.mode_watch().sync_state, SyncState::Verified);
        assert_eq!(engine.mode_watch().mode_loss_count, 1);
    }

    #[test]
    fn profile_switcher_debounces_and_falls_back_to_default() {
        let config = IronclawConfig::default();
        let mut switcher = ProfileSwitcher::new(&config);
        let t0 = Instant::now();
        assert_eq!(switcher.active_profile(), "normal");
        assert!(
            switcher
                .on_foreground_change(&config, Some(r"C:\Riot Games\League of Legends\Game\league of legends.exe"), t0)
                .is_none()
        );
        assert!(switcher.has_pending_transition());
        assert!(switcher.poll_debounce(&config, t0 + Duration::from_millis(200)).is_none());
        let switched = switcher.poll_debounce(&config, t0 + Duration::from_millis(300)).expect("lol");
        assert_eq!((switched.from_profile.as_str(), switched.to_profile.as_str()), ("normal", "lol"));
        assert!(switched.reason.starts_with("auto:"));
        assert_eq!(switcher.active_profile(), "lol");

        switcher.on_foreground_change(&config, Some("chrome.exe"), t0 + Duration::from_secs(1));
        let back = switcher.poll_debounce(&config, t0 + Duration::from_secs(2)).expect("normal");
        assert_eq!(back.to_profile, "normal");
        assert!(back.reason.starts_with("fallback:default"));
    }

    #[test]
    fn transient_system_windows_do_not_drop_the_lol_profile() {
        let config = IronclawConfig::default();
        let mut switcher = ProfileSwitcher::new(&config);
        let t0 = Instant::now();
        switcher.on_foreground_change(&config, Some("League of Legends.exe"), t0);
        switcher.poll_debounce(&config, t0 + Duration::from_millis(300)).unwrap();
        assert_eq!(switcher.active_profile(), "lol");
        for process in ["StartMenuExperienceHost.exe", "SearchHost.exe", "ShellExperienceHost.exe", "LockApp.exe"] {
            assert!(switcher.on_foreground_change(&config, Some(process), t0 + Duration::from_millis(400)).is_none());
            assert!(switcher.poll_debounce(&config, t0 + Duration::from_millis(1500)).is_none());
            assert_eq!(switcher.active_profile(), "lol");
        }
    }

    #[test]
    fn manual_lock_prevents_auto_override_until_unlocked() {
        let config = IronclawConfig::default();
        let mut switcher = ProfileSwitcher::new(&config);
        let t0 = Instant::now();
        let event = switcher.manual_switch(&config, "lol", true, SwitchReason::ManualHotkey).unwrap().unwrap();
        assert_eq!(event.to_profile, "lol");
        assert!(switcher.is_manual_locked());
        switcher.on_foreground_change(&config, Some("notepad.exe"), t0);
        assert!(switcher.poll_debounce(&config, t0 + Duration::from_secs(5)).is_none());
        assert_eq!(switcher.active_profile(), "lol");
        let unlocked = switcher.set_auto_switch(&config, true).expect("re-evaluates");
        assert!(!switcher.is_manual_locked());
        assert_eq!(unlocked.to_profile, "normal");
    }

    #[test]
    fn a_short_alt_tab_does_not_switch() {
        let config = IronclawConfig::default();
        let mut switcher = ProfileSwitcher::new(&config);
        let t0 = Instant::now();
        switcher.on_foreground_change(&config, Some("League of Legends.exe"), t0);
        switcher.poll_debounce(&config, t0 + Duration::from_millis(300)).unwrap();
        switcher.on_foreground_change(&config, Some("Discord.exe"), t0 + Duration::from_millis(500));
        assert!(switcher.poll_debounce(&config, t0 + Duration::from_millis(650)).is_none());
        assert_eq!(switcher.active_profile(), "lol");
        switcher.on_foreground_change(&config, Some("League of Legends.exe"), t0 + Duration::from_millis(680));
        assert!(!switcher.has_pending_transition());
        assert_eq!(switcher.active_profile(), "lol");
    }

    #[test]
    fn the_engine_applies_the_lol_profile_forward_key_mask() {
        let state = Arc::new(Mutex::new(FakeState::new(DeviceMode::Software, 800)));
        let mut engine = engine_with(&state, IronclawConfig::default());
        engine.start_session();
        let event = engine.manual_switch("lol", false, SwitchReason::ManualMcp).unwrap().unwrap();
        assert_eq!(event.to_profile, "lol");
        let status = engine.status();
        assert_eq!(status.active_profile, "lol");
        assert_eq!(status.sync_state, SyncState::Verified);
        assert_eq!(status.active_key_mask[3], 0, "Forward is suppressed for the host");
        assert_eq!(status.active_key_mask[0], 1, "Left is never suppressed");
        let s = state.lock().unwrap();
        assert_eq!(s.applied_profiles.last().map(String::as_str), Some("lol"));
        assert_eq!((s.dpi_x, s.dpi_y), (800, 800));
    }

    #[test]
    fn dpi_change_updates_only_the_active_profile_at_runtime() {
        let state = Arc::new(Mutex::new(FakeState::new(DeviceMode::Software, 800)));
        let mut engine = engine_with(&state, IronclawConfig::default());
        engine.start_session();
        let change = engine.set_dpi(1600, None).unwrap();
        assert_eq!(change.profile, "normal");
        assert_eq!(change.previous_dpi, 800);
        assert!(change.applied_immediately);
        assert!(change.applied_verified);
        assert_eq!(state.lock().unwrap().dpi_x, 1600);
        let inactive = engine.set_dpi(1200, Some("lol")).unwrap();
        assert_eq!((inactive.profile.as_str(), inactive.applied_immediately), ("lol", false));
        assert_eq!(state.lock().unwrap().dpi_x, 1600, "inactive profile not applied to the mouse");
    }
}
