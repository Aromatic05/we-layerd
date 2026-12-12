use std::io::{self, BufRead, Write};

use we_core::steam::{discover_steam_api_candidates, WALLPAPER_ENGINE_APP_ID};
use we_workshop::{
    protocol::{WorkshopRequest, WorkshopResponse},
    standalone::StandaloneWorkshopSession,
    steam_api::SteamUgcSession,
};

enum Backend {
    SteamClient(Box<SteamUgcSession>),
    Standalone(Box<StandaloneWorkshopSession>),
}

fn main() {
    // Ensure Steamworks binds to Wallpaper Engine (431960) when launched standalone.
    if std::env::var_os("SteamAppId").is_none() {
        std::env::set_var("SteamAppId", WALLPAPER_ENGINE_APP_ID.to_string());
    }
    if std::env::var_os("SteamGameId").is_none() {
        std::env::set_var("SteamGameId", WALLPAPER_ENGINE_APP_ID.to_string());
    }

    let mut backend: Option<Backend> = None;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req = match serde_json::from_str::<WorkshopRequest>(trimmed) {
            Ok(req) => req,
            Err(err) => {
                write_response(
                    &mut out,
                    &WorkshopResponse::Error {
                        code: "invalid_request".into(),
                        message: err.to_string(),
                    },
                );
                continue;
            }
        };

        if matches!(req, WorkshopRequest::Shutdown) {
            drop(backend.take());
            write_response(&mut out, &WorkshopResponse::ShutdownOk);
            break;
        }

        if backend.is_none() {
            match connect_backend() {
                Ok(connected) => backend = Some(connected),
                Err((code, message)) => {
                    write_response(&mut out, &WorkshopResponse::Error { code, message });
                    continue;
                }
            }
        }

        let response = handle_request(backend.as_mut().expect("connected"), req);
        write_response(&mut out, &response);
    }

    drop(backend);
}

fn connect_backend() -> Result<Backend, (String, String)> {
    let force_standalone = std::env::var("WE_WORKSHOP_BACKEND")
        .map(|v| v.eq_ignore_ascii_case("standalone"))
        .unwrap_or(false);

    if cfg!(target_os = "linux") && !force_standalone {
        let candidates = discover_steam_api_candidates();
        if let Some(lib_path) = candidates
            .into_iter()
            .find(|path| SteamUgcSession::is_compatible_library(path))
        {
            if let Ok(session) = SteamUgcSession::connect(&lib_path) {
                return Ok(Backend::SteamClient(Box::new(session)));
            }
        }
    }

    let standalone = StandaloneWorkshopSession::new()
        .map_err(|err| ("standalone_init_failed".into(), err.to_string()))?;
    Ok(Backend::Standalone(Box::new(standalone)))
}

fn handle_request(backend: &mut Backend, req: WorkshopRequest) -> WorkshopResponse {
    match backend {
        Backend::SteamClient(session) => handle_steam_client(session, req),
        Backend::Standalone(session) => handle_standalone(session, req),
    }
}

