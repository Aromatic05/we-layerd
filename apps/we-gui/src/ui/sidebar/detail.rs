use crate::ui::theme::colors;
use std::collections::BTreeSet;

use crate::{
    domain::i18n::{Language, Localized, Text},
    ui::{sidebar::properties, theme::scrollbar},
};
use iced::{
    alignment::{Horizontal, Vertical},
    widget::{
        button, checkbox, column, container, pick_list, row, scrollable, slider, text, text_input,
    },
    Background, Border, Color, Element, Fill, Theme,
};
use serde_json::Value;
use we_core::wallpaper::{
    properties::UserPropertySchema,
    settings::{
        supports_final_output_msaa, RenderResolution, Rotation, WallpaperFillMode,
        WallpaperSettings,
    },
    WallpaperEntry, WallpaperType,
};

#[derive(Debug, Clone)]
pub enum DetailMessage {
    Close,
    Apply,
    TogglePlayback,
    Stop,
    ToggleOutput(String),
    SelectTab(DetailTab),
    FpsChanged(String),
    SpeedChanged(f32),
    VolumeChanged(f32),
    MutedChanged(bool),
    MsaaChanged(u32),
    ResolutionModeChanged(ResolutionMode),
    ResolutionWidthChanged(String),
    ResolutionHeightChanged(String),
    FillModeChanged(WallpaperFillMode),
    RotationChanged(Rotation),
    PropertyChanged { key: String, value: Value },
    PickPath { key: String, directory: bool },
    PathPicked { key: String, path: Option<String> },
    RequestResetProperties,
    ResetProperties,
    PropertySearchChanged(String),
    ModifiedPropertiesToggled(bool),
    InternalPropertiesToggled(bool),
    ClearPropertyFilters,
    ResetProperty(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTab {
    Actions,
    UserProperties,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionMode {
    Automatic,
    Fixed,
}

pub struct DetailViewState<'a> {
    pub entry: &'a WallpaperEntry,
    pub settings: &'a WallpaperSettings,
    pub schema: &'a UserPropertySchema,
    pub property_filter: &'a crate::domain::property_search::PropertyFilter,
    pub fps_input: &'a str,
    pub resolution_width: &'a str,
    pub resolution_height: &'a str,
    pub active_tab: DetailTab,
    pub is_running: bool,
    pub is_paused: bool,
    pub outputs: &'a [String],
    pub output_geometry: &'a std::collections::BTreeMap<String, (u32, u32)>,
    pub selected_outputs: &'a BTreeSet<String>,
    pub language: Language,
}

pub fn view(state: DetailViewState<'_>) -> Element<'_, DetailMessage> {
    let DetailViewState {
        entry,
        settings,
        schema,
        property_filter,
        fps_input,
        resolution_width,
        resolution_height,
        active_tab,
        is_running,
        is_paused,
        outputs,
        output_geometry,
        selected_outputs,
        language,
    } = state;
    let tabs = row![
        tab_button(
            language.text(Text::Actions),
            "detail.tab.actions",
            DetailTab::Actions,
            active_tab
        ),
        tab_button(
            language.text(Text::UserProperties),
            "detail.tab.user-properties",
            DetailTab::UserProperties,
            active_tab
        ),
    ]
    .spacing(8)
    .wrap()
    .vertical_spacing(6);

    let body = match active_tab {
        DetailTab::Actions => actions_view(
            settings,
            entry.ty,
            fps_input,
            resolution_width,
            resolution_height,
            outputs,
            output_geometry,
            selected_outputs,
            language,
        ),
        DetailTab::UserProperties => {
            properties::view(schema, settings, property_filter, &entry.id, language)
        }
    };

    let mut action_row = row![container(icon_action(
        include_bytes!("../../../assets/icons/check.svg"),
        colors().on_accent,
        language.text(Text::ApplyAndPlay),
        DetailMessage::Apply,
        primary_button_style,
    ))
    .id("detail.apply-and-play")]
    .spacing(12);
    if is_running || is_paused {
        action_row = action_row
            .push(
                container(icon_action(
                    if is_paused {
                        include_bytes!("../../../assets/icons/play_arrow.svg")
                    } else {
                        include_bytes!("../../../assets/icons/pause.svg")
                    },
                    colors().on_accent_container,
                    if is_paused { language.text(Text::Play) } else { language.text(Text::Pause) },
                    DetailMessage::TogglePlayback,
                    tonal_button_style,
                ))
                .id("detail.toggle-playback"),
            )
            .push(
                container(icon_action(
                    include_bytes!("../../../assets/icons/stop.svg"),
                    colors().accent,
                    language.text(Text::Stop),
                    DetailMessage::Stop,
                    outlined_button_style,
                ))
                .id("detail.stop"),
            );
    }
    let actions = container(action_row.wrap().vertical_spacing(8))
        .width(Fill)
        .align_x(Horizontal::Right);

    let mut content = column![
        row![
            column![text(&entry.title).size(24), text(entry.id.as_str()).size(12)]
                .spacing(4)
                .width(Fill),
            crate::ui::close_button(DetailMessage::Close),
        ]
        .align_y(iced::Alignment::Start)
        .spacing(8),
        tabs,
    ]
    .spacing(18);
    if active_tab == DetailTab::UserProperties {
        content = content.push(properties::toolbar(schema, settings, property_filter, language));
    }
    container(
        content
            .push(
                scrollable(container(body).padding(iced::Padding {
                    top: 0.0,
                    right: 18.0,
                    bottom: 0.0,
                    left: 0.0,
                }))
                .id("detail.body")
                .height(Fill)
                .direction(iced::widget::scrollable::Direction::Vertical(
                    iced::widget::scrollable::Scrollbar::new()
                        .width(12)
                        .margin(6)
                        .scroller_width(6),
                ))
                .style(scrollbar::md_style),
            )
            .push(actions),
    )
    .width(Fill)
    .height(Fill)
    .padding(20)
    .style(sidebar_style)
    .into()
}

#[allow(clippy::too_many_arguments)]
fn actions_view<'a>(
    settings: &'a WallpaperSettings,
    wallpaper_type: WallpaperType,
    fps_input: &'a str,
    resolution_width: &'a str,
    resolution_height: &'a str,
    outputs: &'a [String],
    output_geometry: &'a std::collections::BTreeMap<String, (u32, u32)>,
    selected_outputs: &'a BTreeSet<String>,
    language: Language,
) -> Element<'a, DetailMessage> {
    let resolution_mode = match settings.render_resolution {
        RenderResolution::Automatic => ResolutionMode::Automatic,
        RenderResolution::Fixed { .. } => ResolutionMode::Fixed,
    };
    let resolution_options = vec![
        Localized::new(ResolutionMode::Automatic, language.text(Text::FollowOutput)),
        Localized::new(ResolutionMode::Fixed, language.text(Text::FixedResolution)),
    ];
    let selected_resolution =
        resolution_options.iter().find(|option| option.value == resolution_mode).cloned();
    let fill_options = vec![
        Localized::new(WallpaperFillMode::Cover, language.text(Text::FillCover)),
        Localized::new(WallpaperFillMode::Fit, language.text(Text::FillFit)),
        Localized::new(WallpaperFillMode::Stretch, language.text(Text::FillStretch)),
        Localized::new(WallpaperFillMode::Center, language.text(Text::FillCenter)),
    ];
    let selected_fill =
        fill_options.iter().find(|option| option.value == settings.fill_mode).cloned();
    let msaa_options = vec![
        Localized::new(1_u32, language.text(Text::Msaa1x)),
        Localized::new(2_u32, language.text(Text::Msaa2x)),
        Localized::new(4_u32, language.text(Text::Msaa4x)),
        Localized::new(8_u32, language.text(Text::Msaa8x)),
    ];
    let selected_msaa = msaa_options
        .iter()
        .find(|option| option.value == settings.msaa_samples)
        .cloned()
        .or_else(|| msaa_options.first().cloned());
    let playback = section(
        language.text(Text::Playback),
        column![
            field_label(language.text(Text::FrameRate)),
            text_input("60", fps_input)
                .id("detail.frame-rate")
                .on_input(DetailMessage::FpsChanged)
                .padding([14, 10])
                .style(md_text_input_style),
            text(language.speed(settings.speed)).size(13).color(colors().fg_dim),
            container(
                slider(0.1..=3.0, settings.speed, DetailMessage::SpeedChanged)
                    .step(0.01_f32)
                    .style(md_slider_style)
            )
            .id("detail.speed"),
            text(language.volume(settings.volume * 100.0))
                .size(13)
                .color(colors().fg_dim),
            container(
                slider(0.0..=1.0, settings.volume, DetailMessage::VolumeChanged)
                    .step(0.01_f32)
                    .style(md_slider_style)
            )
            .id("detail.volume"),
            container(
                checkbox(settings.muted)
                    .label(language.text(Text::MuteWallpaperAudio))
                    .on_toggle(DetailMessage::MutedChanged)
                    .style(md_checkbox_style),
            )
            .id("detail.mute-audio"),
        ]
        .spacing(10),
    );
    let msaa_control: Element<'a, DetailMessage> = if supports_final_output_msaa(wallpaper_type) {
        container(
            pick_list(msaa_options, selected_msaa, |option| {
                DetailMessage::MsaaChanged(option.value)
            })
            .padding([14, 10])
            .width(Fill)
            .style(md_pick_list_style)
            .menu_style(md_menu_style),
        )
        .id("detail.msaa")
        .into()
    } else {
        container(
            text(language.text(Text::MsaaSceneOnly))
                .size(12)
                .color(colors().fg_dim),
        )
        .padding([10, 0])
        .into()
    };
    let mut presentation_col = column![
        field_label(language.text(Text::ApplyToDisplays)),
        output_chips(outputs, output_geometry, selected_outputs, language),
        field_label(language.text(Text::RenderResolution)),
        container(
            pick_list(resolution_options, selected_resolution, |option| {
                DetailMessage::ResolutionModeChanged(option.value)
            })
            .padding([14, 10])
            .width(Fill)
            .style(md_pick_list_style)
            .menu_style(md_menu_style),
        )
        .id("detail.resolution-mode"),
    ]
    .spacing(10);
    if resolution_mode == ResolutionMode::Fixed {
        presentation_col = presentation_col.push(
            row![
                text_input(language.text(Text::Width), resolution_width)
                    .id("detail.resolution-width")
                    .on_input(DetailMessage::ResolutionWidthChanged)
                    .padding([14, 10])
                    .width(Fill)
                    .style(md_text_input_style),
                text_input(language.text(Text::Height), resolution_height)
                    .id("detail.resolution-height")
                    .on_input(DetailMessage::ResolutionHeightChanged)
                    .padding([14, 10])
                    .width(Fill)
                    .style(md_text_input_style),
            ]
            .spacing(8),
        );
    }
    let presentation = section(
        language.text(Text::Display),
        presentation_col
            .push(field_label(language.text(Text::Scaling)))
            .push(
                container(
                    pick_list(fill_options, selected_fill, |option| {
                        DetailMessage::FillModeChanged(option.value)
                    })
                    .padding([14, 10])
                    .width(Fill)
                    .style(md_pick_list_style)
                    .menu_style(md_menu_style),
                )
                .id("detail.scaling"),
            )
            .push(field_label(language.text(Text::Rotation)))
            .push(
                container(
                    pick_list(
                        vec![Rotation::Deg0, Rotation::Deg90, Rotation::Deg180, Rotation::Deg270],
                        Some(settings.rotation_degrees),
                        DetailMessage::RotationChanged,
                    )
                    .padding([14, 10])
                    .width(Fill)
                    .style(md_pick_list_style)
                    .menu_style(md_menu_style),
                )
                .id("detail.rotation"),
            )
            .push(field_label(language.text(Text::FinalOutputMsaa)))
            .push(msaa_control),
    );

