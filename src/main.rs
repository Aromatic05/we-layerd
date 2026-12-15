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
