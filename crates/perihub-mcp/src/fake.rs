use std::sync::Mutex;

use crate::backend::{
    ActiveProfile, BatteryInfo, DeviceBackend, DpiInfo, ProfileInfo, ProfileList, SetDpiRequest, SetDpiResult,
    StatusInfo, SwitchResult,
};

struct State {
    device: String,
    percent: u8,
    charging: bool,
    active: String,
    profiles: Vec<ProfileInfo>,
    current_dpi: u16,
    mismatch_next_write: bool,
}

/// A fake device for the protocol tests: enough state to exercise reads, switches and the DPI write
/// policy (prefer an inactive profile, back up, read back, restore on a mismatch).
pub struct FakeDevice {
    state: Mutex<State>,
}

impl FakeDevice {
    pub fn new() -> Self {
        let profiles = vec![
            ProfileInfo {
                id: "normal".into(),
                label: "Normal".into(),
                active: true,
                enabled: true,
                dpi: Some(800),
                dpi_levels: vec![800],
            },
            ProfileInfo {
                id: "lol".into(),
                label: "League of Legends".into(),
                active: false,
                enabled: true,
                dpi: Some(800),
                dpi_levels: vec![800],
            },
        ];
        Self {
            state: Mutex::new(State {
                device: "Fake Mouse".into(),
                percent: 80,
                charging: false,
                active: "normal".into(),
                profiles,
                current_dpi: 800,
                mismatch_next_write: false,
            }),
        }
    }

    pub fn fail_next_readback(&self) {
        self.state.lock().unwrap().mismatch_next_write = true;
    }

    pub fn profile_dpi(&self, id: &str) -> Option<u16> {
        self.state.lock().unwrap().profiles.iter().find(|p| p.id == id).and_then(|p| p.dpi)
    }

    pub fn active(&self) -> String {
        self.state.lock().unwrap().active.clone()
    }

    fn active_profile(state: &State) -> &ProfileInfo {
        state.profiles.iter().find(|p| p.id == state.active).unwrap()
    }
}

impl Default for FakeDevice {
    fn default() -> Self {
        Self::new()
    }
}

impl DeviceBackend for FakeDevice {
    fn get_battery(&self, refresh: bool) -> Result<BatteryInfo, String> {
        let state = self.state.lock().unwrap();
        Ok(BatteryInfo {
            device: state.device.clone(),
            percent: state.percent,
            charging: state.charging,
            full: false,
            estimated: false,
            from_cache: !refresh,
        })
    }

    fn get_active_profile(&self) -> Result<ActiveProfile, String> {
        let state = self.state.lock().unwrap();
        let profile = Self::active_profile(&state).clone();
        Ok(ActiveProfile {
            device: state.device.clone(),
            active_dpi_index: 0,
            current_dpi: state.current_dpi,
            profile,
            sync_state: Some("verified".into()),
            device_mode: Some("software".into()),
        })
    }

    fn switch_profile(&self, profile: &str) -> Result<SwitchResult, String> {
        let mut state = self.state.lock().unwrap();
        let Some(target) = state.profiles.iter().find(|p| p.id == profile).cloned() else {
            return Err(format!("there is no profile called '{profile}'"));
        };
        if !target.enabled {
            return Err(format!("profile '{profile}' is disabled"));
        }
        let from = state.active.clone();
        state.active = profile.to_string();
        for p in &mut state.profiles {
            p.active = p.id == profile;
        }
        state.current_dpi = target.dpi.unwrap_or(state.current_dpi);
        // Reading the active profile back, as the real backend does.
        let read_back = state.profiles.iter().find(|p| p.id == state.active).map(|p| p.id.clone());
        if read_back.as_deref() != Some(profile) {
            return Err("the active profile read back differently from what was switched".into());
        }
        Ok(SwitchResult {
            device: state.device.clone(),
            from_profile: from.clone(),
            to_profile: profile.to_string(),
            verified: true,
            backup: from,
        })
    }

