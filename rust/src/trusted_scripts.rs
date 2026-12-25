//! Explicit approvals for one-shot operations and the current live map.
//! No JAR, runtime or permission survives a view or world change.
use super::*;
use mca_selector::{
    groovy::{Script, ScriptConfig, ScriptView},
    operations::{Changes, Edit},
    overlay::{MapSession, Metric, Overlay, Statistics},
};
use std::path::Path;

#[path = "trusted_drafts.rs"]
mod drafts;

#[cfg(test)]
#[path = "trusted_scripts_tests.rs"]
mod tests;

const FILTER: &str = "Filter with Groovy…";
const CHANGE: &str = "Save copy with Groovy";
const SUM: &str = "Sum with Groovy…";
const CHOOSE: &str = "Choose the MCA Selector 2.9 JAR";
const WARNING: &str = "The JAR and script can access your files and network. Run only if you trust both. Cancelling cannot undo their actions.";
const ONCE: &str = "Run once";
const RECENT_PATHS: &str = "Recent script paths…";
const SHARE_PATHS: &str = "This run will share recent script paths and last-use times. The editor will not open those files.";
const MAP: &str = "Map with Groovy…";
const NOTICE: &str = "Java stays active for this map. Panning, sums and PNG exports can run the script again. Use Stop Groovy to end the session.";
const START: &str = "Start Groovy";
pub(super) const STOP: &str = "Stop Groovy";
pub(super) const STARTING: &str = "Starting Groovy…";
pub(super) const STOPPED: &str = "Groovy stopped";

#[derive(Clone, Copy)]
pub(super) enum Run {
    Filter,
    Change(ChangeScope),
    Map,
    Sum,
}

impl Run {
    fn target(self) -> ScriptTarget {
        match self {
            Self::Filter => ScriptTarget::Filter,
            Self::Change(_) => ScriptTarget::Change,
            Self::Map | Self::Sum => ScriptTarget::Overlay,
        }
    }

    fn title(self) -> String {
        match self {
            Self::Filter => tr(FILTER).to_owned(),
            Self::Change(scope) => format!("{}   ·   {}", tr(CHANGE), tr(scope.label())),
            Self::Map => tr(MAP).to_owned(),
            Self::Sum => tr(SUM).to_owned(),
        }
    }

