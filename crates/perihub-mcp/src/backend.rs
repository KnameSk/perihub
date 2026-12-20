use serde::{Deserialize, Serialize};

/// What the MCP tools need from a device. The trait is the seam between the protocol tests (a fake
/// device) and PeriHub's real device layer.
///
/// Every method returns an already-shaped report; the server only moves it into MCP's
/// `content[0].text` JSON. Backends must verify writes by reading them back and keep a backup of
/// what they change before doing so. `SetDpiRequest::persist` documents the write policy.
pub trait DeviceBackend: Send + Sync + 'static {
    fn get_battery(&self, refresh: bool) -> Result<BatteryInfo, String>;
    fn get_active_profile(&self) -> Result<ActiveProfile, String>;
    fn switch_profile(&self, profile: &str) -> Result<SwitchResult, String>;
    fn get_dpi(&self) -> Result<DpiInfo, String>;
    fn set_dpi(&self, request: SetDpiRequest) -> Result<SetDpiResult, String>;
    fn list_profiles(&self) -> Result<ProfileList, String>;
    /// Current backend state: for the Ironclaw it includes the profile name and the mode
    /// maintenance state (`sync_state`, `mode_loss_count`, observed mode/DPI, last errors).
    fn get_status(&self) -> Result<StatusInfo, String>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatteryInfo {
    pub device: String,
    /// Percent, 0 to 100.
    pub percent: u8,
    pub charging: bool,
    pub full: bool,
    /// True when the percent was worked out from the voltage or a coarse level.
    pub estimated: bool,
    /// True when the value came from PeriHub's cached reading instead of a fresh device read.
    pub from_cache: bool,
}

/// The state reported by `get_status` and by `/health`. Fields that a backend does not maintain
/// are omitted (for example the Logitech onboard backend has no software-mode `sync_state`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusInfo {
    /// `"ironclaw"`, `"logitech"`, `"fake"` or `"none"`.
    pub backend: String,
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_dpi: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_loss_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_verified_at_epoch_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_readback_at_epoch_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_device_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_dpi_x: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_dpi_y: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_mode_loss_at_epoch_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_mode_loss_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reapply_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_switch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_exe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polling_rate_hz: Option<u16>,
    /// When both mice are connected, the Logitech onboard profile is still reported here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logitech_active_profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileInfo {
    /// Stable id used by `switch_profile` and `set_dpi`.
    pub id: String,
    /// Human-readable label. For Logitech onboard profiles this is "Profile 2", for host profiles
    /// it can be "normal", "lol", and so on.
    pub label: String,
    pub active: bool,
    pub enabled: bool,
    /// The DPI in use when this profile is selected, when the device reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpi: Option<u16>,
    #[serde(default)]
    pub dpi_levels: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileList {
    pub device: String,
    pub profiles: Vec<ProfileInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveProfile {
    pub device: String,
    pub profile: ProfileInfo,
    pub active_dpi_index: u8,
    pub current_dpi: u16,
    /// `sync_state` from a backend that maintains a software mode (Corsair Ironclaw).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_state: Option<String>,
    /// Observed device mode, likewise from the Ironclaw maintenance loop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DpiInfo {
    pub device: String,
    pub profile: String,
    pub current_dpi: u16,
    pub active_dpi_index: u8,
    pub dpi_levels: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchResult {
    pub device: String,
    pub from_profile: String,
    pub to_profile: String,
    /// True after reading the active profile back from the device.
    pub verified: bool,
    /// The profile to go back to. Switching the active profile does not write the mouse's memory.
    pub backup: String,
}

/// A DPI change requested through MCP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetDpiRequest {
    pub dpi: u16,
    /// Target profile. When omitted and `persist` is false, the active profile is previewed.
    /// When omitted and `persist` is true, the backend prefers an enabled inactive profile.
    pub profile: Option<String>,
    /// False: change the active profile's DPI in RAM (mouse preview, not saved).
    /// True: write one profile's default DPI to the device's memory (or the host profile config).
    pub persist: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetDpiResult {
    pub device: String,
    pub profile: String,
    pub previous_dpi: u16,
    pub dpi: u16,
    pub persisted: bool,
    /// True after reading the changed value back from the device.
    pub verified: bool,
    /// `"active_profile_preview"` or `"profile_memory"`.
    pub scope: String,
    /// Where the pre-change value was kept, so a failed write can be put back.
    pub backup: Option<String>,
    pub active_profile: String,
    /// True when the change did not target the profile that was active at the start.
    pub active_profile_untouched: bool,
}
