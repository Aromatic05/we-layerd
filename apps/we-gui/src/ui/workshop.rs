use std::{borrow::Cow, collections::HashSet};

use iced::{
    alignment::{Horizontal, Vertical},
    widget::{
        button, column, container, image, responsive, row, scrollable, text, text_input, Row,
    },
    Background, Border, ContentFit, Element, Fill, Length, Theme,
};
use we_workshop::protocol::{
    BackendMode, ItemVote, WorkshopAgeFilter, WorkshopItem, WorkshopSort, WorkshopTypeFilter, PAGE_SIZE,
};

use crate::{
    app::{App, Message},
    domain::{
        i18n::{Language, Text},
        workshop::{ItemAction, WorkshopMessage, WorkshopState},
    },
    ui::{
        library::{library_style, search_style},
        sidebar::detail::outlined_button_style,
        theme::colors,
    },
};

pub(crate) fn view(app: &App) -> Element<'_, Message> {
    let language = app.language;
    let search_text = app.workshop.query.search_text.as_str();
    let sort = app.workshop.query.sort;
    let type_filter = app.workshop.query.type_filter;
    let age_filter = app.workshop.query.age_filter;
    let page_num = app.workshop.query.page;
    let total_matching = app
        .workshop
        .page_data
        .as_ref()
        .map(|p| p.total_matching)
        .unwrap_or(0);

    let search_input = crate::ui::search_input::clearable(
        text_input(language.text(Text::SearchWorkshop), search_text)
            .id("workshop.search")
            .on_input(|val| Message::Workshop(WorkshopMessage::SearchTextChanged(val)))
            .on_submit(Message::Workshop(WorkshopMessage::SubmitSearch))
            .padding(12)
            .width(Fill)
            .style(search_style),
        Message::Workshop(WorkshopMessage::SearchTextChanged(String::new())),
    );
    let search_bar: Element<'_, Message> = if search_text.is_empty() {
        container(search_input).width(Fill).into()
    } else {
        row![
            container(search_input).width(Fill),
            crate::ui::close_button_sized(
                Message::Workshop(WorkshopMessage::SearchTextChanged(String::new())),
                34.0,
                15.0,
            ),
        ]
        .spacing(8)
        .align_y(Vertical::Center)
        .width(Fill)
        .into()
    };
    let filter_bar = row![
        sort_chips(sort, language).wrap().vertical_spacing(8),
        type_chips(type_filter, language),
        age_chips(age_filter, language),
    ]
    .spacing(16)
    .wrap()
    .vertical_spacing(8);

    let local_ids: HashSet<&str> = app.entries.iter().map(|e| e.id.as_str()).collect();
    let body: Element<'_, Message> = if app.workshop.loading {
        container(
            text(language.text(Text::WorkshopLoading))
                .size(15)
                .color(colors().fg_dim),
        )
        .width(Fill)
        .align_x(Horizontal::Center)
        .padding(48)
        .into()
    } else if let Some(err) = &app.workshop.error {
        let mut col = column![
            container(
                column![
                    text(language.text(Text::WorkshopSteamRequired))
                        .size(14)
                        .color(colors().warning),
                    text(err.clone()).size(12).color(colors().fg_dim),
                    row![
                        button(text(language.text(Text::WorkshopRetry)).size(13))
                            .on_press(Message::Workshop(WorkshopMessage::RetryConnection))
                            .padding([6, 14])
                            .style(outlined_button_style),
                        button(text(language.text(Text::WorkshopBackToLibrary)).size(13))
                            .on_press(Message::Workshop(WorkshopMessage::Close))
                            .padding([6, 14])
                            .style(outlined_button_style),
                    ]
                    .spacing(10),
                ]
                .spacing(8),
            )
            .width(Fill)
            .padding(16)
            .style(|_| container::Style {
                background: Some(Background::Color(colors().card_bg)),
                border: Border {
                    radius: 12.0.into(),
                    width: 1.0,
                    color: colors().warning,
                },
                ..Default::default()
            })
        ]
        .spacing(16);

        if !app.workshop.cache.items.is_empty() {
            let cached_fallback = app.workshop.cached_items();
            col = col.push(
                text(format!(
                    "{} ({})",
                    language.text(Text::WorkshopCachedFallback),
                    cached_fallback.len()
                ))
                .size(14)
                .color(colors().fg_dim),
            );
            col = col.push(build_workshop_grid(app, Cow::Owned(cached_fallback), local_ids));
        }
        col.into()
    } else if let Some(page) = &app.workshop.page_data {
        if page.items.is_empty() {
            container(
                text(language.text(Text::WorkshopEmpty))
                    .size(15)
                    .color(colors().fg_dim),
            )
            .width(Fill)
            .align_x(Horizontal::Center)
            .padding(48)
            .into()
        } else {
            let total_pages = (total_matching as usize).div_ceil(PAGE_SIZE).max(1);
            let pager = row![
                button(text(language.text(Text::WorkshopPrevPage)).size(13))
                    .on_press_maybe(
                        (page_num > 1).then_some(Message::Workshop(WorkshopMessage::PrevPage))
                    )
                    .padding([6, 14])
                    .style(outlined_button_style),
                text(format!("{page_num} / {total_pages}  ({total_matching})"))
                    .size(13)
                    .color(colors().fg_dim),
                button(text(language.text(Text::WorkshopNextPage)).size(13))
                    .on_press_maybe(
                        ((page_num as usize) < total_pages)
                            .then_some(Message::Workshop(WorkshopMessage::NextPage))
                    )
                    .padding([6, 14])
                    .style(outlined_button_style),
            ]
            .spacing(12)
            .align_y(Vertical::Center);

            column![
                build_workshop_grid(app, Cow::Borrowed(&page.items), local_ids),
                container(pager)
                    .width(Fill)
                    .align_x(Horizontal::Center)
                    .padding([12, 0]),
            ]
            .spacing(16)
            .into()
        }
    } else {
        container(text(language.text(Text::WorkshopLoading)).size(15).color(colors().fg_dim))
            .width(Fill)
            .align_x(Horizontal::Center)
            .padding(48)
            .into()
    };

    container(
        column![
            search_bar,
            scrollable(column![filter_bar, body].spacing(14).padding(iced::Padding::default().right(12)))
                .id("workshop.results").width(Fill).height(Fill),
        ]
        .spacing(14),
    )
    .padding(iced::Padding { top: 16.0, right: 24.0, bottom: 24.0, left: 24.0 })
    .width(Fill)
    .height(Fill)
    .style(library_style)
    .into()
}

