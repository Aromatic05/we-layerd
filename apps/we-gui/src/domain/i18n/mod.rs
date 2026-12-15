mod en;
mod zh_hans;

use std::fmt;
use we_core::config::SceneDay;

use super::runtime_status::RuntimeStatus;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Language {
    #[default]
    English,
    SimplifiedChinese,
}

impl Language {
    pub(crate) const ALL: [Self; 2] = [Self::English, Self::SimplifiedChinese];

    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::SimplifiedChinese => "zh-Hans",
        }
    }

    pub(crate) fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "en" => Some(Self::English),
            "zh-Hans" => Some(Self::SimplifiedChinese),
            _ => None,
        }
    }

    /// Maps an OS locale / BCP-47 tag (e.g. `zh-Hans-CN`, `zh_CN.UTF-8`, `en-US`)
    /// to a supported GUI language.
    pub(crate) fn from_locale(raw: &str) -> Option<Self> {
        let cleaned = raw
            .trim()
            .split(['.', '@'])
            .next()
            .unwrap_or("")
            .trim()
            .replace('_', "-")
            .to_ascii_lowercase();
        if cleaned.is_empty() || cleaned == "c" || cleaned == "posix" {
            return None;
        }
        if cleaned == "zh" || cleaned.starts_with("zh-") {
            return Some(Self::SimplifiedChinese);
        }
        if cleaned == "en" || cleaned.starts_with("en-") {
            return Some(Self::English);
        }
        None
    }

    /// Parses `defaults read -g AppleLanguages` output and returns the highest-priority
    /// supported language.
    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    fn parse_apple_languages(output: &str) -> Option<Self> {
        for line in output.lines() {
            let token = line.trim().trim_matches(|ch| matches!(ch, '(' | ')' | ',' | '"'));
            if let Some(language) = Self::from_locale(token) {
                return Some(language);
            }
        }
        None
    }

    /// Detects the user's preferred OS language when no explicit preference has been saved.
    pub(crate) fn detect_system() -> Self {
        #[cfg(target_os = "macos")]
        {
            if let Ok(output) = std::process::Command::new("defaults")
                .args(["read", "-g", "AppleLanguages"])
                .output()
            {
                if output.status.success() {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    if let Some(language) = Self::parse_apple_languages(&stdout) {
                        return language;
                    }
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            let mut buf = [0u16; 85];
            let len = unsafe {
                windows_sys::Win32::Globalization::GetUserDefaultLocaleName(
                    buf.as_mut_ptr(),
                    buf.len() as i32,
                )
            };
            if len > 1 {
                let locale = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
                if let Some(language) = Self::from_locale(&locale) {
                    return language;
                }
            }
        }

        for key in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
            if let Ok(value) = std::env::var(key) {
                for candidate in value.split(':') {
                    if let Some(language) = Self::from_locale(candidate) {
                        return language;
                    }
                }
            }
        }

        Self::default()
    }

    pub(crate) fn text(self, key: Text) -> &'static str {
        match self {
            Self::English => en::text(key),
            Self::SimplifiedChinese => zh_hans::text(key),
        }
    }

    pub(crate) fn item_count(self, count: usize) -> String {
        match self {
            Self::English if count == 1 => "1 item".to_string(),
            Self::English => format!("{count} items"),
            Self::SimplifiedChinese => format!("{count} 项"),
        }
    }

    pub(crate) fn scene_day(self, day: SceneDay) -> &'static str {
        match (self, day) {
            (Self::English, SceneDay::Mon) => "Mon",
            (Self::English, SceneDay::Tue) => "Tue",
            (Self::English, SceneDay::Wed) => "Wed",
            (Self::English, SceneDay::Thu) => "Thu",
            (Self::English, SceneDay::Fri) => "Fri",
            (Self::English, SceneDay::Sat) => "Sat",
            (Self::English, SceneDay::Sun) => "Sun",
            (Self::SimplifiedChinese, SceneDay::Mon) => "周一",
            (Self::SimplifiedChinese, SceneDay::Tue) => "周二",
            (Self::SimplifiedChinese, SceneDay::Wed) => "周三",
            (Self::SimplifiedChinese, SceneDay::Thu) => "周四",
            (Self::SimplifiedChinese, SceneDay::Fri) => "周五",
            (Self::SimplifiedChinese, SceneDay::Sat) => "周六",
            (Self::SimplifiedChinese, SceneDay::Sun) => "周日",
        }
    }

    pub(crate) fn aspect_warning(
        self,
        canvas: Option<(u32, u32)>,
        output: &str,
        display: (u32, u32),
    ) -> String {
        let size = canvas.map(|(w, h)| format!(" ({w}×{h})")).unwrap_or_default();
        let (dw, dh) = display;
        match self {
            Self::English => format!(
                "⚠ Portrait wallpaper{size} on landscape {output} ({dw}×{dh}): most of the picture will be cropped."
            ),
            Self::SimplifiedChinese => format!(
                "⚠ 竖屏壁纸{size}用于横屏 {output}（{dw}×{dh}）：画面的大部分会被裁剪。"
            ),
        }
    }

    pub(crate) fn web_single_display_warning(self, displays: usize) -> String {
        match self {
            Self::English => format!(
                "⚠ Web wallpapers can only run on one display at a time: of the {displays} selected displays, only one will show it."
            ),
            Self::SimplifiedChinese => format!(
                "⚠ 网页壁纸同一时间只能在一个显示器上运行：所选的 {displays} 个显示器中只有一个会显示它。"
            ),
        }
    }

    pub(crate) fn speed(self, value: f32) -> String {
        match self {
            Self::English => format!("Speed  {value:.2}×"),
            Self::SimplifiedChinese => format!("速度  {value:.2}×"),
        }
    }

    pub(crate) fn volume(self, value: f32) -> String {
        match self {
            Self::English => format!("Volume  {value:.0}%"),
            Self::SimplifiedChinese => format!("音量  {value:.0}%"),
        }
    }

    pub(crate) fn runtime_status(self, status: &RuntimeStatus) -> String {
        match (self, status) {
            (Self::English, RuntimeStatus::DaemonNotRunning) => {
                "status unavailable: daemon is not running".to_string()
            }
            (Self::SimplifiedChinese, RuntimeStatus::DaemonNotRunning) => {
                "状态不可用：守护进程未运行".to_string()
            }
            (Self::English, RuntimeStatus::DaemonNotFound) => {
                "we-layerd not found in PATH".to_string()
            }
            (Self::SimplifiedChinese, RuntimeStatus::DaemonNotFound) => {
                "在 PATH 中找不到 we-layerd".to_string()
            }
            (Self::English, RuntimeStatus::SwitchedDaemon) => "switched running daemon".to_string(),
            (Self::SimplifiedChinese, RuntimeStatus::SwitchedDaemon) => {
                "已切换正在运行的守护进程".to_string()
            }
            (Self::English, RuntimeStatus::StartedDaemon) => "started daemon".to_string(),
            (Self::SimplifiedChinese, RuntimeStatus::StartedDaemon) => "已启动守护进程".to_string(),
            (Self::English, RuntimeStatus::StartFailed(detail)) => {
                format!("failed to start daemon: {detail}")
            }
            (Self::SimplifiedChinese, RuntimeStatus::StartFailed(detail)) => {
                format!("启动守护进程失败：{detail}")
            }
            (Self::English, RuntimeStatus::StoppedDaemon) => "stopped daemon".to_string(),
            (Self::SimplifiedChinese, RuntimeStatus::StoppedDaemon) => "已停止守护进程".to_string(),
            (Self::English, RuntimeStatus::StopFailed) => "daemon stop request failed".to_string(),
            (Self::SimplifiedChinese, RuntimeStatus::StopFailed) => {
                "停止守护进程的请求失败".to_string()
            }
            (Self::English, RuntimeStatus::Unavailable(detail)) => {
                format!("status unavailable: {detail}")
            }
            (Self::SimplifiedChinese, RuntimeStatus::Unavailable(detail)) => {
                format!("状态不可用：{detail}")
            }
            (Self::English, RuntimeStatus::EmptyResponse) => {
                "status unavailable: daemon returned an empty response".to_string()
            }
            (Self::SimplifiedChinese, RuntimeStatus::EmptyResponse) => {
                "状态不可用：守护进程返回了空响应".to_string()
            }
            (_, RuntimeStatus::Raw(text)) => text.clone(),
            (Self::English, RuntimeStatus::InvalidWallpaperEngineDirectory) => {
                "selected directory is not a Wallpaper Engine installation".to_string()
            }
            (Self::SimplifiedChinese, RuntimeStatus::InvalidWallpaperEngineDirectory) => {
                "所选目录不是 Wallpaper Engine 安装目录".to_string()
            }
            (Self::English, RuntimeStatus::ConfigSaveFailed(detail)) => {
                format!("failed to save config: {detail}")
            }
            (Self::SimplifiedChinese, RuntimeStatus::ConfigSaveFailed(detail)) => {
                format!("保存配置失败：{detail}")
            }
            (Self::English, RuntimeStatus::PreferencesSaveFailed(detail)) => {
                format!("failed to save GUI preferences: {detail}")
            }
            (Self::SimplifiedChinese, RuntimeStatus::PreferencesSaveFailed(detail)) => {
                format!("保存界面偏好设置失败：{detail}")
            }
            (Self::English, RuntimeStatus::PlaylistSaved) => "playlist saved".to_string(),
            (Self::SimplifiedChinese, RuntimeStatus::PlaylistSaved) => "播放列表已保存".to_string(),
            (Self::English, RuntimeStatus::PlaylistError(detail)) => {
                format!("playlist error: {detail}")
            }
            (Self::SimplifiedChinese, RuntimeStatus::PlaylistError(detail)) => {
                format!("播放列表错误：{detail}")
            }
            (Self::English, RuntimeStatus::ProfileSaved) => "profile saved".to_string(),
            (Self::SimplifiedChinese, RuntimeStatus::ProfileSaved) => "配置档已保存".to_string(),
            (Self::English, RuntimeStatus::ProfileError(detail)) => {
                format!("profile error: {detail}")
            }
            (Self::SimplifiedChinese, RuntimeStatus::ProfileError(detail)) => {
                format!("配置档错误：{detail}")
            }
            (Self::English, RuntimeStatus::ScanFailed(detail)) => {
                format!("failed to scan wallpaper library: {detail}")
            }
            (Self::SimplifiedChinese, RuntimeStatus::ScanFailed(detail)) => {
                format!("扫描壁纸库失败：{detail}")
            }
        }
    }
}

