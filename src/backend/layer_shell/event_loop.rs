use std::{
    io::ErrorKind,
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use tracing::{info, warn};
use wayland_backend::client::WaylandError;
use wayland_client::{
    globals::GlobalList,
    protocol::{
        wl_compositor::WlCompositor, wl_output::WlOutput, wl_seat::WlSeat, wl_shm::WlShm,
        wl_subcompositor::WlSubcompositor,
    },
    Connection, EventQueue, QueueHandle,
};
use wayland_protocols::wp::alpha_modifier::v1::client::wp_alpha_modifier_v1::WpAlphaModifierV1;
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;
use wayland_protocols::wp::{
    fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    viewporter::client::wp_viewporter::WpViewporter,
};
use wayland_protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::ZwlrLayerShellV1;
use we_core::{
    install_layout::{expand_tilde, resolve_renderer_library},
    wallpaper::{settings::WallpaperFillMode, wallpaper_type_from_source, WallpaperType},
};
use we_renderer::{FillMode, Frame, RenderConfig, RuntimeSettings, Source};

use crate::{
    backend::{
        layer_shell::{
            presenter,
            shared_frame::{FollowerReceiver, SharedFrameHub},
            state::{BufferBookkeeping, FrameCallbackState, LayerShellState, WaylandObjects},
            surface,
            transition::FadeTransition,
        },
        traits::BackendContext,
        wayland_common::{
            connection, output::OutputState, outputs::SpanRegion, registry,
            surface_role::SurfaceRole,
        },
    },
    ipc::{ControlCommand, RuntimeLoopExit},
    runtime::{
        renderer_session::RendererSession,
        status::{OptionsJsonDiagnostics, PresentBackend, RuntimeDiagnostics},
    },
};

fn env_var_enabled(name: &str) -> bool {
    std::env::var(name).map(|v| !v.is_empty() && v != "0").unwrap_or(false)
}

fn env_var_equals(name: &str, expected: &str) -> bool {
    std::env::var(name).map(|v| v == expected).unwrap_or(false)
}

fn note_frame_acquired(state: &mut LayerShellState, frame: &Frame) {
    state.frame_stats.acquired = state.frame_stats.acquired.saturating_add(1);
    match frame {
        Frame::Dmabuf(dmabuf) => {
            state.frame_stats.last_present_backend = Some(PresentBackend::Dmabuf);
            state.frame_stats.last_frame_width = dmabuf.width;
            state.frame_stats.last_frame_height = dmabuf.height;
            if dmabuf.fds_omitted {
                state.frame_stats.dmabuf_fdless_acquires =
                    state.frame_stats.dmabuf_fdless_acquires.saturating_add(1);
            }
        }
        Frame::Shm(shm) => {
            state.frame_stats.last_present_backend = Some(PresentBackend::Shm);
            state.frame_stats.last_frame_width = shm.width;
            state.frame_stats.last_frame_height = shm.height;
        }
    }
}

fn frame_interval(fps: u32) -> Duration {
    Duration::from_secs_f64(1.0 / fps.max(1) as f64)
}

fn renderer_fill_mode(value: WallpaperFillMode) -> FillMode {
    match value {
        WallpaperFillMode::Cover => FillMode::Cover,
        WallpaperFillMode::Fit => FillMode::Fit,
        WallpaperFillMode::Stretch => FillMode::Stretch,
        WallpaperFillMode::Center => FillMode::Center,
    }
}

fn extract_user_properties_json(options_json: Option<&str>) -> Option<String> {
    let raw = options_json?.trim();
    if raw.is_empty() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let properties = value.get("scene")?.get("userProperties")?;
    properties.is_object().then(|| properties.to_string())
}

#[allow(clippy::too_many_arguments)]
fn diff_live_runtime_settings(
    wallpaper_type: WallpaperType,
    current_fps: u32,
    next_fps: u32,
    current_speed: f32,
    next_speed: f32,
    current_volume: f32,
    next_volume: f32,
    current_muted: bool,
    next_muted: bool,
    current_fill_mode: WallpaperFillMode,
    next_fill_mode: WallpaperFillMode,
) -> RuntimeSettings {
    RuntimeSettings {
        fps: (next_fps != current_fps).then_some(next_fps.max(1) as i32),
        speed: (wallpaper_type != WallpaperType::Web
            && (next_speed - current_speed).abs() > f32::EPSILON)
            .then_some(next_speed),
        volume: ((next_volume - current_volume).abs() > f32::EPSILON).then_some(next_volume),
        muted: (next_muted != current_muted).then_some(next_muted),
        fill_mode: (wallpaper_type == WallpaperType::Scene && next_fill_mode != current_fill_mode)
            .then(|| renderer_fill_mode(next_fill_mode)),
    }
}

fn can_present_next_frame(state: &LayerShellState) -> bool {
    state.running
        && !state.pause_state.effective()
        && !state.stopping
        && (!state.frame_callback.gated
            || (state.frame_callback.ready_for_next_frame && !state.frame_callback.pending))
        && state.buffers.in_flight.len() < state.buffers.max_in_flight
}

// The frame-ready eventfd is level-triggered. Do not poll it while a frame
// cannot be consumed, or a queued notification will turn the loop into a
// busy loop (notably while a fullscreen rule has paused the session).
fn renderer_poll_events(state: &LayerShellState) -> libc::c_short {
    if can_present_next_frame(state) {
        libc::POLLIN
    } else {
        0
    }
}

/// A window rule can ask to pause an output before it has drawn anything, e.g.
/// when the daemon starts while a maximized or fullscreen window covers that
/// screen. Present one frame first: GNOME clones the renderer window into the
/// overview and desktop backgrounds, and an empty window shows the static
/// desktop image there instead of the (paused) wallpaper.
fn defer_rule_pause(state: &LayerShellState, rule_pause: bool) -> bool {
    rule_pause && state.frame_stats.presented == 0 && !state.pause_state.effective()
}

fn apply_pause_state(state: &mut LayerShellState, previous: bool) {
    let current = state.pause_state.effective();
    if current == previous {
        return;
    }
    if let Some(session) = state.session.as_mut() {
        if current {
            session.pause();
        } else {
            session.resume();
            state.frame_callback.ready_for_next_frame = true;
        }
    }
}

fn apply_host_integrations(
    state: &mut LayerShellState,
    host: &crate::runtime::integrations::HostIntegrations,
) -> Option<u32> {
    let snapshot = host.snapshot_for_output(&state.output_name);

    if snapshot.policy_generation != state.policy_generation {
        let defer_pause = defer_rule_pause(state, snapshot.policy.pause);
        let was_paused = state.pause_state.effective();
        state.pause_state.set_rule(snapshot.policy.pause && !defer_pause);
        apply_pause_state(state, was_paused);
        state.rule_muted = snapshot.policy.mute;
        let desired_muted = state.configured_muted || state.rule_muted;
        if desired_muted != state.applied_muted {
            if let Some(session) = state.session.as_mut() {
                if let Err(error) = session.set_muted(desired_muted) {
                    warn!(output = %state.output_name, %error, "failed to apply rule mute state");
                } else {
                    state.applied_muted = desired_muted;
                }
            }
        }
        state.diagnostics.rule_muted = state.rule_muted;
        // A deferred pause leaves the generation unapplied so the next loop
        // pass, after the first frame is on screen, pauses for real.
        if !defer_pause {
            state.policy_generation = snapshot.policy_generation;
        }
    }

    if snapshot.media_generation != state.media_generation {
        state.diagnostics.media_integration_supported =
            matches!(state.wallpaper_type, WallpaperType::Scene);
        if matches!(state.wallpaper_type, WallpaperType::Scene) {
            if let Some(session) = state.session.as_mut() {
                match session.set_media_state(&snapshot.media) {
                    Ok(true) => {}
                    Ok(false) => state.diagnostics.media_integration_supported = false,
                    Err(error) => {
                        warn!(output = %state.output_name, %error, "failed to inject media state")
                    }
                }
            }
        }
        state.media_generation = snapshot.media_generation;
    }

    if snapshot.audio_generation != state.audio_generation {
        state.diagnostics.audio_integration_supported =
            matches!(state.wallpaper_type, WallpaperType::Scene | WallpaperType::Web);
        if matches!(state.wallpaper_type, WallpaperType::Scene | WallpaperType::Web) {
            if let Some(session) = state.session.as_mut() {
                match session.push_audio_samples(&snapshot.audio) {
                    Ok(true) => {}
                    Ok(false) => state.diagnostics.audio_integration_supported = false,
                    Err(error) => {
                        warn!(output = %state.output_name, %error, "failed to inject audio spectrum")
                    }
                }
            }
        }
        state.audio_generation = snapshot.audio_generation;
    }
    snapshot.fps_limit
}

fn poll_timeout(now: Instant, next_tick_at: Instant, state: &LayerShellState) -> i32 {
    let base = if can_present_next_frame(state) {
        next_tick_at
            .checked_duration_since(now)
            .unwrap_or_default()
            .min(Duration::from_millis(100))
            .as_millis() as i32
    } else {
        100
    };
    if state.fade_transition.as_ref().is_some_and(FadeTransition::is_active)
        && state.frame_stats.presented > 0
    {
        base.min(16)
    } else {
        base
    }
}

fn poll_wayland(poll_fds: &mut [libc::pollfd; 2], timeout_ms: i32) -> Result<i32> {
    let result =
        unsafe { libc::poll(poll_fds.as_mut_ptr(), poll_fds.len() as libc::nfds_t, timeout_ms) };
    if result > 0 && (poll_fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
        anyhow::bail!("Wayland connection disconnected (poll revents: {:#x})", poll_fds[0].revents);
    }
    Ok(result)
}

fn flush_wayland_stop(conn: &Connection, state: &mut LayerShellState) -> Result<()> {
    info!("flush begin");
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match conn.flush() {
            Ok(()) => {
                state.release_pending_send_fds();
                info!("flush end");
                return Ok(());
            }
            Err(WaylandError::Io(err)) if err.kind() == ErrorKind::WouldBlock => {
                let Some(read_guard) = conn.prepare_read() else {
                    continue;
                };
                let fd = read_guard.connection_fd().as_raw_fd();
                let mut poll_fd = libc::pollfd { fd, events: libc::POLLOUT, revents: 0 };
                let timeout_ms = deadline
                    .checked_duration_since(Instant::now())
                    .unwrap_or_default()
                    .as_millis()
                    .min(i32::MAX as u128) as i32;
                if timeout_ms == 0 {
                    drop(read_guard);
                    return Err(anyhow::anyhow!("timed out flushing Wayland stop detach"));
                }
                let poll_result = unsafe { libc::poll(&mut poll_fd, 1, timeout_ms) };
                drop(read_guard);
                if poll_result < 0 {
                    let poll_err = std::io::Error::last_os_error();
                    if poll_err.kind() == ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(poll_err).context("failed polling Wayland fd during stop flush");
                }
            }
            Err(err) => return Err(err).context("failed to flush Wayland stop detach"),
        }
    }
}

