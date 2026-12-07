use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{bail, Context, Result};
use tracing::{info, warn};
use we_core::{
    config::{MultiOutputMode, OutputBinding},
    install_layout::expand_tilde,
    wallpaper::{settings::WallpaperFillMode, wallpaper_type_from_source, WallpaperType},
};

use crate::{
    backend::{
        gnome::{dbus as gnome_dbus, window_bridge},
        layer_shell::{
            event_loop::{self, SharedProducerConfig},
            shared_frame::SharedFrameHub,
        },
        traits::BackendContext,
        wayland_common::{
            outputs::{self, OutputLayout, SpanRegion},
            surface_role::SurfaceRole,
        },
    },
    config::Config,
    ipc::{ControlCommand, OutputPlaylistAction, OutputPlaylistRequest, RuntimeLoopExit},
    runtime::{
        playlist::{
            self, AdvanceDirection, OutputPlaylistStateStore, PlaylistRuntime, PlaylistSelection,
        },
        status::RuntimeStatusSnapshot,
    },
};

static WORKER_INSTANCE_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static GNOME_WINDOW_REGISTRATION_SEQUENCE: AtomicU32 = AtomicU32::new(1);

/// How each per-output worker presents its renderer surface.
#[derive(Debug, Clone)]
pub(crate) enum WorkerSurface {
    /// A wlr layer-shell background surface bound to the output.
    LayerShell,
    /// A GNOME XDG toplevel registered with the we-layerd Shell extension,
    /// which pins it to the output's monitor and clones it into the background.
    GnomeWindow { bus_name: String },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SharedWorkerRole {
    Independent,
    SharedProducer { span_region: Option<SpanRegion>, forced_render_size: Option<(u32, u32)> },
    SharedFollower { span_region: Option<SpanRegion> },
}

#[derive(Debug, Clone)]
pub(crate) struct OutputSpec {
    pub(crate) output_name: String,
    pub(crate) config: Config,
    pub(crate) binding: OutputBinding,
    pub(crate) role: SharedWorkerRole,
    pub(crate) fingerprint: String,
}

impl OutputSpec {
    pub(crate) fn playlist_name(&self) -> Option<&str> {
        self.binding.playlist.as_deref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OutputAction {
    Start(String),
    Restart(String),
    Stop(String),
}

#[cfg(test)]
pub(crate) fn build_output_specs(
    base: &Config,
    discovered_outputs: &[String],
) -> Result<BTreeMap<String, OutputSpec>> {
    let mut specs = BTreeMap::new();
    for output_name in sorted_outputs(discovered_outputs) {
        if let Some(spec) = build_output_spec(base, output_name)? {
            specs.insert(output_name.clone(), spec);
        }
    }
    assign_audio_ownership(&mut specs);
    Ok(specs)
}

fn build_output_specs_with_errors(
    base: &Config,
    discovered_outputs: &[String],
) -> (BTreeMap<String, OutputSpec>, BTreeMap<String, String>) {
    let mut specs = BTreeMap::new();
    let mut errors = BTreeMap::new();
    for output_name in sorted_outputs(discovered_outputs) {
        match build_output_spec(base, output_name) {
            Ok(Some(spec)) => {
                specs.insert(output_name.clone(), spec);
            }
            Ok(None) => {}
            Err(error) => {
                errors.insert(output_name.clone(), error.to_string());
            }
        }
    }
    assign_audio_ownership(&mut specs);
    (specs, errors)
}

/// Every worker builds its own renderer session, and an unmuted session opens its own playback
/// device, so N outputs played the scene audio N times. Only one output may own audio and the
/// rest are suppressed. A per-wallpaper mute still applies on top.
///
/// Ownership goes to the first unmuted output in sorted order, not simply the first output: a
/// muted profile on the first display would otherwise leave every other display silent while the
/// owner plays nothing. Ownership lives in the spec so a change of owner restarts that worker,
/// which is the only path this runtime has for changing a configured mute.
///
/// `shortcut: a playlist binding's mute is only known once its first wallpaper is applied, so a
/// muted playlist still wins ownership. Re-run this when the playlist advances.`
fn assign_audio_ownership(specs: &mut BTreeMap<String, OutputSpec>) {
    let owner = specs
        .iter()
        .find(|(_, spec)| !spec.config.renderer.muted)
        .or_else(|| specs.iter().next())
        .map(|(name, _)| name.clone());
    for (name, spec) in specs.iter_mut() {
        let suppress = owner.as_deref() != Some(name.as_str());
        if spec.config.renderer.suppress_audio == suppress {
            continue;
        }
        spec.config.renderer.suppress_audio = suppress;
        match fingerprint_output_config(&spec.config, &spec.binding) {
            Ok(fingerprint) => spec.fingerprint = fingerprint,
            Err(error) => warn!(output = %name, %error, "failed to fingerprint audio ownership"),
        }
    }
}

/// Discovery order follows Wayland global registration, which changes when monitors are
/// replugged. Sorting keeps the audio owner stable for a given set of outputs.
fn sorted_outputs(discovered_outputs: &[String]) -> Vec<&String> {
    let mut discovered = discovered_outputs.iter().collect::<Vec<_>>();
    discovered.sort();
    discovered
}

fn build_output_spec(base: &Config, output_name: &str) -> Result<Option<OutputSpec>> {
    let binding = base.outputs.get(output_name).cloned().unwrap_or_default();
    if binding == OutputBinding::default() && base.renderer.source.trim().is_empty() {
        return Ok(None);
    }
    validate_binding(output_name, &binding)?;
    if let Some(playlist_name) = binding.playlist.as_deref() {
        if !base.playlists.definitions.contains_key(playlist_name) {
            bail!("output '{output_name}' references missing playlist '{playlist_name}'");
        }
    }
    let mut config = base.clone();

    if let (Some(wallpaper_id), Some(source)) =
        (binding.wallpaper_id.as_ref(), binding.source.as_ref())
    {
        playlist::apply_selection_to_config(
            &mut config,
            &PlaylistSelection {
                index: 0,
                wallpaper_id: wallpaper_id.clone(),
                source: source.clone(),
            },
        )?;
    }

    // Default: no audio. `assign_audio_ownership` promotes one output afterwards, because the
    // per-wallpaper mute that decides the owner is only known once the profile is applied.
    config.renderer.suppress_audio = true;

    // The worker owns playlist progression. The global playlist marker must not make two
    // output workers accidentally share one cursor.
    config.playlists.active = binding.playlist.clone();
    let fingerprint = fingerprint_output_config(&config, &binding)?;
    Ok(Some(OutputSpec {
        output_name: output_name.to_string(),
        config,
        binding,
        role: SharedWorkerRole::Independent,
        fingerprint,
    }))
}

fn build_shared_output_specs(
    base: &Config,
    layouts: &[OutputLayout],
) -> Result<BTreeMap<String, OutputSpec>> {
    let mut sorted_layouts = layouts.to_vec();
    sorted_layouts.sort_by(|a, b| a.name.cmp(&b.name));
    if sorted_layouts.is_empty() {
        return Ok(BTreeMap::new());
    }

    let primary_name = sorted_layouts[0].name.clone();
    let mut shared_config = base.clone();
    if shared_config.renderer.source.trim().is_empty() {
        if let Some(binding) = base
            .outputs
            .get(&primary_name)
            .or_else(|| base.outputs.values().next())
            .filter(|b| b.wallpaper_id.is_some() && b.source.is_some())
        {
            if let (Some(id), Some(source)) = (&binding.wallpaper_id, &binding.source) {
                playlist::apply_selection_to_config(
                    &mut shared_config,
                    &PlaylistSelection {
                        index: 0,
                        wallpaper_id: id.clone(),
                        source: source.clone(),
                    },
                )?;
            }
        }
    }
    if shared_config.renderer.source.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    shared_config.playlists.active = None;

    let (forced_render_size, span_regions) = match base.general.multi_output_mode {
        MultiOutputMode::Span => {
            let canvas = outputs::compute_span_canvas(&sorted_layouts);
            let size = canvas.as_ref().map(|c| (c.render_width, c.render_height));
            let regions = canvas.map(|c| c.regions).unwrap_or_default();
            (size, regions)
        }
        MultiOutputMode::Clone => {
            (outputs::compute_clone_render_size(&sorted_layouts), BTreeMap::new())
        }
        MultiOutputMode::Independent => (None, BTreeMap::new()),
    };

    let mut specs = BTreeMap::new();
    for (idx, layout) in sorted_layouts.into_iter().enumerate() {
        let span_region = span_regions.get(&layout.name).copied();
        let (role, mut cfg, role_tag) = if idx == 0 {
            let mut producer_cfg = shared_config.clone();
            producer_cfg.renderer.suppress_audio = false;
            (
                SharedWorkerRole::SharedProducer { span_region, forced_render_size },
                producer_cfg,
                format!("producer:{:?}:{:?}", forced_render_size, span_region),
            )
        } else {
            let mut follower_cfg = shared_config.clone();
            follower_cfg.renderer.suppress_audio = true;
            (
                SharedWorkerRole::SharedFollower { span_region },
                follower_cfg,
                format!("follower:{:?}:{:?}", forced_render_size, span_region),
            )
        };
        let binding = OutputBinding::default();
        let fingerprint = if idx == 0 {
            let base_fp = fingerprint_output_config(&cfg, &binding)?;
            format!("{role_tag}\n{base_fp}")
        } else {
            // Follower only needs to restart if its role, canvas/crop, or interactive/scale settings change.
            cfg.renderer.fps = 60;
            cfg.renderer.speed = 1.0;
            cfg.renderer.volume = 1.0;
            cfg.renderer.muted = true;
            format!(
                "{role_tag}\ninteractive={}\ninput_mode={:?}\nscale_mode={:?}\nprefer_dmabuf={}",
                cfg.general.interactive,
                cfg.general.input_mode,
                cfg.general.scale_mode,
                cfg.renderer.prefer_dmabuf,
            )
        };
        specs.insert(
            layout.name.clone(),
            OutputSpec { output_name: layout.name, config: cfg, binding, role, fingerprint },
        );
    }
    Ok(specs)
}

fn fingerprint_output_config(config: &Config, binding: &OutputBinding) -> Result<String> {
    let mut effective = config.clone();
    effective.outputs.clear();
    effective.profiles = Default::default();
    effective.gnome = Default::default();
    effective.hooks = Default::default();
    effective.integrations = Default::default();
    effective.rules = Default::default();
    // Dynamic policies are evaluated outside the renderer worker; changing them should
    // never restart a healthy output or reset its playlist cursor.
    effective.adaptive = Default::default();
    effective.scenes = Default::default();
    // `suppress_audio` is not serialized, but a worker that loses or gains audio must restart,
    // so fold it into the mute the renderer session sees.
    effective.renderer.muted |= effective.renderer.suppress_audio;

    if let Some(playlist_name) = binding.playlist.as_deref() {
        // This worker's source comes from its own playlist cursor. A daemon-wide fallback/global
        // playlist source change must not restart the independent output worker.
        effective.renderer.source.clear();
        effective.playlists.definitions.retain(|name, _| name == playlist_name);
        let wallpaper_ids = effective
            .playlists
            .definitions
            .get(playlist_name)
            .map(|playlist| {
                playlist
                    .items
                    .iter()
                    .map(|item| item.wallpaper_id.as_str())
                    .collect::<std::collections::BTreeSet<_>>()
            })
            .unwrap_or_default();
        effective
            .wallpapers
            .retain(|wallpaper_id, _| wallpaper_ids.contains(wallpaper_id.as_str()));
    } else {
        effective.playlists = Default::default();
        effective.wallpapers.clear();
    }

    toml::to_string(&effective).context("failed to fingerprint effective output config")
}

pub(crate) fn reconcile_workers(
    current: &BTreeMap<String, String>,
    desired: &BTreeMap<String, OutputSpec>,
) -> Vec<OutputAction> {
    let mut actions = Vec::new();
    for output in current.keys() {
        if !desired.contains_key(output) {
            actions.push(OutputAction::Stop(output.clone()));
        }
    }
    for (output, spec) in desired {
        match current.get(output) {
            None => actions.push(OutputAction::Start(output.clone())),
            Some(fingerprint) if fingerprint != &spec.fingerprint => {
                actions.push(OutputAction::Restart(output.clone()))
            }
            Some(_) => {}
        }
    }
    actions
}

fn validate_binding(output_name: &str, binding: &OutputBinding) -> Result<()> {
    if binding.is_ambiguous() {
        bail!("output '{output_name}' cannot bind a wallpaper and playlist at the same time");
    }
    if binding.playlist.is_none() && binding.wallpaper_id.is_some() != binding.source.is_some() {
        bail!("output '{output_name}' wallpaper binding requires both wallpaper_id and source");
    }
    Ok(())
}

struct OutputWorker {
    instance_id: u64,
    role: SharedWorkerRole,
    fingerprint: String,
    control_tx: mpsc::Sender<ControlCommand>,
    desired_cfg: Arc<Mutex<Config>>,
    playlist_runtime: Arc<Mutex<Option<PlaylistRuntime>>>,
    pending_status: Arc<Mutex<Option<RuntimeStatusSnapshot>>>,
    stop_scheduler: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    scheduler_handle: Option<thread::JoinHandle<()>>,
    retry_at: Option<Instant>,
}

impl OutputWorker {
    fn flush_status(&self, sink: &mut dyn FnMut(RuntimeStatusSnapshot)) {
        let snapshot = self.pending_status.lock().unwrap().take();
        if let Some(snapshot) = snapshot {
            sink(snapshot);
        }
    }
}

#[derive(Debug, Clone)]
struct FailedStartRetry {
    fingerprint: String,
    retry_at: Instant,
}

impl Drop for OutputWorker {
    fn drop(&mut self) {
        self.stop_scheduler.store(true, Ordering::Relaxed);
        if let Some(handle) = self.scheduler_handle.take() {
            let _ = handle.join();
        }
        let _ = self.control_tx.send(ControlCommand::Stop);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct WorkerExit {
    output: String,
    instance_id: u64,
    error: Option<String>,
}

pub(crate) fn run(ctx: BackendContext<'_>) -> Result<RuntimeLoopExit> {
    run_with_surface(ctx, WorkerSurface::LayerShell)
}

pub(crate) fn run_with_surface(
    mut ctx: BackendContext<'_>,
    surface: WorkerSurface,
) -> Result<RuntimeLoopExit> {
    let (worker_event_tx, worker_event_rx) = mpsc::channel::<WorkerExit>();
    let output_playlist_rx = ctx.output_playlist_rx.take();
    let mut workers = BTreeMap::<String, OutputWorker>::new();
    let mut failed_start_retries = BTreeMap::<String, FailedStartRetry>::new();
    let shared_hub = SharedFrameHub::default();
    let mut last_discovery = Instant::now() - Duration::from_secs(2);

    reconcile_live_workers(
        &mut ctx,
        &mut workers,
        &mut failed_start_retries,
        &shared_hub,
        &worker_event_tx,
        &surface,
    )?;

    loop {
        if ctx.shutdown_requested.load(Ordering::Relaxed) {
            stop_all_workers(&mut workers);
            return Ok(RuntimeLoopExit::Stop);
        }

        while let Ok(command) = ctx.control_rx.try_recv() {
            match command {
                ControlCommand::Stop => {
                    stop_all_workers(&mut workers);
                    return Ok(RuntimeLoopExit::Stop);
                }
                ControlCommand::Pause | ControlCommand::Resume => {
                    let now = Instant::now();
                    for worker in workers.values_mut() {
                        if let Ok(mut runtime) = worker.playlist_runtime.lock() {
                            if let Some(runtime) = runtime.as_mut() {
                                match command {
                                    ControlCommand::Pause => runtime.pause(now),
                                    ControlCommand::Resume => runtime.resume(now),
                                    _ => unreachable!(),
                                }
                            }
                        }
                        let _ = worker.control_tx.send(command);
                    }
                }
                ControlCommand::Reload => {
                    stop_all_workers(&mut workers);
                    failed_start_retries.clear();
                    reconcile_live_workers(
                        &mut ctx,
                        &mut workers,
                        &mut failed_start_retries,
                        &shared_hub,
                        &worker_event_tx,
                        &surface,
                    )?;
                }
                ControlCommand::Reconfigure => {
                    reconcile_live_workers(
                        &mut ctx,
                        &mut workers,
                        &mut failed_start_retries,
                        &shared_hub,
                        &worker_event_tx,
                        &surface,
                    )?;
                }
                // Handled globally in the IPC layer; nothing to forward here.
                ControlCommand::Mute | ControlCommand::Unmute | ControlCommand::LiveUpdate => {}
            }
        }

        if let Some(output_playlist_rx) = output_playlist_rx {
            while let Ok(request) = output_playlist_rx.try_recv() {
                if output_playlist_action_requires_reconcile(&request.action) {
                    if let Err(error) = reconcile_live_workers(
                        &mut ctx,
                        &mut workers,
                        &mut failed_start_retries,
                        &shared_hub,
                        &worker_event_tx,
                        &surface,
                    ) {
                        let _ = request.reply.send(Err(error.to_string()));
                        continue;
                    }
                }
                let result = handle_output_playlist_request(
                    &request,
                    &mut workers,
                    &ctx.output_playlist_state,
                );
                let _ = request.reply.send(result.map_err(|error| error.to_string()));
            }
        }

        for worker in workers.values() {
            worker.flush_status(ctx.status_sink);
        }

        while let Ok(WorkerExit { output, instance_id, error }) = worker_event_rx.try_recv() {
            let current_instance =
                workers.get(&output).is_some_and(|worker| worker.instance_id == instance_id);
            if !current_instance {
                continue;
            }
            let error = error.unwrap_or_else(|| "output runtime exited unexpectedly".to_string());
            warn!(
                output = %output,
                error = %error,
                "output runtime failed without stopping other outputs"
            );
            let mut snapshot = RuntimeStatusSnapshot {
                output_name: output.clone(),
                ..RuntimeStatusSnapshot::default()
            };
            if let Some(worker) = workers.get_mut(&output) {
                worker.flush_status(ctx.status_sink);
                if let Ok(config) = worker.desired_cfg.lock() {
                    snapshot.output_source = config.renderer.source.clone();
                }
                if let Ok(runtime) = worker.playlist_runtime.lock() {
                    if let Some(runtime) = runtime.as_ref() {
                        snapshot.output_playlist_active = runtime.active_name().map(str::to_string);
                        snapshot.output_playlist_index =
                            runtime.current_selection().map(|selection| selection.index);
                    }
                }
                worker.handle.take();
                worker.retry_at = Some(Instant::now() + Duration::from_secs(3));
            }
            snapshot.frame_stats.last_error = Some(error);
            (ctx.status_sink)(snapshot);
        }

        if last_discovery.elapsed() >= Duration::from_secs(1) {
            last_discovery = Instant::now();
            if let Err(error) = reconcile_live_workers(
                &mut ctx,
                &mut workers,
                &mut failed_start_retries,
                &shared_hub,
                &worker_event_tx,
                &surface,
            ) {
                warn!(%error, "failed to reconcile layer-shell outputs; keeping existing workers");
            }
        }

        thread::sleep(Duration::from_millis(25));
    }
}

fn reconcile_live_workers(
    ctx: &mut BackendContext<'_>,
    workers: &mut BTreeMap<String, OutputWorker>,
    failed_start_retries: &mut BTreeMap<String, FailedStartRetry>,
    shared_hub: &SharedFrameHub,
    worker_event_tx: &mpsc::Sender<WorkerExit>,
    surface: &WorkerSurface,
) -> Result<()> {
    let desired_config = ctx
        .desired_cfg
        .lock()
        .map_err(|_| anyhow::anyhow!("desired config lock poisoned"))?
        .clone();
    let (desired, spec_errors) = if matches!(surface, WorkerSurface::LayerShell)
        && desired_config.general.multi_output_mode != MultiOutputMode::Independent
    {
        let layouts = outputs::list_output_layouts()?;
        if layouts.len() >= 2 {
            match build_shared_output_specs(&desired_config, &layouts) {
                Ok(specs) => (specs, BTreeMap::new()),
                Err(error) => {
                    warn!(%error, "shared multi-output mode setup failed; falling back to independent mode");
                    let names: Vec<String> = layouts.into_iter().map(|l| l.name).collect();
                    build_output_specs_with_errors(&desired_config, &names)
                }
            }
        } else {
            let names: Vec<String> = layouts.into_iter().map(|l| l.name).collect();
            build_output_specs_with_errors(&desired_config, &names)
        }
    } else {
        let discovered = outputs::list_output_names()?;
        build_output_specs_with_errors(&desired_config, &discovered)
    };
    let now = Instant::now();
    failed_start_retries.retain(|output, _| desired.contains_key(output));
    let mut current = workers
        .iter()
        .filter(|(_, worker)| {
            worker.handle.is_some() || !failed_worker_retry_due(worker.retry_at, now)
        })
        .map(|(name, worker)| (name.clone(), worker.fingerprint.clone()))
        .collect::<BTreeMap<_, _>>();
    apply_start_retry_backoff(&mut current, &desired, failed_start_retries, now);

    for action in reconcile_workers(&current, &desired) {
        match action {
            OutputAction::Stop(output) => {
                failed_start_retries.remove(&output);
                stop_worker(workers, &output);
                (ctx.status_sink)(RuntimeStatusSnapshot::removed_output(output));
            }
            OutputAction::Restart(output) => {
                if let Some(spec) = desired.get(&output).cloned() {
                    if workers
                        .get_mut(&output)
                        .is_some_and(|worker| reconfigure_worker_in_place(worker, &spec))
                    {
                        failed_start_retries.remove(&output);
                        continue;
                    }

                    stop_worker(workers, &output);
                    let failed_fingerprint = spec.fingerprint.clone();
                    match spawn_worker(
                        spec,
                        ctx.shutdown_requested.clone(),
                        ctx.host_integrations.clone(),
                        ctx.output_playlist_state.clone(),
                        shared_hub.clone(),
                        worker_event_tx.clone(),
                        surface.clone(),
                    ) {
                        Ok(worker) => {
                            failed_start_retries.remove(&output);
                            workers.insert(output, worker);
                        }
                        Err(error) => {
                            failed_start_retries.insert(
                                output.clone(),
                                FailedStartRetry {
                                    fingerprint: failed_fingerprint,
                                    retry_at: Instant::now() + Duration::from_secs(3),
                                },
                            );
                            report_output_error(ctx, &output, error.to_string());
                        }
                    }
                }
            }
            OutputAction::Start(output) => {
                if let Some(spec) = desired.get(&output).cloned() {
                    let failed_fingerprint = spec.fingerprint.clone();
                    match spawn_worker(
                        spec,
                        ctx.shutdown_requested.clone(),
                        ctx.host_integrations.clone(),
                        ctx.output_playlist_state.clone(),
                        shared_hub.clone(),
                        worker_event_tx.clone(),
                        surface.clone(),
                    ) {
                        Ok(worker) => {
                            failed_start_retries.remove(&output);
                            workers.insert(output, worker);
                        }
                        Err(error) => {
                            if let Some(worker) = workers.get_mut(&output) {
                                worker.retry_at = Some(Instant::now() + Duration::from_secs(3));
                            } else {
                                failed_start_retries.insert(
                                    output.clone(),
                                    FailedStartRetry {
                                        fingerprint: failed_fingerprint,
                                        retry_at: Instant::now() + Duration::from_secs(3),
                                    },
                                );
                            }
                            report_output_error(ctx, &output, error.to_string());
                        }
                    }
                }
            }
        }
    }
    for (output, error) in spec_errors {
        report_output_error(ctx, &output, error);
    }
    Ok(())
}

fn reconfigure_worker_in_place(worker: &mut OutputWorker, spec: &OutputSpec) -> bool {
    if worker.handle.is_none()
        || worker.scheduler_handle.is_some()
        || spec.playlist_name().is_some()
        || matches!(spec.role, SharedWorkerRole::SharedFollower { .. })
    {
        return false;
    }

    let Ok(mut config) = worker.desired_cfg.lock() else {
        return false;
    };
    let same_role = worker.role == spec.role;
    if !same_role {
        return false;
    }
    let command = if can_live_update_config(&config, &spec.config) {
        ControlCommand::LiveUpdate
    } else {
        ControlCommand::Reconfigure
    };
    *config = spec.config.clone();
    drop(config);

    if worker.control_tx.send(command).is_err() {
        return false;
    }
    worker.fingerprint = spec.fingerprint.clone();
    true
}

fn can_live_update_config(current: &Config, next: &Config) -> bool {
    if current.renderer.source.trim().is_empty() || current.renderer.source != next.renderer.source
    {
        return false;
    }
    let wallpaper_type = wallpaper_type_from_source(&expand_tilde(&next.renderer.source))
        .unwrap_or(WallpaperType::Unknown);
    can_live_update_for_type(current, next, wallpaper_type)
}

fn can_live_update_for_type(
    current: &Config,
    next: &Config,
    wallpaper_type: WallpaperType,
) -> bool {
    if current.renderer.source.trim().is_empty() || current.renderer.source != next.renderer.source
    {
        return false;
    }
    let Ok(left) = live_update_base_fingerprint(current, wallpaper_type) else {
        return false;
    };
    let Ok(right) = live_update_base_fingerprint(next, wallpaper_type) else {
        return false;
    };
    left == right
}

fn live_update_base_fingerprint(config: &Config, wallpaper_type: WallpaperType) -> Result<String> {
    let mut base = config.clone();
    base.outputs.clear();
    base.profiles = Default::default();
    base.gnome = Default::default();
    base.hooks = Default::default();
    base.integrations = Default::default();
    base.rules = Default::default();
    base.adaptive = Default::default();
    base.scenes = Default::default();
    base.playlists = Default::default();
    base.wallpapers.clear();

    base.renderer.fps = 60;
    base.renderer.max_fps = None;
    base.renderer.volume = 1.0;
    base.renderer.muted = false;
    base.renderer.suppress_audio = false;
    if wallpaper_type != WallpaperType::Web {
        base.renderer.speed = 1.0;
    }
    if wallpaper_type == WallpaperType::Scene {
        base.renderer.fill_mode = WallpaperFillMode::Cover;
        base.renderer.options_json =
            strip_scene_user_properties(base.renderer.options_json.as_deref());
    }
    toml::to_string(&base).context("failed to fingerprint live-update baseline")
}

fn strip_scene_user_properties(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let mut value: serde_json::Value = serde_json::from_str(raw).ok()?;
    if let Some(scene) = value.get_mut("scene").and_then(serde_json::Value::as_object_mut) {
        scene.remove("userProperties");
    }
    serde_json::to_string(&value).ok()
}

fn report_output_error(ctx: &mut BackendContext<'_>, output: &str, error: String) {
    warn!(output = %output, error = %error, "output runtime failed without stopping other outputs");
    let mut snapshot = RuntimeStatusSnapshot {
        output_name: output.to_string(),
        ..RuntimeStatusSnapshot::default()
    };
    snapshot.frame_stats.last_error = Some(error);
    (ctx.status_sink)(snapshot);
}

fn spawn_worker(
    spec: OutputSpec,
    shutdown_requested: Arc<AtomicBool>,
    host_integrations: crate::runtime::integrations::HostIntegrations,
    output_playlist_state: OutputPlaylistStateStore,
    shared_hub: SharedFrameHub,
    worker_event_tx: mpsc::Sender<WorkerExit>,
    surface: WorkerSurface,
) -> Result<OutputWorker> {
    let output_name = spec.output_name.clone();
    let instance_id = WORKER_INSTANCE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let worker_role = spec.role.clone();
    let mut initial_config = spec.config.clone();
    let playlist_runtime =
        prepare_output_playlist(&spec, &mut initial_config, &output_playlist_state)?;
    let playlist_runtime = Arc::new(Mutex::new(playlist_runtime));
    let desired_cfg = Arc::new(Mutex::new(initial_config));
    let (control_tx, control_rx) = mpsc::channel::<ControlCommand>();
    let stop_scheduler = Arc::new(AtomicBool::new(false));
    let pending_status = Arc::new(Mutex::new(None));

    let worker_pending_status = pending_status.clone();
    let worker_desired_cfg = desired_cfg.clone();
    let worker_playlist_runtime = playlist_runtime.clone();
    let worker_stop_scheduler = stop_scheduler.clone();
    let worker_shutdown = shutdown_requested.clone();
    let worker_host_integrations = host_integrations.clone();
    let worker_playlist_state = output_playlist_state.clone();
    let worker_shared_hub = shared_hub;
    let thread_role = worker_role.clone();
    let worker_output = output_name.clone();
    let handle = thread::Builder::new()
        .name(format!("we-layerd-output-{output_name}"))
        .spawn(move || {
            info!(output = %worker_output, "starting output runtime worker");
            let gnome_window_title = window_bridge::output_window_title(&worker_output);
            // Keep the extension registration alive for the whole worker so the
            // window keeps its monitor pin across in-place renderer restarts.
            let _gnome_registration = match &surface {
                WorkerSurface::LayerShell => None,
                WorkerSurface::GnomeWindow { bus_name } => {
                    match gnome_dbus::register_output_window(
                        bus_name,
                        GNOME_WINDOW_REGISTRATION_SEQUENCE.fetch_add(1, Ordering::Relaxed),
                        std::process::id(),
                        &gnome_window_title,
                        window_bridge::RENDERER_APP_ID,
                        &worker_output,
                    ) {
                        Ok(registration) => Some(registration),
                        Err(error) => {
                            worker_stop_scheduler.store(true, Ordering::Relaxed);
                            let _ = worker_event_tx.send(WorkerExit {
                                output: worker_output,
                                instance_id,
                                error: Some(error.to_string()),
                            });
                            return;
                        }
                    }
                }
            };
            let result = loop {
                if worker_shutdown.load(Ordering::Relaxed) {
                    break Ok(RuntimeLoopExit::Stop);
                }
                let config = match worker_desired_cfg.lock() {
                    Ok(config) => config.clone(),
                    Err(_) => break Err(anyhow::anyhow!("output desired config lock poisoned")),
                };
                let status_source = config.renderer.source.clone();
                let status_playlist_runtime = worker_playlist_runtime.clone();
                let mut sink = |mut snapshot: RuntimeStatusSnapshot| {
                    snapshot.output_source = status_source.clone();
                    if let Ok(runtime) = status_playlist_runtime.lock() {
                        if let Some(runtime) = runtime.as_ref() {
                            snapshot.output_playlist_active =
                                runtime.active_name().map(str::to_string);
                            snapshot.output_playlist_index =
                                runtime.current_selection().map(|selection| selection.index);
                        }
                    }
                    *worker_pending_status.lock().unwrap() = Some(snapshot);
                };
                let worker_context = BackendContext {
                    cfg: &config,
                    desired_cfg: worker_desired_cfg.clone(),
                    shutdown_requested: worker_shutdown.clone(),
                    host_integrations: worker_host_integrations.clone(),
                    control_rx: &control_rx,
                    output_playlist_rx: None,
                    output_playlist_state: worker_playlist_state.clone(),
                    status_sink: &mut sink,
                };
                let run_result = match (&surface, &thread_role) {
                    (WorkerSurface::LayerShell, SharedWorkerRole::Independent) => {
                        event_loop::run_output(worker_context, &worker_output)
                    }
                    (
                        WorkerSurface::LayerShell,
                        SharedWorkerRole::SharedProducer { span_region, forced_render_size },
                    ) => event_loop::run_output_with_shared(
                        worker_context,
                        &worker_output,
                        SurfaceRole::LayerShell,
                        Some(SharedProducerConfig {
                            hub: worker_shared_hub.clone(),
                            span_region: *span_region,
                            forced_render_size: *forced_render_size,
                        }),
                    ),
                    (
                        WorkerSurface::LayerShell,
                        SharedWorkerRole::SharedFollower { span_region },
                    ) => match worker_shared_hub.register_follower(&worker_output) {
                        Ok(receiver) => event_loop::run_follower_output(
                            worker_context,
                            &worker_output,
                            receiver,
                            *span_region,
                        ),
                        Err(error) => Err(error),
                    },
                    (WorkerSurface::GnomeWindow { .. }, _) => event_loop::run_output_with_role(
                        worker_context,
                        &worker_output,
                        SurfaceRole::XdgToplevel {
                            title: &gnome_window_title,
                            app_id: window_bridge::RENDERER_APP_ID,
                            fullscreen: false,
                        },
                    ),
                };
                match run_result {
                    Ok(RuntimeLoopExit::RestartCurrent | RuntimeLoopExit::Reconfigure) => continue,
                    Ok(RuntimeLoopExit::Stop) => break Ok(RuntimeLoopExit::Stop),
                    Err(error) => break Err(error),
                }
            };
            worker_stop_scheduler.store(true, Ordering::Relaxed);
            let error = result.err().map(|error| error.to_string());
            let _ = worker_event_tx.send(WorkerExit { output: worker_output, instance_id, error });
        })
        .context("failed to spawn output runtime worker")?;

    let scheduler_handle = if spec.playlist_name().is_some() {
        match spawn_playlist_scheduler(
            output_name.clone(),
            playlist_runtime.clone(),
            desired_cfg.clone(),
            control_tx.clone(),
            output_playlist_state,
            stop_scheduler.clone(),
            shutdown_requested.clone(),
        ) {
            Ok(handle) => Some(handle),
            Err(error) => {
                stop_scheduler.store(true, Ordering::Relaxed);
                let _ = control_tx.send(ControlCommand::Stop);
                let _ = handle.join();
                return Err(error);
            }
        }
    } else {
        None
    };

    Ok(OutputWorker {
        instance_id,
        role: worker_role,
        fingerprint: spec.fingerprint,
        control_tx,
        desired_cfg,
        playlist_runtime,
        pending_status,
        stop_scheduler,
        handle: Some(handle),
        scheduler_handle,
        retry_at: None,
    })
}

fn failed_worker_retry_due(retry_at: Option<Instant>, now: Instant) -> bool {
    retry_at.is_some_and(|deadline| deadline <= now)
}

fn apply_start_retry_backoff(
    current: &mut BTreeMap<String, String>,
    desired: &BTreeMap<String, OutputSpec>,
    retry_at: &BTreeMap<String, FailedStartRetry>,
    now: Instant,
) {
    for (output, retry) in retry_at {
        if retry.retry_at <= now {
            continue;
        }
        if let Some(spec) = desired.get(output) {
            if spec.fingerprint == retry.fingerprint {
                current.insert(output.clone(), spec.fingerprint.clone());
            }
        }
    }
}

fn output_playlist_action_requires_reconcile(action: &OutputPlaylistAction) -> bool {
    matches!(action, OutputPlaylistAction::Play(_))
}

fn prepare_output_playlist(
    spec: &OutputSpec,
    config: &mut Config,
    state_store: &OutputPlaylistStateStore,
) -> Result<Option<PlaylistRuntime>> {
    let Some(playlist_name) = spec.playlist_name() else {
        config.playlists.active = None;
        state_store.save(&spec.output_name, None);
        return Ok(None);
    };
    if !config.playlists.definitions.contains_key(playlist_name) {
        bail!("output '{}' references missing playlist '{playlist_name}'", spec.output_name);
    }
    config.playlists.active = Some(playlist_name.to_string());
    let now = Instant::now();
    let mut runtime = match state_store.snapshot_for(&spec.output_name, playlist_name) {
        Some(snapshot) => PlaylistRuntime::restore(config.playlists.clone(), snapshot, now),
        None => PlaylistRuntime::new(config.playlists.clone(), playlist::random_seed()),
    };
    let selection = runtime
        .ensure_started(now)
        .filter(playlist_selection_is_available)
        .or_else(|| runtime.advance(AdvanceDirection::Next, now, playlist_item_is_available))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "output '{}' playlist '{playlist_name}' has no playable wallpaper",
                spec.output_name
            )
        })?;
    playlist::apply_selection_to_config(config, &selection)?;
    state_store.save(&spec.output_name, runtime.snapshot());
    Ok(Some(runtime))
}

fn spawn_playlist_scheduler(
    output_name: String,
    runtime: Arc<Mutex<Option<PlaylistRuntime>>>,
    desired_cfg: Arc<Mutex<Config>>,
    control_tx: mpsc::Sender<ControlCommand>,
    state_store: OutputPlaylistStateStore,
    stop: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
) -> Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name(format!("we-layerd-playlist-{output_name}"))
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) && !shutdown.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(50));
                if stop.load(Ordering::Relaxed) || shutdown.load(Ordering::Relaxed) {
                    break;
                }
                let advanced = match runtime
                    .lock()
                    .map_err(|_| anyhow::anyhow!("output playlist runtime lock poisoned"))
                    .and_then(|mut runtime_guard| {
                        let Some(runtime) = runtime_guard.as_mut() else {
                            return Ok(false);
                        };
                        let Some(selection) =
                            runtime.due_selection(Instant::now(), playlist_item_is_available)
                        else {
                            return Ok(false);
                        };
                        desired_cfg
                            .lock()
                            .map_err(|_| anyhow::anyhow!("output desired config lock poisoned"))
                            .and_then(|mut config| {
                                playlist::apply_selection_to_config(&mut config, &selection)
                            })?;
                        state_store.save(&output_name, runtime.snapshot());
                        Ok(true)
                    }) {
                    Ok(advanced) => advanced,
                    Err(error) => {
                        warn!(output = %output_name, %error, "failed to advance output playlist");
                        continue;
                    }
                };
                if !advanced {
                    continue;
                }
                if control_tx.send(ControlCommand::Reconfigure).is_err() {
                    break;
                }
            }
        })
        .context("failed to spawn output playlist scheduler")
}

