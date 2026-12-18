//! On-demand OS text selection reader for shortcut-triggered translation.
//!
//! Never reads or writes the regular clipboard, never simulates copy shortcuts,
//! never monitors selections in the background, and never logs selection text.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

pub(crate) const MAX_SELECTION_BYTES: usize = 64 * 1024;

/// Reads the current OS-level text selection on demand from a background thread.
pub(crate) fn read() -> Option<String> {
    #[cfg(target_os = "linux")]
    let raw = if uclip_runtime::clipboard::wayland_session() {
        wayland::read()
    } else {
        x11::read()
    };

    #[cfg(target_os = "windows")]
    let raw = windows::read();

    #[cfg(target_os = "macos")]
    let raw = macos::read();

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    let raw: Option<String> = None;

    raw.and_then(validate_text)
}

fn validate_text(text: String) -> Option<String> {
    if text.is_empty() || text.len() > MAX_SELECTION_BYTES || text.as_bytes().contains(&0) {
        return None;
    }
    Some(text)
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn validate_utf8(bytes: Vec<u8>) -> Option<String> {
    if bytes.is_empty() || bytes.len() > MAX_SELECTION_BYTES || bytes.contains(&0) {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    validate_text(text)
}

#[cfg(any(target_os = "windows", test))]
fn validate_utf16(units: &[u16]) -> Option<String> {
    if units.is_empty() || units.len() > MAX_SELECTION_BYTES || units.contains(&0) {
        return None;
    }
    let text = String::from_utf16(units).ok()?;
    validate_text(text)
}

#[cfg(any(target_os = "linux", target_os = "windows", test))]
fn join_ranges<I>(ranges: I) -> Option<String>
where
    I: IntoIterator<Item = String>,
{
    let mut combined = String::new();
    for segment in ranges {
        if segment.is_empty() {
            continue;
        }
        if segment.as_bytes().contains(&0) {
            return None;
        }
        let extra = segment.len() + usize::from(!combined.is_empty());
        if combined.len().checked_add(extra)? > MAX_SELECTION_BYTES {
            return None;
        }
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(&segment);
    }
    validate_text(combined)
}

#[cfg(any(target_os = "linux", test))]
fn pick_utf8_target<'a>(formats: &'a [String], preferred: &[&str]) -> Option<&'a str> {
    preferred.iter().find_map(|want| {
        formats
            .iter()
            .find(|f| f.as_str() == *want)
            .map(String::as_str)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_utf8_up_to_limit() {
        let exact = vec![b'a'; MAX_SELECTION_BYTES];
        assert_eq!(
            validate_utf8(exact).map(|s| s.len()),
            Some(MAX_SELECTION_BYTES)
        );

        let cjk = "划词翻译 — café 🌍".to_owned();
        assert_eq!(validate_utf8(cjk.as_bytes().to_vec()), Some(cjk));
    }

    #[test]
    fn rejects_empty_oversized_nul_and_invalid_utf8() {
        assert_eq!(validate_utf8(Vec::new()), None);
        assert_eq!(validate_text(String::new()), None);

        assert_eq!(validate_utf8(vec![b'a'; MAX_SELECTION_BYTES + 1]), None);
        assert_eq!(validate_text("a".repeat(MAX_SELECTION_BYTES + 1)), None);

        // Multi-byte boundary: 21,845 * 3 = 65,535 <= 65,536; 21,846 * 3 = 65,538 > 65,536.
        assert!(validate_text("中".repeat(MAX_SELECTION_BYTES / 3)).is_some());
        assert!(validate_text("中".repeat(MAX_SELECTION_BYTES / 3 + 1)).is_none());

        assert_eq!(validate_utf8(b"hello\0world".to_vec()), None);
        assert_eq!(validate_text("hello\0world".into()), None);
        assert_eq!(validate_utf8(vec![0xff, 0xfe]), None);
        assert_eq!(validate_utf8(vec![0xe4, 0xb8]), None);
    }

    #[test]
    fn utf16_validation_rejects_surrogates_nul_and_byte_overflow() {
        let valid: Vec<u16> = "Hello 世界 😀".encode_utf16().collect();
        assert_eq!(validate_utf16(&valid).as_deref(), Some("Hello 世界 😀"));

        assert_eq!(validate_utf16(&[]), None);
        assert_eq!(validate_utf16(&[b'a' as u16, 0, b'b' as u16]), None);
        // Unpaired high surrogate.
        assert_eq!(validate_utf16(&[0xD800]), None);
        // 21,846 UTF-16 code units of '中' = 65,538 UTF-8 bytes > 64 KiB.
        let wide_cjk = vec![0x4E2D_u16; MAX_SELECTION_BYTES / 3 + 1];
        assert_eq!(validate_utf16(&wide_cjk), None);
        assert_eq!(
            validate_utf16(&vec![b'x' as u16; MAX_SELECTION_BYTES + 1]),
            None
        );
    }

    #[test]
    fn join_ranges_combines_non_empty_segments_and_enforces_limits() {
        assert_eq!(
            join_ranges(["".into(), "first".into(), "".into(), "second".into()]),
            Some("first\nsecond".into())
        );
        assert_eq!(join_ranges([String::new(), String::new()]), None);
        assert_eq!(join_ranges(["ok".into(), "bad\0seg".into()]), None);

        let half = "a".repeat(MAX_SELECTION_BYTES / 2);
        assert_eq!(join_ranges([half.clone(), half]), None);
    }

    #[test]
    fn picks_preferred_utf8_target_in_priority_order() {
        let formats = vec![
            "text/plain".into(),
            "text/plain;charset=utf-8".into(),
            "UTF8_STRING".into(),
        ];
        assert_eq!(
            pick_utf8_target(
                &formats,
                &["UTF8_STRING", "text/plain;charset=utf-8", "text/plain"]
            ),
            Some("UTF8_STRING")
        );
        assert_eq!(
            pick_utf8_target(
                &formats,
                &["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
            ),
            Some("text/plain;charset=utf-8")
        );
        assert_eq!(
            pick_utf8_target(&["STRING".into(), "image/png".into()], &["UTF8_STRING"]),
            None
        );
    }
}