fn stop_and_drop_session(state: &mut LayerShellState) {
    let Some(session) = state.session.take() else {
        return;
    };

    info!("session.stop begin");
    session.stop();
    info!("session.stop end");
}

fn bind_named_output(
    globals: &GlobalList,
    event_queue: &mut EventQueue<LayerShellState>,
    qh: &QueueHandle<LayerShellState>,
    state: &mut LayerShellState,
    target_output: &str,
) -> Result<(WlOutput, u32)> {
    let output_globals = globals
        .contents()
        .clone_list()
        .into_iter()
        .filter(|global| global.interface == "wl_output")
        .collect::<Vec<_>>();
    if output_globals.is_empty() {
        anyhow::bail!("compositor did not expose any wl_output globals");
    }

    state.discovered_output_names.clear();
    let mut probes = Vec::with_capacity(output_globals.len());
    for global in &output_globals {
        if global.version < 4 {
            anyhow::bail!("wl_output global {} does not expose stable output names", global.name);
        }
        probes.push(globals.registry().bind::<WlOutput, _, _>(global.name, 4, qh, global.name));
    }
    event_queue
        .roundtrip(state)
        .with_context(|| format!("failed to resolve Wayland output '{target_output}'"))?;

    let global_name = state
        .discovered_output_names
        .iter()
        .find_map(|(global_name, name)| (name == target_output).then_some(*global_name))
        .ok_or_else(|| {
            anyhow::anyhow!("Wayland output '{target_output}' is no longer available")
        })?;
    let global = output_globals
        .iter()
        .find(|global| global.name == global_name)
        .ok_or_else(|| anyhow::anyhow!("Wayland output '{target_output}' disappeared"))?;
    let selected =
        globals.registry().bind::<WlOutput, _, _>(global.name, global.version.min(4), qh, ());
    drop(probes);
    Ok((selected, output_globals.len() as u32))
}

fn exit_runtime_loop(
    conn: &Connection,
    state: &mut LayerShellState,
    exit: RuntimeLoopExit,
    label: &'static str,
) -> Result<RuntimeLoopExit> {
    info!("{label} received");
    info!("detach surface begin");
    surface::begin_stop_teardown(state).context("failed to detach Wayland surface")?;
    info!("detach surface end");

    flush_wayland_stop(conn, state)?;
    state.clear_in_flight_buffers();
    stop_and_drop_session(state);

    match exit {
        RuntimeLoopExit::Stop => info!("returning RuntimeLoopExit::Stop"),
        RuntimeLoopExit::RestartCurrent => info!("returning RuntimeLoopExit::RestartCurrent"),
        RuntimeLoopExit::Reconfigure => info!("returning RuntimeLoopExit::Reconfigure"),
    }
    Ok(exit)
}

pub(crate) struct SharedProducerConfig {
    pub(crate) hub: SharedFrameHub,
    pub(crate) span_region: Option<SpanRegion>,
    pub(crate) forced_render_size: Option<(u32, u32)>,
}

pub(crate) fn run_output(ctx: BackendContext<'_>, target_output: &str) -> Result<RuntimeLoopExit> {
    run_output_with_shared(ctx, target_output, SurfaceRole::LayerShell, None)
}

pub(crate) fn run_output_with_role(
    ctx: BackendContext<'_>,
    target_output: &str,
    role: SurfaceRole<'_>,
) -> Result<RuntimeLoopExit> {
    run_output_with_shared(ctx, target_output, role, None)
}

