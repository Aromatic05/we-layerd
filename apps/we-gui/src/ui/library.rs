use crate::ui::theme::colors;
use std::collections::HashSet;
use iced::{
    alignment::Vertical,
    widget::{
        button, column, container, image, responsive, row, scrollable, stack, text, text_input, Row,
    },
    Background, Border, Color, ContentFit, Element, Fill, Length, Theme,
};
use we_core::wallpaper::{WallpaperEntry, WallpaperType};

use crate::{
    app::{App, Message},
    domain::{
        i18n::{Language, Text},
        library_grid::{grid_window, GridWindow},
        ui_state::{AnimatedPreview, MainView, Sidebar},
        workshop::WorkshopMessage,
    },
};

const ICON_DOWNLOAD: &[u8] = include_bytes!("../../assets/icons/download.svg");
const ICON_REFRESH: &[u8] = include_bytes!("../../assets/icons/refresh.svg");
const ICON_PLAYLIST: &[u8] = include_bytes!("../../assets/icons/playlist.svg");
const ICON_PROFILE: &[u8] = include_bytes!("../../assets/icons/profile.svg");
const ICON_SCENES: &[u8] = include_bytes!("../../assets/icons/scenes.svg");
const ICON_SETTINGS: &[u8] = include_bytes!("../../assets/icons/settings.svg");

pub(crate) fn view(app: &App) -> Element<'_, Message> {
    let language = app.language;
    let entries = &app.entries;
    let filtered_entry_indices = &app.filtered_entry_indices;
    let selected_id = app.selected_id.as_ref();
    let animated_previews = &app.animated_previews;
    let playlist_selected = (app.sidebar == Some(Sidebar::Playlist))
        .then_some(app.playlist_selected.as_deref())
        .flatten();
    let playlist_counts: std::collections::HashMap<&str, usize> = playlist_selected
        .and_then(|name| app.launch_settings.playlists.definitions.get(name))
        .map(|playlist| {
            let mut counts = std::collections::HashMap::new();
            for item in &playlist.items {
                *counts.entry(item.wallpaper_id.as_str()).or_insert(0) += 1;
            }
            counts
        })
        .unwrap_or_default();
    let active_sources: HashSet<&str> = if app.playback_running || app.playback_paused {
        if !app.runtime_outputs.is_empty() {
            app.runtime_outputs.values().map(|state| state.source.as_str()).collect()
        } else {
            app.running_source.as_deref().into_iter().collect()
        }
    } else {
        HashSet::new()
    };
    let playback_paused = app.playback_paused;
    let is_scanning = app.library_scan.is_scanning();
    let library_empty = entries.is_empty() && app.search_query.trim().is_empty() && !is_scanning;
    let scroll_y = app.library_scroll_y;
    let viewport_height = app.library_viewport_height;
    let grid = responsive(move |size| {
        if filtered_entry_indices.is_empty() {
            if entries.is_empty() && is_scanning {
                return container(
                    text(language.text(Text::WorkshopLoading)).size(15).color(colors().fg_dim),
                )
                .width(Fill)
                .align_x(iced::alignment::Horizontal::Center)
                .padding(48)
                .into();
            }
            if library_empty {
                return container(
                    column![
                        text(language.text(Text::EmptyLibraryHint))
                            .size(15)
                            .color(colors().fg_dim),
                        button(text(language.text(Text::BrowseWorkshop)).size(14))
                            .on_press(Message::Workshop(WorkshopMessage::Open))
                            .padding([9, 18])
                            .style(crate::ui::steam_auth::primary_button_style),
                        button(text(language.text(Text::ChooseLibrary)).size(14))
                            .on_press(Message::PickWorkshopPath)
                            .padding([8, 16])
                            .style(crate::ui::sidebar::detail::outlined_button_style),
                    ]
                    .spacing(12)
                    .align_x(iced::alignment::Horizontal::Center),
                )
                .width(Fill)
                .align_x(iced::alignment::Horizontal::Center)
                .padding(36)
                .into();
            }
            return container(text(language.text(Text::NoMatchingWallpapers)).size(16))
                .width(Fill)
                .align_x(iced::alignment::Horizontal::Center)
                .padding(32)
                .into();
        }
        let layout = grid_window(
            filtered_entry_indices.len(),
            size.width,
            scroll_y,
            viewport_height,
            playlist_selected.is_some(),
        );
        build_wallpaper_grid(
            filtered_entry_indices[layout.start_item..layout.end_item]
                .iter()
                .copied()
                .filter_map(|index| entries.get(index).map(|entry| (index, entry))),
            layout,
            selected_id,
            animated_previews,
            playlist_selected,
            &playlist_counts,
            &active_sources,
            playback_paused,
            language,
        )
    });
    let search_query = app.search_query.as_str();
    let type_filter = app.type_filter;
    let search = responsive(move |size| {
        let input = crate::ui::search_input::clearable(
            text_input(language.text(Text::SearchWallpapers), search_query)
                .id("library.search")
                .on_input(Message::SearchChanged)
                .padding(12)
                .width(Fill)
                .style(search_style),
            Message::SearchChanged(String::new()),
        );
        let search_row: Element<'_, Message> = if search_query.is_empty() {
            container(input).width(Fill).into()
        } else {
            row![
                container(input).width(Fill),
                crate::ui::close_button_sized(Message::SearchChanged(String::new()), 34.0, 15.0),
            ]
            .spacing(8)
            .align_y(Vertical::Center)
            .width(Fill)
            .into()
        };
        let filters = filter_chips(type_filter, language);
        if size.width >= 620.0 {
            row![search_row, filters].spacing(12).align_y(Vertical::Center).into()
        } else {
            column![search_row, filters.wrap().vertical_spacing(8)].spacing(8).into()
        }
    })
    .height(Length::Shrink);
    container(
        {
            let mut col = column![].spacing(16);
            if !library_empty || type_filter.is_some() {
                col = col.push(search);
            }
            col.push(
                scrollable(grid)
                .id("library.scroll")
                .on_scroll(|viewport| {
                    let bounds = viewport.bounds();
                    Message::LibraryScrolled {
                        offset_y: viewport.absolute_offset().y,
                        viewport_width: bounds.width,
                        viewport_height: bounds.height,
                    }
                })
                .width(Fill)
                .height(Fill),
            )
        },
    )
    .padding(iced::Padding { top: 16.0, right: 24.0, bottom: 24.0, left: 24.0 })
    .width(Fill)
    .height(Fill)
    .style(library_style)
    .into()
}

