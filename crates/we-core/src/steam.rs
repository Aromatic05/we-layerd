use std::{
    collections::HashSet,
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};

const STEAM_API_LIB_PATHS: &[&str] = &[
    ".local/share/we-layerd/libsteam_api.so",
    ".local/share/Steam/steamrt64/libsteam_api.so",
    ".steam/steam/steamrt64/libsteam_api.so",
    ".steam/root/steamrt64/libsteam_api.so",
    ".local/share/Steam/linux64/libsteam_api.so",
    ".var/app/com.valvesoftware.Steam/.local/share/Steam/steamrt64/libsteam_api.so",
    "snap/steam/common/.local/share/Steam/steamrt64/libsteam_api.so",
];

const STEAM_BASE_PATHS: &[&str] = &[
    ".local/share/Steam",
    ".steam/steam",
    ".var/app/com.valvesoftware.Steam/.local/share/Steam",
    "snap/steam/common/.local/share/Steam",
    "Library/Application Support/Steam",
];

pub const STEAM_API_ENV_VAR: &str = "WE_STEAM_API_PATH";
pub const WALLPAPER_ENGINE_APP_ID: u32 = 431960;

pub fn managed_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Some(local_app_data) = env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(local_app_data).join("we-layerd"));
        }
        let profile = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME"))?;
        return Some(PathBuf::from(profile).join("AppData/Local/we-layerd"));
    }
    #[cfg(not(target_os = "windows"))]
    {
    let home = env::var_os("HOME")?;
    let xdg = env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    Some(managed_data_dir_in(Path::new(&home), xdg.as_deref()))
    }
}

pub fn managed_data_dir_in(home: &Path, xdg_data_home: Option<&Path>) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let _ = xdg_data_home;
        home.join("Library/Application Support/we-layerd")
    }
    #[cfg(target_os = "windows")]
    {
        let _ = xdg_data_home;
        home.join("AppData/Local/we-layerd")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(xdg) = xdg_data_home.filter(|p| !p.as_os_str().is_empty()) {
            xdg.join("we-layerd")
        } else {
            home.join(".local/share/we-layerd")
        }
    }
}

pub fn managed_wallpaper_engine_dir() -> Option<PathBuf> {
    managed_data_dir().map(|dir| dir.join("wallpaper_engine"))
}

pub fn managed_workshop_root() -> Option<PathBuf> {
    managed_data_dir()
        .map(|dir| dir.join("workshop/content").join(WALLPAPER_ENGINE_APP_ID.to_string()))
}

pub fn discover_wallpaper_engine_path() -> Option<PathBuf> {
    if let Some(managed) = managed_wallpaper_engine_dir() {
        if managed.join("assets").is_dir() {
            return Some(managed);
        }
    }
    for root in steam_common_roots() {
        let candidate = root.join("wallpaper_engine");
        if candidate.join("assets").is_dir() {
            return Some(candidate);
        }
    }
    None
}

pub fn discover_workshop_wallpaper_root() -> Option<PathBuf> {
    if let Some(managed) = managed_workshop_root() {
        if managed.is_dir() {
            return Some(managed);
        }
    }
    for root in steam_workshop_roots() {
        let candidate = root.join(WALLPAPER_ENGINE_APP_ID.to_string());
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

pub fn discover_all_workshop_wallpaper_roots() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if let Some(managed) = managed_workshop_root() {
        if managed.is_dir() && seen.insert(managed.clone()) {
            out.push(managed);
        }
    }
    for root in steam_workshop_roots() {
        let candidate = root.join(WALLPAPER_ENGINE_APP_ID.to_string());
        if candidate.is_dir() && seen.insert(candidate.clone()) {
            out.push(candidate);
        }
    }
    out
}

pub fn discover_steam_api_library() -> Option<PathBuf> {
    discover_steam_api_candidates().into_iter().next()
}

pub fn discover_steam_api_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if let Some(override_path) = env::var_os(STEAM_API_ENV_VAR) {
        let path = PathBuf::from(override_path);
        if path.is_file() && seen.insert(path.clone()) {
            out.push(path);
        }
    }
    #[cfg(target_os = "windows")]
    {
        let mut candidates = Vec::new();
        if let Some(managed) = managed_data_dir() {
            candidates.push(managed.join("steam_api64.dll"));
        }
        if let Some(we_dir) = discover_wallpaper_engine_path() {
            candidates.push(we_dir.join("bin").join("steam_api64.dll"));
            candidates.push(we_dir.join("steam_api64.dll"));
        }
        for root in steam_common_roots() {
            candidates.push(root.join("wallpaper_engine").join("bin").join("steam_api64.dll"));
            candidates.push(root.join("wallpaper_engine").join("steam_api64.dll"));
        }
        for candidate in candidates {
            if candidate.is_file() && seen.insert(candidate.clone()) {
                out.push(candidate);
            }
        }
        return out;
    }
    #[cfg(not(target_os = "windows"))]
    {
    if let Some(home) = env::var_os("HOME") {
        for candidate in discover_steam_api_candidates_in(Path::new(&home)) {
            if seen.insert(candidate.clone()) {
                out.push(candidate);
            }
        }
    }
    out
    }
}

