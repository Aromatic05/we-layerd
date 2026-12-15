use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use tracing::{info, warn};
use we_core::{
    config::OutputBinding,
    install_layout::{expand_tilde, resolve_renderer_library},
    wallpaper::{scan_workshop_wallpaper_dir, settings::WallpaperFillMode, WallpaperType},
};
use we_renderer::{FillMode, InputEvent, RenderConfig, RuntimeSettings, Source};
use windows_sys::Win32::{
    Foundation::POINT,
    UI::WindowsAndMessaging::{
        DispatchMessageW, GetCursorPos, MsgWaitForMultipleObjects, PeekMessageW, TranslateMessage,
        MSG, PM_REMOVE, QS_ALLINPUT,
    },
};

use crate::{
    backend::{
        traits::{BackendCapabilities, BackendContext, BackendKind, WallpaperBackend},
        windows::{
            host::{
                discover_desktop_attachment_target, take_display_changed, take_taskbar_created,
                WallpaperHostWindow,
            },
            outputs::{enumerate_outputs, WindowsOutputInfo},
            video::WindowsVideoPlayer,
            web::WindowsWebPlayer,
        },
    },
    config::Config,
    ipc::{ControlCommand, OutputPlaylistAction, OutputPlaylistRequest, RuntimeLoopExit},
    runtime::{
        playlist::{self, PlaylistRuntime, PlaylistSelection},
        renderer_session::{
            build_web_user_properties_json, extract_scene_user_properties_json, RendererSession,
        },
        status::{
            FrameStats, OptionsJsonDiagnostics, PresentationStatus, RuntimeDiagnostics,
            RuntimeStatusSnapshot,
        },
    },
};

pub(crate) struct WindowsBackend;

