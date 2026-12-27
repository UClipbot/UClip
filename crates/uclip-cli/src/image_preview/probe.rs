//! Bounded capability queries before the picker resumes reading keyboard events.
use std::{
    collections::VecDeque,
    io::{self, IsTerminal, Write},
    time::{Duration, Instant},
};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

use super::Protocol;

// The Kitty query only tests a single synthetic pixel. DA1 comes last, so a
// terminal without graphics support can end the exchange without a timeout.
const QUERY: &[u8] = concat!(
    "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\",
    "\x1b]1337;ReportCellSize\x1b\\",
    "\x1b[>q",
    "\x1b[16t",
    "\x1b[c"
)
.as_bytes();
const MUX_QUERY: &[u8] = b"\x1b[16t\x1b[c";
const SIXEL_COLORS: &[u8] = b"\x1b[?1;1;0S\x1b[c";
const TIMEOUT: Duration = Duration::from_millis(180);
const MAX_REPLY: usize = 2048;

#[derive(Debug, Default)]
pub(super) struct Replies {
    pub protocol: Option<Protocol>,
    pub cell: Option<(u16, u16)>,
    pub colors: Option<u16>,
}

pub(super) fn query(
    out: &mut (impl Write + IsTerminal + Output),
    mux: bool,
    input: &mut VecDeque<Event>,
) -> Replies {
    if !out.is_terminal() || !io::stdin().is_terminal() {
        return Replies::default();
    }
    let start = Instant::now();
    let mut ask = |request: &[u8]| {
        let mut bytes = Vec::new();
        // Complete answers are useful even when the final DA1 never arrives.
        let _ = exchange(out, request, &mut bytes, start);
        parse(&bytes, input)
    };
    let mut replies = ask(if mux { MUX_QUERY } else { QUERY });
    // Only Sixel terminals should receive XTSMGRAPHICS. Leave enough time
    // for a second round trip within the same overall deadline.
    if replies.protocol == Some(Protocol::Sixel) && start.elapsed() < TIMEOUT / 2 {
        replies.colors = ask(SIXEL_COLORS).colors;
    }
    replies
}

fn finished(bytes: &[u8]) -> bool {
    bytes.last() == Some(&b'c')
        && bytes
            .rsplit(|&b| b == 0x1b)
            .next()
            .and_then(|tail| tail.strip_prefix(b"[?"))
            .is_some_and(|tail| {
                tail[..tail.len() - 1]
                    .iter()
                    .all(|b| b.is_ascii_digit() || *b == b';')
            })
}

#[cfg(unix)]
use std::os::fd::AsFd as Output;

#[cfg(unix)]
fn exchange(
    out: &mut (impl Write + Output),
    request: &[u8],
    bytes: &mut Vec<u8>,
    start: Instant,
) -> io::Result<()> {
    use rustix::{
        event::{poll, PollFd, PollFlags},
        fs::fstat,
        io::{ioctl_fionread, read},
        process::getpgrp,
        termios::{
            tcgetattr, tcgetpgrp, tcsetattr, OptionalActions::Now, SpecialCodeIndex, Termios,
        },
    };

    let stdin = io::stdin();
    if fstat(&stdin)?.st_rdev != fstat(&*out)?.st_rdev
        || tcgetpgrp(&stdin).is_ok_and(|group| group != getpgrp())
    {
        return Ok(());
    }

    struct Restore(Termios);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = tcsetattr(io::stdin(), Now, &self.0);
        }
    }
    let saved = tcgetattr(&stdin)?;
    let mut mode = saved.clone();
    mode.make_raw();
    mode.special_codes[SpecialCodeIndex::VMIN] = 0;
    mode.special_codes[SpecialCodeIndex::VTIME] = 0;
    tcsetattr(&stdin, Now, &mode)?;
    let _restore = Restore(saved);
    // Leave typeahead for crossterm or the caller's shell.
    if ioctl_fionread(&stdin)? != 0 {
        return Ok(());
    }
    out.write_all(request)?;
    out.flush()?;
    let mut fd = [PollFd::new(&stdin, PollFlags::IN)];
    while bytes.len() < MAX_REPLY && !finished(bytes) {
        let Some(left) = TIMEOUT.checked_sub(start.elapsed()) else {
            break;
        };
        let timeout = left.try_into().unwrap();
        if poll(&mut fd, Some(&timeout))? == 0 || !fd[0].revents().contains(PollFlags::IN) {
            break;
        }
        // Read exactly through the DA1 terminator. A key immediately after
        // the reply must stay in the kernel queue, even in the same packet.
        let mut byte = [0];
        if read(&stdin, &mut byte[..])? == 0 {
            break;
        }
        bytes.push(byte[0]);
    }
    Ok(())
}

#[cfg(windows)]
use std::os::windows::io::AsHandle as Output;

