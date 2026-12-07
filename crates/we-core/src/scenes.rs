//! Pure scene condition matching shared by the runtime and GUI preview.
//! Only the daemon owns live application and switching of profiles.

use crate::{
    config::{SceneAppearance, SceneConfig, SceneDay, ScenePower, SceneRule},
    solar::{resolve_scene_clock_time, SolarContext},
};

#[derive(Debug, Clone, Copy, Default)]
pub struct SceneConditions<'a> {
    pub minute: u16,
    pub weekday: SceneDay,
    pub power: Option<ScenePower>,
    pub appearance: Option<SceneAppearance>,
    pub solar: Option<SolarContext>,
    pub connected_outputs: &'a [String],
}

/// The first matching rule wins. Times use minutes since midnight in local wall time.
pub fn matching_scene<'a>(
    scenes: &'a SceneConfig,
    minute: u16,
    weekday: SceneDay,
    power: Option<ScenePower>,
    connected_outputs: &[String],
) -> Option<(usize, &'a SceneRule)> {
    matching_scene_for(
        scenes,
        SceneConditions {
            minute,
            weekday,
            power,
            appearance: None,
            solar: None,
            connected_outputs,
        },
    )
}

/// Full condition matcher supporting appearance (light/dark) and solar (sunrise/sunset) rules.
pub fn matching_scene_for<'a>(
    scenes: &'a SceneConfig,
    conditions: SceneConditions<'_>,
) -> Option<(usize, &'a SceneRule)> {
    if !scenes.enabled {
        return None;
    }
    scenes.rules.iter().enumerate().find(|(_, rule)| matches_rule(rule, conditions))
}

/// Find the next rule change in the coming week, assuming power, appearance, and display
/// connections stay constant. Only rule boundaries and midnight need evaluation.
pub fn next_scene_transition(
    scenes: &SceneConfig,
    minute: u16,
    weekday: SceneDay,
    power: Option<ScenePower>,
    connected_outputs: &[String],
) -> Option<(u8, u16, Option<usize>)> {
    next_scene_transition_for(
        scenes,
        SceneConditions {
            minute,
            weekday,
            power,
            appearance: None,
            solar: None,
            connected_outputs,
        },
    )
}

