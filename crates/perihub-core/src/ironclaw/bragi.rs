//! Bragi packets for the CORSAIR IRONCLAW WIRELESS SE, ported from the standalone
//! icue-lite-switcher (`src/bragi.rs`).
//!
//! The packets are 64 bytes. MonoHub's [`crate::corsair::BragiDevice`] adds the leading Report ID
//! and filters replies by command; it also keeps the write log and read-only mode. The policy for
//! what Ironclaw may change is [`crate::corsair::allowed_ironclaw`], kept separate from the
//! experimental lighting permission.

use serde::{Deserialize, Serialize};
use std::fmt;

pub const CORSAIR_VID: u16 = 0x1b1c;
pub const IRONCLAW_SE_PID: u16 = 0x2b32;

/// Slipstream wireless receiver PIDs the switcher knows (OpenLinkHub `devices.go`). Some of these
/// are not in MonoHub's `corsair/models.rs` receiver table, so they are recognised here.
pub const SLIPSTREAM_DONGLE_PIDS: &[u16] = &[
    0x1bdc, // V1
    0x1b7f, // V1
    0x1ba6, // V1
    0x2b00, // V1
    0x2b1b, // V2
    0x2b42, // V2
    0x1b65, // V1
    0x1b81, // V1
];

/// Logical Bragi HID report payload size (without the leading Windows Report ID 0).
pub const PACKET_SIZE: usize = 64;
/// Windows WriteFile HID report size (Report ID 0 + 64-byte Bragi packet).
pub const WRITE_REPORT_SIZE: usize = PACKET_SIZE + 1;

pub const ENDPOINT_DIRECT: u8 = 0x08;
pub const ENDPOINT_DONGLE: u8 = 0x08;
pub const ENDPOINT_SINGLE_SUBDEVICE: u8 = 0x09;

pub const DPI_MIN: u16 = 100;
pub const DPI_MAX: u16 = 26_000;
pub const VALID_POLLING_RATES: &[u16] = &[125, 250, 500, 1000];

pub const CMD_SET_PROPERTY: u8 = 0x01;
pub const CMD_GET_PROPERTY: u8 = 0x02;
pub const CMD_CLOSE_HANDLE: u8 = 0x05;
pub const CMD_WRITE_HANDLE: u8 = 0x06;
pub const CMD_READ_HANDLE: u8 = 0x08;
pub const CMD_PROBE_HANDLE: u8 = 0x09;
pub const CMD_OPEN_HANDLE: u8 = 0x0d;
pub const CMD_HEARTBEAT: u8 = 0x12;

pub const PROP_POLLING_RATE: u8 = 0x01;
pub const PROP_MODE: u8 = 0x03;
pub const PROP_BATTERY_LEVEL: u8 = 0x0f;
pub const PROP_BATTERY_CHARGE: u8 = 0x10;
pub const PROP_PID: u8 = 0x12;
pub const PROP_FIRMWARE: u8 = 0x13;
pub const PROP_DPI_X: u8 = 0x21;
pub const PROP_DPI_Y: u8 = 0x22;

pub const MODE_HARDWARE: u8 = 0x01;
pub const MODE_SOFTWARE: u8 = 0x02;
pub const MODE_SLEEP: u8 = 0x04;

pub const RESOURCE_KEY_MASK: u8 = 0x02;
pub const RESOURCE_SLIPSTREAM_DEVICES: u8 = 0x24;

pub const STATUS_OK: u8 = 0x00;
pub const STATUS_ALREADY_OPEN: u8 = 0x03;

pub fn is_known_slipstream_dongle(pid: u16) -> bool {
    SLIPSTREAM_DONGLE_PIDS.contains(&pid)
}

/// Computes the Bragi endpoint byte for a Slipstream subdevice. Matches OpenLinkHub
/// `slipstream.go`: a single paired device uses 0x09; otherwise 0x08 + device_type.
pub fn slipstream_subdevice_endpoint(channel_count: u8, device_type: u8) -> u8 {
    if channel_count == 1 { ENDPOINT_SINGLE_SUBDEVICE } else { ENDPOINT_DONGLE.saturating_add(device_type) }
}