fn build_workshop_grid<'a>(
    app: &'a App,
    items: Cow<'a, [WorkshopItem]>,
    local_ids: HashSet<&'a str>,
) -> Element<'a, Message> {
    let language = app.language;
    let preview_handles = &app.workshop.preview_handles;
    let pending_actions = &app.workshop.pending_actions;
    let votes = &app.workshop.cache.votes;

    responsive(move |size| {
        let cols = ((size.width + 12.0) / 260.0).floor().max(1.0) as usize;
        let mut grid_col = column![].spacing(12).width(Fill);

        for chunk in items.chunks(cols) {
            let mut row_el = Row::new().spacing(12).width(Fill);
            for item in chunk {
                let is_local =
                    item.state.installed || local_ids.contains(item.id.to_string().as_str());
                let preview = preview_handles.get(&item.id).cloned();
                let busy = pending_actions.contains(&item.id);
                let user_vote = item.user_vote.or_else(|| votes.get(&item.id).copied());
                row_el = row_el.push(workshop_card(
                    item,
                    is_local,
                    preview,
                    busy,
                    user_vote,
                    language,
                    &app.workshop,
                ));
            }
            for _ in chunk.len()..cols {
                row_el = row_el.push(container(text("")).width(Fill));
            }
            grid_col = grid_col.push(row_el);
        }

        grid_col.into()
    })
    .height(Length::Shrink)
    .into()
}

