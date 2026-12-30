use std::{
    collections::BTreeMap,
    os::fd::OwnedFd,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use wayland_client::backend::ObjectId;
use wayland_client::protocol::{
    wl_buffer::WlBuffer, wl_callback::WlCallback, wl_compositor::WlCompositor, wl_output::WlOutput,
    wl_pointer::WlPointer, wl_shm::WlShm, wl_surface::WlSurface,
};
use wayland_protocols::wp::alpha_modifier::v1::client::wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1;
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::WpCursorShapeDeviceV1,
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1,
    linux_dmabuf::zv1::client::{
        zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1,
        zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    },
    viewporter::client::wp_viewport::WpViewport,
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::XdgSurface, xdg_toplevel::XdgToplevel, xdg_wm_base::XdgWmBase,
};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::ZwlrLayerSurfaceV1;
use we_core::{config::InputMode, wallpaper::WallpaperType};

use crate::{
    backend::layer_shell::{
        input_proxy::InputProxy,
        transition::{FadeOverlay, FadeTransition},
    },
    backend::wayland_common::{
        dmabuf::DmabufFeedbackState,
        input::{PointerAxis, PointerInputState},
        output::{OutputState, PresentationGeometry},
    },
    runtime::status::{FrameStats, RuntimeDiagnostics, RuntimeStatusSnapshot},
    runtime::{input::PendingInput, renderer_session::RendererSession, rules::PauseState},
};

pub(super) const MAX_IN_FLIGHT_BUFFERS: usize = 3;

// DMA-BUF file descriptors are duplicated by the renderer ABI on full acquisitions.
// Their (device, inode) identity remains stable across dup() calls and provides a
// fallback identity alongside the renderer-provided stable buffer_id.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct DmabufPlaneKey {
    pub(super) device: u64,
    pub(super) inode: u64,
    pub(super) offset: u32,
    pub(super) stride: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DmabufKey {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) drm_fourcc: u32,
    pub(super) drm_modifier: u64,
    pub(super) plane_count: u32,
    pub(super) planes: [DmabufPlaneKey; 4],
}

// ---------------------------------------------------------------------------
// Buffer bookkeeping
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReleasedBufferDisposition {
    Drop,
    Cache,
    EvictOldestAndCache,
}

pub(super) fn released_buffer_disposition(
    entry_generation: u64,
    current_generation: u64,
    has_identity: bool,
    reusable_len: usize,
) -> ReleasedBufferDisposition {
    if entry_generation != current_generation || !has_identity {
        return ReleasedBufferDisposition::Drop;
    }
    if reusable_len >= MAX_IN_FLIGHT_BUFFERS {
        ReleasedBufferDisposition::EvictOldestAndCache
    } else {
        ReleasedBufferDisposition::Cache
    }
}

#[derive(Debug)]
pub(super) struct WaylandBuffer {
    pub(super) buffer: WlBuffer,
    pub(super) released: Arc<AtomicBool>,
    pub(super) pending_fds: Vec<OwnedFd>,
    pub(super) dmabuf_key: Option<DmabufKey>,
    pub(super) buffer_id: Option<u32>,
    pub(super) generation: u64,
}

impl Drop for WaylandBuffer {
    fn drop(&mut self) {
        self.pending_fds.clear();
        self.buffer.destroy();
    }
}

