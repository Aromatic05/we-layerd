use std::{
    ffi::{c_char, c_void, CStr, CString},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::Instant,
};

use anyhow::{anyhow, Context, Result};
use tracing::{info, warn};
use we_core::{
    config::OutputBinding,
    install_layout::{expand_tilde, resolve_renderer_library},
    wallpaper::{
        scan_workshop_wallpaper_dir, settings::WallpaperFillMode, WallpaperType,
    },
};
use we_renderer::{FillMode, InputEvent, RenderConfig, RuntimeSettings, Source};

use crate::{
    backend::traits::{BackendCapabilities, BackendContext, BackendKind, WallpaperBackend},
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

#[repr(C)]
#[derive(Clone, Copy)]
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
    fn we_macos_window_id(output_idx: u32) -> u32;

    fn we_macos_video_attach(
        output_idx: u32,
        file_path: *const c_char,
        volume: f32,
        muted: u8,
        speed: f32,
        fill_mode: i32,
    ) -> i32;
    fn we_macos_video_update(
        output_idx: u32,
        volume: f32,
        muted: u8,
        speed: f32,
        fill_mode: i32,
    );
    fn we_macos_video_set_paused(output_idx: u32, paused: u8);
    fn we_macos_video_detach(output_idx: u32);

    fn we_macos_web_attach(
        output_idx: u32,
        html_path: *const c_char,
        dir_path: *const c_char,
        initial_props_json: *const c_char,
        muted: u8,
        volume: f32,
    ) -> i32;
    fn we_macos_web_push_audio(output_idx: u32, samples: *const f32, count: u32);
    fn we_macos_web_apply_properties(output_idx: u32, props_json: *const c_char);
    fn we_macos_web_set_paused(output_idx: u32, paused: u8);
    fn we_macos_web_set_audio(output_idx: u32, muted: u8, volume: f32);
    fn we_macos_web_pointer_move(output_idx: u32, x_norm: f64, y_norm: f64);
    fn we_macos_web_detach(output_idx: u32);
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

        let library_path = resolve_renderer_library(&ctx.cfg.renderer.library_path).ok();
        info!(
            library = ?library_path.as_ref().map(|p| p.display().to_string()),
            "starting macOS native wallpaper backend"
        );
        let ignore_occlusion = std::env::var_os("WE_MACOS_IGNORE_OCCLUSION").is_some();

        let mut state = MacosRunState {
            ctx,
            library_path,
            outputs: Vec::new(),
            manual_paused: false,
            ignore_occlusion,
            exit_reason: RuntimeLoopExit::Stop,
            startup_error: None,
        };

        let userdata = (&mut state as *mut MacosRunState<'_>) as *mut c_void;
        // Render at each display's native Retina backing scale (capped at 2.0x in bridge.mm)
        // unless overridden by WE_MACOS_RENDER_SCALE, and pace the tick timer to configured FPS.
        let render_scale = std::env::var("WE_MACOS_RENDER_SCALE")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|&v| v.is_finite() && v > 0.0)
            .unwrap_or(0.0);
        let tick_hz = effective_fps(state.ctx.cfg).clamp(15, 60) as f64;
        unsafe {
            we_macos_app_run(
                render_scale,
                1.0 / tick_hz,
                on_start_cb,
                on_tick_cb,
                on_stop_cb,
                userdata,
            );
        }

        if let Some(err) = state.startup_error.take() {
            return Err(err);
        }
        Ok(state.exit_reason)
    }
}

enum ResolvedSource {
    Scene,
    Video { file_path: PathBuf },
    Web { html_path: PathBuf, dir_path: PathBuf, project_json: Option<PathBuf> },
}

enum OutputPlayer {
    Scene(RendererSession),
    Video { output_idx: u32, volume: f32, speed: f32, fill_mode: i32 },
    Web { output_idx: u32, volume: f32 },
}

struct OutputSession {
    name: String,
    source: String,
    wallpaper_type: WallpaperType,
    logical_x: f64,
    logical_y: f64,
    logical_width: f64,
    logical_height: f64,
    render_width: u32,
    render_height: u32,
    surface: WeMacosSurfaceInfo,
    player: Option<OutputPlayer>,
    playlist: Option<PlaylistRuntime>,
    paused: bool,
    configured_muted: bool,
    applied_muted: bool,
    base_fps: i32,
    applied_fps: i32,
    audio_generation: u64,
    consecutive_tick_errors: u32,
    last_mouse_x: f32,
    last_mouse_y: f32,
}

