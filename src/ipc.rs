#[cfg(unix)]
use std::{
    fs,
    io::{self, Read, Write},
    net::Shutdown,
    os::fd::AsRawFd,
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    time::Duration,
};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::Sender,
    thread,
};

#[cfg(target_os = "linux")]
use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr};

#[cfg(unix)]
use anyhow::Context;
use anyhow::{anyhow, Result};
use we_core::config::OutputBinding;

const IPC_MAX_REQUEST_BYTES: usize = 64 * 1024;
const IPC_MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
#[cfg(unix)]
const IPC_IO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlCommand {
    Stop,
    Pause,
    Resume,
    Mute,
    Unmute,
    Reload,
    Reconfigure,
    LiveUpdate,
}

impl ControlCommand {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Mute => "mute",
            Self::Unmute => "unmute",
            Self::Reload => "reload",
            Self::Reconfigure => "reconfigure",
            Self::LiveUpdate => "live-update",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "stop" => Some(Self::Stop),
            "pause" => Some(Self::Pause),
            "resume" => Some(Self::Resume),
            "mute" => Some(Self::Mute),
            "unmute" => Some(Self::Unmute),
            "reload" => Some(Self::Reload),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaylistCommand {
    Play(String),
    Next,
    Previous,
    Stop,
    Output { output: String, action: OutputPlaylistAction },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputPlaylistAction {
    Play(String),
    Next,
    Previous,
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileCommand {
    Apply(String),
}

impl ProfileCommand {
    fn request(&self) -> String {
        match self {
            Self::Apply(name) => format!("profile apply {name}"),
        }
    }
}

#[derive(Debug)]
pub struct OutputPlaylistRequest {
    pub output: String,
    pub action: OutputPlaylistAction,
    pub reply: std::sync::mpsc::Sender<std::result::Result<Option<OutputBinding>, String>>,
}

impl PlaylistCommand {
    fn request(&self) -> String {
        match self {
            Self::Play(name) => format!("playlist play {name}"),
            Self::Next => "playlist next".to_string(),
            Self::Previous => "playlist previous".to_string(),
            Self::Stop => "playlist stop".to_string(),
            Self::Output { output, action } => match action {
                OutputPlaylistAction::Play(name) => {
                    format!("playlist output {output} play {name}")
                }
                OutputPlaylistAction::Next => format!("playlist output {output} next"),
                OutputPlaylistAction::Previous => {
                    format!("playlist output {output} previous")
                }
                OutputPlaylistAction::Stop => format!("playlist output {output} stop"),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeLoopExit {
    Stop,
    RestartCurrent,
    Reconfigure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ControlRequest {
    Command(ControlCommand),
    Status,
    SwitchConfig(PathBuf),
    ReloadSceneConfig(PathBuf),
    Playlist(PlaylistCommand),
    Profile(ProfileCommand),
}

impl ControlRequest {
    fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix("switch-config ") {
            let path = rest.trim();
            if path.is_empty() {
                return None;
            }
            return Some(Self::SwitchConfig(PathBuf::from(path)));
        }
        if let Some(rest) = trimmed.strip_prefix("reload-scene-config ") {
            let path = rest.trim();
            if path.is_empty() {
                return None;
            }
            return Some(Self::ReloadSceneConfig(PathBuf::from(path)));
        }
        if let Some(name) = trimmed.strip_prefix("playlist play ") {
            let name = name.trim();
            if name.is_empty() {
                return None;
            }
            return Some(Self::Playlist(PlaylistCommand::Play(name.to_string())));
        }
        if let Some(name) = trimmed.strip_prefix("profile apply ") {
            let name = name.trim();
            if name.is_empty() {
                return None;
            }
            return Some(Self::Profile(ProfileCommand::Apply(name.to_string())));
        }
        if let Some(rest) = trimmed.strip_prefix("playlist output ") {
            let (output, action) = rest.split_once(' ')?;
            let output = output.trim();
            let action = action.trim();
            if output.is_empty() || action.is_empty() {
                return None;
            }
            let action = if let Some(name) = action.strip_prefix("play ") {
                let name = name.trim();
                if name.is_empty() {
                    return None;
                }
                OutputPlaylistAction::Play(name.to_string())
            } else {
                match action.to_ascii_lowercase().as_str() {
                    "next" => OutputPlaylistAction::Next,
                    "previous" | "prev" => OutputPlaylistAction::Previous,
                    "stop" => OutputPlaylistAction::Stop,
                    _ => return None,
                }
            };
            return Some(Self::Playlist(PlaylistCommand::Output {
                output: output.to_string(),
                action,
            }));
        }
        match trimmed.to_ascii_lowercase().as_str() {
            "playlist next" => return Some(Self::Playlist(PlaylistCommand::Next)),
            "playlist previous" | "playlist prev" => {
                return Some(Self::Playlist(PlaylistCommand::Previous))
            }
            "playlist stop" => return Some(Self::Playlist(PlaylistCommand::Stop)),
            _ => {}
        }
        let normalized = trimmed.to_ascii_lowercase();
        if normalized == "status" {
            return Some(Self::Status);
        }
        ControlCommand::parse(&normalized).map(Self::Command)
    }
}

pub struct ControlServer {
    #[cfg(unix)]
    socket_path: Option<PathBuf>,
    #[cfg(unix)]
    _instance_lock: fs::File,
    #[cfg(windows)]
    _instance_lock: WindowsInstanceLock,
}

fn dispatch_control_request<F, H, S, P, R>(
    raw: &str,
    tx: &Sender<ControlCommand>,
    status_provider: &F,
    command_handler: &H,
    switch_config_handler: &S,
    playlist_handler: &P,
    profile_handler: &R,
) -> String
where
    F: Fn() -> String,
    H: Fn(ControlCommand) -> Result<bool>,
    S: Fn(&Path, bool) -> Result<()>,
    P: Fn(PlaylistCommand) -> Result<()>,
    R: Fn(ProfileCommand) -> Result<()>,
{
    let Some(request) = ControlRequest::parse(raw) else {
        return "ERR unknown command\n".to_string();
    };
    match request {
        ControlRequest::Status => status_provider(),
        ControlRequest::SwitchConfig(path) => match switch_config_handler(&path, false) {
            Ok(()) => "OK\n".to_string(),
            Err(err) => format!("ERR {err}\n"),
        },
        ControlRequest::ReloadSceneConfig(path) => match switch_config_handler(&path, true) {
            Ok(()) => "OK\n".to_string(),
            Err(err) => format!("ERR {err}\n"),
        },
        ControlRequest::Playlist(command) => match playlist_handler(command) {
            Ok(()) => "OK\n".to_string(),
            Err(err) => format!("ERR {err}\n"),
        },
        ControlRequest::Profile(command) => match profile_handler(command) {
            Ok(()) => "OK\n".to_string(),
            Err(err) => format!("ERR {err}\n"),
        },
        ControlRequest::Command(cmd) => {
            match command_handler(cmd) {
                Ok(true) => return "OK\n".to_string(),
                Ok(false) => {}
                Err(err) => return format!("ERR {err}\n"),
            }
            if tx.send(cmd).is_ok() {
                "OK\n".to_string()
            } else {
                "ERR daemon not running\n".to_string()
            }
        }
    }
}

impl ControlServer {
    pub fn start<F, H, S, P, R>(
        tx: Sender<ControlCommand>,
        status_provider: F,
        command_handler: H,
        switch_config_handler: S,
        playlist_handler: P,
        profile_handler: R,
    ) -> Result<Self>
    where
        F: Fn() -> String + Send + Sync + 'static,
        H: Fn(ControlCommand) -> Result<bool> + Send + Sync + 'static,
        S: Fn(&Path, bool) -> Result<()> + Send + Sync + 'static,
        P: Fn(PlaylistCommand) -> Result<()> + Send + Sync + 'static,
        R: Fn(ProfileCommand) -> Result<()> + Send + Sync + 'static,
    {
        #[cfg(unix)]
        {
            let instance_lock = acquire_instance_lock()?;
            let endpoint = default_endpoint()?;
            let listener = bind_listener(&endpoint)?;
            let socket_path = endpoint.socket_path();
            spawn_unix_control_loop(
                listener,
                tx,
                status_provider,
                command_handler,
                switch_config_handler,
                playlist_handler,
                profile_handler,
            );

            Ok(Self { socket_path, _instance_lock: instance_lock })
        }
        #[cfg(windows)]
        {
            let instance_lock = acquire_windows_instance_lock()?;
            let pipe_name = windows_pipe_name_utf16();
            let status_provider = std::sync::Arc::new(status_provider);
            let command_handler = std::sync::Arc::new(command_handler);
            let switch_config_handler = std::sync::Arc::new(switch_config_handler);
            let playlist_handler = std::sync::Arc::new(playlist_handler);
            let profile_handler = std::sync::Arc::new(profile_handler);
            thread::spawn(move || {
                run_windows_pipe_server(
                    pipe_name,
                    tx,
                    status_provider,
                    command_handler,
                    switch_config_handler,
                    playlist_handler,
                    profile_handler,
                );
            });
            Ok(Self { _instance_lock: instance_lock })
        }
    }
}

#[cfg(unix)]
impl Drop for ControlServer {
    fn drop(&mut self) {
        if let Some(socket_path) = &self.socket_path {
            let _ = fs::remove_file(socket_path);
        }
    }
}

pub fn send_command(command: ControlCommand) -> Result<()> {
    let response = send_request(command.as_str())?;
    if response.trim_start().starts_with("ERR") {
        return Err(anyhow!(response.trim().to_string()));
    }
    Ok(())
}

pub fn request_running_config() -> Result<String> {
    let response = send_request("status")?;
    if response.trim_start().starts_with("ERR") {
        return Err(anyhow!(response.trim().to_string()));
    }
    Ok(response)
}

pub fn send_switch_config(config_path: &Path) -> Result<()> {
    let response = send_request(&format!("switch-config {}", config_path.display()))?;
    if response.trim_start().starts_with("ERR") {
        return Err(anyhow!(response.trim().to_string()));
    }
    Ok(())
}

pub fn send_reload_scene_config(config_path: &Path) -> Result<()> {
    let response = send_request(&format!("reload-scene-config {}", config_path.display()))?;
    if response.trim_start().starts_with("ERR") {
        return Err(anyhow!(response.trim().to_string()));
    }
    Ok(())
}

pub fn send_playlist_command(command: &PlaylistCommand) -> Result<()> {
    let response = send_request(&command.request())?;
    if response.trim_start().starts_with("ERR") {
        return Err(anyhow!(response.trim().to_string()));
    }
    Ok(())
}

pub fn send_profile_command(command: &ProfileCommand) -> Result<()> {
    let response = send_request(&command.request())?;
    if response.trim_start().starts_with("ERR") {
        return Err(anyhow!(response.trim().to_string()));
    }
    Ok(())
}

#[cfg(unix)]
fn spawn_unix_control_loop<F, H, S, P, R>(
    listener: UnixListener,
    tx: Sender<ControlCommand>,
    status_provider: F,
    command_handler: H,
    switch_config_handler: S,
    playlist_handler: P,
    profile_handler: R,
) where
    F: Fn() -> String + Send + Sync + 'static,
    H: Fn(ControlCommand) -> Result<bool> + Send + Sync + 'static,
    S: Fn(&Path, bool) -> Result<()> + Send + Sync + 'static,
    P: Fn(PlaylistCommand) -> Result<()> + Send + Sync + 'static,
    R: Fn(ProfileCommand) -> Result<()> + Send + Sync + 'static,
{
    let status_provider = std::sync::Arc::new(status_provider);
    let command_handler = std::sync::Arc::new(command_handler);
    let switch_config_handler = std::sync::Arc::new(switch_config_handler);
    let playlist_handler = std::sync::Arc::new(playlist_handler);
    let profile_handler = std::sync::Arc::new(profile_handler);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            if let Err(err) = verify_peer_credentials(&stream) {
                tracing::warn!(%err, "rejecting unauthorized IPC client");
                continue;
            }
            let _ = stream.set_read_timeout(Some(IPC_IO_TIMEOUT));
            let _ = stream.set_write_timeout(Some(IPC_IO_TIMEOUT));
            let response = match read_bounded_to_string(&mut stream, IPC_MAX_REQUEST_BYTES) {
                Ok(buf) => dispatch_control_request(
                    &buf,
                    &tx,
                    &*status_provider,
                    &*command_handler,
                    &*switch_config_handler,
                    &*playlist_handler,
                    &*profile_handler,
                ),
                Err(BoundedReadError::TooLarge) => {
                    tracing::warn!(
                        max_bytes = IPC_MAX_REQUEST_BYTES,
                        "rejecting oversized IPC request"
                    );
                    "ERR request too large\n".to_string()
                }
                Err(BoundedReadError::Io(err)) => {
                    tracing::debug!(%err, "failed to read IPC request");
                    continue;
                }
                Err(BoundedReadError::InvalidUtf8) => "ERR invalid utf-8 request\n".to_string(),
            };
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Write);
        }
    });
}

#[cfg(unix)]
fn send_request_to_endpoint(endpoint: &Endpoint, request: &[u8]) -> Result<String> {
    let mut stream = connect_stream(endpoint)?;
    let _ = stream.set_read_timeout(Some(IPC_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IPC_IO_TIMEOUT));
    stream
        .write_all(request)
        .with_context(|| "failed to send IPC request".to_string())?;
    let _ = stream.shutdown(Shutdown::Write);
    read_bounded_to_string(&mut stream, IPC_MAX_RESPONSE_BYTES)
        .map_err(|err| anyhow!("failed to read IPC response: {err}"))
}

#[cfg(unix)]
fn send_request(request: &str) -> Result<String> {
    let mut last_error: Option<anyhow::Error> = None;
    for endpoint in control_endpoints() {
        match send_request_to_endpoint(&endpoint, request.as_bytes()) {
            Ok(response) => return Ok(response),
            Err(err) => {
                last_error = Some(err);
            }
        }
    }

    Err(anyhow!("failed to reach we-layerd control endpoint (daemon may not be running)"))
        .context(last_error.unwrap_or_else(|| anyhow!("no endpoint available")))
}

#[cfg(windows)]
fn send_request(request: &str) -> Result<String> {
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_MORE_DATA, ERROR_PIPE_BUSY, GENERIC_READ,
            GENERIC_WRITE, INVALID_HANDLE_VALUE,
        },
        Storage::FileSystem::{CreateFileW, ReadFile, WriteFile, OPEN_EXISTING},
        System::Pipes::{SetNamedPipeHandleState, WaitNamedPipeW, PIPE_READMODE_MESSAGE},
    };

    let pipe_name = windows_pipe_name_utf16();
    let handle = loop {
        let h = unsafe {
            CreateFileW(
                pipe_name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if h != INVALID_HANDLE_VALUE {
            break h;
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_PIPE_BUSY {
            if unsafe { WaitNamedPipeW(pipe_name.as_ptr(), 2000) } == 0 {
                return Err(anyhow!("timed out waiting for we-layerd control pipe"));
            }
            continue;
        }
        return Err(anyhow!(
            "failed to reach we-layerd control endpoint (daemon may not be running, win32 error {err})"
        ));
    };

    let mut mode = PIPE_READMODE_MESSAGE;
    unsafe {
        SetNamedPipeHandleState(handle, &mut mode, std::ptr::null(), std::ptr::null());
    }

    let payload = request.as_bytes();
    let mut written: u32 = 0;
    let write_ok = unsafe {
        WriteFile(
            handle,
            payload.as_ptr(),
            payload.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        )
    };
    if write_ok == 0 {
        let err = unsafe { GetLastError() };
        unsafe { CloseHandle(handle) };
        return Err(anyhow!("failed to write IPC request '{request}' (win32 error {err})"));
    }

    let mut response = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let mut read: u32 = 0;
        let ok = unsafe {
            ReadFile(
                handle,
                chunk.as_mut_ptr(),
                chunk.len() as u32,
                &mut read,
                std::ptr::null_mut(),
            )
        };
        if response.len().saturating_add(read as usize) > IPC_MAX_RESPONSE_BYTES {
            unsafe { CloseHandle(handle) };
            return Err(anyhow!(
                "IPC response exceeded maximum size of {IPC_MAX_RESPONSE_BYTES} bytes"
            ));
        }
        response.extend_from_slice(&chunk[..read as usize]);
        if ok != 0 {
            break;
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_MORE_DATA {
            continue;
        }
        unsafe { CloseHandle(handle) };
        return Err(anyhow!("failed to read IPC response (win32 error {err})"));
    }

    unsafe { CloseHandle(handle) };
    Ok(String::from_utf8_lossy(&response).into_owned())
}

#[cfg(windows)]
struct WindowsInstanceLock {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
unsafe impl Send for WindowsInstanceLock {}
#[cfg(windows)]
unsafe impl Sync for WindowsInstanceLock {}

#[cfg(windows)]
impl Drop for WindowsInstanceLock {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(windows)]
fn windows_pipe_name_utf16() -> Vec<u16> {
    let user = std::env::var("USERNAME")
        .unwrap_or_else(|_| "default".to_string())
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect::<String>();
    format!("\\\\.\\pipe\\we-layerd-control-{}\0", user.to_ascii_lowercase())
        .encode_utf16()
        .collect()
}

#[cfg(windows)]
fn acquire_windows_instance_lock() -> Result<WindowsInstanceLock> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS},
        System::Threading::CreateMutexW,
    };
    let name: Vec<u16> = "Local\\we-layerd-instance-lock\0".encode_utf16().collect();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        let err = unsafe { GetLastError() };
        return Err(anyhow!("failed to create instance mutex (win32 error {err})"));
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(handle) };
        return Err(anyhow!("we-layerd is already running"));
    }
    Ok(WindowsInstanceLock { handle })
}

