#[cfg(test)]
mod tests;
mod vi;
mod view;

use std::{
    collections::VecDeque,
    io::{self, IsTerminal},
    time::{Duration, Instant},
};

use clap::Args as ClapArgs;
use crossterm::{
    cursor,
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    style::ResetColor,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use uclip_core::{
    AppError, ClipKind, ClipPayload, CoreService, ErrorCode, HistoryItem, HistoryPage, HistoryQuery,
};
use unicode_segmentation::UnicodeSegmentation;
use vi::{Action, ViKeys};
use view::{sanitize_single_line, TextView};

use crate::{
    history,
    i18n::{self, messages, text},
    image_preview::{Graphics, ImagePreview},
};

const MAX_PAGE_SIZE: u32 = 1000;
const COALESCE_IDLE: Duration = Duration::from_millis(35);
const COALESCE_MAX: Duration = Duration::from_millis(80);

#[derive(ClapArgs)]
pub struct Args {
    #[arg(help = text(messages::INTERACTIVE_QUERY))]
    query: Option<String>,
    #[arg(help = text(messages::SELECT_COLLECTION), long)]
    collection: Option<String>,
    #[arg(long, help = text(messages::REGEX))]
    regex: bool,
    #[arg(long, conflicts_with = "print_text", help = text(messages::PRINT_ID))]
    print_id: bool,
    #[arg(long, help = text(messages::PRINT_TEXT))]
    print_text: bool,
    #[arg(long, conflicts_with = "no_vi", help = text(messages::INTERACTIVE_VI))]
    vi: bool,
    #[arg(long, help = text(messages::INTERACTIVE_NO_VI))]
    no_vi: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectAction {
    Copy,
    PrintId,
    PrintText,
    ShellPrompt,
}

enum InputMode {
    Direct,
    Normal(ViKeys),
    Search,
}

impl Args {
    fn input_mode(&self) -> InputMode {
        if self.no_vi {
            InputMode::Direct
        } else {
            InputMode::Normal(ViKeys::default())
        }
    }

    fn select_action(&self) -> SelectAction {
        if self.print_id {
            SelectAction::PrintId
        } else if self.print_text {
            SelectAction::PrintText
        } else if !io::stdout().is_terminal()
            && std::env::var_os("UCLIP_SHELL_PROMPT").is_some_and(|value| value == "1")
        {
            SelectAction::ShellPrompt
        } else {
            SelectAction::Copy
        }
    }
}

pub fn ensure_terminal(args: &Args) -> Result<(), AppError> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        i18n::notice(messages::INTERACTIVE_TTY_REQUIRED);
        return Err(crate::invalid());
    }
    if args.print_text && io::stdout().is_terminal() {
        i18n::notice(messages::INTERACTIVE_PRINT_TEXT_REDIRECT_REQUIRED);
        return Err(crate::invalid());
    }
    Ok(())
}

pub async fn run(core: &CoreService, args: Args) -> Result<(), AppError> {
    let mode = args.input_mode();
    let action = args.select_action();
    let collection_label = args.collection.as_deref().map(sanitize_single_line);
    let collection_id = history::collection_id(core, args.collection).await?;
    let initial_size = terminal_size();

    let outcome = {
        let _guard = TerminalGuard::enter()?;
        let mut state = PickerState::new(
            mode,
            args.query.unwrap_or_default(),
            args.regex,
            action,
            collection_id,
            collection_label,
            initial_size,
        );
        let mut events = CrosstermEvents::default();
        run_session(core, &mut state, &mut events, |state, redraw| {
            let mut out = io::stderr().lock();
            match redraw {
                Redraw::Full => state.render(&mut out),
                Redraw::Status => state.render_status(&mut out),
            }
        })
        .await
    }?;

    match outcome {
        Outcome::Cancel => Ok(()),
        Outcome::PrintId(id) => history::output(id.as_bytes(), true),
        Outcome::PrintText(text) => history::output(text.as_bytes(), false),
        Outcome::Copy { id, payload } => history::publish_record(core, id, payload).await,
    }
}

