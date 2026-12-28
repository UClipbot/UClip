use std::{
    fs::File,
    io::{Cursor, Read},
};

use crate::mobile_sync::{client::Preview, Sessions};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{ImageFormat, ImageReader, Luma};
use qrcode::QrCode;
use tauri::State;
use uclip_core::{AppError, ErrorCode};

// WebKitGTK denies camera requests by default. Authorize one camera-only
// request from the local settings window after the user opens the scanner.
#[derive(Default)]
pub struct Camera(std::sync::Mutex<Option<std::time::Instant>>);
impl Camera {
    pub fn take(&self) -> bool {
        self.0.lock().is_ok_and(|mut request| {
            request
                .take()
                .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(5))
        })
    }
}

#[tauri::command]
pub fn arm_sync_camera(camera: State<'_, Camera>) -> Result<(), AppError> {
    *camera.0.lock().map_err(|_| invalid())? = Some(std::time::Instant::now());
    Ok(())
}

const MAX_FILE: u64 = 8 * 1024 * 1024;

fn invalid() -> AppError {
    AppError::new(ErrorCode::InvalidInput)
}

fn storage(_: std::io::Error) -> AppError {
    AppError::new(ErrorCode::Storage)
}

pub(crate) fn render_png(text: &str) -> Result<Vec<u8>, AppError> {
    let qr = QrCode::new(text).map_err(|_| AppError::new(ErrorCode::LimitExceeded))?;
    let image = qr.render::<Luma<u8>>().module_dimensions(6, 6).build();
    let mut buffer = Cursor::new(Vec::new());
    image
        .write_to(&mut buffer, ImageFormat::Png)
        .map_err(|_| invalid())?;
    Ok(buffer.into_inner())
}

pub(crate) fn decode(bytes: &[u8]) -> Result<String, AppError> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(invalid());
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| invalid())?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return Err(invalid());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| invalid())?.into_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(image);
    let grids = prepared.detect_grids();
    let [grid] = grids.as_slice() else {
        return Err(invalid());
    };
    let (_, text) = grid.decode().map_err(|_| invalid())?;
    if !crate::mobile_sync::is_invitation(&text) {
        return Err(invalid());
    }
    Ok(text)
}

async fn background<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tauri::async_runtime::spawn_blocking(operation)
        .await
        .map_err(|_| AppError::new(ErrorCode::Unavailable))?
}

#[tauri::command]
pub async fn save_sync_qr(sessions: State<'_, Sessions>, id: String) -> Result<bool, AppError> {
    let bytes = sessions.png(&id)?;
    background(move || {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .set_file_name("UClip-Sync.png")
            .save_file()
        else {
            return Ok(false);
        };
        std::fs::write(path, bytes).map_err(storage)?;
        Ok(true)
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Input {
    Image,
    Camera { jpeg: String },
    Invitation { text: String },
}

#[tauri::command]
pub async fn read_sync_qr(
    sessions: State<'_, Sessions>,
    input: Input,
) -> Result<Option<Preview>, AppError> {
    let text = background(move || match input {
        Input::Image => {
            let Some(path) = rfd::FileDialog::new()
                .add_filter("PNG / JPEG", &["png", "jpg", "jpeg"])
                .pick_file()
            else {
                return Ok(None);
            };
            if !path.is_file() {
                return Err(invalid());
            }
            let mut bytes = Vec::new();
            File::open(path)
                .map_err(storage)?
                .take(MAX_FILE + 1)
                .read_to_end(&mut bytes)
                .map_err(storage)?;
            decode(&bytes).map(Some)
        }
        Input::Camera { jpeg } => {
            if jpeg.len() > 2 * 1024 * 1024 {
                return Err(invalid());
            }
            let bytes = STANDARD.decode(jpeg).map_err(|_| invalid())?;
            Ok(decode(&bytes).ok())
        }
        Input::Invitation { text } => Ok(Some(text)),
    })
    .await?;
    text.map(|value| sessions.preview(&value)).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_invites_round_trip_png_and_jpeg_but_not_old_profiles() {
        let text = format!(
            "uclip://192.168.2.5:40210/#{}.{}",
            "b5".repeat(32),
            "D8_-".repeat(8)
        );
        let png = render_png(&text).unwrap();
        assert_eq!(decode(&png).unwrap(), text);
        let image = image::load_from_memory(&png).unwrap();
        let mut jpeg = Cursor::new(Vec::new());
        image.write_to(&mut jpeg, ImageFormat::Jpeg).unwrap();
        assert_eq!(decode(jpeg.get_ref()).unwrap(), text);
        assert!(decode(b"not an image").is_err());
        for code in [
            "https://example.test",
            &format!("uclip-sync-v1:{}", "A".repeat(120)),
        ] {
            assert!(decode(&render_png(code).unwrap()).is_err());
        }
    }
}
