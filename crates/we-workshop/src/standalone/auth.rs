use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use protobuf::{EnumOrUnknown, Message, MessageField};
use serde::Deserialize;
use steam_vent::{
    auth::{
        AuthConfirmationHandler, ConfirmationAction, ConfirmationMethod, ConfirmationMethodClass,
        FileGuardDataStore, GuardTokenType, UserProvidedAuthConfirmationHandler,
    },
    Connection, ServerList,
};
use steam_vent_proto_steam::steammessages_auth_steamclient::{
    CAuthentication_BeginAuthSessionViaQR_Request, CAuthentication_DeviceDetails,
    CAuthentication_PollAuthSessionStatus_Request, EAuthTokenPlatformType,
};
use tokio::sync::oneshot;

const STEAM_AUTH_QR_BEGIN_URL: &str =
    "https://api.steampowered.com/IAuthenticationService/BeginAuthSessionViaQR/v1/?format=json";
const STEAM_AUTH_POLL_URL: &str =
    "https://api.steampowered.com/IAuthenticationService/PollAuthSessionStatus/v1/?format=json";

#[derive(Debug, Clone)]
pub struct QrAuthSession {
    pub client_id: u64,
    pub request_id: Vec<u8>,
    pub challenge_url: String,
    pub remote_interaction: bool,
}

#[derive(Debug)]
pub enum QrPollOutcome {
    Pending {
        challenge_url: String,
        remote_interaction: bool,
    },
    Completed {
        account_name: String,
        refresh_token: String,
    },
}

#[derive(Debug, Deserialize)]
struct ApiEnvelope<T> {
    response: T,
}

#[derive(Debug, Deserialize)]
struct BeginQrJson {
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    challenge_url: Option<String>,
    #[serde(default)]
    request_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PollQrJson {
    #[serde(default)]
    new_client_id: Option<String>,
    #[serde(default)]
    new_challenge_url: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    had_remote_interaction: Option<bool>,
    #[serde(default)]
    account_name: Option<String>,
}

impl QrAuthSession {
    pub async fn start(http: &reqwest::Client) -> Result<Self> {
        let req = CAuthentication_BeginAuthSessionViaQR_Request {
            device_friendly_name: Some("we-layerd".to_string()),
            platform_type: Some(EnumOrUnknown::new(
                EAuthTokenPlatformType::k_EAuthTokenPlatformType_SteamClient,
            )),
            website_id: Some("Client".to_string()),
            device_details: MessageField::some(CAuthentication_DeviceDetails {
                device_friendly_name: Some("we-layerd".to_string()),
                platform_type: Some(EnumOrUnknown::new(
                    EAuthTokenPlatformType::k_EAuthTokenPlatformType_SteamClient,
                )),
                ..Default::default()
            }),
            ..Default::default()
        };
        let encoded = base64::engine::general_purpose::STANDARD.encode(req.write_to_bytes()?);
        let resp = http
            .post(STEAM_AUTH_QR_BEGIN_URL)
            .form(&[("input_protobuf_encoded", encoded.as_str())])
            .send()
            .await
            .context("failed to reach Steam QR auth endpoint")?;
        if !resp.status().is_success() {
            bail!("Steam QR auth failed with HTTP {}", resp.status());
        }
        let body: ApiEnvelope<BeginQrJson> = resp
            .json()
            .await
            .context("failed to parse Steam QR auth response")?;
        let client_id = body
            .response
            .client_id
            .as_deref()
            .ok_or_else(|| anyhow!("Steam QR auth response missing client_id"))?
            .parse::<u64>()
            .context("invalid client_id from Steam QR auth")?;
        let challenge_url = body
            .response
            .challenge_url
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("Steam QR auth response missing challenge_url"))?;
        let request_id_b64 = body
            .response
            .request_id
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("Steam QR auth response missing request_id"))?;
        let request_id = base64::engine::general_purpose::STANDARD
            .decode(request_id_b64)
            .context("invalid base64 request_id from Steam QR auth")?;
        Ok(Self {
            client_id,
            request_id,
            challenge_url,
            remote_interaction: false,
        })
    }

    pub async fn poll(&mut self, http: &reqwest::Client) -> Result<QrPollOutcome> {
        let req = CAuthentication_PollAuthSessionStatus_Request {
            client_id: Some(self.client_id),
            request_id: Some(self.request_id.clone()),
            ..Default::default()
        };
        let encoded = base64::engine::general_purpose::STANDARD.encode(req.write_to_bytes()?);
        let resp = http
            .post(STEAM_AUTH_POLL_URL)
            .form(&[("input_protobuf_encoded", encoded.as_str())])
            .send()
            .await
            .context("failed to poll Steam QR auth status")?;
        if !resp.status().is_success() {
            bail!("Steam QR poll failed with HTTP {}", resp.status());
        }
        let body: ApiEnvelope<PollQrJson> = resp
            .json()
            .await
            .context("failed to parse Steam QR poll response")?;

        if let Some(new_id) = body
            .response
            .new_client_id
            .as_deref()
            .and_then(|s| s.parse::<u64>().ok())
        {
            self.client_id = new_id;
        }
        if let Some(new_url) = body.response.new_challenge_url.filter(|s| !s.is_empty()) {
            self.challenge_url = new_url;
        }
        if let Some(interacted) = body.response.had_remote_interaction {
            self.remote_interaction = interacted;
        }

        if let (Some(refresh_token), Some(account_name)) = (
            body.response.refresh_token.filter(|s| !s.is_empty()),
            body.response.account_name.filter(|s| !s.is_empty()),
        ) {
            return Ok(QrPollOutcome::Completed {
                account_name,
                refresh_token,
            });
        }

        Ok(QrPollOutcome::Pending {
            challenge_url: self.challenge_url.clone(),
            remote_interaction: self.remote_interaction,
        })
    }
}

