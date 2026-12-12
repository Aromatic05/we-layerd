use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use iced::widget::image;
use we_core::wallpaper::WallpaperEntry;
use we_workshop::{
    cache::WorkshopCache,
    protocol::{
        AssetsSyncState, AuthState, BackendMode, HelperStatus, ItemStateSnapshot, ItemVote,
        WorkshopAgeFilter, WorkshopPage, WorkshopQuery, WorkshopSort, WorkshopTypeFilter,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ItemAction {
    Subscribe,
    Unsubscribe,
    Download,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PendingSteamAction {
    SyncAssets,
    Item(u64, ItemAction),
    VoteItem { id: u64, vote_up: bool },
}

#[derive(Debug, Clone)]
pub(crate) enum WorkshopMessage {
    Open,
    Close,
    SearchTextChanged(String),
    SubmitSearch,
    SortSelected(WorkshopSort),
    TypeFilterSelected(WorkshopTypeFilter),
    AgeFilterSelected(WorkshopAgeFilter),
    PrevPage,
    NextPage,
    Refresh,
    RetryConnection,
    SearchCompleted {
        generation: u64,
        result: Result<WorkshopPage, String>,
    },
    PreviewLoaded {
        id: u64,
        result: Result<image::Handle, String>,
    },
    ItemPressed(u64, ItemAction),
    ActionCompleted {
        id: u64,
        action: ItemAction,
        result: Result<ItemStateSnapshot, String>,
    },
    VotePressed {
        id: u64,
        vote_up: bool,
    },
    VoteCompleted {
        id: u64,
        vote_up: bool,
        result: Result<ItemVote, String>,
    },
    PollDownloads,
    StatesPolled(Result<Vec<ItemStateSnapshot>, String>),
    SingleEntryScanned {
        id: u64,
        result: Result<Option<WallpaperEntry>, String>,
    },
    ApplyDownloaded(u64),
    OpenInSteam(u64),
    RefreshStatus,
    StatusLoaded(Result<HelperStatus, String>),
    OpenAuthModal,
    CloseAuthModal,
    ToggleAuthMode,
    RefreshQr,
    AuthUsernameChanged(String),
    AuthPasswordChanged(String),
    AuthGuardCodeChanged(String),
    SubmitCredentials,
    SubmitGuardCode,
    PollAuth,
    AuthUpdated(Result<AuthState, String>),
    LogoutPressed,
    StartAssetsSync,
    CancelAssetsSync,
    AssetsSyncUpdated(Result<AssetsSyncState, String>),
}

pub(crate) struct WorkshopState {
    pub query: WorkshopQuery,
    pub page_data: Option<WorkshopPage>,
    pub loading: bool,
    pub error: Option<String>,
    pub steam_connected: bool,
    pub search_generation: u64,
    pub cache: WorkshopCache,
    pub cache_path: Option<PathBuf>,
    pub preview_handles: HashMap<u64, image::Handle>,
    pub preview_loading: HashSet<u64>,
    pub preview_failed: HashSet<u64>,
    pub pending_actions: HashSet<u64>,
    pub active_downloads: HashSet<u64>,
    pub backend_mode: BackendMode,
    pub auth_state: AuthState,
    pub auth_modal_open: bool,
    pub auth_use_credentials: bool,
    pub auth_username: String,
    pub auth_password: String,
    pub auth_guard_code: String,
    pub auth_error: Option<String>,
    pub auth_busy: bool,
    pub qr_url: Option<String>,
    pub qr_handle: Option<image::Handle>,
    pub pending_after_auth: Option<PendingSteamAction>,
    pub assets_sync: AssetsSyncState,
}

impl Default for WorkshopState {
    fn default() -> Self {
        let cache_path = WorkshopCache::default_path();
        let cache = cache_path.as_deref().map(WorkshopCache::load).unwrap_or_default();
        Self {
            query: WorkshopQuery::default(),
            page_data: None,
            loading: false,
            error: None,
            steam_connected: false,
            search_generation: 0,
            cache,
            cache_path,
            preview_handles: HashMap::new(),
            preview_loading: HashSet::new(),
            preview_failed: HashSet::new(),
            pending_actions: HashSet::new(),
            active_downloads: HashSet::new(),
            backend_mode: BackendMode::Standalone,
            auth_state: AuthState::LoggedOut,
            auth_modal_open: false,
            auth_use_credentials: false,
            auth_username: String::new(),
            auth_password: String::new(),
            auth_guard_code: String::new(),
            auth_error: None,
            auth_busy: false,
            qr_url: None,
            qr_handle: None,
            pending_after_auth: None,
            assets_sync: AssetsSyncState::default(),
        }
    }
}

impl WorkshopState {
    pub fn persist_cache(&self) {
        if let Some(path) = self.cache_path.as_deref() {
            let _ = self.cache.save(path);
        }
    }

    pub fn cached_items(&self) -> Vec<we_workshop::protocol::WorkshopItem> {
        let mut items: Vec<_> = self.cache.items.values().cloned().collect();
        items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id)));
        items
    }
}
