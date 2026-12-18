use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

const PREFIX_TIMEOUT: Duration = Duration::from_millis(1000);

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
}

#[derive(Default)]
pub(super) struct ViKeys {
    pending: Option<(char, Instant)>,
}

impl ViKeys {
    pub(super) fn clear(&mut self) {
        self.pending = None;
    }

    pub(super) fn pending(&self, now: Instant) -> Option<char> {
        self.pending_remaining(now).map(|(ch, _)| ch)
    }

    pub(super) fn pending_remaining(&self, now: Instant) -> Option<(char, Duration)> {
        let (ch, at) = self.pending?;
        let elapsed = now.checked_duration_since(at)?;
        let remaining = PREFIX_TIMEOUT.checked_sub(elapsed)?;
        (!remaining.is_zero()).then_some((ch, remaining))
    }

    pub(super) fn expire(&mut self, now: Instant) -> bool {
        if self.pending.is_some() && self.pending_remaining(now).is_none() {
            self.pending = None;
            true
        } else {
            false
        }
    }

    pub(super) fn decode(&mut self, key: KeyEvent, now: Instant) -> Action {
        use KeyCode::Char;

        if key.kind == KeyEventKind::Release {
            return Action::Ignore;
        }
        let repeat = key.kind == KeyEventKind::Repeat;
        let oneshot = |a| if repeat { Action::Ignore } else { a };
        let active = self.pending.take().filter(|&(_, at)| {
            now.checked_duration_since(at)
                .is_some_and(|d| d < PREFIX_TIMEOUT)
        });
        let prefix = active.map(|(p, _)| p);

        if key.code == KeyCode::Esc && prefix.is_some() {
            return Action::Ignore;
        }

        match (key.modifiers, key.code) {
            (KeyModifiers::CONTROL, Char('f')) => Action::Key(KeyCode::PageDown),
            (KeyModifiers::CONTROL, Char('b')) => Action::Key(KeyCode::PageUp),
            (KeyModifiers::CONTROL, Char('d')) => Action::HalfPage(KeyCode::PageDown),
            (KeyModifiers::CONTROL, Char('u')) => Action::HalfPage(KeyCode::PageUp),
            (KeyModifiers::NONE, Char(ch @ ('g' | 'y'))) if repeat => {
                self.pending = active.filter(|&(p, _)| p == ch);
                Action::Ignore
            }
            (KeyModifiers::NONE, Char('g')) if prefix == Some('g') => Action::Key(KeyCode::Home),
            (KeyModifiers::NONE, Char('y')) if prefix == Some('y') => Action::Key(KeyCode::Enter),
            (KeyModifiers::NONE, Char(ch @ ('g' | 'y'))) => {
                self.pending = Some((ch, now));
                Action::Ignore
            }
            (KeyModifiers::NONE, Char('j')) => Action::Key(KeyCode::Down),
            (KeyModifiers::NONE, Char('k')) => Action::Key(KeyCode::Up),
            (KeyModifiers::NONE, Char('h') | KeyCode::Left) => Action::Key(KeyCode::PageUp),
            (KeyModifiers::NONE, Char('l') | KeyCode::Right) => Action::Key(KeyCode::PageDown),
            (KeyModifiers::NONE | KeyModifiers::SHIFT, Char('G')) => {
                oneshot(Action::Key(KeyCode::End))
            }
            (KeyModifiers::NONE | KeyModifiers::SHIFT, Char('/')) => oneshot(Action::NewSearch),
            (KeyModifiers::NONE, Char('i')) => oneshot(Action::EditSearch),
            (KeyModifiers::NONE | KeyModifiers::SHIFT, Char('?')) => oneshot(Action::Help),
            (KeyModifiers::NONE, Char('v')) => oneshot(Action::Key(KeyCode::Tab)),
            (KeyModifiers::NONE, Char('q')) => oneshot(Action::Quit),
            _ => Action::Pass,
        }
    }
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
    fn prefixes_repeat_and_release() {
        let (mut vi, t) = (ViKeys::default(), Instant::now());
        let (n, s, c) = (M::NONE, M::SHIFT, M::CONTROL);
        let ms = |d| t + Duration::from_millis(d);
        assert_eq!(dec(&mut vi, 'g', n, Press, ms(0)), Ignore);
        assert_eq!(vi.pending(ms(10)), Some('g'));
        assert_eq!(
            vi.pending_remaining(ms(250)),
            Some(('g', Duration::from_millis(750)))
        );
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