#[derive(Default)]
pub(super) struct WaylandObjects {
    pub(super) compositor: Option<WlCompositor>,
    pub(super) surface: Option<WlSurface>,
    pub(super) pointer: Option<WlPointer>,
    /// wp_cursor_shape_v1 lets the wallpaper ask for the default arrow on pointer enter.
    /// Without a cursor of its own, GNOME keeps showing whatever cursor was active before the
    /// pointer reached the desktop (for example a window move/resize cursor).
    pub(super) cursor_shape_manager: Option<WpCursorShapeManagerV1>,
    pub(super) cursor_shape_device: Option<WpCursorShapeDeviceV1>,
    pub(super) output: Option<WlOutput>,
    pub(super) viewport: Option<WpViewport>,
    pub(super) layer_surface: Option<ZwlrLayerSurfaceV1>,
    pub(super) xdg_wm_base: Option<XdgWmBase>,
    pub(super) xdg_surface: Option<XdgSurface>,
    pub(super) xdg_toplevel: Option<XdgToplevel>,
    pub(super) dmabuf: Option<ZwpLinuxDmabufV1>,
    pub(super) dmabuf_feedback: Option<ZwpLinuxDmabufFeedbackV1>,
    pub(super) shm: Option<WlShm>,
    pub(super) fractional_scale: Option<WpFractionalScaleV1>,
    pub(super) alpha_modifier_surface: Option<WpAlphaModifierSurfaceV1>,
    pub(super) frame_callback: Option<WlCallback>,
}

#[derive(Default)]
pub(super) struct FrameCallbackState {
    pub(super) pending: bool,
    pub(super) ready_for_next_frame: bool,
    pub(super) last_done_msec: Option<u32>,
    /// Layer-shell presentation waits for compositor frame callbacks. GNOME
    /// XDG windows instead use the render interval: callbacks can stop while
    /// the original window is occluded even though its background clone is used.
    pub(super) gated: bool,
}

pub(super) struct BufferBookkeeping {
    pub(super) in_flight: Vec<WaylandBuffer>,
    pub(super) reusable: Vec<WaylandBuffer>,
    pub(super) max_in_flight: usize,
    pub(super) generation: u64,
}

impl Default for BufferBookkeeping {
    fn default() -> Self {
        Self {
            in_flight: Vec::new(),
            reusable: Vec::new(),
            max_in_flight: MAX_IN_FLIGHT_BUFFERS,
            generation: 0,
        }
    }
}

pub(crate) struct LayerShellState {
    pub(super) output_name: String,
    pub(super) output_source: String,
    pub(super) objects: WaylandObjects,
    pub(super) output: OutputState,
    pub(super) presentation_geometry: PresentationGeometry,
    pub(super) pointer_input: PointerInputState,
    pub(super) pointer_surface: Option<ObjectId>,
    pub(super) input_proxy: Option<InputProxy>,
    pub(super) last_input_region: Option<(u32, u32)>,
    pub(super) buffers: BufferBookkeeping,
    pub(super) frame_callback: FrameCallbackState,
    pub(super) frame_stats: FrameStats,
    pub(super) diagnostics: RuntimeDiagnostics,
    pub(super) dmabuf_feedback: DmabufFeedbackState,
    pub(super) dmabuf_version: u32,
    pub(super) compositor_version: u32,
    pub(super) output_count: u32,
    pub(super) running: bool,
    pub(super) configured: bool,
    pub(super) session: Option<RendererSession>,
    pub(super) interactive: bool,
    /// GNOME extension bus name when this surface is a GNOME renderer window;
    /// right-clicks on it open GNOME's desktop background menu.
    pub(super) gnome_menu_bus: Option<String>,
    /// Last pointer position on the wallpaper surface, tracked even when the
    /// wallpaper itself is not interactive.
    pub(super) desktop_pointer: Option<(f64, f64)>,
    pub(super) input_mode: InputMode,
    pub(super) render_resolution_follows_output: bool,
    pub(super) pause_state: PauseState,
    pub(super) configured_muted: bool,
    pub(super) rule_muted: bool,
    pub(super) applied_muted: bool,
    pub(super) wallpaper_type: WallpaperType,
    pub(super) media_generation: u64,
    pub(super) audio_generation: u64,
    pub(super) policy_generation: u64,
    pub(super) stopping: bool,
    pub(super) pending_input_events: PendingInput,
    pub(super) discovered_output_names: BTreeMap<u32, String>,
    pub(super) fade_transition: Option<FadeTransition>,
    pub(super) fade_overlay: Option<FadeOverlay>,
}

