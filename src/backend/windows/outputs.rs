use std::mem::size_of;

use anyhow::Result;
use windows_sys::Win32::{
    Foundation::{LPARAM, RECT},
    Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
    },
    UI::{
        HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        WindowsAndMessaging::{GetSystemMetrics, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN},
    },
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct OutputGeometry {
    pub(crate) name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowsOutputInfo {
    pub(crate) name: String,
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) is_primary: bool,
}

pub(crate) fn ensure_dpi_awareness() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

pub(crate) fn virtual_screen_origin() -> (i32, i32) {
    ensure_dpi_awareness();
    unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN)) }
}

pub(crate) fn enumerate_outputs() -> Vec<WindowsOutputInfo> {
    ensure_dpi_awareness();
    let mut outputs: Vec<WindowsOutputInfo> = Vec::new();
    unsafe extern "system" fn enum_proc(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> i32 {
        let list = &mut *(lparam as *mut Vec<WindowsOutputInfo>);
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, (&mut info as *mut MONITORINFOEXW).cast()) != 0 {
            let rc = info.monitorInfo.rcMonitor;
            let width = (rc.right - rc.left).max(0) as u32;
            let height = (rc.bottom - rc.top).max(0) as u32;
            let nul = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
            let raw_name = String::from_utf16_lossy(&info.szDevice[..nul]);
            let name = normalize_device_name(&raw_name, list.len());
            let is_primary = (info.monitorInfo.dwFlags & 1) != 0;
            if width > 0 && height > 0 {
                list.push(WindowsOutputInfo {
                    name,
                    left: rc.left,
                    top: rc.top,
                    width,
                    height,
                    is_primary,
                });
            }
        }
        1
    }

    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(enum_proc),
            (&mut outputs as *mut Vec<WindowsOutputInfo>) as LPARAM,
        );
    }

    outputs.sort_by(|a, b| b.is_primary.cmp(&a.is_primary).then_with(|| a.name.cmp(&b.name)));
    outputs
}

pub(crate) fn normalize_device_name(raw: &str, index: usize) -> String {
    let trimmed = raw.trim().trim_start_matches(r"\\.\").trim_start_matches(r"\\?\");
    if trimmed.is_empty() {
        format!("DISPLAY{}", index + 1)
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn list_output_names() -> Result<Vec<String>> {
    Ok(enumerate_outputs().into_iter().map(|o| o.name).collect())
}

pub(crate) fn list_output_geometry() -> Result<Vec<OutputGeometry>> {
    Ok(enumerate_outputs()
        .into_iter()
        .map(|o| OutputGeometry { name: o.name, width: o.width, height: o.height })
        .collect())
}
