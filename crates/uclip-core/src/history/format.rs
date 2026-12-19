use base64::{engine::general_purpose, read::DecoderReader};
use std::io::{self, Read};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryContentFormat {
    Base64,
    Json,
}

pub(super) fn matches_content_format(text: &str, format: HistoryContentFormat) -> bool {
    match format {
        HistoryContentFormat::Base64 => matches_base64(text),
        HistoryContentFormat::Json => matches_json(text),
    }
}

fn matches_json(text: &str) -> bool {
    let trimmed = text.trim_matches([' ', '\t', '\n', '\r']);
    let bytes = trimmed.as_bytes();
    let is_object_or_array = matches!(
        (bytes.first(), bytes.last()),
        (Some(b'{'), Some(b'}')) | (Some(b'['), Some(b']'))
    );
    if !is_object_or_array {
        return false;
    }
    serde_json::from_str::<serde::de::IgnoredAny>(trimmed).is_ok()
}

fn matches_base64(text: &str) -> bool {
    let text = text.trim_ascii();
    let data_url = text
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("data:"));
    let body = if data_url {
        let Some((header, value)) = text.split_once(',') else {
            return false;
        };
        if !header.bytes().all(|b| b.is_ascii_graphic())
            || !header
                .rsplit_once(';')
                .is_some_and(|(_, tag)| tag.eq_ignore_ascii_case("base64"))
        {
            return false;
        }
        value.trim_ascii()
    } else {
        text
    };
    if body.is_empty() || body.contains([' ', '\t']) {
        return false;
    }
    // Only folded MIME input needs a copy. Validate the full stream while
    // retaining a small sample for ambiguous unpadded words and identifiers.
    let compact;
    let input = if body.contains(['\r', '\n']) {
        compact = body.replace(['\r', '\n'], "");
        compact.as_bytes()
    } else {
        body.as_bytes()
    };
    let url_safe = input.contains(&b'_') || input.contains(&b'-');
    let padded = input.ends_with(b"=");
    let engine = match (url_safe, padded) {
        (false, true) => &general_purpose::STANDARD,
        (false, false) => &general_purpose::STANDARD_NO_PAD,
        (true, true) => &general_purpose::URL_SAFE,
        (true, false) => &general_purpose::URL_SAFE_NO_PAD,
    };
    let data = input
        .strip_suffix(b"==")
        .or_else(|| input.strip_suffix(b"="))
        .unwrap_or(input);
    let mut decoder = DecoderReader::new(input, engine);
    let mut buffer = [0u8; 96];
    let decoded_len = data.len() * 3 / 4;
    let n = decoded_len.min(buffer.len());
    let sample = &mut buffer[..n];
    if n == 0
        || decoder.read_exact(sample).is_err()
        || io::copy(&mut decoder, &mut io::sink()).is_err()
    {
        return false;
    }
    if data_url {
        return true;
    }

    // Many ordinary words are also valid encodings. For short, ambiguous
    // strings, look for readable text with few punctuation characters.
    // The sample boundary can split a multibyte character in a longer clip.
    let text = match std::str::from_utf8(sample) {
        Err(err) if decoded_len > n && err.error_len().is_none() => {
            std::str::from_utf8(&sample[..err.valid_up_to()])
        }
        result => result,
    };
    let readable = text.is_ok_and(|s| {
        s.chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
            && (data.len() >= 10
                || s.chars().filter(|c| c.is_ascii_punctuation()).count() * 4 <= s.len())
    });
    if readable && (padded || data.len() >= 4) {
        return true;
    }
    if padded {
        // A short word followed by '=' can also be a syntactically valid encoding.
        return data.len() <= 3
            || !data.iter().all(u8::is_ascii_alphabetic)
            || (data[1..].iter().any(u8::is_ascii_uppercase)
                && data.iter().any(u8::is_ascii_lowercase));
    }
    if input.iter().all(u8::is_ascii_hexdigit) {
        return false;
    }
    if sample.starts_with(b"\x89PNG\r\n\x1a\n")
        || sample.starts_with(b"\xff\xd8\xff")
        || sample.starts_with(b"GIF8")
        || sample.starts_with(b"%PDF-")
        || sample.starts_with(b"PK\x03\x04")
    {
        return true;
    }
    let mixed_case =
        input.iter().any(u8::is_ascii_uppercase) && input.iter().any(u8::is_ascii_lowercase);
    let symbols = input
        .iter()
        .filter(|&&c| matches!(c, b'+' | b'/' | b'-' | b'_'))
        .count();
    (symbols >= 2 && (input.len() <= 8 || mixed_case))
        || (input.len() >= 20
            && mixed_case
            && (symbols > 0 || input.iter().any(u8::is_ascii_digit)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_plain_text_standard_urlsafe_wrapped_and_data_urls() {
        let positives = [
            // Standard padded & unpadded plain text
            "SGVsbG8gd29ybGQ=",
            "SGVsbG8gd29ybGQ",
            "SGVsbG8sIFdvcmxkIQ==",
            "SGVsbG8sIFdvcmxkIQ",
            "dGVzdA==",
            "dGVzdA",
            "YQ==",
            "SGVsbG8h",
            "TWFu",
            "SGk=",
            // UTF-8 Chinese text (unpadded multiple of 4)
            "5L2g5aW9",
            "5L2g5aW95LiW55WM",
            // JSON payload (padded and unpadded)
            "eyJhIjoxfQ==",
            "eyJhIjoxfQ",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            // Standard vs URL-safe symbols
            "Pj4+Pz8/",
            "Pj4-Pz8_",
            // Binary digests & images (padded, unpadded, magic headers)
            "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=",
            "47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU",
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42Y",
            "/9j/4AAQSkZJRgABAQAAAQABAAD/",
            // Line-wrapped Base64 (LF and CRLF) + outer whitespace
            "SGVsbG8gd29ybGQsIHRoaXMgaXMgYSBsb25nZXIgYmFzZTY0IHN0cmluZyB0aGF0\nIHdyYXBzIGFjcm9zcyBtdWx0aXBsZSBsaW5lcy4=",
            "  SGVsbG8gd29ybGQsIHRoaXMgaXMgYSBsb25nZXIgYmFzZTY0IHN0cmluZyB0aGF0\r\nIHdyYXBzIGFjcm9zcyBtdWx0aXBsZSBsaW5lcy4=\n",
            // Data URLs
            "data:text/plain;base64,SGVsbG8gd29ybGQ=",
            "data:text/plain;charset=utf-8;base64,5L2g5aW9",
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
            "data:;base64,YQ==",
            "DATA:application/json;base64,eyJhIjoxfQ==",
        ];
        for sample in positives {
            assert!(
                matches_content_format(sample, HistoryContentFormat::Base64),
                "expected Base64 match for: {sample:?}"
            );
        }
    }

    #[test]
    fn base64_rejects_english_identifiers_hex_invalid_padding_and_keyword_mentions() {
        let negatives = [
            "",
            "   \n\t  ",
            // Plain English words and short accidental-ASCII words
            "hello",
            "world",
            "base64",
            "Base64",
            "password",
            "database",
            "function",
            "file",
            "film",
            "Will",
            "Kill",
            "List",
            "Milk",
            "diskfile",
            "MilkList",
            "WillMilk",
            "Internationalization",
            "EXPERIMENTAL",
            // Programming identifiers, hex, UUID, numbers, paths
            "HistoryContentFormat",
            "search_history_items",
            "MAX_HISTORY_ITEMS_PER_TAB",
            "my-kebab-case-string",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "550e8400-e29b-41d4-a716-446655440000",
            "1234567890123456",
            "/usr/local/bin/uclip",
            "/Users/alice/Documents/Report",
            // Mentions of Base64 in prose
            "This clip explains Base64 encoding.",
            "请帮我找 Base64 的 item",
            "Base64: SGVsbG8gd29ybGQ=",
            // Invalid padding / trailing bits / mixed alphabet / empty lines / bare CR
            "SGVsbG8==",
            "SGVs=bG8=",
            "SGVsb===",
            "ab==",
            "SGVsb",
            "SGVs+bG8-",
            "testing=",
            "config==",
            "string==",
            "Testing=",
            "SCHEMA==",
            "SGVsbG8=\n\nSGVsbG8=",
            "SGVsbG8=\rSGVsbG8=",
            // Malformed or empty data URLs
            "data:text/plain;base64,",
            "data:text/plain;base64,not valid!",
            "data:text/plain;base64,SGVsbG8==",
            "data:text/plain;base64,ab==",
            "data:text/plain,SGVsbG8=",
            "data:base64,SGVsbG8=",
            "data:text/plain; bad ;base64,SGVsbG8=",
        ];
        for sample in negatives {
            assert!(
                !matches_content_format(sample, HistoryContentFormat::Base64),
                "expected Base64 rejection for: {sample:?}"
            );
        }
    }

    #[test]
    fn base64_checks_full_multi_kilobyte_utf8_stream_without_truncation() {
        use base64::Engine;

        // A valid character can straddle the end of the decoded sample.
        let split_char = general_purpose::STANDARD_NO_PAD.encode(format!("a{}bb", "好".repeat(43)));
        assert!(matches_base64(&split_char));

        // The entire encoded clip must still be valid beyond the preview.
        let long_valid = "5L2g5aW9".repeat(1500);
        assert!(matches_content_format(
            &long_valid,
            HistoryContentFormat::Base64
        ));
        let mut long_corrupted = long_valid.clone();
        long_corrupted.push('!');
        assert!(!matches_content_format(
            &long_corrupted,
            HistoryContentFormat::Base64
        ));
    }

    #[test]
    fn json_matches_valid_objects_and_arrays_only() {
        let positives = [
            "{}",
            "[]",
            "  {\"key\": \"value\", \"n\": 42, \"ok\": true, \"nil\": null} \n",
            "[\n  {\"id\": 1},\n  {\"id\": 2}\n]",
            "[1, \"two\", [3, {\"four\": 4}]]",
        ];
        for sample in positives {
            assert!(
                matches_content_format(sample, HistoryContentFormat::Json),
                "expected JSON match for: {sample:?}"
            );
        }

        let negatives = [
            "",
            "   ",
            "\"hello\"",
            "\"{}\"",
            "123",
            "true",
            "false",
            "null",
            "{a: 1}",
            "{'a': 1}",
            "{\"a\": 1,}",
            "{\"a\": 1",
            "{\"a\": 1} {\"b\": 2}",
            "{\"a\": 1} trailing",
            "JSON object example: {\"a\": 1}",
        ];
        for sample in negatives {
            assert!(
                !matches_content_format(sample, HistoryContentFormat::Json),
                "expected JSON rejection for: {sample:?}"
            );
        }

        // Long valid JSON vs trailing corruption past preview length.
        let long_json = format!(
            "{{\"items\":[{}]}}",
            "1,".repeat(2000).trim_end_matches(',')
        );
        assert!(matches_content_format(
            &long_json,
            HistoryContentFormat::Json
        ));
        assert!(!matches_content_format(
            &format!("{long_json}x"),
            HistoryContentFormat::Json
        ));
    }
}
