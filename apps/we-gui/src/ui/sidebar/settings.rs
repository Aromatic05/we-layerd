use crate::ui::theme::colors;
use crate::{
    app::Message,
    domain::{
        i18n::{Language, Localized, Text},
        runtime_status::RuntimeStatus,
        settings::{ScaleModeOption, UiSettings},
        ui_state::SettingsTab,
        workshop::{WorkshopMessage, WorkshopState},
    },
    services::runtime::{DoctorEntry, DoctorSeverity},
    ui::{
        sidebar::detail::{
            md_checkbox_style, md_menu_style, md_pick_list_style, md_text_input_style,
            outlined_button_style, sidebar_style,
        },
        theme::scrollbar,
    },
};
use iced::{
    widget::{button, checkbox, column, container, pick_list, row, scrollable, text, text_input},
    Background, Border, Color, Element, Fill, Theme,
};
use we_core::config::{InputMode, RuntimeRuleAction};
use we_workshop::protocol::AuthState;

#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
pub fn build_settings_overlay<'a>(
    ui_settings: &'a UiSettings,
    active_tab: SettingsTab,
    language: Language,
    runtime_status: &'a RuntimeStatus,
    doctor_entries: &'a [DoctorEntry],
    doctor_pending: bool,
    doctor_error: Option<&'a str>,
    autostart_enabled: bool,
    autostart_system_managed: bool,
    autostart_pending: bool,
    autostart_error: Option<&'a str>,
    gui_autostart_enabled: bool,
    gui_autostart_pending: bool,
    gui_autostart_error: Option<&'a str>,
    workshop: &'a WorkshopState,
) -> Element<'a, Message> {
    let tabs = row![
        settings_tab_button(
            language.text(Text::SettingsTabGeneral),
            "settings.tab.general",
            SettingsTab::General,
            active_tab,
        ),
        settings_tab_button(
            language.text(Text::SettingsTabIntegrations),
            "settings.tab.integrations",
            SettingsTab::Integrations,
            active_tab,
        ),
        settings_tab_button(
            language.text(Text::SettingsTabDiagnostics),
            "settings.tab.diagnostics",
            SettingsTab::Diagnostics,
            active_tab,
        ),
    ]
    .spacing(8)
    .wrap()
    .vertical_spacing(6);

    let tab_body: Element<'a, Message> = match active_tab {
        SettingsTab::General => build_general_tab(
            ui_settings,
            language,
            autostart_enabled,
            autostart_system_managed,
            autostart_pending,
            autostart_error,
            gui_autostart_enabled,
            gui_autostart_pending,
            gui_autostart_error,
            workshop,
        ),
        SettingsTab::Integrations => build_integrations_tab(ui_settings, language),
        SettingsTab::Diagnostics => build_diagnostics_tab(
            ui_settings,
            language,
            runtime_status,
            doctor_entries,
            doctor_pending,
            doctor_error,
        ),
    };

    let content = column![
        row![
            column![
                text(language.text(Text::Settings)).size(26),
                text(language.text(Text::SettingsSubtitle)).size(13).color(colors().fg_dim),
            ]
            .spacing(3)
            .width(Fill),
            container(crate::ui::close_button(Message::SettingsPressed)).id("settings.close"),
        ]
        .align_y(iced::Alignment::Center),
        tabs,
        tab_body,
    ]
    .spacing(12);
    container(
        scrollable(container(content).padding(iced::Padding {
            top: 0.0,
            right: 18.0,
            bottom: 0.0,
            left: 0.0,
        }))
        .height(Fill)
        .direction(iced::widget::scrollable::Direction::Vertical(
            iced::widget::scrollable::Scrollbar::new().width(12).margin(6).scroller_width(6),
        ))
        .style(scrollbar::md_style),
    )
    .width(Fill)
    .height(Fill)
    .padding(18)
    .style(sidebar_style)
    .into()
}