impl WallpaperBackend for WindowsBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Windows
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            supports_dmabuf: false,
            supports_shm: false,
            supports_pointer_input: true,
            needs_external_extension: false,
            owns_wayland_surface: false,
        }
    }

    fn run(&mut self, mut ctx: BackendContext<'_>) -> Result<RuntimeLoopExit> {
        let library_path = resolve_renderer_library(&ctx.cfg.renderer.library_path)
            .context("failed to locate wallpaper-engine-renderer.dll")?;
        let mut monitors = enumerate_outputs();
        if monitors.is_empty() {
            warn!("no active Windows monitors detected; waiting in standby until a display connects");
            loop {
                pump_win32_messages();
                if ctx.shutdown_requested.load(Ordering::Relaxed) {
                    return Ok(RuntimeLoopExit::Stop);
                }
                while let Ok(cmd) = ctx.control_rx.try_recv() {
                    match cmd {
                        ControlCommand::Stop => return Ok(RuntimeLoopExit::Stop),
                        ControlCommand::Reload => return Ok(RuntimeLoopExit::RestartCurrent),
                        ControlCommand::Reconfigure => return Ok(RuntimeLoopExit::Reconfigure),
                        ControlCommand::Mute => ctx.host_integrations.set_manual_muted(true),
                        ControlCommand::Unmute => ctx.host_integrations.set_manual_muted(false),
                        ControlCommand::Pause
                        | ControlCommand::Resume
                        | ControlCommand::LiveUpdate => {}
                    }
                }
                let _ = take_display_changed();
                monitors = enumerate_outputs();
                if !monitors.is_empty() {
                    info!(monitors = monitors.len(), "Windows display connected; leaving standby");
                    break;
                }
                unsafe {
                    MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 1000, QS_ALLINPUT);
                }
            }
        }
        let target = discover_desktop_attachment_target()?;

        info!(
            library = %library_path.display(),
            monitors = monitors.len(),
            raised_24h2 = target.is_raised_desktop_24h2,
            "starting Windows native wallpaper backend"
        );

        let mut outputs: Vec<WindowsOutputSession> = Vec::new();
        for (idx, mon) in monitors.into_iter().enumerate() {
            let host = WallpaperHostWindow::create(&mon, target)?;
            let initial_fps = effective_fps(ctx.cfg);
            let mut output_session = WindowsOutputSession {
                info: mon,
                host,
                source: String::new(),
                wallpaper_type: WallpaperType::Scene,
                player: None,
                playlist: None,
                paused: false,
                configured_muted: ctx.cfg.renderer.muted || idx > 0,
                configured_volume: ctx.cfg.renderer.volume,
                applied_muted: ctx.cfg.renderer.muted || idx > 0,
                applied_fps: initial_fps,
                media_generation: 0,
                audio_generation: 0,
                presented_frames: 0,
                consecutive_tick_errors: 0,
                last_mouse_x: -1.0,
                last_mouse_y: -1.0,
            };
            init_output_playlist(&mut output_session, ctx.cfg, &ctx.output_playlist_state);
            let mut start_cfg = ctx.cfg.clone();
            if let Some(selection) = output_session
                .playlist
                .as_ref()
                .and_then(PlaylistRuntime::current_selection)
            {
                if let Err(err) = playlist::apply_selection_to_config(&mut start_cfg, &selection) {
                    warn!(output = %output_session.info.name, error = %err, "failed to apply initial playlist item config");
                }
            }
            output_session.configured_muted = start_cfg.renderer.muted || idx > 0;
            output_session.configured_volume = start_cfg.renderer.volume;
            output_session.applied_muted = output_session.configured_muted;
            let initial_source = resolve_output_source(&output_session, &start_cfg);
            if !initial_source.is_empty() {
                if let Err(err) = start_scene_session(
                    &mut output_session,
                    &library_path,
                    &initial_source,
                    &start_cfg,
                ) {
                    warn!(output = %output_session.info.name, error = %err, "failed to start scene session");
                }
            }
            outputs.push(output_session);
        }

        publish_status(&mut ctx, &outputs, false);

        let mut manual_paused = false;
        let exit_reason;
        let mut cached_desired_cfg =
            ctx.desired_cfg.lock().map(|g| g.clone()).unwrap_or_else(|_| ctx.cfg.clone());
        let mut last_tick = Instant::now();
        let mut last_topology_check = Instant::now();
        let mut last_status_publish = Instant::now();
        let mut last_session_tick = Instant::now() - Duration::from_secs(1);
        let mut last_cursor_move = Instant::now() - Duration::from_secs(10);

        loop {
            pump_win32_messages();

            if ctx.shutdown_requested.load(Ordering::Relaxed) {
                exit_reason = RuntimeLoopExit::Stop;
                break;
            }

            if take_taskbar_created() {
                info!("Windows Explorer shell restarted; reattaching wallpaper host windows");
                if let Ok(new_target) = discover_desktop_attachment_target() {
                    let needs_dcomp_rebuild = new_target.is_raised_desktop_24h2
                        && outputs.iter().any(|out| out.host.has_scene_bridge());
                    for out in &mut outputs {
                        out.host.reattach(&out.info, new_target);
                    }
                    if needs_dcomp_rebuild {
                        info!("reconfiguring Windows 11 24H2 DirectComposition scene bridges after Explorer restart");
                        exit_reason = RuntimeLoopExit::Reconfigure;
                        break;
                    }
                }
            }

            if take_display_changed() || last_topology_check.elapsed() >= Duration::from_secs(2) {
                last_topology_check = Instant::now();
                let current = enumerate_outputs();
                let unchanged = current.len() == outputs.len()
                    && current.iter().zip(outputs.iter()).all(|(a, b)| a == &b.info);
                if !unchanged && !current.is_empty() {
                    info!(
                        old_count = outputs.len(),
                        new_count = current.len(),
                        "Windows display topology or resolution changed; reconfiguring outputs"
                    );
                    exit_reason = RuntimeLoopExit::Reconfigure;
                    break;
                }
            }
            // Drain control commands
            let mut should_exit: Option<RuntimeLoopExit> = None;
            while let Ok(cmd) = ctx.control_rx.try_recv() {
                match cmd {
                    ControlCommand::Stop => {
                        should_exit = Some(RuntimeLoopExit::Stop);
                        break;
                    }
                    ControlCommand::Reload => {
                        should_exit = Some(RuntimeLoopExit::RestartCurrent);
                        break;
                    }
                    ControlCommand::Reconfigure => {
                        should_exit = Some(RuntimeLoopExit::Reconfigure);
                        break;
                    }
                    ControlCommand::Pause => {
                        manual_paused = true;
                        let now = Instant::now();
                        for out in &mut outputs {
                            set_output_paused(out, true);
                            if let Some(pl) = out.playlist.as_mut() {
                                pl.pause(now);
                            }
                        }
                        publish_status(&mut ctx, &outputs, manual_paused);
                    }
                    ControlCommand::Resume => {
                        manual_paused = false;
                        let now = Instant::now();
                        for out in &mut outputs {
                            let snap = ctx.host_integrations.snapshot_for_output(&out.info.name);
                            set_output_paused(out, snap.policy.pause);
                            if let Some(pl) = out.playlist.as_mut() {
                                pl.resume(now);
                            }
                        }
                        publish_status(&mut ctx, &outputs, manual_paused);
                    }
                    ControlCommand::Mute => {
                        ctx.host_integrations.set_manual_muted(true);
                        for out in &mut outputs {
                            apply_output_mute(out, true);
                        }
                    }
                    ControlCommand::Unmute => {
                        ctx.host_integrations.set_manual_muted(false);
                        for out in &mut outputs {
                            let snap = ctx.host_integrations.snapshot_for_output(&out.info.name);
                            apply_output_mute(out, out.configured_muted || snap.policy.mute);
                        }
                    }
                    ControlCommand::LiveUpdate => {
                        if let Ok(desired) = ctx.desired_cfg.lock().map(|g| g.clone()) {
                            apply_live_update(&mut outputs, &library_path, &desired, manual_paused);
                            cached_desired_cfg = desired;
                        }
                    }
                }
            }
            if let Some(reason) = should_exit {
                exit_reason = reason;
                break;
            }

            // Drain per-output playlist requests
            if let Some(rx) = ctx.output_playlist_rx {
                while let Ok(req) = rx.try_recv() {
                    handle_output_playlist_request(req, &mut outputs, &library_path, &ctx);
                }
            }

            // Check playlist timers
            let now = Instant::now();
            let mut playlist_changed = false;
            for (idx, out) in outputs.iter_mut().enumerate() {
                let Some(pl) = out.playlist.as_mut() else {
                    continue;
                };
                pl.set_auto_paused(out.paused, now);
                if let Some(selection) = pl.due_selection(now, playlist::playlist_item_is_available) {
                    let snapshot = pl.snapshot();
                    let mut item_cfg = cached_desired_cfg.clone();
                    if let Err(err) = playlist::apply_selection_to_config(&mut item_cfg, &selection) {
                        warn!(output = %out.info.name, error = %err, "failed to apply playlist item config");
                    }
                    out.configured_muted = item_cfg.renderer.muted || idx > 0;
                    out.configured_volume = item_cfg.renderer.volume;
                    let src = selection.source.clone();
                    if let Err(err) = start_scene_session(out, &library_path, &src, &item_cfg) {
                        warn!(output = %out.info.name, error = %err, "playlist switch failed");
                    }
                    ctx.output_playlist_state.save(&out.info.name, snapshot);
                    playlist_changed = true;
                }
            }
            if playlist_changed {
                publish_status(&mut ctx, &outputs, manual_paused);
            }

            // Apply host integration policies (window rules, session lock/idle, battery adaptive FPS/pause/mute)
            let base_fps = effective_fps(&cached_desired_cfg);
            let mut status_dirty = false;
            for out in &mut outputs {
                let snap = ctx.host_integrations.snapshot_for_output(&out.info.name);
                let effective_paused = manual_paused || snap.policy.pause;
                if out.paused != effective_paused {
                    set_output_paused(out, effective_paused);
                    status_dirty = true;
                }
                let effective_muted = out.configured_muted || snap.policy.mute;
                apply_output_mute(out, effective_muted);

                let target_fps = snap
                    .fps_limit
                    .map(|cap| base_fps.min(cap.max(1) as i32))
                    .unwrap_or(base_fps);
                if out.applied_fps != target_fps {
                    out.applied_fps = target_fps;
                    if let Some(WindowsOutputPlayer::Scene(session)) = out.player.as_mut() {
                        let _ = session.apply_runtime_settings(RuntimeSettings {
                            fps: Some(target_fps),
                            speed: None,
                            volume: None,
                            muted: None,
                            fill_mode: None,
                        });
                    }
                }

                if snap.audio_generation != out.audio_generation {
                    out.audio_generation = snap.audio_generation;
                    match out.player.as_mut() {
                        Some(WindowsOutputPlayer::Scene(session)) => {
                            if session.supports_audio_samples() {
                                let _ = session.push_audio_samples(&snap.audio);
                            }
                        }
                        Some(WindowsOutputPlayer::Web(web)) => {
                            web.push_audio_samples(&snap.audio);
                        }
                        _ => {}
                    }
                }

                if snap.media_generation != out.media_generation {
                    out.media_generation = snap.media_generation;
                    if let Some(WindowsOutputPlayer::Scene(session)) = out.player.as_mut() {
                        if session.supports_media_state() {
                            let _ = session.set_media_state(&snap.media);
                        }
                    }
                }
            }
            if status_dirty {
                publish_status(&mut ctx, &outputs, manual_paused);
            }

            // Forward mouse cursor if interactive and any active scene/web session exists
            let has_interactive_player = !manual_paused
                && outputs.iter().any(|o| {
                    !o.paused
                        && matches!(
                            o.player,
                            Some(WindowsOutputPlayer::Scene(_) | WindowsOutputPlayer::Web(_))
                        )
                });
            if cached_desired_cfg.general.interactive && has_interactive_player {
                if forward_cursor_position(&mut outputs) {
                    last_cursor_move = Instant::now();
                }
            }

            // Tick active renderer sessions. On Windows, the C++ scene renderer drives its own
            // render thread via FrameTimer, so session.tick() only needs a low-rate heartbeat for
            // diagnostics/state synchronization rather than spinning at 60Hz.
            let any_unpresented = outputs.iter().any(|o| !o.paused && o.presented_frames == 0);
            let run_session_tick =
                any_unpresented || last_session_tick.elapsed() >= Duration::from_millis(250);
            if !manual_paused && run_session_tick {
                last_session_tick = Instant::now();
                let mut first_frame_presented = false;
                let mut needs_device_recovery = false;
                for out in &mut outputs {
                    if !out.paused {
                        match out.player.as_mut() {
                            Some(WindowsOutputPlayer::Scene(session)) => match session.tick() {
                                Ok(()) => {
                                    out.consecutive_tick_errors = 0;
                                    if out.presented_frames == 0 {
                                        first_frame_presented = true;
                                    }
                                    out.presented_frames = out.presented_frames.saturating_add(1);
                                }
                                Err(err) => {
                                    out.consecutive_tick_errors =
                                        out.consecutive_tick_errors.saturating_add(1);
                                    warn!(
                                        output = %out.info.name,
                                        consecutive = out.consecutive_tick_errors,
                                        error = %err,
                                        "renderer tick error"
                                    );
                                    if out.consecutive_tick_errors >= 3 {
                                        needs_device_recovery = true;
                                    }
                                }
                            },
                            Some(WindowsOutputPlayer::Video(video)) => {
                                if video.is_ready() {
                                    video.sync_video_stream();
                                    if out.presented_frames == 0 {
                                        first_frame_presented = true;
                                    }
                                    out.presented_frames = out.presented_frames.saturating_add(1);
                                }
                            }
                            Some(WindowsOutputPlayer::Web(_)) => {
                                if out.presented_frames == 0 {
                                    first_frame_presented = true;
                                }
                                out.presented_frames = out.presented_frames.saturating_add(1);
                            }
                            None => {}
                        }
                    }
                }
                if needs_device_recovery {
                    warn!("consecutive renderer tick failures (possible GPU TDR/device lost); restarting Windows backend");
                    exit_reason = RuntimeLoopExit::RestartCurrent;
                    break;
                }
                if first_frame_presented || last_status_publish.elapsed() >= Duration::from_secs(1) {
                    last_status_publish = Instant::now();
                    publish_status(&mut ctx, &outputs, manual_paused);
                }
            }

            // Wait adaptively for Win32 messages or the next poll interval. Using
            // MsgWaitForMultipleObjects wakes immediately on WM_DISPLAYCHANGE / TaskbarCreated
            // while avoiding 60Hz idle wakeups when paused, playing video/web, or when the mouse
            // is stationary.
            let all_paused = manual_paused || outputs.iter().all(|o| o.paused);
            let target_interval = if all_paused {
                Duration::from_millis(250)
            } else if has_interactive_player && cached_desired_cfg.general.interactive {
                if last_cursor_move.elapsed() < Duration::from_secs(1) {
                    let poll_hz = base_fps.clamp(15, 60) as u64;
                    Duration::from_micros(1_000_000 / poll_hz)
                } else {
                    Duration::from_millis(100)
                }
            } else {
                Duration::from_millis(150)
            };
            let elapsed = last_tick.elapsed();
            if elapsed < target_interval {
                let wait_ms = (target_interval - elapsed).as_millis().clamp(1, 500) as u32;
                unsafe {
                    MsgWaitForMultipleObjects(0, std::ptr::null(), 0, wait_ms, QS_ALLINPUT);
                }
            }
            last_tick = Instant::now();
        }

        for mut out in outputs {
            if let Some(player) = out.player.take() {
                stop_player(player);
            }
        }

        Ok(exit_reason)
    }
}

