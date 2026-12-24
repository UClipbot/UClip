//! Discover local AI clients without running a login shell or changing UClip's environment.
use super::{AiError, AiProvider};
use std::{
    cell::LazyCell,
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ai::cli) enum Protocol {
    Acp,
    Legacy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ai::cli) struct Launch {
    pub(super) executable: PathBuf,
    pub(super) path: Option<OsString>,
    pub(in crate::ai::cli) protocol: Protocol,
}

pub(super) fn matches_adapter_name(file_name: &str, adapter: &str) -> bool {
    let base = match file_name.rsplit_once('.') {
        Some((stem, ext))
            if ["exe", "cmd", "bat"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e)) =>
        {
            stem
        }
        _ => file_name,
    };
    base.eq_ignore_ascii_case(adapter)
}

#[derive(Default)]
pub(super) struct Env {
    pub(super) path: Option<OsString>,
    pub(super) home: Option<PathBuf>,
    pub(super) npm_config_prefix: Option<OsString>,
    pub(super) npm_config_prefix_upper: Option<OsString>,
    pub(super) codex_install_dir: Option<OsString>,
    pub(super) codex_home: Option<OsString>,
    #[cfg(unix)]
    pub(super) nvm_bin: Option<OsString>,
    #[cfg(unix)]
    pub(super) nvm_dir: Option<OsString>,
    #[cfg(unix)]
    pub(super) homebrew_prefix: Option<OsString>,
    #[cfg(unix)]
    pub(super) system_dirs: Vec<PathBuf>,
    #[cfg(windows)]
    pub(super) data_local_dir: Option<PathBuf>,
    #[cfg(windows)]
    pub(super) data_dir: Option<PathBuf>,
    #[cfg(windows)]
    pub(super) program_files: Option<OsString>,
}

impl Env {
    fn system() -> Self {
        Self {
            path: env::var_os("PATH"),
            home: dirs::home_dir(),
            npm_config_prefix: env::var_os("npm_config_prefix"),
            npm_config_prefix_upper: env::var_os("NPM_CONFIG_PREFIX"),
            codex_install_dir: env::var_os("CODEX_INSTALL_DIR"),
            codex_home: env::var_os("CODEX_HOME"),
            #[cfg(unix)]
            nvm_bin: env::var_os("NVM_BIN"),
            #[cfg(unix)]
            nvm_dir: env::var_os("NVM_DIR"),
            #[cfg(unix)]
            homebrew_prefix: env::var_os("HOMEBREW_PREFIX"),
            #[cfg(unix)]
            system_dirs: vec![
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/home/linuxbrew/.linuxbrew/bin"),
                PathBuf::from("/usr/bin"),
            ],
            #[cfg(windows)]
            data_local_dir: dirs::data_local_dir(),
            #[cfg(windows)]
            data_dir: dirs::data_dir(),
            #[cfg(windows)]
            program_files: env::var_os("ProgramFiles"),
        }
    }

    fn dir(&self, raw: &Option<OsString>) -> Option<PathBuf> {
        let dir = Path::new(raw.as_ref()?);
        if dir.is_absolute() {
            return Some(dir.to_owned());
        }
        let home = self.home.as_deref().filter(|p| p.is_absolute())?;
        Some(home.join(dir.strip_prefix("~").ok()?))
    }

    fn codex_root(&self) -> Option<PathBuf> {
        self.dir(&self.codex_home).or_else(|| {
            self.home
                .as_deref()
                .filter(|h| h.is_absolute())
                .map(|h| h.join(".codex"))
        })
    }

    fn install_dirs(&self, provider: AiProvider) -> Vec<PathBuf> {
        let home = self.home.as_deref().filter(|p| p.is_absolute());
        let mut dirs = Vec::new();
        if provider == AiProvider::Codex {
            if let Some(install) = self.dir(&self.codex_install_dir) {
                dirs.extend([install.clone(), install.join("bin")]);
            }
            if let Some(root) = self.codex_root() {
                let current = root.join("packages/standalone/current");
                dirs.extend([current.join("bin"), current]);
            }
        }
        if let Some(home) = home {
            dirs.extend([home.join(".local/bin"), home.join(".npm-global/bin")]);
        }
        for prefix in [&self.npm_config_prefix, &self.npm_config_prefix_upper]
            .into_iter()
            .filter_map(|v| self.dir(v))
        {
            dirs.push(if cfg!(windows) {
                prefix
            } else {
                prefix.join("bin")
            });
        }
        #[cfg(unix)]
        {
            dirs.extend(self.dir(&self.nvm_bin));
            let custom = self.dir(&self.nvm_dir);
            let default = home
                .map(|h| h.join(".nvm"))
                .filter(|d| Some(d) != custom.as_ref());
            for root in custom.into_iter().chain(default) {
                dirs.push(root.join("current/bin"));
                dirs.extend(
                    nvm_version_dirs(&root.join("versions/node"))
                        .into_iter()
                        .map(|v| v.join("bin")),
                );
            }
            dirs.extend(self.dir(&self.homebrew_prefix).map(|p| p.join("bin")));
            dirs.extend(home.map(|h| h.join(".linuxbrew/bin")));
            dirs.extend_from_slice(&self.system_dirs);
        }
        #[cfg(windows)]
        {
            if let Some(local) = &self.data_local_dir {
                if provider == AiProvider::Codex {
                    dirs.push(local.join("Programs/OpenAI/Codex/bin"));
                }
                dirs.extend(
                    [
                        "agy/bin",
                        "codebuddy/bin",
                        "Microsoft/WinGet/Links",
                        "Programs/nodejs",
                    ]
                    .map(|p| local.join(p)),
                );
            }
            dirs.extend(self.data_dir.as_ref().map(|d| d.join("npm")));
            dirs.extend(self.dir(&self.program_files).map(|p| p.join("nodejs")));
        }
        dirs
    }
}

