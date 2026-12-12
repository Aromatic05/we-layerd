use serde::{Deserialize, Serialize};
use we_core::wallpaper::WallpaperType;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkshopSort {
    #[default]
    Trend,
    Popular,
    Recent,
    Subscribed,
    TopRated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkshopTypeFilter {
    #[default]
    All,
    Scene,
    Video,
    Web,
}

impl WorkshopTypeFilter {
    pub fn steam_tag(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Scene => Some("Scene"),
            Self::Video => Some("Video"),
            Self::Web => Some("Web"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkshopAgeFilter {
    #[default]
    Everyone,
    IncludeQuestionable,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkshopQuery {
    #[serde(default)]
    pub search_text: String,
    #[serde(default)]
    pub sort: WorkshopSort,
    #[serde(default)]
    pub type_filter: WorkshopTypeFilter,
    #[serde(default)]
    pub age_filter: WorkshopAgeFilter,
    #[serde(default)]
    pub required_tags: Vec<String>,
    #[serde(default)]
    pub excluded_tags: Vec<String>,
    #[serde(default = "default_page")]
    pub page: u32,
}

fn default_page() -> u32 {
    1
}

impl Default for WorkshopQuery {
    fn default() -> Self {
        Self {
            search_text: String::new(),
            sort: WorkshopSort::Trend,
            type_filter: WorkshopTypeFilter::All,
            age_filter: WorkshopAgeFilter::Everyone,
            required_tags: Vec::new(),
            excluded_tags: Vec::new(),
            page: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ItemDownloadState {
    pub subscribed: bool,
    pub installed: bool,
    pub needs_update: bool,
    pub downloading: bool,
    pub download_pending: bool,
    pub bytes_downloaded: u64,
    pub bytes_total: u64,
}

impl ItemDownloadState {
    pub fn progress_fraction(&self) -> Option<f32> {
        if self.bytes_total == 0 {
            return None;
        }
        Some((self.bytes_downloaded as f64 / self.bytes_total as f64).clamp(0.0, 1.0) as f32)
    }

    pub fn is_busy(&self) -> bool {
        self.downloading || self.download_pending
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemVote {
    Up,
    Down,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkshopItem {
    pub id: u64,
    pub title: String,
    pub description: String,
    pub owner_steam_id: u64,
    pub preview_url: Option<String>,
    pub tags: Vec<String>,
    pub wallpaper_type: String,
    pub file_size: u64,
    pub votes_up: u32,
    pub votes_down: u32,
    pub score: f32,
    pub created_at: u32,
    pub updated_at: u32,
    pub state: ItemDownloadState,
    pub install_folder: Option<String>,
    pub user_vote: Option<ItemVote>,
}

impl WorkshopItem {
    pub fn infer_wallpaper_type(tags: &[String]) -> WallpaperType {
        for tag in tags {
            match tag.trim().to_ascii_lowercase().as_str() {
                "scene" => return WallpaperType::Scene,
                "video" => return WallpaperType::Video,
                "web" => return WallpaperType::Web,
                _ => {}
            }
        }
        WallpaperType::Unknown
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkshopPage {
    pub page: u32,
    pub total_matching: u32,
    pub cached: bool,
    pub items: Vec<WorkshopItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendMode {
    #[default]
    SteamClient,
    Standalone,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AuthState {
    #[default]
    LoggedOut,
    PendingQr {
        challenge_url: String,
        #[serde(default)]
        remote_interaction: bool,
    },
    NeedGuardCode {
        prompt: String,
        #[serde(default)]
        is_email: bool,
        #[serde(default)]
        waiting_device_confirmation: bool,
    },
    LoggedIn {
        account_name: String,
        #[serde(default)]
        owns_wallpaper_engine: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AssetsSyncState {
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub files_completed: usize,
    #[serde(default)]
    pub files_total: usize,
    #[serde(default)]
    pub bytes_downloaded: u64,
    #[serde(default)]
    pub bytes_total: u64,
    #[serde(default)]
    pub install_dir: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HelperStatus {
    pub steam_connected: bool,
    pub library_path: Option<String>,
    pub subscribed_count: u32,
    #[serde(default)]
    pub backend_mode: BackendMode,
    #[serde(default)]
    pub auth_state: AuthState,
    #[serde(default)]
    pub assets_ready: bool,
    #[serde(default)]
    pub assets_path: Option<String>,
    #[serde(default)]
    pub assets_sync: AssetsSyncState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WorkshopRequest {
    Status,
    Search {
        query: WorkshopQuery,
    },
    ListSubscribed {
        #[serde(default)]
        with_details: bool,
    },
    ItemStates {
        ids: Vec<u64>,
    },
    Subscribe {
        id: u64,
    },
    Unsubscribe {
        id: u64,
    },
    Download {
        id: u64,
        #[serde(default = "default_true")]
        high_priority: bool,
    },
    SetVote {
        id: u64,
        vote_up: bool,
    },
    GetVote {
        id: u64,
    },
    AuthStartQr,
    AuthPoll,
    AuthStartCredentials {
        username: String,
        password: String,
    },
    AuthSubmitGuardCode {
        code: String,
    },
    AuthCancel,
    AuthLogout,
    SyncAssets {
        #[serde(default)]
        target_dir: Option<String>,
    },
    CancelAssetsSync,
    CancelDownload {
        id: u64,
    },
    DeleteLocal {
        id: u64,
    },
    Shutdown,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkshopResponse {
    Status(HelperStatus),
    SearchResult(WorkshopPage),
    SubscribedList {
        ids: Vec<u64>,
        items: Vec<WorkshopItem>,
    },
    ItemStates {
        states: Vec<ItemStateSnapshot>,
    },
    ActionOk {
        id: u64,
        state: ItemDownloadState,
        install_folder: Option<String>,
    },
    VoteResult {
        id: u64,
        vote: ItemVote,
    },
    AuthStatus(AuthState),
    AssetsSyncStatus(AssetsSyncState),
    ShutdownOk,
    Error {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemStateSnapshot {
    pub id: u64,
    pub state: ItemDownloadState,
    pub install_folder: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_protocol_messages() {
        let req = WorkshopRequest::Search {
            query: WorkshopQuery {
                search_text: "cyberpunk".to_string(),
                sort: WorkshopSort::Popular,
                type_filter: WorkshopTypeFilter::Scene,
                age_filter: WorkshopAgeFilter::Everyone,
                required_tags: vec!["4K".to_string()],
                excluded_tags: vec![],
                page: 2,
            },
        };
        let encoded = serde_json::to_string(&req).expect("serialize request");
        let decoded: WorkshopRequest = serde_json::from_str(&encoded).expect("deserialize request");
        assert_eq!(req, decoded);
    }

    #[test]
    fn infers_wallpaper_type_from_tags() {
        assert_eq!(
            WorkshopItem::infer_wallpaper_type(&["Anime".into(), "Scene".into()]),
            WallpaperType::Scene
        );
        assert_eq!(
            WorkshopItem::infer_wallpaper_type(&["Video".into(), "1080p".into()]),
            WallpaperType::Video
        );
        assert_eq!(
            WorkshopItem::infer_wallpaper_type(&["Web".into()]),
            WallpaperType::Web
        );
        assert_eq!(
            WorkshopItem::infer_wallpaper_type(&["Abstract".into()]),
            WallpaperType::Unknown
        );
    }
}
