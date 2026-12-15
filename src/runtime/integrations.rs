use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use tracing::warn;
use we_core::config::{AdaptiveConfig, IntegrationsConfig, RuntimeRuleAction, SceneAppearance};
use we_renderer::MediaState;

use crate::config::Config;

use super::{
    appearance::detect_desktop_appearance,
    audio::{PulseAudioCapture, AUDIO_SPECTRUM_BINS},
    media::{self, MediaBridgeState},
    power::{detect_system_power_reading, PowerReading, PowerState},
    rules::{
        policies_for_outputs, ForeignToplevelMonitor, GnomeToplevelMonitor, RuleSet, RuntimePolicy,
        ToplevelActivity,
    },
    session::{LockStateMonitor, SessionState, WaylandIdleMonitor},
};
#[cfg(target_os = "windows")]
use super::rules::WindowsToplevelMonitor;

const INTEGRATION_SUPERVISOR_POLL: Duration = Duration::from_millis(50);
const INTEGRATION_SUPERVISOR_IDLE_POLL: Duration = Duration::from_millis(500);
const MEDIA_STALE_AFTER: Duration = Duration::from_secs(3);
const AUDIO_STALE_AFTER: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub(crate) struct OutputIntegrationSnapshot {
    pub(crate) media_generation: u64,
    pub(crate) media: MediaState,
    pub(crate) audio_generation: u64,
    pub(crate) audio: Arc<[f32]>,
    pub(crate) policy_generation: u64,
    pub(crate) policy: RuntimePolicy,
    pub(crate) fps_limit: Option<u32>,
}

#[derive(Debug, Clone)]
struct IntegrationState {
    media_generation: u64,
    media: MediaState,
    media_enabled: bool,
    media_available: bool,
    media_player: Option<String>,
    media_error: Option<String>,
    audio_generation: u64,
    audio: Arc<[f32]>,
    audio_enabled: bool,
    audio_available: bool,
    audio_source: String,
    audio_error: Option<String>,
    policy_generation: u64,
    manual_muted: bool,
    policies: BTreeMap<String, RuntimePolicy>,
    rules_enabled: bool,
    rules_available: bool,
    rules_error: Option<String>,
    adaptive: AdaptiveConfig,
    power_state: PowerState,
    battery_percent: Option<u8>,
    session_state: SessionState,
    appearance: Option<SceneAppearance>,
}

