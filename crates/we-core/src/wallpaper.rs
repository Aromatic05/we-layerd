use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::Deserialize;

pub mod properties;
pub mod settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WallpaperType {
    Video,
    Scene,
    Web,
    Unknown,
}

impl WallpaperType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Scene => "scene",
            Self::Web => "web",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperMetadata {
    pub id: String,
    pub title: String,
    pub ty: WallpaperType,
    pub preview: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct WallpaperEntry {
    pub id: String,
    pub project_json: PathBuf,
    pub title: String,
    pub ty: WallpaperType,
    pub preview: Option<PathBuf>,
    pub source_file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperVerification {
    pub directory_exists: bool,
    pub project_json_valid: bool,
    pub main_file_exists: bool,
    pub declared_main_file: Option<String>,
    pub total_bytes: u64,
    pub file_count: u64,
}

impl WallpaperVerification {
    pub fn is_healthy(&self) -> bool {
        self.directory_exists && self.project_json_valid && self.main_file_exists
    }
}

#[derive(Debug, Deserialize)]
struct ProjectJson {
    #[serde(default)]
    title: String,
    #[serde(default)]
    r#type: String,
    #[serde(default)]
    file: String,
}

pub fn scan_workshop_wallpapers(workshop_app_root: &Path) -> Result<Vec<WallpaperEntry>> {
    let mut result = Vec::new();

    for dir in fs::read_dir(workshop_app_root)
        .with_context(|| format!("failed to read {}", workshop_app_root.display()))?
    {
        let dir = dir?;
        let path = dir.path();
        if let Some(entry) = scan_workshop_wallpaper_dir(&path)? {
            result.push(entry);
        }
    }

    result.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(result)
}

pub fn scan_workshop_wallpaper_by_id(
    workshop_app_root: &Path,
    id: &str,
) -> Result<Option<WallpaperEntry>> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.contains('/') || trimmed.contains('\\') {
        return Ok(None);
    }
    scan_workshop_wallpaper_dir(&workshop_app_root.join(trimmed))
}

pub fn scan_workshop_wallpaper_dir(path: &Path) -> Result<Option<WallpaperEntry>> {
    if !path.is_dir() {
        return Ok(None);
    }

    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return Ok(None);
    };
    let id = name.to_string();
    let project_json = path.join("project.json");
    if !project_json.is_file() {
        return Ok(None);
    }

    let meta = parse_project_json(&project_json)?;
    let ty = parse_type(&meta.r#type);
    let source_file =
        if meta.file.trim().is_empty() { None } else { Some(path.join(meta.file)) };
    let preview = detect_preview_image(path);
    Ok(Some(WallpaperEntry {
        id,
        project_json,
        title: if meta.title.trim().is_empty() { "Untitled".to_string() } else { meta.title },
        ty,
        preview,
        source_file,
    }))
}

pub fn verify_workshop_wallpaper_dir(wallpaper_dir: &Path) -> WallpaperVerification {
    if !wallpaper_dir.is_dir() {
        return WallpaperVerification {
            directory_exists: false,
            project_json_valid: false,
            main_file_exists: false,
            declared_main_file: None,
            total_bytes: 0,
            file_count: 0,
        };
    }

    let project_json = wallpaper_dir.join("project.json");
    let parsed = parse_project_json(&project_json).ok();
    let declared_main_file = parsed
        .as_ref()
        .map(|meta| meta.file.trim().to_string())
        .filter(|file| !file.is_empty());
    let main_file_exists = match declared_main_file.as_deref() {
        Some(rel) => wallpaper_dir.join(rel).is_file(),
        None => parsed.is_some(),
    };

    let (total_bytes, file_count) = directory_size_stats(wallpaper_dir);
    WallpaperVerification {
        directory_exists: true,
        project_json_valid: parsed.is_some(),
        main_file_exists,
        declared_main_file,
        total_bytes,
        file_count,
    }
}

fn directory_size_stats(root: &Path) -> (u64, u64) {
    let mut total_bytes = 0u64;
    let mut file_count = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                file_count += 1;
                total_bytes = total_bytes.saturating_add(meta.len());
            }
        }
    }
    (total_bytes, file_count)
}

