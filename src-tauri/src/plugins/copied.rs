//! Only the host holds the original bytes and any native path. The WebView
//! receives metadata after a successful write and requests previews separately.
use super::{engine, temp_files, worker, Error, ExecutionOutput, ResultKind};
use crate::clipboard::ClipboardService;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;
use std::{path::PathBuf, sync::Arc};
use uclip_core::ClipPayload;

#[derive(Clone, Debug, Eq, PartialEq)]
enum Delivery {
    Text,
    Image(u32, u32),
    File(PathBuf),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Copied {
    bytes: Arc<Vec<u8>>,
    extension: &'static str,
    delivery: Delivery,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Receipt {
    token: String,
    kind: ResultKind,
    size: usize,
    width: Option<u32>,
    height: Option<u32>,
    file_name: Option<String>,
    can_copy_text: bool,
}

impl Copied {
    pub(super) async fn publish(
        output: ExecutionOutput,
        clipboard: &ClipboardService,
        root: Option<PathBuf>,
    ) -> Result<Self, Error> {
        let (payload, bytes, extension, delivery) = match output {
            ExecutionOutput::Text(text) => {
                let bytes = text.as_bytes().to_vec();
                (ClipPayload::Text(text), bytes, "txt", Delivery::Text)
            }
            ExecutionOutput::Image { payload, bytes } => {
                let ClipPayload::Image { width, height, .. } = payload else {
                    return Err(Error::Invalid);
                };
                let extension = engine::file_extension(&bytes);
                (payload, bytes, extension, Delivery::Image(width, height))
            }
            ExecutionOutput::File { bytes, extension } => {
                return Self::write_file(Arc::new(bytes), extension, clipboard, root).await;
            }
        };
        clipboard
            .copy_output(payload)
            .await
            .map_err(|_| Error::Clipboard)?;
        Ok(Self {
            bytes: Arc::new(bytes),
            extension,
            delivery,
        })
    }

    async fn write_file(
        bytes: Arc<Vec<u8>>,
        extension: &'static str,
        clipboard: &ClipboardService,
        root: Option<PathBuf>,
    ) -> Result<Self, Error> {
        let root = root.ok_or(Error::Storage)?;
        let data = bytes.clone();
        let file = worker(move || temp_files::create(&root, &data, extension)).await?;
        let path = file.path().to_owned();
        clipboard
            .copy_plugin_file(file)
            .await
            .map_err(|_| Error::Clipboard)?;
        Ok(Self {
            bytes,
            extension,
            delivery: Delivery::File(path),
        })
    }

    pub(super) async fn copy_file(
        self,
        clipboard: &ClipboardService,
        root: Option<PathBuf>,
    ) -> Result<Self, Error> {
        if matches!(self.delivery, Delivery::File(_)) {
            return Err(Error::Restricted);
        }
        Self::write_file(self.bytes, self.extension, clipboard, root).await
    }

    fn as_text(&self) -> Option<&str> {
        if matches!(self.delivery, Delivery::File(_)) {
            engine::readable_text(&self.bytes)
        } else {
            None
        }
    }

    pub(super) async fn copy_text(mut self, clipboard: &ClipboardService) -> Result<Self, Error> {
        let text = self.as_text().ok_or(Error::Restricted)?.to_owned();
        clipboard
            .copy_output(ClipPayload::Text(text))
            .await
            .map_err(|_| Error::Clipboard)?;
        self.delivery = Delivery::Text;
        Ok(self)
    }

    fn file_name(&self) -> Option<String> {
        let Delivery::File(path) = &self.delivery else {
            return None;
        };
        path.file_name()?.to_str().map(str::to_owned)
    }

    pub(super) fn receipt(&self, token: String) -> Receipt {
        let (kind, width, height) = match self.delivery {
            Delivery::Text => (ResultKind::Text, None, None),
            Delivery::Image(w, h) => (ResultKind::Image, Some(w), Some(h)),
            Delivery::File(_) => (ResultKind::File, None, None),
        };
        Receipt {
            token,
            kind,
            size: self.bytes.len(),
            width,
            height,
            file_name: self.file_name(),
            can_copy_text: self.as_text().is_some(),
        }
    }

    pub(super) fn suggested_name(&self) -> Result<String, Error> {
        match self.file_name() {
            Some(name) => Ok(name),
            None => temp_files::file_name(self.extension),
        }
    }

    pub(super) fn directory(&self) -> Result<PathBuf, Error> {
        let Delivery::File(path) = &self.delivery else {
            return Err(Error::Restricted);
        };
        path.parent().map(PathBuf::from).ok_or(Error::Storage)
    }

    pub(super) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(super) fn preview(&self) -> Result<String, Error> {
        match self.delivery {
            Delivery::Text => {
                // Keep multi-megabyte Base64 strings out of the DOM. Only the
                // preview is abbreviated, never the clipboard or saved bytes.
                let text = std::str::from_utf8(&self.bytes).map_err(|_| Error::Invalid)?;
                Ok(text[..text.floor_char_boundary(64 * 1024)].to_owned())
            }
            Delivery::File(_) => Err(Error::Restricted),
            Delivery::Image(..) => {
                // Reuse the bounded native decoder, never send arbitrary image data
                // or file URIs to the WebView. Cap the preview, not the original.
                let ClipPayload::Image {
                    width,
                    height,
                    rgba,
                } = uclip_runtime::clipboard_native::decode_image(&self.bytes, None)?
                else {
                    return Err(Error::Invalid);
                };
                let image =
                    image::RgbaImage::from_raw(width, height, rgba).ok_or(Error::Invalid)?;
                let preview = if width.max(height) > 1024 {
                    image::DynamicImage::ImageRgba8(image)
                        .thumbnail(1024, 1024)
                        .into_rgba8()
                } else {
                    image
                };
                let png = uclip_runtime::clipboard_native::png(
                    preview.width(),
                    preview.height(),
                    preview.into_raw(),
                )?;
                Ok(format!("data:image/png;base64,{}", STANDARD.encode(png)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{registry::Change, Cached, Content, Host, ResultOperation, COPY_TTL};
    use std::time::Instant;

    #[test]
    fn preview_keeps_utf8_boundaries_and_receipt_hides_bytes_and_paths() {
        let text = "a".repeat(64 * 1024 - 1) + "中";
        let mut result = Copied {
            bytes: Arc::new(text.as_bytes().to_vec()),
            extension: "txt",
            delivery: Delivery::Text,
        };
        assert_eq!(result.preview().unwrap().len(), 64 * 1024 - 1);
        assert_eq!(result.bytes(), text.as_bytes());
        result.delivery = Delivery::File(PathBuf::from("private").join("sample.txt"));
        assert_eq!(result.preview(), Err(Error::Restricted));
        let receipt = serde_json::to_value(result.receipt("token".into())).unwrap();
        assert_eq!(receipt["fileName"], "sample.txt");
        assert_eq!(receipt["size"], text.len());
        assert_eq!(receipt["canCopyText"], true);
        assert!(!receipt.to_string().contains("private"));
        assert!(receipt.to_string().len() < 256);
        result.bytes = Arc::new(b"hello\0world".to_vec());
        assert!(result.as_text().is_none());
    }

    #[test]
    fn jpeg_preview_uses_png_but_keeps_the_compressed_original() {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(&[250, 50, 20], 1, 1, image::ExtendedColorType::Rgb8)
            .unwrap();
        let result = Copied {
            extension: engine::file_extension(&jpeg),
            bytes: Arc::new(jpeg.clone()),
            delivery: Delivery::Image(1, 1),
        };
        let preview = result.preview().unwrap();
        assert!(preview.starts_with("data:image/png;base64,iVBORw0KGgo"));
        assert!(result.suggested_name().unwrap().ends_with(".jpg"));
        assert_eq!(result.bytes(), jpeg);
    }

    #[test]
    fn follow_up_token_is_revocable_and_cannot_save_to_history_or_repeat_the_original_copy() {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::open(Some(dir.path()));
        let mut registry = host.snapshot().unwrap();
        let id = "app.uclip.base64";
        let digest = registry
            .list()
            .into_iter()
            .find(|p| p.id() == id)
            .unwrap()
            .digest_for_test()
            .to_owned();
        registry.change(id, &digest, Change::Install).unwrap();
        *host.registry.lock().unwrap() = Ok(registry);
        let issue = |created| {
            *host.last.lock().unwrap() = Some(Cached {
                token: "after".into(),
                plugin: id.into(),
                digest: digest.clone(),
                created,
                output: Content::Copied(Copied {
                    bytes: Arc::new(b"ok".to_vec()),
                    extension: "txt",
                    delivery: Delivery::Text,
                }),
            });
        };
        use ResultOperation::*;
        issue(Instant::now());
        assert_eq!(host.resolve_result("before", Dismiss), Err(Error::Changed));
        for operation in [Save, Copy] {
            assert_eq!(
                host.resolve_result("after", operation),
                Err(Error::Restricted)
            );
        }
        for operation in [Preview, CopyFile, SaveAs] {
            assert!(host.resolve_result("after", operation).unwrap().is_some());
        }
        host.resolve_result("after", Dismiss).unwrap();
        assert_eq!(host.resolve_result("after", Preview), Err(Error::Changed));
        issue(Instant::now() - COPY_TTL);
        assert_eq!(host.resolve_result("after", SaveAs), Err(Error::Changed));
        issue(Instant::now());
        host.registry
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .change(id, &digest, Change::Disable)
            .unwrap();
        assert_eq!(host.resolve_result("after", CopyFile), Err(Error::Disabled));
    }
}