fn workshop_card(
    item: &WorkshopItem,
    is_local: bool,
    preview: Option<image::Handle>,
    busy: bool,
    user_vote: Option<ItemVote>,
    language: Language,
    ws: &WorkshopState,
) -> Element<'static, Message> {
    let type_label = localized_workshop_type(&item.wallpaper_type, language);
    let id = item.id;
    let thumb: Element<'static, Message> = if let Some(handle) = preview {
        container(
            image(handle)
                .width(Fill)
                .height(Length::Fixed(140.0))
                .content_fit(ContentFit::Cover),
        )
        .width(Fill)
        .height(Length::Fixed(140.0))
        .into()
    } else {
        container(text(type_label).size(12).color(colors().fg_dim))
            .width(Fill)
            .height(Length::Fixed(140.0))
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center)
            .style(|_| container::Style {
                background: Some(Background::Color(colors().window_bg)),
                border: Border {
                    radius: 8.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
    };

    let size_label = format_bytes(item.file_size);
    let meta = row![
        text(type_label).size(11).color(colors().accent),
        text(format!("·  {size_label}  ·  ▲ {}", item.votes_up))
            .size(11)
            .color(colors().fg_dim),
    ]
    .spacing(6);

    let status_line: Option<String> = if item.state.downloading {
        let pct = item
            .state
            .progress_fraction()
            .map(|f| format!(" {}%", (f * 100.0).round() as u32))
            .unwrap_or_default();
        Some(format!(
            "{}{}",
            language.text(Text::WorkshopDownloading),
            pct
        ))
    } else if item.state.download_pending {
        Some(language.text(Text::WorkshopPending).to_string())
    } else if ws.download_errors.contains_key(&id) {
        Some(language.text(Text::DownloadFailed).to_string())
    } else if is_local {
        Some(language.text(Text::Installed).to_string())
    } else if item.state.subscribed {
        Some(language.text(Text::WorkshopSubscribed).to_string())
    } else {
        None
    };

    let mut actions = Row::new().spacing(6).align_y(Vertical::Center);
    if is_local && !item.state.is_busy() {
        actions = actions.push(
            button(text(language.text(Text::WorkshopApply)).size(12))
                .on_press(Message::Workshop(WorkshopMessage::ApplyDownloaded(id)))
                .padding([5, 10])
                .style(primary_chip_style),
        );
    }

    let action_button = |label, action| {
        button(text(language.text(label)).size(12))
            .on_press_maybe((!busy).then_some(Message::Workshop(WorkshopMessage::ItemPressed(id, action))))
            .padding([5, 10])
    };
    if item.state.is_busy() && ws.backend_mode == BackendMode::Standalone {
        actions = actions.push(action_button(Text::WorkshopCancelDownload, ItemAction::Cancel)
            .style(outlined_button_style));
    } else if item.state.subscribed {
        if !is_local && !item.state.is_busy() {
            let label = if ws.download_errors.contains_key(&id) { Text::WorkshopRetry } else { Text::WorkshopDownload };
            actions = actions.push(action_button(label, ItemAction::Download)
                .style(primary_chip_style));
        }
        actions = actions.push(action_button(Text::WorkshopUnsubscribe, ItemAction::Unsubscribe)
            .style(outlined_button_style));
    } else {
        actions = actions.push(action_button(Text::WorkshopSubscribe, ItemAction::Subscribe)
            .style(primary_chip_style));
    }

    let mut secondary = Row::new().spacing(6).align_y(Vertical::Center);
    let up_active = user_vote == Some(ItemVote::Up);
    secondary = secondary.push(
        button(text("👍").size(12))
            .on_press_maybe((!busy).then_some(Message::Workshop(WorkshopMessage::VotePressed {
                id,
                vote_up: true,
            })))
            .padding([5, 7])
            .style(move |theme, status| chip_button_style(theme, status, up_active)),
    );

    secondary = secondary.push(
        button(text(language.text(Text::WorkshopOpenInSteam)).size(11))
            .on_press(Message::Workshop(WorkshopMessage::OpenInSteam(id)))
            .padding([5, 8])
            .style(outlined_button_style),
    );
    if ws.can_delete(id) {
        secondary = secondary.push(button(text(language.text(Text::DeleteLocal)).size(11))
            .on_press(Message::Workshop(WorkshopMessage::ConfirmDelete(id)))
            .padding([5, 8])
            .style(outlined_button_style));
    }

    let mut card_col = column![
        thumb,
        text(truncate_title(&item.title, 42)).size(14),
        meta,
    ]
    .spacing(6);

    if let Some(status) = status_line {
        let color = if ws.download_errors.contains_key(&id) { colors().error } else { colors().accent };
        card_col = card_col.push(text(status).size(12).color(color));
    }
    if let Some(fraction) = item.state.progress_fraction().filter(|_| item.state.is_busy()) {
        card_col = card_col.push(iced::widget::progress_bar(0.0..=1.0, fraction).length(Fill).girth(5));
    }
    card_col = card_col.push(actions.wrap().vertical_spacing(6)).push(secondary.wrap().vertical_spacing(6));

    container(card_col)
        .width(Fill)
        .padding(10)
        .style(|_| container::Style {
            background: Some(Background::Color(colors().card_bg)),
            border: Border {
                radius: 12.0.into(),
                width: 1.0,
                color: colors().border,
            },
            ..Default::default()
        })
        .into()
}

pub(super) fn downloads(app: &App) -> Element<'_, Message> {
    let ws = &app.workshop;
    let lang = app.language;
    let sync = &ws.assets_sync;
    let mut list = column![].spacing(18).width(Fill);
    let mut ids: Vec<_> = ws.active_downloads.iter().chain(ws.download_errors.keys())
        .chain(&ws.completed_downloads).copied().collect();
    ids.sort_unstable_by_key(|id| (!ws.active_downloads.contains(id), !ws.download_errors.contains_key(id), *id));
    ids.dedup();
    let show_assets = sync.running || ws.assets_busy || sync.error.is_some() || sync.stage == "Completed";
    if !show_assets && ids.is_empty() {
        return container(text(lang.text(Text::DownloadsEmpty)).size(14).color(colors().fg_dim))
            .padding([18, 0]).into();
    }
    if show_assets {
        let (label, action) = if ws.assets_busy {
            (Text::WorkshopPending, None)
        } else if sync.running {
            (Text::WorkshopCancelDownload, Some(WorkshopMessage::CancelAssetsSync))
        } else if sync.error.is_some() {
            (Text::WorkshopRetry, Some(WorkshopMessage::StartAssetsSync))
        } else {
            (Text::Installed, None)
        };
        let mut entry = column![row![
            text(lang.text(Text::AssetsSyncingTitle)).width(Fill).size(14),
            button(text(lang.text(label)).size(13)).on_press_maybe(action.map(Message::Workshop))
                .style(outlined_button_style),
        ].align_y(Vertical::Center)].spacing(6);
        if sync.running {
            entry = entry.push(download_progress(lang, sync.bytes_downloaded, sync.bytes_total));
        } else if let Some(error) = &sync.error {
            entry = entry.push(text(error.as_str()).size(12).color(colors().error));
        }
        list = list.push(entry);
    }
    for id in ids {
        let item = ws.cache.items.get(&id);
        let name = item.map(|i| truncate_title(&i.title, 56)).unwrap_or_else(|| id.to_string());
        let active = ws.active_downloads.contains(&id);
        let error = ws.download_errors.get(&id);
        let (label, action) = if active && ws.backend_mode == BackendMode::SteamClient {
            (Text::WorkshopOpenInSteam, WorkshopMessage::OpenInSteam(id))
        } else if active {
            (Text::WorkshopCancelDownload, WorkshopMessage::ItemPressed(id, ItemAction::Cancel))
        } else if error.is_some() {
            (Text::WorkshopRetry, WorkshopMessage::ItemPressed(id, ItemAction::Download))
        } else {
            (Text::WorkshopApply, WorkshopMessage::ApplyDownloaded(id))
        };
        let mut entry = column![row![
            text(name).width(Fill).size(14),
            button(text(lang.text(label)).size(13)).style(outlined_button_style)
                .on_press_maybe((!ws.pending_actions.contains(&id)).then_some(Message::Workshop(action))),
        ].spacing(12).align_y(Vertical::Center)].spacing(6);
        if active {
            let state = item.map(|i| i.state).unwrap_or_default();
            entry = entry.push(download_progress(lang, state.bytes_downloaded, state.bytes_total));
        } else if let Some(error) = error {
            entry = entry.push(text(format!("{}: {error}", lang.text(Text::DownloadFailed))).size(12).color(colors().error));
        } else {
            entry = entry.push(text(lang.text(Text::Installed)).size(12).color(colors().accent));
        }
        list = list.push(entry);
    }
    list.into()
}

