pub mod library;
pub mod search_input;
pub mod sidebar;
pub mod state_key;
pub mod steam_auth;
pub mod theme;
pub mod workshop;

/// Single-line text for pills, chips, badges, and buttons with tight line height
/// so CJK and Latin glyphs center accurately inside symmetric vertical padding.
pub(crate) fn pill_text<'a>(
    content: impl iced::widget::text::IntoFragment<'a>,
    size: f32,
) -> iced::widget::Text<'a> {
    iced::widget::text(content)
        .size(size)
        .line_height(1.0)
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Center)
}

/// Circular/outlined close (`×`) icon button with exact geometric centering.
pub(crate) fn close_button<'a, Message: Clone + 'a>(
    on_press: Message,
) -> iced::widget::Button<'a, Message> {
    close_button_sized(on_press, 32.0, 16.0)
}

/// Sized circular/outlined close (`×`) icon button with exact geometric centering.
pub(crate) fn close_button_sized<'a, Message: Clone + 'a>(
    on_press: Message,
    diameter: f32,
    glyph_size: f32,
) -> iced::widget::Button<'a, Message> {
    iced::widget::button(
        iced::widget::container(pill_text("×", glyph_size))
            .width(iced::Fill)
            .height(iced::Fill)
            .align_x(iced::alignment::Horizontal::Center)
            .align_y(iced::alignment::Vertical::Center),
    )
    .width(diameter)
    .height(diameter)
    .padding(0)
    .on_press(on_press)
    .style(sidebar::detail::outlined_button_style)
}
