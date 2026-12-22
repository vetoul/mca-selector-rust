//! One-shot desktop operations. No JAR path, live JVM or permission to run
//! code is stored in preferences, recent files or the active map overlay.
use super::*;
use mca_selector::{
    operations::{Changes, Edit},
    overlay::{Metric, Overlay, Statistics},
};
use std::path::Path;

#[cfg(test)]
#[path = "trusted_scripts_tests.rs"]
mod tests;

const FILTER: &str = "Filter with Groovy…";
const CHANGE: &str = "Save copy with Groovy";
const SUM: &str = "Sum with Groovy…";
const CHOOSE: &str = "Choose the MCA Selector 2.9 JAR";
const WARNING: &str = "The JAR and script can access your files and network. Run only if you trust both. Cancelling cannot undo their actions.";
const ONCE: &str = "Run once";

#[derive(Clone, Copy)]
pub(super) enum Run {
    Filter,
    Change(ChangeScope),
    Sum,
}

impl Run {
    fn target(self) -> ScriptTarget {
        match self {
            Self::Filter => ScriptTarget::Filter,
            Self::Change(_) => ScriptTarget::Change,
            Self::Sum => ScriptTarget::Overlay,
        }
    }

    fn title(self) -> String {
        match self {
            Self::Filter => tr(FILTER).to_owned(),
            Self::Change(scope) => format!("{}   ·   {}", tr(CHANGE), tr(scope.label())),
            Self::Sum => tr(SUM).to_owned(),
        }
    }

    fn source(self, studio: &Studio) -> Option<&str> {
        if matches!(self, Self::Sum) && studio.map.overlay.metric != Metric::Script {
            return None;
        }
        self.target().body(studio.script_field(self.target()))
    }
}

/// Revalidate both after the chooser and after the trust prompt. Dialog
/// replies are asynchronous and refer to a specific in-memory script.
struct Request {
    run: Run,
    source: String,
    world: Arc<World>,
    selection: Arc<Selection>,
    filter: filter_panel::Filter,
}

impl Request {
    fn capture(studio: &Studio, run: Run) -> Option<Self> {
        Some(Self {
            run,
            source: run.source(studio)?.to_owned(),
            world: studio.world.clone()?,
            selection: studio.selected.clone(),
            filter: studio.filter.clone(),
        })
    }

    fn current(&self, studio: &Studio) -> bool {
        !studio.busy
            && studio.inspector.is_none()
            && studio
                .world
                .as_ref()
                .is_some_and(|w| Arc::ptr_eq(w, &self.world))
            && Arc::ptr_eq(&studio.selected, &self.selection)
            && self.run.source(studio) == Some(self.source.as_str())
            && (!matches!(self.run, Run::Filter)
                || (studio.filter.radius == self.filter.radius
                    && studio.filter.mode == self.filter.mode
                    && studio.filter.within == self.filter.within))
    }

