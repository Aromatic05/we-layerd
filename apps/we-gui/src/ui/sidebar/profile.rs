use crate::ui::theme::{colors, scrollbar};
use iced::{
    widget::{button, column, container, row, scrollable, text, text_input},
    Background, Border, Color, Element, Fill,
};

use crate::{
    app::{App, Message},
    domain::i18n::Text,
};

use super::detail;

pub(crate) fn view(app: &App) -> Element<'_, Message> {
    let language = app.language;
    let profile_names =
        app.launch_settings.profiles.definitions.keys().cloned().collect::<Vec<_>>();

    let mut profiles = column![
        row![
            column![
                text(language.text(Text::Profiles)).size(26),
                text(language.text(Text::ProfilesSubtitle)).size(12).color(colors().fg_dim),
            ]
            .spacing(3)
            .width(Fill),
            crate::ui::close_button(Message::ProfilesPressed),
        ]
        .align_y(iced::Alignment::Center),
        row![
            text_input(language.text(Text::NewProfile), &app.profile_new_name_input)
                .on_input(Message::ProfileNewNameChanged)
                .on_submit(Message::ProfileCreate)
                .padding([10, 10])
                .style(detail::md_text_input_style)
                .width(Fill),
            button(text(language.text(Text::CreateProfile)).size(14))
                .on_press(Message::ProfileCreate)
                .style(detail::outlined_button_style),
        ]
        .spacing(8),
    ]
    .spacing(10);

    for name in profile_names {
        let active = app.launch_settings.profiles.active.as_deref() == Some(name.as_str());
        let selected = app.profile_selected.as_deref() == Some(name.as_str());
        let label = match (active, selected) {
            (true, _) => format!("● {name}"),
            (false, true) => format!("› {name}"),
            _ => name.clone(),
        };
        profiles = profiles.push(
            button(text(label).size(14))
                .on_press(Message::ProfileSelect(name))
                .width(Fill)
                .style(move |_theme, status| profile_list_button_style(selected, status)),
        );
    }

    let detail_panel: Element<'_, Message> = match app.profile_selected.as_deref() {
        Some(name) => {
            let profile = app.launch_settings.profiles.definitions.get(name);
            let mut outputs =
                column![text(language.text(Text::ProfileOutputs)).size(14)].spacing(6);
            if let Some(profile) = profile {
                if profile.outputs.is_empty() {
                    outputs = outputs.push(
                        text(language.text(Text::ProfileEmpty)).size(13).color(colors().fg_dim),
                    );
                } else {
                    for (output, binding) in &profile.outputs {
                        let target = if let Some(playlist) = binding.playlist.as_deref() {
                            format!("{} · {playlist}", language.text(Text::ProfileTargetPlaylist))
                        } else if let Some(wallpaper) = binding.wallpaper_id.as_deref() {
                            let title = app
                                .entries
                                .iter()
                                .find(|entry| entry.id == wallpaper)
                                .map(|entry| entry.title.as_str())
                                .unwrap_or(wallpaper);
                            format!("{} · {title}", language.text(Text::ProfileTargetWallpaper))
                        } else {
                            language.text(Text::ProfileTargetInvalid).to_string()
                        };
                        outputs = outputs.push(text(format!("{output}  →  {target}")).size(13));
                    }
                }
            }

            container(
                column![
                    text_input(language.text(Text::ProfileName), &app.profile_name_input)
                        .on_input(Message::ProfileNameChanged)
                        .on_submit(Message::ProfileRename)
                        .padding([10, 10])
                        .style(detail::md_text_input_style),
                    row![
                        button(text(language.text(Text::RenameProfile)).size(13))
                            .on_press(Message::ProfileRename)
                            .style(detail::outlined_button_style),
                        button(text(language.text(Text::DeleteProfile)).size(13))
                            .on_press(Message::ConfirmRequested(
                                crate::domain::ui_state::PendingConfirm::DeleteProfile(
                                    name.to_string(),
                                ),
                            ))
                            .style(button::danger),
                    ]
                    .spacing(8),
                    outputs,
                    row![
                        button(text(language.text(Text::SaveCurrentProfile)).size(13))
                            .on_press(Message::ProfileSaveCurrent)
                            .style(detail::outlined_button_style),
                        button(text(language.text(Text::ApplyProfile)).size(13))
                            .on_press(Message::ProfileApply)
                            .style(detail::primary_button_style),
                    ]
                    .spacing(8),
                ]
                .spacing(12),
            )
            .padding(14)
            .width(Fill)
            .style(detail::section_style)
            .into()
        }
        None => column![text(language.text(Text::ProfileEmpty)).size(13).color(colors().fg_dim)]
            .into(),
    };

    container(
        scrollable(container(column![profiles, detail_panel].spacing(16)).padding([4, 12]))
            .height(Fill)
            .direction(iced::widget::scrollable::Direction::Vertical(
                iced::widget::scrollable::Scrollbar::new().width(12).margin(6).scroller_width(6),
            ))
            .style(scrollbar::md_style),
    )
    .width(Fill)
    .height(Fill)
    .padding(18)
    .style(detail::sidebar_style)
    .into()
}

fn profile_list_button_style(selected: bool, status: button::Status) -> button::Style {
    let background = if selected {
        colors().accent_container
    } else if matches!(status, button::Status::Hovered) {
        colors().hover
    } else {
        Color::TRANSPARENT
    };
    button::Style {
        background: Some(Background::Color(background)),
        text_color: if selected { colors().on_accent_container } else { colors().fg },
        border: Border { radius: 10.0.into(), ..Default::default() },
        ..Default::default()
    }
}