impl Default for IntegrationState {
    fn default() -> Self {
        Self {
            media_generation: 0,
            media: MediaState::default(),
            media_enabled: false,
            media_available: false,
            media_player: None,
            media_error: None,
            audio_generation: 0,
            audio: vec![0.0; AUDIO_SPECTRUM_BINS * 2].into(),
            audio_enabled: false,
            audio_available: false,
            audio_source: String::new(),
            audio_error: None,
            policy_generation: 0,
            manual_muted: false,
            policies: BTreeMap::new(),
            rules_enabled: false,
            rules_available: false,
            rules_error: None,
            adaptive: AdaptiveConfig::default(),
            power_state: PowerState::Unknown,
            battery_percent: None,
            session_state: SessionState::default(),
            appearance: None,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct HostIntegrations {
    state: Arc<Mutex<IntegrationState>>,
    /// Where the runtime mute is remembered, so a daemon restart does not silently unmute.
    mute_state_path: Arc<Option<PathBuf>>,
}

impl HostIntegrations {
    pub(crate) fn with_mute_state_path(mut self, path: Option<PathBuf>) -> Self {
        self.mute_state_path = Arc::new(path);
        self
    }

    /// Silence every output without touching the persisted config: the manual
    /// mute folds into the runtime policy that workers already react to, so
    /// no worker restarts and the mute survives playlist rewrites.
    pub(crate) fn set_manual_muted(&self, muted: bool) {
        {
            let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.manual_muted == muted {
                return;
            }
            state.manual_muted = muted;
            state.policy_generation = state.policy_generation.wrapping_add(1);
        }
        let Some(path) = self.mute_state_path.as_deref() else {
            return;
        };
        if let Err(error) = std::fs::write(path, if muted { "muted" } else { "unmuted" }) {
            warn!(%error, path = %path.display(), "failed to persist the runtime mute");
        }
    }

    /// Seed the mute from the previous run. Called once at startup: the tray mute is not part of
    /// the config, so without this a daemon restart would silently play audio again.
    pub(crate) fn restore_manual_mute(&self) {
        let Some(path) = self.mute_state_path.as_deref() else {
            return;
        };
        if std::fs::read_to_string(path).is_ok_and(|text| text.trim() == "muted") {
            let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            state.manual_muted = true;
            state.policy_generation = state.policy_generation.wrapping_add(1);
        }
    }

    /// Current manual-mute state, mirrored into the status TOML for the GUI and seeded into
    /// a new renderer session so a muted wallpaper never opens its audio device.
    pub(crate) fn manual_muted(&self) -> bool {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).manual_muted
    }
}

pub(crate) struct HostIntegrationRuntime {
    pub(crate) shared: HostIntegrations,
    handles: Vec<thread::JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
}

impl HostIntegrationRuntime {
    pub(crate) fn start(
        desired_cfg: Arc<Mutex<Config>>,
        shutdown: Arc<AtomicBool>,
        mute_state_path: Option<PathBuf>,
    ) -> Self {
        let shared = HostIntegrations::default().with_mute_state_path(mute_state_path);
        shared.restore_manual_mute();
        let handles = vec![
            spawn_media_collector(shared.clone(), desired_cfg.clone(), shutdown.clone()),
            spawn_audio_collector(shared.clone(), desired_cfg.clone(), shutdown.clone()),
            spawn_rule_collector(shared.clone(), desired_cfg.clone(), shutdown.clone()),
            spawn_power_collector(shared.clone(), desired_cfg.clone(), shutdown.clone()),
            spawn_session_collector(shared.clone(), desired_cfg, shutdown.clone()),
        ];
        Self { shared, handles, shutdown }
    }

    pub(crate) fn shutdown(self) {
        self.shutdown.store(true, Ordering::Relaxed);
        // PulseAudio simple reads and blocking D-Bus calls are owned by external libraries and may
        // not return promptly when their peer disappears. This runs only during daemon teardown:
        // reap collectors that already finished and detach the rest so external I/O cannot hold
        // the process exit path indefinitely.
        for handle in self.handles {
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

impl HostIntegrations {
    pub(crate) fn power_state(&self) -> PowerState {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).power_state
    }

    pub(crate) fn appearance(&self) -> Option<SceneAppearance> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).appearance
    }

    /// Returns `true` when host-level policies currently pause playback across the whole session
    /// (lockscreen, sleep, idle, battery/low-battery pause, or all-outputs window pause).
    pub(crate) fn is_globally_paused(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state
            .session_state
            .should_pause(state.adaptive.pause_on_lock, state.adaptive.pause_on_idle_secs.is_some())
        {
            return true;
        }
        if state.power_state == PowerState::Battery {
            if state.adaptive.on_battery == RuntimeRuleAction::Pause {
                return true;
            }
            if let (Some(threshold), Some(percent)) =
                (state.adaptive.low_battery_percent, state.battery_percent)
            {
                if percent <= threshold
                    && state.adaptive.effective_low_battery_action() == RuntimeRuleAction::Pause
                {
                    return true;
                }
            }
        }
        if state
            .policies
            .get(crate::runtime::rules::ALL_OUTPUTS_POLICY_KEY)
            .is_some_and(|policy| policy.pause)
        {
            return true;
        }
        !state.policies.is_empty() && state.policies.values().all(|policy| policy.pause)
    }

    pub(crate) fn snapshot_for_output(&self, output: &str) -> OutputIntegrationSnapshot {
        let state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut policy = state
            .policies
            .get(output)
            .or_else(|| state.policies.get(crate::runtime::rules::ALL_OUTPUTS_POLICY_KEY))
            .copied()
            .unwrap_or_default();
        if state.manual_muted {
            policy.mute = true;
        }
        if state
            .session_state
            .should_pause(state.adaptive.pause_on_lock, state.adaptive.pause_on_idle_secs.is_some())
        {
            policy.pause = true;
        }
        let fps_limit = if state.power_state == PowerState::Battery {
            match state.adaptive.on_battery {
                RuntimeRuleAction::Keep => {}
                RuntimeRuleAction::Mute => policy.mute = true,
                RuntimeRuleAction::Pause => policy.pause = true,
            }
            if let (Some(threshold), Some(percent)) =
                (state.adaptive.low_battery_percent, state.battery_percent)
            {
                if percent <= threshold {
                    match state.adaptive.effective_low_battery_action() {
                        RuntimeRuleAction::Keep => {}
                        RuntimeRuleAction::Mute => policy.mute = true,
                        RuntimeRuleAction::Pause => policy.pause = true,
                    }
                }
            }
            state.adaptive.on_battery_fps
        } else {
            None
        };
        OutputIntegrationSnapshot {
            media_generation: state.media_generation,
            media: state.media.clone(),
            audio_generation: state.audio_generation,
            audio: Arc::clone(&state.audio),
            policy_generation: state.policy_generation,
            policy,
            fps_limit,
        }
    }

    pub(crate) fn render_status_toml(&self) -> String {
        #[derive(Serialize)]
        struct Status<'a> {
            integration_runtime: IntegrationsStatus<'a>,
        }
        #[derive(Serialize)]
        struct IntegrationsStatus<'a> {
            media_enabled: bool,
            media_available: bool,
            media_player: &'a str,
            media_error: &'a str,
            audio_enabled: bool,
            audio_available: bool,
            audio_source: &'a str,
            audio_error: &'a str,
            rules_enabled: bool,
            rules_available: bool,
            rules_error: &'a str,
            manual_muted: bool,
            power_state: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            battery_percent: Option<u8>,
            session_locked: bool,
            session_idle: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            appearance: Option<&'a str>,
            adaptive_enabled: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            adaptive_fps_cap: Option<u32>,
        }

        let state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        toml::to_string(&Status {
            integration_runtime: IntegrationsStatus {
                media_enabled: state.media_enabled,
                media_available: state.media_available,
                media_player: state.media_player.as_deref().unwrap_or(""),
                media_error: state.media_error.as_deref().unwrap_or(""),
                audio_enabled: state.audio_enabled,
                audio_available: state.audio_available,
                audio_source: &state.audio_source,
                audio_error: state.audio_error.as_deref().unwrap_or(""),
                rules_enabled: state.rules_enabled,
                rules_available: state.rules_available,
                rules_error: state.rules_error.as_deref().unwrap_or(""),
                manual_muted: state.manual_muted,
                power_state: state.power_state.as_str(),
                battery_percent: state.battery_percent,
                session_locked: state.session_state.locked || state.session_state.sleeping,
                session_idle: state.session_state.idle,
                appearance: state.appearance.map(|a| match a {
                    SceneAppearance::Light => "light",
                    SceneAppearance::Dark => "dark",
                }),
                adaptive_enabled: !state.adaptive.is_disabled(),
                adaptive_fps_cap: if state.power_state == PowerState::Battery {
                    state.adaptive.on_battery_fps
                } else {
                    None
                },
            },
        })
        .unwrap_or_default()
    }

    fn update_media(
        &self,
        enabled: bool,
        available: bool,
        player: Option<String>,
        media_state: MediaState,
        error: Option<String>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.media != media_state {
            state.media = media_state;
            state.media_generation = state.media_generation.wrapping_add(1);
        }
        state.media_enabled = enabled;
        state.media_available = available;
        state.media_player = player;
        state.media_error = error;
    }

    fn update_audio(
        &self,
        enabled: bool,
        available: bool,
        source: String,
        samples: Option<Arc<[f32]>>,
        error: Option<String>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !available {
            if state.audio.iter().any(|sample| *sample != 0.0) {
                state.audio = Arc::from(vec![0.0_f32; AUDIO_SPECTRUM_BINS * 2]);
                state.audio_generation = state.audio_generation.wrapping_add(1);
            }
        } else if let Some(samples) = samples {
            if state.audio.as_ref() != samples.as_ref() {
                state.audio = samples;
                state.audio_generation = state.audio_generation.wrapping_add(1);
            }
        }
        state.audio_enabled = enabled;
        state.audio_available = available;
        state.audio_source = source;
        state.audio_error = error;
    }

    fn update_rules(
        &self,
        enabled: bool,
        available: bool,
        policies: BTreeMap<String, RuntimePolicy>,
        error: Option<String>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.policies != policies {
            state.policies = policies;
            state.policy_generation = state.policy_generation.wrapping_add(1);
        }
        state.rules_enabled = enabled;
        state.rules_available = available;
        state.rules_error = error;
    }

    fn update_power(&self, reading: PowerReading, adaptive: AdaptiveConfig) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.power_state != reading.state
            || state.battery_percent != reading.battery_percent
            || state.adaptive != adaptive
        {
            state.power_state = reading.state;
            state.battery_percent = reading.battery_percent;
            state.adaptive = adaptive;
            state.policy_generation = state.policy_generation.wrapping_add(1);
        }
    }

    fn update_session(&self, session_state: SessionState) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.session_state != session_state {
            state.session_state = session_state;
            state.policy_generation = state.policy_generation.wrapping_add(1);
        }
    }

    fn update_appearance(&self, appearance: Option<SceneAppearance>) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.appearance = appearance;
    }
}

