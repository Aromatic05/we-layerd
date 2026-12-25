use std::collections::BTreeMap;

use we_core::{
    config::{OutputBinding, SceneAppearance, SceneConfig, SceneDay, ScenePower},
    profile::apply_profile_to_outputs,
    scenes::{matching_scene_for, SceneConditions},
    solar::SolarContext,
};

use crate::{config::Config, runtime::power::PowerState};

#[derive(Clone, Copy, Debug)]
pub(crate) struct LocalTime {
    pub(crate) minute: u16,
    /// C localtime convention: Sunday = 0.
    pub(crate) weekday: u8,
    /// 1-based day of year (`1..=366`).
    pub(crate) day_of_year: u16,
    /// Local timezone offset from UTC in minutes.
    pub(crate) utc_offset_minutes: i32,
}

impl LocalTime {
    pub(crate) fn now() -> Option<Self> {
        // The clock is consulted only by the policy scheduler, never on the render path.
        #[cfg(unix)]
        {
        let mut seconds: libc::time_t = 0;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { libc::time(&mut seconds) } < 0
            || unsafe { libc::localtime_r(&seconds, &mut tm) }.is_null()
        {
            return None;
        }
        Some(Self {
            minute: tm.tm_hour as u16 * 60 + tm.tm_min as u16,
            weekday: tm.tm_wday as u8,
            day_of_year: (tm.tm_yday.max(0) as u16).saturating_add(1),
            utc_offset_minutes: (tm.tm_gmtoff / 60) as i32,
        })
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::{
                Foundation::SYSTEMTIME,
                System::{
                    SystemInformation::GetLocalTime,
                    Time::{
                        GetTimeZoneInformation, TIME_ZONE_INFORMATION,
                    },
                },
            };
            const TIME_ZONE_ID_STANDARD: u32 = 1;
            const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
            let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
            unsafe { GetLocalTime(&mut st) };
            let mut tzi: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
            let tz_id = unsafe { GetTimeZoneInformation(&mut tzi) };
            let bias = match tz_id {
                TIME_ZONE_ID_DAYLIGHT => tzi.Bias + tzi.DaylightBias,
                TIME_ZONE_ID_STANDARD => tzi.Bias + tzi.StandardBias,
                _ => tzi.Bias,
            };
            let is_leap =
                (st.wYear % 4 == 0 && st.wYear % 100 != 0) || (st.wYear % 400 == 0);
            const MONTH_STARTS: [u16; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
            let month_idx = (st.wMonth.saturating_sub(1) as usize).min(11);
            let leap_bonus = if is_leap && st.wMonth > 2 { 1 } else { 0 };
            let day_of_year = MONTH_STARTS[month_idx] + leap_bonus + st.wDay;
            Some(Self {
                minute: st.wHour * 60 + st.wMinute,
                weekday: (st.wDayOfWeek % 7) as u8,
                day_of_year,
                utc_offset_minutes: -bias,
            })
        }
    }
}

pub(crate) fn selected_profile<'a>(
    scenes: &'a SceneConfig,
    time: LocalTime,
    power: PowerState,
    appearance: Option<SceneAppearance>,
    connected_outputs: &[String],
) -> Option<(usize, &'a str)> {
    let weekday = match time.weekday {
        0 => SceneDay::Sun,
        1 => SceneDay::Mon,
        2 => SceneDay::Tue,
        3 => SceneDay::Wed,
        4 => SceneDay::Thu,
        5 => SceneDay::Fri,
        6 => SceneDay::Sat,
        _ => return None,
    };
    let power = match power {
        PowerState::Ac => Some(ScenePower::Ac),
        PowerState::Battery => Some(ScenePower::Battery),
        PowerState::Unknown => None,
    };
    let solar = scenes.latitude.zip(scenes.longitude).map(|(latitude, longitude)| SolarContext {
        day_of_year: time.day_of_year,
        utc_offset_minutes: time.utc_offset_minutes,
        latitude,
        longitude,
    });
    matching_scene_for(
        scenes,
        SceneConditions {
            minute: time.minute,
            weekday,
            power,
            appearance,
            solar,
            connected_outputs,
        },
    )
    .map(|(index, rule)| (index, rule.profile.as_str()))
}

