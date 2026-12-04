use std::{
    fs::File,
    io::Write,
    os::fd::AsFd,
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, Instant},
};

use wayland_client::{
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_shm::{self, WlShm},
        wl_subcompositor::WlSubcompositor,
        wl_subsurface::WlSubsurface,
        wl_surface::WlSurface,
    },
    QueueHandle,
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use we_core::config::TransitionMode;

use super::state::LayerShellState;

pub(super) const MIN_TRANSITION_DURATION_MS: u32 = 50;
pub(super) const MAX_TRANSITION_DURATION_MS: u32 = 5000;

/// Drives a smooth fade-in transition starting from the first presented frame of a wallpaper.
#[derive(Debug, Clone)]
pub(super) struct FadeTransition {
    duration: Duration,
    started_at: Option<Instant>,
    completed: bool,
}

impl FadeTransition {
    pub(super) fn from_config(mode: TransitionMode, duration_ms: u32) -> Option<Self> {
        match mode {
            TransitionMode::None => None,
            TransitionMode::Fade => Some(Self::new(Duration::from_millis(u64::from(
                duration_ms.clamp(MIN_TRANSITION_DURATION_MS, MAX_TRANSITION_DURATION_MS),
            )))),
        }
    }

    pub(super) fn new(duration: Duration) -> Self {
        Self {
            duration: duration.max(Duration::from_millis(1)),
            started_at: None,
            completed: false,
        }
    }

    pub(super) fn is_active(&self) -> bool {
        !self.completed
    }

    /// Cubic ease-out opacity in `[0.0, 1.0]`. Anchors `started_at` on the first sample so
    /// slow wallpaper loads never skip the animation before frame 1 appears.
    pub(super) fn sample_opacity(&mut self, now: Instant) -> f64 {
        if self.completed {
            return 1.0;
        }
        let started_at = *self.started_at.get_or_insert(now);
        let linear = (now.saturating_duration_since(started_at).as_secs_f64()
            / self.duration.as_secs_f64())
        .clamp(0.0, 1.0);
        if linear >= 1.0 {
            self.completed = true;
            return 1.0;
        }
        let inv = 1.0 - linear;
        1.0 - inv * inv * inv
    }

    pub(super) fn sample_alpha_multiplier(&mut self, now: Instant) -> u32 {
        let opacity = self.sample_opacity(now);
        if opacity >= 1.0 {
            u32::MAX
        } else {
            (opacity * f64::from(u32::MAX)).round().clamp(0.0, f64::from(u32::MAX)) as u32
        }
    }

    pub(super) fn sample_overlay_alpha(&mut self, now: Instant) -> u8 {
        let opacity = self.sample_opacity(now);
        ((1.0 - opacity) * 255.0).round().clamp(0.0, 255.0) as u8
    }
}

/// Universal Wayland fade overlay using a 1x1 ARGB8888 subsurface scaled via `wp_viewport`.
/// Used automatically when the compositor does not expose `wp_alpha_modifier_v1`.
pub(super) struct FadeOverlay {
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: Option<WpViewport>,
    buffer: Option<WlBuffer>,
    last_alpha: Option<u8>,
    last_size: (u32, u32),
}

impl FadeOverlay {
    pub(super) fn create(
        compositor: &WlCompositor,
        subcompositor: &WlSubcompositor,
        parent: &WlSurface,
        viewporter: Option<&WpViewporter>,
        qh: &QueueHandle<LayerShellState>,
    ) -> Self {
        let surface = compositor.create_surface(qh, ());
        // Empty input region ensures pointer events pass straight through to the wallpaper.
        let empty = compositor.create_region(qh, ());
        surface.set_input_region(Some(&empty));
        empty.destroy();

        let subsurface = subcompositor.get_subsurface(&surface, parent, qh, ());
        subsurface.set_position(0, 0);
        subsurface.place_above(parent);
        subsurface.set_desync();
        let viewport = viewporter.map(|vp| vp.get_viewport(&surface, qh, ()));

        Self { surface, subsurface, viewport, buffer: None, last_alpha: None, last_size: (0, 0) }
    }

