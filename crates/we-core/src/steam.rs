use std::{
    env,
    path::{Path, PathBuf},
};

const STEAM_COMMON_PATHS: &[&str] = &[
    ".local/share/Steam/steamapps/common",
    ".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/common",
    "snap/steam/common/.local/share/Steam/steamapps/common",
];

const STEAM_WORKSHOP_PATHS: &[&str] = &[
    ".local/share/Steam/steamapps/workshop/content",
    ".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/workshop/content",
    "snap/steam/common/.local/share/Steam/steamapps/workshop/content",
];

const STEAM_API_LIB_PATHS: &[&str] = &[
    ".local/share/Steam/steamrt64/libsteam_api.so",
    ".steam/steam/steamrt64/libsteam_api.so",
    ".steam/root/steamrt64/libsteam_api.so",
    ".var/app/com.valvesoftware.Steam/.local/share/Steam/steamrt64/libsteam_api.so",
    "snap/steam/common/.local/share/Steam/steamrt64/libsteam_api.so",
];

pub const STEAM_API_ENV_VAR: &str = "WE_STEAM_API_PATH";
pub const WALLPAPER_ENGINE_APP_ID: u32 = 431960;

pub fn discover_wallpaper_engine_path() -> Option<PathBuf> {
    for root in steam_common_roots() {
        let candidate = root.join("wallpaper_engine");
        if candidate.join("assets").is_dir() {
            return Some(candidate);
        }
    }
    None
}

pub fn discover_workshop_wallpaper_root() -> Option<PathBuf> {
    for root in steam_workshop_roots() {
        let candidate = root.join(WALLPAPER_ENGINE_APP_ID.to_string());
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

pub fn discover_steam_api_library() -> Option<PathBuf> {
    if let Some(override_path) = env::var_os(STEAM_API_ENV_VAR) {
        let path = PathBuf::from(override_path);
        if path.is_file() {
            return Some(path);
        }
    }
    let home = env::var_os("HOME")?;
    discover_steam_api_library_in(Path::new(&home))
}

pub fn discover_steam_api_library_in(home: &Path) -> Option<PathBuf> {
    for rel in STEAM_API_LIB_PATHS {
        let candidate = home.join(rel);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn workshop_item_steam_url(published_file_id: u64) -> String {
    format!("steam://url/CommunityFilePage/{published_file_id}")
}

pub fn workshop_item_web_url(published_file_id: u64) -> String {
    format!("https://steamcommunity.com/sharedfiles/filedetails/?id={published_file_id}")
}

pub fn default_config_path() -> Option<PathBuf> {
    let home = env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config/we-layerd/config.toml"))
}

fn steam_common_roots() -> Vec<PathBuf> {
    steam_roots(STEAM_COMMON_PATHS)
}

fn steam_workshop_roots() -> Vec<PathBuf> {
    steam_roots(STEAM_WORKSHOP_PATHS)
}

fn steam_roots(paths: &[&str]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home) = env::var_os("HOME") {
        let base = PathBuf::from(home);
        for rel in paths {
            roots.push(base.join(rel));
        }
    }
    roots
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{
        discover_steam_api_library_in, workshop_item_steam_url, workshop_item_web_url,
    };

    #[test]
    fn discovers_steamrt64_library_under_home() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock must be after epoch")
            .as_nanos();
        let home = std::env::temp_dir().join(format!("we-layerd-steam-home-{suffix}"));
        let lib = home.join(".local/share/Steam/steamrt64/libsteam_api.so");
        fs::create_dir_all(lib.parent().expect("parent dir")).expect("create steamrt64");
        fs::write(&lib, b"stub").expect("write stub lib");

        assert_eq!(discover_steam_api_library_in(&home), Some(lib));

        fs::remove_dir_all(&home).expect("cleanup temp home");
    }

    #[test]
    fn formats_workshop_urls() {
        assert_eq!(
            workshop_item_steam_url(123456),
            "steam://url/CommunityFilePage/123456"
        );
        assert_eq!(
            workshop_item_web_url(123456),
            "https://steamcommunity.com/sharedfiles/filedetails/?id=123456"
        );
    }
}
