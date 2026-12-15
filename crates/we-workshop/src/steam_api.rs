use std::{
    ffi::{c_char, c_void, CStr, CString},
    mem::{size_of, MaybeUninit},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context, Result};
use libloading::Library;
use we_core::steam::WALLPAPER_ENGINE_APP_ID;

use crate::protocol::{
    HelperStatus, ItemDownloadState, ItemStateSnapshot, ItemVote, WorkshopAgeFilter, WorkshopItem,
    WorkshopPage, WorkshopQuery, WorkshopSort,
};

const CALLBACK_STEAM_API_CALL_COMPLETED: i32 = 703;
const CALLBACK_REMOTE_STORAGE_SUBSCRIBE: i32 = 1313;
const CALLBACK_REMOTE_STORAGE_UNSUBSCRIBE: i32 = 1315;
const CALLBACK_STEAM_UGC_QUERY_COMPLETED: i32 = 3401;
const CALLBACK_SET_USER_ITEM_VOTE: i32 = 3408;
const CALLBACK_GET_USER_ITEM_VOTE: i32 = 3409;

const ERESULT_OK: i32 = 1;
const UGC_QUERY_HANDLE_INVALID: u64 = u64::MAX;
const STEAM_API_CALL_INVALID: u64 = 0;

// EUGCMatchingUGCType
const MATCHING_UGC_TYPE_ITEMS_READY_TO_USE: i32 = 2;

// EUGCQuery
const UGC_QUERY_RANKED_BY_VOTE: i32 = 0;
const UGC_QUERY_RANKED_BY_PUBLICATION_DATE: i32 = 1;
const UGC_QUERY_RANKED_BY_TREND: i32 = 3;
const UGC_QUERY_RANKED_BY_TEXT_SEARCH: i32 = 11;
const UGC_QUERY_RANKED_BY_TOTAL_UNIQUE_SUBSCRIPTIONS: i32 = 12;

// EItemState flags
const ITEM_STATE_SUBSCRIBED: u32 = 1 << 0;
const ITEM_STATE_INSTALLED: u32 = 1 << 2;
const ITEM_STATE_NEEDS_UPDATE: u32 = 1 << 3;
const ITEM_STATE_DOWNLOADING: u32 = 1 << 4;
const ITEM_STATE_DOWNLOAD_PENDING: u32 = 1 << 5;

const CCH_TITLE_MAX: usize = 129;
const CCH_DESC_MAX: usize = 8000;
const CCH_TAGS_MAX: usize = 1025;
const CCH_FILENAME_MAX: usize = 260;
const CCH_URL_MAX: usize = 256;

const DEFAULT_API_CALL_TIMEOUT: Duration = Duration::from_secs(15);

#[cfg_attr(target_os = "windows", repr(C, packed(8)))]
#[cfg_attr(not(target_os = "windows"), repr(C, packed(4)))]
#[derive(Copy, Clone)]
struct CallbackMsg {
    m_h_steam_user: i32,
    m_i_callback: i32,
    m_pub_param: *mut u8,
    m_cub_param: i32,
}

#[cfg_attr(target_os = "windows", repr(C, packed(8)))]
#[cfg_attr(not(target_os = "windows"), repr(C, packed(4)))]
#[derive(Copy, Clone)]
struct SteamApiCallCompleted {
    m_h_async_call: u64,
    m_i_callback: i32,
    m_cub_param: u32,
}

#[cfg_attr(target_os = "windows", repr(C, packed(8)))]
#[cfg_attr(not(target_os = "windows"), repr(C, packed(4)))]
#[derive(Copy, Clone)]
struct SteamUgcQueryCompleted {
    m_handle: u64,
    m_e_result: i32,
    m_un_num_results_returned: u32,
    m_un_total_matching_results: u32,
    m_b_cached_data: bool,
    m_rgch_next_cursor: [c_char; CCH_URL_MAX],
}

#[cfg_attr(target_os = "windows", repr(C, packed(8)))]
#[cfg_attr(not(target_os = "windows"), repr(C, packed(4)))]
#[derive(Copy, Clone)]
struct RemoteStorageSubscribeResult {
    m_e_result: i32,
    m_n_published_file_id: u64,
}

#[cfg_attr(target_os = "windows", repr(C, packed(8)))]
#[cfg_attr(not(target_os = "windows"), repr(C, packed(4)))]
#[derive(Copy, Clone)]
struct SetUserItemVoteResult {
    m_n_published_file_id: u64,
    m_e_result: i32,
    m_b_vote_up: bool,
}

#[cfg_attr(target_os = "windows", repr(C, packed(8)))]
#[cfg_attr(not(target_os = "windows"), repr(C, packed(4)))]
#[derive(Copy, Clone)]
struct GetUserItemVoteResult {
    m_n_published_file_id: u64,
    m_e_result: i32,
    m_b_voted_up: bool,
    m_b_voted_down: bool,
    m_b_vote_skipped: bool,
}

