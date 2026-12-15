use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;

#[cfg(target_os = "linux")]
use anyhow::{bail, Context, Result};
#[cfg(not(target_os = "linux"))]
use anyhow::Result;
#[cfg(target_os = "linux")]
use wayland_client::{
    protocol::{wl_output, wl_registry},
    Connection, Dispatch, Proxy, QueueHandle,
};
#[cfg(target_os = "linux")]
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
};
use we_core::config::{AppRule, AppRuleCondition, RuntimeRuleAction, RuntimeRulesConfig};

#[cfg(target_os = "linux")]
use crate::backend::wayland_common::{connection, registry};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum RuleAction {
    #[default]
    Keep,
    Mute,
    Pause,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RuleSet {
    pub(crate) focused: RuleAction,
    pub(crate) maximized: RuleAction,
    pub(crate) fullscreen: RuleAction,
    /// Apply whatever any output triggers to every output.
    pub(crate) all_outputs: bool,
    /// Apply the fullscreen rule to every output when any output has a
    /// fullscreen (or monitor-covering borderless) window, e.g. a game.
    pub(crate) fullscreen_all_outputs: bool,
    /// Ordered per-application overrides; first match wins for a toplevel.
    pub(crate) apps: Vec<AppRule>,
}

impl RuleSet {
    pub(crate) fn is_keep(&self) -> bool {
        self.focused == RuleAction::Keep
            && self.maximized == RuleAction::Keep
            && self.fullscreen == RuleAction::Keep
            && self.apps.is_empty()
    }
}

impl From<RuntimeRulesConfig> for RuleSet {
    fn from(value: RuntimeRulesConfig) -> Self {
        Self {
            focused: value.focused.into(),
            maximized: value.maximized.into(),
            fullscreen: value.fullscreen.into(),
            all_outputs: value.all_outputs,
            fullscreen_all_outputs: value.fullscreen_all_outputs,
            apps: value.apps,
        }
    }
}

impl From<RuntimeRuleAction> for RuleAction {
    fn from(value: RuntimeRuleAction) -> Self {
        match value {
            RuntimeRuleAction::Keep => Self::Keep,
            RuntimeRuleAction::Mute => Self::Mute,
            RuntimeRuleAction::Pause => Self::Pause,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ToplevelActivity {
    pub(crate) outputs: Vec<String>,
    pub(crate) app_id: String,
    pub(crate) title: String,
    pub(crate) activated: bool,
    pub(crate) maximized: bool,
    pub(crate) fullscreen: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RuntimePolicy {
    pub(crate) pause: bool,
    pub(crate) mute: bool,
}

/// `fullscreen_always_covers`: on GNOME a fullscreen window keeps covering its
/// monitor whatever has keyboard focus (e.g. a Proton game launched without
/// taking focus from the terminal or Steam), so its fullscreen state is never
/// stale. Only scrolling compositors such as niri need the focus heuristic.
pub(crate) fn policies_for_outputs(
    rules: &RuleSet,
    outputs: impl IntoIterator<Item = String>,
    toplevels: &[ToplevelActivity],
    fullscreen_always_covers: bool,
) -> BTreeMap<String, RuntimePolicy> {
    let mut policies = outputs
        .into_iter()
        .map(|output| (output, RuntimePolicy::default()))
        .collect::<BTreeMap<_, _>>();
    let outputs_with_active_non_fullscreen = toplevels
        .iter()
        .filter(|_| !fullscreen_always_covers)
        .filter(|toplevel| toplevel.activated && !toplevel.fullscreen)
        .flat_map(|toplevel| toplevel.outputs.iter().map(String::as_str))
        .collect::<BTreeSet<_>>();

    let mut fullscreen_anywhere = false;
    let mut shared = RuntimePolicy::default();
    for toplevel in toplevels {
        let mut any_all_outputs_app_match = false;
        let effective_any_fullscreen = toplevel.fullscreen
            && (fullscreen_always_covers
                || toplevel.outputs.iter().any(|output| {
                    !outputs_with_active_non_fullscreen.contains(output.as_str())
                })
                || toplevel.outputs.is_empty());
        if let Some(app_rule) = matching_app_rule(
            &rules.apps,
            toplevel,
            effective_any_fullscreen,
            true,
        ) {
            apply_rule_action(&mut shared, RuleAction::from(app_rule.action));
            any_all_outputs_app_match = true;
        }

        for output in &toplevel.outputs {
            let Some(policy) = policies.get_mut(output) else {
                continue;
            };
            let effective_fullscreen = toplevel.fullscreen
                && !outputs_with_active_non_fullscreen.contains(output.as_str());
            // Per-app rules override global rules only when BOTH identity and `when`
            // condition match on this output (preserving `action = "keep"` whitelists
            // without accidentally bypassing global rules for unmatched states).
            if let Some(app_rule) =
                matching_app_rule(&rules.apps, toplevel, effective_fullscreen, false)
            {
                apply_rule_action(policy, RuleAction::from(app_rule.action));
                continue;
            }
            if any_all_outputs_app_match {
                continue;
            }
            if toplevel.activated {
                apply_rule_action(policy, rules.focused);
            }
            if toplevel.maximized {
                apply_rule_action(policy, rules.maximized);
            }
            // niri keeps fullscreen on unfocused layout participants. An active
            // non-fullscreen toplevel on this output means that fullscreen is stale.
            if effective_fullscreen {
                apply_rule_action(policy, rules.fullscreen);
                fullscreen_anywhere = true;
            }
        }
    }
    // Monitor-wide scopes. On GNOME the output list only names monitors that
    // currently show a window, so a monitor with nothing on it would be missed;
    // ALL_OUTPUTS_POLICY_KEY carries the shared policy for those.
    if rules.fullscreen_all_outputs && fullscreen_anywhere {
        apply_rule_action(&mut shared, rules.fullscreen);
    }
    if rules.all_outputs {
        shared.pause |= policies.values().any(|policy| policy.pause);
        shared.mute |= policies.values().any(|policy| policy.mute);
    }
    if shared != RuntimePolicy::default() {
        for policy in policies.values_mut() {
            policy.pause |= shared.pause;
            policy.mute |= shared.mute;
        }
        policies.insert(ALL_OUTPUTS_POLICY_KEY.to_string(), shared);
    }
    policies
}

fn matching_app_rule<'a>(
    rules: &'a [AppRule],
    toplevel: &ToplevelActivity,
    effective_fullscreen: bool,
    only_all_outputs: bool,
) -> Option<&'a AppRule> {
    rules.iter().find(|rule| {
        (!only_all_outputs || rule.all_outputs)
            && app_rule_identity_matches(rule, toplevel)
            && app_rule_condition_matches(
                rule.when,
                toplevel.activated,
                toplevel.maximized,
                effective_fullscreen,
            )
    })
}

fn app_rule_identity_matches(rule: &AppRule, toplevel: &ToplevelActivity) -> bool {
    let app_id_pattern = rule.app_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let title_pattern = rule.title.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if app_id_pattern.is_none() && title_pattern.is_none() {
        return false;
    }
    if let Some(pattern) = app_id_pattern {
        if !matches_app_pattern(pattern, &toplevel.app_id) {
            return false;
        }
    }
    if let Some(pattern) = title_pattern {
        if !matches_app_pattern(pattern, &toplevel.title) {
            return false;
        }
    }
    true
}

fn app_rule_condition_matches(
    when: AppRuleCondition,
    activated: bool,
    maximized: bool,
    effective_fullscreen: bool,
) -> bool {
    match when {
        AppRuleCondition::Any => true,
        AppRuleCondition::Focused => activated,
        AppRuleCondition::Maximized => maximized,
        AppRuleCondition::Fullscreen => effective_fullscreen,
    }
}

/// Case-insensitive matcher: supports `*` wildcards when present, otherwise
/// matches as a case-insensitive substring so `mpv` matches `io.mpv.Mpv`.
pub(crate) fn matches_app_pattern(pattern: &str, value: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() || value.is_empty() {
        return false;
    }
    let pattern_lower = pattern.to_ascii_lowercase();
    let value_lower = value.to_ascii_lowercase();
    if !pattern_lower.contains('*') {
        return value_lower.contains(&pattern_lower);
    }
    glob_match(&pattern_lower, &value_lower)
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;
    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Policy entry that applies to outputs not listed by name.
pub(crate) const ALL_OUTPUTS_POLICY_KEY: &str = "*";

fn apply_rule_action(policy: &mut RuntimePolicy, action: RuleAction) {
    match action {
        RuleAction::Keep => {}
        RuleAction::Mute => policy.mute = true,
        RuleAction::Pause => policy.pause = true,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PauseState {
    manual: bool,
    rule: bool,
}

impl PauseState {
    pub(crate) fn set_manual(&mut self, paused: bool) {
        self.manual = paused;
    }

    pub(crate) fn set_rule(&mut self, paused: bool) {
        self.rule = paused;
    }

    pub(crate) fn effective(self) -> bool {
        self.manual || self.rule
    }
}

#[derive(Debug, Clone, Default)]
struct ToplevelRecord {
    outputs: BTreeSet<u32>,
    app_id: String,
    title: String,
    activated: bool,
    maximized: bool,
    fullscreen: bool,
}

#[derive(Default)]
struct ForeignToplevelProbe {
    output_globals: BTreeMap<u32, u32>,
    output_names: BTreeMap<u32, String>,
    toplevels: BTreeMap<u32, ToplevelRecord>,
    output_topology_changed: bool,
    finished: bool,
}

impl ForeignToplevelProbe {
    fn register_output_global(&mut self, global_name: u32, protocol_id: u32) {
        self.output_globals.insert(global_name, protocol_id);
    }

    fn note_output_global_added(&mut self) {
        self.output_topology_changed = true;
    }

    fn output_topology_changed(&self) -> bool {
        self.output_topology_changed
    }

    #[cfg(test)]
    fn clear_output_topology_changed(&mut self) {
        self.output_topology_changed = false;
    }

    fn record_output_name(&mut self, global_name: u32, protocol_id: u32, name: String) {
        if self.output_globals.get(&global_name) == Some(&protocol_id) {
            self.output_names.insert(protocol_id, name);
        }
    }

    fn remove_output_global(&mut self, global_name: u32) {
        let Some(protocol_id) = self.output_globals.remove(&global_name) else {
            return;
        };
        self.output_topology_changed = true;
        self.output_names.remove(&protocol_id);
        for toplevel in self.toplevels.values_mut() {
            toplevel.outputs.remove(&protocol_id);
        }
    }

    fn activities(&self) -> Vec<ToplevelActivity> {
        self.toplevels
            .values()
            .map(|toplevel| ToplevelActivity {
                outputs: toplevel
                    .outputs
                    .iter()
                    .filter_map(|id| self.output_names.get(id).cloned())
                    .collect(),
                app_id: toplevel.app_id.clone(),
                title: toplevel.title.clone(),
                activated: toplevel.activated,
                maximized: toplevel.maximized,
                fullscreen: toplevel.fullscreen,
            })
            .collect()
    }

    fn outputs(&self) -> Vec<String> {
        self.output_names.values().cloned().collect()
    }
}

#[cfg(target_os = "linux")]
pub(crate) struct ForeignToplevelMonitor {
    _connection: Connection,
    queue: wayland_client::EventQueue<ForeignToplevelProbe>,
    state: ForeignToplevelProbe,
    _manager: ZwlrForeignToplevelManagerV1,
}

#[cfg(target_os = "linux")]
impl ForeignToplevelMonitor {
    pub(crate) fn connect() -> Result<Self> {
        let connection = connection::connect_to_env()?;
        let (globals, mut queue) = registry::init_registry::<ForeignToplevelProbe>(&connection)?;
        let qh = queue.handle();
        let mut state = ForeignToplevelProbe::default();
        for global in globals
            .contents()
            .clone_list()
            .into_iter()
            .filter(|global| global.interface == "wl_output" && global.version >= 4)
        {
            let output = globals.registry().bind::<wl_output::WlOutput, _, _>(
                global.name,
                4,
                &qh,
                global.name,
            );
            state.register_output_global(global.name, output.id().protocol_id());
        }
        let manager = globals
            .bind::<ZwlrForeignToplevelManagerV1, _, _>(&qh, 1..=3, ())
            .context("compositor does not expose wlr foreign-toplevel management")?;
        queue.roundtrip(&mut state).context("failed to read initial foreign-toplevel state")?;
        queue.roundtrip(&mut state).context("failed to finish initial foreign-toplevel state")?;
        Ok(Self { _connection: connection, queue, state, _manager: manager })
    }

    pub(crate) fn poll(
        &mut self,
        timeout: Duration,
    ) -> Result<(Vec<String>, Vec<ToplevelActivity>)> {
        self.queue
            .dispatch_pending(&mut self.state)
            .context("failed to dispatch pending foreign-toplevel events")?;
        if self.state.output_topology_changed() {
            bail!("Wayland output topology changed");
        }
        if self.state.finished {
            bail!("foreign-toplevel manager finished");
        }
        if let Some(read_guard) = self.queue.prepare_read() {
            let fd = read_guard.connection_fd().as_raw_fd();
            let mut pollfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let timeout_ms = timeout.as_millis().min(i32::MAX as u128) as i32;
            let result = unsafe { libc::poll(&mut pollfd, 1, timeout_ms) };
            if result < 0 {
                let error = std::io::Error::last_os_error();
                drop(read_guard);
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error).context("failed to poll foreign-toplevel Wayland fd");
                }
            } else if result > 0 {
                if let Some(reason) = foreign_toplevel_poll_disconnect(pollfd.revents) {
                    drop(read_guard);
                    bail!("foreign-toplevel Wayland fd disconnected: {reason}");
                }
                if (pollfd.revents & libc::POLLIN) != 0 {
                    read_guard.read().context("failed to read foreign-toplevel events")?;
                    self.queue
                        .dispatch_pending(&mut self.state)
                        .context("failed to dispatch foreign-toplevel events")?;
                    if self.state.output_topology_changed() {
                        bail!("Wayland output topology changed");
                    }
                } else {
                    drop(read_guard);
                }
            } else {
                drop(read_guard);
            }
        }
        Ok((self.state.outputs(), self.state.activities()))
    }
}

#[cfg(target_os = "linux")]
impl Dispatch<wl_registry::WlRegistry, wayland_client::globals::GlobalListContents>
    for ForeignToplevelProbe
{
    fn event(
        state: &mut Self,
        _proxy: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &wayland_client::globals::GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { interface, version, .. }
                if interface == "wl_output" && version >= 4 =>
            {
                state.note_output_global_added()
            }
            wl_registry::Event::GlobalRemove { name } => state.remove_output_global(name),
            _ => {}
        }
    }
}

#[cfg(target_os = "linux")]
impl Dispatch<wl_output::WlOutput, u32> for ForeignToplevelProbe {
    fn event(
        state: &mut Self,
        proxy: &wl_output::WlOutput,
        event: wl_output::Event,
        global_name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            state.record_output_name(*global_name, proxy.id().protocol_id(), name);
        }
    }
}

#[cfg(target_os = "linux")]
impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for ForeignToplevelProbe {
    fn event(
        state: &mut Self,
        _proxy: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } => {
                state.toplevels.entry(toplevel.id().protocol_id()).or_default();
            }
            zwlr_foreign_toplevel_manager_v1::Event::Finished => state.finished = true,
            _ => {}
        }
    }

    // `toplevel` is opcode 0 and creates a handle object. wayland-client requires
    // explicit child user-data initialization for event-created protocol objects.
    wayland_client::event_created_child!(ForeignToplevelProbe, ZwlrForeignToplevelManagerV1, [
        0 => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

#[cfg(target_os = "linux")]
impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for ForeignToplevelProbe {
    fn event(
        state: &mut Self,
        proxy: &ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let id = proxy.id().protocol_id();
        let record = state.toplevels.entry(id).or_default();
        match event {
            zwlr_foreign_toplevel_handle_v1::Event::Title { title } => {
                record.title = title;
            }
            zwlr_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                record.app_id = app_id;
            }
            zwlr_foreign_toplevel_handle_v1::Event::OutputEnter { output } => {
                record.outputs.insert(output.id().protocol_id());
            }
            zwlr_foreign_toplevel_handle_v1::Event::OutputLeave { output } => {
                record.outputs.remove(&output.id().protocol_id());
            }
            zwlr_foreign_toplevel_handle_v1::Event::State { state: raw } => {
                let (maximized, activated, fullscreen) = decode_toplevel_states(&raw);
                record.maximized = maximized;
                record.activated = activated;
                record.fullscreen = fullscreen;
            }
            zwlr_foreign_toplevel_handle_v1::Event::Closed => {
                state.toplevels.remove(&id);
            }
            _ => {}
        }
    }
}

/// GNOME has no wlr foreign-toplevel protocol. The we-layerd shell extension
/// already tracks every window, so the rule collector polls its D-Bus bridge
/// instead and maps the reply onto the same ToplevelActivity shape.
#[cfg(target_os = "linux")]
pub(crate) struct GnomeToplevelMonitor {
    connection: zbus::blocking::Connection,
    bus_name: String,
}

#[cfg(target_os = "linux")]
impl GnomeToplevelMonitor {
    pub(crate) fn bus_name(&self) -> &str {
        &self.bus_name
    }

    pub(crate) fn connect(bus_name: &str) -> Result<Self> {
        let connection = zbus::blocking::Connection::session()
            .map_err(|_| crate::backend::gnome::dbus::extension_unreachable_error())?;
        crate::backend::gnome::dbus::ping_extension(bus_name)?;
        Ok(Self { connection, bus_name: bus_name.to_string() })
    }

    pub(crate) fn poll(
        &mut self,
        timeout: Duration,
    ) -> Result<(Vec<String>, Vec<ToplevelActivity>)> {
        // Keep the collector cadence in line with the Wayland monitor.
        std::thread::sleep(timeout);
        let states =
            crate::backend::gnome::dbus::get_window_states(&self.connection, &self.bus_name)?;
        Ok(gnome_activities(states))
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) struct ForeignToplevelMonitor;

#[cfg(not(target_os = "linux"))]
impl ForeignToplevelMonitor {
    pub(crate) fn connect() -> Result<Self> {
        anyhow::bail!("Wayland foreign-toplevel monitor is only supported on Linux")
    }

    pub(crate) fn poll(
        &mut self,
        _timeout: Duration,
    ) -> Result<(Vec<String>, Vec<ToplevelActivity>)> {
        Ok((Vec::new(), Vec::new()))
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) struct GnomeToplevelMonitor {
    bus_name: String,
}

#[cfg(not(target_os = "linux"))]
impl GnomeToplevelMonitor {
    pub(crate) fn bus_name(&self) -> &str {
        &self.bus_name
    }

    pub(crate) fn connect(_bus_name: &str) -> Result<Self> {
        anyhow::bail!("GNOME toplevel monitor is only supported on Linux")
    }

    pub(crate) fn poll(
        &mut self,
        _timeout: Duration,
    ) -> Result<(Vec<String>, Vec<ToplevelActivity>)> {
        Ok((Vec::new(), Vec::new()))
    }
}

#[cfg(target_os = "windows")]
pub(crate) struct WindowsToplevelMonitor {
    pid_cache: std::collections::HashMap<u32, String>,
}

#[cfg(target_os = "windows")]
impl WindowsToplevelMonitor {
    pub(crate) fn connect() -> Result<Self> {
        Ok(Self { pid_cache: std::collections::HashMap::new() })
    }

    pub(crate) fn poll(
        &mut self,
        timeout: Duration,
    ) -> Result<(Vec<String>, Vec<ToplevelActivity>)> {
        use std::ffi::c_void;
        use std::mem::size_of;
        use std::path::Path;
        use windows_sys::Win32::{
            Foundation::{CloseHandle, HWND, LPARAM, RECT},
            Graphics::{
                Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS},
                Gdi::{
                    GetMonitorInfoW, MonitorFromWindow, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
                },
            },
            System::Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
            },
            UI::WindowsAndMessaging::{
                EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
                GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed,
                GWL_EXSTYLE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
            },
        };

        std::thread::sleep(timeout);

        let mut outputs: BTreeSet<String> = crate::backend::windows::outputs::enumerate_outputs()
            .into_iter()
            .map(|o| o.name)
            .collect();

        struct EnumCtx<'a> {
            foreground: HWND,
            outputs: BTreeSet<String>,
            activities: Vec<ToplevelActivity>,
            pid_cache: &'a mut std::collections::HashMap<u32, String>,
            seen_pids: std::collections::HashSet<u32>,
        }

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
            let ctx = &mut *(lparam as *mut EnumCtx);
            if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                return 1;
            }

            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_TOOLWINDOW) != 0 && (ex_style & WS_EX_APPWINDOW) == 0 {
                return 1;
            }

            let mut cloaked: u32 = 0;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&mut cloaked as *mut u32).cast::<c_void>(),
                size_of::<u32>() as u32,
            ) == 0
                && cloaked != 0
            {
                return 1;
            }

            let mut class_buf = [0u16; 128];
            let class_len = GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32);
            let class_name = if class_len > 0 {
                String::from_utf16_lossy(&class_buf[..class_len as usize])
            } else {
                String::new()
            };
            if should_ignore_windows_class(&class_name) {
                return 1;
            }

            let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            let got_dwm_rect = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                (&mut rect as *mut RECT).cast::<c_void>(),
                size_of::<RECT>() as u32,
            ) == 0;
            if !got_dwm_rect && GetWindowRect(hwnd, &mut rect) == 0 {
                return 1;
            }
            if rect.right <= rect.left || rect.bottom <= rect.top {
                return 1;
            }

            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if hmon.is_null() {
                return 1;
            }
            let mut mon_info: MONITORINFOEXW = std::mem::zeroed();
            mon_info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(hmon, (&mut mon_info as *mut MONITORINFOEXW).cast()) == 0 {
                return 1;
            }
            let nul = mon_info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(mon_info.szDevice.len());
            let raw_dev = String::from_utf16_lossy(&mon_info.szDevice[..nul]);
            let output_name = crate::backend::windows::outputs::normalize_device_name(&raw_dev, 0);
            ctx.outputs.insert(output_name.clone());

            let mrc = mon_info.monitorInfo.rcMonitor;
            let activated = hwnd == ctx.foreground;
            let maximized = IsZoomed(hwnd) != 0;
            let fullscreen = is_rect_covering_monitor(
                (rect.left, rect.top, rect.right, rect.bottom),
                (mrc.left, mrc.top, mrc.right, mrc.bottom),
            );

            let mut title_buf = [0u16; 256];
            let title_len = GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32);
            let title = if title_len > 0 {
                String::from_utf16_lossy(&title_buf[..title_len as usize])
            } else {
                String::new()
            };

            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let app_id = if pid != 0 {
                ctx.seen_pids.insert(pid);
                if let Some(cached) = ctx.pid_cache.get(&pid) {
                    cached.clone()
                } else if let Some(stem) = query_process_stem(pid) {
                    ctx.pid_cache.insert(pid, stem.clone());
                    stem
                } else {
                    class_name
                }
            } else {
                class_name
            };

            ctx.activities.push(ToplevelActivity {
                outputs: vec![output_name],
                app_id,
                title,
                activated,
                maximized,
                fullscreen,
            });
            1
        }

        unsafe fn query_process_stem(pid: u32) -> Option<String> {
            if pid == 0 {
                return None;
            }
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(handle);
            if ok == 0 || len == 0 {
                return None;
            }
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            Path::new(&full)
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
        }

        let mut ctx = EnumCtx {
            foreground: unsafe { GetForegroundWindow() },
            outputs: std::mem::take(&mut outputs),
            activities: Vec::new(),
            pid_cache: &mut self.pid_cache,
            seen_pids: std::collections::HashSet::new(),
        };
        unsafe {
            EnumWindows(Some(enum_proc), (&mut ctx as *mut EnumCtx<'_>) as LPARAM);
        }
        let EnumCtx { outputs, activities, seen_pids, .. } = ctx;
        self.pid_cache.retain(|pid, _| seen_pids.contains(pid));
        Ok((outputs.into_iter().collect(), activities))
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_rect_covering_monitor(win: (i32, i32, i32, i32), mon: (i32, i32, i32, i32)) -> bool {
    let (wl, wt, wr, wb) = win;
    let (ml, mt, mr, mb) = mon;
    wr > wl && wb > wt && wl <= ml && wt <= mt && wr >= mr && wb >= mb
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn should_ignore_windows_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "WeLayerdWallpaperHostWindow"
            | "Windows.UI.Core.CoreWindow"
    )
}

fn gnome_activities(
    states: Vec<(String, String, String, bool, bool, bool)>,
) -> (Vec<String>, Vec<ToplevelActivity>) {
    let mut outputs = BTreeSet::new();
    let mut activities = Vec::with_capacity(states.len());
    for (output, app_id, title, activated, maximized, fullscreen) in states {
        if output.is_empty() {
            continue;
        }
        outputs.insert(output.clone());
        activities.push(ToplevelActivity {
            outputs: vec![output],
            app_id,
            title,
            activated,
            maximized,
            fullscreen,
        });
    }
    (outputs.into_iter().collect(), activities)
}

fn decode_toplevel_states(raw: &[u8]) -> (bool, bool, bool) {
    let mut maximized = false;
    let mut activated = false;
    let mut fullscreen = false;
    for value in raw
        .chunks_exact(4)
        .map(|bytes| u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    {
        match value {
            0 => maximized = true,
            2 => activated = true,
            3 => fullscreen = true,
            _ => {}
        }
    }
    (maximized, activated, fullscreen)
}

#[cfg(target_os = "linux")]
fn foreign_toplevel_poll_disconnect(revents: libc::c_short) -> Option<&'static str> {
    if (revents & libc::POLLNVAL) != 0 {
        Some("invalid fd")
    } else if (revents & libc::POLLERR) != 0 {
        Some("poll error")
    } else if (revents & libc::POLLHUP) != 0 {
        Some("hangup")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::foreign_toplevel_poll_disconnect;
    use super::{
        decode_toplevel_states, gnome_activities,
        is_rect_covering_monitor, policies_for_outputs, should_ignore_windows_class,
        ForeignToplevelProbe, PauseState, RuleAction, RuleSet, RuntimePolicy, ToplevelActivity,
        ToplevelRecord,
    };

    #[test]
    fn gnome_window_states_keep_output_identity_and_rule_precedence() {
        let (outputs, windows) = gnome_activities(vec![
            ("DP-1".into(), "org.mozilla.firefox".into(), "Browser".into(), false, true, false),
            ("eDP-1".into(), "kitty".into(), "Shell".into(), true, false, false),
            ("DP-1".into(), "steam_app_123".into(), "Game".into(), false, false, true),
            ("".into(), "ignored".into(), "Ignored".into(), true, true, true),
        ]);
        assert_eq!(outputs, ["DP-1", "eDP-1"]);
        assert_eq!(windows.len(), 3, "unresolved output names are ignored");
        let policies = policies_for_outputs(
            &RuleSet {
                focused: RuleAction::Mute,
                maximized: RuleAction::Pause,
                fullscreen: RuleAction::Pause,
                all_outputs: false,
                fullscreen_all_outputs: false,
                apps: Vec::new(),
            },
            outputs,
            &windows,
            true,
        );
        assert_eq!(policies["DP-1"], RuntimePolicy { pause: true, mute: false });
        assert_eq!(policies["eDP-1"], RuntimePolicy { pause: false, mute: true });
    }

    #[test]
    fn gnome_empty_window_reply_releases_previous_rules() {
        let (outputs, windows) = gnome_activities(Vec::new());
        assert!(outputs.is_empty());
        assert!(windows.is_empty());
        let policies = policies_for_outputs(
            &RuleSet { focused: RuleAction::Pause, ..RuleSet::default() },
            outputs,
            &windows,
            true,
        );
        assert!(policies.is_empty());
    }

    #[test]
    fn foreign_toplevel_state_array_decodes_protocol_values() {
        let raw = [0_u32, 2, 3].into_iter().flat_map(u32::to_ne_bytes).collect::<Vec<_>>();
        assert_eq!(decode_toplevel_states(&raw), (true, true, true));
    }

    #[test]
    fn windows_fullscreen_rect_and_shell_class_filters_behave_as_expected() {
        assert!(is_rect_covering_monitor((0, 0, 1920, 1080), (0, 0, 1920, 1080)));
        assert!(is_rect_covering_monitor((-8, -8, 1928, 1088), (0, 0, 1920, 1080)));
        assert!(!is_rect_covering_monitor((0, 0, 1920, 1040), (0, 0, 1920, 1080)));
        assert!(!is_rect_covering_monitor((0, 0, 0, 0), (0, 0, 1920, 1080)));

        assert!(should_ignore_windows_class("Progman"));
        assert!(should_ignore_windows_class("WorkerW"));
        assert!(should_ignore_windows_class("Shell_TrayWnd"));
        assert!(should_ignore_windows_class("WeLayerdWallpaperHostWindow"));
        assert!(!should_ignore_windows_class("Chrome_WidgetWin_1"));
    }

    #[test]
    fn output_hotplug_requires_monitor_reconnect_and_cleans_removed_membership() {
        let mut probe = ForeignToplevelProbe::default();
        probe.register_output_global(41, 401);
        probe.record_output_name(41, 401, "DP-1".to_string());
        probe.toplevels.insert(
            7,
            ToplevelRecord {
                outputs: [401].into_iter().collect(),
                activated: true,
                ..ToplevelRecord::default()
            },
        );
        assert_eq!(probe.outputs(), vec!["DP-1".to_string()]);
        assert_eq!(probe.activities()[0].outputs, vec!["DP-1".to_string()]);
        assert!(!probe.output_topology_changed());

        probe.note_output_global_added();
        assert!(probe.output_topology_changed());
        probe.clear_output_topology_changed();

        probe.remove_output_global(41);

        assert!(probe.output_topology_changed());
        assert!(probe.outputs().is_empty());
        assert!(probe.activities()[0].outputs.is_empty());

        probe.record_output_name(41, 401, "stale".to_string());
        assert!(probe.outputs().is_empty(), "events from a removed global must stay ignored");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn poll_hangup_error_and_invalid_fd_are_disconnects() {
        for revents in [libc::POLLHUP, libc::POLLERR, libc::POLLNVAL] {
            assert!(foreign_toplevel_poll_disconnect(revents).is_some());
        }
        assert!(foreign_toplevel_poll_disconnect(libc::POLLIN).is_none());
    }

    #[test]
    fn manual_pause_survives_a_temporary_rule_pause() {
        let mut pause = PauseState::default();
        pause.set_manual(true);
        pause.set_rule(true);
        assert!(pause.effective());

        pause.set_rule(false);
        assert!(pause.effective(), "clearing a rule must not resume a manually paused wallpaper");

        pause.set_manual(false);
        assert!(!pause.effective());
    }

    #[test]
    fn fullscreen_rule_ignores_unfocused_fullscreen_behind_an_active_window() {
        let policies = policies_for_outputs(
            &RuleSet { fullscreen: RuleAction::Pause, ..RuleSet::default() },
            ["DP-1".to_string()],
            &[
                ToplevelActivity {
                    outputs: vec!["DP-1".to_string()],
                    activated: false,
                    fullscreen: true,
                    ..ToplevelActivity::default()
                },
                ToplevelActivity {
                    outputs: vec!["DP-1".to_string()],
                    activated: true,
                    ..ToplevelActivity::default()
                },
            ],
            false,
        );

        assert_eq!(policies["DP-1"], RuntimePolicy::default());
    }

    #[test]
    fn all_outputs_scope_pauses_every_monitor_when_any_has_a_maximized_window() {
        let toplevels = [ToplevelActivity {
            outputs: vec!["HDMI-1".to_string()],
            maximized: true,
            ..ToplevelActivity::default()
        }];
        let outputs = ["DP-3".to_string(), "HDMI-1".to_string()];
        let per_output = policies_for_outputs(
            &RuleSet { maximized: RuleAction::Pause, ..RuleSet::default() },
            outputs.clone(),
            &toplevels,
            true,
        );
        assert_eq!(per_output["DP-3"], RuntimePolicy::default());
        assert_eq!(per_output["HDMI-1"], RuntimePolicy { pause: true, mute: false });

        let all = policies_for_outputs(
            &RuleSet { maximized: RuleAction::Pause, all_outputs: true, ..RuleSet::default() },
            outputs,
            &toplevels,
            true,
        );
        assert_eq!(all["DP-3"], RuntimePolicy { pause: true, mute: false });
        assert_eq!(all["HDMI-1"], RuntimePolicy { pause: true, mute: false });
        assert!(RuleSet { all_outputs: true, ..RuleSet::default() }.is_keep());
    }

    #[test]
    fn fullscreen_scope_pauses_every_monitor_for_a_game_but_not_for_maximized() {
        let rules = RuleSet {
            maximized: RuleAction::Pause,
            fullscreen: RuleAction::Pause,
            fullscreen_all_outputs: true,
            ..RuleSet::default()
        };
        let outputs = ["DP-3".to_string(), "HDMI-1".to_string()];
        let game = [ToplevelActivity {
            outputs: vec!["DP-3".to_string()],
            activated: true,
            fullscreen: true,
            ..ToplevelActivity::default()
        }];
        let policies = policies_for_outputs(&rules, outputs.clone(), &game, true);
        assert_eq!(policies["DP-3"], RuntimePolicy { pause: true, mute: false });
        assert_eq!(policies["HDMI-1"], RuntimePolicy { pause: true, mute: false });
        // A monitor with no windows is not in GNOME's output list at all.
        let only_game_output = policies_for_outputs(&rules, ["DP-3".to_string()], &game, true);
        assert_eq!(
            only_game_output[super::ALL_OUTPUTS_POLICY_KEY],
            RuntimePolicy { pause: true, mute: false }
        );

        let maximized = [ToplevelActivity {
            outputs: vec!["DP-3".to_string()],
            activated: true,
            maximized: true,
            ..ToplevelActivity::default()
        }];
        let policies = policies_for_outputs(&rules, outputs, &maximized, true);
        assert_eq!(policies["DP-3"], RuntimePolicy { pause: true, mute: false });
        assert_eq!(policies["HDMI-1"], RuntimePolicy::default());
        assert!(!policies.contains_key(super::ALL_OUTPUTS_POLICY_KEY));
    }

    #[test]
    fn gnome_fullscreen_pauses_even_when_another_window_on_that_output_has_focus() {
        // A Proton game that went fullscreen without taking focus from the
        // terminal behind it still covers the whole monitor on GNOME.
        let toplevels = [
            ToplevelActivity {
                outputs: vec!["DP-3".to_string()],
                activated: false,
                fullscreen: true,
                ..ToplevelActivity::default()
            },
            ToplevelActivity {
                outputs: vec!["DP-3".to_string()],
                activated: true,
                ..ToplevelActivity::default()
            },
        ];
        let policies = policies_for_outputs(
            &RuleSet { fullscreen: RuleAction::Pause, ..RuleSet::default() },
            ["DP-3".to_string(), "HDMI-1".to_string()],
            &toplevels,
            true,
        );
        assert_eq!(policies["DP-3"], RuntimePolicy { pause: true, mute: false });
        assert_eq!(policies["HDMI-1"], RuntimePolicy::default());
    }

    #[test]
    fn pause_outranks_mute_and_rules_are_scoped_to_the_toplevel_output() {
        let policies = policies_for_outputs(
            &RuleSet {
                focused: RuleAction::Mute,
                maximized: RuleAction::Mute,
                fullscreen: RuleAction::Pause,
                all_outputs: false,
                fullscreen_all_outputs: false,
                apps: Vec::new(),
            },
            ["DP-1".to_string(), "HDMI-A-1".to_string()],
            &[
                ToplevelActivity {
                    outputs: vec!["DP-1".to_string()],
                    activated: true,
                    maximized: false,
                    fullscreen: false,
                    ..ToplevelActivity::default()
                },
                ToplevelActivity {
                    outputs: vec!["HDMI-A-1".to_string()],
                    activated: false,
                    maximized: true,
                    fullscreen: true,
                    ..ToplevelActivity::default()
                },
            ],
            false,
        );

        assert_eq!(policies["DP-1"], RuntimePolicy { pause: false, mute: true });
        assert_eq!(policies["HDMI-A-1"], RuntimePolicy { pause: true, mute: true });
    }

    #[test]
    fn per_app_rules_support_whitelist_exemption_and_all_outputs_pause() {
        use we_core::config::{AppRule, AppRuleCondition, RuntimeRuleAction};

        let rules = RuleSet {
            maximized: RuleAction::Pause,
            fullscreen: RuleAction::Pause,
            apps: vec![
                // Transparent terminal stays exempt even when maximized.
                AppRule {
                    app_id: Some("kitty".into()),
                    title: None,
                    when: AppRuleCondition::Any,
                    action: RuntimeRuleAction::Keep,
                    all_outputs: false,
                },
                // Blender pauses every monitor whenever open.
                AppRule {
                    app_id: Some("blender*".into()),
                    title: None,
                    when: AppRuleCondition::Any,
                    action: RuntimeRuleAction::Pause,
                    all_outputs: true,
                },
                // Title match mutes only when focused.
                AppRule {
                    app_id: None,
                    title: Some("*youtube*".into()),
                    when: AppRuleCondition::Focused,
                    action: RuntimeRuleAction::Mute,
                    all_outputs: false,
                },
            ],
            ..RuleSet::default()
        };
        assert!(!rules.is_keep());

        let outputs = ["DP-1".to_string(), "HDMI-1".to_string()];

        // Maximized kitty is exempted from global maximized=pause.
        let policies = policies_for_outputs(
            &rules,
            outputs.clone(),
            &[ToplevelActivity {
                outputs: vec!["DP-1".into()],
                app_id: "org.kovidgoyal.kitty".into(),
                maximized: true,
                activated: true,
                ..ToplevelActivity::default()
            }],
            false,
        );
        assert_eq!(policies["DP-1"], RuntimePolicy::default());
        assert_eq!(policies["HDMI-1"], RuntimePolicy::default());

        // Blender on DP-1 pauses all outputs even when unfocused and unmaximized.
        let policies = policies_for_outputs(
            &rules,
            outputs.clone(),
            &[ToplevelActivity {
                outputs: vec!["DP-1".into()],
                app_id: "blender-4.2".into(),
                ..ToplevelActivity::default()
            }],
            false,
        );
        assert_eq!(policies["DP-1"], RuntimePolicy { pause: true, mute: false });
        assert_eq!(policies["HDMI-1"], RuntimePolicy { pause: true, mute: false });
        assert_eq!(
            policies[super::ALL_OUTPUTS_POLICY_KEY],
            RuntimePolicy { pause: true, mute: false }
        );

        // Focused YouTube window mutes only its output; unfocused does nothing.
        let policies = policies_for_outputs(
            &rules,
            outputs,
            &[ToplevelActivity {
                outputs: vec!["HDMI-1".into()],
                app_id: "firefox".into(),
                title: "Music - YouTube - Mozilla Firefox".into(),
                activated: true,
                ..ToplevelActivity::default()
            }],
            false,
        );
        assert_eq!(policies["DP-1"], RuntimePolicy::default());
        assert_eq!(policies["HDMI-1"], RuntimePolicy { pause: false, mute: true });

        // Unmatched `when` condition (unfocused YouTube while maximized) falls back to global
        // maximized=pause instead of silently bypassing global rules.
        let policies = policies_for_outputs(
            &rules,
            ["DP-1".to_string(), "HDMI-1".to_string()],
            &[ToplevelActivity {
                outputs: vec!["HDMI-1".into()],
                app_id: "firefox".into(),
                title: "Music - YouTube - Mozilla Firefox".into(),
                activated: false,
                maximized: true,
                ..ToplevelActivity::default()
            }],
            false,
        );
        assert_eq!(policies["HDMI-1"], RuntimePolicy { pause: true, mute: false });
    }
}