fn terminal_size() -> (u16, u16) {
    terminal::size()
        .ok()
        .filter(|&(cols, rows)| cols > 0 && rows > 0)
        .unwrap_or((80, 24))
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self, AppError> {
        terminal::enable_raw_mode().map_err(|_| crate::unavailable())?;
        let guard = Self;
        crossterm::execute!(io::stderr(), EnterAlternateScreen, cursor::Hide)
            .map_err(|_| crate::unavailable())?;
        // Not supported by legacy Windows consoles.
        let _ = crossterm::execute!(io::stderr(), EnableBracketedPaste);
        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = crossterm::execute!(
            io::stderr(),
            ResetColor,
            cursor::Show,
            DisableBracketedPaste,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}

trait EventSource {
    fn read_event(&mut self) -> io::Result<Event>;
    fn poll_event(&mut self, timeout: Duration) -> io::Result<bool>;
    fn prepare_image(&mut self, _image: &mut ImagePreview) {}
}

#[derive(Default)]
struct CrosstermEvents {
    queued: VecDeque<Event>,
    graphics: Option<Graphics>,
}

impl EventSource for CrosstermEvents {
    fn read_event(&mut self) -> io::Result<Event> {
        self.queued.pop_front().map_or_else(event::read, Ok)
    }

    fn poll_event(&mut self, timeout: Duration) -> io::Result<bool> {
        Ok(!self.queued.is_empty() || event::poll(timeout)?)
    }

    fn prepare_image(&mut self, image: &mut ImagePreview) {
        image.graphics = *self
            .graphics
            .get_or_insert_with(|| Graphics::picker(&mut self.queued));
    }
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Cancel,
    PrintId(String),
    PrintText(String),
    Copy { id: String, payload: ClipPayload },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notice {
    InvalidRegex,
    InvalidQuery,
    QueryTimeout,
    ConflictRefreshed,
    SelectionLost,
    Refreshed,
}

impl Notice {
    fn message(self) -> &'static str {
        match self {
            Self::InvalidRegex => text(messages::INTERACTIVE_INVALID_REGEX),
            Self::InvalidQuery => text(messages::INTERACTIVE_INVALID_QUERY),
            Self::QueryTimeout => text(messages::INTERACTIVE_QUERY_TIMEOUT),
            Self::ConflictRefreshed => text(messages::INTERACTIVE_CONFLICT_REFRESHED),
            Self::SelectionLost => text(messages::INTERACTIVE_SELECTION_LOST),
            Self::Refreshed => text(messages::INTERACTIVE_REFRESHED),
        }
    }

    fn is_warning(self) -> bool {
        !matches!(self, Self::Refreshed)
    }
}

struct PickerState {
    mode: InputMode,
    query: String,
    cursor: usize, // byte offset, always on a UTF-8 boundary
    regex: bool,
    action: SelectAction,
    collection_id: Option<String>,
    collection_label: Option<String>,
    size: (u16, u16),
    // Absolute index within the filtered results. Only its page is in memory.
    position: u32,
    selected_id: Option<String>,
    page: Option<HistoryPage>,
    side: Option<TextView>,
    detail: Option<TextView>,
    help: Option<TextView>,
    notice: Option<Notice>,
}

impl PickerState {
    fn new(
        mode: InputMode,
        query: String,
        regex: bool,
        action: SelectAction,
        collection_id: Option<String>,
        collection_label: Option<String>,
        size: (u16, u16),
    ) -> Self {
        Self {
            mode,
            cursor: query.len(),
            query,
            regex,
            action,
            collection_id,
            collection_label,
            size,
            position: 0,
            selected_id: None,
            page: None,
            side: None,
            detail: None,
            help: None,
            notice: None,
        }
    }

    fn page_size(&self) -> u32 {
        u32::from(self.size.1.saturating_sub(3)).clamp(1, MAX_PAGE_SIZE)
    }

    fn offset(&self) -> u32 {
        self.position / self.page_size() * self.page_size()
    }

    fn selected_item(&self) -> Option<&HistoryItem> {
        let id = self.selected_id.as_deref()?;
        self.page
            .as_ref()?
            .items
            .get((self.position - self.offset()) as usize)
            .filter(|item| item.id == id)
    }

    fn effective_action(&self) -> SelectAction {
        match self.action {
            SelectAction::ShellPrompt => match self.selected_item().map(|item| item.kind) {
                Some(ClipKind::Image | ClipKind::Files) => SelectAction::Copy,
                _ => SelectAction::PrintText,
            },
            action => action,
        }
    }

    fn query_for(&self, offset: u32, revision: String) -> HistoryQuery {
        HistoryQuery {
            query: self.query.clone(),
            regex: self.regex,
            kind: (self.action == SelectAction::PrintText).then_some(ClipKind::Text),
            pinned_only: false,
            collection_id: self.collection_id.clone(),
            offset,
            expected_revision: Some(revision),
        }
    }

    async fn fetch_page(
        &self,
        core: &CoreService,
        offset: u32,
        revision: String,
    ) -> Result<HistoryPage, AppError> {
        core.history_window(
            self.query_for(offset, revision),
            false,
            Some(self.page_size()),
        )
        .await
    }

    fn select(&mut self, position: u32) {
        if self.position != position {
            self.side = None;
        }
        self.position = position;
        self.selected_id = self
            .page
            .as_ref()
            .and_then(|page| page.items.get((position - self.offset()) as usize))
            .map(|item| item.id.clone());
    }

    async fn load(&mut self, core: &CoreService) -> Result<(), AppError> {
        let revision = match &self.page {
            Some(page) => page.revision.clone(),
            None => core.history_revision().await?,
        };
        let page = self.fetch_page(core, self.offset(), revision).await?;
        let initial = self.page.is_none();
        self.page = Some(page);
        if initial {
            self.select(self.position);
        }
        Ok(())
    }

    async fn refresh(
        &mut self,
        core: &CoreService,
        notice: Option<Notice>,
    ) -> Result<(), AppError> {
        self.clear_vi_feedback();
        self.side = None;
        self.detail = None;
        // A changed query starts a new result set, even if the first load races a write.
        let Some(notice) = notice else {
            self.page = None;
            self.position = 0;
            self.selected_id = None;
            self.notice = None;
            return self.load(core).await;
        };

        let revision = core.history_revision().await?;
        let position = match &self.selected_id {
            Some(_)
                if self
                    .page
                    .as_ref()
                    .is_some_and(|page| page.revision == revision) =>
            {
                Some(self.position)
            }
            Some(id) => {
                core.history_position(self.query_for(0, revision.clone()), false, id.clone())
                    .await?
            }
            None if self.notice == Some(Notice::SelectionLost) => None,
            None => Some(0),
        };
        let step = self.page_size();
        let offset = position.unwrap_or(0) / step * step;
        let page = self.fetch_page(core, offset, revision).await?;
        self.page = Some(page);
        if let Some(position) = position {
            self.select(position);
            self.notice = Some(notice);
        } else {
            self.position = 0;
            self.selected_id = None;
            self.notice = Some(Notice::SelectionLost);
        }
        Ok(())
    }

    async fn navigate(&mut self, core: &CoreService, motion: Motion) -> Result<(), AppError> {
        let height = self.page_size();
        if let Some(detail) = &mut self.detail {
            detail.scroll = motion.apply(detail.scroll, detail.max_scroll(height));
        } else if let Some(page) = &self.page {
            if page.total == 0 {
                return Ok(());
            }
            let next = motion.apply(self.position, page.total - 1);
            let offset = next / height * height;
            // Commit the move only after the read succeeds. A conflict must restore
            // the item the user actually saw, even when crossing a page boundary.
            if offset != self.offset() {
                self.page = Some(self.fetch_page(core, offset, page.revision.clone()).await?);
            }
            self.select(next);
            self.notice = None;
        }
        Ok(())
    }

    async fn resize(&mut self, core: &CoreService, size: (u16, u16)) -> Result<(), AppError> {
        let old = self.page_size();
        self.size = size;
        let step = self.page_size();
        // A resize can cross the split threshold even while help is open.
        self.side = None;
        if let Some(detail) = &mut self.detail {
            detail.rewrap(size.0, step);
        }
        if let Some(help) = &mut self.help {
            help.rewrap(size.0, step);
        }
        if old != step && self.page.is_some() {
            self.load(core).await?;
        }
        Ok(())
    }

    fn pending_side(&self) -> Option<(u16, bool)> {
        if self.side.is_some() {
            return None;
        }
        Some((
            self.split_layout()?.right_cols,
            self.selected_item()?.kind == ClipKind::Image,
        ))
    }

    async fn load_preview(
        &self,
        core: &CoreService,
        side_width: Option<u16>,
    ) -> Result<Option<TextView>, AppError> {
        let (Some(item), Some(page)) = (self.selected_item(), &self.page) else {
            return Ok(None);
        };
        let payload = core
            .read_clip_in_history(item.id.clone(), Some(page.revision.clone()))
            .await?;
        let search = (!self.query.is_empty()).then_some((self.query.as_str(), self.regex));
        TextView::preview(
            item,
            payload,
            search,
            side_width.unwrap_or(self.size.0),
            self.page_size(),
            side_width.is_some(),
        )
        .map(Some)
    }

    async fn toggle_detail(&mut self, core: &CoreService) -> Result<(), AppError> {
        if self.detail.take().is_some() {
            return Ok(());
        }
        self.side = None;
        self.detail = self.load_preview(core, None).await?;
        if self.detail.is_some() {
            self.notice = None;
        }
        Ok(())
    }

    async fn confirm(&self, core: &CoreService) -> Result<Option<Outcome>, AppError> {
        let (Some(item), Some(page)) = (self.selected_item(), &self.page) else {
            return Ok(None);
        };
        let id = item.id.clone();
        if self.action == SelectAction::PrintId {
            verify_revision(core, page).await?;
            return Ok(Some(Outcome::PrintId(id)));
        }
        let payload = core
            .clipboard_payload(
                vec![id.clone()],
                Some(page.revision.clone()),
                Some(item.revision.clone()),
                Vec::new(),
            )
            .await?;
        if self.effective_action() == SelectAction::PrintText {
            let ClipPayload::Text(text) = payload else {
                return Err(AppError::new(ErrorCode::Conflict));
            };
            return Ok(Some(Outcome::PrintText(text)));
        }
        Ok(Some(Outcome::Copy { id, payload }))
    }
}

async fn verify_revision(core: &CoreService, page: &HistoryPage) -> Result<(), AppError> {
    if core.history_revision().await? != page.revision {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Motion {
    Up(u32),
    Down(u32),
    To(u32),
}

impl Motion {
    fn from_key(key: KeyCode, step: u32) -> Option<Self> {
        match key {
            KeyCode::Up => Some(Self::Up(1)),
            KeyCode::Down => Some(Self::Down(1)),
            KeyCode::PageUp => Some(Self::Up(step)),
            KeyCode::PageDown => Some(Self::Down(step)),
            KeyCode::Home => Some(Self::To(0)),
            KeyCode::End => Some(Self::To(u32::MAX)),
            _ => None,
        }
    }

    fn apply(self, current: u32, last: u32) -> u32 {
        match self {
            Self::Up(n) => current.saturating_sub(n),
            Self::Down(n) => current.saturating_add(n).min(last),
            Self::To(index) => index.min(last),
        }
    }
}

fn control(key: &KeyEvent, character: char) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT)
        && matches!(key.code, KeyCode::Char(c) if c.eq_ignore_ascii_case(&character))
}

impl PickerState {
    pub(super) fn can_edit(&self) -> bool {
        self.help.is_none() && self.detail.is_none() && !matches!(self.mode, InputMode::Normal(_))
    }

    pub(super) fn vi_feedback(&self) -> Option<vi::Feedback> {
        if self.help.is_some() {
            return None;
        }
        match &self.mode {
            InputMode::Normal(keys) => keys.feedback(Instant::now()),
            _ => None,
        }
    }

    fn vi_feedback_timeout(&self, now: Instant) -> Option<Duration> {
        if self.help.is_some() {
            return None;
        }
        match &self.mode {
            InputMode::Normal(keys) => keys.remaining(now),
            _ => None,
        }
    }

    fn clear_vi_feedback(&mut self) {
        if let InputMode::Normal(keys) = &mut self.mode {
            keys.clear();
        }
    }

    fn expire_vi_feedback(&mut self, now: Instant) -> bool {
        match &mut self.mode {
            InputMode::Normal(keys) => keys.expire(now),
            _ => false,
        }
    }

    fn open_help(&mut self) {
        self.clear_vi_feedback();
        self.help = Some(TextView::help(
            &self.mode,
            self.action,
            self.size.0,
            self.page_size(),
        ));
    }

    fn handle_help(&mut self, k: KeyEvent) -> Option<Outcome> {
        if control(&k, 'c') {
            return Some(Outcome::Cancel);
        }
        let close = k.kind != KeyEventKind::Repeat
            && matches!(
                (k.modifiers, k.code),
                (_, KeyCode::Esc | KeyCode::F(1))
                    | (KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::Char('?'))
                    | (KeyModifiers::NONE, KeyCode::Char('q'))
            );
        if close {
            self.help = None;
            return None;
        }
        let height = self.page_size();
        let Some(help) = &mut self.help else {
            return None;
        };
        let half = (height / 2).max(1);
        let (key, step) = match (k.modifiers, k.code) {
            (KeyModifiers::NONE, KeyCode::Char('j')) => (KeyCode::Down, height),
            (KeyModifiers::NONE, KeyCode::Char('k')) => (KeyCode::Up, height),
            (KeyModifiers::NONE, KeyCode::Char('h') | KeyCode::Left)
            | (KeyModifiers::CONTROL, KeyCode::Char('b')) => (KeyCode::PageUp, height),
            (KeyModifiers::NONE, KeyCode::Char('l') | KeyCode::Right)
            | (KeyModifiers::CONTROL, KeyCode::Char('f')) => (KeyCode::PageDown, height),
            (KeyModifiers::CONTROL, KeyCode::Char('u')) => (KeyCode::PageUp, half),
            (KeyModifiers::CONTROL, KeyCode::Char('d')) => (KeyCode::PageDown, half),
            (KeyModifiers::NONE, KeyCode::Char('g')) => (KeyCode::Home, height),
            (KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::Char('G')) => {
                (KeyCode::End, height)
            }
            (_, code) => (code, height),
        };
        if let Some(motion) = Motion::from_key(key, step) {
            help.scroll = motion.apply(help.scroll, help.max_scroll(height));
        }
        None
    }

    fn cancelled(&self, ev: &Event) -> bool {
        let Event::Key(k) = ev else { return false };
        if k.kind == KeyEventKind::Release {
            return false;
        }
        control(k, 'c')
            || (k.code == KeyCode::Esc
                && self.help.is_none()
                && self.detail.is_none()
                && self.query.is_empty()
                && match &self.mode {
                    InputMode::Direct => true,
                    InputMode::Normal(keys) => keys.pending(Instant::now()).is_none(),
                    InputMode::Search => false,
                })
    }

    fn previous_boundary(&self) -> usize {
        self.query[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next_boundary(&self) -> usize {
        self.cursor
            + self.query[self.cursor..]
                .graphemes(true)
                .next()
                .map_or(0, str::len)
    }

    // Keep editing separate from execution so Enter always sees the latest query.
    fn edit(&mut self, ev: &Event) -> bool {
        if !self.can_edit() {
            return false;
        }
        match ev {
            Event::Paste(value) => {
                let value = value.replace("\r\n", "\n").replace(['\n', '\r', '\t'], " ");
                self.query.insert_str(self.cursor, &value);
                self.cursor += value.len();
            }
            Event::Key(k) if control(k, 'u') => {
                self.query.clear();
                self.cursor = 0;
            }
            Event::Key(k) => match k.code {
                // Windows can report AltGr input as Ctrl+Alt.
                KeyCode::Char(c)
                    if !c.is_control()
                        && k.modifiers.contains(KeyModifiers::CONTROL)
                            == k.modifiers.contains(KeyModifiers::ALT) =>
                {
                    self.query.insert(self.cursor, c);
                    self.cursor += c.len_utf8();
                }
                KeyCode::Backspace if self.cursor > 0 => {
                    let start = self.previous_boundary();
                    self.query.replace_range(start..self.cursor, "");
                    self.cursor = start;
                }
                KeyCode::Delete if self.cursor < self.query.len() => {
                    self.query
                        .replace_range(self.cursor..self.next_boundary(), "");
                }
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    async fn handle(&mut self, core: &CoreService, ev: Event) -> Result<Option<Outcome>, AppError> {
        let Event::Key(k) = ev else {
            self.clear_vi_feedback();
            if let Event::Resize(w, h) = ev {
                self.resize(core, (w, h)).await?;
            }
            return Ok(None);
        };
        if k.kind == KeyEventKind::Release {
            return Ok(None);
        }
        if control(&k, 'c') {
            return Ok(Some(Outcome::Cancel));
        }
        if self.help.is_some() {
            return Ok(self.handle_help(k));
        }
        if k.code == KeyCode::F(1) {
            if k.kind != KeyEventKind::Repeat {
                self.open_help();
            }
            return Ok(None);
        }
        if matches!(self.mode, InputMode::Direct)
            && self.detail.is_some()
            && matches!(
                (k.modifiers, k.code),
                (KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::Char('?'))
            )
        {
            if k.kind != KeyEventKind::Repeat {
                self.open_help();
            }
            return Ok(None);
        }
        let mut code = k.code;
        let height = self.page_size();
        let mut step = self
            .detail
            .as_ref()
            .map_or(height, |view| view.visible_rows(height));
        match &mut self.mode {
            InputMode::Normal(keys) => match keys.decode(k, Instant::now()) {
                Action::Pass => {}
                Action::Ignore => return Ok(None),
                Action::Help => {
                    self.open_help();
                    return Ok(None);
                }
                Action::Quit => {
                    if self.detail.take().is_some() {
                        return Ok(None);
                    }
                    return Ok(Some(Outcome::Cancel));
                }
                Action::Key(mapped) => code = mapped,
                Action::Move(motion) => {
                    self.navigate(core, motion).await?;
                    return Ok(None);
                }
                Action::NewSearch => {
                    self.detail = None;
                    self.mode = InputMode::Search;
                    let had_query = !self.query.is_empty();
                    self.query.clear();
                    self.cursor = 0;
                    if had_query || self.page.is_none() {
                        self.refresh(core, None).await?;
                    }
                    return Ok(None);
                }
                Action::EditSearch => {
                    self.detail = None;
                    self.mode = InputMode::Search;
                    self.cursor = self.query.len();
                    return Ok(None);
                }
                Action::HalfPage(mapped) => {
                    code = mapped;
                    step = (step / 2).max(1);
                }
            },
            // In the shell, Enter accepts the current match directly. No match keeps search open.
            InputMode::Search
                if matches!(code, KeyCode::Esc | KeyCode::Tab | KeyCode::BackTab)
                    || (code == KeyCode::Enter
                        && matches!(self.action, SelectAction::Copy | SelectAction::PrintId)) =>
            {
                self.mode = InputMode::Normal(ViKeys::default());
                if matches!(code, KeyCode::Enter | KeyCode::Esc) {
                    return Ok(None);
                }
            }
            _ => {}
        }
        match code {
            _ if control(&k, 'r') => self.refresh(core, Some(Notice::Refreshed)).await?,
            KeyCode::Esc => {
                if self.detail.take().is_some() {
                    return Ok(None);
                }
                if !self.query.is_empty() {
                    self.query.clear();
                    self.cursor = 0;
                    self.refresh(core, None).await?;
                    return Ok(None);
                }
                return Ok(Some(Outcome::Cancel));
            }
            KeyCode::Left if self.can_edit() => self.cursor = self.previous_boundary(),
            KeyCode::Right if self.can_edit() => self.cursor = self.next_boundary(),
            KeyCode::Tab | KeyCode::BackTab => self.toggle_detail(core).await?,
            KeyCode::Enter if !self.too_small() => return self.confirm(core).await,
            // After a lost selection, the first arrow key selects the first item.
            KeyCode::Up | KeyCode::Down if self.selected_id.is_none() => {
                self.navigate(core, Motion::To(0)).await?;
            }
            _ => {
                if let Some(motion) = Motion::from_key(code, step) {
                    self.navigate(core, motion).await?;
                }
            }
        }
        Ok(None)
    }

    async fn recover(&mut self, core: &CoreService, mut error: AppError) -> Result<(), AppError> {
        if error.code == ErrorCode::Conflict {
            for _ in 0..3 {
                match self.refresh(core, Some(Notice::ConflictRefreshed)).await {
                    Ok(()) => return Ok(()),
                    Err(err) if err.code == ErrorCode::Conflict => error = err,
                    Err(err) => {
                        error = err;
                        break;
                    }
                }
            }
        }
        self.notice = Some(match error.code {
            ErrorCode::InvalidPattern if self.regex => Notice::InvalidRegex,
            ErrorCode::InvalidPattern => Notice::InvalidQuery,
            ErrorCode::QueryTimeout => Notice::QueryTimeout,
            _ => return Err(error),
        });
        self.page = None;
        self.selected_id = None;
        self.side = None;
        self.detail = None;
        self.position = 0;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Redraw {
    Full,
    Status,
}

async fn run_session(
    core: &CoreService,
    state: &mut PickerState,
    events: &mut impl EventSource,
    mut draw: impl FnMut(&PickerState, Redraw) -> io::Result<()>,
) -> Result<Outcome, AppError> {
    let mut result = state.load(core).await.map(|_| None);
    let mut pending = None;
    let mut last_image = None;
    let mut last_feedback = None;
    loop {
        match result {
            Ok(Some(outcome)) => return Ok(outcome),
            Ok(None) => {}
            Err(error) => {
                if error.code == ErrorCode::Conflict {
                    // Already queued keys (notably PageDown + Enter) refer to the old page.
                    // Keep cancellation and resize events while invalidating that selection.
                    pending = None;
                    while events
                        .poll_event(Duration::ZERO)
                        .map_err(|_| crate::unavailable())?
                    {
                        let ev = events.read_event().map_err(|_| crate::unavailable())?;
                        if state.cancelled(&ev) {
                            return Ok(Outcome::Cancel);
                        }
                        if let Event::Resize(w, h) = ev {
                            state.size = (w, h);
                        }
                    }
                }
                state.recover(core, error).await?;
            }
        }
        let mut scrolling = false;
        if pending.is_none() {
            if let Some((width, is_image)) = state.pending_side() {
                if is_image {
                    // Paint the list immediately, but don't decode images
                    // scrolled past while a navigation key is repeating.
                    draw(state, Redraw::Full).map_err(|_| crate::unavailable())?;
                    last_image = None;
                    scrolling = events
                        .poll_event(COALESCE_IDLE)
                        .map_err(|_| crate::unavailable())?;
                }
                if !scrolling {
                    match state.load_preview(core, Some(width)).await {
                        Ok(view) => state.side = view,
                        Err(error) if error.code == ErrorCode::Conflict => {
                            result = Err(error);
                            continue;
                        }
                        // An inaccessible record must not prevent navigation.
                        Err(_) => {}
                    }
                }
            }
        }
        // Skip unchanged rasters at scroll boundaries. A new side image
        // always follows a list-only frame, even for adjacent image records.
        let image = state.image_scroll().map(|scroll| {
            (
                state.detail.is_some(),
                scroll,
                state.can_edit().then_some(state.cursor),
                state.notice,
            )
        });
        let feedback = state.vi_feedback();
        if !scrolling && (image.is_none() || image != last_image) {
            if let Some(image) = state
                .help
                .as_mut()
                .or(state.detail.as_mut())
                .or(state.side.as_mut())
                .and_then(|view| view.image.as_mut())
            {
                events.prepare_image(image);
            }
            draw(state, Redraw::Full).map_err(|_| crate::unavailable())?;
        } else if !scrolling && feedback != last_feedback {
            // Entering or clearing a command doesn't change the preview raster.
            draw(state, Redraw::Status).map_err(|_| crate::unavailable())?;
        }
        last_feedback = feedback;
        last_image = image;
        let original = state.query.clone();
        let mut started: Option<Instant> = None;
        loop {
            if let Some(start) = started {
                let wait = COALESCE_IDLE.min(COALESCE_MAX.saturating_sub(start.elapsed()));
                if wait.is_zero() || !events.poll_event(wait).map_err(|_| crate::unavailable())? {
                    break;
                }
            } else if pending.is_none() {
                let now = Instant::now();
                if state.expire_vi_feedback(now) {
                    break;
                }
                if let Some(wait) = state.vi_feedback_timeout(now) {
                    if !events.poll_event(wait).map_err(|_| crate::unavailable())? {
                        state.clear_vi_feedback();
                        break;
                    }
                }
            }
            let ev = match pending.take() {
                Some(ev) => ev,
                None => events.read_event().map_err(|_| crate::unavailable())?,
            };
            if matches!(&ev, Event::Key(k) if k.kind == KeyEventKind::Release) {
                continue;
            }
            if state.cancelled(&ev) {
                return Ok(Outcome::Cancel);
            }
            if state.edit(&ev) {
                started.get_or_insert_with(Instant::now);
            } else {
                pending = Some(ev);
                break;
            }
        }
        result = if state.query != original {
            state.refresh(core, None).await.map(|_| None)
        } else if let Some(event) = pending.take() {
            // A resize can change the pixel geometry even at the same grid size.
            if !matches!(event, Event::Key(_)) {
                last_image = None;
            }
            state.handle(core, event).await
        } else {
            Ok(None)
        };
    }
}
