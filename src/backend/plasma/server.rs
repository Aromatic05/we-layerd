use std::{
    collections::{BTreeMap, VecDeque},
    mem::size_of,
    os::fd::AsRawFd,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use tracing::{info, warn};
use we_core::{
    install_layout::{expand_tilde, resolve_renderer_library},
    wallpaper::{settings::WallpaperFillMode, wallpaper_type_from_source, WallpaperType},
};
use we_renderer::{FillMode, Frame, InputEvent, RenderConfig, RuntimeSettings, Source};

use crate::{
    backend::{
        plasma::protocol::{
            self, as_bytes, decode_client_message, encode_clear, encode_welcome, ClientMessage,
            HelloInfo, SeqPacketListener, SeqPacketStream, WireFrameDmabuf, WireFrameShm,
            WireHeader, INVALID_BUFFER_ID, MAX_PLANES, MSG_FRAME_DMABUF, MSG_FRAME_SHM,
            POINTER_DOWN, POINTER_FOCUS, POINTER_MOVE, POINTER_UP, POINTER_WHEEL, PROTOCOL_MAGIC,
            PROTOCOL_VERSION, SHM_FORMAT_XRGB8888,
        },
        traits::BackendContext,
    },
    config::Config,
    ipc::{ControlCommand, RuntimeLoopExit},
    runtime::{
        integrations::HostIntegrations,
        playlist::{self, PlaylistSelection},
        renderer_session::{extract_scene_user_properties_json, RendererSession},
        status::{
            FrameStats, OptionsJsonDiagnostics, PresentBackend, PresentationStatus,
            RuntimeDiagnostics, RuntimeStatusSnapshot,
        },
    },
};

#[derive(Debug, Clone, Copy)]
enum WorkerControl {
    Pause,
    Resume,
    Reconfigure,
    LiveUpdate,
    Stop,
}

struct ActiveClient {
    tx: mpsc::Sender<WorkerControl>,
    handle: JoinHandle<()>,
}

pub(crate) fn run(ctx: BackendContext<'_>) -> Result<RuntimeLoopExit> {
    let socket_path = protocol::resolve_socket_path(&ctx.cfg.plasma.socket_path);
    let listener = SeqPacketListener::bind(&socket_path)?;
    info!(
        socket = %listener.path().display(),
        "Plasma 6 wallpaper bridge listening; waiting for KDE Plasma wallpaper plugin connections"
    );

    let (status_tx, status_rx) = mpsc::channel::<RuntimeStatusSnapshot>();
    let mut clients: Vec<ActiveClient> = Vec::new();
    let mut exit = RuntimeLoopExit::Stop;

    loop {
        if ctx.shutdown_requested.load(Ordering::Relaxed) {
            exit = RuntimeLoopExit::Stop;
            break;
        }

        // Forward status snapshots from per-screen workers back to the daemon.
        while let Ok(snapshot) = status_rx.try_recv() {
            (ctx.status_sink)(snapshot);
        }

        // Drain daemon control commands.
        let mut stop_loop = false;
        while let Ok(cmd) = ctx.control_rx.try_recv() {
            match cmd {
                ControlCommand::Stop => {
                    exit = RuntimeLoopExit::Stop;
                    stop_loop = true;
                    break;
                }
                ControlCommand::Reload => {
                    exit = RuntimeLoopExit::RestartCurrent;
                    stop_loop = true;
                    break;
                }
                ControlCommand::Pause => broadcast(&clients, WorkerControl::Pause),
                ControlCommand::Resume => broadcast(&clients, WorkerControl::Resume),
                ControlCommand::Reconfigure => broadcast(&clients, WorkerControl::Reconfigure),
                ControlCommand::LiveUpdate => broadcast(&clients, WorkerControl::LiveUpdate),
                ControlCommand::Mute | ControlCommand::Unmute => {}
            }
        }
        if stop_loop {
            break;
        }

        // Reap disconnected worker threads.
        let mut idx = 0;
        while idx < clients.len() {
            if clients[idx].handle.is_finished() {
                let finished = clients.swap_remove(idx);
                let _ = finished.handle.join();
            } else {
                idx += 1;
            }
        }

        // Accept new Plasma wallpaper connections (one per KDE screen).
        while let Some(stream) = listener.accept()? {
            let (worker_tx, worker_rx) = mpsc::channel::<WorkerControl>();
            let desired_cfg = ctx.desired_cfg.clone();
            let shutdown_requested = ctx.shutdown_requested.clone();
            let host_integrations = ctx.host_integrations.clone();
            let status_tx = status_tx.clone();

            let handle = thread::Builder::new()
                .name("we-plasma-worker".to_string())
                .spawn(move || {
                    if let Err(error) = run_client_worker(
                        stream,
                        desired_cfg,
                        shutdown_requested,
                        host_integrations,
                        worker_rx,
                        status_tx,
                    ) {
                        warn!(%error, "Plasma screen worker exited with error");
                    }
                })
                .context("failed to spawn Plasma screen worker")?;
            clients.push(ActiveClient { tx: worker_tx, handle });
        }

        thread::sleep(Duration::from_millis(16));
    }

    broadcast(&clients, WorkerControl::Stop);
    for client in clients {
        let _ = client.handle.join();
    }
    while let Ok(snapshot) = status_rx.try_recv() {
        (ctx.status_sink)(snapshot);
    }

    Ok(exit)
}

fn broadcast(clients: &[ActiveClient], cmd: WorkerControl) {
    for client in clients {
        let _ = client.tx.send(cmd);
    }
}

fn to_opaque_drm_fourcc(fourcc: u32) -> u32 {
    if fourcc == u32::from_le_bytes(*b"AR24") {
        u32::from_le_bytes(*b"XR24")
    } else if fourcc == u32::from_le_bytes(*b"AB24") {
        u32::from_le_bytes(*b"XB24")
    } else {
        fourcc
    }
}

fn map_fill_mode(mode: WallpaperFillMode) -> FillMode {
    match mode {
        WallpaperFillMode::Cover => FillMode::Cover,
        WallpaperFillMode::Stretch => FillMode::Stretch,
        WallpaperFillMode::Fit => FillMode::Fit,
        WallpaperFillMode::Center => FillMode::Center,
    }
}

fn resolve_output_config(base: &Config, output_name: &str) -> Config {
    let mut cfg = base.clone();
    if let Some(binding) = base.outputs.get(output_name) {
        if let (Some(wallpaper_id), Some(source)) =
            (binding.wallpaper_id.as_ref(), binding.source.as_ref())
        {
            let _ = playlist::apply_selection_to_config(
                &mut cfg,
                &PlaylistSelection {
                    index: 0,
                    wallpaper_id: wallpaper_id.clone(),
                    source: source.clone(),
                },
            );
        }
    }
    // Suppress duplicate audio on secondary monitors when multiple outputs are configured.
    if base.outputs.len() > 1 {
        let mut names: Vec<&String> = base.outputs.keys().collect();
        names.sort();
        if let Some(primary) = names.first() {
            if primary.as_str() != output_name {
                cfg.renderer.suppress_audio = true;
            }
        }
    }
    cfg
}

type DmabufFormatList = Vec<(u32, u64)>;

fn wait_for_hello(
    stream: &SeqPacketStream,
    shutdown_requested: &AtomicBool,
    worker_rx: &mpsc::Receiver<WorkerControl>,
) -> Result<Option<(HelloInfo, DmabufFormatList)>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut hello: Option<HelloInfo> = None;
    let mut formats: Vec<(u32, u64)> = Vec::new();

    while Instant::now() < deadline {
        if shutdown_requested.load(Ordering::Relaxed) {
            return Ok(None);
        }
        while let Ok(cmd) = worker_rx.try_recv() {
            if matches!(cmd, WorkerControl::Stop) {
                return Ok(None);
            }
        }
        match stream.recv_packet() {
            Ok(Some((bytes, _fds))) => match decode_client_message(&bytes) {
                Ok(ClientMessage::Hello(info)) => {
                    hello = Some(info);
                    // Briefly drain an immediate follow-up DmabufFormats packet if present.
                    thread::sleep(Duration::from_millis(5));
                    while let Ok(Some((next_bytes, _))) = stream.recv_packet() {
                        if let Ok(ClientMessage::DmabufFormats(list)) =
                            decode_client_message(&next_bytes)
                        {
                            formats = list;
                        }
                    }
                    break;
                }
                Ok(ClientMessage::DmabufFormats(list)) => {
                    formats = list;
                }
                Ok(_) => {}
                Err(error) => warn!(%error, "ignoring invalid initial Plasma packet"),
            },
            Ok(None) => thread::sleep(Duration::from_millis(5)),
            Err(error) => {
                if error.kind() == std::io::ErrorKind::UnexpectedEof {
                    return Ok(None);
                }
                return Err(error).context("error waiting for Plasma Hello");
            }
        }
    }

    Ok(hello.map(|info| (info, formats)))
}

