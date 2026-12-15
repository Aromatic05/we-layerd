use iced::Task;
use we_core::wallpaper::settings::{RenderResolution, WallpaperSettings};

use crate::{
    domain::runtime_status::{NoticeLevel, RuntimeStatus},
    services::{config, runtime},
    ui::sidebar::detail as wallpaper_detail,
};

use super::{App, Message};

pub(crate) fn update(app: &mut App, message: wallpaper_detail::DetailMessage) -> Task<Message> {
    use wallpaper_detail::{DetailMessage, ResolutionMode};

    if matches!(message, DetailMessage::Apply) {
        return super::update::update(app, Message::PlayPressed);
    }
    match message {
        DetailMessage::Close => {
            app.sidebar = None;
            return Task::none();
        }
        DetailMessage::PropertySearchChanged(query) => {
            app.property_filter.query = query;
            return property_search_top();
        }
        DetailMessage::ModifiedPropertiesToggled(value) => {
            app.property_filter.modified_only = value;
            return property_search_top();
        }
        DetailMessage::InternalPropertiesToggled(value) => {
            app.property_filter.show_internal = value;
            return property_search_top();
        }
        DetailMessage::ClearPropertyFilters => {
            app.property_filter.query.clear();
            app.property_filter.modified_only = false;
            return property_search_top();
        }
        DetailMessage::SelectTab(tab) => {
            app.detail_tab = tab;
            return Task::none();
        }
        DetailMessage::TogglePlayback => {
            // A paused daemon reports phase "paused", so the wallpaper does not count as
            // running. Re-applying the config (PlayPressed) would leave the manual pause in
            // place forever; resume it instead.
            if app.playback_paused {
                return Task::perform(runtime::send_control_async("resume"), |result| {
                    Message::PlaybackControlCompleted { pause: false, result }
                });
            }
            if !app.selected_wallpaper_is_running() {
                return super::update::update(app, Message::PlayPressed);
            }
            return Task::perform(runtime::send_control_async("pause"), |result| {
                Message::PlaybackControlCompleted { pause: true, result }
            });
        }
        DetailMessage::Stop => return super::update::update(app, Message::StopPressed),
        DetailMessage::ToggleOutput(output) => {
            return super::update::update(app, Message::ToggleOutput(output))
        }
        DetailMessage::RequestResetProperties => {
            return super::update::update(
                app,
                Message::ConfirmRequested(crate::domain::ui_state::PendingConfirm::ResetProperties),
            );
        }
        _ => {}
    }
    if let DetailMessage::PickPath { key, directory } = message {
        let title = app.language.text(crate::domain::i18n::Text::SelectPropertyPath).to_string();
        return Task::perform(
            async move {
                let path = tokio::task::spawn_blocking(move || {
                    let dialog = rfd::FileDialog::new().set_title(&title);
                    if directory { dialog.pick_folder() } else { dialog.pick_file() }
                })
                .await
                .ok()
                .flatten();
                DetailMessage::PathPicked { key, path: path.map(|path| path.display().to_string()) }
            },
            Message::Detail,
        );
    }

    let is_live_updatable = matches!(
        message,
        DetailMessage::FpsChanged(_)
            | DetailMessage::SpeedChanged(_)
            | DetailMessage::VolumeChanged(_)
            | DetailMessage::MutedChanged(_)
            | DetailMessage::FillModeChanged(_)
            | DetailMessage::PropertyChanged { .. }
            | DetailMessage::PathPicked { path: Some(_), .. }
            | DetailMessage::ResetProperty(_)
            | DetailMessage::ResetProperties
    );

    let Some(selected_id) = app.selected_id.clone() else {
        return Task::none();
    };
    let profile = app.launch_settings.wallpapers.entry(selected_id).or_default();
    match message {
        DetailMessage::Close
        | DetailMessage::Apply
        | DetailMessage::TogglePlayback
        | DetailMessage::Stop
        | DetailMessage::ToggleOutput(_)
        | DetailMessage::RequestResetProperties
        | DetailMessage::PropertySearchChanged(_)
        | DetailMessage::ModifiedPropertiesToggled(_)
        | DetailMessage::InternalPropertiesToggled(_)
        | DetailMessage::ClearPropertyFilters
        | DetailMessage::SelectTab(_) => {
            unreachable!("detail action handled before profile mutation")
        }
        DetailMessage::FpsChanged(value) => {
            app.fps_input = value.clone();
            if let Ok(fps) = value.trim().parse::<u32>() {
                if fps == 0 {
                    return Task::none();
                }
                profile.fps = fps.clamp(1, 360);
            } else {
                return Task::none();
            }
        }
        DetailMessage::SpeedChanged(value) => profile.speed = value,
        DetailMessage::VolumeChanged(value) => profile.volume = value,
        DetailMessage::MutedChanged(value) => profile.muted = value,
        DetailMessage::MsaaChanged(value) => profile.msaa_samples = value.max(1),
        DetailMessage::ResolutionModeChanged(ResolutionMode::Automatic) => {
            profile.render_resolution = RenderResolution::Automatic;
            app.resolution_width.clear();
            app.resolution_height.clear();
        }
        DetailMessage::ResolutionModeChanged(ResolutionMode::Fixed) => {
            let width = app.resolution_width.parse().unwrap_or(1920).max(1);
            let height = app.resolution_height.parse().unwrap_or(1080).max(1);
            profile.render_resolution = RenderResolution::Fixed { width, height };
            app.resolution_width = width.to_string();
            app.resolution_height = height.to_string();
        }
        DetailMessage::ResolutionWidthChanged(value) => {
            app.resolution_width = value;
            sync_fixed_resolution(profile, &app.resolution_width, &app.resolution_height);
        }
        DetailMessage::ResolutionHeightChanged(value) => {
            app.resolution_height = value;
            sync_fixed_resolution(profile, &app.resolution_width, &app.resolution_height);
        }
        DetailMessage::FillModeChanged(value) => profile.fill_mode = value,
        DetailMessage::RotationChanged(value) => profile.rotation_degrees = value,
        DetailMessage::PropertyChanged { key, value } => {
            profile.user_properties.insert(key, value);
        }
        DetailMessage::ResetProperty(key) => {
            if app.selected_schema.entries.iter().any(|property| {
                property.key == key && crate::domain::property_search::is_editable(property)
            }) {
                profile.user_properties.remove(&key);
            }
        }
        DetailMessage::PathPicked { key, path } => {
            if let Some(path) = path {
                profile.user_properties.insert(key, serde_json::Value::String(path));
            }
        }
        DetailMessage::PickPath { .. } => {
            unreachable!("path picker handled before profile mutation")
        }
        DetailMessage::ResetProperties => profile.user_properties.clear(),
    }
    if is_live_updatable && app.selected_wallpaper_is_running() && app.layerd_available {
        return schedule_live_update(app);
    }
    if let Err(error) = persist_wallpaper_profiles(app) {
        app.set_status_notice(NoticeLevel::Error, RuntimeStatus::ConfigSaveFailed(error.clone()));
        eprintln!("failed to save config: {error}");
    }
    Task::none()
}

