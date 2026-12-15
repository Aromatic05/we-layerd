use std::{
    ffi::c_void,
    mem::size_of,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Once,
    },
};

use anyhow::{anyhow, Result};
use tracing::{info, warn};
use windows::Win32::{
    Foundation::HWND as WinHwnd,
    Graphics::DirectComposition::{
        DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
    },
};
use windows_sys::Win32::{
    Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK},
    Graphics::Gdi::InvalidateRect,
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows, FindWindowExW, FindWindowW,
        GetWindowLongW, RegisterClassExW, RegisterWindowMessageW, SendMessageTimeoutW,
        SetLayeredWindowAttributes, SetParent, SetWindowLongW, SetWindowPos, ShowWindow,
        CS_HREDRAW, CS_OWNDC, CS_VREDRAW, GWL_EXSTYLE, GWL_STYLE, LWA_ALPHA, SMTO_NORMAL,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
        SW_SHOWNOACTIVATE, WM_DISPLAYCHANGE, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN,
        WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
        WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
    },
};

use super::outputs::{ensure_dpi_awareness, virtual_screen_origin, WindowsOutputInfo};

const HOST_CLASS_NAME: &str = "WeLayerdWallpaperHostWindow\0";

static DISPLAY_CHANGED: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

pub(crate) fn take_display_changed() -> bool {
    DISPLAY_CHANGED.swap(false, Ordering::Relaxed)
}

pub(crate) fn take_taskbar_created() -> bool {
    TASKBAR_CREATED.swap(false, Ordering::Relaxed)
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DesktopAttachmentTarget {
    pub(crate) parent: HWND,
    /// If non-null (Windows 11 24H2+ raised desktop), insert our window right behind this
    /// `SHELLDLL_DefView` child so desktop icons stay on top while Vulkan renders behind them.
    pub(crate) insert_after: HWND,
    /// On Windows 11 24H2+ raised desktop, the `WorkerW` child inside `Progman` that hosts the
    /// static system wallpaper and must be kept behind our layered host window.
    pub(crate) workerw: HWND,
    pub(crate) is_raised_desktop_24h2: bool,
}

pub(crate) fn discover_desktop_attachment_target() -> Result<DesktopAttachmentTarget> {
    ensure_dpi_awareness();
    let progman_cls = to_wide("Progman");
    let progman = unsafe { FindWindowW(progman_cls.as_ptr(), std::ptr::null()) };
    if progman.is_null() {
        return Err(anyhow!("failed to locate Explorer Progman window"));
    }

    // Trigger Explorer to spawn the background WorkerW layer.
    let mut result: usize = 0;
    unsafe {
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            0x000D,
            0x0001,
            SMTO_NORMAL,
            1000,
            &mut result,
        );
    }

    let ex_style = unsafe { GetWindowLongW(progman, GWL_EXSTYLE) } as u32;
    let is_raised_24h2 = (ex_style & WS_EX_NOREDIRECTIONBITMAP) != 0;
    let defview_cls = to_wide("SHELLDLL_DefView");

    if is_raised_24h2 {
        let defview = unsafe {
            FindWindowExW(
                progman,
                std::ptr::null_mut(),
                defview_cls.as_ptr(),
                std::ptr::null(),
            )
        };
        let workerw_cls = to_wide("WorkerW");
        let workerw = unsafe {
            FindWindowExW(
                progman,
                std::ptr::null_mut(),
                workerw_cls.as_ptr(),
                std::ptr::null(),
            )
        };
        info!(
            progman = ?progman,
            defview = ?defview,
            workerw = ?workerw,
            "detected Windows 11 24H2+ raised desktop (WS_EX_NOREDIRECTIONBITMAP); attaching inside Progman behind SHELLDLL_DefView"
        );
        return Ok(DesktopAttachmentTarget {
            parent: progman,
            insert_after: defview,
            workerw,
            is_raised_desktop_24h2: true,
        });
    }

    // Classic Windows 10 / Windows 11 <=23H2 path: locate the top-level WorkerW sibling behind
    // the window that owns SHELLDLL_DefView.
    struct SearchState {
        defview_cls: Vec<u16>,
        workerw_cls: Vec<u16>,
        found_workerw: HWND,
    }

    let mut state = SearchState {
        defview_cls,
        workerw_cls: to_wide("WorkerW"),
        found_workerw: std::ptr::null_mut(),
    };

    unsafe extern "system" fn enum_top_windows(hwnd: HWND, lparam: LPARAM) -> i32 {
        std::panic::catch_unwind(|| {
            let state = &mut *(lparam as *mut SearchState);
            let defview = FindWindowExW(
                hwnd,
                std::ptr::null_mut(),
                state.defview_cls.as_ptr(),
                std::ptr::null(),
            );
            if !defview.is_null() {
                let workerw = FindWindowExW(
                    std::ptr::null_mut(),
                    hwnd,
                    state.workerw_cls.as_ptr(),
                    std::ptr::null(),
                );
                if !workerw.is_null() {
                    state.found_workerw = workerw;
                    return 0;
                }
            }
            1
        })
        .unwrap_or(0)
    }

    unsafe {
        EnumWindows(Some(enum_top_windows), (&mut state as *mut SearchState) as LPARAM);
    }

    if !state.found_workerw.is_null() {
        info!(workerw = ?state.found_workerw, "attaching wallpaper host to classic WorkerW");
        return Ok(DesktopAttachmentTarget {
            parent: state.found_workerw,
            insert_after: std::ptr::null_mut(),
            workerw: std::ptr::null_mut(),
            is_raised_desktop_24h2: false,
        });
    }

    warn!("WorkerW not found after 0x052C; falling back to Progman parent");
    Ok(DesktopAttachmentTarget {
        parent: progman,
        insert_after: std::ptr::null_mut(),
        workerw: std::ptr::null_mut(),
        is_raised_desktop_24h2: false,
    })
}

