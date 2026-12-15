use crate::ui::theme::colors;
use iced::{
    alignment::Vertical,
    widget::{column, container, pane_grid, row, stack, text},
    window, Background, Border, Element, Fill,
};

use crate::{
    domain::{
        i18n::Text,
        runtime_status::{NoticeLevel, RuntimeStatus},
        ui_state::{MainView, Pane, PendingConfirm, Sidebar},
    },
    ui::sidebar::{detail, playlist, profile, scenes, settings},
};

use super::{App, Message};

pub(crate) fn view(app: &App) -> Element<'_, Message> {
    let primary_view = || match app.main_view {
        MainView::Library => crate::ui::library::view(app),
        MainView::Workshop => crate::ui::workshop::view(app),
    };
    let content = if let Some(sidebar) = app.sidebar {
        pane_grid(&app.panes, |_pane, pane, _| {
            let content: Element<'_, Message> = match pane {
                Pane::Library => primary_view(),
                Pane::Sidebar => sidebar_view(app, sidebar),
            };
            pane_grid::Content::new(content)
        })
        .on_resize(8, Message::PaneResized)
        .spacing(1)
        .into()
    } else {
        primary_view()
    };

    let mut banners = column![].spacing(6);
    let mut has_banner = false;
    if !app.layerd_available {
        has_banner = true;
        banners = banners.push(notice_banner(
            NoticeLevel::Error,
            app.language.runtime_status(&RuntimeStatus::DaemonNotFound),
            false,
        ));
    }
    if let Some(notice) = &app.notice {
        has_banner = true;
        banners = banners.push(notice_banner(notice.level, notice.message.clone(), true));
    }

    let mut root = column![crate::ui::library::toolbar(app)].width(Fill).height(Fill);
    if has_banner {
        root = root.push(
            container(banners)
                .width(Fill)
                .padding(iced::Padding { top: 10.0, right: 16.0, bottom: 0.0, left: 16.0 })
                .style(|_| container::Style {
                    background: Some(Background::Color(colors().window_bg)),
                    ..Default::default()
                }),
        );
    }
    let content: Element<'_, Message> = root.push(content).into();
    let content: Element<'_, Message> = match &app.aspect_confirm {
        Some(warnings) => stack![content, aspect_confirm_dialog(app, warnings)].into(),
        None => content,
    };
    let content: Element<'_, Message> = match &app.pending_confirm {
        Some(action) => stack![content, destructive_confirm_dialog(app, action)].into(),
        None => content,
    };
    match crate::ui::steam_auth::modal(app) {
        Some(modal) => stack![content, modal].into(),
        None => content,
    }
}

fn notice_banner<'a>(
    level: NoticeLevel,
    message: String,
    dismissible: bool,
) -> Element<'a, Message> {
    let accent = match level {
        NoticeLevel::Info => colors().accent,
        NoticeLevel::Warning => colors().warning,
        NoticeLevel::Error => colors().error,
    };
    let mut bar = row![text(message).size(13).color(accent).width(Fill)]
        .spacing(12)
        .align_y(Vertical::Center);
    if dismissible {
        bar = bar.push(
            crate::ui::close_button_sized(Message::DismissNotice, 26.0, 15.0),
        );
    }
    container(bar)
        .width(Fill)
        .padding([8, 12])
        .style(move |_| container::Style {
            background: Some(Background::Color(colors().card_bg)),
            border: Border { radius: 10.0.into(), width: 1.0, color: accent },
            ..Default::default()
        })
        .into()
}

pub(crate) fn daemon_view(app: &App, _window: window::Id) -> Element<'_, Message> {
    view(app)
}