#[derive(Debug)]
enum MediaWorkerEvent {
    Candidates { generation: u64, candidates: Vec<media::MediaCandidate> },
    Error { generation: u64, error: String },
}

impl MediaWorkerEvent {
    fn generation(&self) -> u64 {
        match self {
            Self::Candidates { generation, .. } | Self::Error { generation, .. } => *generation,
        }
    }
}

#[derive(Default)]
struct MediaSupervisorState {
    generation: u64,
    enabled: bool,
    available: bool,
    last_event_at: Option<Instant>,
    bridge: MediaBridgeState,
}

impl MediaSupervisorState {
    fn reconcile(&mut self, enabled: bool, now: Instant, shared: &HostIntegrations) -> Option<u64> {
        if self.enabled == enabled {
            return None;
        }

        self.generation = self.generation.wrapping_add(1);
        self.enabled = enabled;
        self.available = false;
        self.last_event_at = enabled.then_some(now);
        self.bridge.update(false, &[]);
        if enabled {
            shared.update_media(true, false, None, MediaState::default(), None);
            Some(self.generation)
        } else {
            shared.update_media(false, false, None, MediaState::default(), None);
            None
        }
    }

    fn apply_event(&mut self, event: MediaWorkerEvent, now: Instant, shared: &HostIntegrations) {
        if !self.enabled || event.generation() != self.generation {
            return;
        }

        self.last_event_at = Some(now);
        match event {
            MediaWorkerEvent::Candidates { candidates, .. } => {
                let selected = self.bridge.update(true, &candidates);
                let player = selected.as_ref().map(|candidate| candidate.bus_name.clone());
                self.available = true;
                shared.update_media(
                    true,
                    true,
                    player,
                    media::to_renderer_state(selected.as_ref()),
                    None,
                );
            }
            MediaWorkerEvent::Error { error, .. } => {
                self.bridge.update(false, &[]);
                self.available = false;
                shared.update_media(true, false, None, MediaState::default(), Some(error));
            }
        }
    }

    fn expire_if_stale(
        &mut self,
        now: Instant,
        stale_after: Duration,
        shared: &HostIntegrations,
    ) -> Option<u64> {
        let last_event_at = self.last_event_at?;
        if !self.enabled || now.saturating_duration_since(last_event_at) <= stale_after {
            return None;
        }

        self.generation = self.generation.wrapping_add(1);
        self.last_event_at = Some(now);
        self.bridge.update(false, &[]);
        self.available = false;
        shared.update_media(
            true,
            false,
            None,
            MediaState::default(),
            Some("MPRIS worker unresponsive".to_string()),
        );
        Some(self.generation)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AudioWorkerSpec {
    source: String,
    sample_rate: u32,
    update_hz: u32,
}

impl AudioWorkerSpec {
    fn from_config(config: &IntegrationsConfig) -> Self {
        Self {
            source: config.audio_source.clone(),
            sample_rate: config.audio_sample_rate.clamp(8_000, 192_000),
            update_hz: config.audio_update_hz.clamp(5, 60),
        }
    }
}

#[derive(Debug)]
enum AudioWorkerEvent {
    Samples { generation: u64, samples: Arc<[f32]> },
    Error { generation: u64, error: String },
}

impl AudioWorkerEvent {
    fn generation(&self) -> u64 {
        match self {
            Self::Samples { generation, .. } | Self::Error { generation, .. } => *generation,
        }
    }
}

#[derive(Default)]
struct AudioSupervisorState {
    generation: u64,
    active: Option<AudioWorkerSpec>,
    available: bool,
    last_event_at: Option<Instant>,
}

impl AudioSupervisorState {
    fn reconcile(
        &mut self,
        config: &IntegrationsConfig,
        now: Instant,
        shared: &HostIntegrations,
    ) -> Option<(u64, AudioWorkerSpec)> {
        if !config.audio_spectrum {
            if self.active.take().is_some() {
                self.generation = self.generation.wrapping_add(1);
            }
            self.available = false;
            self.last_event_at = None;
            shared.update_audio(false, false, config.audio_source.clone(), None, None);
            return None;
        }

        let spec = AudioWorkerSpec::from_config(config);
        if self.active.as_ref() == Some(&spec) {
            return None;
        }

        self.generation = self.generation.wrapping_add(1);
        self.active = Some(spec.clone());
        self.available = false;
        self.last_event_at = Some(now);
        shared.update_audio(true, false, spec.source.clone(), None, None);
        Some((self.generation, spec))
    }

    fn apply_event(&mut self, event: AudioWorkerEvent, now: Instant, shared: &HostIntegrations) {
        if event.generation() != self.generation {
            return;
        }
        let Some(spec) = self.active.as_ref() else {
            return;
        };
        let source = spec.source.clone();
        self.last_event_at = Some(now);
        match event {
            AudioWorkerEvent::Samples { samples, .. } => {
                self.available = true;
                shared.update_audio(true, true, source, Some(samples), None);
            }
            AudioWorkerEvent::Error { error, .. } => {
                self.available = false;
                shared.update_audio(true, false, source, None, Some(error));
            }
        }
    }

    fn expire_if_stale(
        &mut self,
        now: Instant,
        stale_after: Duration,
        shared: &HostIntegrations,
    ) -> Option<(u64, AudioWorkerSpec)> {
        let (Some(spec), Some(last_event_at)) = (self.active.as_ref(), self.last_event_at) else {
            return None;
        };
        if now.saturating_duration_since(last_event_at) <= stale_after {
            return None;
        }

        let spec = spec.clone();
        self.generation = self.generation.wrapping_add(1);
        self.last_event_at = Some(now);
        self.available = false;
        shared.update_audio(
            true,
            false,
            spec.source.clone(),
            None,
            Some("audio worker unresponsive".to_string()),
        );
        Some((self.generation, spec))
    }
}

struct IntegrationIoWorker {
    cancel: Arc<AtomicBool>,
    handle: thread::JoinHandle<()>,
}

enum ManagedIntegrationWorker {
    Active(IntegrationIoWorker),
    Retiring(thread::JoinHandle<()>),
}

struct IntegrationWorkerGate<T> {
    worker: Option<ManagedIntegrationWorker>,
    pending: Option<T>,
}

impl<T> Default for IntegrationWorkerGate<T> {
    fn default() -> Self {
        Self { worker: None, pending: None }
    }
}

impl<T> IntegrationWorkerGate<T> {
    fn set_active(&mut self, worker: IntegrationIoWorker) {
        debug_assert!(self.worker.is_none());
        self.worker = Some(ManagedIntegrationWorker::Active(worker));
    }

    fn request(&mut self, pending: Option<T>) {
        self.pending = pending;
        let Some(worker) = self.worker.take() else {
            return;
        };

        match worker {
            ManagedIntegrationWorker::Active(worker) => {
                worker.cancel.store(true, Ordering::Relaxed);
                if worker.handle.is_finished() {
                    let _ = worker.handle.join();
                } else {
                    self.worker = Some(ManagedIntegrationWorker::Retiring(worker.handle));
                }
            }
            ManagedIntegrationWorker::Retiring(handle) => {
                self.worker = Some(ManagedIntegrationWorker::Retiring(handle));
            }
        }
    }

    fn reap(&mut self) {
        let finished = match self.worker.as_ref() {
            Some(ManagedIntegrationWorker::Active(worker)) => worker.handle.is_finished(),
            Some(ManagedIntegrationWorker::Retiring(handle)) => handle.is_finished(),
            None => false,
        };
        if !finished {
            return;
        }

        let worker = self.worker.take().expect("finished worker exists");
        match worker {
            ManagedIntegrationWorker::Active(worker) => {
                let _ = worker.handle.join();
            }
            ManagedIntegrationWorker::Retiring(handle) => {
                let _ = handle.join();
            }
        }
    }

    fn take_startable(&mut self) -> Option<T> {
        self.reap();
        self.worker.is_none().then(|| self.pending.take()).flatten()
    }

    fn shutdown(&mut self) {
        self.request(None);
        self.reap();
    }
}

fn blocking_worker_cancelled(shutdown: &AtomicBool, cancel: &AtomicBool) -> bool {
    shutdown.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed)
}

fn blocking_worker_sleep(duration: Duration, shutdown: &AtomicBool, cancel: &AtomicBool) -> bool {
    let deadline = Instant::now() + duration;
    loop {
        if blocking_worker_cancelled(shutdown, cancel) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(50)));
    }
}