fn settings_tab_button<'a>(
    label: &'a str,
    id: &'static str,
    tab: SettingsTab,
    active: SettingsTab,
) -> Element<'a, Message> {
    container(
        button(crate::ui::pill_text(label, 13.0))
            .on_press(Message::SettingsTabSelected(tab))
            .padding([8, 12])
            .style(move |_theme, status| {
                let selected = tab == active;
                let background = if selected {
                    colors().accent_container
                } else if matches!(status, button::Status::Hovered) {
                    colors().hover
                } else {
                    Color::TRANSPARENT
                };
                button::Style {
                    background: Some(Background::Color(background)),
                    text_color: if selected {
                        colors().on_accent_container
                    } else {
                        colors().fg_dim
                    },
                    border: Border { radius: 20.0.into(), ..Default::default() },
                    ..Default::default()
                }
            }),
    )
    .id(id)
    .into()
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
fn build_general_tab<'a>(
    ui_settings: &'a UiSettings,
    language: Language,
    autostart_enabled: bool,
    autostart_system_managed: bool,
    autostart_pending: bool,
    autostart_error: Option<&'a str>,
    gui_autostart_enabled: bool,
    gui_autostart_pending: bool,
    gui_autostart_error: Option<&'a str>,
    workshop: &'a WorkshopState,
) -> Element<'a, Message> {
    let assets_path_display = format_path_for_display(&ui_settings.assets_path, 64);
    let workshop_path_display = format_path_for_display(&ui_settings.workshop_path, 64);
    let scale_options = vec![
        Localized::new(ScaleModeOption::Fit, language.text(Text::ScaleFit)),
        Localized::new(ScaleModeOption::Cover, language.text(Text::ScaleCover)),
        Localized::new(ScaleModeOption::Stretch, language.text(Text::ScaleStretch)),
    ];
    let selected_scale =
        scale_options.iter().find(|option| option.value == ui_settings.scale_mode).cloned();
    #[cfg(target_os = "linux")]
    let input_mode_options = vec![
        Localized::new(InputMode::Direct, language.text(Text::WallpaperInputModeDirect)),
        Localized::new(
            InputMode::BackgroundProxy,
            language.text(Text::WallpaperInputModeBackgroundProxy),
        ),
    ];
    #[cfg(target_os = "linux")]
    let selected_input_mode =
        input_mode_options.iter().find(|option| option.value == ui_settings.input_mode).cloned();

    let autostart_checkbox = checkbox(autostart_enabled)
        .label(language.text(Text::StartOnLogin))
        .style(md_checkbox_style);
    let autostart_checkbox = if autostart_pending || autostart_system_managed {
        autostart_checkbox
    } else {
        autostart_checkbox.on_toggle(Message::AutostartToggled)
    };

    let mut behaviour_section = column![
        section_title(language.text(Text::Behaviour)),
        container(autostart_checkbox).id("settings.autostart"),
        text(if autostart_system_managed {
            language.text(Text::StartOnLoginManagedDescription)
        } else {
            language.text(Text::StartOnLoginDescription)
        })
        .size(12)
        .color(colors().fg_dim),
    ]
    .spacing(12);
    if let Some(error) = autostart_error {
        behaviour_section = behaviour_section.push(text(error).size(12).color(colors().error));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let gui_autostart_checkbox = checkbox(gui_autostart_enabled)
            .label(language.text(Text::StartGuiOnLogin))
            .style(md_checkbox_style);
        let gui_autostart_checkbox = if gui_autostart_pending {
            gui_autostart_checkbox
        } else {
            gui_autostart_checkbox.on_toggle(Message::GuiAutostartToggled)
        };
        behaviour_section = behaviour_section
            .push(container(gui_autostart_checkbox).id("settings.gui-autostart"))
            .push(
                text(language.text(Text::StartGuiOnLoginDescription))
                    .size(12)
                    .color(colors().fg_dim),
            );
        if let Some(error) = gui_autostart_error {
            behaviour_section = behaviour_section.push(text(error).size(12).color(colors().error));
        }
    }
    behaviour_section = behaviour_section.push(
        container(
            checkbox(ui_settings.interactive)
                .label(language.text(Text::EnableWallpaperInput))
                .on_toggle(Message::InteractiveToggled)
                .style(md_checkbox_style),
        )
        .id("settings.wallpaper-input"),
    );
    #[cfg(target_os = "linux")]
    {
        behaviour_section = behaviour_section
            .push(text(language.text(Text::WallpaperInputMode)).size(14))
            .push(
                container(
                    pick_list(input_mode_options, selected_input_mode, |option| {
                        Message::InputModeSelected(option.value)
                    })
                    .padding([14, 10])
                    .style(md_pick_list_style)
                    .menu_style(md_menu_style),
                )
                .id("settings.wallpaper-input-mode"),
            )
            .push(
                text(language.text(Text::WallpaperInputModeBackgroundProxyDescription))
                    .size(12)
                    .color(colors().fg_dim),
            );
    }
    behaviour_section = behaviour_section
        .push(
            container(
                checkbox(ui_settings.force_scene_audio_loop)
                    .label(language.text(Text::ForceSceneAudioLoop))
                    .on_toggle(Message::ForceSceneAudioLoopToggled)
                    .style(md_checkbox_style),
            )
            .id("settings.audio.force-loop"),
        )
        .push(
            text(language.text(Text::ForceSceneAudioLoopDescription))
                .size(12)
                .color(colors().fg_dim),
        )
        .push(
            container(
                checkbox(ui_settings.show_fps)
                    .label(language.text(Text::ShowRealtimeFps))
                    .on_toggle(Message::ShowFpsToggled)
                    .style(md_checkbox_style),
            )
            .id("settings.show-fps"),
        );
    #[cfg(target_os = "linux")]
    {
        behaviour_section = behaviour_section
            .push(
                container(
                    checkbox(ui_settings.prefer_dmabuf)
                        .label(language.text(Text::PreferDmabuf))
                        .on_toggle(Message::PreferDmabufToggled)
                        .style(md_checkbox_style),
                )
                .id("settings.prefer-dmabuf"),
            )
            .push(
                container(
                    checkbox(ui_settings.allow_shm_fallback)
                        .label(language.text(Text::AllowShmFallback))
                        .on_toggle(Message::AllowShmFallbackToggled)
                        .style(md_checkbox_style),
                )
                .id("settings.allow-shm-fallback"),
            );
    }

    column![
        section_title(language.text(Text::Language)),
        container(
            pick_list(Language::ALL.to_vec(), Some(language), Message::LanguageSelected,)
                .padding([14, 10])
                .style(md_pick_list_style)
                .menu_style(md_menu_style),
        )
        .id("settings.language"),
        section_title(language.text(Text::WallpaperEngine)),
        text(language.text(Text::AssetsPath)).size(14),
        row![
            text_input("/path/to/wallpaper_engine", &ui_settings.assets_path)
                .id("settings.assets-path")
                .on_input(Message::AssetsPathChanged)
                .padding([14, 10])
                .style(md_text_input_style)
                .on_submit(Message::AutoScan)
                .width(Fill),
            container(
                button(text(language.text(Text::Browse)).size(14))
                    .on_press(Message::PickAssetsPath)
                    .style(outlined_button_style),
            )
            .id("settings.assets-path.browse"),
        ]
        .spacing(10),
        text(assets_path_display).size(12).color(colors().fg_dim),
        text(language.text(Text::WorkshopPath)).size(14),
        row![
            text_input("/path/to/workshop/content/431960", &ui_settings.workshop_path)
                .id("settings.workshop-path")
                .on_input(Message::WorkshopPathChanged)
                .padding([14, 10])
                .style(md_text_input_style)
                .on_submit(Message::AutoScan)
                .width(Fill),
            container(
                button(text(language.text(Text::Browse)).size(14))
                    .on_press(Message::PickWorkshopPath)
                    .style(outlined_button_style),
            )
            .id("settings.workshop-path.browse"),
        ]
        .spacing(10),
        text(workshop_path_display).size(12).color(colors().fg_dim),
        section_title(language.text(Text::SteamAccountSection)),
        if workshop.backend_mode == we_workshop::protocol::BackendMode::SteamClient {
            row![text(language.text(Text::SteamClientManaged)).size(13)].wrap()
        } else {
            let mut steam_row = row![].spacing(10).align_y(iced::alignment::Vertical::Center);
            match &workshop.auth_state {
                AuthState::LoggedIn { account_name, owns_wallpaper_engine } => {
                    steam_row = steam_row.push(
                        text(format!("Steam: {account_name}"))
                            .size(13)
                            .color(if *owns_wallpaper_engine {
                                colors().accent
                            } else {
                                colors().warning
                            }),
                    );
                    steam_row = steam_row.push(
                        button(text(language.text(Text::SteamSignOut)).size(12))
                            .on_press_maybe(
                                (!workshop.auth_busy)
                                    .then_some(Message::Workshop(WorkshopMessage::LogoutPressed)),
                            )
                            .padding([6, 12])
                            .style(outlined_button_style),
                    );
                }
                _ => {
                    steam_row = steam_row.push(
                        button(text(language.text(Text::SteamSignIn)).size(12))
                            .on_press_maybe(
                                (!workshop.auth_busy)
                                    .then_some(Message::Workshop(WorkshopMessage::OpenAuthModal)),
                            )
                            .padding([6, 12])
                            .style(outlined_button_style),
                    );
                }
            }
            if workshop.assets_sync.running {
                steam_row = steam_row.push(
                    button(text(language.text(Text::SteamAuthCancel)).size(12))
                        .on_press(Message::Workshop(WorkshopMessage::CancelAssetsSync))
                        .padding([6, 12])
                        .style(outlined_button_style),
                );
            } else {
                steam_row = steam_row.push(
                    button(text(language.text(Text::SteamSyncAssetsButton)).size(12))
                        .on_press(Message::Workshop(WorkshopMessage::StartAssetsSync))
                        .padding([6, 12])
                        .style(outlined_button_style),
                );
            }
            steam_row.wrap().vertical_spacing(8)
        },
        section_title(language.text(Text::Presentation)),
        text(language.text(Text::FrameRateLimit)).size(14),
        text_input("60", &ui_settings.fps_limit)
            .id("settings.fps-limit")
            .on_input(Message::FpsLimitChanged)
            .padding([14, 10])
            .style(md_text_input_style),
        text(language.text(Text::ScaleMode)).size(14),
        container(
            pick_list(scale_options, selected_scale, |option| Message::ScaleModeSelected(
                option.value
            ),)
            .padding([14, 10])
            .style(md_pick_list_style)
            .menu_style(md_menu_style),
        )
        .id("settings.scale-mode"),
        behaviour_section,
    ]
    .spacing(10)
    .into()
}