#[cfg(windows)]
fn exchange(
    out: &mut (impl Write + Output),
    request: &[u8],
    bytes: &mut Vec<u8>,
    start: Instant,
) -> io::Result<()> {
    use windows::Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        System::{Console::*, Threading::WaitForSingleObject},
    };

    // ReadConsoleInputW operates on individual records even in line mode.
    // Put resize, focus and non-character keys back for the event reader.
    struct Pending(HANDLE, Vec<INPUT_RECORD>);
    impl Drop for Pending {
        fn drop(&mut self) {
            if !self.1.is_empty() {
                // SAFETY: the standard input handle stays open through Drop.
                unsafe {
                    let _ = WriteConsoleInputW(self.0, &self.1, &mut 0);
                }
            }
        }
    }
    // SAFETY: use the process's console input handle and initialized records,
    // reading the key union only for KEY_EVENT records.
    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE)?;
        let mut pending = Pending(handle, Vec::new());
        let mut count = 0;
        GetNumberOfConsoleInputEvents(handle, &mut count)?;
        if count != 0 {
            return Ok(());
        }
        out.write_all(request)?;
        out.flush()?;
        for _ in 0..MAX_REPLY {
            let Some(left) = TIMEOUT.checked_sub(start.elapsed()) else {
                break;
            };
            if WaitForSingleObject(handle, left.as_millis() as u32) != WAIT_OBJECT_0 {
                break;
            }
            let mut record = [INPUT_RECORD::default()];
            ReadConsoleInputW(handle, &mut record, &mut count)?;
            let record = record[0];
            if u32::from(record.EventType) == KEY_EVENT {
                let key = record.Event.KeyEvent;
                let code = key.uChar.UnicodeChar;
                if (1..=127).contains(&code) {
                    if key.bKeyDown.as_bool() {
                        bytes.push(code as u8);
                        if finished(bytes) {
                            break;
                        }
                    }
                    continue;
                }
            }
            pending.1.push(record);
        }
    }
    Ok(())
}

fn cell(height: &str, width: &str, scale: f64) -> Option<(u16, u16)> {
    if scale <= 0.0 {
        return None;
    }
    let pixels = |s: &str| Some((s.parse::<f64>().ok()? * scale).round() as u16);
    let (w, h) = (pixels(width)?, pixels(height)?);
    ((1..=256).contains(&w) && (1..=512).contains(&h)).then_some((w, h))
}

fn parse(bytes: &[u8], input: &mut VecDeque<Event>) -> Replies {
    let data = String::from_utf8_lossy(bytes);
    let mut rest = data.as_ref();
    let mut replies = Replies::default();
    let mut iterm_cell = None;
    while !rest.is_empty() {
        if rest.starts_with("\x1b[?") || rest.starts_with("\x1b[6;") {
            let Some(end) = rest[2..].find(|c: char| ('@'..='~').contains(&c)) else {
                break;
            };
            let (seq, tail) = rest[2..].split_at(end + 1);
            if let Some(attrs) = seq.strip_prefix('?').and_then(|s| s.strip_suffix('c')) {
                // In VT100 replies '4' is not a Sixel capability.
                let mut fields = attrs.split(';');
                if attrs.bytes().all(|c| c.is_ascii_digit() || c == b';')
                    && fields
                        .next()
                        .and_then(|s| s.parse::<u16>().ok())
                        .is_some_and(|id| id >= 60)
                    && fields.any(|s| s == "4")
                {
                    replies.protocol.get_or_insert(Protocol::Sixel);
                }
            } else if let Some(n) = seq.strip_prefix("?1;0;").and_then(|s| s.strip_suffix('S')) {
                replies.colors = n.parse::<u16>().ok().filter(|&n| n >= 2);
            } else if let Some(size) = seq.strip_prefix("6;").and_then(|s| s.strip_suffix('t')) {
                replies.cell = size.split_once(';').and_then(|(h, w)| cell(h, w, 1.0));
            }
            rest = tail;
        } else if rest.starts_with("\x1b_G")
            || rest.starts_with("\x1bP")
            || rest.starts_with("\x1b]")
        {
            let Some(end) = rest[2..].find(['\x1b', '\x07']).map(|i| i + 2) else {
                break;
            };
            let seq = &rest[..end];
            rest = match &rest[end..] {
                s if s.starts_with('\x07') => &s[1..],
                s if s.starts_with("\x1b\\") => &s[2..],
                s => {
                    rest = s;
                    continue;
                }
            };
            if seq == "\x1b_Gi=31;OK" {
                replies.protocol = Some(Protocol::Kitty);
            } else if let Some(report) = seq.strip_prefix("\x1b]1337;ReportCellSize=") {
                let mut fields = report.split(';');
                if let (Some(h), Some(w), Ok(scale)) = (
                    fields.next(),
                    fields.next(),
                    fields.next().unwrap_or("1").parse(),
                ) {
                    iterm_cell = cell(h, w, scale);
                    if iterm_cell.is_some() {
                        replies.protocol.get_or_insert(Protocol::Iterm2);
                    }
                }
            } else if let Some(version) = seq.strip_prefix("\x1bP>|") {
                let name = version.split([' ', '(']).next().unwrap_or_default();
                if name.eq_ignore_ascii_case("iTerm2") || name.eq_ignore_ascii_case("WezTerm") {
                    replies.protocol.get_or_insert(Protocol::Iterm2);
                }
            }
        } else if let Some(paste) = rest.strip_prefix("\x1b[200~") {
            let Some((body, tail)) = paste.split_once("\x1b[201~") else {
                break;
            };
            input.push_back(Event::Paste(body.to_owned()));
            rest = tail;
        } else {
            rest = keep_key(rest, input);
        }
    }
    replies.cell = iterm_cell.or(replies.cell);
    replies
}