/// Converts a 64-byte Bragi packet into a 65-byte Windows HID output report (Report ID 0x00 prefix).
pub fn to_hid_write_report(packet: &[u8; PACKET_SIZE]) -> [u8; WRITE_REPORT_SIZE] {
    let mut out = [0u8; WRITE_REPORT_SIZE];
    out[0] = 0x00;
    out[1..].copy_from_slice(packet);
    out
}

/// Normalises a raw HID read buffer (65 bytes with the leading 0x00 Report ID, or 64 bytes raw)
/// into a logical Bragi packet. Used for the Interface 2 notification listener.
pub fn normalize_hid_read_report(raw: &[u8]) -> Option<[u8; PACKET_SIZE]> {
    let mut out = [0u8; PACKET_SIZE];
    if raw.len() >= WRITE_REPORT_SIZE && raw[0] == 0x00 {
        out.copy_from_slice(&raw[1..WRITE_REPORT_SIZE]);
        Some(out)
    } else if raw.len() >= PACKET_SIZE {
        out.copy_from_slice(&raw[..PACKET_SIZE]);
        Some(out)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BragiError {
    UnexpectedCommand { expected: u8, actual: u8 },
    HandleAlreadyOpen,
    CommandStatus(u8),
    InvalidDpi(u16),
    InvalidPollingRate(u16),
    MalformedResponse(&'static str),
}

impl fmt::Display for BragiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BragiError::UnexpectedCommand { expected, actual } => {
                write!(f, "unexpected Bragi reply command: expected 0x{expected:02x}, got 0x{actual:02x}")
            }
            BragiError::HandleAlreadyOpen => write!(f, "Bragi handle already open (0x03)"),
            BragiError::CommandStatus(code) => write!(f, "Bragi command failed with status 0x{code:02x}"),
            BragiError::InvalidDpi(dpi) => {
                write!(f, "DPI {dpi} out of valid range ({DPI_MIN}..={DPI_MAX})")
            }
            BragiError::InvalidPollingRate(hz) => {
                write!(f, "invalid polling rate {hz} Hz (valid: 125, 250, 500, 1000)")
            }
            BragiError::MalformedResponse(msg) => write!(f, "malformed Bragi response: {msg}"),
        }
    }
}

impl std::error::Error for BragiError {}

/// IRONCLAW WIRELESS SE 10-button layout in exact Bragi Resource 0x02 mask order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left = 0,
    Right = 1,
    Middle = 2,
    Forward = 3,
    Back = 4,
    DpiUp = 5,
    DpiDown = 6,
    ProfileUp = 7,
    ProfileDown = 8,
    Option = 9,
}

impl MouseButton {
    pub const ALL: [MouseButton; 10] = [
        MouseButton::Left,
        MouseButton::Right,
        MouseButton::Middle,
        MouseButton::Forward,
        MouseButton::Back,
        MouseButton::DpiUp,
        MouseButton::DpiDown,
        MouseButton::ProfileUp,
        MouseButton::ProfileDown,
        MouseButton::Option,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn bit(self) -> u32 {
        1u32 << (self as u32)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            MouseButton::Left => "left",
            MouseButton::Right => "right",
            MouseButton::Middle => "middle",
            MouseButton::Forward => "forward",
            MouseButton::Back => "back",
            MouseButton::DpiUp => "dpi_up",
            MouseButton::DpiDown => "dpi_down",
            MouseButton::ProfileUp => "profile_up",
            MouseButton::ProfileDown => "profile_down",
            MouseButton::Option => "option",
        }
    }

