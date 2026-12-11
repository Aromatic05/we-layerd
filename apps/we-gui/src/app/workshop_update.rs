use iced::Task;
use we_workshop::protocol::{ItemStateSnapshot, WorkshopPage};

use crate::{
    domain::{
        i18n::Text,
        runtime_status::NoticeLevel,
        ui_state::MainView,
        workshop::WorkshopMessage,
    },
    services::workshop as workshop_service,
};

use super::{
    update::{refresh_filtered_entries, select_wallpaper},
    App, Message,
};

const MAX_PREFETCH_PREVIEWS: usize = 24;

pub(crate) fn update(app: &mut App, message: WorkshopMessage) -> Task<Message> {
    match message {
        WorkshopMessage::Open => {
            if app.main_view == MainView::Workshop {
                app.main_view = MainView::Library;
                maybe_disconnect_helper(app);
                return Task::none();
            }
            app.main_view = MainView::Workshop;
            if app.workshop.page_data.is_none() && !app.workshop.loading {
                return start_search(app);
            }
            Task::none()
        }
        WorkshopMessage::Close => {
            app.main_view = MainView::Library;
            maybe_disconnect_helper(app);
            Task::none()
        }
        WorkshopMessage::SearchTextChanged(text) => {
            app.workshop.query.search_text = text;
            Task::none()
        }
        WorkshopMessage::SubmitSearch => {
            app.workshop.query.page = 1;
            start_search(app)
        }
        WorkshopMessage::SortSelected(sort) => {
            if app.workshop.query.sort == sort {
                return Task::none();
            }
            app.workshop.query.sort = sort;
            app.workshop.query.page = 1;
            start_search(app)
        }
        WorkshopMessage::TypeFilterSelected(filter) => {
            if app.workshop.query.type_filter == filter {
                return Task::none();
            }
            app.workshop.query.type_filter = filter;
            app.workshop.query.page = 1;
            start_search(app)
        }
        WorkshopMessage::AgeFilterSelected(filter) => {
            if app.workshop.query.age_filter == filter {
                return Task::none();
            }
            app.workshop.query.age_filter = filter;
            app.workshop.query.page = 1;
            start_search(app)
        }
        WorkshopMessage::PrevPage => {
            if app.workshop.query.page <= 1 {
                return Task::none();
            }
            app.workshop.query.page -= 1;
            start_search(app)
        }
        WorkshopMessage::NextPage => {
            app.workshop.query.page += 1;
            start_search(app)
        }
        WorkshopMessage::Refresh | WorkshopMessage::RetryConnection => start_search(app),
        WorkshopMessage::SearchCompleted { generation, result } => {
            if generation != app.workshop.search_generation {
                return Task::none();
            }
            app.workshop.loading = false;
            match result {
                Ok(page) => {
                    app.workshop.steam_connected = true;
                    app.workshop.error = None;
                    for item in &page.items {
                        if item.state.is_busy() {
                            app.workshop.active_downloads.insert(item.id);
                        }
                    }
                    app.workshop.cache.record_items(&page.items);
                    app.workshop.persist_cache();
                    let preview_tasks = schedule_preview_fetches(app, &page);
                    app.workshop.page_data = Some(page);
                    preview_tasks
                }
                Err(err) => {
                    app.workshop.steam_connected = false;
                    app.workshop.error = Some(err);
                    Task::none()
                }
            }
        }
        WorkshopMessage::PreviewLoaded { id, result } => {
            app.workshop.preview_loading.remove(&id);
            match result {
                Ok(handle) => {
                    app.workshop.preview_handles.insert(id, handle);
                    app.workshop.preview_failed.remove(&id);
                }
                Err(_) => {
                    app.workshop.preview_failed.insert(id);
                }
            }
            Task::none()
        }
        WorkshopMessage::SubscribePressed(id) => {
            if !app.workshop.pending_actions.insert(id) {
                return Task::none();
            }
            Task::perform(workshop_service::subscribe(id), move |result| {
                Message::Workshop(WorkshopMessage::ActionCompleted {
                    id,
                    subscribed: true,
                    result,
                })
            })
        }
        WorkshopMessage::UnsubscribePressed(id) => {
            if !app.workshop.pending_actions.insert(id) {
                return Task::none();
            }
            Task::perform(workshop_service::unsubscribe(id), move |result| {
                Message::Workshop(WorkshopMessage::ActionCompleted {
                    id,
                    subscribed: false,
                    result,
                })
            })
        }
        WorkshopMessage::ActionCompleted {
            id,
            subscribed,
            result,
        } => {
            app.workshop.pending_actions.remove(&id);
            match result {
                Ok(snap) => {
                    apply_snapshot_to_state(app, &snap);
                    if subscribed {
                        app.workshop.cache.subscribed_ids.insert(id);
                        if snap.state.installed && !snap.state.is_busy() {
                            app.workshop.active_downloads.remove(&id);
                            app.workshop.persist_cache();
                            return scan_single_wallpaper(app, id, snap.install_folder);
                        }
                        app.workshop.active_downloads.insert(id);
                    } else {
                        app.workshop.cache.subscribed_ids.remove(&id);
                        app.workshop.active_downloads.remove(&id);
                    }
                    app.workshop.persist_cache();
                    Task::none()
                }
                Err(err) => {
                    app.set_notice(NoticeLevel::Error, err);
                    Task::none()
                }
            }
        }
        WorkshopMessage::VotePressed { id, vote_up } => {
            if !app.workshop.pending_actions.insert(id) {
                return Task::none();
            }
            Task::perform(workshop_service::set_vote(id, vote_up), move |result| {
                Message::Workshop(WorkshopMessage::VoteCompleted { id, result })
            })
        }
        WorkshopMessage::VoteCompleted { id, result } => {
            app.workshop.pending_actions.remove(&id);
            match result {
                Ok(vote) => {
                    app.workshop.cache.votes.insert(id, vote);
                    if let Some(page) = &mut app.workshop.page_data {
                        if let Some(item) = page.items.iter_mut().find(|it| it.id == id) {
                            item.user_vote = Some(vote);
                        }
                    }
                    app.workshop.persist_cache();
                }
                Err(err) => {
                    app.set_notice(NoticeLevel::Error, err);
                }
            }
            Task::none()
        }
        WorkshopMessage::PollDownloads => {
            if app.workshop.active_downloads.is_empty() {
                return Task::none();
            }
            let ids: Vec<u64> = app.workshop.active_downloads.iter().copied().collect();
            Task::perform(workshop_service::poll_item_states(ids), |result| {
                Message::Workshop(WorkshopMessage::StatesPolled(result))
            })
        }
        WorkshopMessage::StatesPolled(result) => {
            let Ok(states) = result else {
                return Task::none();
            };
            let mut finished = Vec::new();
            for snap in &states {
                apply_snapshot_to_state(app, snap);
                if snap.state.installed && !snap.state.is_busy() {
                    app.workshop.active_downloads.remove(&snap.id);
                    finished.push((snap.id, snap.install_folder.clone()));
                } else if !snap.state.subscribed && !snap.state.is_busy() {
                    app.workshop.active_downloads.remove(&snap.id);
                }
            }
            if app.main_view != MainView::Workshop && app.workshop.active_downloads.is_empty() {
                workshop_service::disconnect();
            }
            let tasks: Vec<Task<Message>> = finished
                .into_iter()
                .map(|(id, install_folder)| scan_single_wallpaper(app, id, install_folder))
                .collect();
            Task::batch(tasks)
        }
        WorkshopMessage::SingleEntryScanned { id, result } => {
            if let Ok(Some(entry)) = result {
                let id_str = id.to_string();
                if let Some(existing) = app.entries.iter_mut().find(|e| e.id == id_str) {
                    *existing = entry;
                } else {
                    app.entries.push(entry);
                    app.entries.sort_by(|a, b| a.id.cmp(&b.id));
                }
                refresh_filtered_entries(app);
                app.set_notice(
                    NoticeLevel::Info,
                    app.language.text(Text::WorkshopDownloadedNotice),
                );
            }
            Task::none()
        }
        WorkshopMessage::ApplyDownloaded(id) => {
            let id_str = id.to_string();
            if let Some(index) = app.entries.iter().position(|entry| entry.id == id_str) {
                select_wallpaper(app, index, false);
                return Task::done(Message::PlayPressed);
            }
            let install_folder = app
                .workshop
                .page_data
                .as_ref()
                .and_then(|page| page.items.iter().find(|it| it.id == id))
                .and_then(|it| it.install_folder.clone())
                .or_else(|| {
                    app.workshop
                        .cache
                        .items
                        .get(&id)
                        .and_then(|it| it.install_folder.clone())
                });
            scan_single_wallpaper(app, id, install_folder)
        }
        WorkshopMessage::OpenInSteam(id) => {
            workshop_service::open_in_steam(id);
            Task::none()
        }
    }
}