fn handle_steam_client(session: &SteamUgcSession, req: WorkshopRequest) -> WorkshopResponse {
    match req {
        WorkshopRequest::Status => WorkshopResponse::Status(session.status()),
        WorkshopRequest::Search { query } => match session.search(&query) {
            Ok(page) => WorkshopResponse::SearchResult(page),
            Err(err) => WorkshopResponse::Error {
                code: "search_failed".into(),
                message: err.to_string(),
            },
        },
        WorkshopRequest::ListSubscribed { with_details } => {
            let ids = session.subscribed_ids();
            if !with_details {
                return WorkshopResponse::SubscribedList {
                    ids,
                    items: Vec::new(),
                };
            }
            match session.query_details(&ids) {
                Ok(items) => WorkshopResponse::SubscribedList { ids, items },
                Err(err) => WorkshopResponse::Error {
                    code: "subscribed_details_failed".into(),
                    message: err.to_string(),
                },
            }
        }
        WorkshopRequest::ItemStates { ids } => WorkshopResponse::ItemStates {
            states: ids
                .into_iter()
                .map(|id| session.item_state_snapshot(id))
                .collect(),
        },
        WorkshopRequest::Subscribe { id } => match session.subscribe(id) {
            Ok(snap) => WorkshopResponse::ActionOk {
                id,
                state: snap.state,
                install_folder: snap.install_folder,
            },
            Err(err) => WorkshopResponse::Error {
                code: "subscribe_failed".into(),
                message: err.to_string(),
            },
        },
        WorkshopRequest::Unsubscribe { id } => match session.unsubscribe(id) {
            Ok(snap) => WorkshopResponse::ActionOk {
                id,
                state: snap.state,
                install_folder: snap.install_folder,
            },
            Err(err) => WorkshopResponse::Error {
                code: "unsubscribe_failed".into(),
                message: err.to_string(),
            },
        },
        WorkshopRequest::Download { id, high_priority } => {
            match session.download(id, high_priority) {
                Ok(snap) => WorkshopResponse::ActionOk {
                    id,
                    state: snap.state,
                    install_folder: snap.install_folder,
                },
                Err(err) => WorkshopResponse::Error {
                    code: "download_failed".into(),
                    message: err.to_string(),
                },
            }
        }
        WorkshopRequest::SetVote { id, vote_up } => match session.set_vote(id, vote_up) {
            Ok(vote) => WorkshopResponse::VoteResult { id, vote },
            Err(err) => WorkshopResponse::Error {
                code: "vote_failed".into(),
                message: err.to_string(),
            },
        },
        WorkshopRequest::GetVote { id } => match session.get_vote(id) {
            Ok(vote) => WorkshopResponse::VoteResult { id, vote },
            Err(err) => WorkshopResponse::Error {
                code: "get_vote_failed".into(),
                message: err.to_string(),
            },
        },
        WorkshopRequest::AuthStartQr
        | WorkshopRequest::AuthPoll
        | WorkshopRequest::AuthStartCredentials { .. }
        | WorkshopRequest::AuthSubmitGuardCode { .. }
        | WorkshopRequest::AuthCancel
        | WorkshopRequest::AuthLogout => WorkshopResponse::Error {
            code: "unsupported_in_steam_client_mode".into(),
            message: "Account managed by the running Steam client.".into(),
        },
        WorkshopRequest::SyncAssets | WorkshopRequest::CancelAssetsSync => {
            WorkshopResponse::Error {
                code: "unsupported_in_steam_client_mode".into(),
                message: "Shared assets are managed by the running Steam client.".into(),
            }
        }
        WorkshopRequest::CancelDownload { .. } | WorkshopRequest::DeleteLocal { .. } => {
            WorkshopResponse::Error {
                code: "unsupported_in_steam_client_mode".into(),
                message: "Downloads managed by the running Steam client.".into(),
            }
        }
        WorkshopRequest::Shutdown => WorkshopResponse::ShutdownOk,
    }
}

