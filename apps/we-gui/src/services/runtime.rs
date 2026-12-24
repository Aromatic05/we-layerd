use std::{
    ffi::OsStr,
    fs,
    io,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

pub(crate) type OwnedDaemonChild = Arc<Mutex<Option<Child>>>;

pub(crate) fn new_owned_child(child: Option<Child>) -> OwnedDaemonChild {
    Arc::new(Mutex::new(child))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DaemonApplyOutcome {
    Switched,
    Started,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReloadContext {
    Integrations,
    Profile,
    Playlist,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlaylistActionOutcome {
    pub action: String,
    pub multi_output: bool,
    pub daemon_stopped_playlist: bool,
}

#[cfg(windows)]
const LAYERD_EXECUTABLE: &str = "we-layerd.exe";
#[cfg(not(windows))]
const LAYERD_EXECUTABLE: &str = "we-layerd";
#[cfg(windows)]
const SYSTEM_BINARY_DIRS: [&str; 0] = [];
#[cfg(not(windows))]
const SYSTEM_BINARY_DIRS: [&str; 2] = ["/usr/bin", "/usr/local/bin"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DaemonStatus {
    NotRunning,
    EmptyResponse,
    Running(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DoctorSeverity {
    Ok,
    Warn,
    Err,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DoctorEntry {
    pub severity: DoctorSeverity,
    pub key: String,
    pub detail: String,
    pub raw: String,
}

pub fn layerd_is_available() -> bool {
    resolve_layerd_executable().is_some()
}

pub fn layerd_executable() -> Option<PathBuf> {
    resolve_layerd_executable()
}

pub fn try_switch(config_path: &Path) -> bool {
    try_switch_result(config_path).is_ok()
}

pub fn try_switch_result(config_path: &Path) -> Result<(), String> {
    let mut command = layerd_command().map_err(|error| error.to_string())?;
    command.arg("switch").arg("--config").arg(config_path);
    run_command_capture(&mut command)
}

pub fn reload_scene_settings_result(config_path: &Path) -> Result<(), String> {
    let mut command = layerd_command().map_err(|error| error.to_string())?;
    command.arg("reload-scenes").arg("--config").arg(config_path);
    run_command_capture(&mut command)
}

pub fn send_control(action: &str) -> bool {
    send_control_result(action).is_ok()
}

pub fn send_control_result(action: &str) -> Result<(), String> {
    let mut command = layerd_command().map_err(|error| error.to_string())?;
    command.arg("ctl").arg(action);
    run_command_capture(&mut command)
}

pub fn play_playlist(name: &str) -> bool {
    play_playlist_result(name).is_ok()
}

pub fn play_playlist_result(name: &str) -> Result<(), String> {
    let mut command = layerd_command().map_err(|error| error.to_string())?;
    command.arg("playlist").arg("play").arg(name);
    run_command_capture(&mut command)
}

pub fn send_playlist_action(action: &str) -> bool {
    send_playlist_action_result(action).is_ok()
}

pub fn send_playlist_action_result(action: &str) -> Result<(), String> {
    let mut command = layerd_command().map_err(|error| error.to_string())?;
    command.arg("playlist").arg(action);
    run_command_capture(&mut command)
}

pub fn send_output_playlist_action_result(output: &str, action: &str) -> Result<(), String> {
    let mut command = layerd_command().map_err(|error| error.to_string())?;
    command.arg("playlist").arg(action).arg("--output").arg(output);
    run_command_capture(&mut command)
}

pub fn start(config_path: &Path) -> std::io::Result<Child> {
    let mut command = layerd_command()?;
    command.arg("run").arg("--config").arg(config_path).stdin(Stdio::null());
    if let Some(log_file) = open_daemon_log_file() {
        command.stderr(Stdio::from(log_file));
    }
    // Run the daemon in its own process group so it outlives the GUI: a
    // Ctrl+C or hangup aimed at we-gui (e.g. from a terminal) must not stop
    // the wallpaper.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command.spawn()
}

pub fn restart(config_path: &Path, child: &mut Option<Child>) -> Result<Option<Child>, String> {
    if child.is_none() {
        match super::autostart::restart_if_active() {
            Ok(true) => return Ok(None),
            Ok(false) => {}
            Err(error) => {
                eprintln!("systemd ownership probe failed; using direct daemon fallback: {error}")
            }
        }
    }

    let _ = stop(child);

    for _ in 0..40 {
        if !daemon_is_running() {
            return start(config_path).map(Some).map_err(|error| error.to_string());
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    Err("timed out waiting for the previous daemon to stop".to_string())
}

pub fn fetch_status_sync() -> Result<DaemonStatus, String> {
    let output = layerd_command()
        .map_err(|error| error.to_string())?
        .arg("ctl")
        .arg("status")
        .output()
        .map_err(|error| error.to_string())?;

    Ok(classify_daemon_status(output.status.success(), &output.stdout))
}

pub async fn fetch_status() -> Result<DaemonStatus, String> {
    tokio::task::spawn_blocking(fetch_status_sync)
        .await
        .map_err(|error| error.to_string())?
}

pub async fn send_control_async(action: &'static str) -> Result<(), String> {
    tokio::task::spawn_blocking(move || send_control_result(action))
        .await
        .map_err(|error| error.to_string())?
}

pub async fn stop_async(child: OwnedDaemonChild) -> bool {
    tokio::task::spawn_blocking(move || {
        let mut guard = child.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        stop(&mut guard)
    })
    .await
    .unwrap_or(false)
}

pub async fn reload_scene_settings_async(config_path: PathBuf) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        if !daemon_is_running() {
            return Ok(false);
        }
        reload_scene_settings_result(&config_path)?;
        Ok(true)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn daemon_status_supports_multi_output(status: &str) -> bool {
    let mut in_section = false;
    for raw_line in status.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_section = line == "[orchestrator]";
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            if key.trim() == "multi_output" {
                return value.trim().trim_matches('"') == "true";
            }
        }
    }
    false
}

pub async fn reload_running_config_async(
    config_path: PathBuf,
    child: OwnedDaemonChild,
    multi_output: bool,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        if !daemon_is_running() {
            return Ok(());
        }
        if !multi_output {
            return try_switch_result(&config_path);
        }
        let mut guard = child.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let forced_renderer_library =
            std::env::var_os(we_core::install_layout::RENDERER_LIBRARY_OVERRIDE_ENV).is_some();
        let must_restart_unowned = forced_renderer_library && guard.is_none();
        let supports_multi_output = match fetch_status_sync()? {
            DaemonStatus::Running(status) => daemon_status_supports_multi_output(&status),
            DaemonStatus::NotRunning => return Ok(()),
            DaemonStatus::EmptyResponse => false,
        };
        if supports_multi_output && !must_restart_unowned && try_switch(&config_path) {
            return Ok(());
        }
        *guard = restart(&config_path, &mut guard)?;
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

pub async fn apply_playback_async(
    config_path: PathBuf,
    child: OwnedDaemonChild,
    resume_if_paused: bool,
    stop_single_playlist: bool,
    multi_output: bool,
    restart_requested: bool,
) -> Result<DaemonApplyOutcome, String> {
    tokio::task::spawn_blocking(move || {
        if resume_if_paused {
            let _ = send_control("resume");
        }
        if stop_single_playlist {
            let _ = send_playlist_action("stop");
        }

        let mut guard = child.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Err(error) = reap(&mut guard) {
            eprintln!("failed to query daemon child status: {error}");
        }

        if multi_output {
            if daemon_is_running() {
                let forced_renderer_library =
                    std::env::var_os(we_core::install_layout::RENDERER_LIBRARY_OVERRIDE_ENV)
                        .is_some();
                let must_restart_unowned = forced_renderer_library && guard.is_none();
                let supports_multi_output = match fetch_status_sync() {
                    Ok(DaemonStatus::Running(status)) => {
                        daemon_status_supports_multi_output(&status)
                    }
                    _ => false,
                };
                if supports_multi_output && !must_restart_unowned && try_switch(&config_path) {
                    return Ok(DaemonApplyOutcome::Switched);
                }
                *guard = restart(&config_path, &mut guard)?;
                return Ok(DaemonApplyOutcome::Started);
            }
            let spawned = start(&config_path).map_err(|error| error.to_string())?;
            *guard = Some(spawned);
            return Ok(DaemonApplyOutcome::Started);
        }

        let forced_renderer_library =
            std::env::var_os(we_core::install_layout::RENDERER_LIBRARY_OVERRIDE_ENV).is_some();
        let must_restart = restart_requested || (forced_renderer_library && guard.is_none());
        if !must_restart && try_switch(&config_path) {
            return Ok(DaemonApplyOutcome::Switched);
        }
        let spawned = if must_restart {
            restart(&config_path, &mut guard)?
        } else {
            Some(start(&config_path).map_err(|error| error.to_string())?)
        };
        *guard = spawned;
        Ok(DaemonApplyOutcome::Started)
    })
    .await
    .map_err(|error| error.to_string())?
}

pub async fn play_playlist_async(
    config_path: PathBuf,
    child: OwnedDaemonChild,
    playlist_name: String,
    multi_output: bool,
) -> Result<DaemonApplyOutcome, String> {
    if multi_output {
        return apply_playback_async(config_path, child, false, false, true, false).await;
    }
    tokio::task::spawn_blocking(move || {
        let mut guard = child.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Err(error) = reap(&mut guard) {
            eprintln!("failed to query daemon child status: {error}");
        }
        if daemon_is_running() {
            if try_switch(&config_path) && play_playlist(&playlist_name) {
                return Ok(DaemonApplyOutcome::Switched);
            }
            *guard = restart(&config_path, &mut guard)?;
            return Ok(DaemonApplyOutcome::Started);
        }
        let spawned = start(&config_path).map_err(|error| error.to_string())?;
        *guard = Some(spawned);
        Ok(DaemonApplyOutcome::Started)
    })
    .await
    .map_err(|error| error.to_string())?
}

pub async fn playlist_action_async(
    action: String,
    targets: Option<Vec<String>>,
) -> Result<PlaylistActionOutcome, String> {
    tokio::task::spawn_blocking(move || {
        if let Some(outputs) = targets {
            let mut failed = Vec::new();
            for output in &outputs {
                if let Err(error) = send_output_playlist_action_result(output, &action) {
                    failed.push(format!("{output}: {error}"));
                }
            }
            if !failed.is_empty() {
                return Err(format!("failed to send playlist {action} to {}", failed.join(", ")));
            }
            return Ok(PlaylistActionOutcome {
                action,
                multi_output: true,
                daemon_stopped_playlist: true,
            });
        }

        if action == "stop" {
            let daemon_stopped_playlist = send_playlist_action(&action);
            let daemon_running = !daemon_stopped_playlist && daemon_is_running();
            if !daemon_stopped_playlist && daemon_running {
                return Err(
                    "the daemon is still running and did not accept the playlist stop command"
                        .to_string(),
                );
            }
            return Ok(PlaylistActionOutcome {
                action,
                multi_output: false,
                daemon_stopped_playlist,
            });
        }

        send_playlist_action_result(&action)
            .map_err(|error| format!("failed to send playlist {action} command: {error}"))?;
        Ok(PlaylistActionOutcome { action, multi_output: false, daemon_stopped_playlist: false })
    })
    .await
    .map_err(|error| error.to_string())?
}

pub async fn run_doctor(config_path: PathBuf) -> Result<Vec<DoctorEntry>, String> {
    tokio::task::spawn_blocking(move || run_doctor_sync(&config_path))
        .await
        .map_err(|error| error.to_string())?
}

fn run_doctor_sync(config_path: &Path) -> Result<Vec<DoctorEntry>, String> {
    let mut command = layerd_command().map_err(|error| error.to_string())?;
    command.arg("doctor");
    // On first run the config is not saved yet; doctor then checks the built-in defaults.
    if config_path.is_file() {
        command.arg("--config").arg(config_path);
    }
    let output = command.output().map_err(|error| error.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let entries = parse_doctor_output(&stdout);
    if !entries.is_empty() {
        return Ok(entries);
    }
    if !output.status.success() {
        return Err(summarize_output(&output.stderr, &output.stdout, output.status));
    }
    let fallback = stderr.trim();
    if !fallback.is_empty() {
        return Ok(parse_doctor_output(fallback));
    }
    Err("we-layerd doctor returned no output".to_string())
}

pub(crate) fn parse_doctor_output(raw: &str) -> Vec<DoctorEntry> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (severity, rest) = if let Some(rest) = line.strip_prefix("OK ") {
                (DoctorSeverity::Ok, rest)
            } else if let Some(rest) = line.strip_prefix("WARN ") {
                (DoctorSeverity::Warn, rest)
            } else if let Some(rest) = line.strip_prefix("ERR ") {
                (DoctorSeverity::Err, rest)
            } else {
                (DoctorSeverity::Info, line)
            };
            let (key, detail) = match rest.split_once(" = ") {
                Some((key, detail)) => (key.trim().to_string(), detail.trim().to_string()),
                None => (String::new(), rest.trim().to_string()),
            };
            DoctorEntry { severity, key, detail, raw: line.to_string() }
        })
        .collect()
}

pub(crate) fn build_diagnostic_report(
    doctor: &[DoctorEntry],
    doctor_error: Option<&str>,
    runtime_status_text: &str,
    recent_log: Option<&str>,
) -> String {
    let mut sections = Vec::new();
    sections.push(format!("=== we-gui {} diagnostics ===", env!("CARGO_PKG_VERSION")));
    if !doctor.is_empty() {
        let lines = doctor.iter().map(|entry| entry.raw.as_str()).collect::<Vec<_>>().join("\n");
        sections.push(format!("[doctor]\n{lines}"));
    } else if let Some(error) = doctor_error {
        sections.push(format!("[doctor]\nERROR: {error}"));
    } else {
        sections.push("[doctor]\n(not run)".to_string());
    }
    sections.push(format!("[runtime_status]\n{runtime_status_text}"));
    if let Some(log) = recent_log {
        sections.push(format!("[daemon_log_tail]\n{log}"));
    }
    sections.join("\n\n")
}

pub fn daemon_log_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(local_app_data) =
            std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())
        {
            return Some(PathBuf::from(local_app_data).join("we-layerd").join("we-layerd.log"));
        }
    }
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(state_home).join("we-layerd").join("we-layerd.log"));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".local").join("state").join("we-layerd").join("we-layerd.log"))
}

fn open_daemon_log_file() -> Option<fs::File> {
    let path = daemon_log_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).ok()?;
    }
    fs::OpenOptions::new().create(true).write(true).truncate(true).open(path).ok()
}

