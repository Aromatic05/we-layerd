use std::sync::{atomic::AtomicBool, mpsc, Arc, Mutex};

use anyhow::Result;

use crate::{
    config::Config,
    ipc::{ControlCommand, OutputPlaylistRequest, RuntimeLoopExit},
    runtime::{
        integrations::HostIntegrations, playlist::OutputPlaylistStateStore,
        status::RuntimeStatusSnapshot,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    LayerShell,
    Gnome,
    #[cfg(target_os = "macos")]
    Macos,
    #[cfg(target_os = "windows")]
    Windows,
}

impl BackendKind {
    pub fn as_config_str(self) -> &'static str {
        match self {
            Self::LayerShell => "layer_shell",
            Self::Gnome => "gnome",
            #[cfg(target_os = "macos")]
            Self::Macos => "macos",
            #[cfg(target_os = "windows")]
            Self::Windows => "windows",
        }
    }

    /// Both backends run one isolated renderer worker per named output: layer-shell
    /// surfaces directly, GNOME through per-output windows pinned by the extension.
    pub fn supports_multi_output(self) -> bool {
        match self {
            Self::LayerShell | Self::Gnome => true,
            #[cfg(target_os = "macos")]
            Self::Macos => true,
            #[cfg(target_os = "windows")]
            Self::Windows => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub supports_dmabuf: bool,
    pub supports_shm: bool,
    pub supports_pointer_input: bool,
    pub needs_external_extension: bool,
    pub owns_wayland_surface: bool,
}

pub struct BackendContext<'a> {
    pub cfg: &'a Config,
    pub desired_cfg: Arc<Mutex<Config>>,
    pub shutdown_requested: Arc<AtomicBool>,
    pub host_integrations: HostIntegrations,
    pub control_rx: &'a mpsc::Receiver<ControlCommand>,
    pub output_playlist_rx: Option<&'a mpsc::Receiver<OutputPlaylistRequest>>,
    pub output_playlist_state: OutputPlaylistStateStore,
    pub status_sink: &'a mut dyn FnMut(RuntimeStatusSnapshot),
}

pub trait WallpaperBackend {
    fn kind(&self) -> BackendKind;
    fn capabilities(&self) -> BackendCapabilities;
    fn run(&mut self, ctx: BackendContext<'_>) -> Result<RuntimeLoopExit>;
}
