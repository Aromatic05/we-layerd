use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Once,
    },
};

use anyhow::{Context, Result};
use tracing::{info, warn};
use we_core::wallpaper::settings::WallpaperFillMode;
use windows::{
    core::{implement, Interface, BSTR},
    Win32::{
        Foundation::{HWND, RECT},
        Media::MediaFoundation::{
            CLSID_MFMediaEngineClassFactory, IMFMediaEngine, IMFMediaEngineClassFactory,
            IMFMediaEngineEx, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, MFARGB,
            MFCreateAttributes, MFStartup, MFVideoNormalizedRect, MFSTARTUP_NOSOCKET,
            MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_EVENT_ERROR,
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA, MF_MEDIA_ENGINE_EVENT_PLAYING,
            MF_MEDIA_ENGINE_PLAYBACK_HWND, MF_VERSION,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
        },
        UI::WindowsAndMessaging::GetClientRect,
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
    hwnd: isize,
    ready: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    fill_mode: WallpaperFillMode,
    last_stream_geometry: Option<(i32, i32, u32, u32, WallpaperFillMode)>,
}

impl WindowsVideoPlayer {
    pub(crate) fn new(
        hwnd: isize,
        file_path: &Path,
        volume: f32,
        muted: bool,
        speed: f32,
        fill_mode: WallpaperFillMode,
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
            hwnd,
            ready,
            failed,
            fill_mode,
            last_stream_geometry: None,
        })
    }

    pub(crate) fn set_fill_mode(&mut self, fill_mode: WallpaperFillMode) {
        if self.fill_mode != fill_mode {
            self.fill_mode = fill_mode;
            self.last_stream_geometry = None;
        }
    }

    /// Ensures the Media Foundation HWND presenter scales the video according to `fill_mode`.
    pub(crate) fn sync_video_stream(&mut self) {
        let mut dst = RECT::default();
        let got_rect = unsafe { GetClientRect(HWND(self.hwnd as *mut core::ffi::c_void), &mut dst).is_ok() };
        if !got_rect {
            return;
        }
        let dst_w = (dst.right - dst.left).max(0);
        let dst_h = (dst.bottom - dst.top).max(0);
        if dst_w == 0 || dst_h == 0 {
            return;
        }

        let mut vw: u32 = 0;
        let mut vh: u32 = 0;
        if unsafe { self.engine.GetNativeVideoSize(Some(&mut vw), Some(&mut vh)) }.is_err()
            || vw == 0
            || vh == 0
        {
            return;
        }

        let geom = (dst_w, dst_h, vw, vh, self.fill_mode);
        if self.last_stream_geometry == Some(geom) {
            return;
        }

        let video_aspect = vw as f64 / vh as f64;
        let dst_aspect = dst_w as f64 / dst_h as f64;
        let (src, target_rect) = match self.fill_mode {
            WallpaperFillMode::Cover => {
                let src = if video_aspect > dst_aspect {
                    let keep = (dst_aspect / video_aspect).clamp(0.01, 1.0) as f32;
                    let margin = (1.0 - keep) * 0.5;
                    MFVideoNormalizedRect {
                        left: margin,
                        top: 0.0,
                        right: 1.0 - margin,
                        bottom: 1.0,
                    }
                } else {
                    let keep = (video_aspect / dst_aspect).clamp(0.01, 1.0) as f32;
                    let margin = (1.0 - keep) * 0.5;
                    MFVideoNormalizedRect {
                        left: 0.0,
                        top: margin,
                        right: 1.0,
                        bottom: 1.0 - margin,
                    }
                };
                (src, dst)
            }
            WallpaperFillMode::Fit => {
                let (fit_w, fit_h) = if video_aspect > dst_aspect {
                    (dst_w, ((dst_w as f64 / video_aspect).round() as i32).clamp(1, dst_h))
                } else {
                    (((dst_h as f64 * video_aspect).round() as i32).clamp(1, dst_w), dst_h)
                };
                let left = dst.left + (dst_w - fit_w) / 2;
                let top = dst.top + (dst_h - fit_h) / 2;
                (
                    MFVideoNormalizedRect { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 },
                    RECT { left, top, right: left + fit_w, bottom: top + fit_h },
                )
            }
            WallpaperFillMode::Stretch => (
                MFVideoNormalizedRect { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 },
                dst,
            ),
            WallpaperFillMode::Center => {
                let cw = (vw as i32).min(dst_w).max(1);
                let ch = (vh as i32).min(dst_h).max(1);
                let left = dst.left + (dst_w - cw) / 2;
                let top = dst.top + (dst_h - ch) / 2;
                (
                    MFVideoNormalizedRect { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 },
                    RECT { left, top, right: left + cw, bottom: top + ch },
                )
            }
        };
        let border = MFARGB {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbAlpha: 255,
        };

        if let Ok(engine_ex) = self.engine.cast::<IMFMediaEngineEx>() {
            let res = unsafe {
                engine_ex.UpdateVideoStream(Some(&src), Some(&target_rect), Some(&border))
            };
            if let Err(err) = res {
                warn!(error = %err, vw, vh, dst_w, dst_h, "IMFMediaEngineEx::UpdateVideoStream failed");
            } else {
                info!(vw, vh, dst_w, dst_h, fill_mode = ?self.fill_mode, "updated Windows video stream scaling");
                self.last_stream_geometry = Some(geom);
            }
        }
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
