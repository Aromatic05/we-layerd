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

/// Truncate a title by visual display columns (counting CJK/fullwidth/emoji
/// glyphs as 2 columns) so Chinese/Japanese/Korean titles don't overflow cards.
pub(crate) fn truncate_display_width(title: &str, max_columns: usize) -> String {
    let mut width = 0usize;
    let mut out = String::new();
    let mut chars = title.chars().peekable();
    while let Some(ch) = chars.next() {
        let ch_width = char_display_width(ch);
        if width + ch_width > max_columns {
            out.push('…');
            return out;
        }
        out.push(ch);
        width += ch_width;
        if width == max_columns && chars.peek().is_some() {
            out.push('…');
            return out;
        }
    }
    out
}

fn char_display_width(ch: char) -> usize {
    let cp = ch as u32;
    let wide = matches!(
        cp,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    );
    if wide { 2 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::truncate_display_width;

    #[test]
    fn truncates_cjk_by_double_column_width() {
        assert_eq!(truncate_display_width("hello world", 12), "hello world");
        assert_eq!(truncate_display_width("你好世界测试标题", 8), "你好世界…");
        assert_eq!(truncate_display_width("A你B好C", 5), "A你B…");
    }
}