#[cfg_attr(target_os = "windows", repr(C, packed(8)))]
#[cfg_attr(not(target_os = "windows"), repr(C, packed(4)))]
#[derive(Copy, Clone)]
struct SteamUgcDetails {
    m_n_published_file_id: u64,
    m_e_result: i32,
    m_e_file_type: i32,
    m_n_creator_app_id: u32,
    m_n_consumer_app_id: u32,
    m_rgch_title: [c_char; CCH_TITLE_MAX],
    m_rgch_description: [c_char; CCH_DESC_MAX],
    m_ul_steam_id_owner: u64,
    m_rtime_created: u32,
    m_rtime_updated: u32,
    m_rtime_added_to_user_list: u32,
    m_e_visibility: i32,
    m_b_banned: bool,
    m_b_accepted_for_use: bool,
    m_b_tags_truncated: bool,
    m_rgch_tags: [c_char; CCH_TAGS_MAX],
    m_h_file: u64,
    m_h_preview_file: u64,
    m_pch_file_name: [c_char; CCH_FILENAME_MAX],
    m_n_file_size: i32,
    m_n_preview_file_size: i32,
    m_rgch_url: [c_char; CCH_URL_MAX],
    m_un_votes_up: u32,
    m_un_votes_down: u32,
    m_fl_score: f32,
    m_un_num_children: u32,
    m_ul_total_files_size: u64,
}

type FnInitFlat = unsafe extern "C" fn(*mut c_char) -> i32;
type FnInitSafe = unsafe extern "C" fn() -> bool;
type FnShutdown = unsafe extern "C" fn();
type FnGetHSteamPipe = unsafe extern "C" fn() -> i32;
type FnManualDispatchInit = unsafe extern "C" fn();
type FnManualDispatchRunFrame = unsafe extern "C" fn(i32);
type FnManualDispatchGetNextCallback = unsafe extern "C" fn(i32, *mut CallbackMsg) -> bool;
type FnManualDispatchFreeLastCallback = unsafe extern "C" fn(i32);
type FnManualDispatchGetApiCallResult =
    unsafe extern "C" fn(i32, u64, *mut c_void, i32, i32, *mut bool) -> bool;
type FnSteamUgcAccessor = unsafe extern "C" fn() -> *mut c_void;

type FnCreateQueryAllPage =
    unsafe extern "C" fn(*mut c_void, i32, i32, u32, u32, u32) -> u64;
type FnCreateQueryDetails = unsafe extern "C" fn(*mut c_void, *const u64, u32) -> u64;
type FnSetSearchText = unsafe extern "C" fn(*mut c_void, u64, *const c_char) -> bool;
type FnAddTag = unsafe extern "C" fn(*mut c_void, u64, *const c_char) -> bool;
type FnSetBoolQuery = unsafe extern "C" fn(*mut c_void, u64, bool) -> bool;
type FnSetAllowCached = unsafe extern "C" fn(*mut c_void, u64, u32) -> bool;
type FnSendQuery = unsafe extern "C" fn(*mut c_void, u64) -> u64;
type FnReleaseQuery = unsafe extern "C" fn(*mut c_void, u64) -> bool;
type FnGetQueryResult =
    unsafe extern "C" fn(*mut c_void, u64, u32, *mut SteamUgcDetails) -> bool;
type FnGetQueryPreviewUrl =
    unsafe extern "C" fn(*mut c_void, u64, u32, *mut c_char, u32) -> bool;
type FnGetNumSubscribed = unsafe extern "C" fn(*mut c_void) -> u32;
type FnGetSubscribedItems = unsafe extern "C" fn(*mut c_void, *mut u64, u32) -> u32;
type FnGetItemState = unsafe extern "C" fn(*mut c_void, u64) -> u32;
type FnGetItemDownloadInfo =
    unsafe extern "C" fn(*mut c_void, u64, *mut u64, *mut u64) -> bool;
type FnGetItemInstallInfo =
    unsafe extern "C" fn(*mut c_void, u64, *mut u64, *mut c_char, u32, *mut u32) -> bool;
type FnSubscribeItem = unsafe extern "C" fn(*mut c_void, u64) -> u64;
type FnDownloadItem = unsafe extern "C" fn(*mut c_void, u64, bool) -> bool;
type FnSetUserItemVote = unsafe extern "C" fn(*mut c_void, u64, bool) -> u64;
type FnGetUserItemVote = unsafe extern "C" fn(*mut c_void, u64) -> u64;

