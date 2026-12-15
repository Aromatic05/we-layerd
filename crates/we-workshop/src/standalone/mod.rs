pub mod auth;
pub mod credentials;
pub mod manifest_filter;
pub mod vdf_depots;

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{anyhow, bail, Context, Result};
use steam_depot_downloader_mod::{DepotDownloader, DownloadRequest, ProgressEvent};
use steam_vent::{Connection, ConnectionTrait, ServerList};
use steam_vent_proto_steam::{
    steammessages_clientserver_2::{
        CMsgClientGetDepotDecryptionKey, CMsgClientGetDepotDecryptionKeyResponse,
    },
    steammessages_clientserver_appinfo::{
        cmsg_client_picsproduct_info_request, CMsgClientPICSProductInfoRequest,
        CMsgClientPICSProductInfoResponse,
    },
    steammessages_clientserver_ucm::{
        CMsgClientUCMEnumerateUserSubscribedFilesWithUpdates,
        CMsgClientUCMEnumerateUserSubscribedFilesWithUpdatesResponse,
    },
    steammessages_contentsystem_steamclient::{
        CContentServerDirectory_GetManifestRequestCode_Request,
        CContentServerDirectory_GetManifestRequestCode_Response,
    },
    steammessages_publishedfile_steamclient::{
        CPublishedFile_GetDetails_Request, CPublishedFile_GetDetails_Response,
        CPublishedFile_QueryFiles_Request, CPublishedFile_QueryFiles_Response,
        CPublishedFile_Subscribe_Request, CPublishedFile_Unsubscribe_Request,
        CPublishedFile_Vote_Request, PublishedFileDetails,
    },
};
use tokio::{runtime::Runtime, task::JoinHandle};
use we_core::steam::{
    discover_wallpaper_engine_path, managed_wallpaper_engine_dir,
    managed_workshop_root, WALLPAPER_ENGINE_APP_ID,
};

use crate::protocol::{
    AssetsSyncState, AuthState, BackendMode, HelperStatus, ItemDownloadState, ItemStateSnapshot,
    ItemVote, WorkshopAgeFilter, WorkshopItem, WorkshopPage, WorkshopQuery, WorkshopSort, PAGE_SIZE,
};

use self::{
    auth::{
        spawn_credentials_login, CredentialsAuthTask, CredentialsLoginStatus, QrAuthSession,
        QrPollOutcome,
    },
    credentials::{
        clear_stored_session, load_stored_session, save_stored_session, StoredSteamSession,
    },
    manifest_filter::{filter_manifest_by_prefix, unpack_cdn_manifest},
    vdf_depots::parse_public_depot_manifests,
};

#[derive(Debug, Clone)]
struct CachedUgcMeta {
    hcontent_file: u64,
    file_url: String,
    file_size: u64,
    filename: String,
}

#[derive(Debug, Clone)]
struct ActiveDownload {
    state: ItemDownloadState,
    install_folder: Option<String>,
    error: Option<String>,
}

pub struct StandaloneWorkshopSession {
    runtime: Runtime,
    http: reqwest::Client,
    server_list: Option<ServerList>,
    anon_conn: Option<Connection>,
    auth_conn: Option<Connection>,
    auth_account: Option<String>,
    owns_wallpaper_engine: bool,
    depot_keys: HashMap<u32, [u8; 32]>,
    qr_auth: Option<QrAuthSession>,
    creds_auth: Option<CredentialsAuthTask>,
    assets_sync: Arc<Mutex<AssetsSyncState>>,
    assets_task: Option<JoinHandle<()>>,
    download_tasks: HashMap<u64, JoinHandle<()>>,
    downloads: Arc<Mutex<HashMap<u64, ActiveDownload>>>,
    subscribed_ids: HashSet<u64>,
    details_cache: HashMap<u64, CachedUgcMeta>,
    restored_from_keyring: bool,
}

