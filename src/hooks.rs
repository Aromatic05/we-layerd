use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    process::{Command, Stdio},
    thread,
};

use tracing::{info, warn};
use we_core::{
    config::HookCommand, install_layout::expand_tilde, wallpaper::read_wallpaper_metadata,
};

use crate::{backend::traits::BackendKind, runtime::status::RuntimeStatusSnapshot};

#[derive(Debug, Default)]
pub(crate) struct WallpaperAppliedTrigger {
    fired: bool,
}

impl WallpaperAppliedTrigger {
    pub(crate) fn observe(&mut self, snapshot: &RuntimeStatusSnapshot) -> bool {
        if self.fired || snapshot.frame_stats.presented == 0 {
            return false;
        }

        self.fired = true;
        true
    }
}

pub(crate) struct WallpaperAppliedContext<'a> {
    pub(crate) output: &'a str,
    pub(crate) source: &'a str,
    pub(crate) backend: BackendKind,
    pub(crate) generation: u64,
    pub(crate) extract_palette: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtractedPalette {
    pub(crate) background: String,
    pub(crate) accent: String,
    pub(crate) colors: Vec<String>,
}

pub(crate) fn spawn_wallpaper_applied(
    hook: Option<&HookCommand>,
    context: WallpaperAppliedContext<'_>,
) {
    let Some(hook) = hook else {
        return;
    };
    if hook.command.trim().is_empty() {
        warn!("wallpaper_applied hook command is empty; skipping");
        return;
    }

    let hook = hook.clone();
    let output = context.output.to_string();
    let source = context.source.to_string();
    let backend = context.backend;
    let generation = context.generation;
    let extract_palette = context.extract_palette;

    // Metadata + preview palette extraction + child wait run off the render/status thread.
    let _worker = thread::spawn(move || {
        let envs =
            build_wallpaper_applied_env(&output, &source, backend, generation, extract_palette);
        run_hook_command("wallpaper_applied", &hook, &envs);
    });
}

pub(crate) fn spawn_profile_switched(
    hook: Option<&HookCommand>,
    profile: &str,
    trigger: &'static str,
) {
    let Some(hook) = hook else {
        return;
    };
    if hook.command.trim().is_empty() {
        warn!("profile_switched hook command is empty; skipping");
        return;
    }

    let hook = hook.clone();
    let mut envs = BTreeMap::new();
    envs.insert("WE_LAYERD_EVENT", "profile_switched".to_string());
    envs.insert("WE_LAYERD_PROFILE", profile.to_string());
    envs.insert("WE_LAYERD_TRIGGER", trigger.to_string());

    let _worker = thread::spawn(move || {
        run_hook_command("profile_switched", &hook, &envs);
    });
}

fn build_wallpaper_applied_env(
    output: &str,
    raw_source: &str,
    backend: BackendKind,
    generation: u64,
    extract_palette: bool,
) -> BTreeMap<&'static str, String> {
    let source_path = expand_tilde(raw_source);
    let mut envs = BTreeMap::new();
    envs.insert("WE_LAYERD_EVENT", "wallpaper_applied".to_string());
    envs.insert("WE_LAYERD_OUTPUT", output.to_string());
    envs.insert("WE_LAYERD_SOURCE", source_path.display().to_string());
    envs.insert("WE_LAYERD_BACKEND", backend.as_config_str().to_string());
    envs.insert("WE_LAYERD_GENERATION", generation.to_string());

    if let Some(meta) = read_wallpaper_metadata(&source_path) {
        envs.insert("WE_LAYERD_WALLPAPER_ID", meta.id);
        envs.insert("WE_LAYERD_TITLE", meta.title);
        envs.insert("WE_LAYERD_TYPE", meta.ty.as_str().to_string());
        if let Some(preview) = meta.preview {
            envs.insert("WE_LAYERD_PREVIEW", preview.display().to_string());
            if extract_palette {
                if let Some(palette) = extract_preview_palette(&preview) {
                    envs.insert("WE_LAYERD_BG_COLOR", palette.background);
                    envs.insert("WE_LAYERD_ACCENT_COLOR", palette.accent);
                    envs.insert("WE_LAYERD_PALETTE", palette.colors.join(","));
                }
            }
        }
    }
    envs
}

fn run_hook_command(event_name: &str, hook: &HookCommand, envs: &BTreeMap<&'static str, String>) {
    let program = expand_tilde(hook.command.trim());
    let mut command = Command::new(&program);
    command.args(&hook.args).stdin(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    for (key, value) in envs {
        command.env(key, value);
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            warn!(command = %hook.command, event = event_name, %error, "failed to start hook");
            return;
        }
    };

    match child.wait() {
        Ok(status) if status.success() => {
            info!(command = %hook.command, event = event_name, "hook completed");
        }
        Ok(status) => {
            warn!(
                command = %hook.command,
                event = event_name,
                exit_status = %status,
                "hook exited with failure"
            );
        }
        Err(error) => {
            warn!(command = %hook.command, event = event_name, %error, "failed to wait for hook");
        }
    }
}

