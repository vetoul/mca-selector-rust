//! Opt-in first-view diagnostics. Only record counts and timings.
//! Frame intervals measure GPUI scheduling, not display presentation time.
use super::*;
use std::time::Instant;

pub(super) struct Timing {
    log: crate::trace::Trace,
    transition: Option<(&'static str, Instant)>,
    settling: Option<(&'static str, Instant)>,
    last: Option<Instant>,
    frames: Vec<f64>,
    first: bool,
    done: bool,
}
impl Timing {
    pub fn new(log: crate::trace::Trace) -> Self {
        Self {
            log,
            transition: None,
            settling: None,
            last: None,
            frames: vec![],
            first: true,
            done: false,
        }
    }
    pub fn trace(&self) -> crate::trace::Trace {
        self.log.clone()
    }
    pub fn transition(&mut self, name: &'static str) {
        self.transition = Some((name, Instant::now()));
    }
    pub fn indexed(&mut self, w: &World, writers: usize) {
        self.log.event(format_args!(
            "desktop_index regions={} chunks={} workers={} writers={writers}",
            w.regions.len(),
            w.count,
            rayon::current_num_threads()
        ));
        self.transition = None;
        self.settling = None;
        self.last = None;
        self.frames.clear();
        self.first = true;
        self.done = false;
    }

    pub fn frame(
        &mut self,
        window: &Window,
        visible: usize,
        ready: usize,
        failed: usize,
        pending: usize,
        view: &'static str,
    ) {
        if let Some((name, start)) = self.transition.take() {
            self.settling = Some((name, start));
            let prep_ms = start.elapsed().as_secs_f64() * 1000.;
            let log = self.log.clone();
            window.on_next_frame(move |_, _| {
                let next_ms = start.elapsed().as_secs_f64() * 1000.;
                log.event(format_args!(
                    "view_change action={name} visible={visible} prep_ms={prep_ms:.2} next_ms={next_ms:.2}"
                ));
            });
        }
        // The first callback may show coarse placeholders. Record a second
        // sample when the requested terrain has finished. A later transition
        // supersedes the previous request.
        if (pending == 0 || view != "terrain")
            && let Some((name, start)) = self.settling.take()
        {
            let log = self.log.clone();
            window.on_next_frame(move |_, _| {
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.;
                log.event(format_args!(
                    "view_ready action={name} visible={visible} ready={ready} failed={failed} elapsed_ms={elapsed_ms:.2} view={view}"
                ));
            });
        }
        if self.done {
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.last.replace(now)
            && self.frames.len() < 60_000
        {
            self.frames.push((now - last).as_secs_f64() * 1000.);
        }
        if ready > 0 && self.first {
            self.first = false;
            self.log
                .event(format_args!("first_{view} ready={ready} visible={visible}"));
        }
        if pending == 0 {
            self.done = true;
            self.frames.sort_unstable_by(f64::total_cmp);
            let count = self.frames.len();
            let p95 = self
                .frames
                .get((count * 95).div_ceil(100).saturating_sub(1))
                .copied()
                .unwrap_or_default();
            let max = self.frames.last().copied().unwrap_or_default();
            let log = self.log.clone();
            window.on_next_frame(move |_,_|log.event(format_args!(
                "desktop_ready visible={visible} ready={ready} failed={failed} intervals={count} p95_ms={p95:.2} max_ms={max:.2} view={view}"
            )));
        }
    }
}

impl Studio {
    pub(super) fn toggle_timing(&mut self) {
        let enable = self.timing.is_none();
        self.start("Saving view defaults…", move || {
            let log = enable
                .then(|| crate::trace::Trace::open(true))
                .transpose()?;
            preferences::Defaults::save_timing(enable)?;
            Ok(Update::Timing(log))
        });
    }

    pub(super) fn set_timing(&mut self, log: Option<crate::trace::Trace>) {
        if let Some(previous) = self.timing.take() {
            previous.log.close();
        }
        self.timing = log.map(|log| {
            log.event(format_args!(
                "desktop_logging version={}",
                env!("CARGO_PKG_VERSION")
            ));
            let mut timing = Timing::new(log);
            // Wait for a fresh index before reporting first-view latency.
            timing.done = self.world.is_some();
            timing
        });
    }

    #[cfg(windows)]
    pub(super) fn show_log(&mut self, _: &mut Context<Self>) {
        // Explorer can select a log even when .log has no associated app.
        self.start("Show log file", || {
            use anyhow::Context as _;
            let path = crate::trace::Trace::path()?;
            let windows = std::env::var_os("SystemRoot").context("Missing Windows directory")?;
            let mut explorer =
                std::process::Command::new(PathBuf::from(windows).join("explorer.exe"));
            if path.try_exists()? {
                explorer.arg("/select,").arg(&path);
            } else {
                explorer.arg(path.parent().context("Missing log folder")?);
            }
            explorer.spawn().context("Opening the log folder")?;
            Ok(Update::Done("Ready".into()))
        });
    }

    #[cfg(not(windows))]
    pub(super) fn show_log(&mut self, cx: &mut Context<Self>) {
        match crate::trace::Trace::path() {
            Ok(path) if path.is_file() => cx.reveal_path(&path),
            Ok(path) => {
                if let Some(parent) = path.parent() {
                    cx.open_with_system(parent);
                }
            }
            Err(error) => {
                self.error = true;
                self.status = format!("{error:#}");
            }
        }
    }

    pub(super) fn timing_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                row()
                    .flex_wrap()
                    .child(button(
                        cx,
                        "Record timings",
                        Action::ToggleTiming,
                        self.timing.is_some(),
                    ))
                    .child(button(cx, "Show log file", Action::ShowLog, false)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child(tr("Records timings and counts only.")),
            )
    }
}