fn spawn_media_io_worker(
    generation: u64,
    events: mpsc::Sender<MediaWorkerEvent>,
    shutdown: Arc<AtomicBool>,
) -> IntegrationIoWorker {
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let handle = thread::Builder::new()
        .name(format!("we-layerd-mpris-io-{generation}"))
        .spawn(move || {
            let mut connection = None;
            while !blocking_worker_cancelled(&shutdown, &cancel) {
                if connection.is_none() {
                    match media::session_connection() {
                        Ok(value) => connection = Some(value),
                        Err(error) => {
                            if events
                                .send(MediaWorkerEvent::Error {
                                    generation,
                                    error: error.to_string(),
                                })
                                .is_err()
                            {
                                return;
                            }
                            if !blocking_worker_sleep(Duration::from_secs(2), &shutdown, &cancel) {
                                return;
                            }
                            continue;
                        }
                    }
                }

                let result = media::read_mpris_candidates_until(
                    connection.as_ref().expect("connection"),
                    || blocking_worker_cancelled(&shutdown, &cancel),
                );
                if blocking_worker_cancelled(&shutdown, &cancel) {
                    return;
                }
                let event = match result {
                    Ok(Some(candidates)) => MediaWorkerEvent::Candidates { generation, candidates },
                    Ok(None) => return,
                    Err(error) => {
                        connection = None;
                        MediaWorkerEvent::Error { generation, error: error.to_string() }
                    }
                };
                if events.send(event).is_err()
                    || !blocking_worker_sleep(Duration::from_millis(500), &shutdown, &cancel)
                {
                    return;
                }
            }
        })
        .expect("failed to spawn MPRIS I/O worker");
    IntegrationIoWorker { cancel: worker_cancel, handle }
}

fn spawn_audio_io_worker(
    generation: u64,
    spec: AudioWorkerSpec,
    events: mpsc::Sender<AudioWorkerEvent>,
    shutdown: Arc<AtomicBool>,
) -> IntegrationIoWorker {
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let handle = thread::Builder::new()
        .name(format!("we-layerd-audio-io-{generation}"))
        .spawn(move || {
            while !blocking_worker_cancelled(&shutdown, &cancel) {
                let mut capture = match PulseAudioCapture::connect(
                    &spec.source,
                    spec.sample_rate,
                    spec.update_hz,
                    || blocking_worker_cancelled(&shutdown, &cancel),
                ) {
                    Ok(Some(capture)) => capture,
                    Ok(None) => return,
                    Err(error) => {
                        if events
                            .send(AudioWorkerEvent::Error { generation, error: error.to_string() })
                            .is_err()
                        {
                            return;
                        }
                        if !blocking_worker_sleep(Duration::from_secs(2), &shutdown, &cancel) {
                            return;
                        }
                        continue;
                    }
                };

                loop {
                    if blocking_worker_cancelled(&shutdown, &cancel) {
                        return;
                    }
                    match capture.poll_spectrum() {
                        Ok(Some(samples)) => {
                            if blocking_worker_cancelled(&shutdown, &cancel) {
                                return;
                            }
                            if events
                                .send(AudioWorkerEvent::Samples { generation, samples })
                                .is_err()
                            {
                                return;
                            }
                        }
                        Ok(None) => {
                            if !blocking_worker_sleep(Duration::from_millis(5), &shutdown, &cancel)
                            {
                                return;
                            }
                        }
                        Err(error) => {
                            if events
                                .send(AudioWorkerEvent::Error {
                                    generation,
                                    error: error.to_string(),
                                })
                                .is_err()
                            {
                                return;
                            }
                            break;
                        }
                    }
                }

                if !blocking_worker_sleep(Duration::from_secs(1), &shutdown, &cancel) {
                    return;
                }
            }
        })
        .expect("failed to spawn audio spectrum I/O worker");
    IntegrationIoWorker { cancel: worker_cancel, handle }
}

fn spawn_media_collector(
    shared: HostIntegrations,
    desired_cfg: Arc<Mutex<Config>>,
    shutdown: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("we-layerd-mpris".to_string())
        .spawn(move || {
            let (event_tx, event_rx) = mpsc::channel::<MediaWorkerEvent>();
            let mut supervisor = MediaSupervisorState::default();
            let mut workers = IntegrationWorkerGate::<u64>::default();
            while !shutdown.load(Ordering::Relaxed) {
                workers.reap();
                let enabled =
                    desired_cfg.lock().map(|config| config.integrations.media).unwrap_or(false);
                let previous_generation = supervisor.generation;
                let start_generation = supervisor.reconcile(enabled, Instant::now(), &shared);
                if supervisor.generation != previous_generation {
                    workers.request(start_generation);
                }
                if let Some(generation) = workers.take_startable() {
                    workers.set_active(spawn_media_io_worker(
                        generation,
                        event_tx.clone(),
                        shutdown.clone(),
                    ));
                }

                let wait = if supervisor.enabled {
                    INTEGRATION_SUPERVISOR_POLL
                } else {
                    INTEGRATION_SUPERVISOR_IDLE_POLL
                };
                if let Ok(event) = event_rx.recv_timeout(wait) {
                    supervisor.apply_event(event, Instant::now(), &shared);
                    while let Ok(event) = event_rx.try_recv() {
                        supervisor.apply_event(event, Instant::now(), &shared);
                    }
                }
                if let Some(generation) =
                    supervisor.expire_if_stale(Instant::now(), MEDIA_STALE_AFTER, &shared)
                {
                    workers.request(Some(generation));
                }
                if let Some(generation) = workers.take_startable() {
                    workers.set_active(spawn_media_io_worker(
                        generation,
                        event_tx.clone(),
                        shutdown.clone(),
                    ));
                }
            }
            workers.shutdown();
        })
        .expect("failed to spawn MPRIS collector")
}

