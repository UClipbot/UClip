pub mod ai;
pub mod clipboard;
pub mod clipboard_native;
#[cfg(target_os = "linux")]
pub mod clipboard_source;
#[cfg(target_os = "linux")]
pub mod clipboard_wayland;
#[cfg(target_os = "linux")]
pub mod clipboard_x11;
pub mod paths;

/// Use the short local node name only. DNS suffixes are not clipboard metadata.
pub fn source_host() -> Option<String> {
    #[cfg(unix)]
    let name = rustix::system::uname().nodename().to_str().ok()?.to_owned();
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok()?;
    name.split('.')
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "(none)")
        .map(str::to_owned)
}
pub mod sync;
