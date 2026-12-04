use std::collections::BTreeMap;

use anyhow::{anyhow, Context, Result};
use wayland_client::{
    protocol::{
        wl_output::{self, WlOutput},
        wl_registry,
    },
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{self, ZxdgOutputV1},
};

use super::{connection, registry};

#[derive(Default)]
struct OutputProbe {
    names: Vec<(u32, String)>,
    /// Current mode size per global, before the output transform.
    modes: BTreeMap<u32, (i32, i32)>,
    /// Global position from wl_output.geometry (fallback if xdg-output unavailable).
    positions: BTreeMap<u32, (i32, i32)>,
    /// Logical position from zxdg_output_v1.
    logical_positions: BTreeMap<u32, (i32, i32)>,
    /// Logical size from zxdg_output_v1.
    logical_sizes: BTreeMap<u32, (i32, i32)>,
    /// Whether the output transform rotates by 90 or 270 degrees.
    rotated: BTreeMap<u32, bool>,
}

/// An output's on-screen size in device pixels, with rotation applied
/// (a 1920x1080 panel rotated 90 degrees reports 1080x1920).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct OutputGeometry {
    pub(crate) name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// An output's position and size in desktop layout coordinates, plus its device-pixel size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OutputLayout {
    pub(crate) name: String,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) layout_width: u32,
    pub(crate) layout_height: u32,
    pub(crate) pixel_width: u32,
    pub(crate) pixel_height: u32,
}

/// Normalized [0.0..1.0] sub-rectangle of a shared canvas assigned to one output in Span mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SpanRegion {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SpanCanvas {
    pub(crate) render_width: u32,
    pub(crate) render_height: u32,
    pub(crate) regions: BTreeMap<String, SpanRegion>,
}

/// Computes the combined render size and normalized crop region per output for Span mode.
pub(crate) fn compute_span_canvas(layouts: &[OutputLayout]) -> Option<SpanCanvas> {
    if layouts.is_empty() {
        return None;
    }
    let mut min_x = i64::MAX;
    let mut min_y = i64::MAX;
    let mut max_x = i64::MIN;
    let mut max_y = i64::MIN;
    let mut max_scale = 1.0_f64;

    for output in layouts {
        let lw = output.layout_width.max(1) as i64;
        let lh = output.layout_height.max(1) as i64;
        min_x = min_x.min(i64::from(output.x));
        min_y = min_y.min(i64::from(output.y));
        max_x = max_x.max(i64::from(output.x) + lw);
        max_y = max_y.max(i64::from(output.y) + lh);

        let sx = output.pixel_width.max(1) as f64 / lw as f64;
        let sy = output.pixel_height.max(1) as f64 / lh as f64;
        max_scale = max_scale.max(sx).max(sy);
    }

    let total_w = (max_x - min_x).max(1) as f64;
    let total_h = (max_y - min_y).max(1) as f64;
    // Cap spanned render target to 7680x4320 to stay within typical GPU texture limits.
    let raw_w = (total_w * max_scale).round().max(1.0);
    let raw_h = (total_h * max_scale).round().max(1.0);
    let cap_scale = (7680.0 / raw_w).min(4320.0 / raw_h).min(1.0);
    let render_width = (raw_w * cap_scale).round().max(1.0) as u32;
    let render_height = (raw_h * cap_scale).round().max(1.0) as u32;

    let mut regions = BTreeMap::new();
    for output in layouts {
        let x = ((i64::from(output.x) - min_x) as f64 / total_w).clamp(0.0, 1.0);
        let y = ((i64::from(output.y) - min_y) as f64 / total_h).clamp(0.0, 1.0);
        let width = (output.layout_width.max(1) as f64 / total_w).clamp(0.001, 1.0 - x);
        let height = (output.layout_height.max(1) as f64 / total_h).clamp(0.001, 1.0 - y);
        regions.insert(output.name.clone(), SpanRegion { x, y, width, height });
    }

    Some(SpanCanvas { render_width, render_height, regions })
}

/// Computes the shared render size for Clone mode (max pixel dimensions across outputs).
pub(crate) fn compute_clone_render_size(layouts: &[OutputLayout]) -> Option<(u32, u32)> {
    let width = layouts.iter().map(|o| o.pixel_width).max()?;
    let height = layouts.iter().map(|o| o.pixel_height).max()?;
    (width > 0 && height > 0).then_some((width, height))
}