fn handle_output_playlist_request(
    request: &OutputPlaylistRequest,
    workers: &mut BTreeMap<String, OutputWorker>,
    state_store: &OutputPlaylistStateStore,
) -> Result<Option<OutputBinding>> {
    let worker = workers
        .get_mut(&request.output)
        .ok_or_else(|| anyhow::anyhow!("output '{}' has no running worker", request.output))?;
    let mut runtime_guard = worker
        .playlist_runtime
        .lock()
        .map_err(|_| anyhow::anyhow!("output playlist runtime lock poisoned"))?;
    let runtime = runtime_guard
        .as_mut()
        .ok_or_else(|| anyhow::anyhow!("output '{}' is not bound to a playlist", request.output))?;
    let mut config = worker
        .desired_cfg
        .lock()
        .map_err(|_| anyhow::anyhow!("output desired config lock poisoned"))?;
    let persisted_binding = apply_output_playlist_action(
        runtime,
        &mut config,
        &request.action,
        Instant::now(),
        playlist_item_is_available,
    )?;
    if matches!(&request.action, OutputPlaylistAction::Stop) {
        state_store.save(&request.output, None);
    } else {
        state_store.save(&request.output, runtime.snapshot());
    }
    drop(config);
    drop(runtime_guard);

    if !matches!(&request.action, OutputPlaylistAction::Stop) {
        worker.control_tx.send(ControlCommand::Reconfigure).with_context(|| {
            format!("output '{}' runtime is not accepting commands", request.output)
        })?;
    }
    Ok(persisted_binding)
}