impl StandaloneWorkshopSession {
    pub fn new() -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .context("failed to initialize tokio runtime for standalone workshop backend")?;
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(60))
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self {
            runtime,
            http,
            server_list: None,
            anon_conn: None,
            auth_conn: None,
            auth_account: None,
            owns_wallpaper_engine: false,
            depot_keys: HashMap::new(),
            qr_auth: None,
            creds_auth: None,
            assets_sync: Arc::new(Mutex::new(AssetsSyncState::default())),
            assets_task: None,
            download_tasks: HashMap::new(),
            downloads: Arc::new(Mutex::new(HashMap::new())),
            subscribed_ids: HashSet::new(),
            details_cache: HashMap::new(),
            restored_from_keyring: false,
        })
    }

    pub fn try_restore_saved_session(&mut self) {
        if self.restored_from_keyring || self.auth_conn.is_some() {
            return;
        }
        self.restored_from_keyring = true;
        let Some(stored) = load_stored_session() else {
            return;
        };
        if let Ok(conn) = self.connect_with_token(&stored.account_name, &stored.refresh_token) {
            self.finish_authenticated_login(stored.account_name, Some(stored.refresh_token), conn);
        }
    }

    pub fn status(&mut self) -> HelperStatus {
        self.try_restore_saved_session();
        let assets_path = discover_wallpaper_engine_path();
        let assets_sync = self
            .assets_sync
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        HelperStatus {
            steam_connected: true,
            library_path: Some("standalone (Steam CM/CDN)".to_string()),
            subscribed_count: self.subscribed_ids.len() as u32,
            backend_mode: BackendMode::Standalone,
            auth_state: self.current_auth_state(),
            assets_ready: assets_path.is_some(),
            assets_path: assets_path.map(|p| p.display().to_string()),
            assets_sync,
        }
    }

    pub fn current_auth_state(&self) -> AuthState {
        if let Some(account) = &self.auth_account {
            return AuthState::LoggedIn {
                account_name: account.clone(),
                owns_wallpaper_engine: self.owns_wallpaper_engine,
            };
        }
        if let Some(qr) = &self.qr_auth {
            return AuthState::PendingQr {
                challenge_url: qr.challenge_url.clone(),
                remote_interaction: qr.remote_interaction,
            };
        }
        if let Some(creds) = &self.creds_auth {
            if let Ok(st) = creds.status.lock() {
                match &*st {
                    CredentialsLoginStatus::NeedGuard {
                        prompt,
                        is_email,
                        waiting_device_confirmation,
                    } => {
                        return AuthState::NeedGuardCode {
                            prompt: prompt.clone(),
                            is_email: *is_email,
                            waiting_device_confirmation: *waiting_device_confirmation,
                        };
                    }
                    CredentialsLoginStatus::Connecting => {
                        return AuthState::NeedGuardCode {
                            prompt: "Signing in to Steam...".to_string(),
                            is_email: false,
                            waiting_device_confirmation: true,
                        };
                    }
                    CredentialsLoginStatus::Failed(_) => {}
                }
            }
        }
        AuthState::LoggedOut
    }

    pub fn auth_start_qr(&mut self) -> Result<AuthState> {
        self.auth_cancel();
        let http = self.http.clone();
        let qr = self.runtime.block_on(QrAuthSession::start(&http))?;
        let state = AuthState::PendingQr {
            challenge_url: qr.challenge_url.clone(),
            remote_interaction: qr.remote_interaction,
        };
        self.qr_auth = Some(qr);
        Ok(state)
    }

    pub fn auth_start_credentials(&mut self, username: String, password: String) -> Result<AuthState> {
        self.auth_cancel();
        let server_list = self.ensure_server_list()?;
        let task = spawn_credentials_login(&self.runtime, server_list, username, password);
        self.creds_auth = Some(task);
        Ok(self.current_auth_state())
    }

    pub fn auth_submit_guard_code(&mut self, code: String) -> Result<AuthState> {
        let Some(creds) = &self.creds_auth else {
            bail!("no pending credentials login");
        };
        let sender = creds
            .code_sender
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        let Some(tx) = sender else {
            bail!("Steam is not currently waiting for a guard code");
        };
        tx.send(code.trim().to_string()).map_err(|_| anyhow!("Steam Guard request expired"))?;
        Ok(self.current_auth_state())
    }

    pub fn auth_poll(&mut self) -> Result<AuthState> {
        if self.auth_conn.is_some() {
            return Ok(self.current_auth_state());
        }

        if let Some(mut qr) = self.qr_auth.take() {
            let http = self.http.clone();
            match self.runtime.block_on(qr.poll(&http))? {
                QrPollOutcome::Pending {
                    challenge_url,
                    remote_interaction,
                } => {
                    self.qr_auth = Some(qr);
                    return Ok(AuthState::PendingQr {
                        challenge_url,
                        remote_interaction,
                    });
                }
                QrPollOutcome::Completed {
                    account_name,
                    refresh_token,
                } => {
                    let conn = self.connect_with_token(&account_name, &refresh_token)?;
                    self.finish_authenticated_login(account_name, Some(refresh_token), conn);
                    return Ok(self.current_auth_state());
                }
            }
        }

        if let Some(creds) = self.creds_auth.take() {
            if creds.join_handle.is_finished() {
                let account_name = creds.account_name.clone();
                let res = self
                    .runtime
                    .block_on(creds.join_handle)
                    .map_err(|err| anyhow!("login task panicked: {err}"))?;
                match res {
                    Ok(conn) => {
                        let token = conn.access_token().map(ToOwned::to_owned);
                        self.finish_authenticated_login(account_name, token, conn);
                        return Ok(self.current_auth_state());
                    }
                    Err(err) => {
                        bail!("{err}");
                    }
                }
            } else {
                let st = creds.status.lock().ok().map(|s| s.clone());
                self.creds_auth = Some(creds);
                if let Some(CredentialsLoginStatus::Failed(err)) = st {
                    self.creds_auth = None;
                    bail!("{err}");
                }
                return Ok(self.current_auth_state());
            }
        }

        Ok(AuthState::LoggedOut)
    }

    pub fn auth_cancel(&mut self) -> AuthState {
        self.qr_auth = None;
        if let Some(creds) = self.creds_auth.take() {
            creds.join_handle.abort();
        }
        self.current_auth_state()
    }

    pub fn auth_logout(&mut self) -> Result<AuthState> {
        clear_stored_session().context("Failed to remove saved Steam session")?;
        self.auth_cancel();
        self.auth_conn = None;
        self.auth_account = None;
        self.owns_wallpaper_engine = false;
        self.depot_keys.clear();
        self.subscribed_ids.clear();
        self.restored_from_keyring = true;
        Ok(AuthState::LoggedOut)
    }

    pub fn search(&mut self, query: &WorkshopQuery) -> Result<WorkshopPage> {
        self.try_restore_saved_session();
        if query.sort == WorkshopSort::Subscribed {
            let ids = self.subscribed_ids()?;
            let items = self.query_details(&ids)?;
            return Ok(crate::steam_api::SteamUgcSession::subscribed_page(query, items));
        }

        let conn = self.ensure_browse_connection()?;
        let mut required_tags = query.required_tags.clone();
        if let Some(tag) = query.type_filter.steam_tag() {
            if !required_tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                required_tags.push(tag.to_string());
            }
        }
        let mut excluded_tags = query.excluded_tags.clone();
        match query.age_filter {
            WorkshopAgeFilter::Everyone => {
                for tag in ["Questionable", "Mature"] {
                    if !excluded_tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                        excluded_tags.push(tag.to_string());
                    }
                }
            }
            WorkshopAgeFilter::IncludeQuestionable => {
                if !excluded_tags.iter().any(|t| t.eq_ignore_ascii_case("Mature")) {
                    excluded_tags.push("Mature".to_string());
                }
            }
            WorkshopAgeFilter::All => {}
        }

        let search_text = query.search_text.trim();
        let query_type = if !search_text.is_empty() {
            12u32 // k_PublishedFileQueryType_RankedByTextSearch
        } else {
            match query.sort {
                WorkshopSort::Trend => 3,    // RankedByTrend
                WorkshopSort::Popular => 9,  // RankedByTotalUniqueSubscriptions
                WorkshopSort::Recent => 1,   // RankedByPublicationDate
                WorkshopSort::TopRated => 0, // RankedByVote
                WorkshopSort::Subscribed => 9,
            }
        };

        let page = query.page.max(1);
        let req = CPublishedFile_QueryFiles_Request {
            query_type: Some(query_type),
            page: Some(page),
            numperpage: Some(PAGE_SIZE as u32),
            appid: Some(WALLPAPER_ENGINE_APP_ID),
            requiredtags: required_tags,
            excludedtags: excluded_tags,
            match_all_tags: Some(true),
            search_text: (!search_text.is_empty()).then(|| search_text.to_string()),
            days: (query.sort == WorkshopSort::Trend && search_text.is_empty()).then_some(7),
            return_vote_data: Some(true),
            return_tags: Some(true),
            return_short_description: Some(true),
            return_details: Some(true),
            strip_description_bbcode: Some(true),
            ..Default::default()
        };

        let resp: CPublishedFile_QueryFiles_Response = self
            .runtime
            .block_on(conn.service_method(req))
            .map_err(|err| anyhow!("Steam Workshop query failed: {err}"))?;

        let total_matching = resp.total();
        let items = resp
            .publishedfiledetails
            .iter()
            .filter_map(|d| self.convert_details(d))
            .collect();

        Ok(WorkshopPage {
            page,
            total_matching,
            cached: false,
            items,
        })
    }

    pub fn query_details(&mut self, ids: &[u64]) -> Result<Vec<WorkshopItem>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.ensure_browse_connection()?;
        let mut items = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(PAGE_SIZE) {
            let req = CPublishedFile_GetDetails_Request {
                publishedfileids: chunk.to_vec(),
                includetags: Some(true),
                includemetadata: Some(true),
                includevotes: Some(true),
                short_description: Some(true),
                ..Default::default()
            };
            let resp: CPublishedFile_GetDetails_Response = self.runtime
                .block_on(conn.service_method(req))
                .map_err(|err| anyhow!("Steam Workshop details query failed: {err}"))?;
            items.extend(resp.publishedfiledetails.iter().filter_map(|d| self.convert_details(d)));
        }
        Ok(items)
    }

    pub fn subscribed_ids(&mut self) -> Result<Vec<u64>> {
        self.try_restore_saved_session();
        let Some(conn) = self.auth_conn.clone() else {
            return Ok(self.subscribed_ids.iter().copied().collect());
        };
        let ids = collect_subscriptions(|req| {
            self.runtime.block_on(conn.job(req)).context("failed to fetch subscribed items")
        })?;
        self.subscribed_ids = ids.iter().copied().collect();
        Ok(ids)
    }

    pub fn subscribe(&mut self, id: u64) -> Result<ItemStateSnapshot, (String, String)> {
        self.try_restore_saved_session();
        let conn = self.require_auth_connection()?;
        let req = CPublishedFile_Subscribe_Request {
            publishedfileid: Some(id),
            appid: Some(WALLPAPER_ENGINE_APP_ID as i32),
            list_type: Some(1),
            ..Default::default()
        };
        self.runtime.block_on(conn.service_method(req))
            .map_err(|err| ("subscribe_failed".into(), err.to_string()))?;
        self.subscribed_ids.insert(id);
        Ok(self.item_state_snapshot(id))
    }

    pub fn unsubscribe(&mut self, id: u64) -> Result<ItemStateSnapshot, (String, String)> {
        self.try_restore_saved_session();
        let conn = self.require_auth_connection()?;
        let req = CPublishedFile_Unsubscribe_Request {
            publishedfileid: Some(id),
            appid: Some(WALLPAPER_ENGINE_APP_ID as i32),
            list_type: Some(1),
            ..Default::default()
        };
        self.runtime.block_on(conn.service_method(req))
            .map_err(|err| ("unsubscribe_failed".into(), err.to_string()))?;
        self.subscribed_ids.remove(&id);
        self.cancel_download(id);
        Ok(self.item_state_snapshot(id))
    }

    pub fn set_vote(&mut self, id: u64, vote_up: bool) -> Result<ItemVote, (String, String)> {
        self.try_restore_saved_session();
        let conn = self.require_auth_connection()?;
        let req = CPublishedFile_Vote_Request {
            publishedfileid: Some(id),
            vote_up: Some(vote_up),
            ..Default::default()
        };
        self.runtime
            .block_on(conn.service_method(req))
            .map_err(|err| ("vote_failed".to_string(), err.to_string()))?;
        Ok(if vote_up {
            ItemVote::Up
        } else {
            ItemVote::Down
        })
    }

    pub fn sync_assets(&mut self) -> Result<AssetsSyncState, (String, String)> {
        self.try_restore_saved_session();
        if let Ok(st) = self.assets_sync.lock() {
            if st.running {
                return Ok(st.clone());
            }
        }
        let conn = self.require_auth_connection()?;
        if !self.owns_wallpaper_engine {
            return Err((
                "license_required".to_string(),
                "This Steam account does not own Wallpaper Engine (AppID 431960).".to_string(),
            ));
        }

        let out_dir = managed_wallpaper_engine_dir()
            .ok_or_else(|| {
                (
                    "path_error".to_string(),
                    "Cannot determine managed Wallpaper Engine directory".to_string(),
                )
            })?;

        let state_arc = self.assets_sync.clone();
        {
            let mut st = state_arc.lock().expect("assets_sync lock");
            *st = AssetsSyncState {
                running: true,
                stage: "Fetching Wallpaper Engine depot metadata...".to_string(),
                files_completed: 0,
                files_total: 0,
                bytes_downloaded: 0,
                bytes_total: 0,
                install_dir: Some(out_dir.display().to_string()),
                error: None,
            };
        }

        let http = self.http.clone();
        let initial_state = state_arc.lock().expect("assets_sync lock").clone();
        self.assets_task = Some(self.runtime.spawn(async move {
            let result = run_assets_sync(conn, http, &out_dir, state_arc.clone()).await;
            if let Ok(mut st) = state_arc.lock() {
                st.running = false;
                match result {
                    Ok(()) => {
                        st.stage = "Completed".to_string();
                        st.error = None;
                        st.install_dir = Some(out_dir.display().to_string());
                    }
                    Err(err) => {
                        st.stage = "Failed".to_string();
                        st.error = Some(err.to_string());
                    }
                }
            }
        }));

        Ok(initial_state)
    }

    pub fn cancel_assets_sync(&mut self) -> AssetsSyncState {
        if let Some(task) = self.assets_task.take() {
            task.abort();
            let _ = self.runtime.block_on(task);
        }
        if let Ok(mut st) = self.assets_sync.lock() {
            if st.running {
                st.running = false;
                st.stage = "Cancelled".to_string();
                st.error = None;
            }
            return st.clone();
        }
        AssetsSyncState::default()
    }

    pub fn download(&mut self, id: u64) -> Result<ItemStateSnapshot, (String, String)> {
        self.try_restore_saved_session();
        if let Ok(map) = self.downloads.lock() {
            if let Some(active) = map.get(&id) {
                if active.state.downloading {
                    return Ok(ItemStateSnapshot {
                        id,
                        state: active.state,
                        install_folder: active.install_folder.clone(),
                        error: None,
                    });
                }
            }
        }

        let conn = self.require_auth_connection()?;
        if !self.owns_wallpaper_engine {
            return Err(("license_required".into(), "Wallpaper Engine license required".into()));
        }
        let meta = match self.details_cache.get(&id).cloned() {
            Some(m) => m,
            None => {
                self.query_details(&[id]).map_err(|err| ("details_failed".into(), err.to_string()))?;
                self.details_cache.get(&id).cloned().ok_or_else(|| {
                    (
                        "item_not_found".to_string(),
                        format!("Could not fetch Workshop details for item {id}"),
                    )
                })?
            }
        };

        let workshop_root = managed_workshop_root()
            .ok_or_else(|| {
                (
                    "path_error".to_string(),
                    "Cannot determine local Workshop directory".to_string(),
                )
            })?;
        let item_dir = workshop_root.join(id.to_string());

        let depot_key = if meta.hcontent_file != 0 {
            Some(self.fetch_depot_key_sync(&conn, WALLPAPER_ENGINE_APP_ID)
                .map_err(|err| ("depot_key_failed".into(), err.to_string()))?)
        } else if !meta.file_url.is_empty() {
            None
        } else {
            return Err(("no_download_source".into(), format!("No download source for item {id}")));
        };
        let staging = staging_dir(&workshop_root)
            .map_err(|err| ("path_error".into(), err.to_string()))?;
        let previous = self.find_installed_item_dir(id);
        let downloads_arc = self.downloads.clone();
        let subscribed = self.subscribed_ids.contains(&id);
        {
            let mut map = downloads_arc.lock().expect("downloads lock");
            map.insert(
                id,
                ActiveDownload {
                    state: ItemDownloadState {
                        subscribed,
                        installed: previous.is_some(),
                        needs_update: false,
                        downloading: true,
                        download_pending: true,
                        bytes_downloaded: 0,
                        bytes_total: meta.file_size,
                    },
                    install_folder: previous.map(|p| p.display().to_string()),
                    error: None,
                },
            );
        }

        let initial = self.item_state_snapshot(id);
        let http = self.http.clone();
        self.download_tasks.retain(|_, task| !task.is_finished());
        let task = self.runtime.spawn(async move {
            let content = staging.path().join("content");
            let result = async {
                if let Some(key) = depot_key {
                    run_ugc_depot_download(conn, http, id, meta.hcontent_file, key,
                        content.clone(), downloads_arc.clone()).await?;
                } else {
                    run_ugc_direct_download(http, id, &meta.file_url, &meta.filename,
                        content.clone(), downloads_arc.clone()).await?;
                }
                we_core::wallpaper::scan_workshop_wallpaper_dir(&content)?
                    .context("Downloaded wallpaper is missing project.json")?;
                publish_directory(staging, &content, &item_dir)
            }.await;
            finalize_download(&downloads_arc, id, item_dir, result);
        });
        self.download_tasks.insert(id, task);
        Ok(initial)
    }

    pub fn cancel_download(&mut self, id: u64) -> ItemStateSnapshot {
        if let Some(task) = self.download_tasks.remove(&id) {
            task.abort();
            let _ = self.runtime.block_on(task);
        }
        if let Ok(mut map) = self.downloads.lock() {
            if let Some(active) = map.get_mut(&id) {
                active.state.downloading = false;
                active.state.download_pending = false;
            }
        }
        self.item_state_snapshot(id)
    }

    pub fn delete_local(&mut self, id: u64) -> Result<ItemStateSnapshot, (String, String)> {
        self.cancel_download(id);
        if let Some(folder) = managed_workshop_root().map(|root| root.join(id.to_string())).filter(|p| p.is_dir()) {
            fs::remove_dir_all(&folder)
                .map_err(|err| ("delete_failed".to_string(), err.to_string()))?;
        }
        if let Ok(mut map) = self.downloads.lock() {
            map.remove(&id);
        }
        Ok(self.item_state_snapshot(id))
    }

    pub fn item_state_snapshot(&self, id: u64) -> ItemStateSnapshot {
        let subscribed = self.subscribed_ids.contains(&id);
        if let Ok(map) = self.downloads.lock() {
            if let Some(active) = map.get(&id) {
                let mut state = active.state;
                state.subscribed = subscribed;
                return ItemStateSnapshot {
                    id,
                    state,
                    install_folder: active.install_folder.clone(),
                    error: active.error.clone(),
                };
            }
        }
        let installed_dir = self.find_installed_item_dir(id);
        let installed = installed_dir.is_some();
        ItemStateSnapshot {
            id,
            state: ItemDownloadState {
                subscribed,
                installed,
                needs_update: false,
                downloading: false,
                download_pending: false,
                bytes_downloaded: 0,
                bytes_total: 0,
            },
            install_folder: installed_dir.map(|p| p.display().to_string()),
            error: None,
        }
    }

    fn find_installed_item_dir(&self, id: u64) -> Option<PathBuf> {
        for root in we_core::steam::discover_all_workshop_wallpaper_roots() {
            let dir = root.join(id.to_string());
            if dir.join("project.json").is_file() {
                return Some(dir);
            }
        }
        None
    }

    fn ensure_server_list(&mut self) -> Result<ServerList> {
        if let Some(list) = &self.server_list {
            return Ok(list.clone());
        }
        let list = self
            .runtime
            .block_on(ServerList::discover())
            .map_err(|err| anyhow!("failed to discover Steam CM servers: {err}"))?;
        self.server_list = Some(list.clone());
        Ok(list)
    }

    fn ensure_browse_connection(&mut self) -> Result<Connection> {
        if let Some(conn) = &self.auth_conn {
            return Ok(conn.clone());
        }
        if let Some(conn) = &self.anon_conn {
            return Ok(conn.clone());
        }
        let list = self.ensure_server_list()?;
        let conn = self
            .runtime
            .block_on(Connection::anonymous(&list))
            .map_err(|err| anyhow!("failed to connect anonymously to Steam: {err}"))?;
        self.anon_conn = Some(conn.clone());
        Ok(conn)
    }

    fn require_auth_connection(&mut self) -> Result<Connection, (String, String)> {
        self.auth_conn.clone().ok_or_else(|| {
            (
                "auth_required".to_string(),
                "Sign in to Steam to download Wallpaper Engine resources.".to_string(),
            )
        })
    }

    fn connect_with_token(&mut self, account_name: &str, refresh_token: &str) -> Result<Connection> {
        let list = self.ensure_server_list()?;
        let conn = self
            .runtime
            .block_on(Connection::access(&list, account_name, refresh_token))
            .map_err(|err| anyhow!("Steam session login failed: {err}"))?;
        Ok(conn)
    }

    fn finish_authenticated_login(
        &mut self,
        account_name: String,
        refresh_token: Option<String>,
        conn: Connection,
    ) {
        if let Some(token) = refresh_token {
            let _ = save_stored_session(&StoredSteamSession {
                account_name: account_name.clone(),
                refresh_token: token,
            });
        }
        // Verify ownership of Wallpaper Engine (431960) by requesting depot 431960 decryption key.
        let owns = match self.fetch_depot_key_sync(&conn, WALLPAPER_ENGINE_APP_ID) {
            Ok(_) => true,
            Err(_) => self.fetch_depot_key_sync(&conn, 431961).is_ok(),
        };
        self.owns_wallpaper_engine = owns;
        self.auth_account = Some(account_name);
        self.auth_conn = Some(conn);
        self.qr_auth = None;
        self.creds_auth = None;
        let _ = self.subscribed_ids();
    }

    fn fetch_depot_key_sync(&mut self, conn: &Connection, depot_id: u32) -> Result<[u8; 32]> {
        if let Some(key) = self.depot_keys.get(&depot_id) {
            return Ok(*key);
        }
        let key = self
            .runtime
            .block_on(fetch_depot_key(conn, WALLPAPER_ENGINE_APP_ID, depot_id))?;
        self.depot_keys.insert(depot_id, key);
        Ok(key)
    }

    fn convert_details(&mut self, details: &PublishedFileDetails) -> Option<WorkshopItem> {
        let id = details.publishedfileid();
        if id == 0 {
            return None;
        }
        let tags: Vec<String> = details
            .tags
            .iter()
            .filter_map(|t| t.tag.clone())
            .filter(|t| !t.is_empty())
            .collect();
        let wallpaper_type = WorkshopItem::infer_wallpaper_type(&tags)
            .as_str()
            .to_string();

        self.details_cache.insert(
            id,
            CachedUgcMeta {
                hcontent_file: details.hcontent_file(),
                file_url: details.file_url().to_string(),
                file_size: details.file_size(),
                filename: details.filename().to_string(),
            },
        );

        let snap = self.item_state_snapshot(id);
        let vote_data = details.vote_data.as_ref();
        let votes_up = vote_data.map(|v| v.votes_up()).unwrap_or(0);
        let votes_down = vote_data.map(|v| v.votes_down()).unwrap_or(0);
        let score = vote_data.map(|v| v.score()).unwrap_or(0.0);

        Some(WorkshopItem {
            id,
            title: details.title().to_string(),
            description: details
                .short_description
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| details.file_description().to_string()),
            owner_steam_id: details.creator(),
            preview_url: (!details.preview_url().is_empty())
                .then(|| details.preview_url().to_string()),
            tags,
            wallpaper_type,
            file_size: details.file_size(),
            votes_up,
            votes_down,
            score,
            created_at: details.time_created(),
            updated_at: details.time_updated(),
            state: snap.state,
            install_folder: snap.install_folder,
            user_vote: None,
        })
    }
}

