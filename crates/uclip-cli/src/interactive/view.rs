use std::{
    io::{self, Write},
    ops::Range,
    time::{Duration, Instant},
};

use crossterm::{
    cursor, queue,
    style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor},
    terminal::{Clear, ClearType},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::image_preview::ImagePreview;

use super::{
    history, i18n, messages, text,
    vi::{Feedback, Prefix},
    ClipKind, ClipPayload, HistoryItem, InputMode, PickerState, SelectAction,
};

const MAX_DETAIL_BYTES: usize = 128 * 1024;
const MAX_DETAIL_LINES: usize = 4096;

fn sanitize(input: &str, multiline: bool) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => continue,
            '\n' if multiline => out.push('\n'),
            '\t' if multiline => out.push_str("    "),
            '\r' | '\n' | '\t' => out.push(' '),
            _ if c.is_control() || is_bidi_control(c) => out.extend(c.escape_unicode()),
            _ => out.push(c),
        }
    }
    out
}

pub(super) fn sanitize_single_line(input: &str) -> String {
    sanitize(input, false)
}

fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

// Measure terminal cells, keeping combining characters and emoji sequences together.
fn fit(value: &str, columns: usize) -> String {
    if value.width() <= columns {
        return value.to_owned();
    }
    let mut remaining = columns.saturating_sub(1);
    let mut line = String::new();
    for cluster in value.graphemes(true) {
        let Some(left) = remaining.checked_sub(cluster.width()) else {
            break;
        };
        remaining = left;
        line.push_str(cluster);
    }
    if columns > 0 {
        line.push('…');
    }
    line
}

fn fit_hints(raw: &str, cols: usize) -> String {
    // Keep complete key/action pairs. Tighten the spacing on narrow screens.
    let parts = raw.split("  ");
    let primary = parts
        .clone()
        .take(5)
        .map(|part| part.width() + 2)
        .sum::<usize>();
    let sep = if primary > cols + 2 { " " } else { "  " };
    let mut line = String::new();
    let mut used = 0;
    for part in parts {
        let width = part.width();
        if used + width > cols {
            break;
        }
        if !line.is_empty() {
            line.push_str(sep);
        }
        line.push_str(part);
        used += width + sep.len();
    }
    if line.is_empty() {
        fit(raw, cols)
    } else {
        line
    }
}

fn kind_label(kind: ClipKind) -> &'static str {
    match kind {
        ClipKind::Text => text(messages::INTERACTIVE_KIND_TEXT),
        ClipKind::Image => text(messages::INTERACTIVE_KIND_IMAGE),
        ClipKind::Files => text(messages::INTERACTIVE_KIND_FILES),
    }
}

fn dimensions(item: &HistoryItem) -> String {
    format!(
        "{} × {}",
        item.width.unwrap_or_default(),
        item.height.unwrap_or_default()
    )
}

fn list_row(item: &HistoryItem, position: u32, width: usize, selected: bool) -> String {
    let marker = if selected { '>' } else { ' ' };
    let tag = kind_label(item.kind);
    let pin = if item.pinned {
        text(messages::INTERACTIVE_PIN_TAG)
    } else {
        ""
    };
    let preview = match item.kind {
        ClipKind::Image => dimensions(item),
        _ => sanitize_single_line(item.match_preview.as_ref().unwrap_or(&item.preview)),
    };
    let pad = if tag.width() < 5 { " " } else { "" };
    format!("{marker} {position:>width$} [{tag}]{pad} {pin}{preview}")
}

fn image_text_rows(height: u32) -> u32 {
    if height <= 3 {
        1
    } else {
        (height / 3).clamp(2, 5)
    }
}

#[derive(Clone, Copy)]
pub(super) struct SplitLayout {
    left_cols: u16,
    divider_x: u16,
    right_x: u16,
    pub(super) right_cols: u16,
}

fn draw_image(
    out: &mut impl Write,
    image: &ImagePreview,
    left: u16,
    text_end: u16,
    bottom: u16,
    cols: u16,
) -> io::Result<()> {
    let remaining = bottom.saturating_sub(text_end);
    let gap = u16::from(remaining >= 3);
    image.draw(out, left, text_end + gap, cols, remaining - gap)
}