impl Dispatch<WlOutput, u32> for OutputProbe {
    fn event(
        state: &mut Self,
        _proxy: &WlOutput,
        event: wl_output::Event,
        global_name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Name { name } => state.names.push((*global_name, name)),
            wl_output::Event::Mode { flags, width, height, .. } => {
                let current = matches!(flags, wayland_client::WEnum::Value(f) if f.contains(wl_output::Mode::Current));
                if current {
                    state.modes.insert(*global_name, (width, height));
                }
            }
            wl_output::Event::Geometry { x, y, transform, .. } => {
                state.positions.insert(*global_name, (x, y));
                let rotated = matches!(
                    transform,
                    wayland_client::WEnum::Value(
                        wl_output::Transform::_90
                            | wl_output::Transform::_270
                            | wl_output::Transform::Flipped90
                            | wl_output::Transform::Flipped270
                    )
                );
                state.rotated.insert(*global_name, rotated);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputManagerV1, ()> for OutputProbe {
    fn event(
        _state: &mut Self,
        _proxy: &ZxdgOutputManagerV1,
        _event: <ZxdgOutputManagerV1 as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZxdgOutputV1, u32> for OutputProbe {
    fn event(
        state: &mut Self,
        _proxy: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        global_name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                state.logical_positions.insert(*global_name, (x, y));
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                state.logical_sizes.insert(*global_name, (width, height));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, wayland_client::globals::GlobalListContents>
    for OutputProbe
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

pub(crate) fn list_output_names() -> Result<Vec<String>> {
    Ok(probe_outputs()?.names.into_iter().map(|(_, name)| name).collect())
}

/// Names and rotated on-screen sizes of every output, for UI hints such as the
/// wallpaper aspect-ratio warning.
pub(crate) fn list_output_geometry() -> Result<Vec<OutputGeometry>> {
    Ok(list_output_layouts()?
        .into_iter()
        .map(|layout| OutputGeometry {
            name: layout.name,
            width: layout.pixel_width,
            height: layout.pixel_height,
        })
        .collect())
}

pub(crate) fn list_output_layouts() -> Result<Vec<OutputLayout>> {
    let probe = probe_outputs()?;
    Ok(probe
        .names
        .iter()
        .map(|(global, name)| {
            let (raw_w, raw_h) = probe.modes.get(global).copied().unwrap_or((0, 0));
            let (pixel_w, pixel_h) = if probe.rotated.get(global).copied().unwrap_or(false) {
                (raw_h.max(0) as u32, raw_w.max(0) as u32)
            } else {
                (raw_w.max(0) as u32, raw_h.max(0) as u32)
            };
            let (x, y) = probe
                .logical_positions
                .get(global)
                .or_else(|| probe.positions.get(global))
                .copied()
                .unwrap_or((0, 0));
            let (layout_w, layout_h) = probe
                .logical_sizes
                .get(global)
                .copied()
                .filter(|(w, h)| *w > 0 && *h > 0)
                .map(|(w, h)| (w as u32, h as u32))
                .unwrap_or((pixel_w.max(1), pixel_h.max(1)));
            OutputLayout {
                name: name.clone(),
                x,
                y,
                layout_width: layout_w,
                layout_height: layout_h,
                pixel_width: pixel_w,
                pixel_height: pixel_h,
            }
        })
        .collect())
}

fn probe_outputs() -> Result<OutputProbe> {
    let conn = connection::connect_to_env()?;
    let (globals, mut queue) = registry::init_registry::<OutputProbe>(&conn)?;
    let qh = queue.handle();
    let mut probe = OutputProbe::default();
    let xdg_output_manager = globals.bind::<ZxdgOutputManagerV1, _, _>(&qh, 1..=3, ()).ok();
    let mut xdg_outputs = Vec::new();

    for global in
        globals.contents().clone_list().into_iter().filter(|global| global.interface == "wl_output")
    {
        if global.version < 4 {
            return Err(anyhow!(
                "wl_output global {} does not support stable output names",
                global.name
            ));
        }
        let output = globals.registry().bind::<WlOutput, _, _>(global.name, 4, &qh, global.name);
        if let Some(manager) = xdg_output_manager.as_ref() {
            xdg_outputs.push(manager.get_xdg_output(&output, &qh, global.name));
        }
    }

    queue.roundtrip(&mut probe).context("failed to read Wayland output names")?;
    drop(xdg_outputs);
    probe.names.sort_unstable_by_key(|(global_name, _)| *global_name);
    if probe.names.is_empty() {
        return Err(anyhow!("compositor did not expose any named wl_output"));
    }
    Ok(probe)
}

#[cfg(test)]
mod tests {
    use super::{compute_clone_render_size, compute_span_canvas, OutputLayout};

    #[test]
    fn span_canvas_computes_combined_dimensions_and_normalized_crops() {
        let layouts = vec![
            OutputLayout {
                name: "DP-1".into(),
                x: 0,
                y: 0,
                layout_width: 1920,
                layout_height: 1080,
                pixel_width: 1920,
                pixel_height: 1080,
            },
            OutputLayout {
                name: "HDMI-1".into(),
                x: 1920,
                y: 0,
                layout_width: 1920,
                layout_height: 1080,
                pixel_width: 1920,
                pixel_height: 1080,
            },
        ];
        let canvas = compute_span_canvas(&layouts).expect("span canvas");
        assert_eq!((canvas.render_width, canvas.render_height), (3840, 1080));
        let left = canvas.regions["DP-1"];
        let right = canvas.regions["HDMI-1"];
        assert!((left.x - 0.0).abs() < 1e-6);
        assert!((left.width - 0.5).abs() < 1e-6);
        assert!((right.x - 0.5).abs() < 1e-6);
        assert!((right.width - 0.5).abs() < 1e-6);
        assert!((left.height - 1.0).abs() < 1e-6);
    }

    #[test]
    fn clone_render_size_picks_maximum_dimensions() {
        let layouts = vec![
            OutputLayout {
                name: "DP-1".into(),
                x: 0,
                y: 0,
                layout_width: 2560,
                layout_height: 1440,
                pixel_width: 2560,
                pixel_height: 1440,
            },
            OutputLayout {
                name: "HDMI-1".into(),
                x: 2560,
                y: 0,
                layout_width: 1920,
                layout_height: 1080,
                pixel_width: 1920,
                pixel_height: 1080,
            },
        ];
        assert_eq!(compute_clone_render_size(&layouts), Some((2560, 1440)));
    }
}
