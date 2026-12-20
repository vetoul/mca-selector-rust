//! Process threads belong to the global Rayon pool, created before GPUI starts.
//! Writer threads belong to each individual world-copy operation.
use super::*;

pub(super) struct Panel {
    pub process: String,
    pub write: String,
    pub writers: usize,
}

impl Panel {
    pub fn new(limits: Limits) -> Self {
        Self {
            process: limits.process.map(|n| n.to_string()).unwrap_or_default(),
            write: limits.writers().to_string(),
            writers: limits.writers(),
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
        }
        .validate()
        .ok()
    }
}

impl Studio {
    pub(super) fn save_threads(&mut self) {
        let Some(limits) = self.processing.parse() else {
            self.error = true;
            self.status = tr("Use 1–128 threads. Leave process threads blank for Auto.").into();
            return;
        };
        self.start("Saving thread settings…", move || {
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
        ] {
            panel = panel.child(
                row()
                    .child(div().flex_1().text_size(px(13.)).child(tr(name)))
                    .child(div().w(px(74.)).child(self.entry(cx, field))),
            );
        }
        let valid = self.processing.parse().is_some();
        panel
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(if valid { MUTED } else { 0xff998c }))
                    .child(tr(
                        "Use 1–128 threads. Leave process threads blank for Auto.",
                    )),
            )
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
                write: Some(1)
            })
        );
        assert_eq!(panel.writers, 4);
    }
}