impl LayerShellState {
    pub(super) fn update_render_extent(&mut self) {
        let old_size = (self.output.geometry.render_width, self.output.geometry.render_height);
        self.output.recompute_geometry();
        let new_size = (self.output.geometry.render_width, self.output.geometry.render_height);
        if self.render_resolution_follows_output && old_size != new_size {
            let resized = if let Some(session) = &mut self.session {
                match session.resize_output(new_size.0, new_size.1) {
                    Ok(()) => true,
                    Err(error) => {
                        tracing::warn!(%error, width = new_size.0, height = new_size.1, "failed to resize renderer output");
                        false
                    }
                }
            } else {
                false
            };
            if resized {
                self.invalidate_reusable();
            }
        }
    }

    pub(super) fn update_viewport_destination(&mut self) {
        let geometry = self.output.geometry;
        self.apply_viewport_geometry(geometry);
        self.presentation_geometry = geometry;
    }

    pub(super) fn update_viewport_destination_for_frame(
        &mut self,
        frame_width: u32,
        frame_height: u32,
    ) {
        let geometry = self.output.geometry_for_frame(frame_width, frame_height);
        self.apply_viewport_geometry(geometry);
        self.presentation_geometry = geometry;
    }

    fn apply_viewport_geometry(
        &self,
        geometry: crate::backend::wayland_common::output::PresentationGeometry,
    ) {
        if let Some(viewport) = &self.objects.viewport {
            if geometry.viewport_width > 0 && geometry.viewport_height > 0 {
                viewport.set_destination(
                    geometry.viewport_width as i32,
                    geometry.viewport_height as i32,
                );
                if let Some(source) = geometry.viewport_source {
                    viewport.set_source(source.x, source.y, source.width, source.height);
                } else {
                    viewport.set_source(
                        0.0,
                        0.0,
                        geometry.render_width as f64,
                        geometry.render_height as f64,
                    );
                }
            }
        }
    }

    pub(super) fn pointer_entered(&mut self, surface_x: f64, surface_y: f64) {
        let events = self.pointer_input.enter(surface_x, surface_y, self.presentation_geometry);
        for event in events {
            self.pending_input_events.push(event);
        }
    }

    pub(super) fn pointer_moved(&mut self, surface_x: f64, surface_y: f64) {
        if let Some(event) =
            self.pointer_input.move_to(surface_x, surface_y, self.presentation_geometry)
        {
            self.pending_input_events.push(event);
        }
    }

    pub(super) fn pointer_button(&mut self, linux_button: u32, pressed: bool) {
        if let Some(event) =
            self.pointer_input.button(linux_button, pressed, self.presentation_geometry)
        {
            self.pending_input_events.push(event);
        }
    }

    pub(super) fn pointer_axis(&mut self, axis: PointerAxis, value: f64) {
        self.pointer_input.axis(axis, value);
    }

    pub(super) fn pointer_axis_discrete(&mut self, axis: PointerAxis, steps: i32) {
        self.pointer_input.axis_discrete(axis, steps);
    }

    pub(super) fn pointer_axis_value120(&mut self, axis: PointerAxis, value: i32) {
        self.pointer_input.axis_value120(axis, value);
    }

    pub(super) fn pointer_axis_stopped(&mut self, axis: PointerAxis) {
        self.pointer_input.axis_stop(axis);
    }

    pub(super) fn pointer_axis_frame(&mut self) {
        if let Some(event) = self.pointer_input.finish_axis_frame(self.presentation_geometry) {
            self.pending_input_events.push(event);
        }
    }

    pub(super) fn pointer_left(&mut self) {
        for event in self.pointer_input.leave(self.presentation_geometry) {
            self.pending_input_events.push(event);
        }
    }

    pub(super) fn clear_pointer_input(&mut self) {
        self.pointer_input.clear();
    }

