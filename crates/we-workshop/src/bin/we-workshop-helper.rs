use std::io::{self, BufRead, Write};

use we_core::steam::{discover_steam_api_candidates, WALLPAPER_ENGINE_APP_ID};
use we_workshop::{
    protocol::{WorkshopRequest, WorkshopResponse},
    steam_api::SteamUgcSession,
};

fn main() {
    // Ensure Steamworks binds to Wallpaper Engine (431960) when launched standalone.
    if std::env::var_os("SteamAppId").is_none() {
        std::env::set_var("SteamAppId", WALLPAPER_ENGINE_APP_ID.to_string());
    }
    if std::env::var_os("SteamGameId").is_none() {
        std::env::set_var("SteamGameId", WALLPAPER_ENGINE_APP_ID.to_string());
    }

    let mut session: Option<SteamUgcSession> = None;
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
            drop(session.take());
            write_response(&mut out, &WorkshopResponse::ShutdownOk);
            break;
        }

        if session.is_none() {
            match connect_session() {
                Ok(connected) => session = Some(connected),
                Err((code, message)) => {
                    write_response(&mut out, &WorkshopResponse::Error { code, message });
                    continue;
                }
            }
        }

        let response = handle_request(session.as_ref().expect("connected"), req);
        write_response(&mut out, &response);
    }

    drop(session);
}

fn connect_session() -> Result<SteamUgcSession, (String, String)> {
    let candidates = discover_steam_api_candidates();
    let Some(lib_path) = candidates
        .into_iter()
        .find(|path| SteamUgcSession::is_compatible_library(path))
    else {
        return Err((
            "steam_library_not_found".into(),
            "Could not find a compatible 64-bit libsteam_api.so (with SteamUGC ManualDispatch). Set WE_STEAM_API_PATH or install Steam."
                .into(),
        ));
    };
    SteamUgcSession::connect(&lib_path).map_err(|err| ("steam_init_failed".into(), err.to_string()))
}

fn handle_request(session: &SteamUgcSession, req: WorkshopRequest) -> WorkshopResponse {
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
            states: ids.into_iter().map(|id| session.item_state_snapshot(id)).collect(),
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
        WorkshopRequest::Download { id, high_priority } => match session.download(id, high_priority)
        {
            Ok(snap) => WorkshopResponse::ActionOk {
                id,
                state: snap.state,
                install_folder: snap.install_folder,
            },
            Err(err) => WorkshopResponse::Error {
                code: "download_failed".into(),
                message: err.to_string(),
            },
        },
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
        WorkshopRequest::Shutdown => WorkshopResponse::ShutdownOk,
    }
}

fn write_response(out: &mut impl Write, response: &WorkshopResponse) {
    if let Ok(encoded) = serde_json::to_string(response) {
        let _ = writeln!(out, "{encoded}");
        let _ = out.flush();
    }
}
