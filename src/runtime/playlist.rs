use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use tracing::warn;
use we_core::config::OutputBinding;
use we_core::playlist::{
    Playlist, PlaylistConfig, PlaylistCursor, PlaylistCursorSnapshot, PlaylistItem,
};
use we_core::wallpaper::settings::{RenderResolution, WallpaperSettings};

use crate::{config::Config, ipc::OutputPlaylistAction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdvanceDirection {
    Next,
    Previous,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlaylistSelection {
    pub(crate) index: usize,
    pub(crate) wallpaper_id: String,
    pub(crate) source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct PlaylistRuntimeSnapshot {
    pub(crate) active_playlist: String,
    pub(crate) cursor: PlaylistCursorSnapshot,
}

#[derive(Debug, Clone)]
pub(crate) struct PlaylistRuntime {
    config: PlaylistConfig,
    active_playlist: Option<String>,
    cursor: PlaylistCursor,
    timer_started_at: Option<Instant>,
    elapsed_before_pause: Duration,
    paused: bool,
    auto_paused: bool,
    exhausted: bool,
    seed: u64,
}

impl PlaylistRuntime {
    pub(crate) fn new(config: PlaylistConfig, random_seed: u64) -> Self {
        let active_playlist =
            config.active.as_ref().filter(|name| config.definitions.contains_key(*name)).cloned();
        let item_count = active_playlist
            .as_deref()
            .and_then(|name| config.definitions.get(name))
            .map(|playlist| playlist.items.len())
            .unwrap_or(0);
        Self {
            config,
            active_playlist,
            cursor: PlaylistCursor::new(item_count, random_seed),
            timer_started_at: None,
            elapsed_before_pause: Duration::ZERO,
            paused: false,
            auto_paused: false,
            exhausted: false,
            seed: random_seed,
        }
    }

    pub(crate) fn restore(
        config: PlaylistConfig,
        snapshot: PlaylistRuntimeSnapshot,
        now: Instant,
    ) -> Self {
        let mut runtime = Self::new(config, snapshot.cursor.random_state);
        if runtime.config.definitions.contains_key(&snapshot.active_playlist) {
            runtime.active_playlist = Some(snapshot.active_playlist.clone());
            runtime.config.active = Some(snapshot.active_playlist);
            let item_count =
                runtime.active_playlist_definition().map(|p| p.items.len()).unwrap_or(0);
            runtime.cursor = PlaylistCursor::restore(item_count, snapshot.cursor);
            if runtime.cursor.current_index().is_some() {
                runtime.timer_started_at = Some(now);
            }
        }
        runtime
    }

    pub(crate) fn configure(&mut self, config: PlaylistConfig, now: Instant) {
        let previous_snapshot = self.snapshot();
        let previous_active = self.active_playlist.clone();
        let previous_active_definition = self.active_playlist_definition().cloned();
        self.config = config;
        self.active_playlist = self
            .config
            .active
            .as_ref()
            .filter(|name| self.config.definitions.contains_key(*name))
            .cloned();
        if self.active_playlist == previous_active
            && self.active_playlist_definition() == previous_active_definition.as_ref()
        {
            return;
        }
        self.exhausted = false;

        if self.active_playlist == previous_active {
            if let Some(snapshot) = previous_snapshot {
                let item_count =
                    self.active_playlist_definition().map(|p| p.items.len()).unwrap_or(0);
                self.cursor = PlaylistCursor::restore(item_count, snapshot.cursor);
                self.reset_timer(now);
                return;
            }
        }

        let item_count = self.active_playlist_definition().map(|p| p.items.len()).unwrap_or(0);
        self.seed = next_seed(self.seed);
        self.cursor = PlaylistCursor::new(item_count, self.seed);
        self.reset_timer(now);
    }

    pub(crate) fn play(&mut self, name: &str, now: Instant) -> Result<PlaylistSelection, String> {
        let Some(playlist) = self.config.definitions.get(name) else {
            return Err(format!("playlist '{name}' does not exist"));
        };
        if playlist.items.is_empty() {
            return Err(format!("playlist '{name}' is empty"));
        }
        self.active_playlist = Some(name.to_string());
        self.config.active = Some(name.to_string());
        self.seed = next_seed(self.seed);
        self.cursor = PlaylistCursor::new(playlist.items.len(), self.seed);
        self.exhausted = false;
        let index =
            self.cursor.start(playlist).ok_or_else(|| format!("playlist '{name}' is empty"))?;
        self.reset_timer(now);
        self.selection_at(index).ok_or_else(|| "playlist selection is invalid".to_string())
    }

    pub(crate) fn stop(&mut self) {
        self.active_playlist = None;
        self.config.active = None;
        self.timer_started_at = None;
        self.elapsed_before_pause = Duration::ZERO;
        self.exhausted = false;
    }

    pub(crate) fn is_effectively_paused(&self) -> bool {
        self.paused || self.auto_paused
    }

    pub(crate) fn ensure_started(&mut self, now: Instant) -> Option<PlaylistSelection> {
        if self.exhausted {
            return None;
        }
        let playlist = self.active_playlist_definition()?.clone();
        let index = self.cursor.start(&playlist)?;
        if self.timer_started_at.is_none() && !self.is_effectively_paused() {
            self.timer_started_at = Some(now);
        }
        self.selection_at(index)
    }

    pub(crate) fn current_selection(&self) -> Option<PlaylistSelection> {
        self.selection_at(self.cursor.current_index()?)
    }

    pub(crate) fn active_name(&self) -> Option<&str> {
        self.active_playlist.as_deref()
    }

    pub(crate) fn due_selection<F>(
        &mut self,
        now: Instant,
        playable: F,
    ) -> Option<PlaylistSelection>
    where
        F: Fn(&PlaylistItem) -> bool,
    {
        if self.is_effectively_paused() || self.exhausted {
            return None;
        }
        self.ensure_started(now)?;
        if !self.is_due(now) {
            return None;
        }
        self.advance(AdvanceDirection::Next, now, playable)
    }

    pub(crate) fn is_due(&self, now: Instant) -> bool {
        if self.is_effectively_paused() || self.exhausted {
            return false;
        }
        self.active_playlist_definition()
            .zip(self.cursor.current_index())
            .and_then(|(playlist, index)| playlist.timed_duration_for(index))
            .is_some_and(|duration| self.elapsed(now) >= duration)
    }

    pub(crate) fn next_due_in(&self, now: Instant) -> Option<Duration> {
        if self.is_effectively_paused() || self.exhausted {
            return None;
        }
        let (playlist, index) =
            self.active_playlist_definition().zip(self.cursor.current_index())?;
        let duration = playlist.timed_duration_for(index)?;
        Some(duration.saturating_sub(self.elapsed(now)))
    }

    pub(crate) fn advance<F>(
        &mut self,
        direction: AdvanceDirection,
        now: Instant,
        playable: F,
    ) -> Option<PlaylistSelection>
    where
        F: Fn(&PlaylistItem) -> bool,
    {
        if self.exhausted && direction == AdvanceDirection::Next {
            return None;
        }
        let playlist = self.active_playlist_definition()?.clone();
        if self.cursor.current_index().is_none() {
            self.cursor.start(&playlist)?;
        }

        let attempts = playlist.items.len().max(1);
        for _ in 0..attempts {
            let index = match direction {
                AdvanceDirection::Next => self.cursor.next(&playlist),
                AdvanceDirection::Previous => self.cursor.previous(&playlist),
            };
            let Some(index) = index else {
                if direction == AdvanceDirection::Next {
                    self.exhausted = true;
                    self.timer_started_at = None;
                }
                return None;
            };
            let item = playlist.items.get(index)?;
            if playable(item) {
                self.exhausted = false;
                self.reset_timer(now);
                return self.selection_at(index);
            }
        }
        None
    }

    pub(crate) fn pause(&mut self, now: Instant) {
        if self.paused {
            return;
        }
        if !self.auto_paused {
            if let Some(started) = self.timer_started_at.take() {
                self.elapsed_before_pause += now.saturating_duration_since(started);
            }
        }
        self.paused = true;
    }

    pub(crate) fn resume(&mut self, now: Instant) {
        if !self.paused {
            return;
        }
        self.paused = false;
        if !self.auto_paused && self.current_selection().is_some() && !self.exhausted {
            self.timer_started_at = Some(now);
        }
    }

    pub(crate) fn set_auto_paused(&mut self, auto_paused: bool, now: Instant) {
        if self.auto_paused == auto_paused {
            return;
        }
        if auto_paused {
            if !self.paused {
                if let Some(started) = self.timer_started_at.take() {
                    self.elapsed_before_pause += now.saturating_duration_since(started);
                }
            }
            self.auto_paused = true;
        } else {
            self.auto_paused = false;
            if !self.paused && self.current_selection().is_some() && !self.exhausted {
                self.timer_started_at = Some(now);
            }
        }
    }

    pub(crate) fn snapshot(&self) -> Option<PlaylistRuntimeSnapshot> {
        Some(PlaylistRuntimeSnapshot {
            active_playlist: self.active_playlist.clone()?,
            cursor: self.cursor.snapshot(),
        })
    }

    pub(crate) fn render_status_toml(&self) -> String {
        let mut lines = vec!["[playlist_runtime]".to_string()];
        match self.active_playlist.as_deref() {
            Some(name) => lines.push(format!("active = {:?}", name)),
            None => lines.push("active = false".to_string()),
        }
        if let Some(selection) = self.current_selection() {
            lines.push(format!("index = {}", selection.index));
            lines.push(format!("wallpaper_id = {:?}", selection.wallpaper_id));
            lines.push(format!("source = {:?}", selection.source));
        }
        lines.push(format!("paused = {}", self.is_effectively_paused()));
        lines.push(format!("exhausted = {}", self.exhausted));
        lines.join("\n")
    }

    fn active_playlist_definition(&self) -> Option<&Playlist> {
        self.config.definitions.get(self.active_playlist.as_deref()?)
    }

    fn selection_at(&self, index: usize) -> Option<PlaylistSelection> {
        let playlist_name = self.active_playlist.as_ref()?;
        let item = self.config.definitions.get(playlist_name)?.items.get(index)?;
        Some(PlaylistSelection {
            index,
            wallpaper_id: item.wallpaper_id.clone(),
            source: item.source.clone(),
        })
    }

    fn elapsed(&self, now: Instant) -> Duration {
        let live = self
            .timer_started_at
            .map(|started| now.saturating_duration_since(started))
            .unwrap_or(Duration::ZERO);
        self.elapsed_before_pause + live
    }

    fn reset_timer(&mut self, now: Instant) {
        self.elapsed_before_pause = Duration::ZERO;
        self.timer_started_at = if self.is_effectively_paused() { None } else { Some(now) };
    }
}

pub(crate) fn state_path_for_config(config_path: Option<&Path>) -> Option<PathBuf> {
    config_path.map(|path| {
        let mut state_path = path.as_os_str().to_os_string();
        state_path.push(".playlist-state.json");
        PathBuf::from(state_path)
    })
}

pub(crate) fn output_state_path_for_config(config_path: Option<&Path>) -> Option<PathBuf> {
    config_path.map(|path| {
        let mut state_path = path.as_os_str().to_os_string();
        state_path.push(".output-playlists-state.json");
        PathBuf::from(state_path)
    })
}

static OUTPUT_STATE_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Default)]
struct OutputPlaylistStateInner {
    path: Option<PathBuf>,
    outputs: BTreeMap<String, PlaylistRuntimeSnapshot>,
}

/// Thread-safe store that persists per-output playlist cursors across daemon restarts.
#[derive(Debug, Clone, Default)]
pub struct OutputPlaylistStateStore {
    inner: Arc<Mutex<OutputPlaylistStateInner>>,
}

impl OutputPlaylistStateStore {
    pub(crate) fn load(path: Option<PathBuf>) -> Self {
        let outputs = match path.as_deref() {
            Some(path) => match load_output_snapshots(path) {
                Ok(map) => map,
                Err(error) => {
                    warn!(%error, path = %path.display(), "ignoring invalid per-output playlist state");
                    BTreeMap::new()
                }
            },
            None => BTreeMap::new(),
        };
        Self { inner: Arc::new(Mutex::new(OutputPlaylistStateInner { path, outputs })) }
    }

    pub(crate) fn snapshot_for(
        &self,
        output: &str,
        expected_playlist: &str,
    ) -> Option<PlaylistRuntimeSnapshot> {
        let guard = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .outputs
            .get(output)
            .filter(|snapshot| snapshot.active_playlist == expected_playlist)
            .cloned()
    }

    pub(crate) fn save(&self, output: &str, snapshot: Option<PlaylistRuntimeSnapshot>) {
        let (path, map_to_write) = {
            let mut guard = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let changed = match snapshot {
                Some(snapshot) => {
                    guard.outputs.insert(output.to_string(), snapshot);
                    true
                }
                None => guard.outputs.remove(output).is_some(),
            };
            if !changed {
                return;
            }
            (guard.path.clone(), guard.outputs.clone())
        };
        if let Some(path) = path {
            if let Err(error) = persist_output_snapshots(&path, &map_to_write) {
                warn!(%error, output = %output, path = %path.display(), "failed to persist per-output playlist state");
            }
        }
    }
}

pub(crate) fn prepare_output_playlist(
    output: &str,
    playlist_name: Option<&str>,
    config: &mut Config,
    state_store: &OutputPlaylistStateStore,
) -> Result<Option<PlaylistRuntime>> {
    let Some(playlist_name) = playlist_name else {
        config.playlists.active = None;
        state_store.save(output, None);
        return Ok(None);
    };
    if !config.playlists.definitions.contains_key(playlist_name) {
        bail!("output '{output}' references missing playlist '{playlist_name}'");
    }
    config.playlists.active = Some(playlist_name.to_string());
    let now = Instant::now();
    let mut runtime = match state_store.snapshot_for(output, playlist_name) {
        Some(snapshot) => PlaylistRuntime::restore(config.playlists.clone(), snapshot, now),
        None => PlaylistRuntime::new(config.playlists.clone(), random_seed()),
    };
    let selection = runtime
        .ensure_started(now)
        .filter(playlist_selection_is_available)
        .or_else(|| runtime.advance(AdvanceDirection::Next, now, playlist_item_is_available))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "output '{output}' playlist '{playlist_name}' has no playable wallpaper"
            )
        })?;
    apply_selection_to_config(config, &selection)?;
    state_store.save(output, runtime.snapshot());
    Ok(Some(runtime))
}

