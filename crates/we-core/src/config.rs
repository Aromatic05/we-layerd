use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::{
    playlist::PlaylistConfig,
    profile::ProfileConfig,
    wallpaper::settings::{RenderResolution, WallpaperFillMode, WallpaperSettings},
};

static CONFIG_TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub renderer: RendererConfig,
    #[serde(default, skip_serializing_if = "HooksConfig::is_empty")]
    pub hooks: HooksConfig,
    #[serde(default)]
    pub wallpapers: BTreeMap<String, WallpaperSettings>,
    #[serde(default)]
    pub playlists: PlaylistConfig,
    #[serde(default)]
    pub outputs: BTreeMap<String, OutputBinding>,
    #[serde(default)]
    pub profiles: ProfileConfig,
    #[serde(default)]
    pub integrations: IntegrationsConfig,
    #[serde(default)]
    pub rules: RuntimeRulesConfig,
    #[serde(default, skip_serializing_if = "AdaptiveConfig::is_disabled")]
    pub adaptive: AdaptiveConfig,
    #[serde(default, skip_serializing_if = "SceneConfig::is_empty")]
    pub scenes: SceneConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutputBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallpaper_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist: Option<String>,
}

impl OutputBinding {
    pub fn wallpaper(wallpaper_id: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            wallpaper_id: Some(wallpaper_id.into()),
            source: Some(source.into()),
            playlist: None,
        }
    }

    pub fn playlist(name: impl Into<String>) -> Self {
        Self { wallpaper_id: None, source: None, playlist: Some(name.into()) }
    }

    pub fn is_ambiguous(&self) -> bool {
        self.playlist.is_some() && (self.wallpaper_id.is_some() || self.source.is_some())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HooksConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallpaper_applied: Option<HookCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_switched: Option<HookCommand>,
    /// Extract dominant colors from the wallpaper preview image for theme-sync hooks.
    #[serde(default = "default_extract_palette", skip_serializing_if = "is_true")]
    pub extract_palette: bool,
}

fn default_extract_palette() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

impl Default for HooksConfig {
    fn default() -> Self {
        Self { wallpaper_applied: None, profile_switched: None, extract_palette: true }
    }
}

