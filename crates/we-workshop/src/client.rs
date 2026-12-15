use std::{
    env,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use anyhow::{anyhow, bail, Context, Result};
use we_core::steam::WALLPAPER_ENGINE_APP_ID;

use crate::protocol::{WorkshopRequest, WorkshopResponse};

#[cfg(target_os = "windows")]
pub const HELPER_BINARY_NAME: &str = "we-workshop-helper.exe";
#[cfg(not(target_os = "windows"))]
pub const HELPER_BINARY_NAME: &str = "we-workshop-helper";
pub const HELPER_BIN_ENV_VAR: &str = "WE_WORKSHOP_HELPER_BIN";

pub struct WorkshopClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl WorkshopClient {
    pub fn spawn() -> Result<Self> {
        let bin = resolve_helper_binary()
            .ok_or_else(|| anyhow!("could not locate {HELPER_BINARY_NAME} executable"))?;
        Self::spawn_from(&bin)
    }

    pub fn spawn_from(binary: &Path) -> Result<Self> {
        let mut cmd = Command::new(binary);
        cmd.env("SteamAppId", WALLPAPER_ENGINE_APP_ID.to_string())
            .env("SteamGameId", WALLPAPER_ENGINE_APP_ID.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn {}", binary.display()))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("helper stdin pipe unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("helper stdout pipe unavailable"))?;

        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    pub fn request(&mut self, req: &WorkshopRequest) -> Result<WorkshopResponse> {
        let line = serde_json::to_string(req)?;
        writeln!(self.stdin, "{line}").context("failed to write request to workshop helper")?;
        self.stdin.flush().context("failed to flush workshop helper stdin")?;

        let mut response_line = String::new();
        let bytes = self
            .stdout
            .read_line(&mut response_line)
            .context("failed to read response from workshop helper")?;
        if bytes == 0 {
            bail!("workshop helper exited before responding");
        }
        serde_json::from_str(response_line.trim())
            .context("failed to parse workshop helper response JSON")
    }

    pub fn shutdown(mut self) {
        let _ = self.request(&WorkshopRequest::Shutdown);
        let _ = self.child.wait();
    }
}

impl Drop for WorkshopClient {
    fn drop(&mut self) {
        let _ = writeln!(
            self.stdin,
            "{}",
            serde_json::to_string(&WorkshopRequest::Shutdown).unwrap_or_default()
        );
        let _ = self.stdin.flush();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn resolve_helper_binary() -> Option<PathBuf> {
    if let Some(override_bin) = env::var_os(HELPER_BIN_ENV_VAR) {
        let path = PathBuf::from(override_bin);
        if path.is_file() {
            return Some(path);
        }
    }

    if let Ok(current_exe) = env::current_exe() {
        if let Some(dir) = current_exe.parent() {
            let sibling = dir.join(HELPER_BINARY_NAME);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }

    if let Some(path_env) = env::var_os("PATH") {
        for dir in env::split_paths(&path_env) {
            let candidate = dir.join(HELPER_BINARY_NAME);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}
