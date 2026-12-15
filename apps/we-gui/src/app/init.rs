use std::{collections::HashMap, path::PathBuf};

use iced::{widget::pane_grid, window, Task, Theme};
use we_core::{
    config::{load_launch_settings, LaunchSettings},
    steam,
    wallpaper::properties::UserPropertySchema,
};

use crate::{
    domain::{
        playlist_editor::LegacyShuffleMigration,
        runtime_status::RuntimeStatus,
        scene_editor::SceneEditor,
        settings::{ScaleModeOption, UiSettings},
        ui_state::{MainView, Pane},
        workshop::WorkshopState,
    },
    platform::tray,
    services::preferences,
    ui::sidebar::detail::DetailTab,
};

use super::{App, Message};

pub(crate) fn initialize(open_window: bool) -> (App, Task<Message>) {
    let preferences_path = preferences::path();
    let system_language = crate::domain::i18n::Language::detect_system();
    let preferences = preferences_path
        .as_deref()
        .map(|path| preferences::load_with_default_language(path, system_language))
        .unwrap_or(preferences::GuiPreferences {
            language: system_language,
            ..preferences::GuiPreferences::default()
        });
    let language = preferences.language;
    // Without a tray icon a windowless launch would be an invisible process the user cannot
    // reach or quit, so fall back to showing the window.
    let tray = tray::TrayController::new(language).ok();
    let open_window = open_window || tray.is_none();
    let config_path = steam::default_config_path().unwrap_or_else(|| PathBuf::from("config.toml"));
    let mut launch_settings =
        load_launch_settings(&config_path).unwrap_or_else(|_| LaunchSettings::default());
    if launch_settings.workshop_path.trim().is_empty() {
        launch_settings.workshop_path = steam::discover_workshop_wallpaper_root()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
    }
    if launch_settings.assets_path.trim().is_empty() {
        launch_settings.assets_path = steam::discover_wallpaper_engine_path()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
    }
    let ui_settings = UiSettings {
        assets_path: launch_settings.assets_path.clone(),
        workshop_path: launch_settings.workshop_path.clone(),
        renderer_library_path: launch_settings.renderer_library_path.clone(),
        renderer_cache_path: launch_settings.renderer_cache_path.clone(),
        prefer_dmabuf: launch_settings.prefer_dmabuf,
        allow_shm_fallback: launch_settings.allow_shm_fallback,
        interactive: launch_settings.interactive,
        input_mode: launch_settings.input_mode,
        force_scene_audio_loop: launch_settings.force_scene_audio_loop,
        fps_limit: launch_settings.fps_limit.to_string(),
        show_fps: launch_settings.show_fps,
        scale_mode: ScaleModeOption::from(launch_settings.scale_mode),
        media_integration: launch_settings.integrations.media,
        audio_spectrum: launch_settings.integrations.audio_spectrum,
        audio_source: launch_settings.integrations.audio_source.clone(),
        rule_focused: launch_settings.rules.focused,
        rule_maximized: launch_settings.rules.maximized,
        rule_fullscreen: launch_settings.rules.fullscreen,
        rule_all_outputs: launch_settings.rules.all_outputs,
        rule_fullscreen_all_outputs: launch_settings.rules.fullscreen_all_outputs,
    };
    let playlist_selected = launch_settings
        .playlists
        .active
        .clone()
        .or_else(|| launch_settings.playlists.definitions.keys().next().cloned());
    let playlist_name_input = playlist_selected.clone().unwrap_or_default();
    let playlist_default_duration_input = playlist_selected
        .as_deref()
        .and_then(|name| launch_settings.playlists.definitions.get(name))
        .map(|playlist| playlist.default_duration_ms.to_string())
        .unwrap_or_default();
    let playlist_entry_duration_inputs = playlist_selected
        .as_deref()
        .and_then(|name| launch_settings.playlists.definitions.get(name))
        .map(|playlist| {
            playlist
                .items
                .iter()
                .map(|item| item.duration_ms.map(|value| value.to_string()).unwrap_or_default())
                .collect()
        })
        .unwrap_or_default();
    let profile_selected = launch_settings
        .profiles
        .active
        .clone()
        .or_else(|| launch_settings.profiles.definitions.keys().next().cloned());
    let profile_name_input = profile_selected.clone().unwrap_or_default();

    let scene_editor = SceneEditor::new(&launch_settings);
    let layerd_available = crate::services::runtime::layerd_is_available();
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let runtime_child = if !open_window && layerd_available && config_path.is_file() {
        // When launched at login into the tray/menu bar (`--tray`), restore the saved
        // wallpaper session under the GUI's lifecycle so Quit stops it cleanly.
        crate::services::runtime::start(&config_path).ok()
    } else {
        None
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let runtime_child = None;
    let runtime_child = crate::services::runtime::new_owned_child(runtime_child);
    (
        App {
            entries: Vec::new(),
            selected_id: None,
            selected_schema: UserPropertySchema { entries: Vec::new() },
            fps_input: String::new(),
            resolution_width: String::new(),
            resolution_height: String::new(),
            config_path,
            runtime_child,
            viewport_width: 1280.0,
            layerd_available,
            launch_settings,
            ui_settings,
            show_settings: false,
            settings_tab: Default::default(),
            sidebar: None,
            detail_tab: DetailTab::Actions,
            property_filter: Default::default(),
            playback_paused: false,
            playback_running: false,
            search_query: String::new(),
            type_filter: None,
            filtered_entry_indices: Vec::new(),
            panes: pane_grid::State::with_configuration(pane_grid::Configuration::Split {
                axis: pane_grid::Axis::Vertical,
                ratio: 0.68,
                a: Box::new(pane_grid::Configuration::Pane(Pane::Library)),
                b: Box::new(pane_grid::Configuration::Pane(Pane::Sidebar)),
            }),
            animated_previews: HashMap::new(),
            gif_preview_desired: Default::default(),
            gif_preview_loading: Default::default(),
            gif_preview_failed: Default::default(),
            gif_preview_generation: 0,
            library_scroll_y: 0.0,
            library_viewport_width: 860.0,
            library_viewport_height: 720.0,
            library_scan: Default::default(),
            tray,
            main_window_id: None,
            theme: detect_system_theme(),
            runtime_shutdown: false,
            outputs: Vec::new(),
            output_geometry: Default::default(),
            aspect_confirm: None,
            pending_confirm: None,
            selected_outputs: Default::default(),
            running_source: None,
            language,
            preferences_path,
            runtime_status: RuntimeStatus::DaemonNotRunning,
            notice: None,
            doctor_entries: Vec::new(),
            doctor_pending: false,
            doctor_error: None,
            autostart_enabled: false,
            autostart_system_managed: false,
            autostart_pending: true,
            autostart_error: None,
            wallpapers_muted: false,
            mute_changed_at: None,
            gui_autostart_enabled: false,
            gui_autostart_pending: true,
            gui_autostart_error: None,
            preferences_generation: 0,
            playlist_selected,
            playlist_new_name_input: String::new(),
            playlist_name_input,
            playlist_default_duration_input,
            playlist_entry_duration_inputs,
            runtime_playlist_active: None,
            runtime_playlist_index: None,
            runtime_outputs: Default::default(),
            profile_selected,
            profile_new_name_input: String::new(),
            profile_name_input,
            scene_editor,
            legacy_shuffle: LegacyShuffleMigration {
                enabled: preferences.shuffle_enabled,
                interval_ms: preferences.shuffle_interval_ms,
                include_video: preferences.shuffle_include_video,
                include_scene: preferences.shuffle_include_scene,
                include_web: preferences.shuffle_include_web,
            },
            playlist_migration_completed: preferences.playlist_migration_completed,
            live_update_in_flight: false,
            live_update_dirty: false,
            main_view: MainView::Library,
            workshop: WorkshopState::default(),
        },
        Task::batch({
            let mut tasks = vec![
                Task::done(Message::AutoScan),
                Task::perform(crate::services::runtime::fetch_outputs(), Message::OutputsLoaded),
                Task::perform(
                    crate::services::runtime::fetch_output_geometry(),
                    Message::OutputGeometryLoaded,
                ),
                Task::perform(
                    async { crate::services::autostart::status() },
                    Message::AutostartStatusLoaded,
                ),
                Task::perform(
                    async { crate::services::autostart::gui_status() },
                    Message::GuiAutostartStatusLoaded,
                ),
            ];
            if open_window {
                tasks.push(window::open(window_settings()).1.map(Message::WindowOpened));
            }
            tasks
        }),
    )
}

pub(crate) fn detect_system_theme() -> Theme {
    crate::ui::theme::palette::current_theme()
}

pub(crate) fn window_settings() -> window::Settings {
    let icon = tray::render_svg_rgba(tray::APP_LOGO_SVG, 64)
        .ok()
        .and_then(|rgba| window::icon::from_rgba(rgba, 64, 64).ok());
    #[cfg(target_os = "linux")]
    let platform_specific = window::settings::PlatformSpecific {
        application_id: "we-gui".to_string(),
        ..window::settings::PlatformSpecific::default()
    };
    #[cfg(not(target_os = "linux"))]
    let platform_specific = window::settings::PlatformSpecific::default();
    window::Settings {
        min_size: Some(iced::Size::new(720.0, 480.0)),
        icon,
        platform_specific,
        ..window::Settings::default()
    }
}

#[cfg(test)]
mod tests {
    use super::window_settings;

    #[test]
    fn window_settings_includes_icon_and_linux_application_id() {
        let settings = window_settings();
        assert!(settings.icon.is_some(), "window icon should be populated from logo svg");
        #[cfg(target_os = "linux")]
        assert_eq!(settings.platform_specific.application_id, "we-gui");
    }
}
