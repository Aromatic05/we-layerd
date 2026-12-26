use std::sync::mpsc::{self, Receiver};

#[cfg(not(target_os = "linux"))]
use tray_icon::{
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, TrayIcon, TrayIconBuilder,
};

use crate::domain::i18n::{Language, Text};

#[derive(Debug, Clone, Copy)]
pub enum TrayAction {
    ShowWindow,
    PlaySwitch,
    NextPlaylistItem,
    Stop,
    Pause,
    Resume,
    MuteToggled,
    Quit,
}

pub struct TrayController {
    #[cfg(target_os = "linux")]
    handle: ksni::blocking::Handle<LinuxTray>,
    #[cfg(not(target_os = "linux"))]
    _tray: Option<TrayIcon>,
    rx: Receiver<TrayAction>,
    #[cfg(not(target_os = "linux"))]
    items: TrayItems,
}

#[cfg(target_os = "linux")]
impl Drop for TrayController {
    fn drop(&mut self) {
        let _ = self.handle.shutdown();
    }
}

impl TrayController {
    pub fn new(language: Language) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        #[cfg(target_os = "linux")]
        return new_linux(language);

        #[cfg(not(target_os = "linux"))]
        return new_other(language);
    }

    pub fn poll_action(&mut self) -> Option<TrayAction> {
        self.rx.try_recv().ok()
    }

    pub fn set_language(&mut self, language: Language) {
        #[cfg(target_os = "linux")]
        {
            self.handle.update(|tray| {
                tray.language = language;
            });
        }

        #[cfg(not(target_os = "linux"))]
        self.items.set_language(language);
    }

    pub fn set_mute_checked(&mut self, checked: bool) {
        #[cfg(target_os = "linux")]
        {
            self.handle.update(|tray| {
                tray.mute_checked = checked;
            });
        }

        #[cfg(not(target_os = "linux"))]
        self.items.mute.set_checked(checked);
    }

    pub fn set_playback_state(&mut self, running: bool, paused: bool, has_playlist: bool) {
        #[cfg(target_os = "linux")]
        {
            self.handle.update(|tray| {
                tray.running = running;
                tray.paused = paused;
                tray.has_playlist = has_playlist;
            });
        }

        #[cfg(not(target_os = "linux"))]
        self.items.set_playback_state(running, paused, has_playlist);
    }
}

#[cfg(target_os = "linux")]
struct LinuxTray {
    tx: mpsc::Sender<TrayAction>,
    language: Language,
    mute_checked: bool,
    running: bool,
    paused: bool,
    has_playlist: bool,
    icon_pixmap: Vec<ksni::Icon>,
}

#[cfg(target_os = "linux")]
impl ksni::Tray for LinuxTray {
    fn id(&self) -> String {
        "we-layerd".into()
    }