/// Extracts dominant background, vibrant accent, and up to 4 distinct hex colors from a
/// wallpaper preview image (PNG, JPEG, or first frame of GIF).
pub(crate) fn extract_preview_palette(path: &Path) -> Option<ExtractedPalette> {
    let img = image::open(path).ok()?;
    let small = img.thumbnail(64, 64).to_rgb8();

    #[derive(Default)]
    struct Bucket {
        count: u64,
        r_sum: u64,
        g_sum: u64,
        b_sum: u64,
    }

    let mut buckets = HashMap::<(u8, u8, u8), Bucket>::new();
    for pixel in small.pixels() {
        let [r, g, b] = pixel.0;
        let key = (r >> 3, g >> 3, b >> 3);
        let entry = buckets.entry(key).or_default();
        entry.count += 1;
        entry.r_sum += u64::from(r);
        entry.g_sum += u64::from(g);
        entry.b_sum += u64::from(b);
    }
    if buckets.is_empty() {
        return None;
    }

    let mut ranked: Vec<([u8; 3], u64)> = buckets
        .into_values()
        .map(|bucket| {
            let rgb = [
                (bucket.r_sum / bucket.count) as u8,
                (bucket.g_sum / bucket.count) as u8,
                (bucket.b_sum / bucket.count) as u8,
            ];
            (rgb, bucket.count)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let background_rgb = ranked[0].0;
    let accent_rgb = ranked
        .iter()
        .max_by(|(rgb_a, count_a), (rgb_b, count_b)| {
            let score_a = accent_score(*rgb_a, *count_a);
            let score_b = accent_score(*rgb_b, *count_b);
            score_a.total_cmp(&score_b)
        })
        .map(|(rgb, _)| *rgb)
        .unwrap_or(background_rgb);

    let mut distinct = Vec::<[u8; 3]>::new();
    for (rgb, _) in &ranked {
        if distinct.len() >= 4 {
            break;
        }
        if distinct.iter().all(|existing| color_distance_sq(*existing, *rgb) >= 48 * 48) {
            distinct.push(*rgb);
        }
    }
    if distinct.is_empty() {
        distinct.push(background_rgb);
    }

    Some(ExtractedPalette {
        background: format_hex(background_rgb),
        accent: format_hex(accent_rgb),
        colors: distinct.into_iter().map(format_hex).collect(),
    })
}

fn accent_score(rgb: [u8; 3], count: u64) -> f64 {
    let r = f64::from(rgb[0]) / 255.0;
    let g = f64::from(rgb[1]) / 255.0;
    let b = f64::from(rgb[2]) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let chroma = max - min;
    let saturation = if max > 0.0 { chroma / max } else { 0.0 };
    // Avoid near-black or washed-out whites as accents unless nothing else exists.
    let lightness_weight = 1.0 - (2.0 * ((max + min) / 2.0) - 1.0).abs() * 0.6;
    saturation * chroma * lightness_weight * (count as f64).sqrt()
}

fn color_distance_sq(a: [u8; 3], b: [u8; 3]) -> i32 {
    let dr = i32::from(a[0]) - i32::from(b[0]);
    let dg = i32::from(a[1]) - i32::from(b[1]);
    let db = i32::from(a[2]) - i32::from(b[2]);
    dr * dr + dg * dg + db * db
}

fn format_hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use image::{Rgb, RgbImage};

    use crate::{backend::traits::BackendKind, runtime::status::RuntimeStatusSnapshot};

    use super::{build_wallpaper_applied_env, extract_preview_palette, WallpaperAppliedTrigger};

    #[test]
    fn wallpaper_applied_fires_once_after_the_first_presented_frame() {
        let mut trigger = WallpaperAppliedTrigger::default();
        let mut snapshot = RuntimeStatusSnapshot::default();

        assert!(!trigger.observe(&snapshot));

        snapshot.frame_stats.presented = 1;
        assert!(trigger.observe(&snapshot));

        snapshot.frame_stats.presented = 2;
        assert!(!trigger.observe(&snapshot));
    }

    #[test]
    fn wallpaper_applied_env_exports_metadata_output_and_extracted_palette() {
        let suffix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir =
            std::env::temp_dir().join(format!("we-layerd-hook-{}-{suffix}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("project.json"),
            r#"{"title":"Neon City","type":"scene","file":"scene.json"}"#,
        )
        .unwrap();

        // Dark navy background with a vivid cyan accent block.
        let mut img = RgbImage::from_pixel(32, 32, Rgb([16, 20, 32]));
        for y in 0..12 {
            for x in 0..12 {
                img.put_pixel(x, y, Rgb([0, 220, 240]));
            }
        }
        let preview = dir.join("preview.png");
        img.save(&preview).unwrap();

        let palette = extract_preview_palette(&preview).expect("palette");
        assert_eq!(palette.background, "#101420");
        assert_eq!(palette.accent, "#00dcf0");
        assert!(palette.colors.len() >= 2);

        let envs = build_wallpaper_applied_env(
            "DP-1",
            dir.to_str().unwrap(),
            BackendKind::LayerShell,
            7,
            true,
        );
        assert_eq!(envs["WE_LAYERD_EVENT"], "wallpaper_applied");
        assert_eq!(envs["WE_LAYERD_OUTPUT"], "DP-1");
        assert_eq!(envs["WE_LAYERD_TITLE"], "Neon City");
        assert_eq!(envs["WE_LAYERD_TYPE"], "scene");
        assert_eq!(envs["WE_LAYERD_PREVIEW"], preview.display().to_string());
        assert_eq!(envs["WE_LAYERD_BG_COLOR"], "#101420");
        assert_eq!(envs["WE_LAYERD_ACCENT_COLOR"], "#00dcf0");
        assert!(envs["WE_LAYERD_PALETTE"].contains("#00dcf0"));

        let _ = fs::remove_dir_all(dir);
    }
}
