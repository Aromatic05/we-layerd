use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use anyhow::{anyhow, Context, Result};
use tracing::{info, warn};
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    Microsoft::Web::WebView2::Win32::{
        CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
        ICoreWebView2_3, ICoreWebView2_8, COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
    },
};
use windows::{
    core::{Interface, HSTRING, PCWSTR},
    Win32::{
        Foundation::{HWND, RECT},
        System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED},
        UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE},
    },
};

const WE_WEB_VIRTUAL_HOST: &str = "we-wallpaper.local";

const WE_WEB_BRIDGE_INIT_SCRIPT: &str = r#"(function() {
  if (window.__weweb_installed) return;
  window.__weweb_installed = true;

  var audioListeners = [];
  window.wallpaperRegisterAudioListener = function(cb) {
    if (typeof cb === 'function' && audioListeners.indexOf(cb) === -1) {
      audioListeners.push(cb);
    }
  };
  window.wallpaperRemoveAudioListener = function(cb) {
    var idx = audioListeners.indexOf(cb);
    if (idx !== -1) audioListeners.splice(idx, 1);
  };
  window.__weweb_pushAudio = function(samples) {
    for (var i = 0; i < audioListeners.length; i++) {
      try { audioListeners[i](samples); } catch (e) {}
    }
  };

  var mediaBuckets = { status: [], properties: [], playback: [], thumbnail: [], timeline: [] };
  var mediaLatest = {};
  function regMedia(type, cb) {
    if (typeof cb !== 'function') return;
    mediaBuckets[type].push(cb);
    if (mediaLatest[type] !== undefined) {
      try { cb(mediaLatest[type]); } catch (e) {}
    }
  }
  window.wallpaperRegisterMediaStatusListener = function(cb) { regMedia('status', cb); };
  window.wallpaperRegisterMediaPropertiesListener = function(cb) { regMedia('properties', cb); };
  window.wallpaperRegisterMediaPlaybackListener = function(cb) { regMedia('playback', cb); };
  window.wallpaperRegisterMediaThumbnailListener = function(cb) { regMedia('thumbnail', cb); };
  window.wallpaperRegisterMediaTimelineListener = function(cb) { regMedia('timeline', cb); };
  window.__weweb_pushMedia = function(type, payload) {
    if (!mediaBuckets[type]) return;
    mediaLatest[type] = payload;
    var list = mediaBuckets[type];
    for (var i = 0; i < list.length; i++) {
      try { list[i](payload); } catch (e) {}
    }
  };

  var pendingUserProps = null;
  var pendingGeneralProps = null;
  var currentListener = window.wallpaperPropertyListener;
  function flushListener(listener) {
    if (typeof listener !== 'object' || listener === null) return;
    if (pendingGeneralProps !== null && typeof listener.applyGeneralProperties === 'function') {
      try { listener.applyGeneralProperties(pendingGeneralProps); } catch (e) {}
    }
    if (pendingUserProps !== null && typeof listener.applyUserProperties === 'function') {
      try { listener.applyUserProperties(pendingUserProps); } catch (e) {}
    }
  }
  try {
    Object.defineProperty(window, 'wallpaperPropertyListener', {
      configurable: true,
      enumerable: true,
      get: function() { return currentListener; },
      set: function(val) {
        currentListener = val;
        flushListener(val);
      }
    });
  } catch (e) {}

  window.__weweb_applyUserProperties = function(props) {
    pendingUserProps = props;
    flushListener(window.wallpaperPropertyListener);
  };
  window.__weweb_applyGeneralProperties = function(props) {
    pendingGeneralProps = props;
    flushListener(window.wallpaperPropertyListener);
  };
  window.__weweb_setPaused = function(paused) {
    var listener = window.wallpaperPropertyListener;
    if (listener && typeof listener.setPaused === 'function') {
      try { listener.setPaused(!!paused); } catch (e) {}
    }
    var media = document.querySelectorAll('video, audio');
    for (var i = 0; i < media.length; i++) {
      try {
        if (paused) media[i].pause();
        else if (media[i].autoplay) media[i].play().catch(function(){});
      } catch (e) {}
    }
  };
  window.__weweb_setAudio = function(muted, volume) {
    var media = document.querySelectorAll('video, audio');
    for (var i = 0; i < media.length; i++) {
      try {
        media[i].muted = !!muted;
        media[i].volume = Math.max(0, Math.min(1, volume));
      } catch (e) {}
    }
  };
})();"#;