impl fmt::Display for Language {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::English => "English",
            Self::SimplifiedChinese => "简体中文",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Text {
    RefreshLibrary,
    SearchWallpapers,
    SearchProperties,
    ClearSearch,
    ModifiedProperties,
    ShowInternalProperties,
    InternalProperty,
    DecorativeProperty,
    ModifiedProperty,
    ResetProperty,
    NoMatchingProperties,
    NoModifiedProperties,
    ClearPropertyFilters,
    PropertySearchHint,
    NoMatchingWallpapers,
    OpenSettings,
    Playlists,
    PlaylistsSubtitle,
    NewPlaylist,
    CreatePlaylist,
    PlaylistName,
    RenamePlaylist,
    DeletePlaylist,
    PlaylistMode,
    PlaylistSequential,
    PlaylistRepeat,
    PlaylistShuffle,
    PlaylistManual,
    PlaylistDefaultDuration,
    PlaylistEntries,
    PlaylistEmpty,
    AddToPlaylist,
    Apply,
    PlayPlaylist,
    PreviousItem,
    NextItem,
    StopPlaylist,
    EntryDuration,
    UseDefaultDuration,
    ActivePlaylist,
    CurrentPlaylistEntry,
    Profiles,
    ProfilesSubtitle,
    NewProfile,
    CreateProfile,
    ProfileName,
    RenameProfile,
    DeleteProfile,
    SaveCurrentProfile,
    ApplyProfile,
    ProfileOutputs,
    ProfileEmpty,
    SmartScenes,
    ScenesSubtitle,
    SceneAddRule,
    SceneEnabled,
    SceneNoProfiles,
    SceneNoRules,
    ScenePriority,
    SceneProfile,
    SceneTime,
    SceneStart,
    SceneEnd,
    SceneAllDay,
    SceneDays,
    SceneEveryDay,
    ScenePower,
    SceneAppearance,
    SceneLight,
    SceneDark,
    SceneAny,
    SceneAc,
    SceneBattery,
    SceneDisplays,
    SceneAnyDisplay,
    SceneAddDisplay,
    SceneInvalidDisplay,
    SceneBatteryFps,
    SceneBatteryAction,
    ScenePreview,
    ScenePreviewHint,
    SceneMatch,
    SceneNoMatch,
    SceneCurrent,
    SceneAppliedBatteryFps,
    ScenePowerUnknown,
    SceneSave,
    SceneDiscard,
    SceneUnsaved,
    SceneSaved,
    SceneDelete,
    SceneDuplicate,
    SceneMoveUp,
    SceneMoveDown,
    SceneStatusUnavailable,
    SceneManualOverride,
    SceneError,
    SceneNextSwitch,
    SceneNoUpcomingSwitch,
    SceneInvalidTime,
    SceneToday,
    SceneReloadFailed,
    SceneProfileInUse,
    FilterAll,
    FilterWeb,
    FilterScene,
    FilterVideo,
    TypeVideo,
    TypeScene,
    TypeWeb,
    TypeUnknown,
    Settings,
    SettingsSubtitle,
    Language,
    WallpaperEngine,
    AssetsPath,
    WorkshopPath,
    Renderer,
    RendererLibrary,
    AutomaticSearch,
    RendererCachePath,
    Presentation,
    FrameRateLimit,
    ScaleMode,
    ScaleFit,
    ScaleCover,
    ScaleStretch,
    Behaviour,
    StartOnLogin,
    StartOnLoginDescription,
    StartOnLoginManagedDescription,
    StartGuiOnLogin,
    StartGuiOnLoginDescription,
    EnableWallpaperInput,
    WallpaperInputMode,
    WallpaperInputModeDirect,
    WallpaperInputModeBackgroundProxy,
    WallpaperInputModeBackgroundProxyDescription,
    ForceSceneAudioLoop,
    ForceSceneAudioLoopDescription,
    HostIntegrations,
    MediaIntegration,
    MediaIntegrationDescription,
    AudioSpectrum,
    AudioSpectrumDescription,
    AudioMonitorSource,
    RuntimeRules,
    FocusedWindowRule,
    MaximizedWindowRule,
    FullscreenWindowRule,
    RulesApplyToAllOutputs,
    AspectConfirmTitle,
    AspectConfirmApply,
    AspectConfirmCancel,
    FullscreenRuleAllOutputs,
    RuleKeep,
    RuleMute,
    RulePause,
    IntegrationRuntimeStatus,
    ShowRealtimeFps,
    PreferDmabuf,
    AllowShmFallback,
    RuntimeStatus,
    Browse,
    Actions,
    UserProperties,
    Playback,
    FrameRate,
    MuteWallpaperAudio,
    Display,
    ApplyToDisplays,
    NoWaylandDisplaysDetected,
    RenderResolution,
    FollowOutput,
    FixedResolution,
    Width,
    Height,
    Scaling,
    Rotation,
    FinalOutputMsaa,
    Msaa1x,
    Msaa2x,
    Msaa4x,
    Msaa8x,
    MsaaSceneOnly,
    RendererDiagnostics,
    NoRendererDiagnostics,
    EnvironmentDiagnostics,
    RunDiagnostics,
    RunningDiagnostics,
    CopyDiagnosticReport,
    DiagnosticsNotRun,
    DiagnosticsCopied,
    ProfileTargetPlaylist,
    ProfileTargetWallpaper,
    ProfileTargetInvalid,
    StatusPlaying,
    StatusPaused,
    EmptyLibraryHint,
    IntegrationStatusUnavailable,
    IntegrationStatusInvalidToml,
    IntegrationStatusUnsupported,
    IntegrationOn,
    IntegrationOff,
    IntegrationAvailable,
    IntegrationUnavailable,
    FillCover,
    FillFit,
    FillStretch,
    FillCenter,
    ApplyAndPlay,
    Play,
    Pause,
    Stop,
    ResetProperties,
    PropertiesSavedAutomatically,
    NoUserProperties,
    Enabled,
    Value,
    Path,
    UnsupportedProperty,
    SelectWallpaperDetails,
    SelectAssetsDirectory,
    SelectWorkshopDirectory,
    SelectPropertyPath,
    TrayShowWindow,
    TrayPlaySwitch,
    TrayNextPlaylistItem,
    TrayStop,
    TrayPause,
    TrayResume,
    TrayMuteWallpapers,
    TrayQuit,
    Workshop,
    BrowseWorkshop,
    ChooseLibrary,
    Downloads,
    DownloadsEmpty,
    DownloadFailed,
    Installed,
    DeleteLocal,
    DeleteLocalBody,
    ScanFailedItem,
    SteamAuthExpired,
    SteamAuthConnecting,
    SteamQrUnavailable,
    SteamGuardEmail,
    SteamGuardDevice,
    SearchWorkshop,
    WorkshopSortTrend,
    WorkshopSortPopular,
    WorkshopSortRecent,
    WorkshopSortTopRated,
    WorkshopSortSubscribed,
    WorkshopAgeEveryone,
    WorkshopAgeQuestionable,
    WorkshopAgeAll,
    WorkshopSubscribe,
    WorkshopUnsubscribe,
    WorkshopSubscribed,
    WorkshopDownloading,
    WorkshopPending,
    WorkshopApply,
    WorkshopOpenInSteam,
    WorkshopRetry,
    WorkshopLoading,
    WorkshopEmpty,
    WorkshopCancelDownload,
    WorkshopDownload,
    SteamClientManaged,
    SteamSignIn,
    SteamSignOut,
    SteamAuthTitle,
    SteamAuthQrHint,
    SteamAuthQrScanned,
    SteamAuthRefreshQr,
    SteamAuthUseCredentials,
    SteamAuthUseQr,
    SteamAuthUsername,
    SteamAuthPassword,
    SteamAuthGuardCode,
    SteamAuthSubmit,
    SteamAuthCancel,
    SteamAuthPrivacyNote,
    SteamAuthNoLicense,
    AssetsSetupTitle,
    AssetsSetupBody,
    AssetsSetupAuto,
    AssetsSetupDownloadNow,
    AssetsSetupBrowse,
    AssetsSyncingTitle,
    AssetsSyncComplete,
    SteamAccountSection,
    SteamSyncAssetsButton,
    WorkshopSteamRequired,
    WorkshopCachedFallback,
    WorkshopPrevPage,
    WorkshopNextPage,
    WorkshopBackToLibrary,
    WorkshopDownloadedNotice,
    SettingsTabGeneral,
    SettingsTabIntegrations,
    SettingsTabDiagnostics,
    ConfirmResetPropertiesTitle,
    ConfirmResetPropertiesBody,
    ConfirmDeletePlaylistTitle,
    ConfirmDeletePlaylistBody,
    ConfirmDeleteProfileTitle,
    ConfirmDeleteProfileBody,
    ConfirmDeleteSceneRuleTitle,
    ConfirmDeleteSceneRuleBody,
    ConfirmActionProceed,
    DaemonStatusOffline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Localized<T> {
    pub(crate) value: T,
    pub(crate) label: &'static str,
}

impl<T> Localized<T> {
    pub(crate) fn new(value: T, label: &'static str) -> Self {
        Self { value, label }
    }
}

impl<T> fmt::Display for Localized<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label)
    }
}