fn nav_icon_label<'a>(icon: &'static [u8], label: impl Into<String>, active: bool) -> Element<'a, Message> {
    let icon_color = if active { colors().on_accent_container } else { colors().fg_dim };
    row![
        iced::widget::svg(iced::widget::svg::Handle::from_memory(icon))
            .width(16)
            .height(16)
            .style(move |_theme, _status| iced::widget::svg::Style { color: Some(icon_color) }),
        crate::ui::pill_text(label.into(), 14.0),
    ]
    .spacing(6)
    .align_y(Vertical::Center)
    .into()
}

pub(crate) fn toolbar(app: &App) -> Element<'_, Message> {
    let language = app.language;
    let active_sidebar = app.sidebar;
    let workshop_active = app.main_view == MainView::Workshop;
    let playlists_active = active_sidebar == Some(Sidebar::Playlist);
    let profiles_active = active_sidebar == Some(Sidebar::Profile);
    let scenes_active = active_sidebar == Some(Sidebar::Scenes);
    let settings_active = active_sidebar == Some(Sidebar::Settings);
    let refresh_msg = if workshop_active {
        Message::Workshop(WorkshopMessage::Refresh)
    } else {
        Message::RefreshLibrary
    };
    let count = app.workshop.active_downloads.len()
        + usize::from(app.workshop.assets_sync.running || app.workshop.assets_busy);
    let mut downloads = language.text(Text::Downloads).to_string();
    if count > 0 {
        downloads.push_str(&format!(" ({count})"));
    } else if !app.workshop.download_errors.is_empty() || app.workshop.assets_sync.error.is_some() {
        downloads.push_str(" !");
    }
    let tabs = row![
        button(crate::ui::pill_text(language.text(Text::WorkshopBackToLibrary), 15.0))
            .on_press_maybe(workshop_active.then_some(Message::Workshop(WorkshopMessage::Close)))
            .padding([7, 14])
            .style(move |theme, status| top_bar_nav_style(theme, status, !workshop_active)),
        container(
            button(crate::ui::pill_text(language.text(Text::Workshop), 15.0))
                .on_press_maybe((!workshop_active).then_some(Message::Workshop(WorkshopMessage::Open)))
                .padding([7, 14])
                .style(move |theme, status| top_bar_nav_style(theme, status, workshop_active)),
        )
        .id("library.workshop"),
        button(nav_icon_label(ICON_DOWNLOAD, downloads, false))
            .on_press(Message::Workshop(WorkshopMessage::ShowDownloads))
            .padding([7, 12])
            .style(top_bar_button_style),
    ]
    .spacing(6)
    .align_y(Vertical::Center);

    let (status_label, status_dot_color) = if app.playback_running {
        (language.text(Text::StatusPlaying), colors().accent)
    } else if app.playback_paused {
        (language.text(Text::StatusPaused), colors().warning)
    } else {
        (language.text(Text::DaemonStatusOffline), colors().fg_dim)
    };
    let status_pill = container(
        button(
            row![
                container(text(""))
                    .width(8)
                    .height(8)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(status_dot_color)),
                        border: Border { radius: 4.0.into(), ..Default::default() },
                        ..Default::default()
                    }),
                crate::ui::pill_text(status_label, 12.0),
            ]
            .spacing(6)
            .align_y(Vertical::Center),
        )
        .on_press(Message::OpenDiagnostics)
        .padding([6, 10])
        .style(top_bar_button_style),
    )
    .id("header.daemon-status");

    let context: Element<'_, Message> = if workshop_active {
        crate::ui::steam_auth::steam_account_pill(app)
    } else {
        text(language.item_count(app.entries.len())).size(13).color(colors().fg_dim).into()
    };
    let tools = row![
        status_pill,
        context,
        container(
            button(nav_icon_label(ICON_REFRESH, language.text(Text::RefreshLibrary), false))
                .on_press(refresh_msg)
                .padding([6, 10])
                .style(|theme, status| top_bar_nav_style(theme, status, false)),
        )
        .id("library.refresh"),
        container(
            button(nav_icon_label(ICON_PLAYLIST, language.text(Text::Playlists), playlists_active))
                .on_press(Message::PlaylistsPressed)
                .padding([6, 10])
                .style(move |theme, status| top_bar_nav_style(theme, status, playlists_active)),
        )
        .id("library.playlists"),
        container(
            button(nav_icon_label(ICON_PROFILE, language.text(Text::Profiles), profiles_active))
                .on_press(Message::ProfilesPressed)
                .padding([6, 10])
                .style(move |theme, status| top_bar_nav_style(theme, status, profiles_active)),
        )
        .id("library.profiles"),
        container(
            button(nav_icon_label(ICON_SCENES, language.text(Text::SmartScenes), scenes_active))
                .on_press(Message::ScenesPressed)
                .padding([6, 10])
                .style(move |theme, status| top_bar_nav_style(theme, status, scenes_active)),
        )
        .id("library.scenes"),
        container(
            button(nav_icon_label(ICON_SETTINGS, language.text(Text::OpenSettings), settings_active))
                .on_press(Message::SettingsPressed)
                .padding([6, 10])
                .style(move |theme, status| top_bar_nav_style(theme, status, settings_active)),
        )
        .id("library.settings"),
    ]
    .spacing(6)
    .align_y(Vertical::Center)
    .wrap()
    .vertical_spacing(6);

    container(
        row![
            container(tabs.wrap().vertical_spacing(4)).width(Length::Shrink),
            container(tools).width(Fill).align_x(iced::alignment::Horizontal::Right),
        ]
        .spacing(12)
        .align_y(Vertical::Center),
    )
    .width(Fill)
    .padding([10, 20])
    .style(|_theme| container::Style {
        background: Some(Background::Color(colors().sidebar_bg)),
        border: Border { width: 1.0, color: colors().border, ..Default::default() },
        ..Default::default()
    })
    .into()
}

