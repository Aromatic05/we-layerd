use super::Text;

pub(super) fn text(key: Text) -> &'static str {
    match key {
        Text::RefreshLibrary => "刷新壁纸",
        Text::SearchWallpapers => "搜索壁纸",
        Text::SearchProperties => {
            #[cfg(target_os = "macos")]
            {
                "搜索属性…  ⌘F"
            }
            #[cfg(not(target_os = "macos"))]
            {
                "搜索属性…  Ctrl+F"
            }
        }
        Text::ClearSearch => "清除",
        Text::ModifiedProperties => "仅显示已修改",
        Text::ShowInternalProperties => "显示内部属性",
        Text::InternalProperty => "内部属性",
        Text::DecorativeProperty => "装饰元素",
        Text::ModifiedProperty => "已修改",
        Text::ResetProperty => "重置",
        Text::NoMatchingProperties => "没有匹配的属性",
        Text::NoModifiedProperties => "没有已修改的属性",
        Text::ClearPropertyFilters => "清除筛选",
        Text::PropertySearchHint => "搜索当前显示的名称或分组。启用内部属性后可搜索技术键名。",
        Text::NoMatchingWallpapers => "没有符合搜索和筛选条件的壁纸。",
        Text::OpenSettings => "打开设置",
        Text::Playlists => "播放列表",
        Text::PlaylistsSubtitle => "创建并控制由守护进程管理的壁纸播放列表",
        Text::NewPlaylist => "新播放列表名称",
        Text::CreatePlaylist => "创建",
        Text::PlaylistName => "播放列表名称",
        Text::RenamePlaylist => "重命名",
        Text::DeletePlaylist => "删除",
        Text::PlaylistMode => "播放模式",
        Text::PlaylistSequential => "顺序播放",
        Text::PlaylistRepeat => "循环播放",
        Text::PlaylistShuffle => "无重复随机",
        Text::PlaylistManual => "手动",
        Text::PlaylistDefaultDuration => "默认时长（毫秒）",
        Text::PlaylistEntries => "条目",
        Text::PlaylistEmpty => "这个播放列表还没有壁纸。",
        Text::AddToPlaylist => "加入播放列表",
        Text::Apply => "应用",
        Text::PlayPlaylist => "播放列表",
        Text::PreviousItem => "上一项",
        Text::NextItem => "下一项",
        Text::StopPlaylist => "停止播放列表",
        Text::EntryDuration => "单项时长覆盖（毫秒）",
        Text::UseDefaultDuration => "使用默认值",
        Text::ActivePlaylist => "活动播放列表",
        Text::CurrentPlaylistEntry => "当前条目",
        Text::Profiles => "配置档",
        Text::ProfilesSubtitle => "保存并恢复完整的多显示器布局",
        Text::NewProfile => "新配置档名称",
        Text::CreateProfile => "创建",
        Text::ProfileName => "配置档名称",
        Text::RenameProfile => "重命名",
        Text::DeleteProfile => "删除",
        Text::SaveCurrentProfile => "保存当前布局",
        Text::ApplyProfile => "应用配置档",
        Text::ProfileOutputs => "已保存显示器",
        Text::ProfileEmpty => "此配置档没有任何输出绑定。",
        Text::SmartScenes => "智能场景",
        Text::ScenesSubtitle => "随时间、电源和显示器变化自动切换配置档",
        Text::SceneAddRule => "新建规则",
        Text::SceneEnabled => "启用自动场景切换",
        Text::SceneNoProfiles => "请先在配置档页面创建并保存至少一个配置档。",
        Text::SceneNoRules => "尚无自动切换规则，可以先创建一条。",
        Text::ScenePriority => "按顺序匹配，第一条命中的规则优先。调整顺序即可更改优先级。",
        Text::SceneProfile => "应用配置档",
        Text::SceneTime => "生效时间",
        Text::SceneStart => "开始（HH:MM）",
        Text::SceneEnd => "结束（HH:MM）",
        Text::SceneAllDay => "全天",
        Text::SceneDays => "适用星期（不选表示每天）",
        Text::SceneEveryDay => "每天",
        Text::ScenePower => "电源条件",
        Text::SceneAppearance => "系统外观",
        Text::SceneLight => "浅色",
        Text::SceneDark => "深色",
        Text::SceneAny => "不限",
        Text::SceneAc => "接通电源",
        Text::SceneBattery => "电池供电",
        Text::SceneDisplays => "要求连接的显示器",
        Text::SceneAnyDisplay => "任意显示器组合",
        Text::SceneAddDisplay => "添加显示器名称",
        Text::SceneInvalidDisplay => {
            #[cfg(target_os = "linux")]
            {
                "请输入有效的 Wayland 显示器名称，例如 DP-1。"
            }
            #[cfg(not(target_os = "linux"))]
            {
                "请输入有效的显示器名称。"
            }
        }
        Text::SceneBatteryFps => "电池帧率上限（留空不限）",
        Text::SceneBatteryAction => "电池模式行为",
        Text::ScenePreview => "条件模拟",
        Text::ScenePreviewHint => "仅模拟规则匹配，不实际切换或保存壁纸。",
        Text::SceneMatch => "命中的规则",
        Text::SceneNoMatch => "无匹配规则；先前自动切换的显示器将恢复原始壁纸绑定",
        Text::SceneCurrent => "守护进程实时状态",
        Text::SceneAppliedBatteryFps => "当前电池帧率上限",
        Text::ScenePowerUnknown => "电源状态未知",
        Text::SceneSave => "保存规则",
        Text::SceneDiscard => "放弃修改",
        Text::SceneUnsaved => "有未保存的修改",
        Text::SceneSaved => "已保存；运行中的守护进程将在可用时同步。",
        Text::SceneDelete => "删除规则",
        Text::SceneDuplicate => "复制规则",
        Text::SceneMoveUp => "上移",
        Text::SceneMoveDown => "下移",
        Text::SceneStatusUnavailable => "守护进程状态不可用，仍可离线预览。",
        Text::SceneManualOverride => "手动覆盖",
        Text::SceneError => "上次错误",
        Text::SceneNextSwitch => "下次按时间切换",
        Text::SceneNoUpcomingSwitch => "未来七天内无预计切换",
        Text::SceneInvalidTime => "时间无效，请输入 HH:MM（00:00–23:59）。",
        Text::SceneToday => "今天",
        Text::SceneReloadFailed => "配置已保存，但守护进程未能热重载。下次重新启动守护进程时生效。",
        Text::SceneProfileInUse => "此配置档正在被智能场景使用，请先修改或删除引用它的规则",
        Text::FilterAll => "全部",
        Text::FilterWeb => "网页",
        Text::FilterScene => "场景",
        Text::FilterVideo => "视频",
        Text::TypeVideo => "视频",
        Text::TypeScene => "场景",
        Text::TypeWeb => "网页",
        Text::TypeUnknown => "未知",
        Text::Settings => "设置",
        Text::SettingsSubtitle => "渲染器和壁纸库偏好设置",
        Text::Language => "语言",
        Text::WallpaperEngine => "Wallpaper Engine",
        Text::AssetsPath => "Wallpaper Engine 安装路径",
        Text::WorkshopPath => "创意工坊路径",
        Text::Renderer => "渲染器",
        Text::RendererLibrary => "渲染器库",
        Text::AutomaticSearch => "留空以自动搜索",
        Text::RendererCachePath => "渲染器缓存路径",
        Text::Presentation => "呈现",
        Text::FrameRateLimit => "帧率上限（FPS）",
        Text::ScaleMode => "缩放模式",
        Text::ScaleFit => "适应",
        Text::ScaleCover => "覆盖",
        Text::ScaleStretch => "拉伸",
        Text::Behaviour => "行为",
        Text::StartOnLogin => "登录时自动启动壁纸",
        Text::StartOnLoginDescription => {
            #[cfg(target_os = "macos")]
            {
                "登录时在菜单栏启动 WE Layerd 并自动恢复已保存的壁纸配置；从菜单栏退出应用时会同时停止壁纸。"
            }
            #[cfg(target_os = "windows")]
            {
                "登录 Windows 时自动启动 we-layerd 并恢复已保存的壁纸配置。"
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                "为后续图形会话启用 systemd 用户服务，并自动应用已保存的壁纸配置。"
            }
        }
        Text::StartOnLoginManagedDescription => "由系统配置管理。",
        Text::StartGuiOnLogin => "登录时自动启动控制界面",
        Text::StartGuiOnLoginDescription => "在后续登录时启动 we-gui（不打开窗口，常驻托盘）。",
        Text::EnableWallpaperInput => "启用壁纸输入",
        Text::WallpaperInputMode => "壁纸输入模式",
        Text::WallpaperInputModeDirect => "直接输入（默认）",
        Text::WallpaperInputModeBackgroundProxy => "背景输入代理（Niri）",
        Text::WallpaperInputModeBackgroundProxyDescription => {
            "针对 Niri 的 place-within-backdrop 使用独立输入背景层，仅露出的桌面背景区域接收输入。"
        }
        Text::ForceSceneAudioLoop => "强制循环场景音频",
        Text::ForceSceneAudioLoopDescription => {
            "将可见且自动开始播放的 single 场景音频改为循环；start-silent 音频保持不变。"
        }
        Text::HostIntegrations => "主机集成",
        Text::MediaIntegration => {
            #[cfg(target_os = "windows")]
            {
                "向场景壁纸提供 Windows 媒体播放状态"
            }
            #[cfg(not(target_os = "windows"))]
            {
                "向场景壁纸提供 MPRIS 媒体状态"
            }
        }
        Text::MediaIntegrationDescription => "向兼容的 SceneScript 壁纸提供播放状态和曲目信息。",
        Text::AudioSpectrum => "向壁纸提供桌面音频频谱",
        Text::AudioSpectrumDescription => {
            #[cfg(target_os = "macos")]
            {
                "通过 CoreAudio Process Tap 采集桌面音频，并向兼容壁纸发送 64 档双声道频谱。"
            }
            #[cfg(target_os = "windows")]
            {
                "通过 WASAPI 回环采集桌面音频，并向兼容壁纸发送 64 档双声道频谱。"
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                "采集所选 PulseAudio/PipeWire monitor，并向兼容壁纸发送 64 档双声道频谱。"
            }
        }
        Text::AudioMonitorSource => "音频 monitor source",
        Text::RuntimeRules => "应用规则",
        Text::FocusedWindowRule => "窗口获得焦点时",
        Text::MaximizedWindowRule => "窗口最大化时",
        Text::FullscreenWindowRule => "窗口全屏时",
        Text::FullscreenRuleAllOutputs => "全屏和无边框应用（游戏、电影）对所有显示器应用全屏规则",
        Text::AspectConfirmTitle => "应用此壁纸之前",
        Text::AspectConfirmApply => "仍然应用",
        Text::AspectConfirmCancel => "取消",
        Text::RulesApplyToAllOutputs => {
            "应用到所有显示器（任一显示器上的窗口会暂停或静音所有显示器）"
        }
        Text::RuleKeep => "保持运行",
        Text::RuleMute => "静音壁纸",
        Text::RulePause => "暂停壁纸",
        Text::IntegrationRuntimeStatus => "集成运行状态",
        Text::ShowRealtimeFps => "显示实时 FPS",
        Text::PreferDmabuf => "优先使用 DMA-BUF 呈现",
        Text::AllowShmFallback => "允许回退到 SHM",
        Text::RuntimeStatus => "运行状态",
        Text::Browse => "浏览",
        Text::Actions => "操作",
        Text::UserProperties => "用户属性",
        Text::Playback => "播放",
        Text::FrameRate => "帧率",
        Text::MuteWallpaperAudio => "将壁纸音频静音",
        Text::Display => "显示",
        Text::ApplyToDisplays => "应用到显示器",
        Text::NoWaylandDisplaysDetected => {
            #[cfg(target_os = "linux")]
            {
                "未检测到 Wayland 显示器。"
            }
            #[cfg(not(target_os = "linux"))]
            {
                "未检测到显示器。"
            }
        }
        Text::RenderResolution => "渲染分辨率",
        Text::FollowOutput => "跟随输出",
        Text::FixedResolution => "固定分辨率",
        Text::Width => "宽度",
        Text::Height => "高度",
        Text::Scaling => "缩放",
        Text::Rotation => "旋转",
        Text::FinalOutputMsaa => "最终输出 MSAA",
        Text::Msaa1x => "1x（关闭）",
        Text::Msaa2x => "2x",
        Text::Msaa4x => "4x",
        Text::Msaa8x => "8x",
        Text::MsaaSceneOnly => "最终输出 MSAA 仅支持场景壁纸。",
        Text::RendererDiagnostics => "渲染器诊断",
        Text::NoRendererDiagnostics => "渲染器没有报告警告或错误。",
        Text::EnvironmentDiagnostics => "环境自检",
        Text::RunDiagnostics => "运行环境自检",
        Text::RunningDiagnostics => "检查中…",
        Text::CopyDiagnosticReport => "复制诊断报告",
        Text::DiagnosticsNotRun => {
            #[cfg(target_os = "macos")]
            {
                "点击「运行环境自检」以检查 macOS 后端能力、渲染器库与目录路径。"
            }
            #[cfg(target_os = "windows")]
            {
                "点击「运行环境自检」以检查 Windows 后端能力、渲染器库与目录路径。"
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                "点击「运行环境自检」以检查 Wayland 协议、渲染器库与目录路径。"
            }
        }
        Text::DiagnosticsCopied => "诊断报告已复制到剪贴板。",
        Text::ProfileTargetPlaylist => "播放列表",
        Text::ProfileTargetWallpaper => "壁纸",
        Text::ProfileTargetInvalid => "无效绑定",
        Text::StatusPlaying => "播放中",
        Text::StatusPaused => "已暂停",
        Text::EmptyLibraryHint => "本地库还没有壁纸",
        Text::IntegrationStatusUnavailable => "宿主集成状态不可用。",
        Text::IntegrationStatusInvalidToml => "宿主集成状态不是有效的 TOML。",
        Text::IntegrationStatusUnsupported => "当前运行的守护进程未暴露宿主集成状态。",
        Text::IntegrationOn => "已开启",
        Text::IntegrationOff => "已关闭",
        Text::IntegrationAvailable => "可用",
        Text::IntegrationUnavailable => "不可用",
        Text::FillCover => "覆盖",
        Text::FillFit => "适应",
        Text::FillStretch => "拉伸",
        Text::FillCenter => "居中",
        Text::ApplyAndPlay => "应用并播放",
        Text::Play => "播放",
        Text::Pause => "暂停",
        Text::Stop => "停止",
        Text::ResetProperties => "重置用户属性",
        Text::PropertiesSavedAutomatically => "已自动保存 · 点击应用以更新",
        Text::NoUserProperties => "此壁纸未声明用户属性。",
        Text::Enabled => "已启用",
        Text::Value => "值",
        Text::Path => "路径",
        Text::UnsupportedProperty => "此渲染器不支持该属性",
        Text::SelectWallpaperDetails => "请选择一张壁纸以查看详情。",
        Text::SelectAssetsDirectory => "选择 Wallpaper Engine 安装目录",
        Text::SelectWorkshopDirectory => "选择创意工坊 431960 文件夹",
        Text::SelectPropertyPath => "选择壁纸属性路径",
        Text::TrayShowWindow => "显示窗口",
        Text::TrayPlaySwitch => "播放 / 切换",
        Text::TrayNextPlaylistItem => "播放列表下一项",
        Text::TrayStop => "停止",
        Text::TrayPause => "暂停",
        Text::TrayResume => "继续",
        Text::TrayMuteWallpapers => "静音壁纸",
        Text::TrayQuit => "退出",
        Text::Workshop => "创意工坊",
        Text::BrowseWorkshop => "浏览创意工坊",
        Text::ChooseLibrary => "选择本地壁纸目录",
        Text::Downloads => "下载",
        Text::DownloadsEmpty => "本次运行还没有下载任务",
        Text::DownloadFailed => "下载失败",
        Text::Installed => "已安装",
        Text::DeleteLocal => "删除本地文件",
        Text::DeleteLocalBody => "确定删除这份本地壁纸吗？Steam 订阅不会改变。",
        Text::ScanFailedItem => "无法读取已下载的壁纸。",
        Text::SteamAuthExpired => "登录已过期，请重试。",
        Text::SteamAuthConnecting => "正在连接 Steam…",
        Text::SteamQrUnavailable => "二维码不可用，请刷新重试。",
        Text::SteamGuardEmail => "请输入邮件中的 Steam Guard 验证码。",
        Text::SteamGuardDevice => "请在手机 Steam 应用中确认登录。",
        Text::SearchWorkshop => "搜索 Steam 创意工坊（按回车搜索）…",
        Text::WorkshopSortTrend => "热门趋势",
        Text::WorkshopSortPopular => "最多订阅",
        Text::WorkshopSortRecent => "最新发布",
        Text::WorkshopSortTopRated => "评分最高",
        Text::WorkshopSortSubscribed => "已订阅",
        Text::WorkshopAgeEveryone => "全年龄",
        Text::WorkshopAgeQuestionable => "含轻度",
        Text::WorkshopAgeAll => "全部评级",
        Text::WorkshopSubscribe => "订阅",
        Text::WorkshopUnsubscribe => "退订",
        Text::WorkshopSubscribed => "已订阅",
        Text::WorkshopDownloading => "下载中",
        Text::WorkshopPending => "排队中",
        Text::WorkshopApply => "应用",
        Text::WorkshopOpenInSteam => "Steam",
        Text::WorkshopRetry => "重试",
        Text::WorkshopLoading => "正在加载 Steam 创意工坊…",
        Text::WorkshopEmpty => "没有匹配的创意工坊壁纸。",
        Text::WorkshopCancelDownload => "取消",
        Text::WorkshopDownload => "下载",
        Text::SteamClientManaged => "由 Steam 客户端管理",
        Text::SteamSignIn => "登录 Steam",
        Text::SteamSignOut => "退出登录",
        Text::SteamAuthTitle => "登录 Steam 账号",
        Text::SteamAuthQrHint => "请使用手机 Steam App 扫码登录",
        Text::SteamAuthQrScanned => "已扫码，请在手机 Steam App 中点击确认登录…",
        Text::SteamAuthRefreshQr => "刷新二维码",
        Text::SteamAuthUseCredentials => "改用账号密码登录",
        Text::SteamAuthUseQr => "返回扫码登录",
        Text::SteamAuthUsername => "Steam 账号名",
        Text::SteamAuthPassword => "密码",
        Text::SteamAuthGuardCode => "Steam Guard 验证码",
        Text::SteamAuthSubmit => "继续",
        Text::SteamAuthCancel => "取消",
        Text::SteamAuthPrivacyNote => "直连 Steam 官方服务器，不保存密码，仅在系统钥匙串中保存登录令牌。下载资源需要您的账号已拥有正版 Wallpaper Engine (431960)。",
        Text::SteamAuthNoLicense => "请退出登录，换用拥有 Wallpaper Engine 的 Steam 账号。",
        Text::AssetsSetupTitle => "需要 Wallpaper Engine 共享资源 (assets/)",
        Text::AssetsSetupBody => "此场景需要共享资源。下载资源或选择包含 assets/ 的 Wallpaper Engine 安装目录后，壁纸将自动应用。",
        Text::AssetsSetupAuto => "登录 Steam 并下载",
        Text::AssetsSetupDownloadNow => "下载共享资源",
        Text::AssetsSetupBrowse => "选择已有安装目录",
        Text::AssetsSyncingTitle => "Wallpaper Engine 共享资源",
        Text::AssetsSyncComplete => "Wallpaper Engine 共享资源已下载并自动配置完成。",
        Text::SteamAccountSection => "Steam 账号与共享资源",
        Text::SteamSyncAssetsButton => "下载 / 更新 assets/",
        Text::WorkshopSteamRequired => {
            "无法加载 Steam 创意工坊，请检查网络连接后重试。"
        }
        Text::WorkshopCachedFallback => "本地缓存条目",
        Text::WorkshopPrevPage => "上一页",
        Text::WorkshopNextPage => "下一页",
        Text::WorkshopBackToLibrary => "本地库",
        Text::WorkshopDownloadedNotice => "创意工坊壁纸已下载并自动加入本地库。",
        Text::SettingsTabGeneral => "常规",
        Text::SettingsTabIntegrations => "规则与集成",
        Text::SettingsTabDiagnostics => "诊断与状态",
        Text::ConfirmResetPropertiesTitle => "重置全部属性？",
        Text::ConfirmResetPropertiesBody => "这将清除此壁纸的所有自定义属性，包括当前受条件隐藏的属性值。",
        Text::ConfirmDeletePlaylistTitle => "删除播放列表？",
        Text::ConfirmDeletePlaylistBody => "这将永久删除该播放列表，并清除指向它的显示器绑定。",
        Text::ConfirmDeleteProfileTitle => "删除配置档？",
        Text::ConfirmDeleteProfileBody => "这将永久删除该多屏布局配置档。",
        Text::ConfirmDeleteSceneRuleTitle => "删除场景规则？",
        Text::ConfirmDeleteSceneRuleBody => "从编辑器中移除当前选中的智能场景规则。",
        Text::ConfirmActionProceed => "确认",
        Text::DaemonStatusOffline => "未运行",
    }
}