#[cfg(windows)]
struct OwnerOnlySecurityDescriptor {
    _token_user_buf: Vec<u8>,
    _acl_buf: Vec<u32>,
    sd: Box<windows_sys::Win32::Security::SECURITY_DESCRIPTOR>,
}

#[cfg(windows)]
impl OwnerOnlySecurityDescriptor {
    fn for_current_user() -> Result<Self> {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, GetLastError, GENERIC_ALL, HANDLE},
            Security::{
                AddAccessAllowedAce, GetLengthSid, GetTokenInformation, InitializeAcl,
                InitializeSecurityDescriptor, SetSecurityDescriptorDacl, TokenUser,
                ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, SECURITY_DESCRIPTOR, TOKEN_QUERY,
                TOKEN_USER,
            },
            System::Threading::{GetCurrentProcess, OpenProcessToken},
        };

        const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

        let mut token: HANDLE = std::ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            let err = unsafe { GetLastError() };
            return Err(anyhow!("OpenProcessToken failed (win32 error {err})"));
        }

        let mut needed: u32 = 0;
        unsafe {
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        }
        if needed == 0 {
            let err = unsafe { GetLastError() };
            unsafe { CloseHandle(token) };
            return Err(anyhow!("GetTokenInformation size query failed (win32 error {err})"));
        }

        let mut token_user_buf = vec![0u8; needed as usize];
        let got_info = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                token_user_buf.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        };
        unsafe { CloseHandle(token) };
        if got_info == 0 {
            let err = unsafe { GetLastError() };
            return Err(anyhow!("GetTokenInformation failed (win32 error {err})"));
        }

        let token_user = unsafe { &*(token_user_buf.as_ptr().cast::<TOKEN_USER>()) };
        let user_sid = token_user.User.Sid;
        let sid_len = unsafe { GetLengthSid(user_sid) } as usize;
        let acl_size = std::mem::size_of::<ACL>()
            + std::mem::size_of::<ACCESS_ALLOWED_ACE>()
            + sid_len
            - std::mem::size_of::<u32>();
        let acl_words = acl_size.div_ceil(std::mem::size_of::<u32>());
        let mut acl_buf = vec![0u32; acl_words];
        let acl_ptr = acl_buf.as_mut_ptr().cast::<ACL>();
        let acl_byte_len = (acl_words * std::mem::size_of::<u32>()) as u32;

        if unsafe { InitializeAcl(acl_ptr, acl_byte_len, ACL_REVISION) } == 0 {
            let err = unsafe { GetLastError() };
            return Err(anyhow!("InitializeAcl failed (win32 error {err})"));
        }
        if unsafe { AddAccessAllowedAce(acl_ptr, ACL_REVISION, GENERIC_ALL, user_sid) } == 0 {
            let err = unsafe { GetLastError() };
            return Err(anyhow!("AddAccessAllowedAce failed (win32 error {err})"));
        }

        let mut sd = Box::new(unsafe { std::mem::zeroed::<SECURITY_DESCRIPTOR>() });
        let sd_ptr = (&mut *sd as *mut SECURITY_DESCRIPTOR).cast();
        if unsafe { InitializeSecurityDescriptor(sd_ptr, SECURITY_DESCRIPTOR_REVISION) } == 0 {
            let err = unsafe { GetLastError() };
            return Err(anyhow!("InitializeSecurityDescriptor failed (win32 error {err})"));
        }
        if unsafe { SetSecurityDescriptorDacl(sd_ptr, 1, acl_ptr, 0) } == 0 {
            let err = unsafe { GetLastError() };
            return Err(anyhow!("SetSecurityDescriptorDacl failed (win32 error {err})"));
        }

        Ok(Self { _token_user_buf: token_user_buf, _acl_buf: acl_buf, sd })
    }

    fn security_attributes(&mut self) -> windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
        windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>()
                as u32,
            lpSecurityDescriptor: (&mut *self.sd
                as *mut windows_sys::Win32::Security::SECURITY_DESCRIPTOR)
                .cast(),
            bInheritHandle: 0,
        }
    }
}