fn filter_chips(type_filter: Option<WallpaperType>, language: Language) -> Row<'static, Message> {
    row![
        filter_chip(
            language.text(Text::FilterAll),
            "library.filter.all",
            type_filter.is_none(),
            None
        ),
        filter_chip(
            language.text(Text::FilterWeb),
            "library.filter.web",
            type_filter == Some(WallpaperType::Web),
            Some(WallpaperType::Web)
        ),
        filter_chip(
            language.text(Text::FilterScene),
            "library.filter.scene",
            type_filter == Some(WallpaperType::Scene),
            Some(WallpaperType::Scene)
        ),
        filter_chip(
            language.text(Text::FilterVideo),
            "library.filter.video",
            type_filter == Some(WallpaperType::Video),
            Some(WallpaperType::Video)
        ),
    ]
    .spacing(8)
}

#[allow(clippy::too_many_arguments)]
fn build_wallpaper_grid<'a>(
    entries: impl Iterator<Item = (usize, &'a WallpaperEntry)>,
    layout: GridWindow,
    selected_id: Option<&String>,
    animated_previews: &'a std::collections::HashMap<std::path::PathBuf, AnimatedPreview>,
    playlist_selected: Option<&'a str>,
    playlist_counts: &std::collections::HashMap<&str, usize>,
    active_sources: &HashSet<&str>,
    playback_paused: bool,
    language: Language,
) -> Element<'a, Message> {
    let spacing = 12.0;
    let mut root = column!().width(Fill);
    if layout.top_spacer > 0.0 {
        root = root.push(container(text("")).width(Fill).height(layout.top_spacer));
    }
    let entries = entries.collect::<Vec<_>>();

    for chunk in entries.chunks(layout.cols) {
        let mut row = row!().spacing(spacing);
        for (index, entry) in chunk.iter() {
            let selected = selected_id.is_some_and(|id| id == &entry.id);
            let source = entry.project_json.parent().unwrap_or(&entry.project_json).to_string_lossy();
            let playback_badge = active_sources
                .contains(source.as_ref())
                .then_some(!playback_paused);
            let in_playlist_count = playlist_counts.get(entry.id.as_str()).copied().unwrap_or(0);
            row = row.push(make_wallpaper_card(
                entry,
                *index,
                layout.card_width,
                selected,
                animated_previews,
                playlist_selected,
                in_playlist_count,
                playback_badge,
                language,
            ));
        }
        root = root.push(container(row).width(Fill).height(layout.row_pitch));
    }
    if layout.bottom_spacer > 0.0 {
        root = root.push(container(text("")).width(Fill).height(layout.bottom_spacer));
    }
    container(root).padding([0, 12]).width(Fill).into()
}

