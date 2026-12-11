use std::{
    ffi::{c_char, c_void, CStr},
    path::PathBuf,
    sync::atomic::Ordering,
};

use anyhow::{anyhow, Context, Result};
use tracing::{info, warn};
use we_core::{
    install_layout::{expand_tilde, resolve_renderer_library},
    wallpaper::settings::WallpaperFillMode,
};
use we_renderer::{FillMode, InputEvent, RenderConfig, RuntimeSettings, Source};

use crate::{
    backend::traits::{BackendCapabilities, BackendContext, BackendKind, WallpaperBackend},
    config::Config,
    ipc::{ControlCommand, RuntimeLoopExit},
    runtime::{
        playlist::{self, PlaylistSelection},
        renderer_session::RendererSession,
        status::{
            FrameStats, OptionsJsonDiagnostics, PresentationStatus, RuntimeDiagnostics,
            RuntimeStatusSnapshot,
        },
    },
};

#[repr(C)]
struct WeMacosSurfaceInfo {
    display_id: u32,
    metal_layer: *mut c_void,
    render_width: u32,
    render_height: u32,
    logical_x: f64,
    logical_y: f64,
    logical_width: f64,
    logical_height: f64,
    name: [c_char; 128],
}

#[repr(C)]
struct WeMacosTickState {
    mouse_x: f64,
    mouse_y: f64,
    occluded_mask: u64,
    screen_asleep: u8,
    session_inactive: u8,
    screens_changed: u8,
}

type WeMacosOnStartFn =
    unsafe extern "C" fn(surfaces: *const WeMacosSurfaceInfo, count: u32, userdata: *mut c_void);
type WeMacosOnTickFn =
    unsafe extern "C" fn(state: *const WeMacosTickState, userdata: *mut c_void) -> i32;
type WeMacosOnStopFn = unsafe extern "C" fn(userdata: *mut c_void);

extern "C" {
    fn we_macos_app_run(
        render_scale: f64,
        tick_interval_secs: f64,
        on_start: WeMacosOnStartFn,
        on_tick: WeMacosOnTickFn,
        on_stop: WeMacosOnStopFn,
        userdata: *mut c_void,
    );
}

pub(crate) struct MacosBackend;

impl WallpaperBackend for MacosBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Macos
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

    fn run(&mut self, ctx: BackendContext<'_>) -> Result<RuntimeLoopExit> {
        ensure_moltenvk_icd_env();

        let library_path = resolve_renderer_library(&ctx.cfg.renderer.library_path)?;
        info!(library = %library_path.display(), "starting macOS CAMetalLayer backend");

        let mut state = MacosRunState {
            ctx,
            library_path,
            outputs: Vec::new(),
            manual_paused: false,
            manual_muted: false,
            exit_reason: RuntimeLoopExit::Stop,
            startup_error: None,
        };

        let userdata = (&mut state as *mut MacosRunState<'_>) as *mut c_void;
        // Render at logical 1.0x scale by default (1920x1242 on 14" Retina) for crisp visuals
        // and low Apple Silicon GPU power draw.
        unsafe {
            we_macos_app_run(1.0, 1.0 / 30.0, on_start_cb, on_tick_cb, on_stop_cb, userdata);
        }

        if let Some(err) = state.startup_error.take() {
            return Err(err);
        }
        Ok(state.exit_reason)
    }
}

struct OutputSession {
    name: String,
    source: String,
    logical_x: f64,
    logical_y: f64,
    logical_width: f64,
    logical_height: f64,
    render_width: u32,
    render_height: u32,
    session: RendererSession,
    paused: bool,
    last_mouse_x: f32,
    last_mouse_y: f32,
}

struct MacosRunState<'a> {
    ctx: BackendContext<'a>,
    library_path: PathBuf,
    outputs: Vec<OutputSession>,
    manual_paused: bool,
    manual_muted: bool,
    exit_reason: RuntimeLoopExit,
    startup_error: Option<anyhow::Error>,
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