fn apply_output_playlist_action<F>(
    runtime: &mut PlaylistRuntime,
    config: &mut Config,
    action: &OutputPlaylistAction,
    now: Instant,
    playable: F,
) -> Result<Option<OutputBinding>>
where
    F: Fn(&we_core::playlist::PlaylistItem) -> bool + Copy,
{
    let selection = match action {
        OutputPlaylistAction::Play(name) => {
            let first = runtime.play(name, now).map_err(anyhow::Error::msg)?;
            let first_is_playable = config
                .playlists
                .definitions
                .get(name)
                .and_then(|playlist| playlist.items.get(first.index))
                .is_some_and(playable);
            if first_is_playable {
                Some(first)
            } else {
                runtime.advance(AdvanceDirection::Next, now, playable)
            }
        }
        OutputPlaylistAction::Next => runtime.advance(AdvanceDirection::Next, now, playable),
        OutputPlaylistAction::Previous => {
            runtime.advance(AdvanceDirection::Previous, now, playable)
        }
        OutputPlaylistAction::Stop => {
            let selection = runtime
                .current_selection()
                .ok_or_else(|| anyhow::anyhow!("playlist has no current wallpaper to preserve"))?;
            return Ok(Some(OutputBinding::wallpaper(selection.wallpaper_id, selection.source)));
        }
    };

    let selection = selection.ok_or_else(|| anyhow::anyhow!("playlist has no playable item"))?;
    config.playlists.active = runtime.active_name().map(str::to_string);
    playlist::apply_selection_to_config(config, &selection)?;
    Ok(None)
}

