//! The bridge between the MCP server (`perihub-mcp`) and PeriHub's device workers.
//!
//! [`ManagerBackend`] is the real `DeviceBackend`: it uses [`Manager`], which owns the mouse's
//! worker thread, so the MCP server and the window never open the same device twice and every
//! request is serialized on the worker. The MCP tool definitions and the write policy live in
//! `perihub-mcp`; this module only translates the six v1 tools to `MouseTask` calls.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, SocketAddr};

use perihub_mcp::{
    ActiveProfile, BatteryInfo, DeviceBackend, DpiInfo, HttpServer, ProfileInfo, ProfileList, SetDpiRequest,
    SetDpiResult, SwitchResult,
};

use crate::config::BackupEntry;
use crate::hidpp::BatteryState;
use crate::manager::Manager;
use crate::mouse::{MouseInfo, MouseProfile, MouseState, MouseTask};
use crate::worker::Worker;

#[derive(Clone)]
pub struct ManagerBackend {
    manager: Manager,
}

impl ManagerBackend {
    pub fn new(manager: Manager) -> Self {
        Self { manager }
    }

    fn mouse(&self) -> Result<Worker<MouseTask>, String> {
        self.manager.mouse().map_err(|error| error.to_string())
    }

    fn connected_info(&self) -> Result<MouseInfo, String> {
        self.manager.status().mouse.ok_or_else(|| "no mouse that PeriHub fully supports is connected".to_string())
    }

    fn state(&self) -> Result<(MouseInfo, MouseState), String> {
        let info = self.connected_info()?;
        let state = self.mouse()?.call(|mouse| mouse.state()).map_err(|error| error.to_string())?;
        Ok((info, state))
    }
}

fn device_label(info: &MouseInfo) -> String {
    format!("Logitech {}", info.model)
}

fn profile_info(profile: &MouseProfile, active: u8) -> ProfileInfo {
    let settings = &profile.settings;
    let dpi = settings
        .dpi_levels
        .get(settings.default_dpi_index as usize)
        .copied()
        .or_else(|| settings.dpi_levels.first().copied());
    ProfileInfo {
        id: profile.number.to_string(),
        label: format!("Profile {}", profile.number),
        active: profile.number == active,
        enabled: profile.enabled,
        dpi,
        dpi_levels: settings.dpi_levels.clone(),
    }
}

fn profile_number(id: &str) -> Result<u8, String> {
    let trimmed = id.trim();
    let digits = trimmed.strip_prefix("profile ").or_else(|| trimmed.strip_prefix("profile-")).unwrap_or(trimmed);
    digits
        .parse::<u8>()
        .ok()
        .filter(|number| *number >= 1)
        .ok_or_else(|| {
            format!(
                "profile '{id}' is not a Logitech onboard profile number; use an id from list_profiles (names such as normal/lol belong to the Ironclaw app-profile backend, which is not wired to MCP v1 yet)"
            )
        })
}

fn newest_new_backup(before: &HashSet<String>, after: Vec<BackupEntry>) -> Option<String> {
    after.into_iter().find(|entry| !before.contains(&entry.id)).map(|entry| entry.id)
}

struct PersistReport {
    backup: Option<String>,
    verified: bool,
    failure: Option<String>,
}

impl DeviceBackend for ManagerBackend {
    fn get_battery(&self, refresh: bool) -> Result<BatteryInfo, String> {
        let info = self.connected_info()?;
        let device = device_label(&info);
        let id = format!("mouse:{:04x}", info.product_id);
        if !refresh && let Some(entry) = crate::battery::entries().into_iter().find(|entry| entry.id == id) {
            return Ok(BatteryInfo {
                device,
                percent: entry.percent,
                charging: entry.charging,
                full: entry.full,
                estimated: false,
                from_cache: true,
            });
        }
        let live = self.mouse()?.call(|mouse| mouse.live()).map_err(|error| error.to_string())?;
        let Some(battery) = live.battery else {
            return Err(format!("{device} does not report a battery"));
        };
        Ok(BatteryInfo {
            device,
            percent: battery.percent,
            charging: battery.state == BatteryState::Charging,
            full: battery.state == BatteryState::Full,
            estimated: battery.estimated,
            from_cache: false,
        })
    }

    fn get_active_profile(&self) -> Result<ActiveProfile, String> {
        let (info, state) = self.state()?;
        let active = state.active_profile;
        let profile = state
            .profiles
            .iter()
            .find(|profile| profile.number == active)
            .map(|profile| profile_info(profile, active))
            .ok_or_else(|| format!("the active profile {active} is not in the mouse's profile list"))?;
        Ok(ActiveProfile {
            device: device_label(&info),
            profile,
            active_dpi_index: state.active_dpi_index,
            current_dpi: state.current_dpi,
            sync_state: None,
            device_mode: None,
        })
    }