fn build_integrations_tab<'a>(
    ui_settings: &'a UiSettings,
    language: Language,
) -> Element<'a, Message> {
    let rule_options = vec![
        Localized::new(RuntimeRuleAction::Keep, language.text(Text::RuleKeep)),
        Localized::new(RuntimeRuleAction::Mute, language.text(Text::RuleMute)),
        Localized::new(RuntimeRuleAction::Pause, language.text(Text::RulePause)),
    ];
    let selected_focused_rule =
        rule_options.iter().find(|option| option.value == ui_settings.rule_focused).cloned();
    let selected_maximized_rule =
        rule_options.iter().find(|option| option.value == ui_settings.rule_maximized).cloned();
    let selected_fullscreen_rule =
        rule_options.iter().find(|option| option.value == ui_settings.rule_fullscreen).cloned();

    let mut integrations_section =
        column![section_title(language.text(Text::HostIntegrations))].spacing(12);
    #[cfg(not(target_os = "macos"))]
    {
        integrations_section = integrations_section
            .push(
                container(
                    checkbox(ui_settings.media_integration)
                        .label(language.text(Text::MediaIntegration))
                        .on_toggle(Message::MediaIntegrationToggled)
                        .style(md_checkbox_style),
                )
                .id("settings.integrations.media"),
            )
            .push(
                text(language.text(Text::MediaIntegrationDescription))
                    .size(12)
                    .color(colors().fg_dim),
            );
    }
    integrations_section = integrations_section
        .push(
            container(
                checkbox(ui_settings.audio_spectrum)
                    .label(language.text(Text::AudioSpectrum))
                    .on_toggle(Message::AudioSpectrumToggled)
                    .style(md_checkbox_style),
            )
            .id("settings.integrations.audio"),
        )
        .push(
            text(language.text(Text::AudioSpectrumDescription))
                .size(12)
                .color(colors().fg_dim),
        );
    #[cfg(target_os = "linux")]
    {
        integrations_section = integrations_section
            .push(text(language.text(Text::AudioMonitorSource)).size(14))
            .push(
                row![
                    text_input("@DEFAULT_MONITOR@", &ui_settings.audio_source)
                        .id("settings.integrations.audio-source")
                        .on_input(Message::AudioSourceChanged)
                        .on_submit(Message::AudioSourceApply)
                        .padding([14, 10])
                        .style(md_text_input_style)
                        .width(Fill),
                    button(text(language.text(Text::Apply)).size(14))
                        .on_press(Message::AudioSourceApply)
                        .style(outlined_button_style),
                ]
                .spacing(10),
            );
    }

    column![
        integrations_section,
        section_title(language.text(Text::RuntimeRules)),
        text(language.text(Text::FocusedWindowRule)).size(14),
        container(
            pick_list(rule_options.clone(), selected_focused_rule, |option| {
                Message::FocusedRuleSelected(option.value)
            })
            .padding([14, 10])
            .style(md_pick_list_style)
            .menu_style(md_menu_style),
        )
        .id("settings.rules.focused"),
        text(language.text(Text::MaximizedWindowRule)).size(14),
        container(
            pick_list(rule_options.clone(), selected_maximized_rule, |option| {
                Message::MaximizedRuleSelected(option.value)
            })
            .padding([14, 10])
            .style(md_pick_list_style)
            .menu_style(md_menu_style),
        )
        .id("settings.rules.maximized"),
        text(language.text(Text::FullscreenWindowRule)).size(14),
        container(
            pick_list(rule_options, selected_fullscreen_rule, |option| {
                Message::FullscreenRuleSelected(option.value)
            })
            .padding([14, 10])
            .style(md_pick_list_style)
            .menu_style(md_menu_style),
        )
        .id("settings.rules.fullscreen"),
        container(
            checkbox(ui_settings.rule_fullscreen_all_outputs)
                .label(language.text(Text::FullscreenRuleAllOutputs))
                .on_toggle(Message::FullscreenAllOutputsToggled)
                .style(md_checkbox_style),
        )
        .id("settings.rules.fullscreen-all-outputs"),
        container(
            checkbox(ui_settings.rule_all_outputs)
                .label(language.text(Text::RulesApplyToAllOutputs))
                .on_toggle(Message::RulesAllOutputsToggled)
                .style(md_checkbox_style),
        )
        .id("settings.rules.all-outputs"),
    ]
    .spacing(10)
    .into()
}