    column![playback, presentation].spacing(16).into()
}

fn output_chips<'a>(
    outputs: &'a [String],
    output_geometry: &'a std::collections::BTreeMap<String, (u32, u32)>,
    selected: &'a BTreeSet<String>,
    language: Language,
) -> Element<'a, DetailMessage> {
    if outputs.is_empty() {
        return text(language.text(Text::NoWaylandDisplaysDetected)).size(13).into();
    }
    outputs
        .iter()
        .fold(row![].spacing(8), |row, output| {
            let output_name = output.clone();
            let active = selected.contains(output);
            let label = match output_geometry.get(output) {
                Some((w, h)) => {
                    if active {
                        format!("✓ {output} ({w}×{h})")
                    } else {
                        format!("{output} ({w}×{h})")
                    }
                }
                None => {
                    if active {
                        format!("✓ {output}")
                    } else {
                        output.clone()
                    }
                }
            };
            row.push(
                container(
                    button(crate::ui::pill_text(label, 13.0))
                        .on_press(DetailMessage::ToggleOutput(output_name))
                    .padding([8, 12])
                    .style(move |_theme, status| {
                        let background = if active {
                            colors().accent_container
                        } else if matches!(status, button::Status::Hovered) {
                            colors().hover
                        } else {
                            colors().field_bg
                        };
                        button::Style {
                            background: Some(Background::Color(background)),
                            text_color: if active {
                                colors().on_accent_container
                            } else {
                                colors().fg
                            },
                            border: Border {
                                radius: 18.0.into(),
                                width: 1.0,
                                color: if active { colors().accent } else { colors().outline },
                            },
                            ..Default::default()
                        }
                    }),
                )
                .id(format!("detail.output.{output}")),
            )
        })
        .wrap()
        .vertical_spacing(6)
        .into()
}

