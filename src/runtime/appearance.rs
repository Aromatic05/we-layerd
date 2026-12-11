use we_core::config::SceneAppearance;

/// Queries the desktop color scheme from `org.freedesktop.portal.Settings`
/// (`org.freedesktop.appearance` / `color-scheme`: 1 = dark, 2 = light, 0 = unknown).
#[cfg(target_os = "linux")]
pub(crate) fn detect_desktop_appearance() -> Option<SceneAppearance> {
    let connection = zbus::blocking::Connection::session().ok()?;
    let proxy = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .ok()?;
    let outer: zbus::zvariant::OwnedValue =
        proxy.call("Read", &("org.freedesktop.appearance", "color-scheme")).ok()?;
    let scheme = extract_u32(&outer)?;
    decode_portal_color_scheme(scheme)
}

#[cfg(target_os = "macos")]
pub(crate) fn detect_desktop_appearance() -> Option<SceneAppearance> {
    let output = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleInterfaceStyle"])
        .output()
        .ok()?;
    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.trim().eq_ignore_ascii_case("Dark") {
            return Some(SceneAppearance::Dark);
        }
    }
    Some(SceneAppearance::Light)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn detect_desktop_appearance() -> Option<SceneAppearance> {
    None
}

#[cfg(target_os = "linux")]
fn extract_u32(value: &zbus::zvariant::Value<'_>) -> Option<u32> {
    match value {
        zbus::zvariant::Value::U32(v) => Some(*v),
        zbus::zvariant::Value::Value(inner) => extract_u32(inner),
        _ => None,
    }
}

pub(crate) fn decode_portal_color_scheme(value: u32) -> Option<SceneAppearance> {
    match value {
        1 => Some(SceneAppearance::Dark),
        2 => Some(SceneAppearance::Light),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use we_core::config::SceneAppearance;

    use super::decode_portal_color_scheme;

    #[test]
    fn decodes_freedesktop_portal_color_scheme_values() {
        assert_eq!(decode_portal_color_scheme(1), Some(SceneAppearance::Dark));
        assert_eq!(decode_portal_color_scheme(2), Some(SceneAppearance::Light));
        assert_eq!(decode_portal_color_scheme(0), None);
        assert_eq!(decode_portal_color_scheme(99), None);
    }
}