fn parse_project_json(path: &Path) -> Result<ProjectJson> {
    let raw =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    let parsed = serde_json::from_str::<ProjectJson>(&raw)
        .with_context(|| format!("invalid JSON: {}", path.display()))?;
    Ok(parsed)
}

pub fn wallpaper_type_from_source(source: &Path) -> Result<WallpaperType> {
    Ok(parse_type(&parse_project_json(&source.join("project.json"))?.r#type))
}

pub fn read_wallpaper_metadata(wallpaper_dir: &Path) -> Option<WallpaperMetadata> {
    let id =
        wallpaper_dir.file_name().and_then(|name| name.to_str()).unwrap_or_default().to_string();
    let project = parse_project_json(&wallpaper_dir.join("project.json")).ok();
    let title = project
        .as_ref()
        .map(|meta| meta.title.trim())
        .filter(|title| !title.is_empty())
        .unwrap_or(&id)
        .to_string();
    let ty =
        project.as_ref().map(|meta| parse_type(&meta.r#type)).unwrap_or(WallpaperType::Unknown);
    let preview = detect_preview_image(wallpaper_dir);
    Some(WallpaperMetadata { id, title, ty, preview })
}

fn parse_type(value: &str) -> WallpaperType {
    match value.to_ascii_lowercase().as_str() {
        "video" => WallpaperType::Video,
        "scene" => WallpaperType::Scene,
        "web" => WallpaperType::Web,
        _ => WallpaperType::Unknown,
    }
}

pub fn detect_preview_image(wallpaper_dir: &Path) -> Option<PathBuf> {
    let candidates = [
        "preview.gif",
        "preview.jpg",
        "preview.jpeg",
        "preview.png",
        "thumbnail.jpg",
        "thumbnail.png",
    ];

    for name in candidates {
        let path = wallpaper_dir.join(name);
        if path.is_file() {
            return Some(path);
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::detect_preview_image;
    use super::{
        scan_workshop_wallpaper_by_id, verify_workshop_wallpaper_dir, WallpaperType,
    };

    #[test]
    fn gif_preview_takes_priority_over_static_preview() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock must be after epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("we-layerd-preview-{suffix}"));
        fs::create_dir_all(&dir).expect("temporary wallpaper directory must be created");
        fs::write(dir.join("preview.jpg"), []).expect("static preview fixture must be created");
        fs::write(dir.join("preview.gif"), []).expect("gif preview fixture must be created");

        assert_eq!(detect_preview_image(&dir), Some(dir.join("preview.gif")));

        fs::remove_dir_all(dir).expect("temporary wallpaper directory must be removed");
    }

    #[test]
    fn scans_and_verifies_single_workshop_wallpaper_by_id() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock must be after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("we-layerd-scan-single-{suffix}"));
        let item_dir = root.join("987654");
        fs::create_dir_all(&item_dir).expect("create item dir");
        fs::write(
            item_dir.join("project.json"),
            r#"{"title":"Rainy Tokyo","type":"scene","file":"scene.json"}"#,
        )
        .expect("write project.json");
        fs::write(item_dir.join("scene.json"), b"{}").expect("write scene.json");

        let entry = scan_workshop_wallpaper_by_id(&root, "987654")
            .expect("scan must succeed")
            .expect("entry must exist");
        assert_eq!(entry.id, "987654");
        assert_eq!(entry.title, "Rainy Tokyo");
        assert_eq!(entry.ty, WallpaperType::Scene);
        assert_eq!(entry.source_file, Some(item_dir.join("scene.json")));

        let verified = verify_workshop_wallpaper_dir(&item_dir);
        assert!(verified.is_healthy());
        assert_eq!(verified.file_count, 2);
        assert!(verified.total_bytes > 0);

        fs::remove_file(item_dir.join("scene.json")).expect("remove scene.json");
        let broken = verify_workshop_wallpaper_dir(&item_dir);
        assert!(!broken.is_healthy());
        assert!(broken.project_json_valid);
        assert!(!broken.main_file_exists);

        fs::remove_dir_all(&root).expect("cleanup temp root");
    }
}