fn field_label<'a>(value: &'a str) -> iced::widget::Text<'a> {
    text(value).size(13).color(colors().fg_dim)
}

fn section<'a>(
    title: &'a str,
    content: impl Into<Element<'a, DetailMessage>>,
) -> Element<'a, DetailMessage> {
    container(column![text(title).size(18), content.into()].spacing(12))
        .padding(16)
        .style(section_style)
        .into()
}

fn tab_button<'a>(
    label: &'a str,
    id: &'static str,
    tab: DetailTab,
    active: DetailTab,
) -> Element<'a, DetailMessage> {
    container(
        button(crate::ui::pill_text(label, 14.0))
            .on_press(DetailMessage::SelectTab(tab))
            .padding([9, 14])
            .style(move |_theme, status| {
                let selected = tab == active;
                let background = if selected {
                    colors().accent_container
                } else if matches!(status, button::Status::Hovered) {
                    colors().hover
                } else {
                    Color::TRANSPARENT
                };
                button::Style {
                    background: Some(Background::Color(background)),
                    text_color: if selected {
                        colors().on_accent_container
                    } else {
                        colors().fg_dim
                    },
                    border: Border { radius: 20.0.into(), ..Default::default() },
                    ..Default::default()
                }
            }),
    )
    .id(id)
    .into()
}