fn build_diagnostics_tab<'a>(
    ui_settings: &'a UiSettings,
    language: Language,
    runtime_status: &'a RuntimeStatus,
    doctor_entries: &'a [DoctorEntry],
    doctor_pending: bool,
    doctor_error: Option<&'a str>,
) -> Element<'a, Message> {
    let library_path_display = format_path_for_display(&ui_settings.renderer_library_path, 64);
    let cache_path_display = format_path_for_display(&ui_settings.renderer_cache_path, 64);

    column![
        section_title(language.text(Text::Renderer)),
        text(language.text(Text::RendererLibrary)).size(14),
        text_input(language.text(Text::AutomaticSearch), &ui_settings.renderer_library_path)
            .id("settings.renderer-library")
            .on_input(Message::RendererLibraryPathChanged)
            .padding([14, 10])
            .style(md_text_input_style),
        text(library_path_display).size(12).color(colors().fg_dim),
        text(language.text(Text::RendererCachePath)).size(14),
        text_input("~/.cache/we-layerd/renderer", &ui_settings.renderer_cache_path)
            .id("settings.renderer-cache")
            .on_input(Message::RendererCachePathChanged)
            .padding([14, 10])
            .style(md_text_input_style),
        text(cache_path_display).size(12).color(colors().fg_dim),
        section_title(language.text(Text::IntegrationRuntimeStatus)),
        integration_runtime_view(runtime_status, language),
        section_title(language.text(Text::EnvironmentDiagnostics)),
        environment_diagnostics_view(doctor_entries, doctor_pending, doctor_error, language),
        section_title(language.text(Text::RendererDiagnostics)),
        renderer_diagnostics_view(runtime_status, language),
        section_title(language.text(Text::RuntimeStatus)),
        container(text(language.runtime_status(runtime_status)).size(14))
            .id("settings.runtime-status")
            .padding(12)
            .width(Fill)
            .style(status_box_style),
    ]
    .spacing(10)
    .into()
}