fn handle_standalone(session: &mut StandaloneWorkshopSession, req: WorkshopRequest) -> WorkshopResponse {
    match req {
        WorkshopRequest::Status => WorkshopResponse::Status(session.status()),
        WorkshopRequest::Search { query } => match session.search(&query) {
            Ok(page) => WorkshopResponse::SearchResult(page),
            Err(err) => WorkshopResponse::Error {
                code: "search_failed".into(),
                message: err.to_string(),
            },
        },
        WorkshopRequest::ListSubscribed { with_details } => match session.subscribed_ids() {
            Ok(ids) => {
                if !with_details {
                    return WorkshopResponse::SubscribedList {
                        ids,
                        items: Vec::new(),
                    };
                }
                match session.query_details(&ids) {
                    Ok(items) => WorkshopResponse::SubscribedList { ids, items },
                    Err(err) => WorkshopResponse::Error {
                        code: "subscribed_details_failed".into(),
                        message: err.to_string(),
                    },
                }
            }
            Err(err) => WorkshopResponse::Error {
                code: "subscribed_list_failed".into(),
                message: err.to_string(),
            },
        },
        WorkshopRequest::ItemStates { ids } => WorkshopResponse::ItemStates {
            states: ids
                .into_iter()
                .map(|id| session.item_state_snapshot(id))
                .collect(),
        },
        WorkshopRequest::Subscribe { id } => match session.subscribe(id) {
            Ok(snap) => WorkshopResponse::ActionOk {
                id,
                state: snap.state,
                install_folder: snap.install_folder,
            },
            Err((code, message)) => WorkshopResponse::Error { code, message },
        },
        WorkshopRequest::Unsubscribe { id } => match session.unsubscribe(id) {
            Ok(snap) => WorkshopResponse::ActionOk {
                id,
                state: snap.state,
                install_folder: snap.install_folder,
            },
            Err((code, message)) => WorkshopResponse::Error { code, message },
        },
        WorkshopRequest::Download { id, .. } => match session.download(id) {
            Ok(snap) => WorkshopResponse::ActionOk {
                id,
                state: snap.state,
                install_folder: snap.install_folder,
            },
            Err((code, message)) => WorkshopResponse::Error { code, message },
        },
        WorkshopRequest::CancelDownload { id } => {
            let snap = session.cancel_download(id);
            WorkshopResponse::ActionOk {
                id,
                state: snap.state,
                install_folder: snap.install_folder,
            }
        }
        WorkshopRequest::DeleteLocal { id } => match session.delete_local(id) {
            Ok(snap) => WorkshopResponse::ActionOk {
                id,
                state: snap.state,
                install_folder: snap.install_folder,
            },
            Err((code, message)) => WorkshopResponse::Error { code, message },
        },
        WorkshopRequest::SetVote { id, vote_up } => match session.set_vote(id, vote_up) {
            Ok(vote) => WorkshopResponse::VoteResult { id, vote },
            Err((code, message)) => WorkshopResponse::Error { code, message },
        },
        WorkshopRequest::GetVote { id } => WorkshopResponse::VoteResult {
            id,
            vote: we_workshop::protocol::ItemVote::Skipped,
        },
        WorkshopRequest::AuthStartQr => match session.auth_start_qr() {
            Ok(state) => WorkshopResponse::AuthStatus(state),
            Err(err) => WorkshopResponse::Error {
                code: "auth_qr_failed".into(),
                message: err.to_string(),
            },
        },
        WorkshopRequest::AuthPoll => match session.auth_poll() {
            Ok(state) => WorkshopResponse::AuthStatus(state),
            Err(err) => WorkshopResponse::Error {
                code: "auth_poll_failed".into(),
                message: err.to_string(),
            },
        },
        WorkshopRequest::AuthStartCredentials { username, password } => {
            match session.auth_start_credentials(username, password) {
                Ok(state) => WorkshopResponse::AuthStatus(state),
                Err(err) => WorkshopResponse::Error {
                    code: "auth_credentials_failed".into(),
                    message: err.to_string(),
                },
            }
        }
        WorkshopRequest::AuthSubmitGuardCode { code } => {
            match session.auth_submit_guard_code(code) {
                Ok(state) => WorkshopResponse::AuthStatus(state),
                Err(err) => WorkshopResponse::Error {
                    code: "auth_guard_failed".into(),
                    message: err.to_string(),
                },
            }
        }
        WorkshopRequest::AuthCancel => WorkshopResponse::AuthStatus(session.auth_cancel()),
        WorkshopRequest::AuthLogout => match session.auth_logout() {
            Ok(state) => WorkshopResponse::AuthStatus(state),
            Err(err) => WorkshopResponse::Error {
                code: "logout_failed".into(),
                message: err.to_string(),
            },
        },
        WorkshopRequest::SyncAssets => match session.sync_assets() {
            Ok(state) => WorkshopResponse::AssetsSyncStatus(state),
            Err((code, message)) => WorkshopResponse::Error { code, message },
        },
        WorkshopRequest::CancelAssetsSync => {
            WorkshopResponse::AssetsSyncStatus(session.cancel_assets_sync())
        }
        WorkshopRequest::Shutdown => WorkshopResponse::ShutdownOk,
    }
}

fn write_response(out: &mut impl Write, response: &WorkshopResponse) {
    if let Ok(encoded) = serde_json::to_string(response) {
        let _ = writeln!(out, "{encoded}");
        let _ = out.flush();
    }
}
