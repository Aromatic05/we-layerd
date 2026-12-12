use serde::{Deserialize, Serialize};

const KEYRING_SERVICE: &str = "we-layerd-steam";
const KEYRING_ACCOUNT: &str = "default";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSteamSession {
    pub account_name: String,
    pub refresh_token: String,
}

pub fn load_stored_session() -> Option<StoredSteamSession> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT).ok()?;
    let raw = entry.get_password().ok()?;
    serde_json::from_str::<StoredSteamSession>(&raw).ok()
}

pub fn save_stored_session(session: &StoredSteamSession) -> Result<(), String> {
    let encoded = serde_json::to_string(session).map_err(|err| err.to_string())?;
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
        .map_err(|err| format!("keyring unavailable: {err}"))?;
    entry
        .set_password(&encoded)
        .map_err(|err| format!("failed to store Steam token in keyring: {err}"))
}

pub fn clear_stored_session() -> keyring::Result<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)?;
    match entry.delete_credential() {
        Err(keyring::Error::NoEntry) => Ok(()),
        result => result,
    }
}
