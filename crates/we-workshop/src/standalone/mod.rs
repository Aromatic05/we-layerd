pub mod auth;
pub mod credentials;
pub mod manifest_filter;
pub mod vdf_depots;

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Cursor,
    path::{Path, PathBuf},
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
    steammessages_contentsystem_steamclient::{
        CContentServerDirectory_GetManifestRequestCode_Request,
        CContentServerDirectory_GetManifestRequestCode_Response,
    },
    steammessages_publishedfile_steamclient::{
        CPublishedFile_GetDetails_Request, CPublishedFile_GetDetails_Response,
        CPublishedFile_GetUserFiles_Request, CPublishedFile_GetUserFiles_Response,
        CPublishedFile_QueryFiles_Request, CPublishedFile_QueryFiles_Response,
        CPublishedFile_Subscribe_Request, CPublishedFile_Unsubscribe_Request,
        CPublishedFile_Vote_Request, PublishedFileDetails,
    },
};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
use we_core::steam::{
    discover_wallpaper_engine_path, discover_workshop_wallpaper_root, managed_wallpaper_engine_dir,
    managed_workshop_root, WALLPAPER_ENGINE_APP_ID,
};

use crate::protocol::{
    AssetsSyncState, AuthState, BackendMode, HelperStatus, ItemDownloadState, ItemStateSnapshot,
    ItemVote, WorkshopAgeFilter, WorkshopItem, WorkshopPage, WorkshopQuery, WorkshopSort,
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
    cancel: Option<CancellationToken>,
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
    assets_cancel: Option<CancellationToken>,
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
            assets_cancel: None,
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
        let Some((tx, _)) = sender else {
            bail!("Steam is not currently waiting for a guard code");
        };
        let _ = tx.send(Some(code.trim().to_string()));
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
            if let Ok(mut guard) = creds.code_sender.lock() {
                if let Some((tx, _)) = guard.take() {
                    let _ = tx.send(None);
                }
            }
            creds.join_handle.abort();
        }
        self.current_auth_state()
    }

    pub fn auth_logout(&mut self) -> AuthState {
        self.auth_cancel();
        self.auth_conn = None;
        self.auth_account = None;
        self.owns_wallpaper_engine = false;
        self.depot_keys.clear();
        self.subscribed_ids.clear();
        clear_stored_session();
        AuthState::LoggedOut
    }

    pub fn search(&mut self, query: &WorkshopQuery) -> Result<WorkshopPage> {
        self.try_restore_saved_session();
        if query.sort == WorkshopSort::Subscribed {
            let ids = self.subscribed_ids()?;
            if ids.is_empty() {
                return Ok(WorkshopPage {
                    page: 1,
                    total_matching: 0,
                    cached: false,
                    items: Vec::new(),
                });
            }
            let items = self.query_details(&ids)?;
            let total = items.len() as u32;
            return Ok(WorkshopPage {
                page: 1,
                total_matching: total,
                cached: false,
                items,
            });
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
            numperpage: Some(30),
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
        let req = CPublishedFile_GetDetails_Request {
            publishedfileids: ids.to_vec(),
            includetags: Some(true),
            includemetadata: Some(true),
            includevotes: Some(true),
            short_description: Some(true),
            ..Default::default()
        };
        let resp: CPublishedFile_GetDetails_Response = self
            .runtime
            .block_on(conn.service_method(req))
            .map_err(|err| anyhow!("Steam Workshop details query failed: {err}"))?;
        Ok(resp
            .publishedfiledetails
            .iter()
            .filter_map(|d| self.convert_details(d))
            .collect())
    }

    pub fn subscribed_ids(&mut self) -> Result<Vec<u64>> {
        self.try_restore_saved_session();
        let Some(conn) = self.auth_conn.clone() else {
            return Ok(self.subscribed_ids.iter().copied().collect());
        };
        let steam_id = u64::from(conn.steam_id());
        let req = CPublishedFile_GetUserFiles_Request {
            steamid: Some(steam_id),
            appid: Some(WALLPAPER_ENGINE_APP_ID),
            page: Some(1),
            numperpage: Some(100),
            filetype: Some(0),
            ids_only: Some(true),
            ..Default::default()
        };
        let resp: CPublishedFile_GetUserFiles_Response = self
            .runtime
            .block_on(conn.service_method(req))
            .map_err(|err| anyhow!("failed to fetch subscribed items: {err}"))?;
        let ids: Vec<u64> = resp
            .publishedfiledetails
            .iter()
            .map(|d| d.publishedfileid())
            .filter(|&id| id != 0)
            .collect();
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
        let _ = self.runtime.block_on(conn.service_method(req));
        self.subscribed_ids.insert(id);
        // Also kick off download immediately in standalone mode (matches Steam client UX).
        self.download(id)
    }

    pub fn unsubscribe(&mut self, id: u64) -> Result<ItemStateSnapshot, (String, String)> {
        self.try_restore_saved_session();
        if let Some(conn) = self.auth_conn.clone() {
            let req = CPublishedFile_Unsubscribe_Request {
                publishedfileid: Some(id),
                appid: Some(WALLPAPER_ENGINE_APP_ID as i32),
                list_type: Some(1),
                ..Default::default()
            };
            let _ = self.runtime.block_on(conn.service_method(req));
        }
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

    pub fn sync_assets(&mut self, target_dir: Option<String>) -> Result<AssetsSyncState, (String, String)> {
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

        let out_dir = target_dir
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(managed_wallpaper_engine_dir)
            .ok_or_else(|| {
                (
                    "path_error".to_string(),
                    "Cannot determine managed Wallpaper Engine directory".to_string(),
                )
            })?;

        let cancel = CancellationToken::new();
        self.assets_cancel = Some(cancel.clone());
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
        self.runtime.spawn(async move {
            let result = run_assets_sync(conn, http, out_dir.clone(), state_arc.clone(), cancel).await;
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
        });

        Ok(initial_state)
    }

    pub fn cancel_assets_sync(&mut self) -> AssetsSyncState {
        if let Some(cancel) = self.assets_cancel.take() {
            cancel.cancel();
        }
        if let Ok(mut st) = self.assets_sync.lock() {
            if st.running {
                st.running = false;
                st.stage = "Cancelled".to_string();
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
                        state: active.state.clone(),
                        install_folder: active.install_folder.clone(),
                    });
                }
            }
        }

        let meta = match self.details_cache.get(&id).cloned() {
            Some(m) => m,
            None => {
                let _ = self.query_details(&[id]);
                self.details_cache.get(&id).cloned().ok_or_else(|| {
                    (
                        "item_not_found".to_string(),
                        format!("Could not fetch Workshop details for item {id}"),
                    )
                })?
            }
        };

        let workshop_root = managed_workshop_root()
            .or_else(discover_workshop_wallpaper_root)
            .ok_or_else(|| {
                (
                    "path_error".to_string(),
                    "Cannot determine local Workshop directory".to_string(),
                )
            })?;
        let item_dir = workshop_root.join(id.to_string());

        let cancel = CancellationToken::new();
        let downloads_arc = self.downloads.clone();
        let subscribed = self.subscribed_ids.contains(&id);
        {
            let mut map = downloads_arc.lock().expect("downloads lock");
            map.insert(
                id,
                ActiveDownload {
                    state: ItemDownloadState {
                        subscribed,
                        installed: false,
                        needs_update: false,
                        downloading: true,
                        download_pending: true,
                        bytes_downloaded: 0,
                        bytes_total: meta.file_size,
                    },
                    install_folder: Some(item_dir.display().to_string()),
                    cancel: Some(cancel.clone()),
                },
            );
        }

        if meta.hcontent_file != 0 {
            let conn = self.require_auth_connection()?;
            if !self.owns_wallpaper_engine {
                if let Ok(mut map) = downloads_arc.lock() {
                    map.remove(&id);
                }
                return Err((
                    "license_required".to_string(),
                    "This Steam account does not own Wallpaper Engine (AppID 431960).".to_string(),
                ));
            }
            let depot_key = self
                .fetch_depot_key_sync(&conn, WALLPAPER_ENGINE_APP_ID)
                .map_err(|err| {
                    if let Ok(mut map) = downloads_arc.lock() {
                        map.remove(&id);
                    }
                    ("depot_key_failed".to_string(), err.to_string())
                })?;
            let http = self.http.clone();
            let hcontent = meta.hcontent_file;
            self.runtime.spawn(async move {
                let res = run_ugc_depot_download(
                    conn,
                    http,
                    id,
                    hcontent,
                    depot_key,
                    item_dir.clone(),
                    downloads_arc.clone(),
                    cancel,
                )
                .await;
                finalize_download(&downloads_arc, id, item_dir, res);
            });
        } else if !meta.file_url.is_empty() {
            let http = self.http.clone();
            let file_url = meta.file_url.clone();
            let filename = meta.filename.clone();
            self.runtime.spawn(async move {
                let res = run_ugc_direct_download(
                    http,
                    id,
                    &file_url,
                    &filename,
                    item_dir.clone(),
                    downloads_arc.clone(),
                    cancel,
                )
                .await;
                finalize_download(&downloads_arc, id, item_dir, res);
            });
        } else {
            if let Ok(mut map) = downloads_arc.lock() {
                map.remove(&id);
            }
            return Err((
                "no_download_source".to_string(),
                format!("Workshop item {id} has neither a depot manifest nor a direct download URL"),
            ));
        }

        Ok(self.item_state_snapshot(id))
    }

    pub fn cancel_download(&mut self, id: u64) -> ItemStateSnapshot {
        if let Ok(mut map) = self.downloads.lock() {
            if let Some(active) = map.get_mut(&id) {
                if let Some(cancel) = active.cancel.take() {
                    cancel.cancel();
                }
                active.state.downloading = false;
                active.state.download_pending = false;
            }
        }
        self.item_state_snapshot(id)
    }

    pub fn delete_local(&mut self, id: u64) -> Result<ItemStateSnapshot, (String, String)> {
        self.cancel_download(id);
        if let Some(folder) = self.find_installed_item_dir(id) {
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
                let mut state = active.state.clone();
                state.subscribed = subscribed;
                return ItemStateSnapshot {
                    id,
                    state,
                    install_folder: active.install_folder.clone(),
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
        }
    }

    fn find_installed_item_dir(&self, id: u64) -> Option<PathBuf> {
        for root in we_core::steam::discover_all_workshop_wallpaper_roots() {
            let dir = root.join(id.to_string());
            if dir.join("project.json").is_file() {
                return Some(dir);
            }
        }
        if let Some(managed) = managed_workshop_root() {
            let dir = managed.join(id.to_string());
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

async fn run_assets_sync(
    conn: Connection,
    http: reqwest::Client,
    out_dir: PathBuf,
    state: Arc<Mutex<AssetsSyncState>>,
    cancel: CancellationToken,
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
        if cancel.is_cancelled() {
            bail!("Cancelled");
        }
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

    fs::create_dir_all(&out_dir).context("failed to create managed Wallpaper Engine directory")?;
    let request = DownloadRequest::builder()
        .app_id(WALLPAPER_ENGINE_APP_ID)
        .depots([(filtered_manifest, hex::encode(depot_key))])
        .output_dir(&out_dir)
        .max_downloads(8)
        .build()
        .map_err(|err| anyhow!("{err}"))?;

    let mut handle = downloader.download(request);
    let cancel_watch = cancel.clone();
    let dl_cancel = handle.cancellation_token();
    tokio::spawn(async move {
        cancel_watch.cancelled().await;
        dl_cancel.cancel();
    });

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
    if !out_dir.join("assets").is_dir() {
        bail!("Download finished but assets/ directory was not created");
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_ugc_depot_download(
    conn: Connection,
    http: reqwest::Client,
    item_id: u64,
    manifest_id: u64,
    depot_key: [u8; 32],
    item_dir: PathBuf,
    downloads: Arc<Mutex<HashMap<u64, ActiveDownload>>>,
    cancel: CancellationToken,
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
    let cancel_watch = cancel.clone();
    let dl_cancel = handle.cancellation_token();
    tokio::spawn(async move {
        cancel_watch.cancelled().await;
        dl_cancel.cancel();
    });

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

async fn run_ugc_direct_download(
    http: reqwest::Client,
    item_id: u64,
    file_url: &str,
    filename: &str,
    item_dir: PathBuf,
    downloads: Arc<Mutex<HashMap<u64, ActiveDownload>>>,
    cancel: CancellationToken,
) -> Result<()> {
    let resp = http
        .get(file_url)
        .send()
        .await
        .context("failed to download legacy UGC file")?;
    if !resp.status().is_success() {
        bail!("legacy UGC download failed with HTTP {}", resp.status());
    }
    let total = resp.content_length().unwrap_or(0);
    if let Ok(mut map) = downloads.lock() {
        if let Some(entry) = map.get_mut(&item_id) {
            entry.state.download_pending = false;
            if total > 0 {
                entry.state.bytes_total = total;
            }
        }
    }

    let bytes = tokio::select! {
        _ = cancel.cancelled() => bail!("Cancelled"),
        res = resp.bytes() => res.context("failed to read legacy UGC response")?,
    };
    if let Ok(mut map) = downloads.lock() {
        if let Some(entry) = map.get_mut(&item_id) {
            entry.state.bytes_downloaded = bytes.len() as u64;
        }
    }

    fs::create_dir_all(&item_dir).context("failed to create workshop item directory")?;
    if bytes.len() >= 4 && &bytes[..2] == b"PK" {
        let mut archive = zip::ZipArchive::new(Cursor::new(&bytes))
            .context("failed to open legacy UGC ZIP archive")?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            let Some(enclosed) = file.enclosed_name() else {
                continue;
            };
            let dest = item_dir.join(enclosed);
            if file.is_dir() {
                fs::create_dir_all(&dest)?;
            } else {
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut out = fs::File::create(&dest)?;
                std::io::copy(&mut file, &mut out)?;
            }
        }
    } else {
        let fallback_name = Path::new(filename)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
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
            entry.cancel = None;
            if result.is_ok() {
                entry.state.installed = true;
                if entry.state.bytes_total > 0 {
                    entry.state.bytes_downloaded = entry.state.bytes_total;
                }
                entry.install_folder = Some(item_dir.display().to_string());
            }
        }
    }
}