    pub fn from_name(name: &str) -> Option<MouseButton> {
        match name.trim().to_ascii_lowercase().as_str() {
            "left" | "left_button" | "lmb" => Some(MouseButton::Left),
            "right" | "right_button" | "rmb" => Some(MouseButton::Right),
            "middle" | "middle_button" | "mmb" => Some(MouseButton::Middle),
            "forward" | "forward_button" | "mouse5" | "x2" => Some(MouseButton::Forward),
            "back" | "back_button" | "mouse4" | "x1" => Some(MouseButton::Back),
            "dpi_up" | "dpi+" | "dpi_plus" => Some(MouseButton::DpiUp),
            "dpi_down" | "dpi-" | "dpi_minus" => Some(MouseButton::DpiDown),
            "profile_up" | "profile+" => Some(MouseButton::ProfileUp),
            "profile_down" | "profile-" => Some(MouseButton::ProfileDown),
            "option" | "option_button" => Some(MouseButton::Option),
            _ => None,
        }
    }
}

impl fmt::Display for MouseButton {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Builds the 10-byte Bragi key assignment mask (1 = hardware default, 0 = suppress for host
/// handling). Safety invariant: Left button (index 0) is always forced to 1.
pub fn build_10byte_key_mask(suppressed: &[MouseButton]) -> [u8; 10] {
    let mut mask = [1u8; 10];
    for &btn in suppressed {
        if btn != MouseButton::Left {
            mask[btn.index()] = 0;
        }
    }
    mask[MouseButton::Left.index()] = 1;
    mask
}

/// Bitmask of currently pressed mouse buttons reported on HID Interface 2.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ButtonMask(pub u32);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ButtonDiff {
    pub pressed: Vec<MouseButton>,
    pub released: Vec<MouseButton>,
}

impl ButtonMask {
    #[cfg(test)]
    pub fn is_pressed(self, button: MouseButton) -> bool {
        (self.0 & button.bit()) != 0
    }

    pub fn diff(prev: ButtonMask, next: ButtonMask) -> ButtonDiff {
        let newly_pressed = next.0 & !prev.0;
        let newly_released = prev.0 & !next.0;
        let mut diff = ButtonDiff::default();
        for btn in MouseButton::ALL {
            let bit = btn.bit();
            if (newly_pressed & bit) != 0 {
                diff.pressed.push(btn);
            }
            if (newly_released & bit) != 0 {
                diff.released.push(btn);
            }
        }
        diff
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceMode {
    Hardware,
    Software,
    Sleep,
    Unknown(u8),
}

impl DeviceMode {
    pub fn from_raw(raw: u8) -> Self {
        match raw {
            MODE_HARDWARE => DeviceMode::Hardware,
            MODE_SOFTWARE => DeviceMode::Software,
            MODE_SLEEP => DeviceMode::Sleep,
            other => DeviceMode::Unknown(other),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            DeviceMode::Hardware => "hardware",
            DeviceMode::Software => "software",
            DeviceMode::Sleep => "sleep",
            DeviceMode::Unknown(_) => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatteryChargeStatus {
    Discharging,
    Charging,
    Full,
    Unknown(u8),
}

impl BatteryChargeStatus {
    pub fn from_raw(raw: u8) -> Self {
        match raw {
            0x00 | 0x01 => BatteryChargeStatus::Discharging,
            0x02 => BatteryChargeStatus::Charging,
            0x03 => BatteryChargeStatus::Full,
            other => BatteryChargeStatus::Unknown(other),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            BatteryChargeStatus::Discharging => "discharging",
            BatteryChargeStatus::Charging => "charging",
            BatteryChargeStatus::Full => "full",
            BatteryChargeStatus::Unknown(_) => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareVersion {
    pub major: u8,
    pub minor: u8,
    pub build: u16,
}

impl fmt::Display for FirmwareVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.build)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlipstreamSubdevice {
    pub vendor_id: u16,
    pub product_id: u16,
    pub device_type: u8,
    pub endpoint: u8,
    pub serial: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interface2Event {
    ButtonState(ButtonMask),
    BatteryLevel(u8),
    ChargeStatus(BatteryChargeStatus),
    SlipstreamConnection { status: u8, product_id: u16 },
}

pub fn polling_rate_to_code(hz: u16) -> Result<u8, BragiError> {
    match hz {
        125 => Ok(1),
        250 => Ok(2),
        500 => Ok(3),
        1000 => Ok(4),
        _ => Err(BragiError::InvalidPollingRate(hz)),
    }
}

pub fn polling_rate_from_code(code: u8) -> Option<u16> {
    match code {
        1 => Some(125),
        2 => Some(250),
        3 => Some(500),
        4 => Some(1000),
        _ => None,
    }
}

fn new_packet(endpoint: u8, payload: &[u8]) -> [u8; PACKET_SIZE] {
    let mut pkt = [0u8; PACKET_SIZE];
    pkt[0] = endpoint;
    let copy_len = payload.len().min(PACKET_SIZE - 1);
    pkt[1..1 + copy_len].copy_from_slice(&payload[..copy_len]);
    pkt
}

pub fn build_software_mode(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_SET_PROPERTY, PROP_MODE, 0x00, MODE_SOFTWARE])
}

pub fn build_hardware_mode(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_SET_PROPERTY, PROP_MODE, 0x00, MODE_HARDWARE])
}

pub fn build_heartbeat(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_HEARTBEAT])
}

pub fn build_get_mode(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_GET_PROPERTY, PROP_MODE])
}

pub fn build_set_dpi_x(endpoint: u8, dpi: u16) -> Result<[u8; PACKET_SIZE], BragiError> {
    if !(DPI_MIN..=DPI_MAX).contains(&dpi) {
        return Err(BragiError::InvalidDpi(dpi));
    }
    let [lo, hi] = dpi.to_le_bytes();
    Ok(new_packet(endpoint, &[CMD_SET_PROPERTY, PROP_DPI_X, 0x00, lo, hi]))
}

pub fn build_set_dpi_y(endpoint: u8, dpi: u16) -> Result<[u8; PACKET_SIZE], BragiError> {
    if !(DPI_MIN..=DPI_MAX).contains(&dpi) {
        return Err(BragiError::InvalidDpi(dpi));
    }
    let [lo, hi] = dpi.to_le_bytes();
    Ok(new_packet(endpoint, &[CMD_SET_PROPERTY, PROP_DPI_Y, 0x00, lo, hi]))
}

pub fn build_get_dpi_x(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_GET_PROPERTY, PROP_DPI_X])
}