enum WindowsOutputPlayer {
    Scene(RendererSession),
    Video(WindowsVideoPlayer),
    Web(WindowsWebPlayer),
}

fn stop_player(player: WindowsOutputPlayer) {
    match player {
        WindowsOutputPlayer::Scene(session) => session.stop(),
        WindowsOutputPlayer::Video(video) => drop(video),
        WindowsOutputPlayer::Web(web) => drop(web),
    }
}

struct WindowsOutputSession {
    info: WindowsOutputInfo,
    // Keep `player` before `host` so GPU/video/WebView2 resources bound to
    // the host HWNDs are always torn down before `WallpaperHostWindow::drop`
    // calls `DestroyWindow`.
    player: Option<WindowsOutputPlayer>,
    host: WallpaperHostWindow,
    source: String,
    wallpaper_type: WallpaperType,
    playlist: Option<PlaylistRuntime>,
    paused: bool,
    configured_muted: bool,
    configured_volume: f32,
    applied_muted: bool,
    applied_fps: i32,
    media_generation: u64,
    audio_generation: u64,
    presented_frames: u64,
    consecutive_tick_errors: u32,
    last_mouse_x: f32,
    last_mouse_y: f32,
}

impl Drop for WindowsOutputSession {
    fn drop(&mut self) {
        if let Some(player) = self.player.take() {
            stop_player(player);
        }
    }
}