    pub(super) fn update(
        &mut self,
        shm: &WlShm,
        qh: &QueueHandle<LayerShellState>,
        width: u32,
        height: u32,
        alpha: u8,
    ) {
        if alpha == 0 {
            if self.last_alpha != Some(0) {
                self.surface.attach(None, 0, 0);
                self.surface.commit();
                if let Some(buffer) = self.buffer.take() {
                    buffer.destroy();
                }
                self.last_alpha = Some(0);
            }
            return;
        }
        let size = (width.max(1), height.max(1));
        if self.last_alpha == Some(alpha) && self.last_size == size {
            return;
        }
        let Some(buffer) = create_solid_black_shm_buffer(shm, qh, alpha) else {
            return;
        };
        if let Some(viewport) = &self.viewport {
            viewport.set_source(0.0, 0.0, 1.0, 1.0);
            viewport.set_destination(size.0 as i32, size.1 as i32);
        }
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.damage(0, 0, size.0 as i32, size.1 as i32);
        self.surface.commit();
        if let Some(old) = self.buffer.replace(buffer) {
            old.destroy();
        }
        self.last_alpha = Some(alpha);
        self.last_size = size;
    }

    pub(super) fn detach(&mut self) {
        self.surface.attach(None, 0, 0);
        self.surface.commit();
        if let Some(buffer) = self.buffer.take() {
            buffer.destroy();
        }
        self.last_alpha = Some(0);
    }
}

impl Drop for FadeOverlay {
    fn drop(&mut self) {
        if let Some(buffer) = self.buffer.take() {
            buffer.destroy();
        }
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
        self.subsurface.destroy();
        self.surface.destroy();
    }
}

fn create_solid_black_shm_buffer(
    shm: &WlShm,
    qh: &QueueHandle<LayerShellState>,
    alpha: u8,
) -> Option<WlBuffer> {
    let mut file = create_shm_file()?;
    // Premultiplied ARGB8888 in little-endian memory order: [B, G, R, A].
    let pixel = [0_u8, 0_u8, 0_u8, alpha];
    file.write_all(&pixel).ok()?;
    let pool = shm.create_pool(file.as_fd(), 4, qh, ());
    let released = Arc::new(AtomicBool::new(false));
    let buffer = pool.create_buffer(0, 1, 1, 4, wl_shm::Format::Argb8888, qh, released);
    pool.destroy();
    Some(buffer)
}

fn create_shm_file() -> Option<File> {
    use std::os::fd::FromRawFd;
    let name = c"we-layerd-fade";
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    Some(unsafe { File::from_raw_fd(fd) })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use we_core::config::TransitionMode;

    use super::FadeTransition;

    #[test]
    fn fade_transition_anchors_on_first_frame_and_eases_to_opaque() {
        assert!(FadeTransition::from_config(TransitionMode::None, 400).is_none());

        let mut fade = FadeTransition::from_config(TransitionMode::Fade, 400).expect("fade");
        assert!(fade.is_active());

        let t0 = Instant::now();
        assert_eq!(fade.sample_alpha_multiplier(t0), 0);
        assert!(fade.is_active());

        let mid = fade.sample_alpha_multiplier(t0 + Duration::from_millis(200));
        // Cubic ease-out at t=0.5 is 1 - 0.5^3 = 0.875.
        let expected_mid = (0.875 * f64::from(u32::MAX)).round() as u32;
        assert!(mid.abs_diff(expected_mid) <= 2);
        assert!(fade.is_active());

        assert_eq!(fade.sample_alpha_multiplier(t0 + Duration::from_millis(400)), u32::MAX);
        assert!(!fade.is_active());
    }

    #[test]
    fn overlay_alpha_ramps_from_opaque_black_to_transparent() {
        let mut fade = FadeTransition::new(Duration::from_millis(200));
        let t0 = Instant::now();
        assert_eq!(fade.sample_overlay_alpha(t0), 255);
        let mid = fade.sample_overlay_alpha(t0 + Duration::from_millis(100));
        assert!(mid > 0 && mid < 128);
        assert_eq!(fade.sample_overlay_alpha(t0 + Duration::from_millis(250)), 0);
        assert!(!fade.is_active());
    }
}
