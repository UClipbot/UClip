mod discovery;
#[cfg(test)]
mod tests;

use super::{AiError, AiProvider, ModelOptions};
use std::{path::Path, process::Stdio};
use tokio::process::{Child, Command};

// CLI launchers (notably npm) can have long-lived children. Cancellation drops
// the request future, so teardown must not rely on a subsequent await.
pub(super) struct Process {
    pub(super) child: Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

#[cfg(unix)]
impl Drop for Process {
    fn drop(&mut self) {
        use rustix::process::{kill_process_group, Pid, Signal};
        if let Some(group) = self.child.id().and_then(|id| Pid::from_raw(id as i32)) {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

#[cfg(windows)]
fn job(child: &Child) -> Result<std::os::windows::io::OwnedHandle, AiError> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::Win32::{Foundation::HANDLE, System::JobObjects::*};
    let process = child.raw_handle().ok_or(AiError::CliFailed)?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the job handle is transferred to OwnedHandle exactly once. The
    // child owns the borrowed process handle for the duration of this call.
    unsafe {
        let handle = CreateJobObjectW(None, None).map_err(|_| AiError::CliFailed)?;
        let owned = OwnedHandle::from_raw_handle(handle.0);
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
        .map_err(|_| AiError::CliFailed)?;
        AssignProcessToJobObject(handle, HANDLE(process)).map_err(|_| AiError::CliFailed)?;
        Ok(owned)
    }
}

pub(super) fn spawn(
    provider: AiProvider,
    path: &str,
    options: &ModelOptions,
    cwd: &Path,
    image_count: usize,
) -> Result<Process, AiError> {
    spawn_launch(
        provider,
        discovery::resolve(provider, path)?,
        options,
        cwd,
        image_count,
    )
}

fn spawn_launch(
    provider: AiProvider,
    launch: discovery::Launch,
    options: &ModelOptions,
    cwd: &Path,
    image_count: usize,
) -> Result<Process, AiError> {
    let mut cmd = Command::new(&launch.executable);
    if let Some(path) = &launch.path {
        cmd.env("PATH", path);
    }
    cmd.current_dir(cwd)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    match provider {
        AiProvider::Codex => {
            cmd.args([
                "exec",
                "--json",
                "--ephemeral",
                "--skip-git-repo-check",
                "--sandbox",
                "read-only",
                "--ignore-user-config",
                "-c",
                "features.shell_tool=false",
                "-c",
                "features.unified_exec=false",
                "-c",
                "features.apps=false",
                "-c",
                "features.plugins=false",
                "-c",
                "features.hooks=false",
                "-c",
                "web_search=\"disabled\"",
            ]);
        }
        AiProvider::ClaudeCode => {
            cmd.arg("-p");
            if image_count > 0 {
                cmd.args([
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                ]);
            } else {
                cmd.args(["--output-format", "json"]);
            }
            cmd.args([
                "--tools",
                "",
                "--strict-mcp-config",
                "--setting-sources",
                "",
                "--settings",
                r#"{"disableAllHooks":true}"#,
                "--disable-slash-commands",
                "--no-session-persistence",
                "--max-turns",
                "1",
            ]);
        }
        AiProvider::Antigravity => {
            cmd.args([
                "acp",
                "--stdio",
                "--sandbox",
                "--include-default-customizations=false",
            ]);
        }
        AiProvider::Workbuddy => {
            cmd.args([
                "--acp",
                "--agent",
                "cli",
                "--tools",
                "",
                "--strict-mcp-config",
                "--permission-mode",
                "default",
                "--setting-sources",
                "user",
                "--settings",
                r#"{"disableAllHooks":true}"#,
            ])
            .env("CODEBUDDY_CODE_DISABLE_BACKGROUND_TASKS", "1");
        }
        _ => return Err(AiError::Config),
    }
    if matches!(provider, AiProvider::Codex | AiProvider::ClaudeCode) && !options.model.is_empty() {
        cmd.args(["--model", &options.model]);
    }
    if let Some(level) = &options.reasoning_effort {
        match provider {
            AiProvider::Codex => {
                cmd.arg("-c")
                    .arg(format!(r#"model_reasoning_effort="{level}""#));
            }
            AiProvider::ClaudeCode => {
                cmd.args(["--effort", level]);
            }
            _ => {} // ACP applies options after session/new.
        }
    }
    if provider == AiProvider::Codex {
        for index in 0..image_count {
            cmd.arg("--image").arg(format!("image-{index}.png"));
        }
        if image_count > 0 {
            cmd.arg("--");
        }
        cmd.arg("-");
    }
    let child = cmd.spawn().map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => AiError::CliNotFound,
        _ => AiError::CliFailed,
    })?;
    #[cfg(windows)]
    let guard = job(&child)?;
    Ok(Process {
        child,
        #[cfg(windows)]
        _job: guard,
    })
}