fn integration_runtime_view(
    runtime_status: &RuntimeStatus,
    language: Language,
) -> Element<'_, Message> {
    let RuntimeStatus::Raw(raw) = runtime_status else {
        return container(text(language.text(Text::IntegrationStatusUnavailable)).size(13))
            .padding(12)
            .width(Fill)
            .style(status_box_style)
            .into();
    };
    let Ok(document) = toml::from_str::<toml::Value>(raw) else {
        return container(text(language.text(Text::IntegrationStatusInvalidToml)).size(13))
            .padding(12)
            .width(Fill)
            .style(status_box_style)
            .into();
    };
    let Some(status) = document.get("integration_runtime").and_then(toml::Value::as_table) else {
        return container(text(language.text(Text::IntegrationStatusUnsupported)).size(13))
            .padding(12)
            .width(Fill)
            .style(status_box_style)
            .into();
    };

    let bool_value = |key: &str| status.get(key).and_then(toml::Value::as_bool).unwrap_or(false);
    let string_value = |key: &str| status.get(key).and_then(toml::Value::as_str).unwrap_or("");
    let toggle_label = |enabled: bool| {
        if enabled {
            language.text(Text::IntegrationOn)
        } else {
            language.text(Text::IntegrationOff)
        }
    };
    let avail_label = |available: bool| {
        if available {
            language.text(Text::IntegrationAvailable)
        } else {
            language.text(Text::IntegrationUnavailable)
        }
    };
    let media_player = string_value("media_player");
    let audio_source = string_value("audio_source");
    let mut lines = column![
        text(format!(
            "{}: {} · {}{}",
            language.text(Text::MediaIntegration),
            toggle_label(bool_value("media_enabled")),
            avail_label(bool_value("media_available")),
            if media_player.is_empty() { String::new() } else { format!(" · {media_player}") }
        ))
        .size(13),
        text(format!(
            "{}: {} · {}{}",
            language.text(Text::AudioSpectrum),
            toggle_label(bool_value("audio_enabled")),
            avail_label(bool_value("audio_available")),
            if audio_source.is_empty() { String::new() } else { format!(" · {audio_source}") }
        ))
        .size(13),
        text(format!(
            "{}: {} · {}",
            language.text(Text::RuntimeRules),
            toggle_label(bool_value("rules_enabled")),
            avail_label(bool_value("rules_available"))
        ))
        .size(13),
    ]
    .spacing(4);
    for key in ["media_error", "audio_error", "rules_error"] {
        let error = string_value(key);
        if !error.is_empty() {
            lines = lines.push(text(format!("{key}: {error}")).size(12).color(colors().error));
        }
    }
    container(lines).padding(12).width(Fill).style(status_box_style).into()
}