fn resolve_effective_config_for_output(cfg: &Config, output_name: &str) -> Result<(Config, String)> {
    let mut effective = cfg.clone();
    if let Some(binding) = cfg.outputs.get(output_name) {
        if let (Some(wallpaper_id), Some(source)) =
            (binding.wallpaper_id.as_ref(), binding.source.as_ref())
        {
            let trimmed = source.trim();
            if !trimmed.is_empty() {
                playlist::apply_selection_to_config(
                    &mut effective,
                    &PlaylistSelection {
                        index: 0,
                        wallpaper_id: wallpaper_id.clone(),
                        source: trimmed.to_string(),
                    },
                )?;
                let resolved = expand_tilde(&effective.renderer.source)
                    .to_string_lossy()
                    .into_owned();
                return Ok((effective, resolved));
            }
        }
        if let Some(source) = binding.source.as_deref() {
            let trimmed = source.trim();
            if !trimmed.is_empty() {
                let resolved = expand_tilde(trimmed).to_string_lossy().into_owned();
                effective.renderer.source = resolved.clone();
                return Ok((effective, resolved));
            }
        }
    }
    let global = effective.renderer.source.trim();
    if global.is_empty() {
        return Err(anyhow!("renderer.source is empty for output {output_name}"));
    }
    let resolved = expand_tilde(global).to_string_lossy().into_owned();
    effective.renderer.source = resolved.clone();
    Ok((effective, resolved))
}