    fn get_dpi(&self) -> Result<DpiInfo, String> {
        let state = self.state.lock().unwrap();
        let profile = Self::active_profile(&state);
        Ok(DpiInfo {
            device: state.device.clone(),
            profile: profile.id.clone(),
            current_dpi: state.current_dpi,
            active_dpi_index: 0,
            dpi_levels: profile.dpi_levels.clone(),
        })
    }

    fn set_dpi(&self, request: SetDpiRequest) -> Result<SetDpiResult, String> {
        let mut state = self.state.lock().unwrap();
        let active = state.active.clone();
        let target = match (&request.profile, request.persist) {
            (Some(profile), _) => profile.clone(),
            // Prefer an enabled inactive profile when a persistent write names no profile.
            (None, true) => state
                .profiles
                .iter()
                .find(|p| p.enabled && p.id != active)
                .map(|p| p.id.clone())
                .unwrap_or_else(|| active.clone()),
            (None, false) => active.clone(),
        };
        let Some(target_index) = state.profiles.iter().position(|p| p.id == target) else {
            return Err(format!("there is no profile called '{target}'"));
        };
        if request.persist && !state.profiles[target_index].enabled {
            return Err(format!("profile '{target}' is disabled"));
        }
        if !request.persist && target != active {
            return Err(format!(
                "a RAM preview only applies to the active profile ('{active}'); use persist=true to write profile '{target}'"
            ));
        }

        let previous_dpi = if request.persist {
            state.profiles[target_index].dpi.unwrap_or(state.current_dpi)
        } else {
            state.current_dpi
        };
        let backup = if request.persist {
            // Snapshot of the target profile before the write.
            let snapshot = state.profiles[target_index].clone();
            Some(serde_json::to_string(&snapshot).unwrap())
        } else {
            Some(format!("active dpi {previous_dpi}"))
        };
        if request.persist {
            state.profiles[target_index].dpi = Some(request.dpi);
            state.profiles[target_index].dpi_levels = vec![request.dpi];
            if target == active {
                state.current_dpi = request.dpi;
            }
        } else {
            state.current_dpi = request.dpi;
        }

        // The device (or the fake's injected fault) decides what the read-back shows.
        let mismatch = std::mem::replace(&mut state.mismatch_next_write, false);
        let read_back = if mismatch {
            previous_dpi
        } else if request.persist {
            state.profiles[target_index].dpi.unwrap_or(0)
        } else {
            state.current_dpi
        };
        if read_back != request.dpi {
            // Put the backup back. For this fake the backup is the old value, not a serialized file.
            if request.persist {
                let blob = backup.as_deref().unwrap();
                let snapshot: ProfileInfo = serde_json::from_str(blob).unwrap();
                state.profiles[target_index] = snapshot;
                if target == active {
                    state.current_dpi = previous_dpi;
                }
            } else {
                state.current_dpi = previous_dpi;
            }
            return Err(format!(
                "DPI read-back was {read_back}, expected {}: the previous value {previous_dpi} was restored",
                request.dpi
            ));
        }

        Ok(SetDpiResult {
            device: state.device.clone(),
            profile: target.clone(),
            previous_dpi,
            dpi: request.dpi,
            persisted: request.persist,
            verified: true,
            scope: if request.persist { "profile_memory".into() } else { "active_profile_preview".into() },
            backup,
            active_profile: active.clone(),
            active_profile_untouched: target != active,
        })
    }

    fn list_profiles(&self) -> Result<ProfileList, String> {
        let state = self.state.lock().unwrap();
        Ok(ProfileList { device: state.device.clone(), profiles: state.profiles.clone() })
    }

    fn get_status(&self) -> Result<StatusInfo, String> {
        let state = self.state.lock().unwrap();
        let profile = Self::active_profile(&state).clone();
        Ok(StatusInfo {
            backend: "fake".into(),
            connected: true,
            device: Some(state.device.clone()),
            active_profile: Some(profile.id.clone()),
            profile: Some(profile),
            current_dpi: Some(state.current_dpi),
            connection: Some("fake".into()),
            sync_state: Some("verified".into()),
            applied_verified: Some(true),
            mode_loss_count: Some(0),
            ..StatusInfo::default()
        })
    }
}