// A keystroke can race the first response, especially over SSH. Retain picker
// commands, search input and navigation without replaying terminal replies.
fn keep_key<'a>(s: &'a str, input: &mut VecDeque<Event>) -> &'a str {
    use KeyCode::*;
    for (seq, key) in [
        ("\x1b[A", Up),
        ("\x1b[B", Down),
        ("\x1b[C", Right),
        ("\x1b[D", Left),
        ("\x1b[H", Home),
        ("\x1b[F", End),
        ("\x1b[5~", PageUp),
        ("\x1b[6~", PageDown),
        ("\x1b[3~", Delete),
        ("\x1b[Z", BackTab),
        ("\x1bOP", F(1)),
    ] {
        if let Some(tail) = s.strip_prefix(seq) {
            input.push_back(Event::Key(key.into()));
            return tail;
        }
    }
    let mut chars = s.chars();
    let c = chars.next().unwrap();
    let key = match c {
        '\x1b' => Esc.into(),
        '\r' => Enter.into(),
        '\t' => Tab.into(),
        '\x7f' => Backspace.into(),
        '\x01'..='\x1a' => KeyEvent::new(Char((c as u8 + 96) as char), KeyModifiers::CONTROL),
        _ => Char(c).into(),
    };
    input.push_back(Event::Key(key));
    chars.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_png_wins_over_sixel_and_retina_sizes_are_physical_pixels() {
        let mut keys = VecDeque::new();
        let replies = parse(
            b"\x1b]1337;ReportCellSize=17.5;8;2\x07\x1b[6;18;8t\x1b[?62;4;22c",
            &mut keys,
        );
        assert_eq!(replies.protocol, Some(Protocol::Iterm2));
        assert_eq!(replies.cell, Some((16, 35)));
        let replies = parse(b"\x1bP>|WezTerm 2026\x1b\\\x1b[?62;4c", &mut keys);
        assert_eq!(replies.protocol, Some(Protocol::Iterm2));
        let replies = parse(
            b"\x1b_Gi=31;OK\x1b\\\x1b[6;22;10t\x1b[?62;4;9;22c",
            &mut keys,
        );
        assert_eq!(replies.protocol, Some(Protocol::Kitty));
        assert_eq!(replies.cell, Some((10, 22)));
        assert!(keys.is_empty());
    }

    #[test]
    fn only_positive_matching_answers_enable_graphics() {
        for reply in [
            "\x1b_Gi=31;EINVAL:bad format\x1b\\\x1b[?1;2c",
            "\x1b_Gi=30;OK\x1b\\",
            "\x1b_Gi=31;OK",
            "\x1b[?64;14;44c",
            "\x1b[?1;4c",
            "\x1b[?4;6c",
            "\x1b[6;0;8t",
            "\x1b[6;9999999;9999t",
            "\x1b]1337;ReportCellSize=9;NaN\x07",
        ] {
            let mut keys = VecDeque::new();
            let replies = parse(reply.as_bytes(), &mut keys);
            assert_eq!(replies.protocol, None, "{reply:?}");
            assert_eq!(replies.cell, None);
            assert!(keys.is_empty());
        }
        let replies = parse(
            b"\x1b_Gi=31;EINVAL\x1b\\\x1b[?1;0;16S\x1b[?62;4;9;22c",
            &mut VecDeque::new(),
        );
        assert_eq!(replies.protocol, Some(Protocol::Sixel));
        assert_eq!(replies.colors, Some(16));
    }

    #[test]
    fn racing_keys_and_paste_are_kept_in_order() {
        let mut keys = VecDeque::new();
        let replies = parse(
            "j\x1b[B\x1b_Gi=31;OK\x1b\\\x1b[200~q中文\r\x1b[201~\x03\x1b[?1;2c".as_bytes(),
            &mut keys,
        );
        assert_eq!(replies.protocol, Some(Protocol::Kitty));
        assert_eq!(
            keys,
            [
                Event::Key(KeyCode::Char('j').into()),
                Event::Key(KeyCode::Down.into()),
                Event::Paste("q中文\r".into()),
                Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
            ]
        );
    }
}
