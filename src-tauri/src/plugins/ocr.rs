//! Offline OCR is a built-in plugin with an explicit per-device image grant.
use super::{registry::OCR_PLUGIN_ID, worker, Error, Host};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use uclip_core::{ClipPayload, ClipVersion, CoreService};

pub(super) async fn extract(
    host: &Host,
    core: &CoreService,
    clip: ClipVersion,
    digest: &str,
    input: ClipPayload,
) -> Result<String, Error> {
    let granted = || host.allows_transform(OCR_PLUGIN_ID, digest, "recognize");
    if !granted() {
        return Err(Error::Disabled);
    }
    let ClipPayload::Image {
        width,
        height,
        rgba,
    } = input
    else {
        return Err(Error::Invalid);
    };
    let text = worker(move || {
        let png = uclip_runtime::clipboard_native::png(width, height, rgba)?;
        let mut file = tempfile::Builder::new()
            .suffix(".png")
            .tempfile()
            .map_err(|_| Error::Storage)?;
        file.write_all(&png).map_err(|_| Error::Storage)?;
        // Close the handle before invoking the OS, retaining automatic cleanup.
        let file = file.into_temp_path();
        recognize(&file)
    })
    .await?;
    // An image can be edited or a plugin disabled while the OS is recognizing text.
    if !granted() {
        return Err(Error::Disabled);
    }
    if crate::tools::sensitive(&text) {
        return Err(Error::Restricted);
    }
    core.store_ocr(clip, text.clone()).await?;
    Ok(text)
}

fn recognize(image: &Path) -> Result<String, Error> {
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut c = Command::new("tesseract");
        c.arg(image).arg("stdout").args(["-l", "chi_sim+eng"]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut c = Command::new("/usr/bin/osascript");
        c.args(["-l", "JavaScript", "-e", include_str!("vision.js")])
            .arg(image);
        c
    };
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("powershell.exe");
        c.creation_flags(0x08000000)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("ocr.ps1"),
            ])
            .env("UCLIP_OCR_IMAGE", image);
        c
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::OcrUnavailable)?;
    let mut stdout = child.stdout.take().ok_or(Error::Failed)?.take(1_048_577);
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        stdout.read_to_string(&mut s).map(|_| s)
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err(Error::OcrUnavailable),
            Ok(None) if start.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(40))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Failed);
            }
        }
    }
    let text = reader
        .join()
        .map_err(|_| Error::Failed)?
        .map_err(|_| Error::Invalid)?;
    if text.trim().is_empty() {
        return Err(Error::NoText);
    }
    if text.len() > 1_048_576 {
        return Err(Error::Limit);
    }
    Ok(text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{registry::Change, PluginError};

    #[tokio::test]
    async fn only_enabled_builtin_ocr_can_request_local_recognition() {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::open(Some(dir.path()));
        let core = CoreService::open(dir.path().join("db")).await.unwrap();
        let clip = ClipVersion {
            id: "missing".into(),
            expected_revision: "0".into(),
        };
        let run = |digest: String| {
            let version = clip.clone();
            let (host, core) = (&host, &core);
            async move {
                extract(
                    host,
                    core,
                    version,
                    &digest,
                    ClipPayload::Text("plain".into()),
                )
                .await
            }
        };
        let id = OCR_PLUGIN_ID;
        let forged = host.install_forged_same_id_for_test(id, "app.uclip.image");
        assert_eq!(run(forged.clone()).await, Err(PluginError::Disabled));
        host.change_for_test(id, &forged, Change::Uninstall)
            .unwrap();
        let digest = host.install_bundled_for_test(id);
        assert_eq!(run(digest.clone()).await, Err(PluginError::Invalid));
        host.change_for_test(id, &digest, Change::Disable).unwrap();
        assert_eq!(run(digest.clone()).await, Err(PluginError::Disabled));
        host.change_for_test(id, &digest, Change::Uninstall)
            .unwrap();
        assert_eq!(run(digest).await, Err(PluginError::Disabled));
        core.shutdown().await.unwrap();
    }
}