fn spawn_audio_collector(
    shared: HostIntegrations,
    desired_cfg: Arc<Mutex<Config>>,
    shutdown: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("we-layerd-audio-spectrum".to_string())
        .spawn(move || {
            let (event_tx, event_rx) = mpsc::channel::<AudioWorkerEvent>();
            let mut supervisor = AudioSupervisorState::default();
            let mut workers = IntegrationWorkerGate::<(u64, AudioWorkerSpec)>::default();
            while !shutdown.load(Ordering::Relaxed) {
                workers.reap();
                let integration = desired_cfg
                    .lock()
                    .map(|config| config.integrations.clone())
                    .unwrap_or_default();
                let previous_generation = supervisor.generation;
                let start = supervisor.reconcile(&integration, Instant::now(), &shared);
                if supervisor.generation != previous_generation {
                    workers.request(start);
                }
                if let Some((generation, spec)) = workers.take_startable() {
                    workers.set_active(spawn_audio_io_worker(
                        generation,
                        spec,
                        event_tx.clone(),
                        shutdown.clone(),
                    ));
                }

                let wait = if supervisor.active.is_some() {
                    INTEGRATION_SUPERVISOR_POLL
                } else {
                    INTEGRATION_SUPERVISOR_IDLE_POLL
                };
                if let Ok(event) = event_rx.recv_timeout(wait) {
                    supervisor.apply_event(event, Instant::now(), &shared);
                    while let Ok(event) = event_rx.try_recv() {
                        supervisor.apply_event(event, Instant::now(), &shared);
                    }
                }
                if let Some((generation, spec)) =
                    supervisor.expire_if_stale(Instant::now(), AUDIO_STALE_AFTER, &shared)
                {
                    workers.request(Some((generation, spec)));
                }
                if let Some((generation, spec)) = workers.take_startable() {
                    workers.set_active(spawn_audio_io_worker(
                        generation,
                        spec,
                        event_tx.clone(),
                        shutdown.clone(),
                    ));
                }
            }
            workers.shutdown();
        })
        .expect("failed to spawn audio spectrum collector")
}

enum ToplevelMonitor {
    Foreign(ForeignToplevelMonitor),
    Gnome(GnomeToplevelMonitor),
    #[cfg(target_os = "windows")]
    Windows(WindowsToplevelMonitor),
}

impl ToplevelMonitor {
    fn poll(&mut self) -> Result<(Vec<String>, Vec<ToplevelActivity>), anyhow::Error> {
        match self {
            // The wlr poll wakes on events; the GNOME monitor sleeps before each D-Bus query.
            Self::Foreign(monitor) => monitor.poll(Duration::from_millis(250)),
            Self::Gnome(monitor) => monitor.poll(Duration::from_millis(50)),
            #[cfg(target_os = "windows")]
            Self::Windows(monitor) => monitor.poll(Duration::from_millis(500)),
        }
    }
}

fn spawn_rule_collector(
    shared: HostIntegrations,
    desired_cfg: Arc<Mutex<Config>>,
    shutdown: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("we-layerd-window-rules".to_string())
        .spawn(move || {
            let mut monitor: Option<ToplevelMonitor> = None;
            while !shutdown.load(Ordering::Relaxed) {
                let (rules, gnome_bus_name) = desired_cfg
                    .lock()
                    .map(|config| {
                        let gnome = crate::app::resolve_backend(&config)
                            == crate::backend::traits::BackendKind::Gnome;
                        (
                            RuleSet::from(config.rules.clone()),
                            gnome.then(|| config.gnome.extension_dbus_name.clone()),
                        )
                    })
                    .unwrap_or_default();
                if rules.is_keep() {
                    monitor = None;
                    shared.update_rules(false, false, BTreeMap::new(), None);
                    thread::sleep(INTEGRATION_SUPERVISOR_IDLE_POLL);
                    continue;
                }

                let monitor_matches_backend = match (&monitor, &gnome_bus_name) {
                    (Some(ToplevelMonitor::Gnome(monitor)), Some(bus_name)) => {
                        monitor.bus_name() == bus_name
                    }
                    #[cfg(target_os = "windows")]
                    (Some(ToplevelMonitor::Windows(_)), None) => true,
                    #[cfg(not(target_os = "windows"))]
                    (Some(ToplevelMonitor::Foreign(_)), None) => true,
                    _ => false,
                };
                if !monitor_matches_backend {
                    monitor = None;
                }

                if monitor.is_none() {
                    let connect_result = match &gnome_bus_name {
                        Some(bus_name) => {
                            GnomeToplevelMonitor::connect(bus_name).map(ToplevelMonitor::Gnome)
                        }
                        #[cfg(target_os = "windows")]
                        None => WindowsToplevelMonitor::connect().map(ToplevelMonitor::Windows),
                        #[cfg(not(target_os = "windows"))]
                        None => ForeignToplevelMonitor::connect().map(ToplevelMonitor::Foreign),
                    };
                    match connect_result {
                        Ok(value) => monitor = Some(value),
                        Err(error) => {
                            shared.update_rules(
                                true,
                                false,
                                BTreeMap::new(),
                                Some(error.to_string()),
                            );
                            thread::sleep(Duration::from_secs(2));
                            continue;
                        }
                    }
                }

                #[cfg(target_os = "windows")]
                let fullscreen_always_covers = matches!(
                    monitor,
                    Some(ToplevelMonitor::Gnome(_) | ToplevelMonitor::Windows(_))
                );
                #[cfg(not(target_os = "windows"))]
                let fullscreen_always_covers = matches!(monitor, Some(ToplevelMonitor::Gnome(_)));
                let result = monitor.as_mut().expect("monitor").poll();
                match result {
                    Ok((outputs, toplevels)) => {
                        shared.update_rules(
                            true,
                            true,
                            policies_for_outputs(
                                &rules,
                                outputs,
                                &toplevels,
                                fullscreen_always_covers,
                            ),
                            None,
                        );
                    }
                    Err(error) => {
                        warn!(%error, "window rule collector disconnected");
                        monitor = None;
                        shared.update_rules(true, false, BTreeMap::new(), Some(error.to_string()));
                        thread::sleep(Duration::from_secs(1));
                    }
                }
            }
        })
        .expect("failed to spawn window rule collector")
}

