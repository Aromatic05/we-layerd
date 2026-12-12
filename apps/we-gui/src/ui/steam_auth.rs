use iced::{
    alignment::{Horizontal, Vertical},
    widget::{button, column, container, image, row, text, text_input},
    Background, Border, Color, ContentFit, Element, Fill, Length, Theme,
};
use we_workshop::protocol::{AuthState, BackendMode};

use crate::{
    app::{App, Message},
    domain::{i18n::Text, workshop::WorkshopMessage},
    ui::{
        library::search_style,
        sidebar::detail::outlined_button_style,
        theme::colors,
    },
};

pub(crate) fn steam_auth_modal(app: &App) -> Element<'_, Message> {
    let language = app.language;
    let ws = &app.workshop;

    let header = row![
        text(language.text(Text::SteamAuthTitle))
            .size(18)
            .width(Fill),
        button(text("×").size(16))
            .on_press(Message::Workshop(WorkshopMessage::CloseAuthModal))
            .padding([4, 10])
            .style(outlined_button_style),
    ]
    .align_y(Vertical::Center);

    let mut body = column![header].spacing(14);

    if let Some(err) = &ws.auth_error {
        body = body.push(
            container(text(err.clone()).size(12).color(colors().error))
                .width(Fill)
                .padding([8, 12])
                .style(|_| container::Style {
                    background: Some(Background::Color(colors().window_bg)),
                    border: Border {
                        radius: 8.0.into(),
                        width: 1.0,
                        color: colors().error,
                    },
                    ..Default::default()
                }),
        );
    }

    if !ws.auth_use_credentials {
        let qr_widget: Element<'_, Message> = if let Some(handle) = &ws.qr_handle {
            container(
                image(handle.clone())
                    .width(204)
                    .height(204)
                    .content_fit(ContentFit::Contain),
            )
            .padding(8)
            .style(|_| container::Style {
                background: Some(Background::Color(Color::WHITE)),
                border: Border {
                    radius: 12.0.into(),
                    width: 1.0,
                    color: colors().border,
                },
                ..Default::default()
            })
            .into()
        } else {
            container(
                text(if ws.auth_busy { "..." } else { "QR" })
                    .size(14)
                    .color(colors().fg_dim),
            )
            .width(220)
            .height(220)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center)
            .style(|_| container::Style {
                background: Some(Background::Color(colors().window_bg)),
                border: Border {
                    radius: 12.0.into(),
                    width: 1.0,
                    color: colors().border,
                },
                ..Default::default()
            })
            .into()
        };

        let scanned = matches!(
            &ws.auth_state,
            AuthState::PendingQr {
                remote_interaction: true,
                ..
            }
        );
        let hint = if scanned {
            language.text(Text::SteamAuthQrScanned)
        } else {
            language.text(Text::SteamAuthQrHint)
        };

        body = body.push(
            column![
                qr_widget,
                text(hint)
                    .size(13)
                    .color(if scanned { colors().accent } else { colors().fg_dim }),
                row![
                    button(text(language.text(Text::SteamAuthRefreshQr)).size(12))
                        .on_press_maybe(
                            (!ws.auth_busy)
                                .then_some(Message::Workshop(WorkshopMessage::RefreshQr))
                        )
                        .padding([6, 12])
                        .style(outlined_button_style),
                    button(text(language.text(Text::SteamAuthUseCredentials)).size(12))
                        .on_press(Message::Workshop(WorkshopMessage::ToggleAuthMode))
                        .padding([6, 12])
                        .style(outlined_button_style),
                ]
                .spacing(10),
            ]
            .spacing(12)
            .width(Fill)
            .align_x(Horizontal::Center),
        );
    } else {
        let mut form = column![
            text_input(language.text(Text::SteamAuthUsername), &ws.auth_username)
                .on_input(|v| Message::Workshop(WorkshopMessage::AuthUsernameChanged(v)))
                .padding(10)
                .style(search_style),
            text_input(language.text(Text::SteamAuthPassword), &ws.auth_password)
                .secure(true)
                .on_input(|v| Message::Workshop(WorkshopMessage::AuthPasswordChanged(v)))
                .on_submit(Message::Workshop(WorkshopMessage::SubmitCredentials))
                .padding(10)
                .style(search_style),
        ]
        .spacing(10);

        if let AuthState::NeedGuardCode {
            prompt,
            waiting_device_confirmation,
            ..
        } = &ws.auth_state
        {
            form = form.push(text(prompt.clone()).size(12).color(colors().accent));
            if !*waiting_device_confirmation {
                form = form.push(
                    text_input(language.text(Text::SteamAuthGuardCode), &ws.auth_guard_code)
                        .on_input(|v| Message::Workshop(WorkshopMessage::AuthGuardCodeChanged(v)))
                        .on_submit(Message::Workshop(WorkshopMessage::SubmitGuardCode))
                        .padding(10)
                        .style(search_style),
                );
                form = form.push(
                    button(text(language.text(Text::SteamAuthSubmit)).size(13))
                        .on_press_maybe(
                            (!ws.auth_busy)
                                .then_some(Message::Workshop(WorkshopMessage::SubmitGuardCode))
                        )
                        .padding([8, 16])
                        .style(primary_button_style),
                );
            }
        } else {
            form = form.push(
                button(text(language.text(Text::SteamAuthSubmit)).size(13))
                    .on_press_maybe(
                        (!ws.auth_busy)
                            .then_some(Message::Workshop(WorkshopMessage::SubmitCredentials))
                    )
                    .padding([8, 16])
                    .style(primary_button_style),
            );
        }

        form = form.push(
            button(text(language.text(Text::SteamAuthUseQr)).size(12))
                .on_press(Message::Workshop(WorkshopMessage::ToggleAuthMode))
                .padding([6, 12])
                .style(outlined_button_style),
        );

        body = body.push(form);
    }

    body = body.push(
        text(language.text(Text::SteamAuthPrivacyNote))
            .size(11)
            .color(colors().fg_dim),
    );

    let card = container(body)
        .width(Length::Fixed(420.0))
        .padding(20)
        .style(|_| container::Style {
            background: Some(Background::Color(colors().card_bg)),
            border: Border {
                radius: 14.0.into(),
                width: 1.0,
                color: colors().border,
            },
            ..Default::default()
        });

    container(card)
        .width(Fill)
        .height(Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.55))),
            ..Default::default()
        })
        .into()
}