pub fn discover_steam_api_library_in(home: &Path) -> Option<PathBuf> {
    discover_steam_api_candidates_in(home).into_iter().next()
}

pub fn discover_steam_api_candidates_in(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for rel in STEAM_API_LIB_PATHS {
        let candidate = home.join(rel);
        if is_elf64_file(&candidate) && seen.insert(candidate.clone()) {
            out.push(candidate);
        }
    }

    // Scan steamapps/common across primary and libraryfolders.vdf Steam libraries.
    for root in steam_library_roots_in(home) {
        let common = root.join("steamapps/common");
        if !common.is_dir() {
            continue;
        }
        scan_for_elf64_steam_api(&common, 4, &mut seen, &mut out);
    }

    out
}

fn parse_library_folder_paths(vdf_path: &Path) -> Vec<PathBuf> {
    let Ok(content) = fs::read_to_string(vdf_path) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("\"path\"") else {
            continue;
        };
        let rest = rest.trim();
        if let Some(inner) = rest.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            let unescaped = inner.replace("\\\\", "\\");
            if !unescaped.is_empty() {
                paths.push(PathBuf::from(unescaped));
            }
        }
    }
    paths
}

fn scan_for_elf64_steam_api(
    dir: &Path,
    max_depth: usize,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_file() {
            if entry.file_name() == "libsteam_api.so"
                && is_elf64_file(&path)
                && seen.insert(path.clone())
            {
                out.push(path);
            }
        } else if ft.is_dir() && max_depth > 0 {
            scan_for_elf64_steam_api(&path, max_depth - 1, seen, out);
        }
    }
}

fn is_elf64_file(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 5];
    if file.read_exact(&mut header).is_err() {
        return false;
    }
    header == [0x7f, b'E', b'L', b'F', 2]
}

pub fn workshop_item_steam_url(published_file_id: u64) -> String {
    format!("steam://url/CommunityFilePage/{published_file_id}")
}

pub fn workshop_item_web_url(published_file_id: u64) -> String {
    format!("https://steamcommunity.com/sharedfiles/filedetails/?id={published_file_id}")
}

pub fn default_config_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Some(app_data) = env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(app_data).join("we-layerd").join("config.toml"));
        }
        let profile = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME"))?;
        return Some(PathBuf::from(profile).join("AppData/Roaming/we-layerd/config.toml"));
    }
    #[cfg(not(target_os = "windows"))]
    {
    let home = env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config/we-layerd/config.toml"))
    }
}

fn steam_common_roots() -> Vec<PathBuf> {
    steam_library_roots()
        .into_iter()
        .map(|root| root.join("steamapps/common"))
        .collect()
}

fn steam_workshop_roots() -> Vec<PathBuf> {
    steam_library_roots()
        .into_iter()
        .map(|root| root.join("steamapps/workshop/content"))
        .collect()
}

fn steam_library_roots() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let mut roots = Vec::new();
        let mut seen = HashSet::new();
        let mut bases = Vec::new();
        for reg_path in read_windows_steam_registry_paths() {
            bases.push(reg_path);
        }
        if let Some(pf86) = env::var_os("ProgramFiles(x86)").filter(|v| !v.is_empty()) {
            bases.push(PathBuf::from(pf86).join("Steam"));
        }
        if let Some(pf) = env::var_os("ProgramFiles").filter(|v| !v.is_empty()) {
            bases.push(PathBuf::from(pf).join("Steam"));
        }
        for fallback in [r"C:\Program Files (x86)\Steam", r"C:\Program Files\Steam", r"D:\Steam"] {
            bases.push(PathBuf::from(fallback));
        }
        for base in bases {
            if base.is_dir() && seen.insert(base.clone()) {
                roots.push(base.clone());
                let vdf = base.join("steamapps/libraryfolders.vdf");
                for extra in parse_library_folder_paths(&vdf) {
                    if extra.is_dir() && seen.insert(extra.clone()) {
                        roots.push(extra);
                    }
                }
            }
        }
        return roots;
    }
    #[cfg(not(target_os = "windows"))]
    {
    let Some(home) = env::var_os("HOME") else {
        return Vec::new();
    };
    steam_library_roots_in(Path::new(&home))
    }
}