pub(crate) fn run_output_with_shared(
    ctx: BackendContext<'_>,
    target_output: &str,
    role: SurfaceRole<'_>,
    shared_producer: Option<SharedProducerConfig>,
) -> Result<RuntimeLoopExit> {
    if ctx.shutdown_requested.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(RuntimeLoopExit::Stop);
    }

    let cfg = ctx.cfg;
    let control_rx = ctx.control_rx;
    let status_sink = ctx.status_sink;
    let host_integrations = ctx.host_integrations.clone();

    let conn = connection::connect_to_env()?;
    let (globals, mut event_queue) = registry::init_registry::<LayerShellState>(&conn)?;
    let qh = event_queue.handle();

    let compositor: WlCompositor =
        globals.bind(&qh, 4..=6, ()).context("failed to bind wl_compositor")?;
    let layer_shell = globals.bind::<ZwlrLayerShellV1, _, _>(&qh, 1..=5, ()).ok();
    let xdg_wm_base = if matches!(role, SurfaceRole::XdgToplevel { .. }) {
        Some(
            globals
                .bind::<XdgWmBase, _, _>(&qh, 1..=6, ())
                .context("xdg_wm_base unavailable for GNOME window bridge")?,
        )
    } else {
        None
    };
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).context("failed to bind wl_shm")?;

    let dmabuf_global =
        globals.contents().clone_list().into_iter().find(|g| g.interface == "zwp_linux_dmabuf_v1");
    let dmabuf_version = dmabuf_global.as_ref().map(|g| g.version).unwrap_or(0);
    let dmabuf = globals.bind::<ZwpLinuxDmabufV1, _, _>(&qh, 3..=4, ()).ok();

    let seat = globals.bind::<WlSeat, _, _>(&qh, 1..=10, ()).ok();
    let cursor_shape_manager = globals.bind::<WpCursorShapeManagerV1, _, _>(&qh, 1..=1, ()).ok();
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ()).ok();
    let fractional_scale_manager =
        globals.bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ()).ok();
    let alpha_modifier = globals.bind::<WpAlphaModifierV1, _, _>(&qh, 1..=1, ()).ok();
    let subcompositor = globals.bind::<WlSubcompositor, _, _>(&qh, 1..=1, ()).ok();

    let cache_path = expand_tilde(&cfg.renderer.cache_path);
    let source_path = expand_tilde(&cfg.renderer.source);
    let assets_path = expand_tilde(&cfg.renderer.assets_path);
    let wallpaper_type = wallpaper_type_from_source(&source_path).unwrap_or_else(|error| {
        warn!(source = %source_path.display(), %error, "could not determine wallpaper type for host integrations");
        WallpaperType::Unknown
    });

    if let Some(install_root) = option_env!("WE_LAYERD_RENDERER_INSTALL_ROOT") {
        std::env::set_var("WE_LAYERD_RENDERER_INSTALL_ROOT", install_root);
    }
    let cache_path_arg =
        if cfg.renderer.cache_path.trim().is_empty() { None } else { Some(cache_path.as_path()) };

    let library_path = resolve_renderer_library(&cfg.renderer.library_path)?;
    let mut session = RendererSession::create(&library_path, cache_path_arg)?;
    let media_integration_supported =
        matches!(wallpaper_type, WallpaperType::Scene) && session.supports_media_state();
    let audio_integration_supported =
        matches!(wallpaper_type, WallpaperType::Scene | WallpaperType::Web)
            && session.supports_audio_samples();

    let (options_json_present, options_json_len, options_json_valid) =
        cfg.renderer.options_json_diagnostics();

    let shared_hub = shared_producer.as_ref().map(|cfg| cfg.hub.clone());
    let shared_span_region = shared_producer.as_ref().and_then(|cfg| cfg.span_region);
    let shared_forced_render_size = shared_producer.as_ref().and_then(|cfg| cfg.forced_render_size);

    let mut output = OutputState::new(cfg.general.scale_mode);
    // The video backend scales frames to the exact render size without keeping
    // their aspect ratio, so portrait outputs must render videos landscape.
    output.landscape_content =
        matches!(wallpaper_type, WallpaperType::Video) && shared_forced_render_size.is_none();
    output.span_region = shared_span_region;
    output.recompute_geometry();
    let presentation_geometry = output.geometry;
    // Seed the tray mute too, so the first policy pass does not open an audio device that
    // `apply_host_integrations` is about to mute anyway.
    let tray_muted = host_integrations.manual_muted();
    let mut state = LayerShellState {
        output_name: target_output.to_string(),
        output_source: cfg.renderer.source.clone(),
        objects: WaylandObjects::default(),
        output,
        presentation_geometry,
        pointer_input: Default::default(),
        pointer_surface: None,
        input_proxy: None,
        last_input_region: None,
        buffers: BufferBookkeeping::default(),
        frame_callback: FrameCallbackState {
            pending: false,
            ready_for_next_frame: true,
            last_done_msec: None,
            gated: matches!(role, SurfaceRole::LayerShell),
        },
        frame_stats: Default::default(),
        diagnostics: RuntimeDiagnostics {
            prefer_dmabuf_configured: cfg.renderer.prefer_dmabuf,
            prefer_dmabuf_effective: cfg.renderer.prefer_dmabuf,
            allow_shm_fallback: cfg.renderer.allow_shm_fallback,
            media_integration_supported,
            audio_integration_supported,
            options_json: OptionsJsonDiagnostics {
                present: options_json_present,
                len: options_json_len,
                valid: options_json_valid,
            },
            ..Default::default()
        },
        dmabuf_feedback: Default::default(),
        dmabuf_version: 0,
        compositor_version: 0,
        output_count: 0,
        running: true,
        configured: false,
        session: None,
        interactive: cfg.general.interactive,
        gnome_menu_bus: matches!(role, SurfaceRole::XdgToplevel { .. })
            .then(|| cfg.gnome.extension_dbus_name.clone()),
        desktop_pointer: None,
        // GNOME uses a native XDG window and not a layer-shell input proxy.
        input_mode: if matches!(role, SurfaceRole::XdgToplevel { .. }) {
            we_core::config::InputMode::Direct
        } else {
            cfg.general.input_mode
        },
        render_resolution_follows_output: cfg.renderer.render_width.is_none()
            && cfg.renderer.render_height.is_none()
            && shared_forced_render_size.is_none(),
        pause_state: crate::runtime::rules::PauseState::default(),
        // The tray mute is not part of the config mask: it arrives through the policy
        // snapshot, so only the applied state is seeded here. Recording it as applied keeps
        // the first policy pass from reopening a device the session already started muted.
        configured_muted: cfg.renderer.muted || cfg.renderer.suppress_audio,
        rule_muted: false,
        applied_muted: cfg.renderer.muted || cfg.renderer.suppress_audio || tray_muted,
        wallpaper_type,
        media_generation: 0,
        audio_generation: 0,
        policy_generation: 0,
        stopping: false,
        pending_input_events: crate::runtime::input::PendingInput::default(),
        discovered_output_names: Default::default(),
        fade_transition: if matches!(role, SurfaceRole::LayerShell) {
            FadeTransition::from_config(cfg.general.transition, cfg.general.transition_duration_ms)
        } else {
            None
        },
        fade_overlay: None,
    };
    state.output.render_size_override =
        match (cfg.renderer.render_width, cfg.renderer.render_height) {
            (Some(width), Some(height)) => Some((width.max(1), height.max(1))),
            _ => shared_forced_render_size,
        };

    // Must be in place before the seat creates its pointer during surface setup.
    state.objects.cursor_shape_manager = cursor_shape_manager;

    let (selected_output, output_count) =
        bind_named_output(&globals, &mut event_queue, &qh, &mut state, target_output)?;

    surface::init_wayland(
        &conn,
        &qh,
        &mut state,
        compositor,
        selected_output,
        output_count,
        layer_shell,
        xdg_wm_base,
        role,
        shm,
        dmabuf,
        dmabuf_version,
        seat,
        viewporter,
        fractional_scale_manager,
        alpha_modifier,
        subcompositor,
    )?;
    status_sink(state.snapshot());

    // Commit without a buffer so layer-shell or xdg-shell can configure the surface.
    surface::update_input_region(&mut state, &qh, true);

    // Wait for the first configure
    while !state.configured {
        event_queue.roundtrip(&mut state).context("failed waiting for surface configure")?;
        state.update_render_extent();
        state.update_viewport_destination();
    }

    if state.output.logical_width == 0 {
        state.output.logical_width = state.output.fallback_width;
    }
    if state.output.logical_height == 0 {
        state.output.logical_height = state.output.fallback_height;
    }
    state.update_render_extent();
    state.update_viewport_destination();

    // linux-dmabuf v4 distinguishes unknown feedback from an explicitly empty format set.
    // Complete the initial surface-feedback exchange before binding the renderer so Scene does
    // not first bind SHM and immediately rebind to DMA-BUF while its asynchronous loader is active.
    if state.objects.dmabuf_feedback.is_some()
        && state.dmabuf_feedback.formats_for_renderer(state.dmabuf_version).is_none()
    {
        event_queue
            .roundtrip(&mut state)
            .context("failed waiting for initial DMA-BUF surface feedback")?;
    }

    // Set source
    let source = Source {
        uri: source_path.display().to_string(),
        assets_uri: assets_path.display().to_string(),
        fps: cfg.renderer.fps as i32,
        speed: cfg.renderer.speed,
        volume: cfg.renderer.volume,
        // A worker that does not own audio stays silent however the wallpaper profile is
        // rewritten later, e.g. when a playlist advances. The tray mute is seeded here so a
        // wallpaper switched while muted never opens its audio device for a few frames.
        muted: cfg.renderer.muted || cfg.renderer.suppress_audio || tray_muted,
        options_json: cfg.renderer.options_json.clone(),
    };
    session.set_source(source)?;

    let advertised_formats = state.dmabuf_feedback.formats_for_renderer(state.dmabuf_version);
    if let Some(advertised_formats) = advertised_formats {
        let renderer_formats: Vec<(u32, u64)> =
            advertised_formats.iter().map(|format| (format.fourcc, format.modifier)).collect();
        session.set_dmabuf_formats(&renderer_formats)?;
        state.diagnostics.dmabuf_formats_known = true;
        state.diagnostics.dmabuf_format_count = renderer_formats.len();
    } else {
        tracing::warn!("initial DMA-BUF surface feedback did not complete; keeping renderer capability state unknown");
        state.diagnostics.dmabuf_formats_known = false;
        state.diagnostics.dmabuf_format_count = 0;
    }

    // Determine dmabuf preference
    let prefer_dmabuf = if env_var_enabled("__NV_PRIME_RENDER_OFFLOAD")
        || env_var_equals("__VK_LAYER_NV_optimus", "NVIDIA_only")
    {
        info!("NVIDIA prime-render-offload detected; forcing SHM fallback");
        state.diagnostics.nvidia_prime_offload_detected = true;
        state.diagnostics.prefer_dmabuf_effective = false;
        false
    } else {
        cfg.renderer.prefer_dmabuf
    };

    // Set render config BEFORE play
    let render_width = cfg.renderer.render_width.unwrap_or(state.output.geometry.render_width);
    let render_height = cfg.renderer.render_height.unwrap_or(state.output.geometry.render_height);
    session.configure(RenderConfig {
        width: render_width,
        height: render_height,
        enable_valid_layer: false,
        prefer_dmabuf,
        allow_shm_fallback: cfg.renderer.allow_shm_fallback,
        msaa_samples: cfg.renderer.msaa_samples.max(1),
        fill_mode: renderer_fill_mode(cfg.renderer.fill_mode),
        rotation_degrees: cfg.renderer.rotation_degrees,
    })?;
    session.play()?;
    if let Some(hub) = &shared_hub {
        hub.begin_session(&state.output_source);
    }
    let mut synced_buffer_generation = state.buffers.generation;
    let renderer_frame_fd = session.frame_ready_fd()?;
    state.session = Some(session);
    let initial_fps_cap = apply_host_integrations(&mut state, &host_integrations);
    state.refresh_renderer_diagnostics();
    status_sink(state.snapshot());

    info!(
        logical_width = state.output.logical_width,
        logical_height = state.output.logical_height,
        render_width = state.output.geometry.render_width,
        render_height = state.output.geometry.render_height,
        scale = state.output.render_scale_factor(),
        "starting renderer-backed wayland surface"
    );

    let mut last_acquire_status: i32 = 1;
    let mut last_log = std::time::Instant::now();
    let mut configured_fps = cfg.renderer.fps.max(1);
    let mut applied_speed = cfg.renderer.speed;
    let mut applied_volume = cfg.renderer.volume;
    let mut applied_fill_mode = cfg.renderer.fill_mode;
    let mut applied_user_properties =
        extract_user_properties_json(cfg.renderer.options_json.as_deref());
    let initial_fps = configured_fps.min(initial_fps_cap.unwrap_or(configured_fps)).max(1);
    let mut render_interval = frame_interval(initial_fps);
    let mut next_tick_at = Instant::now();

    // Main loop
    loop {
        if !state.running {
            let exit = exit_runtime_loop(&conn, &mut state, RuntimeLoopExit::Stop, "Stop")?;
            status_sink(state.snapshot());
            return Ok(exit);
        }

        // Handle control commands
        while let Ok(cmd) = control_rx.try_recv() {
            match cmd {
                ControlCommand::Stop => {
                    let exit = exit_runtime_loop(&conn, &mut state, RuntimeLoopExit::Stop, "Stop")?;
                    status_sink(state.snapshot());
                    return Ok(exit);
                }
                ControlCommand::Pause => {
                    let was_paused = state.pause_state.effective();
                    state.pause_state.set_manual(true);
                    apply_pause_state(&mut state, was_paused);
                    status_sink(state.snapshot());
                }
                ControlCommand::Resume => {
                    let was_paused = state.pause_state.effective();
                    state.pause_state.set_manual(false);
                    apply_pause_state(&mut state, was_paused);
                    status_sink(state.snapshot());
                }
                ControlCommand::Reload => {
                    let exit = exit_runtime_loop(
                        &conn,
                        &mut state,
                        RuntimeLoopExit::RestartCurrent,
                        "Reload",
                    )?;
                    status_sink(state.snapshot());
                    return Ok(exit);
                }
                ControlCommand::Reconfigure => {
                    let exit = exit_runtime_loop(
                        &conn,
                        &mut state,
                        RuntimeLoopExit::Reconfigure,
                        "Reconfigure",
                    )?;
                    status_sink(state.snapshot());
                    return Ok(exit);
                }
                ControlCommand::LiveUpdate => {
                    let next_cfg = match ctx.desired_cfg.lock() {
                        Ok(guard) => guard.clone(),
                        Err(_) => {
                            let exit = exit_runtime_loop(
                                &conn,
                                &mut state,
                                RuntimeLoopExit::Reconfigure,
                                "LiveUpdateFallback",
                            )?;
                            status_sink(state.snapshot());
                            return Ok(exit);
                        }
                    };
                    let next_fps = next_cfg.renderer.fps.max(1);
                    let next_configured_muted =
                        next_cfg.renderer.muted || next_cfg.renderer.suppress_audio;
                    let next_desired_muted = next_configured_muted || state.rule_muted;
                    let settings = diff_live_runtime_settings(
                        state.wallpaper_type,
                        configured_fps,
                        next_fps,
                        applied_speed,
                        next_cfg.renderer.speed,
                        applied_volume,
                        next_cfg.renderer.volume,
                        state.applied_muted,
                        next_desired_muted,
                        applied_fill_mode,
                        next_cfg.renderer.fill_mode,
                    );
                    let next_user_properties =
                        extract_user_properties_json(next_cfg.renderer.options_json.as_deref());
                    let apply_result = (|| -> Result<()> {
                        if let Some(session) = state.session.as_mut() {
                            session.apply_runtime_settings(settings)?;
                            if state.wallpaper_type == WallpaperType::Scene
                                && next_user_properties != applied_user_properties
                            {
                                let payload = next_user_properties.as_deref().unwrap_or("{}");
                                session.set_user_properties_json(payload)?;
                            }
                        }
                        Ok(())
                    })();
                    if let Err(error) = apply_result {
                        warn!(
                            output = %state.output_name,
                            %error,
                            "live runtime update failed; falling back to reconfigure"
                        );
                        let exit = exit_runtime_loop(
                            &conn,
                            &mut state,
                            RuntimeLoopExit::Reconfigure,
                            "LiveUpdateFallback",
                        )?;
                        status_sink(state.snapshot());
                        return Ok(exit);
                    }
                    configured_fps = next_fps;
                    applied_speed = next_cfg.renderer.speed;
                    applied_volume = next_cfg.renderer.volume;
                    applied_fill_mode = next_cfg.renderer.fill_mode;
                    applied_user_properties = next_user_properties;
                    state.configured_muted = next_configured_muted;
                    state.applied_muted = next_desired_muted;
                    state.refresh_renderer_diagnostics();
                    status_sink(state.snapshot());
                    info!(
                        output = %state.output_name,
                        fps = configured_fps,
                        speed = applied_speed,
                        volume = applied_volume,
                        muted = state.applied_muted,
                        "applied live runtime settings without session restart"
                    );
                }
                // Handled globally in the IPC layer; a worker is never the
                // target of a manual mute.
                ControlCommand::Mute | ControlCommand::Unmute => {}
            }
        }

        let adaptive_fps_cap = apply_host_integrations(&mut state, &host_integrations);
        let effective_fps = configured_fps.min(adaptive_fps_cap.unwrap_or(configured_fps)).max(1);
        let updated_interval = frame_interval(effective_fps);
        if updated_interval != render_interval {
            render_interval = updated_interval;
            // A reduced FPS cap must not allow an immediate tick from the previous cadence.
            next_tick_at = Instant::now() + render_interval;
            info!(output = %state.output_name, effective_fps, "adaptive render rate changed");
        }

        // Forward input events (local + any follower surfaces sharing this renderer)
        let input_events = state.pending_input_events.drain();
        if let Some(ref mut session) = state.session {
            for event in input_events {
                let _ = session.session.send_input_event(event);
            }
            if let Some(hub) = shared_hub.as_ref() {
                for event in hub.drain_input() {
                    let _ = session.session.send_input_event(event);
                }
            }
        }

        state.collect_released_buffers();
        if state.frame_stats.presented > 0
            && state.fade_transition.as_ref().is_some_and(FadeTransition::is_active)
        {
            surface::step_fade_transition(&mut state, &qh, Instant::now(), true);
        }
        status_sink(state.snapshot());

        // Tick at the configured rate. The renderer eventfd signals when that work produces a frame.
        let now = Instant::now();
        let blocked_by_backpressure = state.buffers.in_flight.len() >= state.buffers.max_in_flight;
        if blocked_by_backpressure && now >= next_tick_at && !state.pause_state.effective() {
            state.frame_stats.skipped_by_backpressure =
                state.frame_stats.skipped_by_backpressure.saturating_add(1);
        }
        if can_present_next_frame(&state) && now >= next_tick_at {
            if let Some(ref mut session) = state.session {
                session.tick()?;
                next_tick_at = now + render_interval;
            }
        }

        // Flush
        let flush_blocked = match event_queue.flush() {
            Ok(()) => {
                state.release_pending_send_fds();
                false
            }
            Err(WaylandError::Io(err)) if err.kind() == ErrorKind::WouldBlock => true,
            Err(err) => return Err(err).context("failed to flush Wayland connection"),
        };

        // 5-second stats log
        let now = std::time::Instant::now();
        if now.duration_since(last_log) >= Duration::from_secs(5) {
            last_log = now;
            state.refresh_renderer_diagnostics();
            let status_text = match last_acquire_status {
                0 => "ok",
                1 => "no-frame",
                _ => "error",
            };
            info!(
                acquired = state.frame_stats.acquired,
                presented = state.frame_stats.presented,
                no_frame_polls = state.frame_stats.no_frame_polls,
                in_flight = state.frame_stats.in_flight_count,
                wayland_buffers_created = state.frame_stats.wayland_buffers_created,
                wayland_buffers_reused = state.frame_stats.wayland_buffers_reused,
                dmabuf_fdless_acquires = state.frame_stats.dmabuf_fdless_acquires,
                last_present_backend = state
                    .frame_stats
                    .last_present_backend
                    .map(|backend| backend.as_str())
                    .unwrap_or("unknown"),
                last_acquire_status = status_text,
                last_acquire_status_code = last_acquire_status,
                "renderer stats"
            );
        }

        // Poll and dispatch
        event_queue
            .dispatch_pending(&mut state)
            .context("failed to dispatch pending Wayland events")?;
        status_sink(state.snapshot());

        let Some(read_guard) = event_queue.prepare_read() else {
            state.collect_released_buffers();
            status_sink(state.snapshot());
            continue;
        };

        let wayland_fd = read_guard.connection_fd().as_raw_fd();
        let mut poll_fds = [
            libc::pollfd {
                fd: wayland_fd,
                events: libc::POLLIN | if flush_blocked { libc::POLLOUT } else { 0 },
                revents: 0,
            },
            libc::pollfd {
                fd: renderer_frame_fd,
                events: renderer_poll_events(&state),
                revents: 0,
            },
        ];
        let timeout_ms = poll_timeout(Instant::now(), next_tick_at, &state);
        let poll_result = poll_wayland(&mut poll_fds, timeout_ms)?;

        if poll_result < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == ErrorKind::Interrupted {
                drop(read_guard);
                continue;
            }
            return Err(err).context("failed to poll Wayland fd");
        }
        if poll_result == 0 {
            drop(read_guard);
            while event_queue.dispatch_pending(&mut state).unwrap_or(0) > 0 {}
            state.collect_released_buffers();
            status_sink(state.snapshot());
            continue;
        }
        if (poll_fds[1].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
            drop(read_guard);
            return Err(anyhow::anyhow!("renderer frame-ready fd became invalid"));
        }
        if (poll_fds[0].revents & libc::POLLIN) != 0 {
            read_guard.read().context("failed to read Wayland events")?;
            event_queue
                .dispatch_pending(&mut state)
                .context("failed to dispatch Wayland events after read")?;
            status_sink(state.snapshot());
        } else {
            drop(read_guard);
        }
        if flush_blocked && (poll_fds[0].revents & libc::POLLOUT) != 0 {
            match event_queue.flush() {
                Ok(()) => state.release_pending_send_fds(),
                Err(WaylandError::Io(err)) if err.kind() == ErrorKind::WouldBlock => {}
                Err(err) => return Err(err).context("failed to flush Wayland fd after POLLOUT"),
            }
        }

        if (poll_fds[1].revents & libc::POLLIN) != 0 && can_present_next_frame(&state) {
            if let Some(hub) = shared_hub.as_ref() {
                if state.buffers.generation != synced_buffer_generation {
                    hub.begin_session(&state.output_source);
                    synced_buffer_generation = state.buffers.generation;
                }
            }
            let local_reusable_mask = state.reusable_buffer_mask();
            let reusable_buffer_mask = match shared_hub.as_ref() {
                Some(hub) => hub.effective_reusable_mask(local_reusable_mask),
                None => local_reusable_mask,
            };
            if let Some(ref mut session) = state.session {
                match session.acquire_frame(reusable_buffer_mask)? {
                    Some(frame) => {
                        if let Some(hub) = shared_hub.as_ref() {
                            hub.publish(&frame);
                        }
                        note_frame_acquired(&mut state, &frame);
                        presenter::present_frame(&mut state, &qh, frame)
                            .context("failed to present frame")?;
                        last_acquire_status = 0;
                        status_sink(state.snapshot());
                    }
                    None => {
                        state.frame_stats.no_frame_polls =
                            state.frame_stats.no_frame_polls.saturating_add(1);
                        last_acquire_status = 1;
                    }
                }
            }
        }

        state.collect_released_buffers();
        if state.frame_stats.presented > 0
            && state.fade_transition.as_ref().is_some_and(FadeTransition::is_active)
        {
            surface::step_fade_transition(&mut state, &qh, Instant::now(), true);
        }
        status_sink(state.snapshot());
    }
}