pub fn build_get_dpi_y(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_GET_PROPERTY, PROP_DPI_Y])
}

pub fn build_set_polling_rate(endpoint: u8, hz: u16) -> Result<[u8; PACKET_SIZE], BragiError> {
    let code = polling_rate_to_code(hz)?;
    Ok(new_packet(endpoint, &[CMD_SET_PROPERTY, PROP_POLLING_RATE, 0x00, code, 0x00]))
}

pub fn build_get_polling_rate(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_GET_PROPERTY, PROP_POLLING_RATE])
}

pub fn build_get_battery_level(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_GET_PROPERTY, PROP_BATTERY_LEVEL])
}

pub fn build_get_battery_charge_status(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_GET_PROPERTY, PROP_BATTERY_CHARGE])
}

pub fn build_get_pid(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_GET_PROPERTY, PROP_PID])
}

pub fn build_get_firmware_version(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_GET_PROPERTY, PROP_FIRMWARE])
}

/// Key Assignment Resource 0x02: Step 1 Open handle 0x01 on resource 0x02.
pub fn build_key_mask_open(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_OPEN_HANDLE, 0x01, RESOURCE_KEY_MASK])
}

/// Key Assignment Resource 0x02: Step 2 Write 10-byte mask to handle 0x01.
/// Safety invariant: `mask[0]` (Left button) is always forced to 1 on the wire.
pub fn build_key_mask_write(endpoint: u8, mask: &[u8; 10]) -> [u8; PACKET_SIZE] {
    let mut safe_mask = *mask;
    safe_mask[0] = 1;
    let len_bytes = (safe_mask.len() as u16).to_le_bytes();
    let mut payload = [0u8; 16];
    payload[0] = CMD_WRITE_HANDLE;
    payload[1] = 0x01;
    payload[2] = len_bytes[0];
    payload[3] = len_bytes[1];
    payload[5] = 0x00;
    payload[6..16].copy_from_slice(&safe_mask);
    new_packet(endpoint, &payload)
}