pub fn next_scene_transition_for(
    scenes: &SceneConfig,
    conditions: SceneConditions<'_>,
) -> Option<(u8, u16, Option<usize>)> {
    if !scenes.enabled || conditions.minute >= 1440 {
        return None;
    }
    let days = [
        SceneDay::Mon,
        SceneDay::Tue,
        SceneDay::Wed,
        SceneDay::Thu,
        SceneDay::Fri,
        SceneDay::Sat,
        SceneDay::Sun,
    ];
    let start_day = days.iter().position(|day| *day == conditions.weekday)?;
    let current = matching_scene_for(scenes, conditions).map(|(index, _)| index);
    let mut boundaries = Vec::with_capacity(8 * (1 + scenes.rules.len() * 2));
    for offset in 0..=7_u32 {
        let midnight = offset * 1440;
        boundaries.push(midnight);
        let day_solar = conditions.solar.map(|mut s| {
            s.day_of_year =
                (((u32::from(s.day_of_year.saturating_sub(1)) + offset) % 365) + 1) as u16;
            s
        });
        for rule in &scenes.rules {
            for value in [&rule.start, &rule.end].into_iter().flatten() {
                if let Some(parsed) = resolve_scene_clock_time(value, day_solar) {
                    boundaries.push(midnight + u32::from(parsed));
                }
            }
        }
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    for candidate in boundaries {
        if candidate <= u32::from(conditions.minute)
            || candidate > u32::from(conditions.minute) + 7 * 1440
        {
            continue;
        }
        let offset = (candidate / 1440) as usize;
        let next_minute = (candidate % 1440) as u16;
        let next_day = days[(start_day + offset) % days.len()];
        let day_solar = conditions.solar.map(|mut s| {
            s.day_of_year =
                (((u32::from(s.day_of_year.saturating_sub(1)) + offset as u32) % 365) + 1) as u16;
            s
        });
        let selected = matching_scene_for(
            scenes,
            SceneConditions {
                minute: next_minute,
                weekday: next_day,
                solar: day_solar,
                ..conditions
            },
        )
        .map(|(index, _)| index);
        if selected != current {
            return Some((offset as u8, next_minute, selected));
        }
    }
    None
}

fn matches_rule(rule: &SceneRule, conditions: SceneConditions<'_>) -> bool {
    if rule.power.is_some_and(|required| Some(required) != conditions.power) {
        return false;
    }
    if rule.appearance.is_some_and(|required| Some(required) != conditions.appearance) {
        return false;
    }
    if !rule.outputs.iter().all(|output| conditions.connected_outputs.contains(output)) {
        return false;
    }
    let mut weekday = conditions.weekday;
    let minute = conditions.minute;
    match (&rule.start, &rule.end) {
        (None, None) => {}
        (Some(start), Some(end)) => {
            let (Some(start), Some(end)) = (
                resolve_scene_clock_time(start, conditions.solar),
                resolve_scene_clock_time(end, conditions.solar),
            ) else {
                return false;
            };
            if start < end && !(start <= minute && minute < end) {
                return false;
            }
            if start > end {
                if minute >= end && minute < start {
                    return false;
                }
                if minute < end {
                    weekday = previous_day(weekday);
                }
            }
        }
        _ => return false,
    }
    rule.days.is_empty() || rule.days.contains(&weekday)
}

fn previous_day(day: SceneDay) -> SceneDay {
    match day {
        SceneDay::Mon => SceneDay::Sun,
        SceneDay::Tue => SceneDay::Mon,
        SceneDay::Wed => SceneDay::Tue,
        SceneDay::Thu => SceneDay::Wed,
        SceneDay::Fri => SceneDay::Thu,
        SceneDay::Sat => SceneDay::Fri,
        SceneDay::Sun => SceneDay::Sat,
    }
}

#[cfg(test)]
mod tests {
    use super::{matching_scene, matching_scene_for, next_scene_transition, SceneConditions};
    use crate::{
        config::{SceneAppearance, SceneConfig, SceneDay, ScenePower, SceneRule},
        solar::SolarContext,
    };

    fn rule(profile: &str, start: &str, end: &str) -> SceneRule {
        SceneRule {
            profile: profile.into(),
            start: Some(start.into()),
            end: Some(end.into()),
            days: vec![],
            power: None,
            appearance: None,
            outputs: vec![],
        }
    }

    fn matching(scenes: &SceneConfig, minute: u16, day: SceneDay) -> Option<&str> {
        matching_scene(scenes, minute, day, None, &[]).map(|(_, rule)| rule.profile.as_str())
    }

    #[test]
    fn overnight_window_uses_start_day_and_end_is_exclusive() {
        let mut night = rule("Night", "22:00", "06:00");
        night.days = vec![SceneDay::Mon];
        let config = SceneConfig { enabled: true, rules: vec![night], ..Default::default() };
        assert_eq!(matching(&config, 23 * 60, SceneDay::Mon), Some("Night"));
        assert_eq!(matching(&config, 5 * 60, SceneDay::Tue), Some("Night"));
        assert_eq!(matching(&config, 6 * 60, SceneDay::Tue), None);
        assert_eq!(matching(&config, 5 * 60, SceneDay::Mon), None);
    }

    #[test]
    fn priority_and_power_outputs_are_consistent() {
        let mut battery = rule("Battery", "00:00", "00:00");
        battery.power = Some(ScenePower::Battery);
        battery.outputs = vec!["DP-1".into()];
        let config = SceneConfig {
            enabled: true,
            rules: vec![battery, rule("Default", "00:00", "00:00")],
            ..Default::default()
        };
        let time = 500;
        let active = matching_scene(
            &config,
            time,
            SceneDay::Fri,
            Some(ScenePower::Battery),
            &["DP-1".into()],
        );
        assert_eq!(active.map(|(index, _)| index), Some(0));
        assert_eq!(matching(&config, time, SceneDay::Fri), Some("Default"));
    }

    #[test]
    fn invalid_partial_windows_never_match() {
        let config = SceneConfig {
            enabled: true,
            rules: vec![SceneRule {
                profile: "Broken".into(),
                start: Some("12:00".into()),
                end: None,
                days: vec![],
                power: None,
                appearance: None,
                outputs: vec![],
            }],
            ..Default::default()
        };
        assert!(matching_scene(&config, 720, SceneDay::Mon, None, &[]).is_none());
    }

    #[test]
    fn next_transition_tracks_boundaries_and_weekday_rollover() {
        let mut day = rule("Work", "09:00", "17:00");
        day.days = vec![SceneDay::Mon];
        let scenes = SceneConfig { enabled: true, rules: vec![day], ..Default::default() };
        assert_eq!(
            next_scene_transition(&scenes, 10 * 60, SceneDay::Mon, None, &[]),
            Some((0, 17 * 60, None))
        );
        assert_eq!(
            next_scene_transition(&scenes, 18 * 60, SceneDay::Mon, None, &[]),
            Some((7, 9 * 60, Some(0)))
        );
    }

    #[test]
    fn next_transition_considers_all_day_and_fallback_priority() {
        let mut work = rule("Work", "00:00", "00:00");
        work.days = vec![SceneDay::Mon];
        let scenes = SceneConfig {
            enabled: true,
            rules: vec![work, rule("Fallback", "00:00", "00:00")],
            ..Default::default()
        };
        assert_eq!(
            next_scene_transition(&scenes, 22 * 60, SceneDay::Mon, None, &[]),
            Some((1, 0, Some(1)))
        );
        assert_eq!(
            next_scene_transition(&scenes, 22 * 60, SceneDay::Tue, None, &[]),
            Some((6, 0, Some(0)))
        );
        let never = SceneConfig {
            enabled: true,
            rules: vec![rule("All", "00:00", "00:00")],
            ..Default::default()
        };
        assert_eq!(next_scene_transition(&never, 600, SceneDay::Mon, None, &[]), None);
    }

    #[test]
    fn paused_automation_preserves_rules_but_never_matches_or_forecasts() {
        let mut scenes = SceneConfig {
            enabled: false,
            rules: vec![rule("Desk", "00:00", "00:00")],
            ..Default::default()
        };
        assert!(matching_scene(&scenes, 600, SceneDay::Mon, None, &[]).is_none());
        assert!(next_scene_transition(&scenes, 600, SceneDay::Mon, None, &[]).is_none());
        assert_eq!(scenes.rules[0].profile, "Desk");
        scenes.enabled = true;
        assert_eq!(matching(&scenes, 600, SceneDay::Mon), Some("Desk"));
    }

    #[test]
    fn appearance_and_solar_rules_match_desktop_theme_and_daylight() {
        let mut dark = SceneRule {
            profile: "DarkMode".into(),
            start: None,
            end: None,
            days: vec![],
            power: None,
            appearance: Some(SceneAppearance::Dark),
            outputs: vec![],
        };
        let daytime = rule("Daylight", "sunrise", "sunset");
        let scenes = SceneConfig {
            enabled: true,
            latitude: Some(39.9042),
            longitude: Some(116.4074),
            rules: vec![dark.clone(), daytime],
        };
        assert!(scenes.validate().is_ok());

        let solar = Some(SolarContext {
            day_of_year: 80,
            utc_offset_minutes: 8 * 60,
            latitude: 39.9042,
            longitude: 116.4074,
        });
        let matched = matching_scene_for(
            &scenes,
            SceneConditions {
                minute: 12 * 60,
                weekday: SceneDay::Wed,
                power: None,
                appearance: Some(SceneAppearance::Dark),
                solar,
                connected_outputs: &[],
            },
        );
        assert_eq!(matched.map(|(_, r)| r.profile.as_str()), Some("DarkMode"));

        // Light mode skips the dark rule and matches the sunrise..sunset rule at noon.
        let matched = matching_scene_for(
            &scenes,
            SceneConditions {
                minute: 12 * 60,
                weekday: SceneDay::Wed,
                power: None,
                appearance: Some(SceneAppearance::Light),
                solar,
                connected_outputs: &[],
            },
        );
        assert_eq!(matched.map(|(_, r)| r.profile.as_str()), Some("Daylight"));

        // At midnight in light mode, neither rule matches.
        let matched = matching_scene_for(
            &scenes,
            SceneConditions {
                minute: 23 * 60,
                weekday: SceneDay::Wed,
                power: None,
                appearance: Some(SceneAppearance::Light),
                solar,
                connected_outputs: &[],
            },
        );
        assert!(matched.is_none());

        // Missing coordinates must fail validation when solar keywords are used.
        dark.start = Some("sunrise".into());
        dark.end = Some("sunset".into());
        let missing_coords =
            SceneConfig { enabled: true, latitude: None, longitude: None, rules: vec![dark] };
        assert!(missing_coords.validate().is_err());
    }
}