// Help and record previews share the same terminal-cell wrapping and scroll limits.
pub(super) struct TextView {
    content: String,
    truncated: bool,
    lines: Vec<String>,
    target: Option<Range<usize>>,
    initial_scroll: u32,
    pub(super) scroll: u32,
    pub(super) image: Option<ImagePreview>,
}

impl TextView {
    pub(super) fn help(mode: &InputMode, action: SelectAction, cols: u16, height: u32) -> Self {
        let (select, shortcuts) = match mode {
            InputMode::Direct => ("Enter", messages::HELP_DIRECT),
            _ => ("yy, Enter", messages::HELP_VI),
        };
        let label = match action {
            SelectAction::Copy => messages::HELP_COPY,
            SelectAction::PrintId => messages::HELP_PRINT,
            SelectAction::PrintText => messages::HELP_PRINT_TEXT,
            SelectAction::ShellPrompt => messages::HELP_SHELL_PROMPT,
        };
        let mut content = format!("{select:15}{}", text(label));
        let search_enter = match (mode, action) {
            (InputMode::Direct, _) => None,
            (_, SelectAction::PrintText) => Some(("Enter", messages::HELP_PRINT_TEXT)),
            (_, SelectAction::ShellPrompt) => Some(("Enter", messages::HELP_SHELL_PROMPT)),
            (_, SelectAction::Copy | SelectAction::PrintId) => {
                Some(("Enter", messages::HELP_KEEP_QUERY))
            }
        };
        for &(keys, label) in shortcuts
            .iter()
            .chain(&search_enter)
            .chain(messages::HELP_EDIT)
        {
            if keys.is_empty() {
                content.push_str("\n\n");
            } else {
                content.push_str(&format!("\n{keys:15}"));
            }
            content.push_str(text(label));
        }
        Self::new(content, false, None, cols, height, None)
    }

    pub(super) fn preview(
        item: &HistoryItem,
        payload: ClipPayload,
        search: Option<(&str, bool)>,
        cols: u16,
        height: u32,
        compact: bool,
    ) -> Result<Self, uclip_core::AppError> {
        let matcher = search.and_then(|(q, regex)| uclip_core::history_pattern(q, !regex).ok());
        let find_match = |value: &str| {
            // Patterns such as a* can produce an empty match at every character.
            let started = Instant::now();
            matcher
                .as_ref()?
                .find_iter(value)
                .take_while(|m| !m.is_empty() || started.elapsed() < Duration::from_millis(50))
                .find(|m| !m.is_empty())
                .map(|m| m.range())
        };
        let modified = sanitize_single_line(&history::modified_at(&item.captured_at));
        let label = if item.kind == ClipKind::Image {
            dimensions(item)
        } else {
            kind_label(item.kind).to_owned()
        };
        let mut content = if compact {
            fit(&format!("{label} · {modified}"), usize::from(cols))
        } else {
            let id = sanitize_single_line(&item.id);
            if item.kind == ClipKind::Image {
                format!("{label} · {modified} · {id}")
            } else {
                format!("{label}  ·  {modified}  ·  {id}\n{}", "-".repeat(32))
            }
        };
        let mut target = None;
        if let Some(note) = &item.note {
            content.push('\n');
            content.push_str(text(messages::INTERACTIVE_DETAIL_NOTE));
            content.push_str(": ");
            target = append_preview(&mut content, note, false, find_match(note));
        }
        if item.kind != ClipKind::Image {
            content.push('\n');
        }
        let mut image = None;
        let mut truncated = false;
        match payload {
            ClipPayload::Text(value) => {
                // Keep the entire body when it fits. Otherwise center the bounded
                // window on the first hit, with extra context near either end.
                let hit = find_match(&value);
                let start = value.ceil_char_boundary(
                    hit.as_ref()
                        .map_or(0, |m| m.start)
                        .saturating_sub(MAX_DETAIL_BYTES / 2)
                        .min(value.len().saturating_sub(MAX_DETAIL_BYTES)),
                );
                let end = value.floor_char_boundary(start + MAX_DETAIL_BYTES);
                truncated = start > 0 || end < value.len();
                if start > 0 {
                    content.push('…');
                }
                target = append_preview(
                    &mut content,
                    &value[start..end],
                    true,
                    hit.map(|m| m.start - start..m.end.min(end) - start),
                )
                .or(target);
            }
            ClipPayload::Files(paths) => {
                for (i, path) in paths.iter().enumerate() {
                    if i > 0 {
                        content.push('\n');
                    }
                    content.push_str(&sanitize_single_line(path));
                }
            }
            ClipPayload::Image {
                width,
                height,
                rgba,
            } => {
                image = Some(ImagePreview::new(width, height, rgba)?);
            }
        }
        Ok(Self::new(content, truncated, target, cols, height, image))
    }