#[allow(clippy::too_many_arguments)]
fn make_wallpaper_card<'a>(
    entry: &'a WallpaperEntry,
    index: usize,
    card_width: f32,
    selected: bool,
    animated_previews: &'a std::collections::HashMap<std::path::PathBuf, AnimatedPreview>,
    playlist_selected: Option<&'a str>,
    in_playlist_count: usize,
    playback_badge: Option<bool>,
    language: Language,
) -> Element<'a, Message> {
    let card_height = (card_width * 9.0 / 16.0).round();
    let media: Element<'a, Message> = if let Some(path) = &entry.preview {
        let handle = animated_previews
            .get(path)
            .map(|preview| preview.frames[preview.current].handle.clone())
            .unwrap_or_else(|| image::Handle::from_path(path));
        image(handle).width(card_width).height(card_height).content_fit(ContentFit::Cover).into()
    } else {
        container(text(""))
            .width(card_width)
            .height(card_height)
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(colors().card_bg)),
                ..Default::default()
            })
            .into()
    };

    let chip = container(crate::ui::pill_text(wallpaper_type_name(entry.ty, language), 12.0))
        .padding([4, 8])
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(Vertical::Center)
        .style(|_theme: &Theme| container::Style {
            text_color: Some(Color::WHITE),
            background: Some(Background::Color(Color { r: 0.0, g: 0.0, b: 0.0, a: 0.68 })),
            border: Border { radius: 10.0.into(), ..Default::default() },
            ..Default::default()
        });
    let title = container(
        text(crate::ui::truncate_display_width(&entry.title, 26))
            .size(13)
            .line_height(1.1)
            .color(Color::WHITE)
            .wrapping(text::Wrapping::None)
            .align_y(Vertical::Center),
    )
        .width(Fill)
        .padding([4, 8])
        .align_y(Vertical::Center)
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(Color { r: 0.0, g: 0.0, b: 0.0, a: 0.68 })),
            border: Border { radius: 10.0.into(), ..Default::default() },
            ..Default::default()
        });
    let overlay = container(row![title, chip].spacing(8).align_y(Vertical::Center))
        .width(Fill)
        .height(Fill)
        .align_x(iced::alignment::Horizontal::Right)
        .align_y(Vertical::Bottom)
        .padding(8);
    let mut layers = stack![media, overlay];
    if let Some(is_playing) = playback_badge {
        let badge_text = if is_playing {
            format!("▶ {}", language.text(Text::StatusPlaying))
        } else {
            format!("⏸ {}", language.text(Text::StatusPaused))
        };
        let (badge_bg, badge_fg) = if is_playing {
            (colors().accent_bg, colors().on_accent)
        } else {
            (colors().warning, colors().on_warning)
        };
        let badge = container(
            container(crate::ui::pill_text(badge_text, 11.0).color(badge_fg))
                .padding([4, 8])
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(Vertical::Center)
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(badge_bg)),
                    border: Border { radius: 10.0.into(), ..Default::default() },
                    ..Default::default()
                }),
        )
        .width(Fill)
        .height(Fill)
        .align_x(iced::alignment::Horizontal::Left)
        .align_y(Vertical::Top)
        .padding(8);
        layers = layers.push(badge);
    }
    let border_color =
        if selected { colors().accent_bg } else { colors().border };
    let frame = container(layers).width(card_width).height(card_height).style(
        move |_theme: &Theme| container::Style {
            border: Border {
                radius: 16.0.into(),
                width: if selected { 2.0 } else { 1.0 },
                color: border_color,
            },
            shadow: if selected {
                iced::Shadow {
                    color: Color::from_rgba8(0, 0, 0, 0.35),
                    blur_radius: 8.0,
                    offset: iced::Vector::new(0.0, 2.0),
                }
            } else {
                iced::Shadow::default()
            },
            ..Default::default()
        },
    );
    let card =
        button(frame).on_press(Message::SelectWallpaper(index)).style(image_card_button_style);
    let mut content = column![card].spacing(6).width(card_width);
    if let Some(playlist_name) = playlist_selected {
        let label = if in_playlist_count > 0 {
            format!("✓ ×{in_playlist_count} · + {}", language.text(Text::AddToPlaylist))
        } else {
            format!("+ {} · {}", language.text(Text::AddToPlaylist), playlist_name)
        };
        content = content.push(
            button(text(label).size(12))
                .on_press(Message::AddWallpaperToSelectedPlaylist(index))
                .width(Fill)
                .style(top_bar_button_style),
        );
    }
    container(content).id(format!("library.wallpaper.{}", entry.id)).into()
}

