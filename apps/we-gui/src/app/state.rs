use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::PathBuf,
    time::Instant,
};

use iced::{widget::pane_grid, window, Size, Theme};
use we_core::{
    config::{LaunchSettings, RuntimeRuleAction, SceneAppearance, SceneDay, ScenePower},
    playlist::PlaylistMode,
    wallpaper::{properties::UserPropertySchema, WallpaperEntry, WallpaperType},
};

use crate::{
    domain::{
        i18n::Language,
        library_scan::LibraryScanScheduler,
        playlist_editor::{LegacyShuffleMigration, MoveDirection},
        runtime_status::{NoticeLevel, RuntimeStatus, UiNotice},
        scene_editor::SceneEditor,
        settings::{ScaleModeOption, UiSettings},
        ui_state::{AnimatedPreview, GifFrame, MainView, Pane, PendingConfirm, SettingsTab, Sidebar},
        workshop::{WorkshopMessage, WorkshopState},
    },
    platform::tray,
    services::runtime::{
        DaemonApplyOutcome, DaemonStatus, DoctorEntry, OwnedDaemonChild, PlaylistActionOutcome,
        ReloadContext,
    },
    ui::sidebar::detail::DetailMessage,
};

pub(crate) struct App {
    pub entries: Vec<WallpaperEntry>,
    pub selected_id: Option<String>,
    pub selected_schema: UserPropertySchema,
    pub fps_input: String,
    pub resolution_width: String,
    pub resolution_height: String,
    pub config_path: PathBuf,
    pub runtime_child: OwnedDaemonChild,
    pub viewport_width: f32,
    pub layerd_available: bool,
    pub launch_settings: LaunchSettings,
    pub ui_settings: UiSettings,
    pub show_settings: bool,
    pub settings_tab: SettingsTab,
    pub sidebar: Option<Sidebar>,
    pub detail_tab: crate::ui::sidebar::detail::DetailTab,
    pub property_filter: crate::domain::property_search::PropertyFilter,
    pub playback_paused: bool,
    pub playback_running: bool,
    pub search_query: String,
    pub type_filter: Option<WallpaperType>,
    pub filtered_entry_indices: Vec<usize>,
    pub panes: pane_grid::State<Pane>,
    pub animated_previews: HashMap<PathBuf, AnimatedPreview>,
    pub gif_preview_desired: HashSet<PathBuf>,
    pub gif_preview_loading: HashSet<(u64, PathBuf)>,
    pub gif_preview_failed: HashSet<PathBuf>,
    pub gif_preview_generation: u64,
    pub library_scroll_y: f32,
    pub library_viewport_width: f32,
    pub library_viewport_height: f32,
    pub library_scan: LibraryScanScheduler,
    pub tray: Option<tray::TrayController>,
    pub main_window_id: Option<window::Id>,
    pub theme: Theme,
    pub runtime_shutdown: bool,
    pub outputs: Vec<String>,
    /// Rotated on-screen size per output, for the aspect-ratio warning.
    pub output_geometry: std::collections::BTreeMap<String, (u32, u32)>,
    /// Pending "wallpaper shape doesn't match" confirmation: one line per display.
    pub aspect_confirm: Option<Vec<String>>,
    /// Pending confirmation dialog for destructive actions.
    pub pending_confirm: Option<PendingConfirm>,
    pub selected_outputs: BTreeSet<String>,
    pub running_source: Option<String>,
    pub language: Language,
    pub preferences_path: Option<PathBuf>,
    pub runtime_status: RuntimeStatus,
    pub notice: Option<UiNotice>,
    pub doctor_entries: Vec<DoctorEntry>,
    pub doctor_pending: bool,
    pub doctor_error: Option<String>,
    pub autostart_enabled: bool,
    pub autostart_system_managed: bool,
    pub autostart_pending: bool,
    pub autostart_error: Option<String>,
    /// Whether wallpapers are silenced through the daemon's runtime mute
    /// (tray tick or `we-layerd ctl mute`), mirrored from the status poll.
    pub wallpapers_muted: bool,
    /// When the tray last changed the mute. A status reply fetched before that command
    /// describes the old state, so it must not flip the tick back while this is fresh.
    pub mute_changed_at: Option<Instant>,
    pub gui_autostart_enabled: bool,
    pub gui_autostart_pending: bool,
    pub gui_autostart_error: Option<String>,
    pub preferences_generation: u64,
    pub playlist_selected: Option<String>,
    pub playlist_new_name_input: String,
    pub playlist_name_input: String,
    pub playlist_default_duration_input: String,
    pub playlist_entry_duration_inputs: Vec<String>,
    pub runtime_playlist_active: Option<String>,
    pub runtime_playlist_index: Option<usize>,
    pub runtime_outputs: std::collections::BTreeMap<String, OutputRuntimeState>,
    pub profile_selected: Option<String>,
    pub profile_new_name_input: String,
    pub profile_name_input: String,
    pub scene_editor: SceneEditor,
    pub legacy_shuffle: LegacyShuffleMigration,
    pub playlist_migration_completed: bool,
    pub live_update_in_flight: bool,
    pub live_update_dirty: bool,
    pub main_view: MainView,
    pub workshop: WorkshopState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OutputRuntimeState {
    pub(crate) source: String,
    pub(crate) playlist_active: Option<String>,
    pub(crate) playlist_index: Option<usize>,
}

impl App {
    pub(crate) fn selected_wallpaper_is_running(&self) -> bool {
        let Some(selected_id) = self.selected_id.as_deref() else { return false };
        let Some(entry) = self.entries.iter().find(|entry| entry.id == selected_id) else {
            return false;
        };
        let source = entry.project_json.parent().unwrap_or(&entry.project_json).to_string_lossy();
        if !self.runtime_outputs.is_empty() {
            return self.playback_running
                && !self.playback_paused
                && self
                    .runtime_outputs
                    .iter()
                    .filter(|(output, _)| {
                        self.selected_outputs.is_empty() || self.selected_outputs.contains(*output)
                    })
                    .any(|(_, runtime)| runtime.source == source.as_ref());
        }
        self.playback_running
            && !self.playback_paused
            && self.running_source.as_deref() == Some(source.as_ref())
    }

