//! Script history never runs scripts. Explicit opens stage source for review.
use super::*;
use mca_selector::overlay::Metric;

pub(super) enum Request {
    New,
    Load(Option<PathBuf>),
}

#[derive(Default)]
pub(super) struct ScriptFiles {
    pub(super) recent: Option<(ScriptTarget, Vec<PathBuf>)>,
    pub(super) reveal: Rc<Cell<bool>>,
    // Snapshots belong to this session. SQLite stores paths only.
    clean: [Option<String>; 3],
}

impl ScriptFiles {
    fn unsaved(&self, target: ScriptTarget, field: &str) -> bool {
        let Some(body) = target.body(field) else {
            return false;
        };
        let saved = self.clean[target as usize].as_deref();
        if target == ScriptTarget::Overlay
            && saved.is_none()
            && Some(body) == Metric::Script.default_data()
        {
            return false;
        }
        saved != Some(body)
    }
}

impl Studio {
    pub(super) fn script_field(&self, target: ScriptTarget) -> &str {
        match target {
            ScriptTarget::Filter => &self.filter.query,
            ScriptTarget::Change => &self.tools.fields,
            ScriptTarget::Overlay => self.map.script_source(),
        }
    }

    pub(super) fn unsaved_scripts(&self) -> Vec<(ScriptTarget, String)> {
        [
            ScriptTarget::Filter,
            ScriptTarget::Change,
            ScriptTarget::Overlay,
        ]
        .into_iter()
        .filter(|&target| self.scripts.unsaved(target, self.script_field(target)))
        .map(|target| (target, self.script_field(target).to_owned()))
        .collect()
    }

    pub(super) fn finish_script(
        &mut self,
        target: ScriptTarget,
        source: String,
        history: anyhow::Result<()>,
    ) {
        self.scripts.clean[target as usize] = Some(source);
        self.scripts.recent = None;
        if history.is_err() {
            self.status.push_str("   ·   ");
            self.status.push_str(tr("Could not update recent scripts"));
        }
    }

    pub(super) fn save_script(&mut self, target: ScriptTarget) {
        if !self.busy
            && let Some(source) = target.body(self.script_field(target)).map(str::to_owned)
        {
            let progress = self.prepare_output(true).progress;
            self.start("Save script as…", move || target.save(&source, &progress));
        }
    }

    fn begin_script(&mut self, target: ScriptTarget, request: Request, before: String) {
        if target == ScriptTarget::Overlay && self.map.overlay.metric != Metric::Script {
            return;
        }
        match request {
            Request::New => {
                self.scripts.recent = None;
                self.new_script_field(target);
                self.status = tr("Ready").into();
                self.error = false;
            }
            Request::Load(path) => self.start("Loading script…", move || {
                jobs::load_script(target, path, before)
            }),
        }
    }