#[cfg(windows)]
fn run_windows_pipe_server<F, H, S, P, R>(
    pipe_name: Vec<u16>,
    tx: Sender<ControlCommand>,
    status_provider: std::sync::Arc<F>,
    command_handler: std::sync::Arc<H>,
    switch_config_handler: std::sync::Arc<S>,
    playlist_handler: std::sync::Arc<P>,
    profile_handler: std::sync::Arc<R>,
) where
    F: Fn() -> String + Send + Sync + 'static,
    H: Fn(ControlCommand) -> Result<bool> + Send + Sync + 'static,
    S: Fn(&Path, bool) -> Result<()> + Send + Sync + 'static,
    P: Fn(PlaylistCommand) -> Result<()> + Send + Sync + 'static,
    R: Fn(ProfileCommand) -> Result<()> + Send + Sync + 'static,
{
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_MORE_DATA, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE,
        },
        Storage::FileSystem::{
            FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_ACCESS_DUPLEX,
        },
        System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
        },
    };

    let mut owner_sd = match OwnerOnlySecurityDescriptor::for_current_user() {
        Ok(sd) => sd,
        Err(err) => {
            tracing::error!(%err, "failed to construct owner-only DACL for Windows IPC pipe");
            return;
        }
    };
    let sa = owner_sd.security_attributes();

    let pipe = loop {
        let handle = unsafe {
            CreateNamedPipeW(
                pipe_name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_MESSAGE
                    | PIPE_READMODE_MESSAGE
                    | PIPE_WAIT
                    | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                65536,
                65536,
                0,
                &sa,
            )
        };
        if handle != INVALID_HANDLE_VALUE {
            break handle;
        }
        thread::sleep(std::time::Duration::from_millis(100));
    };

    loop {
        let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) } != 0
            || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
        if connected {
            let mut req_bytes = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut read_ok = true;
            let mut oversized = false;
            loop {
                let mut read: u32 = 0;
                let ok = unsafe {
                    ReadFile(
                        pipe,
                        chunk.as_mut_ptr(),
                        chunk.len() as u32,
                        &mut read,
                        std::ptr::null_mut(),
                    )
                };
                if req_bytes.len().saturating_add(read as usize) > IPC_MAX_REQUEST_BYTES {
                    oversized = true;
                    break;
                }
                req_bytes.extend_from_slice(&chunk[..read as usize]);
                if ok != 0 {
                    break;
                }
                if unsafe { GetLastError() } == ERROR_MORE_DATA {
                    continue;
                }
                read_ok = false;
                break;
            }
            if oversized {
                tracing::warn!(
                    max_bytes = IPC_MAX_REQUEST_BYTES,
                    "rejecting oversized Windows IPC request"
                );
                let response = "ERR request too large\n";
                let mut written: u32 = 0;
                unsafe {
                    WriteFile(
                        pipe,
                        response.as_ptr(),
                        response.len() as u32,
                        &mut written,
                        std::ptr::null_mut(),
                    );
                    FlushFileBuffers(pipe);
                }
            } else if read_ok {
                let req_str = String::from_utf8_lossy(&req_bytes);
                let response = dispatch_control_request(
                    &req_str,
                    &tx,
                    &*status_provider,
                    &*command_handler,
                    &*switch_config_handler,
                    &*playlist_handler,
                    &*profile_handler,
                );
                let mut written: u32 = 0;
                unsafe {
                    WriteFile(
                        pipe,
                        response.as_ptr(),
                        response.len() as u32,
                        &mut written,
                        std::ptr::null_mut(),
                    );
                    FlushFileBuffers(pipe);
                }
            }
            unsafe { DisconnectNamedPipe(pipe) };
        }
    }
    #[allow(unreachable_code)]
    unsafe {
        CloseHandle(pipe);
    }
}

