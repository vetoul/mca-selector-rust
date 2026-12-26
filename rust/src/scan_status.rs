//! Keep the active operation attached to its progress handle. The map
//! status can change while a worker runs, e.g. after moving the camera.
use super::{Studio, Update, formatted, tr};
use crate::jobs::Command;
use mca_selector::query::Progress;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(super) enum ScanKind {
    Index(&'static str),
    Load,
    Filter,
    Grow,
    Structures,
    GroovyMap,
    Sum,
}

impl ScanKind {
    pub(super) const OPEN: Self = Self::Index(Command::Open.progress_label());
    pub(super) const SWITCH: Self = Self::Index("Switching dimension…");

    fn title(self) -> &'static str {
        match self {
            Self::Index(label) => label,
            Self::Load => "Loading selection…",
            Self::Filter => "Filtering chunks…",
            Self::Grow => "Growing selection…",
            Self::Structures => "Reading structure references…",
            Self::GroovyMap => super::trusted_scripts::STARTING,
            Self::Sum => "Summing selection…",
        }
    }

    fn status(self, done: usize, total: usize) -> String {
        if done == 0 || matches!(self, Self::Grow) {
            return tr(self.title()).into();
        }
        if matches!(self, Self::Load) {
            return if done == 100 {
                tr("Finishing selection…").into()
            } else {
                format!("{}   ·   {done}%", tr(self.title()))
            };
        }
        if done == total {
            match self {
                Self::Structures => return tr("Linking structures…").into(),
                Self::Filter => return tr("Finishing selection…").into(),
                _ => {}
            }
        }
        region_progress(self.title(), done, total)
    }

    pub(super) fn cancelled(self) -> &'static str {
        match self {
            Self::Index(_) => "World load cancelled",
            Self::Load => "CSV load cancelled",
            Self::Filter => "Filter cancelled",
            Self::Grow => "Selection growth cancelled",
            Self::Structures => "Structure scan cancelled",
            Self::GroovyMap => super::trusted_scripts::STOPPED,
            Self::Sum => "Sum cancelled",
        }
    }
}

pub(super) fn region_progress(label: &str, done: usize, total: usize) -> String {
    format!(
        "{}   ·   {} / {} {}",
        tr(label),
        formatted(done as u64),
        formatted(total as u64),
        tr(if total == 1 { "region" } else { "regions" })
    )
}

pub(super) struct Scan {
    pub(super) kind: ScanKind,
    pub(super) progress: Arc<Progress>,
}

impl Scan {
    pub(super) fn status(&self, total: usize) -> String {
        if self.progress.cancelled() {
            return tr("Cancelling…").into();
        }
        let done = self.progress.completed();
        let total = if matches!(self.kind, ScanKind::Index(_)) {
            self.progress.total_regions()
        } else {
            total
        };
        self.kind.status(done, total)
    }
}

impl Studio {
    pub(super) fn start_scan(
        &mut self,
        kind: ScanKind,
        work: impl FnOnce(&Progress) -> anyhow::Result<Update> + Send + 'static,
    ) {
        self.start_scan_with(kind, Progress::default(), work);
    }