    fn new(
        content: String,
        truncated: bool,
        target: Option<Range<usize>>,
        cols: u16,
        height: u32,
        image: Option<ImagePreview>,
    ) -> Self {
        let mut view = Self {
            content,
            truncated,
            image,
            target,
            lines: Vec::new(),
            initial_scroll: 0,
            scroll: 0,
        };
        view.rewrap(cols, height);
        view
    }

    pub(super) fn visible_rows(&self, height: u32) -> u32 {
        if self.image.is_some() {
            image_text_rows(height)
        } else {
            height
        }
    }

    pub(super) fn max_scroll(&self, height: u32) -> u32 {
        (self.lines.len() as u32).saturating_sub(self.visible_rows(height))
    }

    pub(super) fn rewrap(&mut self, cols: u16, height: u32) {
        let width = usize::from(cols.max(1));
        let mut lines = Vec::new();
        let mut truncated = self.truncated;
        let mut hit_line = 0;
        let mut offset = 0;
        let target_start = self.target.as_ref().map(|hit| hit.start);
        let target_width = self.target.as_ref().map_or(0, |hit| {
            self.content[hit.clone()]
                .split('\n')
                .next()
                .unwrap_or_default()
                .width()
        });
        // Keep a bounded slice of actual wrapped lines. Estimating this from
        // byte counts can hide the match in CJK, escaped or multiline text.
        let mut emit = |start: usize, end: usize| {
            if target_start.is_some_and(|target| target >= start) {
                hit_line = lines.len();
            }
            if lines.len() == MAX_DETAIL_LINES {
                truncated = true;
                if hit_line < MAX_DETAIL_LINES - 1 {
                    return false;
                }
                lines.drain(..MAX_DETAIL_LINES / 2);
                hit_line -= MAX_DETAIL_LINES / 2;
            }
            lines.push(&self.content[start..end]);
            true
        };
        'outer: for (line_idx, raw) in self.content.split('\n').enumerate() {
            if self.image.is_some() && line_idx == 0 {
                if !emit(offset, offset + raw.len()) {
                    break 'outer;
                }
                offset += raw.len() + 1;
                continue;
            }
            let mut start = 0;
            let mut used = 0;
            for (idx, cluster) in raw.grapheme_indices(true) {
                let cells = cluster.width();
                // Start a new row when a hit would straddle the right edge.
                let needed = if target_start == Some(offset + idx) {
                    target_width.max(cells)
                } else {
                    cells
                };
                if used + needed > width && used > 0 {
                    if !emit(offset + start, offset + idx) {
                        break 'outer;
                    }
                    start = idx;
                    used = 0;
                }
                used += cells;
            }
            if !emit(offset + start, offset + raw.len()) {
                break;
            }
            offset += raw.len() + 1;
        }
        if truncated {
            if lines.len() == MAX_DETAIL_LINES && hit_line == MAX_DETAIL_LINES - 1 {
                lines.remove(0);
                hit_line -= 1;
            }
            lines.truncate(MAX_DETAIL_LINES - 1);
            lines.push(text(messages::INTERACTIVE_DETAIL_TRUNCATED));
        }
        self.lines = lines.into_iter().map(str::to_owned).collect();
        let visible = self.visible_rows(height);
        let focus = if hit_line < visible as usize {
            0
        } else {
            (hit_line as u32).saturating_sub(u32::from(visible > 1))
        }
        .min(self.max_scroll(height));
        self.scroll = if self.scroll == self.initial_scroll {
            focus
        } else {
            self.scroll.min(self.max_scroll(height))
        };
        self.initial_scroll = focus;
    }
}