fn register_host_window_class(hinstance: HINSTANCE) {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| unsafe {
        let cls_name: Vec<u16> = HOST_CLASS_NAME.encode_utf16().collect();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_OWNDC,
            lpfnWndProc: Some(host_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls_name.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        let _ = RegisterClassExW(&wc);
        let msg_name = to_wide("TaskbarCreated");
        TASKBAR_CREATED_MSG.store(RegisterWindowMessageW(msg_name.as_ptr()), Ordering::Relaxed);
    });
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(|| {
        if msg == WM_DISPLAYCHANGE {
            DISPLAY_CHANGED.store(true, Ordering::Relaxed);
        } else {
            let taskbar_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
            if taskbar_msg != 0 && msg == taskbar_msg {
                TASKBAR_CREATED.store(true, Ordering::Relaxed);
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    })
    .unwrap_or(0)
}

/// DirectComposition bridge for Windows 11 24H2+ raised desktops:
/// Vulkan WSI (`vkCreateWin32SurfaceKHR` flip-model swapchains on Intel/DXGI drivers) is not
/// composited by DWM on cross-process `WS_CHILD` windows inside `Progman`
/// (`WS_EX_NOREDIRECTIONBITMAP`). Instead, Vulkan renders into a cloaked top-level `WS_POPUP`
/// source window and DirectComposition (`CreateSurfaceFromHwnd`) composites its live GPU surface
/// directly into the `WS_CHILD | WS_EX_LAYERED` host window inside `Progman` (behind
/// `SHELLDLL_DefView` and in front of `WorkerW`), keeping desktop icons permanently on top.
struct SceneDCompBridge {
    source_hwnd: HWND,
    _device: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
}

impl SceneDCompBridge {
    fn create(host_hwnd: HWND, hinstance: HINSTANCE, width: i32, height: i32) -> Result<Self> {
        let cls_name: Vec<u16> = HOST_CLASS_NAME.encode_utf16().collect();
        let title = to_wide("we-layerd vulkan source");
        let style = WS_POPUP | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN;
        let ex_style =
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED;
        let source_hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                cls_name.as_ptr(),
                title.as_ptr(),
                style,
                0,
                0,
                width,
                height,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance,
                std::ptr::null(),
            )
        };
        if source_hwnd.is_null() {
            return Err(anyhow!("CreateWindowExW failed for cloaked Vulkan source window"));
        }

        unsafe {
            let _ = SetLayeredWindowAttributes(source_hwnd, 0, 255, LWA_ALPHA);
            let cloak: u32 = 1;
            let _ = DwmSetWindowAttribute(
                source_hwnd,
                DWMWA_CLOAK as u32,
                (&cloak as *const u32).cast(),
                size_of::<u32>() as u32,
            );
            ShowWindow(source_hwnd, SW_SHOWNOACTIVATE);
        }

        let dcomp_result: Result<(IDCompositionDevice, IDCompositionTarget, IDCompositionVisual)> =
            unsafe {
                (|| -> windows::core::Result<_> {
                    let device: IDCompositionDevice = DCompositionCreateDevice(None)?;
                    let target = device.CreateTargetForHwnd(WinHwnd(host_hwnd), true)?;
                    let visual = device.CreateVisual()?;
                    let surface = device.CreateSurfaceFromHwnd(WinHwnd(source_hwnd))?;
                    visual.SetContent(&surface)?;
                    target.SetRoot(&visual)?;
                    device.Commit()?;
                    Ok((device, target, visual))
                })()
                .map_err(|err| anyhow!("DirectComposition CreateSurfaceFromHwnd failed: {err}"))
            };

        match dcomp_result {
            Ok((device, target, visual)) => {
                info!(
                    host_hwnd = ?host_hwnd,
                    source_hwnd = ?source_hwnd,
                    width,
                    height,
                    "attached DirectComposition bridge for Win11 24H2 Vulkan scene"
                );
                Ok(Self {
                    source_hwnd,
                    _device: device,
                    _target: target,
                    _visual: visual,
                })
            }
            Err(err) => {
                unsafe {
                    DestroyWindow(source_hwnd);
                }
                Err(err)
            }
        }
    }
}

