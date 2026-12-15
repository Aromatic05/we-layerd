use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Once,
    },
};

use anyhow::{Context, Result};
use tracing::{info, warn};
use windows::{
    core::{implement, BSTR},
    Win32::{
        Media::MediaFoundation::{
            CLSID_MFMediaEngineClassFactory, IMFMediaEngine, IMFMediaEngineClassFactory,
            IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, MFCreateAttributes, MFStartup,
            MFSTARTUP_NOSOCKET, MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_EVENT_ERROR,
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA, MF_MEDIA_ENGINE_EVENT_PLAYING,
            MF_MEDIA_ENGINE_PLAYBACK_HWND, MF_VERSION,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
        },
    },
};

static MF_INIT: Once = Once::new();

fn ensure_mf_started() {
    MF_INIT.call_once(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Err(err) = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) {
            warn!(error = %err, "MFStartup failed");
        }
    });
}

#[implement(IMFMediaEngineNotify)]
struct MediaEngineNotify {
    ready: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

impl IMFMediaEngineNotify_Impl for MediaEngineNotify_Impl {
    fn EventNotify(&self, event: u32, param1: usize, param2: u32) -> windows::core::Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32
            || event == MF_MEDIA_ENGINE_EVENT_PLAYING.0 as u32
        {
            self.ready.store(true, Ordering::Relaxed);
            info!(event, "Windows Media Foundation video wallpaper ready/playing");
        } else if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.failed.store(true, Ordering::Relaxed);
            warn!(
                param1,
                param2, "Windows Media Foundation reported video playback error"
            );
        }
        Ok(())
    }
}

pub(crate) struct WindowsVideoPlayer {
    engine: IMFMediaEngine,
    _notify: IMFMediaEngineNotify,
    ready: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

impl WindowsVideoPlayer {
    pub(crate) fn new(
        hwnd: isize,
        file_path: &Path,
        volume: f32,
        muted: bool,
        speed: f32,
    ) -> Result<Self> {
        ensure_mf_started();

        let ready = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let notify: IMFMediaEngineNotify = MediaEngineNotify {
            ready: Arc::clone(&ready),
            failed: Arc::clone(&failed),
        }
        .into();

        let engine: IMFMediaEngine = unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 2)
                .context("MFCreateAttributes failed for video player")?;
            let attrs = attrs.context("MFCreateAttributes returned null")?;
            attrs
                .SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)
                .context("failed to set MF_MEDIA_ENGINE_CALLBACK")?;
            attrs
                .SetUINT64(&MF_MEDIA_ENGINE_PLAYBACK_HWND, hwnd as usize as u64)
                .context("failed to set MF_MEDIA_ENGINE_PLAYBACK_HWND")?;

            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)
                    .context("CoCreateInstance(CLSID_MFMediaEngineClassFactory) failed")?;
            factory
                .CreateInstance(0, &attrs)
                .context("IMFMediaEngineClassFactory::CreateInstance failed")?
        };

        unsafe {
            let _ = engine.SetAutoPlay(true);
            let _ = engine.SetLoop(true);
            let _ = engine.SetVolume(f64::from(volume.clamp(0.0, 1.0)));
            let _ = engine.SetMuted(muted);
            let clamped_speed = f64::from(speed.clamp(0.1, 4.0));
            let _ = engine.SetDefaultPlaybackRate(clamped_speed);
            let _ = engine.SetPlaybackRate(clamped_speed);

            let win_path = file_path.to_string_lossy().replace('/', "\\");
            let source = BSTR::from(win_path.as_str());
            engine
                .SetSource(&source)
                .with_context(|| format!("IMFMediaEngine::SetSource failed for {}", file_path.display()))?;
            let _ = engine.Play();
        }

        info!(
            file = %file_path.display(),
            hwnd = format_args!("0x{:x}", hwnd as usize),
            "started Windows Media Foundation video wallpaper"
        );

        Ok(Self {
            engine,
            _notify: notify,
            ready,
            failed,
        })
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        unsafe {
            if paused {
                let _ = self.engine.Pause();
            } else {
                let _ = self.engine.Play();
            }
        }
    }

    pub(crate) fn set_muted(&self, muted: bool) {
        unsafe {
            let _ = self.engine.SetMuted(muted);
        }
    }

    pub(crate) fn set_volume(&self, volume: f32) {
        unsafe {
            let _ = self.engine.SetVolume(f64::from(volume.clamp(0.0, 1.0)));
        }
    }

    pub(crate) fn set_speed(&self, speed: f32) {
        unsafe {
            let _ = self.engine.SetPlaybackRate(f64::from(speed.clamp(0.1, 4.0)));
        }
    }

    pub(crate) fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Relaxed) && !self.failed.load(Ordering::Relaxed)
    }
}

impl Drop for WindowsVideoPlayer {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Pause();
            let _ = self.engine.Shutdown();
        }
    }
}