/// Runtime-only overlay over the persisted output bindings. Manual changes always win until
/// the selected rule changes. The overlay never writes the user's configuration file.
#[derive(Clone, Default)]
pub(crate) struct SceneRuntime {
    matched: Option<String>,
    matched_rule: Option<usize>,
    active: Option<String>,
    baseline: Option<BTreeMap<String, OutputBinding>>,
    applied: Option<BTreeMap<String, OutputBinding>>,
    manual_override: bool,
    last_error: Option<String>,
}

impl SceneRuntime {
    pub(crate) fn has_active_override_or_rule(&self) -> bool {
        self.matched.is_some()
            || self.active.is_some()
            || self.applied.is_some()
            || self.baseline.is_some()
            || self.manual_override
    }

    /// Force reevaluation when automation rules are edited. Keep the original output bindings
    /// so deleting the last matching rule can restore the pre-automation wallpaper layout.
    pub(crate) fn invalidate_rules(&mut self) {
        self.matched = None;
        self.matched_rule = None;
        self.last_error = None;
        if self.applied.is_none() {
            self.manual_override = false;
        }
    }

    /// A user explicitly applied a configuration or output profile. Discard ownership of the
    /// automatic overlay even when the selected bindings happen to be identical.
    pub(crate) fn manual_override(&mut self) {
        if self.matched.is_some() {
            self.manual_override = true;
            self.active = None;
            self.applied = None;
            self.baseline = None;
            self.last_error = None;
        }
    }

    pub(crate) fn reconcile<F>(
        &mut self,
        config: &Config,
        selected: Option<(usize, &str)>,
        source_available: F,
    ) -> Result<Option<Config>, String>
    where
        F: Fn(&str) -> bool,
    {
        let selected_rule = selected.map(|(index, _)| index);
        let selected = selected.map(|(_, profile)| profile.to_string());
        let owned = self.applied.as_ref().is_some_and(|outputs| *outputs == config.outputs);
        if self.applied.is_some() && !owned {
            self.manual_override = true;
            self.active = None;
            self.applied = None;
            self.baseline = None;
        }
        if selected == self.matched
            && selected_rule == self.matched_rule
            && !(selected.is_none() && self.applied.is_some())
        {
            if selected.is_none() {
                self.last_error = None;
            }
            return Ok(None);
        }
        if selected.is_none() {
            let restore = if owned { self.baseline.take() } else { None };
            self.matched = None;
            self.matched_rule = None;
            self.active = None;
            self.applied = None;
            self.baseline = None;
            self.last_error = None;
            self.manual_override = false;
            return Ok(restore.filter(|outputs| *outputs != config.outputs).map(|outputs| {
                let mut next = config.clone();
                next.outputs = outputs;
                next
            }));
        }

        let profile = selected.as_deref().expect("selected profile");
        let mut next = config.clone();
        if let Err(error) = apply_profile_to_outputs(
            &config.profiles,
            profile,
            &config.playlists,
            &mut next.outputs,
            source_available,
        ) {
            // Keep the previous match so a missing source/profile can recover without a
            // clock or power transition. Report a repeated identical error only once.
            if self.last_error.as_deref() == Some(&error) {
                return Ok(None);
            }
            self.last_error = Some(error.clone());
            return Err(error);
        }
        self.active = selected.clone();
        self.matched = selected;
        self.matched_rule = selected_rule;
        self.last_error = None;
        self.manual_override = false;
        if self.baseline.is_none() {
            self.baseline = Some(config.outputs.clone());
        }
        self.applied = Some(next.outputs.clone());
        Ok((next.outputs != config.outputs).then_some(next))
    }

    /// Keep the reason a planned profile was rejected. Returns false for a repeated error.
    pub(crate) fn record_error(&mut self, error: String) -> bool {
        self.last_error.replace(error) != self.last_error
    }

    pub(crate) fn render_status_toml(&self) -> String {
        let string = |value: Option<&str>| {
            toml::Value::String(value.unwrap_or_default().to_string()).to_string()
        };
        let mut status = format!(
            "[scene_runtime]\nmatched_profile = {}\nactive_profile = {}\nmanual_override = {}\nlast_error = {}\n",
            string(self.matched.as_deref()),
            string(self.active.as_deref()),
            self.manual_override,
            string(self.last_error.as_deref()),
        );
        if let Some(index) = self.matched_rule {
            status.push_str(&format!("matched_rule = {}\n", index + 1));
        }
        status
    }
}

