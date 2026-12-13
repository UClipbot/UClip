use std::{
    fs::File,
    io::{Cursor, Read},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{ImageFormat, ImageReader, Luma};
use qrcode::QrCode;
use tauri::State;
use uclip_core::{AppError, ErrorCode, SyncJoinPreview};
use uclip_runtime::sync::is_sync_qr;

use crate::AppState;

const MAX_FILE: u64 = 8 * 1024 * 1024;

fn invalid() -> AppError {
    AppError::new(ErrorCode::InvalidInput)
}

fn storage(_: std::io::Error) -> AppError {
    AppError::new(ErrorCode::Storage)
}

fn png(text: &str) -> Result<Vec<u8>, AppError> {
    if !is_sync_qr(text) {
        return Err(invalid());
    }
    let qr = QrCode::new(text).map_err(|_| AppError::new(ErrorCode::LimitExceeded))?;
    let image = qr.render::<Luma<u8>>().module_dimensions(6, 6).build();
    let mut buffer = Cursor::new(Vec::new());
    image
        .write_to(&mut buffer, ImageFormat::Png)
        .map_err(|_| invalid())?;
    Ok(buffer.into_inner())
}

fn decode(bytes: &[u8]) -> Result<String, AppError> {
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
    if !is_sync_qr(&text) {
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
pub async fn export_sync_qr(
    state: State<'_, AppState>,
    passphrase: String,
) -> Result<(String, String), AppError> {
    let sync = state.sync.as_ref().map_err(Clone::clone)?.clone();
    background(move || {
        let text = sync.export_sync_qr(&passphrase)?;
        let image = STANDARD.encode(png(&text)?);
        Ok((text, image))
    })
    .await
}

#[tauri::command]
pub async fn save_sync_qr(text: String) -> Result<bool, AppError> {
    background(move || {
        // Render the encrypted text ourselves. Neither a path nor file bytes come from the WebView.
        let bytes = png(&text)?;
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

#[tauri::command]
pub async fn read_sync_qr() -> Result<Option<String>, AppError> {
    background(|| {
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
    })
    .await
}

#[tauri::command]
pub async fn prepare_sync_qr_join(
    state: State<'_, AppState>,
    text: String,
    passphrase: String,
) -> Result<(SyncJoinPreview, bool), AppError> {
    let sync = state.sync.as_ref().map_err(Clone::clone)?.clone();
    background(move || sync.prepare_sync_qr_join(&text, &passphrase)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    #[test]
    fn offline_image_round_trip_between_two_profiles() {
        use uclip_core::{CoreService, SyncJoinMode, UpdateSync};
        use uclip_runtime::sync::SyncService;

        let device = || {
            let dir = tempfile::tempdir().unwrap();
            let core =
                tauri::async_runtime::block_on(CoreService::open(dir.path().join("db.sqlite3")))
                    .unwrap();
            let sync = SyncService::configure(core, dir.path()).unwrap();
            (dir, sync)
        };
        let (_source_dir, source) = device();
        let (_target_dir, target) = device();
        source.update(UpdateSync::Create).unwrap();
        let passphrase = "test passphrase";
        let text = source.export_sync_qr(passphrase).unwrap();
        let bytes = png(&text).unwrap();
        let image = image::load_from_memory(&bytes).unwrap();
        let mut jpeg = Cursor::new(Vec::new());
        image.write_to(&mut jpeg, ImageFormat::Jpeg).unwrap();
        assert_eq!(decode(jpeg.get_ref()).unwrap(), text);
        let (preview, lan) = target
            .prepare_sync_qr_join(&decode(&bytes).unwrap(), passphrase)
            .unwrap();
        assert!(lan && !preview.verified_on_lan);
        target
            .update(UpdateSync::FinishJoin {
                id: preview.id,
                mode: SyncJoinMode::Merge,
            })
            .unwrap();
        assert_eq!(
            target.pairing_code().unwrap(),
            source.pairing_code().unwrap()
        );
    }

    #[test]
    fn generated_png_reads_back_even_for_dense_codes() {
        for len in [130, 217, 371, 1024, 1737] {
            let bytes: Vec<_> = (0..len).map(|i| (i * 97) as u8).collect();
            let text = format!("uclip-sync-v1:{}", URL_SAFE_NO_PAD.encode(bytes));
            let encoded = png(&text).unwrap();
            assert_eq!(decode(&encoded).unwrap(), text);
        }
    }

    #[test]
    fn rejects_non_images_and_unrelated_qr_codes() {
        assert!(decode(b"not an image").is_err());
        assert!(png("https://example.test").is_err());
        let image = QrCode::new("https://example.test")
            .unwrap()
            .render::<Luma<u8>>()
            .build();
        let mut encoded = Cursor::new(Vec::new());
        image.write_to(&mut encoded, ImageFormat::Png).unwrap();
        assert!(decode(encoded.get_ref()).is_err());
    }
}
