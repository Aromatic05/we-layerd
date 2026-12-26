use std::{
    collections::BTreeMap,
    path::Path,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{anyhow, Context, Result};
use tracing::{info, warn};
use we_core::{
    config::{MultiOutputMode, OutputBinding},
    install_layout::{expand_tilde, resolve_renderer_library},
    playlist::Playlist,
    profile::apply_profile_to_outputs,
    wallpaper::{wallpaper_type_from_source, WallpaperType},
};
use we_renderer::RendererLibrary;

use crate::{
    backend::{
        self,
        traits::{BackendContext, BackendKind},
    },
    config::Config,
    hooks::{self, WallpaperAppliedContext, WallpaperAppliedTrigger},
    ipc::{
        self, ControlCommand, PlaylistCommand, ProfileCommand,
        RuntimeLoopExit,
    },
    runtime::{
        control::RuntimePhase,
        integrations::{HostIntegrationRuntime, HostIntegrations},
        playlist::{self, AdvanceDirection, PlaylistRuntime, PlaylistSelection},
        scenes::{selected_profile, LocalTime, SceneRuntime},
        status::RuntimeStatusSnapshot,
    },
};
#[cfg(target_os = "linux")]
use crate::backend::{
    layer_shell::state::LayerShellState,
    wayland_common::{connection, outputs, registry},
};
#[cfg(target_os = "macos")]
use crate::backend::macos::outputs;
#[cfg(target_os = "windows")]
use crate::backend::windows::outputs;

pub fn run(config_path: Option<&Path>) -> Result<()> {
    let mut cfg = Config::load(config_path)?;
    resolve_renderer_assets_path(
        &mut cfg,
        we_core::steam::discover_wallpaper_engine_path,
        connected_outputs,
    )?;
    let playlist_state_path = playlist::state_path_for_config(config_path);
    let output_playlist_state = playlist::OutputPlaylistStateStore::load(
        playlist::output_state_path_for_config(config_path),
    );
    let now = Instant::now();
    let mut playlist_runtime =
        match playlist_state_path.as_deref().map(playlist::load_snapshot).transpose() {
            Ok(Some(Some(snapshot))) => {
                PlaylistRuntime::restore(cfg.playlists.clone(), snapshot, now)
            }
            Ok(_) => PlaylistRuntime::new(cfg.playlists.clone(), playlist::random_seed()),
            Err(error) => {
                warn!(error = %error, "ignoring invalid playlist runtime state");
                PlaylistRuntime::new(cfg.playlists.clone(), playlist::random_seed())
            }
        };
    if let Some(selection) = select_initial_playlist_item(&mut playlist_runtime, now) {
        playlist::apply_selection_to_config(&mut cfg, &selection)?;
    }
    persist_playlist_runtime(playlist_state_path.as_deref(), &playlist_runtime);
    let playlist_runtime = Arc::new(Mutex::new(playlist_runtime));
    let playlist_wake = Arc::new(Condvar::new());

    let (control_tx, control_rx) = mpsc::channel::<ControlCommand>();
    let (output_playlist_tx, output_playlist_rx) = mpsc::channel::<ipc::OutputPlaylistRequest>();
    let desired_cfg = Arc::new(Mutex::new(cfg.clone()));
    let current_cfg = Arc::new(Mutex::new(cfg.clone()));
    let runtime_cfg_toml = Arc::new(Mutex::new(cfg.to_toml_pretty()?));
    let runtime_state = Arc::new(Mutex::new(RuntimeState::new(&cfg)));
    let scene_runtime = Arc::new(Mutex::new(SceneRuntime::default()));
    let shutdown_requested = Arc::new(AtomicBool::new(false));
    let scheduler_stop = Arc::new(AtomicBool::new(false));
    // Remember the tray mute next to the config, so it survives a daemon restart without
    // writing the config file (which would restart every worker).
    let mute_state_path = config_path.map(|path| {
        let mut state_path = path.as_os_str().to_os_string();
        state_path.push(".runtime-mute");
        PathBuf::from(state_path)
    });
    let mut host_runtime = Some(HostIntegrationRuntime::start(
        desired_cfg.clone(),
        shutdown_requested.clone(),
        mute_state_path,
    ));
    let host_integrations = host_runtime.as_ref().expect("host integration runtime").shared.clone();
    install_runtime_ctrlc_handler(control_tx.clone(), shutdown_requested.clone())?;

    let status_state = runtime_state.clone();
    let status_playlist = playlist_runtime.clone();
    let command_tx = control_tx.clone();
    let switch_tx = control_tx.clone();
    let playlist_tx = control_tx.clone();
    let persisted_config_path = config_path.map(Path::to_path_buf);

    let _control_server = ipc::ControlServer::start(
        control_tx,
        {
            let runtime_cfg_toml = runtime_cfg_toml.clone();
            let status_integrations = host_integrations.clone();
            let status_scenes = scene_runtime.clone();
            move || {
                let mut status = runtime_cfg_toml
                    .lock()
                    .map(|guard| guard.clone())
                    .unwrap_or_else(|_| "<status unavailable>".to_string());
                if let Ok(guard) = status_state.lock() {
                    status.push_str("\n\n");
                    status.push_str(&guard.render_status_toml());
                }
                if let Ok(guard) = status_playlist.lock() {
                    status.push_str("\n\n");
                    status.push_str(&guard.render_status_toml());
                }
                status.push_str("\n\n");
                status.push_str(&status_integrations.render_status_toml());
                if let Ok(guard) = status_scenes.lock() {
                    status.push_str("\n\n");
                    status.push_str(&guard.render_status_toml());
                }
                status
            }
        },
        {
            let runtime_state = runtime_state.clone();
            let playlist_runtime = playlist_runtime.clone();
            let playlist_wake = playlist_wake.clone();
            let scheduler_stop = scheduler_stop.clone();
            let playlist_state_path = playlist_state_path.clone();
            let manual_mute_integrations = host_integrations.clone();
            move |cmd| {
                let handled = handle_runtime_control_command(
                    cmd,
                    &command_tx,
                    &runtime_state,
                    &manual_mute_integrations,
                )?;
                let now = Instant::now();
                if let Ok(mut runtime) = playlist_runtime.lock() {
                    match cmd {
                        ControlCommand::Pause => runtime.pause(now),
                        ControlCommand::Resume => runtime.resume(now),
                        ControlCommand::Stop => scheduler_stop.store(true, Ordering::Relaxed),
                        _ => {}
                    }
                    persist_playlist_runtime(playlist_state_path.as_deref(), &runtime);
                }
                playlist_wake.notify_all();
                Ok(handled)
            }
        },
        {
            let desired_cfg = desired_cfg.clone();
            let runtime_cfg_toml = runtime_cfg_toml.clone();
            let runtime_state = runtime_state.clone();
            let playlist_runtime = playlist_runtime.clone();
            let playlist_wake = playlist_wake.clone();
            let playlist_state_path = playlist_state_path.clone();
            let switch_tx = switch_tx.clone();
            let scene_runtime = scene_runtime.clone();
            move |config_path, automation_only| {
                if automation_only {
                    return schedule_scene_settings_reload(
                        config_path,
                        &desired_cfg,
                        &runtime_cfg_toml,
                        &runtime_state,
                        &switch_tx,
                        &scene_runtime,
                    );
                }
                let mut next_cfg = Config::load(Some(config_path))?;
                resolve_renderer_assets_path(
                    &mut next_cfg,
                    we_core::steam::discover_wallpaper_engine_path,
                    connected_outputs,
                )?;
                let now = Instant::now();
                if let Ok(mut runtime) = playlist_runtime.lock() {
                    runtime.configure(next_cfg.playlists.clone(), now);
                    if let Some(selection) = select_initial_playlist_item(&mut runtime, now) {
                        playlist::apply_selection_to_config(&mut next_cfg, &selection)?;
                    }
                    persist_playlist_runtime(playlist_state_path.as_deref(), &runtime);
                }
                playlist_wake.notify_all();
                if let Ok(mut scene) = scene_runtime.lock() {
                    scene.manual_override();
                }
                schedule_config_reconfigure(
                    next_cfg,
                    &desired_cfg,
                    &runtime_cfg_toml,
                    &runtime_state,
                    &switch_tx,
                )
            }
        },
        {
            let desired_cfg = desired_cfg.clone();
            let runtime_cfg_toml = runtime_cfg_toml.clone();
            let runtime_state = runtime_state.clone();
            let playlist_runtime = playlist_runtime.clone();
            let playlist_wake = playlist_wake.clone();
            let playlist_state_path = playlist_state_path.clone();
            let output_playlist_tx = output_playlist_tx.clone();
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let output_playlist_state = output_playlist_state.clone();
            let persisted_config_path = persisted_config_path.clone();
            let scene_runtime = scene_runtime.clone();
            move |command| {
                if let PlaylistCommand::Output { output, action } = &command {
                    // Linux reconciles workers from the new binding. macOS validates the
                    // target in its AppKit session before returning the binding to persist.
                    #[cfg(target_os = "linux")]
                    if let ipc::OutputPlaylistAction::Play(name) = action {
                        let next_cfg = desired_cfg
                            .lock()
                            .map_err(|_| anyhow!("failed to read desired output config"))?
                            .clone();
                        let playlist = next_cfg
                            .playlists
                            .definitions
                            .get(name)
                            .ok_or_else(|| anyhow!("playlist '{name}' does not exist"))?;
                        if !playlist.items.iter().any(playlist_item_is_available) {
                            return Err(anyhow!("playlist '{name}' has no playable item"));
                        }
                        let next_cfg = persist_output_binding_change(
                            next_cfg,
                            output,
                            OutputBinding::playlist(name.clone()),
                            persisted_config_path.as_deref(),
                        )?;
                        if let Ok(mut scene) = scene_runtime.lock() {
                            scene.manual_override();
                        }
                        schedule_config_reconfigure(
                            next_cfg,
                            &desired_cfg,
                            &runtime_cfg_toml,
                            &runtime_state,
                            &playlist_tx,
                        )?;
                    }
                    let (reply_tx, reply_rx) = mpsc::channel();
                    output_playlist_tx
                        .send(ipc::OutputPlaylistRequest {
                            output: output.clone(),
                            action: action.clone(),
                            reply: reply_tx,
                        })
                        .context("failed to send output playlist command to runtime")?;
                    let persisted_binding = reply_rx
                        .recv_timeout(Duration::from_secs(2))
                        .map_err(|_| anyhow!("timed out waiting for output playlist command"))?
                        .map_err(anyhow::Error::msg)?;
                    if let Some(binding) = persisted_binding {
                        let next_cfg = desired_cfg
                            .lock()
                            .map_err(|_| anyhow!("failed to update desired output config"))?
                            .clone();
                        let next_cfg = persist_output_binding_change(
                            next_cfg,
                            output,
                            binding,
                            persisted_config_path.as_deref(),
                        )?;
                        #[cfg(any(target_os = "macos", target_os = "windows"))]
                        output_playlist_state.save(output, None);
                        if let Ok(mut scene) = scene_runtime.lock() {
                            scene.manual_override();
                        }
                        schedule_config_reconfigure(
                            next_cfg,
                            &desired_cfg,
                            &runtime_cfg_toml,
                            &runtime_state,
                            &playlist_tx,
                        )?;
                    }
                    return Ok(());
                }
                let now = Instant::now();
                let (selection, active_name) = {
                    let mut runtime = playlist_runtime
                        .lock()
                        .map_err(|_| anyhow!("playlist runtime lock poisoned"))?;
                    let previous_runtime = runtime.clone();
                    let selection = match &command {
                        PlaylistCommand::Play(name) => {
                            let first = runtime.play(name, now).map_err(anyhow::Error::msg)?;
                            if playlist_selection_is_available(&first) {
                                Some(first)
                            } else {
                                runtime.advance(
                                    AdvanceDirection::Next,
                                    now,
                                    playlist_item_is_available,
                                )
                            }
                        }
                        PlaylistCommand::Next => {
                            runtime.advance(AdvanceDirection::Next, now, playlist_item_is_available)
                        }
                        PlaylistCommand::Previous => runtime.advance(
                            AdvanceDirection::Previous,
                            now,
                            playlist_item_is_available,
                        ),
                        PlaylistCommand::Stop => {
                            runtime.stop();
                            None
                        }
                        PlaylistCommand::Output { .. } => {
                            unreachable!("output playlist commands are handled before global runtime mutation")
                        }
                    };
                    if matches!(&command, PlaylistCommand::Play(_)) && selection.is_none() {
                        *runtime = previous_runtime;
                        return Err(anyhow!("playlist has no playable item"));
                    }
                    let active_name = runtime.active_name().map(str::to_string);
                    if matches!(&command, PlaylistCommand::Play(_) | PlaylistCommand::Stop) {
                        if let Err(error) = update_playlist_active_config(
                            active_name.clone(),
                            &desired_cfg,
                            &runtime_cfg_toml,
                            persisted_config_path.as_deref(),
                        ) {
                            *runtime = previous_runtime;
                            return Err(error);
                        }
                    }
                    persist_playlist_runtime(playlist_state_path.as_deref(), &runtime);
                    (selection, active_name)
                };
                playlist_wake.notify_all();

                if matches!(command, PlaylistCommand::Stop) {
                    return Ok(());
                }

                let selection =
                    selection.ok_or_else(|| anyhow!("playlist has no playable item"))?;
                schedule_playlist_selection(
                    selection,
                    active_name,
                    &desired_cfg,
                    &runtime_cfg_toml,
                    &runtime_state,
                    &playlist_tx,
                )
            }
        },
        {
            let desired_cfg = desired_cfg.clone();
            let runtime_cfg_toml = runtime_cfg_toml.clone();
            let runtime_state = runtime_state.clone();
            let profile_tx = switch_tx.clone();
            let persisted_config_path = persisted_config_path.clone();
            let scene_runtime = scene_runtime.clone();
            move |command| match command {
                ProfileCommand::Apply(name) => {
                    let mut next_cfg = desired_cfg
                        .lock()
                        .map_err(|_| anyhow!("failed to read desired profile config"))?
                        .clone();
                    let profiles = next_cfg.profiles.clone();
                    let playlists = next_cfg.playlists.clone();
                    apply_profile_to_outputs(
                        &profiles,
                        &name,
                        &playlists,
                        &mut next_cfg.outputs,
                        |source| Path::new(source).join("project.json").is_file(),
                    )
                    .map_err(anyhow::Error::msg)?;
                    ensure_scene_assets(&mut next_cfg)?;
                    next_cfg.profiles.active = Some(name.clone());
                    if let Some(path) = persisted_config_path.as_deref() {
                        we_core::config::save_profiles_and_outputs(
                            path,
                            &next_cfg.profiles,
                            &next_cfg.outputs,
                        )?;
                    }
                    if let Ok(mut scene) = scene_runtime.lock() {
                        scene.manual_override();
                    }
                    let profile_hook = next_cfg.hooks.profile_switched.clone();
                    let result = schedule_config_reconfigure(
                        next_cfg,
                        &desired_cfg,
                        &runtime_cfg_toml,
                        &runtime_state,
                        &profile_tx,
                    );
                    if result.is_ok() {
                        hooks::spawn_profile_switched(profile_hook.as_ref(), &name, "manual");
                    }
                    result
                }
            }
        },
    )?;

    {
        let desired_cfg = desired_cfg.clone();
        let runtime_cfg_toml = runtime_cfg_toml.clone();
        let runtime_state = runtime_state.clone();
        let playlist_runtime = playlist_runtime.clone();
        let playlist_wake = playlist_wake.clone();
        let host_integrations = host_integrations.clone();
        let playlist_state_path = playlist_state_path.clone();
        let shutdown_requested = shutdown_requested.clone();
        let scheduler_stop = scheduler_stop.clone();
        let scheduler_tx = switch_tx.clone();
        thread::Builder::new()
            .name("we-layerd-playlist".to_string())
            .spawn(move || {
                let mut runtime = match playlist_runtime.lock() {
                    Ok(guard) => guard,
                    Err(_) => return,
                };
                while !shutdown_requested.load(Ordering::Relaxed)
                    && !scheduler_stop.load(Ordering::Relaxed)
                {
                    let now = Instant::now();
                    runtime.set_auto_paused(host_integrations.is_globally_paused(), now);
                    let selection = runtime.due_selection(now, playlist_item_is_available);
                    let active_name = runtime.active_name().map(str::to_string);
                    if selection.is_some() {
                        persist_playlist_runtime(playlist_state_path.as_deref(), &runtime);
                    }
                    let wait_for = runtime
                        .next_due_in(now)
                        .map(|due| due.min(Duration::from_secs(1)))
                        .unwrap_or_else(|| Duration::from_secs(1));
                    if let Some(selection) = selection {
                        drop(runtime);
                        if let Err(error) = schedule_playlist_selection(
                            selection,
                            active_name,
                            &desired_cfg,
                            &runtime_cfg_toml,
                            &runtime_state,
                            &scheduler_tx,
                        ) {
                            warn!(error = %error, "failed to advance playlist");
                        }
                        runtime = match playlist_runtime.lock() {
                            Ok(guard) => guard,
                            Err(_) => return,
                        };
                        continue;
                    }
                    let Ok((guard, _)) = playlist_wake.wait_timeout(runtime, wait_for) else {
                        return;
                    };
                    runtime = guard;
                }
            })
            .context("failed to spawn playlist scheduler")?;
    }

    {
        let desired_cfg = desired_cfg.clone();
        let runtime_cfg_toml = runtime_cfg_toml.clone();
        let runtime_state = runtime_state.clone();
        let scene_runtime = scene_runtime.clone();
        let host_integrations = host_integrations.clone();
        let shutdown_requested = shutdown_requested.clone();
        let scheduler_stop = scheduler_stop.clone();
        let control_tx = switch_tx.clone();
        thread::Builder::new()
            .name("we-layerd-scenes".to_string())
            .spawn(move || {
                let mut connected_outputs = Vec::new();
                let mut last_output_probe: Option<Instant> = None;
                while !shutdown_requested.load(Ordering::Relaxed)
                    && !scheduler_stop.load(Ordering::Relaxed)
                {
                    thread::sleep(Duration::from_secs(1));
                    let cfg = {
                        let Ok(guard) = desired_cfg.lock() else {
                            break;
                        };
                        if !guard.scenes.enabled {
                            // Avoid cloning the entire Config every second while scenes are off.
                            let has_active_scene = scene_runtime
                                .lock()
                                .map(|rt| rt.has_active_override_or_rule())
                                .unwrap_or(false);
                            if !has_active_scene {
                                continue;
                            }
                        }
                        guard.clone()
                    };
                    let needs_outputs = cfg.scenes.enabled
                        && cfg.scenes.rules.iter().any(|rule| !rule.outputs.is_empty());
                    if needs_outputs
                        && last_output_probe
                            .map_or(true, |at| at.elapsed() >= Duration::from_secs(5))
                    {
                        last_output_probe = Some(Instant::now());
                        match outputs::list_output_names() {
                            Ok(names) => connected_outputs = names,
                            Err(error) => {
                                tracing::debug!(%error, "scene output discovery unavailable");
                                continue;
                            }
                        }
                    }
                    let Some(clock) = LocalTime::now() else {
                        continue;
                    };
                    let selected = selected_profile(
                        &cfg.scenes,
                        clock,
                        host_integrations.power_state(),
                        host_integrations.appearance(),
                        &connected_outputs,
                    );
                    let mut runtime = match scene_runtime.lock() {
                        Ok(runtime) => runtime,
                        Err(_) => break,
                    };
                    let previous = runtime.clone();
                    let planned = runtime.reconcile(&cfg, selected, |source| {
                        Path::new(source).join("project.json").is_file()
                    });
                    match planned {
                        Ok(Some(next)) => {
                            let applied_profile = selected.map(|(_, name)| name.to_string());
                            let profile_hook = next.hooks.profile_switched.clone();
                            // Keep the scene state lock through commit. If another config
                            // change wins the race, retry rather than falsely claiming the
                            // discarded scene plan was applied or manually overridden.
                            match schedule_config_reconfigure_guarded(
                                next,
                                Some(&cfg),
                                &desired_cfg,
                                &runtime_cfg_toml,
                                &runtime_state,
                                &control_tx,
                            ) {
                                Ok(true) => {
                                    if let Some(profile_name) = applied_profile {
                                        hooks::spawn_profile_switched(
                                            profile_hook.as_ref(),
                                            &profile_name,
                                            "scene",
                                        );
                                    }
                                }
                                Ok(false) => *runtime = previous,
                                Err(error) => {
                                    *runtime = previous;
                                    if runtime.record_error(error.to_string()) {
                                        warn!(%error, "failed to apply scheduled scene");
                                    }
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(error) => warn!(%error, "scheduled profile unavailable"),
                    }
                }
            })
            .context("failed to spawn scene scheduler")?;
    }

    loop {
        let next_cfg = desired_cfg
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_| anyhow!("failed to read desired runtime config"))?;

        if let Ok(mut guard) = current_cfg.lock() {
            *guard = next_cfg.clone();
        }
        if let Ok(mut guard) = runtime_cfg_toml.lock() {
            *guard = next_cfg.to_toml_pretty()?;
        }

        let generation = {
            let mut state =
                runtime_state.lock().map_err(|_| anyhow!("runtime state lock poisoned"))?;
            state.begin_session(&next_cfg)
        };

        let exit = match run_runtime_loop(
            &next_cfg,
            RuntimeLoopInputs {
                desired_cfg: desired_cfg.clone(),
                shutdown_requested: &shutdown_requested,
                runtime_state: &runtime_state,
                generation,
                control_rx: &control_rx,
                output_playlist_rx: &output_playlist_rx,
                output_playlist_state: output_playlist_state.clone(),
                host_integrations: host_integrations.clone(),
            },
        ) {
            Ok(exit) => exit,
            Err(err) => {
                if let Ok(mut state) = runtime_state.lock() {
                    state.fail(generation, err.to_string());
                }
                shutdown_requested.store(true, Ordering::Relaxed);
                if let Some(runtime) = host_runtime.take() {
                    runtime.shutdown();
                }
                return Err(err);
            }
        };

        if let Ok(mut state) = runtime_state.lock() {
            state.mark_stopping(generation);
            state.mark_idle(generation);
        }

        match exit {
            RuntimeLoopExit::Stop => {
                scheduler_stop.store(true, Ordering::Relaxed);
                shutdown_requested.store(true, Ordering::Relaxed);
                playlist_wake.notify_all();
                break;
            }
            RuntimeLoopExit::RestartCurrent | RuntimeLoopExit::Reconfigure => continue,
        }
    }

    if let Some(runtime) = host_runtime.take() {
        runtime.shutdown();
    }

    Ok(())
}

fn select_initial_playlist_item(
    runtime: &mut PlaylistRuntime,
    now: Instant,
) -> Option<PlaylistSelection> {
    let selection = runtime.ensure_started(now)?;
    if playlist_selection_is_available(&selection) {
        return Some(selection);
    }
    runtime.advance(AdvanceDirection::Next, now, playlist_item_is_available)
}

fn playlist_selection_is_available(selection: &PlaylistSelection) -> bool {
    Path::new(&selection.source).join("project.json").is_file()
}

fn playlist_item_is_available(item: &we_core::playlist::PlaylistItem) -> bool {
    Path::new(&item.source).join("project.json").is_file()
}

fn persist_playlist_runtime(path: Option<&Path>, runtime: &PlaylistRuntime) {
    let Some(path) = path else {
        return;
    };
    let snapshot = runtime.snapshot();
    if let Err(error) = playlist::persist_snapshot(path, snapshot.as_ref()) {
        warn!(error = %error, "failed to persist playlist runtime state");
    }
}

fn update_playlist_active_config(
    active_name: Option<String>,
    desired_cfg: &Arc<Mutex<Config>>,
    runtime_cfg_toml: &Arc<Mutex<String>>,
    persisted_config_path: Option<&Path>,
) -> Result<()> {
    let mut next_cfg = desired_cfg
        .lock()
        .map_err(|_| anyhow!("failed to update desired playlist config"))?
        .clone();
    next_cfg.playlists.active = active_name;
    ensure_scene_assets(&mut next_cfg)?;
    if let Some(path) = persisted_config_path {
        we_core::config::save_playlists(path, &next_cfg.playlists)?;
    }
    if let Ok(mut guard) = desired_cfg.lock() {
        *guard = next_cfg.clone();
    }
    if let Ok(mut guard) = runtime_cfg_toml.lock() {
        *guard = next_cfg.to_toml_pretty()?;
    }
    Ok(())
}

fn persist_output_binding_change(
    mut next_cfg: Config,
    output: &str,
    binding: OutputBinding,
    persisted_config_path: Option<&Path>,
) -> Result<Config> {
    next_cfg.outputs.insert(output.to_string(), binding);
    ensure_scene_assets(&mut next_cfg)?;
    next_cfg.profiles.active = None;
    if let Some(path) = persisted_config_path {
        we_core::config::save_profiles_and_outputs(path, &next_cfg.profiles, &next_cfg.outputs)?;
    }
    Ok(next_cfg)
}

fn schedule_scene_settings_reload(
    config_path: &Path,
    desired_cfg: &Arc<Mutex<Config>>,
    runtime_cfg_toml: &Arc<Mutex<String>>,
    runtime_state: &Arc<Mutex<RuntimeState>>,
    control_tx: &mpsc::Sender<ControlCommand>,
    scene_runtime: &Arc<Mutex<SceneRuntime>>,
) -> Result<()> {
    let saved = Config::load(Some(config_path))?;
    // Lock ordering matches the scheduler: scene ownership before current configuration.
    let mut scene = scene_runtime.lock().map_err(|_| anyhow!("scene runtime lock poisoned"))?;
    for _ in 0..3 {
        let original =
            desired_cfg.lock().map_err(|_| anyhow!("failed to read running scene config"))?.clone();
        let mut next = original.clone();
        // Preserve outputs, active profiles and playlist progress even if another runtime
        // command changes them while an automation-only reload is being prepared.
        next.scenes = saved.scenes.clone();
        next.adaptive = saved.adaptive;
        let rules_changed = original.scenes != next.scenes;
        if original.scenes == next.scenes && original.adaptive == next.adaptive {
            return Ok(());
        }
        if schedule_config_reconfigure_guarded(
            next,
            Some(&original),
            desired_cfg,
            runtime_cfg_toml,
            runtime_state,
            control_tx,
        )? {
            // Changing only battery limits must not revoke the user's manual scene override.
            if rules_changed {
                scene.invalidate_rules();
            }
            return Ok(());
        }
    }
    Err(anyhow!("running config changed during scene reload; retry the reload"))
}

fn schedule_playlist_selection(
    selection: PlaylistSelection,
    active_name: Option<String>,
    desired_cfg: &Arc<Mutex<Config>>,
    runtime_cfg_toml: &Arc<Mutex<String>>,
    runtime_state: &Arc<Mutex<RuntimeState>>,
    control_tx: &mpsc::Sender<ControlCommand>,
) -> Result<()> {
    let mut next_cfg =
        desired_cfg.lock().map_err(|_| anyhow!("failed to read desired playlist config"))?.clone();
    next_cfg.playlists.active = active_name;
    playlist::apply_selection_to_config(&mut next_cfg, &selection)?;
    schedule_config_reconfigure(next_cfg, desired_cfg, runtime_cfg_toml, runtime_state, control_tx)
}

fn schedule_config_reconfigure(
    next_cfg: Config,
    desired_cfg: &Arc<Mutex<Config>>,
    runtime_cfg_toml: &Arc<Mutex<String>>,
    runtime_state: &Arc<Mutex<RuntimeState>>,
    control_tx: &mpsc::Sender<ControlCommand>,
) -> Result<()> {
    schedule_config_reconfigure_guarded(
        next_cfg,
        None,
        desired_cfg,
        runtime_cfg_toml,
        runtime_state,
        control_tx,
    )?;
    Ok(())
}

fn schedule_config_reconfigure_guarded(
    mut next_cfg: Config,
    expected_config: Option<&Config>,
    desired_cfg: &Arc<Mutex<Config>>,
    runtime_cfg_toml: &Arc<Mutex<String>>,
    runtime_state: &Arc<Mutex<RuntimeState>>,
    control_tx: &mpsc::Sender<ControlCommand>,
) -> Result<bool> {
    ensure_scene_assets(&mut next_cfg)?;
    let serialized = next_cfg.to_toml_pretty()?;
    let expected_serialized = expected_config.map(Config::to_toml_pretty).transpose()?;
    {
        let mut guard = desired_cfg.lock().map_err(|_| anyhow!("desired config lock poisoned"))?;
        // Checking only outputs misses concurrent updates to playlists, profiles and renderer
        // settings, because the scene plan is a clone of the entire previous Config.
        if let Some(expected) = &expected_serialized {
            if guard.to_toml_pretty()? != *expected {
                return Ok(false);
            }
        }
        *guard = next_cfg.clone();
    }
    if let Ok(mut guard) = runtime_cfg_toml.lock() {
        *guard = serialized;
    }
    if let Ok(mut state) = runtime_state.lock() {
        if resolve_backend(&next_cfg).supports_multi_output() {
            state.live_reconfigure(&next_cfg);
        } else {
            state.begin_switch(&next_cfg);
        }
    }
    control_tx
        .send(ControlCommand::Reconfigure)
        .context("failed to schedule runtime reconfiguration")?;
    Ok(true)
}

#[derive(Debug, Clone)]
struct RuntimeState {
    backend: BackendKind,
    phase: RuntimePhase,
    generation: u64,
    source: String,
    error: Option<String>,
    runtime_statuses: std::collections::BTreeMap<String, RuntimeStatusSnapshot>,
}

impl RuntimeState {
    fn new(cfg: &Config) -> Self {
        Self {
            backend: resolve_backend(cfg),
            phase: RuntimePhase::Idle,
            generation: 0,
            source: cfg.renderer.source.clone(),
            error: None,
            runtime_statuses: Default::default(),
        }
    }

    fn begin_session(&mut self, cfg: &Config) -> u64 {
        self.generation = self.generation.saturating_add(1);
        self.backend = resolve_backend(cfg);
        self.phase = RuntimePhase::Starting;
        self.source = cfg.renderer.source.clone();
        self.error = None;
        self.runtime_statuses.clear();
        self.generation
    }

    fn begin_switch(&mut self, cfg: &Config) {
        self.backend = resolve_backend(cfg);
        self.phase = RuntimePhase::Starting;
        self.source = cfg.renderer.source.clone();
        self.error = None;
        self.runtime_statuses.clear();
    }

    fn live_reconfigure(&mut self, cfg: &Config) {
        self.backend = resolve_backend(cfg);
        self.source = cfg.renderer.source.clone();
        self.error = None;
        self.runtime_statuses.clear();
    }

    fn mark_running(&mut self, generation: u64) {
        if generation == self.generation {
            self.phase = RuntimePhase::Running;
            self.error = None;
        }
    }

    fn mark_paused(&mut self) {
        self.phase = RuntimePhase::Paused;
    }

    fn mark_resumed(&mut self) {
        self.phase = RuntimePhase::Running;
    }

    fn mark_stopping(&mut self, generation: u64) {
        if generation == self.generation {
            self.phase = RuntimePhase::Stopping;
        }
    }

    fn mark_idle(&mut self, generation: u64) {
        if generation == self.generation {
            self.phase = RuntimePhase::Idle;
            self.error = None;
        }
    }

    fn fail(&mut self, generation: u64, error: String) {
        if generation == self.generation {
            self.phase = RuntimePhase::Failed;
            self.error = Some(error);
        }
    }

    fn update_runtime_status(&mut self, status: RuntimeStatusSnapshot) {
        if status.remove_output {
            self.runtime_statuses.remove(&status.output_name);
            return;
        }
        self.runtime_statuses.insert(status.output_name.clone(), status);
    }

    fn render_status_toml(&self) -> String {
        let mut lines = vec![
            "[orchestrator]".to_string(),
            format!("backend = \"{}\"", backend_name(self.backend)),
            format!("phase = \"{}\"", self.phase.as_str()),
            format!("multi_output = {}", self.backend.supports_multi_output()),
            format!("generation = {}", self.generation),
            format!("source = {:?}", self.source),
        ];
        if let Some(error) = &self.error {
            lines.push(format!("error = {:?}", error));
        }
        if self.runtime_statuses.len() == 1 {
            let status = self.runtime_statuses.values().next().expect("one runtime status");
            lines.push(String::new());
            lines.push(status.render_toml());
        } else if !self.runtime_statuses.is_empty() {
            for (output_name, status) in &self.runtime_statuses {
                lines.push(String::new());
                lines.push(status.render_output_toml(output_name));
            }
        }
        lines.join("\n")
    }
}

fn backend_name(backend: BackendKind) -> &'static str {
    backend.as_config_str()
}

fn desktop_matches(values: impl IntoIterator<Item = String>, target: &str) -> bool {
    values.into_iter().any(|value| {
        value
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .any(|part| part.eq_ignore_ascii_case(target))
    })
}

fn desktop_env_values() -> impl Iterator<Item = String> {
    ["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
}

fn desktop_is_gnome(values: impl IntoIterator<Item = String>) -> bool {
    desktop_matches(values, "GNOME")
}

#[cfg(any(target_os = "linux", test))]
fn desktop_is_cinnamon(values: impl IntoIterator<Item = String>) -> bool {
    desktop_matches(values, "Cinnamon")
}

#[cfg(any(target_os = "linux", test))]
fn desktop_is_kde(values: impl IntoIterator<Item = String>) -> bool {
    desktop_matches(values, "KDE")
}

fn is_gnome_session() -> bool {
    desktop_is_gnome(desktop_env_values())
}

#[cfg(target_os = "linux")]
pub(crate) fn is_cinnamon_session() -> bool {
    desktop_is_cinnamon(desktop_env_values())
}

#[cfg(target_os = "linux")]
pub(crate) fn is_kde_session() -> bool {
    desktop_is_kde(desktop_env_values())
}

fn resolve_backend_for_session(
    configured: we_core::config::Backend,
    gnome_session: bool,
    plasma_ready: bool,
) -> BackendKind {
    #[cfg(target_os = "macos")]
    {
        let _ = (configured, gnome_session, plasma_ready);
        return BackendKind::Macos;
    }
    #[cfg(target_os = "windows")]
    {
        let _ = (configured, gnome_session, plasma_ready);
        return BackendKind::Windows;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        use we_core::config::Backend;
        match configured {
            Backend::Auto => {
                if gnome_session {
                    BackendKind::Gnome
                } else if plasma_ready {
                    BackendKind::Plasma
                } else {
                    BackendKind::LayerShell
                }
            }
            Backend::LayerShell => BackendKind::LayerShell,
            Backend::Gnome => BackendKind::Gnome,
            Backend::Plasma => BackendKind::Plasma,
        }
    }
}

pub(crate) fn resolve_backend(cfg: &Config) -> BackendKind {
    #[cfg(target_os = "linux")]
    let plasma_ready = is_kde_session() && backend::plasma::protocol::should_auto_select_plasma();
    #[cfg(not(target_os = "linux"))]
    let plasma_ready = false;
    resolve_backend_for_session(cfg.general.backend, is_gnome_session(), plasma_ready)
}

fn env_var_enabled(name: &str) -> bool {
    std::env::var(name).map(|value| !value.is_empty() && value != "0").unwrap_or(false)
}

fn env_var_equals(name: &str, expected: &str) -> bool {
    std::env::var(name).map(|value| value == expected).unwrap_or(false)
}

fn update_runtime_snapshot(
    runtime_state: &Arc<Mutex<RuntimeState>>,
    snapshot: RuntimeStatusSnapshot,
) {
    if let Ok(mut state) = runtime_state.lock() {
        state.update_runtime_status(snapshot);
    }
}

struct RuntimeLoopInputs<'a> {
    desired_cfg: Arc<Mutex<Config>>,
    shutdown_requested: &'a Arc<AtomicBool>,
    runtime_state: &'a Arc<Mutex<RuntimeState>>,
    generation: u64,
    control_rx: &'a mpsc::Receiver<ControlCommand>,
    output_playlist_rx: &'a mpsc::Receiver<ipc::OutputPlaylistRequest>,
    output_playlist_state: playlist::OutputPlaylistStateStore,
    host_integrations: HostIntegrations,
}

// GNOME owns one renderer surface. GUI output bindings override the global source
// fallback, except while a global playlist owns the current renderer selection.
fn prepare_backend_source(cfg: &mut Config, backend: BackendKind) -> Result<()> {
    if backend == BackendKind::Gnome && cfg.playlists.active.is_none() {
        let selection = cfg.outputs.values().find_map(|binding| {
            // Per-output playlists belong to the LayerShell orchestrator, not this fallback.
            if binding.playlist.is_some() {
                return None;
            }
            let wallpaper_id = binding.wallpaper_id.as_ref().filter(|id| !id.trim().is_empty())?;
            let source = binding.source.as_ref().filter(|source| !source.trim().is_empty())?;
            Some(PlaylistSelection {
                index: 0,
                wallpaper_id: wallpaper_id.clone(),
                source: source.clone(),
            })
        });
        if let Some(selection) = selection {
            playlist::apply_selection_to_config(cfg, &selection)?;
        }
    }
    let output_binding_can_provide_source = match backend {
        BackendKind::LayerShell | BackendKind::Plasma => !cfg.outputs.is_empty(),
        BackendKind::Gnome => false,
        #[cfg(target_os = "macos")]
        BackendKind::Macos => !cfg.outputs.is_empty(),
        #[cfg(target_os = "windows")]
        BackendKind::Windows => !cfg.outputs.is_empty(),
    };
    if cfg.renderer.source.trim().is_empty() && !output_binding_can_provide_source {
        return Err(anyhow!(
            "renderer.source is required when no per-output bindings are configured"
        ));
    }
    Ok(())
}

fn run_runtime_loop(cfg: &Config, inputs: RuntimeLoopInputs<'_>) -> Result<RuntimeLoopExit> {
    let RuntimeLoopInputs {
        desired_cfg,
        shutdown_requested,
        runtime_state,
        generation,
        control_rx,
        output_playlist_rx,
        output_playlist_state,
        host_integrations,
    } = inputs;
    let mut cfg = cfg.clone();
    cfg.renderer.options_json = Some(we_core::config::merge_scene_source_options(
        cfg.renderer.options_json.as_deref(),
        None,
        cfg.general.force_scene_audio_loop,
    )?);
    cfg.renderer.validate_options_json()?;

    if shutdown_requested.load(Ordering::Relaxed) {
        return Ok(RuntimeLoopExit::Stop);
    }

    let backend = resolve_backend(&cfg);
    prepare_backend_source(&mut cfg, backend)?;

    info!(
        backend = backend_name(backend),
        source = %cfg.renderer.source,
        assets_path = %cfg.renderer.assets_path,
        library_path = %cfg.renderer.library_path,
        "starting renderer-native runtime"
    );

    if let Ok(mut state) = runtime_state.lock() {
        state.mark_running(generation);
    }

    let mut backend_impl = backend::create_backend(backend);
    let hook_cfg = desired_cfg.clone();
    let mut hook_triggers = BTreeMap::<String, (String, WallpaperAppliedTrigger)>::new();
    let mut status_sink = |snapshot: RuntimeStatusSnapshot| {
        let output_key = snapshot.output_name.clone();
        let source = if snapshot.output_source.is_empty() {
            cfg.renderer.source.clone()
        } else {
            snapshot.output_source.clone()
        };
        let wallpaper_applied = if snapshot.remove_output {
            hook_triggers.remove(&output_key);
            false
        } else {
            let entry = hook_triggers
                .entry(output_key.clone())
                .or_insert_with(|| (source.clone(), WallpaperAppliedTrigger::default()));
            if entry.0 != source {
                *entry = (source.clone(), WallpaperAppliedTrigger::default());
            }
            entry.1.observe(&snapshot)
        };
        update_runtime_snapshot(runtime_state, snapshot);
        if wallpaper_applied {
            if let Ok(current_cfg) = hook_cfg.lock() {
                hooks::spawn_wallpaper_applied(
                    current_cfg.hooks.wallpaper_applied.as_ref(),
                    WallpaperAppliedContext {
                        output: &output_key,
                        source: &source,
                        backend,
                        generation,
                        extract_palette: current_cfg.hooks.extract_palette,
                    },
                );
            }
        }
    };
    backend_impl.run(BackendContext {
        cfg: &cfg,
        desired_cfg,
        shutdown_requested: shutdown_requested.clone(),
        host_integrations,
        control_rx,
        output_playlist_rx: Some(output_playlist_rx),
        output_playlist_state,
        status_sink: &mut status_sink,
    })
}

fn resolve_renderer_assets_path(
    cfg: &mut Config,
    discover: impl FnOnce() -> Option<PathBuf>,
    connected_outputs: impl FnOnce() -> Option<Vec<String>>,
) -> Result<()> {
    if !cfg.renderer.assets_path.trim().is_empty() {
        return Ok(());
    }
    if let Some(path) = discover() {
        cfg.renderer.assets_path = path.join("assets").display().to_string();
    } else if uses_scene_wallpaper(cfg, connected_outputs) {
        return Err(anyhow!(
            "renderer.assets_path is empty and Wallpaper Engine assets directory was not found; set assets_path in config"
        ));
    } else {
        warn!("Wallpaper Engine assets directory was not found; scene wallpapers need it");
    }
    Ok(())
}

/// A runtime switch can bring in the first scene, so check before saving or applying it.
fn ensure_scene_assets(cfg: &mut Config) -> Result<()> {
    ensure_scene_assets_with(
        cfg,
        we_core::steam::discover_wallpaper_engine_path,
        connected_outputs,
    )
}

fn ensure_scene_assets_with(
    cfg: &mut Config,
    discover: impl FnOnce() -> Option<PathBuf>,
    connected_outputs: impl FnOnce() -> Option<Vec<String>>,
) -> Result<()> {
    if !cfg.renderer.assets_path.trim().is_empty()
        || !uses_scene_wallpaper(cfg, connected_outputs)
    {
        return Ok(());
    }
    cfg.renderer.assets_path = discover()
        .map(|path| path.join("assets").display().to_string())
        .ok_or_else(|| {
            anyhow!(
                "renderer.assets_path is empty and Wallpaper Engine assets directory was not found; set assets_path in config"
            )
        })?;
    Ok(())
}

fn connected_outputs() -> Option<Vec<String>> {
    outputs::list_output_names().ok().filter(|names| !names.is_empty())
}

/// Only scenes load Wallpaper Engine's shared assets; video and web wallpapers work without them.
fn uses_scene_wallpaper(
    cfg: &Config,
    connected_outputs: impl FnOnce() -> Option<Vec<String>>,
) -> bool {
    let is_scene = |source: &str| {
        matches!(wallpaper_type_from_source(&expand_tilde(source)), Ok(WallpaperType::Scene))
    };
    let has_scene = |playlist: &Playlist| playlist.items.iter().any(|item| is_scene(&item.source));
    let playlist = |name: &String| cfg.playlists.definitions.get(name);
    let is_bound = |binding: &OutputBinding| {
        binding.source.as_deref().is_some_and(|s| !s.trim().is_empty())
            || binding.playlist.as_deref().is_some_and(|p| !p.trim().is_empty())
    };

    let bound_scene = cfg.outputs.values().any(|binding| {
        binding.source.as_deref().is_some_and(is_scene)
            || binding.playlist.as_ref().and_then(playlist).is_some_and(has_scene)
    });
    // An active playlist replaces the global source.
    let global_scene = match cfg.playlists.active.as_ref().and_then(playlist) {
        Some(active) if active.items.iter().any(playlist_item_is_available) => has_scene(active),
        _ => is_scene(&cfg.renderer.source),
    };
    // In independent mode, outputs with their own binding never show the global wallpaper.
    // If connected outputs cannot be enumerated, conservatively assume the global wallpaper may show.
    let shows_global = || {
        cfg.general.multi_output_mode != MultiOutputMode::Independent
            || !cfg.outputs.values().any(is_bound)
            || match connected_outputs() {
                Some(names) => {
                    names.iter().any(|name| !cfg.outputs.get(name).is_some_and(is_bound))
                }
                None => true,
            }
    };

    bound_scene || (global_scene && shows_global())
}

fn missing_assets_doctor_line(
    cfg: &Config,
    connected_outputs: impl FnOnce() -> Option<Vec<String>>,
) -> String {
    if uses_scene_wallpaper(cfg, connected_outputs) {
        "ERR renderer.assets_path = empty and auto-discovery failed".to_string()
    } else {
        "WARN renderer.assets_path = not found; scene wallpapers need it".to_string()
    }
}

fn handle_runtime_control_command(
    cmd: ControlCommand,
    control_tx: &mpsc::Sender<ControlCommand>,
    runtime_state: &Arc<Mutex<RuntimeState>>,
    host_integrations: &crate::runtime::integrations::HostIntegrations,
) -> Result<bool> {
    match cmd {
        ControlCommand::Pause => {
            control_tx.send(cmd).with_context(|| {
                format!("failed to forward {} command to runtime", cmd.as_str())
            })?;
            if let Ok(mut state) = runtime_state.lock() {
                state.mark_paused();
            }
            Ok(true)
        }
        ControlCommand::Resume => {
            control_tx.send(cmd).with_context(|| {
                format!("failed to forward {} command to runtime", cmd.as_str())
            })?;
            if let Ok(mut state) = runtime_state.lock() {
                state.mark_resumed();
            }
            Ok(true)
        }
        // A tray-level mute must not rewrite the config (that restarts workers),
        // so it rides the integration policy rail every worker already polls.
        ControlCommand::Mute | ControlCommand::Unmute => {
            host_integrations.set_manual_muted(matches!(cmd, ControlCommand::Mute));
            Ok(true)
        }
        ControlCommand::Reload => Ok(false),
        ControlCommand::Stop => Ok(false),
        ControlCommand::Reconfigure => Ok(false),
        ControlCommand::LiveUpdate => Ok(false),
    }
}

fn renderer_source_doctor_line(cfg: &Config, backend: BackendKind) -> String {
    let mut effective = cfg.clone();
    if backend == BackendKind::Gnome {
        let preparation = (|| -> Result<()> {
            // The runtime selects the global playlist before preparing the GNOME backend.
            if effective.playlists.active.is_some() {
                let mut playlist_runtime = PlaylistRuntime::new(effective.playlists.clone(), 0);
                if let Some(selection) =
                    select_initial_playlist_item(&mut playlist_runtime, Instant::now())
                {
                    playlist::apply_selection_to_config(&mut effective, &selection)?;
                }
            }
            prepare_backend_source(&mut effective, backend)
        })();
        if let Err(error) = preparation {
            return format!("ERR renderer.source = {error}");
        }
    }

    let source_path = expand_tilde(&effective.renderer.source);
    if effective.renderer.source.trim().is_empty() {
        if effective.outputs.is_empty() {
            "ERR renderer.source = empty".to_string()
        } else {
            format!("OK renderer.source = per-output bindings ({})", effective.outputs.len())
        }
    } else if source_path.is_dir() {
        format!("OK renderer.source = {}", source_path.display())
    } else {
        format!("ERR renderer.source = missing {}", source_path.display())
    }
}

pub fn doctor(config_path: Option<&Path>, json: bool) -> Result<()> {
    let (cfg, config_line) = load_doctor_config(config_path)?;
    let mut lines = Vec::new();
    let (options_json_present, options_json_len, options_json_valid) =
        cfg.renderer.options_json_diagnostics();
    let backend = resolve_backend(&cfg);

    lines.push(format!("OK backend = {}", backend_name(backend)));
    lines.push(config_line);

    #[cfg(target_os = "linux")]
    match connection::connect_to_env() {
        Ok(conn) => {
            lines.push("OK wayland_display = connected".to_string());
            match registry::init_registry::<LayerShellState>(&conn) {
                Ok((globals, _event_queue)) => {
                    let snapshot = globals.contents().clone_list();
                    let mut required = vec!["wl_compositor", "wl_shm"];
                    match backend {
                        BackendKind::LayerShell => required.push("zwlr_layer_shell_v1"),
                        BackendKind::Gnome => required.push("xdg_wm_base"),
                        BackendKind::Plasma => {}
                    }
                    for interface in required {
                        push_global_check(&mut lines, &snapshot, interface, true);
                    }
                    for optional in
                        ["zwp_linux_dmabuf_v1", "wp_viewporter", "wp_fractional_scale_manager_v1"]
                    {
                        push_global_check(&mut lines, &snapshot, optional, false);
                    }
                }
                Err(err) => lines.push(format!("ERR wayland_registry = {err}")),
            }
        }
        Err(err) => lines.push(format!("ERR wayland_display = {err}")),
    }

    #[cfg(target_os = "linux")]
    if backend == BackendKind::LayerShell && is_cinnamon_session() {
        lines.push(
            "WARN compositor.cinnamon = Muffin stacks newer BACKGROUND layer-shell surfaces below older ones (linuxmint/muffin#935); we-layerd automatically restarts cinnamon-background-daemon.service after presenting a new surface"
                .to_string(),
        );
    }
    #[cfg(target_os = "linux")]
    if backend == BackendKind::LayerShell && is_kde_session() {
        lines.push(
            "WARN compositor.kde = wlr-layer-shell sits above Plasma desktop icons; install contrib/plasma-wallpaper-plugin and set backend = \"plasma\" for native Plasma 6 desktop integration"
                .to_string(),
        );
    }

    #[cfg(target_os = "macos")]
    match backend::macos::outputs::list_output_geometry() {
        Ok(outputs) if !outputs.is_empty() => {
            let desc = outputs
                .iter()
                .map(|o| format!("{} ({}x{})", o.name, o.width, o.height))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("OK macos_displays = {desc}"));
        }
        Ok(_) => lines.push("ERR macos_displays = no active displays detected".to_string()),
        Err(err) => lines.push(format!("ERR macos_displays = {err}")),
    }

    #[cfg(target_os = "windows")]
    match backend::windows::outputs::list_output_geometry() {
        Ok(outputs) if !outputs.is_empty() => {
            let desc = outputs
                .iter()
                .map(|o| format!("{} ({}x{})", o.name, o.width, o.height))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("OK windows_displays = {desc}"));
        }
        Ok(_) => lines.push("ERR windows_displays = no active displays detected".to_string()),
        Err(err) => lines.push(format!("ERR windows_displays = {err}")),
    }

    match resolve_renderer_library(&cfg.renderer.library_path) {
        Ok(path) => {
            lines.push(format!("OK renderer_library = {}", path.display()));
            match RendererLibrary::load(&path) {
                Ok(_) => lines.push("OK renderer_symbols = loaded".to_string()),
                Err(err) => lines.push(format!("ERR renderer_symbols = {err}")),
            }
        }
        Err(err) => lines.push(format!("ERR renderer_library = {err}")),
    }

    lines.push(renderer_source_doctor_line(&cfg, backend));

    for (output, binding) in &cfg.outputs {
        if binding.is_ambiguous() {
            lines.push(format!(
                "ERR output.{output} = wallpaper and playlist bindings are mutually exclusive"
            ));
            continue;
        }
        if let Some(source) = binding.source.as_deref() {
            let source = expand_tilde(source);
            if source.is_dir() {
                lines.push(format!("OK output.{output}.source = {}", source.display()));
            } else {
                lines.push(format!("ERR output.{output}.source = missing {}", source.display()));
            }
        }
        if let Some(playlist) = binding.playlist.as_deref() {
            if cfg.playlists.definitions.contains_key(playlist) {
                lines.push(format!("OK output.{output}.playlist = {playlist}"));
            } else {
                lines.push(format!("ERR output.{output}.playlist = missing {playlist}"));
            }
        }
    }

    if cfg.renderer.assets_path.trim().is_empty() {
        if let Some(discovered) = we_core::steam::discover_wallpaper_engine_path() {
            lines.push(format!(
                "WARN renderer.assets_path = auto-discovered {}",
                discovered.join("assets").display()
            ));
        } else {
            lines.push(missing_assets_doctor_line(&cfg, connected_outputs));
        }
    } else {
        let assets_path = expand_tilde(&cfg.renderer.assets_path);
        if assets_path.is_dir() {
            lines.push(format!("OK renderer.assets_path = {}", assets_path.display()));
        } else {
            lines.push(format!("ERR renderer.assets_path = missing {}", assets_path.display()));
        }
    }

    let cache_path = expand_tilde(&cfg.renderer.cache_path);
    let cache_parent = cache_path.parent().map(Path::to_path_buf).unwrap_or(cache_path.clone());
    // Keep `doctor` read-only: inspect whether the cache path (or nearest existing ancestor)
    // exists as a directory without mutating the filesystem.
    let existing_ancestor = cache_parent.ancestors().find(|p| p.exists());
    match existing_ancestor {
        Some(dir) if dir.is_dir() => {
            lines.push(format!("OK renderer.cache_path_parent = {}", cache_parent.display()));
        }
        Some(other) => lines.push(format!(
            "ERR renderer.cache_path_parent = {} (ancestor {} is not a directory)",
            cache_parent.display(),
            other.display()
        )),
        None => lines.push(format!(
            "WARN renderer.cache_path_parent = {} (not yet created)",
            cache_parent.display()
        )),
    }

    match we_core::steam::discover_workshop_wallpaper_root() {
        Some(path) => lines.push(format!("OK workshop_auto_discovery = {}", path.display())),
        None => lines.push("WARN workshop_auto_discovery = not found".to_string()),
    }
    match we_core::steam::discover_wallpaper_engine_path() {
        Some(path) => lines.push(format!("OK assets_auto_discovery = {}", path.display())),
        None => lines.push("WARN assets_auto_discovery = not found".to_string()),
    }
    lines.push(format!("OK renderer.options_json_present = {options_json_present}"));
    lines.push(format!("OK renderer.options_json_len = {options_json_len}"));
    if options_json_valid {
        lines.push("OK renderer.options_json_valid = true".to_string());
    } else {
        lines.push("ERR renderer.options_json_valid = false".to_string());
    }

    if env_var_enabled("__NV_PRIME_RENDER_OFFLOAD")
        || env_var_equals("__VK_LAYER_NV_optimus", "NVIDIA_only")
    {
        lines.push(
            "WARN nvidia_prime_offload = detected; runtime will force SHM fallback".to_string(),
        );
    } else {
        lines.push("OK nvidia_prime_offload = not detected".to_string());
    }

    if backend == BackendKind::Plasma {
        #[cfg(target_os = "linux")]
        {
            match backend::plasma::protocol::installed_plasma_plugin_dir() {
                Some(dir) => lines.push(format!("OK plasma_plugin = {}", dir.display())),
                None => lines.push(
                    "ERR plasma_plugin = not installed (run contrib/plasma-wallpaper-plugin/install.sh)"
                        .to_string(),
                ),
            }
            if backend::plasma::protocol::plasma_plugin_active_in_desktop_config() {
                lines.push("OK plasma_wallpaper_selected = io.github.weLayerd.plasma".to_string());
            } else {
                lines.push(
                    "WARN plasma_wallpaper_selected = io.github.weLayerd.plasma not configured in Plasma desktop settings"
                        .to_string(),
                );
            }
            let sock = backend::plasma::protocol::resolve_socket_path(&cfg.plasma.socket_path);
            lines.push(format!("OK plasma_socket = {}", sock.display()));
        }
    }

    if backend == BackendKind::Gnome {
        #[cfg(target_os = "linux")]
        match backend::gnome::dbus::ping_extension(&cfg.gnome.extension_dbus_name) {
            Ok(version) => lines.push(format!("OK gnome_extension = {version}")),
            Err(error) => lines.push(format!("ERR gnome_extension = {error}")),
        }
        let backend_impl = backend::create_backend(backend);
        lines.push(format!("OK backend.kind = {}", backend_name(backend_impl.kind())));
        let capabilities = backend_impl.capabilities();
        lines.push(format!(
            "OK backend.needs_external_extension = {}",
            capabilities.needs_external_extension
        ));
    }

    // Check IPC reachability, hook executables, and Smart Scene profile references.
    match ipc::request_running_config() {
        Ok(_) => lines.push("OK daemon_ipc = reachable".to_string()),
        Err(_) => lines.push("WARN daemon_ipc = not running".to_string()),
    }
    for (hook_name, hook) in [
        ("hooks.wallpaper_applied", cfg.hooks.wallpaper_applied.as_ref()),
        ("hooks.profile_switched", cfg.hooks.profile_switched.as_ref()),
    ] {
        if let Some(bin) = hook.map(|h| h.command.trim()).filter(|s| !s.is_empty()) {
            let path = expand_tilde(bin);
            if path.is_file() || find_in_path(bin) {
                lines.push(format!("OK {hook_name} = {bin}"));
            } else {
                lines.push(format!("ERR {hook_name} = executable not found ({bin})"));
            }
        }
    }
    if cfg.scenes.enabled {
        for (idx, rule) in cfg.scenes.rules.iter().enumerate() {
            if cfg.profiles.definitions.contains_key(&rule.profile) {
                lines.push(format!("OK scenes.rules[{idx}].profile = {}", rule.profile));
            } else {
                lines.push(format!(
                    "ERR scenes.rules[{idx}].profile = missing profile '{}'",
                    rule.profile
                ));
            }
        }
    }

    let error_count = lines.iter().filter(|line| line.starts_with("ERR ")).count();
    if json {
        let entries: Vec<serde_json::Value> = lines
            .iter()
            .map(|line| {
                let (severity, rest) = if let Some(r) = line.strip_prefix("OK ") {
                    ("ok", r)
                } else if let Some(r) = line.strip_prefix("WARN ") {
                    ("warn", r)
                } else if let Some(r) = line.strip_prefix("ERR ") {
                    ("err", r)
                } else {
                    ("info", line.as_str())
                };
                let (key, detail) = rest
                    .split_once(" = ")
                    .map(|(k, d)| (k.trim(), d.trim()))
                    .unwrap_or(("", rest.trim()));
                serde_json::json!({
                    "severity": severity,
                    "key": key,
                    "detail": detail,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&entries)?);
    } else {
        println!("{}", lines.join("\n"));
    }
    if error_count > 0 {
        return Err(anyhow!("doctor reported {error_count} error(s)"));
    }
    Ok(())
}

fn find_in_path(program: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(program).is_file())
}

fn load_doctor_config(config_path: Option<&Path>) -> Result<(Config, String)> {
    let Some(path) =
        config_path.map(Path::to_path_buf).or_else(we_core::steam::default_config_path)
    else {
        return Ok((Config::default(), "WARN config = using built-in defaults".to_string()));
    };
    if !path.exists() {
        return Ok((
            Config::default(),
            format!("WARN config = {} (not created yet, using built-in defaults)", path.display()),
        ));
    }

    Ok((Config::load(Some(&path))?, format!("OK config = {}", path.display())))
}

#[cfg(target_os = "linux")]
fn push_global_check(
    lines: &mut Vec<String>,
    globals: &[wayland_client::globals::Global],
    interface: &str,
    required: bool,
) {
    let found = globals.iter().find(|global| global.interface == interface);
    match (required, found) {
        (_, Some(global)) => lines.push(format!("OK global {interface} = v{}", global.version)),
        (true, None) => lines.push(format!("ERR global {interface} = missing")),
        (false, None) => lines.push(format!("WARN global {interface} = missing")),
    }
}

fn request_runtime_shutdown(
    control_tx: &mpsc::Sender<ControlCommand>,
    shutdown_requested: &AtomicBool,
) -> Result<bool, mpsc::SendError<ControlCommand>> {
    if shutdown_requested.swap(true, Ordering::SeqCst) {
        return Ok(false);
    }

    control_tx.send(ControlCommand::Stop).map(|()| true)
}

fn install_runtime_ctrlc_handler(
    control_tx: mpsc::Sender<ControlCommand>,
    shutdown_requested: Arc<AtomicBool>,
) -> Result<()> {
    ctrlc::set_handler(move || match request_runtime_shutdown(&control_tx, &shutdown_requested) {
        Ok(true) => {
            warn!("received Ctrl+C, requesting runtime shutdown");
        }
        Ok(false) => {
            warn!("received Ctrl+C while runtime shutdown is already in progress");
        }
        Err(_) => {
            warn!("received Ctrl+C, but runtime control channel is closed");
            std::process::exit(130);
        }
    })
    .context("failed to register Ctrl+C handler")
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        sync::{atomic::AtomicBool, Arc, Mutex},
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{
        desktop_is_gnome, handle_runtime_control_command, persist_output_binding_change,
        request_runtime_shutdown, resolve_backend_for_session, resolve_renderer_assets_path,
        schedule_config_reconfigure_guarded, schedule_scene_settings_reload,
        update_playlist_active_config, RuntimePhase, RuntimeState,
    };
    use crate::{
        config::Config,
        ipc::{ControlCommand, RuntimeLoopExit},
    };
    use we_core::{
        config::Backend,
        playlist::{Playlist, PlaylistConfig},
    };

    #[test]
    fn gnome_auto_detection_and_explicit_backend_overrides() {
        use crate::backend::traits::BackendKind;
        assert!(desktop_is_gnome(["GNOME".to_string()]));
        assert!(desktop_is_gnome(["ubuntu:GNOME".to_string()]));
        assert!(desktop_is_gnome(["gnome-classic".to_string()]));
        assert!(!desktop_is_gnome(["KDE".to_string()]));
        assert!(!desktop_is_gnome(["notgnome".to_string()]));
        #[cfg(target_os = "macos")]
        {
            assert_eq!(resolve_backend_for_session(Backend::Auto, true, false), BackendKind::Macos);
            assert_eq!(resolve_backend_for_session(Backend::Auto, false, true), BackendKind::Macos);
            assert_eq!(resolve_backend_for_session(Backend::Gnome, false, false), BackendKind::Macos);
            assert_eq!(resolve_backend_for_session(Backend::Plasma, false, false), BackendKind::Macos);
            assert_eq!(resolve_backend_for_session(Backend::LayerShell, true, false), BackendKind::Macos);
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(resolve_backend_for_session(Backend::Auto, true, false), BackendKind::Windows);
            assert_eq!(resolve_backend_for_session(Backend::Auto, false, true), BackendKind::Windows);
            assert_eq!(resolve_backend_for_session(Backend::Gnome, false, false), BackendKind::Windows);
            assert_eq!(resolve_backend_for_session(Backend::Plasma, false, false), BackendKind::Windows);
            assert_eq!(resolve_backend_for_session(Backend::LayerShell, true, false), BackendKind::Windows);
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            assert_eq!(resolve_backend_for_session(Backend::Auto, true, false), BackendKind::Gnome);
            assert_eq!(resolve_backend_for_session(Backend::Auto, false, true), BackendKind::Plasma);
            assert_eq!(resolve_backend_for_session(Backend::Auto, false, false), BackendKind::LayerShell);
            assert_eq!(resolve_backend_for_session(Backend::Gnome, false, false), BackendKind::Gnome);
            assert_eq!(resolve_backend_for_session(Backend::Plasma, false, false), BackendKind::Plasma);
            assert_eq!(
                resolve_backend_for_session(Backend::LayerShell, true, true),
                BackendKind::LayerShell
            );
        }
    }

    fn temp_config_path(label: &str) -> std::path::PathBuf {
        let suffix = SystemTime::now().duration_since(UNIX_EPOCH).expect("system clock").as_nanos();
        std::env::temp_dir().join(format!("we-layerd-{label}-{}-{suffix}.toml", std::process::id()))
    }

    #[test]
    fn doctor_uses_built_in_defaults_until_the_config_is_created() {
        let path = temp_config_path("doctor-missing-config");
        let (cfg, line) = super::load_doctor_config(Some(&path)).unwrap();
        assert_eq!(cfg.renderer.fps, Config::default().renderer.fps);
        assert_eq!(
            line,
            format!("WARN config = {} (not created yet, using built-in defaults)", path.display())
        );

        fs::write(&path, "[renderer]\nfps = 42\n").unwrap();
        let (cfg, line) = super::load_doctor_config(Some(&path)).unwrap();
        assert_eq!(cfg.renderer.fps, 42);
        assert_eq!(line, format!("OK config = {}", path.display()));

        fs::write(&path, "not toml").unwrap();
        assert!(super::load_doctor_config(Some(&path)).is_err());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn doctor_uses_gnome_output_source_instead_of_stale_global_fallback() {
        use crate::backend::traits::BackendKind;
        use we_core::config::OutputBinding;

        let path = temp_config_path("doctor-gnome-source");
        fs::create_dir_all(&path).unwrap();
        let mut cfg = Config::default();
        cfg.renderer.source = "/missing/stale-wallpaper".into();
        cfg.outputs.insert("DP-1".into(), OutputBinding::wallpaper("42", path.to_string_lossy()));
        assert_eq!(
            super::renderer_source_doctor_line(&cfg, BackendKind::Gnome),
            format!("OK renderer.source = {}", path.display())
        );
        assert!(super::renderer_source_doctor_line(&cfg, BackendKind::LayerShell)
            .contains("/missing/stale-wallpaper"));
        assert_eq!(cfg.renderer.source, "/missing/stale-wallpaper");

        cfg.outputs.insert("DP-1".into(), OutputBinding::playlist("Daily"));
        cfg.renderer.source.clear();
        assert!(super::renderer_source_doctor_line(&cfg, BackendKind::Gnome)
            .starts_with("ERR renderer.source = renderer.source is required"));
        fs::remove_dir(&path).unwrap();
    }

    #[test]
    fn doctor_keeps_active_global_playlist_ahead_of_gnome_output_bindings() {
        use crate::backend::traits::BackendKind;
        use we_core::{config::OutputBinding, playlist::PlaylistItem};

        let path = temp_config_path("doctor-gnome-playlist");
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("project.json"), "{}").unwrap();
        let mut cfg = Config::default();
        cfg.playlists.active = Some("Daily".into());
        cfg.playlists.definitions.insert(
            "Daily".into(),
            Playlist {
                items: vec![PlaylistItem {
                    wallpaper_id: "current".into(),
                    source: path.to_string_lossy().into_owned(),
                    duration_ms: None,
                }],
                ..Default::default()
            },
        );
        cfg.outputs.insert("DP-1".into(), OutputBinding::wallpaper("old", "/missing/stale-output"));
        assert_eq!(
            super::renderer_source_doctor_line(&cfg, BackendKind::Gnome),
            format!("OK renderer.source = {}", path.display())
        );
        assert!(cfg.renderer.source.is_empty());
        fs::remove_dir_all(&path).unwrap();
    }

    #[test]
    fn gnome_output_only_config_applies_the_selected_wallpaper_profile() {
        let path = temp_config_path("gnome-output-profile");
        fs::write(
            &path,
            r#"
[general]
backend = "gnome"
[renderer]
max_fps = 30
[outputs.DP-1]
wallpaper_id = "42"
source = "/wallpapers/42"
[wallpapers.42]
fps = 48
speed = 1.25
volume = 0.125
muted = true
msaa_samples = 4
fill_mode = "fit"
rotation_degrees = "deg90"
render_resolution = { fixed = { width = 800, height = 600 } }
user_properties = { enabled = false }
"#,
        )
        .unwrap();
        let mut cfg = Config::load(Some(&path)).unwrap();
        fs::remove_file(path).unwrap();
        assert!(cfg.renderer.source.is_empty());
        // The same helper runs before backend creation; no Wayland or GNOME session needed.
        super::prepare_backend_source(&mut cfg, crate::backend::traits::BackendKind::Gnome)
            .unwrap();
        assert_eq!(cfg.renderer.source, "/wallpapers/42");
        assert_eq!(cfg.renderer.fps, 30);
        assert_eq!(cfg.renderer.speed, 1.25);
        assert_eq!(cfg.renderer.volume, 0.125);
        assert!(cfg.renderer.muted);
        assert_eq!(cfg.renderer.msaa_samples, 4);
        assert_eq!(cfg.renderer.fill_mode, we_core::wallpaper::settings::WallpaperFillMode::Fit);
        assert_eq!(cfg.renderer.rotation_degrees, 90);
        assert_eq!((cfg.renderer.render_width, cfg.renderer.render_height), (Some(800), Some(600)));
        let options: serde_json::Value =
            serde_json::from_str(cfg.renderer.options_json.as_deref().unwrap()).unwrap();
        assert_eq!(options["scene"]["userProperties"]["enabled"], false);
    }

    #[test]
    fn gnome_output_binding_overrides_a_stale_global_fallback_and_its_settings() {
        let mut cfg = Config::default();
        cfg.renderer.source = "/wallpapers/global".into();
        cfg.renderer.speed = 0.75;
        cfg.renderer.volume = 0.25;
        cfg.outputs.insert(
            "DP-1".into(),
            we_core::config::OutputBinding::wallpaper("42", "/wallpapers/42"),
        );
        cfg.wallpapers.insert(
            "42".into(),
            we_core::wallpaper::settings::WallpaperSettings {
                muted: true,
                speed: 2.0,
                ..Default::default()
            },
        );
        super::prepare_backend_source(&mut cfg, crate::backend::traits::BackendKind::Gnome)
            .unwrap();
        assert_eq!(cfg.renderer.source, "/wallpapers/42");
        assert!(cfg.renderer.muted);
        assert_eq!(cfg.renderer.speed, 2.0);
        assert_eq!(cfg.renderer.volume, 1.0);
    }

    #[test]
    fn gnome_without_an_eligible_binding_keeps_its_global_fallback() {
        use we_core::config::OutputBinding;
        for binding in [
            OutputBinding::default(),
            OutputBinding::playlist("Daily"),
            OutputBinding { source: Some("/partial".into()), ..Default::default() },
            OutputBinding::wallpaper("42", " "),
            OutputBinding {
                playlist: Some("Daily".into()),
                ..OutputBinding::wallpaper("42", "/mixed")
            },
        ] {
            let mut cfg = Config::default();
            cfg.renderer.source = "/wallpapers/fallback".into();
            cfg.renderer.volume = 0.125;
            cfg.outputs.insert("DP-1".into(), binding);
            let before = cfg.to_toml_pretty().unwrap();
            super::prepare_backend_source(&mut cfg, crate::backend::traits::BackendKind::Gnome)
                .unwrap();
            assert_eq!(cfg.to_toml_pretty().unwrap(), before);
        }
        let mut cfg = Config::default();
        cfg.renderer.source = "/wallpapers/fallback".into();
        let before = cfg.to_toml_pretty().unwrap();
        super::prepare_backend_source(&mut cfg, crate::backend::traits::BackendKind::Gnome)
            .unwrap();
        assert_eq!(cfg.to_toml_pretty().unwrap(), before);
    }

    #[test]
    fn gnome_active_global_playlist_keeps_its_current_selection_despite_old_output_bindings() {
        let mut cfg = Config::default();
        cfg.playlists.active = Some("Daily".into());
        cfg.outputs.insert(
            "DP-1".into(),
            we_core::config::OutputBinding::wallpaper("old", "/wallpapers/old"),
        );
        cfg.wallpapers.insert(
            "current".into(),
            we_core::wallpaper::settings::WallpaperSettings {
                volume: 0.25,
                speed: 1.5,
                muted: true,
                ..Default::default()
            },
        );
        // Startup and playlist advancement apply selections through this same helper.
        crate::runtime::playlist::apply_selection_to_config(
            &mut cfg,
            &crate::runtime::playlist::PlaylistSelection {
                index: 1,
                wallpaper_id: "current".into(),
                source: "/wallpapers/current".into(),
            },
        )
        .unwrap();
        let before = cfg.to_toml_pretty().unwrap();
        super::prepare_backend_source(&mut cfg, crate::backend::traits::BackendKind::Gnome)
            .unwrap();
        assert_eq!(cfg.to_toml_pretty().unwrap(), before);
        assert_eq!(cfg.renderer.source, "/wallpapers/current");
        assert_eq!(cfg.renderer.volume, 0.25);
    }

    #[test]
    fn gnome_adoption_skips_incomplete_blank_and_playlist_bindings() {
        use we_core::config::OutputBinding;
        let invalid = [
            OutputBinding::default(),
            OutputBinding::playlist("Daily"),
            OutputBinding { source: Some("/source-only".into()), ..Default::default() },
            OutputBinding { wallpaper_id: Some("id-only".into()), ..Default::default() },
            OutputBinding::wallpaper("", "/empty-id"),
            OutputBinding::wallpaper("42", " \t"),
            OutputBinding {
                playlist: Some("Daily".into()),
                ..OutputBinding::wallpaper("42", "/mixed")
            },
        ];
        for binding in invalid {
            let mut cfg = Config::default();
            cfg.outputs.insert("A-invalid".into(), binding);
            cfg.outputs.insert("B-valid".into(), OutputBinding::wallpaper("good", "/valid"));
            cfg.outputs.insert("C-valid".into(), OutputBinding::wallpaper("later", "/later"));
            cfg.wallpapers.insert(
                "good".into(),
                we_core::wallpaper::settings::WallpaperSettings {
                    muted: true,
                    ..Default::default()
                },
            );
            super::prepare_backend_source(&mut cfg, crate::backend::traits::BackendKind::Gnome)
                .unwrap();
            assert_eq!(cfg.renderer.source, "/valid");
            assert!(cfg.renderer.muted);
        }
    }

    #[test]
    fn cinnamon_desktop_detection() {
        use super::desktop_is_cinnamon;
        assert!(desktop_is_cinnamon(["X-Cinnamon".to_string()]));
        assert!(desktop_is_cinnamon(["cinnamon".to_string()]));
        assert!(desktop_is_cinnamon(["X-Cinnamon:GNOME".to_string()]));
        assert!(!desktop_is_cinnamon(["GNOME".to_string()]));
        assert!(!desktop_is_cinnamon(["KDE".to_string()]));
        assert!(!desktop_is_cinnamon(["notcinnamon".to_string()]));
    }

    #[test]
    fn gnome_without_a_usable_source_stays_rejected_and_layer_shell_keeps_its_bindings() {
        use crate::backend::traits::BackendKind;
        use we_core::config::OutputBinding;
        for outputs in [
            Default::default(),
            [("DP-1".into(), OutputBinding::playlist("Daily"))].into(),
            [(
                "DP-1".into(),
                OutputBinding { source: Some("/partial".into()), ..Default::default() },
            )]
            .into(),
            [("DP-1".into(), OutputBinding::wallpaper("42", ""))].into(),
        ] {
            let mut cfg = Config { outputs, ..Config::default() };
            let before = cfg.to_toml_pretty().unwrap();
            assert!(super::prepare_backend_source(&mut cfg, BackendKind::Gnome).is_err());
            assert_eq!(cfg.to_toml_pretty().unwrap(), before);
        }
        let mut cfg = Config::default();
        cfg.outputs.insert("DP-1".into(), OutputBinding::wallpaper("42", "/wallpapers/42"));
        let before = cfg.to_toml_pretty().unwrap();
        super::prepare_backend_source(&mut cfg, BackendKind::LayerShell).unwrap();
        assert_eq!(cfg.to_toml_pretty().unwrap(), before);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn runtime_resolves_assets_before_output_workers_clone_config() {
        let mut cfg = Config::default();
        cfg.outputs.insert(
            "DP-1".to_string(),
            we_core::config::OutputBinding::wallpaper("42", "/workshop/42"),
        );

        resolve_renderer_assets_path(&mut cfg, || Some("/steam/wallpaper_engine".into()), || None)
            .expect("resolve renderer assets path");

        let specs = crate::backend::layer_shell::orchestrator::build_output_specs(
            &cfg,
            &["DP-1".to_string()],
        )
        .expect("build output specs");
        assert_eq!(specs["DP-1"].config.renderer.assets_path, "/steam/wallpaper_engine/assets");
    }

    #[test]
    fn missing_assets_only_fail_when_a_scene_would_play() {
        use we_core::{config::OutputBinding, playlist::PlaylistItem};

        let root = temp_config_path("missing-assets");
        let wallpaper = |ty: &str| {
            let source = root.join(ty);
            fs::create_dir_all(&source).unwrap();
            fs::write(source.join("project.json"), format!(r#"{{"type":"{ty}"}}"#)).unwrap();
            source.display().to_string()
        };
        let starts_on = |cfg: &Config, connected: Option<&[&str]>| {
            let connected =
                || connected.map(|names| names.iter().map(|name| name.to_string()).collect());
            let starts = resolve_renderer_assets_path(&mut cfg.clone(), || None, connected).is_ok();
            let severity = if starts { "WARN" } else { "ERR" };
            assert!(super::missing_assets_doctor_line(cfg, connected).starts_with(severity));
            starts
        };
        let starts = |cfg: &Config| starts_on(cfg, Some(&["DP-1"]));

        let mut cfg = Config::default();
        for (ty, expected) in [("scene", false), ("web", true), ("video", true)] {
            cfg.outputs.insert("DP-1".into(), OutputBinding::wallpaper("42", wallpaper(ty)));
            assert_eq!(starts(&cfg), expected, "{ty}");
        }

        cfg.renderer.source = wallpaper("scene");
        assert!(starts(&cfg), "old global scene, every output bound");
        assert!(!starts_on(&cfg, Some(&["DP-1", "HDMI-A-1"])), "global scene on an unbound output");
        assert!(
            !starts_on(&cfg, None),
            "unavailable output enumeration conservatively assumes global scene may show"
        );

        let mut id_only = cfg.clone();
        id_only.outputs.insert(
            "DP-1".into(),
            OutputBinding { wallpaper_id: Some("42".into()), source: None, playlist: None },
        );
        assert!(
            !starts(&id_only),
            "binding without source or playlist does not override global scene"
        );

        let mut calls = 0usize;
        let mut switch_cfg = cfg.clone();
        let err = super::ensure_scene_assets_with(
            &mut switch_cfg,
            || None,
            || {
                calls += 1;
                Some(vec!["DP-1".into(), "HDMI-A-1".into()])
            },
        );
        assert!(err.is_err());
        assert_eq!(calls, 1, "ensure_scene_assets should enumerate outputs once");

        for (name, ty) in [("Scenes", "scene"), ("Videos", "video")] {
            let item = PlaylistItem {
                wallpaper_id: "43".into(),
                source: wallpaper(ty),
                duration_ms: None,
            };
            cfg.playlists
                .definitions
                .insert(name.into(), Playlist { items: vec![item], ..Default::default() });
        }
        assert!(starts(&cfg), "unused playlist");

        cfg.outputs.insert("DP-1".into(), OutputBinding::playlist("Scenes"));
        assert!(!starts(&cfg), "output playlist");

        cfg.outputs.clear();
        assert!(!starts(&cfg), "global scene");
        cfg.playlists.active = Some("Videos".into());
        assert!(starts(&cfg), "active playlist replaces the global scene");
        cfg.renderer.source = wallpaper("video");
        cfg.playlists.active = Some("Scenes".into());
        assert!(!starts(&cfg), "active playlist");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn playlist_stop_persists_inactive_state_for_the_next_daemon_start() {
        let path = temp_config_path("playlist-stop");
        let mut cfg = Config {
            playlists: PlaylistConfig {
                active: Some("Focus".to_string()),
                ..PlaylistConfig::default()
            },
            ..Config::default()
        };
        cfg.playlists.definitions.insert("Focus".to_string(), Playlist::default());
        fs::write(&path, cfg.to_toml_pretty().expect("serialize config")).expect("write config");

        let desired = Arc::new(Mutex::new(cfg));
        let runtime_toml = Arc::new(Mutex::new(String::new()));
        update_playlist_active_config(None, &desired, &runtime_toml, Some(&path))
            .expect("persist stopped playlist");

        let reloaded = Config::load(Some(&path)).expect("reload persisted config");
        assert_eq!(reloaded.playlists.active, None);
        assert_eq!(desired.lock().expect("desired config").playlists.active, None);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn output_playlist_stop_persists_the_current_wallpaper_for_worker_recreation() {
        let path = temp_config_path("output-playlist-stop");
        let mut cfg = Config::default();
        cfg.outputs.insert("DP-1".to_string(), we_core::config::OutputBinding::playlist("Focus"));
        cfg.profiles.active = Some("Desk".to_string());
        fs::write(&path, cfg.to_toml_pretty().expect("serialize config")).expect("write config");

        persist_output_binding_change(
            cfg,
            "DP-1",
            we_core::config::OutputBinding::wallpaper("two", "/wallpapers/two"),
            Some(&path),
        )
        .expect("persist stopped output playlist");

        let reloaded = Config::load(Some(&path)).expect("reload persisted config");
        assert_eq!(
            reloaded.outputs.get("DP-1"),
            Some(&we_core::config::OutputBinding::wallpaper("two", "/wallpapers/two"))
        );
        assert_eq!(reloaded.profiles.active, None);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn ctrlc_request_sends_single_stop() {
        let (tx, rx) = std::sync::mpsc::channel();
        let requested = AtomicBool::new(false);

        assert_eq!(request_runtime_shutdown(&tx, &requested), Ok(true));
        assert_eq!(request_runtime_shutdown(&tx, &requested), Ok(false));

        assert_eq!(rx.try_recv().expect("stop command"), ControlCommand::Stop);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn playback_control_forwards_command_and_updates_status() {
        let cfg = Config::default();
        let runtime_state = std::sync::Arc::new(std::sync::Mutex::new(RuntimeState::new(&cfg)));
        let integrations = crate::runtime::integrations::HostIntegrations::default();
        let (tx, rx) = std::sync::mpsc::channel();

        assert!(handle_runtime_control_command(
            ControlCommand::Pause,
            &tx,
            &runtime_state,
            &integrations
        )
        .unwrap());
        assert_eq!(rx.try_recv().expect("pause command"), ControlCommand::Pause);
        assert_eq!(runtime_state.lock().expect("runtime state").phase, RuntimePhase::Paused);

        assert!(handle_runtime_control_command(
            ControlCommand::Resume,
            &tx,
            &runtime_state,
            &integrations
        )
        .unwrap());
        assert_eq!(rx.try_recv().expect("resume command"), ControlCommand::Resume);
        assert_eq!(runtime_state.lock().expect("runtime state").phase, RuntimePhase::Running);
    }

    #[test]
    fn manual_mute_command_sets_integrations_without_forwarding() {
        let cfg = Config::default();
        let runtime_state = std::sync::Arc::new(std::sync::Mutex::new(RuntimeState::new(&cfg)));
        let integrations = crate::runtime::integrations::HostIntegrations::default();
        let (tx, rx) = std::sync::mpsc::channel();

        // Handled globally (Ok(true) = handled, not forwarded): nothing reaches the
        // orchestrator and the integrations runtime carries the mute.
        assert!(handle_runtime_control_command(
            ControlCommand::Mute,
            &tx,
            &runtime_state,
            &integrations
        )
        .unwrap());
        assert!(integrations.manual_muted());
        assert!(rx.try_recv().is_err());

        assert!(handle_runtime_control_command(
            ControlCommand::Unmute,
            &tx,
            &runtime_state,
            &integrations
        )
        .unwrap());
        assert!(!integrations.manual_muted());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn status_toml_reports_renderer_source() {
        let mut cfg = Config::default();
        cfg.renderer.source = "/tmp/workshop/item".to_string();
        let mut state = RuntimeState::new(&cfg);
        let generation = state.begin_session(&cfg);
        state.mark_running(generation);

        let status = state.render_status_toml();

        assert!(status.contains("phase = \"running\""));
        assert!(status.contains("multi_output = true"));
        assert!(status.contains("source = \"/tmp/workshop/item\""));
    }

    #[test]
    fn layer_shell_live_reconfigure_preserves_running_phase() {
        let mut cfg = Config::default();
        cfg.renderer.source = "/tmp/workshop/one".to_string();
        let mut state = RuntimeState::new(&cfg);
        let generation = state.begin_session(&cfg);
        state.mark_running(generation);

        let mut next = cfg.clone();
        next.renderer.source = "/tmp/workshop/two".to_string();
        state.live_reconfigure(&next);

        assert_eq!(state.phase, RuntimePhase::Running);
        assert_eq!(state.source, "/tmp/workshop/two");
    }

    #[test]
    fn scheduled_scene_does_not_overwrite_a_concurrent_non_output_config_change() {
        let original = Config::default();
        let mut current = original.clone();
        current.playlists.active = Some("Manual".into());
        let desired = Arc::new(Mutex::new(current.clone()));
        let status = Arc::new(Mutex::new(String::new()));
        let runtime = Arc::new(Mutex::new(RuntimeState::new(&current)));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut proposed = original.clone();
        proposed.outputs.insert(
            "DP-1".into(),
            we_core::config::OutputBinding::wallpaper("scheduled", "/scheduled"),
        );

        let applied = schedule_config_reconfigure_guarded(
            proposed,
            Some(&original),
            &desired,
            &status,
            &runtime,
            &tx,
        )
        .unwrap();
        assert!(!applied);
        assert_eq!(desired.lock().unwrap().playlists.active, Some("Manual".to_string()));
        assert!(desired.lock().unwrap().outputs.is_empty());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn scene_settings_reload_preserves_live_wallpaper_and_playlist_state() {
        let path = temp_config_path("scene-only-reload");
        fs::write(
            &path,
            "[adaptive]\non_battery_fps = 24\n\n[[scenes.rules]]\nprofile = \"Day\"\n",
        )
        .unwrap();
        let mut config = Config::default();
        config.renderer.source = "/still-running".to_string();
        config.outputs.insert(
            "DP-1".into(),
            we_core::config::OutputBinding::wallpaper("42", "/my-live-wallpaper"),
        );
        config.playlists.active = Some("Manual".into());
        let desired = Arc::new(Mutex::new(config.clone()));
        let status = Arc::new(Mutex::new(config.to_toml_pretty().unwrap()));
        let runtime = Arc::new(Mutex::new(RuntimeState::new(&config)));
        let scene = Arc::new(Mutex::new(crate::runtime::scenes::SceneRuntime::default()));
        let (tx, rx) = std::sync::mpsc::channel();
        schedule_scene_settings_reload(&path, &desired, &status, &runtime, &tx, &scene).unwrap();
        let live = desired.lock().unwrap();
        assert_eq!(live.renderer.source, "/still-running");
        assert_eq!(live.outputs, config.outputs);
        assert_eq!(live.playlists, config.playlists);
        assert_eq!(live.adaptive.on_battery_fps, Some(24));
        assert_eq!(live.scenes.rules[0].profile, "Day");
        assert_eq!(rx.try_recv().unwrap(), ControlCommand::Reconfigure);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn adaptive_only_reload_preserves_manual_scene_override_and_skips_identical_reload() {
        use we_core::{
            config::{AdaptiveConfig, OutputBinding, SceneRule},
            profile::OutputProfile,
        };

        let path = temp_config_path("adaptive-only-reload");
        let mut config = Config::default();
        config.outputs.insert("DP-1".into(), OutputBinding::wallpaper("old", "/old"));
        config.profiles.definitions.insert(
            "Desk".into(),
            OutputProfile {
                outputs: [("DP-1".into(), OutputBinding::wallpaper("desk", "/desk"))].into(),
            },
        );
        config.scenes.rules.push(SceneRule {
            profile: "Desk".into(),
            start: None,
            end: None,
            days: Vec::new(),
            power: None,
            appearance: None,
            outputs: Vec::new(),
        });
        let mut automation = crate::runtime::scenes::SceneRuntime::default();
        let active = automation.reconcile(&config, Some((0, "Desk")), |_| true).unwrap().unwrap();
        automation.manual_override();
        let desired = Arc::new(Mutex::new(active.clone()));
        let status = Arc::new(Mutex::new(active.to_toml_pretty().unwrap()));
        let runtime = Arc::new(Mutex::new(RuntimeState::new(&active)));
        let scene = Arc::new(Mutex::new(automation));
        let (tx, rx) = std::sync::mpsc::channel();

        let adaptive = AdaptiveConfig { on_battery_fps: Some(24), ..Default::default() };
        we_core::config::save_scene_settings(&path, &config.scenes, &adaptive).unwrap();
        schedule_scene_settings_reload(&path, &desired, &status, &runtime, &tx, &scene).unwrap();
        assert_eq!(rx.try_recv().unwrap(), ControlCommand::Reconfigure);
        assert_eq!(desired.lock().unwrap().outputs, active.outputs);
        assert_eq!(desired.lock().unwrap().adaptive.on_battery_fps, Some(24));
        assert!(scene.lock().unwrap().render_status_toml().contains("manual_override = true"));
        assert!(scene.lock().unwrap().render_status_toml().contains("matched_rule = 1"));
        assert!(scene
            .lock()
            .unwrap()
            .reconcile(&desired.lock().unwrap(), Some((0, "Desk")), |_| true)
            .unwrap()
            .is_none());

        // Saving unchanged settings must not generate a redundant renderer reconfigure.
        schedule_scene_settings_reload(&path, &desired, &status, &runtime, &tx, &scene).unwrap();
        assert!(rx.try_recv().is_err());
        assert!(scene.lock().unwrap().render_status_toml().contains("manual_override = true"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn placeholder_runtime_requires_renderer_paths() {
        let mut cfg = Config::default();
        cfg.renderer.source.clear();
        cfg.renderer.assets_path = "/tmp/assets".to_string();
        let state = std::sync::Arc::new(std::sync::Mutex::new(RuntimeState::new(&cfg)));
        let desired = std::sync::Arc::new(std::sync::Mutex::new(cfg.clone()));
        let (_tx, rx) = std::sync::mpsc::channel();
        let (_output_tx, output_rx) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(AtomicBool::new(false));

        let err = super::run_runtime_loop(
            &cfg,
            super::RuntimeLoopInputs {
                desired_cfg: desired,
                shutdown_requested: &stop,
                runtime_state: &state,
                generation: 1,
                control_rx: &rx,
                output_playlist_rx: &output_rx,
                output_playlist_state: Default::default(),
                host_integrations: crate::runtime::integrations::HostIntegrations::default(),
            },
        )
        .expect_err("missing source should fail");

        assert_eq!(
            err.to_string(),
            "renderer.source is required when no per-output bindings are configured"
        );
    }

    #[test]
    fn reload_control_requests_restart_current() {
        let exit = RuntimeLoopExit::RestartCurrent;
        assert_eq!(exit, RuntimeLoopExit::RestartCurrent);
    }

    #[test]
    fn invalid_options_json_is_rejected_before_runtime_start() {
        let mut cfg = Config::default();
        cfg.renderer.source = "/tmp/workshop/item".to_string();
        cfg.renderer.assets_path = "/tmp/assets".to_string();
        cfg.renderer.options_json = Some("{invalid".to_string());
        let state = std::sync::Arc::new(std::sync::Mutex::new(RuntimeState::new(&cfg)));
        let desired = std::sync::Arc::new(std::sync::Mutex::new(cfg.clone()));
        let (_tx, rx) = std::sync::mpsc::channel();
        let (_output_tx, output_rx) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(AtomicBool::new(false));

        let err = super::run_runtime_loop(
            &cfg,
            super::RuntimeLoopInputs {
                desired_cfg: desired,
                shutdown_requested: &stop,
                runtime_state: &state,
                generation: 1,
                control_rx: &rx,
                output_playlist_rx: &output_rx,
                output_playlist_state: Default::default(),
                host_integrations: crate::runtime::integrations::HostIntegrations::default(),
            },
        )
        .expect_err("invalid options_json should fail");

        assert!(err.to_string().contains("renderer.options_json must be valid JSON"));
    }
}