    pub(super) fn request_script(
        &mut self,
        target: ScriptTarget,
        request: Request,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let before = self.script_field(target).to_owned();
        if !self.scripts.unsaved(target, &before) {
            self.begin_script(target, request, before);
            return;
        }
        let answer = win.prompt(
            PromptLevel::Warning,
            tr("Unsaved script"),
            Some(tr("There is an unsaved script.")),
            &[
                PromptButton::cancel(tr("Cancel")),
                PromptButton::ok(tr("Discard edits")),
            ],
            cx,
        );
        cx.spawn_in(win, async move |this, cx| {
            if answer.await == Ok(1) {
                let _ = this.update(cx, |s, cx| {
                    if !s.busy && s.script_field(target) == before {
                        s.begin_script(target, request, before);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn script_controls(
        &self,
        cx: &mut Context<Self>,
        target: ScriptTarget,
    ) -> impl IntoElement + use<> {
        let load = match target {
            ScriptTarget::Filter => "Load filter script…",
            ScriptTarget::Change => "Load change script…",
            ScriptTarget::Overlay => "Load overlay script…",
        };
        let list = self.scripts.recent.as_ref().filter(|(t, _)| *t == target);
        let mut panel = div()
            .when(list.is_some() && self.scripts.reveal.get(), |panel| {
                let scroll = self
                    .panel_scroll(match target {
                        ScriptTarget::Filter => ScrollPanel::Selection,
                        ScriptTarget::Change => ScrollPanel::Tools,
                        ScriptTarget::Overlay => ScrollPanel::View,
                    })
                    .clone();
                let reveal = self.scripts.reveal.clone();
                // Use the new content height and the actual offset from this
                // layout. Do this once so the next wheel gesture wins.
                panel.on_children_prepainted(move |rows, win, _| {
                    let Some(first) = rows.first() else { return };
                    let bounds = scroll.bounds();
                    if bounds.size.height > px(0.) && reveal.replace(false) {
                        let at = scroll.offset();
                        let y = (at.y + bounds.top() - first.top() + px(4.))
                            .clamp(-scroll.max_offset().y, px(0.));
                        scroll.set_offset(point(at.x, y));
                        win.on_next_frame(|win, _| win.refresh());
                    }
                })
            })
            .id("script-files")
            .flex()
            .flex_col()
            .gap_2()
            .child(button(cx, load, Action::Script(target), false))
            .child(
                row()
                    .flex_wrap()
                    .child(button(cx, "New", Action::NewScript(target), false).flex_grow(1.))
                    .child(
                        button(
                            cx,
                            "Open recent",
                            Action::RecentScripts(target),
                            list.is_some(),
                        )
                        .flex_grow(1.),
                    ),
            );
        if let Some((_, paths)) = list {
            if paths.is_empty() {
                panel = panel.child(
                    div()
                        .text_color(rgb(MUTED))
                        .text_size(px(12.))
                        .child(tr("No recent scripts")),
                );
            } else {
                for (i, path) in paths.iter().enumerate() {
                    let name = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let location = path.parent().unwrap_or(path).display().to_string();
                    panel = panel.child(
                        div()
                            .id(("recent-script", i))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(rgb(BASE))
                            .hover(|s| s.bg(rgb(0x33475b)))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .truncate()
                                    .text_ellipsis_middle()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(MUTED))
                                    .truncate()
                                    .text_ellipsis_start()
                                    .child(location),
                            )
                            .on_click(cx.listener(move |s, _, win, cx| {
                                s.act(Action::OpenScript(target, i), win, cx)
                            })),
                    );
                }
                panel = panel.child(button(
                    cx,
                    "Clear script history",
                    Action::ClearScripts(target),
                    false,
                ));
            }
        }
        if target.body(self.script_field(target)).is_some() {
            panel = panel.child(button(
                cx,
                "Save script as…",
                Action::SaveScript(target),
                false,
            ));
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    #[ignore = "requires Windows and a GPU to read back the compact history panel"]
    fn recent_script_frames() -> anyhow::Result<()> {
        use anyhow::ensure;
        use std::time::{Duration, Instant};
        compact_layout::compact_async(
            "MCA_SELECTOR_RECENT_SCRIPT_FRAMES",
            async |cx, handle, output| {
                let dir = tempfile::tempdir()?;
                let folder = dir.path().join("Recent script checks");
                mca_selector::fixture::generate(&folder, 1, false)?;
                let world = Arc::new(World::open(&folder)?);
                for (name, target, panel) in [
                    ("filter", ScriptTarget::Filter, ScrollPanel::Selection),
                    ("change", ScriptTarget::Change, ScrollPanel::Tools),
                    ("overlay", ScriptTarget::Overlay, ScrollPanel::View),
                ] {
                    cx.update_window(handle, |root,win,cx| {
                    let studio = root.downcast::<Studio>().unwrap();
                    studio.update(cx,|s,cx| {
                        s.accept_index(world.clone());
                        s.tools_open = target == ScriptTarget::Change;
                        s.map.open = target == ScriptTarget::Overlay;
                        s.map.section = map_controls::Section::Overlay;
                        s.map.overlay = mca_selector::overlay::Overlay::preset(Metric::Script);
                        s.filter.options = true;
                        s.panel_scroll(panel).set_offset(Default::default());
                        let paths = (0..10).map(|i| PathBuf::from(format!(
                            "C:/Samples/Shared/Very long directory name/森林 {i}/Example script for testing a long filename {i}.rhai"))).collect();
                        s.inbox.push_back(Message::Job(Ok(Update::ScriptList(target,paths))));
                        cx.notify();
                    });
                    win.draw(cx).clear(cx);
                })?;
                    let since = Instant::now();
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(25))
                            .await;
                        if cx.update_window(handle, |root, win, cx| -> anyhow::Result<bool> {
                            let studio = root.downcast::<Studio>().unwrap();
                            win.draw(cx).clear(cx);
                            let scroll = studio.read(cx).panel_scroll(panel);
                            if scroll.offset().y >= px(-10.) {
                                return Ok(false);
                            }
                            ensure!(scroll.max_offset().x <= px(1.));
                            let image = win.render_to_image()?;
                            if let Some(path) = &output {
                                image.save(path.join(format!("{name}.png")))?;
                            }
                            Ok(true)
                        })?? {
                            break;
                        }
                        ensure!(
                            since.elapsed() < Duration::from_secs(4),
                            "Did not reveal {name} history"
                        );
                    }
                }
                Ok(())
            },
        )
    }

    #[gpui::test]
    fn new_script_starts_after_the_prefix_and_escape_restores_the_field(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let (view, cx) = cx.add_window_view(|win, cx| {
            let mut s = Studio::empty(None, win, cx);
            s.world = Some(Arc::new(World::open(temp.path()).unwrap()));
            s.filter.options = true;
            s.map.section = map_controls::Section::Overlay;
            s.map.install(
                mca_selector::overlay::Overlay::preset(Metric::Script),
                Metric::Script.default_data().unwrap().into(),
            );
            s
        });
        for target in [
            ScriptTarget::Filter,
            ScriptTarget::Change,
            ScriptTarget::Overlay,
        ] {
            view.update_in(cx, |s, win, cx| {
                s.tools_open = target == ScriptTarget::Change;
                s.map.open = target == ScriptTarget::Overlay;
                s.act(Action::NewScript(target), win, cx);
            });
            cx.run_until_parked();
            assert!(!cx.has_pending_prompt());
            cx.simulate_input("x");
            view.read_with(cx, |s, _| {
                assert_eq!(target.body(s.script_field(target)), Some("x"))
            });
            view.update_in(cx, |s, win, cx| s.act(Action::NewScript(target), win, cx));
            cx.simulate_prompt_answer("Discard edits");
            cx.run_until_parked();
            view.read_with(cx, |s, _| {
                assert!(target.body(s.script_field(target)).is_none())
            });
            cx.simulate_keystrokes("escape");
            view.read_with(cx, |s, _| {
                assert_eq!(target.body(s.script_field(target)), Some("x"))
            });
            view.update_in(cx, |s, win, cx| {
                s.finish_script(target, "x".into(), Ok(()));
                s.act(Action::NewScript(target), win, cx);
            });
            assert!(!cx.has_pending_prompt());
            cx.simulate_keystrokes("escape");
            view.read_with(cx, |s, _| {
                assert!(!s.scripts.unsaved(target, s.script_field(target)))
            });
        }
    }

    #[gpui::test]
    fn cancelled_and_late_opens_leave_the_draft_untouched(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("open.rhai");
        std::fs::write(&file, "true").unwrap();
        let target = ScriptTarget::Filter;
        let before = "Script: false";
        let edited = "Script: x < 12";
        cx.update(|win, cx| {
            view.update(cx, |s, cx| {
                s.filter.query = before.into();
                s.scripts.recent = Some((target, vec![file.clone()]));
                s.act(Action::OpenScript(target, 0), win, cx);
            })
        });
        assert_eq!(cx.pending_prompt().unwrap().0, "Unsaved script");
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(view.read_with(cx, |s, _| !s.busy && s.filter.query == before));
        cx.update(|win, cx| {
            view.update(cx, |s, cx| {
                s.act(Action::OpenScript(target, 0), win, cx);
                s.filter.query = edited.into();
            })
        });
        cx.simulate_prompt_answer("Discard edits");
        cx.run_until_parked();
        assert!(view.read_with(cx, |s, _| !s.busy && s.filter.query == edited));

        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                let response = |old: &str| {
                    Message::Job(Ok(Update::Script(
                        target,
                        jobs::ScriptDraft {
                            field: "Script: true".into(),
                            syntax: Ok(()),
                        },
                        file.clone(),
                        old.into(),
                        Ok(()),
                    )))
                };
                s.inbox.push_back(response(before));
                s.poll(cx);
                assert_eq!(s.filter.query, edited);
                s.inbox.push_back(response(edited));
                s.poll(cx);
                assert_eq!(s.filter.query, "Script: true");
                assert!(!s.scripts.unsaved(target, &s.filter.query));
                assert!(s.scripts.recent.is_none());
                assert!(!s.busy && s.selected.regions.is_empty());
                let unfinished = "Script: let a = ";
                s.inbox.push_back(Message::Job(Ok(Update::Script(
                    target,
                    jobs::ScriptDraft {
                        field: unfinished.into(),
                        syntax: Err(anyhow::anyhow!("incomplete expression")),
                    },
                    file.clone(),
                    "Script: true".into(),
                    Ok(()),
                ))));
                s.poll(cx);
                assert!(s.error && s.status.contains("incomplete expression"));
                assert_eq!(s.filter.query, unfinished);
                assert!(!s.scripts.unsaved(target, &s.filter.query));
                assert!(!s.busy && s.selected.regions.is_empty());
            })
        });
        assert_eq!(std::fs::read_to_string(file).unwrap(), "true");
    }

    #[test]
    fn saved_drafts_are_separate_and_empty_fields_need_no_prompt() {
        let mut state = ScriptFiles::default();
        let filter = ScriptTarget::Filter;
        let overlay = ScriptTarget::Overlay;
        assert!(!state.unsaved(filter, "Status = full"));
        assert!(!state.unsaved(overlay, Metric::Script.default_data().unwrap()));
        assert!(state.unsaved(filter, "Script: true"));
        state.clean[filter as usize] = Some("true".into());
        assert!(!state.unsaved(filter, "Script: true"));
        assert!(state.unsaved(filter, "Script: false"));
        assert!(state.unsaved(ScriptTarget::Change, "Script: true"));
        assert!(state.unsaved(overlay, "true"));
    }
}