fn playlist_selection_is_available(selection: &PlaylistSelection) -> bool {
    Path::new(&selection.source).join("project.json").is_file()
}

fn playlist_item_is_available(item: &we_core::playlist::PlaylistItem) -> bool {
    Path::new(&item.source).join("project.json").is_file()
}

fn stop_worker(workers: &mut BTreeMap<String, OutputWorker>, output: &str) {
    let _ = workers.remove(output);
}

fn stop_all_workers(workers: &mut BTreeMap<String, OutputWorker>) {
    let outputs = workers.keys().cloned().collect::<Vec<_>>();
    for output in outputs {
        stop_worker(workers, &output);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{atomic::AtomicBool, mpsc, Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use crate::config::Config;
    use crate::ipc::{ControlCommand, OutputPlaylistAction};
    use crate::runtime::playlist::PlaylistRuntime;
    use crate::runtime::status::RuntimeStatusSnapshot;
    use we_core::{
        config::OutputBinding,
        playlist::{Playlist, PlaylistConfig, PlaylistItem},
        wallpaper::settings::WallpaperSettings,
    };

    use super::{
        apply_output_playlist_action, apply_start_retry_backoff, build_output_specs,
        build_output_specs_with_errors, output_playlist_action_requires_reconcile,
        reconcile_workers, reconfigure_worker_in_place, FailedStartRetry, OutputAction,
        OutputWorker,
    };

    #[test]
    fn status_callback_can_publish() {
        let (control_tx, _control_rx) = mpsc::channel();
        let worker = OutputWorker {
            instance_id: 1,
            role: super::SharedWorkerRole::Independent,
            fingerprint: String::new(),
            control_tx,
            desired_cfg: Arc::new(Mutex::new(Config::default())),
            playlist_runtime: Arc::new(Mutex::new(None)),
            pending_status: Arc::new(Mutex::new(Some(RuntimeStatusSnapshot::default()))),
            stop_scheduler: Arc::new(AtomicBool::new(false)),
            handle: None,
            scheduler_handle: None,
            retry_at: None,
        };

        let mut delivered = 0;
        worker.flush_status(&mut |_| {
            delivered += 1;
            let mut pending = worker.pending_status.try_lock().expect("status lock released");
            let mut snapshot = RuntimeStatusSnapshot::default();
            snapshot.frame_stats.presented = 42;
            *pending = Some(snapshot);
        });
        worker.flush_status(&mut |snapshot| {
            delivered += 1;
            assert_eq!(snapshot.frame_stats.presented, 42);
        });
        worker.flush_status(&mut |_| panic!("status delivered twice"));
        assert_eq!(delivered, 2);
    }

    #[test]
    fn discovered_outputs_get_independent_workers_with_stable_names() {
        let mut config = Config::default();
        config.renderer.source = "/wallpapers/fallback".to_string();
        let specs = build_output_specs(&config, &["DP-1".to_string(), "HDMI-A-1".to_string()])
            .expect("output specs");

        assert_eq!(specs.keys().cloned().collect::<Vec<_>>(), vec!["DP-1", "HDMI-A-1"]);
        assert_eq!(specs["DP-1"].output_name, "DP-1");
        assert_eq!(specs["HDMI-A-1"].output_name, "HDMI-A-1");
    }

    #[test]
    fn only_one_output_plays_scene_audio() {
        let mut config = Config::default();
        config.renderer.source = "/wallpapers/fallback".to_string();
        let specs = build_output_specs(&config, &["DP-1".to_string(), "HDMI-A-1".to_string()])
            .expect("output specs");

        let owners = specs.values().filter(|spec| !spec.config.renderer.suppress_audio).count();
        assert_eq!(owners, 1);
        // Discovery order must not decide which output owns audio.
        let reordered = build_output_specs(&config, &["HDMI-A-1".to_string(), "DP-1".to_string()])
            .expect("reordered specs");
        for (name, spec) in &specs {
            assert_eq!(
                spec.config.renderer.suppress_audio, reordered[name].config.renderer.suppress_audio,
                "{name}"
            );
        }
    }

    #[test]
    fn audio_suppression_survives_a_wallpaper_profile_rewrite() {
        // A playlist advance re-applies the wallpaper profile, which overwrites `muted`.
        let mut config = Config::default();
        config.renderer.source = "/wallpapers/fallback".to_string();
        config
            .wallpapers
            .insert("loud".to_string(), WallpaperSettings { muted: false, ..Default::default() });
        config.renderer.suppress_audio = true;

        crate::runtime::playlist::apply_selection_to_config(
            &mut config,
            &crate::runtime::playlist::PlaylistSelection {
                index: 0,
                wallpaper_id: "loud".to_string(),
                source: "/wallpapers/loud".to_string(),
            },
        )
        .expect("apply selection");

        assert!(!config.renderer.muted);
        assert!(config.renderer.suppress_audio);
    }

    #[test]
    fn per_wallpaper_mute_still_applies_to_the_audio_owner() {
        let mut config = Config::default();
        config.renderer.source = "/wallpapers/fallback".to_string();
        config
            .wallpapers
            .insert("silent".to_string(), WallpaperSettings { muted: true, ..Default::default() });
        config
            .outputs
            .insert("DP-1".to_string(), OutputBinding::wallpaper("silent", "/wallpapers/silent"));

        let specs = build_output_specs(&config, &["DP-1".to_string()]).expect("output specs");
        assert!(!specs["DP-1"].config.renderer.suppress_audio);
        assert!(specs["DP-1"].config.renderer.muted);
    }

    #[test]
    fn a_muted_first_output_hands_audio_to_the_next_one() {
        let mut config = Config::default();
        config.renderer.source = "/wallpapers/fallback".to_string();
        config
            .wallpapers
            .insert("silent".to_string(), WallpaperSettings { muted: true, ..Default::default() });
        config
            .wallpapers
            .insert("loud".to_string(), WallpaperSettings { muted: false, ..Default::default() });
        config
            .outputs
            .insert("DP-1".to_string(), OutputBinding::wallpaper("silent", "/wallpapers/silent"));
        config
            .outputs
            .insert("HDMI-A-1".to_string(), OutputBinding::wallpaper("loud", "/wallpapers/loud"));

        let specs = build_output_specs(&config, &["DP-1".to_string(), "HDMI-A-1".to_string()])
            .expect("output specs");

        // DP-1 sorts first but plays nothing, so suppressing HDMI-A-1 would leave both silent.
        assert!(specs["DP-1"].config.renderer.suppress_audio);
        assert!(!specs["HDMI-A-1"].config.renderer.suppress_audio);
    }

    #[test]
    fn every_output_silent_keeps_one_owner_for_a_later_unmute() {
        let mut config = Config::default();
        config.renderer.source = "/wallpapers/fallback".to_string();
        config.renderer.muted = true;

        let specs = build_output_specs(&config, &["DP-1".to_string(), "HDMI-A-1".to_string()])
            .expect("output specs");

        let owners = specs.values().filter(|spec| !spec.config.renderer.suppress_audio).count();
        assert_eq!(owners, 1);
    }

    #[test]
    fn output_only_config_skips_unbound_displays_when_global_source_is_empty() {
        let mut config = Config::default();
        config.renderer.source.clear();
        config
            .outputs
            .insert("DP-1".to_string(), OutputBinding::wallpaper("alpha", "/wallpapers/alpha"));

        let specs = build_output_specs(&config, &["DP-1".to_string(), "HDMI-A-1".to_string()])
            .expect("output specs");

        assert_eq!(specs.keys().cloned().collect::<Vec<_>>(), vec!["DP-1"]);
        assert_eq!(specs["DP-1"].config.renderer.source, "/wallpapers/alpha");
    }

    #[test]
    fn changing_one_output_restarts_only_that_worker() {
        let mut config = Config::default();
        config
            .outputs
            .insert("DP-1".to_string(), OutputBinding::wallpaper("alpha", "/wallpapers/alpha"));
        config
            .outputs
            .insert("HDMI-A-1".to_string(), OutputBinding::wallpaper("beta", "/wallpapers/beta"));
        let discovered = ["DP-1".to_string(), "HDMI-A-1".to_string()];
        let initial = build_output_specs(&config, &discovered).expect("initial specs");
        let current = initial
            .iter()
            .map(|(name, spec)| (name.clone(), spec.fingerprint.clone()))
            .collect::<BTreeMap<_, _>>();

        config
            .outputs
            .insert("DP-1".to_string(), OutputBinding::wallpaper("gamma", "/wallpapers/gamma"));
        let next = build_output_specs(&config, &discovered).expect("next specs");
        assert_eq!(
            reconcile_workers(&current, &next),
            vec![OutputAction::Restart("DP-1".to_string())]
        );
    }

    #[test]
    fn wallpaper_change_reconfigures_existing_worker_thread() {
        let mut initial_config = Config::default();
        initial_config.renderer.source = "/wallpapers/alpha".to_string();
        let initial = build_output_specs(&initial_config, &["DP-1".to_string()])
            .expect("initial specs")
            .remove("DP-1")
            .expect("initial DP-1 spec");

        let (control_tx, control_rx) = mpsc::channel();
        let mut worker = OutputWorker {
            instance_id: 1,
            role: super::SharedWorkerRole::Independent,
            fingerprint: initial.fingerprint,
            control_tx,
            desired_cfg: Arc::new(Mutex::new(initial.config)),
            playlist_runtime: Arc::new(Mutex::new(None)),
            pending_status: Arc::new(Mutex::new(None)),
            stop_scheduler: Arc::new(AtomicBool::new(false)),
            handle: Some(thread::spawn(|| {})),
            scheduler_handle: None,
            retry_at: None,
        };

        let mut next_config = Config::default();
        next_config.renderer.source = "/wallpapers/beta".to_string();
        let next = build_output_specs(&next_config, &["DP-1".to_string()])
            .expect("next specs")
            .remove("DP-1")
            .expect("next DP-1 spec");

        assert!(reconfigure_worker_in_place(&mut worker, &next));
        assert_eq!(worker.fingerprint, next.fingerprint);
        assert_eq!(
            worker.desired_cfg.lock().expect("desired config").renderer.source,
            "/wallpapers/beta"
        );
        assert!(matches!(
            control_rx.recv_timeout(Duration::from_millis(100)),
            Ok(ControlCommand::Reconfigure)
        ));
    }

    #[test]
    fn playlist_change_requires_worker_replacement() {
        let mut config = Config::default();
        config.renderer.source = "/wallpapers/alpha".to_string();
        let initial = build_output_specs(&config, &["DP-1".to_string()])
            .expect("initial specs")
            .remove("DP-1")
            .expect("initial DP-1 spec");

        let (control_tx, _control_rx) = mpsc::channel();
        let mut worker = OutputWorker {
            instance_id: 1,
            role: super::SharedWorkerRole::Independent,
            fingerprint: initial.fingerprint,
            control_tx,
            desired_cfg: Arc::new(Mutex::new(initial.config)),
            playlist_runtime: Arc::new(Mutex::new(None)),
            pending_status: Arc::new(Mutex::new(None)),
            stop_scheduler: Arc::new(AtomicBool::new(false)),
            handle: Some(thread::spawn(|| {})),
            scheduler_handle: None,
            retry_at: None,
        };

        config.playlists.definitions.insert("Focus".to_string(), Playlist::default());
        config.outputs.insert("DP-1".to_string(), OutputBinding::playlist("Focus"));
        let playlist_spec = build_output_specs(&config, &["DP-1".to_string()])
            .expect("playlist specs")
            .remove("DP-1")
            .expect("playlist DP-1 spec");

        assert!(!reconfigure_worker_in_place(&mut worker, &playlist_spec));
    }

    #[test]
    fn hotplug_stops_removed_output_and_starts_only_the_new_output() {
        let mut config = Config::default();
        config.renderer.source = "/wallpapers/fallback".to_string();
        let initial = build_output_specs(&config, &["DP-1".to_string(), "HDMI-A-1".to_string()])
            .expect("initial specs");
        let current = initial
            .iter()
            .map(|(name, spec)| (name.clone(), spec.fingerprint.clone()))
            .collect::<BTreeMap<_, _>>();
        let next = build_output_specs(&config, &["HDMI-A-1".to_string(), "eDP-1".to_string()])
            .expect("next specs");

        // HDMI-A-1 inherits audio ownership from the removed DP-1, so it restarts too.
        assert_eq!(
            reconcile_workers(&current, &next),
            vec![
                OutputAction::Stop("DP-1".to_string()),
                OutputAction::Restart("HDMI-A-1".to_string()),
                OutputAction::Start("eDP-1".to_string()),
            ]
        );
    }

    #[test]
    fn different_playlist_bindings_create_independent_playback_specs() {
        let mut config = Config::default();
        config.playlists.definitions.insert("Focus".to_string(), Playlist::default());
        config.playlists.definitions.insert("Ambient".to_string(), Playlist::default());
        config.outputs.insert("DP-1".to_string(), OutputBinding::playlist("Focus"));
        config.outputs.insert("HDMI-A-1".to_string(), OutputBinding::playlist("Ambient"));

        let specs = build_output_specs(&config, &["DP-1".to_string(), "HDMI-A-1".to_string()])
            .expect("output specs");

        assert_eq!(specs["DP-1"].playlist_name(), Some("Focus"));
        assert_eq!(specs["HDMI-A-1"].playlist_name(), Some("Ambient"));
        assert_eq!(specs["DP-1"].output_name, "DP-1");
        assert_eq!(specs["HDMI-A-1"].output_name, "HDMI-A-1");
    }

    #[test]
    fn output_playlist_fingerprint_ignores_global_fallback_source_changes() {
        let mut config = Config::default();
        config.renderer.source = "/wallpapers/global-a".to_string();
        config.playlists.definitions.insert(
            "Focus".to_string(),
            Playlist {
                items: vec![PlaylistItem {
                    wallpaper_id: "one".to_string(),
                    source: "/wallpapers/one".to_string(),
                    duration_ms: None,
                }],
                ..Playlist::default()
            },
        );
        config.outputs.insert("DP-1".to_string(), OutputBinding::playlist("Focus"));
        let first = build_output_specs(&config, &["DP-1".to_string()]).expect("first specs");

        config.renderer.source = "/wallpapers/global-b".to_string();
        let second = build_output_specs(&config, &["DP-1".to_string()]).expect("second specs");

        assert_eq!(first["DP-1"].fingerprint, second["DP-1"].fingerprint);
    }

    #[test]
    fn host_integration_and_rule_changes_do_not_restart_output_workers() {
        let mut config = Config::default();
        config.renderer.source = "/wallpapers/global".to_string();
        let first = build_output_specs(&config, &["DP-1".to_string()]).expect("first specs");

        config.integrations.media = false;
        config.integrations.audio_spectrum = true;
        config.integrations.audio_source = "custom.monitor".to_string();
        config.rules.focused = we_core::config::RuntimeRuleAction::Mute;
        config.rules.fullscreen = we_core::config::RuntimeRuleAction::Pause;
        config.adaptive.on_battery_fps = Some(24);
        config.scenes.rules.push(we_core::config::SceneRule {
            profile: "Desk".to_string(),
            start: None,
            end: None,
            days: vec![],
            power: None,
            appearance: None,
            outputs: vec![],
        });
        let second = build_output_specs(&config, &["DP-1".to_string()]).expect("second specs");

        assert_eq!(first["DP-1"].fingerprint, second["DP-1"].fingerprint);
    }

    #[test]
    fn ambiguous_output_binding_is_rejected() {
        let mut config = Config::default();
        config.outputs.insert(
            "DP-1".to_string(),
            OutputBinding {
                wallpaper_id: Some("alpha".to_string()),
                source: Some("/wallpapers/alpha".to_string()),
                playlist: Some("Focus".to_string()),
            },
        );

        assert!(build_output_specs(&config, &["DP-1".to_string()]).is_err());
    }

    #[test]
    fn invalid_output_binding_does_not_remove_valid_output_spec() {
        let mut config = Config::default();
        config
            .outputs
            .insert("DP-1".to_string(), OutputBinding::wallpaper("alpha", "/wallpapers/alpha"));
        config.outputs.insert(
            "HDMI-A-1".to_string(),
            OutputBinding {
                wallpaper_id: Some("beta".to_string()),
                source: Some("/wallpapers/beta".to_string()),
                playlist: Some("Focus".to_string()),
            },
        );

        let (specs, errors) =
            build_output_specs_with_errors(&config, &["DP-1".to_string(), "HDMI-A-1".to_string()]);

        assert!(specs.contains_key("DP-1"));
        assert!(!specs.contains_key("HDMI-A-1"));
        assert!(errors.contains_key("HDMI-A-1"));
    }

    #[test]
    fn synchronous_spawn_failures_are_suppressed_until_backoff_deadline() {
        let now = Instant::now();
        let mut config = Config::default();
        config.renderer.source = "/wallpapers/fallback".to_string();
        let desired = build_output_specs(&config, &["DP-1".to_string()]).expect("output specs");
        let retries = BTreeMap::from([(
            "DP-1".to_string(),
            FailedStartRetry {
                fingerprint: desired["DP-1"].fingerprint.clone(),
                retry_at: now + Duration::from_secs(3),
            },
        )]);

        let mut before_deadline = BTreeMap::new();
        apply_start_retry_backoff(&mut before_deadline, &desired, &retries, now);
        assert!(reconcile_workers(&before_deadline, &desired).is_empty());

        let mut at_deadline = BTreeMap::new();
        apply_start_retry_backoff(
            &mut at_deadline,
            &desired,
            &retries,
            now + Duration::from_secs(3),
        );
        assert_eq!(
            reconcile_workers(&at_deadline, &desired),
            vec![OutputAction::Start("DP-1".to_string())]
        );

        config.renderer.source = "/wallpapers/fixed".to_string();
        let changed =
            build_output_specs(&config, &["DP-1".to_string()]).expect("changed output specs");
        let mut after_config_change = BTreeMap::new();
        apply_start_retry_backoff(&mut after_config_change, &changed, &retries, now);
        assert_eq!(
            reconcile_workers(&after_config_change, &changed),
            vec![OutputAction::Start("DP-1".to_string())]
        );
    }

    #[test]
    fn output_playlist_play_reconciles_binding_before_worker_control() {
        assert!(output_playlist_action_requires_reconcile(&OutputPlaylistAction::Play(
            "Focus".to_string()
        )));
        assert!(!output_playlist_action_requires_reconcile(&OutputPlaylistAction::Next));
        assert!(!output_playlist_action_requires_reconcile(&OutputPlaylistAction::Stop));
    }

    #[test]
    fn output_playlist_action_advances_or_stops_only_its_runtime_config() {
        let mut playlists =
            PlaylistConfig { active: Some("Focus".to_string()), ..PlaylistConfig::default() };
        playlists.definitions.insert(
            "Focus".to_string(),
            Playlist {
                items: vec![
                    PlaylistItem {
                        wallpaper_id: "one".to_string(),
                        source: "/wallpapers/one".to_string(),
                        duration_ms: None,
                    },
                    PlaylistItem {
                        wallpaper_id: "two".to_string(),
                        source: "/wallpapers/two".to_string(),
                        duration_ms: None,
                    },
                ],
                ..Playlist::default()
            },
        );
        let now = Instant::now();
        let mut runtime = PlaylistRuntime::new(playlists.clone(), 7);
        let first = runtime.ensure_started(now).expect("first playlist item");
        let mut config = Config { playlists, ..Config::default() };
        super::playlist::apply_selection_to_config(&mut config, &first)
            .expect("apply first selection");

        assert_eq!(
            apply_output_playlist_action(
                &mut runtime,
                &mut config,
                &OutputPlaylistAction::Next,
                now,
                |_| true,
            )
            .expect("advance output playlist"),
            None
        );
        assert_eq!(config.renderer.source, "/wallpapers/two");
        assert_eq!(runtime.current_selection().expect("current item").wallpaper_id, "two");

        let source_before_stop = config.renderer.source.clone();
        let durable_binding = apply_output_playlist_action(
            &mut runtime,
            &mut config,
            &OutputPlaylistAction::Stop,
            now,
            |_| true,
        )
        .expect("stop output playlist")
        .expect("stop preserves the current wallpaper as a durable binding");
        assert_eq!(runtime.active_name(), Some("Focus"));
        assert_eq!(config.renderer.source, source_before_stop);
        assert_eq!(durable_binding, OutputBinding::wallpaper("two", "/wallpapers/two"));

        config.outputs.insert("DP-1".to_string(), durable_binding);
        let restarted = build_output_specs(&config, &["DP-1".to_string()])
            .expect("rebuild output after daemon restart");
        assert_eq!(restarted["DP-1"].playlist_name(), None);
        assert_eq!(restarted["DP-1"].config.renderer.source, "/wallpapers/two");
    }

    #[test]
    fn runtime_setting_changes_use_live_update_instead_of_reconfigure() {
        let mut initial_config = Config::default();
        initial_config.renderer.source = "/wallpapers/alpha".to_string();
        initial_config.renderer.fps = 60;
        initial_config.renderer.volume = 0.8;
        let initial = build_output_specs(&initial_config, &["DP-1".to_string()])
            .expect("initial specs")
            .remove("DP-1")
            .expect("initial DP-1 spec");

        let (control_tx, control_rx) = mpsc::channel();
        let mut worker = OutputWorker {
            instance_id: 1,
            role: super::SharedWorkerRole::Independent,
            fingerprint: initial.fingerprint,
            control_tx,
            desired_cfg: Arc::new(Mutex::new(initial.config)),
            playlist_runtime: Arc::new(Mutex::new(None)),
            pending_status: Arc::new(Mutex::new(None)),
            stop_scheduler: Arc::new(AtomicBool::new(false)),
            handle: Some(thread::spawn(|| {})),
            scheduler_handle: None,
            retry_at: None,
        };

        let mut next_config = initial_config.clone();
        next_config.renderer.fps = 30;
        next_config.renderer.volume = 0.25;
        next_config.renderer.speed = 1.5;
        let next = build_output_specs(&next_config, &["DP-1".to_string()])
            .expect("next specs")
            .remove("DP-1")
            .expect("next DP-1 spec");

        assert!(reconfigure_worker_in_place(&mut worker, &next));
        assert!(matches!(
            control_rx.recv_timeout(Duration::from_millis(100)),
            Ok(ControlCommand::LiveUpdate)
        ));
    }

    #[test]
    fn live_update_classification_respects_wallpaper_type_capabilities() {
        let mut scene_a = Config::default();
        scene_a.renderer.source = "/wallpapers/scene".to_string();
        scene_a.renderer.options_json = Some(
            r#"{"version":1,"scene":{"audio":{"forceLoop":false},"userProperties":{"a":1}}}"#
                .to_string(),
        );
        let mut scene_b = scene_a.clone();
        scene_b.renderer.fill_mode = super::WallpaperFillMode::Fit;
        scene_b.renderer.options_json = Some(
            r#"{"version":1,"scene":{"audio":{"forceLoop":false},"userProperties":{"a":2}}}"#
                .to_string(),
        );
        assert!(super::can_live_update_for_type(&scene_a, &scene_b, super::WallpaperType::Scene));
        assert!(!super::can_live_update_for_type(&scene_a, &scene_b, super::WallpaperType::Video));

        // Changing forceLoop still requires a full reconfigure.
        let mut scene_c = scene_a.clone();
        scene_c.renderer.options_json = Some(
            r#"{"version":1,"scene":{"audio":{"forceLoop":true},"userProperties":{"a":1}}}"#
                .to_string(),
        );
        assert!(!super::can_live_update_for_type(&scene_a, &scene_c, super::WallpaperType::Scene));

        // Changing speed on a Web wallpaper requires a reconfigure (speed is unsupported live on Web).
        let mut web_a = Config::default();
        web_a.renderer.source = "/wallpapers/web".to_string();
        let mut web_b = web_a.clone();
        web_b.renderer.speed = 2.0;
        assert!(!super::can_live_update_for_type(&web_a, &web_b, super::WallpaperType::Web));
        assert!(super::can_live_update_for_type(&web_a, &web_b, super::WallpaperType::Video));
    }

    #[test]
    fn shared_output_specs_assign_single_producer_and_followers_for_clone_and_span() {
        use crate::backend::wayland_common::outputs::OutputLayout;
        use we_core::config::MultiOutputMode;

        let layouts = vec![
            OutputLayout {
                name: "DP-1".into(),
                x: 0,
                y: 0,
                layout_width: 1920,
                layout_height: 1080,
                pixel_width: 1920,
                pixel_height: 1080,
            },
            OutputLayout {
                name: "HDMI-1".into(),
                x: 1920,
                y: 0,
                layout_width: 1920,
                layout_height: 1080,
                pixel_width: 1920,
                pixel_height: 1080,
            },
        ];

        let mut clone_cfg = Config::default();
        clone_cfg.renderer.source = "/wallpapers/shared".into();
        clone_cfg.general.multi_output_mode = MultiOutputMode::Clone;
        let clone_specs = super::build_shared_output_specs(&clone_cfg, &layouts).unwrap();
        assert_eq!(
            clone_specs["DP-1"].role,
            super::SharedWorkerRole::SharedProducer {
                span_region: None,
                forced_render_size: Some((1920, 1080)),
            }
        );
        assert_eq!(
            clone_specs["HDMI-1"].role,
            super::SharedWorkerRole::SharedFollower { span_region: None }
        );
        assert!(!clone_specs["DP-1"].config.renderer.suppress_audio);
        assert!(clone_specs["HDMI-1"].config.renderer.suppress_audio);

        let mut span_cfg = clone_cfg.clone();
        span_cfg.general.multi_output_mode = MultiOutputMode::Span;
        let span_specs = super::build_shared_output_specs(&span_cfg, &layouts).unwrap();
        match span_specs["DP-1"].role {
            super::SharedWorkerRole::SharedProducer {
                span_region: Some(region),
                forced_render_size: Some((3840, 1080)),
            } => {
                assert!((region.x - 0.0).abs() < 1e-6);
                assert!((region.width - 0.5).abs() < 1e-6);
            }
            ref other => panic!("unexpected producer role: {other:?}"),
        }
        match span_specs["HDMI-1"].role {
            super::SharedWorkerRole::SharedFollower { span_region: Some(region) } => {
                assert!((region.x - 0.5).abs() < 1e-6);
                assert!((region.width - 0.5).abs() < 1e-6);
            }
            ref other => panic!("unexpected follower role: {other:?}"),
        }
    }
}