    pub(super) fn snapshot(&self) -> RuntimeStatusSnapshot {
        RuntimeStatusSnapshot {
            output_name: self.output_name.clone(),
            output_source: self.output_source.clone(),
            output_playlist_active: None,
            output_playlist_index: None,
            remove_output: false,
            runtime: self.diagnostics.clone(),
            presentation: crate::runtime::status::PresentationStatus {
                configured: self.configured,
                logical_width: self.output.logical_width,
                logical_height: self.output.logical_height,
                render_width: self.output.geometry.render_width,
                render_height: self.output.geometry.render_height,
                output_mode_width: self.output.output_mode_width,
                output_mode_height: self.output.output_mode_height,
                output_scale: self.output.output_scale,
                fractional_scale: self.output.render_scale_factor(),
                scale_mode: self.output.scale_mode,
                paused: self.pause_state.effective(),
                viewport_width: self.output.geometry.viewport_width,
                viewport_height: self.output.geometry.viewport_height,
                viewport_source: self
                    .output
                    .geometry
                    .viewport_source
                    .map(|source| (source.x, source.y, source.width, source.height)),
            },
            frame_stats: self.frame_stats.clone(),
        }
    }

    pub(super) fn refresh_renderer_diagnostics(&mut self) {
        let Some(session) = self.session.as_ref() else {
            self.diagnostics.renderer_diagnostics = None;
            self.diagnostics.renderer_diagnostics_error = None;
            return;
        };
        match session.diagnostics() {
            Ok(diagnostics) => {
                self.diagnostics.renderer_diagnostics = Some(std::sync::Arc::new(diagnostics));
                self.diagnostics.renderer_diagnostics_error = None;
            }
            Err(error) => {
                self.diagnostics.renderer_diagnostics = None;
                self.diagnostics.renderer_diagnostics_error = Some(error.to_string().into());
            }
        }
    }

    pub(super) fn release_pending_send_fds(&mut self) {
        for entry in &mut self.buffers.in_flight {
            entry.pending_fds.clear();
        }
    }

    pub(super) fn reusable_buffer_mask(&self) -> u32 {
        self.buffers.reusable.iter().fold(0, |mask, entry| match entry.buffer_id {
            Some(id) if id < u32::BITS => mask | (1u32 << id),
            _ => mask,
        })
    }

    pub(super) fn invalidate_reusable(&mut self) {
        self.buffers.reusable.clear();
        self.buffers.generation = self.buffers.generation.saturating_add(1);
    }

    pub(super) fn collect_released_buffers(&mut self) {
        let in_flight = std::mem::take(&mut self.buffers.in_flight);
        let mut released = 0usize;
        for entry in in_flight {
            if entry.pending_fds.is_empty() && entry.released.load(Ordering::SeqCst) {
                // SHM buffers still use the old create-per-frame lifecycle. Only
                // retain DMA-BUF wl_buffers for a later attach, and never carry
                // an old renderer generation across a resize/format change.
                let disposition = released_buffer_disposition(
                    entry.generation,
                    self.buffers.generation,
                    entry.dmabuf_key.is_some() || entry.buffer_id.is_some(),
                    self.buffers.reusable.len(),
                );
                match disposition {
                    ReleasedBufferDisposition::Drop => {}
                    ReleasedBufferDisposition::Cache => self.buffers.reusable.push(entry),
                    ReleasedBufferDisposition::EvictOldestAndCache => {
                        self.buffers.reusable.swap_remove(0);
                        self.buffers.reusable.push(entry);
                    }
                }
                released += 1;
            } else {
                self.buffers.in_flight.push(entry);
            }
        }
        self.frame_stats.released_buffers =
            self.frame_stats.released_buffers.saturating_add(released as u64);
        self.frame_stats.in_flight_count = self.buffers.in_flight.len();
    }

    pub(super) fn clear_in_flight_buffers(&mut self) {
        self.buffers.in_flight.clear();
        self.buffers.reusable.clear();
        self.frame_stats.in_flight_count = 0;
    }

