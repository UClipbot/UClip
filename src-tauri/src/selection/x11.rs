//! X11 PRIMARY only, using the same bounded INCR reader as the clipboard.
use super::{pick_utf8_target, validate_utf8, MAX_SELECTION_BYTES};
use uclip_runtime::{
    clipboard::{sensitive, CLI_MARKER, MARKER},
    clipboard_x11::Reader,
};

const UTF8_TARGETS: &[&str] = &[
    "UTF8_STRING",
    "text/plain;charset=utf-8",
    "text/plain;charset=UTF-8",
    "text/plain",
];

pub(super) fn read() -> Option<String> {
    let reader = Reader::primary().ok()?;
    let owner = reader.owner().ok()?;
    if owner == 0 {
        return None;
    }
    let formats = reader.formats().ok()?;
    if formats.iter().any(|f| f == MARKER || f == CLI_MARKER)
        || sensitive(&formats, |fmt| reader.buffer(fmt, 4096))
    {
        return None;
    }
    let target = pick_utf8_target(&formats, UTF8_TARGETS)?;
    let bytes = reader.buffer(target, MAX_SELECTION_BYTES).ok()?;
    if reader.owner().ok()? != owner {
        return None;
    }
    validate_utf8(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x11_target_priority_prefers_utf8_and_ignores_latin1_string() {
        let formats = vec!["STRING".into(), "text/plain".into(), "UTF8_STRING".into()];
        assert_eq!(
            pick_utf8_target(&formats, UTF8_TARGETS),
            Some("UTF8_STRING")
        );

        let mime_only = vec!["STRING".into(), "text/plain;charset=utf-8".into()];
        assert_eq!(
            pick_utf8_target(&mime_only, UTF8_TARGETS),
            Some("text/plain;charset=utf-8")
        );

        let latin_only = vec!["STRING".into(), "COMPOUND_TEXT".into()];
        assert_eq!(pick_utf8_target(&latin_only, UTF8_TARGETS), None);
    }

    #[test]
    fn sensitive_x11_formats_are_rejected() {
        let hinted = vec!["UTF8_STRING".into(), "x-kde-passwordManagerHint".into()];
        assert!(sensitive(&hinted, |_| Ok(Vec::new())));
    }
}