fn collect_subscriptions(
    mut fetch: impl FnMut(CMsgClientUCMEnumerateUserSubscribedFilesWithUpdates)
        -> Result<CMsgClientUCMEnumerateUserSubscribedFilesWithUpdatesResponse>,
) -> Result<Vec<u64>> {
    let mut ids = Vec::new();
    let mut offset = 0;
    loop {
        let response = fetch(CMsgClientUCMEnumerateUserSubscribedFilesWithUpdates {
            app_id: Some(WALLPAPER_ENGINE_APP_ID),
            start_index: Some(offset),
            ..Default::default()
        })?;
        if response.eresult() != 1 {
            bail!("Steam subscription query failed: EResult={}", response.eresult());
        }
        let count = response.subscribed_files.len() as u32;
        ids.extend(response.subscribed_files.iter().map(|f| f.published_file_id()).filter(|id| *id != 0));
        offset += count;
        if offset >= response.total_results() {
            return Ok(ids);
        }
        if count == 0 {
            bail!("Steam returned an incomplete subscription list");
        }
    }
}

async fn fetch_depot_key(conn: &Connection, app_id: u32, depot_id: u32) -> Result<[u8; 32]> {
    let req = CMsgClientGetDepotDecryptionKey {
        depot_id: Some(depot_id),
        app_id: Some(app_id),
        ..Default::default()
    };
    let resp: CMsgClientGetDepotDecryptionKeyResponse = conn
        .job(req)
        .await
        .map_err(|err| anyhow!("failed to request depot decryption key: {err}"))?;
    let eresult = resp.eresult();
    if eresult != 1 {
        bail!("Steam denied depot {depot_id} decryption key (EResult={eresult})");
    }
    let key_bytes = resp.depot_encryption_key();
    let key: [u8; 32] = key_bytes
        .try_into()
        .map_err(|_| anyhow!("invalid depot key length {}", key_bytes.len()))?;
    Ok(key)
}

