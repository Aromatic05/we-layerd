use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};

use iced::widget::image;
use tokio::sync::Semaphore;
use we_core::{
    steam,
    wallpaper::{self, WallpaperEntry},
};
use we_workshop::{
    client::WorkshopClient,
    protocol::{
        AssetsSyncState, AuthState, HelperStatus, ItemStateSnapshot, ItemVote, WorkshopPage,
        WorkshopQuery, WorkshopRequest, WorkshopResponse,
    },
};

const MAX_PREVIEW_BYTES: &str = "8388608";
const MAX_CONCURRENT_PREVIEW_FETCHES: usize = 4;

static CLIENT_SLOT: OnceLock<Mutex<Option<WorkshopClient>>> = OnceLock::new();
static DISCONNECT_REQUESTED: AtomicBool = AtomicBool::new(false);
static PREVIEW_SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();

fn client_mutex() -> &'static Mutex<Option<WorkshopClient>> {
    CLIENT_SLOT.get_or_init(|| Mutex::new(None))
}

fn preview_semaphore() -> Arc<Semaphore> {
    PREVIEW_SEMAPHORE
        .get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_PREVIEW_FETCHES)))
        .clone()
}

/// Non-blocking disconnect safe to call from the UI thread or `Drop`.
/// If no IPC request is in flight, shuts down `we-workshop-helper` on a background thread.
/// If a request is currently holding the lock, flags it to tear down the helper immediately
/// once the request completes.
pub fn disconnect() {
    DISCONNECT_REQUESTED.store(true, Ordering::Release);
    if let Ok(mut guard) = client_mutex().try_lock() {
        if let Some(client) = guard.take() {
            DISCONNECT_REQUESTED.store(false, Ordering::Release);
            std::thread::spawn(move || client.shutdown());
        }
    }
}

fn send_request_blocking(req: WorkshopRequest) -> Result<WorkshopResponse, String> {
    DISCONNECT_REQUESTED.store(false, Ordering::Release);
    let mut guard = client_mutex()
        .lock()
        .map_err(|_| "workshop helper lock poisoned".to_string())?;

    if guard.is_none() {
        let spawned = WorkshopClient::spawn().map_err(|err| err.to_string())?;
        *guard = Some(spawned);
    }

    let response = guard.as_mut().expect("helper initialized").request(&req);

    if DISCONNECT_REQUESTED.swap(false, Ordering::AcqRel) {
        if let Some(client) = guard.take() {
            std::thread::spawn(move || client.shutdown());
        }
    }

    match response {
        Ok(resp) => Ok(resp),
        Err(err) => {
            let _ = guard.take();
            Err(err.to_string())
        }
    }
}

async fn send_request(req: WorkshopRequest) -> Result<WorkshopResponse, String> {
    tokio::task::spawn_blocking(move || send_request_blocking(req))
        .await
        .map_err(|err| format!("workshop worker panicked: {err}"))?
}

pub async fn search(query: WorkshopQuery) -> Result<WorkshopPage, String> {
    match send_request(WorkshopRequest::Search { query }).await? {
        WorkshopResponse::SearchResult(page) => Ok(page),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected workshop search response: {other:?}")),
    }
}

pub async fn status() -> Result<HelperStatus, String> {
    match send_request(WorkshopRequest::Status).await? {
        WorkshopResponse::Status(status) => Ok(status),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected status response: {other:?}")),
    }
}

pub async fn auth_start_qr() -> Result<AuthState, String> {
    match send_request(WorkshopRequest::AuthStartQr).await? {
        WorkshopResponse::AuthStatus(state) => Ok(state),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected QR auth response: {other:?}")),
    }
}

pub async fn auth_poll() -> Result<AuthState, String> {
    match send_request(WorkshopRequest::AuthPoll).await? {
        WorkshopResponse::AuthStatus(state) => Ok(state),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected auth poll response: {other:?}")),
    }
}

pub async fn auth_start_credentials(
    username: String,
    password: String,
) -> Result<AuthState, String> {
    match send_request(WorkshopRequest::AuthStartCredentials { username, password }).await? {
        WorkshopResponse::AuthStatus(state) => Ok(state),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected credentials auth response: {other:?}")),
    }
}

pub async fn auth_submit_guard_code(code: String) -> Result<AuthState, String> {
    match send_request(WorkshopRequest::AuthSubmitGuardCode { code }).await? {
        WorkshopResponse::AuthStatus(state) => Ok(state),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected guard code response: {other:?}")),
    }
}

pub async fn auth_cancel() -> Result<AuthState, String> {
    match send_request(WorkshopRequest::AuthCancel).await? {
        WorkshopResponse::AuthStatus(state) => Ok(state),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected auth cancel response: {other:?}")),
    }
}

pub async fn auth_logout() -> Result<AuthState, String> {
    match send_request(WorkshopRequest::AuthLogout).await? {
        WorkshopResponse::AuthStatus(state) => Ok(state),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected auth logout response: {other:?}")),
    }
}

pub async fn sync_assets() -> Result<AssetsSyncState, String> {
    match send_request(WorkshopRequest::SyncAssets).await? {
        WorkshopResponse::AssetsSyncStatus(state) => Ok(state),
        WorkshopResponse::Error { code, message } => {
            if code == "auth_required" {
                Err(format!("auth_required:{message}"))
            } else {
                Err(message)
            }
        }
        other => Err(format!("unexpected assets sync response: {other:?}")),
    }
}

