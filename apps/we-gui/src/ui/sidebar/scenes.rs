use crate::ui::theme::colors;
use std::collections::BTreeSet;

use iced::{
    widget::{button, checkbox, column, container, pick_list, row, scrollable, text, text_input},
    Background, Border, Element, Fill, Theme,
};
use we_core::config::{RuntimeRuleAction, SceneAppearance, SceneDay, ScenePower};

use crate::{
    app::{App, Message},
    domain::{
        i18n::{Language, Localized, Text},
        playlist_editor::MoveDirection,
        runtime_status::RuntimeStatus,
    },
    ui::{
        sidebar::detail::{
            md_checkbox_style, md_menu_style, md_pick_list_style, md_text_input_style,
            outlined_button_style, primary_button_style, sidebar_style,
        },
        theme::scrollbar,
    },
};

const DAYS: [SceneDay; 7] = [
    SceneDay::Mon,
    SceneDay::Tue,
    SceneDay::Wed,
    SceneDay::Thu,
    SceneDay::Fri,
    SceneDay::Sat,
    SceneDay::Sun,
];

fn power_options(language: Language) -> Vec<Localized<Option<ScenePower>>> {
    vec![
        Localized::new(None, language.text(Text::SceneAny)),
        Localized::new(Some(ScenePower::Ac), language.text(Text::SceneAc)),
        Localized::new(Some(ScenePower::Battery), language.text(Text::SceneBattery)),
    ]
}

fn appearance_options(language: Language) -> Vec<Localized<Option<SceneAppearance>>> {
    vec![
        Localized::new(None, language.text(Text::SceneAny)),
        Localized::new(Some(SceneAppearance::Light), language.text(Text::SceneLight)),
        Localized::new(Some(SceneAppearance::Dark), language.text(Text::SceneDark)),
    ]
}

fn known_outputs(app: &App) -> Vec<String> {
    let mut names = app.outputs.iter().cloned().collect::<BTreeSet<_>>();
    names.extend(app.launch_settings.outputs.keys().cloned());
    names.extend(app.scene_editor.preview_outputs.iter().cloned());
    for profile in app.launch_settings.profiles.definitions.values() {
        names.extend(profile.outputs.keys().cloned());
    }
    for rule in &app.scene_editor.rules.rules {
        names.extend(rule.outputs.iter().cloned());
    }
    names.into_iter().collect()
}

