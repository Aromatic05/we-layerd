use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
};

const MAX_WORKSHOP_PREVIEW_HANDLES: usize = 96;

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
    DeleteLocal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkshopDialog {
    Downloads,
    Assets,
    Delete(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PendingSteamAction {
    BrowseSubscribed,
    SyncAssets,
    Item(u64, ItemAction),
    VoteItem { id: u64, vote_up: bool },
}

#[derive(Debug, Clone)]
pub(crate) enum WorkshopMessage {
    Open,
    Close,
    ShowDownloads,
    DismissDialog,
    ConfirmDelete(u64),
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
    StatusLoaded(u64, Result<HelperStatus, String>),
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
    AuthUpdated(u64, Result<AuthState, String>),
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
    pub preview_order: VecDeque<u64>,
    pub preview_loading: HashSet<u64>,
    pub preview_failed: HashSet<u64>,
    pub pending_actions: HashSet<u64>,
    pub active_downloads: HashSet<u64>,
    pub download_errors: HashMap<u64, String>,
    pub completed_downloads: HashSet<u64>,
    pub dialog: Option<WorkshopDialog>,
    pub apply_after_scan: Option<u64>,
    pub apply_after_assets: Option<String>,
    pub assets_busy: bool,
    pub auth_generation: u64,
    pub auth_polling: bool,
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
            preview_order: VecDeque::new(),
            preview_loading: HashSet::new(),
            preview_failed: HashSet::new(),
            pending_actions: HashSet::new(),
            active_downloads: HashSet::new(),
            download_errors: HashMap::new(),
            completed_downloads: HashSet::new(),
            dialog: None,
            apply_after_scan: None,
            apply_after_assets: None,
            assets_busy: false,
            auth_generation: 0,
            auth_polling: false,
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
    pub fn can_delete(&self, id: u64) -> bool {
        let Some(item) = self.cache.items.get(&id) else { return false };
        self.backend_mode == BackendMode::Standalone && item.state.installed
            && !item.state.is_busy() && !self.pending_actions.contains(&id)
            && we_core::steam::managed_workshop_root().is_some_and(|root| {
                item.install_folder.as_deref().map(std::path::Path::new)
                    == Some(root.join(id.to_string()).as_path())
            })
    }

    pub fn persist_cache(&self) {
        if let Some(path) = self.cache_path.as_deref() {
            let _ = self.cache.save(path);
        }
    }

    pub fn insert_preview_handle(&mut self, id: u64, handle: image::Handle) {
        self.preview_order.retain(|existing| *existing != id);
        self.preview_order.push_back(id);
        self.preview_handles.insert(id, handle);
        while self.preview_handles.len() > MAX_WORKSHOP_PREVIEW_HANDLES {
            let Some(oldest) = self.preview_order.pop_front() else {
                break;
            };
            self.preview_handles.remove(&oldest);
        }
    }

    pub fn clear_preview_handles(&mut self) {
        self.preview_handles.clear();
        self.preview_order.clear();
        self.preview_loading.clear();
    }

    pub fn cached_items(&self) -> Vec<we_workshop::protocol::WorkshopItem> {
        let mut items: Vec<_> = self.cache.items.values().cloned().collect();
        items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id)));
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_handles_evict_oldest_entries_at_capacity() {
        let mut ws = WorkshopState::default();
        for id in 1..=(MAX_WORKSHOP_PREVIEW_HANDLES as u64 + 10) {
            ws.insert_preview_handle(id, image::Handle::from_bytes(vec![0u8]));
        }
        assert_eq!(ws.preview_handles.len(), MAX_WORKSHOP_PREVIEW_HANDLES);
        assert!(!ws.preview_handles.contains_key(&1));
        assert!(!ws.preview_handles.contains_key(&10));
        assert!(ws.preview_handles.contains_key(&11));
        assert!(ws.preview_handles.contains_key(&(MAX_WORKSHOP_PREVIEW_HANDLES as u64 + 10)));

        ws.clear_preview_handles();
        assert!(ws.preview_handles.is_empty());
        assert!(ws.preview_order.is_empty());
    }
}