    pub(super) fn start_scan_with(
        &mut self,
        kind: ScanKind,
        progress: Progress,
        work: impl FnOnce(&Progress) -> anyhow::Result<Update> + Send + 'static,
    ) {
        if self.busy {
            return;
        }
        let progress = Arc::new(progress);
        self.scan = Some(Scan {
            kind,
            progress: progress.clone(),
        });
        self.start(kind.title(), move || work(&progress))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_the_locale_updates_an_active_scan() {
        use super::super::ui_language;
        use ScanKind::*;
        for i in 1..crate::language::LANGUAGES.len() {
            ui_language::set(i);
            for kind in [
                ScanKind::OPEN,
                ScanKind::SWITCH,
                Index(Command::Source.progress_label()),
                Index(Command::Reload.progress_label()),
                Index("Reading the Java selection…"),
                Index("Loading copied chunks…"),
                Load,
                Filter,
                Grow,
                Structures,
                GroovyMap,
                Sum,
            ] {
                assert_ne!(kind.status(0, 9), kind.title());
                assert_ne!(tr(kind.cancelled()), kind.cancelled());
                if matches!(kind, Load) {
                    assert!(kind.status(36, 9).ends_with("36%"));
                } else if !matches!(kind, Grow) {
                    let progress = kind.status(2, 9);
                    assert!(progress.contains("2 / 9"));
                    assert!(progress.starts_with(tr(kind.title())));
                }
            }
            assert_ne!(Structures.status(9, 9), "Linking structures…");
            assert_ne!(Filter.status(9, 9), "Finishing selection…");
            assert_ne!(tr("Rendering terrain"), "Rendering terrain");
        }
        ui_language::set(0);
    }

    #[gpui::test]
    fn escape_discards_a_result_already_on_its_way(cx: &mut gpui::TestAppContext) {
        use crate::jobs::Message;
        use ScanKind::*;
        use mca_selector::selection::Selection;
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        for kind in [Load, Filter, Grow, Structures, GroovyMap, Sum] {
            let progress = Arc::new(Progress::default());
            let before = view.update(cx, |s, _| {
                s.busy = true;
                s.scan = Some(Scan {
                    kind,
                    progress: progress.clone(),
                });
                s.selected.clone()
            });
            cx.simulate_keystrokes("escape");
            assert!(progress.cancelled());
            view.update(cx, |s, cx| {
                let mut changed = Selection::default();
                changed.set(-8, 1, true);
                let result = if matches!(kind, Sum) {
                    s.map.active = true;
                    Update::Statistics(
                        s.map.current().unwrap(),
                        mca_selector::overlay::Statistics {
                            count: 1,
                            min: 42,
                            max: 42,
                            sum: 42,
                        },
                    )
                } else if matches!(kind, Load) {
                    Update::LoadedSelection(before.clone(), changed)
                } else {
                    Update::Selection(before.clone(), changed)
                };
                s.inbox.push_back(Message::Job(Ok(result)));
                s.poll(cx);
                assert_eq!(s.status, kind.cancelled());
                assert!(!s.busy && s.scan.is_none());
                assert!(Arc::ptr_eq(&s.selected, &before));
                assert!(s.undo.is_empty());
                assert!(s.statistics.is_none());
            });
        }
    }

    #[gpui::test]
    fn escape_keeps_the_previous_index_selection_and_undo(cx: &mut gpui::TestAppContext) {
        use crate::jobs::Message;
        use mca_selector::{selection::Selection, world::World};

        let dir = tempfile::tempdir().unwrap();
        let region = dir.path().join("region");
        std::fs::create_dir(&region).unwrap();
        let before = Arc::new(World::open(dir.path()).unwrap());
        for x in 0..3 {
            std::fs::write(region.join(format!("r.{x}.0.mca")), [0; 8192]).unwrap();
        }
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut s = Studio::empty(None, window, cx);
            s.world = Some(before.clone());
            let mut selection = Selection::default();
            selection.set(-2, 3, true);
            s.change(selection);
            s
        });
        let selection = view.read_with(cx, |s, _| s.selected.clone());
        for kind in [
            ScanKind::Index(Command::Reload.progress_label()),
            ScanKind::OPEN,
            ScanKind::SWITCH,
            ScanKind::Index(Command::Source.progress_label()),
        ] {
            let progress = Arc::new(Progress::default());
            let incoming =
                World::open_layers_tracked(dir.path(), None, Default::default(), &progress)
                    .unwrap();
            view.update(cx, |s, _| {
                let scan = Scan {
                    kind,
                    progress: progress.clone(),
                };
                assert!(scan.status(before.regions.len()).ends_with("3 / 3 regions"));
                s.busy = true;
                if kind.title() == Command::Open.progress_label() {
                    s.sidebar = super::super::Sidebar::Recent;
                }
                s.opening_from = Some(Arc::downgrade(&s.selected));
                s.scan = Some(scan);
            });
            cx.simulate_keystrokes("escape");
            assert!(progress.cancelled());
            assert!(!progress.commit());
            view.update(cx, |s, cx| {
                s.inbox
                    .push_back(Message::Job(Ok(Update::Reloaded(Arc::new(incoming), None))));
                s.poll(cx);
                assert_eq!(s.status, "World load cancelled");
                assert!(!s.busy && s.scan.is_none() && s.opening_from.is_none());
                assert!(Arc::ptr_eq(s.world.as_ref().unwrap(), &before));
                assert!(Arc::ptr_eq(&s.selected, &selection));
                assert_eq!(s.undo.len(), 1);
            });
        }
    }

    #[test]
    fn scan_phases_and_cancellation_keep_the_right_operation() {
        use ScanKind::*;
        assert_eq!(
            Structures.status(2, 5),
            "Reading structure references…   ·   2 / 5 regions"
        );
        assert_eq!(Structures.status(5, 5), "Linking structures…");
        assert_eq!(Filter.status(2, 5), "Filtering chunks…   ·   2 / 5 regions");
        assert_eq!(Filter.status(5, 5), "Finishing selection…");
        assert_eq!(Sum.status(1, 1), "Summing selection…   ·   1 / 1 region");
        assert_eq!(Load.status(42, 42), "Loading selection…   ·   42%");
        assert_eq!(Load.status(100, 42), "Finishing selection…");
        assert_eq!(Grow.status(0, 5), "Growing selection…");
        for kind in [Load, Filter, Grow, Structures, GroovyMap, Sum] {
            let scan = Scan {
                kind,
                progress: Arc::default(),
            };
            assert_eq!(scan.status(4), kind.title());
            scan.progress.cancel();
            assert_eq!(scan.status(4), "Cancelling…");
        }
    }
}
