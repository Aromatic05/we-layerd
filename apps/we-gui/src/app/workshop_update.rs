use iced::Task;
use std::{future::Future, path::PathBuf};
use we_workshop::protocol::{AuthState, BackendMode, ItemStateSnapshot, WorkshopPage, WorkshopSort};

use crate::{
    domain::{
        i18n::Text,
        runtime_status::NoticeLevel,
        ui_state::MainView,
        workshop::{ItemAction, PendingSteamAction, WorkshopDialog, WorkshopMessage},
    },
    services::workshop as workshop_service,
};

use super::{
    update::{refresh_filtered_entries, select_wallpaper},
    App, Message,
};

pub(crate) fn update(app: &mut App, message: WorkshopMessage) -> Task<Message> {
    match message {
        WorkshopMessage::Open => {
            app.main_view = MainView::Workshop;
            let status_task = update(app, WorkshopMessage::RefreshStatus);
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
        WorkshopMessage::ShowDownloads => {
            app.workshop.dialog = Some(WorkshopDialog::Downloads);
            Task::none()
        }
        WorkshopMessage::DismissDialog => {
            if app.workshop.dialog.take() == Some(WorkshopDialog::Assets) {
                app.workshop.apply_after_assets = None;
            }
            Task::none()
        }
        WorkshopMessage::ConfirmDelete(id) => {
            if app.workshop.can_delete(id) {
                app.workshop.dialog = Some(WorkshopDialog::Delete(id));
            }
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
            if sort == WorkshopSort::Subscribed && app.workshop.backend_mode == BackendMode::Standalone
                && !matches!(app.workshop.auth_state, AuthState::LoggedIn { .. }) {
                app.workshop.pending_after_auth = Some(PendingSteamAction::BrowseSubscribed);
                return open_auth_modal(app);
            }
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
            if action == ItemAction::DeleteLocal {
                if app.workshop.dialog != Some(WorkshopDialog::Delete(id)) || !app.workshop.can_delete(id) {
                    return Task::none();
                }
                app.workshop.dialog = None;
            }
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
                    if action == ItemAction::DeleteLocal {
                        app.workshop.completed_downloads.remove(&id);
                        app.workshop.download_errors.remove(&id);
                        return super::update::update(app, Message::RefreshLibrary);
                    }
                    if matches!(action, ItemAction::Subscribe | ItemAction::Download | ItemAction::Cancel) {
                        app.workshop.download_errors.remove(&id);
                    }
                    if snap.state.is_busy() {
                        app.workshop.completed_downloads.remove(&id);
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
                    if action == ItemAction::Download {
                        app.workshop.download_errors.insert(id, err.clone());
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
                    for &id in &active {
                        app.workshop.download_errors.insert(id, err.clone());
                    }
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
                    app.workshop.download_errors.insert(snap.id, err.clone());
                    let label = app
                        .workshop
                        .cache
                        .items
                        .get(&snap.id)
                        .map(|item| item.title.clone())
                        .unwrap_or_else(|| snap.id.to_string());
                    app.set_notice(NoticeLevel::Error, format!("{label}: {err}"));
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
            let apply = app.workshop.apply_after_scan == Some(id);
            if apply {
                app.workshop.apply_after_scan = None;
            }
            let entry = match result {
                Ok(Some(entry)) if entry.id == id.to_string() => entry,
                other => {
                    let error = other.err().unwrap_or_else(|| app.language.text(Text::ScanFailedItem).into());
                    app.workshop.download_errors.insert(id, error.clone());
                    app.set_notice(NoticeLevel::Error, error);
                    return Task::none();
                }
            };
            if let Some(existing) = app.entries.iter_mut().find(|e| e.id == entry.id) {
                *existing = entry;
            } else {
                app.entries.push(entry);
                app.entries.sort_by(|a, b| a.id.cmp(&b.id));
            }
            refresh_filtered_entries(app);
            app.workshop.download_errors.remove(&id);
            app.workshop.completed_downloads.insert(id);
            if apply {
                return update(app, WorkshopMessage::ApplyDownloaded(id));
            }
            app.set_notice(NoticeLevel::Info, app.language.text(Text::WorkshopDownloadedNotice));
            Task::none()
        }
        WorkshopMessage::ApplyDownloaded(id) => {
            app.workshop.dialog = None;
            app.workshop.apply_after_scan = None;
            let id_str = id.to_string();
            if let Some(index) = app.entries.iter().position(|entry| entry.id == id_str) {
                select_wallpaper(app, index, false);
                return super::update::update(app, Message::PlayPressed);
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
            app.workshop.apply_after_scan = Some(id);
            scan_single_wallpaper(app, id, install_folder)
        }
        WorkshopMessage::OpenInSteam(id) => {
            workshop_service::open_in_steam(id);
            Task::none()
        }
        WorkshopMessage::RefreshStatus => {
            let generation = app.workshop.auth_generation;
            Task::perform(workshop_service::status(), move |result| {
                Message::Workshop(WorkshopMessage::StatusLoaded(generation, result))
            })
        }
        WorkshopMessage::StatusLoaded(generation, result) => {
            let status = match result {
                Ok(status) => status,
                Err(err) => {
                    if app.workshop.assets_sync.running {
                        app.workshop.assets_sync.running = false;
                        app.workshop.assets_sync.error = Some(err.clone());
                        app.workshop.apply_after_assets = None;
                        app.set_notice(NoticeLevel::Error, err);
                    }
                    return Task::none();
                }
            };
            let was_syncing = app.workshop.assets_sync.running;
            app.workshop.steam_connected = status.steam_connected;
            app.workshop.backend_mode = status.backend_mode;
            if !app.workshop.auth_modal_open && !app.workshop.auth_busy && generation == app.workshop.auth_generation {
                app.workshop.auth_state = status.auth_state;
            }
            if app.workshop.assets_busy || (!was_syncing && !status.assets_sync.running) {
                return Task::none();
            }
            app.workshop.assets_sync = status.assets_sync;
            if was_syncing && !app.workshop.assets_sync.running {
                if let Some(err) = &app.workshop.assets_sync.error {
                    app.workshop.apply_after_assets = None;
                    app.set_notice(NoticeLevel::Error, err.clone());
                } else if status.assets_ready && app.workshop.assets_sync.stage == "Completed" {
                    app.set_notice(
                        NoticeLevel::Info,
                        app.language.text(Text::AssetsSyncComplete),
                    );
                    if let Some(path) = status.assets_path {
                        return super::update::update(app, Message::AssetsPathPicked(Some(PathBuf::from(path))));
                    }
                }
            }
            Task::none()
        }
        WorkshopMessage::OpenAuthModal => open_auth_modal(app),
        WorkshopMessage::CloseAuthModal => {
            app.workshop.auth_modal_open = false;
            if app.workshop.pending_after_auth == Some(PendingSteamAction::SyncAssets) {
                app.workshop.apply_after_assets = None;
            }
            app.workshop.pending_after_auth = None;
            reset_auth_form(app);
            auth_request(app, workshop_service::auth_cancel())
        }
        WorkshopMessage::ToggleAuthMode => {
            app.workshop.auth_use_credentials = !app.workshop.auth_use_credentials;
            reset_auth_form(app);
            if !app.workshop.auth_use_credentials {
                return auth_request(app, workshop_service::auth_start_qr());
            }
            Task::batch([
                auth_request(app, workshop_service::auth_cancel()),
                iced::widget::operation::focus("steam.username"),
            ])
        }
        WorkshopMessage::RefreshQr => {
            if app.workshop.auth_busy || !app.workshop.auth_modal_open { return Task::none(); }
            reset_auth_form(app);
            auth_request(app, workshop_service::auth_start_qr())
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
            if app.workshop.auth_busy || !app.workshop.auth_modal_open || !app.workshop.auth_use_credentials
                || !matches!(app.workshop.auth_state, AuthState::LoggedOut)
                || username.is_empty() || app.workshop.auth_password.is_empty() {
                return Task::none();
            }
            let password = std::mem::take(&mut app.workshop.auth_password);
            auth_request(app, workshop_service::auth_start_credentials(username, password))
        }
        WorkshopMessage::SubmitGuardCode => {
            let code = app.workshop.auth_guard_code.trim().to_string();
            if app.workshop.auth_busy || !app.workshop.auth_modal_open || code.is_empty()
                || !matches!(app.workshop.auth_state, AuthState::NeedGuardCode { waiting_device_confirmation: false, .. }) {
                return Task::none();
            }
            app.workshop.auth_guard_code.clear();
            auth_request(app, workshop_service::auth_submit_guard_code(code))
        }
        WorkshopMessage::PollAuth => {
            if !app.workshop.auth_modal_open || app.workshop.auth_busy || app.workshop.auth_polling
                || matches!(app.workshop.auth_state, AuthState::LoggedOut) {
                return Task::none();
            }
            app.workshop.auth_polling = true;
            let generation = app.workshop.auth_generation;
            Task::perform(workshop_service::auth_poll(), move |result| {
                Message::Workshop(WorkshopMessage::AuthUpdated(generation, result))
            })
        }
        WorkshopMessage::AuthUpdated(generation, result) => {
            if generation != app.workshop.auth_generation { return Task::none(); }
            let polling = std::mem::take(&mut app.workshop.auth_polling);
            app.workshop.auth_busy = false;
            match result {
                Ok(state) => {
                    app.workshop.auth_error = None;
                    if state == AuthState::LoggedOut && matches!(app.workshop.auth_state, AuthState::LoggedIn { .. }) {
                        app.workshop.auth_state = state;
                        app.workshop.cache.subscribed_ids.clear();
                        app.workshop.cache.votes.clear();
                        for item in app.workshop.cache.items.values_mut() {
                            item.state.subscribed = false;
                            item.user_vote = None;
                        }
                        app.workshop.persist_cache();
                        app.workshop.page_data = None;
                        app.workshop.auth_username.clear();
                        if app.workshop.query.sort == WorkshopSort::Subscribed {
                            app.workshop.query.sort = WorkshopSort::Trend;
                            app.workshop.query.page = 1;
                        }
                        if app.main_view == MainView::Workshop {
                            return start_search(app);
                        }
                        app.workshop.search_generation = app.workshop.search_generation.wrapping_add(1);
                        app.workshop.loading = false;
                        return Task::none();
                    }
                    if polling && state == AuthState::LoggedOut {
                        reset_auth_form(app);
                        app.workshop.auth_error = Some(app.language.text(Text::SteamAuthExpired).into());
                        return Task::none();
                    }
                    let focus_guard = matches!(state, AuthState::NeedGuardCode { waiting_device_confirmation: false, .. })
                        && !matches!(app.workshop.auth_state, AuthState::NeedGuardCode { waiting_device_confirmation: false, .. });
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
                    if focus_guard {
                        return iced::widget::operation::focus("steam.guard");
                    }
                    if logged_in {
                        app.workshop.auth_modal_open = false;
                        app.workshop.auth_password.clear();
                        app.workshop.auth_guard_code.clear();
                        app.workshop.qr_handle = None;
                        app.workshop.qr_url = None;
                        if !owns_we && app.workshop.pending_after_auth != Some(PendingSteamAction::BrowseSubscribed) {
                            app.workshop.pending_after_auth = None;
                            app.workshop.apply_after_assets = None;
                            app.set_notice(
                                NoticeLevel::Warning,
                                app.language.text(Text::SteamAuthNoLicense),
                            );
                            return Task::none();
                        }
                        if let Some(pending) = app.workshop.pending_after_auth.take() {
                            let next = match pending {
                                PendingSteamAction::BrowseSubscribed => WorkshopMessage::SortSelected(WorkshopSort::Subscribed),
                                PendingSteamAction::SyncAssets => WorkshopMessage::StartAssetsSync,
                                PendingSteamAction::Item(id, action) => WorkshopMessage::ItemPressed(id, action),
                                PendingSteamAction::VoteItem { id, vote_up } => WorkshopMessage::VotePressed { id, vote_up },
                            };
                            return update(app, next);
                        }
                    }
                }
                Err(err) => {
                    if app.workshop.auth_modal_open {
                        reset_auth_form(app);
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
            auth_request(app, workshop_service::auth_logout())
        }
        WorkshopMessage::StartAssetsSync => {
            if app.workshop.assets_busy || app.workshop.assets_sync.running { return Task::none(); }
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
            app.workshop.dialog = Some(WorkshopDialog::Downloads);
            app.workshop.assets_busy = true;
            Task::perform(workshop_service::sync_assets(), |result| {
                Message::Workshop(WorkshopMessage::AssetsSyncUpdated(result))
            })
        }
        WorkshopMessage::CancelAssetsSync => {
            if app.workshop.assets_busy { return Task::none(); }
            app.workshop.apply_after_assets = None;
            app.workshop.assets_busy = true;
            Task::perform(workshop_service::cancel_assets_sync(), |result| {
                Message::Workshop(WorkshopMessage::AssetsSyncUpdated(result))
            })
        }
        WorkshopMessage::AssetsSyncUpdated(result) => {
            app.workshop.assets_busy = false;
            match result {
                Ok(state) => {
                    app.workshop.assets_sync = state;
                }
                Err(err) => {
                    if err.starts_with("auth_required:") {
                        app.workshop.dialog = None;
                        app.workshop.pending_after_auth = Some(PendingSteamAction::SyncAssets);
                        return open_auth_modal(app);
                    }
                    app.workshop.apply_after_assets = None;
                    app.workshop.assets_sync.error = Some(err.clone());
                    app.set_notice(NoticeLevel::Error, err);
                }
            }
            Task::none()
        }
    }
}

fn open_auth_modal(app: &mut App) -> Task<Message> {
    if app.workshop.auth_modal_open { return Task::none(); }
    app.workshop.auth_modal_open = true;
    app.workshop.auth_use_credentials = false;
    reset_auth_form(app);
    Task::batch([
        auth_request(app, workshop_service::auth_start_qr()),
        iced::widget::operation::focus("steam.modal"),
    ])
}

fn reset_auth_form(app: &mut App) {
    app.workshop.auth_state = AuthState::LoggedOut;
    app.workshop.qr_handle = None;
    app.workshop.qr_url = None;
    app.workshop.auth_password.clear();
    app.workshop.auth_guard_code.clear();
}

fn auth_request(app: &mut App, request: impl Future<Output = Result<AuthState, String>> + Send + 'static) -> Task<Message> {
    app.workshop.auth_generation = app.workshop.auth_generation.wrapping_add(1);
    let generation = app.workshop.auth_generation;
    app.workshop.auth_polling = false;
    app.workshop.auth_error = None;
    app.workshop.auth_busy = true;
    Task::perform(request, move |result| {
        Message::Workshop(WorkshopMessage::AuthUpdated(generation, result))
    })
}

pub(crate) fn disconnect_helper_now() {
    workshop_service::disconnect();
}

pub(crate) fn maybe_disconnect_helper(app: &App) {
    if app.workshop.active_downloads.is_empty()
        && app.workshop.pending_actions.is_empty()
        && !app.workshop.assets_sync.running && !app.workshop.assets_busy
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
    Task::batch([
        iced::widget::operation::scroll_to("workshop.results", iced::widget::operation::AbsoluteOffset { x: 0.0, y: 0.0 }),
        Task::perform(workshop_service::search(query), move |result| {
            Message::Workshop(WorkshopMessage::SearchCompleted { generation, result })
        }),
    ])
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
            item.install_folder = snap.install_folder.clone();
        }
    }
    if let Some(cached) = app.workshop.cache.items.get_mut(&snap.id) {
        cached.state = snap.state;
        cached.install_folder = snap.install_folder.clone();
    }
}

fn schedule_preview_fetches(app: &mut App, page: &WorkshopPage) -> Task<Message> {
    let mut tasks = Vec::new();
    for item in &page.items {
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
    fn logout_invalidates_subscription_page_and_keeps_installed_files() {
        let mut app = make_test_app(Vec::new());
        app.workshop.cache_path = None;
        app.workshop.auth_state = AuthState::LoggedIn { account_name: "owner".into(), owns_wallpaper_engine: true };
        app.workshop.query.sort = WorkshopSort::Subscribed;
        let mut item = sample_item(5);
        item.state.installed = true;
        item.state.subscribed = true;
        item.user_vote = Some(ItemVote::Up);
        let page = WorkshopPage { page: 1, total_matching: 1, cached: false, items: vec![item] };
        let _ = update(&mut app, WorkshopMessage::SearchCompleted { generation: 0, result: Ok(page.clone()) });
        let _ = update(&mut app, WorkshopMessage::LogoutPressed);
        let generation = app.workshop.auth_generation;
        let _ = update(&mut app, WorkshopMessage::AuthUpdated(generation, Ok(AuthState::LoggedOut)));
        let _ = update(&mut app, WorkshopMessage::SearchCompleted { generation: 0, result: Ok(page) });
        assert_eq!(app.workshop.query.sort, WorkshopSort::Trend);
        assert!(app.workshop.page_data.is_none());
        assert!(app.workshop.cache.items[&5].state.installed);
        assert!(!app.workshop.cache.items[&5].state.subscribed);
        assert!(!app.workshop.cache.votes.contains_key(&5));
    }

    #[test]
    fn closing_auth_invalidates_the_inflight_qr_and_pending_subscription() {
        let mut app = make_test_app(Vec::new());
        let _ = update(&mut app, WorkshopMessage::SortSelected(WorkshopSort::Subscribed));
        assert!(app.workshop.auth_modal_open);
        let generation = app.workshop.auth_generation;
        let _ = update(&mut app, WorkshopMessage::AuthUpdated(generation, Ok(AuthState::PendingQr {
            challenge_url: "https://example.invalid/challenge".into(), remote_interaction: false,
        })));
        assert!(app.workshop.qr_handle.is_some());
        let _ = update(&mut app, WorkshopMessage::PollAuth);
        let _ = super::super::update::update(&mut app, Message::EscapePressed);
        let _ = update(&mut app, WorkshopMessage::AuthUpdated(generation, Ok(AuthState::LoggedIn {
            account_name: "old".into(), owns_wallpaper_engine: true,
        })));
        assert_eq!(app.workshop.auth_state, AuthState::LoggedOut);
        assert!(app.workshop.pending_after_auth.is_none());
        assert!(app.workshop.qr_handle.is_none());
        assert!(!app.workshop.auth_modal_open);
        assert!(!app.workshop.loading);
    }

    #[test]
    fn auth_required_restarts_the_original_download_once_authenticated() {
        let mut app = make_test_app(Vec::new());
        let _ = update(&mut app, WorkshopMessage::ActionCompleted {
            id: 53, action: ItemAction::Download, result: Err("auth_required:login".into()),
        });
        let generation = app.workshop.auth_generation;
        let _ = update(&mut app, WorkshopMessage::AuthUpdated(generation, Ok(AuthState::LoggedIn {
            account_name: "owner".into(), owns_wallpaper_engine: true,
        })));
        assert!(!app.workshop.auth_modal_open);
        assert!(app.workshop.pending_after_auth.is_none());
        assert!(app.workshop.pending_actions.contains(&53));
    }

    #[test]
    fn apply_scans_missing_scene_and_resumes_after_assets_are_configured() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = make_test_app(Vec::new());
        app.config_path = dir.path().join("config.toml");
        app.layerd_available = false;
        app.ui_settings.assets_path.clear();
        let _ = update(&mut app, WorkshopMessage::ApplyDownloaded(52));
        assert_eq!(app.workshop.apply_after_scan, Some(52));
        let _ = update(&mut app, WorkshopMessage::SingleEntryScanned {
            id: 52, result: Ok(Some(WallpaperEntry {
                id: "52".into(), title: "Scene".into(), ty: WallpaperType::Scene,
                project_json: dir.path().join("project.json"), preview: None, source_file: None,
            })),
        });
        assert_eq!(app.selected_id.as_deref(), Some("52"));
        assert_eq!(app.workshop.dialog, Some(WorkshopDialog::Assets));
        assert_eq!(app.workshop.apply_after_assets.as_deref(), Some("52"));
        assert!(app.runtime_shutdown);
        std::fs::create_dir(dir.path().join("assets")).unwrap();
        let _ = super::super::update::update(&mut app, Message::AssetsPathPicked(Some(dir.path().to_owned())));
        assert!(!app.runtime_shutdown);
        assert!(app.workshop.dialog.is_none());
        assert!(app.workshop.apply_after_assets.is_none());
        assert_eq!(app.launch_settings.assets_path, dir.path().display().to_string());
    }

    #[test]
    fn stop_during_asset_sync_prevents_delayed_playback() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = make_test_app(vec![WallpaperEntry {
            id: "88".into(), title: "Scene".into(), ty: WallpaperType::Scene,
            project_json: dir.path().join("project.json"), preview: None, source_file: None,
        }]);
        app.layerd_available = false;
        app.ui_settings.assets_path.clear();
        app.selected_id = Some("88".into());
        app.workshop.assets_sync.running = true;
        let _ = super::super::update::update(&mut app, Message::PlayPressed);
        assert_eq!(app.workshop.apply_after_assets.as_deref(), Some("88"));
        let _ = super::super::update::update(&mut app, Message::StopPressed);
        std::fs::create_dir(dir.path().join("assets")).unwrap();
        let _ = update(&mut app, WorkshopMessage::StatusLoaded(0, Ok(we_workshop::protocol::HelperStatus {
            assets_ready: true, assets_path: Some(dir.path().display().to_string()),
            assets_sync: we_workshop::protocol::AssetsSyncState { stage: "Completed".into(), ..Default::default() },
            ..Default::default()
        })));
        assert_eq!(app.launch_settings.assets_path, dir.path().display().to_string());
        assert!(app.runtime_shutdown);
    }

    #[test]
    fn delete_rechecks_install_path_after_confirmation() {
        let mut app = make_test_app(Vec::new());
        let mut item = sample_item(27);
        item.state.installed = true;
        item.install_folder = Some(we_core::steam::managed_workshop_root().unwrap().join("27").display().to_string());
        app.workshop.cache.items.insert(27, item);
        let _ = update(&mut app, WorkshopMessage::ItemPressed(27, ItemAction::DeleteLocal));
        assert!(!app.workshop.pending_actions.contains(&27));
        let _ = update(&mut app, WorkshopMessage::ConfirmDelete(27));
        assert_eq!(app.workshop.dialog, Some(WorkshopDialog::Delete(27)));
        app.workshop.cache.items.get_mut(&27).unwrap().install_folder = Some("/Steam/steamapps/workshop/content/431960/27".into());
        let _ = update(&mut app, WorkshopMessage::ItemPressed(27, ItemAction::DeleteLocal));
        assert!(!app.workshop.pending_actions.contains(&27));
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
        assert_eq!(app.workshop.download_errors[&555], "CDN timeout");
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
