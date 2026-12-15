use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(name = "we-layerd", version, about = "Wallpaper Engine layer daemon")]
pub struct Cli {
    /// Increase log verbosity (-v for debug, -vv for trace)
    #[arg(short = 'v', long = "verbose", global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,
    /// Explicit tracing log level (error, warn, info, debug, trace)
    #[arg(long = "log-level", global = true)]
    pub log_level: Option<String>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run daemon with a configuration file
    Run {
        /// Path to TOML config file (defaults to user config path if present)
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Reconfigure a running daemon with a new renderer-native config
    Switch {
        /// Path to TOML config file
        #[arg(long)]
        config: PathBuf,
    },
    /// Reload scene automation and power policy without changing live wallpaper playback
    ReloadScenes {
        /// Path to updated TOML configuration
        #[arg(long)]
        config: PathBuf,
    },
    /// Print environment diagnostics
    Doctor {
        /// Path to TOML config file
        #[arg(long)]
        config: Option<PathBuf>,
        /// Emit structured JSON instead of line-oriented text
        #[arg(long)]
        json: bool,
    },
    /// Print the effective config as TOML (or JSON with --json)
    PrintConfig {
        /// Path to TOML config file (defaults to user config path if present)
        #[arg(long)]
        config: Option<PathBuf>,
        /// Emit effective configuration as JSON
        #[arg(long)]
        json: bool,
    },
    /// Print compositor output names as JSON
    Outputs {
        /// Also print each output's rotated on-screen size as JSON objects
        #[arg(long)]
        geometry: bool,
    },
    /// Send control command to a running daemon
    Ctl {
        #[arg(value_enum)]
        action: ControlAction,
        /// Emit structured JSON output (supported for `status`)
        #[arg(long)]
        json: bool,
    },
    /// Control daemon-managed playlists
    Playlist {
        #[command(subcommand)]
        action: PlaylistAction,
    },
    /// Apply a saved multi-output profile
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ControlAction {
    Stop,
    Pause,
    Resume,
    Mute,
    Unmute,
    Reload,
    Status,
}

#[derive(Debug, Clone, Subcommand)]
pub enum PlaylistAction {
    /// Start a named playlist
    Play {
        name: String,
        /// Restrict the action to one Wayland output
        #[arg(long)]
        output: Option<String>,
    },
    /// Advance to the next playable entry
    Next {
        /// Restrict the action to one Wayland output
        #[arg(long)]
        output: Option<String>,
    },
    /// Return to the previous playable entry
    Previous {
        /// Restrict the action to one Wayland output
        #[arg(long)]
        output: Option<String>,
    },
    /// Stop playlist progression while leaving the current wallpaper running
    Stop {
        /// Restrict the action to one Wayland output
        #[arg(long)]
        output: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum ProfileAction {
    /// Apply a named saved output profile
    Apply { name: String },
}