fn take_follower_frame(state: &mut LayerShellState, receiver: &FollowerReceiver) -> Option<Frame> {
    let (frame, new_source) = receiver.take_latest_frame()?;
    if let Some(source) = new_source {
        state.invalidate_reusable();
        state.output_source = source;
    }
    note_frame_acquired(state, &frame);
    Some(frame)
}

/// Lightweight Wayland presentation loop for a Clone or Span follower output.
/// Presents zero-copy duplicated frames published by the primary output's renderer session.
pub(crate) fn run_follower_output(
    ctx: BackendContext<'_>,
    target_output: &str,
    receiver: FollowerReceiver,
    span_region: Option<SpanRegion>,
) -> Result<RuntimeLoopExit> {
    if ctx.shutdown_requested.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(RuntimeLoopExit::Stop);
    }

    let cfg = ctx.cfg;
    let control_rx = ctx.control_rx;
    let status_sink = ctx.status_sink;

    let conn = connection::connect_to_env()?;
    let (globals, mut event_queue) = registry::init_registry::<LayerShellState>(&conn)?;
    let qh = event_queue.handle();

    let compositor: WlCompositor =
        globals.bind(&qh, 4..=6, ()).context("failed to bind wl_compositor")?;
    let layer_shell = globals.bind::<ZwlrLayerShellV1, _, _>(&qh, 1..=5, ()).ok();
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).context("failed to bind wl_shm")?;
    let dmabuf_global =
        globals.contents().clone_list().into_iter().find(|g| g.interface == "zwp_linux_dmabuf_v1");
    let dmabuf_version = dmabuf_global.as_ref().map(|g| g.version).unwrap_or(0);
    let dmabuf = globals.bind::<ZwpLinuxDmabufV1, _, _>(&qh, 3..=4, ()).ok();
    let seat = globals.bind::<WlSeat, _, _>(&qh, 1..=10, ()).ok();
    let cursor_shape_manager = globals.bind::<WpCursorShapeManagerV1, _, _>(&qh, 1..=1, ()).ok();
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ()).ok();
    let fractional_scale_manager =
        globals.bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ()).ok();
    let alpha_modifier = globals.bind::<WpAlphaModifierV1, _, _>(&qh, 1..=1, ()).ok();
    let subcompositor = globals.bind::<WlSubcompositor, _, _>(&qh, 1..=1, ()).ok();

    let mut output = OutputState::new(cfg.general.scale_mode);
    output.span_region = span_region;
    output.recompute_geometry();
    let presentation_geometry = output.geometry;

    let mut state = LayerShellState {
        output_name: target_output.to_string(),
        output_source: cfg.renderer.source.clone(),
        objects: WaylandObjects::default(),
        output,
        presentation_geometry,
        pointer_input: Default::default(),
        pointer_surface: None,
        input_proxy: None,
        last_input_region: None,
        buffers: BufferBookkeeping::default(),
        frame_callback: FrameCallbackState {
            pending: false,
            ready_for_next_frame: true,
            last_done_msec: None,
            gated: true,
        },
        frame_stats: Default::default(),
        diagnostics: RuntimeDiagnostics {
            prefer_dmabuf_configured: cfg.renderer.prefer_dmabuf,
            prefer_dmabuf_effective: cfg.renderer.prefer_dmabuf,
            allow_shm_fallback: cfg.renderer.allow_shm_fallback,
            ..Default::default()
        },
        dmabuf_feedback: Default::default(),
        dmabuf_version: 0,
        compositor_version: 0,
        output_count: 0,
        running: true,
        configured: false,
        session: None,
        interactive: cfg.general.interactive,
        gnome_menu_bus: None,
        desktop_pointer: None,
        input_mode: cfg.general.input_mode,
        render_resolution_follows_output: false,
        pause_state: crate::runtime::rules::PauseState::default(),
        configured_muted: true,
        rule_muted: false,
        applied_muted: true,
        wallpaper_type: WallpaperType::Unknown,
        media_generation: 0,
        audio_generation: 0,
        policy_generation: 0,
        stopping: false,
        pending_input_events: crate::runtime::input::PendingInput::default(),
        discovered_output_names: Default::default(),
        fade_transition: FadeTransition::from_config(
            cfg.general.transition,
            cfg.general.transition_duration_ms,
        ),
        fade_overlay: None,
    };
    state.objects.cursor_shape_manager = cursor_shape_manager;

    let (selected_output, output_count) =
        bind_named_output(&globals, &mut event_queue, &qh, &mut state, target_output)?;
    surface::init_wayland(
        &conn,
        &qh,
        &mut state,
        compositor,
        selected_output,
        output_count,
        layer_shell,
        None,
        SurfaceRole::LayerShell,
        shm,
        dmabuf,
        dmabuf_version,
        seat,
        viewporter,
        fractional_scale_manager,
        alpha_modifier,
        subcompositor,
    )?;
    surface::update_input_region(&mut state, &qh, true);

    while !state.configured {
        event_queue.roundtrip(&mut state).context("failed waiting for follower configure")?;
        state.update_render_extent();
        state.update_viewport_destination();
    }
    status_sink(state.snapshot());

    let wakeup_fd = receiver.wakeup_raw_fd();

    loop {
        if !state.running || ctx.shutdown_requested.load(std::sync::atomic::Ordering::Relaxed) {
            let exit = exit_runtime_loop(&conn, &mut state, RuntimeLoopExit::Stop, "Stop")?;
            status_sink(state.snapshot());
            return Ok(exit);
        }

        while let Ok(cmd) = control_rx.try_recv() {
            match cmd {
                ControlCommand::Stop => {
                    let exit = exit_runtime_loop(&conn, &mut state, RuntimeLoopExit::Stop, "Stop")?;
                    status_sink(state.snapshot());
                    return Ok(exit);
                }
                ControlCommand::Reload => {
                    let exit = exit_runtime_loop(
                        &conn,
                        &mut state,
                        RuntimeLoopExit::RestartCurrent,
                        "Reload",
                    )?;
                    status_sink(state.snapshot());
                    return Ok(exit);
                }
                ControlCommand::Reconfigure => {
                    let exit = exit_runtime_loop(
                        &conn,
                        &mut state,
                        RuntimeLoopExit::Reconfigure,
                        "Reconfigure",
                    )?;
                    status_sink(state.snapshot());
                    return Ok(exit);
                }
                ControlCommand::Pause => {
                    let was_paused = state.pause_state.effective();
                    state.pause_state.set_manual(true);
                    apply_pause_state(&mut state, was_paused);
                    status_sink(state.snapshot());
                }
                ControlCommand::Resume => {
                    let was_paused = state.pause_state.effective();
                    state.pause_state.set_manual(false);
                    apply_pause_state(&mut state, was_paused);
                    status_sink(state.snapshot());
                }
                ControlCommand::Mute | ControlCommand::Unmute | ControlCommand::LiveUpdate => {}
            }
        }

        let _ = apply_host_integrations(&mut state, &ctx.host_integrations);

        let input_events = state.pending_input_events.drain();
        if !input_events.is_empty() {
            receiver.push_input(input_events);
        }

        state.collect_released_buffers();
        if state.frame_stats.presented > 0
            && state.fade_transition.as_ref().is_some_and(FadeTransition::is_active)
        {
            surface::step_fade_transition(&mut state, &qh, Instant::now(), true);
        }
        receiver.set_reusable_mask(state.reusable_buffer_mask());

        if can_present_next_frame(&state) {
            if let Some(frame) = take_follower_frame(&mut state, &receiver) {
                presenter::present_frame(&mut state, &qh, frame)
                    .context("failed to present shared follower frame")?;
                status_sink(state.snapshot());
            }
        }

        let flush_blocked = match event_queue.flush() {
            Ok(()) => {
                state.release_pending_send_fds();
                false
            }
            Err(WaylandError::Io(err)) if err.kind() == ErrorKind::WouldBlock => true,
            Err(err) => return Err(err).context("failed to flush follower Wayland connection"),
        };

        event_queue
            .dispatch_pending(&mut state)
            .context("failed to dispatch pending follower Wayland events")?;

        let Some(read_guard) = event_queue.prepare_read() else {
            continue;
        };
        let mut poll_fds = [
            libc::pollfd {
                fd: read_guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN | if flush_blocked { libc::POLLOUT } else { 0 },
                revents: 0,
            },
            libc::pollfd { fd: wakeup_fd, events: renderer_poll_events(&state), revents: 0 },
        ];
        let timeout_ms = if state.fade_transition.as_ref().is_some_and(FadeTransition::is_active) {
            16
        } else {
            100
        };
        let poll_result = poll_wayland(&mut poll_fds, timeout_ms)?;
        if poll_result <= 0 {
            drop(read_guard);
            if state.frame_stats.presented > 0
                && state.fade_transition.as_ref().is_some_and(FadeTransition::is_active)
            {
                surface::step_fade_transition(&mut state, &qh, Instant::now(), true);
            }
            continue;
        }
        if (poll_fds[0].revents & libc::POLLIN) != 0 {
            read_guard.read().context("failed to read follower Wayland events")?;
            event_queue
                .dispatch_pending(&mut state)
                .context("failed to dispatch follower Wayland events")?;
        } else {
            drop(read_guard);
        }
        if flush_blocked && (poll_fds[0].revents & libc::POLLOUT) != 0 {
            match event_queue.flush() {
                Ok(()) => state.release_pending_send_fds(),
                Err(WaylandError::Io(err)) if err.kind() == ErrorKind::WouldBlock => {}
                Err(err) => return Err(err).context("failed to flush follower Wayland fd"),
            }
        }
        if (poll_fds[1].revents & libc::POLLIN) != 0 && can_present_next_frame(&state) {
            if let Some(frame) = take_follower_frame(&mut state, &receiver) {
                presenter::present_frame(&mut state, &qh, frame)
                    .context("failed to present shared follower frame")?;
                status_sink(state.snapshot());
            }
        }
        state.collect_released_buffers();
        receiver.set_reusable_mask(state.reusable_buffer_mask());
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::Write,
        os::fd::AsRawFd,
        os::unix::net::UnixStream,
        time::{Duration, Instant},
    };

    use super::{
        can_present_next_frame, frame_interval, poll_timeout, poll_wayland, renderer_poll_events,
        take_follower_frame, LayerShellState, SharedFrameHub,
    };
    use crate::{backend::layer_shell::state::WaylandBuffer, config::ScaleMode};
    use wayland_client::{Connection, Proxy};
    use we_renderer::{DmabufFrame, DmabufPlane, Frame};

    #[test]
    fn follower_only_reuses_dmabuf_ids_within_one_renderer_session() {
        let (client, _server) = UnixStream::pair().unwrap();
        let connection = Connection::from_socket(client).unwrap();
        let buffer = |id, generation| WaylandBuffer {
            buffer: Proxy::inert(connection.backend().downgrade()),
            released: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            pending_fds: vec![],
            dmabuf_key: None,
            buffer_id: Some(id),
            generation,
        };
        let frame = || Frame::Dmabuf(DmabufFrame {
            width: 1280,
            height: 720,
            drm_fourcc: u32::from_le_bytes(*b"XR24"),
            drm_modifier: 0,
            flags: 0,
            serial: 1,
            pts_ns: 0,
            buffer_id: Some(0),
            fds_omitted: false,
            planes: vec![DmabufPlane {
                fd: UnixStream::pair().unwrap().0.into(),
                offset: 0,
                stride: 1280 * 4,
            }],
        });
        let mut state = LayerShellState::test_default(ScaleMode::Fit);
        let hub = SharedFrameHub::default();
        let follower = hub.register_follower("DP-2").unwrap();
        hub.begin_session("first");
        hub.publish(&frame());
        take_follower_frame(&mut state, &follower).unwrap();
        let generation = state.buffers.generation;
        state.buffers.reusable.push(buffer(0, generation));
        state.buffers.in_flight.push(buffer(1, generation));
        follower.set_reusable_mask(state.reusable_buffer_mask());
        assert_eq!(hub.effective_reusable_mask(0b11), 0b01);
        hub.publish(&frame());

        hub.begin_session("second");
        assert!(take_follower_frame(&mut state, &follower).is_none());
        assert_eq!(state.snapshot().output_source, "first");
        assert_eq!(hub.effective_reusable_mask(0b11), 0);
        let next = frame();
        hub.publish(&next);
        follower.set_reusable_mask(state.reusable_buffer_mask());
        assert_eq!(hub.effective_reusable_mask(0b11), 0);
        hub.publish(&next);
        take_follower_frame(&mut state, &follower).unwrap();
        assert_eq!(state.snapshot().output_source, "second");
        state.collect_released_buffers();
        assert_eq!(state.reusable_buffer_mask(), 0);

        state.buffers.reusable.push(buffer(0, state.buffers.generation));
        hub.publish(&next);
        take_follower_frame(&mut state, &follower).unwrap();
        assert_eq!(state.reusable_buffer_mask(), 1);

        hub.begin_session("second");
        hub.publish(&frame());
        take_follower_frame(&mut state, &follower).unwrap();
        assert_eq!(state.reusable_buffer_mask(), 0);
    }

    #[test]
    fn disconnected_wayland_poll_fails() {
        let (client, server) = UnixStream::pair().unwrap();
        let connection = Connection::from_socket(client).unwrap();
        let mut queue = connection.new_event_queue::<LayerShellState>();
        let mut state = LayerShellState::test_default(ScaleMode::Cover);
        drop(server);

        queue.flush().unwrap();
        assert_eq!(queue.dispatch_pending(&mut state).unwrap(), 0);
        let guard = queue.prepare_read().unwrap();
        let mut fds = [
            libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd { fd: -1, events: 0, revents: 0 },
        ];
        assert!(poll_wayland(&mut fds, 100).is_err());
        assert_ne!(fds[0].revents & libc::POLLHUP, 0);
        drop(guard);

        fds[0].fd = i32::MAX;
        assert!(poll_wayland(&mut fds, 100).is_err());
        assert_ne!(fds[0].revents & libc::POLLNVAL, 0);
    }

    #[test]
    fn rule_pause_waits_for_the_first_presented_frame() {
        let mut state = LayerShellState::test_default(ScaleMode::Cover);
        assert!(super::defer_rule_pause(&state, true));
        assert!(!super::defer_rule_pause(&state, false));

        state.frame_stats.presented = 1;
        assert!(!super::defer_rule_pause(&state, true));

        // A manual pause is honoured immediately and never deferred.
        state.frame_stats.presented = 0;
        state.pause_state.set_manual(true);
        assert!(!super::defer_rule_pause(&state, true));
    }

    #[test]
    fn renderer_frame_fd_is_not_polled_while_presentation_is_backpressured() {
        let mut state = LayerShellState::test_default(ScaleMode::Cover);
        state.frame_callback.ready_for_next_frame = true;
        assert_eq!(renderer_poll_events(&state), libc::POLLIN);

        state.pause_state.set_rule(true);
        assert_eq!(renderer_poll_events(&state), 0);

        state.pause_state.set_rule(false);
        state.frame_callback.pending = true;
        assert_eq!(renderer_poll_events(&state), 0);

        state.frame_callback.pending = false;
        state.frame_callback.ready_for_next_frame = false;
        assert_eq!(renderer_poll_events(&state), 0);

        state.frame_callback.ready_for_next_frame = true;
        state.buffers.max_in_flight = 0;
        assert_eq!(renderer_poll_events(&state), 0);

        state.buffers.max_in_flight = 3;
        state.running = false;
        assert_eq!(renderer_poll_events(&state), 0);
    }

    #[test]
    fn layer_shell_waits_for_callbacks_but_occluded_xdg_windows_keep_the_render_clock() {
        let mut state = LayerShellState::test_default(ScaleMode::Cover);
        state.frame_callback.pending = true;
        state.frame_callback.ready_for_next_frame = false;
        let now = Instant::now();
        let deadline = now + frame_interval(50);

        assert!(!can_present_next_frame(&state));
        assert_eq!(renderer_poll_events(&state), 0);
        assert_eq!(poll_timeout(now, deadline, &state), 100);

        // Mutter can withhold frame callbacks while this output's renderer is
        // occluded. Only XDG windows ignore that clock, never buffer ownership.
        state.frame_callback.gated = false;
        assert!(can_present_next_frame(&state));
        assert_eq!(renderer_poll_events(&state), libc::POLLIN);
        assert_eq!(poll_timeout(now, deadline, &state), 20);
        assert_eq!(poll_timeout(deadline, deadline, &state), 0);
        // Even without a redraw notification, the next render tick has a finite
        // deadline rather than waiting indefinitely for a compositor callback.
        assert_eq!(poll_timeout(deadline, deadline + frame_interval(50), &state), 20);

        state.frame_callback.gated = true;
        state.frame_callback.pending = false;
        state.frame_callback.ready_for_next_frame = true;
        assert!(can_present_next_frame(&state));
    }

    #[test]
    fn ungated_frame_notifications_do_not_spin_while_paused_stopping_or_backpressured() {
        let mut state = LayerShellState::test_default(ScaleMode::Cover);
        state.frame_callback.gated = false;
        state.frame_callback.pending = true;
        state.frame_callback.ready_for_next_frame = false;
        let (client, mut producer) = UnixStream::pair().unwrap();
        let now = Instant::now();
        let deadline = now + frame_interval(50);
        let poll_frame_ready = |state: &LayerShellState| {
            let mut fds = [
                libc::pollfd { fd: -1, events: 0, revents: 0 },
                libc::pollfd {
                    fd: client.as_raw_fd(),
                    events: renderer_poll_events(state),
                    revents: 0,
                },
            ];
            poll_wayland(&mut fds, 0).unwrap()
        };
        // With no redraw, the notification fd stays quiet; the timeout supplies
        // the render clock. A queued frame wakes an active, occluded XDG window.
        assert_eq!(poll_frame_ready(&state), 0);
        assert_eq!(poll_timeout(now, deadline, &state), 20);
        producer.write_all(&[1]).unwrap();
        assert_eq!(poll_frame_ready(&state), 1);

        for manually_paused in [true, false] {
            state.pause_state.set_manual(manually_paused);
            state.pause_state.set_rule(!manually_paused);
            assert!(!can_present_next_frame(&state));
            assert_eq!(poll_frame_ready(&state), 0);
            assert_eq!(poll_timeout(deadline, now, &state), 100);
        }
        state.pause_state.set_rule(false);
        assert_eq!(poll_frame_ready(&state), 1);

        state.buffers.max_in_flight = state.buffers.in_flight.len();
        assert!(!can_present_next_frame(&state));
        assert_eq!(poll_frame_ready(&state), 0);
        assert_eq!(poll_timeout(deadline, now, &state), 100);
        state.buffers.max_in_flight = 3;
        state.stopping = true;
        assert_eq!(poll_frame_ready(&state), 0);
        state.stopping = false;
        state.running = false;
        assert_eq!(poll_frame_ready(&state), 0);
        // The same unread notification is available after resuming presentation.
        state.running = true;
        assert_eq!(poll_frame_ready(&state), 1);
        assert_eq!(poll_timeout(now, now + Duration::from_millis(20), &state), 20);
    }

    #[test]
    fn live_runtime_settings_diff_only_includes_supported_changed_fields() {
        let diff = super::diff_live_runtime_settings(
            super::WallpaperType::Scene,
            60,
            30,
            1.0,
            1.5,
            1.0,
            0.5,
            false,
            true,
            super::WallpaperFillMode::Cover,
            super::WallpaperFillMode::Fit,
        );
        assert_eq!(diff.fps, Some(30));
        assert_eq!(diff.speed, Some(1.5));
        assert_eq!(diff.volume, Some(0.5));
        assert_eq!(diff.muted, Some(true));
        assert_eq!(diff.fill_mode, Some(super::FillMode::Fit));

        let web_diff = super::diff_live_runtime_settings(
            super::WallpaperType::Web,
            60,
            60,
            1.0,
            2.0,
            1.0,
            1.0,
            false,
            false,
            super::WallpaperFillMode::Cover,
            super::WallpaperFillMode::Stretch,
        );
        assert_eq!(web_diff.fps, None);
        assert_eq!(web_diff.speed, None);
        assert_eq!(web_diff.fill_mode, None);
    }

    #[test]
    fn extract_user_properties_json_reads_scene_object() {
        assert_eq!(
            super::extract_user_properties_json(Some(
                r#"{"version":1,"scene":{"userProperties":{"bloom":true}}}"#
            )),
            Some(r#"{"bloom":true}"#.to_string())
        );
        assert_eq!(super::extract_user_properties_json(Some(r#"{"version":1}"#)), None);
        assert_eq!(super::extract_user_properties_json(None), None);
    }
}
