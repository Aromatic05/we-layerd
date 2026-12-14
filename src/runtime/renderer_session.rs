#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::ffi::c_void;
#[cfg(unix)]
use std::os::fd::RawFd;
use std::path::Path;

use anyhow::{Context, Result};
#[cfg(unix)]
use we_renderer::Frame;
use we_renderer::{
    MediaState, RenderConfig, RendererDiagnostics, RendererLibrary, RuntimeSettings, Session,
    Source,
};

pub(crate) struct RendererSession {
    pub(crate) session: Session,
    pub(crate) _library: RendererLibrary,
}

impl RendererSession {
    pub(crate) fn create(library_path: &Path, cache_path: Option<&Path>) -> Result<Self> {
        let library = RendererLibrary::load(library_path).with_context(|| {
            format!("failed to load renderer library {}", library_path.display())
        })?;
        let session =
            library.create_session(cache_path).context("failed to create renderer session")?;
        Ok(Self { session, _library: library })
    }

    pub(crate) fn supports_media_state(&self) -> bool {
        self._library.supports_media_state()
    }

    pub(crate) fn supports_audio_samples(&self) -> bool {
        self._library.supports_audio_samples()
    }

    pub(crate) fn set_source(&mut self, source: Source) -> Result<()> {
        self.session.set_source(&source).context("failed to set renderer source")
    }

    #[cfg(unix)]
    pub(crate) fn frame_ready_fd(&self) -> Result<RawFd> {
        self.session.frame_ready_fd().context("failed to get renderer frame-ready fd")
    }

    pub(crate) fn set_dmabuf_formats(&mut self, formats: &[(u32, u64)]) -> Result<()> {
        self.session.set_dmabuf_formats(formats).context("failed to set renderer DMA-BUF formats")
    }

    #[cfg(target_os = "macos")]
    pub(crate) unsafe fn set_metal_layer(&mut self, ca_metal_layer: *mut c_void) -> Result<()> {
        self.session
            .set_metal_layer(ca_metal_layer)
            .context("failed to bind CAMetalLayer to renderer session")
    }

    #[cfg(target_os = "windows")]
    pub(crate) unsafe fn set_win32_window(
        &mut self,
        hwnd: *mut c_void,
        hinstance: *mut c_void,
    ) -> Result<()> {
        self.session
            .set_win32_window(hwnd, hinstance)
            .context("failed to bind Win32 HWND to renderer session")
    }

    pub(crate) fn configure(&mut self, config: RenderConfig) -> Result<()> {
        match self.session.configure(config) {
            Ok(()) => Ok(()),
            Err(error) => {
                let diagnostic_detail = self
                    .session
                    .diagnostics()
                    .ok()
                    .map(|diagnostics| {
                        diagnostics
                            .entries
                            .into_iter()
                            .filter(|entry| {
                                matches!(
                                    entry.severity,
                                    we_renderer::DiagnosticSeverity::Warning
                                        | we_renderer::DiagnosticSeverity::Error
                                )
                            })
                            .map(|entry| format!("{}: {}", entry.source, entry.message))
                            .collect::<Vec<_>>()
                            .join("; ")
                    })
                    .filter(|detail| !detail.is_empty());
                let context = diagnostic_detail
                    .map(|detail| {
                        format!("failed to set render config; renderer diagnostics: {detail}")
                    })
                    .unwrap_or_else(|| "failed to set render config".to_string());
                Err(anyhow::Error::new(error).context(context))
            }
        }
    }

    pub(crate) fn resize_output(&mut self, width: u32, height: u32) -> Result<()> {
        self.session.resize_output(width, height).context("failed to resize renderer output")
    }

    pub(crate) fn play(&mut self) -> Result<()> {
        self.session.play().context("failed to start renderer session")
    }

    pub(crate) fn pause(&mut self) {
        let _ = self.session.pause();
    }

    pub(crate) fn resume(&mut self) {
        let _ = self.session.play();
    }

    pub(crate) fn stop(mut self) {
        let _ = self.session.stop();
    }

    pub(crate) fn tick(&mut self) -> Result<()> {
        self.session.tick().context("renderer tick failed")
    }

    #[cfg(unix)]
    pub(crate) fn acquire_frame(&mut self, reusable_buffer_mask: u32) -> Result<Option<Frame>> {
        self.session
            .acquire_frame_with_reusable_buffers(reusable_buffer_mask)
            .context("failed to acquire frame")
    }

    pub(crate) fn diagnostics(&self) -> Result<RendererDiagnostics> {
        self.session.diagnostics().context("failed to read renderer diagnostics")
    }

    pub(crate) fn set_media_state(&mut self, media: &MediaState) -> Result<bool> {
        match self.session.set_media_state(media) {
            Ok(()) => Ok(true),
            Err(we_renderer::Error::MediaUnavailable) => Ok(false),
            Err(error) => Err(error).context("failed to update renderer media state"),
        }
    }

    pub(crate) fn push_audio_samples(&mut self, samples: &[f32]) -> Result<bool> {
        match self.session.push_audio_samples(samples) {
            Ok(()) => Ok(true),
            Err(we_renderer::Error::AudioSamplesUnavailable) => Ok(false),
            Err(error) => Err(error).context("failed to update renderer audio spectrum"),
        }
    }

    pub(crate) fn set_muted(&mut self, muted: bool) -> Result<()> {
        self.apply_runtime_settings(RuntimeSettings {
            muted: Some(muted),
            ..RuntimeSettings::default()
        })
        .context("failed to update renderer mute state")
    }

    pub(crate) fn apply_runtime_settings(&mut self, settings: RuntimeSettings) -> Result<()> {
        self.session
            .apply_runtime_settings(settings)
            .context("failed to apply live renderer runtime settings")
    }

    pub(crate) fn set_user_properties_json(&mut self, properties_json: &str) -> Result<()> {
        self.session
            .set_user_properties_json(properties_json)
            .context("failed to apply live wallpaper user properties")
    }
}
