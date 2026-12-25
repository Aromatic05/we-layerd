use std::{collections::BTreeMap, fs, path::Path};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use we_core::{
    config::{
        AdaptiveConfig, HooksConfig, InputMode, IntegrationsConfig, MultiOutputMode, OutputBinding,
        RuntimeRulesConfig, SceneConfig, TransitionMode,
    },
    playlist::PlaylistConfig,
    profile::ProfileConfig,
    wallpaper::settings::{WallpaperFillMode, WallpaperSettings},
};

#[cfg(target_os = "linux")]
use crate::backend::gnome::protocol;
pub use we_core::config::Backend as ConfigBackend;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub gnome: GnomeConfig,
    #[serde(default)]
    pub plasma: PlasmaConfig,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralConfig {
    #[serde(default = "default_backend")]
    pub backend: ConfigBackend,
    #[serde(default = "default_interactive")]
    pub interactive: bool,
    #[serde(default)]
    pub input_mode: InputMode,
    #[serde(default)]
    pub force_scene_audio_loop: bool,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GnomeConfig {
    #[serde(default = "default_gnome_extension_dbus_name")]
    pub extension_dbus_name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlasmaConfig {
    #[serde(default)]
    pub socket_path: String,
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
    /// Set by the daemon for every output except the one allowed to play sound, so several
    /// monitors do not play the same scene audio. Never read from the config file.
    #[serde(skip)]
    pub suppress_audio: bool,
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

fn default_interactive() -> bool {
    true
}

fn default_backend() -> ConfigBackend {
    ConfigBackend::default()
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

fn default_gnome_extension_dbus_name() -> String {
#[cfg(target_os = "linux")]
{
    protocol::BUS_NAME.to_string()
}
#[cfg(not(target_os = "linux"))]
{
    "io.github.weLayerd.Gnome".to_string()
}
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

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            backend: default_backend(),
            interactive: default_interactive(),
            input_mode: InputMode::default(),
            force_scene_audio_loop: false,
            show_fps: false,
            fps_report_interval_secs: default_fps_report_interval_secs(),
            scale_mode: ScaleMode::default(),
            multi_output_mode: MultiOutputMode::default(),
            transition: TransitionMode::default(),
            transition_duration_ms: default_transition_duration_ms(),
        }
    }
}

impl Default for GnomeConfig {
    fn default() -> Self {
        Self { extension_dbus_name: default_gnome_extension_dbus_name() }
    }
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
            suppress_audio: false,
            msaa_samples: default_renderer_msaa_samples(),
            options_json: None,
            render_width: None,
            render_height: None,
            fill_mode: WallpaperFillMode::Cover,
            rotation_degrees: 0,
        }
    }
}

impl RendererConfig {
    pub fn options_json_diagnostics(&self) -> (bool, usize, bool) {
        let present = self.options_json.is_some();
        let len = self.options_json.as_ref().map(|value| value.len()).unwrap_or(0);
        let valid = self
            .options_json
            .as_ref()
            .map(|value| serde_json::from_str::<serde_json::Value>(value).is_ok())
            .unwrap_or(true);
        (present, len, valid)
    }