fn environment_diagnostics_view<'a>(
    doctor_entries: &'a [DoctorEntry],
    doctor_pending: bool,
    doctor_error: Option<&'a str>,
    language: Language,
) -> Element<'a, Message> {
    let run_label = if doctor_pending {
        language.text(Text::RunningDiagnostics)
    } else {
        language.text(Text::RunDiagnostics)
    };
    let run_button = button(text(run_label).size(13))
        .on_press_maybe((!doctor_pending).then_some(Message::RunDoctor))
        .style(outlined_button_style);
    let copy_button = button(text(language.text(Text::CopyDiagnosticReport)).size(13))
        .on_press(Message::CopyDiagnostics)
        .style(outlined_button_style);

    let mut content = column![row![run_button, copy_button].spacing(8)].spacing(8);
    if let Some(error) = doctor_error {
        content = content.push(
            container(text(error).size(12).color(colors().error))
                .padding(10)
                .width(Fill)
                .style(status_box_style),
        );
    }
    if doctor_entries.is_empty() && doctor_error.is_none() {
        content = content.push(
            container(text(language.text(Text::DiagnosticsNotRun)).size(12).color(colors().fg_dim))
                .padding(10)
                .width(Fill)
                .style(status_box_style),
        );
        return content.into();
    }

    let mut list = column![].spacing(4);
    for entry in doctor_entries {
        let (badge, color) = match entry.severity {
            DoctorSeverity::Ok => ("OK", colors().success),
            DoctorSeverity::Warn => ("WARN", colors().warning),
            DoctorSeverity::Err => ("ERR", colors().error),
            DoctorSeverity::Info => ("INFO", colors().fg_dim),
        };
        let line = if entry.key.is_empty() {
            entry.detail.clone()
        } else {
            format!("{} = {}", entry.key, entry.detail)
        };
        list = list.push(
            row![text(badge).size(11).color(color), text(line).size(12).width(Fill)].spacing(8),
        );
    }
    content = content.push(container(list).padding(10).width(Fill).style(status_box_style));
    content.into()
}

