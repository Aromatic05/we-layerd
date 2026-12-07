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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UiNotice {
    pub(crate) level: NoticeLevel,
    pub(crate) message: String,
}