pub(crate) struct WindowsWebPlayer {
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
}

impl WindowsWebPlayer {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        hwnd: isize,
        width: u32,
        height: u32,
        html_path: &Path,
        dir_path: &Path,
        initial_props_json: Option<&str>,
        muted: bool,
        volume: f32,
    ) -> Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }

        let user_data_dir = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("we-layerd")
            .join("webview2");
        let _ = fs::create_dir_all(&user_data_dir);
        let user_data_wide = HSTRING::from(user_data_dir.as_os_str());

        let result_slot: Rc<RefCell<Option<Result<(ICoreWebView2Controller, ICoreWebView2)>>>> =
            Rc::new(RefCell::new(None));
        let slot_for_env = Rc::clone(&result_slot);
        let host_hwnd = HWND(hwnd as *mut _);

        let env_handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
            move |env_hr, env_opt| {
                if let Err(err) = env_hr {
                    *slot_for_env.borrow_mut() =
                        Some(Err(anyhow!("WebView2 environment creation failed: {err}")));
                    return Ok(());
                }
                let Some(env) = env_opt else {
                    *slot_for_env.borrow_mut() =
                        Some(Err(anyhow!("WebView2 environment was null")));
                    return Ok(());
                };
                let slot_for_ctrl = Rc::clone(&slot_for_env);
                let ctrl_handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                    move |ctrl_hr, ctrl_opt| {
                        let outcome = (|| -> Result<(ICoreWebView2Controller, ICoreWebView2)> {
                            ctrl_hr.map_err(|e| anyhow!("WebView2 controller failed: {e}"))?;
                            let ctrl = ctrl_opt.ok_or_else(|| anyhow!("WebView2 controller null"))?;
                            let webview = unsafe { ctrl.CoreWebView2() }
                                .context("ICoreWebView2Controller::CoreWebView2 failed")?;
                            Ok((ctrl, webview))
                        })();
                        *slot_for_ctrl.borrow_mut() = Some(outcome);
                        Ok(())
                    },
                ));
                if let Err(err) = unsafe { env.CreateCoreWebView2Controller(host_hwnd, &ctrl_handler) } {
                    *slot_for_env.borrow_mut() =
                        Some(Err(anyhow!("CreateCoreWebView2Controller call failed: {err}")));
                }
                Ok(())
            },
        ));

        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR(user_data_wide.as_ptr()),
                None,
                &env_handler,
            )
            .context("CreateCoreWebView2EnvironmentWithOptions failed (is Edge WebView2 Runtime installed?)")?;
        }

        let deadline = Instant::now() + Duration::from_secs(10);
        let (controller, webview) = loop {
            if let Some(res) = result_slot.borrow_mut().take() {
                break res?;
            }
            if Instant::now() >= deadline {
                return Err(anyhow!("timed out waiting for WebView2 controller initialization"));
            }
            pump_messages_once();
            std::thread::sleep(Duration::from_millis(5));
        };

        unsafe {
            let bounds = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            let _ = controller.SetBounds(bounds);
            let _ = controller.SetIsVisible(true);

            if let Ok(settings) = webview.Settings() {
                let _ = settings.SetAreDefaultContextMenusEnabled(false);
                let _ = settings.SetAreDevToolsEnabled(false);
                let _ = settings.SetIsStatusBarEnabled(false);
                let _ = settings.SetIsZoomControlEnabled(false);
            }

            let bridge_script = HSTRING::from(WE_WEB_BRIDGE_INIT_SCRIPT);
            let _ =
                webview.AddScriptToExecuteOnDocumentCreated(PCWSTR(bridge_script.as_ptr()), None);

            if let Some(props) = initial_props_json {
                let init_props = format!("window.__weweb_applyUserProperties({props});");
                let init_props_wide = HSTRING::from(init_props);
                let _ = webview
                    .AddScriptToExecuteOnDocumentCreated(PCWSTR(init_props_wide.as_ptr()), None);
            }

            let init_audio = format!(
                "window.__weweb_setAudio({}, {});",
                if muted { "true" } else { "false" },
                volume.clamp(0.0, 1.0)
            );
            let init_audio_wide = HSTRING::from(init_audio);
            let _ = webview
                .AddScriptToExecuteOnDocumentCreated(PCWSTR(init_audio_wide.as_ptr()), None);

            if let Ok(webview8) = webview.cast::<ICoreWebView2_8>() {
                let _ = webview8.SetIsMuted(muted);
            }

            let target_url = if let Ok(webview3) = webview.cast::<ICoreWebView2_3>() {
                let host_wide = HSTRING::from(WE_WEB_VIRTUAL_HOST);
                let dir_wide = HSTRING::from(dir_path.to_string_lossy().replace('/', "\\"));
                if webview3
                    .SetVirtualHostNameToFolderMapping(
                        PCWSTR(host_wide.as_ptr()),
                        PCWSTR(dir_wide.as_ptr()),
                        COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
                    )
                    .is_ok()
                {
                    let rel = html_path
                        .strip_prefix(dir_path)
                        .unwrap_or(html_path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    format!("https://{WE_WEB_VIRTUAL_HOST}/{}", rel.trim_start_matches('/'))
                } else {
                    file_path_to_url(html_path)
                }
            } else {
                file_path_to_url(html_path)
            };

            let url_wide = HSTRING::from(&target_url);
            webview
                .Navigate(PCWSTR(url_wide.as_ptr()))
                .with_context(|| format!("WebView2 Navigate failed for {target_url}"))?;

            info!(
                file = %html_path.display(),
                url = %target_url,
                hwnd = format_args!("0x{:x}", hwnd as usize),
                "started Windows WebView2 web wallpaper"
            );
        }

        Ok(Self {
            controller,
            webview,
        })
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        if paused {
            self.exec_js("window.__weweb_setPaused(true);");
            unsafe {
                let _ = self.controller.SetIsVisible(false);
                if let Ok(webview3) = self.webview.cast::<ICoreWebView2_3>() {
                    let _ = webview3.TrySuspend(None);
                }
            }
        } else {
            unsafe {
                if let Ok(webview3) = self.webview.cast::<ICoreWebView2_3>() {
                    let _ = webview3.Resume();
                }
                let _ = self.controller.SetIsVisible(true);
            }
            self.exec_js("window.__weweb_setPaused(false);");
        }
    }

    pub(crate) fn set_audio(&self, muted: bool, volume: f32) {
        if let Ok(webview8) = self.webview.cast::<ICoreWebView2_8>() {
            let _ = unsafe { webview8.SetIsMuted(muted) };
        }
        let js = format!(
            "window.__weweb_setAudio({}, {});",
            if muted { "true" } else { "false" },
            volume.clamp(0.0, 1.0)
        );
        self.exec_js(&js);
    }

    pub(crate) fn apply_user_properties(&self, props_json: &str) {
        let safe = crate::runtime::renderer_session::escape_js_line_separators(props_json);
        let js = format!("window.__weweb_applyUserProperties({safe});");
        self.exec_js(&js);
    }

    pub(crate) fn forward_pointer_move(&self, norm_x: f32, norm_y: f32) {
        let nx = if norm_x.is_finite() { norm_x.clamp(0.0, 1.0) } else { 0.0 };
        let ny = if norm_y.is_finite() { norm_y.clamp(0.0, 1.0) } else { 0.0 };
        let js = format!(
            "(function(){{var x=Math.round({nx:.4}*window.innerWidth),y=Math.round({ny:.4}*window.innerHeight);\
             var t=document.elementFromPoint(x,y)||document.body||window;\
             var e=new MouseEvent('mousemove',{{clientX:x,clientY:y,screenX:x,screenY:y,bubbles:true}});\
             t.dispatchEvent(e);}})();"
        );
        self.exec_js(&js);
    }

    pub(crate) fn push_audio_samples(&self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let mut js = String::with_capacity(samples.len() * 8 + 32);
        js.push_str("window.__weweb_pushAudio([");
        for (i, &val) in samples.iter().enumerate() {
            if i > 0 {
                js.push(',');
            }
            let v = if val.is_finite() { val } else { 0.0 };
            use std::fmt::Write;
            let _ = write!(js, "{v:.4}");
        }
        js.push_str("]);");
        self.exec_js(&js);
    }

    fn exec_js(&self, script: &str) {
        let wide = HSTRING::from(script);
        let _ = unsafe { self.webview.ExecuteScript(PCWSTR(wide.as_ptr()), None) };
    }
}

impl Drop for WindowsWebPlayer {
    fn drop(&mut self) {
        if let Err(err) = unsafe { self.controller.Close() } {
            warn!(error = %err, "WebView2 controller Close failed");
        }
    }
}

fn file_path_to_url(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    format!("file:///{}", normalized.trim_start_matches('/'))
}

fn pump_messages_once() {
    let mut msg = MSG::default();
    while unsafe { PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