#[cfg(target_os = "windows")]
fn read_windows_steam_registry_paths() -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
    };

    fn query_reg_sz(hkey: HKEY, subkey: &str, value: &str) -> Option<PathBuf> {
        let subkey_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let value_w: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let mut buf = [0u16; 512];
        let mut bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
        let status = unsafe {
            RegGetValueW(
                hkey,
                subkey_w.as_ptr(),
                value_w.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status != 0 || bytes < 2 {
            return None;
        }
        let len = (bytes as usize / 2).min(buf.len());
        let nul = buf[..len].iter().position(|&c| c == 0).unwrap_or(len);
        let raw = String::from_utf16_lossy(&buf[..nul]).trim().to_string();
        if raw.is_empty() {
            None
        } else {
            Some(PathBuf::from(raw.replace('/', "\\")))
        }
    }

    let mut out = Vec::new();
    if let Some(p) = query_reg_sz(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath") {
        out.push(p);
    }
    if let Some(p) =
        query_reg_sz(HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath")
    {
        out.push(p);
    }
    if let Some(p) = query_reg_sz(HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath") {
        out.push(p);
    }
    out
}

fn steam_library_roots_in(home: &Path) -> Vec<PathBuf> {
    let mut library_roots = Vec::new();
    let mut seen_roots = HashSet::new();
    for rel in STEAM_BASE_PATHS {
        let base = home.join(rel);
        if base.is_dir() && seen_roots.insert(base.clone()) {
            library_roots.push(base.clone());
            let vdf = base.join("steamapps/libraryfolders.vdf");
            for extra in parse_library_folder_paths(&vdf) {
                if extra.is_dir() && seen_roots.insert(extra.clone()) {
                    library_roots.push(extra);
                }
            }
        }
    }
    library_roots
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{
        discover_steam_api_library_in, managed_data_dir_in, steam_library_roots_in,
        workshop_item_steam_url, workshop_item_web_url,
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
        fs::write(&lib, b"\x7fELF\x02stub").expect("write stub elf64 lib");

        assert_eq!(discover_steam_api_library_in(&home), Some(lib));

        fs::remove_dir_all(&home).expect("cleanup temp home");
    }

    #[test]
    fn discovers_elf64_steam_api_in_steamapps_common_and_skips_elf32() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock must be after epoch")
            .as_nanos();
        let home = std::env::temp_dir().join(format!("we-layerd-steam-common-{suffix}"));
        let lib32 = home.join(".local/share/Steam/steamapps/common/Game32/lib/libsteam_api.so");
        let lib64 = home.join(".local/share/Steam/steamapps/common/Game64/bin64/libsteam_api.so");
        fs::create_dir_all(lib32.parent().expect("parent")).expect("create 32 dir");
        fs::create_dir_all(lib64.parent().expect("parent")).expect("create 64 dir");
        fs::write(&lib32, b"\x7fELF\x01stub").expect("write elf32");
        fs::write(&lib64, b"\x7fELF\x02stub").expect("write elf64");

        assert_eq!(discover_steam_api_library_in(&home), Some(lib64));

        fs::remove_dir_all(&home).expect("cleanup temp home");
    }

    #[test]
    fn parses_secondary_steam_library_roots_from_vdf() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock must be after epoch")
            .as_nanos();
        let home = std::env::temp_dir().join(format!("we-layerd-steam-vdf-{suffix}"));
        let primary = home.join(".local/share/Steam");
        let secondary = home.join("ExternalSteamLibrary");
        fs::create_dir_all(primary.join("steamapps")).expect("create primary steamapps");
        fs::create_dir_all(&secondary).expect("create secondary library");
        fs::write(
            primary.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n  \"0\"\n  {{\n    \"path\" \"{}\"\n  }}\n  \"1\"\n  {{\n    \"path\" \"{}\"\n  }}\n}}\n",
                primary.display(),
                secondary.display()
            ),
        )
        .expect("write vdf");

        let roots = steam_library_roots_in(&home);
        assert_eq!(roots, vec![primary, secondary]);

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

    #[test]
    fn computes_managed_data_dir() {
        let home = std::path::Path::new("/tmp/test-home");
        #[cfg(target_os = "macos")]
        assert_eq!(
            managed_data_dir_in(home, None),
            home.join("Library/Application Support/we-layerd")
        );
        #[cfg(target_os = "windows")]
        assert_eq!(
            managed_data_dir_in(home, None),
            home.join("AppData/Local/we-layerd")
        );
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            assert_eq!(
                managed_data_dir_in(home, None),
                home.join(".local/share/we-layerd")
            );
            assert_eq!(
                managed_data_dir_in(home, Some(std::path::Path::new("/tmp/xdg-data"))),
                std::path::PathBuf::from("/tmp/xdg-data/we-layerd")
            );
        }
    }
}
