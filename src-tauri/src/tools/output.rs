use super::*;
use crate::clipboard::ClipboardService;
use std::{io::Write, path::Path};

fn markdown(text: &str, html: Option<&str>) -> Result<String, AppError> {
    if let Some(html) = html {
        return htmd::convert(html).map_err(|_| invalid());
    }
    let columns = text.lines().next().unwrap_or_default().split('\t').count();
    if columns < 2 || !text.lines().all(|line| line.split('\t').count() == columns) {
        return Ok(text.to_owned());
    }
    let mut out = String::new();
    for (index, line) in text.lines().enumerate() {
        out.push('|');
        for cell in line.split('\t') {
            out.push(' ');
            out.push_str(&cell.trim().replace('|', "\\|"));
            out.push_str(" |");
        }
        out.push('\n');
        if index == 0 {
            out.push('|');
            out.push_str(&" --- |".repeat(columns));
            out.push('\n');
        }
    }
    Ok(out)
}

fn bytes(payload: ClipPayload) -> Result<(&'static str, Vec<u8>), AppError> {
    match payload {
        ClipPayload::Text(s) => Ok(("txt", s.into_bytes())),
        ClipPayload::Image {
            width,
            height,
            rgba,
        } => Ok((
            "png",
            uclip_runtime::clipboard_native::png(width, height, rgba)?,
        )),
        _ => Err(invalid()),
    }
}

fn stage(root: &Path, payload: ClipPayload) -> Result<(tempfile::TempDir, PathBuf), AppError> {
    let dir = root.join("exports");
    uclip_runtime::paths::prepare_directory(&dir)?;
    let temp = tempfile::Builder::new()
        .prefix("item-")
        .tempdir_in(dir)
        .map_err(|_| storage())?;
    let (ext, data) = bytes(payload)?;
    let file = temp.path().join(format!("UClip.{ext}"));
    fs::write(&file, data).map_err(|_| storage())?;
    Ok((temp, file))
}