pub fn read_recent_daemon_log(max_lines: usize) -> Option<String> {
    let path = daemon_log_path()?;
    read_recent_daemon_log_from(&path, max_lines)
}

fn read_recent_daemon_log_from(path: &Path, max_lines: usize) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    let lines: Vec<&str> =
        content.lines().map(str::trim_end).filter(|line| !line.trim().is_empty()).collect();
    if lines.is_empty() {
        return None;
    }
    let start = lines.len().saturating_sub(max_lines.max(1));
    Some(lines[start..].join("\n"))
}

pub fn inspect_exited_child(child: &mut Option<Child>) -> Option<String> {
    let process = child.as_mut()?;
    let status = match process.try_wait() {
        Ok(Some(status)) => status,
        Ok(None) => return None,
        Err(error) => return Some(format!("failed to check daemon process status: {error}")),
    };
    *child = None;
    if status.success() {
        return None;
    }
    let tail = read_recent_daemon_log(4);
    Some(match tail {
        Some(log) => format!("daemon exited immediately ({status}): {log}"),
        None => format!("daemon exited immediately ({status})"),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputGeometry {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

pub(crate) fn inspect_exited_child_shared(child: &OwnedDaemonChild) -> Option<String> {
    let Ok(mut guard) = child.try_lock() else {
        return None;
    };
    inspect_exited_child(&mut guard)
}

/// Output names with their rotated on-screen sizes (`we-layerd outputs --geometry`).
/// Older daemons without the flag simply yield an error, which hides the warning.
pub async fn fetch_output_geometry() -> Result<Vec<OutputGeometry>, String> {
    tokio::task::spawn_blocking(|| {
        let output = layerd_command()
            .map_err(|error| error.to_string())?
            .arg("outputs")
            .arg("--geometry")
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        parse_output_geometry(&output.stdout)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn parse_output_geometry(json: &[u8]) -> Result<Vec<OutputGeometry>, String> {
    let value: serde_json::Value =
        serde_json::from_slice(json).map_err(|error| error.to_string())?;
    let entries = value.as_array().ok_or("output geometry is not a JSON array")?;
    Ok(entries
        .iter()
        .filter_map(|entry| {
            Some(OutputGeometry {
                name: entry.get("name")?.as_str()?.to_string(),
                width: u32::try_from(entry.get("width")?.as_u64()?).ok()?,
                height: u32::try_from(entry.get("height")?.as_u64()?).ok()?,
            })
        })
        .collect())
}

pub async fn fetch_outputs() -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(|| {
        let output = layerd_command()
            .map_err(|error| error.to_string())?
            .arg("outputs")
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

pub fn reap(child: &mut Option<Child>) -> Result<(), String> {
    let Some(process) = child.as_mut() else {
        return Ok(());
    };

    match process.try_wait() {
        Ok(Some(_)) => {
            *child = None;
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

pub fn stop(child: &mut Option<Child>) -> bool {
    let mut stopped = send_control("stop");
    if let Some(mut child) = child.take() {
        for _ in 0..3 {
            if child.try_wait().map_or(true, |status| status.is_some()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
        stopped = true;
    }
    stopped || !daemon_is_running()
}

pub fn daemon_is_running() -> bool {
    layerd_command()
        .ok()
        .and_then(|mut command| command.arg("ctl").arg("status").output().ok())
        .is_some_and(|output| output.status.success())
}

fn layerd_command() -> io::Result<Command> {
    #[allow(unused_mut)]
    let mut cmd = resolve_layerd_executable().map(Command::new).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "we-layerd was not found next to we-gui, in PATH, or standard install directories",
        )
    })?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(cmd)
}

fn resolve_layerd_executable() -> Option<PathBuf> {
    if let Some(sibling) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(LAYERD_EXECUTABLE)))
        .filter(|candidate| is_executable_file(candidate))
    {
        return Some(sibling);
    }
    let path = std::env::var_os("PATH");
    let home = std::env::var_os("HOME");
    let system_dirs = SYSTEM_BINARY_DIRS.map(Path::new);
    if let Some(found) =
        resolve_executable_from(LAYERD_EXECUTABLE, path.as_deref(), home.as_deref(), &system_dirs)
    {
        return Some(found);
    }
    #[cfg(windows)]
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        let candidate = PathBuf::from(local_app_data).join("we-layerd").join(LAYERD_EXECUTABLE);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn resolve_executable_from(
    name: &str,
    path: Option<&OsStr>,
    home: Option<&OsStr>,
    system_dirs: &[&Path],
) -> Option<PathBuf> {
    executable_candidates(name, path, home, system_dirs)
        .into_iter()
        .find(|candidate| is_executable_file(candidate))
}

fn executable_candidates(
    name: &str,
    path: Option<&OsStr>,
    home: Option<&OsStr>,
    system_dirs: &[&Path],
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = path {
        for directory in std::env::split_paths(path) {
            push_unique(&mut candidates, directory.join(name));
        }
    }
    if let Some(home) = home {
        push_unique(&mut candidates, PathBuf::from(home).join(".local/bin").join(name));
    }
    for directory in system_dirs {
        push_unique(&mut candidates, directory.join(name));
    }
    candidates
}

fn push_unique(candidates: &mut Vec<PathBuf>, candidate: PathBuf) {
    if !candidates.contains(&candidate) {
        candidates.push(candidate);
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }

    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(all(test, unix))]
fn command_succeeds_quietly(command: &mut Command) -> bool {
    run_command_capture(command).is_ok()
}

fn run_command_capture(command: &mut Command) -> Result<(), String> {
    let output = command.output().map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    Err(summarize_output(&output.stderr, &output.stdout, output.status))
}

fn summarize_output(stderr: &[u8], stdout: &[u8], status: ExitStatus) -> String {
    let pick_last_line = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_string)
    };
    pick_last_line(stderr)
        .or_else(|| pick_last_line(stdout))
        .unwrap_or_else(|| format!("command exited with {status}"))
}

fn classify_daemon_status(succeeded: bool, stdout: &[u8]) -> DaemonStatus {
    if !succeeded {
        return DaemonStatus::NotRunning;
    }

    let text = String::from_utf8_lossy(stdout).trim().to_string();
    if text.is_empty() {
        DaemonStatus::EmptyResponse
    } else {
        DaemonStatus::Running(text)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn output_geometry_json_is_parsed() {
        let parsed = super::parse_output_geometry(
            br#"[{"name":"DP-3","width":2560,"height":1440},{"name":"HDMI-1","width":1080,"height":1920}]"#,
        )
        .unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[1].name, "HDMI-1");
        assert_eq!((parsed[1].width, parsed[1].height), (1080, 1920));
        assert!(super::parse_output_geometry(b"{}").is_err());
    }

    #[cfg(unix)]
    use std::{
        os::unix::fs::PermissionsExt,
        process::Command,
        time::{SystemTime, UNIX_EPOCH},
    };
    use std::{
        ffi::OsStr,
        fs,
        path::Path,
    };

    #[cfg(unix)]
    use super::{command_succeeds_quietly, resolve_executable_from};
    use super::{
        classify_daemon_status, executable_candidates, DaemonStatus,
    };

    #[cfg(unix)]
    const QUIET_CHILD_ENV: &str = "WE_GUI_TEST_QUIET_CONTROL_CHILD";
    #[cfg(unix)]
    const NOISY_CHILD_OUTPUT: &str = "we-gui-control-probe-noise";

    #[test]
    fn failed_status_query_means_daemon_is_not_running() {
        assert_eq!(classify_daemon_status(false, b"ignored error"), DaemonStatus::NotRunning);
    }

    #[test]
    fn successful_status_query_preserves_runtime_snapshot() {
        assert_eq!(
            classify_daemon_status(true, b" phase=running\n"),
            DaemonStatus::Running("phase=running".to_string())
        );
        assert_eq!(classify_daemon_status(true, b"\n"), DaemonStatus::EmptyResponse);
    }

    #[test]
    fn executable_candidates_use_path_before_standard_fallbacks() {
        let path_env =
            std::env::join_paths([Path::new("/custom/bin"), Path::new("/second/bin")]).unwrap();
        let candidates = executable_candidates(
            "we-layerd",
            Some(path_env.as_os_str()),
            Some(OsStr::new("/home/tester")),
            &[Path::new("/usr/bin"), Path::new("/usr/local/bin")],
        );

        assert_eq!(
            candidates,
            [
                Path::new("/custom/bin").join("we-layerd"),
                Path::new("/second/bin").join("we-layerd"),
                Path::new("/home/tester").join(".local/bin").join("we-layerd"),
                Path::new("/usr/bin").join("we-layerd"),
                Path::new("/usr/local/bin").join("we-layerd"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn executable_resolution_falls_back_to_home_local_bin() {
        let suffix = SystemTime::now().duration_since(UNIX_EPOCH).expect("system clock").as_nanos();
        let root = std::env::temp_dir().join(format!("we-gui-layerd-resolution-{suffix}"));
        let path_dir = root.join("path-bin");
        let home = root.join("home");
        let local_bin = home.join(".local/bin");
        fs::create_dir_all(&path_dir).expect("create PATH directory");
        fs::create_dir_all(&local_bin).expect("create local bin directory");

        let non_executable = path_dir.join("we-layerd");
        fs::write(&non_executable, "not executable").expect("write PATH candidate");
        let fallback = local_bin.join("we-layerd");
        fs::write(&fallback, "#!/bin/sh\n").expect("write fallback executable");
        let mut permissions = fs::metadata(&fallback).expect("fallback metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&fallback, permissions).expect("make fallback executable");

        let resolved = resolve_executable_from(
            "we-layerd",
            Some(path_dir.as_os_str()),
            Some(home.as_os_str()),
            &[],
        );

        assert_eq!(resolved, Some(fallback));
        fs::remove_dir_all(root).expect("remove resolution fixture");
    }

    #[cfg(unix)]
    #[test]
    fn quiet_control_command_does_not_forward_child_stderr() {
        let output = Command::new(std::env::current_exe().expect("current test executable"))
            .arg("quiet_control_command_child")
            .arg("--nocapture")
            .env(QUIET_CHILD_ENV, "1")
            .output()
            .expect("run child test process");

        assert!(output.status.success());
        assert!(!String::from_utf8_lossy(&output.stdout).contains(NOISY_CHILD_OUTPUT));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(NOISY_CHILD_OUTPUT));
    }

    #[cfg(unix)]
    #[test]
    fn quiet_control_command_child() {
        if std::env::var_os(QUIET_CHILD_ENV).is_none() {
            return;
        }

        let succeeded = command_succeeds_quietly(
            Command::new("sh").arg("-c").arg(format!("printf {NOISY_CHILD_OUTPUT} >&2; exit 1")),
        );

        assert!(!succeeded);
    }

    #[cfg(unix)]
    #[test]
    fn run_command_capture_returns_stderr_without_leaking() {
        let err = super::run_command_capture(
            Command::new("/bin/sh")
                .arg("-c")
                .arg("printf 'first line\\nreal failure\\n' >&2; exit 1"),
        )
        .expect_err("failing command should return stderr");
        assert_eq!(err, "real failure");
    }

    #[test]
    fn read_recent_daemon_log_returns_last_non_empty_lines() {
        let root = std::env::temp_dir().join(format!("we-gui-log-test-{}", std::process::id()));
        fs::create_dir_all(&root).expect("create temp dir");
        let log = root.join("we-layerd.log");
        fs::write(&log, "line 1\n\nline 2\nline 3\nline 4\n").expect("write log");
        let tail = super::read_recent_daemon_log_from(&log, 2).expect("log tail");
        assert_eq!(tail, "line 3\nline 4");
        fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn parse_doctor_output_classifies_severities() {
        let parsed = super::parse_doctor_output(
            "OK backend = layer-shell\nWARN config = using built-in defaults\nERR renderer_library = not found\n",
        );
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].severity, super::DoctorSeverity::Ok);
        assert_eq!(parsed[0].key, "backend");
        assert_eq!(parsed[0].detail, "layer-shell");
        assert_eq!(parsed[1].severity, super::DoctorSeverity::Warn);
        assert_eq!(parsed[2].severity, super::DoctorSeverity::Err);
        assert_eq!(parsed[2].key, "renderer_library");
    }

    #[test]
    fn build_diagnostic_report_includes_all_sections() {
        let doctor = super::parse_doctor_output("OK backend = layer-shell\nERR wayland = missing");
        let report = super::build_diagnostic_report(
            &doctor,
            None,
            "phase = \"running\"",
            Some("ERROR egl init failed"),
        );
        assert!(report.contains("[doctor]"));
        assert!(report.contains("ERR wayland = missing"));
        assert!(report.contains("[runtime_status]\nphase = \"running\""));
        assert!(report.contains("[daemon_log_tail]\nERROR egl init failed"));
    }
}