fn renderer_diagnostics_view<'a>(
    runtime_status: &'a RuntimeStatus,
    language: Language,
) -> Element<'a, Message> {
    let diagnostics = renderer_diagnostics(runtime_status);
    if diagnostics.is_empty() {
        let message = renderer_diagnostics_error(runtime_status)
            .unwrap_or_else(|| language.text(Text::NoRendererDiagnostics).to_string());
        return container(text(message).size(13))
            .padding(12)
            .width(Fill)
            .style(status_box_style)
            .into();
    }

    let mut content = column!().spacing(8);
    for diagnostic in diagnostics {
        let severity = diagnostic.severity.to_ascii_uppercase();
        content = content.push(
            container(
                column![
                    text(format!("{severity} · {}", diagnostic.source)).size(12),
                    text(diagnostic.message).size(13),
                ]
                .spacing(4),
            )
            .padding(10)
            .width(Fill)
            .style(status_box_style),
        );
    }
    content.into()
}

#[derive(Debug)]
struct RendererDiagnosticView {
    severity: String,
    source: String,
    message: String,
}

fn renderer_diagnostics(runtime_status: &RuntimeStatus) -> Vec<RendererDiagnosticView> {
    let RuntimeStatus::Raw(raw) = runtime_status else {
        return Vec::new();
    };
    let Ok(document) = toml::from_str::<toml::Value>(raw) else {
        return Vec::new();
    };
    let mut diagnostics = Vec::new();
    if let Some(runtime) = document.get("runtime").and_then(toml::Value::as_table) {
        append_renderer_diagnostics(&mut diagnostics, runtime, None);
    }
    if let Some(outputs) = document.get("output_runtime").and_then(toml::Value::as_table) {
        for (output, value) in outputs {
            if let Some(runtime) = value.get("runtime").and_then(toml::Value::as_table) {
                append_renderer_diagnostics(&mut diagnostics, runtime, Some(output));
            }
        }
    }
    diagnostics
}

fn append_renderer_diagnostics(
    diagnostics: &mut Vec<RendererDiagnosticView>,
    runtime: &toml::value::Table,
    output: Option<&str>,
) {
    let Some(json) = runtime.get("renderer_diagnostics_json").and_then(toml::Value::as_str) else {
        return;
    };
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(json) else {
        return;
    };
    let Some(entries) = payload.get("entries").and_then(serde_json::Value::as_array) else {
        return;
    };
    diagnostics.extend(entries.iter().filter_map(|entry| {
        let source = entry.get("source")?.as_str()?;
        Some(RendererDiagnosticView {
            severity: entry.get("severity")?.as_str()?.to_string(),
            source: output
                .map_or_else(|| source.to_string(), |output| format!("{output} · {source}")),
            message: entry.get("message")?.as_str()?.to_string(),
        })
    }));
}

fn renderer_diagnostics_error(runtime_status: &RuntimeStatus) -> Option<String> {
    let RuntimeStatus::Raw(raw) = runtime_status else {
        return None;
    };
    let document = toml::from_str::<toml::Value>(raw).ok()?;
    let mut errors = Vec::new();
    if let Some(error) = document
        .get("runtime")
        .and_then(|runtime| runtime.get("renderer_diagnostics_error"))
        .and_then(toml::Value::as_str)
        .filter(|value| !value.is_empty())
    {
        errors.push(error.to_string());
    }
    if let Some(outputs) = document.get("output_runtime").and_then(toml::Value::as_table) {
        for (output, value) in outputs {
            if let Some(error) = value
                .get("runtime")
                .and_then(|runtime| runtime.get("renderer_diagnostics_error"))
                .and_then(toml::Value::as_str)
                .filter(|value| !value.is_empty())
            {
                errors.push(format!("{output}: {error}"));
            }
        }
    }
    (!errors.is_empty()).then(|| errors.join("\n"))
}

fn format_path_for_display(path: &str, limit: usize) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().count() <= limit {
        return trimmed.to_string();
    }

    let head_len = limit / 2;
    let tail_len = limit.saturating_sub(head_len + 1);
    let head = trimmed.chars().take(head_len).collect::<String>();
    let tail =
        trimmed.chars().rev().take(tail_len).collect::<String>().chars().rev().collect::<String>();
    format!("{head}…{tail}")
}

fn status_box_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(colors().card_bg)),
        border: Border { radius: 16.0.into(), width: 1.0, color: colors().border },
        ..Default::default()
    }
}

fn section_title<'a>(title: &'a str) -> iced::widget::Text<'a> {
    text(title).size(16).color(colors().accent)
}
