mod discovery;
#[cfg(test)]
mod tests;

use super::{AiError, AiProvider, ModelOptions};
pub(super) use discovery::{resolve, Launch, Protocol};
use std::{path::Path, process::Stdio};
use tokio::process::{Child, Command};

// CLI launchers (notably npm) can have long-lived children. Cancellation drops
// the request future, so teardown must not rely on a subsequent await.
pub(in crate::ai) struct Process {
    pub(in crate::ai) child: Child,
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

fn command(launch: &Launch, cwd: &Path) -> Command {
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
    cmd
}

pub(super) fn is_codex(launch: &Launch) -> bool {
    launch.protocol == Protocol::Legacy
        && launch
            .executable
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| discovery::matches_adapter_name(name, "codex"))
}

pub(super) fn start_server(launch: &Launch, cwd: &Path) -> Result<Process, AiError> {
    let mut cmd = command(launch, cwd);
    cmd.args(["app-server", "--listen", "stdio://"]);
    // app-server has no --ignore-user-config. Override the process-wide settings
    // before initialization. Per-thread MCP and model settings are handled separately.
    for option in [
        "model_provider=\"openai\"",
        "sandbox_mode=\"read-only\"",
        "approval_policy=\"never\"",
        "web_search=\"disabled\"",
        "history.persistence=\"none\"",
        "notify=[]",
        "project_doc_max_bytes=0",
        "features.shell_tool=false",
        "features.unified_exec=false",
        "features.apps=false",
        "features.plugins=false",
        "features.hooks=false",
        "features.view_image=false",
        "features.multi_agent=false",
        "features.multi_agent_v2=false",
        "features.goals=false",
        "features.image_generation=false",
        "features.memories=false",
        "features.code_mode=false",
        "features.skip_host_skill_discovery=true",
    ] {
        cmd.args(["-c", option]);
    }
    start(cmd)
}

pub(super) fn spawn(
    provider: AiProvider,
    launch: Launch,
    options: &ModelOptions,
    cwd: &Path,
    image_count: usize,
) -> Result<Process, AiError> {
    let mut cmd = command(&launch, cwd);
    match (provider, launch.protocol) {
        (AiProvider::Codex, Protocol::Legacy) => {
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
            if !options.model.is_empty() {
                cmd.args(["--model", &options.model]);
            }
            if let Some(level) = &options.reasoning_effort {
                cmd.arg("-c")
                    .arg(format!(r#"model_reasoning_effort="{level}""#));
            }
            for index in 0..image_count {
                cmd.arg("--image").arg(format!("image-{index}.png"));
            }
            if image_count > 0 {
                cmd.arg("--");
            }
            cmd.arg("-");
        }
        (AiProvider::ClaudeCode, Protocol::Legacy) => {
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
            if !options.model.is_empty() {
                cmd.args(["--model", &options.model]);
            }
            if let Some(level) = &options.reasoning_effort {
                cmd.args(["--effort", level]);
            }
        }
        (AiProvider::Codex, Protocol::Acp) => {
            // The adapter starts its own app server. Keep this session read-only.
            let config = serde_json::json!({
                "sandbox_mode": "read-only", "web_search": "disabled",
                "history": {"persistence":"none"}, "mcp_servers": {},
                "features": {
                    "shell_tool": false, "unified_exec": false, "apps": false,
                    "plugins": false, "hooks": false, "view_image": false,
                    "multi_agent": false, "goals": false, "image_generation": false
                }
            });
            cmd.env("INITIAL_AGENT_MODE", "read-only")
                .env("CODEX_CONFIG", config.to_string());
        }
        (AiProvider::ClaudeCode, Protocol::Acp) => {
            // Session options are sent with session/new.
        }
        (AiProvider::Antigravity, Protocol::Acp) => {
            cmd.args([
                "acp",
                "--stdio",
                "--sandbox",
                "--include-default-customizations=false",
            ]);
        }
        (AiProvider::Workbuddy, Protocol::Acp) => {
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
    start(cmd)
}

pub(in crate::ai) fn start(mut cmd: Command) -> Result<Process, AiError> {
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
