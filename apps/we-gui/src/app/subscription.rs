use iced::{window, Subscription};

use crate::domain::{library_grid::gif_tick_needed, workshop::WorkshopMessage};

use super::{App, Message};

pub(crate) fn subscription(app: &App) -> Subscription<Message> {
    let mut subscriptions = vec![
        iced::keyboard::listen().filter_map(|event| {
            let iced::keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
                return None;
            };
            match key {
                iced::keyboard::Key::Character(value)
                    if modifiers.command() && value.eq_ignore_ascii_case("f") =>
                {
                    Some(Message::FocusSearch)
                }
                iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape) => {
                    Some(Message::EscapePressed)
                }
                _ => None,
            }
        }),
        window::resize_events().map(|(_id, size)| Message::WindowResized(size)),
        window::open_events().map(Message::WindowOpened),
        window::close_events().map(Message::WindowClosed),
        window::close_requests().map(Message::WindowCloseRequested),
        iced::time::every(std::time::Duration::from_millis(250)).map(|_| Message::TrayTick),
        iced::time::every(std::time::Duration::from_secs(2)).map(|_| Message::ThemeTick),
        iced::time::every(std::time::Duration::from_secs(3)).map(|_| Message::StatusTick),
    ];
    if gif_tick_needed(app.animated_previews.len()) {
        subscriptions.push(
            iced::time::every(std::time::Duration::from_millis(16)).map(|_| Message::GifTick),
        );
    }
    if !app.workshop.active_downloads.is_empty() {
        subscriptions.push(
            iced::time::every(std::time::Duration::from_millis(1500))
                .map(|_| Message::Workshop(WorkshopMessage::PollDownloads)),
        );
    }
    if app.workshop.auth_modal_open
        && matches!(
            app.workshop.auth_state,
            we_workshop::protocol::AuthState::PendingQr { .. }
                | we_workshop::protocol::AuthState::NeedGuardCode { .. }
        )
    {
        subscriptions.push(
            iced::time::every(std::time::Duration::from_secs(2))
                .map(|_| Message::Workshop(WorkshopMessage::PollAuth)),
        );
    }
    if app.workshop.assets_sync.running {
        subscriptions.push(
            iced::time::every(std::time::Duration::from_millis(1200))
                .map(|_| Message::Workshop(WorkshopMessage::RefreshStatus)),
        );
    }
    Subscription::batch(subscriptions)
}
