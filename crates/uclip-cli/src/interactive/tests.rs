use std::collections::VecDeque;

use uclip_core::{ChangeClipPin, CreateCollection};

use super::*;

struct ScriptedEvents {
    queue: VecDeque<Event>,
}

impl ScriptedEvents {
    fn new(events: impl IntoIterator<Item = Event>) -> Self {
        Self {
            queue: events.into_iter().collect(),
        }
    }
}

impl EventSource for ScriptedEvents {
    fn read_event(&mut self) -> io::Result<Event> {
        self.queue.pop_front().ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "scripted events exhausted")
        })
    }

    fn poll_event(&mut self, _timeout: Duration) -> io::Result<bool> {
        Ok(!self.queue.is_empty())
    }
}

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn ctrl(c: char) -> Event {
    Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
}

fn key_release(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new_with_kind(
        code,
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ))
}

async fn open_temp_core() -> (tempfile::TempDir, CoreService) {
    let dir = tempfile::tempdir().unwrap();
    let core = CoreService::open(dir.path().join("foundation.sqlite3"))
        .await
        .unwrap();
    (dir, core)
}

fn picker(query: &str) -> PickerState {
    PickerState::new(
        InputMode::Direct,
        query.into(),
        false,
        SelectAction::PrintId,
        None,
        None,
        (80, 8),
    )
}

async fn select(
    core: &CoreService,
    state: &mut PickerState,
    events: impl IntoIterator<Item = Event>,
) -> Outcome {
    run_session(core, state, &mut ScriptedEvents::new(events), |_, _| Ok(()))
        .await
        .unwrap()
}