fn pump_win32_messages() {
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn forward_cursor_position(outputs: &mut [WindowsOutputSession]) -> bool {
    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return false;
    }
    let mut moved = false;
    for out in outputs {
        if out.paused {
            continue;
        }
        let rel_x = pt.x - out.info.left;
        let rel_y = pt.y - out.info.top;
        if rel_x < 0
            || rel_y < 0
            || rel_x >= out.info.width as i32
            || rel_y >= out.info.height as i32
        {
            continue;
        }
        let norm_x = (rel_x as f32 / out.info.width.max(1) as f32).clamp(0.0, 1.0);
        let norm_y = (rel_y as f32 / out.info.height.max(1) as f32).clamp(0.0, 1.0);
        if (norm_x - out.last_mouse_x).abs() > 0.0005 || (norm_y - out.last_mouse_y).abs() > 0.0005
        {
            out.last_mouse_x = norm_x;
            out.last_mouse_y = norm_y;
            moved = true;
            match out.player.as_mut() {
                Some(WindowsOutputPlayer::Scene(session)) => {
                    let _ = session
                        .session
                        .send_input_event(InputEvent::PointerMove { x: norm_x, y: norm_y });
                }
                Some(WindowsOutputPlayer::Web(web)) => {
                    web.forward_pointer_move(norm_x, norm_y);
                }
                Some(WindowsOutputPlayer::Video(_)) | None => {}
            }
        }
    }
    moved
}