    fn confirm(
        self,
        jar: PathBuf,
        studio: &mut Studio,
        win: &mut Window,
        cx: &mut Context<Studio>,
    ) {
        if !self.current(studio) {
            return;
        }
        let description = format!(
            "{}\n\n{}\n{}",
            tr(WARNING),
            jar.display(),
            self.world.layers.region.display()
        );
        let answer = win.prompt(
            PromptLevel::Warning,
            &self.run.title(),
            Some(&description),
            &[
                PromptButton::cancel(tr("Cancel")),
                PromptButton::ok(tr(ONCE)),
            ],
            cx,
        );
        cx.spawn_in(win, async move |this, cx| {
            if answer.await == Ok(1) {
                let _ = this.update(cx, |studio, cx| {
                    if self.current(studio) {
                        self.start(jar, studio);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn start(self, jar: PathBuf, studio: &mut Studio) {
        let Self {
            run,
            world,
            selection,
            source,
            filter,
        } = self;
        match run {
            Run::Filter => studio.start_scan(ScanKind::Filter, move |progress| {
                let selected =
                    filter.trusted_select(&world, &selection, progress, &jar, &source)?;
                Ok(Update::Selection(selection, selected))
            }),
            Run::Sum => {
                studio.scripts.total = None;
                studio.start_scan(ScanKind::Sum, move |progress| {
                    let stats =
                        Overlay::trusted_statistics(&jar, &source, &world, &selection, progress)?;
                    Ok(Update::TrustedSum(selection, source, stats))
                });
            }
            Run::Change(scope) => {
                let job = studio.prepare_output();
                studio.start(Command::Change(scope).progress_label(), move || {
                    let Some(path) = jobs::change_destination(&world, scope) else {
                        return Ok(Update::Cancelled);
                    };
                    change(&job, &world, selection, scope, &jar, &source, &path)
                });
            }
        }
    }
}

fn change(
    job: &jobs::OutputJob,
    world: &World,
    selection: Arc<Selection>,
    scope: ChangeScope,
    jar: &Path,
    source: &str,
    path: &Path,
) -> anyhow::Result<Update> {
    let changes = Changes::trusted_groovy(jar, source, matches!(scope, ChangeScope::Selected))?;
    job.save_copy(
        world,
        &scope.target(selection),
        Edit::Change(&changes),
        path,
    )?;
    Ok(Update::Done(saved_message(path)))
}

impl Studio {
    pub(super) fn pick_groovy(&mut self, run: Run, win: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.scripts.picking_jar || self.inspector.is_some() {
            return;
        }
        if self.count == 0
            && (matches!(run, Run::Change(ChangeScope::Selected) | Run::Sum)
                || matches!(run, Run::Filter) && self.filter.within)
        {
            self.status = "Select chunks on the map first".into();
            self.error = true;
            return;
        }
        let Some(request) = Request::capture(self, run) else {
            return;
        };
        self.scripts.picking_jar = true;
        let chooser = rfd::AsyncFileDialog::new()
            .set_title(tr(CHOOSE))
            .add_filter("JAR", &["jar"]);
        cx.spawn_in(win, async move |this, cx| {
            let file = chooser.pick_file().await;
            let _ = this.update_in(cx, |studio, win, cx| {
                studio.scripts.picking_jar = false;
                if let Some(file) = file {
                    request.confirm(file.path().to_path_buf(), studio, win, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn trusted_sum(&self) -> Option<Statistics> {
        let (source, stats) = self.scripts.total.as_ref()?;
        (Run::Sum.source(self) == Some(source.as_str())).then_some(*stats)
    }

    pub(super) fn accept_trusted_sum(
        &mut self,
        selection: Arc<Selection>,
        source: String,
        stats: Statistics,
    ) {
        if Arc::ptr_eq(&selection, &self.selected) && Run::Sum.source(self) == Some(source.as_str())
        {
            self.status = format!("{}   ·   {}", tr(SUM), stats.sum);
            self.scripts.total = Some((source, stats));
        } else {
            self.status = "Overlay changed".into();
        }
    }

    pub(super) fn trusted_controls(
        &self,
        target: ScriptTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let panel = div()
            .id("trusted-groovy")
            .flex()
            .flex_col()
            .gap_2()
            .flex_none();
        match target {
            ScriptTarget::Filter => {
                panel.child(button(cx, FILTER, Action::Trusted(Run::Filter), false))
            }
            ScriptTarget::Change => panel.child(label(CHANGE)).children(
                [ChangeScope::Selected, ChangeScope::Dimension].map(|scope| {
                    caption_button(
                        cx,
                        scope.label(),
                        format!("Groovy · {}…", tr(scope.label())).into(),
                        Action::Trusted(Run::Change(scope)),
                        false,
                    )
                }),
            ),
            ScriptTarget::Overlay => panel
                .child(button(cx, SUM, Action::Trusted(Run::Sum), false))
                .when_some(self.trusted_sum(), |p, stats| {
                    p.child(statistics::summary(
                        Metric::Script,
                        stats,
                        Action::CopyTrustedSum,
                        cx,
                    ))
                }),
        }
    }
}