struct SessionState {
    session: RendererSession,
    cfg: Config,
    wallpaper_type: WallpaperType,
    prefer_dmabuf_effective: bool,
    cached_dmabuf_mask: u32,
    sent_dmabuf_buffers: BTreeMap<u32, (u32, u32)>,
    media_generation: u64,
    audio_generation: u64,
    policy_generation: u64,
    applied_muted: bool,
    paused: bool,
}

fn start_renderer_session(
    cfg: &Config,
    width: u32,
    height: u32,
    client_supports_dmabuf: bool,
    client_dmabuf_formats: &[(u32, u64)],
    host_integrations: &HostIntegrations,
) -> Result<SessionState> {
    let cache_path = expand_tilde(&cfg.renderer.cache_path);
    let source_path = expand_tilde(&cfg.renderer.source);
    let assets_path = expand_tilde(&cfg.renderer.assets_path);
    let wallpaper_type = wallpaper_type_from_source(&source_path).unwrap_or(WallpaperType::Unknown);

    if let Some(install_root) = option_env!("WE_LAYERD_RENDERER_INSTALL_ROOT") {
        std::env::set_var("WE_LAYERD_RENDERER_INSTALL_ROOT", install_root);
    }
    let cache_path_arg =
        if cfg.renderer.cache_path.trim().is_empty() { None } else { Some(cache_path.as_path()) };
    let library_path = resolve_renderer_library(&cfg.renderer.library_path)?;
    let mut session = RendererSession::create(&library_path, cache_path_arg)?;

    let nvidia_prime = std::env::var("__NV_PRIME_RENDER_OFFLOAD")
        .map(|v| !v.is_empty() && v != "0")
        .unwrap_or(false)
        || std::env::var("__VK_LAYER_NV_optimus").map(|v| v == "NVIDIA_only").unwrap_or(false);

    let prefer_dmabuf_effective =
        cfg.renderer.prefer_dmabuf && client_supports_dmabuf && !nvidia_prime;
    if prefer_dmabuf_effective && !client_dmabuf_formats.is_empty() {
        let _ = session.set_dmabuf_formats(client_dmabuf_formats);
    }

    let initial_muted =
        cfg.renderer.muted || cfg.renderer.suppress_audio || host_integrations.manual_muted();
    let effective_fps = cfg
        .renderer
        .max_fps
        .map(|max_fps| cfg.renderer.fps.min(max_fps).max(1))
        .unwrap_or(cfg.renderer.fps.max(1));

    session.set_source(Source {
        uri: source_path.display().to_string(),
        assets_uri: assets_path.display().to_string(),
        fps: effective_fps as i32,
        speed: cfg.renderer.speed,
        volume: cfg.renderer.volume,
        muted: initial_muted,
        options_json: cfg.renderer.options_json.clone(),
    })?;

    let render_w = cfg.renderer.render_width.unwrap_or(width).max(1);
    let render_h = cfg.renderer.render_height.unwrap_or(height).max(1);
    session.configure(RenderConfig {
        width: render_w,
        height: render_h,
        enable_valid_layer: false,
        prefer_dmabuf: prefer_dmabuf_effective,
        allow_shm_fallback: cfg.renderer.allow_shm_fallback || !prefer_dmabuf_effective,
        msaa_samples: cfg.renderer.msaa_samples,
        fill_mode: map_fill_mode(cfg.renderer.fill_mode),
        rotation_degrees: cfg.renderer.rotation_degrees,
    })?;
    session.play()?;

    Ok(SessionState {
        session,
        cfg: cfg.clone(),
        wallpaper_type,
        prefer_dmabuf_effective,
        cached_dmabuf_mask: 0,
        sent_dmabuf_buffers: BTreeMap::new(),
        media_generation: 0,
        audio_generation: 0,
        policy_generation: 0,
        applied_muted: initial_muted,
        paused: false,
    })
}