pub(crate) fn disconnect_helper_now() {
    workshop_service::disconnect();
}

fn maybe_disconnect_helper(app: &App) {
    if app.workshop.active_downloads.is_empty() {
        workshop_service::disconnect();
    }
}

fn start_search(app: &mut App) -> Task<Message> {
    app.workshop.search_generation = app.workshop.search_generation.wrapping_add(1);
    let generation = app.workshop.search_generation;
    app.workshop.loading = true;
    app.workshop.error = None;
    let query = app.workshop.query.clone();
    Task::perform(workshop_service::search(query), move |result| {
        Message::Workshop(WorkshopMessage::SearchCompleted { generation, result })
    })
}

fn scan_single_wallpaper(app: &App, id: u64, install_folder: Option<String>) -> Task<Message> {
    let workshop_path = app.ui_settings.workshop_path.clone();
    Task::perform(
        workshop_service::scan_single_entry(install_folder, workshop_path, id),
        move |result| Message::Workshop(WorkshopMessage::SingleEntryScanned { id, result }),
    )
}

fn apply_snapshot_to_state(app: &mut App, snap: &ItemStateSnapshot) {
    if let Some(page) = &mut app.workshop.page_data {
        if let Some(item) = page.items.iter_mut().find(|it| it.id == snap.id) {
            item.state = snap.state;
            if snap.install_folder.is_some() {
                item.install_folder = snap.install_folder.clone();
            }
        }
    }
    if let Some(cached) = app.workshop.cache.items.get_mut(&snap.id) {
        cached.state = snap.state;
        if snap.install_folder.is_some() {
            cached.install_folder = snap.install_folder.clone();
        }
    }
}