async fn fetch_manifest_request_code(
    conn: &Connection,
    app_id: u32,
    depot_id: u32,
    manifest_id: u64,
    branch: Option<&str>,
) -> Result<u64> {
    let req = CContentServerDirectory_GetManifestRequestCode_Request {
        app_id: Some(app_id),
        depot_id: Some(depot_id),
        manifest_id: Some(manifest_id),
        app_branch: branch.map(ToOwned::to_owned),
        ..Default::default()
    };
    let resp: CContentServerDirectory_GetManifestRequestCode_Response = conn
        .service_method(req)
        .await
        .map_err(|err| anyhow!("failed to request manifest code: {err}"))?;
    let code = resp.manifest_request_code();
    if code == 0 {
        bail!("Steam returned empty manifest request code for depot {depot_id}");
    }
    Ok(code)
}

async fn fetch_raw_manifest_from_cdn(
    http: &reqwest::Client,
    downloader: &DepotDownloader,
    depot_id: u32,
    manifest_id: u64,
    request_code: u64,
) -> Result<Vec<u8>> {
    let servers = downloader
        .cdn_servers()
        .await
        .map_err(|err| anyhow!("failed to load Steam CDN server list: {err}"))?;
    if servers.is_empty() {
        bail!("Steam returned an empty CDN server list");
    }

    let mut last_err = None;
    for server in servers.iter().take(6) {
        let scheme = if server.https { "https" } else { "http" };
        let url = format!(
            "{scheme}://{}/depot/{depot_id}/manifest/{manifest_id}/5/{request_code}",
            server.host
        );
        match http.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => {
                let bytes = resp.bytes().await.context("failed to read manifest body")?;
                return unpack_cdn_manifest(&bytes);
            }
            Ok(resp) => {
                last_err = Some(anyhow!("CDN {} returned HTTP {}", server.host, resp.status()));
            }
            Err(err) => {
                last_err = Some(anyhow!("CDN {} request failed: {err}", server.host));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("failed to fetch manifest from Steam CDN")))
}

