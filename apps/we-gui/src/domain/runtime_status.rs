#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RuntimeStatus {
    DaemonNotRunning,
    DaemonNotFound,
    SwitchedDaemon,
    StartedDaemon,
    StartFailed(String),
    StoppedDaemon,
    StopFailed,
    Unavailable(String),
    EmptyResponse,
    Raw(String),
    InvalidWallpaperEngineDirectory,
    ConfigSaveFailed(String),
    PreferencesSaveFailed(String),
    PlaylistSaved,
    PlaylistError(String),
    ProfileSaved,
    ProfileError(String),
    ScanFailed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoticeLevel {
    Info,
    Warning,
    Error,
}

use std::time::{Duration, Instant};

const INFO_NOTICE_AUTO_DISMISS: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UiNotice {
    pub(crate) level: NoticeLevel,
    pub(crate) message: String,
    pub(crate) created_at: Instant,
}

impl UiNotice {
    pub(crate) fn new(level: NoticeLevel, message: impl Into<String>) -> Self {
        Self { level, message: message.into(), created_at: Instant::now() }
    }

    pub(crate) fn should_auto_dismiss(&self) -> bool {
        self.level == NoticeLevel::Info && self.created_at.elapsed() >= INFO_NOTICE_AUTO_DISMISS
    }
}