/// Key Assignment Resource 0x02: Step 3 Close handle 0x01.
pub fn build_key_mask_close(endpoint: u8) -> [u8; PACKET_SIZE] {
    new_packet(endpoint, &[CMD_CLOSE_HANDLE, 0x01, 0x01])
}

/// Slipstream Resource 0x24 enumeration: Open handle 0x00 on resource 0x24.
pub fn build_slipstream_devices_open() -> [u8; PACKET_SIZE] {
    new_packet(ENDPOINT_DONGLE, &[CMD_OPEN_HANDLE, 0x00, RESOURCE_SLIPSTREAM_DEVICES])
}

/// Slipstream Resource 0x24 enumeration: Prepare/probe handle 0x00 on resource 0x24.
pub fn build_slipstream_devices_probe() -> [u8; PACKET_SIZE] {
    new_packet(ENDPOINT_DONGLE, &[CMD_PROBE_HANDLE, 0x00, RESOURCE_SLIPSTREAM_DEVICES])
}

/// Slipstream Resource 0x24 enumeration: Read handle 0x00.
pub fn build_slipstream_devices_read() -> [u8; PACKET_SIZE] {
    new_packet(ENDPOINT_DONGLE, &[CMD_READ_HANDLE, 0x00])
}

/// Slipstream Resource 0x24 enumeration: Close handle 0x00.
pub fn build_slipstream_devices_close() -> [u8; PACKET_SIZE] {
    new_packet(ENDPOINT_DONGLE, &[CMD_CLOSE_HANDLE, 0x01, 0x00])
}

/// Validates a standard Bragi reply (`reply[1] == expected_cmd && reply[2] == 0x00`).
pub fn validate_reply(reply: &[u8; PACKET_SIZE], expected_cmd: u8) -> Result<(), BragiError> {
    if reply[1] != expected_cmd {
        return Err(BragiError::UnexpectedCommand { expected: expected_cmd, actual: reply[1] });
    }
    match reply[2] {
        STATUS_OK => Ok(()),
        STATUS_ALREADY_OPEN => Err(BragiError::HandleAlreadyOpen),
        other => Err(BragiError::CommandStatus(other)),
    }
}

pub fn parse_battery_level(reply: &[u8; PACKET_SIZE]) -> Result<u8, BragiError> {
    validate_reply(reply, CMD_GET_PROPERTY)?;
    let raw = u16::from_le_bytes([reply[3], reply[4]]);
    let pct = (raw / 10).min(100) as u8;
    Ok(pct)
}

pub fn parse_battery_charge_status(reply: &[u8; PACKET_SIZE]) -> Result<BatteryChargeStatus, BragiError> {
    validate_reply(reply, CMD_GET_PROPERTY)?;
    Ok(BatteryChargeStatus::from_raw(reply[3]))
}

pub fn parse_pid(reply: &[u8; PACKET_SIZE]) -> Result<u16, BragiError> {
    validate_reply(reply, CMD_GET_PROPERTY)?;
    Ok(u16::from_le_bytes([reply[3], reply[4]]))
}

pub fn parse_firmware_version(reply: &[u8; PACKET_SIZE]) -> Result<FirmwareVersion, BragiError> {
    validate_reply(reply, CMD_GET_PROPERTY)?;
    Ok(FirmwareVersion { major: reply[3], minor: reply[4], build: u16::from_le_bytes([reply[5], reply[6]]) })
}

pub fn parse_device_mode(reply: &[u8; PACKET_SIZE]) -> Result<DeviceMode, BragiError> {
    validate_reply(reply, CMD_GET_PROPERTY)?;
    Ok(DeviceMode::from_raw(reply[3]))
}