impl Drop for SceneDCompBridge {
    fn drop(&mut self) {
        unsafe {
            if !self.source_hwnd.is_null() {
                DestroyWindow(self.source_hwnd);
                self.source_hwnd = std::ptr::null_mut();
            }
        }
    }
}

pub(crate) struct WallpaperHostWindow {
    hwnd: HWND,
    hinstance: HINSTANCE,
    parent: HWND,
    width: i32,
    height: i32,
    is_raised_desktop_24h2: bool,
    scene_bridge: Option<SceneDCompBridge>,
}

impl WallpaperHostWindow {
    pub(crate) fn create(
        output: &WindowsOutputInfo,
        target: DesktopAttachmentTarget,
    ) -> Result<Self> {
        ensure_dpi_awareness();
        let hinstance = unsafe { GetModuleHandleW(std::ptr::null()) };
        register_host_window_class(hinstance);

        let (vx, vy) = virtual_screen_origin();
        let rel_x = output.left - vx;
        let rel_y = output.top - vy;
        let w = output.width as i32;
        let h = output.height as i32;

        let cls_name: Vec<u16> = HOST_CLASS_NAME.encode_utf16().collect();
        let title = to_wide(&format!("we-layerd ({})", output.name));
        // Windows 11 24H2+ raised desktop (`Progman` with `WS_EX_NOREDIRECTIONBITMAP`) requires a
        // `WS_CHILD | WS_EX_LAYERED` (`LWA_ALPHA=255`) window placed inside `Progman` strictly
        // between `SHELLDLL_DefView` (desktop icons) and `WorkerW` (static wallpaper). Win32
        // rejects `CreateWindowExW` with `WS_CHILD | WS_EX_LAYERED` across processes, so create a
        // top-level `WS_POPUP | WS_EX_LAYERED` window first, set alpha, then switch to `WS_CHILD`
        // and re-parent into `Progman`.
        let (create_style, create_ex_style, create_parent) =
            if target.is_raised_desktop_24h2 {
                (
                    WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                    std::ptr::null_mut(),
                )
            } else {
                (
                    WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    target.parent,
                )
            };

        let hwnd = unsafe {
            CreateWindowExW(
                create_ex_style,
                cls_name.as_ptr(),
                title.as_ptr(),
                create_style,
                rel_x,
                rel_y,
                w,
                h,
                create_parent,
                std::ptr::null_mut(),
                hinstance,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(anyhow!("CreateWindowExW failed for output {}", output.name));
        }

        unsafe {
            if target.is_raised_desktop_24h2 {
                let _ = SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
                let child_style =
                    (WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN) as i32;
                SetWindowLongW(hwnd, GWL_STYLE, child_style);
            }
            SetParent(hwnd, target.parent);
            SetWindowPos(
                hwnd,
                target.insert_after,
                rel_x,
                rel_y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
            if target.is_raised_desktop_24h2 && !target.workerw.is_null() {
                SetWindowPos(
                    target.workerw,
                    hwnd,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }

        info!(
            output = %output.name,
            hwnd = ?hwnd,
            rel_x,
            rel_y,
            width = output.width,
            height = output.height,
            raised_24h2 = target.is_raised_desktop_24h2,
            "created Windows wallpaper host window"
        );

        Ok(Self {
            hwnd,
            hinstance,
            parent: target.parent,
            width: w,
            height: h,
            is_raised_desktop_24h2: target.is_raised_desktop_24h2,
            scene_bridge: None,
        })
    }

    pub(crate) fn hwnd_ptr(&self) -> *mut c_void {
        self.hwnd as *mut c_void
    }

    pub(crate) fn acquire_scene_hwnd_ptr(&mut self) -> *mut c_void {
        if !self.is_raised_desktop_24h2 {
            return self.hwnd as *mut c_void;
        }
        if self.scene_bridge.is_none() {
            match SceneDCompBridge::create(self.hwnd, self.hinstance, self.width, self.height) {
                Ok(bridge) => self.scene_bridge = Some(bridge),
                Err(err) => {
                    warn!(error = %err, "DirectComposition bridge unavailable; falling back to direct host HWND");
                }
            }
        }
        self.scene_bridge
            .as_ref()
            .map(|b| b.source_hwnd as *mut c_void)
            .unwrap_or(self.hwnd as *mut c_void)
    }

    pub(crate) fn release_scene_bridge(&mut self) {
        self.scene_bridge = None;
    }

    pub(crate) fn has_scene_bridge(&self) -> bool {
        self.scene_bridge.is_some()
    }

    pub(crate) fn hinstance_ptr(&self) -> *mut c_void {
        self.hinstance as *mut c_void
    }

    pub(crate) fn reattach(
        &mut self,
        output: &WindowsOutputInfo,
        target: DesktopAttachmentTarget,
    ) {
        let (vx, vy) = virtual_screen_origin();
        let rel_x = output.left - vx;
        let rel_y = output.top - vy;
        let w = output.width as i32;
        let h = output.height as i32;
        unsafe {
            if target.is_raised_desktop_24h2 {
                let cur_ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
                if (cur_ex & WS_EX_LAYERED) == 0 {
                    SetWindowLongW(self.hwnd, GWL_EXSTYLE, (cur_ex | WS_EX_LAYERED) as i32);
                }
                let _ = SetLayeredWindowAttributes(self.hwnd, 0, 255, LWA_ALPHA);
            }
            SetParent(self.hwnd, target.parent);
            SetWindowPos(
                self.hwnd,
                target.insert_after,
                rel_x,
                rel_y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
            if target.is_raised_desktop_24h2 && !target.workerw.is_null() {
                SetWindowPos(
                    target.workerw,
                    self.hwnd,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.parent = target.parent;
        self.is_raised_desktop_24h2 = target.is_raised_desktop_24h2;
    }
}

impl Drop for WallpaperHostWindow {
    fn drop(&mut self) {
        self.scene_bridge = None;
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
                self.hwnd = std::ptr::null_mut();
            }
            if !self.parent.is_null() {
                InvalidateRect(self.parent, std::ptr::null(), 1);
            }
        }
    }
}