    /// Quitting the GUI must not take the wallpaper down with it: the daemon
    /// runs detached and only the explicit Stop action ends it. Forget the
    /// child handle (dropping a `Child` never kills the process).
    pub(crate) fn release_owned_runtime(&mut self) {
        if self.runtime_shutdown {
            return;
        }
        self.runtime_shutdown = true;
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            // On macOS and Windows, quitting the tray app must stop the wallpaper daemon
            // so no unreachable tray-less background process remains.
            let mut guard = self.runtime_child.lock().unwrap_or_else(|p| p.into_inner());
            if self.layerd_available || guard.is_some() {
                let _ = crate::services::runtime::stop(&mut guard);
            }
            return;
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let mut guard = self.runtime_child.lock().unwrap_or_else(|p| p.into_inner());
            let _ = crate::services::runtime::reap(&mut guard);
            *guard = None;
        }
    }

    pub(crate) fn clear_playback_state(&mut self) {
        self.playback_running = false;
        self.playback_paused = false;
        self.running_source = None;
        self.runtime_playlist_active = None;
        self.runtime_playlist_index = None;
        self.runtime_outputs.clear();
    }

    pub(crate) fn set_notice(&mut self, level: NoticeLevel, message: impl Into<String>) {
        self.notice = Some(UiNotice::new(level, message));
    }

