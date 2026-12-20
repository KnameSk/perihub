//! Ironclaw device backend: state types ported from the switcher's `src/device.rs`, and the live
//! Bragi backend built on PeriHub's [`crate::corsair::BragiDevice`].
//!
//! The live backend never opens HID itself. It receives a `BragiDevice` that the manager's device
//! thread already owns, so the MCP server, the window, the app rules and mode maintenance all
//! share one serialized connection. The Interface 2 notification listener (when the platform
//! exposes that collection) receives its own input handle from the manager, on a thread owned by
//! this backend, and is stopped and joined when the device is given back.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::corsair::BragiDevice;
use crate::hidpp::Transport;
use crate::ironclaw::bragi::{
    self, BatteryChargeStatus, ButtonMask, DeviceMode, Interface2Event, MouseButton, PACKET_SIZE,
};
use crate::ironclaw::keys::{ButtonAction, KeySender, KeyState, SystemKeySender};
use crate::ironclaw::now_epoch_ms;
use crate::sync::LockExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionKind {
    UsbDirect,
    SlipstreamWireless,
    DryRun,
    Disconnected,
}

impl ConnectionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ConnectionKind::UsbDirect => "usb_direct",
            ConnectionKind::SlipstreamWireless => "slipstream_wireless",
            ConnectionKind::DryRun => "dry_run",
            ConnectionKind::Disconnected => "disconnected",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatteryInfo {
    pub level_percent: Option<u8>,
    pub charge_status: String,
    pub updated_at_epoch_ms: Option<u64>,
}