fn sidebar_view(app: &App, sidebar: Sidebar) -> Element<'_, Message> {
    match sidebar {
        Sidebar::Settings => settings::build_settings_overlay(
            &app.ui_settings,
            app.settings_tab,
            app.language,
            &app.runtime_status,
            &app.doctor_entries,
            app.doctor_pending,
            app.doctor_error.as_deref(),
            app.autostart_enabled,
            app.autostart_system_managed,
            app.autostart_pending,
            app.autostart_error.as_deref(),
            app.gui_autostart_enabled,
            app.gui_autostart_pending,
            app.gui_autostart_error.as_deref(),
            &app.workshop,
        ),
        Sidebar::Playlist => playlist::view(app),
        Sidebar::Profile => profile::view(app),
        Sidebar::Scenes => scenes::view(app),
        Sidebar::Detail => match app
            .selected_id
            .as_deref()
            .and_then(|id| app.entries.iter().find(|entry| entry.id == id))
            .and_then(|entry| {
                app.launch_settings.wallpapers.get(&entry.id).map(|settings| (entry, settings))
            })
        {
            Some((entry, settings)) => detail::view(detail::DetailViewState {
                entry,
                settings,
                schema: &app.selected_schema,
                property_filter: &app.property_filter,
                fps_input: &app.fps_input,
                resolution_width: &app.resolution_width,
                resolution_height: &app.resolution_height,
                active_tab: app.detail_tab,
                is_running: app.selected_wallpaper_is_running(),
                is_paused: app.playback_paused,
                outputs: &app.outputs,
                output_geometry: &app.output_geometry,
                selected_outputs: &app.selected_outputs,
                language: app.language,
            })
            .map(Message::Detail),
            None => {
                container(text(app.language.text(Text::SelectWallpaperDetails))).padding(24).into()
            }
        },
    }
}


/// Modal shown before applying a wallpaper whose shape doesn't match a target
/// display (e.g. a portrait wallpaper on a landscape monitor).
fn aspect_confirm_dialog<'a>(app: &'a App, warnings: &'a [String]) -> Element<'a, Message> {
    use crate::ui::sidebar::detail::{outlined_button_style, section_style};
    use iced::widget::{button, center, column, opaque, row};

    let language = app.language;
    let card = container(
        column![
            text(language.text(Text::AspectConfirmTitle)).size(18),
            column(warnings.iter().map(|warning| {
                text(warning.as_str()).size(13).color(colors().warning).into()
            }))
            .spacing(6),
            row![
                button(text(language.text(Text::AspectConfirmCancel)).size(14))
                    .on_press(Message::AspectConfirmCancel)
                    .padding([8, 16])
                    .style(outlined_button_style),
                button(text(language.text(Text::AspectConfirmApply)).size(14))
                    .on_press(Message::AspectConfirmApply)
                    .padding([8, 16])
                    .style(iced::widget::button::primary),
            ]
            .spacing(10),
        ]
        .spacing(14)
        .max_width(520),
    )
    .padding(20)
    .style(section_style);

    opaque(
        center(card).style(|_theme| container::Style {
            background: Some(iced::Background::Color(iced::Color { a: 0.55, ..iced::Color::BLACK })),
            ..Default::default()
        }),
    )
}

fn destructive_confirm_dialog<'a>(
    app: &'a App,
    action: &'a PendingConfirm,
) -> Element<'a, Message> {
    use crate::ui::sidebar::detail::{outlined_button_style, section_style};
    use iced::widget::{button, center, column, opaque, row};

    let language = app.language;
    let (title, body, subject) = match action {
        PendingConfirm::ResetProperties => (
            language.text(Text::ConfirmResetPropertiesTitle),
            language.text(Text::ConfirmResetPropertiesBody),
            None,
        ),
        PendingConfirm::DeletePlaylist(name) => (
            language.text(Text::ConfirmDeletePlaylistTitle),
            language.text(Text::ConfirmDeletePlaylistBody),
            Some(name.as_str()),
        ),
        PendingConfirm::DeleteProfile(name) => (
            language.text(Text::ConfirmDeleteProfileTitle),
            language.text(Text::ConfirmDeleteProfileBody),
            Some(name.as_str()),
        ),
        PendingConfirm::DeleteSceneRule => (
            language.text(Text::ConfirmDeleteSceneRuleTitle),
            language.text(Text::ConfirmDeleteSceneRuleBody),
            None,
        ),
    };
    let mut inner = column![text(title).size(18)].spacing(10).max_width(460);
    if let Some(name) = subject {
        inner = inner.push(text(name).size(14).color(colors().accent));
    }
    inner = inner
        .push(text(body).size(13).color(colors().fg_dim))
        .push(
            row![
                button(text(language.text(Text::AspectConfirmCancel)).size(14))
                    .on_press(Message::ConfirmCancelled)
                    .padding([8, 16])
                    .style(outlined_button_style),
                button(text(language.text(Text::ConfirmActionProceed)).size(14))
                    .on_press(Message::ConfirmAccepted)
                    .padding([8, 16])
                    .style(button::danger),
            ]
            .spacing(10),
        );

    let card = container(inner).padding(20).style(section_style);
    opaque(
        center(card).style(|_theme| container::Style {
            background: Some(iced::Background::Color(iced::Color { a: 0.55, ..iced::Color::BLACK })),
            ..Default::default()
        }),
    )
}
