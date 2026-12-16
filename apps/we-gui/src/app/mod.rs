mod detail_update;
mod init;
mod scene_update;
mod settings;
mod signal;
mod state;
mod subscription;
mod update;
mod view;
mod workshop_update;
pub(crate) use state::{App, Message};
pub fn run(open_window: bool) -> iced::Result {
    signal::install().expect("install GUI shutdown signal handler");
    iced::daemon(
        // BootFn::boot takes no arguments; capture the tray-only flag in the closure.
        move || init::initialize(open_window),
        update::update,
        view::daemon_view,
    )
    .title("WE Layerd")
    .theme(|app: &App, _window| app.theme.clone())
    .subscription(subscription::subscription)
    .run()
}

pub fn was_interrupted() -> bool {
    signal::was_interrupted()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    #[cfg(unix)]
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        sync::Mutex,
        time::{SystemTime, UNIX_EPOCH},
    };

    use iced::{widget::pane_grid, Theme};

    use super::{settings::sync_from_ui, update, App, Message};
    use crate::domain::ui_state::Sidebar;
    use crate::services::runtime::DaemonStatus;
    use we_core::wallpaper::{WallpaperEntry, WallpaperType};
    use crate::{
        domain::{
            i18n::Language,
            playlist_editor::LegacyShuffleMigration,
            runtime_status::RuntimeStatus,
            settings::{ScaleModeOption, UiSettings},
            ui_state::{MainView, Pane},
            workshop::WorkshopState,
        },
        ui::sidebar::detail::DetailTab,
    };
    use we_core::{
        config::{LaunchSettings, ScaleMode},
        wallpaper::properties::UserPropertySchema,
    };

    #[cfg(unix)]
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn test_ui_settings() -> UiSettings {
        UiSettings {
            assets_path: "/opt/wallpaper_engine".to_string(),
            workshop_path: "/tmp/workshop/content/431960".to_string(),
            renderer_library_path: "/opt/libwallpaper-engine-renderer.so".to_string(),
            renderer_cache_path: "~/.cache/we-layerd/test".to_string(),
            prefer_dmabuf: false,
            allow_shm_fallback: true,
            interactive: false,
            input_mode: we_core::config::InputMode::BackgroundProxy,
            force_scene_audio_loop: true,
            fps_limit: "144".to_string(),
            show_fps: true,
            scale_mode: ScaleModeOption::Stretch,
            media_integration: true,
            audio_spectrum: false,
            audio_source: "@DEFAULT_MONITOR@".to_string(),
            rule_focused: we_core::config::RuntimeRuleAction::Keep,
            rule_maximized: we_core::config::RuntimeRuleAction::Mute,
            rule_fullscreen: we_core::config::RuntimeRuleAction::Pause,
            rule_all_outputs: false,
            rule_fullscreen_all_outputs: false,
        }
    }

    fn legacy_shuffle() -> LegacyShuffleMigration {
        LegacyShuffleMigration {
            enabled: false,
            interval_ms: 1_800_000,
            include_video: true,
            include_scene: true,
            include_web: true,
        }
    }

    #[test]
    fn sync_launch_settings_copies_workshop_path_from_ui() {
        let ui_settings = test_ui_settings();
        let mut launch_settings = LaunchSettings::default();

        sync_from_ui(&ui_settings, &mut launch_settings);

        assert_eq!(launch_settings.workshop_path, "/tmp/workshop/content/431960");
        assert_eq!(launch_settings.assets_path, "/opt/wallpaper_engine");
        assert_eq!(launch_settings.renderer_library_path, "/opt/libwallpaper-engine-renderer.so");
        assert_eq!(launch_settings.renderer_cache_path, "~/.cache/we-layerd/test");
        assert!(!launch_settings.prefer_dmabuf);
        assert!(launch_settings.allow_shm_fallback);
        assert!(!launch_settings.interactive);
        assert_eq!(launch_settings.input_mode, we_core::config::InputMode::BackgroundProxy);
        assert_eq!(launch_settings.backend, we_core::config::Backend::Auto);
        assert!(launch_settings.force_scene_audio_loop);
        assert_eq!(launch_settings.scale_mode, ScaleMode::Stretch);
    }


    pub(super) fn aspect_test_app(entries: Vec<WallpaperEntry>) -> App {
        let temp = std::env::temp_dir().join(format!("we-gui-aspect-app-{}", std::process::id()));
        let preferences_path = temp.join("gui.toml");
        let mut app = App {
            entries: Vec::new(),
            selected_id: None,
            selected_schema: UserPropertySchema { entries: Vec::new() },
            fps_input: String::new(),
            resolution_width: String::new(),
            resolution_height: String::new(),
            config_path: temp.join("config.toml"),
            runtime_child: crate::services::runtime::new_owned_child(None),
            viewport_width: 1280.0,
            layerd_available: true,
            launch_settings: LaunchSettings::default(),
            ui_settings: test_ui_settings(),
            show_settings: true,
            settings_tab: crate::domain::ui_state::SettingsTab::General,
            sidebar: None,
            detail_tab: DetailTab::Actions,
            property_filter: Default::default(),
            playback_paused: false,
            playback_running: false,
            search_query: String::new(),
            type_filter: None,
            filtered_entry_indices: Vec::new(),
            panes: pane_grid::State::with_configuration(pane_grid::Configuration::Pane(
                Pane::Library,
            )),
            animated_previews: HashMap::new(),
            gif_preview_desired: Default::default(),
            gif_preview_loading: Default::default(),
            gif_preview_failed: Default::default(),
            gif_preview_generation: 0,
            library_scroll_y: 0.0,
            library_viewport_width: 860.0,
            library_viewport_height: 720.0,
            library_scan: Default::default(),
            tray: None,
            main_window_id: None,
            theme: Theme::Dark,
            runtime_shutdown: true,
            outputs: Vec::new(),
            output_geometry: Default::default(),
            aspect_confirm: None,
            pending_confirm: None,
            selected_outputs: Default::default(),
            running_source: None,
            language: Language::English,
            preferences_path: Some(preferences_path.clone()),
            runtime_status: RuntimeStatus::DaemonNotRunning,
            notice: None,
            doctor_entries: Vec::new(),
            doctor_pending: false,
            doctor_error: None,
            autostart_enabled: false,
            autostart_system_managed: false,
            autostart_pending: false,
            autostart_error: None,
            wallpapers_muted: false,
            mute_changed_at: None,
            gui_autostart_enabled: false,
            gui_autostart_pending: false,
            gui_autostart_error: None,
            preferences_generation: 0,
            playlist_selected: None,
            playlist_new_name_input: String::new(),
            playlist_name_input: String::new(),
            playlist_default_duration_input: String::new(),
            playlist_entry_duration_inputs: Vec::new(),
            runtime_playlist_active: None,
            runtime_playlist_index: None,
            runtime_outputs: Default::default(),
            profile_selected: None,
            profile_new_name_input: String::new(),
            profile_name_input: String::new(),
            scene_editor: crate::domain::scene_editor::SceneEditor::new(&LaunchSettings::default()),
            legacy_shuffle: legacy_shuffle(),
            playlist_migration_completed: true,
            live_update_in_flight: false,
            live_update_dirty: false,
            main_view: MainView::Library,
            workshop: WorkshopState::default(),
        };
        app.entries = entries;
        app
    }

    fn scene_entry(dir: &std::path::Path, id: &str, ty: WallpaperType) -> WallpaperEntry {
        WallpaperEntry {
            id: id.to_string(),
            project_json: dir.join("project.json"),
            title: id.to_string(),
            ty,
            preview: None,
            source_file: None,
        }
    }

    fn write_scene(dir: &std::path::Path, width: u32, height: u32) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join("scene.json"),
            format!(r#"{{"general":{{"orthogonalprojection":{{"width":{width},"height":{height}}}}}}}"#),
        )
        .unwrap();
    }

    #[test]
    fn applying_a_portrait_scene_to_a_landscape_display_asks_for_confirmation() {
        let dir = std::env::temp_dir().join(format!("we-gui-portrait-{}", std::process::id()));
        write_scene(&dir, 1080, 1920);
        let mut app = aspect_test_app(vec![scene_entry(&dir, "portrait", WallpaperType::Scene)]);
        app.selected_id = Some("portrait".to_string());
        app.sidebar = Some(Sidebar::Detail);
        app.outputs = vec!["DP-3".to_string(), "HDMI-1".to_string()];
        app.selected_outputs = app.outputs.iter().cloned().collect();
        app.output_geometry =
            [("DP-3".to_string(), (2560, 1440)), ("HDMI-1".to_string(), (1080, 1920))].into();

        let _ = update::update(&mut app, Message::PlayPressed);
        let warnings = app.aspect_confirm.clone().expect("confirmation dialog");
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("DP-3"), "{warnings:?}");

        let _ = update::update(&mut app, Message::AspectConfirmCancel);
        assert!(app.aspect_confirm.is_none());

        // Only the matching portrait display selected: no dialog.
        app.selected_outputs = ["HDMI-1".to_string()].into();
        app.layerd_available = false; // stop before touching a real daemon
        let _ = update::update(&mut app, Message::PlayPressed);
        assert!(app.aspect_confirm.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn applying_a_landscape_scene_to_the_portrait_display_stays_silent() {
        let dir = std::env::temp_dir().join(format!("we-gui-landscape-{}", std::process::id()));
        write_scene(&dir, 1560, 960);
        let mut app = aspect_test_app(vec![scene_entry(&dir, "wide", WallpaperType::Scene)]);
        app.selected_id = Some("wide".to_string());
        app.sidebar = Some(Sidebar::Detail);
        app.outputs = vec!["DP-3".to_string(), "HDMI-1".to_string()];
        app.selected_outputs = app.outputs.iter().cloned().collect();
        app.output_geometry =
            [("DP-3".to_string(), (2560, 1440)), ("HDMI-1".to_string(), (1080, 1920))].into();
        app.layerd_available = false;
        let _ = update::update(&mut app, Message::PlayPressed);
        assert!(app.aspect_confirm.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn applying_a_web_wallpaper_to_two_displays_warns_it_shows_on_one() {
        let dir = std::env::temp_dir().join(format!("we-gui-web-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = aspect_test_app(vec![scene_entry(&dir, "web", WallpaperType::Web)]);
        app.selected_id = Some("web".to_string());
        app.sidebar = Some(Sidebar::Detail);
        app.outputs = vec!["DP-3".to_string(), "HDMI-1".to_string()];
        app.selected_outputs = app.outputs.iter().cloned().collect();
        app.output_geometry =
            [("DP-3".to_string(), (2560, 1440)), ("HDMI-1".to_string(), (1080, 1920))].into();

        let _ = update::update(&mut app, Message::PlayPressed);
        let warnings = app.aspect_confirm.clone().expect("web warning dialog");
        assert_eq!(warnings.len(), 1, "{warnings:?}");

        let _ = update::update(&mut app, Message::AspectConfirmCancel);
        app.selected_outputs = ["DP-3".to_string()].into();
        app.layerd_available = false;
        let _ = update::update(&mut app, Message::PlayPressed);
        assert!(app.aspect_confirm.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn language_switch_updates_headless_state_and_queues_independent_save() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let temp = std::env::temp_dir().join(format!("we-gui-language-{suffix}"));
        let preferences_path = temp.join("gui.toml");
        let mut app = App {
            entries: Vec::new(),
            selected_id: None,
            selected_schema: UserPropertySchema { entries: Vec::new() },
            fps_input: String::new(),
            resolution_width: String::new(),
            resolution_height: String::new(),
            config_path: temp.join("config.toml"),
            runtime_child: crate::services::runtime::new_owned_child(None),
            viewport_width: 1280.0,
            layerd_available: true,
            launch_settings: LaunchSettings::default(),
            ui_settings: test_ui_settings(),
            show_settings: true,
            settings_tab: crate::domain::ui_state::SettingsTab::General,
            sidebar: None,
            detail_tab: DetailTab::Actions,
            property_filter: Default::default(),
            playback_paused: false,
            playback_running: false,
            search_query: String::new(),
            type_filter: None,
            filtered_entry_indices: Vec::new(),
            panes: pane_grid::State::with_configuration(pane_grid::Configuration::Pane(
                Pane::Library,
            )),
            animated_previews: HashMap::new(),
            gif_preview_desired: Default::default(),
            gif_preview_loading: Default::default(),
            gif_preview_failed: Default::default(),
            gif_preview_generation: 0,
            library_scroll_y: 0.0,
            library_viewport_width: 860.0,
            library_viewport_height: 720.0,
            library_scan: Default::default(),
            tray: None,
            main_window_id: None,
            theme: Theme::Dark,
            runtime_shutdown: true,
            outputs: Vec::new(),
            output_geometry: Default::default(),
            aspect_confirm: None,
            pending_confirm: None,
            selected_outputs: Default::default(),
            running_source: None,
            language: Language::English,
            preferences_path: Some(preferences_path.clone()),
            runtime_status: RuntimeStatus::DaemonNotRunning,
            notice: None,
            doctor_entries: Vec::new(),
            doctor_pending: false,
            doctor_error: None,
            autostart_enabled: false,
            autostart_system_managed: false,
            autostart_pending: false,
            autostart_error: None,
            wallpapers_muted: false,
            mute_changed_at: None,
            gui_autostart_enabled: false,
            gui_autostart_pending: false,
            gui_autostart_error: None,
            preferences_generation: 0,
            playlist_selected: None,
            playlist_new_name_input: String::new(),
            playlist_name_input: String::new(),
            playlist_default_duration_input: String::new(),
            playlist_entry_duration_inputs: Vec::new(),
            runtime_playlist_active: None,
            runtime_playlist_index: None,
            runtime_outputs: Default::default(),
            profile_selected: None,
            profile_new_name_input: String::new(),
            profile_name_input: String::new(),
            scene_editor: crate::domain::scene_editor::SceneEditor::new(&LaunchSettings::default()),
            legacy_shuffle: legacy_shuffle(),
            playlist_migration_completed: true,
            live_update_in_flight: false,
            live_update_dirty: false,
            main_view: MainView::Library,
            workshop: WorkshopState::default(),
        };

        let _task =
            update::update(&mut app, Message::LanguageSelected(Language::SimplifiedChinese));

        assert_eq!(app.language, Language::SimplifiedChinese);
        assert_eq!(app.preferences_generation, 1);
        assert!(!app.config_path.exists());

        let _newest_task = update::update(&mut app, Message::LanguageSelected(Language::English));
        let _retry_task = update::update(
            &mut app,
            Message::PreferencesSaved { generation: 1, result: Err("stale failure".to_string()) },
        );
        assert_eq!(app.language, Language::English);
        assert_eq!(app.preferences_generation, 2);
        assert_eq!(app.runtime_status, RuntimeStatus::DaemonNotRunning);

        let _completed_task = update::update(
            &mut app,
            Message::PreferencesSaved { generation: 2, result: Err("disk full".to_string()) },
        );
        assert_eq!(app.runtime_status, RuntimeStatus::DaemonNotRunning);
        let notice = app.notice.as_ref().expect("preferences save error notice");
        assert_eq!(notice.level, crate::domain::runtime_status::NoticeLevel::Error);
        assert_eq!(
            notice.message,
            Language::English
                .runtime_status(&RuntimeStatus::PreferencesSaveFailed("disk full".to_string()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn dropping_gui_leaves_unowned_layerd_running() {
        let _lock = ENV_LOCK.lock().expect("environment lock");
        let suffix = SystemTime::now().duration_since(UNIX_EPOCH).expect("system clock").as_nanos();
        let temp = std::env::temp_dir().join(format!("we-gui-exit-{suffix}"));
        let command = temp.join("we-layerd");
        let log = temp.join("commands.log");
        fs::create_dir_all(&temp).expect("create test directory");
        fs::write(&command, "#!/bin/sh\nprintf '%s\n' \"$*\" >> \"$WE_GUI_TEST_LOG\"\n")
            .expect("write fake we-layerd");
        let mut permissions = fs::metadata(&command).expect("fake command metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&command, permissions).expect("make fake command executable");

        let old_path = std::env::var_os("PATH");
        let old_log = std::env::var_os("WE_GUI_TEST_LOG");
        std::env::set_var("PATH", &temp);
        std::env::set_var("WE_GUI_TEST_LOG", &log);

        let app = App {
            entries: Vec::new(),
            selected_id: None,
            selected_schema: UserPropertySchema { entries: Vec::new() },
            fps_input: String::new(),
            resolution_width: String::new(),
            resolution_height: String::new(),
            config_path: temp.join("config.toml"),
            runtime_child: crate::services::runtime::new_owned_child(None),
            viewport_width: 1280.0,
            layerd_available: true,
            launch_settings: LaunchSettings::default(),
            ui_settings: test_ui_settings(),
            show_settings: false,
            settings_tab: crate::domain::ui_state::SettingsTab::General,
            sidebar: None,
            detail_tab: DetailTab::Actions,
            property_filter: Default::default(),
            playback_paused: false,
            playback_running: true,
            search_query: String::new(),
            type_filter: None,
            filtered_entry_indices: Vec::new(),
            panes: pane_grid::State::with_configuration(pane_grid::Configuration::Pane(
                Pane::Library,
            )),
            animated_previews: HashMap::new(),
            gif_preview_desired: Default::default(),
            gif_preview_loading: Default::default(),
            gif_preview_failed: Default::default(),
            gif_preview_generation: 0,
            library_scroll_y: 0.0,
            library_viewport_width: 860.0,
            library_viewport_height: 720.0,
            library_scan: Default::default(),
            tray: None,
            main_window_id: None,
            theme: Theme::Dark,
            runtime_shutdown: false,
            outputs: Vec::new(),
            output_geometry: Default::default(),
            aspect_confirm: None,
            pending_confirm: None,
            selected_outputs: Default::default(),
            running_source: None,
            language: Language::English,
            preferences_path: None,
            runtime_status: RuntimeStatus::DaemonNotRunning,
            notice: None,
            doctor_entries: Vec::new(),
            doctor_pending: false,
            doctor_error: None,
            autostart_enabled: false,
            autostart_system_managed: false,
            autostart_pending: false,
            autostart_error: None,
            wallpapers_muted: false,
            mute_changed_at: None,
            gui_autostart_enabled: false,
            gui_autostart_pending: false,
            gui_autostart_error: None,
            preferences_generation: 0,
            playlist_selected: None,
            playlist_new_name_input: String::new(),
            playlist_name_input: String::new(),
            playlist_default_duration_input: String::new(),
            playlist_entry_duration_inputs: Vec::new(),
            runtime_playlist_active: None,
            runtime_playlist_index: None,
            runtime_outputs: Default::default(),
            profile_selected: None,
            profile_new_name_input: String::new(),
            profile_name_input: String::new(),
            scene_editor: crate::domain::scene_editor::SceneEditor::new(&LaunchSettings::default()),
            legacy_shuffle: legacy_shuffle(),
            playlist_migration_completed: true,
            live_update_in_flight: false,
            live_update_dirty: false,
            main_view: MainView::Library,
            workshop: WorkshopState::default(),
        };
        drop(app);

        match old_path {
            Some(path) => std::env::set_var("PATH", path),
            None => std::env::remove_var("PATH"),
        }
        match old_log {
            Some(value) => std::env::set_var("WE_GUI_TEST_LOG", value),
            None => std::env::remove_var("WE_GUI_TEST_LOG"),
        }

        let commands = fs::read_to_string(&log).unwrap_or_default();
        #[cfg(target_os = "macos")]
        assert!(commands.lines().any(|line| line.trim() == "ctl stop"));
        #[cfg(not(target_os = "macos"))]
        assert!(commands.trim().is_empty());
        fs::remove_dir_all(temp).expect("remove test directory");
    }

    #[cfg(unix)]
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn runtime_restart_preserves_systemd_ownership() {
        let _lock = ENV_LOCK.lock().expect("environment lock");
        let suffix = SystemTime::now().duration_since(UNIX_EPOCH).expect("system clock").as_nanos();
        let temp = std::env::temp_dir().join(format!("we-gui-systemd-restart-{suffix}"));
        let systemctl = temp.join("systemctl");
        let layerd = temp.join("we-layerd");
        let systemctl_log = temp.join("systemctl.log");
        let layerd_log = temp.join("layerd.log");
        fs::create_dir_all(&temp).expect("create test directory");
        fs::write(
            &systemctl,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$WE_GUI_SYSTEMCTL_LOG\"\nif [ \"$1 $2 $3\" = \"--user is-active we-layerd.service\" ]; then printf 'active\\n'; exit 0; fi\nif [ \"$1 $2 $3\" = \"--user restart we-layerd.service\" ]; then exit 0; fi\nexit 1\n",
        )
        .expect("write fake systemctl");
        fs::write(&layerd, "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$WE_GUI_LAYERD_LOG\"\nexit 1\n")
            .expect("write fake we-layerd");
        for command in [&systemctl, &layerd] {
            let mut permissions =
                fs::metadata(command).expect("fake command metadata").permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(command, permissions).expect("make fake command executable");
        }

        let old_path = std::env::var_os("PATH");
        let old_systemctl_log = std::env::var_os("WE_GUI_SYSTEMCTL_LOG");
        let old_layerd_log = std::env::var_os("WE_GUI_LAYERD_LOG");
        std::env::set_var("PATH", &temp);
        std::env::set_var("WE_GUI_SYSTEMCTL_LOG", &systemctl_log);
        std::env::set_var("WE_GUI_LAYERD_LOG", &layerd_log);

        let mut owned_child = None;
        let replacement =
            crate::services::runtime::restart(&temp.join("config.toml"), &mut owned_child)
                .expect("restart systemd-managed daemon");

        match old_path {
            Some(path) => std::env::set_var("PATH", path),
            None => std::env::remove_var("PATH"),
        }
        match old_systemctl_log {
            Some(value) => std::env::set_var("WE_GUI_SYSTEMCTL_LOG", value),
            None => std::env::remove_var("WE_GUI_SYSTEMCTL_LOG"),
        }
        match old_layerd_log {
            Some(value) => std::env::set_var("WE_GUI_LAYERD_LOG", value),
            None => std::env::remove_var("WE_GUI_LAYERD_LOG"),
        }

        assert!(replacement.is_none());
        assert!(owned_child.is_none());
        let systemctl_commands = fs::read_to_string(&systemctl_log).expect("read systemctl log");
        assert_eq!(
            systemctl_commands.lines().collect::<Vec<_>>(),
            ["--user is-active we-layerd.service", "--user restart we-layerd.service"]
        );
        assert!(!layerd_log.exists());
        fs::remove_dir_all(temp).expect("remove test directory");
    }

    #[cfg(unix)]
    #[test]
    fn runtime_restart_stops_old_daemon_before_starting_new_one() {
        let _lock = ENV_LOCK.lock().expect("environment lock");
        let suffix = SystemTime::now().duration_since(UNIX_EPOCH).expect("system clock").as_nanos();
        let temp = std::env::temp_dir().join(format!("we-gui-restart-{suffix}"));
        let command = temp.join("we-layerd");
        let config = temp.join("config.toml");
        let log = temp.join("commands.log");
        fs::create_dir_all(&temp).expect("create test directory");
        fs::write(
            &command,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$WE_GUI_TEST_LOG\"\nif [ \"$1 $2\" = \"ctl status\" ]; then exit 1; fi\nif [ \"$1\" = \"run\" ]; then /usr/bin/sleep 30; fi\n",
        )
        .expect("write fake we-layerd");
        let mut permissions = fs::metadata(&command).expect("fake command metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&command, permissions).expect("make fake command executable");

        let old_path = std::env::var_os("PATH");
        let old_log = std::env::var_os("WE_GUI_TEST_LOG");
        std::env::set_var("PATH", &temp);
        std::env::set_var("WE_GUI_TEST_LOG", &log);

        let mut owned_child = None;
        let mut replacement = crate::services::runtime::restart(&config, &mut owned_child)
            .expect("restart daemon")
            .expect("direct restart should return an owned child");
        std::thread::sleep(std::time::Duration::from_millis(50));
        let _ = replacement.kill();
        let _ = replacement.wait();

        match old_path {
            Some(path) => std::env::set_var("PATH", path),
            None => std::env::remove_var("PATH"),
        }
        match old_log {
            Some(value) => std::env::set_var("WE_GUI_TEST_LOG", value),
            None => std::env::remove_var("WE_GUI_TEST_LOG"),
        }

        let commands = fs::read_to_string(&log).expect("read fake command log");
        let lines = commands.lines().collect::<Vec<_>>();
        assert_eq!(lines[0], "ctl stop");
        assert_eq!(lines[1], "ctl status");
        assert_eq!(lines[2], format!("run --config {}", config.display()));
        fs::remove_dir_all(temp).expect("remove test directory");
    }
    #[cfg(unix)]
    #[test]
    fn tray_mute_toggles_daemon_command_and_mirrors_state() {
        let _lock = ENV_LOCK.lock().expect("environment lock");
        let suffix = SystemTime::now().duration_since(UNIX_EPOCH).expect("system clock").as_nanos();
        let temp = std::env::temp_dir().join(format!("we-gui-tray-mute-{suffix}"));
        let command = temp.join("we-layerd");
        let log = temp.join("commands.log");
        fs::create_dir_all(&temp).expect("create test directory");
        fs::write(&command, "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$WE_GUI_TEST_LOG\"\nexit 0\n")
            .expect("write fake we-layerd");
        let mut permissions = fs::metadata(&command).expect("fake command metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&command, permissions).expect("make fake command executable");

        let old_path = std::env::var_os("PATH");
        let old_log = std::env::var_os("WE_GUI_TEST_LOG");
        std::env::set_var("PATH", &temp);
        std::env::set_var("WE_GUI_TEST_LOG", &log);

        let mut app = property_test_app();
        assert!(!app.wallpapers_muted);

        // Toggling the tray item sends `ctl mute` and mirrors the muted state.
        let _ = update::update(
            &mut app,
            Message::TrayAction(crate::platform::tray::TrayAction::MuteToggled),
        );
        assert!(app.wallpapers_muted);

        // Toggling again unmutes.
        let _ = update::update(
            &mut app,
            Message::TrayAction(crate::platform::tray::TrayAction::MuteToggled),
        );
        assert!(!app.wallpapers_muted);

        // The commands run on worker threads, so give them a moment to land. Environment is
        // restored only afterwards: the threads resolve `we-layerd` through PATH themselves.
        let deadline = SystemTime::now() + std::time::Duration::from_secs(5);
        let mut lines = Vec::new();
        while SystemTime::now() < deadline {
            lines =
                fs::read_to_string(&log).unwrap_or_default().lines().map(str::to_string).collect();
            if lines.len() >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        match old_path {
            Some(path) => std::env::set_var("PATH", path),
            None => std::env::remove_var("PATH"),
        }
        match old_log {
            Some(value) => std::env::set_var("WE_GUI_TEST_LOG", value),
            None => std::env::remove_var("WE_GUI_TEST_LOG"),
        }

        assert_eq!(lines, ["ctl mute", "ctl unmute"]);
        fs::remove_dir_all(temp).expect("remove test directory");
    }

    #[test]
    fn idle_status_still_syncs_the_tray_mute() {
        let mut app = property_test_app();
        // `ctl mute` works with no wallpaper playing, so the sync must not live inside the
        // running/paused branch; otherwise the tray tick lies about the daemon state.
        let idle = "phase = \"idle\"\n\n[integration_runtime]\nmanual_muted = true\n";
        let _ = update::update(
            &mut app,
            Message::StatusLoaded(Ok(DaemonStatus::Running(idle.to_string()))),
        );
        assert!(app.wallpapers_muted);

        let _ = update::update(
            &mut app,
            Message::StatusLoaded(Ok(DaemonStatus::Running(
                "[integration_runtime]\nmanual_muted = false\n".to_string(),
            ))),
        );
        assert!(!app.wallpapers_muted);
    }

    #[test]
    fn status_reply_does_not_flip_a_fresh_tray_mute() {
        let mut app = property_test_app();
        app.wallpapers_muted = true;
        app.mute_changed_at = Some(std::time::Instant::now());

        // A reply fetched before the click still says "unmuted"; it must not win while the
        // click settles, or the tick visibly flips back for a poll interval.
        let _ = update::update(
            &mut app,
            Message::StatusLoaded(Ok(DaemonStatus::Running(
                "[integration_runtime]\nmanual_muted = false\n".to_string(),
            ))),
        );
        assert!(app.wallpapers_muted);

        // Once the window is over the daemon's answer wins again (a CLI `ctl unmute` here).
        app.mute_changed_at = None;
        let _ = update::update(
            &mut app,
            Message::StatusLoaded(Ok(DaemonStatus::Running(
                "[integration_runtime]\nmanual_muted = false\n".to_string(),
            ))),
        );
        assert!(!app.wallpapers_muted);
    }

    #[test]
    fn gui_autostart_status_reply_enables_the_checkbox() {
        let mut app = property_test_app();
        // The checkbox starts insensitive until the status probe answers, so the reply must
        // clear the pending flag; otherwise it stays dead for the whole session.
        app.gui_autostart_pending = true;

        let _ = update::update(&mut app, Message::GuiAutostartStatusLoaded(Ok(true)));
        assert!(!app.gui_autostart_pending);
        assert!(app.gui_autostart_enabled);

        app.gui_autostart_pending = true;
        let _ = update::update(&mut app, Message::GuiAutostartStatusLoaded(Err("boom".into())));
        assert!(!app.gui_autostart_pending);
        assert!(app.gui_autostart_error.is_some());

        // A toggle is accepted once the probe has answered.
        app.gui_autostart_pending = false;
        app.gui_autostart_enabled = true;
        let _ = update::update(&mut app, Message::GuiAutostartToggled(false));
        assert!(app.gui_autostart_pending);
    }

    fn property_test_app() -> App {
        let nonce =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let temp =
            std::env::temp_dir().join(format!("we-gui-property-{}-{nonce}", std::process::id()));
        App {
            entries: Vec::new(),
            selected_id: None,
            selected_schema: UserPropertySchema { entries: Vec::new() },
            fps_input: String::new(),
            resolution_width: String::new(),
            resolution_height: String::new(),
            config_path: temp.join("config.toml"),
            runtime_child: crate::services::runtime::new_owned_child(None),
            viewport_width: 1280.0,
            layerd_available: true,
            launch_settings: LaunchSettings::default(),
            ui_settings: test_ui_settings(),
            show_settings: false,
            settings_tab: crate::domain::ui_state::SettingsTab::General,
            sidebar: None,
            detail_tab: DetailTab::Actions,
            property_filter: Default::default(),
            playback_paused: false,
            playback_running: false,
            search_query: String::new(),
            type_filter: None,
            filtered_entry_indices: Vec::new(),
            panes: pane_grid::State::with_configuration(pane_grid::Configuration::Pane(
                Pane::Library,
            )),
            animated_previews: HashMap::new(),
            gif_preview_desired: Default::default(),
            gif_preview_loading: Default::default(),
            gif_preview_failed: Default::default(),
            gif_preview_generation: 0,
            library_scroll_y: 0.0,
            library_viewport_width: 860.0,
            library_viewport_height: 720.0,
            library_scan: Default::default(),
            tray: None,
            main_window_id: None,
            theme: Theme::Dark,
            runtime_shutdown: true,
            outputs: Vec::new(),
            output_geometry: Default::default(),
            aspect_confirm: None,
            pending_confirm: None,
            selected_outputs: Default::default(),
            running_source: None,
            language: Language::English,
            preferences_path: None,
            runtime_status: RuntimeStatus::DaemonNotRunning,
            notice: None,
            doctor_entries: Vec::new(),
            doctor_pending: false,
            doctor_error: None,
            autostart_enabled: false,
            autostart_system_managed: false,
            autostart_pending: false,
            autostart_error: None,
            wallpapers_muted: false,
            mute_changed_at: None,
            gui_autostart_enabled: false,
            gui_autostart_pending: false,
            gui_autostart_error: None,
            preferences_generation: 0,
            playlist_selected: None,
            playlist_new_name_input: String::new(),
            playlist_name_input: String::new(),
            playlist_default_duration_input: String::new(),
            playlist_entry_duration_inputs: Vec::new(),
            runtime_playlist_active: None,
            runtime_playlist_index: None,
            runtime_outputs: Default::default(),
            profile_selected: None,
            profile_new_name_input: String::new(),
            profile_name_input: String::new(),
            scene_editor: crate::domain::scene_editor::SceneEditor::new(&LaunchSettings::default()),
            legacy_shuffle: legacy_shuffle(),
            playlist_migration_completed: true,
            live_update_in_flight: false,
            live_update_dirty: false,
            main_view: MainView::Library,
            workshop: WorkshopState::default(),
        }
    }

    fn property_fixture(app: &mut App) {
        let root = app.config_path.parent().unwrap().join("workshop");
        for id in ["100", "200"] {
            let directory = root.join(id);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(
                directory.join("project.json"),
                r#"{"title":"Fixture","type":"scene","file":"scene.pkg","general":{"properties":{
                "enabled":{"type":"bool","value":false},
                "amount":{"type":"slider","value":1,"condition":"enabled.value"},
                "image":{"type":"file","value":"base.png"},
                "note":{"type":"text","text":"Instructions","value":"Read me"}
            }}}"#,
            )
            .unwrap();
        }
        app.entries = we_core::wallpaper::scan_workshop_wallpapers(&root).unwrap();
        app.entries.sort_by(|a, b| a.id.cmp(&b.id));
        let _ = update::update(app, Message::SelectWallpaper(0));
    }

    #[test]
    fn property_filters_are_transient_and_clear_preserves_internal_mode() {
        use crate::ui::sidebar::detail::DetailMessage;
        let mut app = property_test_app();
        property_fixture(&mut app);
        let before = std::fs::read(&app.config_path).ok();
        assert_eq!(before, None, "passive wallpaper selection must not write config.toml");
        let profiles = app.launch_settings.wallpapers.clone();
        for message in [
            DetailMessage::PropertySearchChanged("amount".into()),
            DetailMessage::ModifiedPropertiesToggled(true),
            DetailMessage::InternalPropertiesToggled(true),
        ] {
            let _ = super::detail_update::update(&mut app, message);
        }
        assert_eq!(app.property_filter.query, "amount");
        assert!(app.property_filter.modified_only && app.property_filter.show_internal);
        assert_eq!(app.launch_settings.wallpapers, profiles);
        assert_eq!(std::fs::read(&app.config_path).ok(), before);
        let _ = super::detail_update::update(&mut app, DetailMessage::ClearPropertyFilters);
        assert!(app.property_filter.query.is_empty());
        assert!(!app.property_filter.modified_only);
        assert!(app.property_filter.show_internal);
        assert_eq!(std::fs::read(&app.config_path).ok(), before);
        // Selecting the same wallpaper preserves filters; switching wallpapers clears them.
        let _ = update::update(&mut app, Message::SelectWallpaper(0));
        assert!(app.property_filter.show_internal);
        let _ = update::update(&mut app, Message::SelectWallpaper(1));
        assert!(app.property_filter.query.is_empty());
        assert!(!app.property_filter.modified_only && !app.property_filter.show_internal);
        std::fs::remove_dir_all(app.config_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn individual_reset_keeps_other_edits_and_global_reset_clears_hidden_and_unknown_overrides() {
        use crate::ui::sidebar::detail::DetailMessage;
        let mut app = property_test_app();
        property_fixture(&mut app);
        for (key, value) in [
            ("amount", serde_json::json!(5)),
            ("image", serde_json::json!("custom.png")),
            ("unknown", serde_json::json!(true)),
            ("enabled", serde_json::json!(false)),
        ] {
            let _ = super::detail_update::update(
                &mut app,
                DetailMessage::PropertyChanged { key: key.into(), value },
            );
        }
        let _ =
            super::detail_update::update(&mut app, DetailMessage::ResetProperty("amount".into()));
        let profile = &app.launch_settings.wallpapers["100"];
        assert!(!profile.user_properties.contains_key("amount"));
        assert_eq!(profile.user_properties["image"], "custom.png");
        assert_eq!(app.selected_schema.values_json(&profile.user_properties)["amount"], 1);
        let persisted = we_core::config::load_launch_settings(&app.config_path).unwrap();
        assert_eq!(persisted.wallpapers["100"].user_properties, profile.user_properties);
        app.property_filter.query = "no matching rows".into();
        app.property_filter.modified_only = true;
        let _ = super::detail_update::update(&mut app, DetailMessage::ResetProperties);
        assert!(app.launch_settings.wallpapers["100"].user_properties.is_empty());
        assert!(we_core::config::load_launch_settings(&app.config_path).unwrap().wallpapers["100"]
            .user_properties
            .is_empty());
        std::fs::remove_dir_all(app.config_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn status_poll_does_not_overwrite_transient_notice_and_dismiss_clears_it() {
        use crate::domain::runtime_status::NoticeLevel;

        let mut app = property_test_app();
        app.set_status_notice(
            NoticeLevel::Error,
            RuntimeStatus::StartFailed("spawn error".to_string()),
        );
        let expected_notice = app.notice.clone();
        assert!(expected_notice.is_some());

        let _ = update::update(
            &mut app,
            Message::StatusLoaded(Ok(DaemonStatus::Running("phase = \"running\"\n".to_string()))),
        );
        assert_eq!(app.notice, expected_notice);
        assert!(matches!(app.runtime_status, RuntimeStatus::Raw(_)));

        let _ = update::update(&mut app, Message::DismissNotice);
        assert!(app.notice.is_none());
    }

    #[test]
    fn library_scan_failure_surfaces_error_notice() {
        use crate::domain::runtime_status::NoticeLevel;

        let mut app = property_test_app();
        let req = app.library_scan.request("/nonexistent/workshop".to_string()).expect("scan req");
        let _ = update::update(
            &mut app,
            Message::ScanCompleted(req.generation, Err("permission denied".to_string())),
        );
        let notice = app.notice.as_ref().expect("scan failure should set notice");
        assert_eq!(notice.level, NoticeLevel::Error);
        assert!(notice.message.contains("permission denied"));
    }

    #[test]
    fn doctor_loaded_updates_entries_and_surfaces_errors() {
        use crate::domain::runtime_status::NoticeLevel;
        use crate::services::runtime::{DoctorEntry, DoctorSeverity};

        let mut app = property_test_app();
        app.doctor_pending = true;
        let entries = vec![DoctorEntry {
            severity: DoctorSeverity::Ok,
            key: "backend".into(),
            detail: "layer-shell".into(),
            raw: "OK backend = layer-shell".into(),
        }];
        let _ = update::update(&mut app, Message::DoctorLoaded(Ok(entries.clone())));
        assert!(!app.doctor_pending);
        assert_eq!(app.doctor_entries, entries);
        assert!(app.doctor_error.is_none());

        app.doctor_pending = true;
        let _ = update::update(&mut app, Message::DoctorLoaded(Err("socket refused".into())));
        assert!(!app.doctor_pending);
        assert_eq!(app.doctor_error.as_deref(), Some("socket refused"));
        let notice = app.notice.as_ref().expect("doctor error should set notice");
        assert_eq!(notice.level, NoticeLevel::Error);
        assert!(notice.message.contains("socket refused"));
    }

    #[test]
    fn async_playback_control_updates_state_and_errors() {
        use crate::domain::runtime_status::NoticeLevel;

        let mut app = property_test_app();
        let _ = update::update(
            &mut app,
            Message::PlaybackControlCompleted { pause: true, result: Ok(()) },
        );
        assert!(app.playback_paused);

        let _ = update::update(
            &mut app,
            Message::PlaybackControlCompleted {
                pause: false,
                result: Err("daemon busy".into()),
            },
        );
        assert!(app.playback_paused);
        let notice = app.notice.as_ref().expect("control error should set notice");
        assert_eq!(notice.level, NoticeLevel::Error);
        assert!(notice.message.contains("daemon busy"));
    }

    #[test]
    fn fps_input_allows_clearing_and_valid_updates() {
        use crate::ui::sidebar::detail::DetailMessage;

        let mut app = property_test_app();
        property_fixture(&mut app);
        let initial_fps = app.launch_settings.wallpapers["100"].fps;
        assert_eq!(app.fps_input, initial_fps.to_string());

        let _ = super::detail_update::update(&mut app, DetailMessage::FpsChanged(String::new()));
        assert_eq!(app.fps_input, "");
        assert_eq!(app.launch_settings.wallpapers["100"].fps, initial_fps);

        let _ = super::detail_update::update(&mut app, DetailMessage::FpsChanged("0".into()));
        assert_eq!(app.fps_input, "0");
        assert_eq!(app.launch_settings.wallpapers["100"].fps, initial_fps);

        let _ = super::detail_update::update(&mut app, DetailMessage::FpsChanged("144".into()));
        assert_eq!(app.fps_input, "144");
        assert_eq!(app.launch_settings.wallpapers["100"].fps, 144);
        std::fs::remove_dir_all(app.config_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn escape_dismisses_modal_then_sidebar_then_notice() {
        use crate::domain::runtime_status::NoticeLevel;

        let mut app = property_test_app();
        app.aspect_confirm = Some(vec!["warning".into()]);
        app.sidebar = Some(Sidebar::Settings);
        app.show_settings = true;
        app.set_notice(NoticeLevel::Info, "saved");

        let _ = update::update(&mut app, Message::EscapePressed);
        assert!(app.aspect_confirm.is_none());
        assert_eq!(app.sidebar, Some(Sidebar::Settings));
        assert!(app.notice.is_some());

        let _ = update::update(&mut app, Message::EscapePressed);
        assert!(app.sidebar.is_none());
        assert!(!app.show_settings);
        assert!(app.notice.is_some());

        let _ = update::update(&mut app, Message::EscapePressed);
        assert!(app.notice.is_none());
    }

    #[test]
    fn global_settings_persist_immediately_and_survive_multi_output_save() {
        let mut app = property_test_app();
        app.outputs = vec!["DP-1".into(), "HDMI-A-1".into()];

        let _ = update::update(&mut app, Message::AssetsPathChanged("/opt/we".into()));
        let _ = update::update(&mut app, Message::WorkshopPathChanged("/opt/workshop".into()));
        let _ = update::update(
            &mut app,
            Message::RendererLibraryPathChanged("/opt/libwe.so".into()),
        );
        let _ = update::update(&mut app, Message::RendererCachePathChanged("/opt/cache".into()));
        let _ = update::update(&mut app, Message::FpsLimitChanged("120".into()));
        let _ = update::update(&mut app, Message::InteractiveToggled(false));
        let _ = update::update(
            &mut app,
            Message::InputModeSelected(we_core::config::InputMode::BackgroundProxy),
        );
        let _ = update::update(&mut app, Message::ShowFpsToggled(true));
        let _ = update::update(&mut app, Message::ScaleModeSelected(ScaleModeOption::Fit));
        let _ = update::update(&mut app, Message::PreferDmabufToggled(false));
        let _ = update::update(&mut app, Message::AllowShmFallbackToggled(true));

        let loaded =
            we_core::config::load_launch_settings(&app.config_path).expect("reload saved settings");
        assert_eq!(loaded.assets_path, "/opt/we");
        assert_eq!(loaded.workshop_path, "/opt/workshop");
        assert_eq!(loaded.renderer_library_path, "/opt/libwe.so");
        assert_eq!(loaded.renderer_cache_path, "/opt/cache");
        assert_eq!(loaded.fps_limit, 120);
        assert!(!loaded.interactive);
        assert_eq!(loaded.input_mode, we_core::config::InputMode::BackgroundProxy);
        assert!(loaded.show_fps);
        assert_eq!(loaded.scale_mode, ScaleMode::Fit);
        assert!(!loaded.prefer_dmabuf);
        assert!(loaded.allow_shm_fallback);

        // Also ensure multi-output playback save keeps every global setting intact.
        app.launch_settings.outputs.insert(
            "DP-1".into(),
            we_core::config::OutputBinding::wallpaper("100", "/opt/workshop/100"),
        );
        super::detail_update::persist_playback_config(&app)
            .expect("multi-output persist_playback_config");
        let after_playback =
            we_core::config::load_launch_settings(&app.config_path).expect("reload after playback");
        assert_eq!(after_playback.fps_limit, 120);
        assert_eq!(after_playback.scale_mode, ScaleMode::Fit);
        assert_eq!(after_playback.workshop_path, "/opt/workshop");
        assert_eq!(after_playback.outputs.len(), 1);

        let _ = std::fs::remove_dir_all(app.config_path.parent().unwrap());
    }

    #[test]
    fn settings_tabs_and_destructive_confirm_flow_work_as_expected() {
        use crate::domain::ui_state::{PendingConfirm, SettingsTab};
        use crate::ui::sidebar::detail::DetailMessage;
        let mut app = property_test_app();
        assert_eq!(app.settings_tab, SettingsTab::General);

        let _ = update::update(&mut app, Message::SettingsTabSelected(SettingsTab::Diagnostics));
        assert_eq!(app.settings_tab, SettingsTab::Diagnostics);

        // Requesting reset opens confirmation instead of immediately wiping properties.
        app.selected_id = Some("wp-1".into());
        app.launch_settings
            .wallpapers
            .entry("wp-1".into())
            .or_default()
            .user_properties
            .insert("speed".into(), serde_json::json!(2.0));
        let _ = super::detail_update::update(&mut app, DetailMessage::RequestResetProperties);
        assert_eq!(app.pending_confirm, Some(PendingConfirm::ResetProperties));
        assert!(!app.launch_settings.wallpapers["wp-1"].user_properties.is_empty());

        // Escape dismisses confirmation without closing the sidebar or wiping properties.
        app.sidebar = Some(crate::domain::ui_state::Sidebar::Detail);
        let _ = update::update(&mut app, Message::EscapePressed);
        assert_eq!(app.pending_confirm, None);
        assert_eq!(app.sidebar, Some(crate::domain::ui_state::Sidebar::Detail));
        assert!(!app.launch_settings.wallpapers["wp-1"].user_properties.is_empty());

        // Accepting confirmation performs the reset.
        let _ = super::detail_update::update(&mut app, DetailMessage::RequestResetProperties);
        let _ = update::update(&mut app, Message::ConfirmAccepted);
        assert_eq!(app.pending_confirm, None);
        assert!(app.launch_settings.wallpapers["wp-1"].user_properties.is_empty());

        let _ = std::fs::remove_dir_all(app.config_path.parent().unwrap());
    }

    #[test]
    fn multi_output_empty_selection_does_not_show_contradictory_aspect_warning() {
        use crate::domain::runtime_status::NoticeLevel;
        let dir = std::env::temp_dir()
            .join(format!("we-gui-empty-multi-output-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = aspect_test_app(vec![scene_entry(&dir, "web", WallpaperType::Web)]);
        app.selected_id = Some("web".to_string());
        app.sidebar = Some(Sidebar::Detail);
        app.outputs = vec!["DP-3".to_string(), "HDMI-1".to_string()];
        app.selected_outputs.clear();
        app.output_geometry =
            [("DP-3".to_string(), (2560, 1440)), ("HDMI-1".to_string(), (1080, 1920))].into();

        let _ = update::update(&mut app, Message::PlayPressed);
        // Should not pop up a multi-display warning when no display is selected;
        // instead it proceeds directly to the missing-display error notice.
        assert!(app.aspect_confirm.is_none());
        let notice = app.notice.as_ref().expect("missing-display error notice");
        assert_eq!(notice.level, NoticeLevel::Error);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn daemon_apply_completed_updates_playback_state_and_errors() {
        use crate::domain::runtime_status::NoticeLevel;
        use crate::services::runtime::DaemonApplyOutcome;
        let mut app = property_test_app();
        let _ = update::update(
            &mut app,
            Message::DaemonApplyCompleted {
                playlist_active: Some("Focus".into()),
                single_source: Some("/wp/1".into()),
                result: Ok(DaemonApplyOutcome::Switched),
            },
        );
        assert!(app.playback_running);
        assert!(!app.playback_paused);
        assert_eq!(app.running_source.as_deref(), Some("/wp/1"));
        assert_eq!(app.runtime_playlist_active.as_deref(), Some("Focus"));

        let _ = update::update(
            &mut app,
            Message::DaemonApplyCompleted {
                playlist_active: None,
                single_source: None,
                result: Err("boom".into()),
            },
        );
        assert!(!app.playback_running);
        assert_eq!(app.notice.as_ref().map(|n| n.level), Some(NoticeLevel::Error));

        let _ = std::fs::remove_dir_all(app.config_path.parent().unwrap());
    }

    #[test]
    fn open_diagnostics_switches_to_settings_diagnostics_and_info_notices_auto_expire() {
        use crate::domain::runtime_status::{NoticeLevel, UiNotice};
        use crate::domain::ui_state::{SettingsTab, Sidebar};
        let mut app = property_test_app();
        app.layerd_available = false;

        let _ = update::update(&mut app, Message::OpenDiagnostics);
        assert_eq!(app.sidebar, Some(Sidebar::Settings));
        assert!(app.show_settings);
        assert_eq!(app.settings_tab, SettingsTab::Diagnostics);

        // Expired Info notice is auto-cleared on StatusTick, while Error notice stays sticky.
        app.notice = Some(UiNotice {
            level: NoticeLevel::Info,
            message: "saved".into(),
            created_at: std::time::Instant::now() - std::time::Duration::from_secs(10),
        });
        let _ = update::update(&mut app, Message::StatusTick);
        assert!(app.notice.is_none());

        app.notice = Some(UiNotice {
            level: NoticeLevel::Error,
            message: "failed".into(),
            created_at: std::time::Instant::now() - std::time::Duration::from_secs(10),
        });
        let _ = update::update(&mut app, Message::StatusTick);
        assert!(app.notice.is_some());

        let _ = std::fs::remove_dir_all(app.config_path.parent().unwrap());
    }
}