#[cfg(test)]
mod tests {
    use super::{selected_profile, LocalTime, SceneRuntime};
    use crate::config::Config;
    use crate::runtime::power::PowerState;
    use we_core::config::{OutputBinding, SceneConfig, SceneDay, ScenePower, SceneRule};
    use we_core::profile::OutputProfile;

    fn rule(profile: &str, start: &str, end: &str) -> SceneRule {
        SceneRule {
            profile: profile.to_string(),
            start: Some(start.to_string()),
            end: Some(end.to_string()),
            days: vec![],
            power: None,
            appearance: None,
            outputs: vec![],
        }
    }

    fn time(minute: u16, weekday: u8) -> LocalTime {
        LocalTime { minute, weekday, day_of_year: 80, utc_offset_minutes: 0 }
    }

    #[test]
    fn overnight_window_uses_start_day_and_respects_end_boundary() {
        let mut night = rule("Night", "22:00", "06:00");
        night.days = vec![SceneDay::Mon];
        let config = SceneConfig { enabled: true, rules: vec![night], ..Default::default() };
        assert_eq!(
            selected_profile(&config, time(23 * 60, 1), PowerState::Unknown, None, &[]),
            Some((0, "Night"))
        );
        assert_eq!(
            selected_profile(&config, time(5 * 60, 2), PowerState::Unknown, None, &[]),
            Some((0, "Night"))
        );
        assert_eq!(
            selected_profile(&config, time(6 * 60, 2), PowerState::Unknown, None, &[]),
            None
        );
        assert_eq!(
            selected_profile(&config, time(5 * 60, 1), PowerState::Unknown, None, &[]),
            None
        );
    }

    #[test]
    fn selection_requires_power_outputs_and_uses_declared_priority() {
        let mut battery = rule("Battery", "00:00", "00:00");
        battery.power = Some(ScenePower::Battery);
        battery.outputs = vec!["DP-1".to_string()];
        let scenes = SceneConfig {
            enabled: true,
            rules: vec![battery, rule("Default", "00:00", "00:00")],
            ..Default::default()
        };
        let now = time(500, 5);
        assert_eq!(
            selected_profile(&scenes, now, PowerState::Battery, None, &["DP-1".to_string()]),
            Some((0, "Battery"))
        );
        assert_eq!(
            selected_profile(&scenes, now, PowerState::Unknown, None, &[]),
            Some((1, "Default"))
        );
    }

    #[test]
    fn runtime_restores_baseline_without_persisting_and_respects_manual_change() {
        let mut config = Config::default();
        let original = OutputBinding::wallpaper("42", "/old");
        let scheduled = OutputBinding::wallpaper("77", "/new");
        config.outputs.insert("DP-1".into(), original.clone());
        config.profiles.definitions.insert(
            "Desk".into(),
            OutputProfile { outputs: [("DP-1".into(), scheduled.clone())].into() },
        );
        let mut runtime = SceneRuntime::default();
        let selected = runtime.reconcile(&config, Some((0, "Desk")), |_| true).unwrap().unwrap();
        assert_eq!(selected.outputs["DP-1"], scheduled);
        let restored = runtime.reconcile(&selected, None, |_| true).unwrap().unwrap();
        assert_eq!(restored.outputs["DP-1"], original);

        let selected = runtime.reconcile(&restored, Some((0, "Desk")), |_| true).unwrap().unwrap();
        let mut manual = selected.clone();
        manual.outputs.insert("DP-1".into(), OutputBinding::wallpaper("99", "/manual"));
        assert!(runtime.reconcile(&manual, Some((0, "Desk")), |_| true).unwrap().is_none());
        assert!(runtime.reconcile(&manual, None, |_| true).unwrap().is_none());
        assert_eq!(manual.outputs["DP-1"].wallpaper_id.as_deref(), Some("99"));
    }