    pub(crate) fn set_status_notice(&mut self, level: NoticeLevel, status: RuntimeStatus) {
        let message = self.language.runtime_status(&status);
        self.set_notice(level, message);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.release_owned_runtime();
        super::workshop_update::disconnect_helper_now();
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Message {
    AutoScan,
    RefreshLibrary,
    ScanCompleted(u64, Result<Vec<WallpaperEntry>, String>),
    GifLoaded { generation: u64, path: PathBuf, result: Result<Vec<GifFrame>, String> },
    GifTick,
    LibraryScrolled { offset_y: f32, viewport_width: f32, viewport_height: f32 },
    SelectWallpaper(usize),
    PlayPressed,
    StopPressed,
    SettingsPressed,
    SearchChanged(String),
    FocusSearch,
    TypeFilterSelected(Option<WallpaperType>),
    PaneResized(pane_grid::ResizeEvent),
    AssetsPathChanged(String),
    WorkshopPathChanged(String),
    RendererLibraryPathChanged(String),
    RendererCachePathChanged(String),
    PickAssetsPath,
    PickWorkshopPath,
    AssetsPathPicked(Option<PathBuf>),
    WorkshopPathPicked(Option<PathBuf>),
    FpsLimitChanged(String),
    InteractiveToggled(bool),
    InputModeSelected(we_core::config::InputMode),
    ForceSceneAudioLoopToggled(bool),
    ShowFpsToggled(bool),
    ScaleModeSelected(ScaleModeOption),
    MediaIntegrationToggled(bool),
    AudioSpectrumToggled(bool),
    AudioSourceChanged(String),
    AudioSourceApply,
    FocusedRuleSelected(we_core::config::RuntimeRuleAction),
    MaximizedRuleSelected(we_core::config::RuntimeRuleAction),
    FullscreenRuleSelected(we_core::config::RuntimeRuleAction),
    RulesAllOutputsToggled(bool),
    FullscreenAllOutputsToggled(bool),
    PreferDmabufToggled(bool),
    AllowShmFallbackToggled(bool),
    AutostartStatusLoaded(Result<crate::services::autostart::AutostartStatus, String>),
    AutostartToggled(bool),
    GuiAutostartStatusLoaded(Result<bool, String>),
    GuiAutostartToggled(bool),
    GuiAutostartUpdated { enabled: bool, result: Result<(), String> },
    AutostartUpdated { enabled: bool, result: Result<(), String> },
    LanguageSelected(Language),
    PreferencesSaved { generation: u64, result: Result<(), String> },
    Detail(DetailMessage),
    StatusLoaded(Result<DaemonStatus, String>),
    StatusTick,
    PlaylistsPressed,
    ProfilesPressed,
    ScenesPressed,
    SceneSelect(usize),
    SceneAdd,
    SceneEnabledToggled(bool),
    SceneDuplicate,
    SceneDelete,
    SceneMove(MoveDirection),
    SceneProfileSelected(String),
    SceneStartChanged(String),
    SceneEndChanged(String),
    SceneAllDay,
    SceneDayToggled(SceneDay, bool),
    ScenePowerSelected(Option<ScenePower>),
    SceneAppearanceSelected(Option<SceneAppearance>),
    SceneOutputToggled(String, bool),
    SceneOutputNameChanged(String),
    SceneAddOutput,
    SceneBatteryFpsChanged(String),
    SceneBatteryActionSelected(RuntimeRuleAction),
    SceneSave,
    SceneDiscard,
    ScenePreviewTimeChanged(String),
    ScenePreviewDaySelected(SceneDay),
    ScenePreviewPowerSelected(Option<ScenePower>),
    ScenePreviewAppearanceSelected(Option<SceneAppearance>),
    ScenePreviewOutputToggled(String, bool),
    PlaylistSelect(String),
    PlaylistNewNameChanged(String),
    PlaylistCreate,
    PlaylistNameChanged(String),
    PlaylistRename,
    PlaylistDelete,
    PlaylistModeSelected(PlaylistMode),
    PlaylistDefaultDurationChanged(String),
    PlaylistDefaultDurationPreset(String),
    PlaylistDefaultDurationApply,
    PlaylistEntryDurationChanged { index: usize, value: String },
    PlaylistEntryDurationApply(usize),
    PlaylistEntryDurationClear(usize),
    PlaylistEntryMove { index: usize, direction: MoveDirection },
    PlaylistEntryRemove(usize),
    AddWallpaperToSelectedPlaylist(usize),
    PlaylistPlay,
    PlaylistNext,
    PlaylistPrevious,
    PlaylistStop,
    ProfileSelect(String),
    ProfileNewNameChanged(String),
    ProfileCreate,
    ProfileNameChanged(String),
    ProfileRename,
    ProfileDelete,
    ProfileSaveCurrent,
    ProfileApply,
    WindowResized(Size),
    WindowCloseRequested(window::Id),
    WindowOpened(window::Id),
    WindowClosed(window::Id),
    TrayTick,
    ThemeTick,
    AppearanceDetected(crate::ui::theme::palette::Appearance),
    ExitRequested,
    TrayAction(tray::TrayAction),
    OutputsLoaded(Result<Vec<String>, String>),
    AspectConfirmApply,
    AspectConfirmCancel,
    OutputGeometryLoaded(Result<Vec<crate::services::runtime::OutputGeometry>, String>),
    ToggleOutput(String),
    LiveUpdateCompleted(Result<(), String>),
    DismissNotice,
    EscapePressed,
    RunDoctor,
    DoctorLoaded(Result<Vec<DoctorEntry>, String>),
    CopyDiagnostics,
    StopCompleted(bool),
    PlaybackControlCompleted { pause: bool, result: Result<(), String> },
    SceneReloadCompleted(Result<bool, String>),
    DaemonApplyCompleted {
        playlist_active: Option<String>,
        single_source: Option<String>,
        result: Result<DaemonApplyOutcome, String>,
    },
    DaemonReloadCompleted {
        context: ReloadContext,
        result: Result<(), String>,
    },
    PlaylistActionCompleted(Result<PlaylistActionOutcome, String>),
    SettingsTabSelected(SettingsTab),
    OpenDiagnostics,
    ConfirmRequested(PendingConfirm),
    ConfirmAccepted,
    ConfirmCancelled,
    Workshop(WorkshopMessage),
}
