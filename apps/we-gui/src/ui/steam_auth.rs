use iced::{
    alignment::{Horizontal, Vertical},
    widget::{button, center, column, container, image, opaque, row, scrollable, text, text_input},
    Background, Border, Color, ContentFit, Element, Fill, Length, Theme,
};
use we_workshop::protocol::{AuthState, BackendMode};

use crate::{
    app::{App, Message},
    domain::{i18n::Text, workshop::{ItemAction, WorkshopDialog, WorkshopMessage}},
    ui::{library::search_style, sidebar::detail::outlined_button_style, theme::colors, workshop::truncate_title},
};

pub(crate) fn modal(app: &App) -> Option<Element<'_, Message>> {
    let lang = app.language;
    let ws = &app.workshop;
    let (title, body, close, width) = if ws.auth_modal_open {
        (Text::SteamAuthTitle, auth_form(app), WorkshopMessage::CloseAuthModal, 440)
    } else {
        let (title, body) = match ws.dialog? {
            WorkshopDialog::Downloads => (Text::Downloads, super::workshop::downloads(app)),
            WorkshopDialog::Assets => (Text::AssetsSetupTitle, assets_prompt(app)),
            WorkshopDialog::Delete(id) => {
                let name = ws.cache.items.get(&id).map(|i| i.title.clone()).unwrap_or_else(|| id.to_string());
                let body = column![
                    text(name).size(16),
                    text(lang.text(Text::DeleteLocalBody)).size(14),
                    row![
                        button(lang.text(Text::SteamAuthCancel))
                            .on_press(Message::Workshop(WorkshopMessage::DismissDialog))
                            .style(outlined_button_style),
                        button(lang.text(Text::DeleteLocal))
                            .on_press_maybe(ws.can_delete(id).then_some(Message::Workshop(
                                WorkshopMessage::ItemPressed(id, ItemAction::DeleteLocal))))
                            .style(button::danger),
                    ].spacing(10),
                ].spacing(14);
                (Text::DeleteLocal, body.into())
            }
        };
        (title, body, WorkshopMessage::DismissDialog, 520)
    };
    let header = row![
        text(lang.text(title)).size(18).width(Fill),
        button(text("×").size(16)).on_press(Message::Workshop(close))
            .padding([4, 10]).style(outlined_button_style),
    ].align_y(Vertical::Center);
    let card = container(column![header, scrollable(body).height(Length::Shrink)].spacing(12))
        .width(width).padding(18)
        .style(|_| container::Style {
            background: Some(Background::Color(colors().card_bg)),
            border: Border { radius: 14.0.into(), width: 1.0, color: colors().border },
            ..Default::default()
        });
    Some(opaque(center(card).padding(10).style(|_| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.55))),
        ..Default::default()
    })))
}

fn auth_form(app: &App) -> Element<'_, Message> {
    let lang = app.language;
    let ws = &app.workshop;
    let mut form = column![].width(Fill).spacing(10);
    if let Some(error) = &ws.auth_error {
        form = form.push(text(error.as_str()).size(12).color(colors().error));
    }
    if !ws.auth_use_credentials {
        let qr: Element<'_, Message> = match &ws.qr_handle {
            Some(handle) => container(image(handle.clone()).width(176).height(176).content_fit(ContentFit::Contain))
                .padding(8).style(|_| container::Style::default().background(Color::WHITE)).into(),
            None => center(text(lang.text(if ws.auth_busy { Text::SteamAuthConnecting } else { Text::SteamQrUnavailable }))
                .size(14).color(colors().fg_dim)).height(192).into(),
        };
        let mut pane = column![qr].spacing(10).width(Fill).align_x(Horizontal::Center);
        if ws.qr_handle.is_some() {
            let scanned = matches!(ws.auth_state, AuthState::PendingQr { remote_interaction: true, .. });
            let hint = if scanned { Text::SteamAuthQrScanned } else { Text::SteamAuthQrHint };
            pane = pane.push(text(lang.text(hint)).size(13).color(if scanned { colors().accent } else { colors().fg_dim }));
        }
        form = form.push(pane.push(row![
            button(text(lang.text(Text::SteamAuthRefreshQr)).size(13))
                .on_press_maybe((!ws.auth_busy).then_some(Message::Workshop(WorkshopMessage::RefreshQr)))
                .style(outlined_button_style),
            button(text(lang.text(Text::SteamAuthUseCredentials)).size(13))
                .on_press(Message::Workshop(WorkshopMessage::ToggleAuthMode)).style(outlined_button_style),
        ].spacing(10).wrap()));
    } else {
        if let AuthState::NeedGuardCode { prompt, is_email, waiting_device_confirmation } = &ws.auth_state {
            let hint = if *waiting_device_confirmation {
                if prompt == "Signing in to Steam..." { Text::SteamAuthConnecting } else { Text::SteamGuardDevice }
            } else if *is_email { Text::SteamGuardEmail } else { Text::SteamAuthGuardCode };
            form = form.push(text(lang.text(hint)).size(14).color(colors().accent));
            if !waiting_device_confirmation {
                form = form.push(text_input(lang.text(Text::SteamAuthGuardCode), &ws.auth_guard_code)
                    .id("steam.guard").on_input(|v| Message::Workshop(WorkshopMessage::AuthGuardCodeChanged(v)))
                    .on_submit(Message::Workshop(WorkshopMessage::SubmitGuardCode)).padding(10).style(search_style))
                    .push(button(lang.text(Text::SteamAuthSubmit)).style(primary_button_style)
                        .on_press_maybe((!ws.auth_busy && !ws.auth_guard_code.trim().is_empty())
                            .then_some(Message::Workshop(WorkshopMessage::SubmitGuardCode))));
            }
        } else {
            form = form.push(text_input(lang.text(Text::SteamAuthUsername), &ws.auth_username)
                .id("steam.username").on_input(|v| Message::Workshop(WorkshopMessage::AuthUsernameChanged(v)))
                .padding(10).style(search_style))
                .push(text_input(lang.text(Text::SteamAuthPassword), &ws.auth_password).secure(true)
                    .on_input(|v| Message::Workshop(WorkshopMessage::AuthPasswordChanged(v)))
                    .on_submit(Message::Workshop(WorkshopMessage::SubmitCredentials)).padding(10).style(search_style))
                .push(button(lang.text(if ws.auth_busy { Text::SteamAuthConnecting } else { Text::SteamAuthSubmit }))
                    .style(primary_button_style).on_press_maybe((!ws.auth_busy && !ws.auth_username.trim().is_empty()
                        && !ws.auth_password.is_empty()).then_some(Message::Workshop(WorkshopMessage::SubmitCredentials))));
        }
        form = form.push(button(text(lang.text(Text::SteamAuthUseQr)).size(13))
            .on_press(Message::Workshop(WorkshopMessage::ToggleAuthMode)).style(outlined_button_style));
    }
    form.push(text(lang.text(Text::SteamAuthPrivacyNote)).size(12).color(colors().fg_dim)).into()
}

