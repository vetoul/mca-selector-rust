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

    pub(super) fn unsaved_selection(&self) -> bool {
        (self.selected.inverted || !self.selected.regions.is_empty())
            && self.saved_selection.as_ref() != Some(&self.selected)
    }

    /// Opening a different terrain index clears the selection and its entire
    /// undo stack. Confirmation applies only to the selection shown then.
    pub(super) fn confirm_open(&self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let selection = Arc::downgrade(&self.selected);
        let answer = window.prompt(
            PromptLevel::Warning,
            tr("Unsaved selection"),
            Some(tr("Use Save CSV to keep the selection before continuing.")),
            &[
                PromptButton::cancel(tr("Cancel")),
                PromptButton::ok(tr("Discard selection")),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(1) {
                let _ = this.update_in(cx, |s, win, cx| {
                    if !s.busy && selection.as_ptr() == Arc::as_ptr(&s.selected) {
                        s.dispatch(action, win, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn guard_close(window: &Window, cx: &Context<Self>) {
        let studio = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            Self::request_close(studio.clone(), window, cx)
        });
    }

    fn request_close(studio: WeakEntity<Self>, window: &mut Window, cx: &mut App) -> bool {
        let Ok((writing, dirty, unsaved, selection)) = studio.read_with(cx, |s, _| {
            (
                s.writing.clone(),
                s.inspector.as_ref().is_some_and(Editor::dirty),
                s.unsaved_selection(),
                Arc::downgrade(&s.selected),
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
        if !dirty && !unsaved {
            return true;
        }
        let (title, detail) = match (dirty, unsaved) {
            (true, true) => (
                "Discard unsaved NBT changes?",
                Some(tr("There is an unsaved selection.")),
            ),
            (true, false) => ("Discard unsaved NBT changes?", None),
            _ => (
                "Unsaved selection",
                Some(tr("Use Save CSV to keep the selection before continuing.")),
            ),
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            tr(title),
            detail,
            &[
                PromptButton::cancel(tr("Keep open")),
                PromptButton::ok(tr("Discard and close")),
            ],
            cx,
        );
        window
            .spawn(cx, async move |cx| {
                if answer.await == Ok(1) {
                    let _ = cx.update(|window, cx| {
                        if studio
                            .read_with(cx, |s, _| {
                                s.writing.is_none()
                                    && selection.as_ptr() == Arc::as_ptr(&s.selected)
                                    && (dirty || !s.inspector.as_ref().is_some_and(Editor::dirty))
                            })
                            .unwrap_or(true)
                        {
                            window.remove_window();
                        }
                    });
                }
            })
            .detach();
        false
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

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn selection_prompts_cancel_and_reject_stale_answers(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        let close = |cx: &mut VisualTestContext| {
            cx.update(|win, cx| Studio::request_close(view.downgrade(), win, cx))
        };
        assert!(close(cx));
        cx.update(|_, cx| {
            view.update(cx, |app, _| {
                let mut selection = Selection::default();
                selection.set(-77, 1, true);
                app.change(selection);
            })
        });
        assert!(!close(cx));
        assert_eq!(cx.pending_prompt().unwrap().0, "Unsaved selection");
        cx.simulate_prompt_answer("Keep open");
        cx.run_until_parked();
        assert!(view.read_with(cx, |s, _| s.unsaved_selection()));

        // Never launch an actual file picker or worker in a GPUI test.
        let open = |cx: &mut VisualTestContext| {
            cx.update(|win, cx| view.update(cx, |app, cx| app.act(Action::OpenRecent(0), win, cx)))
        };
        open(cx);
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(view.read_with(cx, |s, _| s.opening_from.is_none()));
        open(cx);
        cx.update(|_, cx| view.update(cx, |app, _| app.record(SelectionEdit::Invert)));
        cx.simulate_prompt_answer("Discard selection");
        cx.run_until_parked();
        assert!(view.read_with(cx, |s, _| s.opening_from.is_none()));
        assert!(!close(cx));
        cx.update(|_, cx| view.update(cx, |app, _| app.record(SelectionEdit::Invert)));
        cx.simulate_prompt_answer("Discard and close");
        cx.run_until_parked();
        assert!(view.read_with(cx, |s, _| s.unsaved_selection()));
        cx.update(|_, cx| view.update(cx, |app, _| app.change(Selection::default())));
        assert!(close(cx));
    }

    #[gpui::test]
    fn selection_saved_state_follows_csv_snapshot_across_undo_and_reload(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("region")).unwrap();
        let world = Arc::new(World::open(tmp.path()).unwrap());
        cx.add_window_view(|window, cx| {
            let mut app = Studio::empty(None, window, cx);
            app.world = Some(world.clone());
            let deliver = |app: &mut Studio, update, cx: &mut Context<Studio>| {
                app.inbox.push_back(Message::Job(Ok(update)));
                app.poll(cx);
            };
            let mut csv = Selection::default();
            csv.set(-1, 3, true);
            let initial = app.selected.clone();
            deliver(&mut app, Update::LoadedSelection(initial, csv), cx);
            assert!(!app.unsaved_selection());
            app.act(Action::Invert, window, cx);
            assert!(app.unsaved_selection());
            app.act(Action::Undo, window, cx);
            assert!(!app.unsaved_selection());
            app.act(Action::Redo, window, cx);
            let saved = app.selected.clone();
            app.act(Action::Invert, window, cx);
            deliver(
                &mut app,
                Update::SavedSelection(saved, "saved.csv".into()),
                cx,
            );
            assert!(app.unsaved_selection());
            app.act(Action::Undo, window, cx);
            assert!(!app.unsaved_selection());
            app.act(Action::Redo, window, cx);
            deliver(&mut app, Update::Reloaded(world.clone(), None), cx);
            assert!(app.unsaved_selection());
            app.opening_from = Some(Arc::downgrade(&app.selected));
            let mut fresh = Selection::default();
            fresh.set(77, 77, true);
            app.change(fresh);
            deliver(&mut app, Update::Opened(world.clone(), Ok(vec![])), cx);
            assert!(app.selected.contains(77, 77));
            assert!(app.unsaved_selection());
            app.opening_from = Some(Arc::downgrade(&app.selected));
            deliver(&mut app, Update::Opened(world, Ok(vec![])), cx);
            assert!(!app.unsaved_selection());
            assert!(app.saved_selection.is_none() && app.undo.is_empty());
            app
        });
    }
}