#[cfg(test)]
mod tests {
    use super::{Language, Text};
    use crate::domain::runtime_status::RuntimeStatus;

    #[test]
    fn language_tags_use_bcp47_identifiers() {
        assert_eq!(Language::English.tag(), "en");
        assert_eq!(Language::SimplifiedChinese.tag(), "zh-Hans");
        assert_eq!(Language::from_tag("zh-Hans"), Some(Language::SimplifiedChinese));
        assert_eq!(Language::from_tag("zh_CN"), None);
    }

    #[test]
    fn runtime_status_is_retranslated_from_structured_state() {
        let status = RuntimeStatus::StartFailed("permission denied".to_string());
        assert_eq!(
            Language::English.runtime_status(&status),
            "failed to start daemon: permission denied"
        );
        assert_eq!(
            Language::SimplifiedChinese.runtime_status(&status),
            "启动守护进程失败：permission denied"
        );

        let status = RuntimeStatus::ConfigSaveFailed("disk full".to_string());
        assert_eq!(Language::English.runtime_status(&status), "failed to save config: disk full");
        assert_eq!(Language::SimplifiedChinese.runtime_status(&status), "保存配置失败：disk full");

        let status = RuntimeStatus::InvalidWallpaperEngineDirectory;
        assert_eq!(
            Language::English.runtime_status(&status),
            "selected directory is not a Wallpaper Engine installation"
        );
        assert_eq!(
            Language::SimplifiedChinese.runtime_status(&status),
            "所选目录不是 Wallpaper Engine 安装目录"
        );
    }

    #[test]
    fn primary_ui_copy_exists_in_both_catalogs() {
        for language in Language::ALL {
            assert!(!language.text(Text::ApplyToDisplays).is_empty());
            assert!(!language.text(Text::NoWaylandDisplaysDetected).is_empty());
            assert!(!language.text(Text::RuntimeStatus).is_empty());
        }
    }

    #[test]
    fn detects_supported_locales_and_macos_apple_languages() {
        assert_eq!(Language::from_locale("zh-Hans-CN"), Some(Language::SimplifiedChinese));
        assert_eq!(Language::from_locale("zh_CN.UTF-8"), Some(Language::SimplifiedChinese));
        assert_eq!(Language::from_locale("en_US.UTF-8"), Some(Language::English));
        assert_eq!(Language::from_locale("C.UTF-8"), None);
        assert_eq!(
            Language::parse_apple_languages("(\n    \"ja-JP\",\n    \"zh-Hans-CN\",\n    \"en-CN\"\n)\n"),
            Some(Language::SimplifiedChinese)
        );
        assert_eq!(
            Language::parse_apple_languages("(\n    \"en-US\",\n    \"zh-Hans-CN\"\n)\n"),
            Some(Language::English)
        );
    }
}
