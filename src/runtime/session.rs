#[cfg(target_os = "linux")]
use std::{os::fd::AsRawFd, time::Duration};
#[cfg(not(target_os = "linux"))]
use std::time::Duration;

#[cfg(target_os = "linux")]
use anyhow::{bail, Context, Result};
#[cfg(not(target_os = "linux"))]
use anyhow::Result;
#[cfg(target_os = "linux")]
use wayland_client::{
    protocol::{wl_registry, wl_seat::WlSeat},
    Connection, Dispatch, QueueHandle,
};
#[cfg(target_os = "linux")]
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

#[cfg(target_os = "linux")]
use crate::backend::wayland_common::{connection, registry};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SessionState {
    pub(crate) locked: bool,
    pub(crate) sleeping: bool,
    pub(crate) idle: bool,
}

impl SessionState {
    pub(crate) fn should_pause(self, pause_on_lock: bool, pause_on_idle: bool) -> bool {
        (pause_on_lock && (self.locked || self.sleeping)) || (pause_on_idle && self.idle)
    }
}

/// Probes session lock and suspend hints over `org.freedesktop.login1` (system bus),
/// falling back to `org.freedesktop.ScreenSaver` (session bus) when login1 is unavailable.
#[cfg(target_os = "linux")]
pub(crate) struct LockStateMonitor {
    system_bus: Option<zbus::blocking::Connection>,
    session_path: Option<zbus::zvariant::OwnedObjectPath>,
    session_bus: Option<zbus::blocking::Connection>,
}

#[cfg(target_os = "linux")]
impl LockStateMonitor {
    pub(crate) fn connect() -> Self {
        let system_bus = zbus::blocking::Connection::system().ok();
        let session_path = system_bus.as_ref().and_then(resolve_login1_session_path);
        let session_bus = zbus::blocking::Connection::session().ok();
        Self { system_bus, session_path, session_bus }
    }

    pub(crate) fn poll(&mut self) -> (bool, bool) {
        if self.system_bus.is_some() && self.session_path.is_none() {
            self.session_path = self.system_bus.as_ref().and_then(resolve_login1_session_path);
        }

        let mut locked = false;
        let mut sleeping = false;
        let mut queried_login1 = false;

        if let (Some(conn), Some(path)) = (self.system_bus.as_ref(), self.session_path.as_ref()) {
            if let Ok(proxy) = zbus::blocking::Proxy::new(
                conn,
                "org.freedesktop.login1",
                path.as_str(),
                "org.freedesktop.login1.Session",
            ) {
                if let Ok(hint) = proxy.get_property::<bool>("LockedHint") {
                    locked |= hint;
                    queried_login1 = true;
                }
            }
            if let Ok(manager) = zbus::blocking::Proxy::new(
                conn,
                "org.freedesktop.login1",
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
            ) {
                if let Ok(preparing) = manager.get_property::<bool>("PreparingForSleep") {
                    sleeping |= preparing;
                }
            }
        }

        if !queried_login1 {
            if let Some(conn) = self.session_bus.as_ref() {
                if let Ok(proxy) = zbus::blocking::Proxy::new(
                    conn,
                    "org.freedesktop.ScreenSaver",
                    "/org/freedesktop/ScreenSaver",
                    "org.freedesktop.ScreenSaver",
                ) {
                    if let Ok(active) = proxy.call::<_, _, bool>("GetActive", &()) {
                        locked |= active;
                    }
                }
            }
        }

        (locked, sleeping)
    }
}

