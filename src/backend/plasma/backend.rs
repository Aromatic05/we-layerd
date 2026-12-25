use anyhow::Result;

use crate::{
    backend::traits::{BackendCapabilities, BackendContext, BackendKind, WallpaperBackend},
    ipc::RuntimeLoopExit,
};

#[derive(Default)]
pub(crate) struct PlasmaBackend;

impl WallpaperBackend for PlasmaBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Plasma
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            supports_dmabuf: true,
            supports_shm: true,
            supports_pointer_input: true,
            needs_external_extension: true,
            owns_wayland_surface: false,
        }
    }

    fn run(&mut self, ctx: BackendContext<'_>) -> Result<RuntimeLoopExit> {
        super::server::run(ctx)
    }
}