fn spawn_power_collector(
    shared: HostIntegrations,
    desired_cfg: Arc<Mutex<Config>>,
    shutdown: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("we-layerd-power".to_string())
        .spawn(move || {
            while !shutdown.load(Ordering::Relaxed) {
                let (adaptive, needs_power, needs_appearance) = desired_cfg
                    .lock()
                    .map(|cfg| {
                        let scene_needs_power = cfg.scenes.enabled
                            && cfg.scenes.rules.iter().any(|rule| rule.power.is_some());
                        let scene_needs_appearance = cfg.scenes.enabled
                            && cfg.scenes.rules.iter().any(|rule| rule.appearance.is_some());
                        let adaptive_needs_power = !cfg.adaptive.is_disabled();
                        (
                            cfg.adaptive,
                            adaptive_needs_power || scene_needs_power,
                            scene_needs_appearance,
                        )
                    })
                    .unwrap_or((AdaptiveConfig::default(), false, false));

                if needs_power {
                    let reading = detect_system_power_reading();
                    shared.update_power(reading, adaptive);
                } else {
                    shared.update_power(PowerReading::default(), adaptive);
                }
                if needs_appearance {
                    shared.update_appearance(detect_desktop_appearance());
                } else {
                    shared.update_appearance(None);
                }
                let sleep_chunks = if needs_power || needs_appearance { 4 } else { 8 };
                for _ in 0..sleep_chunks {
                    if shutdown.load(Ordering::Relaxed) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(500));
                }
            }
        })
        .expect("failed to spawn power collector")
}