    fn list_profiles(&self) -> Result<ProfileList, String> {
        let (info, state) = self.state()?;
        Ok(ProfileList {
            device: device_label(&info),
            profiles: state.profiles.iter().map(|profile| profile_info(profile, state.active_profile)).collect(),
        })
    }

    fn switch_profile(&self, profile: &str) -> Result<SwitchResult, String> {
        let info = self.connected_info()?;
        let number = profile_number(profile)?;
        let state = self.mouse()?.call(|mouse| mouse.state()).map_err(|error| error.to_string())?;
        let from = state.active_profile;
        let target = state
            .profiles
            .iter()
            .find(|profile| profile.number == number)
            .ok_or_else(|| format!("there is no profile {number} on this mouse"))?;
        if !target.enabled {
            return Err(format!("profile {number} is disabled on the mouse"));
        }
        let worker = self.mouse()?;
        let result = worker
            .call(move |mouse| {
                mouse.set_active_profile(number)?;
                mouse.active_profile()
            })
            .map_err(|error| error.to_string());
        match result {
            Ok(read_back) if read_back == number => Ok(SwitchResult {
                device: device_label(&info),
                from_profile: from.to_string(),
                to_profile: number.to_string(),
                verified: true,
                backup: from.to_string(),
            }),
            Ok(read_back) => {
                let restore = worker.call(move |mouse| mouse.set_active_profile(from));
                let restore_note = match restore {
                    Ok(()) => format!("profile {from} was put back"),
                    Err(error) => format!("putting profile {from} back failed: {error}"),
                };
                Err(format!(
                    "the mouse read back profile {read_back} after switching to {number}, not {number}: {restore_note}"
                ))
            }
            Err(error) => Err(error),
        }
    }

    fn get_dpi(&self) -> Result<DpiInfo, String> {
        let (info, state) = self.state()?;
        let profile =
            state.profiles.iter().find(|profile| profile.number == state.active_profile).ok_or_else(|| {
                format!("the active profile {} is not in the mouse's profile list", state.active_profile)
            })?;
        Ok(DpiInfo {
            device: device_label(&info),
            profile: profile.number.to_string(),
            current_dpi: state.current_dpi,
            active_dpi_index: state.active_dpi_index,
            dpi_levels: profile.settings.dpi_levels.clone(),
        })
    }