fn run_client_worker(
    stream: SeqPacketStream,
    desired_cfg: Arc<Mutex<Config>>,
    shutdown_requested: Arc<AtomicBool>,
    host_integrations: HostIntegrations,
    worker_rx: mpsc::Receiver<WorkerControl>,
    status_tx: mpsc::Sender<RuntimeStatusSnapshot>,
) -> Result<()> {
    let Some((mut hello, mut client_formats)) =
        wait_for_hello(&stream, &shutdown_requested, &worker_rx)?
    else {
        return Ok(());
    };

    let output_name = if hello.output_name.is_empty() {
        "plasma-default".to_string()
    } else {
        hello.output_name.clone()
    };
    info!(
        output = %output_name,
        width = hello.width,
        height = hello.height,
        scale_milli = hello.scale_milli,
        supports_dmabuf = hello.supports_dmabuf,
        dmabuf_formats = client_formats.len(),
        "Plasma wallpaper surface connected"
    );

    let base_cfg = desired_cfg.lock().map(|guard| guard.clone()).unwrap_or_default();
    let output_cfg = resolve_output_config(&base_cfg, &output_name);

    let welcome = encode_welcome(
        output_cfg.general.interactive,
        output_cfg.renderer.prefer_dmabuf && hello.supports_dmabuf,
        output_cfg.renderer.allow_shm_fallback,
        output_cfg.renderer.fps.max(1),
    );
    stream.send_packet(as_bytes(&welcome), &[]).context("failed to send Plasma Welcome")?;

    let mut state = start_renderer_session(
        &output_cfg,
        hello.width.max(1),
        hello.height.max(1),
        hello.supports_dmabuf,
        &client_formats,
        &host_integrations,
    )?;

    let mut stats = FrameStats::default();
    const MAX_IN_FLIGHT: usize = 2;
    let mut in_flight_serials: VecDeque<(u64, Instant)> = VecDeque::new();
    let mut last_status_push = Instant::now() - Duration::from_secs(1);
    let effective_fps_for_cfg = |cfg: &Config| -> u32 {
        cfg.renderer
            .max_fps
            .map(|m| cfg.renderer.fps.min(m).max(1))
            .unwrap_or(cfg.renderer.fps.max(1))
    };
    let mut render_interval =
        Duration::from_secs_f64(1.0 / f64::from(effective_fps_for_cfg(&state.cfg)));
    let mut next_tick_at = Instant::now();

    let push_status = |state: &SessionState,
                       hello: &HelloInfo,
                       stats: &FrameStats,
                       client_formats_len: usize,
                       status_tx: &mpsc::Sender<RuntimeStatusSnapshot>| {
        let (opt_present, opt_len, opt_valid) = state.cfg.renderer.options_json_diagnostics();
        let scale = (hello.scale_milli.max(250) as f64) / 1000.0;
        let logical_w = ((hello.width as f64) / scale).round().max(1.0) as u32;
        let logical_h = ((hello.height as f64) / scale).round().max(1.0) as u32;
        let _ = status_tx.send(RuntimeStatusSnapshot {
            output_name: output_name.clone(),
            output_source: state.cfg.renderer.source.clone(),
            output_playlist_active: None,
            output_playlist_index: None,
            remove_output: false,
            runtime: RuntimeDiagnostics {
                wayland_connected: true,
                dmabuf_global_available: hello.supports_dmabuf,
                dmabuf_global_version: u32::from(hello.supports_modifiers),
                dmabuf_formats_known: !client_formats_len.eq(&0),
                dmabuf_format_count: client_formats_len,
                shm_available: true,
                prefer_dmabuf_configured: state.cfg.renderer.prefer_dmabuf,
                prefer_dmabuf_effective: state.prefer_dmabuf_effective,
                allow_shm_fallback: state.cfg.renderer.allow_shm_fallback,
                options_json: OptionsJsonDiagnostics {
                    present: opt_present,
                    len: opt_len,
                    valid: opt_valid,
                },
                media_integration_supported: matches!(state.wallpaper_type, WallpaperType::Scene)
                    && state.session.supports_media_state(),
                audio_integration_supported: matches!(
                    state.wallpaper_type,
                    WallpaperType::Scene | WallpaperType::Web
                ) && state.session.supports_audio_samples(),
                renderer_diagnostics: state.session.diagnostics().ok().map(Arc::new),
                ..RuntimeDiagnostics::default()
            },
            presentation: PresentationStatus {
                configured: true,
                logical_width: logical_w,
                logical_height: logical_h,
                render_width: hello.width,
                render_height: hello.height,
                output_mode_width: hello.width,
                output_mode_height: hello.height,
                output_scale: scale.round().max(1.0) as u32,
                fractional_scale: scale,
                scale_mode: state.cfg.general.scale_mode,
                paused: state.paused,
                viewport_width: logical_w,
                viewport_height: logical_h,
                viewport_source: None,
            },
            frame_stats: stats.clone(),
        });
    };

    push_status(&state, &hello, &stats, client_formats.len(), &status_tx);

    let mut running = true;
    while running && !shutdown_requested.load(Ordering::Relaxed) {
        // 1. Handle daemon control commands.
        while let Ok(cmd) = worker_rx.try_recv() {
            match cmd {
                WorkerControl::Stop => {
                    running = false;
                    break;
                }
                WorkerControl::Pause => {
                    state.paused = true;
                    state.session.pause();
                }
                WorkerControl::Resume => {
                    state.paused = false;
                    state.session.resume();
                }
                WorkerControl::LiveUpdate => {
                    if let Ok(guard) = desired_cfg.lock() {
                        let next = resolve_output_config(&guard, &output_name);
                        let effective_fps = next
                            .renderer
                            .max_fps
                            .map(|m| next.renderer.fps.min(m).max(1))
                            .unwrap_or(next.renderer.fps.max(1));
                        let _ = state.session.apply_runtime_settings(RuntimeSettings {
                            fps: Some(effective_fps as i32),
                            speed: Some(next.renderer.speed),
                            volume: Some(next.renderer.volume),
                            muted: Some(
                                next.renderer.muted
                                    || next.renderer.suppress_audio
                                    || host_integrations.manual_muted(),
                            ),
                            fill_mode: matches!(state.wallpaper_type, WallpaperType::Scene)
                                .then(|| map_fill_mode(next.renderer.fill_mode)),
                        });
                        if let Some(props) = extract_scene_user_properties_json(
                            next.renderer.options_json.as_deref(),
                        ) {
                            let _ = state.session.set_user_properties_json(&props);
                        }
                        render_interval =
                            Duration::from_secs_f64(1.0 / f64::from(effective_fps_for_cfg(&next)));
                        state.cfg = next;
                    }
                }
                WorkerControl::Reconfigure => {
                    if let Ok(guard) = desired_cfg.lock() {
                        let next = resolve_output_config(&guard, &output_name);
                        let clear = encode_clear(1);
                        let _ = stream.send_packet(as_bytes(&clear), &[]);
                        let prev = std::mem::replace(
                            &mut state,
                            start_renderer_session(
                                &next,
                                hello.width.max(1),
                                hello.height.max(1),
                                hello.supports_dmabuf,
                                &client_formats,
                                &host_integrations,
                            )?,
                        );
                        prev.session.stop();
                        in_flight_serials.clear();
                        stats.in_flight_count = 0;
                        render_interval = Duration::from_secs_f64(
                            1.0 / f64::from(effective_fps_for_cfg(&state.cfg)),
                        );
                        next_tick_at = Instant::now();
                        let welcome = encode_welcome(
                            next.general.interactive,
                            state.prefer_dmabuf_effective,
                            next.renderer.allow_shm_fallback,
                            next.renderer.fps.max(1),
                        );
                        let _ = stream.send_packet(as_bytes(&welcome), &[]);
                    }
                }
            }
        }
        if !running {
            break;
        }

        // 2. Drain incoming Plasma client messages.
        loop {
            match stream.recv_packet() {
                Ok(Some((bytes, _fds))) => match decode_client_message(&bytes) {
                    Ok(ClientMessage::Hello(updated)) => {
                        let dmabuf_upgraded = !hello.supports_dmabuf && updated.supports_dmabuf;
                        let size_changed =
                            updated.width != hello.width || updated.height != hello.height;
                        hello = updated;
                        if dmabuf_upgraded && state.cfg.renderer.prefer_dmabuf {
                            let clear = encode_clear(3);
                            let _ = stream.send_packet(as_bytes(&clear), &[]);
                            if let Ok(rebuilt) = start_renderer_session(
                                &state.cfg,
                                hello.width.max(1),
                                hello.height.max(1),
                                hello.supports_dmabuf,
                                &client_formats,
                                &host_integrations,
                            ) {
                                let prev = std::mem::replace(&mut state, rebuilt);
                                prev.session.stop();
                                in_flight_serials.clear();
                                stats.in_flight_count = 0;
                            }
                        } else if size_changed && state.cfg.renderer.render_width.is_none() {
                            let _ = state
                                .session
                                .resize_output(hello.width.max(1), hello.height.max(1));
                            state.cached_dmabuf_mask = 0;
                            state.sent_dmabuf_buffers.clear();
                        }
                    }
                    Ok(ClientMessage::DmabufFormats(formats)) => {
                        client_formats = formats;
                        if state.prefer_dmabuf_effective && !client_formats.is_empty() {
                            let _ = state.session.set_dmabuf_formats(&client_formats);
                        }
                    }
                    Ok(ClientMessage::Resize { width, height, scale_milli }) => {
                        hello.width = width.max(1);
                        hello.height = height.max(1);
                        hello.scale_milli = scale_milli.max(250);
                        if state.cfg.renderer.render_width.is_none()
                            && state.cfg.renderer.render_height.is_none()
                        {
                            let clear = encode_clear(2);
                            let _ = stream.send_packet(as_bytes(&clear), &[]);
                            if let Err(error) =
                                state.session.resize_output(hello.width, hello.height)
                            {
                                warn!(output = %output_name, %error, "Plasma resize_output failed");
                            }
                            state.cached_dmabuf_mask = 0;
                            state.sent_dmabuf_buffers.clear();
                            in_flight_serials.clear();
                            stats.in_flight_count = 0;
                        }
                    }
                    Ok(ClientMessage::FrameAck { serial }) => {
                        while in_flight_serials
                            .front()
                            .is_some_and(|(pending, _)| *pending <= serial)
                        {
                            in_flight_serials.pop_front();
                            stats.released_buffers += 1;
                        }
                        stats.in_flight_count = in_flight_serials.len();
                    }
                    Ok(ClientMessage::PointerEvent {
                        event_type,
                        x,
                        y,
                        button_or_dx,
                        extra_or_dy,
                    }) => {
                        if state.cfg.general.interactive {
                            let is_scene = matches!(state.wallpaper_type, WallpaperType::Scene);
                            let mapped = match event_type {
                                POINTER_MOVE => Some(InputEvent::PointerMove { x, y }),
                                POINTER_DOWN => {
                                    Some(InputEvent::PointerDown { x, y, button: button_or_dx })
                                }
                                POINTER_UP => {
                                    Some(InputEvent::PointerUp { x, y, button: button_or_dx })
                                }
                                POINTER_WHEEL if !is_scene => Some(InputEvent::PointerWheel {
                                    x,
                                    y,
                                    delta_x: button_or_dx,
                                    delta_y: extra_or_dy,
                                }),
                                POINTER_FOCUS if !is_scene => Some(InputEvent::Focus {
                                    focused: button_or_dx != 0,
                                }),
                                _ => None,
                            };
                            if let Some(ev) = mapped {
                                let _ = state.session.session.send_input_event(ev);
                            }
                        }
                    }
                    Err(error) => warn!(output = %output_name, %error, "bad Plasma client packet"),
                },
                Ok(None) => break,
                Err(error) => {
                    if error.kind() == std::io::ErrorKind::UnexpectedEof {
                        info!(output = %output_name, "Plasma wallpaper surface disconnected");
                    } else {
                        warn!(output = %output_name, %error, "Plasma bridge read error");
                    }
                    running = false;
                    break;
                }
            }
        }
        if !running {
            break;
        }

        // 3. Apply host integrations (manual mute, media, audio spectrum, pause/mute rules).
        let integration = host_integrations.snapshot_for_output(&output_name);
        if integration.policy_generation != state.policy_generation {
            state.policy_generation = integration.policy_generation;
            let desired_muted =
                state.cfg.renderer.muted || state.cfg.renderer.suppress_audio || integration.policy.mute;
            if desired_muted != state.applied_muted {
                let _ = state.session.set_muted(desired_muted);
                state.applied_muted = desired_muted;
            }
        }
        if matches!(state.wallpaper_type, WallpaperType::Scene)
            && state.session.supports_media_state()
            && integration.media_generation != state.media_generation
        {
            state.media_generation = integration.media_generation;
            let _ = state.session.set_media_state(&integration.media);
        }
        if matches!(state.wallpaper_type, WallpaperType::Scene | WallpaperType::Web)
            && state.session.supports_audio_samples()
            && integration.audio_generation != state.audio_generation
        {
            state.audio_generation = integration.audio_generation;
            let _ = state.session.push_audio_samples(&integration.audio);
        }

        // 4. Pace renderer ticks and present ready frames with 2-deep pipelining.
        if !state.paused {
            let now = Instant::now();
            if now >= next_tick_at {
                let _ = state.session.tick();
                next_tick_at += render_interval;
                if next_tick_at <= now {
                    next_tick_at = now + render_interval;
                }
            }
            while in_flight_serials
                .front()
                .is_some_and(|(_, sent_at)| sent_at.elapsed() >= Duration::from_millis(250))
            {
                in_flight_serials.pop_front();
            }
            stats.in_flight_count = in_flight_serials.len();

            if in_flight_serials.len() < MAX_IN_FLIGHT {
                match state.session.acquire_frame(state.cached_dmabuf_mask) {
                    Ok(Some(Frame::Dmabuf(dmabuf))) => {
                        stats.acquired += 1;
                        let buffer_id = dmabuf.buffer_id.unwrap_or(INVALID_BUFFER_ID);
                        let already_cached = dmabuf.fds_omitted
                            && buffer_id != INVALID_BUFFER_ID
                            && state
                                .sent_dmabuf_buffers
                                .get(&buffer_id)
                                .copied()
                                == Some((dmabuf.width, dmabuf.height));

                        let mut offsets = [0u32; MAX_PLANES];
                        let mut strides = [0u32; MAX_PLANES];
                        let mut raw_fds = Vec::with_capacity(dmabuf.planes.len());
                        let num_planes = dmabuf.planes.len().min(MAX_PLANES);
                        for (index, plane) in dmabuf.planes.iter().take(num_planes).enumerate() {
                            offsets[index] = plane.offset;
                            strides[index] = plane.stride;
                            raw_fds.push(plane.fd.as_raw_fd());
                        }

                        let wire = WireFrameDmabuf {
                            header: WireHeader {
                                magic: PROTOCOL_MAGIC,
                                version: PROTOCOL_VERSION,
                                kind: MSG_FRAME_DMABUF,
                                payload_size: (size_of::<WireFrameDmabuf>()
                                    - size_of::<WireHeader>())
                                    as u32,
                            },
                            serial: dmabuf.serial,
                            pts_ns: dmabuf.pts_ns,
                            drm_modifier: dmabuf.drm_modifier,
                            width: dmabuf.width,
                            height: dmabuf.height,
                            drm_fourcc: to_opaque_drm_fourcc(dmabuf.drm_fourcc),
                            flags: dmabuf.flags,
                            buffer_id,
                            num_planes: num_planes as u32,
                            fds_omitted: u8::from(already_cached),
                            y_inverted: u8::from((dmabuf.flags & 1) != 0),
                            _pad: [0; 2],
                            plane_offsets: offsets,
                            plane_strides: strides,
                        };

                        let send_res = if already_cached {
                            stats.dmabuf_fdless_acquires += 1;
                            stats.wayland_buffers_reused += 1;
                            stream.send_packet(as_bytes(&wire), &[])
                        } else {
                            stats.wayland_buffers_created += 1;
                            let res = stream.send_packet(as_bytes(&wire), &raw_fds);
                            if res.is_ok()
                                && buffer_id != INVALID_BUFFER_ID
                                && buffer_id < u32::BITS
                            {
                                state.cached_dmabuf_mask |= 1u32 << buffer_id;
                                state
                                    .sent_dmabuf_buffers
                                    .insert(buffer_id, (dmabuf.width, dmabuf.height));
                            }
                            res
                        };

                        if let Err(error) = send_res {
                            warn!(output = %output_name, %error, "failed to send DMA-BUF frame");
                            break;
                        }
                        stats.presented += 1;
                        stats.last_present_backend = Some(PresentBackend::Dmabuf);
                        stats.last_frame_width = dmabuf.width;
                        stats.last_frame_height = dmabuf.height;
                        in_flight_serials.push_back((dmabuf.serial, Instant::now()));
                        stats.in_flight_count = in_flight_serials.len();
                    }
                    Ok(Some(Frame::Shm(shm))) => {
                        stats.acquired += 1;
                        let wire = WireFrameShm {
                            header: WireHeader {
                                magic: PROTOCOL_MAGIC,
                                version: PROTOCOL_VERSION,
                                kind: MSG_FRAME_SHM,
                                payload_size: (size_of::<WireFrameShm>() - size_of::<WireHeader>())
                                    as u32,
                            },
                            serial: shm.serial,
                            pts_ns: shm.pts_ns,
                            width: shm.width,
                            height: shm.height,
                            stride: shm.stride,
                            size: shm.size,
                            format: SHM_FORMAT_XRGB8888,
                            _pad: 0,
                        };
                        if let Err(error) =
                            stream.send_packet(as_bytes(&wire), &[shm.fd.as_raw_fd()])
                        {
                            warn!(output = %output_name, %error, "failed to send SHM frame");
                            break;
                        }
                        stats.presented += 1;
                        stats.last_present_backend = Some(PresentBackend::Shm);
                        stats.last_frame_width = shm.width;
                        stats.last_frame_height = shm.height;
                        in_flight_serials.push_back((shm.serial, Instant::now()));
                        stats.in_flight_count = in_flight_serials.len();
                    }
                    Ok(None) => {
                        stats.no_frame_polls += 1;
                    }
                    Err(error) => {
                        stats.last_error = Some(error.to_string());
                    }
                }
            } else {
                stats.skipped_by_backpressure += 1;
            }
        }

        if last_status_push.elapsed() >= Duration::from_secs(1) {
            push_status(&state, &hello, &stats, client_formats.len(), &status_tx);
            last_status_push = Instant::now();
        }

        // Wait on client socket + renderer frame_ready_fd (only when not backpressured).
        // Do not manually read frame_ready_fd: acquire_frame drains it cleanly.
        let frame_fd = state.session.frame_ready_fd().unwrap_or(-1);
        let want_frame_wakeup = !state.paused && in_flight_serials.len() < MAX_IN_FLIGHT;
        let mut poll_fds = [
            libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd {
                fd: frame_fd,
                events: if want_frame_wakeup && frame_fd >= 0 { libc::POLLIN } else { 0 },
                revents: 0,
            },
        ];
        let nfds: libc::nfds_t = if frame_fd >= 0 { 2 } else { 1 };
        let wait_dur = if state.paused {
            Duration::from_millis(50)
        } else {
            next_tick_at
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(50))
        };
        let ts = libc::timespec {
            tv_sec: wait_dur.as_secs() as libc::time_t,
            tv_nsec: wait_dur.subsec_nanos() as libc::c_long,
        };
        unsafe {
            libc::ppoll(poll_fds.as_mut_ptr(), nfds, &ts, std::ptr::null());
        }
    }

    state.session.stop();
    let _ = status_tx.send(RuntimeStatusSnapshot::removed_output(output_name));
    Ok(())
}
