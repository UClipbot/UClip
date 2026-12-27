//! Scripts are proposed by the planner. The desktop owns consent and the exact input snapshot.
use super::{cli::process, AiError};
use serde::{Deserialize, Serialize};
use std::{
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::oneshot,
};

const MAX_CODE: usize = 16 * 1024;
const MAX_OUTPUT: usize = 64 * 1024;
const JS_TIME: Duration = Duration::from_secs(2);
const HOST_TIME: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScriptLanguage {
    JavaScript,
    Python,
    Shell,
}

impl ScriptLanguage {
    pub fn interpreter(self) -> &'static str {
        match self {
            Self::JavaScript => "QuickJS",
            Self::Python if cfg!(windows) => "python.exe",
            Self::Python => "python3",
            Self::Shell if cfg!(windows) => "Windows PowerShell",
            Self::Shell => "/bin/sh",
        }
    }
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    pub language: ScriptLanguage,
    pub purpose: String,
    pub code: String,
    #[serde(skip)]
    input: ScriptInput,
}

#[derive(Default, Debug, PartialEq, Serialize)]
struct ScriptInput {
    prompt: String,
    texts: Vec<String>,
}

impl Script {
    pub(super) fn validate(mut self) -> Result<Self, AiError> {
        // The review dialog must show the same lines the interpreter will read.
        self.code = self.code.replace("\r\n", "\n");
        self.purpose = self.purpose.trim().to_owned();
        if self.purpose.is_empty()
            || self.purpose.len() > 512
            || self.purpose.chars().any(char::is_control)
            || self.code.trim().is_empty()
            || self.code.len() > MAX_CODE
            || self.code.chars().chain(self.purpose.chars()).any(|c| {
                (c.is_control() && !matches!(c, '\n' | '\t'))
                    || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
            })
        {
            return Err(AiError::Response);
        }
        Ok(self)
    }

    pub(super) fn bind_input(&mut self, prompt: String, texts: Vec<String>) {
        self.input = ScriptInput { prompt, texts };
    }

    pub async fn run(self) -> Result<String, AiError> {
        let input = serde_json::to_vec(&self.input).map_err(|_| AiError::ScriptFailed)?;
        let output = match self.language {
            ScriptLanguage::JavaScript => run_js(self.code, input, JS_TIME).await?,
            language => tokio::time::timeout(HOST_TIME, run_host(language, self.code, input))
                .await
                .map_err(|_| AiError::ScriptTimeout)??,
        };
        if output.len() > MAX_OUTPUT || output.trim().is_empty() || output.contains('\0') {
            return Err(AiError::ScriptFailed);
        }
        Ok(output)
    }
}

async fn run_js(code: String, input: Vec<u8>, limit: Duration) -> Result<String, AiError> {
    // Dropping this future closes the receiver and interrupts the worker even on cancellation.
    let (tx, rx) = oneshot::channel::<()>();
    let deadline = Instant::now() + limit;
    let worker = tokio::task::spawn_blocking(move || {
        let runtime = rquickjs::Runtime::new().map_err(|_| AiError::ScriptFailed)?;
        runtime.set_memory_limit(16 * 1024 * 1024);
        runtime.set_max_stack_size(256 * 1024);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            tx.is_closed() || Instant::now() >= deadline
        })));
        // No module loader, host functions, browser globals or Node bindings.
        let context = rquickjs::Context::full(&runtime).map_err(|_| AiError::ScriptFailed)?;
        let result = context.with(|ctx| -> rquickjs::Result<String> {
            ctx.globals().set("input", ctx.json_parse(input)?)?;
            ctx.eval(format!("(() => {{\"use strict\";\n{code}\n}})()"))
        });
        if Instant::now() >= deadline {
            return Err(AiError::ScriptTimeout);
        }
        result.map_err(|_| AiError::ScriptFailed)
    });
    let result = tokio::time::timeout(limit, worker)
        .await
        .map_err(|_| AiError::ScriptTimeout)?;
    drop(rx);
    result.map_err(|_| AiError::ScriptFailed)?
}

