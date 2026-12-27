//! A session owns only the cursor and undo stack. Remaining rows stay in the
//! durable paste queue, including when the program exits midway through a run.
mod keys;

use super::{conflict, invalid, unavailable, Tools};
use crate::{clipboard::ClipboardService, AppState};
use keys::{Keys, Monitor, Press};
use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use uclip_core::{workflow::DeskState, AppError, ClipVersion, CoreService};

pub(super) struct Session {
    active: Arc<AtomicBool>,
    automatic: bool,
    done: Vec<ClipVersion>,
    prepared: Option<ClipVersion>,
    prepared_at: Instant,
    generation: Option<u64>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

#[derive(Serialize)]
pub(super) struct Progress {
    done: usize,
    automatic: bool,
    paused: bool,
}

impl Session {
    pub(super) fn progress(&self, desk: &DeskState) -> Progress {
        let paused = desk.queue.first().is_some_and(|first| {
            self.prepared
                .as_ref()
                .is_none_or(|clip| first.id != clip.id || first.revision != clip.expected_revision)
        });
        Progress {
            done: self.done.len(),
            automatic: self.automatic,
            paused,
        }
    }

    async fn prepare(
        &mut self,
        core: &CoreService,
        clipboard: &ClipboardService,
        previous: Option<u64>,
    ) -> Result<(), AppError> {
        self.prepared = None;
        self.generation = None;
        let Some(row) = core.desk().await?.queue.into_iter().next() else {
            return Ok(());
        };
        let clip = ClipVersion {
            id: row.id,
            expected_revision: row.revision,
        };
        self.generation = clipboard
            .prepare_queue(clip.clone(), previous, self.active.clone())
            .await?;
        self.prepared_at = Instant::now();
        self.prepared = Some(clip);
        Ok(())
    }

    async fn advance(
        &mut self,
        core: &CoreService,
        clipboard: &ClipboardService,
    ) -> Result<(), AppError> {
        let current = self.prepared.take().ok_or_else(conflict)?;
        let previous = self.generation.take();
        if let Some(expected) = previous {
            if clipboard.generation().await? != expected {
                return Err(conflict());
            }
        }
        self.done.push(core.step_queue(current, false).await?);
        self.prepare(core, clipboard, previous).await
    }
}

pub(super) async fn change(
    app: &AppHandle,
    tools: &Tools,
    core: &CoreService,
    clipboard: &ClipboardService,
    action: &str,
) -> Result<(), AppError> {
    let mut slot = tools.sequence.lock().await;
    if action == "queueStop" {
        *slot = None;
        return Ok(());
    }
    if action == "queueStart" {
        if slot.is_some() {
            return Err(conflict());
        }
        let active = Arc::new(AtomicBool::new(true));
        let mut session = Session {
            active: active.clone(),
            automatic: false,
            done: Vec::new(),
            prepared: None,
            prepared_at: Instant::now(),
            generation: None,
        };
        session.prepare(core, clipboard, None).await?;
        if session.prepared.is_none() {
            // Opening an empty queue should just show the queue editor.
            return Ok(());
        }
        let keys = Monitor::new().and_then(|monitor| Some((monitor.read()?, monitor)));
        session.automatic = keys.is_some();
        let handle = app.clone();
        std::thread::Builder::new()
            .name("uclip-paste-queue".into())
            .spawn(move || observe(handle, active, keys))
            .map_err(|_| unavailable())?;
        *slot = Some(session);
    } else {
        let session = slot.as_mut().ok_or_else(conflict)?;
        match action {
            "queueUndo" => {
                let clip = session.done.last().ok_or_else(invalid)?.clone();
                core.step_queue(clip, true).await?;
                session.done.pop();
                session.prepare(core, clipboard, None).await?;
            }
            "queueResume" => session.prepare(core, clipboard, None).await?,
            "queueAdvance" if !session.automatic => session.advance(core, clipboard).await?,
            _ => return Err(invalid()),
        }
    }
    if slot.as_ref().is_some_and(|s| s.prepared.is_some()) {
        clipboard.return_to_receiver();
    }
    Ok(())
}

fn observe(app: AppHandle, active: Arc<AtomicBool>, mut keys: Option<(Keys, Monitor)>) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let mut last_check = Instant::now();
    let mut pending: Option<Instant> = None;
    while active.load(Ordering::Acquire) {
        let mut press = None;
        let mut observed = Instant::now();
        if let Some((previous, monitor)) = keys.as_mut() {
            if let Some(now) = monitor.read() {
                match now.pressed(*previous) {
                    Some(Press::Exit) => press = Some(Press::Exit),
                    Some(Press::Paste) if pending.is_none() && monitor.receiver_focused(&app) => {
                        pending = Some(observed);
                    }
                    _ => {}
                }
                *previous = now;
                // Leave the clipboard alone until key-up, even under key repeat.
                // Very fast taps also need a short grace period for delayed readers.
                if press.is_none() && !now.paste_key_down() {
                    if let Some(start) =
                        pending.filter(|t| t.elapsed() >= Duration::from_millis(55))
                    {
                        pending = None;
                        press = Some(Press::Paste);
                        observed = start;
                    }
                }
            } else {
                keys = None;
                last_check -= Duration::from_secs(1);
            }
        }
        if press.is_some() || last_check.elapsed() >= Duration::from_millis(250) {
            last_check = Instant::now();
            if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(false) {
                press = Some(Press::Exit);
            }
            tauri::async_runtime::block_on(update(&app, &active, press, observed, keys.is_some()));
        }
        std::thread::sleep(Duration::from_millis(if keys.is_some() { 5 } else { 200 }));
    }
}

async fn update(
    app: &AppHandle,
    active: &Arc<AtomicBool>,
    press: Option<Press>,
    observed: Instant,
    automatic: bool,
) {
    let tools = app.state::<Tools>();
    let state = app.state::<AppState>();
    let mut slot = tools.sequence.lock().await;
    let Some(session) = slot.as_mut().filter(|s| Arc::ptr_eq(&s.active, active)) else {
        return;
    };
    let mut changed = false;
    if !automatic && session.automatic {
        session.automatic = false;
        changed = true;
    }
    if press == Some(Press::Exit) {
        *slot = None;
        changed = true;
    } else if let (Ok(clipboard), Ok(core)) = (&state.clipboard, &state.core) {
        // Ignore a key from before a concurrent undo or resume.
        if press == Some(Press::Paste)
            && session.prepared.is_some()
            && observed >= session.prepared_at
        {
            // On conflict the item stays queued and the session is paused.
            let _ = session.advance(core, clipboard).await;
            changed = true;
            let _ = app.emit_to("main", "history-changed", ());
        } else if let Some(expected) = session.generation {
            if clipboard.generation().await.ok() != Some(expected) {
                session.prepared = None;
                session.generation = None;
                changed = true;
            }
        }
    }
    if changed {
        let _ = app.emit_to("main", "workflow-changed", ());
    }
}