struct MacosRunState<'a> {
    ctx: BackendContext<'a>,
    library_path: Option<PathBuf>,
    outputs: Vec<OutputSession>,
    manual_paused: bool,
    ignore_occlusion: bool,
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

fn video_fill_mode_code(mode: WallpaperFillMode) -> i32 {
    match mode {
        WallpaperFillMode::Stretch => 0,
        WallpaperFillMode::Fit | WallpaperFillMode::Center => 1,
        WallpaperFillMode::Cover => 2,
    }
}

fn effective_fps(cfg: &Config) -> i32 {
    let configured = cfg.renderer.fps.max(1);
    let capped = cfg.renderer.max_fps.map(|max| configured.min(max.max(1))).unwrap_or(configured);
    capped as i32
}

fn is_video_extension(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).as_deref(),
        Some("mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi")
    )
}

fn is_web_extension(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).as_deref(),
        Some("html" | "htm")
    )
}

fn resolve_macos_source(source_uri: &str) -> (WallpaperType, ResolvedSource) {
    let path = Path::new(source_uri);
    if path.is_dir() {
        if let Ok(Some(entry)) = scan_workshop_wallpaper_dir(path) {
            match entry.ty {
                WallpaperType::Video => {
                    if let Some(file_path) = entry.source_file.filter(|p| p.is_file()) {
                        return (WallpaperType::Video, ResolvedSource::Video { file_path });
                    }
                }
                WallpaperType::Web => {
                    if let Some(html_path) = entry.source_file.filter(|p| p.is_file()) {
                        return (
                            WallpaperType::Web,
                            ResolvedSource::Web {
                                html_path,
                                dir_path: path.to_path_buf(),
                                project_json: Some(entry.project_json),
                            },
                        );
                    }
                }
                _ => return (WallpaperType::Scene, ResolvedSource::Scene),
            }
        }
        return (WallpaperType::Scene, ResolvedSource::Scene);
    }

    if path.is_file() {
        if is_video_extension(path) {
            return (
                WallpaperType::Video,
                ResolvedSource::Video { file_path: path.to_path_buf() },
            );
        }
        if is_web_extension(path) {
            let dir_path = path.parent().unwrap_or_else(|| Path::new("/")).to_path_buf();
            let pj = dir_path.join("project.json");
            return (
                WallpaperType::Web,
                ResolvedSource::Web {
                    html_path: path.to_path_buf(),
                    dir_path,
                    project_json: pj.is_file().then_some(pj),
                },
            );
        }
    }

    (WallpaperType::Scene, ResolvedSource::Scene)
}

