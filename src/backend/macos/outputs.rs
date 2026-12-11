use std::ffi::CStr;

use anyhow::Result;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct OutputGeometry {
    pub(crate) name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct WeMacosOutputInfo {
    pub(crate) display_id: u32,
    pub(crate) pixel_width: u32,
    pub(crate) pixel_height: u32,
    pub(crate) logical_x: f64,
    pub(crate) logical_y: f64,
    pub(crate) logical_width: f64,
    pub(crate) logical_height: f64,
    pub(crate) backing_scale: f64,
    pub(crate) name: [std::ffi::c_char; 128],
}

impl Default for WeMacosOutputInfo {
    fn default() -> Self {
        Self {
            display_id: 0,
            pixel_width: 0,
            pixel_height: 0,
            logical_x: 0.0,
            logical_y: 0.0,
            logical_width: 0.0,
            logical_height: 0.0,
            backing_scale: 1.0,
            name: [0; 128],
        }
    }
}

extern "C" {
    fn we_macos_enumerate_outputs(out_buf: *mut WeMacosOutputInfo, capacity: u32) -> u32;
}

pub(crate) fn enumerate_outputs() -> Vec<WeMacosOutputInfo> {
    let mut buf = vec![WeMacosOutputInfo::default(); 32];
    let count = unsafe { we_macos_enumerate_outputs(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    buf.truncate(count);
    buf
}

pub(crate) fn output_name(info: &WeMacosOutputInfo) -> String {
    let cstr = unsafe { CStr::from_ptr(info.name.as_ptr()) };
    cstr.to_string_lossy().into_owned()
}

pub(crate) fn list_output_names() -> Result<Vec<String>> {
    Ok(enumerate_outputs().iter().map(output_name).collect())
}

pub(crate) fn list_output_geometry() -> Result<Vec<OutputGeometry>> {
    Ok(enumerate_outputs()
        .iter()
        .map(|info| OutputGeometry {
            name: output_name(info),
            width: info.pixel_width,
            height: info.pixel_height,
        })
        .collect())
}