fn icon_action<'a>(
    icon: &'static [u8],
    icon_color: Color,
    label: &'a str,
    message: DetailMessage,
    style: fn(&Theme, button::Status) -> button::Style,
) -> iced::widget::Button<'a, DetailMessage> {
    button(
        container(
            row![
                iced::widget::svg(iced::widget::svg::Handle::from_memory(icon))
                    .width(22)
                    .height(22)
                    .style(move |_theme, _status| iced::widget::svg::Style {
                        color: Some(icon_color),
                    }),
                crate::ui::pill_text(label, 13.0),
            ]
            .spacing(6)
            .align_y(iced::Alignment::Center),
        )
        .height(Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center),
    )
    .on_press(message)
    .height(48)
    .padding([0, 14])
    .style(style)
}

pub(crate) fn sidebar_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(colors().sidebar_bg)),
        ..Default::default()
    }
}

pub(crate) fn section_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(colors().card_bg)),
        border: Border { radius: 16.0.into(), ..Default::default() },
        ..Default::default()
    }
}

pub(crate) fn primary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let palette = colors();
    match status {
        button::Status::Disabled => button::Style {
            background: Some(Background::Color(Color { a: 0.35, ..palette.accent_bg })),
            text_color: Color { a: 0.55, ..palette.on_accent },
            border: Border { radius: 24.0.into(), ..Default::default() },
            ..Default::default()
        },
        button::Status::Hovered | button::Status::Pressed => button::Style {
            background: Some(Background::Color(palette.accent_bg_hover)),
            text_color: palette.on_accent,
            border: Border { radius: 24.0.into(), ..Default::default() },
            ..Default::default()
        },
        button::Status::Active => button::Style {
            background: Some(Background::Color(palette.accent_bg)),
            text_color: palette.on_accent,
            border: Border { radius: 24.0.into(), ..Default::default() },
            ..Default::default()
        },
    }
}

fn tonal_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let palette = colors();
    match status {
        button::Status::Disabled => button::Style {
            background: Some(Background::Color(Color { a: 0.4, ..palette.accent_container })),
            text_color: Color { a: 0.45, ..palette.on_accent_container },
            border: Border { radius: 24.0.into(), ..Default::default() },
            ..Default::default()
        },
        button::Status::Hovered | button::Status::Pressed => button::Style {
            background: Some(Background::Color(palette.hover)),
            text_color: palette.on_accent_container,
            border: Border { radius: 24.0.into(), width: 1.0, color: palette.accent },
            ..Default::default()
        },
        button::Status::Active => button::Style {
            background: Some(Background::Color(palette.accent_container)),
            text_color: palette.on_accent_container,
            border: Border { radius: 24.0.into(), ..Default::default() },
            ..Default::default()
        },
    }
}

pub(crate) fn outlined_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let palette = colors();
    match status {
        button::Status::Disabled => button::Style {
            background: None,
            text_color: Color { a: 0.42, ..palette.fg_dim },
            border: Border {
                radius: 24.0.into(),
                width: 1.0,
                color: Color { a: 0.35, ..palette.border },
            },
            ..Default::default()
        },
        button::Status::Hovered | button::Status::Pressed => button::Style {
            background: Some(Background::Color(palette.hover)),
            text_color: palette.accent,
            border: Border { radius: 24.0.into(), width: 1.0, color: palette.accent },
            ..Default::default()
        },
        button::Status::Active => button::Style {
            background: None,
            text_color: palette.accent,
            border: Border { radius: 24.0.into(), width: 1.0, color: palette.outline },
            ..Default::default()
        },
    }
}