    pub fn validate_options_json(&self) -> Result<()> {
        if let Some(raw) = &self.options_json {
            serde_json::from_str::<serde_json::Value>(raw)
                .context("renderer.options_json must be valid JSON")?;
        }
        Ok(())
    }
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        match path {
            Some(path) => {
                let raw = fs::read_to_string(path)
                    .with_context(|| format!("failed to read config file: {}", path.display()))?;
                let mut config: Self = toml::from_str(&raw)
                    .with_context(|| format!("invalid TOML in config file: {}", path.display()))?;
                // Older configs only had `renderer.fps`; treat that value as the
                // global cap when the explicit field is absent.
                let max_fps = config.renderer.max_fps.unwrap_or(config.renderer.fps).clamp(1, 360);
                config.renderer.max_fps = Some(max_fps);
                config.renderer.fps = config.renderer.fps.min(max_fps).max(1);
                if let Some(fps) = config.adaptive.on_battery_fps {
                    anyhow::ensure!(
                        (1..=360).contains(&fps),
                        "adaptive.on_battery_fps must be between 1 and 360"
                    );
                }
                config.scenes.validate().map_err(anyhow::Error::msg)?;
                Ok(config)
            }
            None => Ok(Self::default()),
        }
    }

    pub fn to_toml_pretty(&self) -> Result<String> {
        toml::to_string_pretty(self).context("failed to serialize config")
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, ConfigBackend, InputMode, ScaleMode};

    #[test]
    fn default_config_uses_renderer_native_defaults() {
        let cfg = Config::default();
        assert_eq!(cfg.general.backend, ConfigBackend::Auto);
        assert_eq!(cfg.gnome.extension_dbus_name, "io.github.weLayerd.Gnome");
        assert!(cfg.general.interactive);
        assert!(!cfg.general.force_scene_audio_loop);
        assert_eq!(cfg.general.scale_mode, ScaleMode::Cover);
        assert!(cfg.renderer.library_path.is_empty());
        assert_eq!(cfg.renderer.fps, 60);
        assert!(cfg.renderer.prefer_dmabuf);
        assert!(cfg.renderer.allow_shm_fallback);
    }

    #[test]
    fn input_mode_is_opt_in_and_round_trips() {
        let legacy: Config = toml::from_str("[general]\ninteractive = true\n").unwrap();
        assert_eq!(legacy.general.input_mode, InputMode::Direct);

        let config: Config =
            toml::from_str("[general]\ninteractive = true\ninput_mode = \"background_proxy\"\n")
                .unwrap();
        assert_eq!(config.general.input_mode, InputMode::BackgroundProxy);
        let encoded = config.to_toml_pretty().unwrap();
        let decoded: Config = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.general.input_mode, InputMode::BackgroundProxy);
    }

    #[test]
    fn config_accepts_renderer_block() {
        let raw = r#"
            [general]
            backend = "gnome"
            force_scene_audio_loop = true

            [renderer]
            source = "/tmp/workshop/item"
            assets_path = "/tmp/wallpaper_engine/assets"
            muted = true
            options_json = "{\"hello\":true}"
            render_width = 1920
            render_height = 1080
            fill_mode = "fit"
            rotation_degrees = 90

            [hooks.wallpaper_applied]
            command = "theme-sync"
            args = ["--force"]

            [gnome]
            extension_dbus_name = "io.github.weLayerd.Gnome"
        "#;

        let cfg: Config = toml::from_str(raw).expect("valid renderer config");

        assert_eq!(cfg.general.backend, ConfigBackend::Gnome);
        assert!(cfg.general.force_scene_audio_loop);
        assert_eq!(cfg.gnome.extension_dbus_name, "io.github.weLayerd.Gnome");
        assert_eq!(cfg.renderer.source, "/tmp/workshop/item");
        assert_eq!(cfg.renderer.assets_path, "/tmp/wallpaper_engine/assets");
        assert!(cfg.renderer.muted);
        assert_eq!(cfg.renderer.options_json.as_deref(), Some("{\"hello\":true}"));
        assert_eq!(cfg.renderer.render_width, Some(1920));
        assert_eq!(cfg.renderer.render_height, Some(1080));
        assert_eq!(cfg.renderer.fill_mode, we_core::wallpaper::settings::WallpaperFillMode::Fit);
        assert_eq!(cfg.renderer.rotation_degrees, 90);
        let hook = cfg.hooks.wallpaper_applied.expect("wallpaper hook");
        assert_eq!(hook.command, "theme-sync");
        assert_eq!(hook.args, ["--force"]);
    }

    #[test]
    fn config_accepts_layer_shell_backend() {
        let cfg: Config = toml::from_str("[general]\nbackend = \"layer_shell\"\n")
            .expect("valid layer_shell backend");
        assert_eq!(cfg.general.backend, ConfigBackend::Auto);
        let forced: Config = toml::from_str("[general]\nbackend = \"force_layer_shell\"\n")
            .expect("explicit layer-shell override");
        assert_eq!(forced.general.backend, ConfigBackend::LayerShell);
    }

    #[test]
    fn gnome_backend_is_supported_explicitly() {
        let cfg: Config = toml::from_str("[general]\nbackend = \"gnome\"\n").unwrap();
        assert_eq!(cfg.general.backend, ConfigBackend::Gnome);
        assert_eq!(Config::default().general.backend, ConfigBackend::Auto);
    }

    #[test]
    fn plasma_backend_and_socket_path_are_supported() {
        let cfg: Config = toml::from_str(
            "[general]\nbackend = \"plasma\"\n\n[plasma]\nsocket_path = \"/tmp/custom-plasma.sock\"\n",
        )
        .unwrap();
        assert_eq!(cfg.general.backend, ConfigBackend::Plasma);
        assert_eq!(cfg.plasma.socket_path, "/tmp/custom-plasma.sock");
    }

    #[test]
    fn config_rejects_unknown_backend() {
        let err = toml::from_str::<Config>("[general]\nbackend = \"bad\"\n")
            .expect_err("invalid backend must fail");
        assert!(err.to_string().contains("backend"));
    }

    #[test]
    fn loaded_config_rejects_invalid_scene_windows_and_adaptive_fps() {
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        let name = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path =
            std::env::temp_dir().join(format!("we-layerd-config-{}-{name}", std::process::id()));
        fs::write(&path, "[adaptive]\non_battery_fps = 0\n").unwrap();
        assert!(Config::load(Some(&path)).unwrap_err().to_string().contains("on_battery_fps"));
        fs::write(&path, "[[scenes.rules]]\nprofile = \"Desk\"\nstart = \"09:00\"\n").unwrap();
        assert!(Config::load(Some(&path)).unwrap_err().to_string().contains("start and end"));
        let _ = fs::remove_file(path);
    }
}