pub(crate) fn assets_onboarding_card(app: &App) -> Option<Element<'_, Message>> {
    let language = app.language;
    let sync = &app.workshop.assets_sync;
    let assets_configured = !app.ui_settings.assets_path.trim().is_empty()
        || we_core::steam::discover_wallpaper_engine_path().is_some();

    if !sync.running && assets_configured {
        return None;
    }

    let content: Element<'_, Message> = if sync.running {
        let mb_done = sync.bytes_downloaded as f64 / (1024.0 * 1024.0);
        let mb_total = sync.bytes_total as f64 / (1024.0 * 1024.0);
        let progress_line = if sync.bytes_total > 0 {
            format!(
                "{}  ({} / {} · {:.1} / {:.1} MB)",
                sync.stage, sync.files_completed, sync.files_total, mb_done, mb_total
            )
        } else {
            sync.stage.clone()
        };
        row![
            column![
                text(language.text(Text::AssetsSyncingTitle))
                    .size(14)
                    .color(colors().accent),
                text(progress_line).size(12).color(colors().fg_dim),
            ]
            .spacing(4)
            .width(Fill),
            button(text(language.text(Text::SteamAuthCancel)).size(12))
                .on_press(Message::Workshop(WorkshopMessage::CancelAssetsSync))
                .padding([6, 12])
                .style(outlined_button_style),
        ]
        .spacing(12)
        .align_y(Vertical::Center)
        .into()
    } else {
        let logged_in = matches!(app.workshop.auth_state, AuthState::LoggedIn { .. });
        let auto_label = if logged_in {
            language.text(Text::AssetsSetupDownloadNow)
        } else {
            language.text(Text::AssetsSetupAuto)
        };
        column![
            text(language.text(Text::AssetsSetupTitle))
                .size(14)
                .color(colors().warning),
            text(language.text(Text::AssetsSetupBody))
                .size(12)
                .color(colors().fg_dim),
            row![
                if app.workshop.backend_mode == BackendMode::SteamClient {
                    Element::from(text(language.text(Text::SteamClientManaged)).size(12))
                } else {
                    Element::from(button(text(auto_label).size(12))
                        .on_press(Message::Workshop(WorkshopMessage::StartAssetsSync))
                        .padding([7, 14])
                        .style(primary_button_style))
                },
                button(text(language.text(Text::AssetsSetupBrowse)).size(12))
                    .on_press(Message::PickAssetsPath)
                    .padding([7, 14])
                    .style(outlined_button_style),
            ]
            .spacing(10),
        ]
        .spacing(8)
        .into()
    };

    Some(
        container(content)
            .width(Fill)
            .padding(14)
            .style(move |_| container::Style {
                background: Some(Background::Color(colors().card_bg)),
                border: Border {
                    radius: 12.0.into(),
                    width: 1.0,
                    color: if sync.running {
                        colors().accent
                    } else {
                        colors().warning
                    },
                },
                ..Default::default()
            })
            .into(),
    )
}

pub(crate) fn steam_account_pill(app: &App) -> Option<Element<'_, Message>> {
    if app.workshop.backend_mode == BackendMode::SteamClient {
        return None;
    }
    let language = app.language;
    let content: Element<'_, Message> = match &app.workshop.auth_state {
        AuthState::LoggedIn {
            account_name,
            owns_wallpaper_engine,
        } => {
            let mut r = row![text(format!("Steam: {account_name}"))
                .size(12)
                .color(if *owns_wallpaper_engine {
                    colors().accent
                } else {
                    colors().warning
                })]
            .spacing(8)
            .align_y(Vertical::Center);
            r = r.push(
                button(text(language.text(Text::SteamSignOut)).size(11))
                    .on_press(Message::Workshop(WorkshopMessage::LogoutPressed))
                    .padding([4, 10])
                    .style(outlined_button_style),
            );
            r.into()
        }
        _ => button(text(language.text(Text::SteamSignIn)).size(12))
            .on_press(Message::Workshop(WorkshopMessage::OpenAuthModal))
            .padding([5, 12])
            .style(primary_button_style)
            .into(),
    };
    Some(content)
}

fn primary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(if hovered {
            colors().accent_bg_hover
        } else {
            colors().accent_bg
        })),
        text_color: colors().on_accent,
        border: Border {
            radius: 8.0.into(),
            width: 0.0,
            color: Color::TRANSPARENT,
        },
        ..Default::default()
    }
}