pub(crate) fn apply_output_playlist_action<F>(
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
    apply_selection_to_config(config, &selection)?;
    Ok(None)
}

fn playlist_selection_is_available(selection: &PlaylistSelection) -> bool {
    Path::new(&selection.source).join("project.json").is_file()
}

pub(crate) fn playlist_item_is_available(item: &PlaylistItem) -> bool {
    Path::new(&item.source).join("project.json").is_file()
}

fn load_output_snapshots(path: &Path) -> Result<BTreeMap<String, PlaylistRuntimeSnapshot>> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", path.display()))
        }
    };
    serde_json::from_str(&raw)
        .with_context(|| format!("invalid per-output playlist state in {}", path.display()))
}

fn persist_output_snapshots(
    path: &Path,
    snapshots: &BTreeMap<String, PlaylistRuntimeSnapshot>,
) -> Result<()> {
    if snapshots.is_empty() {
        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error).with_context(|| format!("failed to remove {}", path.display()))
            }
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let raw = serde_json::to_vec_pretty(snapshots)
        .context("failed to serialize per-output playlist state")?;
    let seq = OUTPUT_STATE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(format!(".{}.{seq}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    fs::write(&temporary, raw)
        .with_context(|| format!("failed to write {}", temporary.display()))?;
    fs::rename(&temporary, path).with_context(|| format!("failed to replace {}", path.display()))
}

pub(crate) fn load_snapshot(path: &Path) -> Result<Option<PlaylistRuntimeSnapshot>> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", path.display()))
        }
    };
    serde_json::from_str(&raw)
        .map(Some)
        .with_context(|| format!("invalid playlist runtime state in {}", path.display()))
}