fn download_progress(lang: Language, done: u64, total: u64) -> Element<'static, Message> {
    if total == 0 {
        return text(lang.text(Text::WorkshopPending)).size(12).color(colors().fg_dim).into();
    }
    let fraction = (done as f32 / total as f32).min(1.0);
    column![
        iced::widget::progress_bar(0.0..=1.0, fraction).girth(5),
        text(format!("{:.0}%   {} / {}", fraction * 100.0, format_bytes(done), format_bytes(total)))
            .size(12).color(colors().fg_dim),
    ].spacing(4).into()
}

fn sort_chips(active: WorkshopSort, language: Language) -> Row<'static, Message> {
    row![
        chip_btn(
            language.text(Text::WorkshopSortTrend),
            active == WorkshopSort::Trend,
            Message::Workshop(WorkshopMessage::SortSelected(WorkshopSort::Trend)),
        ),
        chip_btn(
            language.text(Text::WorkshopSortPopular),
            active == WorkshopSort::Popular,
            Message::Workshop(WorkshopMessage::SortSelected(WorkshopSort::Popular)),
        ),
        chip_btn(
            language.text(Text::WorkshopSortRecent),
            active == WorkshopSort::Recent,
            Message::Workshop(WorkshopMessage::SortSelected(WorkshopSort::Recent)),
        ),
        chip_btn(
            language.text(Text::WorkshopSortTopRated),
            active == WorkshopSort::TopRated,
            Message::Workshop(WorkshopMessage::SortSelected(WorkshopSort::TopRated)),
        ),
        chip_btn(
            language.text(Text::WorkshopSortSubscribed),
            active == WorkshopSort::Subscribed,
            Message::Workshop(WorkshopMessage::SortSelected(WorkshopSort::Subscribed)),
        ),
    ]
    .spacing(6)
}

