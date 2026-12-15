use std::time::Duration;

use iced::{window, Subscription};

use crate::domain::{
    library_grid::gif_tick_needed, ui_state::MainView, workshop::WorkshopMessage,
};

use super::{App, Message};

pub(crate) const GIF_TICK_INTERVAL: Duration = Duration::from_millis(80);

pub(crate) fn subscription(app: &App) -> Subscription<Message> {
    let window_open = app.main_window_id.is_some();
    let status_interval = if window_open {
        Duration::from_secs(3)
    } else {
        Duration::from_secs(10)
    };
    let mut subscriptions = vec![
        iced::event::listen_with(|event, status, _window| {
            let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key, modifiers, ..
            }) = event
            else {
                return None;
            };
            match key {
                iced::keyboard::Key::Character(value)
                    if modifiers.command() && value.eq_ignore_ascii_case("f") =>
                {
                    Some(Message::FocusSearch)
                }
                iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape)
                    if status == iced::event::Status::Ignored =>
                {
                    Some(Message::EscapePressed)
                }
                _ => None,
            }
        }),
        window::resize_events().map(|(_id, size)| Message::WindowResized(size)),
        window::open_events().map(Message::WindowOpened),
        window::close_events().map(Message::WindowClosed),
        window::close_requests().map(Message::WindowCloseRequested),
        iced::time::every(Duration::from_millis(250)).map(|_| Message::TrayTick),
        iced::time::every(status_interval).map(|_| Message::StatusTick),
    ];
    if window_open {
        subscriptions.push(iced::time::every(Duration::from_secs(5)).map(|_| Message::ThemeTick));
        if app.main_view == MainView::Library && gif_tick_needed(app.animated_previews.len()) {
            subscriptions.push(iced::time::every(GIF_TICK_INTERVAL).map(|_| Message::GifTick));
        }
    }
    if !app.workshop.active_downloads.is_empty() {
        subscriptions.push(
            iced::time::every(Duration::from_millis(1500))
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
            iced::time::every(Duration::from_secs(2))
                .map(|_| Message::Workshop(WorkshopMessage::PollAuth)),
        );
    }
    if app.workshop.assets_sync.running {
        subscriptions.push(
            iced::time::every(Duration::from_millis(1200))
                .map(|_| Message::Workshop(WorkshopMessage::RefreshStatus)),
        );
    }
    Subscription::batch(subscriptions)
}