#[cfg(unix)]
#[derive(Debug, Clone)]
enum Endpoint {
    Path(PathBuf),
    #[cfg(target_os = "linux")]
    Abstract(Vec<u8>),
}

#[cfg(unix)]
impl Endpoint {
    fn socket_path(&self) -> Option<PathBuf> {
        match self {
            Self::Path(path) => Some(path.clone()),
            #[cfg(target_os = "linux")]
            Self::Abstract(_) => None,
        }
    }
}

#[cfg(unix)]
fn default_endpoint() -> Result<Endpoint> {
    #[cfg(target_os = "linux")]
    {
        Ok(Endpoint::Abstract(abstract_socket_name()))
    }

    #[cfg(not(target_os = "linux"))]
    {
        Ok(Endpoint::Path(default_socket_path()?))
    }
}

#[cfg(unix)]
#[derive(Debug)]
enum BoundedReadError {
    Io(io::Error),
    TooLarge,
    InvalidUtf8,
}

#[cfg(unix)]
impl std::fmt::Display for BoundedReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::TooLarge => write!(f, "payload exceeded maximum size"),
            Self::InvalidUtf8 => write!(f, "payload is not valid UTF-8"),
        }
    }
}

#[cfg(unix)]
fn read_bounded_to_string(
    reader: &mut impl Read,
    max_bytes: usize,
) -> std::result::Result<String, BoundedReadError> {
    let mut buf = Vec::new();
    let limit = (max_bytes as u64).saturating_add(1);
    reader.take(limit).read_to_end(&mut buf).map_err(BoundedReadError::Io)?;
    if buf.len() > max_bytes {
        return Err(BoundedReadError::TooLarge);
    }
    String::from_utf8(buf).map_err(|_| BoundedReadError::InvalidUtf8)
}