struct SteamApiTable {
    shutdown: FnShutdown,
    get_h_steam_pipe: FnGetHSteamPipe,
    md_init: FnManualDispatchInit,
    md_run_frame: FnManualDispatchRunFrame,
    md_get_next_callback: FnManualDispatchGetNextCallback,
    md_free_last_callback: FnManualDispatchFreeLastCallback,
    md_get_api_call_result: FnManualDispatchGetApiCallResult,
    create_query_all_page: FnCreateQueryAllPage,
    create_query_details: FnCreateQueryDetails,
    set_search_text: FnSetSearchText,
    add_required_tag: FnAddTag,
    add_excluded_tag: FnAddTag,
    set_match_any_tag: FnSetBoolQuery,
    set_return_long_description: FnSetBoolQuery,
    set_allow_cached_response: FnSetAllowCached,
    send_query: FnSendQuery,
    release_query: FnReleaseQuery,
    get_query_result: FnGetQueryResult,
    get_query_preview_url: FnGetQueryPreviewUrl,
    get_num_subscribed: FnGetNumSubscribed,
    get_subscribed_items: FnGetSubscribedItems,
    get_item_state: FnGetItemState,
    get_item_download_info: FnGetItemDownloadInfo,
    get_item_install_info: FnGetItemInstallInfo,
    subscribe_item: FnSubscribeItem,
    unsubscribe_item: FnSubscribeItem,
    download_item: FnDownloadItem,
    set_user_item_vote: FnSetUserItemVote,
    get_user_item_vote: FnGetUserItemVote,
}

pub struct SteamUgcSession {
    _lib: Library,
    api: SteamApiTable,
    pipe: i32,
    ugc: *mut c_void,
    library_path: PathBuf,
}

impl SteamUgcSession {
    pub fn is_compatible_library(library_path: &Path) -> bool {
        let Ok(lib) = (unsafe { Library::new(library_path) }) else {
            return false;
        };
        let has_init = unsafe { lib.get::<FnInitFlat>(b"SteamAPI_InitFlat\0") }.is_ok()
            || unsafe { lib.get::<FnInitSafe>(b"SteamAPI_InitSafe\0") }.is_ok();
        let has_md =
            unsafe { lib.get::<FnManualDispatchInit>(b"SteamAPI_ManualDispatch_Init\0") }.is_ok();
        let has_ugc = UGC_INTERFACE_SYMBOLS
            .iter()
            .any(|sym| unsafe { lib.get::<FnSteamUgcAccessor>(sym) }.is_ok());
        has_init && has_md && has_ugc
    }

    pub fn connect(library_path: &Path) -> Result<Self> {
        let lib = unsafe { Library::new(library_path) }
            .with_context(|| format!("failed to load {}", library_path.display()))?;

        unsafe {
            if let Ok(init_flat) = lib.get::<FnInitFlat>(b"SteamAPI_InitFlat\0") {
                let mut err_buf = [0 as c_char; 1024];
                let rc = init_flat(err_buf.as_mut_ptr());
                if rc != 0 {
                    let msg = c_char_buf_to_string(&err_buf);
                    bail!(
                        "SteamAPI_InitFlat failed (code {rc}): {}",
                        if msg.is_empty() {
                            "Steam client is not running or Wallpaper Engine (431960) is unavailable"
                        } else {
                            &msg
                        }
                    );
                }
            } else if let Ok(init_safe) = lib.get::<FnInitSafe>(b"SteamAPI_InitSafe\0") {
                if !init_safe() {
                    bail!("SteamAPI_InitSafe failed: Steam client is not running");
                }
            } else {
                bail!("libsteam_api.so exports neither SteamAPI_InitFlat nor SteamAPI_InitSafe");
            }
        }

        let ugc_ptr = resolve_ugc_interface(&lib)?;
        let api = load_table(&lib)?;
        let pipe = unsafe {
            (api.md_init)();
            (api.get_h_steam_pipe)()
        };
        if pipe == 0 {
            unsafe { (api.shutdown)() };
            bail!("SteamAPI_GetHSteamPipe returned 0");
        }

        Ok(Self {
            _lib: lib,
            api,
            pipe,
            ugc: ugc_ptr,
            library_path: library_path.to_path_buf(),
        })
    }

    pub fn status(&self) -> HelperStatus {
        let subscribed_count = unsafe { (self.api.get_num_subscribed)(self.ugc) };
        let discovered_assets = we_core::steam::discover_wallpaper_engine_path();
        HelperStatus {
            steam_connected: true,
            library_path: Some(self.library_path.display().to_string()),
            subscribed_count,
            backend_mode: crate::protocol::BackendMode::SteamClient,
            auth_state: crate::protocol::AuthState::LoggedIn {
                account_name: "Steam Client".to_string(),
                owns_wallpaper_engine: true,
            },
            assets_ready: discovered_assets.is_some(),
            assets_path: discovered_assets.map(|p| p.display().to_string()),
            assets_sync: crate::protocol::AssetsSyncState::default(),
        }
    }