    fn source(self, studio: &Studio) -> Option<&str> {
        if matches!(self, Self::Sum | Self::Map) && studio.map.overlay.metric != Metric::Script {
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
    display: ScriptView,
}

impl Request {
    fn capture(studio: &Studio, run: Run) -> Option<Self> {
        Some(Self {
            run,
            source: run.source(studio)?.to_owned(),
            world: studio.world.clone()?,
            selection: studio.selected.clone(),
            filter: studio.filter.clone(),
            display: studio.script_view(run.target()),
        })
    }

    fn current(&self, studio: &Studio) -> bool {
        !studio.busy
            && (!matches!(self.run, Run::Map) || studio.scripts.map_session.is_none())
            && studio.inspector.is_none()
            && studio
                .world
                .as_ref()
                .is_some_and(|w| Arc::ptr_eq(w, &self.world))
            && Arc::ptr_eq(&studio.selected, &self.selection)
            && self.run.source(studio) == Some(self.source.as_str())
            && studio.matches_script_view(self.run.target(), &self.display)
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
        let live = matches!(self.run, Run::Map);
        let notice = if live {
            format!("{}\n\n{}", tr(WARNING), tr(NOTICE))
        } else {
            tr(WARNING).into()
        };
        let mut description = format!(
            "{}\n\n{}\n{}",
            notice,
            jar.display(),
            self.world.layers.region.display()
        );
        if let Some(settings) = &self.display.desktop {
            if let Some(file) = &settings.script_file {
                let label = if file.saved {
                    "Script"
                } else {
                    "Unsaved script"
                };
                description.push_str(&format!("\n{} · {}", tr(label), file.path.display()));
            }
            if let Some(folder) = &settings.saves_folder {
                description.push_str(&format!("\n{} · {}", tr("Saves folder"), folder.display()));
            }
        }
        let offered = studio.offer_drafts(self.run.target(), &mut description);
        let mut buttons = vec![
            PromptButton::cancel(tr("Cancel")),
            PromptButton::ok(tr(if live { START } else { ONCE })),
        ];
        if offered.is_some() {
            buttons.push(PromptButton::new(tr(drafts::WITH_DRAFTS)));
        }
        let history_button = if let Some(history) = self
            .display
            .desktop
            .as_ref()
            .and_then(|s| s.history.as_ref())
        {
            description.push_str(&format!("\n\n{}", tr(SHARE_PATHS)));
            for (label, count) in [
                ("Filter chunks", history.filter.len()),
                ("Edit fields", history.change.len()),
                ("Overlay", history.overlay.len()),
            ] {
                description.push_str(&format!("\n{} · {count}", tr(label)));
            }
            None
        } else {
            let index = buttons.len();
            buttons.push(PromptButton::new(tr(RECENT_PATHS)));
            Some(index)
        };
        let answer = win.prompt(
            PromptLevel::Warning,
            &self.run.title(),
            Some(&description),
            &buttons,
            cx,
        );
        cx.spawn_in(win, async move |this, cx| {
            let mut request = self;
            match answer.await {
                Ok(1) => (),
                Ok(2) if offered.is_some() => {
                    let Some(settings) = &mut request.display.desktop else {
                        return;
                    };
                    settings.shared = offered;
                }
                Ok(i) if history_button == Some(i) => {
                    // This button only requests a preview. No JVM can start
                    // until the user confirms the specific snapshot.
                    let history = cx
                        .background_executor()
                        .spawn(async { crate::recent::scripts::snapshot() })
                        .await;
                    let _ = this.update_in(cx, |studio, win, cx| {
                        if !request.current(studio) {
                            return;
                        }
                        match history {
                            Ok(history) => {
                                if let Some(settings) = &mut request.display.desktop {
                                    settings.history = Some(Arc::new(history));
                                    request.confirm(jar, studio, win, cx);
                                }
                            }
                            Err(error) => {
                                studio.view_error(error);
                                cx.notify();
                            }
                        }
                    });
                    return;
                }
                _ => return,
            }
            let _ = this.update(cx, |studio, cx| {
                if request.current(studio) {
                    request.start(jar, studio);
                    cx.notify();
                }
            });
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
            display,
        } = self;
        match run {
            Run::Filter => studio.start_scan(ScanKind::Filter, move |progress| {
                let selected = filter.trusted_select(
                    &world,
                    &selection,
                    progress,
                    Script {
                        jar: &jar,
                        source: &source,
                        config: ScriptConfig::View(display),
                    },
                )?;
                Ok(Update::Selection(selection, selected))
            }),
            Run::Map => studio.start_groovy_map(jar, source, world, display),
            Run::Sum => {
                studio.scripts.total = None;
                studio.start_scan(ScanKind::Sum, move |progress| {
                    let stats = Overlay::trusted_statistics(
                        &jar,
                        &source,
                        &world,
                        &selection,
                        display.clone(),
                        progress,
                    )?;
                    Ok(Update::TrustedSum(selection, source, display, stats))
                });
            }
            Run::Change(scope) => {
                let job = studio.prepare_output();
                studio.start(Command::Change(scope).progress_label(), move || {
                    let Some(path) = jobs::change_destination(&world, scope) else {
                        return Ok(Update::Cancelled);
                    };
                    change(
                        &job,
                        &world,
                        selection,
                        scope,
                        Script {
                            jar: &jar,
                            source: &source,
                            config: ScriptConfig::View(display),
                        },
                        &path,
                    )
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
    script: Script<'_>,
    path: &Path,
) -> anyhow::Result<Update> {
    let changes = Changes::trusted_script(script, matches!(scope, ChangeScope::Selected))?;
    job.save_copy(
        world,
        &scope.target(selection),
        Edit::Change(&changes),
        path,
    )?;
    Ok(Update::Done(saved_message(path)))
}

impl Studio {
    fn script_view(&self, target: ScriptTarget) -> ScriptView {
        let language = crate::language::LANGUAGES[ui_language::current()].code;
        let mut settings = self.map.script_settings(
            self.grid,
            language,
            self.tools.saves_folder.clone(),
            rayon::current_num_threads(),
            self.processing.writers,
            self.timing.is_some(),
        );
        settings.script_file = self.scripts.groovy_file(target, self.script_field(target));
        ScriptView {
            terrain: self.display,
            desktop: Some(settings),
        }
    }

    fn same_live_view(&self, session: &MapSession) -> bool {
        let mut original = session.script_view();
        // Smooth overlay colors are a presentation control while the map is
        // running. get() keeps its startup value, even after a restyle.
        if let Some(style) = &mut original.desktop {
            style.smooth_overlays = self.map.overlay.smooth;
        }
        self.matches_script_view(ScriptTarget::Overlay, &original)
    }

    /// Opening the JVM may take seconds. Only install it if the same
    /// dimension and exact editor text are still current on completion.
    fn start_groovy_map(
        &mut self,
        jar: PathBuf,
        source: String,
        world: Arc<World>,
        display: ScriptView,
    ) {
        if self.busy || self.scripts.map_session.is_some() {
            return;
        }
        let progress = Arc::new(mca_selector::query::Progress::default());
        self.scan = Some(Scan {
            kind: ScanKind::GroovyMap,
            progress: progress.clone(),
        });
        self.start(STARTING, move || {
            let session = MapSession::open(&jar, source, &world, display, progress)?;
            Ok(Update::GroovyMap(world, session))
        });
    }

    pub(super) fn install_groovy_map(&mut self, world: Arc<World>, session: MapSession) {
        if !self
            .world
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(&world, current))
            || Run::Map.source(self) != Some(session.source())
            || !self.matches_script_view(ScriptTarget::Overlay, &session.script_view())
            || self.scripts.map_session.is_some()
        {
            self.status = "Overlay changed".into();
            return;
        }
        match self.map.style_only().and_then(|style| session.style(style)) {
            Ok(overlay) => {
                self.scripts.map_session = Some(session);
                self.scripts.total = None;
                self.statistics = None;
                self.map.overlay = overlay;
                self.map.active = true;
                self.status = "Overlay updated".into();
                self.reset_tiles();
            }
            Err(error) => self.view_error(error),
        }
    }

    pub(super) fn stop_groovy_map(&mut self) {
        let Some(session) = self.scripts.map_session.take() else {
            return;
        };
        let current = session.owns(&self.map.overlay);
        drop(session);
        self.statistics = None;
        if current {
            self.map.active = false;
            self.reset_tiles();
        }
    }

    pub(super) fn check_groovy_map(&mut self) {
        let Some(session) = &self.scripts.map_session else {
            return;
        };
        if !self.map.active || !session.owns(&self.map.overlay) || session.source() != self.map.data
        {
            self.stop_groovy_map();
        } else if !self.same_live_view(session) {
            // A script may capture the original view in @Field initializers.
            // Never mix those cached values with a different terrain view.
            self.stop_groovy_map();
            self.status = STOPPED.into();
        } else if session.stopped() {
            if let Some(error) = session.failure() {
                self.status = error.to_owned();
                self.error = true;
            }
            self.stop_groovy_map();
        }
    }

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
        if matches!(run, Run::Map) {
            if self.scripts.map_session.is_some() {
                return;
            }
            if let Err(error) = self.map.style_only() {
                self.view_error(error);
                return;
            }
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
        let (source, display, stats) = self.scripts.total.as_ref()?;
        (self.matches_script_view(ScriptTarget::Overlay, display)
            && Run::Sum.source(self) == Some(source.as_str()))
        .then_some(*stats)
    }

    pub(super) fn accept_trusted_sum(
        &mut self,
        selection: Arc<Selection>,
        source: String,
        display: ScriptView,
        stats: Statistics,
    ) {
        if self.matches_script_view(ScriptTarget::Overlay, &display)
            && Arc::ptr_eq(&selection, &self.selected)
            && Run::Sum.source(self) == Some(source.as_str())
        {
            self.status = format!("{}   ·   {}", tr(SUM), stats.sum);
            self.scripts.total = Some((source, display, stats));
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
                .when(self.scripts.map_session.is_none(), |p| {
                    p.child(button(cx, MAP, Action::Trusted(Run::Map), false))
                        .child(button(cx, SUM, Action::Trusted(Run::Sum), false))
                })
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