#[cfg(target_os = "linux")]
fn verify_peer_credentials(stream: &UnixStream) -> Result<()> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error())
            .context("failed to query SO_PEERCRED on IPC client");
    }
    if len as usize != std::mem::size_of::<libc::ucred>() {
        return Err(anyhow!("unexpected SO_PEERCRED payload size"));
    }
    let expected_uid = unsafe { libc::geteuid() };
    if cred.uid != expected_uid {
        return Err(anyhow!(
            "rejected IPC connection from unauthorized uid {} (expected {})",
            cred.uid,
            expected_uid
        ));
    }
    Ok(())
}

#[cfg(any(
    target_os = "macos",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd"
))]
fn verify_peer_credentials(stream: &UnixStream) -> Result<()> {
    let mut euid: libc::uid_t = 0;
    let mut egid: libc::gid_t = 0;
    let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut euid, &mut egid) };
    if rc != 0 {
        return Err(io::Error::last_os_error()).context("failed to query getpeereid on IPC client");
    }
    let expected_uid = unsafe { libc::geteuid() };
    if euid != expected_uid {
        return Err(anyhow!(
            "rejected IPC connection from unauthorized uid {} (expected {})",
            euid,
            expected_uid
        ));
    }
    Ok(())
}

#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))
))]
fn verify_peer_credentials(_stream: &UnixStream) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn create_private_dir_all(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .with_context(|| format!("failed to set 0700 permissions on {}", dir.display()))?;
    Ok(())
}