fn type_chips(active: WorkshopTypeFilter, language: Language) -> Row<'static, Message> {
    row![
        chip_btn(
            language.text(Text::FilterAll),
            active == WorkshopTypeFilter::All,
            Message::Workshop(WorkshopMessage::TypeFilterSelected(
                WorkshopTypeFilter::All
            )),
        ),
        chip_btn(
            language.text(Text::FilterScene),
            active == WorkshopTypeFilter::Scene,
            Message::Workshop(WorkshopMessage::TypeFilterSelected(
                WorkshopTypeFilter::Scene
            )),
        ),
        chip_btn(
            language.text(Text::FilterVideo),
            active == WorkshopTypeFilter::Video,
            Message::Workshop(WorkshopMessage::TypeFilterSelected(
                WorkshopTypeFilter::Video
            )),
        ),
        chip_btn(
            language.text(Text::FilterWeb),
            active == WorkshopTypeFilter::Web,
            Message::Workshop(WorkshopMessage::TypeFilterSelected(
                WorkshopTypeFilter::Web
            )),
        ),
    ]
    .spacing(6)
}

fn age_chips(active: WorkshopAgeFilter, language: Language) -> Row<'static, Message> {
    row![
        chip_btn(
            language.text(Text::WorkshopAgeEveryone),
            active == WorkshopAgeFilter::Everyone,
            Message::Workshop(WorkshopMessage::AgeFilterSelected(
                WorkshopAgeFilter::Everyone
            )),
        ),
        chip_btn(
            language.text(Text::WorkshopAgeQuestionable),
            active == WorkshopAgeFilter::IncludeQuestionable,
            Message::Workshop(WorkshopMessage::AgeFilterSelected(
                WorkshopAgeFilter::IncludeQuestionable
            )),
        ),
        chip_btn(
            language.text(Text::WorkshopAgeAll),
            active == WorkshopAgeFilter::All,
            Message::Workshop(WorkshopMessage::AgeFilterSelected(WorkshopAgeFilter::All)),
        ),
    ]
    .spacing(6)
}

fn chip_btn(label: &'static str, active: bool, msg: Message) -> Element<'static, Message> {
    button(crate::ui::pill_text(label, 12.0))
        .on_press(msg)
        .padding([6, 12])
        .style(move |theme, status| chip_button_style(theme, status, active))
        .into()
}

fn chip_button_style(_theme: &Theme, status: button::Status, active: bool) -> button::Style {
    let palette = colors();
    let background = if active {
        palette.accent_bg
    } else if matches!(status, button::Status::Hovered) {
        palette.hover
    } else {
        palette.card_bg
    };
    let text_color = if active {
        palette.on_accent
    } else {
        palette.fg
    };
    button::Style {
        background: Some(Background::Color(background)),
        text_color,
        border: Border {
            radius: 16.0.into(),
            width: 1.0,
            color: if active { palette.accent_bg } else { palette.border },
        },
        ..Default::default()
    }
}

fn primary_chip_style(_theme: &Theme, status: button::Status) -> button::Style {
    let palette = colors();
    let bg = if matches!(status, button::Status::Hovered) {
        palette.accent_bg_hover
    } else {
        palette.accent_bg
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: palette.on_accent,
        border: Border {
            radius: 8.0.into(),
            width: 1.0,
            color: bg,
        },
        ..Default::default()
    }
}

fn localized_workshop_type(raw: &str, language: Language) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "scene" => language.text(Text::FilterScene),
        "video" => language.text(Text::FilterVideo),
        "web" => language.text(Text::FilterWeb),
        _ => language.text(Text::TypeUnknown),
    }
}

pub(super) fn truncate_title(title: &str, max_columns: usize) -> String {
    crate::ui::truncate_display_width(title, max_columns)
}

pub(super) fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if bytes == 0 {
        "—".to_string()
    } else if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}
