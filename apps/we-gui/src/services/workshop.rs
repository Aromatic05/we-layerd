use std::{
    env, fs,
    path::PathBuf,
    process::Command,
    sync::{Mutex, OnceLock},
};

use iced::widget::image;
use we_core::{
    steam,
    wallpaper::{self, WallpaperEntry},
};
use we_workshop::{
    client::WorkshopClient,
    protocol::{
        ItemStateSnapshot, ItemVote, WorkshopPage, WorkshopQuery, WorkshopRequest, WorkshopResponse,
    },
};

const MAX_PREVIEW_BYTES: &str = "8388608";

static CLIENT_SLOT: OnceLock<Mutex<Option<WorkshopClient>>> = OnceLock::new();

fn client_mutex() -> &'static Mutex<Option<WorkshopClient>> {
    CLIENT_SLOT.get_or_init(|| Mutex::new(None))
}

/// Immediately shuts down and drops any active `we-workshop-helper` subprocess so
/// Steam does not stay in an "In-Game" state when the user leaves the Workshop view
/// or closes the GUI window.
pub fn disconnect() {
    if let Ok(mut guard) = client_mutex().lock() {
        if let Some(client) = guard.take() {
            client.shutdown();
        }
    }
}

fn send_request(req: WorkshopRequest) -> Result<WorkshopResponse, String> {
    let mut guard = client_mutex()
        .lock()
        .map_err(|_| "workshop helper lock poisoned".to_string())?;

    if guard.is_none() {
        let spawned = WorkshopClient::spawn().map_err(|err| err.to_string())?;
        *guard = Some(spawned);
    }

    let response = guard
        .as_mut()
        .expect("helper initialized")
        .request(&req);

    match response {
        Ok(resp) => Ok(resp),
        Err(err) => {
            // Drop broken child so the next call respawns cleanly.
            let _ = guard.take();
            Err(err.to_string())
        }
    }
}

pub async fn search(query: WorkshopQuery) -> Result<WorkshopPage, String> {
    match send_request(WorkshopRequest::Search { query })? {
        WorkshopResponse::SearchResult(page) => Ok(page),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected workshop search response: {other:?}")),
    }
}

pub async fn subscribe(id: u64) -> Result<ItemStateSnapshot, String> {
    match send_request(WorkshopRequest::Subscribe { id })? {
        WorkshopResponse::ActionOk {
            id,
            state,
            install_folder,
        } => Ok(ItemStateSnapshot {
            id,
            state,
            install_folder,
        }),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected subscribe response: {other:?}")),
    }
}

pub async fn unsubscribe(id: u64) -> Result<ItemStateSnapshot, String> {
    match send_request(WorkshopRequest::Unsubscribe { id })? {
        WorkshopResponse::ActionOk {
            id,
            state,
            install_folder,
        } => Ok(ItemStateSnapshot {
            id,
            state,
            install_folder,
        }),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected unsubscribe response: {other:?}")),
    }
}

pub async fn set_vote(id: u64, vote_up: bool) -> Result<ItemVote, String> {
    match send_request(WorkshopRequest::SetVote { id, vote_up })? {
        WorkshopResponse::VoteResult { vote, .. } => Ok(vote),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected vote response: {other:?}")),
    }
}

pub async fn poll_item_states(ids: Vec<u64>) -> Result<Vec<ItemStateSnapshot>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    match send_request(WorkshopRequest::ItemStates { ids })? {
        WorkshopResponse::ItemStates { states } => Ok(states),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected item states response: {other:?}")),
    }
}

pub async fn scan_single_entry(
    workshop_path: String,
    id: u64,
) -> Result<Option<WallpaperEntry>, String> {
    let root = if workshop_path.trim().is_empty() {
        steam::discover_workshop_wallpaper_root()
            .ok_or_else(|| "cannot find Steam workshop path for app 431960".to_string())?
    } else {
        PathBuf::from(workshop_path)
    };
    wallpaper::scan_workshop_wallpaper_by_id(&root, &id.to_string()).map_err(|err| err.to_string())
}

pub async fn fetch_preview(id: u64, url: String) -> Result<image::Handle, String> {
    if !url.starts_with("https://") {
        return Err("preview URL must use https".to_string());
    }
    let cache_dir = preview_cache_dir()
        .ok_or_else(|| "cannot determine preview cache directory".to_string())?;
    let _ = fs::create_dir_all(&cache_dir);
    let target = cache_dir.join(format!("{id}.img"));

    if !target.is_file() {
        let tmp = cache_dir.join(format!("{id}.img.tmp"));
        let status = Command::new("curl")
            .args([
                "-fsSL",
                "--max-time",
                "12",
                "--max-filesize",
                MAX_PREVIEW_BYTES,
                "-o",
            ])
            .arg(&tmp)
            .arg(&url)
            .status()
            .map_err(|err| format!("failed to run curl: {err}"))?;
        if !status.success() {
            let _ = fs::remove_file(&tmp);
            return Err(format!("curl exited with {status}"));
        }
        fs::rename(&tmp, &target).map_err(|err| err.to_string())?;
    }

    let bytes = fs::read(&target).map_err(|err| err.to_string())?;
    if bytes.is_empty() {
        let _ = fs::remove_file(&target);
        return Err("empty preview image".to_string());
    }
    Ok(image::Handle::from_bytes(bytes))
}

pub fn open_in_steam(id: u64) {
    let url = steam::workshop_item_steam_url(id);
    let _ = Command::new("xdg-open").arg(&url).spawn();
}

fn preview_cache_dir() -> Option<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CACHE_HOME") {
        let path = PathBuf::from(xdg);
        if !path.as_os_str().is_empty() {
            return Some(path.join("we-layerd/workshop_previews"));
        }
    }
    let home = env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".cache/we-layerd/workshop_previews"))
}