pub(crate) fn persist_snapshot(
    path: &Path,
    snapshot: Option<&PlaylistRuntimeSnapshot>,
) -> Result<()> {
    let Some(snapshot) = snapshot else {
        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error).with_context(|| format!("failed to remove {}", path.display()))
            }
        }
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let raw = serde_json::to_vec_pretty(snapshot).context("failed to serialize playlist state")?;
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    fs::write(&temporary, raw)
        .with_context(|| format!("failed to write {}", temporary.display()))?;
    fs::rename(&temporary, path).with_context(|| format!("failed to replace {}", path.display()))
}

pub(crate) fn random_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15)
}

pub(crate) fn apply_selection_to_config(
    config: &mut Config,
    selection: &PlaylistSelection,
) -> Result<()> {
    config.renderer.source = selection.source.clone();
    let wallpaper_profile = config.wallpapers.get(&selection.wallpaper_id).cloned();
    let wallpaper = wallpaper_profile.clone().unwrap_or_else(WallpaperSettings::default);
    let fps_limit = config.renderer.max_fps.unwrap_or(config.renderer.fps).clamp(1, 360);
    config.renderer.fps = wallpaper.fps.min(fps_limit).clamp(1, 360);
    config.renderer.speed = wallpaper.speed;
    config.renderer.volume = wallpaper.volume;
    config.renderer.muted = wallpaper.muted;
    if let Some(profile) = wallpaper_profile {
        config.renderer.msaa_samples = profile.msaa_samples.max(1);
    }
    config.renderer.fill_mode = wallpaper.fill_mode;
    config.renderer.rotation_degrees = wallpaper.rotation_degrees.degrees();
    match wallpaper.render_resolution {
        RenderResolution::Automatic => {
            config.renderer.render_width = None;
            config.renderer.render_height = None;
        }
        RenderResolution::Fixed { width, height } => {
            config.renderer.render_width = Some(width.max(1));
            config.renderer.render_height = Some(height.max(1));
        }
    }
    config.renderer.options_json = Some(we_core::config::merge_scene_source_options(
        config.renderer.options_json.as_deref(),
        Some(wallpaper.user_properties),
        config.general.force_scene_audio_loop,
    )?);
    Ok(())
}