fn assets_prompt(app: &App) -> Element<'_, Message> {
    let lang = app.language;
    let mut body = column![text(lang.text(Text::AssetsSetupBody)).size(14)].spacing(14);
    let mut actions = row![].spacing(10).align_y(Vertical::Center);
    if app.workshop.backend_mode == BackendMode::SteamClient {
        body = body.push(text(lang.text(Text::SteamClientManaged)).size(13));
    } else if matches!(app.workshop.auth_state, AuthState::LoggedIn { owns_wallpaper_engine: false, .. }) {
        body = body.push(text(lang.text(Text::SteamAuthNoLicense)).size(13).color(colors().warning));
        actions = actions.push(button(lang.text(Text::SteamSignOut)).style(outlined_button_style)
            .on_press(Message::Workshop(WorkshopMessage::LogoutPressed)));
    } else {
        let label = if matches!(app.workshop.auth_state, AuthState::LoggedIn { .. }) {
            Text::AssetsSetupDownloadNow
        } else { Text::AssetsSetupAuto };
        actions = actions.push(button(text(lang.text(label)).size(13)).padding([8, 12])
            .on_press(Message::Workshop(WorkshopMessage::StartAssetsSync)).style(primary_button_style));
    }
    body.push(actions.push(button(text(lang.text(Text::AssetsSetupBrowse)).size(13)).padding([8, 12])
        .on_press(Message::PickAssetsPath).style(outlined_button_style)).wrap().vertical_spacing(8)).into()
}

pub(crate) fn steam_account_pill(app: &App) -> Element<'_, Message> {
    let lang = app.language;
    if app.workshop.backend_mode == BackendMode::SteamClient {
        return text(lang.text(Text::SteamClientManaged)).size(12).color(colors().fg_dim).into();
    }
    match &app.workshop.auth_state {
        AuthState::LoggedIn { account_name, owns_wallpaper_engine } => row![
            text(truncate_title(account_name, 14)).size(13)
                .color(if *owns_wallpaper_engine { colors().accent } else { colors().warning }),
            button(text(lang.text(Text::SteamSignOut)).size(12))
                .on_press_maybe((!app.workshop.auth_busy).then_some(Message::Workshop(WorkshopMessage::LogoutPressed)))
                .style(outlined_button_style),
        ].spacing(8).align_y(Vertical::Center).wrap().into(),
        _ => button(text(lang.text(Text::SteamSignIn)).size(13))
            .on_press_maybe((!app.workshop.auth_busy).then_some(Message::Workshop(WorkshopMessage::OpenAuthModal)))
            .padding([6, 12]).style(primary_button_style).into(),
    }
}

pub(super) fn primary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(match status {
            button::Status::Disabled => colors().border,
            _ if hovered => colors().accent_bg_hover,
            _ => colors().accent_bg,
        })),
        text_color: colors().on_accent,
        border: Border { radius: 8.0.into(), ..Default::default() },
        ..Default::default()
    }
}
