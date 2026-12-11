use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use iced::widget::image;
use we_core::wallpaper::WallpaperEntry;
use we_workshop::{
    cache::WorkshopCache,
    protocol::{
        ItemStateSnapshot, ItemVote, WorkshopAgeFilter, WorkshopPage, WorkshopQuery, WorkshopSort,
        WorkshopTypeFilter,
    },
};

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
    SubscribePressed(u64),
    UnsubscribePressed(u64),
    ActionCompleted {
        id: u64,
        subscribed: bool,
        result: Result<ItemStateSnapshot, String>,
    },
    VotePressed {
        id: u64,
        vote_up: bool,
    },
    VoteCompleted {
        id: u64,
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