fn schedule_preview_fetches(app: &mut App, page: &WorkshopPage) -> Task<Message> {
    let mut tasks = Vec::new();
    for item in page.items.iter().take(MAX_PREFETCH_PREVIEWS) {
        let Some(url) = item.preview_url.clone() else {
            continue;
        };
        if app.workshop.preview_handles.contains_key(&item.id)
            || app.workshop.preview_loading.contains(&item.id)
            || app.workshop.preview_failed.contains(&item.id)
        {
            continue;
        }
        app.workshop.preview_loading.insert(item.id);
        let id = item.id;
        tasks.push(Task::perform(
            workshop_service::fetch_preview(id, url),
            move |result| Message::Workshop(WorkshopMessage::PreviewLoaded { id, result }),
        ));
    }
    Task::batch(tasks)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use we_core::wallpaper::{WallpaperEntry, WallpaperType};
    use we_workshop::protocol::{
        ItemDownloadState, ItemStateSnapshot, ItemVote, WorkshopItem, WorkshopPage,
    };

    use super::*;
    use crate::app::tests::aspect_test_app as make_test_app;

    fn sample_item(id: u64) -> WorkshopItem {
        WorkshopItem {
            id,
            title: format!("Sample {id}"),
            description: String::new(),
            owner_steam_id: 1,
            preview_url: None,
            tags: vec!["Scene".into()],
            wallpaper_type: "scene".into(),
            file_size: 1024,
            votes_up: 42,
            votes_down: 2,
            score: 0.95,
            created_at: 10,
            updated_at: 20,
            state: ItemDownloadState::default(),
            install_folder: None,
            user_vote: None,
        }
    }

    #[test]
    fn stale_search_generation_is_ignored() {
        let mut app = make_test_app(Vec::new());
        app.workshop.cache_path = None;
        app.workshop.search_generation = 2;
        app.workshop.loading = true;

        let _ = update(
            &mut app,
            WorkshopMessage::SearchCompleted {
                generation: 1,
                result: Ok(WorkshopPage {
                    page: 1,
                    total_matching: 1,
                    cached: false,
                    items: vec![sample_item(100)],
                }),
            },
        );
        assert!(app.workshop.loading);
        assert!(app.workshop.page_data.is_none());

        let _ = update(
            &mut app,
            WorkshopMessage::SearchCompleted {
                generation: 2,
                result: Ok(WorkshopPage {
                    page: 1,
                    total_matching: 1,
                    cached: false,
                    items: vec![sample_item(100)],
                }),
            },
        );
        assert!(!app.workshop.loading);
        assert!(app.workshop.steam_connected);
        assert_eq!(
            app.workshop.page_data.as_ref().map(|p| p.items.len()),
            Some(1)
        );
    }

    #[test]
    fn single_entry_scan_inserts_in_sorted_order_and_updates_filters() {
        let mut app = make_test_app(vec![WallpaperEntry {
            id: "200".into(),
            project_json: PathBuf::from("/tmp/200/project.json"),
            title: "Existing".into(),
            ty: WallpaperType::Scene,
            preview: None,
            source_file: None,
        }]);
        app.workshop.cache_path = None;

        let _ = update(
            &mut app,
            WorkshopMessage::SingleEntryScanned {
                id: 100,
                result: Ok(Some(WallpaperEntry {
                    id: "100".into(),
                    project_json: PathBuf::from("/tmp/100/project.json"),
                    title: "Downloaded".into(),
                    ty: WallpaperType::Video,
                    preview: None,
                    source_file: None,
                })),
            },
        );

        let ids: Vec<&str> = app.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["100", "200"]);
        assert_eq!(app.filtered_entry_indices, vec![0, 1]);
    }

    #[test]
    fn polled_completed_download_clears_active_set_and_records_vote() {
        let mut app = make_test_app(Vec::new());
        app.workshop.cache_path = None;
        app.workshop.page_data = Some(WorkshopPage {
            page: 1,
            total_matching: 1,
            cached: false,
            items: vec![sample_item(555)],
        });
        app.workshop.active_downloads.insert(555);

        let _ = update(
            &mut app,
            WorkshopMessage::StatesPolled(Ok(vec![ItemStateSnapshot {
                id: 555,
                state: ItemDownloadState {
                    subscribed: true,
                    installed: true,
                    ..Default::default()
                },
                install_folder: Some("/tmp/555".into()),
            }])),
        );
        assert!(!app.workshop.active_downloads.contains(&555));
        assert!(app.workshop.page_data.as_ref().unwrap().items[0].state.installed);

        let _ = update(
            &mut app,
            WorkshopMessage::VoteCompleted {
                id: 555,
                result: Ok(ItemVote::Up),
            },
        );
        assert_eq!(app.workshop.cache.votes.get(&555), Some(&ItemVote::Up));
        assert_eq!(
            app.workshop.page_data.as_ref().unwrap().items[0].user_vote,
            Some(ItemVote::Up)
        );
    }
}
