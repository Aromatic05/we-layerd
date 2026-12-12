use iced::Task;
use std::path::PathBuf;
use we_workshop::protocol::{AuthState, BackendMode, ItemStateSnapshot, WorkshopPage};

use crate::{
    domain::{
        i18n::Text,
        runtime_status::NoticeLevel,
        ui_state::MainView,
        workshop::{ItemAction, PendingSteamAction, WorkshopMessage},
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
            let status_task = Task::perform(workshop_service::status(), |result| {
                Message::Workshop(WorkshopMessage::StatusLoaded(result))
            });
            if app.workshop.page_data.is_none() && !app.workshop.loading {
                return Task::batch([status_task, start_search(app)]);
            }
            status_task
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
        WorkshopMessage::ItemPressed(id, action) => {
            if !app.workshop.pending_actions.insert(id) {
                return Task::none();
            }
            Task::perform(workshop_service::item_action(id, action), move |result| {
                Message::Workshop(WorkshopMessage::ActionCompleted {
                    id,
                    action,
                    result,
                })
            })
        }
        WorkshopMessage::ActionCompleted {
            id,
            action,
            result,
        } => {
            app.workshop.pending_actions.remove(&id);
            match result {
                Ok(snap) => {
                    apply_snapshot_to_state(app, &snap);
                    if snap.state.subscribed {
                        app.workshop.cache.subscribed_ids.insert(id);
                    } else {
                        app.workshop.cache.subscribed_ids.remove(&id);
                    }
                    app.workshop.persist_cache();
                    if snap.state.is_busy() {
                        app.workshop.active_downloads.insert(id);
                    } else {
                        app.workshop.active_downloads.remove(&id);
                        if matches!(action, ItemAction::Subscribe | ItemAction::Download) {
                            if snap.state.installed {
                                return scan_single_wallpaper(app, id, snap.install_folder);
                            }
                            if app.workshop.backend_mode == BackendMode::SteamClient {
                                app.workshop.active_downloads.insert(id);
                            } else if action == ItemAction::Subscribe {
                                return update(app, WorkshopMessage::ItemPressed(id, ItemAction::Download));
                            }
                        }
                    }
                    Task::none()
                }
                Err(err) => {
                    if err.starts_with("auth_required:") {
                        app.workshop.pending_after_auth = Some(PendingSteamAction::Item(id, action));
                        return open_auth_modal(app);
                    }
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
                Message::Workshop(WorkshopMessage::VoteCompleted { id, vote_up, result })
            })
        }
        WorkshopMessage::VoteCompleted { id, vote_up, result } => {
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
                    if err.starts_with("auth_required:") {
                        app.workshop.pending_after_auth =
                            Some(PendingSteamAction::VoteItem { id, vote_up });
                        return open_auth_modal(app);
                    }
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
            let states = match result {
                Ok(states) => states,
                Err(err) => {
                    let active = std::mem::take(&mut app.workshop.active_downloads);
                    for item in app.workshop.cache.items.values_mut().chain(
                        app.workshop.page_data.iter_mut().flat_map(|page| &mut page.items),
                    ) {
                        if active.contains(&item.id) {
                            item.state.downloading = false;
                            item.state.download_pending = false;
                        }
                    }
                    app.workshop.persist_cache();
                    app.set_notice(NoticeLevel::Error, err);
                    return Task::none();
                }
            };
            let mut finished = Vec::new();
            for snap in &states {
                if !app.workshop.active_downloads.contains(&snap.id) {
                    continue;
                }
                apply_snapshot_to_state(app, snap);
                if let Some(err) = &snap.error {
                    app.workshop.active_downloads.remove(&snap.id);
                    app.set_notice(NoticeLevel::Error, format!("{}: {err}", snap.id));
                } else if snap.state.installed && !snap.state.is_busy() {
                    app.workshop.active_downloads.remove(&snap.id);
                    finished.push((snap.id, snap.install_folder.clone()));
                } else if !snap.state.is_busy() && (!snap.state.subscribed || app.workshop.backend_mode == BackendMode::Standalone) {
                    app.workshop.active_downloads.remove(&snap.id);
                }
            }
            if states.iter().any(|snap| !snap.state.is_busy()) {
                app.workshop.persist_cache();
            }
            if app.main_view != MainView::Workshop {
                maybe_disconnect_helper(app);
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
        WorkshopMessage::RefreshStatus => {
            Task::perform(workshop_service::status(), |result| {
                Message::Workshop(WorkshopMessage::StatusLoaded(result))
            })
        }
        WorkshopMessage::StatusLoaded(result) => {
            let status = match result {
                Ok(status) => status,
                Err(err) => {
                    if app.workshop.assets_sync.running {
                        app.workshop.assets_sync.running = false;
                        app.set_notice(NoticeLevel::Error, err);
                    }
                    return Task::none();
                }
            };
            let was_syncing = app.workshop.assets_sync.running;
            app.workshop.steam_connected = status.steam_connected;
            app.workshop.backend_mode = status.backend_mode;
            if !app.workshop.auth_modal_open {
                app.workshop.auth_state = status.auth_state;
            }
            app.workshop.assets_sync = status.assets_sync;
            if was_syncing && !app.workshop.assets_sync.running {
                if let Some(err) = &app.workshop.assets_sync.error {
                    app.set_notice(NoticeLevel::Error, err.clone());
                } else if status.assets_ready && app.workshop.assets_sync.stage == "Completed" {
                    app.set_notice(
                        NoticeLevel::Info,
                        app.language.text(Text::AssetsSyncComplete),
                    );
                    if let Some(path) = status.assets_path {
                        return Task::done(Message::AssetsPathPicked(Some(PathBuf::from(path))));
                    }
                }
            }
            Task::none()
        }
        WorkshopMessage::OpenAuthModal => open_auth_modal(app),
        WorkshopMessage::CloseAuthModal => {
            app.workshop.auth_modal_open = false;
            app.workshop.auth_busy = false;
            app.workshop.auth_error = None;
            app.workshop.auth_password.clear();
            app.workshop.auth_guard_code.clear();
            app.workshop.pending_after_auth = None;
            Task::perform(workshop_service::auth_cancel(), |result| {
                Message::Workshop(WorkshopMessage::AuthUpdated(result))
            })
        }
        WorkshopMessage::ToggleAuthMode => {
            app.workshop.auth_use_credentials = !app.workshop.auth_use_credentials;
            app.workshop.auth_error = None;
            if !app.workshop.auth_use_credentials {
                app.workshop.auth_busy = true;
                return Task::perform(workshop_service::auth_start_qr(), |result| {
                    Message::Workshop(WorkshopMessage::AuthUpdated(result))
                });
            }
            Task::perform(workshop_service::auth_cancel(), |result| {
                Message::Workshop(WorkshopMessage::AuthUpdated(result))
            })
        }
        WorkshopMessage::RefreshQr => {
            app.workshop.auth_busy = true;
            app.workshop.auth_error = None;
            Task::perform(workshop_service::auth_start_qr(), |result| {
                Message::Workshop(WorkshopMessage::AuthUpdated(result))
            })
        }
        WorkshopMessage::AuthUsernameChanged(val) => {
            app.workshop.auth_username = val;
            Task::none()
        }
        WorkshopMessage::AuthPasswordChanged(val) => {
            app.workshop.auth_password = val;
            Task::none()
        }
        WorkshopMessage::AuthGuardCodeChanged(val) => {
            app.workshop.auth_guard_code = val;
            Task::none()
        }
        WorkshopMessage::SubmitCredentials => {
            let username = app.workshop.auth_username.trim().to_string();
            let password = app.workshop.auth_password.clone();
            if username.is_empty() || password.is_empty() {
                return Task::none();
            }
            app.workshop.auth_busy = true;
            app.workshop.auth_error = None;
            Task::perform(
                workshop_service::auth_start_credentials(username, password),
                |result| Message::Workshop(WorkshopMessage::AuthUpdated(result)),
            )
        }
        WorkshopMessage::SubmitGuardCode => {
            let code = app.workshop.auth_guard_code.trim().to_string();
            if code.is_empty() {
                return Task::none();
            }
            app.workshop.auth_busy = true;
            app.workshop.auth_error = None;
            app.workshop.auth_guard_code.clear();
            Task::perform(workshop_service::auth_submit_guard_code(code), |result| {
                Message::Workshop(WorkshopMessage::AuthUpdated(result))
            })
        }
        WorkshopMessage::PollAuth => {
            if !app.workshop.auth_modal_open {
                return Task::none();
            }
            Task::perform(workshop_service::auth_poll(), |result| {
                Message::Workshop(WorkshopMessage::AuthUpdated(result))
            })
        }
        WorkshopMessage::AuthUpdated(result) => {
            app.workshop.auth_busy = false;
            match result {
                Ok(state) => {
                    app.workshop.auth_error = None;
                    if let AuthState::PendingQr { challenge_url, .. } = &state {
                        if app.workshop.qr_url.as_deref() != Some(challenge_url.as_str()) {
                            app.workshop.qr_url = Some(challenge_url.clone());
                            app.workshop.qr_handle =
                                workshop_service::render_qr_handle(challenge_url);
                        }
                    }
                    let logged_in = matches!(&state, AuthState::LoggedIn { .. });
                    let owns_we = matches!(
                        &state,
                        AuthState::LoggedIn {
                            owns_wallpaper_engine: true,
                            ..
                        }
                    );
                    app.workshop.auth_state = state;
                    if logged_in {
                        app.workshop.auth_modal_open = false;
                        app.workshop.auth_password.clear();
                        app.workshop.auth_guard_code.clear();
                        app.workshop.qr_handle = None;
                        app.workshop.qr_url = None;
                        if !owns_we {
                            app.workshop.pending_after_auth = None;
                            app.set_notice(
                                NoticeLevel::Warning,
                                app.language.text(Text::SteamAuthNoLicense),
                            );
                            return Task::none();
                        }
                        if let Some(pending) = app.workshop.pending_after_auth.take() {
                            return match pending {
                                PendingSteamAction::SyncAssets => {
                                    Task::done(Message::Workshop(WorkshopMessage::StartAssetsSync))
                                }
                                PendingSteamAction::Item(id, action) => Task::done(
                                    Message::Workshop(WorkshopMessage::ItemPressed(id, action)),
                                ),
                                PendingSteamAction::VoteItem { id, vote_up } => Task::done(
                                    Message::Workshop(WorkshopMessage::VotePressed { id, vote_up }),
                                ),
                            };
                        }
                    }
                }
                Err(err) => {
                    if app.workshop.auth_modal_open {
                        app.workshop.auth_error = Some(err);
                    } else {
                        app.set_notice(NoticeLevel::Error, err);
                    }
                }
            }
            Task::none()
        }
        WorkshopMessage::LogoutPressed => {
            app.workshop.pending_after_auth = None;
            Task::perform(workshop_service::auth_logout(), |result| {
                Message::Workshop(WorkshopMessage::AuthUpdated(result))
            })
        }
        WorkshopMessage::StartAssetsSync => {
            if app.workshop.backend_mode == BackendMode::SteamClient {
                app.set_notice(NoticeLevel::Info, app.language.text(Text::SteamClientManaged));
                return Task::none();
            }
            if matches!(
                app.workshop.auth_state,
                AuthState::LoggedIn {
                    owns_wallpaper_engine: false,
                    ..
                }
            ) {
                app.set_notice(
                    NoticeLevel::Warning,
                    app.language.text(Text::SteamAuthNoLicense),
                );
                return Task::none();
            }
            Task::perform(workshop_service::sync_assets(), |result| {
                Message::Workshop(WorkshopMessage::AssetsSyncUpdated(result))
            })
        }
        WorkshopMessage::CancelAssetsSync => {
            Task::perform(workshop_service::cancel_assets_sync(), |result| {
                Message::Workshop(WorkshopMessage::AssetsSyncUpdated(result))
            })
        }
        WorkshopMessage::AssetsSyncUpdated(result) => {
            match result {
                Ok(state) => {
                    app.workshop.assets_sync = state;
                }
                Err(err) => {
                    if err.starts_with("auth_required:") {
                        app.workshop.pending_after_auth = Some(PendingSteamAction::SyncAssets);
                        return open_auth_modal(app);
                    }
                    app.set_notice(NoticeLevel::Error, err);
                }
            }
            Task::none()
        }
    }
}

fn open_auth_modal(app: &mut App) -> Task<Message> {
    app.workshop.auth_modal_open = true;
    app.workshop.auth_use_credentials = false;
    app.workshop.auth_error = None;
    app.workshop.auth_busy = true;
    Task::perform(workshop_service::auth_start_qr(), |result| {
        Message::Workshop(WorkshopMessage::AuthUpdated(result))
    })
}

pub(crate) fn disconnect_helper_now() {
    workshop_service::disconnect();
}

fn maybe_disconnect_helper(app: &App) {
    if app.workshop.active_downloads.is_empty()
        && app.workshop.pending_actions.is_empty()
        && !app.workshop.assets_sync.running
        && !app.workshop.auth_modal_open
    {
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
    fn failed_subscribed_download_stops_polling_and_can_be_retried() {
        let mut app = make_test_app(Vec::new());
        app.main_view = MainView::Workshop;
        app.workshop.cache_path = None;
        app.workshop.active_downloads.insert(555);
        let mut item = sample_item(555);
        item.state.downloading = true;
        app.workshop.page_data = Some(WorkshopPage {
            page: 1, total_matching: 1, cached: false, items: vec![item],
        });
        let _ = update(&mut app, WorkshopMessage::StatesPolled(Ok(vec![ItemStateSnapshot {
            id: 555,
            state: ItemDownloadState { subscribed: true, ..Default::default() },
            install_folder: None,
            error: Some("CDN timeout".into()),
        }])));
        let state = app.workshop.page_data.as_ref().unwrap().items[0].state;
        assert!(state.subscribed);
        assert!(!state.is_busy());
        assert!(!app.workshop.active_downloads.contains(&555));
        assert!(app.notice.as_ref().unwrap().message.contains("CDN timeout"));
        let _ = update(&mut app, WorkshopMessage::ItemPressed(555, ItemAction::Download));
        assert!(app.workshop.pending_actions.contains(&555));
    }

    #[test]
    fn cancelled_download_stays_subscribed_even_after_late_poll() {
        let mut app = make_test_app(Vec::new());
        app.main_view = MainView::Workshop;
        app.workshop.cache_path = None;
        app.workshop.active_downloads.insert(42);
        app.workshop.cache.items.insert(42, sample_item(42));
        let mut snap = ItemStateSnapshot {
            id: 42,
            state: ItemDownloadState { subscribed: true, ..Default::default() },
            install_folder: None,
            error: None,
        };
        let _ = update(&mut app, WorkshopMessage::ActionCompleted {
            id: 42, action: ItemAction::Cancel, result: Ok(snap.clone()),
        });
        snap.state.downloading = true;
        let _ = update(&mut app, WorkshopMessage::StatesPolled(Ok(vec![snap])));
        assert!(app.workshop.cache.subscribed_ids.contains(&42));
        assert!(!app.workshop.cache.items[&42].state.is_busy());
        assert!(!app.workshop.active_downloads.contains(&42));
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
                error: None,
            }])),
        );
        assert!(!app.workshop.active_downloads.contains(&555));
        assert!(app.workshop.page_data.as_ref().unwrap().items[0].state.installed);

        let _ = update(
            &mut app,
            WorkshopMessage::VoteCompleted {
                id: 555,
                vote_up: true,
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