impl HooksConfig {
    pub fn is_empty(&self) -> bool {
        self.wallpaper_applied.is_none() && self.profile_switched.is_none()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HookCommand {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralConfig {
    #[serde(default)]
    pub backend: Backend,
    #[serde(default = "default_interactive")]
    pub interactive: bool,
    #[serde(default)]
    pub input_mode: InputMode,
    #[serde(default)]
    pub show_fps: bool,
    #[serde(default = "default_fps_report_interval_secs")]
    pub fps_report_interval_secs: u64,
    #[serde(default)]
    pub scale_mode: ScaleMode,
    #[serde(default)]
    pub multi_output_mode: MultiOutputMode,
    #[serde(default)]
    pub transition: TransitionMode,
    #[serde(default = "default_transition_duration_ms")]
    pub transition_duration_ms: u32,
    #[serde(default)]
    pub force_scene_audio_loop: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workshop_path: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransitionMode {
    #[default]
    None,
    Fade,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MultiOutputMode {
    #[default]
    Independent,
    Clone,
    Span,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InputMode {
    #[default]
    Direct,
    BackgroundProxy,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IntegrationsConfig {
    #[serde(default = "default_media_integration")]
    pub media: bool,
    #[serde(default)]
    pub audio_spectrum: bool,
    #[serde(default = "default_audio_source")]
    pub audio_source: String,
    #[serde(default = "default_audio_sample_rate")]
    pub audio_sample_rate: u32,
    #[serde(default = "default_audio_update_hz")]
    pub audio_update_hz: u32,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeRuleAction {
    #[default]
    Keep,
    Mute,
    Pause,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AppRuleCondition {
    /// Matches whenever a window of this application is present on the workspace.
    #[default]
    Any,
    Focused,
    Maximized,
    Fullscreen,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppRule {
    /// Case-insensitive substring or `*` glob matched against Wayland `app_id` / GNOME `wm_class`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    /// Case-insensitive substring or `*` glob matched against the window title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub when: AppRuleCondition,
    #[serde(default)]
    pub action: RuntimeRuleAction,
    /// When true, a matching window applies `action` to every output, not just its own.
    #[serde(default)]
    pub all_outputs: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeRulesConfig {
    #[serde(default)]
    pub focused: RuntimeRuleAction,
    #[serde(default)]
    pub maximized: RuntimeRuleAction,
    #[serde(default)]
    pub fullscreen: RuntimeRuleAction,
    /// When true, a rule triggered on any output (e.g. a maximized window on
    /// one monitor) pauses or mutes the wallpaper on every output.
    #[serde(default)]
    pub all_outputs: bool,
    /// When true, a fullscreen or borderless window covering any monitor
    /// (typically a game) applies the fullscreen rule to every monitor.
    #[serde(default)]
    pub fullscreen_all_outputs: bool,
    /// Ordered per-application overrides. The first matching rule wins for a window;
    /// an action of `keep` exempts the window from global focused/maximized/fullscreen rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<AppRule>,
}

/// Optional power-aware and session-aware limits; no effect until configured.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdaptiveConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_battery_fps: Option<u32>,
    #[serde(default)]
    pub on_battery: RuntimeRuleAction,
    /// Battery percentage threshold (1..=100) at or below which `on_low_battery` applies on battery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_battery_percent: Option<u8>,
    /// Action when battery percentage is at or below `low_battery_percent` (defaults to `pause`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_low_battery: Option<RuntimeRuleAction>,
    /// Pause wallpapers while the user session is locked or preparing for sleep.
    #[serde(default)]
    pub pause_on_lock: bool,
    /// Pause wallpapers after this many seconds of Wayland input idle (`ext-idle-notify-v1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_on_idle_secs: Option<u32>,
}

impl AdaptiveConfig {
    pub fn is_disabled(&self) -> bool {
        self.on_battery_fps.is_none()
            && self.on_battery == RuntimeRuleAction::Keep
            && self.low_battery_percent.is_none()
            && self.on_low_battery.is_none()
            && !self.pause_on_lock
            && self.pause_on_idle_secs.is_none()
    }

    pub fn effective_low_battery_action(&self) -> RuntimeRuleAction {
        self.on_low_battery.unwrap_or(RuntimeRuleAction::Pause)
    }
}

/// Ordered profile-selection conditions. The first matching entry has priority.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SceneConfig {
    #[serde(default = "scene_enabled", skip_serializing_if = "scene_enabled_value")]
    pub enabled: bool,
    /// Optional location latitude (`-90..=90`) for `sunrise`/`sunset` scene rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latitude: Option<f64>,
    /// Optional location longitude (`-180..=180`) for `sunrise`/`sunset` scene rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub longitude: Option<f64>,
    #[serde(default)]
    pub rules: Vec<SceneRule>,
}

fn scene_enabled() -> bool {
    true
}

fn scene_enabled_value(enabled: &bool) -> bool {
    *enabled
}

impl Default for SceneConfig {
    fn default() -> Self {
        Self { enabled: true, latitude: None, longitude: None, rules: Vec::new() }
    }
}

impl SceneConfig {
    pub fn is_empty(&self) -> bool {
        self.enabled && self.latitude.is_none() && self.longitude.is_none() && self.rules.is_empty()
    }

    pub fn validate(&self) -> Result<(), String> {
        let has_coords = match (self.latitude, self.longitude) {
            (None, None) => false,
            (Some(lat), Some(lon)) => {
                if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
                    return Err("scenes.latitude must be between -90 and 90".into());
                }
                if !lon.is_finite() || !(-180.0..=180.0).contains(&lon) {
                    return Err("scenes.longitude must be between -180 and 180".into());
                }
                true
            }
            _ => {
                return Err("scenes.latitude and scenes.longitude must both be set together".into());
            }
        };

        for (index, rule) in self.rules.iter().enumerate() {
            if rule.profile.trim().is_empty() {
                return Err(format!("scenes.rules[{index}].profile must not be empty"));
            }
            match (&rule.start, &rule.end) {
                (None, None) => {}
                (Some(start), Some(end)) => {
                    let start_solar = crate::solar::parse_solar_spec(start).is_some();
                    let end_solar = crate::solar::parse_solar_spec(end).is_some();
                    let start_valid = parse_clock_time(start).is_some() || start_solar;
                    let end_valid = parse_clock_time(end).is_some() || end_solar;
                    if !start_valid || !end_valid {
                        return Err(format!(
                            "scenes.rules[{index}] requires start and end in HH:MM or sunrise/sunset[±N] format"
                        ));
                    }
                    if (start_solar || end_solar) && !has_coords {
                        return Err(format!(
                            "scenes.rules[{index}] uses sunrise/sunset and requires scenes.latitude and scenes.longitude"
                        ));
                    }
                }
                _ => {
                    return Err(format!(
                        "scenes.rules[{index}] requires start and end in HH:MM or sunrise/sunset[±N] format"
                    ))
                }
            }
            if rule.outputs.iter().any(|name| name.trim().is_empty()) {
                return Err(format!("scenes.rules[{index}].outputs contains an empty output name"));
            }
        }
        Ok(())
    }
}

/// Strict HH:MM local-time parser used by both validation and scheduling.
pub fn parse_clock_time(value: &str) -> Option<u16> {
    let (hours, minutes) = value.split_once(':')?;
    if hours.len() != 2
        || minutes.len() != 2
        || !hours.bytes().all(|byte| byte.is_ascii_digit())
        || !minutes.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let hours = hours.parse::<u16>().ok()?;
    let minutes = minutes.parse::<u16>().ok()?;
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SceneRule {
    pub profile: String,
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub end: Option<String>,
    #[serde(default)]
    pub days: Vec<SceneDay>,
    #[serde(default)]
    pub power: Option<ScenePower>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<SceneAppearance>,
    #[serde(default)]
    pub outputs: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SceneAppearance {
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SceneDay {
    #[default]
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ScenePower {
    Ac,
    Battery,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    // Older GUI versions serialized the implicit default as layer_shell.
    #[default]
    #[serde(alias = "layer_shell")]
    Auto,
    #[serde(rename = "force_layer_shell")]
    LayerShell,
    Gnome,
    Plasma,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScaleMode {
    Fit,
    #[default]
    Cover,
    Stretch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RendererConfig {
    #[serde(default = "default_renderer_library_path")]
    pub library_path: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub assets_path: String,
    #[serde(default = "default_renderer_cache_path")]
    pub cache_path: String,
    #[serde(default = "default_prefer_dmabuf")]
    pub prefer_dmabuf: bool,
    #[serde(default = "default_allow_shm_fallback")]
    pub allow_shm_fallback: bool,
    #[serde(default = "default_renderer_fps")]
    pub fps: u32,
    /// Hard upper bound applied to every wallpaper profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_fps: Option<u32>,
    #[serde(default = "default_renderer_speed")]
    pub speed: f32,
    #[serde(default = "default_renderer_volume")]
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
    #[serde(default = "default_renderer_msaa_samples")]
    pub msaa_samples: u32,
    #[serde(default)]
    pub options_json: Option<String>,
    #[serde(default)]
    pub render_width: Option<u32>,
    #[serde(default)]
    pub render_height: Option<u32>,
    #[serde(default)]
    pub fill_mode: WallpaperFillMode,
    #[serde(default)]
    pub rotation_degrees: u32,
}

#[derive(Debug, Clone)]
pub struct LaunchSettings {
    pub assets_path: String,
    pub workshop_path: String,
    pub renderer_library_path: String,
    pub renderer_cache_path: String,
    pub prefer_dmabuf: bool,
    pub allow_shm_fallback: bool,
    pub interactive: bool,
    pub input_mode: InputMode,
    pub backend: Backend,
    pub fps_limit: u32,
    pub msaa_samples: u32,
    pub show_fps: bool,
    pub scale_mode: ScaleMode,
    pub multi_output_mode: MultiOutputMode,
    pub transition: TransitionMode,
    pub transition_duration_ms: u32,
    pub force_scene_audio_loop: bool,
    pub options_json: Option<String>,
    pub hooks: HooksConfig,
    pub wallpapers: BTreeMap<String, WallpaperSettings>,
    pub playlists: PlaylistConfig,
    pub outputs: BTreeMap<String, OutputBinding>,
    pub profiles: ProfileConfig,
    pub integrations: IntegrationsConfig,
    pub rules: RuntimeRulesConfig,
    pub adaptive: AdaptiveConfig,
    pub scenes: SceneConfig,
}

fn default_interactive() -> bool {
    true
}

fn default_fps_report_interval_secs() -> u64 {
    1
}

fn default_transition_duration_ms() -> u32 {
    400
}

fn default_renderer_library_path() -> String {
    String::new()
}

fn default_renderer_cache_path() -> String {
    "~/.cache/we-layerd/renderer".to_string()
}

fn default_prefer_dmabuf() -> bool {
    true
}

fn default_allow_shm_fallback() -> bool {
    true
}

fn default_renderer_fps() -> u32 {
    60
}

fn default_renderer_speed() -> f32 {
    1.0
}

fn default_renderer_volume() -> f32 {
    1.0
}

fn default_renderer_msaa_samples() -> u32 {
    1
}

fn default_media_integration() -> bool {
    true
}

fn default_audio_source() -> String {
    "@DEFAULT_MONITOR@".to_string()
}

fn default_audio_sample_rate() -> u32 {
    48_000
}

fn default_audio_update_hz() -> u32 {
    30
}

impl Default for RendererConfig {
    fn default() -> Self {
        Self {
            library_path: default_renderer_library_path(),
            source: String::new(),
            assets_path: String::new(),
            cache_path: default_renderer_cache_path(),
            prefer_dmabuf: default_prefer_dmabuf(),
            allow_shm_fallback: default_allow_shm_fallback(),
            fps: default_renderer_fps(),
            max_fps: None,
            speed: default_renderer_speed(),
            volume: default_renderer_volume(),
            muted: false,
            msaa_samples: default_renderer_msaa_samples(),
            options_json: None,
            render_width: None,
            render_height: None,
            fill_mode: WallpaperFillMode::Cover,
            rotation_degrees: 0,
        }
    }
}

impl Default for IntegrationsConfig {
    fn default() -> Self {
        Self {
            media: default_media_integration(),
            audio_spectrum: false,
            audio_source: default_audio_source(),
            audio_sample_rate: default_audio_sample_rate(),
            audio_update_hz: default_audio_update_hz(),
        }
    }
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            backend: Backend::default(),
            interactive: default_interactive(),
            input_mode: InputMode::default(),
            show_fps: false,
            fps_report_interval_secs: default_fps_report_interval_secs(),
            scale_mode: ScaleMode::default(),
            multi_output_mode: MultiOutputMode::default(),
            transition: TransitionMode::default(),
            transition_duration_ms: default_transition_duration_ms(),
            force_scene_audio_loop: false,
            workshop_path: String::new(),
        }
    }
}

impl Default for LaunchSettings {
    fn default() -> Self {
        Self {
            assets_path: String::new(),
            workshop_path: String::new(),
            renderer_library_path: default_renderer_library_path(),
            renderer_cache_path: default_renderer_cache_path(),
            prefer_dmabuf: default_prefer_dmabuf(),
            allow_shm_fallback: default_allow_shm_fallback(),
            interactive: true,
            input_mode: InputMode::default(),
            backend: Backend::default(),
            fps_limit: 60,
            msaa_samples: 1,
            show_fps: false,
            scale_mode: ScaleMode::Cover,
            multi_output_mode: MultiOutputMode::Independent,
            transition: TransitionMode::None,
            transition_duration_ms: default_transition_duration_ms(),
            force_scene_audio_loop: false,
            options_json: None,
            hooks: HooksConfig::default(),
            wallpapers: BTreeMap::new(),
            playlists: PlaylistConfig::default(),
            outputs: BTreeMap::new(),
            profiles: ProfileConfig::default(),
            integrations: IntegrationsConfig::default(),
            rules: RuntimeRulesConfig::default(),
            adaptive: AdaptiveConfig::default(),
            scenes: SceneConfig::default(),
        }
    }
}

pub fn build_config(settings: &LaunchSettings, project_json: &Path) -> AppConfig {
    let mut cfg = AppConfig::default();
    cfg.general.interactive = settings.interactive;
    cfg.general.input_mode = settings.input_mode;
    cfg.general.backend = settings.backend;
    cfg.general.show_fps = settings.show_fps;
    cfg.general.scale_mode = settings.scale_mode;
    cfg.general.multi_output_mode = settings.multi_output_mode;
    cfg.general.transition = settings.transition;
    cfg.general.transition_duration_ms = settings.transition_duration_ms.clamp(50, 5000);
    cfg.general.force_scene_audio_loop = settings.force_scene_audio_loop;
    cfg.general.workshop_path = settings.workshop_path.clone();
    cfg.renderer.library_path = settings.renderer_library_path.clone();
    cfg.renderer.cache_path = settings.renderer_cache_path.clone();
    cfg.renderer.prefer_dmabuf = settings.prefer_dmabuf;
    cfg.renderer.allow_shm_fallback = settings.allow_shm_fallback;
    cfg.renderer.fps = settings.fps_limit.clamp(1, 360);
    cfg.renderer.max_fps = Some(settings.fps_limit.clamp(1, 360));
    cfg.renderer.msaa_samples = settings.msaa_samples.max(1);
    cfg.renderer.options_json = settings.options_json.clone();
    cfg.hooks = settings.hooks.clone();
    cfg.playlists = settings.playlists.clone();
    cfg.outputs = settings.outputs.clone();
    cfg.profiles = settings.profiles.clone();
    cfg.integrations = settings.integrations.clone();
    cfg.rules = settings.rules.clone();
    cfg.adaptive = settings.adaptive;
    cfg.scenes = settings.scenes.clone();
    cfg.renderer.source = project_json.parent().unwrap_or(project_json).display().to_string();
    cfg.renderer.assets_path =
        Path::new(&settings.assets_path).join("assets").display().to_string();
    cfg
}

pub fn build_config_for_wallpaper(
    settings: &LaunchSettings,
    wallpaper_id: &str,
    project_json: &Path,
) -> Result<AppConfig> {
    let mut config = build_config(settings, project_json);
    let wallpaper =
        settings.wallpapers.get(wallpaper_id).cloned().unwrap_or_else(|| WallpaperSettings {
            msaa_samples: settings.msaa_samples.max(1),
            ..WallpaperSettings::default()
        });
    let fps_limit = config.renderer.max_fps.unwrap_or(settings.fps_limit).clamp(1, 360);
    config.renderer.fps = wallpaper.fps.min(fps_limit).clamp(1, 360);
    config.renderer.speed = wallpaper.speed;
    config.renderer.volume = wallpaper.volume;
    config.renderer.muted = wallpaper.muted;
    config.renderer.msaa_samples = wallpaper.msaa_samples.max(1);
    config.renderer.fill_mode = wallpaper.fill_mode;
    config.renderer.rotation_degrees = wallpaper.rotation_degrees.degrees();
    match wallpaper.render_resolution {
        RenderResolution::Automatic => {
            config.renderer.render_width = None;
            config.renderer.render_height = None;
        }
        RenderResolution::Fixed { width, height } => {
            config.renderer.render_width = Some(width.max(1));
            config.renderer.render_height = Some(height.max(1));
        }
    }
    config.renderer.options_json = Some(merge_scene_source_options(
        settings.options_json.as_deref(),
        Some(wallpaper.user_properties),
        settings.force_scene_audio_loop,
    )?);
    config.wallpapers = settings.wallpapers.clone();
    config.playlists = settings.playlists.clone();
    config.outputs = settings.outputs.clone();
    config.profiles = settings.profiles.clone();
    Ok(config)
}

pub fn save_config(path: &Path, config: &AppConfig) -> Result<()> {
    let _lock = acquire_config_lock(path)?;
    let document = toml::Value::try_from(config).context("failed to serialize config")?;
    save_config_document(path, &document)
}

pub fn load_launch_settings(path: &Path) -> Result<LaunchSettings> {
    let raw =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    let cfg: AppConfig =
        toml::from_str(&raw).with_context(|| format!("invalid TOML in {}", path.display()))?;

    Ok(LaunchSettings {
        assets_path: Path::new(&cfg.renderer.assets_path)
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .display()
            .to_string(),
        workshop_path: if !cfg.general.workshop_path.trim().is_empty() {
            cfg.general.workshop_path
        } else {
            derive_workshop_root(&cfg.renderer.source)
        },
        renderer_library_path: cfg.renderer.library_path,
        renderer_cache_path: cfg.renderer.cache_path,
        prefer_dmabuf: cfg.renderer.prefer_dmabuf,
        allow_shm_fallback: cfg.renderer.allow_shm_fallback,
        interactive: cfg.general.interactive,
        input_mode: cfg.general.input_mode,
        backend: cfg.general.backend,
        fps_limit: cfg.renderer.max_fps.unwrap_or(cfg.renderer.fps).clamp(1, 360),
        msaa_samples: cfg.renderer.msaa_samples.max(1),
        show_fps: cfg.general.show_fps,
        scale_mode: cfg.general.scale_mode,
        multi_output_mode: cfg.general.multi_output_mode,
        transition: cfg.general.transition,
        transition_duration_ms: cfg.general.transition_duration_ms.clamp(50, 5000),
        force_scene_audio_loop: cfg.general.force_scene_audio_loop,
        options_json: cfg.renderer.options_json,
        hooks: cfg.hooks,
        wallpapers: cfg.wallpapers,
        playlists: cfg.playlists,
        outputs: cfg.outputs,
        profiles: cfg.profiles,
        integrations: cfg.integrations,
        rules: cfg.rules,
        adaptive: cfg.adaptive,
        scenes: cfg.scenes,
    })
}

pub fn merge_scene_source_options(
    raw_options: Option<&str>,
    user_properties: Option<BTreeMap<String, serde_json::Value>>,
    force_scene_audio_loop: bool,
) -> Result<String> {
    let mut options = match raw_options {
        Some(raw) => serde_json::from_str::<serde_json::Value>(raw)
            .context("renderer.options_json must be valid JSON")?,
        None => serde_json::json!({}),
    };
    let Some(root) = options.as_object_mut() else {
        bail!("renderer.options_json must be a JSON object");
    };
    match root.get("version") {
        Some(version) if version.as_u64() == Some(1) => {}
        Some(version) => bail!("unsupported renderer.options_json version: {version}"),
        None => {
            root.insert("version".to_string(), serde_json::json!(1));
        }
    }

    let scene = root.entry("scene").or_insert_with(|| serde_json::json!({}));
    if !scene.is_object() {
        bail!("renderer.options_json scene field must be an object");
    }
    let scene = scene.as_object_mut().expect("scene options are an object");
    if let Some(user_properties) = user_properties {
        scene.insert("userProperties".to_string(), serde_json::json!(user_properties));
    }

    let audio = scene.entry("audio").or_insert_with(|| serde_json::json!({}));
    if !audio.is_object() {
        bail!("renderer.options_json scene.audio field must be an object");
    }
    audio
        .as_object_mut()
        .expect("audio options are an object")
        .insert("forceLoop".to_string(), serde_json::json!(force_scene_audio_loop));

    Ok(options.to_string())
}

pub fn save_force_scene_audio_loop(path: &Path, enabled: bool) -> Result<()> {
    update_config_document(path, |root| {
        let general = root.entry("general").or_insert_with(|| toml::Value::Table(Default::default()));
        let Some(general) = general.as_table_mut() else {
            bail!("general config in {} must be a TOML table", path.display());
        };
        general.insert("force_scene_audio_loop".to_string(), toml::Value::Boolean(enabled));
        Ok(())
    })
}

pub fn save_integrations_and_rules(
    path: &Path,
    integrations: &IntegrationsConfig,
    rules: &RuntimeRulesConfig,
) -> Result<()> {
    let integrations_val =
        toml::Value::try_from(integrations).context("failed to serialize host integrations")?;
    let rules_val = toml::Value::try_from(rules).context("failed to serialize runtime rules")?;
    update_config_document(path, |root| {
        root.insert("integrations".to_string(), integrations_val);
        root.insert("rules".to_string(), rules_val);
        Ok(())
    })
}

/// Save only automation-related sections, leaving unrelated wallpaper settings untouched.
pub fn save_scene_settings(
    path: &Path,
    scenes: &SceneConfig,
    adaptive: &AdaptiveConfig,
) -> Result<()> {
    scenes.validate().map_err(anyhow::Error::msg)?;
    if let Some(fps) = adaptive.on_battery_fps {
        anyhow::ensure!(
            (1..=360).contains(&fps),
            "adaptive.on_battery_fps must be between 1 and 360"
        );
    }
    if let Some(percent) = adaptive.low_battery_percent {
        anyhow::ensure!(
            (1..=100).contains(&percent),
            "adaptive.low_battery_percent must be between 1 and 100"
        );
    }
    if let Some(secs) = adaptive.pause_on_idle_secs {
        anyhow::ensure!(secs >= 1, "adaptive.pause_on_idle_secs must be at least 1");
    }
    let scenes_val = if scenes.is_empty() { None } else { Some(toml::Value::try_from(scenes)?) };
    let adaptive_val =
        if adaptive.is_disabled() { None } else { Some(toml::Value::try_from(adaptive)?) };
    update_config_document(path, |root| {
        match scenes_val {
            Some(v) => {
                root.insert("scenes".to_string(), v);
            }
            None => {
                root.remove("scenes");
            }
        }
        match adaptive_val {
            Some(v) => {
                root.insert("adaptive".to_string(), v);
            }
            None => {
                root.remove("adaptive");
            }
        }
        Ok(())
    })
}

pub fn save_playlists(path: &Path, playlists: &PlaylistConfig) -> Result<()> {
    let playlists_val = toml::Value::try_from(playlists).context("failed to serialize playlists")?;
    update_config_document(path, |root| {
        root.insert("playlists".to_string(), playlists_val);
        Ok(())
    })
}

pub fn save_outputs(path: &Path, outputs: &BTreeMap<String, OutputBinding>) -> Result<()> {
    let outputs_val =
        toml::Value::try_from(outputs).context("failed to serialize output bindings")?;
    update_config_document(path, |root| {
        root.insert("outputs".to_string(), outputs_val);
        Ok(())
    })
}

pub fn save_profiles_and_outputs(
    path: &Path,
    profiles: &ProfileConfig,
    outputs: &BTreeMap<String, OutputBinding>,
) -> Result<()> {
    let profiles_val =
        toml::Value::try_from(profiles).context("failed to serialize output profiles")?;
    let outputs_val =
        toml::Value::try_from(outputs).context("failed to serialize output bindings")?;
    update_config_document(path, |root| {
        root.insert("profiles".to_string(), profiles_val);
        root.insert("outputs".to_string(), outputs_val);
        Ok(())
    })
}

/// Apply changes to named profiles and their automation references in one atomic file replace.
pub fn save_profiles_outputs_and_scenes(
    path: &Path,
    profiles: &ProfileConfig,
    outputs: &BTreeMap<String, OutputBinding>,
    scenes: &SceneConfig,
) -> Result<()> {
    scenes.validate().map_err(anyhow::Error::msg)?;
    let profiles_val = toml::Value::try_from(profiles)?;
    let outputs_val = toml::Value::try_from(outputs)?;
    let scenes_val = if scenes.is_empty() { None } else { Some(toml::Value::try_from(scenes)?) };
    update_config_document(path, |root| {
        root.insert("profiles".into(), profiles_val);
        root.insert("outputs".into(), outputs_val);
        match scenes_val {
            Some(v) => {
                root.insert("scenes".into(), v);
            }
            None => {
                root.remove("scenes");
            }
        }
        Ok(())
    })
}

pub fn save_playlists_profiles_and_outputs(
    path: &Path,
    playlists: &PlaylistConfig,
    profiles: &ProfileConfig,
    outputs: &BTreeMap<String, OutputBinding>,
) -> Result<()> {
    let playlists_val = toml::Value::try_from(playlists).context("failed to serialize playlists")?;
    let profiles_val =
        toml::Value::try_from(profiles).context("failed to serialize output profiles")?;
    let outputs_val =
        toml::Value::try_from(outputs).context("failed to serialize output bindings")?;
    update_config_document(path, |root| {
        root.insert("playlists".to_string(), playlists_val);
        root.insert("profiles".to_string(), profiles_val);
        root.insert("outputs".to_string(), outputs_val);
        Ok(())
    })
}

fn apply_global_launch_settings(
    root: &mut toml::map::Map<String, toml::Value>,
    settings: &LaunchSettings,
) -> Result<()> {
    let general = root
        .entry("general".to_string())
        .or_insert_with(|| toml::Value::Table(Default::default()));
    let Some(general_table) = general.as_table_mut() else {
        bail!("[general] in config must be a TOML table");
    };
    general_table.insert("interactive".to_string(), toml::Value::Boolean(settings.interactive));
    general_table.insert(
        "input_mode".to_string(),
        toml::Value::try_from(settings.input_mode).context("failed to serialize input_mode")?,
    );
    general_table.insert("show_fps".to_string(), toml::Value::Boolean(settings.show_fps));
    general_table.insert(
        "scale_mode".to_string(),
        toml::Value::try_from(settings.scale_mode).context("failed to serialize scale_mode")?,
    );
    general_table.insert(
        "force_scene_audio_loop".to_string(),
        toml::Value::Boolean(settings.force_scene_audio_loop),
    );
    let workshop_path = settings.workshop_path.trim();
    if workshop_path.is_empty() {
        general_table.remove("workshop_path");
    } else {
        general_table.insert(
            "workshop_path".to_string(),
            toml::Value::String(workshop_path.to_string()),
        );
    }

    let renderer = root
        .entry("renderer".to_string())
        .or_insert_with(|| toml::Value::Table(Default::default()));
    let Some(renderer_table) = renderer.as_table_mut() else {
        bail!("[renderer] in config must be a TOML table");
    };
    renderer_table.insert(
        "library_path".to_string(),
        toml::Value::String(settings.renderer_library_path.clone()),
    );
    renderer_table.insert(
        "cache_path".to_string(),
        toml::Value::String(settings.renderer_cache_path.clone()),
    );
    renderer_table.insert(
        "prefer_dmabuf".to_string(),
        toml::Value::Boolean(settings.prefer_dmabuf),
    );
    renderer_table.insert(
        "allow_shm_fallback".to_string(),
        toml::Value::Boolean(settings.allow_shm_fallback),
    );
    renderer_table.insert(
        "max_fps".to_string(),
        toml::Value::Integer(i64::from(settings.fps_limit.clamp(1, 360))),
    );
    let assets_path = settings.assets_path.trim();
    let formatted_assets = if assets_path.is_empty() {
        String::new()
    } else {
        Path::new(assets_path).join("assets").display().to_string()
    };
    renderer_table.insert("assets_path".to_string(), toml::Value::String(formatted_assets));
    Ok(())
}

pub fn save_global_launch_settings(path: &Path, settings: &LaunchSettings) -> Result<()> {
    update_config_document(path, |root| apply_global_launch_settings(root, settings))
}

pub fn save_multi_output_playback_config(path: &Path, settings: &LaunchSettings) -> Result<()> {
    let wallpapers_val = toml::Value::try_from(&settings.wallpapers)
        .context("failed to serialize wallpaper profiles")?;
    let playlists_val =
        toml::Value::try_from(&settings.playlists).context("failed to serialize playlists")?;
    let profiles_val =
        toml::Value::try_from(&settings.profiles).context("failed to serialize output profiles")?;
    let outputs_val =
        toml::Value::try_from(&settings.outputs).context("failed to serialize output bindings")?;
    update_config_document(path, |root| {
        apply_global_launch_settings(root, settings)?;
        root.insert("wallpapers".to_string(), wallpapers_val);
        root.insert("playlists".to_string(), playlists_val);
        root.insert("profiles".to_string(), profiles_val);
        root.insert("outputs".to_string(), outputs_val);
        Ok(())
    })
}

pub fn save_wallpapers_playlists_profiles_and_outputs(
    path: &Path,
    wallpapers: &BTreeMap<String, WallpaperSettings>,
    playlists: &PlaylistConfig,
    profiles: &ProfileConfig,
    outputs: &BTreeMap<String, OutputBinding>,
) -> Result<()> {
    let wallpapers_val =
        toml::Value::try_from(wallpapers).context("failed to serialize wallpaper profiles")?;
    let playlists_val = toml::Value::try_from(playlists).context("failed to serialize playlists")?;
    let profiles_val =
        toml::Value::try_from(profiles).context("failed to serialize output profiles")?;
    let outputs_val =
        toml::Value::try_from(outputs).context("failed to serialize output bindings")?;
    update_config_document(path, |root| {
        root.insert("wallpapers".to_string(), wallpapers_val);
        root.insert("playlists".to_string(), playlists_val);
        root.insert("profiles".to_string(), profiles_val);
        root.insert("outputs".to_string(), outputs_val);
        Ok(())
    })
}

pub fn save_wallpapers(
    path: &Path,
    wallpapers: &BTreeMap<String, WallpaperSettings>,
) -> Result<()> {
    let wallpapers_val =
        toml::Value::try_from(wallpapers).context("failed to serialize wallpaper profiles")?;
    update_config_document(path, |root| {
        root.insert("wallpapers".to_string(), wallpapers_val);
        Ok(())
    })
}

pub fn save_wallpapers_and_outputs(
    path: &Path,
    wallpapers: &BTreeMap<String, WallpaperSettings>,
    outputs: &BTreeMap<String, OutputBinding>,
) -> Result<()> {
    let wallpapers_val =
        toml::Value::try_from(wallpapers).context("failed to serialize wallpaper profiles")?;
    let outputs_val =
        toml::Value::try_from(outputs).context("failed to serialize output bindings")?;
    update_config_document(path, |root| {
        root.insert("wallpapers".to_string(), wallpapers_val);
        root.insert("outputs".to_string(), outputs_val);
        Ok(())
    })
}

pub fn save_wallpapers_playlists_and_outputs(
    path: &Path,
    wallpapers: &BTreeMap<String, WallpaperSettings>,
    playlists: &PlaylistConfig,
    outputs: &BTreeMap<String, OutputBinding>,
) -> Result<()> {
    let wallpapers_val =
        toml::Value::try_from(wallpapers).context("failed to serialize wallpaper profiles")?;
    let playlists_val = toml::Value::try_from(playlists).context("failed to serialize playlists")?;
    let outputs_val =
        toml::Value::try_from(outputs).context("failed to serialize output bindings")?;
    update_config_document(path, |root| {
        root.insert("wallpapers".to_string(), wallpapers_val);
        root.insert("playlists".to_string(), playlists_val);
        root.insert("outputs".to_string(), outputs_val);
        Ok(())
    })
}

pub fn save_playlists_and_outputs(
    path: &Path,
    playlists: &PlaylistConfig,
    outputs: &BTreeMap<String, OutputBinding>,
) -> Result<()> {
    let playlists_val = toml::Value::try_from(playlists).context("failed to serialize playlists")?;
    let outputs_val =
        toml::Value::try_from(outputs).context("failed to serialize output bindings")?;
    update_config_document(path, |root| {
        root.insert("playlists".to_string(), playlists_val);
        root.insert("outputs".to_string(), outputs_val);
        Ok(())
    })
}

struct ConfigLockGuard {
    path: std::path::PathBuf,
}

impl Drop for ConfigLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn acquire_config_lock(path: &Path) -> Result<ConfigLockGuard> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or("config.toml");
    let lock_path = path.with_file_name(format!(".{file_name}.lock"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let stale_after = std::time::Duration::from_secs(30);

    loop {
        match OpenOptions::new().write(true).create_new(true).open(&lock_path) {
            Ok(mut file) => {
                let _ = writeln!(file, "{}", std::process::id());
                return Ok(ConfigLockGuard { path: lock_path });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let is_stale = fs::metadata(&lock_path)
                    .and_then(|meta| meta.modified())
                    .ok()
                    .and_then(|modified| modified.elapsed().ok())
                    .is_some_and(|age| age >= stale_after);
                if is_stale {
                    let _ = fs::remove_file(&lock_path);
                    continue;
                }
                if std::time::Instant::now() >= deadline {
                    bail!("timed out waiting for config lock {}", lock_path.display());
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to acquire config lock {}", lock_path.display()));
            }
        }
    }
}

fn update_config_document<F>(path: &Path, mutate: F) -> Result<()>
where
    F: FnOnce(&mut toml::map::Map<String, toml::Value>) -> Result<()>,
{
    let _lock = acquire_config_lock(path)?;
    let mut document = load_config_document(path)?;
    let Some(root) = document.as_table_mut() else {
        bail!("config root in {} must be a TOML table", path.display());
    };
    mutate(root)?;
    save_config_document(path, &document)
}

fn load_config_document(path: &Path) -> Result<toml::Value> {
    match fs::read_to_string(path) {
        Ok(raw) => toml::from_str::<toml::Value>(&raw)
            .with_context(|| format!("invalid TOML in {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(toml::Value::Table(Default::default()))
        }
        Err(error) => Err(error).with_context(|| format!("failed to read {}", path.display())),
    }
}

fn save_config_document(path: &Path, document: &toml::Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let serialized = toml::to_string_pretty(&document).context("failed to serialize config")?;
    let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or("config.toml");
    let sequence = CONFIG_TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary =
        path.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), sequence));
    let mut temporary_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .with_context(|| format!("failed to create {}", temporary.display()))?;
    if let Err(error) =
        temporary_file.write_all(serialized.as_bytes()).and_then(|_| temporary_file.sync_all())
    {
        drop(temporary_file);
        let _ = fs::remove_file(&temporary);
        return Err(error).with_context(|| format!("failed to write {}", temporary.display()));
    }
    drop(temporary_file);
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error).with_context(|| format!("failed to replace {}", path.display()));
    }
    Ok(())
}

fn derive_workshop_root(source: &str) -> String {
    let source_path = Path::new(source);
    source_path.parent().map(|path| path.display().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{
        build_config, build_config_for_wallpaper, load_launch_settings, merge_scene_source_options,
        save_force_scene_audio_loop, save_integrations_and_rules, save_outputs, save_playlists,
        save_profiles_and_outputs, save_scene_settings, save_wallpapers_playlists_and_outputs,
        AdaptiveConfig, AppConfig, Backend, HookCommand, HooksConfig, InputMode,
        IntegrationsConfig, LaunchSettings, OutputBinding, RuntimeRuleAction, RuntimeRulesConfig,
        ScaleMode, SceneConfig, SceneDay, ScenePower, SceneRule,
    };
    use crate::playlist::{Playlist, PlaylistConfig, PlaylistItem, PlaylistMode};
    use crate::profile::{OutputProfile, ProfileConfig};
    use crate::wallpaper::settings::{
        RenderResolution, Rotation, WallpaperFillMode, WallpaperSettings,
    };

    fn unique_temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("we-layerd-{name}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn build_config_writes_renderer_native_source_and_assets() {
        let hooks = HooksConfig {
            wallpaper_applied: Some(HookCommand {
                command: "theme-sync".to_string(),
                args: vec!["--force".to_string()],
            }),
            ..HooksConfig::default()
        };
        let settings = LaunchSettings {
            assets_path: "/steam/steamapps/common/wallpaper_engine".to_string(),
            fps_limit: 144,
            interactive: false,
            scale_mode: ScaleMode::Fit,
            options_json: Some("{\"demo\":true}".to_string()),
            hooks: hooks.clone(),
            ..LaunchSettings::default()
        };

        let cfg = build_config(&settings, Path::new("/tmp/item/project.json"));

        assert_eq!(cfg.renderer.source, "/tmp/item");
        assert_eq!(
            Path::new(&cfg.renderer.assets_path),
            Path::new("/steam/steamapps/common/wallpaper_engine").join("assets")
        );
        assert_eq!(cfg.renderer.fps, 144);
        assert_eq!(cfg.renderer.options_json.as_deref(), Some("{\"demo\":true}"));
        assert!(!cfg.general.interactive);
        assert_eq!(cfg.general.scale_mode, ScaleMode::Fit);
        assert_eq!(cfg.hooks, hooks);
    }

    #[test]
    fn build_config_for_wallpaper_uses_only_the_selected_wallpaper_profile() {
        let mut settings = LaunchSettings { fps_limit: 144, ..LaunchSettings::default() };
        let mut user_properties = std::collections::BTreeMap::new();
        user_properties.insert("language".to_string(), serde_json::json!("3"));
        settings.wallpapers.insert(
            "alpha".to_string(),
            WallpaperSettings {
                fps: 144,
                speed: 1.5,
                volume: 0.4,
                muted: true,
                msaa_samples: 8,
                render_resolution: RenderResolution::Fixed { width: 2560, height: 1440 },
                fill_mode: WallpaperFillMode::Fit,
                rotation_degrees: Rotation::Deg90,
                user_properties,
            },
        );

        let cfg =
            build_config_for_wallpaper(&settings, "alpha", Path::new("/tmp/alpha/project.json"))
                .expect("wallpaper config");
        assert_eq!(cfg.renderer.fps, 144);
        assert_eq!(cfg.renderer.speed, 1.5);
        assert_eq!(cfg.renderer.volume, 0.4);
        assert!(cfg.renderer.muted);
        assert_eq!(cfg.renderer.msaa_samples, 8);
        assert_eq!(cfg.renderer.render_width, Some(2560));
        assert_eq!(cfg.renderer.render_height, Some(1440));
        assert_eq!(cfg.renderer.fill_mode, WallpaperFillMode::Fit);
        assert_eq!(cfg.renderer.rotation_degrees, 90);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(
                cfg.renderer.options_json.as_deref().expect("source options"),
            )
            .expect("valid source options"),
            serde_json::json!({
                "version": 1,
                "scene": {
                    "audio": { "forceLoop": false },
                    "userProperties": { "language": "3" }
                }
            })
        );
    }

    #[test]
    fn build_config_for_wallpaper_clamps_profile_fps_to_global_limit() {
        let mut settings = LaunchSettings { fps_limit: 30, ..LaunchSettings::default() };
        settings.wallpapers.insert(
            "alpha".to_string(),
            WallpaperSettings { fps: 144, ..WallpaperSettings::default() },
        );

        let cfg =
            build_config_for_wallpaper(&settings, "alpha", Path::new("/tmp/alpha/project.json"))
                .expect("wallpaper config");

        assert_eq!(cfg.renderer.fps, 30);
        assert_eq!(cfg.renderer.max_fps, Some(30));
    }

    #[test]
    fn build_config_for_wallpaper_merges_scene_options_and_audio_override() {
        let mut settings = LaunchSettings {
            force_scene_audio_loop: true,
            options_json: Some(
                serde_json::json!({
                    "version": 1,
                    "futureOption": { "keep": true },
                    "scene": {
                        "audio": { "futureAudioOption": 7 },
                        "graphviz": { "enabled": true },
                        "userProperties": { "stale": true }
                    }
                })
                .to_string(),
            ),
            ..LaunchSettings::default()
        };
        settings.wallpapers.insert("alpha".to_string(), WallpaperSettings::default());

        let cfg =
            build_config_for_wallpaper(&settings, "alpha", Path::new("/tmp/alpha/project.json"))
                .expect("wallpaper config");
        let options = serde_json::from_str::<serde_json::Value>(
            cfg.renderer.options_json.as_deref().expect("source options"),
        )
        .expect("valid source options");

        assert_eq!(options["futureOption"]["keep"], true);
        assert_eq!(options["scene"]["graphviz"]["enabled"], true);
        assert_eq!(options["scene"]["audio"]["futureAudioOption"], 7);
        assert_eq!(options["scene"]["audio"]["forceLoop"], true);
        assert_eq!(options["scene"]["userProperties"], serde_json::json!({}));
    }

    #[test]
    fn scene_options_reject_invalid_containers_and_future_versions_without_overwriting() {
        for raw in [
            "not-json",
            "[]",
            r#"{"version":2,"future":true}"#,
            r#"{"version":1,"scene":true}"#,
            r#"{"version":1,"scene":{"audio":true}}"#,
        ] {
            assert!(merge_scene_source_options(Some(raw), None, true).is_err());
        }
    }

    #[test]
    fn force_loop_preference_patch_preserves_unknown_config_sections() {
        let path = unique_temp_path("audio-preference");
        fs::write(&path, "[general]\ninteractive = true\n\n[gnome]\ncustom = \"keep\"\n")
            .expect("write config");

        save_force_scene_audio_loop(&path, true).expect("save audio preference");
        let document = fs::read_to_string(&path).expect("read config");
        let value = toml::from_str::<toml::Value>(&document).expect("valid TOML");
        assert_eq!(value["general"]["force_scene_audio_loop"].as_bool(), Some(true));
        assert_eq!(value["gnome"]["custom"].as_str(), Some("keep"));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn load_launch_settings_reads_renderer_native_config() {
        let path = unique_temp_path("renderer-config.toml");
        let toml = r#"
[general]
backend = "layer_shell"
interactive = false
show_fps = true
fps_report_interval_secs = 1
scale_mode = "stretch"
force_scene_audio_loop = true

[renderer]
library_path = "/opt/libwallpaper-engine-renderer.so"
source = "/tmp/workshop/content/431960/1234"
assets_path = "/opt/wallpaper_engine/assets"
cache_path = "~/.cache/we-layerd/custom"
prefer_dmabuf = false
allow_shm_fallback = true
fps = 120
speed = 1.0
volume = 1.0
muted = false
msaa_samples = 4
options_json = "{\"keep\":true}"
"#;

        fs::write(&path, toml).expect("failed to write temp config");

        let settings = load_launch_settings(&path).expect("renderer config should load");
        assert_eq!(settings.fps_limit, 120);
        assert!(settings.show_fps);
        assert!(!settings.interactive);
        assert!(settings.force_scene_audio_loop);
        assert_eq!(settings.msaa_samples, 4);
        assert_eq!(settings.scale_mode, ScaleMode::Stretch);
        assert_eq!(settings.renderer_library_path, "/opt/libwallpaper-engine-renderer.so");
        assert_eq!(settings.renderer_cache_path, "~/.cache/we-layerd/custom");
        assert!(!settings.prefer_dmabuf);
        assert!(settings.allow_shm_fallback);
        assert_eq!(settings.options_json.as_deref(), Some("{\"keep\":true}"));
        assert_eq!(settings.workshop_path, "/tmp/workshop/content/431960");
        assert_eq!(settings.assets_path, "/opt/wallpaper_engine");

        let _ = fs::remove_file(path);
    }

    #[test]
    fn input_mode_survives_gui_config_save_and_load() {
        let legacy: AppConfig = toml::from_str("[general]\ninteractive = true\n").unwrap();
        assert_eq!(legacy.general.input_mode, InputMode::Direct);

        let settings =
            LaunchSettings { input_mode: InputMode::BackgroundProxy, ..LaunchSettings::default() };
        let config = build_config(&settings, Path::new("/tmp/wallpaper/project.json"));
        assert_eq!(config.general.input_mode, InputMode::BackgroundProxy);

        let path = unique_temp_path("input-proxy.toml");
        fs::write(&path, toml::to_string_pretty(&config).unwrap()).unwrap();
        let restored = load_launch_settings(&path).unwrap();
        assert_eq!(restored.input_mode, InputMode::BackgroundProxy);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn backend_mode_survives_gui_round_trip_and_reads_legacy_config() {
        let legacy: AppConfig = toml::from_str("[general]\nbackend = \"layer_shell\"\n").unwrap();
        assert_eq!(legacy.general.backend, Backend::Auto);
        assert_eq!(AppConfig::default().general.backend, Backend::Auto);

        let path = unique_temp_path("gnome-backend.toml");
        let settings = LaunchSettings { backend: Backend::Gnome, ..LaunchSettings::default() };
        let config = build_config(&settings, Path::new("/tmp/wallpaper/project.json"));
        fs::write(&path, toml::to_string_pretty(&config).unwrap()).unwrap();
        assert_eq!(load_launch_settings(&path).unwrap().backend, Backend::Gnome);
        let _ = fs::remove_file(path);

        let plasma_path = unique_temp_path("plasma-backend.toml");
        let plasma_settings =
            LaunchSettings { backend: Backend::Plasma, ..LaunchSettings::default() };
        let plasma_config =
            build_config(&plasma_settings, Path::new("/tmp/wallpaper/project.json"));
        fs::write(&plasma_path, toml::to_string_pretty(&plasma_config).unwrap()).unwrap();
        assert_eq!(load_launch_settings(&plasma_path).unwrap().backend, Backend::Plasma);
        let _ = fs::remove_file(plasma_path);
    }

    #[test]
    fn launch_settings_default_to_auto_renderer_resolution() {
        let settings = LaunchSettings::default();
        assert!(settings.renderer_library_path.is_empty());
        assert!(settings.integrations.media);
        assert!(!settings.integrations.audio_spectrum);
        assert_eq!(settings.integrations.audio_source, "@DEFAULT_MONITOR@");
        assert_eq!(settings.rules.focused, RuntimeRuleAction::Keep);
        assert_eq!(settings.rules.maximized, RuntimeRuleAction::Keep);
        assert_eq!(settings.rules.fullscreen, RuntimeRuleAction::Keep);
        assert!(settings.scenes.is_empty());
    }

    #[test]
    fn adaptive_scenes_round_trip_through_gui_settings() {
        let path = unique_temp_path("adaptive-scenes.toml");
        fs::write(
            &path,
            r#"
[renderer]
source = "/tmp/workshop/content/431960/42"

[adaptive]
on_battery_fps = 24
on_battery = "mute"

[[scenes.rules]]
profile = "Desk"
start = "09:00"
end = "18:00"
days = ["mon", "wed", "fri"]
power = "ac"
outputs = ["DP-1"]
"#,
        )
        .unwrap();
        let settings = load_launch_settings(&path).unwrap();
        assert_eq!(settings.adaptive.on_battery_fps, Some(24));
        assert_eq!(settings.adaptive.on_battery, RuntimeRuleAction::Mute);
        assert_eq!(settings.scenes.rules.len(), 1);
        assert_eq!(settings.scenes.rules[0].profile, "Desk");
        let rebuilt =
            build_config(&settings, Path::new("/tmp/workshop/content/431960/42/project.json"));
        let round_trip: super::AppConfig =
            toml::from_str(&toml::to_string(&rebuilt).unwrap()).unwrap();
        assert_eq!(round_trip.adaptive, settings.adaptive);
        assert_eq!(round_trip.scenes, settings.scenes);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn scene_clock_validation_rejects_partial_or_invalid_windows() {
        use super::{parse_clock_time, SceneConfig, SceneRule};
        for invalid in ["24:00", "09:60", "9:00", "09:0", "09:30:00", "ab:cd"] {
            assert!(parse_clock_time(invalid).is_none(), "{invalid}");
        }
        assert_eq!(parse_clock_time("00:00"), Some(0));
        assert_eq!(parse_clock_time("23:59"), Some(1439));

        let mut rules = SceneConfig {
            enabled: true,
            rules: vec![SceneRule {
                profile: "Desk".into(),
                start: Some("09:00".into()),
                end: None,
                days: vec![],
                power: None,
                appearance: None,
                outputs: vec![],
            }],
            ..SceneConfig::default()
        };
        assert!(rules.validate().is_err());
        rules.rules[0].end = Some("18:00".into());
        assert!(rules.validate().is_ok());
    }

    #[test]
    fn integration_and_runtime_rules_round_trip_through_launch_settings() {
        let path = unique_temp_path("integrations-rules.toml");
        fs::write(
            &path,
            r#"
[renderer]
source = "/tmp/workshop/content/431960/42"
assets_path = "/tmp/wallpaper_engine/assets"

[integrations]
media = false
audio_spectrum = true
audio_source = "custom.monitor"
audio_sample_rate = 44100
audio_update_hz = 20

[rules]
focused = "mute"
maximized = "pause"
fullscreen = "pause"
"#,
        )
        .expect("write integration config");

        let settings = load_launch_settings(&path).expect("integration config should load");
        assert!(!settings.integrations.media);
        assert!(settings.integrations.audio_spectrum);
        assert_eq!(settings.integrations.audio_source, "custom.monitor");
        assert_eq!(settings.integrations.audio_sample_rate, 44_100);
        assert_eq!(settings.integrations.audio_update_hz, 20);
        assert_eq!(settings.rules.focused, RuntimeRuleAction::Mute);
        assert_eq!(settings.rules.maximized, RuntimeRuleAction::Pause);
        assert_eq!(settings.rules.fullscreen, RuntimeRuleAction::Pause);
        assert!(settings.adaptive.is_disabled());

        let rebuilt =
            build_config(&settings, Path::new("/tmp/workshop/content/431960/42/project.json"));
        assert_eq!(rebuilt.integrations, settings.integrations);
        assert_eq!(rebuilt.rules, settings.rules);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn integration_patch_preserves_renderer_and_unknown_sections() {
        let path = unique_temp_path("integration-patch.toml");
        fs::write(
            &path,
            "[renderer]\nsource = \"/keep/source\"\nassets_path = \"/assets\"\n\n[custom]\nkeep = 7\n",
        )
        .expect("write config");
        let integrations = IntegrationsConfig {
            media: false,
            audio_spectrum: true,
            audio_source: "monitor.test".to_string(),
            audio_sample_rate: 48_000,
            audio_update_hz: 24,
        };
        let rules = RuntimeRulesConfig {
            focused: RuntimeRuleAction::Mute,
            maximized: RuntimeRuleAction::Keep,
            fullscreen: RuntimeRuleAction::Pause,
            all_outputs: true,
            fullscreen_all_outputs: true,
            apps: vec![super::AppRule {
                app_id: Some("kitty".to_string()),
                title: None,
                when: super::AppRuleCondition::Any,
                action: RuntimeRuleAction::Keep,
                all_outputs: false,
            }],
        };

        save_integrations_and_rules(&path, &integrations, &rules)
            .expect("save integrations and rules");

        let document = fs::read_to_string(&path).expect("read config");
        let value = toml::from_str::<toml::Value>(&document).expect("valid TOML");
        assert_eq!(value["renderer"]["source"].as_str(), Some("/keep/source"));
        assert_eq!(value["custom"]["keep"].as_integer(), Some(7));
        let loaded = load_launch_settings(&path).expect("reload settings");
        assert_eq!(loaded.integrations, integrations);
        assert_eq!(loaded.rules, rules);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn playlist_patch_round_trips_and_preserves_unrelated_config() {
        let path = unique_temp_path("playlist-config.toml");
        fs::write(
            &path,
            "[general]\ninteractive = true\n\n[renderer]\nsource = \"/old/source\"\nassets_path = \"/assets\"\n\n[gnome]\ncustom = \"keep\"\n",
        )
        .expect("write config");

        let mut playlists =
            PlaylistConfig { active: Some("Focus".to_string()), ..PlaylistConfig::default() };
        playlists.definitions.insert(
            "Focus".to_string(),
            Playlist {
                mode: PlaylistMode::Shuffle,
                default_duration_ms: 45_000,
                items: vec![PlaylistItem {
                    wallpaper_id: "42".to_string(),
                    source: "/workshop/42".to_string(),
                    duration_ms: Some(12_000),
                }],
            },
        );

        save_playlists(&path, &playlists).expect("save playlists");

        let document = fs::read_to_string(&path).expect("read config");
        let value = toml::from_str::<toml::Value>(&document).expect("valid TOML");
        assert_eq!(value["renderer"]["source"].as_str(), Some("/old/source"));
        assert_eq!(value["gnome"]["custom"].as_str(), Some("keep"));

        let loaded = load_launch_settings(&path).expect("reload launch settings");
        assert_eq!(loaded.playlists, playlists);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn output_binding_patch_round_trips_without_replacing_renderer_or_playlists() {
        let path = unique_temp_path("output-bindings.toml");
        fs::write(
            &path,
            "[renderer]\nsource = \"/keep/source\"\nassets_path = \"/assets\"\n\n[playlists]\nactive = \"Focus\"\n",
        )
        .expect("write config");
        let outputs = std::collections::BTreeMap::from([
            ("DP-1".to_string(), OutputBinding::wallpaper("42", "/workshop/42")),
            ("HDMI-A-1".to_string(), OutputBinding::playlist("Focus")),
        ]);

        save_outputs(&path, &outputs).expect("save output bindings");

        let document = fs::read_to_string(&path).expect("read config");
        let value = toml::from_str::<toml::Value>(&document).expect("valid TOML");
        assert_eq!(value["renderer"]["source"].as_str(), Some("/keep/source"));
        assert_eq!(value["playlists"]["active"].as_str(), Some("Focus"));
        let loaded = load_launch_settings(&path).expect("reload launch settings");
        assert_eq!(loaded.outputs, outputs);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn wallpaper_and_output_patch_preserves_global_renderer_fallback() {
        let path = unique_temp_path("wallpaper-output-bindings.toml");
        fs::write(&path, "[renderer]\nsource = \"/keep/fallback\"\nassets_path = \"/assets\"\n")
            .expect("write config");
        let wallpapers = std::collections::BTreeMap::from([(
            "42".to_string(),
            WallpaperSettings { fps: 144, ..WallpaperSettings::default() },
        )]);
        let outputs = std::collections::BTreeMap::from([(
            "DP-1".to_string(),
            OutputBinding::wallpaper("42", "/workshop/42"),
        )]);

        let playlists = PlaylistConfig::default();
        save_wallpapers_playlists_and_outputs(&path, &wallpapers, &playlists, &outputs)
            .expect("save wallpaper profiles, playlists, and output bindings");

        let document = fs::read_to_string(&path).expect("read config");
        let value = toml::from_str::<toml::Value>(&document).expect("valid TOML");
        assert_eq!(value["renderer"]["source"].as_str(), Some("/keep/fallback"));
        let loaded = load_launch_settings(&path).expect("reload launch settings");
        assert_eq!(loaded.wallpapers, wallpapers);
        assert_eq!(loaded.playlists.active, None);
        assert_eq!(loaded.outputs, outputs);

        let _ = fs::remove_file(path);
    }
    #[test]
    fn profile_and_output_patch_survives_reload_and_preserves_renderer_fallback() {
        let path = unique_temp_path("profiles.toml");
        fs::write(&path, "[renderer]\nsource = \"/keep/fallback\"\nassets_path = \"/assets\"\n")
            .expect("write config");
        let outputs = std::collections::BTreeMap::from([(
            "DP-1".to_string(),
            OutputBinding::wallpaper("42", "/workshop/42"),
        )]);
        let mut profiles =
            ProfileConfig { active: Some("Desk".to_string()), ..ProfileConfig::default() };
        profiles.definitions.insert("Desk".to_string(), OutputProfile { outputs: outputs.clone() });

        save_profiles_and_outputs(&path, &profiles, &outputs).expect("save profiles and outputs");

        let loaded = load_launch_settings(&path).expect("reload launch settings");
        assert_eq!(loaded.profiles, profiles);
        assert_eq!(loaded.outputs, outputs);
        let document = fs::read_to_string(&path).expect("read config");
        let value = toml::from_str::<toml::Value>(&document).expect("valid TOML");
        assert_eq!(value["renderer"]["source"].as_str(), Some("/keep/fallback"));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn scene_settings_patch_preserves_unrelated_sections_and_rejects_invalid_data() {
        let path = unique_temp_path("scene-editor.toml");
        fs::write(&path, "[renderer]\nsource = \"/keep/source\"\n\n[custom]\nvalue = 9\n").unwrap();
        let scenes = SceneConfig {
            enabled: true,
            latitude: Some(39.9),
            longitude: Some(116.4),
            rules: vec![SceneRule {
                profile: "Desk".to_string(),
                start: Some("09:00".into()),
                end: Some("18:00".into()),
                days: vec![SceneDay::Mon],
                power: Some(ScenePower::Ac),
                appearance: Some(super::SceneAppearance::Light),
                outputs: vec!["DP-1".into()],
            }],
        };
        let adaptive = AdaptiveConfig {
            on_battery_fps: Some(24),
            on_battery: RuntimeRuleAction::Mute,
            low_battery_percent: Some(20),
            on_low_battery: Some(RuntimeRuleAction::Pause),
            pause_on_lock: true,
            pause_on_idle_secs: Some(300),
        };
        save_scene_settings(&path, &scenes, &adaptive).unwrap();
        let value = toml::from_str::<toml::Value>(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["renderer"]["source"].as_str(), Some("/keep/source"));
        assert_eq!(value["custom"]["value"].as_integer(), Some(9));
        assert_eq!(value["adaptive"]["on_battery_fps"].as_integer(), Some(24));
        assert_eq!(load_launch_settings(&path).unwrap().scenes, scenes);

        let mut invalid = scenes.clone();
        invalid.rules[0].end = None;
        assert!(save_scene_settings(&path, &invalid, &adaptive).is_err());
        assert_eq!(load_launch_settings(&path).unwrap().scenes, scenes);
        let mut paused = scenes.clone();
        paused.enabled = false;
        save_scene_settings(&path, &paused, &adaptive).unwrap();
        assert_eq!(load_launch_settings(&path).unwrap().scenes, paused);
        assert_eq!(paused.rules, scenes.rules);
        let empty_and_paused = SceneConfig { enabled: false, ..SceneConfig::default() };
        save_scene_settings(&path, &empty_and_paused, &adaptive).unwrap();
        assert_eq!(load_launch_settings(&path).unwrap().scenes, empty_and_paused);
        save_scene_settings(&path, &SceneConfig::default(), &AdaptiveConfig::default()).unwrap();
        let value = toml::from_str::<toml::Value>(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(value.get("scenes").is_none());
        assert!(value.get("adaptive").is_none());
        assert_eq!(value["renderer"]["source"].as_str(), Some("/keep/source"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn profile_rename_and_scene_references_are_persisted_together() {
        let path = unique_temp_path("scene-profile-rename.toml");
        fs::write(&path, "[renderer]\nsource = \"/keep\"\n\n[custom]\nnumber = 12\n").unwrap();
        let outputs = std::collections::BTreeMap::from([(
            "DP-1".to_string(),
            OutputBinding::wallpaper("42", "/42"),
        )]);
        let mut profiles = ProfileConfig::default();
        profiles.definitions.insert("Office".into(), OutputProfile { outputs: outputs.clone() });
        let scenes = SceneConfig {
            enabled: true,
            rules: vec![SceneRule {
                profile: "Office".into(),
                start: None,
                end: None,
                days: vec![],
                power: None,
                appearance: None,
                outputs: vec![],
            }],
            ..SceneConfig::default()
        };
        super::save_profiles_outputs_and_scenes(&path, &profiles, &outputs, &scenes).unwrap();
        let restored = load_launch_settings(&path).unwrap();
        assert_eq!(restored.profiles, profiles);
        assert_eq!(restored.outputs, outputs);
        assert_eq!(restored.scenes, scenes);
        let value = toml::from_str::<toml::Value>(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["renderer"]["source"].as_str(), Some("/keep"));
        assert_eq!(value["custom"]["number"].as_integer(), Some(12));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn multi_output_playback_and_global_settings_persist_without_clobbering_fallback_source() {
        let path = unique_temp_path("multi-output-global-settings.toml");
        fs::write(
            &path,
            "[renderer]\nsource = \"/keep/fallback\"\nassets_path = \"/old/assets\"\n\n[custom]\nkeep = 7\n",
        )
        .expect("write initial config");

        let mut settings = LaunchSettings {
            assets_path: "/opt/wallpaper_engine".to_string(),
            workshop_path: "/mnt/steam/workshop/content/431960".to_string(),
            renderer_library_path: "/opt/libwe.so".to_string(),
            renderer_cache_path: "/tmp/we-cache".to_string(),
            prefer_dmabuf: false,
            allow_shm_fallback: true,
            interactive: false,
            input_mode: InputMode::BackgroundProxy,
            fps_limit: 144,
            show_fps: true,
            scale_mode: ScaleMode::Stretch,
            force_scene_audio_loop: true,
            ..LaunchSettings::default()
        };
        settings.outputs.insert(
            "DP-1".to_string(),
            OutputBinding::wallpaper("42", "/mnt/steam/workshop/content/431960/42"),
        );

        super::save_multi_output_playback_config(&path, &settings)
            .expect("save multi-output playback config");

        let raw = fs::read_to_string(&path).expect("read saved config");
        let doc = toml::from_str::<toml::Value>(&raw).expect("valid TOML");
        assert_eq!(doc["renderer"]["source"].as_str(), Some("/keep/fallback"));
        assert_eq!(doc["custom"]["keep"].as_integer(), Some(7));

        let loaded = load_launch_settings(&path).expect("reload launch settings");
        assert_eq!(loaded.assets_path, "/opt/wallpaper_engine");
        assert_eq!(loaded.workshop_path, "/mnt/steam/workshop/content/431960");
        assert_eq!(loaded.renderer_library_path, "/opt/libwe.so");
        assert_eq!(loaded.renderer_cache_path, "/tmp/we-cache");
        assert!(!loaded.prefer_dmabuf);
        assert!(loaded.allow_shm_fallback);
        assert!(!loaded.interactive);
        assert_eq!(loaded.input_mode, InputMode::BackgroundProxy);
        assert_eq!(loaded.fps_limit, 144);
        assert!(loaded.show_fps);
        assert_eq!(loaded.scale_mode, ScaleMode::Stretch);
        assert!(loaded.force_scene_audio_loop);
        assert_eq!(loaded.outputs, settings.outputs);

        settings.fps_limit = 90;
        settings.show_fps = false;
        super::save_global_launch_settings(&path, &settings).expect("save global settings");
        let reloaded = load_launch_settings(&path).expect("reload after global patch");
        assert_eq!(reloaded.fps_limit, 90);
        assert!(!reloaded.show_fps);
        assert_eq!(reloaded.outputs, settings.outputs);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn concurrent_locked_config_patches_preserve_independent_sections() {
        let dir = std::env::temp_dir().join(format!(
            "we-core-concurrent-lock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, "[renderer]\nsource = \"/wp/initial\"\n").unwrap();

        let p1 = path.clone();
        let t1 = std::thread::spawn(move || {
            for i in 0..10 {
                let mut outputs = std::collections::BTreeMap::new();
                outputs.insert(
                    "DP-1".into(),
                    OutputBinding::wallpaper(format!("{i}"), format!("/wp/{i}")),
                );
                super::save_outputs(&p1, &outputs).expect("save outputs");
            }
        });
        let p2 = path.clone();
        let t2 = std::thread::spawn(move || {
            for i in 0..10 {
                super::save_force_scene_audio_loop(&p2, i % 2 == 1).expect("save audio loop");
            }
        });
        t1.join().unwrap();
        t2.join().unwrap();

        let raw = fs::read_to_string(&path).expect("valid saved config");
        let doc = toml::from_str::<toml::Value>(&raw).expect("valid TOML after concurrent writes");
        assert_eq!(doc["renderer"]["source"].as_str(), Some("/wp/initial"));
        assert_eq!(doc["outputs"]["DP-1"]["wallpaper_id"].as_str(), Some("9"));
        assert_eq!(doc["general"]["force_scene_audio_loop"].as_bool(), Some(true));

        let _ = fs::remove_dir_all(&dir);
    }
}