impl Default for BatteryInfo {
    fn default() -> Self {
        Self { level_percent: None, charge_status: "unknown".to_string(), updated_at_epoch_ms: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareReadback {
    pub device_mode: Option<DeviceMode>,
    pub dpi_x: Option<u16>,
    pub dpi_y: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    Verified,
    #[default]
    Unverified,
    ModeLost,
    Reapplying,
    ReapplyFailed,
    Disconnected,
    DryRun,
}

impl SyncState {
    pub fn as_str(self) -> &'static str {
        match self {
            SyncState::Verified => "verified",
            SyncState::Unverified => "unverified",
            SyncState::ModeLost => "mode_lost",
            SyncState::Reapplying => "reapplying",
            SyncState::ReapplyFailed => "reapply_failed",
            SyncState::Disconnected => "disconnected",
            SyncState::DryRun => "dry_run",
        }
    }
}

/// State the switcher's fix 3 reports through MCP and the tray: verified only after a successful
/// readback, with the observed mode/DPI and every mode loss counted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeWatchStatus {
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

impl ModeWatchStatus {
    pub fn for_backend(kind: ConnectionKind) -> Self {
        let sync_state = match kind {
            ConnectionKind::Disconnected => SyncState::Disconnected,
            ConnectionKind::DryRun => SyncState::DryRun,
            ConnectionKind::UsbDirect | ConnectionKind::SlipstreamWireless => SyncState::Unverified,
        };
        Self {
            sync_state,
            applied_verified: false,
            last_verified_at_epoch_ms: None,
            last_readback_at_epoch_ms: None,
            observed_device_mode: None,
            observed_dpi_x: None,
            observed_dpi_y: None,
            mode_loss_count: 0,
            last_mode_loss_at_epoch_ms: None,
            last_mode_loss_reason: None,
            reapply_error: None,
        }
    }
}

/// What the Ironclaw engine needs from a device. The same shape as the switcher's `MouseBackend`,
/// minus the probe report that belongs to the standalone diagnostic mode. Every write is verified
/// by the engine through [`Self::read_hardware_state`].
pub trait IronclawBackend: Send {
    fn connection_kind(&self) -> ConnectionKind;
    fn is_dry_run(&self) -> bool;
    fn is_live_connected(&self) -> bool {
        matches!(self.connection_kind(), ConnectionKind::UsbDirect | ConnectionKind::SlipstreamWireless)
    }
    fn connection_error(&self) -> Option<&str> {
        None
    }
    fn endpoint(&self) -> u8;
    fn firmware_version(&self) -> Option<String>;
    fn apply_profile(
        &mut self,
        profile_name: &str,
        dpi: u16,
        polling_rate_hz: u16,
        key_mask: [u8; 10],
        actions: BTreeMap<MouseButton, ButtonAction>,
    ) -> Result<(), String>;
    fn set_dpi(&mut self, dpi: u16) -> Result<(), String>;
    fn set_key_mask(&mut self, key_mask: [u8; 10], actions: BTreeMap<MouseButton, ButtonAction>) -> Result<(), String>;
    fn read_battery(&mut self, force_refresh: bool) -> Result<BatteryInfo, String>;
    fn cached_battery(&self) -> BatteryInfo;
    fn current_dpi(&self) -> u16;
    fn current_polling_rate_hz(&self) -> u16;
    fn current_key_mask(&self) -> [u8; 10];
    fn read_hardware_state(&mut self) -> Result<HardwareReadback, String>;
    fn ensure_software_mode(&mut self) -> Result<(), String>;
    fn heartbeat(&mut self) -> Result<(), String>;
    /// True when the Interface 2 listener saw a Slipstream reconnect/offline or a heartbeat
    /// failure since the last check: the engine verifies the mode right away.
    fn take_reverify_request(&mut self) -> bool {
        false
    }
    fn shutdown_to_hardware_mode(&mut self) -> Result<(), String>;
}

fn cmd(dev: &mut BragiDevice, packet: &[u8; PACKET_SIZE]) -> Result<[u8; PACKET_SIZE], String> {
    let reply = dev.ironclaw_exchange(packet).map_err(|e| e.to_string())?;
    if reply.len() < 7 {
        return Err("short Bragi reply".into());
    }
    let mut out = [0u8; PACKET_SIZE];
    let n = reply.len().min(PACKET_SIZE);
    out[..n].copy_from_slice(&reply[..n]);
    Ok(out)
}

fn read_hardware_state_raw(dev: &mut BragiDevice, endpoint: u8) -> Result<HardwareReadback, String> {
    let mode_reply = cmd(dev, &bragi::build_get_mode(endpoint))
        .map_err(|e| format!("PROP_MODE read failed on ep 0x{endpoint:02x}: {e}"))?;
    let device_mode = bragi::parse_device_mode(&mode_reply)
        .map_err(|e| format!("PROP_MODE parse failed on ep 0x{endpoint:02x}: {e}"))?;
    let dpi_x_reply = cmd(dev, &bragi::build_get_dpi_x(endpoint))
        .map_err(|e| format!("PROP_DPI_X read failed on ep 0x{endpoint:02x}: {e}"))?;
    let dpi_x =
        bragi::parse_dpi(&dpi_x_reply).map_err(|e| format!("PROP_DPI_X parse failed on ep 0x{endpoint:02x}: {e}"))?;
    let dpi_y_reply = cmd(dev, &bragi::build_get_dpi_y(endpoint))
        .map_err(|e| format!("PROP_DPI_Y read failed on ep 0x{endpoint:02x}: {e}"))?;
    let dpi_y =
        bragi::parse_dpi(&dpi_y_reply).map_err(|e| format!("PROP_DPI_Y parse failed on ep 0x{endpoint:02x}: {e}"))?;
    Ok(HardwareReadback { device_mode: Some(device_mode), dpi_x: Some(dpi_x), dpi_y: Some(dpi_y) })
}

fn read_battery_raw(dev: &mut BragiDevice, endpoint: u8) -> Result<BatteryInfo, String> {
    let level_reply = cmd(dev, &bragi::build_get_battery_level(endpoint))
        .map_err(|e| format!("PROP_BATTERY_LEVEL read failed on ep 0x{endpoint:02x}: {e}"))?;
    let level_percent = bragi::parse_battery_level(&level_reply).ok();
    let charge_status = cmd(dev, &bragi::build_get_battery_charge_status(endpoint))
        .ok()
        .and_then(|r| bragi::parse_battery_charge_status(&r).ok())
        .unwrap_or(BatteryChargeStatus::Unknown(0))
        .as_str()
        .to_string();
    Ok(BatteryInfo { level_percent, charge_status, updated_at_epoch_ms: Some(now_epoch_ms()) })
}

/// Fail-loud backend when no live Ironclaw connection could be made. Never simulates values.
pub struct DisconnectedBackend {
    reason: String,
}

impl DisconnectedBackend {
    pub fn new(reason: impl Into<String>) -> Self {
        Self { reason: reason.into() }
    }

    fn err(&self) -> String {
        format!("Ironclaw device not connected: {}", self.reason)
    }
}

impl IronclawBackend for DisconnectedBackend {
    fn connection_kind(&self) -> ConnectionKind {
        ConnectionKind::Disconnected
    }
    fn is_dry_run(&self) -> bool {
        false
    }
    fn connection_error(&self) -> Option<&str> {
        Some(&self.reason)
    }
    fn endpoint(&self) -> u8 {
        0
    }
    fn firmware_version(&self) -> Option<String> {
        None
    }
    fn apply_profile(
        &mut self,
        _: &str,
        _: u16,
        _: u16,
        _: [u8; 10],
        _: BTreeMap<MouseButton, ButtonAction>,
    ) -> Result<(), String> {
        Err(self.err())
    }
    fn set_dpi(&mut self, _: u16) -> Result<(), String> {
        Err(self.err())
    }
    fn set_key_mask(&mut self, _: [u8; 10], _: BTreeMap<MouseButton, ButtonAction>) -> Result<(), String> {
        Err(self.err())
    }
    fn read_battery(&mut self, _: bool) -> Result<BatteryInfo, String> {
        Err(self.err())
    }
    fn cached_battery(&self) -> BatteryInfo {
        BatteryInfo::default()
    }
    fn current_dpi(&self) -> u16 {
        0
    }
    fn current_polling_rate_hz(&self) -> u16 {
        0
    }
    fn current_key_mask(&self) -> [u8; 10] {
        [1; 10]
    }
    fn read_hardware_state(&mut self) -> Result<HardwareReadback, String> {
        Err(self.err())
    }
    fn ensure_software_mode(&mut self) -> Result<(), String> {
        Err(self.err())
    }
    fn heartbeat(&mut self) -> Result<(), String> {
        Err(self.err())
    }
    fn shutdown_to_hardware_mode(&mut self) -> Result<(), String> {
        Ok(())
    }
}

/// Simulated Ironclaw backend for explicit dry runs and unit tests only.
pub struct DryRunBackend {
    pub in_software_mode: bool,
    pub restored_hardware_mode: bool,
    pub applied_profiles: Vec<String>,
    dpi: u16,
    polling_rate_hz: u16,
    key_mask: [u8; 10],
    battery: BatteryInfo,
    firmware: String,
}

impl DryRunBackend {
    pub fn new() -> Self {
        Self {
            in_software_mode: true,
            restored_hardware_mode: false,
            applied_profiles: Vec::new(),
            dpi: 800,
            polling_rate_hz: 1000,
            key_mask: [1; 10],
            battery: BatteryInfo {
                level_percent: Some(85),
                charge_status: BatteryChargeStatus::Discharging.as_str().to_string(),
                updated_at_epoch_ms: Some(now_epoch_ms()),
            },
            firmware: "5.14.128-dryrun".to_string(),
        }
    }
}

impl Default for DryRunBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl IronclawBackend for DryRunBackend {
    fn connection_kind(&self) -> ConnectionKind {
        ConnectionKind::DryRun
    }
    fn is_dry_run(&self) -> bool {
        true
    }
    fn endpoint(&self) -> u8 {
        bragi::ENDPOINT_SINGLE_SUBDEVICE
    }
    fn firmware_version(&self) -> Option<String> {
        Some(self.firmware.clone())
    }
    fn apply_profile(
        &mut self,
        profile_name: &str,
        dpi: u16,
        polling_rate_hz: u16,
        mut key_mask: [u8; 10],
        _actions: BTreeMap<MouseButton, ButtonAction>,
    ) -> Result<(), String> {
        key_mask[0] = 1;
        self.dpi = dpi;
        self.polling_rate_hz = polling_rate_hz;
        self.key_mask = key_mask;
        self.applied_profiles.push(profile_name.to_string());
        Ok(())
    }
    fn set_dpi(&mut self, dpi: u16) -> Result<(), String> {
        self.dpi = dpi;
        Ok(())
    }
    fn set_key_mask(
        &mut self,
        mut key_mask: [u8; 10],
        _actions: BTreeMap<MouseButton, ButtonAction>,
    ) -> Result<(), String> {
        key_mask[0] = 1;
        self.key_mask = key_mask;
        Ok(())
    }
    fn read_battery(&mut self, force_refresh: bool) -> Result<BatteryInfo, String> {
        if force_refresh || self.battery.updated_at_epoch_ms.is_none() {
            self.battery.updated_at_epoch_ms = Some(now_epoch_ms());
        }
        Ok(self.battery.clone())
    }
    fn cached_battery(&self) -> BatteryInfo {
        self.battery.clone()
    }
    fn current_dpi(&self) -> u16 {
        self.dpi
    }
    fn current_polling_rate_hz(&self) -> u16 {
        self.polling_rate_hz
    }
    fn current_key_mask(&self) -> [u8; 10] {
        self.key_mask
    }
    fn read_hardware_state(&mut self) -> Result<HardwareReadback, String> {
        Ok(HardwareReadback {
            device_mode: Some(if self.in_software_mode { DeviceMode::Software } else { DeviceMode::Hardware }),
            dpi_x: Some(self.dpi),
            dpi_y: Some(self.dpi),
        })
    }
    fn ensure_software_mode(&mut self) -> Result<(), String> {
        self.in_software_mode = true;
        Ok(())
    }
    fn heartbeat(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn shutdown_to_hardware_mode(&mut self) -> Result<(), String> {
        self.in_software_mode = false;
        self.restored_hardware_mode = true;
        Ok(())
    }
}

impl Drop for DryRunBackend {
    fn drop(&mut self) {
        if !self.restored_hardware_mode {
            let _ = self.shutdown_to_hardware_mode();
        }
    }
}

/// The live Ironclaw backend: Bragi packets on a `BragiDevice` owned by the manager's worker.
pub struct RealBragiBackend {
    dev: BragiDevice,
    kind: ConnectionKind,
    endpoint: u8,
    is_slipstream: bool,
    firmware: Option<String>,
    dpi: u16,
    polling_rate_hz: u16,
    key_mask: [u8; 10],
    battery: Arc<Mutex<BatteryInfo>>,
    keys: Arc<Mutex<KeyState>>,
    reverify: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    listener_thread: Option<JoinHandle<()>>,
    restored_hardware_mode: bool,
}

impl RealBragiBackend {
    pub fn open(
        mut dev: BragiDevice,
        kind: ConnectionKind,
        endpoint: u8,
        is_slipstream: bool,
        sender: Box<dyn KeySender>,
        listener: Option<Box<dyn Transport>>,
    ) -> Result<Self, String> {
        dev.set_label("Corsair IRONCLAW WIRELESS SE".into());
        // A read-only opening check: if the mouse does not answer at all, do not keep a dead worker.
        let initial = read_hardware_state_raw(&mut dev, endpoint)
            .map_err(|e| format!("CORSAIR IRONCLAW WIRELESS SE did not answer: {e}"))?;
        let dpi = initial.dpi_x.unwrap_or(800);
        let polling_rate_hz = cmd(&mut dev, &bragi::build_get_polling_rate(endpoint))
            .ok()
            .and_then(|r| bragi::parse_polling_rate_hz(&r).ok().flatten())
            .unwrap_or(1000);
        let firmware = cmd(&mut dev, &bragi::build_get_firmware_version(endpoint))
            .ok()
            .and_then(|r| bragi::parse_firmware_version(&r).ok())
            .map(|v| v.to_string());
        let battery = read_battery_raw(&mut dev, endpoint).unwrap_or_default();
        log::info!(
            "Ironclaw connected ({}): endpoint 0x{:02x}, mode {:?}, DPI {}, {} Hz, firmware {}, battery {:?}%",
            kind.as_str(),
            endpoint,
            initial.device_mode,
            dpi,
            polling_rate_hz,
            firmware.as_deref().unwrap_or("?"),
            battery.level_percent
        );

        let battery = Arc::new(Mutex::new(battery));
        let keys = Arc::new(Mutex::new(KeyState::new(sender)));
        let reverify = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        if listener.is_none() {
            log::warn!(
                "Ironclaw: no Interface 2 notification collection was found for this connection; button-to-key mapping is unavailable"
            );
        }
        let listener_thread = listener.and_then(|transport| {
            let stop = Arc::clone(&stop);
            let keys = Arc::clone(&keys);
            let battery = Arc::clone(&battery);
            let reverify = Arc::clone(&reverify);
            thread::Builder::new()
                .name("perihub-ironclaw-if2".into())
                .spawn(move || {
                    let mut prev = ButtonMask(0);
                    let mut buf = [0u8; bragi::WRITE_REPORT_SIZE];
                    while !stop.load(Ordering::Relaxed) {
                        match transport.read_timeout(&mut buf, 100) {
                            Ok(0) => {}
                            Ok(n) => {
                                let Some(packet) = bragi::normalize_hid_read_report(&buf[..n]) else { continue };
                                let Some(event) = bragi::parse_interface2_notification(&packet) else {
                                    continue;
                                };
                                match event {
                                    Interface2Event::ButtonState(next) => {
                                        let diff = ButtonMask::diff(prev, next);
                                        prev = next;
                                        if (!diff.pressed.is_empty() || !diff.released.is_empty())
                                            && let Ok(mut state) = keys.lock()
                                            && let Err(error) = state.handle_diff(&diff)
                                        {
                                            log::warn!("Ironclaw: key injection failed: {error}");
                                        }
                                    }
                                    Interface2Event::BatteryLevel(pct) => {
                                        if let Ok(mut b) = battery.lock() {
                                            b.level_percent = Some(pct);
                                            b.updated_at_epoch_ms = Some(now_epoch_ms());
                                        }
                                    }
                                    Interface2Event::ChargeStatus(status) => {
                                        if let Ok(mut b) = battery.lock() {
                                            b.charge_status = status.as_str().to_string();
                                            b.updated_at_epoch_ms = Some(now_epoch_ms());
                                        }
                                    }
                                    Interface2Event::SlipstreamConnection { status, product_id } => {
                                        match status {
                                            0x00 => log::warn!(
                                                "Ironclaw Interface 2: Slipstream offline (status=0x{status:02x}, pid=0x{product_id:04x}); scheduling mode verification"
                                            ),
                                            0x02 | 0x04 | 0x0c => log::info!(
                                                "Ironclaw Interface 2: Slipstream reconnected/online (status=0x{status:02x}, pid=0x{product_id:04x}); scheduling mode verification"
                                            ),
                                            other => log::info!(
                                                "Ironclaw Interface 2: Slipstream status=0x{other:02x}, pid=0x{product_id:04x}; scheduling mode verification"
                                            ),
                                        }
                                        reverify.store(true, Ordering::SeqCst);
                                    }
                                }
                            }
                            Err(_) => thread::sleep(Duration::from_millis(200)),
                        }
                    }
                })
                .ok()
        });

        Ok(Self {
            dev,
            kind,
            endpoint,
            is_slipstream,
            firmware,
            dpi,
            polling_rate_hz,
            key_mask: [1; 10],
            battery,
            keys,
            reverify,
            stop,
            listener_thread,
            restored_hardware_mode: false,
        })
    }

    pub fn open_direct(dev: BragiDevice, listener: Option<Box<dyn Transport>>) -> Result<Self, String> {
        Self::open(dev, ConnectionKind::UsbDirect, bragi::ENDPOINT_DIRECT, false, Box::new(SystemKeySender), listener)
    }

    pub fn open_behind(dev: BragiDevice, endpoint: u8, listener: Option<Box<dyn Transport>>) -> Result<Self, String> {
        Self::open(dev, ConnectionKind::SlipstreamWireless, endpoint, true, Box::new(SystemKeySender), listener)
    }

    fn release_all_held_keys(&self) {
        if let Ok(mut keys) = self.keys.lock() {
            keys.release_all();
        }
    }

    fn write_key_mask_wire(&mut self, mask: &[u8; 10]) -> Result<(), String> {
        let open_reply = cmd(&mut self.dev, &bragi::build_key_mask_open(self.endpoint))?;
        match bragi::validate_reply(&open_reply, bragi::CMD_OPEN_HANDLE) {
            Ok(()) => {}
            Err(bragi::BragiError::HandleAlreadyOpen) => {
                let _ = cmd(&mut self.dev, &bragi::build_key_mask_close(self.endpoint));
                let retry = cmd(&mut self.dev, &bragi::build_key_mask_open(self.endpoint))?;
                bragi::validate_reply(&retry, bragi::CMD_OPEN_HANDLE)
                    .map_err(|e| format!("key mask open retry failed: {e}"))?;
            }
            Err(e) => return Err(format!("key mask open failed: {e}")),
        }
        let write_reply = cmd(&mut self.dev, &bragi::build_key_mask_write(self.endpoint, mask))?;
        let write_res = bragi::validate_reply(&write_reply, bragi::CMD_WRITE_HANDLE)
            .map_err(|e| format!("key mask write failed: {e}"));
        let close_reply = cmd(&mut self.dev, &bragi::build_key_mask_close(self.endpoint))?;
        let _ = bragi::validate_reply(&close_reply, bragi::CMD_CLOSE_HANDLE);
        write_res
    }

    fn enter_mouse_software_mode(&mut self) -> Result<(), String> {
        let mut last_err = String::new();
        let mut ok = false;
        for attempt in 1..=3 {
            match cmd(&mut self.dev, &bragi::build_software_mode(self.endpoint)) {
                Ok(reply) => match bragi::validate_reply(&reply, bragi::CMD_SET_PROPERTY) {
                    Ok(()) => {
                        log::info!("Ironclaw: entered Software Mode on ep 0x{:02x} (attempt {attempt})", self.endpoint);
                        ok = true;
                        break;
                    }
                    Err(e) => {
                        last_err = format!(
                            "failed to enter Software Mode on 0x{:02x} (attempt {attempt}): {e}",
                            self.endpoint
                        );
                        log::warn!("{last_err}");
                    }
                },
                Err(e) => {
                    last_err =
                        format!("Software Mode transfer failed on 0x{:02x} (attempt {attempt}): {e}", self.endpoint);
                    log::warn!("{last_err}");
                }
            }
            thread::sleep(Duration::from_millis(150));
        }
        if !ok {
            let already = cmd(&mut self.dev, &bragi::build_get_mode(self.endpoint))
                .ok()
                .and_then(|r| bragi::parse_device_mode(&r).ok())
                .is_some_and(|mode| mode == DeviceMode::Software);
            if !already {
                return Err(last_err);
            }
            log::warn!(
                "Ironclaw: Software Mode write returned an error ({last_err}), but get_mode confirms Software Mode"
            );
        }
        thread::sleep(Duration::from_millis(30));
        Ok(())
    }

    fn prepare_slipstream_link(&mut self) {
        // Match OpenLinkHub slipstream.go: Software Mode on the dongle (0x08), a short pause, a
        // heartbeat to the paired mouse endpoint, then the mouse's Software Mode. Never sends
        // sleep-setting commands (iCUE's SleepModeEnabled=false stays untouched).
        match cmd(&mut self.dev, &bragi::build_software_mode(bragi::ENDPOINT_DONGLE)) {
            Ok(reply) => {
                if let Err(e) = bragi::validate_reply(&reply, bragi::CMD_SET_PROPERTY) {
                    log::warn!("Ironclaw: Slipstream dongle Software Mode warning (continuing): {e}");
                } else {
                    log::info!("Ironclaw: Slipstream dongle (0x08) Software Mode");
                }
            }
            Err(e) => log::warn!("Ironclaw: Slipstream dongle Software Mode warning (continuing): {e}"),
        }
        thread::sleep(Duration::from_millis(50));
        let mut hb_ok = false;
        for attempt in 1..=3 {
            match cmd(&mut self.dev, &bragi::build_heartbeat(self.endpoint)) {
                Ok(_) => {
                    log::info!("Ironclaw: subdevice endpoint 0x{:02x} heartbeat OK (attempt {attempt})", self.endpoint);
                    hb_ok = true;
                    break;
                }
                Err(e) => {
                    log::warn!(
                        "Ironclaw: subdevice endpoint 0x{:02x} heartbeat attempt {attempt} failed: {e}",
                        self.endpoint
                    );
                    thread::sleep(Duration::from_millis(120));
                }
            }
        }
        if !hb_ok {
            log::warn!(
                "Ironclaw: subdevice endpoint 0x{:02x} did not acknowledge heartbeat; continuing to mode check",
                self.endpoint
            );
        }
    }
}

impl IronclawBackend for RealBragiBackend {
    fn connection_kind(&self) -> ConnectionKind {
        self.kind
    }
    fn is_dry_run(&self) -> bool {
        false
    }
    fn endpoint(&self) -> u8 {
        self.endpoint
    }
    fn firmware_version(&self) -> Option<String> {
        self.firmware.clone()
    }
    fn apply_profile(
        &mut self,
        _profile_name: &str,
        dpi: u16,
        polling_rate_hz: u16,
        key_mask: [u8; 10],
        actions: BTreeMap<MouseButton, ButtonAction>,
    ) -> Result<(), String> {
        self.release_all_held_keys();
        self.set_dpi(dpi)?;
        if polling_rate_hz != self.polling_rate_hz {
            let poll_ep = if self.is_slipstream { bragi::ENDPOINT_DONGLE } else { self.endpoint };
            match bragi::build_set_polling_rate(poll_ep, polling_rate_hz) {
                Ok(packet) => match cmd(&mut self.dev, &packet) {
                    Ok(reply) => match bragi::validate_reply(&reply, bragi::CMD_SET_PROPERTY) {
                        Ok(()) => {
                            log::info!("Ironclaw: polling rate set to {polling_rate_hz} Hz on ep 0x{poll_ep:02x}");
                            self.polling_rate_hz = polling_rate_hz;
                        }
                        Err(e) => log::warn!(
                            "Ironclaw: polling rate update to {polling_rate_hz} Hz on ep 0x{poll_ep:02x} failed (continuing): {e}"
                        ),
                    },
                    Err(e) => log::warn!(
                        "Ironclaw: polling rate update to {polling_rate_hz} Hz on ep 0x{poll_ep:02x} failed (continuing): {e}"
                    ),
                },
                Err(e) => log::warn!("Ironclaw: invalid polling rate {polling_rate_hz} Hz (continuing): {e}"),
            }
        }
        self.set_key_mask(key_mask, actions)
    }
    fn set_dpi(&mut self, dpi: u16) -> Result<(), String> {
        let packet_x = bragi::build_set_dpi_x(self.endpoint, dpi).map_err(|e| e.to_string())?;
        let packet_y = bragi::build_set_dpi_y(self.endpoint, dpi).map_err(|e| e.to_string())?;
        let mut last_err = String::new();
        for attempt in 1..=2 {
            let res_x = cmd(&mut self.dev, &packet_x).and_then(|r| {
                bragi::validate_reply(&r, bragi::CMD_SET_PROPERTY).map_err(|e| format!("DPI X ({dpi}) failed: {e}"))
            });
            let res_y = res_x.and_then(|()| {
                cmd(&mut self.dev, &packet_y).and_then(|r| {
                    bragi::validate_reply(&r, bragi::CMD_SET_PROPERTY).map_err(|e| format!("DPI Y ({dpi}) failed: {e}"))
                })
            });
            match res_y {
                Ok(()) => {
                    self.dpi = dpi;
                    log::info!("Ironclaw: applied DPI {dpi} on endpoint 0x{:02x} (attempt {attempt})", self.endpoint);
                    return Ok(());
                }
                Err(e) => {
                    last_err = e;
                    log::warn!(
                        "Ironclaw: set_dpi({dpi}) attempt {attempt} failed on ep 0x{:02x}: {last_err}",
                        self.endpoint
                    );
                    if attempt < 2 {
                        thread::sleep(Duration::from_millis(60));
                    }
                }
            }
        }
        Err(last_err)
    }
    fn set_key_mask(
        &mut self,
        mut key_mask: [u8; 10],
        actions: BTreeMap<MouseButton, ButtonAction>,
    ) -> Result<(), String> {
        self.release_all_held_keys();
        key_mask[0] = 1;
        self.write_key_mask_wire(&key_mask)?;
        self.key_mask = key_mask;
        if let Ok(mut keys) = self.keys.lock() {
            keys.set_actions(actions);
        }
        Ok(())
    }
    fn read_battery(&mut self, force_refresh: bool) -> Result<BatteryInfo, String> {
        if !force_refresh {
            return Ok(self.cached_battery());
        }
        let info = read_battery_raw(&mut self.dev, self.endpoint)?;
        if let Ok(mut b) = self.battery.lock() {
            *b = info.clone();
        }
        Ok(info)
    }
    fn cached_battery(&self) -> BatteryInfo {
        self.battery.lock_recover().clone()
    }
    fn current_dpi(&self) -> u16 {
        self.dpi
    }
    fn current_polling_rate_hz(&self) -> u16 {
        self.polling_rate_hz
    }
    fn current_key_mask(&self) -> [u8; 10] {
        self.key_mask
    }
    fn read_hardware_state(&mut self) -> Result<HardwareReadback, String> {
        read_hardware_state_raw(&mut self.dev, self.endpoint)
    }
    fn ensure_software_mode(&mut self) -> Result<(), String> {
        if self.is_slipstream {
            self.prepare_slipstream_link();
        }
        self.enter_mouse_software_mode()
    }
    fn heartbeat(&mut self) -> Result<(), String> {
        let mut errors = Vec::new();
        if self.is_slipstream
            && let Err(e) = cmd(&mut self.dev, &bragi::build_heartbeat(bragi::ENDPOINT_DONGLE))
        {
            errors.push(format!("dongle 0x08: {e}"));
        }
        if let Err(e) = cmd(&mut self.dev, &bragi::build_heartbeat(self.endpoint)) {
            errors.push(format!("mouse 0x{:02x}: {e}", self.endpoint));
        }
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }
    fn take_reverify_request(&mut self) -> bool {
        self.reverify.swap(false, Ordering::SeqCst)
    }
    fn shutdown_to_hardware_mode(&mut self) -> Result<(), String> {
        self.release_all_held_keys();
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.listener_thread.take() {
            let _ = handle.join();
        }
        if !self.restored_hardware_mode {
            match cmd(&mut self.dev, &bragi::build_hardware_mode(self.endpoint)) {
                Ok(reply) => match bragi::validate_reply(&reply, bragi::CMD_SET_PROPERTY) {
                    Ok(()) => log::info!("Ironclaw: restored mouse endpoint 0x{:02x} to Hardware Mode", self.endpoint),
                    Err(e) => log::warn!(
                        "Ironclaw: failed to restore mouse endpoint 0x{:02x} to Hardware Mode: {e}",
                        self.endpoint
                    ),
                },
                Err(e) => log::warn!(
                    "Ironclaw: failed to restore mouse endpoint 0x{:02x} to Hardware Mode: {e}",
                    self.endpoint
                ),
            }
            if self.is_slipstream {
                thread::sleep(Duration::from_millis(100));
                match cmd(&mut self.dev, &bragi::build_hardware_mode(bragi::ENDPOINT_DONGLE)) {
                    Ok(reply) => match bragi::validate_reply(&reply, bragi::CMD_SET_PROPERTY) {
                        Ok(()) => log::info!("Ironclaw: restored Slipstream dongle (0x08) to Hardware Mode"),
                        Err(e) => {
                            log::warn!("Ironclaw: failed to restore Slipstream dongle (0x08) to Hardware Mode: {e}")
                        }
                    },
                    Err(e) => log::warn!("Ironclaw: failed to restore Slipstream dongle (0x08) to Hardware Mode: {e}"),
                }
            }
            self.restored_hardware_mode = true;
        }
        Ok(())
    }
}

impl Drop for RealBragiBackend {
    fn drop(&mut self) {
        let _ = self.shutdown_to_hardware_mode();
    }
}

/// Reads the paired subdevices from a Slipstream dongle (Resource 0x24) through the Ironclaw
/// allowlist. Used by the manager while it picks the endpoint of a paired IRONCLAW SE.
pub(crate) fn read_slipstream_subdevices(dev: &mut BragiDevice) -> Result<Vec<bragi::SlipstreamSubdevice>, String> {
    let _ = dev.ironclaw_exchange(&bragi::build_slipstream_devices_close());
    let open_reply = cmd(dev, &bragi::build_slipstream_devices_open())?;
    match bragi::validate_reply(&open_reply, bragi::CMD_OPEN_HANDLE) {
        Ok(()) => {}
        Err(bragi::BragiError::HandleAlreadyOpen) => {
            let _ = dev.ironclaw_exchange(&bragi::build_slipstream_devices_close());
            let retry = cmd(dev, &bragi::build_slipstream_devices_open())?;
            bragi::validate_reply(&retry, bragi::CMD_OPEN_HANDLE)
                .map_err(|e| format!("slipstream open retry failed: {e}"))?;
        }
        Err(e) => return Err(format!("slipstream open failed: {e}")),
    }
    let _ = dev.ironclaw_exchange(&bragi::build_slipstream_devices_probe());
    let first = cmd(dev, &bragi::build_slipstream_devices_read())?;
    let mut full = first.to_vec();
    let channels = first[5];
    for _ in 1..channels {
        if let Ok(next) = cmd(dev, &bragi::build_slipstream_devices_read()) {
            full.extend_from_slice(&next[3..]);
        }
    }
    let _ = dev.ironclaw_exchange(&bragi::build_slipstream_devices_close());
    bragi::parse_slipstream_subdevices(&full).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_run_backend_lifecycle_preserves_the_left_button() {
        let mut backend = DryRunBackend::new();
        assert_eq!(backend.connection_kind(), ConnectionKind::DryRun);
        assert!(backend.is_dry_run());
        assert!(!backend.is_live_connected());
        assert_eq!(backend.read_battery(true).unwrap().level_percent, Some(85));
        assert!(backend.in_software_mode);

        backend.apply_profile("lol", 1200, 1000, [0, 1, 1, 0, 1, 0, 0, 0, 0, 1], BTreeMap::new()).unwrap();
        assert_eq!(backend.current_dpi(), 1200);
        assert_eq!(backend.current_key_mask()[0], 1);
        assert_eq!(backend.current_key_mask()[3], 0);
        backend.shutdown_to_hardware_mode().unwrap();
        assert!(!backend.in_software_mode);
        assert!(backend.restored_hardware_mode);
    }

    #[test]
    fn disconnected_backend_fails_loud() {
        let mut backend = DisconnectedBackend::new("no mouse attached");
        assert_eq!(backend.connection_kind(), ConnectionKind::Disconnected);
        assert!(!backend.is_dry_run());
        assert!(!backend.is_live_connected());
        assert_eq!(backend.connection_error(), Some("no mouse attached"));
        assert!(backend.firmware_version().is_none());
        assert!(backend.cached_battery().level_percent.is_none());
        assert!(backend.set_dpi(800).is_err());
        assert!(backend.read_battery(true).is_err());
        assert!(backend.apply_profile("normal", 800, 1000, [1; 10], BTreeMap::new()).is_err());
    }
}
