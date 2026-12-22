use std::os::fd::{AsFd, AsRawFd, OwnedFd};

use anyhow::{anyhow, Result};
use wayland_client::{
    delegate_noop,
    protocol::{
        wl_buffer::WlBuffer,
        wl_callback::{Event as CallbackEvent, WlCallback},
        wl_compositor::WlCompositor,
        wl_output::{self, WlOutput},
        wl_pointer::{self, WlPointer},
        wl_region::WlRegion,
        wl_registry,
        wl_seat::WlSeat,
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_subcompositor::WlSubcompositor,
        wl_subsurface::WlSubsurface,
        wl_surface::WlSurface,
    },
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::wp::alpha_modifier::v1::client::{
    wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1, wp_alpha_modifier_v1::WpAlphaModifierV1,
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::wp_fractional_scale_v1::{
        Event as FractionalScaleEvent, WpFractionalScaleV1,
    },
    linux_dmabuf::zv1::client::{
        zwp_linux_buffer_params_v1::{Flags as DmabufFlags, ZwpLinuxBufferParamsV1},
        zwp_linux_dmabuf_feedback_v1::{Event as DmabufFeedbackEvent, ZwpLinuxDmabufFeedbackV1},
        zwp_linux_dmabuf_v1::{Event as DmabufEvent, ZwpLinuxDmabufV1},
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{Event as XdgSurfaceEvent, XdgSurface},
    xdg_toplevel::{Event as XdgToplevelEvent, XdgToplevel},
    xdg_wm_base::{Event as XdgWmBaseEvent, XdgWmBase},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::ZwlrLayerShellV1,
    zwlr_layer_surface_v1::{Event as LayerSurfaceEvent, ZwlrLayerSurfaceV1},
};
use we_core::config::InputMode;
use we_renderer::{DmabufFrame, Frame};

use crate::backend::{
    layer_shell::{
        input_proxy,
        state::{DmabufKey, DmabufPlaneKey, LayerShellState, WaylandBuffer},
        transition::FadeOverlay,
    },
    wayland_common::{
        input::PointerAxis, output::FRACTIONAL_SCALE_DENOMINATOR, surface_role::SurfaceRole,
    },
};

// ---------------------------------------------------------------------------
// DRM format helper
// ---------------------------------------------------------------------------

fn to_opaque_drm_fourcc(fourcc: u32) -> u32 {
    const DRM_FORMAT_ABGR8888: u32 = u32::from_le_bytes(*b"AB24");
    const DRM_FORMAT_XBGR8888: u32 = u32::from_le_bytes(*b"XB24");
    const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
    const DRM_FORMAT_XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
    match fourcc {
        DRM_FORMAT_ABGR8888 => DRM_FORMAT_XBGR8888,
        DRM_FORMAT_ARGB8888 => DRM_FORMAT_XRGB8888,
        _ => fourcc,
    }
}

fn dma_buf_fd_identity(fd: &OwnedFd) -> Option<(u64, u64)> {
    let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
    let result = unsafe { libc::fstat(fd.as_raw_fd(), metadata.as_mut_ptr()) };
    if result != 0 {
        return None;
    }
    let metadata = unsafe { metadata.assume_init() };
    Some((metadata.st_dev, metadata.st_ino))
}

fn dmabuf_key(frame: &DmabufFrame) -> Option<DmabufKey> {
    if frame.planes.is_empty() || frame.planes.len() > 4 {
        return None;
    }

    let mut planes = [DmabufPlaneKey::default(); 4];
    for (index, plane) in frame.planes.iter().enumerate() {
        let (device, inode) = dma_buf_fd_identity(&plane.fd)?;
        planes[index] =
            DmabufPlaneKey { device, inode, offset: plane.offset, stride: plane.stride };
    }

    Some(DmabufKey {
        width: frame.width,
        height: frame.height,
        drm_fourcc: frame.drm_fourcc,
        drm_modifier: frame.drm_modifier,
        plane_count: frame.planes.len() as u32,
        planes,
    })
}

fn reusable_identity_matches(
    entry_buffer_id: Option<u32>,
    entry_key: Option<DmabufKey>,
    frame_buffer_id: Option<u32>,
    frame_key: Option<DmabufKey>,
) -> bool {
    frame_buffer_id.is_some_and(|id| entry_buffer_id == Some(id))
        || frame_key.is_some_and(|key| entry_key == Some(key))
}

fn release_wayland_pointer(pointer: WlPointer) {
    if pointer.version() >= wl_pointer::REQ_RELEASE_SINCE {
        pointer.release();
        return;
    }

    if let Some(backend) = pointer.backend().upgrade() {
        let _ = backend.destroy_object(&pointer.id());
    }
}

fn pointer_axis(axis: WEnum<wl_pointer::Axis>) -> Option<PointerAxis> {
    match axis {
        WEnum::Value(wl_pointer::Axis::HorizontalScroll) => Some(PointerAxis::Horizontal),
        WEnum::Value(wl_pointer::Axis::VerticalScroll) => Some(PointerAxis::Vertical),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Dispatch impls
// ---------------------------------------------------------------------------

impl Dispatch<ZwpLinuxDmabufV1, ()> for LayerShellState {
    fn event(
        state: &mut Self,
        proxy: &ZwpLinuxDmabufV1,
        event: DmabufEvent,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            DmabufEvent::Format { .. } => {}
            DmabufEvent::Modifier { format, modifier_hi, modifier_lo } if proxy.version() < 4 => {
                let modifier = (u64::from(modifier_hi) << 32) | u64::from(modifier_lo);
                state.dmabuf_feedback.add_legacy_modifier(format, modifier);
                state.diagnostics.dmabuf_formats_known = true;
                state.diagnostics.dmabuf_format_count =
                    state.dmabuf_feedback.advertised_format_count(proxy.version());
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for LayerShellState {
    fn event(
        state: &mut Self,
        _proxy: &ZwpLinuxDmabufFeedbackV1,
        event: DmabufFeedbackEvent,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            DmabufFeedbackEvent::FormatTable { fd, size } => {
                if let Err(error) = state.dmabuf_feedback.read_format_table(fd, size) {
                    tracing::warn!(%error, "failed to read DMA-BUF feedback format table");
                    state.frame_stats.last_error = Some(error.to_string());
                }
            }
            DmabufFeedbackEvent::TrancheFormats { indices } => {
                if let Err(error) = state.dmabuf_feedback.add_tranche_indices(&indices) {
                    tracing::warn!(%error, "failed to read DMA-BUF feedback tranche formats");
                    state.frame_stats.last_error = Some(error.to_string());
                }
            }
            DmabufFeedbackEvent::Done => {
                let formats = state.dmabuf_feedback.finish_surface_feedback();
                state.diagnostics.dmabuf_formats_known = true;
                state.diagnostics.dmabuf_format_count = formats.len();
                if state.session.is_some() {
                    let pairs: Vec<(u32, u64)> =
                        formats.iter().map(|format| (format.fourcc, format.modifier)).collect();
                    let applied = state
                        .session
                        .as_mut()
                        .expect("session checked above")
                        .set_dmabuf_formats(&pairs);
                    match applied {
                        Ok(()) => state.invalidate_reusable(),
                        Err(error) => {
                            tracing::error!(%error, "failed to apply updated DMA-BUF feedback");
                            state.frame_stats.last_error = Some(error.to_string());
                            state.running = false;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgWmBase, ()> for LayerShellState {
    fn event(
        _state: &mut Self,
        wm_base: &XdgWmBase,
        event: XdgWmBaseEvent,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let XdgWmBaseEvent::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for LayerShellState {
    fn event(
        state: &mut Self,
        xdg_surface: &XdgSurface,
        event: XdgSurfaceEvent,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let XdgSurfaceEvent::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
            state.configured = true;
            if state.output.logical_width == 0 {
                state.output.logical_width = state.output.fallback_width;
            }
            if state.output.logical_height == 0 {
                state.output.logical_height = state.output.fallback_height;
            }
            state.update_render_extent();
            state.update_viewport_destination();
            update_input_region(state, qh, true);
        }
    }
}

fn configure_xdg_toplevel(state: &mut LayerShellState, width: i32, height: i32) {
    // A zero dimension asks the client to choose its size; retain the last
    // valid size rather than resetting it during transient GNOME reconfigures.
    if width > 0 {
        state.output.logical_width = width as u32;
    }
    if height > 0 {
        state.output.logical_height = height as u32;
    }
    state.update_render_extent();
    state.update_viewport_destination();
}

impl Dispatch<XdgToplevel, ()> for LayerShellState {
    fn event(
        state: &mut Self,
        _toplevel: &XdgToplevel,
        event: XdgToplevelEvent,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            XdgToplevelEvent::Configure { width, height, .. } => {
                configure_xdg_toplevel(state, width, height);
            }
            XdgToplevelEvent::Close => state.running = false,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for LayerShellState {
    fn event(
        state: &mut Self,
        layer_surface: &ZwlrLayerSurfaceV1,
        event: LayerSurfaceEvent,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let is_proxy = state
            .input_proxy
            .as_ref()
            .is_some_and(|proxy| proxy.layer_surface.id() == layer_surface.id());
        match event {
            LayerSurfaceEvent::Configure { serial, width, height } if is_proxy => {
                layer_surface.ack_configure(serial);
                if let Some(proxy) = state.input_proxy.as_mut() {
                    proxy.configured = true;
                    proxy.configured_size = (width, height);
                }
                if let Err(error) = input_proxy::update(state, qh) {
                    tracing::warn!(%error, "failed updating input proxy");
                }
            }
            LayerSurfaceEvent::Configure { serial, width, height } => {
                layer_surface.ack_configure(serial);
                state.configured = true;
                state.output.logical_width =
                    if width > 0 { width } else { state.output.fallback_width };
                state.output.logical_height =
                    if height > 0 { height } else { state.output.fallback_height };
                state.update_render_extent();
                state.update_viewport_destination();
                update_input_region(state, qh, true);
                if let Err(error) = input_proxy::update(state, qh) {
                    tracing::warn!(%error, "failed updating input proxy");
                }
            }
            LayerSurfaceEvent::Closed if is_proxy => {
                tracing::warn!("input proxy surface closed by compositor");
                input_proxy::close(state);
            }
            LayerSurfaceEvent::Closed => state.running = false,
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, ()> for LayerShellState {
    fn event(
        state: &mut Self,
        _proxy: &WlOutput,
        event: wl_output::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Mode { flags: WEnum::Value(value), width, height, .. }
                if value.contains(wl_output::Mode::Current) =>
            {
                state.output.output_mode_width = width.max(0) as u32;
                state.output.output_mode_height = height.max(0) as u32;
                state.update_render_extent();
            }
            wl_output::Event::Scale { factor } => {
                state.output.output_scale = factor.max(1) as u32;
                state.update_render_extent();
            }
            wl_output::Event::Geometry { transform: WEnum::Value(transform), .. } => {
                state.output.output_mode_rotated = matches!(
                    transform,
                    wl_output::Transform::_90
                        | wl_output::Transform::_270
                        | wl_output::Transform::Flipped90
                        | wl_output::Transform::Flipped270
                );
                state.update_render_extent();
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, u32> for LayerShellState {
    fn event(
        state: &mut Self,
        _proxy: &WlOutput,
        event: wl_output::Event,
        global_name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            state.discovered_output_names.insert(*global_name, name);
        }
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for LayerShellState {
    fn event(
        state: &mut Self,
        _proxy: &WpFractionalScaleV1,
        event: FractionalScaleEvent,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let FractionalScaleEvent::PreferredScale { scale } = event {
            state.output.preferred_fractional_scale = scale.max(FRACTIONAL_SCALE_DENOMINATOR);
            state.update_render_extent();
        }
    }
}

impl Dispatch<WlSeat, ()> for LayerShellState {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wayland_client::protocol::wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wayland_client::protocol::wl_seat::Event::Capabilities { capabilities } = event {
            let capability_bits = match capabilities {
                WEnum::Value(value) => value.bits(),
                WEnum::Unknown(value) => value,
            };
            let has_pointer = capability_bits
                & wayland_client::protocol::wl_seat::Capability::Pointer.bits()
                != 0;
            if has_pointer && state.objects.pointer.is_none() {
                state.clear_pointer_input();
                let pointer = seat.get_pointer(qh, ());
                state.objects.cursor_shape_device = state
                    .objects
                    .cursor_shape_manager
                    .as_ref()
                    .map(|manager| manager.get_pointer(&pointer, qh, ()));
                state.objects.pointer = Some(pointer);
            } else if !has_pointer {
                state.pointer_left();
                state.pointer_surface = None;
                if let Some(device) = state.objects.cursor_shape_device.take() {
                    device.destroy();
                }
                if let Some(pointer) = state.objects.pointer.take() {
                    release_wayland_pointer(pointer);
                }
            }
        }
    }
}

/// Linux evdev code of the secondary (right) mouse button.
const BTN_RIGHT: u32 = 0x111;

/// Tracks the pointer over a GNOME renderer window and turns a right-click into
/// GNOME Shell's desktop background menu. Returns true when the event was
/// consumed. The D-Bus call runs on its own thread so the render loop never
/// waits for the shell.
fn handle_desktop_menu_event(state: &mut LayerShellState, event: &wl_pointer::Event) -> bool {
    let on_wallpaper = |state: &LayerShellState, surface: &WlSurface| {
        state.objects.surface.as_ref().is_some_and(|wallpaper| wallpaper.id() == surface.id())
    };
    match event {
        wl_pointer::Event::Enter { surface, surface_x, surface_y, .. } => {
            state.desktop_pointer =
                on_wallpaper(state, surface).then_some((*surface_x, *surface_y));
            false
        }
        wl_pointer::Event::Leave { .. } => {
            state.desktop_pointer = None;
            false
        }
        wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
            if state.desktop_pointer.is_some() {
                state.desktop_pointer = Some((*surface_x, *surface_y));
            }
            false
        }
        wl_pointer::Event::Button { button, state: button_state, .. } if *button == BTN_RIGHT => {
            let Some((x, y)) = state.desktop_pointer else {
                return false;
            };
            if matches!(button_state, WEnum::Value(wl_pointer::ButtonState::Pressed)) {
                if let Some(bus) = state.gnome_menu_bus.clone() {
                    let connector = state.output_name.clone();
                    let _ = std::thread::Builder::new()
                        .name("we-layerd-desktop-menu".to_string())
                        .spawn(move || {
                            if let Err(error) = crate::backend::gnome::dbus::show_background_menu(
                                &bus, &connector, x, y,
                            ) {
                                tracing::debug!(%error, "desktop background menu unavailable");
                            }
                        });
                }
            }
            // Consume both press and release so the wallpaper never sees a
            // dangling secondary-button press.
            true
        }
        _ => false,
    }
}

impl Dispatch<WlPointer, ()> for LayerShellState {
    fn event(
        state: &mut Self,
        pointer: &WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // Always claim the default arrow, interactive or not: a surface that never sets a cursor
        // inherits whatever cursor the compositor showed last.
        if let wl_pointer::Event::Enter { serial, .. } = &event {
            if let Some(device) = &state.objects.cursor_shape_device {
                device.set_shape(*serial, Shape::Default);
            }
        }
        if state.gnome_menu_bus.is_some() && handle_desktop_menu_event(state, &event) {
            return;
        }
        if !state.interactive {
            return;
        }
        if !matches!(&event, wl_pointer::Event::Enter { .. } | wl_pointer::Event::Leave { .. })
            && state.pointer_surface.is_none()
        {
            return;
        }
        match event {
            wl_pointer::Event::Enter { surface, surface_x, surface_y, .. } => {
                let on_wallpaper = state
                    .objects
                    .surface
                    .as_ref()
                    .is_some_and(|wallpaper| wallpaper.id() == surface.id());
                let on_proxy = state
                    .input_proxy
                    .as_ref()
                    .is_some_and(|proxy| proxy.surface.id() == surface.id());
                if input_proxy::accepts_pointer_surface(state.input_mode, on_wallpaper, on_proxy) {
                    if state.pointer_surface.as_ref().is_some_and(|id| *id != surface.id()) {
                        state.pointer_left();
                    }
                    state.pointer_surface = Some(surface.id());
                    state.pointer_entered(surface_x, surface_y);
                } else if state.pointer_surface.take().is_some() {
                    state.pointer_left();
                }
            }
            wl_pointer::Event::Leave { surface, .. } => {
                if state.pointer_surface.as_ref() == Some(&surface.id()) {
                    state.pointer_surface = None;
                    state.pointer_left();
                }
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                state.pointer_moved(surface_x, surface_y);
            }
            wl_pointer::Event::Button { button, state: button_state, .. } => {
                let pressed = match button_state {
                    WEnum::Value(wl_pointer::ButtonState::Pressed) => true,
                    WEnum::Value(wl_pointer::ButtonState::Released) => false,
                    _ => return,
                };
                state.pointer_button(button, pressed);
            }
            wl_pointer::Event::Axis { axis, value, .. } => {
                if let Some(axis) = pointer_axis(axis) {
                    state.pointer_axis(axis, value);
                    if pointer.version() < wl_pointer::EVT_FRAME_SINCE {
                        state.pointer_axis_frame();
                    }
                }
            }
            wl_pointer::Event::AxisDiscrete { axis, discrete } => {
                if let Some(axis) = pointer_axis(axis) {
                    state.pointer_axis_discrete(axis, discrete);
                }
            }
            wl_pointer::Event::AxisValue120 { axis, value120 } => {
                if let Some(axis) = pointer_axis(axis) {
                    state.pointer_axis_value120(axis, value120);
                }
            }
            wl_pointer::Event::AxisStop { axis, .. } => {
                if let Some(axis) = pointer_axis(axis) {
                    state.pointer_axis_stopped(axis);
                }
            }
            wl_pointer::Event::Frame => state.pointer_axis_frame(),
            _ => {}
        }
    }
}

impl Dispatch<WlCallback, ()> for LayerShellState {
    fn event(
        state: &mut Self,
        callback: &WlCallback,
        event: CallbackEvent,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let CallbackEvent::Done { callback_data } = event {
            state.frame_callback.pending = false;
            state.frame_callback.ready_for_next_frame = true;
            state.frame_callback.last_done_msec = Some(callback_data);
            if state
                .objects
                .frame_callback
                .as_ref()
                .map(|current| current.id() == callback.id())
                .unwrap_or(false)
            {
                state.objects.frame_callback = None;
            }
        }
    }
}

impl Dispatch<WlBuffer, std::sync::Arc<std::sync::atomic::AtomicBool>> for LayerShellState {
    fn event(
        _state: &mut Self,
        _proxy: &WlBuffer,
        event: wayland_client::protocol::wl_buffer::Event,
        released: &std::sync::Arc<std::sync::atomic::AtomicBool>,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wayland_client::protocol::wl_buffer::Event::Release = event {
            released.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, wayland_client::globals::GlobalListContents>
    for LayerShellState
{
    fn event(
        _state: &mut Self,
        _proxy: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &wayland_client::globals::GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(LayerShellState: ignore WlCompositor);
delegate_noop!(LayerShellState: ignore WlSubcompositor);
delegate_noop!(LayerShellState: ignore WlSubsurface);
delegate_noop!(LayerShellState: ignore WlSurface);
delegate_noop!(LayerShellState: ignore WlRegion);
delegate_noop!(LayerShellState: ignore ZwlrLayerShellV1);
delegate_noop!(LayerShellState: ignore WlShm);
delegate_noop!(LayerShellState: ignore WlShmPool);
delegate_noop!(LayerShellState: ignore ZwpLinuxBufferParamsV1);
delegate_noop!(LayerShellState: ignore WpViewporter);
delegate_noop!(LayerShellState: ignore WpViewport);
delegate_noop!(LayerShellState: ignore WpAlphaModifierV1);
delegate_noop!(LayerShellState: ignore WpAlphaModifierSurfaceV1);
delegate_noop!(LayerShellState: ignore WpCursorShapeManagerV1);
delegate_noop!(LayerShellState: ignore WpCursorShapeDeviceV1);
delegate_noop!(
    LayerShellState: ignore wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1
);

// ---------------------------------------------------------------------------
// Buffer creation
// ---------------------------------------------------------------------------

pub(super) fn create_buffer_for_frame(
    state: &mut LayerShellState,
    qh: &QueueHandle<LayerShellState>,
    frame: Frame,
) -> Result<WaylandBuffer> {
    match frame {
        Frame::Shm(shm) => {
            let shm_obj =
                state.objects.shm.as_ref().ok_or_else(|| anyhow!("wl_shm unavailable"))?;
            let released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let pool = shm_obj.create_pool(shm.fd.as_fd(), shm.size as i32, qh, ());
            let buffer = pool.create_buffer(
                0,
                shm.width as i32,
                shm.height as i32,
                shm.stride as i32,
                wl_shm::Format::Xrgb8888,
                qh,
                std::sync::Arc::clone(&released),
            );
            pool.destroy();
            state.frame_stats.wayland_buffers_created =
                state.frame_stats.wayland_buffers_created.saturating_add(1);
            Ok(WaylandBuffer {
                buffer,
                released,
                pending_fds: vec![shm.fd],
                dmabuf_key: None,
                buffer_id: None,
                generation: state.buffers.generation,
            })
        }
        Frame::Dmabuf(dmabuf) => {
            let reuse_key = dmabuf_key(&dmabuf);
            let reusable_index = state.buffers.reusable.iter().position(|entry| {
                reusable_identity_matches(
                    entry.buffer_id,
                    entry.dmabuf_key,
                    dmabuf.buffer_id,
                    reuse_key,
                )
            });
            if let Some(index) = reusable_index {
                let mut entry = state.buffers.reusable.swap_remove(index);
                entry.pending_fds.clear();
                entry.released.store(false, std::sync::atomic::Ordering::SeqCst);
                state.frame_stats.wayland_buffers_reused =
                    state.frame_stats.wayland_buffers_reused.saturating_add(1);
                return Ok(entry);
            }
            if dmabuf.fds_omitted {
                return Err(anyhow!(
                    "renderer omitted DMA-BUF fds for unavailable buffer {}",
                    dmabuf.buffer_id.unwrap_or(u32::MAX)
                ));
            }

            let dmabuf_obj = state
                .objects
                .dmabuf
                .as_ref()
                .ok_or_else(|| anyhow!("zwp_linux_dmabuf_v1 unavailable"))?;
            let params = dmabuf_obj.create_params(qh, ());
            let modifier_hi = (dmabuf.drm_modifier >> 32) as u32;
            let modifier_lo = (dmabuf.drm_modifier & 0xffff_ffff) as u32;
            for (i, plane) in dmabuf.planes.iter().enumerate() {
                params.add(
                    plane.fd.as_fd(),
                    i as u32,
                    plane.offset,
                    plane.stride,
                    modifier_hi,
                    modifier_lo,
                );
            }
            let released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let buffer = params.create_immed(
                dmabuf.width as i32,
                dmabuf.height as i32,
                to_opaque_drm_fourcc(dmabuf.drm_fourcc),
                DmabufFlags::empty(),
                qh,
                std::sync::Arc::clone(&released),
            );
            params.destroy();
            let pending_fds: Vec<OwnedFd> = dmabuf.planes.into_iter().map(|p| p.fd).collect();
            state.frame_stats.wayland_buffers_created =
                state.frame_stats.wayland_buffers_created.saturating_add(1);
            Ok(WaylandBuffer {
                buffer,
                released,
                pending_fds,
                dmabuf_key: reuse_key,
                buffer_id: dmabuf.buffer_id,
                generation: state.buffers.generation,
            })
        }
    }
}

// ---------------------------------------------------------------------------
// Frame presentation
// ---------------------------------------------------------------------------

pub(super) fn present_frame(
    state: &mut LayerShellState,
    qh: &QueueHandle<LayerShellState>,
    frame: Frame,
) -> Result<()> {
    let (frame_width, frame_height) = match &frame {
        Frame::Dmabuf(frame) => (frame.width, frame.height),
        Frame::Shm(frame) => (frame.width, frame.height),
    };
    let entry = create_buffer_for_frame(state, qh, frame)?;
    state.update_viewport_destination_for_frame(frame_width, frame_height);
    update_input_region(state, qh, false);
    let surface = state.objects.surface.as_ref().ok_or_else(|| anyhow!("no surface"))?;
    surface.attach(Some(&entry.buffer), 0, 0);
    if state.compositor_version >= 4 {
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
    } else {
        surface.damage(0, 0, i32::MAX, i32::MAX);
    }
    if state.frame_callback.gated {
        let callback = surface.frame(qh, ());
        state.objects.frame_callback = Some(callback);
        state.frame_callback.pending = true;
        state.frame_callback.ready_for_next_frame = false;
    }
    step_fade_transition(state, qh, std::time::Instant::now(), false);
    let surface = state.objects.surface.as_ref().ok_or_else(|| anyhow!("no surface"))?;
    surface.commit();
    state.frame_stats.presented = state.frame_stats.presented.saturating_add(1);
    state.frame_stats.in_flight_count = state.buffers.in_flight.len() + 1;
    state.buffers.in_flight.push(entry);
    if state.frame_stats.presented == 1 && state.objects.layer_surface.is_some() {
        maybe_reorder_cinnamon_background();
    }
    Ok(())
}

const CINNAMON_BG_SERVICE: &str = "cinnamon-background-daemon.service";
const CINNAMON_REORDER_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);

/// Muffin inserts newly mapped `BACKGROUND` layer-shell surfaces at index 0
/// (oldest-on-top, linuxmint/muffin#935), so Cinnamon's login-time
/// `cinnamon-background-daemon` covers `we-layerd` whenever a new surface is
/// mapped (startup or wallpaper/config reload). Debounce and restart the
/// Cinnamon background unit once after our first frame commits so it drops
/// below `we-layerd`'s surfaces.
fn maybe_reorder_cinnamon_background() {
    if !crate::app::is_cinnamon_session() {
        return;
    }
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    struct PendingReorder {
        deadline: Instant,
        worker_active: bool,
    }

    static STATE: OnceLock<Mutex<PendingReorder>> = OnceLock::new();
    let state = STATE.get_or_init(|| {
        Mutex::new(PendingReorder { deadline: Instant::now(), worker_active: false })
    });

    let should_spawn = {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        guard.deadline = Instant::now() + CINNAMON_REORDER_DEBOUNCE;
        if guard.worker_active {
            false
        } else {
            guard.worker_active = true;
            true
        }
    };
    if !should_spawn {
        return;
    }

    if let Err(error) = std::thread::Builder::new()
        .name("we-layerd-cinnamon-reorder".to_string())
        .spawn(move || {
            loop {
                let sleep_for = {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    let now = Instant::now();
                    if now >= guard.deadline {
                        guard.worker_active = false;
                        break;
                    }
                    guard.deadline.saturating_duration_since(now)
                };
                std::thread::sleep(sleep_for);
            }
            match std::process::Command::new("systemctl")
                .args(["--user", "restart", CINNAMON_BG_SERVICE])
                .status()
            {
                Ok(status) if status.success() => {
                    tracing::info!(
                        service = CINNAMON_BG_SERVICE,
                        "restarted Cinnamon background service to keep we-layerd on top"
                    );
                }
                Ok(status) => {
                    tracing::warn!(
                        service = CINNAMON_BG_SERVICE,
                        ?status,
                        "failed to restart Cinnamon background service"
                    );
                }
                Err(error) => {
                    tracing::warn!(
                        service = CINNAMON_BG_SERVICE,
                        %error,
                        "failed to invoke systemctl for Cinnamon background workaround"
                    );
                }
            }
        })
    {
        state.lock().unwrap_or_else(|e| e.into_inner()).worker_active = false;
        tracing::warn!(%error, "failed to spawn Cinnamon background reorder thread");
    }
}

/// Advances an active fade-in transition using `wp_alpha_modifier_v1` when available,
/// or the universal SHM subsurface overlay otherwise.
pub(super) fn step_fade_transition(
    state: &mut LayerShellState,
    qh: &QueueHandle<LayerShellState>,
    now: std::time::Instant,
    commit_parent: bool,
) {
    let Some(fade) = state.fade_transition.as_mut() else {
        return;
    };
    if let Some(alpha_surface) = state.objects.alpha_modifier_surface.as_ref() {
        let multiplier = fade.sample_alpha_multiplier(now);
        alpha_surface.set_multiplier(multiplier);
        if commit_parent {
            if let Some(surface) = state.objects.surface.as_ref() {
                surface.commit();
            }
        }
        if !fade.is_active() {
            state.fade_transition = None;
        }
        return;
    }

    if let (Some(overlay), Some(shm)) = (state.fade_overlay.as_mut(), state.objects.shm.as_ref()) {
        let alpha = fade.sample_overlay_alpha(now);
        overlay.update(
            shm,
            qh,
            state.presentation_geometry.viewport_width,
            state.presentation_geometry.viewport_height,
            alpha,
        );
        if !fade.is_active() {
            state.fade_transition = None;
            state.fade_overlay = None;
        }
        return;
    }

    state.fade_transition = None;
}

pub(super) fn begin_stop_teardown(state: &mut LayerShellState) -> Result<()> {
    state.stopping = true;
    state.pause_state.set_manual(true);
    state.frame_callback.pending = false;
    state.frame_callback.ready_for_next_frame = false;
    state.objects.frame_callback = None;
    state.pending_input_events.clear();
    state.clear_pointer_input();
    state.pointer_surface = None;
    state.fade_transition = None;
    if let Some(overlay) = state.fade_overlay.as_mut() {
        overlay.detach();
    }
    state.fade_overlay = None;
    input_proxy::detach(state);
    if let Some(pointer) = state.objects.pointer.take() {
        release_wayland_pointer(pointer);
    }

    let surface = state.objects.surface.as_ref().ok_or_else(|| anyhow!("no surface"))?;
    surface.attach(None, 0, 0);
    surface.commit();
    Ok(())
}

// ---------------------------------------------------------------------------
// Wayland init
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub(super) fn init_wayland(
    _conn: &Connection,
    qh: &QueueHandle<LayerShellState>,
    state: &mut LayerShellState,
    compositor: WlCompositor,
    selected_output: WlOutput,
    output_count: u32,
    layer_shell: Option<ZwlrLayerShellV1>,
    xdg_wm_base: Option<XdgWmBase>,
    role: SurfaceRole<'_>,
    shm: WlShm,
    dmabuf: Option<ZwpLinuxDmabufV1>,
    dmabuf_version: u32,
    seat: Option<WlSeat>,
    viewporter: Option<WpViewporter>,
    fractional_scale_manager: Option<wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    alpha_modifier: Option<WpAlphaModifierV1>,
    subcompositor: Option<WlSubcompositor>,
) -> Result<()> {
    state.objects.compositor = Some(compositor.clone());
    state.compositor_version = compositor.version();
    state.objects.shm = Some(shm);
    state.objects.dmabuf = dmabuf;
    state.dmabuf_version = dmabuf_version;
    state.diagnostics.wayland_connected = true;
    state.diagnostics.dmabuf_global_available = state.objects.dmabuf.is_some();
    state.diagnostics.dmabuf_global_version = dmabuf_version;
    state.diagnostics.shm_available = true;
    state.diagnostics.viewporter_available = viewporter.is_some();
    state.diagnostics.fractional_scale_available = fractional_scale_manager.is_some();

    if state.objects.dmabuf.is_some() && state.dmabuf_version < 2 {
        return Err(anyhow!(
            "zwp_linux_dmabuf_v1 version {} does not support create_immed",
            state.dmabuf_version
        ));
    }

    state.output_count = output_count;
    state.objects.output = Some(selected_output);

    state.objects.surface = Some(compositor.create_surface(qh, ()));
    let surface = state.objects.surface.as_ref().unwrap();
    surface.set_buffer_scale(1);

    if let Some(dmabuf) = state.objects.dmabuf.as_ref().filter(|dmabuf| dmabuf.version() >= 4) {
        state.objects.dmabuf_feedback = Some(dmabuf.get_surface_feedback(surface, qh, ()));
    }

    if let Some(ref vp) = viewporter {
        state.objects.viewport = Some(vp.get_viewport(surface, qh, ()));
    }
    if viewporter.is_none() {
        tracing::info!(
            "wp_viewporter unavailable, fractional high-DPI buffers will not map correctly"
        );
    }

    if let Some(ref fsm) = fractional_scale_manager {
        state.objects.fractional_scale = Some(fsm.get_fractional_scale(surface, qh, ()));
    }
    if fractional_scale_manager.is_none() {
        tracing::info!("fractional-scale-v1 unavailable, falling back to wl_output integer scale");
    }

    if state.fade_transition.is_some() {
        if let Some(ref modifier) = alpha_modifier {
            let alpha_surface = modifier.get_surface(surface, qh, ());
            alpha_surface.set_multiplier(0);
            state.objects.alpha_modifier_surface = Some(alpha_surface);
        } else if let Some(ref subcompositor) = subcompositor {
            state.fade_overlay = Some(FadeOverlay::create(
                &compositor,
                subcompositor,
                surface,
                viewporter.as_ref(),
                qh,
            ));
        }
    }

    match role {
        SurfaceRole::LayerShell => {
            let layer_shell =
                layer_shell.ok_or_else(|| anyhow!("zwlr_layer_shell_v1 unavailable"))?;
            let layer_surface = layer_shell.get_layer_surface(
                surface,
                state.objects.output.as_ref(),
                wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer::Background,
                "wallpaper-engine-renderer".to_string(),
                qh,
                (),
            );
            layer_surface.set_anchor(
                wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor::Top
                    | wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor::Bottom
                    | wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor::Left
                    | wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor::Right,
            );
            layer_surface.set_size(0, 0);
            layer_surface.set_exclusive_zone(-1);
            layer_surface.set_margin(0, 0, 0, 0);
            layer_surface.set_keyboard_interactivity(
                wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity::None,
            );
            state.objects.layer_surface = Some(layer_surface);
            input_proxy::create(state, qh, &layer_shell, viewporter.as_ref())?;
        }
        SurfaceRole::XdgToplevel { title, app_id, fullscreen } => {
            let wm_base = xdg_wm_base.ok_or_else(|| anyhow!("xdg_wm_base unavailable"))?;
            let xdg_surface = wm_base.get_xdg_surface(surface, qh, ());
            let toplevel = xdg_surface.get_toplevel(qh, ());
            toplevel.set_title(title.to_string());
            toplevel.set_app_id(app_id.to_string());
            if fullscreen {
                toplevel.set_fullscreen(state.objects.output.as_ref());
            }
            state.objects.xdg_wm_base = Some(wm_base);
            state.objects.xdg_surface = Some(xdg_surface);
            state.objects.xdg_toplevel = Some(toplevel);
        }
    }

    if seat.is_some() {
        state.objects.pointer = None;
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Input region helper
// ---------------------------------------------------------------------------

fn wallpaper_input_region(
    interactive: bool,
    mode: InputMode,
    viewport_size: (u32, u32),
) -> (u32, u32) {
    if interactive && mode == InputMode::Direct {
        viewport_size
    } else {
        (0, 0)
    }
}

pub(super) fn update_input_region(
    state: &mut LayerShellState,
    qh: &QueueHandle<LayerShellState>,
    commit: bool,
) {
    let desired = wallpaper_input_region(
        state.interactive,
        state.input_mode,
        (state.presentation_geometry.viewport_width, state.presentation_geometry.viewport_height),
    );
    if state.last_input_region == Some(desired) {
        return;
    }

    let (Some(compositor), Some(surface)) =
        (state.objects.compositor.clone(), state.objects.surface.clone())
    else {
        return;
    };
    let region = compositor.create_region(qh, ());
    if desired.0 > 0 && desired.1 > 0 {
        region.add(0, 0, desired.0 as i32, desired.1 as i32);
    }
    surface.set_input_region(Some(&region));
    region.destroy();
    state.last_input_region = Some(desired);
    if commit {
        surface.commit();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        configure_xdg_toplevel, reusable_identity_matches, to_opaque_drm_fourcc,
        wallpaper_input_region,
    };
    use crate::backend::layer_shell::state::LayerShellState;
    use crate::config::ScaleMode;
    use we_core::config::InputMode;

    #[test]
    fn proxy_mode_makes_visible_wallpaper_input_transparent() {
        let size = (1920, 1080);
        assert_eq!(wallpaper_input_region(true, InputMode::Direct, size), size);
        assert_eq!(wallpaper_input_region(true, InputMode::BackgroundProxy, size), (0, 0));
        assert_eq!(wallpaper_input_region(false, InputMode::Direct, size), (0, 0));
        assert_eq!(wallpaper_input_region(false, InputMode::BackgroundProxy, size), (0, 0));
    }

    use crate::backend::layer_shell::state::{DmabufKey, DmabufPlaneKey};

    #[test]
    fn gnome_window_resize_uses_xdg_configure_dimensions() {
        let mut state = LayerShellState::test_default(ScaleMode::Stretch);
        configure_xdg_toplevel(&mut state, 2560, 1440);
        assert_eq!((state.output.logical_width, state.output.logical_height), (2560, 1440));
        assert_eq!(
            (state.output.geometry.viewport_width, state.output.geometry.viewport_height),
            (2560, 1440)
        );

        // xdg-shell uses zero dimensions to let the client choose a size.
        configure_xdg_toplevel(&mut state, 0, 0);
        assert_eq!((state.output.logical_width, state.output.logical_height), (2560, 1440));

        configure_xdg_toplevel(&mut state, 1920, 1080);
        assert_eq!(
            (state.output.geometry.viewport_width, state.output.geometry.viewport_height),
            (1920, 1080)
        );
    }

    #[test]
    fn exported_rgba_formats_are_presented_as_opaque() {
        assert_eq!(
            to_opaque_drm_fourcc(u32::from_le_bytes(*b"AB24")),
            u32::from_le_bytes(*b"XB24")
        );
        assert_eq!(
            to_opaque_drm_fourcc(u32::from_le_bytes(*b"AR24")),
            u32::from_le_bytes(*b"XR24")
        );
        assert_eq!(
            to_opaque_drm_fourcc(u32::from_le_bytes(*b"NV12")),
            u32::from_le_bytes(*b"NV12")
        );
    }

    fn test_key(inode: u64) -> DmabufKey {
        DmabufKey {
            width: 1920,
            height: 1080,
            drm_fourcc: u32::from_le_bytes(*b"XR24"),
            drm_modifier: 0,
            plane_count: 1,
            planes: [
                DmabufPlaneKey { device: 1, inode, offset: 0, stride: 7680 },
                DmabufPlaneKey::default(),
                DmabufPlaneKey::default(),
                DmabufPlaneKey::default(),
            ],
        }
    }

    #[test]
    fn reusable_buffer_prefers_matching_stable_buffer_id() {
        assert!(reusable_identity_matches(Some(2), Some(test_key(10)), Some(2), None));
    }

    #[test]
    fn reusable_buffer_can_fall_back_to_dmabuf_identity() {
        assert!(reusable_identity_matches(None, Some(test_key(10)), None, Some(test_key(10))));
    }

    #[test]
    fn fdless_frame_without_matching_reusable_identity_is_unavailable() {
        assert!(!reusable_identity_matches(Some(1), Some(test_key(10)), Some(2), None));
        assert!(!reusable_identity_matches(None, Some(test_key(10)), None, Some(test_key(11))));
    }
}
