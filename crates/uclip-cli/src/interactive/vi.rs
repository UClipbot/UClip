use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::Motion;

const KEY_TIMEOUT: Duration = Duration::from_millis(1000);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Pass,
    Ignore,
    Key(KeyCode),
    NewSearch,
    EditSearch,
    Help,
    Quit,
    HalfPage(KeyCode),
    Move(Motion),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Prefix {
    Count(u32),
    G(Option<u32>),
    Y,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Feedback {
    Pending(Prefix),
    Command(Option<u32>, &'static str),
}

#[derive(Default)]
pub(super) struct ViKeys {
    feedback: Option<(Feedback, Instant)>,
}

impl ViKeys {
    pub(super) fn clear(&mut self) {
        self.feedback = None;
    }

    pub(super) fn feedback(&self, now: Instant) -> Option<Feedback> {
        self.remaining(now)?;
        self.feedback.map(|(feedback, _)| feedback)
    }

    pub(super) fn pending(&self, now: Instant) -> Option<Prefix> {
        match self.feedback(now)? {
            Feedback::Pending(prefix) => Some(prefix),
            Feedback::Command(..) => None,
        }
    }

    pub(super) fn remaining(&self, now: Instant) -> Option<Duration> {
        let (_, at) = self.feedback?;
        let remaining = KEY_TIMEOUT.checked_sub(now.checked_duration_since(at)?)?;
        (!remaining.is_zero()).then_some(remaining)
    }

    pub(super) fn expire(&mut self, now: Instant) -> bool {
        if self.feedback.is_some() && self.remaining(now).is_none() {
            self.clear();
            true
        } else {
            false
        }
    }

    pub(super) fn decode(&mut self, key: KeyEvent, now: Instant) -> Action {
        use KeyCode::Char;
        use Prefix::{Count, G, Y};

        if key.kind == KeyEventKind::Release {
            return Action::Ignore;
        }
        let repeat = key.kind == KeyEventKind::Repeat;
        let prefix = self.pending(now);
        if repeat && matches!(key.code, Char('g' | 'y' | '0'..='9')) {
            if !matches!(
                (key.code, prefix),
                (Char('g'), Some(G(_))) | (Char('y'), Some(Y)) | (Char('0'..='9'), Some(Count(_)))
            ) {
                self.clear();
            }
            return Action::Ignore;
        }
        self.clear();
        if key.code == KeyCode::Esc && prefix.is_some() {
            return Action::Ignore;
        }

        let count = match prefix {
            Some(Count(n)) => Some(n),
            _ => None,
        };
        let mut wait = |prefix| {
            self.feedback = Some((Feedback::Pending(prefix), now));
            Action::Ignore
        };
        let oneshot = |a| if repeat { Action::Ignore } else { a };
        let (name, action) = match (key.modifiers, key.code) {
            (KeyModifiers::NONE, Char(ch @ '0'..='9')) => {
                let digit = u32::from(ch) - u32::from('0');
                let n = count.unwrap_or(0).saturating_mul(10).saturating_add(digit);
                return wait(Count(n));
            }
            (KeyModifiers::NONE, Char('g')) => match prefix {
                Some(G(n)) => {
                    self.feedback = Some((Feedback::Command(n, "gg"), now));
                    return n.map_or(Action::Key(KeyCode::Home), jump);
                }
                _ => return wait(G(count)),
            },
            (KeyModifiers::NONE, Char('y')) if prefix == Some(Y) => {
                ("yy", Action::Key(KeyCode::Enter))
            }
            (KeyModifiers::NONE, Char('y')) => return wait(Y),
            (KeyModifiers::NONE | KeyModifiers::SHIFT, Char('G')) => {
                ("G", oneshot(count.map_or(Action::Key(KeyCode::End), jump)))
            }
            (KeyModifiers::NONE, Char('j')) => (
                "j",
                count.map_or(Action::Key(KeyCode::Down), |n| {
                    Action::Move(Motion::Down(n))
                }),
            ),
            (KeyModifiers::NONE, Char('k')) => (
                "k",
                count.map_or(Action::Key(KeyCode::Up), |n| Action::Move(Motion::Up(n))),
            ),
            (KeyModifiers::CONTROL, Char('f')) => ("Ctrl+F", Action::Key(KeyCode::PageDown)),
            (KeyModifiers::CONTROL, Char('b')) => ("Ctrl+B", Action::Key(KeyCode::PageUp)),
            (KeyModifiers::CONTROL, Char('d')) => ("Ctrl+D", Action::HalfPage(KeyCode::PageDown)),
            (KeyModifiers::CONTROL, Char('u')) => ("Ctrl+U", Action::HalfPage(KeyCode::PageUp)),
            (KeyModifiers::NONE, Char('h')) => ("h", Action::Key(KeyCode::PageUp)),
            (KeyModifiers::NONE, Char('l')) => ("l", Action::Key(KeyCode::PageDown)),
            (KeyModifiers::NONE, KeyCode::Left) => ("←", Action::Key(KeyCode::PageUp)),
            (KeyModifiers::NONE, KeyCode::Right) => ("→", Action::Key(KeyCode::PageDown)),
            (KeyModifiers::NONE | KeyModifiers::SHIFT, Char('/')) => {
                return oneshot(Action::NewSearch)
            }
            (KeyModifiers::NONE, Char('i')) => return oneshot(Action::EditSearch),
            (KeyModifiers::NONE | KeyModifiers::SHIFT, Char('?')) => return oneshot(Action::Help),
            (KeyModifiers::NONE, Char('v')) => ("v", oneshot(Action::Key(KeyCode::Tab))),
            (KeyModifiers::NONE, Char('q')) => ("q", oneshot(Action::Quit)),
            (_, KeyCode::Up) => ("↑", Action::Pass),
            (_, KeyCode::Down) => ("↓", Action::Pass),
            (_, KeyCode::Home) => ("Home", Action::Pass),
            (_, KeyCode::End) => ("End", Action::Pass),
            (_, KeyCode::PageDown) => ("PgDn", Action::Pass),
            (_, KeyCode::PageUp) => ("PgUp", Action::Pass),
            (_, KeyCode::Tab) => ("Tab", Action::Pass),
            _ => return Action::Pass,
        };
        if action != Action::Ignore {
            let number = count.filter(|_| matches!(action, Action::Move(_)));
            self.feedback = Some((Feedback::Command(number, name), now));
        }
        action
    }
}

fn jump(n: u32) -> Action {
    Action::Move(Motion::To(n.saturating_sub(1)))
}

#[cfg(test)]
mod tests {
    use super::{Action::*, *};
    use {KeyCode::*, KeyEventKind::*, KeyModifiers as M};

    fn dec(vi: &mut ViKeys, c: char, m: M, k: KeyEventKind, t: Instant) -> Action {
        vi.decode(KeyEvent::new_with_kind(Char(c), m, k), t)
    }

    fn dec_code(vi: &mut ViKeys, code: KeyCode, m: M, k: KeyEventKind, t: Instant) -> Action {
        vi.decode(KeyEvent::new_with_kind(code, m, k), t)
    }

    #[test]
    fn maps_keys_and_passthrough() {
        let (mut vi, t) = (ViKeys::default(), Instant::now());
        let (n, s, c) = (M::NONE, M::SHIFT, M::CONTROL);
        assert_eq!(
            [
                dec_code(&mut vi, Left, n, Press, t),
                dec_code(&mut vi, Right, n, Press, t),
            ],
            [Key(PageUp), Key(PageDown)]
        );
        let mut p = |ch, m| dec(&mut vi, ch, m, Press, t);
        assert_eq!([p('j', n), p('k', n)], [Key(Down), Key(Up)]);
        assert_eq!([p('h', n), p('l', n)], [Key(PageUp), Key(PageDown)]);
        assert_eq!([p('f', c), p('b', c)], [Key(PageDown), Key(PageUp)]);
        assert_eq!(
            [p('d', c), p('u', c)],
            [HalfPage(PageDown), HalfPage(PageUp)]
        );
        assert_eq!([p('G', s), p('G', n)], [Key(End), Key(End)]);
        assert_eq!(
            [p('/', s), p('/', n), p('i', n)],
            [NewSearch, NewSearch, EditSearch]
        );
        assert_eq!([p('?', s), p('?', n)], [Help, Help]);
        assert_eq!([p('v', n), p('q', n)], [Key(Tab), Quit]);
        assert_eq!([p('r', c), p('R', c | s)], [Pass, Pass]);
        assert_eq!([p('j', M::ALT), p('q', M::SUPER)], [Pass, Pass]);
        assert_eq!([p('g', M::META), p('d', n), p('p', n)], [Pass, Pass, Pass]);
    }

    #[test]
    fn numeric_prefix_expires_and_large_counts_do_not_wrap() {
        let (mut vi, t) = (ViKeys::default(), Instant::now());
        for ch in "12g".chars() {
            assert_eq!(dec(&mut vi, ch, M::NONE, Press, t), Ignore);
        }
        assert_eq!(vi.pending(t), Some(Prefix::G(Some(12))));
        let t = t + KEY_TIMEOUT;
        assert!(vi.expire(t));
        assert_eq!(dec(&mut vi, 'g', M::NONE, Press, t), Ignore);
        assert_eq!(vi.pending(t), Some(Prefix::G(None)));
        for _ in 0..30 {
            assert_eq!(dec(&mut vi, '9', M::NONE, Press, t), Ignore);
        }
        assert_eq!(
            dec(&mut vi, 'G', M::SHIFT, Press, t),
            Move(Motion::To(u32::MAX - 1))
        );
        assert_eq!(vi.pending(t), None);
        assert!(vi.expire(t + KEY_TIMEOUT));
        assert_eq!(vi.feedback(t + KEY_TIMEOUT), None);
    }

    #[test]
    fn prefixes_repeat_and_release() {
        let (mut vi, t) = (ViKeys::default(), Instant::now());
        let (n, s, c) = (M::NONE, M::SHIFT, M::CONTROL);
        let ms = |d| t + Duration::from_millis(d);
        assert_eq!(dec(&mut vi, 'g', n, Press, ms(0)), Ignore);
        assert_eq!(vi.pending(ms(10)), Some(Prefix::G(None)));
        assert_eq!(vi.remaining(ms(250)), Some(Duration::from_millis(750)));
        assert_eq!(dec(&mut vi, 'g', n, Release, ms(10)), Ignore);
        assert_eq!(dec(&mut vi, 'g', n, Repeat, ms(20)), Ignore);
        assert_eq!(dec(&mut vi, 'g', n, Press, ms(999)), Key(Home));
        assert_eq!(vi.pending(ms(999)), None);
        assert_eq!(dec(&mut vi, 'g', n, Press, ms(0)), Ignore);
        assert_eq!(dec(&mut vi, 'y', n, Press, ms(100)), Ignore);
        assert_eq!(dec(&mut vi, 'y', n, Press, ms(200)), Key(Enter));
        assert_eq!(dec(&mut vi, 'g', n, Press, ms(0)), Ignore);
        assert_eq!(dec(&mut vi, 'g', n, Press, ms(1000)), Ignore);
        assert_eq!(dec(&mut vi, 'x', n, Press, ms(1050)), Pass);
        assert_eq!(dec(&mut vi, 'g', n, Press, ms(1100)), Ignore);
        assert_eq!(dec_code(&mut vi, Esc, n, Press, ms(1500)), Ignore);
        assert_eq!(vi.pending(ms(1500)), None);
        assert_eq!(dec_code(&mut vi, Esc, n, Press, ms(1600)), Pass);
        assert_eq!(dec(&mut vi, 'y', n, Press, ms(2000)), Ignore);
        assert_eq!(dec_code(&mut vi, Esc, n, Press, ms(3000)), Pass);
        assert_eq!(dec(&mut vi, 'g', n, Press, ms(3100)), Ignore);
        assert!(!vi.expire(ms(4099)));
        assert!(vi.expire(ms(4100)));
        assert_eq!(vi.pending(ms(4100)), None);
        vi.clear();
        assert_eq!(dec(&mut vi, 'g', n, Press, ms(4200)), Ignore);
        assert_eq!(dec(&mut vi, 'j', n, Repeat, t), Key(Down));
        assert_eq!(dec(&mut vi, 'd', c, Repeat, t), HalfPage(PageDown));
        for (ch, m) in [('G', s), ('/', n), ('i', n), ('?', s), ('v', n), ('q', n)] {
            assert_eq!(dec(&mut vi, ch, m, Repeat, t), Ignore);
        }
    }
}