fn fill_mode_from_config(mode: WallpaperFillMode) -> FillMode {
    match mode {
        WallpaperFillMode::Cover => FillMode::Cover,
        WallpaperFillMode::Stretch => FillMode::Stretch,
        WallpaperFillMode::Fit => FillMode::Fit,
        WallpaperFillMode::Center => FillMode::Center,
    }
}

fn effective_fps(cfg: &Config) -> i32 {
    let configured = cfg.renderer.fps.max(1);
    let capped = cfg.renderer.max_fps.map(|max| configured.min(max.max(1))).unwrap_or(configured);
    capped as i32
}

fn resolve_output_source(out: &WindowsOutputSession, cfg: &Config) -> String {
    if let Some(selection) = out.playlist.as_ref().and_then(PlaylistRuntime::current_selection) {
        if !selection.source.trim().is_empty() {
            return selection.source;
        }
    }
    if let Some(binding) = cfg.outputs.get(&out.info.name) {
        if let Some(source) = binding.source.as_deref().filter(|s| !s.trim().is_empty()) {
            return source.to_string();
        }
    }
    cfg.renderer.source.clone()
}

fn init_output_playlist(
    out: &mut WindowsOutputSession,
    cfg: &Config,
    state_store: &playlist::OutputPlaylistStateStore,
) {
    let Some(binding) = cfg.outputs.get(&out.info.name) else {
        return;
    };
    let Some(name) = binding.playlist.as_deref() else {
        return;
    };
    let mut pl_cfg = cfg.playlists.clone();
    pl_cfg.active = Some(name.to_string());
    let now = Instant::now();
    let mut runtime = match state_store.snapshot_for(&out.info.name, name) {
        Some(snapshot) => PlaylistRuntime::restore(pl_cfg, snapshot, now),
        None => PlaylistRuntime::new(pl_cfg, playlist::random_seed()),
    };
    if let Some(selection) = runtime.ensure_started(now) {
        out.source = selection.source;
    }
    out.playlist = Some(runtime);
}