fn staging_dir(parent: &Path) -> Result<tempfile::TempDir> {
    fs::create_dir_all(parent)?;
    Ok(tempfile::Builder::new().prefix(".download-").tempdir_in(parent)?)
}

fn publish_directory(staging: tempfile::TempDir, source: &Path, target: &Path) -> Result<()> {
    if !source.is_dir() {
        bail!("Download missing {}", source.display());
    }
    let backup = staging.path().join("previous");
    let replacing = target.try_exists()?;
    if replacing {
        fs::rename(target, &backup)?;
    }
    if let Err(err) = fs::rename(source, target) {
        if replacing && fs::rename(&backup, target).is_err() {
            let _ = staging.keep();
            bail!("{err}; previous files retained at {}", backup.display());
        }
        return Err(err.into());
    }
    Ok(())
}

async fn run_assets_sync(
    conn: Connection,
    http: reqwest::Client,
    out_dir: &Path,
    state: Arc<Mutex<AssetsSyncState>>,
) -> Result<()> {
    let pics_req = CMsgClientPICSProductInfoRequest {
        apps: vec![cmsg_client_picsproduct_info_request::AppInfo {
            appid: Some(WALLPAPER_ENGINE_APP_ID),
            only_public_obsolete: Some(true),
            ..Default::default()
        }],
        meta_data_only: Some(false),
        single_response: Some(true),
        ..Default::default()
    };
    let pics_resp: CMsgClientPICSProductInfoResponse = conn
        .job(pics_req)
        .await
        .map_err(|err| anyhow!("PICS product info request failed: {err}"))?;
    let buffer = pics_resp
        .apps
        .first()
        .and_then(|a| a.buffer.as_deref())
        .ok_or_else(|| anyhow!("PICS response missing appinfo buffer for 431960"))?;
    let vdf = String::from_utf8_lossy(buffer);
    let mut depots = parse_public_depot_manifests(&vdf);
    if depots.is_empty() {
        bail!("No public depots found in PICS metadata for Wallpaper Engine (431960)");
    }
    // Prefer depot 431961 first (Wallpaper Engine main Windows content depot).
    depots.sort_by_key(|d| if d.depot_id == 431961 { 0 } else { 1 });

    let downloader = DepotDownloader::new().map_err(|err| anyhow!("{err}"))?;
    let mut matched: Option<(Vec<u8>, [u8; 32], usize)> = None;
    let mut depot_errors: Vec<String> = Vec::new();

    for depot in depots {
        let key = match fetch_depot_key(&conn, WALLPAPER_ENGINE_APP_ID, depot.depot_id).await {
            Ok(k) => k,
            Err(err) => {
                depot_errors.push(format!("depot {}: key failed: {err}", depot.depot_id));
                continue;
            }
        };
        let req_code = match fetch_manifest_request_code(
            &conn,
            WALLPAPER_ENGINE_APP_ID,
            depot.depot_id,
            depot.manifest_gid,
            Some("public"),
        )
        .await
        {
            Ok(c) => c,
            Err(err) => {
                depot_errors.push(format!("depot {}: manifest code failed: {err}", depot.depot_id));
                continue;
            }
        };
        let raw_manifest = match fetch_raw_manifest_from_cdn(
            &http,
            &downloader,
            depot.depot_id,
            depot.manifest_gid,
            req_code,
        )
        .await
        {
            Ok(m) => m,
            Err(err) => {
                depot_errors.push(format!("depot {}: cdn manifest failed: {err}", depot.depot_id));
                continue;
            }
        };
        match filter_manifest_by_prefix(&raw_manifest, &key, "assets/") {
            Ok(Some((filtered, file_count))) => {
                matched = Some((filtered, key, file_count));
                break;
            }
            Ok(None) => {
                depot_errors.push(format!("depot {}: no assets/ entries", depot.depot_id));
            }
            Err(err) => {
                depot_errors.push(format!("depot {}: manifest filter failed: {err}", depot.depot_id));
            }
        }
    }

    let (filtered_manifest, depot_key, file_count) = matched.ok_or_else(|| {
        anyhow!(
            "Could not locate assets/ in Wallpaper Engine depots ({})",
            depot_errors.join("; ")
        )
    })?;

    if let Ok(mut st) = state.lock() {
        st.stage = format!("Downloading assets/ ({file_count} files)...");
        st.files_total = file_count;
    }

    let staging = staging_dir(out_dir)?;
    let request = DownloadRequest::builder()
        .app_id(WALLPAPER_ENGINE_APP_ID)
        .depots([(filtered_manifest, hex::encode(depot_key))])
        .output_dir(staging.path())
        .max_downloads(8)
        .build()
        .map_err(|err| anyhow!("{err}"))?;

    let mut handle = downloader.download(request);

    let mut files_done = 0usize;
    while let Some(event) = handle.events().recv().await {
        if let Ok(mut st) = state.lock() {
            match event {
                ProgressEvent::DepotStarted {
                    files_total,
                    bytes_total,
                    ..
                } => {
                    st.files_total = files_total;
                    st.bytes_total = bytes_total;
                    st.stage = "Downloading shared assets...".to_string();
                }
                ProgressEvent::ChunkCompleted {
                    total_uncompressed, ..
                } => {
                    st.bytes_downloaded = total_uncompressed;
                }
                ProgressEvent::FileCompleted {
                    depot_bytes_completed,
                    depot_bytes_total,
                    ..
                } => {
                    files_done += 1;
                    st.files_completed = files_done;
                    st.bytes_downloaded = depot_bytes_completed;
                    st.bytes_total = depot_bytes_total;
                }
                ProgressEvent::DepotFailed { error, .. } => {
                    st.error = Some(error);
                }
                _ => {}
            }
        }
    }

    let report = handle.join().await.map_err(|err| anyhow!("{err}"))?;
    if let Some(failed) = report.depots.iter().find_map(|d| d.error.clone()) {
        bail!("{failed}");
    }
    let assets = staging.path().join("assets");
    publish_directory(staging, &assets, &out_dir.join("assets"))
}