async fn run_host(
    language: ScriptLanguage,
    code: String,
    mut input: Vec<u8>,
) -> Result<String, AiError> {
    let work = tempfile::tempdir().map_err(|_| AiError::ScriptFailed)?;
    let (mut cmd, name) = match language {
        ScriptLanguage::Python => {
            let mut cmd = Command::new(language.interpreter());
            cmd.args(["-I", "-X", "utf8"]);
            (cmd, "script.py")
        }
        #[cfg(unix)]
        ScriptLanguage::Shell => (Command::new("/bin/sh"), "script.sh"),
        #[cfg(windows)]
        ScriptLanguage::Shell => {
            let root = std::env::var_os("SystemRoot").ok_or(AiError::ScriptUnavailable)?;
            let mut cmd = Command::new(
                std::path::Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
            );
            cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"]);
            (cmd, "script.ps1")
        }
        _ => return Err(AiError::ScriptUnavailable),
    };
    let path = work.path().join(name);
    #[cfg(windows)]
    let code = if language == ScriptLanguage::Shell {
        format!("\u{feff}{code}")
    } else {
        code
    };
    std::fs::write(&path, code).map_err(|_| AiError::ScriptFailed)?;
    cmd.arg(&path)
        .current_dir(work.path())
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // Host scripts run as the user, but do not inherit provider credentials or shell initializers.
    for key in ["PATH", "SystemRoot", "TEMP", "TMP", "LANG"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = process::start(cmd).map_err(|err| match err {
        AiError::CliNotFound => AiError::ScriptUnavailable,
        _ => AiError::ScriptFailed,
    })?;
    let mut stdin = child.child.stdin.take().ok_or(AiError::ScriptFailed)?;
    let stdout = child.child.stdout.take().ok_or(AiError::ScriptFailed)?;
    input.push(b'\n');
    let send = async move {
        match stdin.write_all(&input).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
            _ => Err(AiError::ScriptFailed),
        }
    };
    let read = async move {
        let mut bytes = Vec::new();
        stdout
            .take((MAX_OUTPUT + 1) as u64)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| AiError::ScriptFailed)?;
        if bytes.len() > MAX_OUTPUT {
            return Err(AiError::ScriptFailed);
        }
        String::from_utf8(bytes).map_err(|_| AiError::ScriptFailed)
    };
    let (_, text) = tokio::try_join!(send, read)?;
    if !child
        .child
        .wait()
        .await
        .map_err(|_| AiError::ScriptFailed)?
        .success()
    {
        return Err(AiError::ScriptFailed);
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(language: ScriptLanguage, code: &str) -> Script {
        Script {
            language,
            code: code.into(),
            purpose: "Sort lines".into(),
            input: ScriptInput {
                prompt: "count".into(),
                texts: vec!["b".into(), "a".into()],
            },
        }
    }

    #[tokio::test]
    async fn javascript_has_fresh_globals_and_only_data_inputs() {
        let first = script(
            ScriptLanguage::JavaScript,
            "globalThis.saved = 42; return input.prompt + ':' + input.texts.sort().join(',');",
        );
        assert_eq!(first.run().await.unwrap(), "count:a,b");
        let next = script(ScriptLanguage::JavaScript,
            "return [typeof saved,typeof fetch,typeof process,typeof require,typeof document,typeof std,typeof os].join(',');");
        assert_eq!(next.run().await.unwrap(), ["undefined"; 7].join(","));
        for code in [
            "throw new Error('hidden');",
            "return 'x'.repeat(65537);",
            "return 'x'.repeat(30*1024*1024);",
            "return '';",
        ] {
            assert_eq!(
                script(ScriptLanguage::JavaScript, code).run().await,
                Err(AiError::ScriptFailed)
            );
        }
        assert_eq!(
            run_js(
                "while(true) {}".into(),
                b"{}".to_vec(),
                Duration::from_millis(40)
            )
            .await,
            Err(AiError::ScriptTimeout)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn native_interpreters_read_json_and_bound_the_output() {
        assert_eq!(
            script(ScriptLanguage::Shell, "cat").run().await.unwrap(),
            "{\"prompt\":\"count\",\"texts\":[\"b\",\"a\"]}\n"
        );
        assert_eq!(
            script(ScriptLanguage::Shell, "echo partial; exit 2")
                .run()
                .await,
            Err(AiError::ScriptFailed)
        );
        assert_eq!(
            script(ScriptLanguage::Shell, "yes test").run().await,
            Err(AiError::ScriptFailed)
        );
        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_ok()
        {
            assert_eq!(
                script(
                    ScriptLanguage::Python,
                    "import json, sys\nprint(''.join(json.load(sys.stdin)['texts']))"
                )
                .run()
                .await
                .unwrap(),
                "ba\n"
            );
        }
    }
}