// Track the hit in sanitized text, where tabs, CRLF and control characters
// can have different lengths from their representation in the stored record.
fn append_preview(
    out: &mut String,
    value: &str,
    multiline: bool,
    hit: Option<Range<usize>>,
) -> Option<Range<usize>> {
    let Some(hit) = hit else {
        out.push_str(&sanitize(value, multiline));
        return None;
    };
    let boundary = |at| {
        if value[..at].ends_with('\r') && value[at..].starts_with('\n') {
            at - 1
        } else {
            at
        }
    };
    let (start, end) = (boundary(hit.start), boundary(hit.end));
    out.push_str(&sanitize(&value[..start], multiline));
    let offset = out.len();
    out.push_str(&sanitize(&value[start..end], multiline));
    let range = offset..out.len();
    out.push_str(&sanitize(&value[end..], multiline));
    Some(range)
}

impl PickerState {
    pub(super) fn split_layout(&self) -> Option<SplitLayout> {
        if self.size.0 < 80 || self.size.1 < 8 || self.help.is_some() || self.detail.is_some() {
            return None;
        }
        let left_cols = (self.size.0 - 3) / 2;
        let divider_x = left_cols + 1;
        let right_x = divider_x + 2;
        let right_cols = self.size.0 - right_x;
        Some(SplitLayout {
            left_cols,
            divider_x,
            right_x,
            right_cols,
        })
    }

    fn list_cols(&self) -> usize {
        usize::from(
            self.split_layout()
                .map_or(self.size.0, |split| split.left_cols),
        )
    }

    pub(super) fn image_scroll(&self) -> Option<u32> {
        let view = self
            .help
            .as_ref()
            .or(self.detail.as_ref())
            .or(self.side.as_ref())?;
        view.image.as_ref().map(|_| view.scroll)
    }

    pub(super) fn too_small(&self) -> bool {
        self.size.0 < 16 || self.size.1 < 4
    }

    fn prompt(&self, cols: usize) -> (String, u16) {
        let mut prefix = text(match self.mode {
            InputMode::Direct => messages::INTERACTIVE_PROMPT,
            InputMode::Normal(_) => messages::VI_NORMAL,
            InputMode::Search => messages::VI_SEARCH,
        })
        .to_string();
        if self.regex {
            prefix.push_str(text(messages::INTERACTIVE_REGEX_TAG));
        }
        if let Some(label) = &self.collection_label {
            prefix.push_str(&format!(" [{}]", fit(label, 16)));
        }
        prefix.push_str(": ");
        let mut line = fit(&prefix, cols / 2);
        let left = sanitize_single_line(&self.query[..self.cursor]);
        let mut remaining = cols - line.width() - 1;
        let mut start = left.len();
        for (idx, cluster) in left.grapheme_indices(true).rev() {
            let Some(left) = remaining.checked_sub(cluster.width()) else {
                break;
            };
            remaining = left;
            start = idx;
        }
        line.push_str(&left[start..]);
        let x = line.width() as u16;
        line.push_str(&fit(
            &sanitize_single_line(&self.query[self.cursor..]),
            cols - usize::from(x),
        ));
        (line, x)
    }

    #[cfg(test)]
    pub(super) fn status(&self) -> String {
        self.status_with(self.vi_feedback(), self.list_cols())
    }