fn ensure_moltenvk_icd_env() {
    if std::env::var_os("VK_ICD_FILENAMES").is_some()
        || std::env::var_os("VK_DRIVER_FILES").is_some()
    {
        return;
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            candidates.push(bin_dir.join("../Resources/vulkan/icd.d/MoltenVK_icd.json"));
            candidates.push(bin_dir.join("../Frameworks/vulkan/icd.d/MoltenVK_icd.json"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(".deps/vulkan-sdk/macOS/share/vulkan/icd.d/MoltenVK_icd.json"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/share/vulkan/icd.d/MoltenVK_icd.json"));
    candidates.push(PathBuf::from("/usr/local/share/vulkan/icd.d/MoltenVK_icd.json"));

    for candidate in candidates {
        if candidate.is_file() {
            // Safe: called on the main thread before any renderer/Vulkan threads start.
            std::env::set_var("VK_ICD_FILENAMES", &candidate);
            info!(icd = %candidate.display(), "configured MoltenVK ICD");
            break;
        }
    }
}

impl<'a> MacosRunState<'a> {
    fn start_surfaces(&mut self, surfaces: &[WeMacosSurfaceInfo]) -> Result<()> {
        if surfaces.is_empty() {
            return Err(anyhow!("no active macOS displays found"));
        }
        let cache_path = expand_tilde(&self.ctx.cfg.renderer.cache_path);
        let assets_uri = expand_tilde(&self.ctx.cfg.renderer.assets_path)
            .to_string_lossy()
            .into_owned();

        for (idx, surf) in surfaces.iter().enumerate() {
            let name = unsafe { CStr::from_ptr(surf.name.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            let (out_cfg, source_uri) =
                resolve_effective_config_for_output(self.ctx.cfg, &name)?;
            let fps = effective_fps(&out_cfg);
            let mut session = RendererSession::create(&self.library_path, Some(&cache_path))
                .with_context(|| format!("failed to create renderer session for {name}"))?;
            unsafe {
                session
                    .set_metal_layer(surf.metal_layer)
                    .with_context(|| format!("failed to bind CAMetalLayer for {name}"))?;
            }

            let muted = out_cfg.renderer.muted || idx > 0;
            session.set_source(Source {
                uri: source_uri.clone(),
                assets_uri: assets_uri.clone(),
                fps,
                speed: out_cfg.renderer.speed,
                volume: out_cfg.renderer.volume,
                muted,
                options_json: out_cfg.renderer.options_json.clone(),
            })?;

            let render_w = out_cfg.renderer.render_width.unwrap_or(surf.render_width).max(2);
            let render_h = out_cfg.renderer.render_height.unwrap_or(surf.render_height).max(2);
            session.configure(RenderConfig {
                width: render_w,
                height: render_h,
                enable_valid_layer: false,
                prefer_dmabuf: false,
                allow_shm_fallback: false,
                msaa_samples: out_cfg.renderer.msaa_samples.max(1),
                fill_mode: fill_mode_from_config(out_cfg.renderer.fill_mode),
                rotation_degrees: out_cfg.renderer.rotation_degrees,
            })?;
            session.play()?;

            info!(
                output = %name,
                width = render_w,
                height = render_h,
                fps = fps,
                "macOS desktop surface playing"
            );

            self.outputs.push(OutputSession {
                name,
                source: source_uri,
                logical_x: surf.logical_x,
                logical_y: surf.logical_y,
                logical_width: surf.logical_width,
                logical_height: surf.logical_height,
                render_width: render_w,
                render_height: render_h,
                session,
                paused: false,
                last_mouse_x: -1.0,
                last_mouse_y: -1.0,
            });
        }
        self.publish_status();
        Ok(())
    }

    fn publish_status(&mut self) {
        let first = self.outputs.first();
        let (opt_present, opt_len, opt_valid) = self.ctx.cfg.renderer.options_json_diagnostics();
        let snapshot = RuntimeStatusSnapshot {
            output_name: first.map(|o| o.name.clone()).unwrap_or_default(),
            output_source: first.map(|o| o.source.clone()).unwrap_or_default(),
            runtime: RuntimeDiagnostics {
                wayland_connected: true,
                options_json: OptionsJsonDiagnostics {
                    present: opt_present,
                    len: opt_len,
                    valid: opt_valid,
                },
                ..RuntimeDiagnostics::default()
            },
            presentation: PresentationStatus {
                configured: first.is_some(),
                logical_width: first.map(|o| o.logical_width.round() as u32).unwrap_or(0),
                logical_height: first.map(|o| o.logical_height.round() as u32).unwrap_or(0),
                render_width: first.map(|o| o.render_width).unwrap_or(0),
                render_height: first.map(|o| o.render_height).unwrap_or(0),
                output_mode_width: first.map(|o| o.render_width).unwrap_or(0),
                output_mode_height: first.map(|o| o.render_height).unwrap_or(0),
                paused: self.manual_paused || self.outputs.iter().all(|o| o.paused),
                scale_mode: self.ctx.cfg.general.scale_mode,
                ..PresentationStatus::default()
            },
            frame_stats: FrameStats {
                last_frame_width: first.map(|o| o.render_width).unwrap_or(0),
                last_frame_height: first.map(|o| o.render_height).unwrap_or(0),
                ..FrameStats::default()
            },
            ..RuntimeStatusSnapshot::default()
        };
        (self.ctx.status_sink)(snapshot);
    }

    fn apply_live_update(&mut self) {
        let Ok(desired) = self.ctx.desired_cfg.lock().map(|g| g.clone()) else {
            return;
        };
        for (idx, out) in self.outputs.iter_mut().enumerate() {
            let out_cfg = resolve_effective_config_for_output(&desired, &out.name)
                .map(|(cfg, _)| cfg)
                .unwrap_or_else(|_| desired.clone());
            let fps = effective_fps(&out_cfg);
            let muted = out_cfg.renderer.muted || self.manual_muted || idx > 0;
            let _ = out.session.apply_runtime_settings(RuntimeSettings {
                fps: Some(fps),
                speed: Some(out_cfg.renderer.speed),
                volume: Some(out_cfg.renderer.volume),
                muted: Some(muted),
                fill_mode: Some(fill_mode_from_config(out_cfg.renderer.fill_mode)),
            });
            if let Some(json) = out_cfg.renderer.options_json.as_deref() {
                let _ = out.session.set_user_properties_json(json);
            }
        }
    }

    fn tick(&mut self, state: &WeMacosTickState) -> bool {
        if self.startup_error.is_some() || self.ctx.shutdown_requested.load(Ordering::Relaxed) {
            self.exit_reason = RuntimeLoopExit::Stop;
            return false;
        }

        if state.screens_changed != 0 {
            info!("macOS display topology changed; restarting backend");
            self.exit_reason = RuntimeLoopExit::RestartCurrent;
            return false;
        }

        while let Ok(cmd) = self.ctx.control_rx.try_recv() {
            match cmd {
                ControlCommand::Stop => {
                    self.exit_reason = RuntimeLoopExit::Stop;
                    return false;
                }
                ControlCommand::Reload => {
                    self.exit_reason = RuntimeLoopExit::RestartCurrent;
                    return false;
                }
                ControlCommand::Reconfigure => {
                    self.exit_reason = RuntimeLoopExit::Reconfigure;
                    return false;
                }
                ControlCommand::Pause => {
                    self.manual_paused = true;
                    self.publish_status();
                }
                ControlCommand::Resume => {
                    self.manual_paused = false;
                    self.publish_status();
                }
                ControlCommand::Mute => {
                    self.manual_muted = true;
                    for out in &mut self.outputs {
                        let _ = out.session.set_muted(true);
                    }
                }
                ControlCommand::Unmute => {
                    self.manual_muted = false;
                    for (idx, out) in self.outputs.iter_mut().enumerate() {
                        let _ = out.session.set_muted(idx > 0);
                    }
                }
                ControlCommand::LiveUpdate => {
                    self.apply_live_update();
                }
            }
        }

        let global_sleep = state.screen_asleep != 0 || state.session_inactive != 0;
        let interactive = self.ctx.cfg.general.interactive;
        let mut status_dirty = false;

        for (idx, out) in self.outputs.iter_mut().enumerate() {
            let occluded = idx < 64 && ((state.occluded_mask & (1u64 << idx)) != 0);
            let should_pause = self.manual_paused || global_sleep || occluded;
            if should_pause != out.paused {
                out.paused = should_pause;
                status_dirty = true;
                if should_pause {
                    out.session.pause();
                    info!(
                        output = %out.name,
                        manual = self.manual_paused,
                        sleep = global_sleep,
                        occluded = occluded,
                        "paused macOS wallpaper surface"
                    );
                } else {
                    out.session.resume();
                    info!(output = %out.name, "resumed macOS wallpaper surface");
                }
            }
            if out.paused {
                continue;
            }
            if interactive && out.logical_width > 0.0 && out.logical_height > 0.0 {
                let nx = ((state.mouse_x - out.logical_x) / out.logical_width).clamp(0.0, 1.0) as f32;
                let ny = (1.0 - (state.mouse_y - out.logical_y) / out.logical_height)
                    .clamp(0.0, 1.0) as f32;
                if (nx - out.last_mouse_x).abs() > 0.0005 || (ny - out.last_mouse_y).abs() > 0.0005 {
                    out.last_mouse_x = nx;
                    out.last_mouse_y = ny;
                    let _ = out
                        .session
                        .session
                        .send_input_event(InputEvent::PointerMove { x: nx, y: ny });
                }
            }
            if let Err(err) = out.session.tick() {
                warn!(output = %out.name, error = %err, "renderer tick error");
            }
        }
        if status_dirty {
            self.publish_status();
        }
        true
    }

    fn stop_all(&mut self) {
        for out in self.outputs.drain(..) {
            out.session.stop();
        }
    }
}

unsafe extern "C" fn on_start_cb(
    surfaces: *const WeMacosSurfaceInfo,
    count: u32,
    userdata: *mut c_void,
) {
    let state = &mut *(userdata as *mut MacosRunState<'_>);
    let slice = if surfaces.is_null() || count == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(surfaces, count as usize)
    };
    if let Err(err) = state.start_surfaces(slice) {
        state.startup_error = Some(err);
    }
}

unsafe extern "C" fn on_tick_cb(state_ptr: *const WeMacosTickState, userdata: *mut c_void) -> i32 {
    let run_state = &mut *(userdata as *mut MacosRunState<'_>);
    let tick_state = &*state_ptr;
    if run_state.tick(tick_state) {
        1
    } else {
        0
    }
}

unsafe extern "C" fn on_stop_cb(userdata: *mut c_void) {
    let state = &mut *(userdata as *mut MacosRunState<'_>);
    state.stop_all();
}