async fn run_ugc_depot_download(
    conn: Connection,
    http: reqwest::Client,
    item_id: u64,
    manifest_id: u64,
    depot_key: [u8; 32],
    item_dir: PathBuf,
    downloads: Arc<Mutex<HashMap<u64, ActiveDownload>>>,
) -> Result<()> {
    let downloader = DepotDownloader::new().map_err(|err| anyhow!("{err}"))?;
    let req_code = fetch_manifest_request_code(
        &conn,
        WALLPAPER_ENGINE_APP_ID,
        WALLPAPER_ENGINE_APP_ID,
        manifest_id,
        None,
    )
    .await?;
    let raw_manifest = fetch_raw_manifest_from_cdn(
        &http,
        &downloader,
        WALLPAPER_ENGINE_APP_ID,
        manifest_id,
        req_code,
    )
    .await?;

    fs::create_dir_all(&item_dir).context("failed to create workshop item directory")?;
    let request = DownloadRequest::builder()
        .app_id(WALLPAPER_ENGINE_APP_ID)
        .depots([(raw_manifest, hex::encode(depot_key))])
        .output_dir(&item_dir)
        .max_downloads(8)
        .build()
        .map_err(|err| anyhow!("{err}"))?;

    let mut handle = downloader.download(request);

    while let Some(event) = handle.events().recv().await {
        if let Ok(mut map) = downloads.lock() {
            if let Some(entry) = map.get_mut(&item_id) {
                match event {
                    ProgressEvent::DepotStarted { bytes_total, .. } => {
                        entry.state.download_pending = false;
                        entry.state.bytes_total = bytes_total;
                    }
                    ProgressEvent::ChunkCompleted {
                        total_uncompressed, ..
                    } => {
                        entry.state.download_pending = false;
                        entry.state.bytes_downloaded = total_uncompressed;
                    }
                    ProgressEvent::FileCompleted {
                        depot_bytes_completed,
                        depot_bytes_total,
                        ..
                    } => {
                        entry.state.bytes_downloaded = depot_bytes_completed;
                        entry.state.bytes_total = depot_bytes_total;
                    }
                    _ => {}
                }
            }
        }
    }

    let report = handle.join().await.map_err(|err| anyhow!("{err}"))?;
    if let Some(failed) = report.depots.iter().find_map(|d| d.error.clone()) {
        bail!("{failed}");
    }
    Ok(())
}