    pub fn subscribed_ids(&self) -> Vec<u64> {
        let count = unsafe { (self.api.get_num_subscribed)(self.ugc) };
        if count == 0 {
            return Vec::new();
        }
        let mut ids = vec![0u64; count as usize];
        let written = unsafe { (self.api.get_subscribed_items)(self.ugc, ids.as_mut_ptr(), count) };
        ids.truncate(written as usize);
        ids
    }

    pub fn item_state_snapshot(&self, id: u64) -> ItemStateSnapshot {
        let flags = unsafe { (self.api.get_item_state)(self.ugc, id) };
        let mut downloaded = 0u64;
        let mut total = 0u64;
        let has_download_info = unsafe {
            (self.api.get_item_download_info)(self.ugc, id, &mut downloaded, &mut total)
        };
        if !has_download_info {
            downloaded = 0;
            total = 0;
        }

        let mut size_on_disk = 0u64;
        let mut folder_buf = [0 as c_char; 4096];
        let mut timestamp = 0u32;
        let installed_info = unsafe {
            (self.api.get_item_install_info)(
                self.ugc,
                id,
                &mut size_on_disk,
                folder_buf.as_mut_ptr(),
                folder_buf.len() as u32,
                &mut timestamp,
            )
        };
        let install_folder = if installed_info {
            let folder = c_char_buf_to_string(&folder_buf);
            if folder.is_empty() {
                None
            } else {
                Some(folder)
            }
        } else {
            None
        };

        ItemStateSnapshot {
            id,
            error: None,
            state: ItemDownloadState {
                subscribed: (flags & ITEM_STATE_SUBSCRIBED) != 0,
                installed: (flags & ITEM_STATE_INSTALLED) != 0,
                needs_update: (flags & ITEM_STATE_NEEDS_UPDATE) != 0,
                downloading: (flags & ITEM_STATE_DOWNLOADING) != 0,
                download_pending: (flags & ITEM_STATE_DOWNLOAD_PENDING) != 0,
                bytes_downloaded: downloaded,
                bytes_total: total,
            },
            install_folder,
        }
    }

    pub fn search(&self, query: &WorkshopQuery) -> Result<WorkshopPage> {
        let page = query.page.max(1);
        if query.sort == WorkshopSort::Subscribed {
            return self.search_subscribed(query, page);
        }
        let search_trimmed = query.search_text.trim();
        let e_query = match query.sort {
            WorkshopSort::Trend if !search_trimmed.is_empty() => UGC_QUERY_RANKED_BY_TEXT_SEARCH,
            WorkshopSort::Trend => UGC_QUERY_RANKED_BY_TREND,
            WorkshopSort::Popular => UGC_QUERY_RANKED_BY_TOTAL_UNIQUE_SUBSCRIPTIONS,
            WorkshopSort::Recent => UGC_QUERY_RANKED_BY_PUBLICATION_DATE,
            WorkshopSort::Subscribed => unreachable!(),
            WorkshopSort::TopRated => UGC_QUERY_RANKED_BY_VOTE,
        };

        let handle = unsafe {
            (self.api.create_query_all_page)(
                self.ugc,
                e_query,
                MATCHING_UGC_TYPE_ITEMS_READY_TO_USE,
                WALLPAPER_ENGINE_APP_ID,
                WALLPAPER_ENGINE_APP_ID,
                page,
            )
        };
        if handle == UGC_QUERY_HANDLE_INVALID || handle == 0 {
            bail!("CreateQueryAllUGCRequestPage returned an invalid handle");
        }

        let _guard = QueryHandleGuard {
            release: self.api.release_query,
            ugc: self.ugc,
            handle,
        };

        unsafe {
            (self.api.set_return_long_description)(self.ugc, handle, true);
            (self.api.set_match_any_tag)(self.ugc, handle, false);
            (self.api.set_allow_cached_response)(self.ugc, handle, 60);

            if !search_trimmed.is_empty() {
                if let Ok(c_search) = CString::new(search_trimmed) {
                    (self.api.set_search_text)(self.ugc, handle, c_search.as_ptr());
                }
            }

            if let Some(type_tag) = query.type_filter.steam_tag() {
                if let Ok(c_tag) = CString::new(type_tag) {
                    (self.api.add_required_tag)(self.ugc, handle, c_tag.as_ptr());
                }
            }

            match query.age_filter {
                WorkshopAgeFilter::Everyone => {
                    for tag in ["Questionable", "Mature"] {
                        let c_tag = CString::new(tag).expect("static tag");
                        (self.api.add_excluded_tag)(self.ugc, handle, c_tag.as_ptr());
                    }
                }
                WorkshopAgeFilter::IncludeQuestionable => {
                    let c_tag = CString::new("Mature").expect("static tag");
                    (self.api.add_excluded_tag)(self.ugc, handle, c_tag.as_ptr());
                }
                WorkshopAgeFilter::All => {}
            }

            for tag in &query.required_tags {
                let trimmed = tag.trim();
                if !trimmed.is_empty() {
                    if let Ok(c_tag) = CString::new(trimmed) {
                        (self.api.add_required_tag)(self.ugc, handle, c_tag.as_ptr());
                    }
                }
            }

            for tag in &query.excluded_tags {
                let trimmed = tag.trim();
                if !trimmed.is_empty() {
                    if let Ok(c_tag) = CString::new(trimmed) {
                        (self.api.add_excluded_tag)(self.ugc, handle, c_tag.as_ptr());
                    }
                }
            }
        }

        let call = unsafe { (self.api.send_query)(self.ugc, handle) };
        if call == STEAM_API_CALL_INVALID {
            bail!("SendQueryUGCRequest returned invalid API call handle");
        }

        let completed: SteamUgcQueryCompleted = self.wait_api_call(
            call,
            CALLBACK_STEAM_UGC_QUERY_COMPLETED,
            DEFAULT_API_CALL_TIMEOUT,
        )?;
        let e_result = completed.m_e_result;
        if e_result != ERESULT_OK {
            bail!("Steam UGC search failed with EResult {e_result}");
        }

        let returned = completed.m_un_num_results_returned;
        let total = completed.m_un_total_matching_results;
        let cached = completed.m_b_cached_data;
        let items = self.extract_query_items(handle, returned);

        Ok(WorkshopPage {
            page,
            total_matching: total,
            cached,
            items,
        })
    }