fn spawn_session_collector(
    shared: HostIntegrations,
    desired_cfg: Arc<Mutex<Config>>,
    shutdown: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("we-layerd-session".to_string())
        .spawn(move || {
            let mut lock_monitor: Option<LockStateMonitor> = None;
            let mut idle_monitor: Option<WaylandIdleMonitor> = None;
            let mut idle_retry_at: Option<Instant> = None;
            let mut last_lock_poll = Instant::now() - Duration::from_secs(1);
            let mut locked = false;
            let mut sleeping = false;
            let mut idle = false;

            while !shutdown.load(Ordering::Relaxed) {
                let adaptive = desired_cfg.lock().map(|cfg| cfg.adaptive).unwrap_or_default();
                if !adaptive.pause_on_lock && adaptive.pause_on_idle_secs.is_none() {
                    lock_monitor = None;
                    idle_monitor = None;
                    idle_retry_at = None;
                    locked = false;
                    sleeping = false;
                    idle = false;
                    shared.update_session(SessionState::default());
                    thread::sleep(INTEGRATION_SUPERVISOR_IDLE_POLL);
                    continue;
                }

                if adaptive.pause_on_lock {
                    if last_lock_poll.elapsed() >= Duration::from_millis(500) {
                        let monitor = lock_monitor.get_or_insert_with(LockStateMonitor::connect);
                        let (next_locked, next_sleeping) = monitor.poll();
                        locked = next_locked;
                        sleeping = next_sleeping;
                        last_lock_poll = Instant::now();
                    }
                } else {
                    lock_monitor = None;
                    locked = false;
                    sleeping = false;
                }

                if let Some(timeout_secs) = adaptive.pause_on_idle_secs {
                    if idle_monitor
                        .as_ref()
                        .is_some_and(|monitor| monitor.timeout_secs() != timeout_secs)
                    {
                        idle_monitor = None;
                        idle_retry_at = None;
                        idle = false;
                    }
                    if idle_monitor.is_none()
                        && idle_retry_at.map_or(true, |retry| Instant::now() >= retry)
                    {
                        match WaylandIdleMonitor::connect(timeout_secs) {
                            Ok(monitor) => {
                                idle_monitor = Some(monitor);
                                idle_retry_at = None;
                            }
                            Err(error) => {
                                warn!(%error, "Wayland idle notification unavailable");
                                idle_retry_at = Some(Instant::now() + Duration::from_secs(10));
                            }
                        }
                    }
                    if let Some(monitor) = idle_monitor.as_mut() {
                        match monitor.poll(Duration::from_millis(250)) {
                            Ok(is_idle) => idle = is_idle,
                            Err(error) => {
                                warn!(%error, "Wayland idle monitor disconnected");
                                idle_monitor = None;
                                idle = false;
                                idle_retry_at = Some(Instant::now() + Duration::from_secs(2));
                            }
                        }
                    } else {
                        thread::sleep(Duration::from_millis(250));
                    }
                } else {
                    idle_monitor = None;
                    idle_retry_at = None;
                    idle = false;
                    thread::sleep(Duration::from_millis(250));
                }

                shared.update_session(SessionState { locked, sleeping, idle });
            }
        })
        .expect("failed to spawn session collector")
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{atomic::AtomicBool, mpsc, Arc},
        thread,
        time::{Duration, Instant},
    };

    use super::{
        AudioSupervisorState, AudioWorkerEvent, HostIntegrationRuntime, HostIntegrations,
        IntegrationIoWorker, IntegrationWorkerGate, ManagedIntegrationWorker, MediaSupervisorState,
        MediaWorkerEvent, AUDIO_SPECTRUM_BINS,
    };
    use crate::runtime::{
        media::{MediaCandidate, MediaPlaybackState},
        power::PowerState,
        rules::RuntimePolicy,
    };
    use we_core::config::{AdaptiveConfig, IntegrationsConfig, RuntimeRuleAction};

    fn media_candidate(name: &str) -> MediaCandidate {
        MediaCandidate {
            bus_name: format!("org.mpris.MediaPlayer2.{name}"),
            playback: MediaPlaybackState::Playing,
            title: name.to_string(),
            artist: String::new(),
            album_title: String::new(),
            album_artist: String::new(),
            genres: String::new(),
        }
    }

    #[test]
    fn output_snapshot_uses_only_that_outputs_rule_policy() {
        let host = HostIntegrations::default();
        host.update_rules(
            true,
            true,
            [
                ("DP-1".to_string(), RuntimePolicy { pause: true, mute: false }),
                ("HDMI-A-1".to_string(), RuntimePolicy { pause: false, mute: true }),
            ]
            .into_iter()
            .collect(),
            None,
        );
        host.update_audio(
            true,
            true,
            "monitor".to_string(),
            Some(Arc::from(vec![0.5_f32; AUDIO_SPECTRUM_BINS * 2])),
            None,
        );

        let dp = host.snapshot_for_output("DP-1");
        let hdmi = host.snapshot_for_output("HDMI-A-1");
        assert!(dp.policy.pause);
        assert!(!dp.policy.mute);
        assert!(!hdmi.policy.pause);
        assert!(hdmi.policy.mute);
        assert_eq!(dp.audio_generation, hdmi.audio_generation);
    }

    #[test]
    fn manual_mute_folds_into_every_output_policy_and_bumps_the_generation() {
        let host = HostIntegrations::default();
        host.update_rules(
            true,
            true,
            [
                ("DP-1".to_string(), RuntimePolicy { pause: false, mute: false }),
                ("HDMI-A-1".to_string(), RuntimePolicy { pause: false, mute: false }),
            ]
            .into_iter()
            .collect(),
            None,
        );
        let before = host.snapshot_for_output("DP-1").policy_generation;

        host.set_manual_muted(true);
        let dp = host.snapshot_for_output("DP-1");
        let hdmi = host.snapshot_for_output("HDMI-A-1");
        // The tray mute is global: every output silences without a rule rewrite.
        assert!(dp.policy.mute);
        assert!(hdmi.policy.mute);
        assert_ne!(dp.policy_generation, before);
        assert!(host.manual_muted());

        // Idempotent: muting again must not bump the generation again.
        host.set_manual_muted(true);
        assert_eq!(host.snapshot_for_output("DP-1").policy_generation, dp.policy_generation);

        host.set_manual_muted(false);
        let dp = host.snapshot_for_output("DP-1");
        assert!(!dp.policy.mute);
        assert_ne!(dp.policy_generation, before.wrapping_add(1).wrapping_sub(1));
    }

    #[test]
    fn runtime_mute_is_remembered_across_a_restart() {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "we-layerd-runtime-mute-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&path);

        let host = HostIntegrations::default().with_mute_state_path(Some(path.clone()));
        host.set_manual_muted(true);
        assert_eq!(std::fs::read_to_string(&path).expect("mute state file"), "muted");

        // A fresh instance (the next daemon run) picks the mute back up before any worker asks.
        let restarted = HostIntegrations::default().with_mute_state_path(Some(path.clone()));
        restarted.restore_manual_mute();
        assert!(restarted.manual_muted());
        assert!(restarted.snapshot_for_output("DP-1").policy.mute);

        host.set_manual_muted(false);
        assert_eq!(std::fs::read_to_string(&path).expect("mute state file"), "unmuted");
        let restarted = HostIntegrations::default().with_mute_state_path(Some(path.clone()));
        restarted.restore_manual_mute();
        assert!(!restarted.manual_muted());

        // No path configured (no config file given) must not panic or write anything.
        let detached = HostIntegrations::default();
        detached.set_manual_muted(true);
        assert!(detached.manual_muted());
        detached.restore_manual_mute();

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn adaptive_policy_merges_without_erasing_window_or_manual_control() {
        let host = HostIntegrations::default();
        host.update_rules(
            true,
            true,
            [("DP-1".to_string(), RuntimePolicy { pause: true, mute: false })].into(),
            None,
        );
        let battery = AdaptiveConfig {
            on_battery_fps: Some(24),
            on_battery: RuntimeRuleAction::Mute,
            ..AdaptiveConfig::default()
        };
        host.update_power(
            super::PowerReading { state: PowerState::Battery, battery_percent: Some(65) },
            battery,
        );
        let snapshot = host.snapshot_for_output("DP-1");
        assert!(snapshot.policy.pause);
        assert!(snapshot.policy.mute);
        assert_eq!(snapshot.fps_limit, Some(24));
        host.update_power(
            super::PowerReading { state: PowerState::Ac, battery_percent: Some(65) },
            battery,
        );
        let snapshot = host.snapshot_for_output("DP-1");
        assert!(snapshot.policy.pause);
        assert!(!snapshot.policy.mute);
        assert_eq!(snapshot.fps_limit, None);
    }

    #[test]
    fn low_battery_threshold_and_session_lock_or_idle_pause_outputs() {
        let host = HostIntegrations::default();
        let adaptive = AdaptiveConfig {
            low_battery_percent: Some(20),
            on_low_battery: None, // defaults to Pause
            pause_on_lock: true,
            pause_on_idle_secs: Some(120),
            ..AdaptiveConfig::default()
        };
        host.update_power(
            super::PowerReading { state: PowerState::Battery, battery_percent: Some(50) },
            adaptive,
        );
        assert!(!host.snapshot_for_output("DP-1").policy.pause);

        host.update_power(
            super::PowerReading { state: PowerState::Battery, battery_percent: Some(20) },
            adaptive,
        );
        assert!(host.snapshot_for_output("DP-1").policy.pause);

        // Plugging AC clears the low-battery pause.
        host.update_power(
            super::PowerReading { state: PowerState::Ac, battery_percent: Some(15) },
            adaptive,
        );
        assert!(!host.snapshot_for_output("DP-1").policy.pause);

        // Screen lock pauses even on AC.
        host.update_session(super::SessionState { locked: true, sleeping: false, idle: false });
        assert!(host.snapshot_for_output("DP-1").policy.pause);

        // Unlocking resumes; Wayland idle pauses again.
        host.update_session(super::SessionState { locked: false, sleeping: false, idle: true });
        assert!(host.snapshot_for_output("DP-1").policy.pause);

        host.update_session(super::SessionState::default());
        assert!(!host.snapshot_for_output("DP-1").policy.pause);
    }

    #[test]
    fn unavailable_audio_replaces_previous_spectrum_with_silence() {
        let host = HostIntegrations::default();
        host.update_audio(
            true,
            true,
            "monitor".to_string(),
            Some(Arc::from(vec![0.5_f32; AUDIO_SPECTRUM_BINS * 2])),
            None,
        );
        let before = host.snapshot_for_output("DP-1");

        host.update_audio(
            true,
            false,
            "monitor".to_string(),
            None,
            Some("capture disconnected".to_string()),
        );
        let after = host.snapshot_for_output("DP-1");

        assert!(after.audio.iter().all(|sample| *sample == 0.0));
        assert_ne!(after.audio_generation, before.audio_generation);
    }

    #[test]
    fn media_reconfigure_clears_state_and_rejects_stale_worker_results() {
        let host = HostIntegrations::default();
        let mut supervisor = MediaSupervisorState::default();
        let now = Instant::now();
        let first_generation = supervisor
            .reconcile(true, now, &host)
            .expect("enabling media starts a worker generation");
        supervisor.apply_event(
            MediaWorkerEvent::Candidates {
                generation: first_generation,
                candidates: vec![media_candidate("old")],
            },
            now,
            &host,
        );
        assert_eq!(host.snapshot_for_output("DP-1").media.title, "old");

        assert!(supervisor.reconcile(false, now + Duration::from_millis(1), &host).is_none());
        assert!(host.snapshot_for_output("DP-1").media.title.is_empty());
        let second_generation = supervisor
            .reconcile(true, now + Duration::from_millis(2), &host)
            .expect("re-enabling media starts a fresh worker generation");
        assert_ne!(first_generation, second_generation);

        supervisor.apply_event(
            MediaWorkerEvent::Candidates {
                generation: first_generation,
                candidates: vec![media_candidate("stale")],
            },
            now + Duration::from_millis(3),
            &host,
        );
        assert!(host.snapshot_for_output("DP-1").media.title.is_empty());

        supervisor.apply_event(
            MediaWorkerEvent::Candidates {
                generation: second_generation,
                candidates: vec![media_candidate("current")],
            },
            now + Duration::from_millis(4),
            &host,
        );
        assert_eq!(host.snapshot_for_output("DP-1").media.title, "current");
        let third_generation = supervisor
            .expire_if_stale(now + Duration::from_secs(10), Duration::from_secs(2), &host)
            .expect("stale media worker must be replaced");
        assert_ne!(second_generation, third_generation);
        assert!(host.snapshot_for_output("DP-1").media.title.is_empty());

        supervisor.apply_event(
            MediaWorkerEvent::Candidates {
                generation: second_generation,
                candidates: vec![media_candidate("late")],
            },
            now + Duration::from_secs(10),
            &host,
        );
        assert!(host.snapshot_for_output("DP-1").media.title.is_empty());
    }

    #[test]
    fn audio_reconfigure_clears_state_and_rejects_stale_worker_results() {
        let host = HostIntegrations::default();
        let mut supervisor = AudioSupervisorState::default();
        let now = Instant::now();
        let mut integration = IntegrationsConfig {
            audio_spectrum: true,
            audio_source: "monitor-a".to_string(),
            ..IntegrationsConfig::default()
        };
        let (first_generation, first_spec) = supervisor
            .reconcile(&integration, now, &host)
            .expect("enabling audio starts a worker generation");
        assert_eq!(first_spec.source, "monitor-a");
        supervisor.apply_event(
            AudioWorkerEvent::Samples {
                generation: first_generation,
                samples: Arc::from(vec![0.5_f32; AUDIO_SPECTRUM_BINS * 2]),
            },
            now,
            &host,
        );
        assert!(host.snapshot_for_output("DP-1").audio.iter().any(|sample| *sample > 0.0));

        integration.audio_source = "monitor-b".to_string();
        let (second_generation, second_spec) = supervisor
            .reconcile(&integration, now + Duration::from_millis(1), &host)
            .expect("changing source starts a fresh worker generation");
        assert_eq!(second_spec.source, "monitor-b");
        assert_ne!(first_generation, second_generation);
        assert!(host.snapshot_for_output("DP-1").audio.iter().all(|sample| *sample == 0.0));

        supervisor.apply_event(
            AudioWorkerEvent::Samples {
                generation: first_generation,
                samples: Arc::from(vec![0.9_f32; AUDIO_SPECTRUM_BINS * 2]),
            },
            now + Duration::from_millis(2),
            &host,
        );
        assert!(host.snapshot_for_output("DP-1").audio.iter().all(|sample| *sample == 0.0));

        supervisor.apply_event(
            AudioWorkerEvent::Samples {
                generation: second_generation,
                samples: Arc::from(vec![0.25_f32; AUDIO_SPECTRUM_BINS * 2]),
            },
            now + Duration::from_millis(3),
            &host,
        );
        assert!(host.snapshot_for_output("DP-1").audio.iter().any(|sample| *sample > 0.0));
        let (third_generation, third_spec) = supervisor
            .expire_if_stale(now + Duration::from_secs(10), Duration::from_secs(2), &host)
            .expect("stale audio worker must be replaced");
        assert_ne!(second_generation, third_generation);
        assert_eq!(third_spec.source, "monitor-b");
        assert!(host.snapshot_for_output("DP-1").audio.iter().all(|sample| *sample == 0.0));

        supervisor.apply_event(
            AudioWorkerEvent::Samples {
                generation: second_generation,
                samples: Arc::from(vec![0.8_f32; AUDIO_SPECTRUM_BINS * 2]),
            },
            now + Duration::from_secs(10),
            &host,
        );
        assert!(host.snapshot_for_output("DP-1").audio.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn host_runtime_shutdown_does_not_wait_for_a_blocked_collector() {
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let collector = thread::spawn(move || {
            let _ = release_rx.recv();
        });
        let shutdown_requested = Arc::new(AtomicBool::new(false));
        let runtime = HostIntegrationRuntime {
            shared: HostIntegrations::default(),
            handles: vec![collector],
            shutdown: shutdown_requested.clone(),
        };
        let (done_tx, done_rx) = mpsc::channel();
        let shutdown = thread::spawn(move || {
            runtime.shutdown();
            let _ = done_tx.send(());
        });

        let returned_without_collector = done_rx.recv_timeout(Duration::from_millis(500)).is_ok();
        let _ = release_tx.send(());
        let _ = shutdown.join();

        assert!(
            returned_without_collector,
            "runtime shutdown must not depend on a blocking host collector returning"
        );
        assert!(shutdown_requested.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn worker_gate_coalesces_replacements_until_the_old_worker_exits() {
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker = IntegrationIoWorker {
            cancel: cancel.clone(),
            handle: thread::spawn(move || {
                let _ = release_rx.recv();
            }),
        };
        let mut gate = IntegrationWorkerGate::<u64>::default();
        gate.set_active(worker);

        gate.request(Some(1));
        gate.request(Some(2));
        gate.request(Some(3));

        assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
        assert!(matches!(gate.worker, Some(ManagedIntegrationWorker::Retiring(_))));
        assert_eq!(gate.pending, Some(3));
        assert_eq!(gate.take_startable(), None);

        let _ = release_tx.send(());
        for _ in 0..100 {
            gate.reap();
            if gate.worker.is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }

        assert!(gate.worker.is_none());
        assert_eq!(gate.take_startable(), Some(3));
    }

    #[test]
    fn runtime_status_can_be_appended_to_config_without_duplicate_tables() {
        let host = HostIntegrations::default();
        let config = crate::config::Config::default().to_toml_pretty().expect("serialize config");
        let combined = format!("{config}\n{}", host.render_status_toml());
        let parsed =
            toml::from_str::<toml::Value>(&combined).expect("combined status is valid TOML");
        assert!(parsed.get("integrations").is_some());
        assert!(parsed.get("integration_runtime").is_some());
    }
}