    #[test]
    fn explicit_manual_apply_of_identical_bindings_is_not_undone_at_rule_end() {
        let mut config = Config::default();
        let initial = OutputBinding::wallpaper("old", "/old");
        let selected = OutputBinding::wallpaper("desk", "/desk");
        config.outputs.insert("DP-1".into(), initial);
        config.profiles.definitions.insert(
            "Desk".into(),
            OutputProfile { outputs: [("DP-1".into(), selected.clone())].into() },
        );
        let mut runtime = SceneRuntime::default();
        let applied = runtime.reconcile(&config, Some((0, "Desk")), |_| true).unwrap().unwrap();
        runtime.manual_override();
        assert!(runtime.reconcile(&applied, Some((0, "Desk")), |_| true).unwrap().is_none());
        assert!(runtime.reconcile(&applied, None, |_| true).unwrap().is_none());
        assert_eq!(applied.outputs["DP-1"], selected);
    }

    #[test]
    fn missing_profile_recovers_without_a_scene_condition_transition() {
        let mut config = Config::default();
        let mut runtime = SceneRuntime::default();
        assert!(runtime.reconcile(&config, Some((0, "Late")), |_| true).is_err());
        // Repeated unchanged errors do not spam the log, but the next poll still retries.
        assert!(runtime.reconcile(&config, Some((0, "Late")), |_| true).unwrap().is_none());
        config.profiles.definitions.insert(
            "Late".into(),
            OutputProfile {
                outputs: [("DP-1".into(), OutputBinding::wallpaper("new", "/new"))].into(),
            },
        );
        let applied = runtime.reconcile(&config, Some((0, "Late")), |_| true).unwrap().unwrap();
        assert_eq!(applied.outputs["DP-1"].wallpaper_id.as_deref(), Some("new"));
    }

    #[test]
    fn disabling_auto_rules_restores_original_bindings_after_live_reload() {
        let mut config = Config::default();
        let before = OutputBinding::wallpaper("old", "/old");
        config.outputs.insert("DP-1".into(), before.clone());
        config.profiles.definitions.insert(
            "New".into(),
            OutputProfile {
                outputs: [("DP-1".into(), OutputBinding::wallpaper("new", "/new"))].into(),
            },
        );
        let mut scene = SceneRuntime::default();
        let active = scene.reconcile(&config, Some((0, "New")), |_| true).unwrap().unwrap();
        scene.invalidate_rules();
        let restored = scene.reconcile(&active, None, |_| true).unwrap().unwrap();
        assert_eq!(restored.outputs["DP-1"], before);
    }

    #[test]
    fn edited_auto_rules_reselect_without_a_time_transition() {
        let mut config = Config::default();
        config.outputs.insert("DP-1".into(), OutputBinding::wallpaper("original", "/original"));
        for name in ["First", "Second"] {
            config.profiles.definitions.insert(
                name.into(),
                OutputProfile {
                    outputs: [("DP-1".into(), OutputBinding::wallpaper(name, format!("/{name}")))]
                        .into(),
                },
            );
        }
        let mut scene = SceneRuntime::default();
        let active = scene.reconcile(&config, Some((0, "First")), |_| true).unwrap().unwrap();
        scene.invalidate_rules();
        let switched = scene.reconcile(&active, Some((0, "Second")), |_| true).unwrap().unwrap();
        assert_eq!(switched.outputs["DP-1"].wallpaper_id.as_deref(), Some("Second"));
        let restored = scene.reconcile(&switched, None, |_| true).unwrap().unwrap();
        assert_eq!(restored.outputs["DP-1"].wallpaper_id.as_deref(), Some("original"));
    }

    #[test]
    fn same_profile_on_a_new_rule_releases_previous_manual_override() {
        let mut config = Config::default();
        config.outputs.insert("DP-1".into(), OutputBinding::wallpaper("original", "/original"));
        config.profiles.definitions.insert(
            "Desk".into(),
            OutputProfile {
                outputs: [("DP-1".into(), OutputBinding::wallpaper("desk", "/desk"))].into(),
            },
        );

        let mut scene = SceneRuntime::default();
        let applied = scene.reconcile(&config, Some((0, "Desk")), |_| true).unwrap().unwrap();
        scene.manual_override();
        assert!(scene.reconcile(&applied, Some((0, "Desk")), |_| true).unwrap().is_none());
        assert!(scene.manual_override);

        // A different rule is a real transition even when it applies the same profile.
        assert!(scene.reconcile(&applied, Some((1, "Desk")), |_| true).unwrap().is_none());
        assert!(!scene.manual_override);
        assert_eq!(scene.matched_rule, Some(1));
        assert!(scene.render_status_toml().contains("matched_rule = 2"));
    }
}