    fn search_subscribed(&self, query: &WorkshopQuery, page: u32) -> Result<WorkshopPage> {
        let ids = self.subscribed_ids();
        if ids.is_empty() {
            return Ok(WorkshopPage {
                page,
                total_matching: 0,
                cached: false,
                items: Vec::new(),
            });
        }
        Ok(Self::subscribed_page(query, self.query_details(&ids)?))
    }

    pub(crate) fn subscribed_page(query: &WorkshopQuery, mut items: Vec<WorkshopItem>) -> WorkshopPage {
        let page = query.page.max(1);
        let needle = query.search_text.trim().to_ascii_lowercase();
        let type_tag = query.type_filter.steam_tag().map(|t| t.to_ascii_lowercase());

        items.retain(|item| {
            if !needle.is_empty()
                && !item.title.to_ascii_lowercase().contains(&needle)
                && !item.id.to_string().contains(&needle)
                && !item
                    .tags
                    .iter()
                    .any(|tag| tag.to_ascii_lowercase().contains(&needle))
            {
                return false;
            }
            if let Some(expected_type) = type_tag.as_deref() {
                if item.wallpaper_type != expected_type
                    && !item
                        .tags
                        .iter()
                        .any(|tag| tag.eq_ignore_ascii_case(expected_type))
                {
                    return false;
                }
            }
            match query.age_filter {
                WorkshopAgeFilter::Everyone => !item.tags.iter().any(|tag| {
                    tag.eq_ignore_ascii_case("Questionable") || tag.eq_ignore_ascii_case("Mature")
                }),
                WorkshopAgeFilter::IncludeQuestionable => {
                    !item.tags.iter().any(|tag| tag.eq_ignore_ascii_case("Mature"))
                }
                WorkshopAgeFilter::All => true,
            }
        });

        let total_matching = items.len() as u32;
        let page_size = crate::protocol::PAGE_SIZE;
        let start = ((page - 1) as usize).saturating_mul(page_size);
        let paged = if start < items.len() {
            items.into_iter().skip(start).take(page_size).collect()
        } else {
            Vec::new()
        };

        WorkshopPage {
            page,
            total_matching,
            cached: false,
            items: paged,
        }
    }

