mod app;
mod backend;
mod cli;
mod config;
mod hooks;
mod ipc;
mod logging;
mod runtime;

use anyhow::Result;
use clap::Parser;
use cli::{Cli, Command, ControlAction, PlaylistAction, ProfileAction};
use ipc::{ControlCommand, OutputPlaylistAction, PlaylistCommand, ProfileCommand};

fn resolve_default_config_path(explicit: Option<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    if explicit.is_some() {
        return explicit;
    }
    we_core::steam::default_config_path().filter(|path| path.is_file())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    logging::init(cli.log_level.as_deref(), cli.verbose);

    match cli.command {
        Command::Run { config } => {
            let resolved = resolve_default_config_path(config);
            app::run(resolved.as_deref())
        }
        Command::Switch { config } => ipc::send_switch_config(&config),
        Command::ReloadScenes { config } => ipc::send_reload_scene_config(&config),
        Command::Doctor { config, json } => app::doctor(config.as_deref(), json),
        Command::PrintConfig { config, json } => {
            let resolved = resolve_default_config_path(config);
            let cfg = config::Config::load(resolved.as_deref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&cfg)?);
            } else {
                println!("{}", cfg.to_toml_pretty()?);
            }
            Ok(())
        }
        Command::Outputs { geometry: false } => {
            #[cfg(target_os = "linux")]
            let names = backend::wayland_common::outputs::list_output_names()?;
            #[cfg(target_os = "macos")]
            let names = backend::macos::outputs::list_output_names()?;
            #[cfg(target_os = "windows")]
            let names = backend::windows::outputs::list_output_names()?;
            println!(
                "{}",
                serde_json::to_string(&names)?
            );
            Ok(())
        }
        Command::Outputs { geometry: true } => {
            #[cfg(target_os = "linux")]
            let geometry = backend::wayland_common::outputs::list_output_geometry()?;
            #[cfg(target_os = "macos")]
            let geometry = backend::macos::outputs::list_output_geometry()?;
            #[cfg(target_os = "windows")]
            let geometry = backend::windows::outputs::list_output_geometry()?;
            println!(
                "{}",
                serde_json::to_string(&geometry)?
            );
            Ok(())
        }
        Command::Ctl { action, json } => match action {
            ControlAction::Stop => ipc::send_command(ControlCommand::Stop),
            ControlAction::Pause => ipc::send_command(ControlCommand::Pause),
            ControlAction::Resume => ipc::send_command(ControlCommand::Resume),
            ControlAction::Mute => ipc::send_command(ControlCommand::Mute),
            ControlAction::Unmute => ipc::send_command(ControlCommand::Unmute),
            ControlAction::Reload => ipc::send_command(ControlCommand::Reload),
            ControlAction::Status => {
                let raw = ipc::request_running_config()?;
                if json {
                    let parsed: toml::Value = toml::from_str(&raw)?;
                    println!("{}", serde_json::to_string_pretty(&parsed)?);
                } else {
                    println!("{raw}");
                }
                Ok(())
            }
        },
        Command::Playlist { action } => {
            let command = match action {
                PlaylistAction::Play { name, output } => match output {
                    Some(output) => {
                        PlaylistCommand::Output { output, action: OutputPlaylistAction::Play(name) }
                    }
                    None => PlaylistCommand::Play(name),
                },
                PlaylistAction::Next { output } => match output {
                    Some(output) => {
                        PlaylistCommand::Output { output, action: OutputPlaylistAction::Next }
                    }
                    None => PlaylistCommand::Next,
                },
                PlaylistAction::Previous { output } => match output {
                    Some(output) => {
                        PlaylistCommand::Output { output, action: OutputPlaylistAction::Previous }
                    }
                    None => PlaylistCommand::Previous,
                },
                PlaylistAction::Stop { output } => match output {
                    Some(output) => {
                        PlaylistCommand::Output { output, action: OutputPlaylistAction::Stop }
                    }
                    None => PlaylistCommand::Stop,
                },
            };
            ipc::send_playlist_command(&command)
        }
        Command::Profile { action } => match action {
            ProfileAction::Apply { name } => {
                ipc::send_profile_command(&ProfileCommand::Apply(name))
            }
        },
    }
}

#[cfg(test)]
mod windows_icon_tests {
    include!("../windows/ico_to_res.rs");

    #[test]
    fn windows_ico_compiles_into_valid_aligned_win32_res() {
        let ico = include_bytes!("../windows/we-gui.ico");
        let res = compile_ico_to_res(ico).expect("windows/we-gui.ico must compile into .res");
        assert_eq!(res.len() % 4, 0, ".res file must be 4-byte aligned");
        // Verify 32-byte Win32 .res signature header.
        assert_eq!(&res[0..8], &[0, 0, 0, 0, 32, 0, 0, 0]);
        assert_eq!(&res[8..16], &[0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0]);

        // Walk all resource entries and check RT_ICON (3) and RT_GROUP_ICON (14).
        let mut offset = 32usize;
        let mut icon_ids = Vec::new();
        let mut group_icon_payload = None;
        while offset < res.len() {
            let data_size = u32::from_le_bytes(res[offset..offset + 4].try_into().unwrap()) as usize;
            let header_size =
                u32::from_le_bytes(res[offset + 4..offset + 8].try_into().unwrap()) as usize;
            assert_eq!(header_size, 32);
            let res_type = u16::from_le_bytes([res[offset + 10], res[offset + 11]]);
            let res_id = u16::from_le_bytes([res[offset + 14], res[offset + 15]]);
            let payload_start = offset + header_size;
            let payload_end = payload_start + data_size;
            assert!(payload_end <= res.len());
            match res_type {
                3 => icon_ids.push(res_id),
                14 => {
                    assert_eq!(res_id, 1);
                    group_icon_payload = Some(&res[payload_start..payload_end]);
                }
                other => panic!("unexpected resource type {other}"),
            }
            offset = (payload_end + 3) & !3;
        }
        assert_eq!(offset, res.len());
        assert_eq!(icon_ids, vec![1, 2, 3, 4, 5, 6, 7]);
        let group = group_icon_payload.expect("RT_GROUP_ICON entry must be present");
        assert_eq!(u16::from_le_bytes([group[4], group[5]]), 7);
        assert_eq!(group.len(), 6 + 7 * 14);
    }
}