pub fn parse_dpi(reply: &[u8; PACKET_SIZE]) -> Result<u16, BragiError> {
    validate_reply(reply, CMD_GET_PROPERTY)?;
    Ok(u16::from_le_bytes([reply[3], reply[4]]))
}

pub fn parse_polling_rate_hz(reply: &[u8; PACKET_SIZE]) -> Result<Option<u16>, BragiError> {
    validate_reply(reply, CMD_GET_PROPERTY)?;
    Ok(polling_rate_from_code(reply[3]))
}

/// Parses a Resource 0x24 read buffer from a Slipstream dongle into paired subdevices.
/// Matches OpenLinkHub `slipstream.go:getDevices`:
/// `buff[5]` = channel count, `buff[6..]` = packed entries
/// `[vid_lo, vid_hi, _, _, pid_lo, pid_hi, dev_type, id_len, id_bytes...]`.
pub fn parse_slipstream_subdevices(buff: &[u8]) -> Result<Vec<SlipstreamSubdevice>, BragiError> {
    if buff.len() < 6 {
        return Err(BragiError::MalformedResponse("buffer shorter than 6 bytes"));
    }
    let channels = buff[5];
    let data = &buff[6..];
    let mut pos = 0usize;
    let mut devices = Vec::with_capacity(channels as usize);

    for _ in 0..channels {
        if pos + 8 > data.len() {
            return Err(BragiError::MalformedResponse("truncated subdevice header in resource 0x24"));
        }
        let vendor_id = u16::from_le_bytes([data[pos], data[pos + 1]]);
        let product_id = u16::from_le_bytes([data[pos + 4], data[pos + 5]]);
        let device_type = data[pos + 6];
        let serial_len = data[pos + 7] as usize;
        if pos + 8 + serial_len > data.len() {
            return Err(BragiError::MalformedResponse("truncated subdevice serial in resource 0x24"));
        }
        let serial = String::from_utf8_lossy(&data[pos + 8..pos + 8 + serial_len]).trim_end_matches('\0').to_string();
        let endpoint = slipstream_subdevice_endpoint(channels, device_type);
        devices.push(SlipstreamSubdevice { vendor_id, product_id, device_type, endpoint, serial });
        pos += 8 + serial_len;
    }

    Ok(devices)
}