pub(super) fn prune(root: &Path) {
    let Ok(files) = fs::read_dir(root.join("exports")) else {
        return;
    };
    for entry in files.flatten() {
        if entry.file_name().to_string_lossy().starts_with("item-")
            && entry.file_type().is_ok_and(|f| f.is_dir())
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|s| s.elapsed().ok())
                .is_some_and(|age| age > Duration::from_secs(86400))
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}
#[cfg(target_os = "linux")]
fn start_drag(
    owner: tauri::WebviewWindow,
    paths: Vec<PathBuf>,
    temp: Option<tempfile::TempDir>,
    png: Option<Vec<u8>>,
) -> Result<(), AppError> {
    use gtk::{gdk, prelude::*};
    use std::{cell::RefCell, rc::Rc};
    let window = owner.gtk_window().map_err(|_| unavailable())?;
    let uris = paths
        .iter()
        .map(|path| {
            url::Url::from_file_path(path)
                .map(|url| url.to_string())
                .map_err(|_| invalid())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let targets = gtk::TargetList::new(&[gtk::TargetEntry::new(
        "text/uri-list",
        gtk::TargetFlags::empty(),
        0,
    )]);
    if png.is_some() {
        targets.add(&gdk::Atom::intern("image/png"), 0, 1);
    }
    let directory = RefCell::new(temp);
    let get = window.connect_drag_data_get(move |_, _, data, info, _| {
        if info == 1 {
            if let Some(bytes) = &png {
                data.set(&data.target(), 8, bytes)
            }
        } else {
            let refs = uris.iter().map(String::as_str).collect::<Vec<_>>();
            if data.set_uris(&refs) {
                if let Some(temp) = directory.take() {
                    let _ = temp.keep();
                }
            }
        }
    });
    let handlers = Rc::new(RefCell::new(vec![get]));
    let end = handlers.clone();
    let finish = window.connect_drag_end(move |win, _| {
        for id in end.take() {
            win.disconnect(id)
        }
    });
    handlers.borrow_mut().push(finish);
    if let Some(context) =
        window.drag_begin_with_coordinates(&targets, gdk::DragAction::COPY, 1, None, -1, -1)
    {
        context.drag_set_icon_name("edit-copy", 0, 0);
    } else {
        for id in handlers.take() {
            window.disconnect(id)
        }
        return Err(unavailable());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn start_drag(
    owner: tauri::WebviewWindow,
    paths: Vec<PathBuf>,
    temp: Option<tempfile::TempDir>,
) -> Result<(), AppError> {
    let temp = Mutex::new(temp);
    drag::start_drag(
        &owner,
        drag::DragItem::Files(paths),
        drag::Image::Raw(include_bytes!("../../icons/32x32.png").to_vec()),
        move |result, _| {
            if let Ok(mut temp) = temp.lock() {
                if let Some(dir) = temp.take() {
                    if matches!(result, drag::DragResult::Dropped) {
                        let _ = dir.keep();
                    }
                }
            }
        },
        Default::default(),
    )
    .map_err(|_| unavailable())
}

fn drag(
    window: &tauri::WebviewWindow,
    paths: Vec<PathBuf>,
    temp: Option<tempfile::TempDir>,
) -> Result<(), AppError> {
    if paths.iter().any(|p| !p.is_absolute() || !p.exists()) {
        return Err(AppError::new(ErrorCode::MissingFile));
    }
    // Keep potentially large image I/O off the GTK event thread.
    #[cfg(target_os = "linux")]
    let png = if temp.is_some()
        && paths
            .first()
            .and_then(|p| p.extension())
            .is_some_and(|s| s == "png")
    {
        Some(fs::read(&paths[0]).map_err(|_| storage())?)
    } else {
        None
    };
    let owner = window.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    window
        .run_on_main_thread(move || {
            #[cfg(target_os = "linux")]
            let result = start_drag(owner, paths, temp, png);
            #[cfg(not(target_os = "linux"))]
            let result = start_drag(owner, paths, temp);
            let _ = tx.send(result);
        })
        .map_err(|_| unavailable())?;
    rx.recv().map_err(|_| unavailable())?
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn perform(
    window: &tauri::WebviewWindow,
    root: &Path,
    core: &CoreService,
    clipboard: &ClipboardService,
    clip: ClipVersion,
    action: &str,
    payload: ClipPayload,
) -> Result<Option<Value>, AppError> {
    let root = root.to_owned();
    let window = window.clone();
    match action {
        "dragText" | "plain" | "markdown" => {
            let ClipPayload::Text(text) = payload else {
                return Err(invalid());
            };
            let text = if action == "plain" {
                text
            } else {
                let rich = core.formats(clip.id.clone(), text.clone()).await?;
                if action == "dragText" {
                    return Ok(Some(
                        json!({"text":text,"html":rich.html,"rtf":rich.rtf.map(|r|String::from_utf8_lossy(&r).into_owned())}),
                    ));
                }
                tauri::async_runtime::spawn_blocking(move || markdown(&text, rich.html.as_deref()))
                    .await
                    .map_err(|_| unavailable())??
            };
            let out = ClipPayload::Text(text);
            out.validate()?;
            pasted(clipboard.paste_output(out).await?)?;
            let _ = core.mark_used(clip.id.clone()).await;
            let _ = core.promote_pasted(vec![clip.id]).await;
        }
        "saveFile" => {
            return tauri::async_runtime::spawn_blocking(move || {
                let (ext, data) = bytes(payload)?;
                let Some(path) = rfd::FileDialog::new()
                    .set_parent(&window)
                    .set_file_name(format!("UClip.{ext}"))
                    .add_filter(ext, &[ext])
                    .save_file()
                else {
                    return Ok(None);
                };
                super::check_export_path(&root, &path)?;
                let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(invalid)?)
                    .map_err(|_| storage())?;
                tmp.write_all(&data).map_err(|_| storage())?;
                tmp.persist(path).map_err(|_| storage())?;
                Ok(Some(json!(1)))
            })
            .await
            .map_err(|_| unavailable())?
        }
        "pasteFile" => {
            let (dir, path) = tauri::async_runtime::spawn_blocking(move || stage(&root, payload))
                .await
                .map_err(|_| unavailable())??;
            let result = clipboard
                .paste_output(ClipPayload::Files(vec![path
                    .to_str()
                    .ok_or_else(invalid)?
                    .into()]))
                .await?;
            if result.copied {
                let _ = dir.keep();
            }
            pasted(result)?;
            let _ = core.mark_used(clip.id.clone()).await;
            let _ = core.promote_pasted(vec![clip.id]).await;
        }
        "dragFile" => {
            tauri::async_runtime::spawn_blocking(move || {
                if let ClipPayload::Files(paths) = payload {
                    return drag(
                        &window,
                        paths.into_iter().map(PathBuf::from).collect(),
                        None,
                    );
                }
                let (dir, path) = stage(&root, payload)?;
                drag(&window, vec![path], Some(dir))
            })
            .await
            .map_err(|_| unavailable())??;
        }
        _ => return Err(invalid()),
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_and_formatted_html_become_markdown() {
        assert_eq!(
            markdown("Title\tValue\nx|y\t42", None).unwrap(),
            "| Title | Value |\n| --- | --- |\n| x\\|y | 42 |\n"
        );
        assert!(
            markdown("link", Some("<a href=\"https://example.org/\">link</a>"))
                .unwrap()
                .contains("[link](https://example.org/)")
        );
    }
}
