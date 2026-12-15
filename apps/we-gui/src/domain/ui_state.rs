use std::time::Duration;

use iced::widget::image;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Pane {
    Library,
    Sidebar,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum MainView {
    #[default]
    Library,
    Workshop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sidebar {
    Detail,
    Settings,
    Playlist,
    Profile,
    Scenes,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    #[default]
    General,
    Integrations,
    Diagnostics,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PendingConfirm {
    ResetProperties,
    DeletePlaylist(String),
    DeleteProfile(String),
    DeleteSceneRule,
}

#[derive(Debug, Clone)]
pub(crate) struct GifFrame {
    pub handle: image::Handle,
    pub decoded_bytes: usize,
    pub delay: Duration,
}

#[derive(Debug, Clone)]
pub(crate) struct AnimatedPreview {
    pub frames: Vec<GifFrame>,
    pub current: usize,
    pub elapsed: Duration,
}
