use std::{ffi::OsStr, path::Path};
use uclip_core::{
    AppError, CapabilityState as State, ErrorCode, PlatformCapability, PlatformReport,
};

pub fn open_directory(directory: &Path) -> Result<(), AppError> {
    if !directory.is_dir() {
        return Err(AppError::new(ErrorCode::Unavailable));
    }

    #[cfg(target_os = "linux")]
    {
        use gtk::gio::{prelude::FileExt, File};

        open_system_target(OsStr::new(File::for_path(directory).uri().as_str()))
    }
    #[cfg(not(target_os = "linux"))]
    open_system_target(directory.as_os_str())
}

pub fn open_system_target(target: &OsStr) -> Result<(), AppError> {
    #[cfg(target_os = "linux")]
    let opened = target.to_str().is_some_and(|uri| {
        use gtk::gio;

        gio::AppInfo::launch_default_for_uri(uri, None::<&gio::AppLaunchContext>).is_ok()
    });
    #[cfg(target_os = "macos")]
    let opened = std::process::Command::new("/usr/bin/open")
        .arg(target)
        .status()
        .is_ok_and(|status| status.success());
    #[cfg(target_os = "windows")]
    let opened = {
        use std::os::windows::ffi::OsStrExt;
        use windows::{
            core::{w, PCWSTR},
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        };

        let wide_target: Vec<u16> = target.encode_wide().chain([0]).collect();
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR::from_raw(wide_target.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        result.0 as isize > 32
    };

    opened
        .then_some(())
        .ok_or_else(|| AppError::new(ErrorCode::Unavailable))
}

/// Environment is a hint, never proof of the GDK backend, portal support or permissions.
pub fn report(capture_available: bool) -> PlatformReport {
    let session_hint = if cfg!(target_os = "linux") {
        let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
        session_hint(
            &session,
            std::env::var_os("WAYLAND_DISPLAY").is_some(),
            std::env::var_os("DISPLAY").is_some(),
        )
    } else {
        "native"
    };
    let wayland_hint = session_hint == "wayland";
    let capability = |id: &str, state, detail: &str| PlatformCapability {
        id: id.into(),
        state,
        detail: detail.into(),
    };
    PlatformReport {
        os: std::env::consts::OS.into(),
        session_hint: session_hint.into(),
        capabilities: vec![
            capability(
                "clipboard_capture",
                if !wayland_hint {
                    State::Unverified
                } else if capture_available {
                    State::Available
                } else {
                    State::Restricted
                },
                if wayland_hint {
                    "自动采集需要 ext-data-control 或 wlr-data-control。缺少协议时可在前台手动读取。"
                } else {
                    "支持文本、图片和文件引用。实时状态见采集设置。"
                },
            ),
            capability(
                "clipboard_write",
                State::Unverified,
                if wayland_hint {
                    "优先使用 data-control，缺少协议时由前台窗口通过 GTK 写回。"
                } else {
                    "系统写入成功后才报告成功。文件失效时整批拒绝。"
                },
            ),
            capability(
                "global_shortcut",
                State::Unverified,
                if wayland_hint {
                    "通过 GlobalShortcuts 门户申请，实际绑定以系统授权和桌面设置为准。"
                } else {
                    "默认 Ctrl/Cmd+Shift+V，可在桌面设置修改。冲突时保持原设置。"
                },
            ),
            capability(
                "paste_to_app",
                if cfg!(any(
                    target_os = "linux",
                    target_os = "windows",
                    target_os = "macos"
                )) {
                    State::Unverified
                } else {
                    State::NotImplemented
                },
                if wayland_hint {
                    "用 AT-SPI 向重新获得焦点的原输入框请求文本粘贴。无法确认时仅复制。"
                } else if cfg!(target_os = "macos") {
                    "在系统设置的「隐私与安全性 → 辅助功能」中允许 UClip，才能自动回粘到原应用。"
                } else {
                    "Windows 和 Linux X11 在验证原应用焦点后请求回粘。"
                },
            ),
            capability(
                "tray",
                State::Unverified,
                "托盘可打开应用菜单。Linux 根据桌面宿主选择自定义浮窗或原生菜单。",
            ),
            capability(
                "sync",
                State::Unverified,
                "同步设置显示局域网发现、WebDAV 和 SFTP 的当前状态。",
            ),
        ],
    }
}

fn session_hint(session: &str, has_wayland: bool, has_x11: bool) -> &'static str {
    match session {
        "wayland" => "wayland",
        "x11" => "x11",
        _ if has_wayland => "wayland",
        _ if has_x11 => "x11",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wayland_session_is_not_misreported_as_x11_when_xwayland_sets_display() {
        assert_eq!(session_hint("wayland", true, true), "wayland");
        assert_eq!(session_hint("", true, true), "wayland");
        assert_eq!(session_hint("x11", false, true), "x11");
        assert_eq!(session_hint("", false, false), "unknown");
    }
}