    fn set_dpi(&self, request: SetDpiRequest) -> Result<SetDpiResult, String> {
        let info = self.connected_info()?;
        let device = device_label(&info);
        let worker = self.mouse()?;
        let state = worker.call(|mouse| mouse.state()).map_err(|error| error.to_string())?;
        let active = state.active_profile;
        let target = match (request.profile.as_deref(), request.persist) {
            (Some(profile), _) => profile_number(profile)?,
            // Persistent writes prefer an enabled profile that is not the active one.
            (None, true) => state
                .profiles
                .iter()
                .find(|profile| profile.enabled && profile.number != active)
                .map(|profile| profile.number)
                .unwrap_or(active),
            (None, false) => active,
        };
        let target_profile = state
            .profiles
            .iter()
            .find(|profile| profile.number == target)
            .ok_or_else(|| format!("there is no profile {target} on this mouse"))?;
        let levels = target_profile.settings.dpi_levels.clone();
        let default_index = target_profile.settings.default_dpi_index as usize;
        let previous_dpi = levels.get(default_index).copied().unwrap_or(state.current_dpi);
        let active_profile = active.to_string();
        let active_profile_untouched = target != active;

        if !request.persist {
            if target != active {
                return Err(format!(
                    "a RAM preview only applies to the active profile ({active}); use persist=true to write profile {target}"
                ));
            }
            worker.call(move |mouse| mouse.preview_dpi(request.dpi)).map_err(|error| error.to_string())?;
            let read_back =
                worker.call(|mouse| mouse.state().map(|state| state.current_dpi)).map_err(|error| error.to_string());
            match read_back {
                Ok(read_back) if read_back == request.dpi => Ok(SetDpiResult {
                    device,
                    profile: target.to_string(),
                    previous_dpi,
                    dpi: request.dpi,
                    persisted: false,
                    verified: true,
                    scope: "active_profile_preview".into(),
                    backup: Some(format!("active profile {target}: previous DPI {previous_dpi} (RAM preview)")),
                    active_profile,
                    active_profile_untouched,
                }),
                Ok(read_back) => {
                    let revert = worker.call(move |mouse| mouse.preview_dpi(previous_dpi));
                    let revert_note = match revert {
                        Ok(()) => format!("the previous preview {previous_dpi} was put back"),
                        Err(error) => format!("putting preview {previous_dpi} back failed: {error}"),
                    };
                    Err(format!("the mouse read back DPI {read_back}, expected {}: {revert_note}", request.dpi))
                }
                Err(error) => {
                    let _ = worker.call(move |mouse| mouse.preview_dpi(previous_dpi));
                    Err(error)
                }
            }
        } else {
            if info.experimental {
                return Err(
                    "MCP will not save to a mouse whose saves are experimental (a receiver, Bluetooth, or an untested \
                     memory format): use PeriHub's window so the undo countdown can be shown. Connect the mouse with \
                     its cable, or use the window."
                        .into(),
                );
            }
            if !info.writable {
                return Err(format!("{device} cannot be written by PeriHub yet"));
            }
            if !target_profile.enabled {
                return Err(format!("profile {target} is disabled on the mouse"));
            }
            let mut settings = target_profile.settings.clone();
            let Some(level) = settings.dpi_levels.get_mut(default_index) else {
                return Err(format!("profile {target} has no default DPI level to change"));
            };
            *level = request.dpi;
            let report = worker
                .call(move |mouse| {
                    let before: HashSet<String> = mouse.backups().into_iter().map(|entry| entry.id).collect();
                    let written = mouse.save_profile(target, &settings);
                    let backup = newest_new_backup(&before, mouse.backups());
                    match written {
                        Ok(state) => {
                            let read_back = state
                                .profiles
                                .iter()
                                .find(|profile| profile.number == target)
                                .and_then(|profile| profile.settings.dpi_levels.get(default_index).copied());
                            if read_back == Some(request.dpi) {
                                Ok(PersistReport { backup, verified: true, failure: None })
                            } else {
                                let failure = format!(
                                    "the mouse read back DPI {read_back:?} for profile {target}, expected {}",
                                    request.dpi
                                );
                                let note = match &backup {
                                    Some(id) => match mouse.restore_backup(id) {
                                        Ok(_) => format!("; backup {id} was put back"),
                                        Err(error) => format!("; putting backup {id} back failed: {error}"),
                                    },
                                    None => "; no backup id was found to put back".into(),
                                };
                                Ok(PersistReport { backup, verified: false, failure: Some(format!("{failure}{note}")) })
                            }
                        }
                        Err(error) => {
                            let note = match &backup {
                                Some(id) => match mouse.restore_backup(id) {
                                    Ok(_) => format!("; backup {id} was put back"),
                                    Err(restore_error) => {
                                        format!("; putting backup {id} back failed: {restore_error}")
                                    }
                                },
                                None => String::new(),
                            };
                            Ok(PersistReport { backup, verified: false, failure: Some(format!("{error}{note}")) })
                        }
                    }
                })
                .map_err(|error| error.to_string())?;
            if let Some(failure) = report.failure {
                return Err(failure);
            }
            Ok(SetDpiResult {
                device,
                profile: target.to_string(),
                previous_dpi,
                dpi: request.dpi,
                persisted: true,
                verified: report.verified,
                scope: "profile_memory".into(),
                backup: report.backup,
                active_profile,
                active_profile_untouched,
            })
        }
    }
}

/// Starts the MCP HTTP server for PeriHub's manager. Only a loopback host is accepted.
pub fn serve(manager: Manager, host: &str, port: u16) -> io::Result<HttpServer> {
    let ip: IpAddr = host.parse().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the MCP host must be a loopback IP address such as 127.0.0.1, not {host:?}"),
        )
    })?;
    if !ip.is_loopback() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the MCP server binds to loopback only, not {ip}"),
        ));
    }
    perihub_mcp::serve_http(ManagerBackend::new(manager), SocketAddr::new(ip, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_ids_are_numbers_with_optional_profile_prefix() {
        assert_eq!(profile_number("2"), Ok(2));
        assert_eq!(profile_number(" profile 2 "), Ok(2));
        assert_eq!(profile_number("profile-3"), Ok(3));
        assert!(profile_number("0").is_err());
        assert!(profile_number("normal").unwrap_err().contains("Logitech onboard profile number"));
    }

    #[test]
    fn a_new_backup_is_the_one_that_was_not_there_before() {
        let before: HashSet<String> = ["old".to_string()].into_iter().collect();
        let after = vec![
            BackupEntry { id: "new".into(), created: 2, label: "profile2".into() },
            BackupEntry { id: "old".into(), created: 1, label: "profile2".into() },
        ];
        assert_eq!(newest_new_backup(&before, after).as_deref(), Some("new"));
    }
}