/// Parses a 64-byte HID Interface 2 notification packet into a typed event.
pub fn parse_interface2_notification(packet: &[u8; PACKET_SIZE]) -> Option<Interface2Event> {
    if packet[1] == 0x01 && packet[2] == 0x36 {
        let status = packet[4];
        let product_id = u16::from_le_bytes([packet[10], packet[11]]);
        return Some(Interface2Event::SlipstreamConnection { status, product_id });
    }
    if packet[1] == 0x02 || packet[1] == 0x09 || packet[1] == 0x05 {
        let raw_mask = u32::from_le_bytes([packet[2], packet[3], packet[4], packet[5]]);
        return Some(Interface2Event::ButtonState(ButtonMask(raw_mask)));
    }
    if packet[2] == PROP_BATTERY_LEVEL {
        let raw = u16::from_le_bytes([packet[4], packet[5]]);
        if raw > 0 {
            return Some(Interface2Event::BatteryLevel((raw / 10).min(100) as u8));
        }
    }
    if packet[2] == PROP_BATTERY_CHARGE {
        return Some(Interface2Event::ChargeStatus(BatteryChargeStatus::from_raw(packet[4])));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mode_and_heartbeat_packets() {
        let sw = build_software_mode(ENDPOINT_DIRECT);
        assert_eq!(&sw[0..5], &[0x08, 0x01, 0x03, 0x00, 0x02]);
        assert!(sw[5..].iter().all(|&b| b == 0));

        let hw = build_hardware_mode(ENDPOINT_SINGLE_SUBDEVICE);
        assert_eq!(&hw[0..5], &[0x09, 0x01, 0x03, 0x00, 0x01]);

        let hb = build_heartbeat(ENDPOINT_DIRECT);
        assert_eq!(&hb[0..2], &[0x08, 0x12]);
        assert!(hb[2..].iter().all(|&b| b == 0));

        let report = to_hid_write_report(&sw);
        assert_eq!(report.len(), 65);
        assert_eq!(report[0], 0x00);
        assert_eq!(&report[1..6], &[0x08, 0x01, 0x03, 0x00, 0x02]);
    }

    #[test]
    fn test_dpi_and_polling_rate_packets() {
        let dx = build_set_dpi_x(ENDPOINT_SINGLE_SUBDEVICE, 800).unwrap();
        assert_eq!(&dx[0..6], &[0x09, 0x01, 0x21, 0x00, 0x20, 0x03]);
        let dy = build_set_dpi_y(ENDPOINT_SINGLE_SUBDEVICE, 26_000).unwrap();
        assert_eq!(&dy[0..6], &[0x09, 0x01, 0x22, 0x00, 0x90, 0x65]);

        assert!(build_set_dpi_x(ENDPOINT_DIRECT, 50).is_err());
        assert!(build_set_dpi_x(ENDPOINT_DIRECT, 26_001).is_err());

        let pr = build_set_polling_rate(ENDPOINT_DIRECT, 1000).unwrap();
        assert_eq!(&pr[0..6], &[0x08, 0x01, 0x01, 0x00, 0x04, 0x00]);
        assert!(build_set_polling_rate(ENDPOINT_DIRECT, 333).is_err());
    }

    #[test]
    fn test_key_mask_packets_and_left_button_invariant() {
        let mask = build_10byte_key_mask(&[
            MouseButton::Left,
            MouseButton::Forward,
            MouseButton::DpiUp,
            MouseButton::DpiDown,
            MouseButton::ProfileUp,
            MouseButton::ProfileDown,
        ]);
        assert_eq!(mask, [1, 1, 1, 0, 1, 0, 0, 0, 0, 1]);

        let open = build_key_mask_open(0x09);
        assert_eq!(&open[0..4], &[0x09, 0x0d, 0x01, 0x02]);

        let tampered = [0u8; 10];
        let write = build_key_mask_write(0x09, &tampered);
        assert_eq!(&write[0..7], &[0x09, 0x06, 0x01, 0x0a, 0x00, 0x00, 0x00]);
        assert_eq!(write[7], 1, "Left button MUST always be 1 on the wire");
        assert_eq!(&write[8..17], &[0u8; 9]);

        let close = build_key_mask_close(0x09);
        assert_eq!(&close[0..4], &[0x09, 0x05, 0x01, 0x01]);
    }

    #[test]
    fn test_reply_validation_and_parsers() {
        let mut batt_reply = [0u8; PACKET_SIZE];
        batt_reply[0] = 0x09;
        batt_reply[1] = CMD_GET_PROPERTY;
        batt_reply[2] = STATUS_OK;
        batt_reply[3] = 0x52;
        batt_reply[4] = 0x03;
        assert_eq!(parse_battery_level(&batt_reply).unwrap(), 85);

        let mut charge_reply = [0u8; PACKET_SIZE];
        charge_reply[1] = CMD_GET_PROPERTY;
        charge_reply[2] = STATUS_OK;
        charge_reply[3] = 0x02;
        assert_eq!(parse_battery_charge_status(&charge_reply).unwrap(), BatteryChargeStatus::Charging);

        let mut fw_reply = [0u8; PACKET_SIZE];
        fw_reply[1] = CMD_GET_PROPERTY;
        fw_reply[2] = STATUS_OK;
        fw_reply[3] = 5;
        fw_reply[4] = 14;
        fw_reply[5] = 0x80;
        fw_reply[6] = 0x00;
        let fw = parse_firmware_version(&fw_reply).unwrap();
        assert_eq!(fw.to_string(), "5.14.128");

        let pid_req = build_get_pid(ENDPOINT_SINGLE_SUBDEVICE);
        assert_eq!(&pid_req[0..3], &[0x09, CMD_GET_PROPERTY, PROP_PID]);
        let mut pid_reply = [0u8; PACKET_SIZE];
        pid_reply[0] = ENDPOINT_SINGLE_SUBDEVICE;
        pid_reply[1] = CMD_GET_PROPERTY;
        pid_reply[2] = STATUS_OK;
        pid_reply[3] = 0x32;
        pid_reply[4] = 0x2b;
        assert_eq!(parse_pid(&pid_reply).unwrap(), IRONCLAW_SE_PID);

        let mut already_open = [0u8; PACKET_SIZE];
        already_open[1] = CMD_OPEN_HANDLE;
        already_open[2] = STATUS_ALREADY_OPEN;
        assert_eq!(validate_reply(&already_open, CMD_OPEN_HANDLE), Err(BragiError::HandleAlreadyOpen));

        let mut bad_cmd = [0u8; PACKET_SIZE];
        bad_cmd[1] = 0x99;
        bad_cmd[2] = 0x00;
        assert!(matches!(
            validate_reply(&bad_cmd, CMD_GET_PROPERTY),
            Err(BragiError::UnexpectedCommand { expected: CMD_GET_PROPERTY, actual: 0x99 })
        ));
    }

    #[test]
    fn test_slipstream_subdevice_enumeration_parser() {
        let mut buf = vec![0u8; 64];
        buf[5] = 1;
        buf[6] = 0x1c;
        buf[7] = 0x1b;
        buf[10] = 0x32;
        buf[11] = 0x2b;
        buf[12] = 0x02;
        buf[13] = 4;
        buf[14..18].copy_from_slice(b"SE01");

        let devs = parse_slipstream_subdevices(&buf).unwrap();
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].vendor_id, CORSAIR_VID);
        assert_eq!(devs[0].product_id, IRONCLAW_SE_PID);
        assert_eq!(devs[0].endpoint, ENDPOINT_SINGLE_SUBDEVICE);
        assert_eq!(devs[0].serial, "SE01");

        assert_eq!(slipstream_subdevice_endpoint(2, 2), 0x0a);
        assert_eq!(slipstream_subdevice_endpoint(1, 2), 0x09);
    }

    #[test]
    fn test_button_mask_diff_and_interface2_parsing() {
        let mut pkt = [0u8; PACKET_SIZE];
        pkt[0] = 0x02;
        pkt[1] = 0x02;
        pkt[2] = 0x28;
        let evt = parse_interface2_notification(&pkt).unwrap();
        let mask1 = match evt {
            Interface2Event::ButtonState(m) => m,
            other => panic!("unexpected event: {other:?}"),
        };
        assert!(mask1.is_pressed(MouseButton::Forward));
        assert!(mask1.is_pressed(MouseButton::DpiUp));
        assert!(!mask1.is_pressed(MouseButton::Left));

        let d1 = ButtonMask::diff(ButtonMask(0), mask1);
        assert_eq!(d1.pressed, vec![MouseButton::Forward, MouseButton::DpiUp]);
        assert!(d1.released.is_empty());

        let mask2 = ButtonMask(MouseButton::DpiUp.bit() | MouseButton::Option.bit());
        let d2 = ButtonMask::diff(mask1, mask2);
        assert_eq!(d2.pressed, vec![MouseButton::Option]);
        assert_eq!(d2.released, vec![MouseButton::Forward]);
    }

    #[test]
    fn test_normalize_hid_read_report() {
        let mut raw65 = [0u8; 65];
        raw65[0] = 0x00;
        raw65[1] = 0x08;
        raw65[2] = 0x02;
        let norm = normalize_hid_read_report(&raw65).unwrap();
        assert_eq!(norm[0], 0x08);
        assert_eq!(norm[1], 0x02);

        let mut raw64 = [0u8; 64];
        raw64[0] = 0x09;
        raw64[1] = 0x12;
        let norm2 = normalize_hid_read_report(&raw64).unwrap();
        assert_eq!(norm2[0], 0x09);
        assert_eq!(norm2[1], 0x12);
    }
}