pub async fn cancel_assets_sync() -> Result<AssetsSyncState, String> {
    match send_request(WorkshopRequest::CancelAssetsSync).await? {
        WorkshopResponse::AssetsSyncStatus(state) => Ok(state),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected cancel assets sync response: {other:?}")),
    }
}

pub fn render_qr_handle(data: &str) -> Option<image::Handle> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    let width = code.width();
    let quiet = 4usize;
    let scale = 6usize;
    let total_modules = width + quiet * 2;
    let img_size = total_modules * scale;
    let mut rgba = vec![255u8; img_size * img_size * 4];
    for y in 0..width {
        for x in 0..width {
            if matches!(code[(x, y)], qrcode::Color::Dark) {
                for dy in 0..scale {
                    for dx in 0..scale {
                        let px = (x + quiet) * scale + dx;
                        let py = (y + quiet) * scale + dy;
                        let idx = (py * img_size + px) * 4;
                        rgba[idx] = 16;
                        rgba[idx + 1] = 18;
                        rgba[idx + 2] = 24;
                        rgba[idx + 3] = 255;
                    }
                }
            }
        }
    }
    Some(image::Handle::from_rgba(img_size as u32, img_size as u32, rgba))
}

pub async fn item_action(id: u64, action: crate::domain::workshop::ItemAction) -> Result<ItemStateSnapshot, String> {
    use crate::domain::workshop::ItemAction;
    let request = match action {
        ItemAction::Subscribe => WorkshopRequest::Subscribe { id },
        ItemAction::Unsubscribe => WorkshopRequest::Unsubscribe { id },
        ItemAction::Download => WorkshopRequest::Download { id, high_priority: true },
        ItemAction::Cancel => WorkshopRequest::CancelDownload { id },
        ItemAction::DeleteLocal => WorkshopRequest::DeleteLocal { id },
    };
    match send_request(request).await? {
        WorkshopResponse::ActionOk {
            id,
            state,
            install_folder,
        } => Ok(ItemStateSnapshot {
            id,
            state,
            install_folder,
            error: None,
        }),
        WorkshopResponse::Error { code, message } => {
            if code == "auth_required" {
                Err(format!("auth_required:{message}"))
            } else {
                Err(message)
            }
        }
        other => Err(format!("unexpected {action:?} response: {other:?}")),
    }
}

pub async fn set_vote(id: u64, vote_up: bool) -> Result<ItemVote, String> {
    match send_request(WorkshopRequest::SetVote { id, vote_up }).await? {
        WorkshopResponse::VoteResult { vote, .. } => Ok(vote),
        WorkshopResponse::Error { code, message } => {
            if code == "auth_required" {
                Err(format!("auth_required:{message}"))
            } else {
                Err(message)
            }
        }
        other => Err(format!("unexpected vote response: {other:?}")),
    }
}

pub async fn poll_item_states(ids: Vec<u64>) -> Result<Vec<ItemStateSnapshot>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    match send_request(WorkshopRequest::ItemStates { ids }).await? {
        WorkshopResponse::ItemStates { states } => Ok(states),
        WorkshopResponse::Error { message, .. } => Err(message),
        other => Err(format!("unexpected item states response: {other:?}")),
    }
}

pub async fn scan_single_entry(
    install_folder: Option<String>,
    workshop_path: String,
    id: u64,
) -> Result<Option<WallpaperEntry>, String> {
    tokio::task::spawn_blocking(move || {
        if let Some(folder) = install_folder.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let dir = Path::new(folder);
            if let Ok(Some(entry)) = wallpaper::scan_workshop_wallpaper_dir(dir) {
                return Ok(Some(entry));
            }
        }
        let root = if workshop_path.trim().is_empty() {
            steam::discover_workshop_wallpaper_root()
                .ok_or_else(|| "cannot find Steam workshop path for app 431960".to_string())?
        } else {
            PathBuf::from(workshop_path)
        };
        wallpaper::scan_workshop_wallpaper_by_id(&root, &id.to_string())
            .map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| format!("scan worker panicked: {err}"))?
}

pub async fn fetch_preview(id: u64, url: String) -> Result<image::Handle, String> {
    if !url.starts_with("https://") {
        return Err("preview URL must use https".to_string());
    }
    let sem = preview_semaphore();
    let _permit = sem
        .acquire_owned()
        .await
        .map_err(|_| "preview fetch semaphore closed".to_string())?;

    tokio::task::spawn_blocking(move || fetch_preview_blocking(id, &url))
        .await
        .map_err(|err| format!("preview worker panicked: {err}"))?
}

fn fetch_preview_blocking(id: u64, url: &str) -> Result<image::Handle, String> {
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
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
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
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("cmd")
            .args(["/C", "start", "", &url])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open")
            .arg(&url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        return;
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = Command::new("xdg-open")
        .arg(&url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn preview_cache_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(local) = env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(local).join("we-layerd").join("workshop_previews"));
        }
    }
    if let Some(xdg) = env::var_os("XDG_CACHE_HOME") {
        let path = PathBuf::from(xdg);
        if !path.as_os_str().is_empty() {
            return Some(path.join("we-layerd/workshop_previews"));
        }
    }
    let home = env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".cache/we-layerd/workshop_previews"))
}