#[cfg(unix)]
fn control_endpoints() -> Vec<Endpoint> {
    let mut endpoints = Vec::new();
    #[cfg(target_os = "linux")]
    endpoints.push(Endpoint::Abstract(abstract_socket_name()));
    if let Ok(path) = default_socket_path() {
        endpoints.push(Endpoint::Path(path));
    }
    endpoints
}

#[cfg(unix)]
fn bind_listener(endpoint: &Endpoint) -> Result<UnixListener> {
    match endpoint {
        Endpoint::Path(socket_path) => bind_file_listener(socket_path),
        #[cfg(target_os = "linux")]
        Endpoint::Abstract(name) => {
            let addr = SocketAddr::from_abstract_name(name)
                .context("failed to build abstract IPC socket")?;
            UnixListener::bind_addr(&addr)
                .context("failed to bind abstract IPC socket for we-layerd")
        }
    }
}

#[cfg(unix)]
fn bind_file_listener(socket_path: &Path) -> Result<UnixListener> {
    if let Some(parent) = socket_path.parent() {
        create_private_dir_all(parent)?;
    }

    if socket_path.exists() {
        if UnixStream::connect(socket_path).is_ok() {
            return Err(anyhow!("we-layerd is already running"));
        }
        let _ = fs::remove_file(socket_path);
    }

    let listener = UnixListener::bind(socket_path)
        .with_context(|| format!("failed to bind IPC socket {}", socket_path.display()))?;
    fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600))
        .with_context(|| format!("failed to set 0600 permissions on {}", socket_path.display()))?;
    Ok(listener)
}

#[cfg(unix)]
fn connect_stream(endpoint: &Endpoint) -> Result<UnixStream> {
    match endpoint {
        Endpoint::Path(path) => UnixStream::connect(path)
            .with_context(|| format!("failed to connect IPC socket {}", path.display())),
        #[cfg(target_os = "linux")]
        Endpoint::Abstract(name) => {
            let addr = SocketAddr::from_abstract_name(name)
                .context("failed to build abstract IPC socket")?;
            UnixStream::connect_addr(&addr).context("failed to connect abstract IPC socket")
        }
    }
}

#[cfg(unix)]
fn default_socket_path() -> Result<PathBuf> {
    Ok(ipc_runtime_dir()?.join("control.sock"))
}

#[cfg(unix)]
fn instance_lock_path() -> Result<PathBuf> {
    Ok(ipc_runtime_dir()?.join("instance.lock"))
}

#[cfg(unix)]
fn ipc_runtime_dir() -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        return Ok(PathBuf::from(runtime_dir).join("we-layerd"));
    }

    let home = std::env::var_os("HOME").ok_or_else(|| anyhow!("HOME is not set"))?;
    Ok(PathBuf::from(home).join(".config/we-layerd"))
}

#[cfg(unix)]
fn acquire_instance_lock() -> Result<fs::File> {
    let lock_path = instance_lock_path()?;
    if let Some(parent) = lock_path.parent() {
        create_private_dir_all(parent)?;
    }

    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .with_context(|| format!("failed to open lock file {}", lock_path.display()))?;

    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
            return Err(anyhow!("we-layerd is already running"));
        }
        return Err(err).with_context(|| format!("failed to lock {}", lock_path.display()));
    }

    Ok(file)
}