#[cfg(target_os = "linux")]
fn resolve_login1_session_path(
    conn: &zbus::blocking::Connection,
) -> Option<zbus::zvariant::OwnedObjectPath> {
    let manager = zbus::blocking::Proxy::new(
        conn,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .ok()?;
    if let Ok(path) = manager
        .call::<_, _, zbus::zvariant::OwnedObjectPath>("GetSessionByPID", &(std::process::id(),))
    {
        return Some(path);
    }
    if let Ok(session_id) = std::env::var("XDG_SESSION_ID") {
        let trimmed = session_id.trim();
        if !trimmed.is_empty() {
            if let Ok(path) =
                manager.call::<_, _, zbus::zvariant::OwnedObjectPath>("GetSession", &(trimmed,))
            {
                return Some(path);
            }
        }
    }
    manager.call::<_, _, zbus::zvariant::OwnedObjectPath>("GetSession", &("auto",)).ok()
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct IdleProbeState {
    idle: bool,
}

#[cfg(target_os = "linux")]
pub(crate) struct WaylandIdleMonitor {
    _connection: Connection,
    queue: wayland_client::EventQueue<IdleProbeState>,
    state: IdleProbeState,
    timeout_secs: u32,
    _notifier: ExtIdleNotifierV1,
    _seat: WlSeat,
    _notification: ExtIdleNotificationV1,
}

#[cfg(target_os = "linux")]
impl WaylandIdleMonitor {
    pub(crate) fn connect(timeout_secs: u32) -> Result<Self> {
        let timeout_secs = timeout_secs.max(1);
        let connection = connection::connect_to_env()?;
        let (globals, mut queue) = registry::init_registry::<IdleProbeState>(&connection)?;
        let qh = queue.handle();
        let notifier: ExtIdleNotifierV1 = globals
            .bind(&qh, 1..=2, ())
            .context("compositor does not expose ext_idle_notifier_v1")?;
        let seat: WlSeat = globals
            .bind(&qh, 1..=10, ())
            .context("compositor does not expose wl_seat for idle notifications")?;
        let timeout_ms = timeout_secs.saturating_mul(1000);
        let notification = notifier.get_idle_notification(timeout_ms, &seat, &qh, ());
        let mut state = IdleProbeState::default();
        queue.roundtrip(&mut state).context("failed to register Wayland idle notification")?;
        Ok(Self {
            _connection: connection,
            queue,
            state,
            timeout_secs,
            _notifier: notifier,
            _seat: seat,
            _notification: notification,
        })
    }

    pub(crate) fn timeout_secs(&self) -> u32 {
        self.timeout_secs
    }

    pub(crate) fn poll(&mut self, timeout: Duration) -> Result<bool> {
        self.queue
            .dispatch_pending(&mut self.state)
            .context("failed to dispatch pending Wayland idle events")?;
        if let Some(read_guard) = self.queue.prepare_read() {
            let fd = read_guard.connection_fd().as_raw_fd();
            let mut pollfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let timeout_ms = timeout.as_millis().min(i32::MAX as u128) as i32;
            let result = unsafe { libc::poll(&mut pollfd, 1, timeout_ms) };
            if result < 0 {
                let error = std::io::Error::last_os_error();
                drop(read_guard);
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error).context("failed to poll Wayland idle fd");
                }
            } else if result > 0 {
                if (pollfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0 {
                    drop(read_guard);
                    bail!("Wayland idle connection disconnected");
                }
                if (pollfd.revents & libc::POLLIN) != 0 {
                    read_guard.read().context("failed to read Wayland idle events")?;
                    self.queue
                        .dispatch_pending(&mut self.state)
                        .context("failed to dispatch Wayland idle events")?;
                } else {
                    drop(read_guard);
                }
            } else {
                drop(read_guard);
            }
        }
        Ok(self.state.idle)
    }
}

#[cfg(target_os = "linux")]
impl Dispatch<wl_registry::WlRegistry, wayland_client::globals::GlobalListContents>
    for IdleProbeState
{
    fn event(
        _state: &mut Self,
        _proxy: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &wayland_client::globals::GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(target_os = "linux")]
impl Dispatch<ExtIdleNotifierV1, ()> for IdleProbeState {
    fn event(
        _state: &mut Self,
        _proxy: &ExtIdleNotifierV1,
        _event: <ExtIdleNotifierV1 as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(target_os = "linux")]
impl Dispatch<WlSeat, ()> for IdleProbeState {
    fn event(
        _state: &mut Self,
        _proxy: &WlSeat,
        _event: <WlSeat as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(target_os = "linux")]
impl Dispatch<ExtIdleNotificationV1, ()> for IdleProbeState {
    fn event(
        state: &mut Self,
        _proxy: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => state.idle = true,
            ext_idle_notification_v1::Event::Resumed => state.idle = false,
            _ => {}
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) struct LockStateMonitor;

#[cfg(target_os = "windows")]
impl LockStateMonitor {
    pub(crate) fn connect() -> Self {
        Self
    }

    pub(crate) fn poll(&mut self) -> (bool, bool) {
        use std::ffi::c_void;
        use windows_sys::Win32::System::StationsAndDesktops::{
            CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
        };

        const DESKTOP_READOBJECTS: u32 = 0x0001;
        let hdesk = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
        if hdesk.is_null() {
            // Opening the active input desktop fails with ACCESS_DENIED when the
            // secure Winlogon / lock-screen desktop is active or disconnected.
            return (true, false);
        }

        let mut buf = [0u16; 128];
        let mut needed: u32 = 0;
        let ok = unsafe {
            GetUserObjectInformationW(
                hdesk.cast::<c_void>(),
                UOI_NAME as i32,
                buf.as_mut_ptr().cast::<c_void>(),
                (buf.len() * std::mem::size_of::<u16>()) as u32,
                &mut needed,
            )
        };
        unsafe {
            CloseDesktop(hdesk);
        }
        if ok == 0 {
            return (false, false);
        }
        let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let name = String::from_utf16_lossy(&buf[..nul]);
        let locked = !name.eq_ignore_ascii_case("Default");
        (locked, false)
    }
}

#[cfg(target_os = "windows")]
pub(crate) struct WaylandIdleMonitor {
    timeout_secs: u32,
}

#[cfg(target_os = "windows")]
impl WaylandIdleMonitor {
    pub(crate) fn connect(timeout_secs: u32) -> Result<Self> {
        Ok(Self { timeout_secs: timeout_secs.max(1) })
    }

    pub(crate) fn timeout_secs(&self) -> u32 {
        self.timeout_secs
    }

    pub(crate) fn poll(&mut self, timeout: Duration) -> Result<bool> {
        use windows_sys::Win32::{
            System::SystemInformation::GetTickCount,
            UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
        };

        std::thread::sleep(timeout);
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if unsafe { GetLastInputInfo(&mut lii) } == 0 {
            return Ok(false);
        }
        let now_ms = unsafe { GetTickCount() };
        let idle_ms = u64::from(now_ms.wrapping_sub(lii.dwTime));
        Ok(idle_ms >= u64::from(self.timeout_secs) * 1000)
    }
}

#[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
pub(crate) struct LockStateMonitor;

#[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
impl LockStateMonitor {
    pub(crate) fn connect() -> Self {
        Self
    }

    pub(crate) fn poll(&mut self) -> (bool, bool) {
        (false, false)
    }
}

#[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
pub(crate) struct WaylandIdleMonitor {
    timeout_secs: u32,
}

#[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
impl WaylandIdleMonitor {
    pub(crate) fn connect(_timeout_secs: u32) -> Result<Self> {
        anyhow::bail!("Wayland idle monitor is only supported on Linux")
    }

    pub(crate) fn timeout_secs(&self) -> u32 {
        self.timeout_secs
    }

    pub(crate) fn poll(&mut self, _timeout: Duration) -> Result<bool> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::SessionState;

    #[test]
    fn session_pause_respects_configured_lock_and_idle_toggles() {
        let locked = SessionState { locked: true, sleeping: false, idle: false };
        assert!(locked.should_pause(true, false));
        assert!(!locked.should_pause(false, true));

        let sleeping = SessionState { locked: false, sleeping: true, idle: false };
        assert!(sleeping.should_pause(true, false));
        assert!(!sleeping.should_pause(false, false));

        let idle = SessionState { locked: false, sleeping: false, idle: true };
        assert!(idle.should_pause(false, true));
        assert!(!idle.should_pause(true, false));

        let active = SessionState::default();
        assert!(!active.should_pause(true, true));
    }
}