pub(crate) fn on_live_update_completed(app: &mut App, result: Result<(), String>) -> Task<Message> {
    if let Err(error) = result {
        app.set_notice(NoticeLevel::Warning, error);
    }
    if app.live_update_dirty && app.selected_wallpaper_is_running() && app.layerd_available {
        app.live_update_dirty = false;
        return dispatch_live_update(app);
    }
    app.live_update_in_flight = false;
    app.live_update_dirty = false;
    Task::none()
}

fn schedule_live_update(app: &mut App) -> Task<Message> {
    if app.live_update_in_flight {
        app.live_update_dirty = true;
        return Task::none();
    }
    dispatch_live_update(app)
}

fn dispatch_live_update(app: &mut App) -> Task<Message> {
    if let Err(error) = persist_playback_config(app) {
        app.set_status_notice(NoticeLevel::Error, RuntimeStatus::ConfigSaveFailed(error.clone()));
        eprintln!("failed to save config: {error}");
        app.live_update_in_flight = false;
        return Task::none();
    }
    app.live_update_in_flight = true;
    let config_path = app.config_path.clone();
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || runtime::try_switch_result(&config_path))
                .await
                .unwrap_or_else(|err| Err(format!("live update task failed: {err}")))
        },
        Message::LiveUpdateCompleted,
    )
}

fn property_search_top() -> Task<Message> {
    iced::widget::operation::scroll_to(
        "detail.body",
        iced::widget::scrollable::AbsoluteOffset { x: Some(0.0), y: Some(0.0) },
    )
}

fn sync_fixed_resolution(profile: &mut WallpaperSettings, width: &str, height: &str) {
    let (Ok(width), Ok(height)) = (width.parse::<u32>(), height.parse::<u32>()) else {
        return;
    };
    profile.render_resolution =
        RenderResolution::Fixed { width: width.max(1), height: height.max(1) };
}

pub(crate) fn set_resolution_inputs(app: &mut App, profile: &WallpaperSettings) {
    match profile.render_resolution {
        RenderResolution::Automatic => {
            app.resolution_width.clear();
            app.resolution_height.clear();
        }
        RenderResolution::Fixed { width, height } => {
            app.resolution_width = width.to_string();
            app.resolution_height = height.to_string();
        }
    }
}

pub(crate) fn persist_wallpaper_profiles(app: &App) -> Result<(), String> {
    config::persist_wallpapers(&app.config_path, &app.launch_settings.wallpapers)
}

pub(crate) fn persist_playback_config(app: &App) -> Result<(), String> {
    if !app.outputs.is_empty() || !app.launch_settings.outputs.is_empty() {
        return config::persist_multi_output_playback(&app.config_path, &app.launch_settings);
    }
    let Some(selected_id) = app.selected_id.as_deref() else {
        return Ok(());
    };
    let Some(entry) = app.entries.iter().find(|entry| entry.id == selected_id) else {
        return Ok(());
    };

    config::persist_selected(&app.config_path, &app.launch_settings, entry)
}