    fn status_with(&self, feedback: Option<Feedback>, cols: usize) -> String {
        let step = self.page_size();
        let base = if let Some(detail) = self.help.as_ref().or(self.detail.as_ref()) {
            let mut title = text(if self.help.is_some() {
                messages::INTERACTIVE_HELP_STATUS
            } else {
                messages::INTERACTIVE_DETAIL_TITLE
            })
            .to_owned();
            if detail.image.is_some() {
                title.push_str(" · ");
                title.push_str(kind_label(ClipKind::Image));
            }
            if detail.image.is_none() || detail.max_scroll(step) > 0 {
                let total = detail.lines.len() as u32;
                let start = detail.scroll + 1;
                let end = (detail.scroll + detail.visible_rows(step)).min(total);
                title.push_str(&format!("  {start}–{end} / {total}"));
            }
            title
        } else {
            let total = self.page.as_ref().map_or(0, |p| p.total);
            let current = if total == 0 {
                0
            } else {
                self.position / step + 1
            };
            let pages = total.div_ceil(step);
            let summary = i18n::page_summary(current, pages, total);
            match self.notice {
                Some(notice) => format!("{}  |  {summary}", notice.message()),
                None => summary,
            }
        };
        let Some(feedback) = feedback else {
            return base;
        };
        let tag = match feedback {
            Feedback::Pending(pending) => match (pending, self.effective_action()) {
                (Prefix::Count(n), _) => format!("{n}… ({})", text(messages::VI_PENDING_COUNT)),
                (Prefix::G(Some(n)), _) => {
                    format!("{n}g… ({})", text(messages::VI_PENDING_COUNT_G))
                }
                (Prefix::G(None), _) => text(messages::VI_PENDING_G).to_owned(),
                (Prefix::Y, SelectAction::Copy) => text(messages::VI_PENDING_Y_COPY).to_owned(),
                (Prefix::Y, SelectAction::PrintId) => text(messages::VI_PENDING_Y_PRINT).to_owned(),
                (Prefix::Y, SelectAction::PrintText | SelectAction::ShellPrompt) => {
                    text(messages::VI_PENDING_Y_TEXT).to_owned()
                }
            },
            Feedback::Command(Some(n), name) => format!("[{n}{name}]"),
            Feedback::Command(None, name) => format!("[{name}]"),
        };
        // Don't leave a fragment of the page count after a long key hint.
        if tag.width() + 5 + base.width() <= cols {
            format!("{tag}  |  {base}")
        } else {
            tag
        }
    }

    pub(super) fn hints(&self) -> String {
        let raw = if self.help.is_some() {
            messages::INTERACTIVE_HELP_HINT
        } else {
            match &self.mode {
                InputMode::Search => match self.action {
                    SelectAction::PrintText | SelectAction::ShellPrompt => {
                        messages::VI_SEARCH_TEXT_HINT
                    }
                    SelectAction::Copy | SelectAction::PrintId => messages::VI_SEARCH_HINT,
                },
                InputMode::Normal(_) => match (self.detail.is_some(), self.effective_action()) {
                    (true, SelectAction::Copy) => messages::VI_PREVIEW_COPY,
                    (true, SelectAction::PrintId) => messages::VI_PREVIEW_PRINT,
                    (true, SelectAction::PrintText | SelectAction::ShellPrompt) => {
                        messages::VI_PREVIEW_TEXT
                    }
                    (false, SelectAction::Copy) if self.size.0 < 50 => messages::VI_COMPACT_COPY,
                    (false, SelectAction::PrintId) if self.size.0 < 50 => {
                        messages::VI_COMPACT_PRINT
                    }
                    (false, SelectAction::PrintText | SelectAction::ShellPrompt)
                        if self.size.0 < 50 =>
                    {
                        messages::VI_COMPACT_TEXT
                    }
                    (false, SelectAction::Copy) => messages::VI_NORMAL_COPY,
                    (false, SelectAction::PrintId) => messages::VI_NORMAL_PRINT,
                    (false, SelectAction::PrintText | SelectAction::ShellPrompt) => {
                        messages::VI_NORMAL_TEXT
                    }
                },
                InputMode::Direct => match (self.detail.is_some(), self.effective_action()) {
                    (false, SelectAction::Copy) => messages::INTERACTIVE_HINTS_LIST_COPY,
                    (false, SelectAction::PrintId) => messages::INTERACTIVE_HINTS_LIST_PRINT,
                    (false, SelectAction::PrintText | SelectAction::ShellPrompt) => {
                        messages::INTERACTIVE_HINTS_LIST_TEXT
                    }
                    (true, SelectAction::Copy) => messages::INTERACTIVE_HINTS_DETAIL_COPY,
                    (true, SelectAction::PrintId) => messages::INTERACTIVE_HINTS_DETAIL_PRINT,
                    (true, SelectAction::PrintText | SelectAction::ShellPrompt) => {
                        messages::INTERACTIVE_HINTS_DETAIL_TEXT
                    }
                },
            }
        };
        fit_hints(text(raw), usize::from(self.size.0))
    }

