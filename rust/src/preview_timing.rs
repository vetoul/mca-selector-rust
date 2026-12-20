//! Opt-in first-view diagnostics. Only record counts and timings.
//! Frame intervals measure GPUI scheduling, not display presentation time.
use super::*;
use std::time::Instant;

pub(super) struct Timing {
    log: crate::trace::Trace,
    transition: Option<(&'static str, Instant)>,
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
            let prep_ms = start.elapsed().as_secs_f64() * 1000.;
            let log = self.log.clone();
            window.on_next_frame(move |_, _| {
                let next_ms = start.elapsed().as_secs_f64() * 1000.;
                log.event(format_args!(
                    "view_change action={name} visible={visible} prep_ms={prep_ms:.2} next_ms={next_ms:.2}"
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