fn start_scene_session(
    out: &mut WindowsOutputSession,
    library_path: &Path,
    raw_source: &str,
    cfg: &Config,
) -> Result<()> {
    if let Some(old) = out.player.take() {
        stop_player(old);
    }

    let source_path = expand_tilde(raw_source);
    if let Some(video_path) = resolve_video_source_path(&source_path) {
        out.host.release_scene_bridge();
        let video = WindowsVideoPlayer::new(
            out.host.hwnd_ptr() as isize,
            &video_path,
            cfg.renderer.volume,
            out.configured_muted,
            cfg.renderer.speed,
            cfg.renderer.fill_mode,
        )?;
        out.source = raw_source.to_string();
        out.wallpaper_type = WallpaperType::Video;
        out.configured_volume = cfg.renderer.volume;
        out.applied_muted = out.configured_muted;
        out.paused = false;
        out.media_generation = 0;
        out.audio_generation = 0;
        out.presented_frames = 0;
        out.consecutive_tick_errors = 0;
        out.player = Some(WindowsOutputPlayer::Video(video));
        return Ok(());
    }

    if let Some((html_path, dir_path, project_json)) = resolve_web_source_path(&source_path) {
        out.host.release_scene_bridge();
        let initial_props = build_web_user_properties_json(
            project_json.as_deref(),
            cfg.renderer.options_json.as_deref(),
        );
        let web = WindowsWebPlayer::new(
            out.host.hwnd_ptr() as isize,
            out.info.width,
            out.info.height,
            &html_path,
            &dir_path,
            initial_props.as_deref(),
            out.configured_muted,
            cfg.renderer.volume,
        )?;
        out.source = raw_source.to_string();
        out.wallpaper_type = WallpaperType::Web;
        out.configured_volume = cfg.renderer.volume;
        out.applied_muted = out.configured_muted;
        out.paused = false;
        out.media_generation = 0;
        out.audio_generation = 0;
        out.presented_frames = 0;
        out.consecutive_tick_errors = 0;
        out.player = Some(WindowsOutputPlayer::Web(web));
        return Ok(());
    }

    let assets_path = if cfg.renderer.assets_path.trim().is_empty() {
        we_core::steam::discover_wallpaper_engine_path()
            .map(|p| p.join("assets"))
            .unwrap_or_default()
    } else {
        expand_tilde(&cfg.renderer.assets_path)
    };
    let cache_dir = expand_tilde(&cfg.renderer.cache_path);
    let _ = fs::create_dir_all(&cache_dir);

    let mut session = RendererSession::create(library_path, Some(&cache_dir))?;
    let scene_hwnd = out.host.acquire_scene_hwnd_ptr();
    unsafe {
        session.set_win32_window(scene_hwnd, out.host.hinstance_ptr())?;
    }

    let source_uri = path_to_uri(&source_path);
    let assets_uri = if assets_path.as_os_str().is_empty() {
        String::new()
    } else {
        path_to_uri(&assets_path)
    };

    session.set_source(Source {
        uri: source_uri,
        assets_uri,
        fps: effective_fps(cfg),
        speed: cfg.renderer.speed,
        volume: cfg.renderer.volume,
        muted: out.configured_muted,
        options_json: cfg.renderer.options_json.clone(),
    })?;

    let fill_mode = fill_mode_from_config(cfg.renderer.fill_mode);
    let render_width = cfg.renderer.render_width.unwrap_or(out.info.width).max(1);
    let render_height = cfg.renderer.render_height.unwrap_or(out.info.height).max(1);
    session.configure(RenderConfig {
        width: render_width,
        height: render_height,
        enable_valid_layer: false,
        prefer_dmabuf: false,
        allow_shm_fallback: false,
        msaa_samples: cfg.renderer.msaa_samples.max(1),
        fill_mode,
        rotation_degrees: cfg.renderer.rotation_degrees,
    })?;
    session.play()?;

    out.source = raw_source.to_string();
    out.wallpaper_type = WallpaperType::Scene;
    out.configured_volume = cfg.renderer.volume;
    out.applied_muted = out.configured_muted;
    out.paused = false;
    out.media_generation = 0;
    out.audio_generation = 0;
    out.presented_frames = 0;
    out.consecutive_tick_errors = 0;
    out.player = Some(WindowsOutputPlayer::Scene(session));
    Ok(())
}

fn is_video_extension(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi" | "wmv")
    )
}

fn resolve_video_source_path(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        if let Ok(Some(entry)) = scan_workshop_wallpaper_dir(path) {
            if entry.ty == WallpaperType::Video {
                return entry.source_file.filter(|p| p.is_file());
            }
        }
        return None;
    }
    if path.is_file() && is_video_extension(path) {
        return Some(path.to_path_buf());
    }
    None
}