    #[cfg(test)]
    pub(crate) fn test_default(scale_mode: crate::config::ScaleMode) -> Self {
        let output = OutputState::new(scale_mode);
        let presentation_geometry = output.geometry;
        Self {
            output_name: String::new(),
            output_source: String::new(),
            objects: WaylandObjects::default(),
            output,
            presentation_geometry,
            pointer_input: PointerInputState::default(),
            pointer_surface: None,
            input_proxy: None,
            last_input_region: None,
            buffers: BufferBookkeeping::default(),
            frame_callback: FrameCallbackState { gated: true, ..FrameCallbackState::default() },
            frame_stats: FrameStats::default(),
            diagnostics: RuntimeDiagnostics::default(),
            dmabuf_feedback: DmabufFeedbackState::default(),
            dmabuf_version: 0,
            compositor_version: 0,
            output_count: 0,
            running: true,
            configured: false,
            session: None,
            interactive: false,
            gnome_menu_bus: None,
            desktop_pointer: None,
            input_mode: InputMode::Direct,
            render_resolution_follows_output: true,
            pause_state: PauseState::default(),
            configured_muted: false,
            rule_muted: false,
            applied_muted: false,
            wallpaper_type: WallpaperType::Unknown,
            media_generation: 0,
            audio_generation: 0,
            policy_generation: 0,
            stopping: false,
            pending_input_events: PendingInput::default(),
            discovered_output_names: BTreeMap::new(),
            fade_transition: None,
            fade_overlay: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        released_buffer_disposition, LayerShellState, ReleasedBufferDisposition,
        MAX_IN_FLIGHT_BUFFERS,
    };
    use crate::config::ScaleMode;
    use we_renderer::InputEvent;

    #[test]
    fn snapshot_reflects_runtime_geometry_without_layer_shell_protocol_objects() {
        let mut state = LayerShellState::test_default(ScaleMode::Stretch);
        state.output.logical_width = 1280;
        state.output.logical_height = 720;
        state.update_render_extent();

        let snapshot = state.snapshot();
        assert_eq!(snapshot.presentation.render_width, 1280);
        assert_eq!(snapshot.presentation.render_height, 720);
    }

    #[test]
    fn pointer_mapping_uses_the_geometry_of_the_last_presented_frame() {
        let mut state = LayerShellState::test_default(ScaleMode::Cover);
        state.output.logical_width = 100;
        state.output.logical_height = 100;
        state.update_render_extent();
        state.update_viewport_destination_for_frame(200, 100);

        state.pointer_entered(0.0, 50.0);

        assert_eq!(
            state.pending_input_events.drain(),
            vec![InputEvent::Focus { focused: true }, InputEvent::PointerMove { x: 0.25, y: 0.5 },]
        );
    }
    #[test]
    fn released_dmabuf_from_current_generation_is_cached() {
        assert_eq!(released_buffer_disposition(4, 4, true, 0), ReleasedBufferDisposition::Cache);
    }

    #[test]
    fn released_buffer_from_old_generation_is_dropped() {
        assert_eq!(released_buffer_disposition(3, 4, true, 0), ReleasedBufferDisposition::Drop);
    }

    #[test]
    fn shm_buffer_without_stable_identity_is_not_cached() {
        assert_eq!(released_buffer_disposition(4, 4, false, 0), ReleasedBufferDisposition::Drop);
    }

    #[test]
    fn reusable_cache_evicts_before_exceeding_swapchain_bound() {
        assert_eq!(
            released_buffer_disposition(4, 4, true, MAX_IN_FLIGHT_BUFFERS),
            ReleasedBufferDisposition::EvictOldestAndCache
        );
    }

    #[test]
    fn invalidation_advances_generation() {
        let mut state = LayerShellState::test_default(ScaleMode::Stretch);
        let generation = state.buffers.generation;
        state.invalidate_reusable();
        assert_eq!(state.buffers.generation, generation + 1);
    }
}
