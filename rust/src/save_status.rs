//! The map and tag editor share a single staged save job.
use super::*;
use mca_selector::operations::{Phase, WriteProgress};

impl Studio {
    /// Install this before opening a file dialog. Even a very fast write
    /// must be protected before a worker can create its first temporary file.
    pub(super) fn prepare_output(&mut self, writes: bool) -> jobs::OutputJob {
        debug_assert!(!self.busy && self.writing.is_none());
        let progress = Arc::new(WriteProgress::default());
        self.writing = writes.then(|| progress.clone());
        jobs::OutputJob {
            writers: self.processing.writers,
            progress,
        }
    }

    pub(super) fn guard_close(window: &Window, cx: &Context<Self>) {
        let studio = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let Ok((writing, dirty)) = studio.read_with(cx, |s, _| {
                (
                    s.writing.clone(),
                    s.inspector.as_ref().is_some_and(Editor::dirty),
                )
            }) else {
                return true;
            };
            if let Some(progress) = writing {
                let mut choices = vec![PromptButton::cancel(tr("Keep open"))];
                if progress.phase().cancellable() {
                    choices.push(PromptButton::ok(tr("Cancel save")));
                }
                let answer = window.prompt(
                    PromptLevel::Info,
                    tr("Save in progress"),
                    Some(tr(
                        "Wait for the operation to finish before closing MCA Selector.",
                    )),
                    &choices,
                    cx,
                );
                cx.spawn(async move |_| {
                    if answer.await == Ok(1) {
                        // Scope the response to this operation even if it
                        // completed while the native prompt was visible.
                        progress.cancel();
                    }
                })
                .detach();
                return false;
            }
            if !dirty {
                return true;
            }
            let answer = window.prompt(
                PromptLevel::Warning,
                tr("Discard unsaved NBT changes?"),
                None,
                &[
                    PromptButton::cancel(tr("Keep open")),
                    PromptButton::ok(tr("Discard and close")),
                ],
                cx,
            );
            let studio = studio.clone();
            window
                .spawn(cx, async move |cx| {
                    if answer.await == Ok(1) {
                        let _ = cx.update(|window, cx| {
                            if studio
                                .read_with(cx, |s, _| s.writing.is_none())
                                .unwrap_or(true)
                            {
                                window.remove_window();
                            }
                        });
                    }
                })
                .detach();
            false
        });
    }

    pub(super) fn can_cancel_save(&self) -> bool {
        self.writing
            .as_ref()
            .is_some_and(|p| p.phase().cancellable())
    }

    pub(super) fn save_status(&self) -> Option<String> {
        Some(match self.writing.as_ref()?.phase() {
            Phase::Waiting => return None,
            Phase::Preparing => tr("Preparing copy…").into(),
            Phase::Writing { layer, done, total } if done < total => {
                let label = match layer {
                    "script" => tr("Script"),
                    "cache" => tr("Build cache"),
                    _ => layer,
                };
                format!(
                    "{}   ·   {}   ·   {} / {}",
                    tr("Saving"),
                    label,
                    formatted(done as u64),
                    formatted(total as u64)
                )
            }
            Phase::Writing { .. } => tr("Finishing files…").into(),
            Phase::Cancelling => tr("Cancelling…").into(),
            Phase::Publishing | Phase::Finished => tr("Finishing save…").into(),
        })
    }
}