#[derive(Debug, Clone)]
pub enum CredentialsLoginStatus {
    Connecting,
    NeedGuard {
        prompt: String,
        is_email: bool,
        waiting_device_confirmation: bool,
    },
    Failed(String),
}

pub struct CredentialsAuthTask {
    pub account_name: String,
    pub status: Arc<Mutex<CredentialsLoginStatus>>,
    pub code_sender: Arc<Mutex<Option<(oneshot::Sender<Option<String>>, GuardTokenType)>>>,
    pub join_handle: tokio::task::JoinHandle<Result<Connection, String>>,
}

struct InteractiveGuardHandler {
    status: Arc<Mutex<CredentialsLoginStatus>>,
    code_sender: Arc<Mutex<Option<(oneshot::Sender<Option<String>>, GuardTokenType)>>>,
}

impl AuthConfirmationHandler for InteractiveGuardHandler {
    async fn handle_confirmation(
        self,
        allowed_confirmations: &[ConfirmationMethod],
    ) -> Option<ConfirmationAction> {
        let waiting_device = allowed_confirmations
            .iter()
            .any(|m| m.class() == ConfirmationMethodClass::Confirmation);

        if let Some(code_method) = allowed_confirmations
            .iter()
            .find(|m| m.class() == ConfirmationMethodClass::Code)
        {
            let token_type = code_method.token_type().unwrap_or(GuardTokenType::Device);
            let is_email = matches!(token_type, GuardTokenType::Email);
            let details = code_method.confirmation_details().trim();
            let prompt = if details.is_empty() {
                if is_email {
                    "Enter the Steam Guard code sent to your email".to_string()
                } else {
                    "Enter your Steam Guard mobile authenticator code".to_string()
                }
            } else {
                details.to_string()
            };
            let (tx, rx) = oneshot::channel::<Option<String>>();
            if let Ok(mut guard) = self.code_sender.lock() {
                *guard = Some((tx, token_type));
            }
            if let Ok(mut st) = self.status.lock() {
                *st = CredentialsLoginStatus::NeedGuard {
                    prompt,
                    is_email,
                    waiting_device_confirmation: waiting_device,
                };
            }
            return match rx.await {
                Ok(Some(code)) => {
                    let (mut writer, reader) = tokio::io::duplex(128);
                    let _ = writer.write_all(format!("{code}\n").as_bytes()).await;
                    drop(writer);
                    let inner =
                        UserProvidedAuthConfirmationHandler::new(reader, tokio::io::sink());
                    inner.handle_confirmation(allowed_confirmations).await
                }
                _ => Some(ConfirmationAction::Abort),
            };
        }

        if waiting_device {
            if let Ok(mut st) = self.status.lock() {
                *st = CredentialsLoginStatus::NeedGuard {
                    prompt: "Approve this sign-in in your Steam mobile app".to_string(),
                    is_email: false,
                    waiting_device_confirmation: true,
                };
            }
            return Some(ConfirmationAction::None);
        }

        Some(ConfirmationAction::None)
    }
}

pub fn spawn_credentials_login(
    runtime: &tokio::runtime::Runtime,
    server_list: ServerList,
    username: String,
    password: String,
) -> CredentialsAuthTask {
    let status = Arc::new(Mutex::new(CredentialsLoginStatus::Connecting));
    let code_sender: Arc<Mutex<Option<(oneshot::Sender<Option<String>>, GuardTokenType)>>> =
        Arc::new(Mutex::new(None));

    let handler = InteractiveGuardHandler {
        status: status.clone(),
        code_sender: code_sender.clone(),
    };
    let status_for_task = status.clone();
    let account_clone = username.clone();

    let join_handle = runtime.spawn(async move {
        let result = Connection::login(
            &server_list,
            &account_clone,
            &password,
            FileGuardDataStore::user_cache(),
            handler,
        )
        .await;
        match result {
            Ok(conn) => Ok(conn),
            Err(err) => {
                let msg = err.to_string();
                if let Ok(mut st) = status_for_task.lock() {
                    *st = CredentialsLoginStatus::Failed(msg.clone());
                }
                Err(msg)
            }
        }
    });

    CredentialsAuthTask {
        account_name: username,
        status,
        code_sender,
        join_handle,
    }
}
use tokio::io::AsyncWriteExt;