pub(in crate::ai::cli) fn resolve(provider: AiProvider, path: &str) -> Result<Launch, AiError> {
    resolve_with(provider, path, &Env::system())
}

pub(super) fn resolve_with(provider: AiProvider, path: &str, env: &Env) -> Result<Launch, AiError> {
    let (adapter, names): (Option<&str>, &[&str]) = match provider {
        AiProvider::Codex => (Some("codex-acp"), &["codex"]),
        AiProvider::ClaudeCode => (Some("claude-agent-acp"), &["claude"]),
        AiProvider::Antigravity => (None, &["agy"]),
        AiProvider::Workbuddy => (None, &["codebuddy", "cbc"]),
        _ => return Err(AiError::Config),
    };

    let paths: Vec<_> = env::split_paths(env.path.as_deref().unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .collect();
    // Avoid scanning installation directories when the preferred executable is on PATH.
    let installs = LazyCell::new(|| env.install_dirs(provider));
    let prepare = |exe: PathBuf, protocol| {
        if !exe.is_absolute() || !executable(&exe) {
            return None;
        }
        #[cfg(windows)]
        if provider == AiProvider::Codex && invalid_windows_image(&exe) {
            return None;
        }

        let node = if cfg!(windows) { "node.exe" } else { "node" };
        let mut path = None;
        if needs_node(&exe) {
            // Keep the npm symlink: its sibling node belongs to that installation.
            let has_node = |dir: &&Path| executable(&dir.join(node));
            let node_dir = exe
                .parent()
                .filter(has_node)
                .or_else(|| paths.iter().map(PathBuf::as_path).find(has_node))
                .or_else(|| installs.iter().map(PathBuf::as_path).find(has_node));
            if let Some(dir) = node_dir {
                let entries = std::iter::once(dir)
                    .chain(paths.iter().map(PathBuf::as_path).filter(|p| *p != dir));
                path = Some(env::join_paths(entries).ok()?);
            } else if cfg!(unix) {
                // Windows batch files may also run without Node.js.
                return None;
            }
        }
        Some(Launch {
            executable: exe,
            path,
            protocol,
        })
    };
    if !path.is_empty() {
        let exe = PathBuf::from(path);
        let name = exe.file_name().and_then(|s| s.to_str()).unwrap_or_default();
        let protocol = match adapter {
            Some(adapter) if !matches_adapter_name(name, adapter) => Protocol::Legacy,
            _ => Protocol::Acp,
        };
        return prepare(exe, protocol).ok_or(AiError::CliNotFound);
    }
    let extensions: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    let find = |dir: &Path, names: &[&str], protocol| {
        names.iter().find_map(|name| {
            extensions
                .iter()
                .find_map(|ext| prepare(dir.join(format!("{name}{ext}")), protocol))
        })
    };
    // Resolve the transport once, before preparing attachments or sending any data.
    let protocol = if let Some(adapter) = adapter {
        let candidate = |dir: &PathBuf| find(dir, &[adapter], Protocol::Acp);
        if let Some(launch) = paths
            .iter()
            .find_map(candidate)
            .or_else(|| installs.iter().find_map(candidate))
        {
            return Ok(launch);
        }
        Protocol::Legacy
    } else {
        Protocol::Acp
    };
    let candidate = |dir: &PathBuf| find(dir, names, protocol);
    if let Some(launch) = paths.iter().find_map(candidate) {
        return Ok(launch);
    }
    for dir in installs.iter() {
        if let Some(launch) = candidate(dir) {
            return Ok(launch);
        }
        if provider == AiProvider::Codex {
            if let Some(launch) = codex_vendor_dirs(dir).iter().find_map(candidate) {
                return Ok(launch);
            }
        }
    }
    // Codex Desktop can maintain its own CLI without installing a PATH launcher.
    // Prefer a working standalone or npm CLI over the desktop-managed version.
    #[cfg(windows)]
    if provider == AiProvider::Codex {
        if let Some(root) = env.codex_root() {
            let exe = root.join("packages/app-server-daemon/current/bin/codex.exe");
            return prepare(exe, protocol).ok_or(AiError::CliNotFound);
        }
    }
    Err(AiError::CliNotFound)
}

#[cfg(windows)]
fn invalid_windows_image(path: &Path) -> bool {
    use windows::{
        core::{HRESULT, HSTRING},
        Win32::{
            Foundation::{ERROR_BAD_EXE_FORMAT, ERROR_EXE_MACHINE_TYPE_MISMATCH},
            Storage::FileSystem::GetBinaryTypeW,
            System::WindowsProgramming::{SCS_32BIT_BINARY, SCS_64BIT_BINARY},
        },
    };
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return false;
    }
    // An interrupted npm install may leave an EXE with a valid header but missing
    // sections. Reject only definite format errors: app execution aliases may
    // be launchable even when Windows cannot inspect their contents.
    let name = HSTRING::from(path.as_os_str());
    let mut kind = 0;
    // SAFETY: name is NUL-terminated and kind is writable for the duration of the call.
    match unsafe { GetBinaryTypeW(&name, &mut kind) } {
        // Windows also reports success for short, malformed files classified as DOS.
        Ok(()) => !matches!(kind, SCS_32BIT_BINARY | SCS_64BIT_BINARY),
        Err(error) => {
            error.code() == HRESULT::from_win32(ERROR_BAD_EXE_FORMAT.0)
                || error.code() == HRESULT::from_win32(ERROR_EXE_MACHINE_TYPE_MISMATCH.0)
        }
    }
}