fn next_seed(seed: u64) -> u64 {
    seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    use we_core::playlist::{Playlist, PlaylistConfig, PlaylistItem, PlaylistMode};

    use super::{load_snapshot, persist_snapshot, AdvanceDirection, PlaylistRuntime};

    fn config(mode: PlaylistMode, ids: &[&str]) -> PlaylistConfig {
        let mut config =
            PlaylistConfig { active: Some("daily".to_string()), ..PlaylistConfig::default() };
        config.definitions.insert(
            "daily".to_string(),
            Playlist {
                mode,
                default_duration_ms: 1_000,
                items: ids
                    .iter()
                    .map(|id| PlaylistItem {
                        wallpaper_id: (*id).to_string(),
                        source: format!("/wallpapers/{id}"),
                        duration_ms: None,
                    })
                    .collect(),
            },
        );
        config
    }

    #[test]
    fn timer_freezes_while_paused_and_resumes_from_the_same_elapsed_time() {
        let started = Instant::now();
        let mut runtime = PlaylistRuntime::new(config(PlaylistMode::Repeat, &["a", "b"]), 5);
        runtime.ensure_started(started).expect("playlist starts");

        runtime.pause(started + Duration::from_millis(400));
        assert!(runtime.due_selection(started + Duration::from_secs(10), |_| true).is_none());

        runtime.resume(started + Duration::from_secs(10));
        assert!(runtime.due_selection(started + Duration::from_millis(10_599), |_| true).is_none());
        assert_eq!(
            runtime
                .due_selection(started + Duration::from_millis(10_600), |_| true)
                .expect("remaining 600ms expires")
                .wallpaper_id,
            "b"
        );
    }

    #[test]
    fn unrelated_playlist_definition_refresh_preserves_active_elapsed_time() {
        let started = Instant::now();
        let mut playlist_config = config(PlaylistMode::Repeat, &["a", "b"]);
        let mut runtime = PlaylistRuntime::new(playlist_config.clone(), 7);
        runtime.ensure_started(started).expect("playlist starts");

        playlist_config.definitions.insert("later".to_string(), Playlist::default());
        runtime.configure(playlist_config, started + Duration::from_millis(400));

        assert_eq!(
            runtime
                .due_selection(started + Duration::from_millis(1_000), |_| true)
                .expect("unrelated refresh must not restart the active timer")
                .wallpaper_id,
            "b"
        );
    }

    #[test]
    fn progression_skips_unavailable_wallpapers_without_ending_the_playlist() {
        let started = Instant::now();
        let mut runtime =
            PlaylistRuntime::new(config(PlaylistMode::Repeat, &["a", "missing", "c"]), 9);
        runtime.ensure_started(started).expect("playlist starts");

        let selection = runtime
            .advance(AdvanceDirection::Next, started, |item| item.wallpaper_id != "missing")
            .expect("a later playable item exists");
        assert_eq!(selection.wallpaper_id, "c");
    }

    #[test]
    fn playlist_selection_clamps_profile_fps_to_global_cap() {
        let mut runtime_config = crate::config::Config::default();
        runtime_config.renderer.max_fps = Some(30);
        runtime_config.wallpapers.insert(
            "video".to_string(),
            we_core::wallpaper::settings::WallpaperSettings { fps: 144, ..Default::default() },
        );
        let selection = super::PlaylistSelection {
            index: 0,
            wallpaper_id: "video".to_string(),
            source: "/wallpapers/video".to_string(),
        };

        super::apply_selection_to_config(&mut runtime_config, &selection)
            .expect("apply playlist selection");

        assert_eq!(runtime_config.renderer.fps, 30);
    }

    #[test]
    fn profileless_playlist_selection_preserves_global_msaa() {
        let mut runtime_config = crate::config::Config::default();
        runtime_config.renderer.msaa_samples = 8;
        let selection = super::PlaylistSelection {
            index: 0,
            wallpaper_id: "scene".to_string(),
            source: "/wallpapers/scene".to_string(),
        };

        super::apply_selection_to_config(&mut runtime_config, &selection)
            .expect("apply playlist selection");

        assert_eq!(runtime_config.renderer.msaa_samples, 8);
    }

    #[test]
    fn restored_snapshot_resumes_at_the_same_item_with_a_fresh_timer() {
        let started = Instant::now();
        let playlist_config = config(PlaylistMode::Repeat, &["a", "b", "c"]);
        let mut runtime = PlaylistRuntime::new(playlist_config.clone(), 17);
        runtime.ensure_started(started).expect("playlist starts");
        runtime
            .advance(AdvanceDirection::Next, started + Duration::from_secs(1), |_| true)
            .expect("advance to second item");
        let snapshot = runtime.snapshot().expect("runtime snapshot");

        let restored_at = started + Duration::from_secs(30);
        let mut restored = PlaylistRuntime::restore(playlist_config, snapshot, restored_at);
        assert_eq!(restored.current_selection().expect("current item").wallpaper_id, "b");
        assert!(restored
            .due_selection(restored_at + Duration::from_millis(999), |_| true)
            .is_none());
        assert_eq!(
            restored
                .due_selection(restored_at + Duration::from_millis(1_000), |_| true)
                .expect("fresh timer expires")
                .wallpaper_id,
            "c"
        );
    }

    #[test]
    fn clearing_playlist_runtime_state_prevents_a_stopped_playlist_from_restoring() {
        let suffix = SystemTime::now().duration_since(UNIX_EPOCH).expect("system clock").as_nanos();
        let root = std::env::temp_dir()
            .join(format!("we-layerd-playlist-runtime-state-{}-{suffix}", std::process::id()));
        let path = root.join("runtime.json");
        let started = Instant::now();
        let mut runtime = PlaylistRuntime::new(config(PlaylistMode::Repeat, &["a", "b"]), 23);
        runtime.ensure_started(started).expect("playlist starts");
        let snapshot = runtime.snapshot().expect("active runtime snapshot");

        persist_snapshot(&path, Some(&snapshot)).expect("persist active playlist state");
        assert!(load_snapshot(&path).expect("load active state").is_some());

        runtime.stop();
        persist_snapshot(&path, runtime.snapshot().as_ref()).expect("clear stopped playlist state");
        assert_eq!(load_snapshot(&path).expect("load cleared state"), None);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn per_output_playlist_state_store_persists_and_restores_matching_cursors() {
        let suffix = SystemTime::now().duration_since(UNIX_EPOCH).expect("system clock").as_nanos();
        let root = std::env::temp_dir()
            .join(format!("we-layerd-output-playlists-{}-{suffix}", std::process::id()));
        let path = root.join("config.toml.output-playlists-state.json");
        let started = Instant::now();
        let mut runtime = PlaylistRuntime::new(config(PlaylistMode::Repeat, &["a", "b", "c"]), 31);
        runtime.ensure_started(started).expect("playlist starts");
        runtime
            .advance(AdvanceDirection::Next, started + Duration::from_secs(1), |_| true)
            .expect("advance to second item");
        let snapshot = runtime.snapshot().expect("snapshot");

        let store = super::OutputPlaylistStateStore::load(Some(path.clone()));
        store.save("DP-1", Some(snapshot.clone()));

        let reloaded = super::OutputPlaylistStateStore::load(Some(path.clone()));
        assert_eq!(reloaded.snapshot_for("DP-1", "daily"), Some(snapshot));
        assert_eq!(reloaded.snapshot_for("DP-1", "other"), None);
        assert_eq!(reloaded.snapshot_for("HDMI-1", "daily"), None);

        reloaded.save("DP-1", None);
        assert!(!path.exists(), "empty output playlist state file should be removed");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn output_playlist_binding_starts_and_restores_an_independent_cursor() {
        use super::{apply_output_playlist_action, playlist_item_is_available, prepare_output_playlist};
        use crate::{config::Config, ipc::OutputPlaylistAction};
        use we_core::config::OutputBinding;

        let suffix = SystemTime::now().duration_since(UNIX_EPOCH).expect("system clock").as_nanos();
        let root = std::env::temp_dir()
            .join(format!("we-layerd-output-binding-{}-{suffix}", std::process::id()));
        let mut first = Config {
            playlists: config(PlaylistMode::Repeat, &["a", "b"]),
            ..Config::default()
        };
        let items = &mut first.playlists.definitions.get_mut("daily").unwrap().items;
        for item in items {
            let wallpaper = root.join(&item.wallpaper_id);
            fs::create_dir_all(&wallpaper).unwrap();
            fs::write(wallpaper.join("project.json"), r#"{"type":"scene"}"#).unwrap();
            item.source = wallpaper.to_str().unwrap().to_string();
        }
        let mut second = first.clone();
        let store = super::OutputPlaylistStateStore::default();
        let mut runtime = prepare_output_playlist("DP-1", Some("daily"), &mut first, &store)
            .unwrap()
            .unwrap();
        assert_eq!(first.renderer.source, root.join("a").to_str().unwrap());
        assert_eq!(
            apply_output_playlist_action(
                &mut runtime,
                &mut first,
                &OutputPlaylistAction::Next,
                Instant::now(),
                playlist_item_is_available,
            )
            .unwrap(),
            None,
        );
        store.save("DP-1", runtime.snapshot());
        prepare_output_playlist("DP-1", Some("daily"), &mut first, &store).unwrap().unwrap();
        prepare_output_playlist("DP-2", Some("daily"), &mut second, &store).unwrap().unwrap();
        assert_eq!(first.renderer.source, root.join("b").to_str().unwrap());
        assert_eq!(second.renderer.source, root.join("a").to_str().unwrap());
        assert_eq!(
            apply_output_playlist_action(
                &mut runtime,
                &mut first,
                &OutputPlaylistAction::Stop,
                Instant::now(),
                playlist_item_is_available,
            )
            .unwrap(),
            Some(OutputBinding::wallpaper("b".to_string(), first.renderer.source.clone())),
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn auto_pause_freezes_playlist_timer_and_preserves_manual_pause() {
        let mut runtime = PlaylistRuntime::new(config(PlaylistMode::Repeat, &["a", "b"]), 1);
        let t0 = Instant::now();
        assert_eq!(runtime.ensure_started(t0).unwrap().wallpaper_id, "a");
        assert!(runtime.next_due_in(t0).is_some());

        // Enter auto-pause after 400ms (out of 1000ms).
        runtime.set_auto_paused(true, t0 + Duration::from_millis(400));
        assert!(runtime.is_effectively_paused());
        assert_eq!(runtime.next_due_in(t0 + Duration::from_secs(10)), None);
        assert!(runtime.due_selection(t0 + Duration::from_secs(10), |_| true).is_none());

        // Also manually pause; releasing auto-pause must keep manual pause active.
        runtime.pause(t0 + Duration::from_secs(5));
        runtime.set_auto_paused(false, t0 + Duration::from_secs(10));
        assert!(runtime.is_effectively_paused());
        assert!(runtime.due_selection(t0 + Duration::from_secs(15), |_| true).is_none());

        // Resuming manual pause restores only the remaining 600ms.
        let t_resume = t0 + Duration::from_secs(20);
        runtime.resume(t_resume);
        assert!(!runtime.is_effectively_paused());
        assert!(runtime.due_selection(t_resume + Duration::from_millis(500), |_| true).is_none());
        assert_eq!(
            runtime.due_selection(t_resume + Duration::from_millis(650), |_| true).unwrap().wallpaper_id,
            "b"
        );
    }
}