pub(crate) fn md_text_input_style(
    _theme: &Theme,
    status: iced::widget::text_input::Status,
) -> iced::widget::text_input::Style {
    let border = if matches!(status, iced::widget::text_input::Status::Focused { .. }) {
        colors().accent_bg
    } else {
        colors().outline
    };
    iced::widget::text_input::Style {
        background: Background::Color(colors().field_bg),
        border: Border { radius: 8.0.into(), width: 1.0, color: border },
        icon: colors().fg_dim,
        placeholder: colors().fg_dim,
        value: colors().fg,
        selection: colors().selection,
    }
}

pub(crate) fn md_checkbox_style(
    _theme: &Theme,
    status: iced::widget::checkbox::Status,
) -> iced::widget::checkbox::Style {
    let palette = colors();
    let (checked, disabled, hovered) = match status {
        iced::widget::checkbox::Status::Active { is_checked } => (is_checked, false, false),
        iced::widget::checkbox::Status::Hovered { is_checked } => (is_checked, false, true),
        iced::widget::checkbox::Status::Disabled { is_checked } => (is_checked, true, false),
    };
    let bg = if checked {
        if disabled {
            Color { a: 0.4, ..palette.accent_bg }
        } else if hovered {
            palette.accent_bg_hover
        } else {
            palette.accent_bg
        }
    } else if disabled {
        Color { a: 0.4, ..palette.field_bg }
    } else if hovered {
        palette.hover
    } else {
        palette.field_bg
    };
    iced::widget::checkbox::Style {
        background: Background::Color(bg),
        icon_color: if disabled { Color { a: 0.6, ..palette.on_accent } } else { palette.on_accent },
        border: Border {
            radius: 3.0.into(),
            width: if checked { 0.0 } else { 2.0 },
            color: if disabled {
                Color { a: 0.4, ..palette.fg_dim }
            } else if hovered {
                palette.accent
            } else {
                palette.fg_dim
            },
        },
        text_color: Some(if disabled { Color { a: 0.5, ..palette.fg_dim } } else { palette.fg }),
    }
}

pub(crate) fn md_pick_list_style(
    _theme: &Theme,
    status: iced::widget::pick_list::Status,
) -> iced::widget::pick_list::Style {
    let focused = matches!(status, iced::widget::pick_list::Status::Opened { .. });
    iced::widget::pick_list::Style {
        text_color: colors().fg,
        placeholder_color: colors().fg_dim,
        handle_color: colors().fg_dim,
        background: Background::Color(colors().field_bg),
        border: Border {
            radius: 8.0.into(),
            width: 1.0,
            color: if focused {
                colors().accent_bg
            } else {
                colors().outline
            },
        },
    }
}

pub(crate) fn md_menu_style(_theme: &Theme) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        background: Background::Color(colors().popover_bg),
        border: Border { radius: 8.0.into(), width: 1.0, color: colors().border },
        text_color: colors().fg,
        selected_text_color: colors().on_accent,
        selected_background: Background::Color(colors().accent_bg),
        shadow: iced::Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.35),
            blur_radius: 12.0,
            offset: iced::Vector::new(0.0, 4.0),
        },
    }
}

pub(crate) fn md_slider_style(
    _theme: &Theme,
    status: iced::widget::slider::Status,
) -> iced::widget::slider::Style {
    let palette = colors();
    let (handle_bg, radius, border_width) = match status {
        iced::widget::slider::Status::Active => (palette.accent_bg, 9.0, 0.0),
        iced::widget::slider::Status::Hovered => (palette.accent_bg_hover, 10.5, 2.0),
        iced::widget::slider::Status::Dragged => (palette.accent_bg_hover, 11.0, 2.0),
    };
    iced::widget::slider::Style {
        rail: iced::widget::slider::Rail {
            backgrounds: (
                Background::Color(palette.accent_bg),
                Background::Color(palette.track),
            ),
            width: 4.0,
            border: Border { radius: 2.0.into(), ..Default::default() },
        },
        handle: iced::widget::slider::Handle {
            shape: iced::widget::slider::HandleShape::Circle { radius },
            background: Background::Color(handle_bg),
            border_width,
            border_color: palette.on_accent,
        },
    }
}
