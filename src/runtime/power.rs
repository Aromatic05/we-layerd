use std::{fs, path::Path};

/// Unknown deliberately has no effect on playback (e.g. on desktops or containers).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum PowerState {
    #[default]
    Unknown,
    Ac,
    Battery,
}

impl PowerState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Ac => "ac",
            Self::Battery => "battery",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PowerReading {
    pub(crate) state: PowerState,
    pub(crate) battery_percent: Option<u8>,
}

/// Read the kernel's power-supply state without depending on a desktop power daemon.
/// An unreadable or incomplete sysfs never causes an aggressive power policy.
#[cfg(test)]
pub(crate) fn detect_power_state(root: &Path) -> PowerState {
    detect_power_reading(root).state
}

pub(crate) fn detect_power_reading(root: &Path) -> PowerReading {
    let Ok(entries) = fs::read_dir(root) else {
        return PowerReading::default();
    };
    let mut charger_seen = false;
    let mut charger_online = false;
    let mut battery_present = false;
    let mut battery_discharging = false;
    let mut battery_charging = false;
    let mut capacity_sum: u32 = 0;
    let mut capacity_count: u32 = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = fs::read_to_string(path.join("type")) else {
            continue;
        };
        match kind.trim() {
            "Battery" => {
                if fs::read_to_string(path.join("present"))
                    .is_ok_and(|present| present.trim() == "0")
                {
                    continue;
                }
                battery_present = true;
                if let Ok(status) = fs::read_to_string(path.join("status")) {
                    battery_discharging |= status.trim() == "Discharging";
                    battery_charging |= status.trim() == "Charging";
                }
                if let Ok(capacity) = fs::read_to_string(path.join("capacity")) {
                    if let Ok(value) = capacity.trim().parse::<u8>() {
                        capacity_sum += u32::from(value.min(100));
                        capacity_count += 1;
                    }
                }
            }
            "Mains" | "USB" | "USB_C" | "USB_PD" | "USB_DCP" | "USB_CDP" | "USB_ACA" => {
                if let Ok(online) = fs::read_to_string(path.join("online")) {
                    charger_seen = true;
                    charger_online |= online.trim() == "1";
                }
            }
            _ => {}
        }
    }

    let state = if charger_online || battery_charging {
        PowerState::Ac
    } else if battery_present && (battery_discharging || charger_seen) {
        PowerState::Battery
    } else {
        PowerState::Unknown
    };
    let battery_percent = (capacity_count > 0).then(|| (capacity_sum / capacity_count) as u8);
    PowerReading { state, battery_percent }
}

pub(crate) fn detect_system_power_reading() -> PowerReading {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
            return PowerReading::default();
        }
        let state = match status.ACLineStatus {
            1 => PowerState::Ac,
            0 => PowerState::Battery,
            _ => PowerState::Unknown,
        };
        let battery_percent =
            (status.BatteryLifePercent <= 100).then_some(status.BatteryLifePercent);
        PowerReading { state, battery_percent }
    }
    #[cfg(not(target_os = "windows"))]
    {
        detect_power_reading(Path::new("/sys/class/power_supply"))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{detect_power_state, PowerState};

    #[test]
    fn plugged_and_unplugged_states() {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root =
            std::env::temp_dir().join(format!("we-layerd-power-{}-{unique}", std::process::id()));
        let battery = root.join("BAT0");
        let charger = root.join("AC0");
        fs::create_dir_all(&battery).unwrap();
        fs::create_dir_all(&charger).unwrap();
        fs::write(battery.join("type"), "Battery\n").unwrap();
        fs::write(battery.join("status"), "Discharging\n").unwrap();
        fs::write(battery.join("capacity"), "18\n").unwrap();
        fs::write(charger.join("type"), "Mains\n").unwrap();
        fs::write(charger.join("online"), "0\n").unwrap();
        assert_eq!(detect_power_state(&root), PowerState::Battery);
        let reading = super::detect_power_reading(&root);
        assert_eq!(reading.state, PowerState::Battery);
        assert_eq!(reading.battery_percent, Some(18));
        fs::write(charger.join("online"), "1\n").unwrap();
        assert_eq!(detect_power_state(&root), PowerState::Ac);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(detect_power_state(&root), PowerState::Unknown);
    }
}
