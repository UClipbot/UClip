//! Only stream the JSON text envelope when its discriminator has already arrived.
//! Tools and ambiguous key orders go through normal final decoding instead.
#[derive(Default)]
pub(super) struct TextStream {
    // The first two keys are fixed by format_input. No space is allowed inside a key.
    prefix: usize,
    quoted: bool,
    done: bool,
    escape: String,
}

impl TextStream {
    pub(super) fn feed(&mut self, delta: &str) -> String {
        const PREFIX: &[u8] = br#"{"kind":"text","text":""#;
        let mut out = String::new();
        for c in delta.chars() {
            if self.done {
                break;
            }
            if self.prefix < PREFIX.len() {
                if !self.quoted && matches!(c, ' ' | '\t' | '\n' | '\r') {
                    continue;
                }
                if c != char::from(PREFIX[self.prefix]) {
                    self.done = true;
                    break;
                }
                self.quoted ^= c == '"';
                self.prefix += 1;
                continue;
            }
            if !self.escape.is_empty() {
                self.escape.push(c);
                let n = self.escape.len();
                if n == 2 && c == 'u' || n > 2 && n < 6 || n > 6 && n < 12 {
                    continue;
                }
                if n == 6
                    && self.escape.starts_with("\\u")
                    && u16::from_str_radix(&self.escape[2..], 16)
                        .is_ok_and(|x| (0xd800..=0xdbff).contains(&x))
                {
                    continue;
                }
                let value = format!("\"{}\"", self.escape);
                let Ok(ch) = serde_json::from_str::<char>(&value) else {
                    self.done = true;
                    break;
                };
                if ch == '\0' {
                    self.done = true;
                    break;
                }
                self.escape.clear();
                out.push(ch);
            } else {
                match c {
                    '"' | '\0'..='\x1f' => self.done = true,
                    '\\' => self.escape.push(c),
                    _ => out.push(c),
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arbitrary_fragment_boundaries_preserve_escapes_and_unicode() {
        let input =
            r#" { "kind" : "text", "text" : "你好 \u4f60\u597d \ud83d\ude80 \n \"\\\t\/end" }"#;
        let expected = "你好 你好 🚀 \n \"\\\t/end";
        for cut in input.char_indices().map(|(i, _)| i) {
            let mut stream = TextStream::default();
            assert_eq!(
                stream.feed(&input[..cut]) + &stream.feed(&input[cut..]),
                expected
            );
        }
        let mut stream = TextStream::default();
        assert_eq!(
            input
                .chars()
                .map(|c| stream.feed(&c.to_string()))
                .collect::<String>(),
            expected
        );
    }

    #[test]
    fn never_stream_tool_arguments_or_ambiguous_envelopes() {
        for input in [
            r#"{"kind":"tool","arguments":{"text":"secret"}}"#,
            r#"{"text":"secret","kind":"tool"}"#,
            r#"{"kind":" text","text":"no"}"#,
            r#"{"kind":"text","text":"\ud800bad"}"#,
            "commentary",
        ] {
            assert!(TextStream::default().feed(input).is_empty());
        }
    }
}
