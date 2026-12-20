//! Load structure points independently of the terrain texture. Changing a
//! visibility filter only repaints labels and never invalidates a map tile.
use super::*;
use mca_selector::structures;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Legend {
    pub labels: Vec<Div>,
    pub counts: BTreeMap<String, usize>,
}

fn color(id: &str) -> u32 {
    let palette = [
        0x80deff, 0xffb887, 0xf7da67, 0xe7a5ff, 0x82edd1, 0xf89aa8, 0xb9ee8c, 0xa0b7ff,
    ];
    let hash = id
        .bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    palette[hash as usize % palette.len()]
}

fn initials(name: &str) -> String {
    let short = name.rsplit(':').next().unwrap_or_default();
    let mut words = short.split('_').filter(|p| !p.is_empty());
    let mut first = words.next().unwrap_or("?").chars();
    let a = first.next().unwrap_or('?');
    let b = words
        .next_back()
        .and_then(|w| w.chars().next())
        .or_else(|| first.next());
    std::iter::once(a)
        .chain(b)
        .collect::<String>()
        .to_uppercase()
}

fn badge(text: String, tint: u32) -> Div {
    div()
        .size(px(22.))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(tint))
        .border_2()
        .border_color(rgb(0x0b1d28))
        .text_color(rgb(0x102032))
        .font_weight(FontWeight::BOLD)
        .text_size(px(10.))
        .child(text)
}

impl Studio {
    pub(super) fn marker_layer(&mut self, scene: &mut Scene) -> Legend {
        let mut legend = Legend::default();
        if !self.map.structures || scene.header_color.is_some() || scene.tiles.len() > MAX_DETAIL {
            return legend;
        }
        let Some(world) = &self.world else {
            return legend;
        };
        let c = scene.camera;
        for tile in &scene.tiles {
            let r = tile.region;
            let Some(image) = self.images.get(&r) else {
                continue;
            };
            let Some(markers) = &image.markers else {
                if self.scanning.len() < 2 && self.scanning.insert((self.epoch, r)) {
                    let (tx, root, epoch) = (self.tx.clone(), world.root.clone(), self.epoch);
                    rayon::spawn(move || {
                        let result = std::panic::catch_unwind(|| structures::read(&root, r))
                            .unwrap_or_else(|_| Err(anyhow::anyhow!("Structure reader failed")));
                        let _ = tx.try_send(Message::Markers(epoch, r, result));
                    });
                }
                continue;
            };
            for (&i, names) in markers {
                let (x, z) = r.chunk(i);
                let left = (x as f64 + 0.5 - c.x) * c.scale + c.width / 2.;
                let top = (z as f64 + 0.5 - c.z) * c.scale + c.height / 2.;
                if !(0.0..c.width).contains(&left) || !(0.0..c.height).contains(&top) {
                    continue;
                }
                if self.map.open {
                    for id in names {
                        if let Some(count) = legend.counts.get_mut(id) {
                            *count += 1;
                        } else {
                            legend.counts.insert(id.clone(), 1);
                        }
                    }
                }
                let mut active = names.iter().filter(|id| !self.map.hidden.contains(*id));
                let Some(first) = active.next() else { continue };
                let tint = color(first);
                if c.scale >= 21. && legend.labels.len() < 192 {
                    let caption = if active.next().is_some() {
                        "+".into()
                    } else {
                        initials(first)
                    };
                    legend.labels.push(
                        badge(caption, tint)
                            .absolute()
                            .left(px(left.round() as f32 - 11.))
                            .top(px(top.round() as f32 - 11.)),
                    );
                } else {
                    scene.points.push((x, z, tint));
                }
            }
        }
        legend
    }
    pub(super) fn hovered_markers(&self, r: Region, i: usize) -> String {
        if !self.map.structures {
            return String::new();
        }
        let Some(ids) = self
            .images
            .get(&r)
            .and_then(|a| a.markers.as_ref())
            .and_then(|m| m.get(&i))
        else {
            return String::new();
        };
        let text = ids
            .iter()
            .filter(|s| !self.map.hidden.contains(*s))
            .take(3)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if text.is_empty() {
            return text;
        }
        format!("{}      ", text.chars().take(48).collect::<String>())
    }
    pub(super) fn structure_controls(
        &self,
        counts: BTreeMap<String, usize>,
        cx: &mut Context<Self>,
    ) -> Div {
        let on = self.map.structures;
        let note = if !self.scanning.is_empty() {
            "Scanning visible regions…"
        } else if counts.is_empty() {
            "No starts visible. Zoom in to see more detail."
        } else {
            "Toggle types below. Hover on the map to see their names."
        };
        let mut panel = div().flex().flex_col().gap_2().child(
            row()
                .child(label("STRUCTURE STARTS"))
                .child(div().flex_1())
                .child(button(
                    cx,
                    if on { "On  ·  M" } else { "Off  ·  M" },
                    Action::Map(Control::Markers),
                    on,
                )),
        );
        if !on {
            return panel;
        }
        panel = panel.child(
            div()
                .text_size(px(12.))
                .text_color(rgb(MUTED))
                .child(tr(note)),
        );
        for (idx, (id, n)) in counts.into_iter().take(128).enumerate() {
            let visible = !self.map.hidden.contains(&id);
            let name = id.replace('_', " ");
            let tint = if visible { color(&id) } else { MUTED };
            let icon = badge(initials(&id), tint);
            panel = panel.child(
                row()
                    .id(("marker-filter", idx))
                    .cursor_pointer()
                    .py_1()
                    .px_2()
                    .rounded_md()
                    .bg(rgb(BASE))
                    .hover(|s| s.bg(rgb(0x283846)))
                    .opacity(if visible { 1. } else { 0.55 })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.map.hidden.remove(&id) {
                            this.map.hidden.insert(id.clone());
                        }
                        cx.notify();
                    }))
                    .child(icon)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(tint))
                            .child(n.to_string()),
                    ),
            );
        }
        if !self.map.hidden.is_empty() {
            panel = panel.child(button(
                cx,
                "Show all types",
                Action::Map(Control::AllMarkers),
                false,
            ));
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::initials;
    #[test]
    fn distinguish_variants_and_mod_names() {
        assert_eq!(initials("ocean_ruin_warm"), "OW");
        assert_eq!(initials("ocean_ruin_cold"), "OC");
        assert_eq!(initials("custom:mineshaft"), "MI");
    }
}