    pub(super) fn rows(&self) -> Vec<(String, bool)> {
        let cols = usize::from(self.size.0);
        if let Some(detail) = self.help.as_ref().or(self.detail.as_ref()) {
            return detail
                .lines
                .iter()
                .skip(detail.scroll as usize)
                .take(detail.visible_rows(self.page_size()) as usize)
                .map(|line| (fit(line, cols), false))
                .collect();
        }
        let cols = self.list_cols();
        let Some(page) = &self.page else {
            return Vec::new();
        };
        if page.items.is_empty() {
            let hint = if matches!(self.mode, InputMode::Normal(_)) {
                messages::VI_EMPTY
            } else {
                messages::INTERACTIVE_EMPTY
            };
            return vec![(fit(text(hint), cols), false)];
        }
        let selected_id = self.selected_item().map(|item| item.id.as_str());
        let offset = self.offset();
        let width = page.total.max(1).ilog10() as usize + 1;
        page.items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let selected = selected_id == Some(item.id.as_str());
                let position = offset + index as u32 + 1;
                (
                    fit(&list_row(item, position, width, selected), cols),
                    selected,
                )
            })
            .collect()
    }

    fn write_status(&self, out: &mut impl Write, cols: usize) -> io::Result<()> {
        let feedback = self.vi_feedback();
        let status = fit(&self.status_with(feedback, cols), cols);
        let pad = cols.saturating_sub(status.width());
        queue!(out, cursor::MoveTo(0, 1))?;
        if feedback.is_some() {
            queue!(out, SetForegroundColor(Color::Cyan))?;
        } else if self.help.is_none() && self.notice.is_some_and(|n| n.is_warning()) {
            queue!(out, SetForegroundColor(Color::Yellow))?;
        } else {
            queue!(out, SetAttribute(Attribute::Dim))?;
        }
        queue!(
            out,
            Print(status),
            Print(" ".repeat(pad)),
            SetAttribute(Attribute::Reset)
        )
    }

    pub(super) fn render_status(&self, out: &mut impl Write) -> io::Result<()> {
        if self.too_small() {
            return Ok(());
        }
        let cols = self.list_cols();
        let mut buf = io::BufWriter::new(out);
        self.write_status(&mut buf, cols)?;
        buf.flush()
    }

    pub(super) fn render(&self, out: &mut impl Write) -> io::Result<()> {
        let (width, height) = self.size;
        let cols = usize::from(width);
        let mut buf = io::BufWriter::new(out);
        queue!(
            buf,
            cursor::Hide,
            ResetColor,
            Clear(ClearType::All),
            cursor::MoveTo(0, 0)
        )?;
        if self.too_small() {
            queue!(buf, Print(fit(text(messages::INTERACTIVE_SMALL), cols)))?;
            return buf.flush();
        }
        let split = self.split_layout();
        let (header, cursor_x) = if self.help.is_some() {
            let title = if matches!(self.mode, InputMode::Direct) {
                messages::INTERACTIVE_HELP_TITLE_DIRECT
            } else {
                messages::INTERACTIVE_HELP_TITLE_VI
            };
            (fit(text(title), cols), 0)
        } else {
            self.prompt(cols)
        };
        queue!(
            buf,
            SetAttribute(Attribute::Bold),
            Print(header),
            SetAttribute(Attribute::Reset)
        )?;
        let row_cols = usize::from(split.map_or(width, |split| split.left_cols));
        self.write_status(&mut buf, row_cols)?;
        if let Some(split) = split {
            queue!(
                buf,
                cursor::MoveTo(split.divider_x, 1),
                SetAttribute(Attribute::Dim),
                Print('│'),
                cursor::MoveTo(split.right_x, 1),
                Print(fit(
                    text(messages::INTERACTIVE_DETAIL_TITLE),
                    usize::from(split.right_cols),
                )),
                SetAttribute(Attribute::Reset)
            )?;
        }
        let rows = self.rows();
        let row_count = rows.len() as u16;
        for (i, (row, selected)) in rows.into_iter().enumerate() {
            queue!(buf, cursor::MoveTo(0, 2 + i as u16))?;
            if selected {
                queue!(
                    buf,
                    SetAttribute(Attribute::Reverse),
                    Print(&row),
                    Print(" ".repeat(row_cols.saturating_sub(row.width()))),
                    SetAttribute(Attribute::Reset)
                )?;
            } else {
                queue!(buf, Print(row))?;
            }
        }
        if let Some(split) = split {
            queue!(buf, SetAttribute(Attribute::Dim))?;
            for y in 2..height - 1 {
                queue!(buf, cursor::MoveTo(split.divider_x, y), Print('│'))?;
            }
            queue!(buf, SetAttribute(Attribute::Reset))?;
            if let Some(side) = &self.side {
                let side_cols = usize::from(split.right_cols);
                let max_rows = side.visible_rows(self.page_size()) as usize;
                let mut side_row_count = 0u16;
                for (i, line) in side
                    .lines
                    .iter()
                    .skip(side.scroll as usize)
                    .take(max_rows)
                    .enumerate()
                {
                    queue!(buf, cursor::MoveTo(split.right_x, 2 + i as u16))?;
                    let fitted = fit(line, side_cols);
                    if side.scroll == 0 && i == 0 {
                        queue!(
                            buf,
                            SetAttribute(Attribute::Dim),
                            Print(fitted),
                            SetAttribute(Attribute::Reset)
                        )?;
                    } else {
                        queue!(buf, Print(fitted))?;
                    }
                    side_row_count = i as u16 + 1;
                }
                if let Some(image) = side.image.as_ref() {
                    draw_image(
                        &mut buf,
                        image,
                        split.right_x,
                        2 + side_row_count,
                        height - 1,
                        split.right_cols,
                    )?;
                }
            }
        } else if let Some(image) = self
            .help
            .as_ref()
            .or(self.detail.as_ref())
            .and_then(|view| view.image.as_ref())
        {
            draw_image(&mut buf, image, 0, 2 + row_count, height - 1, width)?;
        }
        queue!(
            buf,
            cursor::MoveTo(0, height - 1),
            SetAttribute(Attribute::Dim),
            Print(self.hints()),
            SetAttribute(Attribute::Reset)
        )?;
        if self.can_edit() {
            queue!(buf, cursor::MoveTo(cursor_x, 0), cursor::Show)?;
        }
        buf.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_limit_includes_the_truncation_notice() {
        let detail = TextView::new("a\n".repeat(MAX_DETAIL_LINES), false, None, 80, 10, None);
        assert_eq!(detail.lines.len(), MAX_DETAIL_LINES);
        assert_eq!(
            detail.lines.last().unwrap(),
            text(messages::INTERACTIVE_DETAIL_TRUNCATED)
        );
    }

    #[test]
    fn wrapped_match_stays_visible_in_a_single_row_and_after_resize() {
        let mut content = "段落\n".repeat(MAX_DETAIL_LINES - 1);
        let target = content.len();
        content.push_str("目标\n尾部");
        let mut view = TextView::new(
            content,
            false,
            Some(target..target + "目标".len()),
            16,
            1,
            None,
        );
        assert_eq!(view.lines[view.scroll as usize], "目标");
        assert!(view.lines.len() <= MAX_DETAIL_LINES);

        let mut content = String::new();
        let raw = format!("{}\r\n12345678901234目标", "中\t\u{1b}".repeat(9000));
        let target = append_preview(
            &mut content,
            &raw,
            true,
            Some(raw.find("目标").unwrap()..raw.len()),
        );
        view = TextView::new(content, false, target, 80, 6, None);
        view.rewrap(16, 1);
        assert_eq!(view.lines[view.scroll as usize], "目标");
        assert!(view.lines.len() <= MAX_DETAIL_LINES);
    }

    #[test]
    fn input_is_terminal_safe_and_truncation_preserves_graphemes() {
        let raw = "hello\x1b[31mred\u{9b}0m\r\nline2\t\u{202e}rtl\0";
        let single = sanitize_single_line(raw);
        assert!(!single.chars().any(|c| c.is_control() || is_bidi_control(c)));
        assert!(single.contains("line2"));
        assert_eq!(sanitize("x\r\ny\t", true), "x\ny    ");
        for width in 0..16 {
            assert!(fit("你好世界👩‍💻hello", width).width() <= width);
        }
        assert_eq!(fit("你好👩‍💻世界", 7), "你好👩‍💻…");
    }

    #[test]
    fn narrow_40_col_hints_preserve_primary_actions_in_both_languages() {
        let cases: &[(messages::Message, &[&str], &[&str])] = &[
            (
                messages::INTERACTIVE_HINTS_LIST_COPY,
                &["Copy", "Preview", "Quit", "Help"],
                &["复制", "预览", "退出", "帮助"],
            ),
            (
                messages::INTERACTIVE_HINTS_LIST_PRINT,
                &["ID", "Preview", "Quit", "Help"],
                &["输出 ID", "预览", "退出", "帮助"],
            ),
            (
                messages::INTERACTIVE_HINTS_LIST_TEXT,
                &["Text", "Preview", "Quit", "Help"],
                &["选文本", "预览", "退出", "帮助"],
            ),
            (
                messages::INTERACTIVE_HINTS_DETAIL_COPY,
                &["Copy", "Back", "Quit", "Help"],
                &["复制", "返回", "退出", "帮助"],
            ),
            (
                messages::INTERACTIVE_HINTS_DETAIL_PRINT,
                &["ID", "Back", "Quit", "Help"],
                &["输出 ID", "返回", "退出", "帮助"],
            ),
            (
                messages::INTERACTIVE_HINTS_DETAIL_TEXT,
                &["Text", "Back", "Quit", "Help"],
                &["选文本", "返回", "退出", "帮助"],
            ),
            (
                messages::VI_COMPACT_COPY,
                &["Copy", "/ Search", "Preview", "Quit", "Help"],
                &["复制", "/ 搜索", "预览", "退出", "帮助"],
            ),
            (
                messages::VI_COMPACT_PRINT,
                &["ID", "/ Search", "Preview", "Quit", "Help"],
                &["输出 ID", "/ 搜索", "预览", "退出", "帮助"],
            ),
            (
                messages::VI_COMPACT_TEXT,
                &["Text", "/ Search", "Preview", "Quit", "Help"],
                &["选文本", "/ 搜索", "预览", "退出", "帮助"],
            ),
            (
                messages::VI_NORMAL_COPY,
                &["Copy", "Preview", "Quit", "Help"],
                &["复制", "预览", "退出", "帮助"],
            ),
            (
                messages::VI_NORMAL_PRINT,
                &["ID", "Preview", "Quit", "Help"],
                &["输出 ID", "预览", "退出", "帮助"],
            ),
            (
                messages::VI_NORMAL_TEXT,
                &["Text", "Preview", "Quit", "Help"],
                &["选文本", "预览", "退出", "帮助"],
            ),
            (
                messages::VI_PREVIEW_COPY,
                &["Copy", "Back", "Quit", "Help"],
                &["复制", "返回", "退出", "帮助"],
            ),
            (
                messages::VI_PREVIEW_PRINT,
                &["ID", "Back", "Quit", "Help"],
                &["输出 ID", "返回", "退出", "帮助"],
            ),
            (
                messages::VI_PREVIEW_TEXT,
                &["Text", "Back", "Quit", "Help"],
                &["选文本", "返回", "退出", "帮助"],
            ),
            (
                messages::VI_SEARCH_TEXT_HINT,
                &["Select", "List", "Quit", "Help"],
                &["选中", "返回", "退出", "帮助"],
            ),
            (
                messages::VI_SEARCH_HINT,
                &["List", "Clear", "Quit", "Help"],
                &["返回", "清空", "退出", "帮助"],
            ),
            (
                messages::INTERACTIVE_HELP_HINT,
                &["Close", "Scroll", "Quit"],
                &["关闭", "滚动", "退出"],
            ),
        ];
        for &((en, zh), en_need, zh_need) in cases {
            let fitted_en = fit_hints(en, 40);
            assert!(fitted_en.width() <= 40, "en too wide: {fitted_en}");
            for token in en_need {
                assert!(
                    fitted_en.contains(token),
                    "en 40-col hint missing {token:?}: {fitted_en:?}"
                );
            }
            let fitted_zh = fit_hints(zh, 40);
            assert!(fitted_zh.width() <= 40, "zh too wide: {fitted_zh}");
            for token in zh_need {
                assert!(
                    fitted_zh.contains(token),
                    "zh 40-col hint missing {token:?}: {fitted_zh:?}"
                );
            }
        }
    }
}
