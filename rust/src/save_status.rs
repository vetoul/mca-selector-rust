//! The map and tag editor share a single staged save job.
use super::*;
use mca_selector::operations::{Phase, WriteProgress};

impl Studio {
    /// Install this before opening a file dialog. Even a very fast write
    /// must be protected before a worker can create its first temporary file.
    pub(super) fn prepare_output(&mut self) -> jobs::OutputJob {
        debug_assert!(!self.busy && self.writing.is_none());
        let progress = Arc::new(WriteProgress::default());
        self.writing = Some(progress.clone());
        jobs::OutputJob {
            writers: self.processing.active.writers(),
            progress,
        }
    }

    pub(super) fn unsaved_selection(&self) -> bool {
        (self.selected.inverted || !self.selected.regions.is_empty())
            && self.saved_selection.as_ref() != Some(&self.selected)
    }

    /// Opening a different terrain index clears the selection and its entire
    /// undo stack. Confirmation applies only to the selection shown then.
    pub(super) fn guard_open(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        open: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.busy || self.inspector.is_some() {
            return;
        }
        if !self.unsaved_selection() {
            return open(self, window, cx);
        }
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
                    if !s.busy
                        && s.inspector.is_none()
                        && selection.as_ptr() == Arc::as_ptr(&s.selected)
                    {
                        open(s, win, cx);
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

    pub(super) fn quit(window: &Window, cx: &mut Context<Self>) {
        let studio = cx.weak_entity();
        // Run the native close checks after the key handler releases the view.
        window.defer(cx, move |window, cx| {
            if Self::request_close(studio, window, cx) {
                window.remove_window();
            }
        });
    }

    fn request_close(studio: WeakEntity<Self>, window: &mut Window, cx: &mut App) -> bool {
        let Ok((writing, draft, unsaved, selection, scripts)) = studio.read_with(cx, |s, _| {
            (
                s.writing.clone(),
                s.inspector.as_ref().and_then(Editor::dirty_revision),
                s.unsaved_selection(),
                Arc::downgrade(&s.selected),
                s.unsaved_scripts(),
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
        let dirty = draft.is_some();
        if !dirty && !unsaved && scripts.is_empty() {
            preferences::placement::remember(window, cx);
            return true;
        }
        let (title, detail) = match (dirty, unsaved) {
            (true, true) => (
                "Discard unsaved NBT changes?",
                Some(tr("There is an unsaved selection.")),
            ),
            (true, false) => ("Discard unsaved NBT changes?", None),
            (false, true) => (
                "Unsaved selection",
                Some(tr("Use Save CSV to keep the selection before continuing.")),
            ),
            (false, false) => ("Unsaved script", None),
        };
        let script_warning = (!scripts.is_empty()).then(|| tr("There is an unsaved script."));
        let detail = [detail, script_warning]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n");
        let answer = window.prompt(
            PromptLevel::Warning,
            tr(title),
            (!detail.is_empty()).then_some(detail.as_str()),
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
                                    && s.unsaved_scripts() == scripts
                                    && s.inspector
                                        .as_ref()
                                        .and_then(Editor::dirty_revision)
                                        .is_none_or(|revision| {
                                            draft
                                                .as_ref()
                                                .is_some_and(|shown| Rc::ptr_eq(shown, &revision))
                                        })
                            })
                            .unwrap_or(true)
                        {
                            preferences::placement::remember(window, cx);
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
            Phase::Writing {
                layer: "clipboard",
                done,
                total,
            } => scan_status::region_progress("Loading copied chunks…", done, total),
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
    fn invert_regions_preserves_empty_slots_and_undo_across_reload(cx: &mut gpui::TestAppContext) {
        use mca_selector::selection::Mask;
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let mut world = World::open(temp.path()).unwrap();
        // Only three chunks exist. The CSV also refers to a missing region.
        let mut present = Mask::default();
        present.set(0, true);
        present.set(31, true);
        world.regions.insert(Region(-1, 0), present);
        present.set(31, false);
        world.regions.insert(Region(0, 0), present);
        world.count = 3;
        let csv = b"-1;0;-1;0\n0;0\n3;-2;96;-64\n3;-2;127;-33\n";
        let seed = Arc::new(Selection::read(csv.as_slice()).unwrap());
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            // Render only the in-memory occupancy masks. GPUI's test
            // scheduler cannot dispatch real terrain workers.
            studio.camera.scale = viewport::TERRAIN_SCALE / 2.;
            studio.world = Some(Arc::new(world));
            studio.apply(seed.clone());
            studio.saved_selection = Some(seed.clone());
            assert_eq!(studio.count, 2);
            studio
        });
        cx.simulate_keystrokes("ctrl-shift-u");
        let flipped = view.update(cx, |s, _| {
            assert_eq!(s.count, 1);
            assert_eq!(s.selected.regions.len(), 2);
            assert!(!s.selected.regions.contains_key(&Region(0, 0)));
            for r in [Region(-1, 0), Region(3, -2)] {
                assert_eq!(s.selected.mask(r), seed.mask(r).inverted());
            }
            let mut bytes = Vec::new();
            s.selected.write(&mut bytes).unwrap();
            assert_eq!(bytes.iter().filter(|&&c| c == b'\n').count(), 2045);
            assert!(s.unsaved_selection());
            // A full region appears on reload.
            let mut updated = World::open(temp.path()).unwrap();
            updated.regions = s.world.as_ref().unwrap().regions.clone();
            updated.regions.insert(Region(3, -2), Mask::FULL);
            updated.count = 1027;
            s.world = Some(Arc::new(updated));
            s.apply(s.selected.clone());
            assert_eq!(s.count, 1023);
            s.selected.clone()
        });
        cx.simulate_keystrokes("ctrl-z");
        view.read_with(cx, |s, _| {
            assert_eq!(s.selected, seed);
            assert_eq!(s.count, 4);
            assert!(!s.unsaved_selection());
        });
        cx.simulate_keystrokes("ctrl-y");
        view.read_with(cx, |s, _| {
            assert_eq!(s.selected, flipped);
            assert_eq!(s.count, 1023);
        });
        cx.simulate_keystrokes("ctrl-u ctrl-shift-u");
        view.read_with(cx, |s, _| {
            assert!(s.selected.inverted);
            assert_eq!(s.selected.regions, flipped.regions);
            assert_eq!(s.count, 4);
            assert_eq!(s.undo.len(), 2);
        });
    }

    #[gpui::test]
    fn hidden_overlay_edits_survive_presets_and_world_switches(cx: &mut TestAppContext) {
        use mca_selector::overlay::{Metric, Overlay};
        let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
        view.update(cx, |s, _| {
            s.map
                .install(Overlay::preset(Metric::Blocks), "stone".into());
            s.map.remember().unwrap();
            s.map
                .install(Overlay::preset(Metric::Script), "unfinished(".into());
            s.enter_dimension(Ok(None));
            assert!(!s.map.active);
            s.map.choose(0).unwrap();
            assert_eq!(s.map.data, "stone");
            assert_eq!(
                s.unsaved_scripts(),
                vec![(ScriptTarget::Overlay, "unfinished(".into())]
            );
        });
        assert!(!cx.update(|win, cx| Studio::request_close(view.downgrade(), win, cx)));
        assert_eq!(cx.pending_prompt().unwrap().0, "Unsaved script");
        cx.simulate_prompt_answer("Keep open");
        cx.run_until_parked();
        view.update(cx, |s, _| {
            for _ in 0..Metric::ALL.len() {
                s.control(Control::Cycle);
                if s.map.overlay.metric == Metric::Script {
                    break;
                }
            }
            assert_eq!(s.map.data, "unfinished(");
            assert!(!s.map.active && !s.error);
        });
        view.update_in(cx, |s, win, cx| s.act(Action::Heat(true), win, cx));
        view.read_with(cx, |s, _| assert!(!s.map.active && s.error));
    }

    #[gpui::test]
    fn closing_checks_all_script_drafts_and_ignores_an_old_discard(cx: &mut TestAppContext) {
        use mca_selector::overlay::{Metric, Overlay};
        let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
        let close = |cx: &mut gpui::VisualTestContext| {
            cx.update(|win, cx| Studio::request_close(view.downgrade(), win, cx))
        };
        cx.update(|_, cx| {
            view.update(cx, |s, _| {
                s.filter.query = "Script: x > 0".into();
                s.tools.fields = "Script: // work in progress".into();
                s.map.overlay = Overlay::preset(Metric::Script);
                s.map.data = "x + z".into();
                assert_eq!(s.unsaved_scripts().len(), 3);
            })
        });
        assert!(!close(cx));
        assert_eq!(cx.pending_prompt().unwrap().0, "Unsaved script");
        cx.simulate_prompt_answer("Keep open");
        cx.run_until_parked();
        assert!(!close(cx));
        cx.update(|_, cx| view.update(cx, |s, _| s.map.data = "x + 1".into()));
        cx.simulate_prompt_answer("Discard and close");
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        assert_eq!(view.read_with(cx, |s, _| s.map.data.clone()), "x + 1");
        cx.update(|_, cx| {
            view.update(cx, |s, _| {
                for (target, _) in s.unsaved_scripts() {
                    let text = target.body(s.script_field(target)).unwrap().to_owned();
                    s.finish_script(target, text, PathBuf::from("saved.rhai"), Ok(()));
                }
            })
        });
        assert!(close(cx));
    }

    #[gpui::test]
    fn quit_confirms_only_the_draft_that_was_visible(cx: &mut TestAppContext) {
        use mca_selector::{fixture, tags::Document};
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test");
        fixture::generate(&path, 1, false).unwrap();
        let world = World::open(&path).unwrap();
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let doc = Document::open(&world, &selection).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.inspector = Some(Editor::new(doc));
            studio
        });
        view.update_in(cx, |s, win, cx| s.act(Action::Tag(Tool::Row(1)), win, cx));
        cx.simulate_keystrokes("ctrl-c ctrl-v");
        assert!(!cx.update(|win, cx| Studio::request_close(view.downgrade(), win, cx)));
        assert_eq!(
            cx.pending_prompt().unwrap().0,
            "Discard unsaved NBT changes?"
        );
        view.update_in(cx, |s, win, cx| s.act(Action::Tag(Tool::Paste), win, cx));
        cx.simulate_prompt_answer("Discard and close");
        cx.run_until_parked();
        assert_eq!(
            cx.windows().len(),
            1,
            "A newer edit must keep the window open"
        );
        view.read_with(cx, |s, _| assert_eq!(s.tags.name, "InhabitedTime2"));

        cx.simulate_keystrokes("ctrl-q");
        assert!(cx.has_pending_prompt());
        view.update_in(cx, |s, win, cx| s.act(Action::Tag(Tool::Undo), win, cx));
        cx.simulate_prompt_answer("Discard and close");
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        cx.simulate_keystrokes("ctrl-q");
        cx.simulate_prompt_answer("Discard and close");
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
    }

    #[gpui::test]
    fn quit_keeps_a_pending_save_open(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.writing = Some(Arc::new(WriteProgress::default()));
            studio
        });
        cx.simulate_keystrokes("ctrl-q");
        assert_eq!(cx.pending_prompt().unwrap().0, "Save in progress");
        cx.simulate_prompt_answer("Keep open");
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        view.update(cx, |s, _| s.writing = None);
        cx.simulate_keystrokes("ctrl-q");
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
    }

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
            deliver(
                &mut app,
                Update::Opened(world.clone(), Ok(vec![]), None, Ok(None)),
                cx,
            );
            assert!(app.selected.contains(77, 77));
            assert!(app.unsaved_selection());
            app.opening_from = Some(Arc::downgrade(&app.selected));
            deliver(
                &mut app,
                Update::Opened(world, Ok(vec![]), None, Ok(None)),
                cx,
            );
            assert!(!app.unsaved_selection());
            assert!(app.saved_selection.is_none() && app.undo.is_empty());
            app
        });
    }
}