    fn title(&self) -> String {
        "WE Layerd".into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::ApplicationStatus
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icon_pixmap.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "WE Layerd".into(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(TrayAction::ShowWindow);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};

        vec![
            StandardItem {
                label: self.language.text(Text::TrayShowWindow).into(),
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(TrayAction::ShowWindow);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: self.language.text(Text::TrayPlaySwitch).into(),
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(TrayAction::PlaySwitch);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: self.language.text(Text::TrayNextPlaylistItem).into(),
                enabled: self.has_playlist,
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(TrayAction::NextPlaylistItem);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: self.language.text(Text::TrayPause).into(),
                enabled: self.running && !self.paused,
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(TrayAction::Pause);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: self.language.text(Text::TrayResume).into(),
                enabled: self.paused,
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(TrayAction::Resume);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: self.language.text(Text::TrayStop).into(),
                enabled: self.running || self.paused,
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(TrayAction::Stop);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            CheckmarkItem {
                label: self.language.text(Text::TrayMuteWallpapers).into(),
                checked: self.mute_checked,
                activate: Box::new(|tray: &mut Self| {
                    tray.mute_checked = !tray.mute_checked;
                    let _ = tray.tx.send(TrayAction::MuteToggled);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: self.language.text(Text::TrayQuit).into(),
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(TrayAction::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

#[cfg(target_os = "linux")]
fn new_linux(
    language: Language,
) -> Result<TrayController, Box<dyn std::error::Error + Send + Sync>> {
    use ksni::blocking::TrayMethods;

    let (tx, rx) = mpsc::channel::<TrayAction>();
    let (mut rgba, size) = render_svg_rgba(APP_LOGO_SVG, 32)
        .map(|pixels| (pixels, 32))
        .unwrap_or_else(|_| (fallback_icon_rgba(), 16));
    for px in rgba.chunks_exact_mut(4) {
        // StatusNotifierItem expects ARGB32 in network byte order.
        px.rotate_right(1);
    }

    let tray = LinuxTray {
        tx,
        language,
        mute_checked: false,
        running: false,
        paused: false,
        has_playlist: false,
        icon_pixmap: vec![ksni::Icon {
            width: size,
            height: size,
            data: rgba,
        }],
    };
    let handle = tray.assume_sni_available(true).spawn()?;
    Ok(TrayController { handle, rx })
}

#[cfg(not(target_os = "linux"))]
struct TrayItems {
    show: MenuItem,
    play: MenuItem,
    next_playlist: MenuItem,
    stop: MenuItem,
    pause: MenuItem,
    resume: MenuItem,
    mute: CheckMenuItem,
    quit: MenuItem,
}

#[cfg(not(target_os = "linux"))]
impl TrayItems {
    fn new(language: Language) -> Self {
        Self {
            show: MenuItem::new(language.text(Text::TrayShowWindow), true, None),
            play: MenuItem::new(language.text(Text::TrayPlaySwitch), true, None),
            next_playlist: MenuItem::new(language.text(Text::TrayNextPlaylistItem), true, None),
            stop: MenuItem::new(language.text(Text::TrayStop), true, None),
            pause: MenuItem::new(language.text(Text::TrayPause), true, None),
            resume: MenuItem::new(language.text(Text::TrayResume), true, None),
            mute: CheckMenuItem::new(language.text(Text::TrayMuteWallpapers), true, false, None),
            quit: MenuItem::new(language.text(Text::TrayQuit), true, None),
        }
    }

    fn append_to(&self, menu: &Menu) -> Result<(), tray_icon::menu::Error> {
        menu.append(&self.show)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&self.play)?;
        menu.append(&self.next_playlist)?;
        menu.append(&self.pause)?;
        menu.append(&self.resume)?;
        menu.append(&self.stop)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&self.mute)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&self.quit)
    }

    fn set_language(&self, language: Language) {
        self.show.set_text(language.text(Text::TrayShowWindow));
        self.play.set_text(language.text(Text::TrayPlaySwitch));
        self.next_playlist.set_text(language.text(Text::TrayNextPlaylistItem));
        self.stop.set_text(language.text(Text::TrayStop));
        self.pause.set_text(language.text(Text::TrayPause));
        self.resume.set_text(language.text(Text::TrayResume));
        self.mute.set_text(language.text(Text::TrayMuteWallpapers));
        self.quit.set_text(language.text(Text::TrayQuit));
    }

    fn set_playback_state(&self, running: bool, paused: bool, has_playlist: bool) {
        self.pause.set_enabled(running && !paused);
        self.resume.set_enabled(paused);
        self.stop.set_enabled(running || paused);
        self.next_playlist.set_enabled(has_playlist);
    }
}

#[cfg(not(target_os = "linux"))]
fn new_other(
    language: Language,
) -> Result<TrayController, Box<dyn std::error::Error + Send + Sync>> {
    let menu = Menu::new();
    let items = TrayItems::new(language);
    items.append_to(&menu)?;

    let icon = simple_icon()?;
    let builder = TrayIconBuilder::new()
        .with_tooltip("WE Layerd")
        .with_menu(Box::new(menu))
        .with_icon(icon);
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_as_template(true);
    let tray = builder.build()?;

    let (tx, rx) = mpsc::channel::<TrayAction>();
    let menu_rx = MenuEvent::receiver();
    std::thread::spawn({
        let show_id = items.show.id().0.clone();
        let play_id = items.play.id().0.clone();
        let next_playlist_id = items.next_playlist.id().0.clone();
        let stop_id = items.stop.id().0.clone();
        let pause_id = items.pause.id().0.clone();
        let resume_id = items.resume.id().0.clone();
        let mute_id = items.mute.id().0.clone();
        let quit_id = items.quit.id().0.clone();
        move || loop {
            let Ok(event) = menu_rx.recv() else {
                break;
            };
            let id = event.id.0;
            let action = if id == show_id {
                Some(TrayAction::ShowWindow)
            } else if id == play_id {
                Some(TrayAction::PlaySwitch)
            } else if id == next_playlist_id {
                Some(TrayAction::NextPlaylistItem)
            } else if id == stop_id {
                Some(TrayAction::Stop)
            } else if id == pause_id {
                Some(TrayAction::Pause)
            } else if id == resume_id {
                Some(TrayAction::Resume)
            } else if id == mute_id {
                Some(TrayAction::MuteToggled)
            } else if id == quit_id {
                Some(TrayAction::Quit)
            } else {
                None
            };

            if let Some(action) = action {
                let _ = tx.send(action);
            }
        }
    });

    Ok(TrayController { _tray: Some(tray), rx, items })
}

pub(crate) const APP_LOGO_SVG: &str = include_str!("../../assets/we-gui-logo.svg");
#[cfg(any(target_os = "macos", test))]
const MACOS_TRAY_TEMPLATE_SVG: &str = include_str!("../../assets/we-gui-tray-template.svg");

fn fallback_icon_rgba() -> Vec<u8> {
    let width = 16;
    let height = 16;
    let mut rgba = vec![0u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let i = (y * width + x) * 4;
            let edge = x == 0 || y == 0 || x == width - 1 || y == height - 1;
            if edge {
                rgba[i] = 30;
                rgba[i + 1] = 140;
                rgba[i + 2] = 240;
                rgba[i + 3] = 255;
            } else {
                rgba[i] = 10;
                rgba[i + 1] = 45;
                rgba[i + 2] = 70;
                rgba[i + 3] = 220;
            }
        }
    }
    rgba
}

#[cfg(not(target_os = "linux"))]
fn simple_icon() -> Result<Icon, Box<dyn std::error::Error + Send + Sync>> {
    #[cfg(target_os = "macos")]
    let rendered = icon_from_svg_source(MACOS_TRAY_TEMPLATE_SVG, 36);
    #[cfg(not(target_os = "macos"))]
    let rendered = icon_from_svg_source(APP_LOGO_SVG, 32);

    if let Ok(icon) = rendered {
        return Ok(icon);
    }

    Ok(Icon::from_rgba(fallback_icon_rgba(), 16, 16)?)
}

#[cfg(not(target_os = "linux"))]
fn icon_from_svg_source(
    svg: &str,
    size: u32,
) -> Result<Icon, Box<dyn std::error::Error + Send + Sync>> {
    let rgba = render_svg_rgba(svg, size)?;
    Ok(Icon::from_rgba(rgba, size, size)?)
}

/// Rasterizes an SVG into straight (unpremultiplied) RGBA pixels of `size x size`.
pub(crate) fn render_svg_rgba(
    svg: &str,
    size: u32,
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_str(svg, &options)?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).ok_or("failed to alloc pixmap")?;
    let target = resvg::tiny_skia::Transform::from_scale(
        size as f32 / tree.size().width(),
        size as f32 / tree.size().height(),
    );
    let mut pixmap_mut = pixmap.as_mut();
    resvg::render(&tree, target, &mut pixmap_mut);
    let mut rgba = pixmap.take();
    // tiny-skia outputs premultiplied alpha; unpremultiply for window/tray icon APIs.
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u16;
        if a > 0 && a < 255 {
            px[0] = (((px[0] as u16) * 255 + a / 2) / a).min(255) as u8;
            px[1] = (((px[1] as u16) * 255 + a / 2) / a).min(255) as u8;
            px[2] = (((px[2] as u16) * 255 + a / 2) / a).min(255) as u8;
        }
    }
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::{render_svg_rgba, APP_LOGO_SVG, MACOS_TRAY_TEMPLATE_SVG};

    #[test]
    fn app_logo_svg_rasterizes_for_window_and_tray_icons() {
        let rgba = render_svg_rgba(APP_LOGO_SVG, 64).expect("logo svg should render");
        assert_eq!(rgba.len(), 64 * 64 * 4);
        assert!(rgba.chunks_exact(4).any(|px| px[3] > 0), "logo should have visible pixels");
    }

    #[test]
    fn macos_tray_template_svg_rasterizes_as_monochrome_mask() {
        let rgba = render_svg_rgba(MACOS_TRAY_TEMPLATE_SVG, 36).expect("template svg should render");
        assert_eq!(rgba.len(), 36 * 36 * 4);
        let visible: Vec<_> = rgba.chunks_exact(4).filter(|px| px[3] > 0).collect();
        assert!(!visible.is_empty(), "template icon should have visible pixels");
        assert!(
            visible.iter().all(|px| px[0] == 0 && px[1] == 0 && px[2] == 0),
            "macOS template icon must use pure black pixels with alpha mask"
        );
    }
}
