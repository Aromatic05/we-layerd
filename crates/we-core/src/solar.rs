//! Pure-Rust NOAA solar sunrise/sunset calculator for Smart Scene scheduling.

use std::f64::consts::PI;

use crate::config::parse_clock_time;

/// Geographic and local-calendar parameters needed to resolve sunrise/sunset times.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolarContext {
    /// 1-based day of year (`1..=366`).
    pub day_of_year: u16,
    /// Local timezone offset from UTC in minutes (e.g. `+480` for UTC+8).
    pub utc_offset_minutes: i32,
    /// Latitude in degrees (`-90.0..=90.0`, positive north).
    pub latitude: f64,
    /// Longitude in degrees (`-180.0..=180.0`, positive east).
    pub longitude: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolarEvent {
    Sunrise,
    Sunset,
}

/// Parses `"sunrise"`, `"sunset"`, or an offset form such as `"sunrise+30"` / `"sunset-15"`.
pub fn parse_solar_spec(raw: &str) -> Option<(SolarEvent, i16)> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let (event, rest) = if let Some(rest) = trimmed.strip_prefix("sunrise") {
        (SolarEvent::Sunrise, rest)
    } else {
        (SolarEvent::Sunset, trimmed.strip_prefix("sunset")?)
    };

    if rest.is_empty() {
        return Some((event, 0));
    }
    let sign = match rest.as_bytes()[0] {
        b'+' => 1_i16,
        b'-' => -1_i16,
        _ => return None,
    };
    let digits = &rest[1..];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let magnitude = digits.parse::<i16>().ok()?;
    if magnitude > 720 {
        return None;
    }
    Some((event, sign * magnitude))
}

/// Computes `(sunrise_minute, sunset_minute)` in local wall time `[0, 1440)` using the
/// NOAA General Solar Position Equations (standard zenith `90.833°` for atmospheric refraction).
/// Returns `None` during polar day/night when the sun does not cross the horizon.
pub fn solar_times_minutes(ctx: SolarContext) -> Option<(u16, u16)> {
    if !ctx.latitude.is_finite()
        || !ctx.longitude.is_finite()
        || !(-90.0..=90.0).contains(&ctx.latitude)
        || !(-180.0..=180.0).contains(&ctx.longitude)
    {
        return None;
    }

    let doy = f64::from(ctx.day_of_year.clamp(1, 366));
    let gamma = 2.0 * PI / 365.0 * (doy - 1.0);

    // Equation of time (minutes).
    let eqtime = 229.18
        * (0.000075 + 0.001868 * gamma.cos()
            - 0.032077 * gamma.sin()
            - 0.014615 * (2.0 * gamma).cos()
            - 0.040849 * (2.0 * gamma).sin());

    // Solar declination angle (radians).
    let decl = 0.006918 - 0.399912 * gamma.cos() + 0.070257 * gamma.sin()
        - 0.006758 * (2.0 * gamma).cos()
        + 0.000907 * (2.0 * gamma).sin()
        - 0.002697 * (3.0 * gamma).cos()
        + 0.00148 * (3.0 * gamma).sin();

    let lat_rad = ctx.latitude.to_radians();
    let zenith_rad = 90.833_f64.to_radians();
    let cos_ha = (zenith_rad.cos() / (lat_rad.cos() * decl.cos())) - lat_rad.tan() * decl.tan();
    if !cos_ha.is_finite() || !(-1.0..=1.0).contains(&cos_ha) {
        return None;
    }

    let ha_deg = cos_ha.acos().to_degrees();
    let sunrise_utc = 720.0 - 4.0 * (ctx.longitude + ha_deg) - eqtime;
    let sunset_utc = 720.0 - 4.0 * (ctx.longitude - ha_deg) - eqtime;

    let offset = f64::from(ctx.utc_offset_minutes);
    let sunrise = wrap_minute((sunrise_utc + offset).round() as i32);
    let sunset = wrap_minute((sunset_utc + offset).round() as i32);
    Some((sunrise, sunset))
}

/// Resolves either a fixed `HH:MM` wall-clock value or a solar specification (`sunrise[±N]` / `sunset[±N]`).
pub fn resolve_scene_clock_time(spec: &str, solar: Option<SolarContext>) -> Option<u16> {
    if let Some(minute) = parse_clock_time(spec) {
        return Some(minute);
    }
    let (event, offset) = parse_solar_spec(spec)?;
    let (sunrise, sunset) = solar_times_minutes(solar?)?;
    let base = match event {
        SolarEvent::Sunrise => i32::from(sunrise),
        SolarEvent::Sunset => i32::from(sunset),
    };
    Some(wrap_minute(base + i32::from(offset)))
}

fn wrap_minute(value: i32) -> u16 {
    value.rem_euclid(1440) as u16
}

#[cfg(test)]
mod tests {
    use super::{
        parse_solar_spec, resolve_scene_clock_time, solar_times_minutes, SolarContext, SolarEvent,
    };

    #[test]
    fn parses_solar_keywords_and_offsets() {
        assert_eq!(parse_solar_spec("sunrise"), Some((SolarEvent::Sunrise, 0)));
        assert_eq!(parse_solar_spec("SUNSET"), Some((SolarEvent::Sunset, 0)));
        assert_eq!(parse_solar_spec("sunrise+30"), Some((SolarEvent::Sunrise, 30)));
        assert_eq!(parse_solar_spec("sunset-15"), Some((SolarEvent::Sunset, -15)));
        assert_eq!(parse_solar_spec("sunrise+999"), None);
        assert_eq!(parse_solar_spec("noon"), None);
    }

    #[test]
    fn computes_accurate_sunrise_and_sunset_for_mid_latitude_and_handles_polar() {
        // Beijing (~39.9N, 116.4E, UTC+8) near vernal equinox (day 80: March 21).
        let beijing = SolarContext {
            day_of_year: 80,
            utc_offset_minutes: 8 * 60,
            latitude: 39.9042,
            longitude: 116.4074,
        };
        let (sunrise, sunset) = solar_times_minutes(beijing).expect("beijing equinox");
        // Around 06:15 (375) and 18:25 (1105), within +/- 15 minutes.
        assert!((360..=395).contains(&sunrise), "unexpected sunrise {sunrise}");
        assert!((1090..=1125).contains(&sunset), "unexpected sunset {sunset}");

        let shifted = resolve_scene_clock_time("sunset-30", Some(beijing)).unwrap();
        assert_eq!(shifted, sunset - 30);

        // North pole in summer solstice: polar day (no sunrise/sunset).
        let polar = SolarContext {
            day_of_year: 172,
            utc_offset_minutes: 0,
            latitude: 85.0,
            longitude: 0.0,
        };
        assert_eq!(solar_times_minutes(polar), None);
    }
}