const MAX_LEGACY_UGC_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
const MAX_LEGACY_UGC_ZIP_ENTRIES: usize = 10_000;
const MAX_LEGACY_UGC_ZIP_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_LEGACY_UGC_ZIP_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;

fn validate_legacy_ugc_url(file_url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(file_url)
        .with_context(|| format!("invalid legacy UGC download URL: {file_url}"))?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        bail!("refusing non-HTTPS legacy UGC download URL");
    }
    Ok(())
}

fn has_windows_drive_prefix(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn extract_ugc_zip_safely(
    bytes: &[u8],
    item_dir: &Path,
    max_entries: usize,
    max_file_bytes: u64,
    max_total_bytes: u64,
) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .context("failed to open legacy UGC ZIP archive")?;
    if archive.len() > max_entries {
        bail!("legacy UGC ZIP archive exceeds maximum entry count ({max_entries})");
    }

    let mut total_extracted = 0u64;
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        let entry_name = file.name().context("invalid legacy UGC ZIP entry name")?.into_owned();
        if file.is_symlink()
            || file.unix_mode().is_some_and(|mode| (mode & 0o170000) == 0o120000)
        {
            bail!("legacy UGC ZIP archive contains disallowed symlink entry: {entry_name}");
        }
        if has_windows_drive_prefix(&entry_name) {
            bail!("legacy UGC ZIP archive contains unsafe path: {entry_name}");
        }
        let Some(enclosed) = file.enclosed_name() else {
            bail!("legacy UGC ZIP archive contains unsafe path: {entry_name}");
        };
        if !enclosed.components().all(|c| matches!(c, Component::Normal(_))) {
            bail!("legacy UGC ZIP archive contains non-normal path component: {entry_name}");
        }

        let dest = item_dir.join(enclosed);
        if file.is_dir() {
            fs::create_dir_all(&dest)?;
        } else {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let remaining_total = max_total_bytes.saturating_sub(total_extracted);
            let allowed = max_file_bytes.min(remaining_total);
            let mut out = fs::File::create(&dest)?;
            let copied = std::io::copy(&mut file.take(allowed.saturating_add(1)), &mut out)?;
            if copied > allowed {
                drop(out);
                let _ = fs::remove_file(&dest);
                bail!("legacy UGC ZIP archive exceeded maximum extraction size limit");
            }
            total_extracted = total_extracted.saturating_add(copied);
        }
    }
    Ok(())
}

async fn run_ugc_direct_download(
    http: reqwest::Client,
    item_id: u64,
    file_url: &str,
    filename: &str,
    item_dir: PathBuf,
    downloads: Arc<Mutex<HashMap<u64, ActiveDownload>>>,
) -> Result<()> {
    validate_legacy_ugc_url(file_url)?;

    let mut resp = http
        .get(file_url)
        .send()
        .await
        .context("failed to download legacy UGC file")?;
    if !resp.status().is_success() {
        bail!("legacy UGC download failed with HTTP {}", resp.status());
    }
    let total = resp.content_length().unwrap_or(0);
    if total > MAX_LEGACY_UGC_DOWNLOAD_BYTES {
        bail!(
            "legacy UGC file exceeds maximum download size ({MAX_LEGACY_UGC_DOWNLOAD_BYTES} bytes)"
        );
    }
    if let Ok(mut map) = downloads.lock() {
        if let Some(entry) = map.get_mut(&item_id) {
            entry.state.download_pending = false;
            if total > 0 {
                entry.state.bytes_total = total;
            }
        }
    }

    let mut bytes = Vec::with_capacity((total as usize).min(1024 * 1024));
    while let Some(chunk) = resp.chunk().await.context("failed to read legacy UGC response")? {
        if (bytes.len() as u64).saturating_add(chunk.len() as u64) > MAX_LEGACY_UGC_DOWNLOAD_BYTES {
            bail!(
                "legacy UGC file exceeded maximum download size ({MAX_LEGACY_UGC_DOWNLOAD_BYTES} bytes)"
            );
        }
        bytes.extend_from_slice(&chunk);
        if let Ok(mut map) = downloads.lock() {
            if let Some(entry) = map.get_mut(&item_id) {
                entry.state.bytes_downloaded = bytes.len() as u64;
            }
        }
    }

    fs::create_dir_all(&item_dir).context("failed to create workshop item directory")?;
    if bytes.len() >= 4 && &bytes[..2] == b"PK" {
        tokio::task::spawn_blocking(move || {
            extract_ugc_zip_safely(
                &bytes,
                &item_dir,
                MAX_LEGACY_UGC_ZIP_ENTRIES,
                MAX_LEGACY_UGC_ZIP_FILE_BYTES,
                MAX_LEGACY_UGC_ZIP_TOTAL_BYTES,
            )
        })
        .await
        .context("legacy UGC extraction task panicked")??;
    } else {
        let fallback_name = Path::new(filename)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty() && *n != "." && *n != "..")
            .unwrap_or("content.bin");
        fs::write(item_dir.join(fallback_name), &bytes)?;
    }
    Ok(())
}