pub(crate) fn view(app: &App) -> Element<'_, Message> {
    let language = app.language;
    let editor = &app.scene_editor;
    let dirty = editor.is_dirty(&app.launch_settings);
    let save_button = button(text(language.text(Text::SceneSave)).size(13))
        .padding([8, 14])
        .style(primary_button_style);
    let discard_button = button(text(language.text(Text::SceneDiscard)).size(13))
        .padding([8, 14])
        .style(outlined_button_style);
    let save_button = if dirty { save_button.on_press(Message::SceneSave) } else { save_button };
    let discard_button =
        if dirty { discard_button.on_press(Message::SceneDiscard) } else { discard_button };

    let mut header = column![
        row![
            column![
                text(language.text(Text::SmartScenes)).size(25),
                text(language.text(Text::ScenesSubtitle)).size(12).color(colors().fg_dim),
            ]
            .spacing(4)
            .width(Fill),
            crate::ui::close_button(Message::ScenesPressed),
        ]
        .align_y(iced::Alignment::Center),
        row![save_button, discard_button].spacing(8),
        checkbox(editor.rules.enabled)
            .label(language.text(Text::SceneEnabled))
            .on_toggle(Message::SceneEnabledToggled)
            .style(md_checkbox_style),
    ]
    .spacing(10);
    if dirty {
        header = header.push(text(language.text(Text::SceneUnsaved)).size(13).color(colors().warning));
    }
    if let Some(error) = &editor.error {
        header = header.push(text(error.clone()).size(13).color(colors().error));
    }
    if let Some(notice) = &editor.notice {
        header = header.push(text(notice.clone()).size(13).color(colors().success));
    }

    let mut rules = column![text(language.text(Text::ScenePriority)).size(12).color(colors().fg_dim)].spacing(7);
    let profiles = app.launch_settings.profiles.definitions.keys().cloned().collect::<Vec<_>>();
    if profiles.is_empty() {
        rules = rules.push(text(language.text(Text::SceneNoProfiles)).size(13).color(colors().fg_dim));
        rules = rules.push(
            button(text(language.text(Text::CreateProfile)).size(13))
                .on_press(Message::ProfilesPressed)
                .padding([8, 14])
                .style(outlined_button_style),
        );
    } else {
        rules = rules.push(
            button(text(format!("+  {}", language.text(Text::SceneAddRule))).size(13))
                .on_press(Message::SceneAdd)
                .padding([8, 14])
                .style(outlined_button_style),
        );
    }

    for (index, rule) in editor.rules.rules.iter().enumerate() {
        let selected = editor.selected == Some(index);
        let title =
            format!("{:02}   {}{}", index + 1, rule.profile, if selected { "  ◀" } else { "" });
        rules = rules.push(
            button(text(title).size(13))
                .on_press(Message::SceneSelect(index))
                .padding([8, 12])
                .width(Fill)
                .style(if selected { primary_button_style } else { outlined_button_style }),
        );
    }
    if editor.rules.rules.is_empty() {
        rules = rules.push(text(language.text(Text::SceneNoRules)).size(13).color(colors().fg_dim));
    }

    let mut content =
        column![header, divider(), current_status(app), divider(), rules,].spacing(14);

    if let Some(index) = editor.selected {
        if let Some(rule) = editor.rules.rules.get(index) {
            let options = profiles;
            let selected_profile = options.iter().find(|name| *name == &rule.profile).cloned();
            let mut days = column![text(language.text(Text::SceneDays)).size(12).color(colors().fg_dim)].spacing(6);
            for chunk in DAYS.chunks(4) {
                let mut group = row!().spacing(8);
                for &day in chunk {
                    let active = rule.days.contains(&day);
                    group = group.push(
                        checkbox(active)
                            .label(language.scene_day(day))
                            .on_toggle(move |value| Message::SceneDayToggled(day, value))
                            .style(md_checkbox_style),
                    );
                }
                days = days.push(group);
            }
            if rule.days.is_empty() {
                days = days.push(text(language.text(Text::SceneEveryDay)).size(12).color(colors().fg_dim));
            }

            let outputs = known_outputs(app);
            let mut display_conditions =
                column![text(language.text(Text::SceneDisplays)).size(13).color(colors().fg_dim)].spacing(7);
            if outputs.is_empty() {
                display_conditions =
                    display_conditions.push(text(language.text(Text::SceneAnyDisplay)).size(12).color(colors().fg_dim));
            }
            for output in outputs {
                let checked = rule.outputs.contains(&output);
                display_conditions = display_conditions.push(
                    checkbox(checked)
                        .label(output.clone())
                        .on_toggle(move |value| Message::SceneOutputToggled(output.clone(), value))
                        .style(md_checkbox_style),
                );
            }
            let output_name = text_input("DP-1", &editor.output_name_input)
                .on_input(Message::SceneOutputNameChanged)
                .on_submit(Message::SceneAddOutput)
                .padding([10, 10])
                .style(md_text_input_style)
                .width(Fill);
            display_conditions = display_conditions.push(
                row![
                    output_name,
                    button(text(language.text(Text::SceneAddDisplay)).size(12))
                        .on_press(Message::SceneAddOutput)
                        .padding([8, 12])
                        .style(outlined_button_style),
                ]
                .spacing(8),
            );

            let powers = power_options(language);
            let selected_power = powers.iter().find(|option| option.value == rule.power).cloned();
            let appearances = appearance_options(language);
            let selected_appearance =
                appearances.iter().find(|option| option.value == rule.appearance).cloned();
            let can_move_up = index > 0;
            let can_move_down = index + 1 < editor.rules.rules.len();
            let move_up_btn = button(text(language.text(Text::SceneMoveUp)).size(12))
                .padding([6, 10])
                .style(outlined_button_style);
            let move_up_btn = if can_move_up {
                move_up_btn.on_press(Message::SceneMove(MoveDirection::Up))
            } else {
                move_up_btn
            };
            let move_down_btn = button(text(language.text(Text::SceneMoveDown)).size(12))
                .padding([6, 10])
                .style(outlined_button_style);
            let move_down_btn = if can_move_down {
                move_down_btn.on_press(Message::SceneMove(MoveDirection::Down))
            } else {
                move_down_btn
            };
            let mut editor_panel = column![
                row![
                    text(language.text(Text::SceneProfile)).size(15).width(Fill),
                    move_up_btn,
                    move_down_btn,
                ]
                .spacing(5)
                .align_y(iced::Alignment::Center),
                pick_list(options, selected_profile, Message::SceneProfileSelected)
                    .padding([10, 10])
                    .style(md_pick_list_style)
                    .menu_style(md_menu_style)
                    .width(Fill),
                text(language.text(Text::SceneTime)).size(15),
                row![
                    column![
                        text(language.text(Text::SceneStart)).size(12).color(colors().fg_dim),
                        text_input("09:00", rule.start.as_deref().unwrap_or(""))
                            .on_input(Message::SceneStartChanged)
                            .padding([10, 10])
                            .style(md_text_input_style)
                            .width(Fill),
                    ]
                    .spacing(3),
                    column![
                        text(language.text(Text::SceneEnd)).size(12).color(colors().fg_dim),
                        text_input("18:00", rule.end.as_deref().unwrap_or(""))
                            .on_input(Message::SceneEndChanged)
                            .padding([10, 10])
                            .style(md_text_input_style)
                            .width(Fill),
                    ]
                    .spacing(3),
                ]
                .spacing(9),
                button(text(language.text(Text::SceneAllDay)).size(12))
                    .on_press(Message::SceneAllDay)
                    .padding([6, 12])
                    .style(outlined_button_style),
                days,
                text(language.text(Text::ScenePower)).size(13).color(colors().fg_dim),
                pick_list(powers, selected_power, |option| Message::ScenePowerSelected(
                    option.value
                ))
                .padding([10, 10])
                .style(md_pick_list_style)
                .menu_style(md_menu_style)
                .width(Fill),
                text(language.text(Text::SceneAppearance)).size(13).color(colors().fg_dim),
                pick_list(appearances, selected_appearance, |option| {
                    Message::SceneAppearanceSelected(option.value)
                })
                .padding([10, 10])
                .style(md_pick_list_style)
                .menu_style(md_menu_style)
                .width(Fill),
                display_conditions,
                row![
                    button(text(language.text(Text::SceneDuplicate)).size(13))
                        .on_press(Message::SceneDuplicate)
                        .padding([8, 12])
                        .style(outlined_button_style),
                    button(text(language.text(Text::SceneDelete)).size(13))
                        .on_press(Message::ConfirmRequested(
                            crate::domain::ui_state::PendingConfirm::DeleteSceneRule,
                        ))
                        .padding([8, 12])
                        .style(button::danger),
                ]
                .spacing(8),
            ]
            .spacing(9);
            if let Err(error) = editor.rules.validate() {
                editor_panel = editor_panel.push(text(error).size(12).color(colors().error));
            }
            content = content.push(container(editor_panel).padding(14).style(panel_style));
        }
    }

    let actions = vec![
        Localized::new(RuntimeRuleAction::Keep, language.text(Text::RuleKeep)),
        Localized::new(RuntimeRuleAction::Mute, language.text(Text::RuleMute)),
        Localized::new(RuntimeRuleAction::Pause, language.text(Text::RulePause)),
    ];
    let selected_action =
        actions.iter().find(|option| option.value == editor.adaptive.on_battery).cloned();
    content = content.push(
        container(
            column![
                text(language.text(Text::SceneBattery)).size(17),
                text(language.text(Text::SceneBatteryFps)).size(13).color(colors().fg_dim),
                text_input("24", &editor.battery_fps)
                    .on_input(Message::SceneBatteryFpsChanged)
                    .padding([10, 10])
                    .style(md_text_input_style)
                    .width(Fill),
                text(language.text(Text::SceneBatteryAction)).size(13).color(colors().fg_dim),
                pick_list(actions, selected_action, |option| Message::SceneBatteryActionSelected(
                    option.value
                ))
                .padding([10, 10])
                .style(md_pick_list_style)
                .menu_style(md_menu_style)
                .width(Fill),
            ]
            .spacing(9),
        )
        .padding(14)
        .style(panel_style),
    );

    content = content.push(divider()).push(preview(app));

    container(
        scrollable(container(content.spacing(14)).padding(iced::Padding {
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

fn preview(app: &App) -> Element<'_, Message> {
    let editor = &app.scene_editor;
    let language = app.language;
    let days =
        DAYS.iter().map(|&day| Localized::new(day, language.scene_day(day))).collect::<Vec<_>>();
    let selected_day = days.iter().find(|day| day.value == editor.preview_day).cloned();
    let powers = power_options(language);
    let selected_power = powers.iter().find(|p| p.value == editor.preview_power).cloned();
    let appearances = appearance_options(language);
    let selected_appearance =
        appearances.iter().find(|a| a.value == editor.preview_appearance).cloned();
    let matching = match editor.preview() {
        Some((index, profile)) => {
            format!("{} #{:02} · {profile}", language.text(Text::SceneMatch), index + 1)
        }
        None if we_core::config::parse_clock_time(&editor.preview_time).is_none() => {
            language.text(Text::SceneInvalidTime).to_string()
        }
        None => language.text(Text::SceneNoMatch).to_string(),
    };
    let why = editor
        .preview()
        .and_then(|(index, _)| editor.rules.rules.get(index))
        .map(|rule| {
            let time = match (&rule.start, &rule.end) {
                (Some(start), Some(end)) => format!("{start}–{end}"),
                _ => language.text(Text::SceneAllDay).to_string(),
            };
            let weekdays = if rule.days.is_empty() {
                language.text(Text::SceneEveryDay).to_string()
            } else {
                rule.days.iter().map(|day| language.scene_day(*day)).collect::<Vec<_>>().join(" · ")
            };
            let power = match rule.power {
                None => language.text(Text::SceneAny),
                Some(ScenePower::Ac) => language.text(Text::SceneAc),
                Some(ScenePower::Battery) => language.text(Text::SceneBattery),
            };
            let displays = if rule.outputs.is_empty() {
                language.text(Text::SceneAnyDisplay).to_string()
            } else {
                rule.outputs.join(", ")
            };
            format!("{time} · {weekdays} · {power} · {displays}")
        })
        .unwrap_or_default();
    let forecast = match editor.next_transition() {
        Some((offset, minute, index)) => {
            let day = DAYS[(editor.preview_day as usize + offset as usize) % DAYS.len()];
            let day_label =
                if offset == 0 { language.text(Text::SceneToday) } else { language.scene_day(day) };
            let target = index
                .and_then(|index| editor.rules.rules.get(index))
                .map(|rule| rule.profile.as_str())
                .unwrap_or(language.text(Text::SceneNoMatch));
            format!(
                "{}: {day_label} {:02}:{:02} → {target}",
                language.text(Text::SceneNextSwitch),
                minute / 60,
                minute % 60
            )
        }
        None => language.text(Text::SceneNoUpcomingSwitch).to_string(),
    };
    let mut outputs = column![text(language.text(Text::SceneDisplays)).size(12).color(colors().fg_dim)].spacing(6);
    for output in known_outputs(app) {
        let checked = editor.preview_outputs.contains(&output);
        outputs = outputs.push(
            checkbox(checked)
                .label(output.clone())
                .on_toggle(move |value| Message::ScenePreviewOutputToggled(output.clone(), value))
                .style(md_checkbox_style),
        );
    }
    container(
        column![
            text(language.text(Text::ScenePreview)).size(17),
            text(language.text(Text::ScenePreviewHint)).size(12).color(colors().fg_dim),
            row![
                text_input("HH:MM", &editor.preview_time)
                    .on_input(Message::ScenePreviewTimeChanged)
                    .padding([10, 10])
                    .style(md_text_input_style)
                    .width(Fill),
                pick_list(days, selected_day, |day| Message::ScenePreviewDaySelected(day.value))
                    .padding([10, 10])
                    .style(md_pick_list_style)
                    .menu_style(md_menu_style)
                    .width(Fill),
            ]
            .spacing(8),
            pick_list(powers, selected_power, |power| Message::ScenePreviewPowerSelected(
                power.value
            ))
            .padding([10, 10])
            .style(md_pick_list_style)
            .menu_style(md_menu_style)
            .width(Fill),
            pick_list(appearances, selected_appearance, |appearance| {
                Message::ScenePreviewAppearanceSelected(appearance.value)
            })
            .padding([10, 10])
            .style(md_pick_list_style)
            .menu_style(md_menu_style)
            .width(Fill),
            outputs,
            text(matching).size(13),
            text(why).size(11).color(colors().fg_dim),
            text(forecast).size(12).color(colors().fg_dim),
        ]
        .spacing(9),
    )
    .padding(14)
    .style(panel_style)
    .into()
}

fn current_status(app: &App) -> Element<'_, Message> {
    let language = app.language;
    let mut lines = column![text(language.text(Text::SceneCurrent)).size(17)].spacing(6);
    if let RuntimeStatus::Raw(raw) = &app.runtime_status {
        if let Ok(value) = toml::from_str::<toml::Value>(raw) {
            if let Some(status) = value.get("scene_runtime") {
                if let Some(profile) = status
                    .get("matched_profile")
                    .and_then(toml::Value::as_str)
                    .filter(|name| !name.is_empty())
                {
                    let label = if let Some(index) =
                        status.get("matched_rule").and_then(toml::Value::as_integer)
                    {
                        format!("{}: #{index:02} · {profile}", language.text(Text::SceneMatch))
                    } else {
                        format!("{}: {profile}", language.text(Text::SceneMatch))
                    };
                    lines = lines.push(text(label).size(12));
                }
                for (key, name) in [
                    ("active_profile", language.text(Text::SceneProfile)),
                    ("last_error", language.text(Text::SceneError)),
                ] {
                    if let Some(value) =
                        status.get(key).and_then(toml::Value::as_str).filter(|v| !v.is_empty())
                    {
                        lines = lines.push(text(format!("{name}: {value}")).size(12));
                    }
                }
                if status.get("manual_override").and_then(toml::Value::as_bool) == Some(true) {
                    lines = lines.push(text(language.text(Text::SceneManualOverride)).size(12));
                }
                if let Some(power) = value
                    .get("integration_runtime")
                    .and_then(|v| v.get("power_state"))
                    .and_then(toml::Value::as_str)
                {
                    let label = match power {
                        "ac" => language.text(Text::SceneAc),
                        "battery" => language.text(Text::SceneBattery),
                        _ => language.text(Text::ScenePowerUnknown),
                    };
                    lines = lines.push(
                        text(format!("{}: {label}", language.text(Text::ScenePower))).size(12),
                    );
                }
                if let Some(cap) = value
                    .get("integration_runtime")
                    .and_then(|v| v.get("adaptive_fps_cap"))
                    .and_then(toml::Value::as_integer)
                {
                    lines = lines.push(
                        text(format!("{}: {cap} FPS", language.text(Text::SceneAppliedBatteryFps)))
                            .size(12),
                    );
                }
                return container(lines).padding(14).style(panel_style).into();
            }
        }
    }
    container(lines.push(text(language.text(Text::SceneStatusUnavailable)).size(12)))
        .padding(14)
        .style(panel_style)
        .into()
}

fn divider() -> Element<'static, Message> {
    container(text(""))
        .width(Fill)
        .height(1)
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(colors().border)),
            ..Default::default()
        })
        .into()
}

fn panel_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(colors().card_bg)),
        border: Border { radius: 12.0.into(), width: 1.0, color: colors().border },
        ..Default::default()
    }
}
