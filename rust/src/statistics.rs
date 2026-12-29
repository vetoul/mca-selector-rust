//! Sum the active overlay on generated chunks in the current selection.
//! Results are tied to both the selection and the configured metric.
use super::*;
use mca_selector::overlay::Statistics;

impl Studio {
    pub(super) fn sum_selection(&mut self) {
        if self.busy {
            return;
        }
        let Some(world) = self.world.clone() else {
            return;
        };
        // The status count tracks terrain. A selected coordinate can also
        // hold an entity or POI record without a corresponding terrain chunk.
        if !self.selected.inverted && self.selected.regions.is_empty() {
            self.error = true;
            self.status = "Select chunks on the map first".into();
            return;
        }
        let Some(overlay) = self.map.current() else {
            self.error = true;
            self.status = "Apply a map overlay before summing".into();
            return;
        };
        if self.map.parsed().as_ref().ok() != Some(&overlay) {
            self.error = true;
            self.status = "Apply the edited overlay before summing".into();
            return;
        }
        let selection = self.selected.clone();
        self.statistics = None;
        self.start_scan(ScanKind::Sum, move |progress| {
            let stats = overlay.statistics(&world, &selection, Some(progress))?;
            Ok(Update::Statistics(overlay, stats))
        });
    }

    pub(super) fn sum_panel(&self, cx: &mut Context<Self>) -> Div {
        let mut panel =
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(button(cx, "Sum selection", Action::Sum, false));
        if let Some((overlay, stats)) = &self.statistics
            && self.map.current().as_ref() == Some(overlay)
        {
            panel = panel.child(summary(overlay.metric, *stats, Action::CopySum, cx));
        }
        panel
    }
}

pub(super) fn summary(
    metric: mca_selector::overlay::Metric,
    stats: Statistics,
    copy: Action,
    cx: &mut Context<Studio>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .bg(rgb(BASE))
        .rounded_md()
        .child(
            div()
                .text_color(rgb(MUTED))
                .text_size(px(12.))
                .child(format!(
                    "{}   ·   {} {}",
                    ui_language::metric_label(metric),
                    formatted(stats.count),
                    ui_numbers::chunk_unit(stats.count)
                )),
        )
        .child(
            div()
                .text_color(rgb(ACCENT))
                .text_size(px(if stats.sum.to_string().len() > 16 {
                    12.
                } else {
                    20.
                }))
                .font_weight(FontWeight::SEMIBOLD)
                .child(stats.sum.to_string()),
        )
        .child(
            div()
                .text_size(px(12.))
                .child(format!("{}   {}", tr("MINIMUM"), stats.min)),
        )
        .child(
            div()
                .text_size(px(12.))
                .child(format!("{}   {}", tr("MAXIMUM"), stats.max)),
        )
        .child(button(cx, "Copy total", copy, false))
}
