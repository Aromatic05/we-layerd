use super::Text;

pub(super) fn text(key: Text) -> &'static str {
    match key {
        Text::RefreshLibrary => "Refresh",
        Text::SearchWallpapers => "Search wallpapers",
        Text::SearchProperties => {
            #[cfg(target_os = "macos")]
            {
                "Search properties…  ⌘F"
            }
            #[cfg(not(target_os = "macos"))]
            {
                "Search properties…  Ctrl+F"
            }
        }
        Text::ClearSearch => "Clear",
        Text::ModifiedProperties => "Modified only",
        Text::ShowInternalProperties => "Show internal properties",
        Text::InternalProperty => "Internal",
        Text::DecorativeProperty => "Decorative element",
        Text::ModifiedProperty => "Modified",
        Text::ResetProperty => "Reset",
        Text::NoMatchingProperties => "No matching properties",
        Text::NoModifiedProperties => "No modified properties",
        Text::ClearPropertyFilters => "Clear filters",
        Text::PropertySearchHint => "Search visible names or groups. Enable internal properties to search technical keys.",
        Text::NoMatchingWallpapers => "No wallpapers match your search and filters.",
        Text::OpenSettings => "Open settings",
        Text::Playlists => "Playlists",
        Text::PlaylistsSubtitle => "Build and control daemon-managed wallpaper playlists",
        Text::NewPlaylist => "New playlist name",
        Text::CreatePlaylist => "Create",
        Text::PlaylistName => "Playlist name",
        Text::RenamePlaylist => "Rename",
        Text::DeletePlaylist => "Delete",
        Text::PlaylistMode => "Playback mode",
        Text::PlaylistSequential => "Sequential",
        Text::PlaylistRepeat => "Repeat",
        Text::PlaylistShuffle => "Shuffle bag",
        Text::PlaylistManual => "Manual",
        Text::PlaylistDefaultDuration => "Default duration (ms)",
        Text::PlaylistEntries => "Entries",
        Text::PlaylistEmpty => "This playlist has no wallpapers yet.",
        Text::AddToPlaylist => "Add to playlist",
        Text::Apply => "Apply",
        Text::PlayPlaylist => "Play playlist",
        Text::PreviousItem => "Previous",
        Text::NextItem => "Next",
        Text::StopPlaylist => "Stop playlist",
        Text::EntryDuration => "Duration override (ms)",
        Text::UseDefaultDuration => "Use default",
        Text::ActivePlaylist => "Active playlist",
        Text::CurrentPlaylistEntry => "Current entry",
        Text::Profiles => "Profiles",
        Text::ProfilesSubtitle => "Save and restore complete multi-display layouts",
        Text::NewProfile => "New profile name",
        Text::CreateProfile => "Create",
        Text::ProfileName => "Profile name",
        Text::RenameProfile => "Rename",
        Text::DeleteProfile => "Delete",
        Text::SaveCurrentProfile => "Save current layout",
        Text::ApplyProfile => "Apply profile",
        Text::ProfileOutputs => "Saved displays",
        Text::ProfileEmpty => "This profile does not contain any output bindings.",
        Text::SmartScenes => "Automation",
        Text::ScenesSubtitle => "Switch output profiles when your environment changes",
        Text::SceneAddRule => "Add rule",
        Text::SceneEnabled => "Enable automatic scene switching",
        Text::SceneNoProfiles => "Create an output profile before adding an automation rule.",
        Text::SceneNoRules => "No rules yet. Add one to automate profile selection.",
        Text::ScenePriority => "First matching rule wins. Move rules to change priority.",
        Text::SceneProfile => "Apply profile",
        Text::SceneTime => "Time window",
        Text::SceneStart => "Start (HH:MM)",
        Text::SceneEnd => "End (HH:MM)",
        Text::SceneAllDay => "All day",
        Text::SceneDays => "Days (none selected = every day)",
        Text::SceneEveryDay => "Every day",
        Text::ScenePower => "Power source",
        Text::SceneAppearance => "System appearance",
        Text::SceneLight => "Light",
        Text::SceneDark => "Dark",
        Text::SceneAny => "Any",
        Text::SceneAc => "AC power",
        Text::SceneBattery => "Battery",
        Text::SceneDisplays => "Required displays",
        Text::SceneAnyDisplay => "Any display setup",
        Text::SceneAddDisplay => "Add display name",
        Text::SceneInvalidDisplay => {
            #[cfg(target_os = "linux")]
            {
                "Enter a valid Wayland display name, e.g. DP-1."
            }
            #[cfg(not(target_os = "linux"))]
            {
                "Enter a valid display name."
            }
        }
        Text::SceneBatteryFps => "Battery FPS cap (blank = unlimited)",
        Text::SceneBatteryAction => "On battery",
        Text::ScenePreview => "Test conditions",
        Text::ScenePreviewHint => "Simulation only. Does not switch or save wallpaper settings.",
        Text::SceneMatch => "Matching rule",
        Text::SceneNoMatch => "No matching rule — original display bindings are restored after automation",
        Text::SceneCurrent => "Live daemon state",
        Text::SceneAppliedBatteryFps => "Battery FPS cap in effect",
        Text::ScenePowerUnknown => "Power state unknown",
        Text::SceneSave => "Save rules",
        Text::SceneDiscard => "Discard changes",
        Text::SceneUnsaved => "Unsaved changes",
        Text::SceneSaved => "Saved. Running daemon refreshed when available.",
        Text::SceneDelete => "Delete rule",
        Text::SceneDuplicate => "Duplicate rule",
        Text::SceneMoveUp => "Move up",
        Text::SceneMoveDown => "Move down",
        Text::SceneStatusUnavailable => "Daemon status unavailable; preview works offline.",
        Text::SceneManualOverride => "Manual override",
        Text::SceneError => "Last error",
        Text::SceneNextSwitch => "Next time-driven transition",
        Text::SceneNoUpcomingSwitch => "No scheduled transition in the next seven days",
        Text::SceneInvalidTime => "Invalid time. Use HH:MM (00:00–23:59).",
        Text::SceneToday => "Today",
        Text::SceneReloadFailed => "Saved on disk, but the running daemon could not reload. Restart the daemon later to apply the rules.",
        Text::SceneProfileInUse => "Profile used by automation. Reassign or delete its scene rules first",
        Text::FilterAll => "All",
        Text::FilterWeb => "Web",
        Text::FilterScene => "Scene",
        Text::FilterVideo => "Video",
        Text::TypeVideo => "video",
        Text::TypeScene => "scene",
        Text::TypeWeb => "web",
        Text::TypeUnknown => "unknown",
        Text::Settings => "Settings",
        Text::SettingsSubtitle => "Renderer and library preferences",
        Text::Language => "Language",
        Text::WallpaperEngine => "Wallpaper Engine",
        Text::AssetsPath => "Wallpaper Engine Installation Path",
        Text::WorkshopPath => "Workshop Path",
        Text::Renderer => "Renderer",
        Text::RendererLibrary => "Renderer Library",
        Text::AutomaticSearch => "Leave blank for automatic search",
        Text::RendererCachePath => "Renderer Cache Path",
        Text::Presentation => "Presentation",
        Text::FrameRateLimit => "Frame Rate Limit (FPS)",
        Text::ScaleMode => "Scale Mode",
        Text::ScaleFit => "Fit",
        Text::ScaleCover => "Cover",
        Text::ScaleStretch => "Stretch",
        Text::Behaviour => "Behaviour",
        Text::StartOnLogin => "Start wallpaper on login",
        Text::StartOnLoginDescription => {
            #[cfg(target_os = "macos")]
            {
                "Launches WE Layerd in the menu bar on login and restores your saved wallpaper configuration. Quitting the menu bar app also stops wallpapers."
            }
            #[cfg(target_os = "windows")]
            {
                "Starts we-layerd automatically when you sign in to Windows and restores your saved wallpaper configuration."
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                "Enables the systemd user service for future graphical logins and applies the saved wallpaper configuration."
            }
        }
        Text::StartOnLoginManagedDescription => "Managed by system configuration.",
        Text::StartGuiOnLogin => "Start the control interface on login",
        Text::StartGuiOnLoginDescription => {
            "Launches we-gui for future logins without opening a window (tray icon only)."
        }
        Text::EnableWallpaperInput => "Enable wallpaper input",
        Text::WallpaperInputMode => "Wallpaper input mode",
        Text::WallpaperInputModeDirect => "Direct (default)",
        Text::WallpaperInputModeBackgroundProxy => "Background proxy (Niri)",
        Text::WallpaperInputModeBackgroundProxyDescription => {
            "Use an input-only background surface with Niri place-within-backdrop. Only exposed background areas receive input."
        }
        Text::ForceSceneAudioLoop => "Force loop scene audio",
        Text::ForceSceneAudioLoopDescription => {
            "Loops visible, automatically started scene sounds authored as single; start-silent sounds are unchanged."
        }
        Text::HostIntegrations => "Host integrations",
        Text::MediaIntegration => {
            #[cfg(target_os = "windows")]
            {
                "Expose Windows media state to scene wallpapers"
            }
            #[cfg(not(target_os = "windows"))]
            {
                "Expose MPRIS media state to scene wallpapers"
            }
        }
        Text::MediaIntegrationDescription => {
            "Shares playback state and track metadata with compatible SceneScript wallpapers."
        }
        Text::AudioSpectrum => "Expose desktop audio spectrum",
        Text::AudioSpectrumDescription => {
            #[cfg(target_os = "macos")]
            {
                "Captures desktop audio via CoreAudio Process Tap and sends a 64-bin stereo spectrum to compatible wallpapers."
            }
            #[cfg(target_os = "windows")]
            {
                "Captures desktop audio via WASAPI loopback and sends a 64-bin stereo spectrum to compatible wallpapers."
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                "Captures the selected PulseAudio/PipeWire monitor and sends a 64-bin stereo spectrum to compatible wallpapers."
            }
        }
        Text::AudioMonitorSource => "Audio monitor source",
        Text::RuntimeRules => "Application rules",
        Text::FocusedWindowRule => "Focused window",
        Text::MaximizedWindowRule => "Maximized window",
        Text::FullscreenWindowRule => "Fullscreen window",
        Text::FullscreenRuleAllOutputs => "Fullscreen and borderless apps (games, movies) apply the fullscreen rule to all monitors",
        Text::AspectConfirmTitle => "Before applying this wallpaper",
        Text::AspectConfirmApply => "Apply anyway",
        Text::AspectConfirmCancel => "Cancel",
        Text::RulesApplyToAllOutputs => "Apply to all monitors (a window on any monitor pauses or mutes every monitor)",
        Text::RuleKeep => "Keep running",
        Text::RuleMute => "Mute wallpaper",
        Text::RulePause => "Pause wallpaper",
        Text::IntegrationRuntimeStatus => "Integration runtime status",
        Text::ShowRealtimeFps => "Show realtime FPS",
        Text::PreferDmabuf => "Prefer DMA-BUF presentation",
        Text::AllowShmFallback => "Allow SHM fallback",
        Text::RuntimeStatus => "Runtime status",
        Text::Browse => "Browse",
        Text::Actions => "Actions",
        Text::UserProperties => "User properties",
        Text::Playback => "Playback",
        Text::FrameRate => "Frame rate",
        Text::MuteWallpaperAudio => "Mute wallpaper audio",
        Text::Display => "Display",
        Text::ApplyToDisplays => "Apply to displays",
        Text::NoWaylandDisplaysDetected => {
            #[cfg(target_os = "linux")]
            {
                "No Wayland displays detected."
            }
            #[cfg(not(target_os = "linux"))]
            {
                "No displays detected."
            }
        }
        Text::RenderResolution => "Render resolution",
        Text::FollowOutput => "Follow output",
        Text::FixedResolution => "Fixed resolution",
        Text::Width => "Width",
        Text::Height => "Height",
        Text::Scaling => "Scaling",
        Text::Rotation => "Rotation",
        Text::FinalOutputMsaa => "Final-output MSAA",
        Text::Msaa1x => "1x (off)",
        Text::Msaa2x => "2x",
        Text::Msaa4x => "4x",
        Text::Msaa8x => "8x",
        Text::MsaaSceneOnly => "Final-output MSAA is supported only by scene wallpapers.",
        Text::RendererDiagnostics => "Renderer diagnostics",
        Text::NoRendererDiagnostics => "No renderer warnings or errors reported.",
        Text::EnvironmentDiagnostics => "Environment diagnostics",
        Text::RunDiagnostics => "Run diagnostics",
        Text::RunningDiagnostics => "Running...",
        Text::CopyDiagnosticReport => "Copy report",
        Text::DiagnosticsNotRun => {
            #[cfg(target_os = "macos")]
            {
                "Run diagnostics to inspect macOS backend capabilities, renderer library, and paths."
            }
            #[cfg(target_os = "windows")]
            {
                "Run diagnostics to inspect Windows backend capabilities, renderer library, and paths."
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                "Run diagnostics to inspect Wayland protocols, renderer library, and paths."
            }
        }
        Text::DiagnosticsCopied => "Diagnostic report copied to clipboard.",
        Text::ProfileTargetPlaylist => "Playlist",
        Text::ProfileTargetWallpaper => "Wallpaper",
        Text::ProfileTargetInvalid => "Invalid binding",
        Text::StatusPlaying => "Playing",
        Text::StatusPaused => "Paused",
        Text::EmptyLibraryHint => "Your library is empty",
        Text::IntegrationStatusUnavailable => "Host integration status unavailable.",
        Text::IntegrationStatusInvalidToml => "Host integration status is not valid TOML.",
        Text::IntegrationStatusUnsupported => {
            "Running daemon does not expose host integration status."
        }
        Text::IntegrationOn => "on",
        Text::IntegrationOff => "off",
        Text::IntegrationAvailable => "available",
        Text::IntegrationUnavailable => "unavailable",
        Text::FillCover => "Cover",
        Text::FillFit => "Fit",
        Text::FillStretch => "Stretch",
        Text::FillCenter => "Center",
        Text::ApplyAndPlay => "Apply and play",
        Text::Play => "Play",
        Text::Pause => "Pause",
        Text::Stop => "Stop",
        Text::ResetProperties => "Reset user properties",
        Text::PropertiesSavedAutomatically => "Saved automatically · Apply to update",
        Text::NoUserProperties => "This wallpaper does not declare user properties.",
        Text::Enabled => "Enabled",
        Text::Value => "Value",
        Text::Path => "Path",
        Text::UnsupportedProperty => "Unsupported by this renderer",
        Text::SelectWallpaperDetails => "Select a wallpaper to view its details.",
        Text::SelectAssetsDirectory => "Select Wallpaper Engine installation directory",
        Text::SelectWorkshopDirectory => "Select workshop 431960 folder",
        Text::SelectPropertyPath => "Select wallpaper property path",
        Text::TrayShowWindow => "Show Window",
        Text::TrayPlaySwitch => "Play / Switch",
        Text::TrayNextPlaylistItem => "Next playlist item",
        Text::TrayStop => "Stop",
        Text::TrayPause => "Pause",
        Text::TrayResume => "Resume",
        Text::TrayMuteWallpapers => "Mute wallpapers",
        Text::TrayQuit => "Quit",
        Text::Workshop => "Workshop",
        Text::BrowseWorkshop => "Browse Workshop",
        Text::ChooseLibrary => "Choose a local folder",
        Text::Downloads => "Downloads",
        Text::DownloadsEmpty => "No downloads this session",
        Text::DownloadFailed => "Download failed",
        Text::Installed => "Installed",
        Text::DeleteLocal => "Remove files",
        Text::DeleteLocalBody => "Remove this local copy? Your Steam subscription will not change.",
        Text::ScanFailedItem => "Could not read the downloaded wallpaper.",
        Text::SteamAuthExpired => "Sign-in expired. Please try again.",
        Text::SteamAuthConnecting => "Connecting to Steam…",
        Text::SteamQrUnavailable => "QR code unavailable. Refresh to retry.",
        Text::SteamGuardEmail => "Enter the Steam Guard code sent by email.",
        Text::SteamGuardDevice => "Confirm sign-in in the Steam mobile app.",
        Text::SearchWorkshop => "Search Steam Workshop (press Enter)...",
        Text::WorkshopSortTrend => "Trending",
        Text::WorkshopSortPopular => "Most subscribed",
        Text::WorkshopSortRecent => "Most recent",
        Text::WorkshopSortTopRated => "Top rated",
        Text::WorkshopSortSubscribed => "Subscribed",
        Text::WorkshopAgeEveryone => "Everyone",
        Text::WorkshopAgeQuestionable => "+Questionable",
        Text::WorkshopAgeAll => "All ages",
        Text::WorkshopSubscribe => "Subscribe",
        Text::WorkshopUnsubscribe => "Unsubscribe",
        Text::WorkshopSubscribed => "Subscribed",
        Text::WorkshopDownloading => "Downloading",
        Text::WorkshopPending => "Queued",
        Text::WorkshopApply => "Apply",
        Text::WorkshopOpenInSteam => "Steam",
        Text::WorkshopRetry => "Retry",
        Text::WorkshopLoading => "Loading Steam Workshop...",
        Text::WorkshopEmpty => "No Steam Workshop wallpapers matched this query.",
        Text::WorkshopCancelDownload => "Cancel",
        Text::WorkshopDownload => "Download",
        Text::SteamClientManaged => "Managed by the Steam client",
        Text::SteamSignIn => "Sign in to Steam",
        Text::SteamSignOut => "Sign out",
        Text::SteamAuthTitle => "Sign in to Steam",
        Text::SteamAuthQrHint => "Scan this QR code with the Steam mobile app",
        Text::SteamAuthQrScanned => "QR scanned — confirm sign-in in your Steam mobile app...",
        Text::SteamAuthRefreshQr => "Refresh QR",
        Text::SteamAuthUseCredentials => "Use password",
        Text::SteamAuthUseQr => "Back to QR code",
        Text::SteamAuthUsername => "Steam account name",
        Text::SteamAuthPassword => "Password",
        Text::SteamAuthGuardCode => "Steam Guard code",
        Text::SteamAuthSubmit => "Continue",
        Text::SteamAuthCancel => "Cancel",
        Text::SteamAuthPrivacyNote => "Connects directly to official Steam servers. Your password is never saved; only a session token is stored in your OS keychain. Downloading requires owning Wallpaper Engine (431960).",
        Text::SteamAuthNoLicense => "Sign out and use a Steam account that owns Wallpaper Engine.",
        Text::AssetsSetupTitle => "Wallpaper Engine shared assets required",
        Text::AssetsSetupBody => "This scene needs shared assets. Download them or select the Wallpaper Engine folder containing assets/ to continue.",
        Text::AssetsSetupAuto => "Sign in and download",
        Text::AssetsSetupDownloadNow => "Download assets",
        Text::AssetsSetupBrowse => "Choose installation folder",
        Text::AssetsSyncingTitle => "Wallpaper Engine shared assets",
        Text::AssetsSyncComplete => "Wallpaper Engine shared assets downloaded and configured.",
        Text::SteamAccountSection => "Steam Account & Shared Resources",
        Text::SteamSyncAssetsButton => "Sync / Update assets/",
        Text::WorkshopSteamRequired => {
            "Could not load Steam Workshop. Check your connection and retry."
        }
        Text::WorkshopCachedFallback => "Cached items",
        Text::WorkshopPrevPage => "Previous",
        Text::WorkshopNextPage => "Next",
        Text::WorkshopBackToLibrary => "Library",
        Text::WorkshopDownloadedNotice => "Workshop wallpaper downloaded and added to your library.",
        Text::SettingsTabGeneral => "General",
        Text::SettingsTabIntegrations => "Rules & Integrations",
        Text::SettingsTabDiagnostics => "Diagnostics",
        Text::ConfirmResetPropertiesTitle => "Reset all properties?",
        Text::ConfirmResetPropertiesBody => "This clears every customized property for this wallpaper, including values currently hidden by conditions.",
        Text::ConfirmDeletePlaylistTitle => "Delete playlist?",
        Text::ConfirmDeletePlaylistBody => "This permanently removes the playlist and clears any display bindings pointing to it.",
        Text::ConfirmDeleteProfileTitle => "Delete profile?",
        Text::ConfirmDeleteProfileBody => "This permanently removes the saved multi-monitor layout.",
        Text::ConfirmDeleteSceneRuleTitle => "Delete scene rule?",
        Text::ConfirmDeleteSceneRuleBody => "Remove the selected Smart Scene rule from the editor.",
        Text::ConfirmActionProceed => "Confirm",
        Text::DaemonStatusOffline => "Offline",
    }
}