fn wallpaper_type_name(ty: WallpaperType, language: Language) -> &'static str {
    match ty {
        WallpaperType::Video => language.text(Text::TypeVideo),
        WallpaperType::Scene => language.text(Text::TypeScene),
        WallpaperType::Web => language.text(Text::TypeWeb),
        WallpaperType::Unknown => language.text(Text::TypeUnknown),
    }
}

fn image_card_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: None,
        text_color: Color::WHITE,
        border: Border {
            radius: 16.0.into(),
            width: if hovered { 2.0 } else { 0.0 },
            color: if hovered { colors().accent } else { Color::TRANSPARENT },
        },
        shadow: if hovered {
            iced::Shadow {
                color: Color::from_rgba8(0, 0, 0, 0.30),
                blur_radius: 10.0,
                offset: iced::Vector::new(0.0, 2.0),
            }
        } else {
            iced::Shadow::default()
        },
        ..Default::default()
    }
}

pub(crate) fn library_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(colors().view_bg)),
        ..Default::default()
    }
}

pub(crate) fn search_style(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let border = if matches!(status, text_input::Status::Focused { .. }) {
        colors().accent_bg
    } else {
        colors().outline
    };
    text_input::Style {
        background: Background::Color(colors().field_bg),
        border: Border { radius: 28.0.into(), width: 1.0, color: border },
        icon: colors().fg_dim,
        placeholder: colors().fg_dim,
        value: colors().fg,
        selection: colors().selection,
    }
}

fn filter_chip<'a>(
    label: &'a str,
    id: &'static str,
    selected: bool,
    value: Option<WallpaperType>,
) -> Element<'a, Message> {
    container(
        button(crate::ui::pill_text(
            if selected { format!("✓ {label}") } else { label.to_string() },
            14.0,
        ))
            .on_press(Message::TypeFilterSelected(value))
            .padding([8, 14])
            .style(move |_theme, status| {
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
                    border: Border {
                        radius: 20.0.into(),
                        width: if selected { 0.0 } else { 1.0 },
                        color: colors().outline,
                    },
                    ..Default::default()
                }
            }),
    )
    .id(id)
    .into()
}

fn top_bar_nav_style(_theme: &Theme, status: button::Status, active: bool) -> button::Style {
    let background = if active {
        colors().accent_container
    } else if matches!(status, button::Status::Hovered) {
        colors().hover
    } else {
        Color::TRANSPARENT
    };
    button::Style {
        background: Some(Background::Color(background)),
        text_color: if active { colors().on_accent_container } else { colors().fg },
        border: Border { radius: 20.0.into(), ..Default::default() },
        ..Default::default()
    }
}

fn top_bar_button_style(theme: &Theme, status: button::Status) -> button::Style {
    top_bar_nav_style(theme, status, false)
}