fn is_web_extension(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("html" | "htm")
    )
}

fn resolve_web_source_path(path: &Path) -> Option<(PathBuf, PathBuf, Option<PathBuf>)> {
    if path.is_dir() {
        if let Ok(Some(entry)) = scan_workshop_wallpaper_dir(path) {
            if entry.ty == WallpaperType::Web {
                if let Some(html_path) = entry.source_file.filter(|p| p.is_file()) {
                    let pj = path.join("project.json");
                    return Some((html_path, path.to_path_buf(), pj.is_file().then_some(pj)));
                }
            }
        }
        return None;
    }
    if path.is_file() && is_web_extension(path) {
        let dir_path = path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        return Some((path.to_path_buf(), dir_path, None));
    }
    None
}

fn path_to_uri(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn set_output_paused(out: &mut WindowsOutputSession, paused: bool) {
    if out.paused == paused {
        return;
    }
    out.paused = paused;
    match out.player.as_mut() {
        Some(WindowsOutputPlayer::Scene(session)) => {
            if paused {
                session.pause();
            } else {
                session.resume();
            }
        }
        Some(WindowsOutputPlayer::Video(video)) => video.set_paused(paused),
        Some(WindowsOutputPlayer::Web(web)) => web.set_paused(paused),
        None => {}
    }
}

fn apply_output_mute(out: &mut WindowsOutputSession, muted: bool) {
    if out.applied_muted == muted {
        return;
    }
    out.applied_muted = muted;
    match out.player.as_mut() {
        Some(WindowsOutputPlayer::Scene(session)) => {
            let _ = session.set_muted(muted);
        }
        Some(WindowsOutputPlayer::Video(video)) => video.set_muted(muted),
        Some(WindowsOutputPlayer::Web(web)) => web.set_audio(muted, out.configured_volume),
        None => {}
    }
}

fn apply_live_update(
    outputs: &mut [WindowsOutputSession],
    library_path: &Path,
    cfg: &Config,
    manual_paused: bool,
) {
    for (idx, out) in outputs.iter_mut().enumerate() {
        let mut out_cfg = cfg.clone();
        if let Some(selection) = out.playlist.as_ref().and_then(PlaylistRuntime::current_selection) {
            if let Err(err) = playlist::apply_selection_to_config(&mut out_cfg, &selection) {
                warn!(output = %out.info.name, error = %err, "failed to apply playlist config during live update");
            }
        }
        out.configured_muted = out_cfg.renderer.muted || idx > 0;
        out.configured_volume = out_cfg.renderer.volume;
        let target_source = resolve_output_source(out, &out_cfg);
        if !target_source.is_empty() && target_source != out.source {
            if let Err(err) = start_scene_session(out, library_path, &target_source, &out_cfg) {
                warn!(output = %out.info.name, error = %err, "live source switch failed");
            }
            if manual_paused {
                set_output_paused(out, true);
            }
            continue;
        }
        let settings = RuntimeSettings {
            fps: Some(effective_fps(&out_cfg)),
            speed: Some(out_cfg.renderer.speed),
            volume: Some(out_cfg.renderer.volume),
            muted: None,
            fill_mode: Some(fill_mode_from_config(out_cfg.renderer.fill_mode)),
        };
        match out.player.as_mut() {
            Some(WindowsOutputPlayer::Scene(session)) => {
                if let Err(err) = session.apply_runtime_settings(settings) {
                    warn!(output = %out.info.name, error = %err, "failed to apply live scene runtime settings");
                }
                if let Some(props) =
                    extract_scene_user_properties_json(out_cfg.renderer.options_json.as_deref())
                {
                    if let Err(err) = session.set_user_properties_json(&props) {
                        warn!(output = %out.info.name, error = %err, "failed to apply live scene user properties");
                    }
                }
            }
            Some(WindowsOutputPlayer::Video(video)) => {
                video.set_volume(out_cfg.renderer.volume);
                video.set_speed(out_cfg.renderer.speed);
                video.set_fill_mode(out_cfg.renderer.fill_mode);
            }
            Some(WindowsOutputPlayer::Web(web)) => {
                web.set_audio(out.applied_muted, out_cfg.renderer.volume);
                if let Some(props) =
                    build_web_user_properties_json(None, out_cfg.renderer.options_json.as_deref())
                {
                    web.apply_user_properties(&props);
                }
            }
            None => {}
        }
    }
}

fn handle_output_playlist_request(
    req: OutputPlaylistRequest,
    outputs: &mut [WindowsOutputSession],
    library_path: &Path,
    ctx: &BackendContext<'_>,
) {
    let Some((idx, out)) = outputs.iter_mut().enumerate().find(|(_, o)| o.info.name == req.output)
    else {
        let _ = req.reply.send(Err(format!("output '{}' is not active", req.output)));
        return;
    };
    let desired = ctx.desired_cfg.lock().map(|g| g.clone()).unwrap_or_else(|_| ctx.cfg.clone());
    let now = Instant::now();
    let result: std::result::Result<(Option<OutputBinding>, Option<PlaylistSelection>), String> =
        match req.action {
            OutputPlaylistAction::Play(name) => {
                let mut pl_cfg = desired.playlists.clone();
                pl_cfg.active = Some(name.clone());
                let mut runtime = PlaylistRuntime::new(pl_cfg, playlist::random_seed());
                let selection = runtime.ensure_started(now);
                out.playlist = Some(runtime);
                Ok((Some(OutputBinding::playlist(name)), selection))
            }
            OutputPlaylistAction::Next => {
                if let Some(pl) = out.playlist.as_mut() {
                    Ok((
                        None,
                        pl.advance(
                            playlist::AdvanceDirection::Next,
                            now,
                            playlist::playlist_item_is_available,
                        ),
                    ))
                } else {
                    Err(format!("output '{}' has no active playlist", req.output))
                }
            }
            OutputPlaylistAction::Previous => {
                if let Some(pl) = out.playlist.as_mut() {
                    Ok((
                        None,
                        pl.advance(
                            playlist::AdvanceDirection::Previous,
                            now,
                            playlist::playlist_item_is_available,
                        ),
                    ))
                } else {
                    Err(format!("output '{}' has no active playlist", req.output))
                }
            }
            OutputPlaylistAction::Stop => {
                out.playlist = None;
                ctx.output_playlist_state.save(&out.info.name, None);
                Ok((Some(OutputBinding::default()), None))
            }
        };
    match result {
        Ok((binding, selection)) => {
            let snapshot = out.playlist.as_ref().and_then(PlaylistRuntime::snapshot);
            ctx.output_playlist_state.save(&out.info.name, snapshot);
            if let Some(sel) = selection {
                let mut item_cfg = desired.clone();
                if let Err(err) = playlist::apply_selection_to_config(&mut item_cfg, &sel) {
                    warn!(output = %out.info.name, error = %err, "failed to apply playlist item config");
                }
                out.configured_muted = item_cfg.renderer.muted || idx > 0;
                out.configured_volume = item_cfg.renderer.volume;
                if let Err(err) = start_scene_session(out, library_path, &sel.source, &item_cfg) {
                    let _ = req.reply.send(Err(err.to_string()));
                    return;
                }
            }
            let _ = req.reply.send(Ok(binding));
        }
        Err(err) => {
            let _ = req.reply.send(Err(err));
        }
    }
}

fn publish_status(
    ctx: &mut BackendContext<'_>,
    outputs: &[WindowsOutputSession],
    paused: bool,
) {
    for out in outputs {
        let mut presentation = PresentationStatus::default();
        presentation.configured = out.player.is_some();
        presentation.logical_width = out.info.width;
        presentation.logical_height = out.info.height;
        presentation.render_width = out.info.width;
        presentation.render_height = out.info.height;
        presentation.output_mode_width = out.info.width;
        presentation.output_mode_height = out.info.height;
        presentation.fractional_scale = 1.0;
        presentation.paused = paused || out.paused;
        let mut runtime = RuntimeDiagnostics::default();
        runtime.options_json = OptionsJsonDiagnostics::default();
        runtime.media_integration_supported = match out.player.as_ref() {
            Some(WindowsOutputPlayer::Scene(session)) => session.supports_media_state(),
            _ => false,
        };
        runtime.audio_integration_supported = match out.player.as_ref() {
            Some(WindowsOutputPlayer::Scene(session)) => session.supports_audio_samples(),
            Some(WindowsOutputPlayer::Web(_)) => true,
            _ => false,
        };
        (ctx.status_sink)(RuntimeStatusSnapshot {
            output_name: out.info.name.clone(),
            output_source: out.source.clone(),
            output_playlist_active: out.playlist.as_ref().and_then(|p| p.active_name().map(str::to_string)),
            output_playlist_index: out.playlist.as_ref().and_then(|p| p.current_selection().map(|s| s.index)),
            remove_output: false,
            runtime,
            presentation,
            frame_stats: FrameStats {
                presented: out.presented_frames,
                ..FrameStats::default()
            },
        });
    }
}
