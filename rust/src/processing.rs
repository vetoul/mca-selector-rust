//! Process threads belong to the global Rayon pool, created before GPUI starts.
//! Writer threads belong to each individual world-copy operation.
use super::*;

const FILE_HELP: &str = "Keep 0–128 region files for height changes (up to 128 MiB).";
const THREAD_HELP: &str = "Use 1–128 threads. Leave process threads blank for Auto.";

pub(super) struct Panel {
    pub process: String,
    pub write: String,
    pub files: String,
    pub active: Limits,
}

impl Panel {
    pub fn new(limits: Limits) -> Self {
        Self {
            process: limits.process.map(|n| n.to_string()).unwrap_or_default(),
            write: limits.writers().to_string(),
            files: limits.loaded_files().to_string(),
            active: limits,
        }
    }

    fn parse(&self) -> Option<Limits> {
        let process = self.process.trim();
        Limits {
            process: if process.is_empty() {
                None
            } else {
                Some(process.parse().ok()?)
            },
            write: Some(self.write.trim().parse().ok()?),
            max_loaded_files: Some(self.files.trim().parse().ok()?),
        }
        .validate()
        .ok()
    }

    fn invalid_files(&self) -> bool {
        !matches!(self.files.trim().parse::<usize>(), Ok(0..=128))
    }
}

impl Studio {
    pub(super) fn save_threads(&mut self) {
        let Some(limits) = self.processing.parse() else {
            self.error = true;
            self.status = tr(if self.processing.invalid_files() {
                FILE_HELP
            } else {
                THREAD_HELP
            })
            .into();
            return;
        };
        self.start("Saving processing settings…", move || {
            preferences::Defaults::save_limits(limits)?;
            Ok(Update::Limits(limits))
        });
    }

    pub(super) fn thread_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut panel = div().flex().flex_col().gap_2().child(
            row()
                .justify_between()
                .child(label("PROCESSING"))
                .child(button(cx, "Save", Action::Map(Control::SaveThreads), false)),
        );
        for (field, name) in [
            (Field::ProcessThreads, "Process threads"),
            (Field::WriteThreads, "Write threads"),
            (Field::MaxLoadedFiles, "Max files"),
        ] {
            panel = panel.child(
                row()
                    .child(div().flex_1().text_size(px(13.)).child(tr(name)))
                    .child(div().w(px(74.)).child(self.entry(cx, field))),
            );
        }
        let invalid_files = self.processing.invalid_files();
        let invalid_threads = !invalid_files && self.processing.parse().is_none();
        let hint = |key, invalid| {
            div()
                .text_size(px(12.))
                .text_color(rgb(if invalid { 0xff998c } else { MUTED }))
                .child(tr(key))
        };
        panel
            .child(hint(FILE_HELP, invalid_files))
            .child(hint(THREAD_HELP, invalid_threads))
            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(tr(
                "Process changes apply after restart. Write changes apply to the next copy.",
            )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_is_separate_from_active_writers() {
        let mut panel = Panel::new(Limits::default());
        assert_eq!(panel.parse().unwrap().process, None);
        assert_eq!(panel.parse().unwrap().writers(), 4);
        for bad in ["-1", "1.5", "0", "129", "999999999999999999999"] {
            panel.process = bad.to_owned();
            assert!(panel.parse().is_none());
        }
        panel.process = " 2 ".into();
        panel.write.clear();
        assert!(panel.parse().is_none());
        panel.write = "1".into();
        assert_eq!(
            panel.parse(),
            Some(Limits {
                process: Some(2),
                write: Some(1),
                max_loaded_files: Some(1),
            })
        );
        assert_eq!(panel.active.writers(), 4);
        for bad in ["", "-1", "129", "1.5"] {
            panel.files = bad.into();
            assert!(panel.parse().is_none() && panel.invalid_files());
        }
        for n in [0, 4, 128] {
            panel.files = n.to_string();
            assert_eq!(panel.parse().unwrap().loaded_files(), n);
            assert!(!panel.invalid_files());
            assert_eq!(panel.active.loaded_files(), 1);
        }
    }
}