#[cfg(target_os = "linux")]
fn abstract_socket_name() -> Vec<u8> {
    let uid = unsafe { libc::geteuid() };
    format!("we-layerd.control.{uid}").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::{ControlRequest, OutputPlaylistAction, PlaylistCommand, ProfileCommand};

    #[test]
    fn scene_only_reload_does_not_alias_manual_config_switch() {
        assert_eq!(
            ControlRequest::parse("reload-scene-config /tmp/my settings/config.toml"),
            Some(ControlRequest::ReloadSceneConfig("/tmp/my settings/config.toml".into()))
        );
        assert_eq!(ControlRequest::parse("reload-scene-config   "), None);
        assert_eq!(
            ControlRequest::parse("switch-config /tmp/config.toml"),
            Some(ControlRequest::SwitchConfig("/tmp/config.toml".into()))
        );
    }

    #[test]
    fn playlist_ipc_preserves_named_playlists_and_rejects_empty_names() {
        assert_eq!(
            ControlRequest::parse("playlist play Focus Session"),
            Some(ControlRequest::Playlist(PlaylistCommand::Play("Focus Session".to_string())))
        );
        assert_eq!(ControlRequest::parse("playlist play    "), None);
        assert_eq!(
            ControlRequest::parse("playlist next"),
            Some(ControlRequest::Playlist(PlaylistCommand::Next))
        );
        assert_eq!(
            ControlRequest::parse("playlist previous"),
            Some(ControlRequest::Playlist(PlaylistCommand::Previous))
        );
        assert_eq!(
            ControlRequest::parse("playlist stop"),
            Some(ControlRequest::Playlist(PlaylistCommand::Stop))
        );
    }

    #[test]
    fn playlist_ipc_routes_output_scoped_actions_without_changing_global_commands() {
        assert_eq!(
            ControlRequest::parse("playlist output DP-1 play Focus Session"),
            Some(ControlRequest::Playlist(PlaylistCommand::Output {
                output: "DP-1".to_string(),
                action: OutputPlaylistAction::Play("Focus Session".to_string()),
            }))
        );
        assert_eq!(
            ControlRequest::parse("playlist output HDMI-A-1 next"),
            Some(ControlRequest::Playlist(PlaylistCommand::Output {
                output: "HDMI-A-1".to_string(),
                action: OutputPlaylistAction::Next,
            }))
        );
        assert_eq!(
            ControlRequest::parse("playlist output HDMI-A-1 stop"),
            Some(ControlRequest::Playlist(PlaylistCommand::Output {
                output: "HDMI-A-1".to_string(),
                action: OutputPlaylistAction::Stop,
            }))
        );
        assert_eq!(ControlRequest::parse("playlist output DP-1 play    "), None);
        assert_eq!(ControlRequest::parse("playlist output    next"), None);
        assert_eq!(
            ControlRequest::parse("playlist next"),
            Some(ControlRequest::Playlist(PlaylistCommand::Next))
        );
    }

    #[test]
    fn profile_ipc_preserves_named_profile_and_rejects_empty_names() {
        assert_eq!(
            ControlRequest::parse("profile apply Desk Setup"),
            Some(ControlRequest::Profile(ProfileCommand::Apply("Desk Setup".to_string())))
        );
        assert_eq!(ControlRequest::parse("profile apply    "), None);
    }

    #[test]
    fn manual_mute_ipc_parses_without_config_arguments() {
        assert_eq!(
            ControlRequest::parse("mute"),
            Some(ControlRequest::Command(super::ControlCommand::Mute))
        );
        assert_eq!(
            ControlRequest::parse("unmute"),
            Some(ControlRequest::Command(super::ControlCommand::Unmute))
        );
        // A stray word keeps the request invalid rather than aliasing pause.
        assert_eq!(ControlRequest::parse("mute all"), None);
    }

    #[cfg(unix)]
    #[test]
    fn read_bounded_to_string_enforces_size_and_utf8_limits() {
        use super::{read_bounded_to_string, BoundedReadError};
        use std::io::Cursor;

        let mut ok = Cursor::new(b"status".to_vec());
        assert_eq!(read_bounded_to_string(&mut ok, 6).unwrap(), "status");

        let mut too_large = Cursor::new(b"1234567".to_vec());
        assert!(matches!(
            read_bounded_to_string(&mut too_large, 6),
            Err(BoundedReadError::TooLarge)
        ));

        let mut bad_utf8 = Cursor::new(vec![0xff, 0xfe]);
        assert!(matches!(
            read_bounded_to_string(&mut bad_utf8, 6),
            Err(BoundedReadError::InvalidUtf8)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn bind_file_listener_sets_private_permissions_and_verifies_same_uid_peer() {
        use super::{bind_file_listener, verify_peer_credentials};
        use std::{
            fs,
            os::unix::{fs::PermissionsExt, net::UnixStream},
            time::{SystemTime, UNIX_EPOCH},
        };

        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        // Keep the socket path short so macOS's 104-byte SUN_LEN limit is never exceeded
        // when $TMPDIR is under /var/folders/...
        let dir = std::path::PathBuf::from("/tmp")
            .join(format!("we-ipc-t-{}-{:x}", std::process::id(), stamp & 0xffff_ffff));
        let sock_path = dir.join("c.sock");

        let listener = bind_file_listener(&sock_path).expect("bind file listener");
        let dir_mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let sock_mode = fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(sock_mode, 0o600);

        let _client = UnixStream::connect(&sock_path).expect("connect to socket");
        let (server_stream, _) = listener.accept().expect("accept client");
        verify_peer_credentials(&server_stream).expect("same uid should be accepted");

        drop(listener);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn unix_ipc_server_roundtrips_commands_and_recovers_from_invalid_requests() {
        use super::{
            bind_file_listener, send_request_to_endpoint, spawn_unix_control_loop, ControlCommand,
            Endpoint, IPC_MAX_REQUEST_BYTES,
        };
        use anyhow::anyhow;
        use std::{
            fs,
            path::PathBuf,
            sync::{mpsc, Arc, Mutex},
            time::{SystemTime, UNIX_EPOCH},
        };

        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::path::PathBuf::from("/tmp")
            .join(format!("we-ipc-r-{}-{:x}", std::process::id(), stamp & 0xffff_ffff));
        let sock_path = dir.join("c.sock");
        let listener = bind_file_listener(&sock_path).expect("bind unix listener");

        let (tx, rx) = mpsc::channel::<ControlCommand>();
        let switched = Arc::new(Mutex::new(Vec::<(PathBuf, bool)>::new()));
        let playlists = Arc::new(Mutex::new(Vec::<PlaylistCommand>::new()));
        let profiles = Arc::new(Mutex::new(Vec::<ProfileCommand>::new()));

        let switched_clone = Arc::clone(&switched);
        let playlists_clone = Arc::clone(&playlists);
        let profiles_clone = Arc::clone(&profiles);
        spawn_unix_control_loop(
            listener,
            tx,
            || "status-payload\n".to_string(),
            |cmd| match cmd {
                ControlCommand::Mute => Ok(true),
                _ => Ok(false),
            },
            move |path, scene_only| {
                if path.to_string_lossy().contains("reject") {
                    return Err(anyhow!("rejected config"));
                }
                switched_clone.lock().unwrap().push((path.to_path_buf(), scene_only));
                Ok(())
            },
            move |cmd| {
                playlists_clone.lock().unwrap().push(cmd);
                Ok(())
            },
            move |cmd| {
                profiles_clone.lock().unwrap().push(cmd);
                Ok(())
            },
        );

        let endpoint = Endpoint::Path(sock_path.clone());

        assert_eq!(send_request_to_endpoint(&endpoint, b"status").unwrap(), "status-payload\n");
        assert_eq!(send_request_to_endpoint(&endpoint, b"pause").unwrap(), "OK\n");
        assert_eq!(rx.recv().unwrap(), ControlCommand::Pause);

        // Handled directly by command_handler without queueing to channel.
        assert_eq!(send_request_to_endpoint(&endpoint, b"mute").unwrap(), "OK\n");
        assert!(rx.try_recv().is_err());

        assert_eq!(
            send_request_to_endpoint(&endpoint, b"switch-config /tmp/my config.toml").unwrap(),
            "OK\n"
        );
        assert_eq!(
            send_request_to_endpoint(&endpoint, b"reload-scene-config /tmp/scene.toml").unwrap(),
            "OK\n"
        );
        assert_eq!(
            send_request_to_endpoint(&endpoint, b"switch-config /tmp/reject.toml").unwrap(),
            "ERR rejected config\n"
        );
        assert_eq!(
            send_request_to_endpoint(&endpoint, b"playlist output DP-1 play Chill Mix").unwrap(),
            "OK\n"
        );
        assert_eq!(
            send_request_to_endpoint(&endpoint, b"profile apply Night Mode").unwrap(),
            "OK\n"
        );

        // Unknown, invalid UTF-8, and oversized requests return ERR without killing the server.
        assert!(send_request_to_endpoint(&endpoint, b"nonsense")
            .unwrap()
            .starts_with("ERR"));
        assert!(send_request_to_endpoint(&endpoint, &[0xff, 0xfe])
            .unwrap()
            .starts_with("ERR invalid utf-8"));
        let oversized_exact = vec![b'a'; IPC_MAX_REQUEST_BYTES + 1];
        assert!(send_request_to_endpoint(&endpoint, &oversized_exact)
            .unwrap()
            .starts_with("ERR request too large"));
        // Even a much larger payload that triggers peer reset must not harm the server loop.
        let oversized_huge = vec![b'a'; IPC_MAX_REQUEST_BYTES + 4096];
        if let Ok(resp) = send_request_to_endpoint(&endpoint, &oversized_huge) {
            assert!(resp.starts_with("ERR request too large"));
        }

        // Server remains healthy after error responses.
        assert_eq!(send_request_to_endpoint(&endpoint, b"status").unwrap(), "status-payload\n");

        assert_eq!(
            *switched.lock().unwrap(),
            vec![
                (PathBuf::from("/tmp/my config.toml"), false),
                (PathBuf::from("/tmp/scene.toml"), true),
            ]
        );
        assert_eq!(
            *playlists.lock().unwrap(),
            vec![PlaylistCommand::Output {
                output: "DP-1".to_string(),
                action: OutputPlaylistAction::Play("Chill Mix".to_string()),
            }]
        );
        assert_eq!(
            *profiles.lock().unwrap(),
            vec![ProfileCommand::Apply("Night Mode".to_string())]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