fn finalize_download(
    downloads: &Arc<Mutex<HashMap<u64, ActiveDownload>>>,
    item_id: u64,
    item_dir: PathBuf,
    result: Result<()>,
) {
    if let Ok(mut map) = downloads.lock() {
        if let Some(entry) = map.get_mut(&item_id) {
            entry.state.downloading = false;
            entry.state.download_pending = false;
            entry.error = result.err().map(|err| err.to_string());
            if entry.error.is_none() {
                entry.state.installed = true;
                if entry.state.bytes_total > 0 {
                    entry.state.bytes_downloaded = entry.state.bytes_total;
                }
                entry.install_folder = Some(item_dir.display().to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use steam_vent_proto_steam::steammessages_clientserver_ucm::cmsg_client_ucmenumerate_user_subscribed_files_with_updates_response::PublishedFileId;

    #[test]
    fn subscriptions_follow_server_offsets_and_reject_incomplete_pages() {
        let mut offsets = Vec::new();
        let ids = collect_subscriptions(|req| {
            assert_eq!(req.app_id(), WALLPAPER_ENGINE_APP_ID);
            let start = req.start_index();
            offsets.push(start);
            Ok(CMsgClientUCMEnumerateUserSubscribedFilesWithUpdatesResponse {
                eresult: Some(1),
                total_results: Some(101),
                subscribed_files: (start..(start + 100).min(101)).map(|index| PublishedFileId {
                    published_file_id: Some(u64::from(index) + 1),
                    ..Default::default()
                }).collect(),
                ..Default::default()
            })
        }).unwrap();
        assert_eq!(offsets, [0, 100]);
        assert_eq!(ids, (1..=101).collect::<Vec<_>>());
        let err = collect_subscriptions(|_| Ok(CMsgClientUCMEnumerateUserSubscribedFilesWithUpdatesResponse {
            eresult: Some(1), total_results: Some(1), ..Default::default()
        })).unwrap_err();
        assert!(err.to_string().contains("incomplete"));
    }

    #[test]
    fn logged_out_requests_do_not_mutate_subscription_or_start_download() {
        let mut session = StandaloneWorkshopSession::new().unwrap();
        session.restored_from_keyring = true;
        session.subscribed_ids.insert(5);
        assert_eq!(session.unsubscribe(5).unwrap_err().0, "auth_required");
        assert!(session.subscribed_ids.contains(&5));
        assert_eq!(session.download(5).unwrap_err().0, "auth_required");
        assert!(session.downloads.lock().unwrap().is_empty());
    }

    #[test]
    fn cancelled_asset_transfer_cannot_publish_over_retry() {
        let mut session = StandaloneWorkshopSession::new().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("assets");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("old"), b"old").unwrap();
        let pending = staging_dir(temp.path()).unwrap();
        let pending_path = pending.path().to_owned();
        fs::create_dir(pending.path().join("assets")).unwrap();
        session.assets_sync.lock().unwrap().running = true;
        session.assets_task = Some(session.runtime.spawn(async move {
            std::future::pending::<()>().await;
            drop(pending);
        }));
        assert!(!session.cancel_assets_sync().running);
        assert!(!pending_path.exists());
        assert!(target.join("old").is_file());

        let retry = staging_dir(temp.path()).unwrap();
        let source = retry.path().join("assets");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("new"), b"new").unwrap();
        publish_directory(retry, &source, &target).unwrap();
        assert!(target.join("new").is_file());
        assert!(!target.join("old").exists());
    }

    #[test]
    fn legacy_ugc_url_and_zip_extraction_reject_unsafe_inputs() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        assert!(validate_legacy_ugc_url("https://steamusercontent.com/ugc/123").is_ok());
        assert!(validate_legacy_ugc_url("http://steamusercontent.com/ugc/123").is_err());
        assert!(validate_legacy_ugc_url("file:///etc/passwd").is_err());

        let make_zip = |entries: Vec<(&str, &[u8], Option<u32>)>| -> Vec<u8> {
            let mut buf = Cursor::new(Vec::new());
            {
                let mut writer = zip::ZipWriter::new(&mut buf);
                for (name, data, mode) in entries {
                    let mut opts = SimpleFileOptions::default();
                    if let Some(m) = mode {
                        opts = opts.unix_permissions(m);
                    }
                    writer.start_file(name, opts).unwrap();
                    writer.write_all(data).unwrap();
                }
                writer.finish().unwrap();
            }
            buf.into_inner()
        };

        let temp = tempfile::tempdir().unwrap();
        let ok_zip = make_zip(vec![("project.json", b"{}", None), ("sub/a.txt", b"hi", None)]);
        extract_ugc_zip_safely(&ok_zip, temp.path(), 10, 1024, 2048).unwrap();
        assert_eq!(fs::read(temp.path().join("sub/a.txt")).unwrap(), b"hi");

        let traversal_zip = make_zip(vec![("../escape.txt", b"bad", None)]);
        assert!(extract_ugc_zip_safely(&traversal_zip, temp.path(), 10, 1024, 2048).is_err());

        let symlink_zip = {
            let mut buf = Cursor::new(Vec::new());
            {
                let mut writer = zip::ZipWriter::new(&mut buf);
                writer
                    .add_symlink("link.txt", "/etc/passwd", SimpleFileOptions::default())
                    .unwrap();
                writer.finish().unwrap();
            }
            buf.into_inner()
        };
        assert!(extract_ugc_zip_safely(&symlink_zip, temp.path(), 10, 1024, 2048).is_err());

        let bomb_zip = make_zip(vec![("big.bin", &[b'X'; 512], None)]);
        assert!(extract_ugc_zip_safely(&bomb_zip, temp.path(), 10, 256, 2048).is_err());
        assert!(extract_ugc_zip_safely(&bomb_zip, temp.path(), 10, 1024, 256).is_err());
        assert!(extract_ugc_zip_safely(&ok_zip, temp.path(), 1, 1024, 2048).is_err());
    }
}