fn screen(state: &PickerState) -> String {
    state
        .rows()
        .into_iter()
        .map(|(row, _)| row)
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn paging_resize_and_scope_preserve_desktop_order() {
    let (_dir, core) = open_temp_core().await;
    let notes = core
        .create_collection(CreateCollection {
            name: "Notes".into(),
        })
        .await
        .unwrap();
    for i in 1..=12 {
        core.create_text(format!("regular item {i:02}"))
            .await
            .unwrap();
    }
    let pinned = core
        .create_text_in_collection("pinned 中文 note".into(), Some(notes.id.clone()))
        .await
        .unwrap();
    core.change_clip_pin(ChangeClipPin {
        id: pinned.clone(),
        expected_revision: "0".into(),
        pinned: true,
    })
    .await
    .unwrap();
    let deep = core
        .create_text(format!("{}NEEDLE_TOKEN tail", "prefix ".repeat(50)))
        .await
        .unwrap();
    let mut state = picker("");
    state.load(&core).await.unwrap();
    let page = state.page.as_ref().unwrap();
    assert_eq!((page.total, page.items.len()), (14, 5));
    assert_eq!(page.items[0].id, pinned);
    assert!(screen(&state).contains(text(messages::INTERACTIVE_PIN_TAG)));
    assert!(state.status().contains("1/3"));
    let rows = state.rows();
    assert!(rows[0].0.starts_with(">  1 ["));
    assert!(rows[4].0.starts_with("   5 ["));
    for (command, position) in [
        (KeyCode::PageDown, 5),
        (KeyCode::Up, 4),
        (KeyCode::Down, 5),
        (KeyCode::End, 13),
        (KeyCode::Down, 13),
        (KeyCode::PageUp, 8),
        (KeyCode::Home, 0),
        (KeyCode::End, 13),
    ] {
        state.handle(&core, key(command)).await.unwrap();
        assert_eq!(state.position, position);
    }
    assert_eq!(state.page.as_ref().unwrap().items.len(), 4);
    let rows = state.rows();
    assert!(rows[0].0.starts_with("  11 ["));
    assert!(rows[3].0.starts_with("> 14 ["));
    let id = state.selected_item().unwrap().id.clone();
    state.resize(&core, (80, 12)).await.unwrap();
    assert_eq!(state.offset(), 9);
    assert!(state.rows()[0].0.starts_with("  10 ["));
    assert!(state.rows()[4].0.starts_with("> 14 ["));
    assert_eq!(state.selected_item().unwrap().id, id);

    let mut search = picker("needle");
    search.load(&core).await.unwrap();
    assert_eq!(search.selected_item().unwrap().id, deep);
    assert!(screen(&search).contains("NEEDLE_TOKEN"));
    assert!(screen(&search).starts_with("> 1 ["));

    for selector in ["Notes", notes.id.as_str()] {
        let mut state = picker("");
        state.collection_id = history::collection_id(&core, Some(selector.into()))
            .await
            .unwrap();
        state.load(&core).await.unwrap();
        assert_eq!(state.page.as_ref().unwrap().total, 1);
        assert_eq!(state.selected_item().unwrap().id, pinned);
        assert!(screen(&state).starts_with("> 1 ["));
    }
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_regex_and_empty_results_cannot_select_stale_items() {
    let (_dir, core) = open_temp_core().await;
    let target = core.create_text("alpha record".into()).await.unwrap();
    core.create_text("unrelated".into()).await.unwrap();
    let mut state = picker("");
    state.regex = true;
    let outcome = select(
        &core,
        &mut state,
        [
            key(KeyCode::Char('[')),
            key(KeyCode::Enter),
            key(KeyCode::Tab),
            ctrl('u'),
            key(KeyCode::Char('x')),
            key(KeyCode::Enter),
            ctrl('u'),
            Event::Paste("^alpha".into()),
            key(KeyCode::Enter),
        ],
    )
    .await;
    assert_eq!(outcome, Outcome::PrintId(target));
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn fast_edits_and_paste_are_applied_before_confirm() {
    let (_dir, core) = open_temp_core().await;
    let value = "中文 note";
    let id = core.create_text(value.into()).await.unwrap();
    core.create_text("unrelated".into()).await.unwrap();

    let mut state = picker("中");
    let events = [
        key(KeyCode::Char('x')),
        key(KeyCode::Backspace),
        key(KeyCode::Enter),
    ];
    assert_eq!(
        select(&core, &mut state, events).await,
        Outcome::PrintId(id.clone())
    );

    let mut state = picker("");
    state.action = SelectAction::Copy;
    let events = [
        key(KeyCode::Char('中')),
        key_release(KeyCode::Char('中')),
        key(KeyCode::Char('文')),
        Event::Paste("\nnote".into()),
        key(KeyCode::Enter),
    ];
    assert_eq!(
        select(&core, &mut state, events).await,
        Outcome::Copy {
            id,
            payload: ClipPayload::Text(value.into())
        }
    );
    assert_eq!(state.query, value);
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn previews_keep_image_dimensions_file_names_and_scrollable_text() {
    let (dir, core) = open_temp_core().await;
    core.create_text(
        (1..=30)
            .map(|i| format!("detail line {i:02}"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .await
    .unwrap();
    let file = dir.path().join("doc.txt");
    std::fs::write(&file, b"content").unwrap();
    core.create_clip_version(
        ClipPayload::Files(vec![file.to_str().unwrap().to_owned()]),
        None,
    )
    .await
    .unwrap();
    core.create_clip_version(
        ClipPayload::Image {
            width: 4,
            height: 5,
            rgba: vec![0xff; 4 * 5 * 4],
        },
        None,
    )
    .await
    .unwrap();

    let mut state = picker("");
    state.load(&core).await.unwrap();
    for expected in ["4 × 5", "doc.txt", "detail line 01"] {
        state.toggle_detail(&core).await.unwrap();
        assert!(screen(&state).contains(expected));
        state.handle(&core, key(KeyCode::End)).await.unwrap();
        if expected == "detail line 01" {
            assert!(screen(&state).contains("detail line 30"));
        }
        state.toggle_detail(&core).await.unwrap();
        state.handle(&core, key(KeyCode::Down)).await.unwrap();
    }
    let mut files = picker("doc.txt");
    files.load(&core).await.unwrap();
    assert_eq!(files.selected_item().unwrap().kind, ClipKind::Files);
    let mut images = vi_picker(r"4\s*×\s*5");
    images.regex = true;
    images.action = SelectAction::Copy;
    images.load(&core).await.unwrap();
    assert_eq!(images.selected_item().unwrap().kind, ClipKind::Image);
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn image_detail_respects_snapshot_note_paging_resize_help_and_selection() {
    let (_dir, core) = open_temp_core().await;
    let payload = ClipPayload::Image {
        width: 2,
        height: 2,
        rgba: vec![255; 16],
    };
    let clip = core
        .create_clip_version(payload.clone(), None)
        .await
        .unwrap();
    let mut state = vi_picker("");
    state.load(&core).await.unwrap();
    core.update_clip_note(uclip_core::UpdateClipNote {
        id: clip.id.clone(),
        expected_revision: clip.expected_revision,
        note: Some(format!("\u{202e}{}The end!", "abc ".repeat(110))),
    })
    .await
    .unwrap();

    let stale = state
        .handle(&core, key(KeyCode::Char('v')))
        .await
        .unwrap_err();
    assert_eq!(stale.code, ErrorCode::Conflict);
    assert!(state.detail.is_none());
    state.recover(&core, stale).await.unwrap();
    state.handle(&core, key(KeyCode::Char('v'))).await.unwrap();
    assert!(screen(&state).contains("2 × 2"));
    assert!(screen(&state).contains("\\u{202e}"));
    let render = |state: &PickerState| {
        // Without VT support crossterm calls Win32 directly, even for a Vec.
        #[cfg(windows)]
        if !crossterm::ansi_support::supports_ansi() {
            return screen(state);
        }
        let mut out = Vec::new();
        state.render(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    };
    state.clear_vi_feedback();
    let frame = render(&state);
    assert_eq!(render(&state), frame);
    state.handle(&core, key(KeyCode::F(1))).await.unwrap();
    assert!(!render(&state).contains("2 × 2"));
    state.handle(&core, key(KeyCode::Esc)).await.unwrap();
    assert_eq!(render(&state), frame);

    state.handle(&core, key(KeyCode::PageDown)).await.unwrap();
    assert_eq!(state.detail.as_ref().unwrap().scroll, 2);
    state.handle(&core, Event::Resize(16, 4)).await.unwrap();
    state.handle(&core, key(KeyCode::End)).await.unwrap();
    assert!(screen(&state).ends_with('!'));
    assert!(!render(&state).contains('▀'));
    state.handle(&core, Event::Resize(80, 12)).await.unwrap();
    state.handle(&core, key(KeyCode::Tab)).await.unwrap();
    assert!(state.detail.is_none());
    assert_eq!(state.selected_item().unwrap().id, clip.id);
    assert_eq!(
        state.confirm(&core).await.unwrap(),
        Some(Outcome::PrintId(clip.id.clone()))
    );
    state.action = SelectAction::Copy;
    state.handle(&core, key(KeyCode::Tab)).await.unwrap();
    assert_eq!(
        state.confirm(&core).await.unwrap(),
        Some(Outcome::Copy {
            id: clip.id,
            payload
        })
    );
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn image_redraw_skips_idle_keys_but_restores_after_help_and_resize() {
    let (_dir, core) = open_temp_core().await;
    let clip = core
        .create_clip_version(
            ClipPayload::Image {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            },
            None,
        )
        .await
        .unwrap();
    let events = chars("vjjkk").chain([
        key(KeyCode::F(1)),
        key(KeyCode::Esc),
        Event::Resize(80, 8),
        key(KeyCode::Char('g')),
        key(KeyCode::Esc),
        key(KeyCode::Enter),
    ]);
    let mut frames = Vec::new();
    let mut statuses = Vec::new();
    let result = run_session(
        &core,
        &mut vi_picker(""),
        &mut ScriptedEvents::new(events),
        |state, redraw| {
            if redraw == Redraw::Status {
                statuses.push(state.status());
                #[cfg(unix)]
                {
                    let mut out = Vec::new();
                    state.render_status(&mut out)?;
                    let line = String::from_utf8(out).unwrap();
                    assert!(line.contains(&state.status()));
                    assert!(!line.contains('▀'));
                }
            } else if state.image_scroll().is_some() {
                frames.push(state.vi_feedback());
            }
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(frames, [Some(vi::Feedback::Command(None, "v")), None, None]);
    assert_eq!(statuses.len(), 4);
    assert!(statuses[0].contains("[j]"));
    assert!(statuses[1].contains("[k]"));
    assert!(statuses[2].contains("g…"));
    assert!(!statuses[3].contains("g…"));
    assert_eq!(result, Outcome::PrintId(clip.id));
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn stale_pages_preview_and_confirmation_restore_the_original_record() {
    let (_dir, core) = open_temp_core().await;
    for i in 1..=8 {
        core.create_text(format!("clip {i:02}")).await.unwrap();
    }
    let mut state = picker("");
    state.load(&core).await.unwrap();
    let original = state.selected_item().unwrap().id.clone();
    for (idx, (action_mode, action)) in [
        (SelectAction::Copy, KeyCode::PageDown),
        (SelectAction::Copy, KeyCode::Tab),
        (SelectAction::Copy, KeyCode::Enter),
        (SelectAction::PrintId, KeyCode::Enter),
        (SelectAction::PrintText, KeyCode::Enter),
        (SelectAction::ShellPrompt, KeyCode::Enter),
    ]
    .into_iter()
    .enumerate()
    {
        state.action = action_mode;
        core.create_text(format!("new clip {action_mode:?} {action:?}"))
            .await
            .unwrap();
        let error = state.handle(&core, key(action)).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Conflict);
        state.recover(&core, error).await.unwrap();
        assert!(state.detail.is_none());
        assert_eq!(state.notice, Some(Notice::ConflictRefreshed));
        assert_eq!(state.position, (idx + 1) as u32);
        assert_eq!(state.selected_item().unwrap().id, original);
        assert!(state.confirm(&core).await.unwrap().is_some());
    }
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn ctrl_r_and_conflict_preserve_uuid_and_unselect_when_lost() {
    let (_dir, core) = open_temp_core().await;
    let mut ids = Vec::new();
    for i in 1..=8 {
        ids.push(
            core.create_text(format!("target item {i:02}"))
                .await
                .unwrap(),
        );
    }
    let chosen = ids[6].clone(); // position 1 initially (newest is ids[7])

    // Ctrl+R preserves selected UUID across page shift.
    let mut state = picker("");
    state.load(&core).await.unwrap();
    state.handle(&core, key(KeyCode::Down)).await.unwrap();
    assert_eq!(state.selected_item().unwrap().id, chosen);
    for i in 0..5 {
        core.create_text(format!("pushed {i}")).await.unwrap();
    }
    state.handle(&core, ctrl('r')).await.unwrap();
    assert_eq!(state.notice, Some(Notice::Refreshed));
    assert_eq!(state.position, 6);
    assert_eq!(state.offset(), 5);
    assert_eq!(state.selected_item().unwrap().id, chosen);

    // Resize conflict restores original UUID on its page for the new terminal size.
    core.create_text("before resize conflict".into())
        .await
        .unwrap();
    let error = state
        .handle(&core, Event::Resize(80, 10))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    state.recover(&core, error).await.unwrap();
    assert_eq!(state.notice, Some(Notice::ConflictRefreshed));
    assert_eq!(state.position, 7);
    assert_eq!(state.offset(), 7);
    assert_eq!(state.selected_item().unwrap().id, chosen);

    // Filtered Ctrl+R restores selected UUID when still matching.
    let mut filtered = picker("target");
    filtered.load(&core).await.unwrap();
    filtered.handle(&core, key(KeyCode::Down)).await.unwrap();
    assert_eq!(filtered.selected_item().unwrap().id, chosen);
    for i in 0..5 {
        core.create_text(format!("target extra {i}")).await.unwrap();
    }
    filtered.handle(&core, ctrl('r')).await.unwrap();
    assert_eq!(filtered.position, 6);
    assert_eq!(filtered.offset(), 5);
    assert_eq!(filtered.selected_item().unwrap().id, chosen);

    // Deleting the selected UUID unselects on Ctrl+R and blocks Enter/yy/Tab until re-navigation.
    core.delete_clip(chosen.clone()).await.unwrap();
    let mut vi_state = vi_picker("target");
    vi_state.load(&core).await.unwrap();
    vi_state.handle(&core, key(KeyCode::Down)).await.unwrap();
    let doomed = vi_state.selected_item().unwrap().id.clone();
    core.delete_clip(doomed).await.unwrap();
    let err = vi_state
        .handle(&core, key(KeyCode::Enter))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    vi_state.recover(&core, err).await.unwrap();
    assert_eq!(vi_state.notice, Some(Notice::SelectionLost));
    assert!(vi_state.selected_item().is_none());
    assert!(vi_state.rows().iter().all(|(_, selected)| !selected));
    vi_state.handle(&core, ctrl('r')).await.unwrap();
    vi_state.handle(&core, Event::Resize(60, 7)).await.unwrap();
    assert!(vi_state.selected_item().is_none());
    assert_eq!(
        vi_state.handle(&core, key(KeyCode::Enter)).await.unwrap(),
        None
    );
    for ev in chars("yy") {
        assert_eq!(vi_state.handle(&core, ev).await.unwrap(), None);
    }
    vi_state.handle(&core, key(KeyCode::Tab)).await.unwrap();
    assert!(vi_state.detail.is_none());

    // Explicit navigation re-selects and enables confirmation; query edit returns to page 1.
    vi_state
        .handle(&core, key(KeyCode::Char('j')))
        .await
        .unwrap();
    assert!(vi_state.notice.is_none());
    let reselected = vi_state.selected_item().unwrap().id.clone();
    assert_eq!(
        vi_state.handle(&core, key(KeyCode::Enter)).await.unwrap(),
        Some(Outcome::PrintId(reselected))
    );

    filtered.handle(&core, ctrl('r')).await.unwrap();
    assert_eq!(filtered.notice, Some(Notice::SelectionLost));
    assert!(filtered.selected_item().is_none());
    filtered.query = "target extra".into();
    filtered.refresh(&core, None).await.unwrap();
    assert_eq!(filtered.position, 0);
    assert_eq!(filtered.offset(), 0);
    assert!(filtered.selected_item().is_some());

    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn detail_preview_locates_first_search_match_within_bounds() {
    let (_dir, core) = open_temp_core().await;

    // 1. Match beyond 128 KiB (case-insensitive) + full-text copy preserved.
    let deep_body = format!(
        "{}DEEP_NEEDLE_TOKEN{}",
        "a".repeat(160 * 1024),
        "b".repeat(40 * 1024)
    );
    let deep_id = core.create_text(deep_body.clone()).await.unwrap();
    let mut state = picker("deep_needle_token");
    state.action = SelectAction::Copy;
    state.load(&core).await.unwrap();
    state.toggle_detail(&core).await.unwrap();
    assert!(screen(&state).contains("DEEP_NEEDLE_TOKEN"));
    assert!(state.detail.as_ref().unwrap().max_scroll(1) < 4096);
    state.handle(&core, key(KeyCode::End)).await.unwrap();
    assert!(screen(&state).contains(text(messages::INTERACTIVE_DETAIL_TRUNCATED)));
    assert_eq!(
        state.confirm(&core).await.unwrap(),
        Some(Outcome::Copy {
            id: deep_id,
            payload: ClipPayload::Text(deep_body),
        })
    );

    // 2. Match beyond 4096 lines (even when total bytes < 128 KiB) + Vi 'v' preview.
    let many_lines = format!(
        "{}LINE_MATCH_4500\n{}",
        "x\n".repeat(4500),
        "y\n".repeat(500)
    );
    core.create_text(many_lines).await.unwrap();
    let mut vi_state = vi_picker("line_match_4500");
    vi_state.load(&core).await.unwrap();
    vi_state
        .handle(&core, key(KeyCode::Char('v')))
        .await
        .unwrap();
    assert!(screen(&vi_state).contains("LINE_MATCH_4500"));
    assert!(vi_state.detail.as_ref().unwrap().max_scroll(1) < 4096);
    vi_state
        .handle(&core, key(KeyCode::Char('G')))
        .await
        .unwrap();
    assert!(screen(&vi_state).contains(text(messages::INTERACTIVE_DETAIL_TRUNCATED)));

    // 3. Regex and Unicode beyond 128 KiB.
    let unicode_body = format!(
        "{}目标_TOKEN_42\n{}",
        "你好👩‍💻\n".repeat(15_000),
        "结尾\n".repeat(100)
    );
    core.create_text(unicode_body).await.unwrap();
    let mut regex_state = picker("目标_token_\\d+");
    regex_state.regex = true;
    regex_state.load(&core).await.unwrap();
    regex_state.toggle_detail(&core).await.unwrap();
    assert!(screen(&regex_state).contains("目标_TOKEN_42"));

    // 4. Empty-matching regex finishes in bounded time.
    let no_a = "b".repeat(200 * 1024);
    core.create_text(no_a).await.unwrap();
    let mut empty_re = picker("a*");
    empty_re.regex = true;
    empty_re.load(&core).await.unwrap();
    let started = Instant::now();
    empty_re.toggle_detail(&core).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(empty_re.detail.is_some());

    // 5. Note match when body does not match.
    let noted_id = core.create_text("plain body text".into()).await.unwrap();
    core.update_clip_note(uclip_core::UpdateClipNote {
        id: noted_id,
        expected_revision: "0".into(),
        note: Some("重要备注关键字".into()),
    })
    .await
    .unwrap();
    let mut note_state = picker("备注关键字");
    note_state.load(&core).await.unwrap();
    note_state.toggle_detail(&core).await.unwrap();
    assert!(screen(&note_state).contains("重要备注关键字"));

    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancel_and_print_id_do_not_modify_usage() {
    let (_dir, core) = open_temp_core().await;
    let id = core.create_text("untouched usage".into()).await.unwrap();
    for cancel in [key(KeyCode::Esc), ctrl('c')] {
        assert_eq!(
            select(&core, &mut picker(""), [cancel]).await,
            Outcome::Cancel
        );
    }
    let revision = core.history_revision().await.unwrap();
    let outcome = select(
        &core,
        &mut picker(""),
        [
            Event::Resize(3, 2),
            key(KeyCode::Enter),
            Event::Resize(80, 10),
            key(KeyCode::Enter),
        ],
    )
    .await;
    assert_eq!(outcome, Outcome::PrintId(id));
    assert_eq!(core.history_revision().await.unwrap(), revision);
    let mut state = picker("");
    state.load(&core).await.unwrap();
    assert!(state.selected_item().unwrap().last_used_at.is_none());
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn queued_enter_cannot_confirm_the_first_item_after_a_conflict() {
    let (dir, core) = open_temp_core().await;
    for i in 0..6 {
        core.create_text(format!("record {i}")).await.unwrap();
    }
    let mut other = uclip_core::Storage::open(&dir.path().join("foundation.sqlite3")).unwrap();
    let mut events = ScriptedEvents::new([
        key(KeyCode::PageDown),
        key(KeyCode::Enter),
        key(KeyCode::Esc),
    ]);
    let mut changed = false;
    let outcome = run_session(&core, &mut picker(""), &mut events, |_, _| {
        if !changed {
            other.create_text("unexpected".into()).unwrap();
            changed = true;
        }
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(outcome, Outcome::Cancel);
    core.shutdown().await.unwrap();
}

#[test]
fn editing_does_not_split_combining_sequences_or_emoji() {
    let mut state = picker("你👩‍💻e\u{301}");
    state.edit(&key(KeyCode::Backspace));
    assert_eq!(state.query, "你👩‍💻");
    state.cursor = state.previous_boundary();
    state.edit(&key(KeyCode::Delete));
    assert_eq!(state.query, "你");
}

fn vi_picker(query: &str) -> PickerState {
    let mut state = picker(query);
    state.mode = InputMode::Normal(ViKeys::default());
    state
}

fn chars(value: &str) -> impl Iterator<Item = Event> + '_ {
    value.chars().map(|c| key(KeyCode::Char(c)))
}

#[test]
fn vi_is_default_and_picker_flags_select_the_output() {
    use clap::Parser;
    let args = |flags: &[&str]| {
        let cli = crate::Cli::parse_from(["uclip", "i"].into_iter().chain(flags.iter().copied()));
        let crate::Command::Interactive(args) = cli.command else {
            unreachable!()
        };
        args
    };
    assert!(matches!(args(&[]).input_mode(), InputMode::Normal(_)));
    assert!(matches!(args(&["--vi"]).input_mode(), InputMode::Normal(_)));
    assert!(matches!(args(&["--no-vi"]).input_mode(), InputMode::Direct));
    assert_eq!(args(&[]).select_action(), SelectAction::Copy);
    assert_eq!(args(&["--print-id"]).select_action(), SelectAction::PrintId);
    assert_eq!(
        args(&["--print-text"]).select_action(),
        SelectAction::PrintText
    );
}

#[tokio::test]
async fn shell_prompt_selects_text_but_copies_images_and_files() {
    let (dir, core) = open_temp_core().await;
    let path = dir.path().join("report.txt");
    std::fs::write(&path, b"content").unwrap();
    let files = ClipPayload::Files(vec![path.to_str().unwrap().to_owned()]);
    let image = ClipPayload::Image {
        width: 1,
        height: 1,
        rgba: vec![255; 4],
    };
    core.create_text("echo hello\n".into()).await.unwrap();
    let file = core.create_clip_version(files.clone(), None).await.unwrap();
    let photo = core.create_clip_version(image.clone(), None).await.unwrap();
    core.update_clip_note(uclip_core::UpdateClipNote {
        id: photo.id.clone(),
        expected_revision: photo.expected_revision,
        note: Some("screenshot".into()),
    })
    .await
    .unwrap();

    let mut state = vi_picker("");
    state.action = SelectAction::ShellPrompt;
    state.load(&core).await.unwrap();
    assert_eq!(state.page.as_ref().unwrap().total, 3);
    assert!(state.hints().contains("Copy") || state.hints().contains("复制"));
    assert_eq!(
        select(
            &core,
            &mut state,
            chars("/screenshot").chain([key(KeyCode::Enter)])
        )
        .await,
        Outcome::Copy {
            id: photo.id,
            payload: image
        }
    );

    let mut state = vi_picker("report.txt");
    state.action = SelectAction::ShellPrompt;
    assert_eq!(
        select(&core, &mut state, chars("vyy")).await,
        Outcome::Copy {
            id: file.id,
            payload: files
        }
    );

    let mut state = picker("");
    state.action = SelectAction::ShellPrompt;
    assert_eq!(
        select(
            &core,
            &mut state,
            chars("echo").chain([key(KeyCode::Enter)])
        )
        .await,
        Outcome::PrintText("echo hello\n".into())
    );
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn print_text_lists_only_text_preserves_full_text_and_labels() {
    let (dir, core) = open_temp_core().await;
    let body = "echo 'hi'\nsecond line\x1b[31m\n\n";
    core.create_text(body.into()).await.unwrap();
    let file = dir.path().join("doc.txt");
    std::fs::write(&file, b"content").unwrap();
    core.create_clip_version(
        ClipPayload::Files(vec![file.to_str().unwrap().to_owned()]),
        None,
    )
    .await
    .unwrap();
    core.create_clip_version(
        ClipPayload::Image {
            width: 2,
            height: 2,
            rgba: vec![0xff; 2 * 2 * 4],
        },
        None,
    )
    .await
    .unwrap();

    let mut state = vi_picker("");
    state.action = SelectAction::PrintText;
    let revision = core.history_revision().await.unwrap();
    state.load(&core).await.unwrap();
    assert_eq!(state.page.as_ref().unwrap().total, 1);
    assert_eq!(state.selected_item().unwrap().kind, ClipKind::Text);
    assert!(!state.hints().contains("Copy") && !state.hints().contains("复制"));

    state.handle(&core, key(KeyCode::Char('y'))).await.unwrap();
    assert!(state.status().contains("y…"));
    assert!(!state.status().contains("copy") && !state.status().contains("复制"));
    state.handle(&core, key(KeyCode::Esc)).await.unwrap();

    state.handle(&core, key(KeyCode::F(1))).await.unwrap();
    assert!(screen(&state).contains(text(messages::HELP_PRINT_TEXT)));
    assert!(!screen(&state).contains(text(messages::HELP_COPY)));
    state.handle(&core, key(KeyCode::Esc)).await.unwrap();

    let outcome = select(
        &core,
        &mut state,
        chars("/echo").chain([key(KeyCode::Enter)]),
    )
    .await;
    assert_eq!(outcome, Outcome::PrintText(body.into()));
    let mut state = vi_picker("");
    state.action = SelectAction::PrintText;
    let events = chars("/echo").chain([key(KeyCode::Esc)]).chain(chars("yy"));
    assert_eq!(select(&core, &mut state, events).await, outcome);
    assert_eq!(core.history_revision().await.unwrap(), revision);
    state.load(&core).await.unwrap();
    assert!(state.selected_item().unwrap().last_used_at.is_none());
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn refresh_tracks_a_note_match_across_pages_and_collection_reordering() {
    let (_dir, core) = open_temp_core().await;
    let notes = core
        .create_collection(CreateCollection {
            name: "Work".into(),
        })
        .await
        .unwrap();
    let in_notes = |value| core.create_text_in_collection(value, Some(notes.id.clone()));
    let id = in_notes("plain body".into()).await.unwrap();
    let note = core
        .update_clip_note(uclip_core::UpdateClipNote {
            id: id.clone(),
            expected_revision: "0".into(),
            note: Some(format!("{}Needle 01", "行".repeat(320))),
        })
        .await
        .unwrap();
    for i in 2..=9 {
        in_notes(format!("needle {i:02}")).await.unwrap();
    }
    core.create_text("needle 00 in another collection".into())
        .await
        .unwrap();
    let mut state = vi_picker("needle [0-9]+");
    state.regex = true;
    state.collection_id = Some(notes.id);
    state.load(&core).await.unwrap();
    state.handle(&core, key(KeyCode::End)).await.unwrap();
    assert_eq!(state.position, 8);
    assert_eq!(state.selected_item().unwrap().id, id);
    state.toggle_detail(&core).await.unwrap();
    assert!(screen(&state).contains("Needle 01"));
    core.change_clip_pin(ChangeClipPin {
        id: id.clone(),
        expected_revision: note.revision,
        pinned: true,
    })
    .await
    .unwrap();
    state.handle(&core, ctrl('r')).await.unwrap();
    assert_eq!(state.position, 0);
    assert_eq!(state.selected_item().unwrap().id, id);
    assert_eq!(
        state.confirm(&core).await.unwrap(),
        Some(Outcome::PrintId(id))
    );
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn vi_search_accepts_command_letters_and_returns_without_copying() {
    let (_dir, core) = open_temp_core().await;
    let literal = "jkqyy/中文";
    let first = core.create_text(format!("{literal} first")).await.unwrap();
    let second = core.create_text(format!("{literal} second")).await.unwrap();
    core.create_text("other".into()).await.unwrap();
    for (open, back) in [('/', KeyCode::Esc), ('i', KeyCode::Enter)] {
        let mut state = vi_picker("other");
        let events = [key(KeyCode::Char(open)), ctrl('u')]
            .into_iter()
            .chain(chars(literal))
            .chain([key(back)])
            .chain(chars("jyy"));
        assert_eq!(
            select(&core, &mut state, events).await,
            Outcome::PrintId(first.clone())
        );
        assert_eq!(state.query, literal);
    }
    let events = chars(literal).chain([key(KeyCode::Enter)]);
    assert_eq!(
        select(&core, &mut picker(""), events).await,
        Outcome::PrintId(second)
    );
    assert_eq!(
        select(&core, &mut vi_picker(""), chars("/q").chain([ctrl('c')])).await,
        Outcome::Cancel
    );
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn vi_counts_follow_numbered_results_and_show_the_command() {
    let (_dir, core) = open_temp_core().await;
    for i in 1..=14 {
        core.create_text(format!("item {i:02}")).await.unwrap();
    }
    core.create_text("excluded".into()).await.unwrap();
    let mut state = vi_picker("item");
    state.load(&core).await.unwrap();
    for (ch, prefix) in [('1', "1…"), ('2', "12…"), ('g', "12g…")] {
        state.handle(&core, key(KeyCode::Char(ch))).await.unwrap();
        assert!(state.status().starts_with(prefix));
        assert_eq!(state.position, 0);
    }
    state.handle(&core, key(KeyCode::Esc)).await.unwrap();
    assert_eq!(state.query, "item");
    assert_eq!(state.vi_feedback(), None);
    for (command, number) in [("12gg", 12), ("4k", 8), ("3j", 11), ("2G", 2), ("99G", 14)] {
        for ev in chars(command) {
            assert!(state.handle(&core, ev).await.unwrap().is_none());
        }
        assert_eq!(state.position + 1, number);
        assert!(state.status().starts_with(&format!("[{command}]")));
        let row = state
            .rows()
            .into_iter()
            .find(|(_, selected)| *selected)
            .unwrap()
            .0;
        assert!(row.starts_with(&format!("> {number:>2} [")));
    }
    state.resize(&core, (16, 5)).await.unwrap();
    assert!(state.rows()[1].0.starts_with("> 14 ["));
    state.action = SelectAction::PrintText;
    assert_eq!(
        select(&core, &mut state, chars("12Gyy")).await,
        Outcome::PrintText("item 03".into())
    );
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn vi_jump_handles_empty_results_and_conflicting_history() {
    let (_dir, core) = open_temp_core().await;
    let mut state = vi_picker("");
    state.size = (76, 8);
    state.load(&core).await.unwrap();
    for ev in chars("12Gyy") {
        assert!(state.handle(&core, ev).await.unwrap().is_none());
    }
    assert_eq!(state.rows(), [(text(messages::VI_EMPTY).to_owned(), false)]);
    for i in 1..=7 {
        core.create_text(format!("item {i}")).await.unwrap();
    }
    state.refresh(&core, None).await.unwrap();
    let id = state.selected_item().unwrap().id.clone();
    state.handle(&core, key(KeyCode::Char('6'))).await.unwrap();
    core.create_text("new".into()).await.unwrap();
    let err = state
        .handle(&core, key(KeyCode::Char('G')))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    state.recover(&core, err).await.unwrap();
    assert_eq!(state.selected_item().unwrap().id, id);
    assert!(state.rows()[1].0.starts_with("> 2 ["));
    assert!(state.vi_feedback().is_none());
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn numbers_in_search_remain_literal_and_preview_counts_only_scroll() {
    let (_dir, core) = open_temp_core().await;
    let id = core
        .create_text(format!("12gg\n{}", "line\n".repeat(20)))
        .await
        .unwrap();
    core.create_text("other".into()).await.unwrap();
    let mut direct = picker("");
    assert_eq!(
        select(
            &core,
            &mut direct,
            chars("12gg").chain([key(KeyCode::Enter)])
        )
        .await,
        Outcome::PrintId(id.clone())
    );
    assert_eq!(direct.query, "12gg");
    let mut state = vi_picker("");
    let events = chars("/12gg")
        .chain([key(KeyCode::Esc)])
        .chain(chars("v10G2kqyy"));
    let mut scrolls = Vec::new();
    let outcome = run_session(
        &core,
        &mut state,
        &mut ScriptedEvents::new(events),
        |s, _| {
            if let Some(view) = &s.detail {
                scrolls.push(view.scroll);
                assert_eq!(s.position, 0);
            }
            Ok(())
        },
    )
    .await
    .unwrap();
    assert!(scrolls.ends_with(&[9, 9, 7]));
    assert_eq!(state.query, "12gg");
    assert_eq!(outcome, Outcome::PrintId(id));
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn vi_navigation_scrolls_preview_and_yanks_the_selected_record() {
    let (_dir, core) = open_temp_core().await;
    for i in 0..15 {
        core.create_text(format!("record {i}")).await.unwrap();
    }
    let value = "line\n".repeat(20);
    let id = core.create_text(value.clone()).await.unwrap();
    let mut state = vi_picker("");
    state.action = SelectAction::Copy;
    state.load(&core).await.unwrap();
    for (event, position) in [
        (key(KeyCode::Char('l')), 5),
        (ctrl('f'), 10),
        (ctrl('b'), 5),
        (ctrl('d'), 7),
        (ctrl('u'), 5),
        (key(KeyCode::Char('h')), 0),
        (key(KeyCode::Char('G')), 15),
    ] {
        state.handle(&core, event).await.unwrap();
        assert_eq!(state.position, position);
    }
    for ev in chars("ggv").chain([ctrl('d')]) {
        state.handle(&core, ev).await.unwrap();
    }
    assert_eq!(state.position, 0);
    assert_eq!(state.detail.as_ref().unwrap().scroll, 2);
    let events = chars("Gjgg")
        .chain([key(KeyCode::Esc)])
        .chain(chars("jkyy"));
    assert_eq!(
        select(&core, &mut state, events).await,
        Outcome::Copy {
            id,
            payload: ClipPayload::Text(value)
        }
    );
    assert!(state.detail.is_none());
    assert_eq!(
        select(&core, &mut vi_picker(""), chars("q")).await,
        Outcome::Cancel
    );
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn preview_freezes_direct_input_and_esc_unwinds_before_quitting() {
    let (_dir, core) = open_temp_core().await;
    core.create_text("other item".into()).await.unwrap();
    core.create_text("match one".into()).await.unwrap();
    core.create_text("match two".into()).await.unwrap();

    let mut state = picker("match");
    state.load(&core).await.unwrap();
    state.handle(&core, key(KeyCode::Down)).await.unwrap();
    state.handle(&core, key(KeyCode::Tab)).await.unwrap();
    assert!(state.detail.is_some());
    assert_eq!(state.position, 1);

    // Direct input events are frozen during preview.
    for ev in [
        Event::Paste("pasted".into()),
        key(KeyCode::Char('x')),
        key(KeyCode::Backspace),
        key(KeyCode::Delete),
        ctrl('u'),
        key(KeyCode::Left),
        key(KeyCode::Right),
    ] {
        assert!(!state.edit(&ev));
        assert_eq!(state.handle(&core, ev).await.unwrap(), None);
    }
    assert_eq!(state.query, "match");
    assert!(state.detail.is_some());
    assert_eq!(state.position, 1);

    // Esc exits preview first, keeping position and query.
    assert_eq!(state.handle(&core, key(KeyCode::Esc)).await.unwrap(), None);
    assert!(state.detail.is_none());
    assert_eq!(state.position, 1);
    assert_eq!(state.query, "match");

    // Esc in list clears non-empty query and refreshes immediately.
    assert_eq!(state.handle(&core, key(KeyCode::Esc)).await.unwrap(), None);
    assert_eq!(state.query, "");
    assert_eq!(state.page.as_ref().unwrap().total, 3);

    // Esc with empty query quits.
    assert_eq!(
        state.handle(&core, key(KeyCode::Esc)).await.unwrap(),
        Some(Outcome::Cancel)
    );

    // Ctrl+C quits anytime, including from preview or filtered list.
    let mut in_preview = picker("match");
    assert_eq!(
        select(&core, &mut in_preview, [key(KeyCode::Tab), ctrl('c')]).await,
        Outcome::Cancel
    );
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn vi_preview_q_new_search_arrows_and_esc_clear_behave_as_designed() {
    let (_dir, core) = open_temp_core().await;
    for i in 1..=8 {
        core.create_text(format!("item {i:02}")).await.unwrap();
    }
    core.create_text("alpha target".into()).await.unwrap();

    let mut state = vi_picker("");
    state.load(&core).await.unwrap();
    assert_eq!(state.page.as_ref().unwrap().total, 9);

    // Normal mode Left/Right page like h/l.
    state.handle(&core, key(KeyCode::Right)).await.unwrap();
    assert_eq!(state.position, 5);
    state.handle(&core, key(KeyCode::Left)).await.unwrap();
    assert_eq!(state.position, 0);

    // Vi preview q returns to list and preserves position.
    state.handle(&core, key(KeyCode::Down)).await.unwrap();
    state.handle(&core, key(KeyCode::Down)).await.unwrap();
    assert_eq!(state.position, 2);
    state.handle(&core, key(KeyCode::Char('v'))).await.unwrap();
    assert!(state.detail.is_some());
    assert_eq!(
        state.handle(&core, key(KeyCode::Char('q'))).await.unwrap(),
        None
    );
    assert!(state.detail.is_none());
    assert_eq!(state.position, 2);

    // `/` starts a fresh search (clears query and refreshes immediately); `i` edits existing query.
    let mut filtered = vi_picker("alpha");
    filtered.load(&core).await.unwrap();
    assert_eq!(filtered.page.as_ref().unwrap().total, 1);

    filtered
        .handle(&core, key(KeyCode::Char('i')))
        .await
        .unwrap();
    assert!(matches!(filtered.mode, InputMode::Search));
    assert_eq!(filtered.query, "alpha");
    filtered.handle(&core, key(KeyCode::Left)).await.unwrap();
    assert_eq!(filtered.cursor, 4);
    assert!(filtered.edit(&key(KeyCode::Char('X'))));
    assert_eq!(filtered.query, "alphXa");
    filtered.edit(&key(KeyCode::Backspace));
    assert_eq!(filtered.query, "alpha");
    // Enter in Vi search returns to Normal keeping query without copying.
    assert_eq!(
        filtered.handle(&core, key(KeyCode::Enter)).await.unwrap(),
        None
    );
    assert!(matches!(filtered.mode, InputMode::Normal(_)));
    assert_eq!(filtered.query, "alpha");

    // `/` clears and refreshes immediately.
    filtered
        .handle(&core, key(KeyCode::Char('/')))
        .await
        .unwrap();
    assert!(matches!(filtered.mode, InputMode::Search));
    assert_eq!(filtered.query, "");
    assert_eq!(filtered.page.as_ref().unwrap().total, 9);

    // Esc in Vi normal clears filter first, then quits when empty.
    let mut esc_state = vi_picker("alpha");
    esc_state.load(&core).await.unwrap();
    assert_eq!(
        esc_state.handle(&core, key(KeyCode::Esc)).await.unwrap(),
        None
    );
    assert_eq!(esc_state.query, "");
    assert_eq!(esc_state.page.as_ref().unwrap().total, 9);
    assert_eq!(
        esc_state.handle(&core, key(KeyCode::Esc)).await.unwrap(),
        Some(Outcome::Cancel)
    );
    core.shutdown().await.unwrap();
}

enum TimedStep {
    Event(Event),
    Timeout,
}

struct TimedEvents {
    steps: VecDeque<TimedStep>,
    polls: Vec<Duration>,
}

impl TimedEvents {
    fn new(steps: impl IntoIterator<Item = TimedStep>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            polls: Vec::new(),
        }
    }
}

impl EventSource for TimedEvents {
    fn read_event(&mut self) -> io::Result<Event> {
        match self.steps.pop_front() {
            Some(TimedStep::Event(ev)) => Ok(ev),
            _ => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "timed events exhausted",
            )),
        }
    }

    fn poll_event(&mut self, timeout: Duration) -> io::Result<bool> {
        self.polls.push(timeout);
        match self.steps.front() {
            Some(TimedStep::Timeout) => {
                self.steps.pop_front();
                Ok(false)
            }
            Some(TimedStep::Event(_)) => Ok(true),
            None => Ok(false),
        }
    }
}

#[tokio::test]
async fn vi_pending_prefix_is_visible_canceled_by_esc_and_auto_dismisses_with_single_poll() {
    let (_dir, core) = open_temp_core().await;
    core.create_text("first".into()).await.unwrap();
    core.create_text("second".into()).await.unwrap();

    let mut state = vi_picker("");
    let mut events = TimedEvents::new([
        TimedStep::Event(key(KeyCode::Char('v'))),
        TimedStep::Event(key(KeyCode::Char('g'))),
        TimedStep::Event(key(KeyCode::Esc)), // cancels `g`, stays in preview
        TimedStep::Event(key(KeyCode::Char('y'))),
        TimedStep::Timeout, // single poll times out -> clears `y`
        TimedStep::Event(key(KeyCode::Char('y'))), // fresh `y`, must NOT confirm
        TimedStep::Event(ctrl('c')),
    ]);
    let mut statuses = Vec::new();
    let mut detail_open_after_esc = false;
    let outcome = run_session(&core, &mut state, &mut events, |s, _| {
        let status = s.status();
        if statuses
            .last()
            .is_some_and(|prev: &String| prev.contains("g…"))
            && !status.contains("g…")
        {
            detail_open_after_esc = s.detail.is_some();
        }
        statuses.push(status);
        Ok(())
    })
    .await
    .unwrap();

    assert_eq!(outcome, Outcome::Cancel);
    assert!(detail_open_after_esc);
    assert!(statuses.iter().any(|s| s.contains("g…")));
    assert!(statuses.iter().any(|s| s.contains("y…")));
    // After the timeout redraw, `y…` disappears before the second `y` is read.
    let first_y = statuses.iter().position(|s| s.contains("y…")).unwrap();
    assert!(!statuses[first_y + 1].contains("y…"));
    // Only active key feedback needs a timer. Idle sessions block until input.
    assert!(events
        .polls
        .iter()
        .all(|&d| !d.is_zero() && d <= Duration::from_millis(1000)));
    assert_eq!(events.polls.len(), 4);
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn help_overlay_triggers_scrolls_blocks_confirm_and_restores_previous_view() {
    let (_dir, core) = open_temp_core().await;
    let id = core.create_text("help? target".into()).await.unwrap();

    // `?` stays typeable in Direct list and Vi Search.
    let mut direct = picker("");
    assert_eq!(
        select(&core, &mut direct, chars("?").chain([key(KeyCode::Enter)])).await,
        Outcome::PrintId(id.clone())
    );
    assert_eq!(direct.query, "?");

    let mut vi_search = vi_picker("");
    assert_eq!(
        select(
            &core,
            &mut vi_search,
            chars("/?").chain([key(KeyCode::Enter)]).chain(chars("yy"))
        )
        .await,
        Outcome::PrintId(id.clone())
    );
    assert_eq!(vi_search.query, "?");

    // `?` opens help in Direct preview, Vi normal list, and Vi preview; F1 opens in all modes.
    let mut state = picker("help");
    state.size = (40, 8);
    state.load(&core).await.unwrap();
    state.handle(&core, key(KeyCode::Tab)).await.unwrap();
    assert!(state.detail.is_some());

    // Direct preview `?` opens scrollable help; Enter/Tab cannot confirm.
    state.handle(&core, key(KeyCode::Char('?'))).await.unwrap();
    assert!(state.help.is_some());
    assert!(screen(&state).contains(text(messages::HELP_PRINT)));
    assert_eq!(
        state.handle(&core, key(KeyCode::Enter)).await.unwrap(),
        None
    );
    assert_eq!(state.handle(&core, key(KeyCode::Tab)).await.unwrap(), None);
    state.handle(&core, key(KeyCode::Down)).await.unwrap();
    assert_eq!(state.help.as_ref().unwrap().scroll, 1);
    state.handle(&core, key(KeyCode::End)).await.unwrap();
    assert!(state.help.as_ref().unwrap().scroll > 1);

    // Close help with each of Esc, ?, F1, q and confirm exact restoration.
    for close in [
        key(KeyCode::Esc),
        key(KeyCode::Char('?')),
        key(KeyCode::F(1)),
        key(KeyCode::Char('q')),
    ] {
        if state.help.is_none() {
            state.handle(&core, key(KeyCode::F(1))).await.unwrap();
        }
        assert!(state.help.is_some());
        assert_eq!(state.handle(&core, close).await.unwrap(), None);
        assert!(state.help.is_none());
        assert!(state.detail.is_some());
        assert_eq!(state.query, "help");
    }

    // F1 in Vi Search opens help and restores Search mode with cursor intact.
    let mut search_help = vi_picker("help");
    search_help.load(&core).await.unwrap();
    search_help
        .handle(&core, key(KeyCode::Char('i')))
        .await
        .unwrap();
    search_help.handle(&core, key(KeyCode::Left)).await.unwrap();
    assert_eq!(search_help.cursor, 3);
    search_help.handle(&core, key(KeyCode::F(1))).await.unwrap();
    assert!(search_help.help.is_some());
    assert!(!search_help.edit(&key(KeyCode::Char('x'))));
    search_help
        .handle(&core, key(KeyCode::Char('q')))
        .await
        .unwrap();
    assert!(search_help.help.is_none());
    assert!(matches!(search_help.mode, InputMode::Search));
    assert_eq!(search_help.cursor, 3);
    assert_eq!(search_help.query, "help");

    // Vi Normal `?` opens help and `yy` inside help cannot confirm; Ctrl+C quits.
    let mut vi_help = vi_picker("");
    assert_eq!(
        select(&core, &mut vi_help, chars("?yy").chain([ctrl('c')])).await,
        Outcome::Cancel
    );
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn side_preview_tracks_the_selection_without_taking_keyboard_focus() {
    use unicode_width::UnicodeWidthStr;
    let (dir, core) = open_temp_core().await;
    let path = dir.path().join("example.txt");
    std::fs::write(&path, "").unwrap();
    let file = core
        .create_clip_version(
            ClipPayload::Files(vec![path.to_str().unwrap().to_owned()]),
            None,
        )
        .await
        .unwrap();
    let first = core
        .create_text(format!("{}\nRight-only detail\x1b[31m", "你好".repeat(12)))
        .await
        .unwrap();
    let mut state = picker("");
    let mut frames = Vec::new();
    let mut events = ScriptedEvents::new([
        key(KeyCode::Down),
        key(KeyCode::Up),
        key(KeyCode::Tab),
        key(KeyCode::Esc),
        key(KeyCode::F(1)),
        key(KeyCode::Esc),
        Event::Resize(79, 8),
        Event::Resize(81, 8),
        Event::Paste("example".into()),
        key(KeyCode::Enter),
    ]);
    let outcome = run_session(&core, &mut state, &mut events, |s, _| {
        if s.side.is_some() && s.help.is_none() {
            assert!(s.can_edit());
            assert!(
                s.selected_id.as_ref() == Some(&first) || s.selected_id.as_ref() == Some(&file.id)
            );
            assert!(s.rows().iter().all(|(row, _)| row.width() <= 39));
            assert_eq!(s.page_size(), 5);
            #[cfg(unix)]
            {
                let mut out = Vec::new();
                s.render(&mut out)?;
                let out = String::from_utf8(out).unwrap();
                assert!(out.contains('│'));
                if s.selected_id.as_ref() == Some(&first) {
                    assert!(out.contains("Right-only detail\\u{1b}[31m"));
                    assert!(!out.contains(&first));
                } else {
                    assert!(out.contains("example.txt"));
                    assert!(!out.contains("Right-only"));
                }
            }
        }
        frames.push((
            s.size.0,
            s.side.is_some(),
            s.detail.is_some(),
            s.help.is_some(),
        ));
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(outcome, Outcome::PrintId(file.id));
    assert_eq!(
        &frames[..9],
        &[
            (80, true, false, false),
            (80, true, false, false),
            (80, true, false, false),
            (80, false, true, false),
            (80, true, false, false),
            (80, true, false, true),
            (80, true, false, false),
            (79, false, false, false),
            (81, true, false, false)
        ]
    );
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn side_images_wait_for_idle_and_repaint_only_for_changes() {
    let (_dir, core) = open_temp_core().await;
    for i in 1..=3 {
        core.create_clip_version(
            ClipPayload::Image {
                width: i,
                height: 2,
                rgba: vec![255; i as usize * 8],
            },
            None,
        )
        .await
        .unwrap();
    }
    use TimedStep::{Event as Press, Timeout};
    let mut events = TimedEvents::new([
        Press(key(KeyCode::Down)),
        Timeout,
        Press(key(KeyCode::Down)),
        Timeout,
        Press(key(KeyCode::Down)),
        Press(key(KeyCode::F(1))),
        Press(key(KeyCode::Esc)),
        Press(Event::Resize(78, 20)),
        Press(Event::Resize(100, 20)),
        Timeout,
        Press(ctrl('c')),
    ]);
    let mut images = Vec::new();
    let mut state = vi_picker("");
    let outcome = run_session(&core, &mut state, &mut events, |s, redraw| {
        if redraw == Redraw::Full && s.image_scroll().is_some() {
            let item = s.selected_item().unwrap();
            assert!(s.side.is_some() && s.split_layout().is_some());
            #[cfg(unix)]
            {
                let mut out = Vec::new();
                s.render(&mut out)?;
                let frame = String::from_utf8(out).unwrap();
                let (before, _) = frame.split_once("\x1b[38;2;").expect("side image");
                let (_, position) = before.rsplit_once("\x1b[").unwrap();
                let (_, x) = position.trim_end_matches('H').split_once(';').unwrap();
                assert!(x.parse::<u16>().unwrap() > s.size.0 / 2);
            }
            images.push(item.width.unwrap());
        }
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(outcome, Outcome::Cancel);
    assert_eq!(images, [2, 1, 1, 1]);
    core.shutdown().await.unwrap();
}