    pub fn query_details(&self, ids: &[u64]) -> Result<Vec<WorkshopItem>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut all_items = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(50) {
            let handle = unsafe {
                (self.api.create_query_details)(self.ugc, chunk.as_ptr(), chunk.len() as u32)
            };
            if handle == UGC_QUERY_HANDLE_INVALID || handle == 0 {
                bail!("CreateQueryUGCDetailsRequest returned an invalid handle");
            }
            let _guard = QueryHandleGuard {
                release: self.api.release_query,
                ugc: self.ugc,
                handle,
            };
            unsafe {
                (self.api.set_return_long_description)(self.ugc, handle, true);
                (self.api.set_allow_cached_response)(self.ugc, handle, 60);
            }
            let call = unsafe { (self.api.send_query)(self.ugc, handle) };
            if call == STEAM_API_CALL_INVALID {
                bail!("SendQueryUGCRequest (details) returned invalid API call handle");
            }
            let completed: SteamUgcQueryCompleted = self.wait_api_call(
                call,
                CALLBACK_STEAM_UGC_QUERY_COMPLETED,
                DEFAULT_API_CALL_TIMEOUT,
            )?;
            let e_result = completed.m_e_result;
            if e_result != ERESULT_OK {
                bail!("Steam UGC details query failed with EResult {e_result}");
            }
            all_items.extend(self.extract_query_items(handle, completed.m_un_num_results_returned));
        }
        Ok(all_items)
    }

    pub fn subscribe(&self, id: u64) -> Result<ItemStateSnapshot> {
        let call = unsafe { (self.api.subscribe_item)(self.ugc, id) };
        if call == STEAM_API_CALL_INVALID {
            bail!("SubscribeItem returned invalid API call handle");
        }
        let res: RemoteStorageSubscribeResult = self.wait_api_call(
            call,
            CALLBACK_REMOTE_STORAGE_SUBSCRIBE,
            DEFAULT_API_CALL_TIMEOUT,
        )?;
        let e_result = res.m_e_result;
        if e_result != ERESULT_OK {
            bail!("SubscribeItem({id}) failed with EResult {e_result}");
        }
        unsafe {
            (self.api.download_item)(self.ugc, id, true);
        }
        Ok(self.item_state_snapshot(id))
    }

    pub fn unsubscribe(&self, id: u64) -> Result<ItemStateSnapshot> {
        let call = unsafe { (self.api.unsubscribe_item)(self.ugc, id) };
        if call == STEAM_API_CALL_INVALID {
            bail!("UnsubscribeItem returned invalid API call handle");
        }
        let res: RemoteStorageSubscribeResult = self.wait_api_call(
            call,
            CALLBACK_REMOTE_STORAGE_UNSUBSCRIBE,
            DEFAULT_API_CALL_TIMEOUT,
        )?;
        let e_result = res.m_e_result;
        if e_result != ERESULT_OK {
            bail!("UnsubscribeItem({id}) failed with EResult {e_result}");
        }
        Ok(self.item_state_snapshot(id))
    }

    pub fn download(&self, id: u64, high_priority: bool) -> Result<ItemStateSnapshot> {
        let ok = unsafe { (self.api.download_item)(self.ugc, id, high_priority) };
        if !ok {
            bail!("DownloadItem({id}) was rejected by Steam");
        }
        Ok(self.item_state_snapshot(id))
    }

    pub fn set_vote(&self, id: u64, vote_up: bool) -> Result<ItemVote> {
        let call = unsafe { (self.api.set_user_item_vote)(self.ugc, id, vote_up) };
        if call == STEAM_API_CALL_INVALID {
            bail!("SetUserItemVote returned invalid API call handle");
        }
        let res: SetUserItemVoteResult = self.wait_api_call(
            call,
            CALLBACK_SET_USER_ITEM_VOTE,
            DEFAULT_API_CALL_TIMEOUT,
        )?;
        let e_result = res.m_e_result;
        if e_result != ERESULT_OK {
            bail!("SetUserItemVote({id}) failed with EResult {e_result}");
        }
        Ok(if res.m_b_vote_up { ItemVote::Up } else { ItemVote::Down })
    }

    pub fn get_vote(&self, id: u64) -> Result<ItemVote> {
        let call = unsafe { (self.api.get_user_item_vote)(self.ugc, id) };
        if call == STEAM_API_CALL_INVALID {
            bail!("GetUserItemVote returned invalid API call handle");
        }
        let res: GetUserItemVoteResult = self.wait_api_call(
            call,
            CALLBACK_GET_USER_ITEM_VOTE,
            DEFAULT_API_CALL_TIMEOUT,
        )?;
        let e_result = res.m_e_result;
        if e_result != ERESULT_OK {
            bail!("GetUserItemVote({id}) failed with EResult {e_result}");
        }
        Ok(if res.m_b_voted_up {
            ItemVote::Up
        } else if res.m_b_voted_down {
            ItemVote::Down
        } else {
            ItemVote::Skipped
        })
    }

    fn extract_query_items(&self, handle: u64, count: u32) -> Vec<WorkshopItem> {
        let mut items = Vec::with_capacity(count as usize);
        for idx in 0..count {
            let mut details = MaybeUninit::<SteamUgcDetails>::zeroed();
            let ok = unsafe {
                (self.api.get_query_result)(self.ugc, handle, idx, details.as_mut_ptr())
            };
            if !ok {
                continue;
            }
            let details = unsafe { details.assume_init() };
            let id = details.m_n_published_file_id;
            if id == 0 {
                continue;
            }

            let mut preview_buf = [0 as c_char; 1024];
            let has_preview = unsafe {
                (self.api.get_query_preview_url)(
                    self.ugc,
                    handle,
                    idx,
                    preview_buf.as_mut_ptr(),
                    preview_buf.len() as u32,
                )
            };
            let preview_url = if has_preview {
                let url = c_char_buf_to_string(&preview_buf);
                if url.is_empty() { None } else { Some(url) }
            } else {
                None
            };

            let title = c_char_buf_to_string(&details.m_rgch_title);
            let description = c_char_buf_to_string(&details.m_rgch_description);
            let tags_raw = c_char_buf_to_string(&details.m_rgch_tags);
            let tags: Vec<String> = tags_raw
                .split(',')
                .map(|tag| tag.trim().to_string())
                .filter(|tag| !tag.is_empty())
                .collect();
            let wallpaper_type = WorkshopItem::infer_wallpaper_type(&tags).as_str().to_string();

            let total_size = details.m_ul_total_files_size;
            let legacy_size = details.m_n_file_size.max(0) as u64;
            let file_size = if total_size > 0 { total_size } else { legacy_size };

            let snap = self.item_state_snapshot(id);
            items.push(WorkshopItem {
                id,
                title: if title.is_empty() { format!("Workshop #{id}") } else { title },
                description,
                owner_steam_id: details.m_ul_steam_id_owner,
                preview_url,
                tags,
                wallpaper_type,
                file_size,
                votes_up: details.m_un_votes_up,
                votes_down: details.m_un_votes_down,
                score: details.m_fl_score,
                created_at: details.m_rtime_created,
                updated_at: details.m_rtime_updated,
                state: snap.state,
                install_folder: snap.install_folder,
                user_vote: None,
            });
        }
        items
    }

    fn wait_api_call<T: Copy>(
        &self,
        call_handle: u64,
        expected_callback_id: i32,
        timeout: Duration,
    ) -> Result<T> {
        let deadline = Instant::now() + timeout;
        loop {
            unsafe {
                (self.api.md_run_frame)(self.pipe);
            }
            loop {
                let mut msg = MaybeUninit::<CallbackMsg>::zeroed();
                let has_cb = unsafe {
                    (self.api.md_get_next_callback)(self.pipe, msg.as_mut_ptr())
                };
                if !has_cb {
                    break;
                }
                let msg = unsafe { msg.assume_init() };
                let result = if msg.m_i_callback == CALLBACK_STEAM_API_CALL_COMPLETED
                    && !msg.m_pub_param.is_null()
                {
                    let completed = unsafe {
                        std::ptr::read_unaligned(msg.m_pub_param as *const SteamApiCallCompleted)
                    };
                    if completed.m_h_async_call == call_handle {
                        let mut out = MaybeUninit::<T>::zeroed();
                        let mut io_failed = false;
                        let fetched = unsafe {
                            (self.api.md_get_api_call_result)(
                                self.pipe,
                                call_handle,
                                out.as_mut_ptr() as *mut c_void,
                                size_of::<T>() as i32,
                                expected_callback_id,
                                &mut io_failed,
                            )
                        };
                        if !fetched || io_failed {
                            Some(Err(anyhow!(
                                "Steam API call {call_handle} failed (fetched={fetched}, io_failed={io_failed})"
                            )))
                        } else {
                            Some(Ok(unsafe { out.assume_init() }))
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };

                unsafe {
                    (self.api.md_free_last_callback)(self.pipe);
                }
                if let Some(res) = result {
                    return res;
                }
            }

            if Instant::now() >= deadline {
                bail!("timed out waiting for Steam API call {call_handle}");
            }
            thread::sleep(Duration::from_millis(15));
        }
    }
}

impl Drop for SteamUgcSession {
    fn drop(&mut self) {
        unsafe {
            (self.api.shutdown)();
        }
    }
}

struct QueryHandleGuard {
    release: FnReleaseQuery,
    ugc: *mut c_void,
    handle: u64,
}

impl Drop for QueryHandleGuard {
    fn drop(&mut self) {
        unsafe {
            (self.release)(self.ugc, self.handle);
        }
    }
}

const UGC_INTERFACE_SYMBOLS: &[&[u8]] = &[
    b"SteamAPI_SteamUGC_v021\0",
    b"SteamAPI_SteamUGC_v020\0",
    b"SteamAPI_SteamUGC_v018\0",
    b"SteamAPI_SteamUGC_v017\0",
    b"SteamAPI_SteamUGC_v016\0",
    b"SteamAPI_SteamUGC_v015\0",
];

fn resolve_ugc_interface(lib: &Library) -> Result<*mut c_void> {
    for symbol in UGC_INTERFACE_SYMBOLS {
        if let Ok(accessor) = unsafe { lib.get::<FnSteamUgcAccessor>(symbol) } {
            let ptr = unsafe { accessor() };
            if !ptr.is_null() {
                return Ok(ptr);
            }
        }
    }
    bail!("libsteam_api.so did not return a valid ISteamUGC interface pointer")
}

fn load_table(lib: &Library) -> Result<SteamApiTable> {
    macro_rules! sym {
        ($name:literal, $ty:ty) => {
            *unsafe { lib.get::<$ty>(concat!($name, "\0").as_bytes()) }
                .with_context(|| format!("missing symbol {}", $name))?
        };
    }

    Ok(SteamApiTable {
        shutdown: sym!("SteamAPI_Shutdown", FnShutdown),
        get_h_steam_pipe: sym!("SteamAPI_GetHSteamPipe", FnGetHSteamPipe),
        md_init: sym!("SteamAPI_ManualDispatch_Init", FnManualDispatchInit),
        md_run_frame: sym!("SteamAPI_ManualDispatch_RunFrame", FnManualDispatchRunFrame),
        md_get_next_callback: sym!(
            "SteamAPI_ManualDispatch_GetNextCallback",
            FnManualDispatchGetNextCallback
        ),
        md_free_last_callback: sym!(
            "SteamAPI_ManualDispatch_FreeLastCallback",
            FnManualDispatchFreeLastCallback
        ),
        md_get_api_call_result: sym!(
            "SteamAPI_ManualDispatch_GetAPICallResult",
            FnManualDispatchGetApiCallResult
        ),
        create_query_all_page: sym!(
            "SteamAPI_ISteamUGC_CreateQueryAllUGCRequestPage",
            FnCreateQueryAllPage
        ),
        create_query_details: sym!(
            "SteamAPI_ISteamUGC_CreateQueryUGCDetailsRequest",
            FnCreateQueryDetails
        ),
        set_search_text: sym!("SteamAPI_ISteamUGC_SetSearchText", FnSetSearchText),
        add_required_tag: sym!("SteamAPI_ISteamUGC_AddRequiredTag", FnAddTag),
        add_excluded_tag: sym!("SteamAPI_ISteamUGC_AddExcludedTag", FnAddTag),
        set_match_any_tag: sym!("SteamAPI_ISteamUGC_SetMatchAnyTag", FnSetBoolQuery),
        set_return_long_description: sym!(
            "SteamAPI_ISteamUGC_SetReturnLongDescription",
            FnSetBoolQuery
        ),
        set_allow_cached_response: sym!(
            "SteamAPI_ISteamUGC_SetAllowCachedResponse",
            FnSetAllowCached
        ),
        send_query: sym!("SteamAPI_ISteamUGC_SendQueryUGCRequest", FnSendQuery),
        release_query: sym!("SteamAPI_ISteamUGC_ReleaseQueryUGCRequest", FnReleaseQuery),
        get_query_result: sym!("SteamAPI_ISteamUGC_GetQueryUGCResult", FnGetQueryResult),
        get_query_preview_url: sym!(
            "SteamAPI_ISteamUGC_GetQueryUGCPreviewURL",
            FnGetQueryPreviewUrl
        ),
        get_num_subscribed: sym!(
            "SteamAPI_ISteamUGC_GetNumSubscribedItems",
            FnGetNumSubscribed
        ),
        get_subscribed_items: sym!(
            "SteamAPI_ISteamUGC_GetSubscribedItems",
            FnGetSubscribedItems
        ),
        get_item_state: sym!("SteamAPI_ISteamUGC_GetItemState", FnGetItemState),
        get_item_download_info: sym!(
            "SteamAPI_ISteamUGC_GetItemDownloadInfo",
            FnGetItemDownloadInfo
        ),
        get_item_install_info: sym!(
            "SteamAPI_ISteamUGC_GetItemInstallInfo",
            FnGetItemInstallInfo
        ),
        subscribe_item: sym!("SteamAPI_ISteamUGC_SubscribeItem", FnSubscribeItem),
        unsubscribe_item: sym!("SteamAPI_ISteamUGC_UnsubscribeItem", FnSubscribeItem),
        download_item: sym!("SteamAPI_ISteamUGC_DownloadItem", FnDownloadItem),
        set_user_item_vote: sym!("SteamAPI_ISteamUGC_SetUserItemVote", FnSetUserItemVote),
        get_user_item_vote: sym!("SteamAPI_ISteamUGC_GetUserItemVote", FnGetUserItemVote),
    })
}

fn c_char_buf_to_string(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| b as u8)
        .collect();
    if let Ok(text) = String::from_utf8(bytes.clone()) {
        return text;
    }
    unsafe {
        CStr::from_ptr(buf.as_ptr())
            .to_string_lossy()
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use super::{CallbackMsg, SteamApiCallCompleted, SteamUgcDetails, SteamUgcQueryCompleted};

    #[test]
    fn steam_structs_match_linux_pack4_sizes() {
        assert_eq!(size_of::<SteamApiCallCompleted>(), 16);
        #[cfg(target_os = "windows")]
        assert_eq!(size_of::<CallbackMsg>(), 24);
        #[cfg(not(target_os = "windows"))]
        assert_eq!(size_of::<CallbackMsg>(), 20);
        assert!(size_of::<SteamUgcQueryCompleted>() >= 276);
        assert!(size_of::<SteamUgcDetails>() >= 9700);
    }
}