fn resolve_effective_config_for_output(
    mut effective: Config,
    output_name: &str,
) -> Result<(Config, String)> {
    if let Some(binding) = effective.outputs.get(output_name) {
        if let (Some(wallpaper_id), Some(source)) =
            (binding.wallpaper_id.as_ref(), binding.source.as_ref())
        {
            let trimmed = source.trim();
            if !trimmed.is_empty() {
                let selection = PlaylistSelection {
                    index: 0,
                    wallpaper_id: wallpaper_id.clone(),
                    source: trimmed.to_string(),
                };
                playlist::apply_selection_to_config(&mut effective, &selection)?;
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
    candidates.push(PathBuf::from("/opt/homebrew/etc/vulkan/icd.d/MoltenVK_icd.json"));
    candidates.push(PathBuf::from("/opt/homebrew/share/vulkan/icd.d/MoltenVK_icd.json"));
    candidates.push(PathBuf::from("/usr/local/etc/vulkan/icd.d/MoltenVK_icd.json"));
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

impl OutputSession {
    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        let Some(player) = &mut self.player else { return };
        match player {
            OutputPlayer::Scene(session) => {
                if paused {
                    session.pause();
                } else {
                    session.resume();
                }
            }
            OutputPlayer::Video { output_idx, .. } => unsafe {
                we_macos_video_set_paused(*output_idx, u8::from(paused));
            },
            OutputPlayer::Web { output_idx, .. } => unsafe {
                we_macos_web_set_paused(*output_idx, u8::from(paused));
            },
        }
    }

    fn set_policy_muted(&mut self, policy_muted: bool) -> Result<()> {
        let muted = self.configured_muted || policy_muted;
        if self.applied_muted == muted {
            return Ok(());
        }
        let Some(player) = &mut self.player else { return Ok(()) };
        match player {
            OutputPlayer::Scene(session) => session.set_muted(muted)?,
            OutputPlayer::Video { output_idx, volume, speed, fill_mode } => unsafe {
                we_macos_video_update(*output_idx, *volume, u8::from(muted), *speed, *fill_mode);
            },
            OutputPlayer::Web { output_idx, volume } => unsafe {
                we_macos_web_set_audio(*output_idx, u8::from(muted), *volume);
            },
        }
        self.applied_muted = muted;
        Ok(())
    }

    fn push_audio(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let Some(player) = &mut self.player else { return };
        match player {
            OutputPlayer::Scene(session) => {
                if session.supports_audio_samples() {
                    let _ = session.push_audio_samples(samples);
                }
            }
            OutputPlayer::Web { output_idx, .. } => unsafe {
                we_macos_web_push_audio(*output_idx, samples.as_ptr(), samples.len() as u32);
            },
            OutputPlayer::Video { .. } => {}
        }
    }

    fn stop(&mut self) {
        let Some(player) = self.player.take() else { return };
        match player {
            OutputPlayer::Scene(session) => session.stop(),
            OutputPlayer::Video { output_idx, .. } => unsafe {
                we_macos_video_detach(output_idx);
            },
            OutputPlayer::Web { output_idx, .. } => unsafe {
                we_macos_web_detach(output_idx);
            },
        }
    }
}

impl<'a> MacosRunState<'a> {
    fn start_surfaces(&mut self, surfaces: &[WeMacosSurfaceInfo]) -> Result<()> {
        if surfaces.is_empty() {
            warn!("no active macOS displays found; waiting in standby for display hotplug");
            self.publish_status();
            return Ok(());
        }
        for (idx, surf) in surfaces.iter().enumerate() {
            let name = unsafe { CStr::from_ptr(surf.name.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            let mut config = self.ctx.cfg.clone();
            let playlist_name = config.outputs.get(&name).and_then(|binding| binding.playlist.clone());
            let runtime = playlist::prepare_output_playlist(
                &name,
                playlist_name.as_deref(),
                &mut config,
                &self.ctx.output_playlist_state,
            )?;
            let mut output = self.start_output(idx, &name, *surf, config)?;
            output.playlist = runtime;
            self.outputs.push(output);
        }
        self.publish_status();
        Ok(())
    }

    fn start_output(
        &self,
        idx: usize,
        name: &str,
        surf: WeMacosSurfaceInfo,
        config: Config,
    ) -> Result<OutputSession> {
        let output_idx = idx as u32;
        let (out_cfg, source_uri) = resolve_effective_config_for_output(config, name)?;
        let (wallpaper_type, resolved) = resolve_macos_source(&source_uri);
        let configured_muted = out_cfg.renderer.muted || idx > 0;
        let muted = configured_muted || self.ctx.host_integrations.snapshot_for_output(name).policy.mute;
        let render_w = out_cfg.renderer.render_width.unwrap_or(surf.render_width).max(2);
        let render_h = out_cfg.renderer.render_height.unwrap_or(surf.render_height).max(2);
        let window_id = unsafe { we_macos_window_id(output_idx) };
        let cache_path = expand_tilde(&out_cfg.renderer.cache_path);
        let assets_uri = expand_tilde(&out_cfg.renderer.assets_path).to_string_lossy().into_owned();

        let player = match resolved {
            ResolvedSource::Video { file_path } => {
                let c_path = CString::new(file_path.to_string_lossy().as_bytes())
                    .context("video path contains NUL byte")?;
                let fill_code = video_fill_mode_code(out_cfg.renderer.fill_mode);
                let rc = unsafe {
                    we_macos_video_attach(
                        output_idx,
                        c_path.as_ptr(),
                        out_cfg.renderer.volume,
                        u8::from(muted),
                        out_cfg.renderer.speed,
                        fill_code,
                    )
                };
                if rc != 0 {
                    return Err(anyhow!(
                        "failed to attach macOS AVFoundation video player for {} (rc={rc})",
                        file_path.display()
                    ));
                }
                info!(
                    output = %name,
                    window_id,
                    kind = "video",
                    file = %file_path.display(),
                    "macOS desktop surface playing"
                );
                OutputPlayer::Video {
                    output_idx,
                    volume: out_cfg.renderer.volume,
                    speed: out_cfg.renderer.speed,
                    fill_mode: fill_code,
                }
            }
            ResolvedSource::Web { html_path, dir_path, project_json } => {
                let c_html = CString::new(html_path.to_string_lossy().as_bytes())
                    .context("web html path contains NUL byte")?;
                let c_dir = CString::new(dir_path.to_string_lossy().as_bytes())
                    .context("web dir path contains NUL byte")?;
                let initial_props = build_web_user_properties_json(
                    project_json.as_deref(),
                    out_cfg.renderer.options_json.as_deref(),
                );
                let c_props = initial_props
                    .as_deref()
                    .and_then(|s| CString::new(s.as_bytes()).ok());
                let rc = unsafe {
                    we_macos_web_attach(
                        output_idx,
                        c_html.as_ptr(),
                        c_dir.as_ptr(),
                        c_props.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                        u8::from(muted),
                        out_cfg.renderer.volume,
                    )
                };
                if rc != 0 {
                    return Err(anyhow!(
                        "failed to attach macOS WKWebView for {} (rc={rc})",
                        html_path.display()
                    ));
                }
                info!(
                    output = %name,
                    window_id,
                    kind = "web",
                    file = %html_path.display(),
                    "macOS desktop surface playing"
                );
                OutputPlayer::Web { output_idx, volume: out_cfg.renderer.volume }
            }
            ResolvedSource::Scene => {
                let fps = effective_fps(&out_cfg);
                let lib_path = self.library_path.as_deref().ok_or_else(|| {
                    anyhow!(
                        "failed to resolve libwallpaper-engine-renderer.dylib for Scene wallpaper"
                    )
                })?;
                let mut session =
                    RendererSession::create(lib_path, Some(&cache_path))
                        .with_context(|| {
                            format!("failed to create renderer session for {name}")
                        })?;
                unsafe {
                    session
                        .set_metal_layer(surf.metal_layer)
                        .with_context(|| format!("failed to bind CAMetalLayer for {name}"))?;
                }
                session.set_source(Source {
                    uri: source_uri.clone(),
                    assets_uri,
                    fps,
                    speed: out_cfg.renderer.speed,
                    volume: out_cfg.renderer.volume,
                    muted,
                    options_json: out_cfg.renderer.options_json.clone(),
                })?;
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
                    window_id,
                    kind = "scene",
                    width = render_w,
                    height = render_h,
                    fps = fps,
                    "macOS desktop surface playing"
                );
                OutputPlayer::Scene(session)
            }
        };

        Ok(OutputSession {
            name: name.to_string(),
            source: source_uri,
            wallpaper_type,
            logical_x: surf.logical_x,
            logical_y: surf.logical_y,
            logical_width: surf.logical_width,
            logical_height: surf.logical_height,
            render_width: render_w,
            render_height: render_h,
            surface: surf,
            player: Some(player),
            playlist: None,
            paused: false,
            configured_muted,
            applied_muted: muted,
            base_fps: effective_fps(&out_cfg),
            applied_fps: effective_fps(&out_cfg),
            audio_generation: 0,
            consecutive_tick_errors: 0,
            last_mouse_x: -1.0,
            last_mouse_y: -1.0,
        })
    }

    fn publish_status(&mut self) {
        let (opt_present, opt_len, opt_valid) = self.ctx.cfg.renderer.options_json_diagnostics();
        for out in &self.outputs {
            let runtime = out.playlist.as_ref();
            (self.ctx.status_sink)(RuntimeStatusSnapshot {
                output_name: out.name.clone(),
                output_source: out.source.clone(),
                output_playlist_active: runtime
                    .and_then(PlaylistRuntime::active_name)
                    .map(str::to_string),
                output_playlist_index: runtime
                    .and_then(PlaylistRuntime::current_selection)
                    .map(|selection| selection.index),
                runtime: RuntimeDiagnostics {
                    wayland_connected: true,
                    audio_integration_supported: matches!(
                        out.wallpaper_type,
                        WallpaperType::Scene | WallpaperType::Web
                    ),
                    options_json: OptionsJsonDiagnostics {
                        present: opt_present,
                        len: opt_len,
                        valid: opt_valid,
                    },
                    ..RuntimeDiagnostics::default()
                },
                presentation: PresentationStatus {
                    configured: out.player.is_some(),
                    logical_width: out.logical_width.round() as u32,
                    logical_height: out.logical_height.round() as u32,
                    render_width: out.render_width,
                    render_height: out.render_height,
                    output_mode_width: out.render_width,
                    output_mode_height: out.render_height,
                    paused: out.paused,
                    scale_mode: self.ctx.cfg.general.scale_mode,
                    ..PresentationStatus::default()
                },
                frame_stats: FrameStats::default(),
                ..RuntimeStatusSnapshot::default()
            });
        }
    }

    fn switch_playlist_output(
        &mut self,
        idx: usize,
        config: Config,
        runtime: PlaylistRuntime,
    ) -> Result<()> {
        let out = &mut self.outputs[idx];
        let paused = out.paused;
        let name = out.name.clone();
        let surface = out.surface;
        let mut previous_config = self.ctx.cfg.clone();
        if let Some(selection) = out.playlist.as_ref().and_then(PlaylistRuntime::current_selection) {
            playlist::apply_selection_to_config(&mut previous_config, &selection)?;
        }
        let previous_runtime = out.playlist.take();
        out.stop();
        match self.start_output(idx, &name, surface, config) {
            Ok(mut output) => {
                output.playlist = Some(runtime);
                if paused {
                    output.set_paused(true);
                }
                self.ctx.output_playlist_state.save(
                    &name,
                    output.playlist.as_ref().and_then(PlaylistRuntime::snapshot),
                );
                self.outputs[idx] = output;
                Ok(())
            }
            Err(error) => {
                match self.start_output(idx, &name, surface, previous_config) {
                    Ok(mut output) => {
                        output.playlist = previous_runtime;
                        if paused {
                            output.set_paused(true);
                        }
                        self.outputs[idx] = output;
                    }
                    Err(restore_error) => {
                        warn!(output = %name, %restore_error, "failed to restore previous wallpaper");
                        self.outputs[idx].playlist = previous_runtime;
                    }
                }
                Err(error)
            }
        }
    }

    fn handle_playlist_request(
        &mut self,
        request: &OutputPlaylistRequest,
    ) -> Result<Option<OutputBinding>> {
        let idx = self.outputs.iter().position(|out| out.name == request.output)
            .with_context(|| format!("output '{}' is not active", request.output))?;
        let mut config = self.ctx.cfg.clone();
        let now = Instant::now();
        if let OutputPlaylistAction::Play(name) = &request.action {
            let mut runtime = PlaylistRuntime::new(config.playlists.clone(), playlist::random_seed());
            playlist::apply_output_playlist_action(
                &mut runtime,
                &mut config,
                &request.action,
                now,
                playlist::playlist_item_is_available,
            )?;
            return Ok(Some(OutputBinding::playlist(name.clone())));
        }

        let mut runtime = self.outputs[idx].playlist.clone()
            .with_context(|| format!("output '{}' is not bound to a playlist", request.output))?;
        let binding = playlist::apply_output_playlist_action(
            &mut runtime,
            &mut config,
            &request.action,
            now,
            playlist::playlist_item_is_available,
        )?;
        if binding.is_none() {
            let result = self.switch_playlist_output(idx, config, runtime);
            self.publish_status();
            result?;
        }
        Ok(binding)
    }

    fn advance_due_playlists(&mut self, now: Instant) {
        let mut changed = false;
        for idx in 0..self.outputs.len() {
            let out = &mut self.outputs[idx];
            let Some(runtime) = out.playlist.as_mut() else { continue };
            if !runtime.is_due(now) {
                continue;
            }
            let mut next = runtime.clone();
            let Some(selection) = next.due_selection(now, playlist::playlist_item_is_available) else {
                *runtime = next;
                continue;
            };
            let mut config = self.ctx.cfg.clone();
            let result = playlist::apply_selection_to_config(&mut config, &selection)
                .and_then(|()| self.switch_playlist_output(idx, config, next));
            if let Err(error) = result {
                let out = &mut self.outputs[idx];
                out.playlist.as_mut().expect("active playlist").pause(now);
                warn!(output = %out.name, %error, "failed to advance playlist");
            }
            changed = true;
        }
        if changed {
            self.publish_status();
        }
    }

    fn apply_live_update(&mut self) {
        let Ok(desired) = self.ctx.desired_cfg.lock().map(|g| g.clone()) else {
            return;
        };
        for (idx, out) in self.outputs.iter_mut().enumerate() {
            let mut config = desired.clone();
            if let Some(selection) = out.playlist.as_ref().and_then(PlaylistRuntime::current_selection) {
                if let Err(error) = playlist::apply_selection_to_config(&mut config, &selection) {
                    warn!(output = %out.name, %error, "failed to apply playlist settings");
                    continue;
                }
            }
            let Ok((out_cfg, _)) = resolve_effective_config_for_output(config, &out.name) else {
                continue;
            };
            let fps = effective_fps(&out_cfg);
            out.base_fps = fps;
            out.applied_fps = fps;
            out.configured_muted = out_cfg.renderer.muted || idx > 0;
            let Some(player) = &mut out.player else { continue };
            match player {
                OutputPlayer::Scene(session) => {
                    if let Err(err) = session.apply_runtime_settings(RuntimeSettings {
                        fps: Some(fps),
                        speed: Some(out_cfg.renderer.speed),
                        volume: Some(out_cfg.renderer.volume),
                        muted: None,
                        fill_mode: Some(fill_mode_from_config(out_cfg.renderer.fill_mode)),
                    }) {
                        warn!(output = %out.name, error = %err, "failed to apply live scene runtime settings");
                    }
                    if let Some(props) =
                        extract_scene_user_properties_json(out_cfg.renderer.options_json.as_deref())
                    {
                        if let Err(err) = session.set_user_properties_json(&props) {
                            warn!(output = %out.name, error = %err, "failed to apply live scene user properties");
                        }
                    }
                }
                OutputPlayer::Video { output_idx, volume, speed, fill_mode } => {
                    *volume = out_cfg.renderer.volume;
                    *speed = out_cfg.renderer.speed;
                    *fill_mode = video_fill_mode_code(out_cfg.renderer.fill_mode);
                    unsafe {
                        we_macos_video_update(
                            *output_idx,
                            *volume,
                            u8::from(out.applied_muted),
                            *speed,
                            *fill_mode,
                        );
                    }
                }
                OutputPlayer::Web { output_idx, volume } => {
                    *volume = out_cfg.renderer.volume;
                    unsafe {
                        we_macos_web_set_audio(*output_idx, u8::from(out.applied_muted), *volume);
                    }
                    if let Some(props) =
                        build_web_user_properties_json(None, out_cfg.renderer.options_json.as_deref())
                    {
                        if let Ok(c_props) = CString::new(props.as_bytes()) {
                            unsafe {
                                we_macos_web_apply_properties(*output_idx, c_props.as_ptr());
                            }
                        }
                    }
                }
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
                    for out in &mut self.outputs {
                        if let Some(runtime) = &mut out.playlist {
                            runtime.pause(Instant::now());
                        }
                    }
                }
                ControlCommand::Resume => {
                    self.manual_paused = false;
                    for out in &mut self.outputs {
                        if let Some(runtime) = &mut out.playlist {
                            runtime.resume(Instant::now());
                        }
                    }
                }
                ControlCommand::Mute | ControlCommand::Unmute => {}
                ControlCommand::LiveUpdate => {
                    self.apply_live_update();
                }
            }
        }

        if let Some(receiver) = self.ctx.output_playlist_rx {
            while let Ok(request) = receiver.try_recv() {
                let result = self.handle_playlist_request(&request).map_err(|error| error.to_string());
                let reconfigure = matches!(&result, Ok(Some(_)));
                let _ = request.reply.send(result);
                if reconfigure {
                    // IPC will persist the binding and send Reconfigure.
                    return true;
                }
            }
        }
        self.advance_due_playlists(Instant::now());

        let global_sleep = state.screen_asleep != 0 || state.session_inactive != 0;
        let interactive = self.ctx.cfg.general.interactive;
        let now = Instant::now();
        let mut status_dirty = false;
        let mut needs_device_recovery = false;

        for (idx, out) in self.outputs.iter_mut().enumerate() {
            let snapshot = self.ctx.host_integrations.snapshot_for_output(&out.name);
            if let Err(error) = out.set_policy_muted(snapshot.policy.mute) {
                warn!(output = %out.name, %error, "failed to apply mute state");
            }
            let occluded = !self.ignore_occlusion
                && idx < 64
                && ((state.occluded_mask & (1u64 << idx)) != 0);
            let should_pause =
                self.manual_paused || global_sleep || occluded || snapshot.policy.pause;
            if let Some(runtime) = out.playlist.as_mut() {
                runtime.set_auto_paused(should_pause, now);
            }
            if should_pause != out.paused {
                status_dirty = true;
                out.set_paused(should_pause);
                if should_pause {
                    info!(
                        output = %out.name,
                        manual = self.manual_paused,
                        sleep = global_sleep,
                        occluded = occluded,
                        policy = snapshot.policy.pause,
                        "paused macOS wallpaper surface"
                    );
                } else {
                    info!(output = %out.name, "resumed macOS wallpaper surface");
                }
            }
            if out.paused {
                continue;
            }

            let target_fps = snapshot
                .fps_limit
                .map(|cap| out.base_fps.min(cap.max(1) as i32))
                .unwrap_or(out.base_fps);
            if out.applied_fps != target_fps {
                out.applied_fps = target_fps;
                if let Some(OutputPlayer::Scene(session)) = &mut out.player {
                    let _ = session.apply_runtime_settings(RuntimeSettings {
                        fps: Some(target_fps),
                        ..RuntimeSettings::default()
                    });
                }
            }

            if self.ctx.cfg.integrations.audio_spectrum
                && snapshot.audio_generation != out.audio_generation
            {
                out.audio_generation = snapshot.audio_generation;
                out.push_audio(&snapshot.audio);
            }

            if interactive && out.logical_width > 0.0 && out.logical_height > 0.0 {
                let in_bounds = state.mouse_x >= out.logical_x
                    && state.mouse_x < out.logical_x + out.logical_width
                    && state.mouse_y >= out.logical_y
                    && state.mouse_y < out.logical_y + out.logical_height;
                if in_bounds {
                    let nx =
                        ((state.mouse_x - out.logical_x) / out.logical_width).clamp(0.0, 1.0) as f32;
                    let ny = (1.0 - (state.mouse_y - out.logical_y) / out.logical_height)
                        .clamp(0.0, 1.0) as f32;
                    if (nx - out.last_mouse_x).abs() > 0.0005
                        || (ny - out.last_mouse_y).abs() > 0.0005
                    {
                        out.last_mouse_x = nx;
                        out.last_mouse_y = ny;
                        match &mut out.player {
                            Some(OutputPlayer::Scene(session)) => {
                                let _ = session
                                    .session
                                    .send_input_event(InputEvent::PointerMove { x: nx, y: ny });
                            }
                            Some(OutputPlayer::Web { output_idx, .. }) => unsafe {
                                we_macos_web_pointer_move(*output_idx, nx as f64, ny as f64);
                            },
                            Some(OutputPlayer::Video { .. }) | None => {}
                        }
                    }
                }
            }
            if let Some(OutputPlayer::Scene(session)) = &mut out.player {
                match session.tick() {
                    Ok(()) => out.consecutive_tick_errors = 0,
                    Err(err) => {
                        out.consecutive_tick_errors = out.consecutive_tick_errors.saturating_add(1);
                        warn!(
                            output = %out.name,
                            consecutive = out.consecutive_tick_errors,
                            error = %err,
                            "renderer tick error"
                        );
                        if out.consecutive_tick_errors >= 3 {
                            needs_device_recovery = true;
                        }
                    }
                }
            }
        }
        if needs_device_recovery {
            warn!("consecutive renderer tick failures; restarting macOS backend");
            self.exit_reason = RuntimeLoopExit::RestartCurrent;
            return false;
        }
        if status_dirty {
            self.publish_status();
        }
        true
    }

    fn stop_all(&mut self) {
        for mut out in self.outputs.drain(..) {
            out.stop();
        }
    }
}

unsafe extern "C" fn on_start_cb(
    surfaces: *const WeMacosSurfaceInfo,
    count: u32,
    userdata: *mut c_void,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let state = &mut *(userdata as *mut MacosRunState<'_>);
        let slice = if surfaces.is_null() || count == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(surfaces, count as usize)
        };
        if let Err(err) = state.start_surfaces(slice) {
            state.startup_error = Some(err);
        }
    }));
}

unsafe extern "C" fn on_tick_cb(state_ptr: *const WeMacosTickState, userdata: *mut c_void) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let run_state = &mut *(userdata as *mut MacosRunState<'_>);
        let tick_state = &*state_ptr;
        i32::from(run_state.tick(tick_state))
    }))
    .unwrap_or(0)
}

unsafe extern "C" fn on_stop_cb(userdata: *mut c_void) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let state = &mut *(userdata as *mut MacosRunState<'_>);
        state.stop_all();
    }));
}