fn executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    meta.is_file()
}

#[cfg(any(unix, test))]
pub(super) fn parse_node_version(name: &str) -> Option<(u64, u64, u64)> {
    let mut parts = name.strip_prefix('v')?.split('.');
    let parse_part = |part: &str| -> Option<u64> {
        (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse().ok())
            .flatten()
    };
    let major = parse_part(parts.next()?)?;
    let minor = parse_part(parts.next()?)?;
    let patch = parse_part(parts.next()?)?;
    parts.next().is_none().then_some((major, minor, patch))
}

#[cfg(unix)]
fn nvm_version_dirs(versions_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(versions_dir) else {
        return Vec::new();
    };
    let mut versions: Vec<((u64, u64, u64), PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let version = parse_node_version(name.to_str()?)?;
            let path = entry.path();
            path.is_dir().then_some((version, path))
        })
        .collect();
    versions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    versions.into_iter().map(|(_, path)| path).collect()
}

pub(super) fn codex_vendor_target(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    match (os, arch) {
        ("linux", "x86_64") => Some(("codex-linux-x64", "x86_64-unknown-linux-musl")),
        ("linux", "aarch64") => Some(("codex-linux-arm64", "aarch64-unknown-linux-musl")),
        ("macos", "x86_64") => Some(("codex-darwin-x64", "x86_64-apple-darwin")),
        ("macos", "aarch64") => Some(("codex-darwin-arm64", "aarch64-apple-darwin")),
        ("windows", "x86_64") => Some(("codex-win32-x64", "x86_64-pc-windows-msvc")),
        ("windows", "aarch64") => Some(("codex-win32-arm64", "aarch64-pc-windows-msvc")),
        _ => None,
    }
}

// An npm install may retain the platform binary after its launcher link breaks.
fn codex_vendor_dirs(bin: &Path) -> Vec<PathBuf> {
    let Some((pkg, triple)) = codex_vendor_target(env::consts::OS, env::consts::ARCH) else {
        return Vec::new();
    };
    #[cfg(unix)]
    let modules = match bin.parent() {
        Some(prefix) if bin.ends_with("bin") => prefix.join("lib/node_modules"),
        _ => return Vec::new(),
    };
    #[cfg(windows)]
    let modules = bin.join("node_modules");
    let package = format!("@openai/{pkg}/vendor/{triple}/bin");
    let codex = modules.join("@openai/codex");
    vec![
        codex.join("node_modules").join(&package),
        modules.join(package),
        codex.join("vendor").join(triple).join("bin"),
    ]
}

#[cfg(windows)]
fn needs_node(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

#[cfg(any(unix, test))]
pub(super) fn needs_node_shebang(bytes: &[u8]) -> bool {
    let line = bytes.split(|&b| b == b'\n').next().unwrap_or_default();
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let Ok(text) = std::str::from_utf8(line) else {
        return false;
    };
    let Some(rest) = text.strip_prefix("#!") else {
        return false;
    };
    let mut parts = rest.split_ascii_whitespace();
    let Some(interp) = parts.next() else {
        return false;
    };
    if !interp.ends_with("/env") {
        return false;
    }
    for arg in parts {
        if arg == "--" || arg.starts_with('-') || arg.contains('=') {
            continue;
        }
        return arg == "node";
    }
    false
}

#[cfg(unix)]
fn needs_node(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 512];
    let Ok(n) = file.read(&mut buf) else {
        return false;
    };
    needs_node_shebang(&buf[..n])
}
