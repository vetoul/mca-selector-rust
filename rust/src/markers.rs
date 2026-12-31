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

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct MarkerStyle {
    pub size: u8,
    pub border: u8,
}

impl Default for MarkerStyle {
    fn default() -> Self {
        Self {
            size: 32,
            border: 1,
        }
    }
}
impl MarkerStyle {
    pub fn validate(self) -> anyhow::Result<()> {
        anyhow::ensure!(
            (16..=64).contains(&self.size) && self.border <= 5,
            "Invalid structure marker dimensions"
        );
        Ok(())
    }
    fn diameter(self) -> f32 {
        f32::from(self.size) + 2. * f32::from(self.border)
    }
    fn fit(self, scale: f64) -> Option<Self> {
        let available = scale.floor() - 2. * f64::from(self.border);
        (available >= 16.).then(|| Self {
            size: self.size.min(available as u8),
            ..self
        })
    }
}

fn badge(text: String, tint: u32, style: MarkerStyle) -> Div {
    let width = f32::from(style.size);
    let inner = div()
        .size(px(width))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(tint))
        .text_color(rgb(0x102032))
        .font_weight(FontWeight::BOLD)
        .text_size(px((width * 0.44).round()))
        .line_height(px(width))
        .child(text);
    div()
        .size(px(style.diameter()))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .when(style.border != 0, |d| d.bg(rgb(0x0b1d28)))
        .child(inner)
}

impl Settings {
    fn marker_visible(&self, id: &str) -> bool {
        !self.hidden.contains(id) && !self.hidden_groups.hides(id)
    }
}

// Keep names out of the structure legend and its persistent visibility
// filters. At small scales or in a crowded spot, keep the point and hover.
const BANNER: u32 = 0xffcf56;

#[derive(Default)]
struct BannerLabels {
    positions: Vec<(f32, f32)>,
    labels: Vec<Div>,
}

impl BannerLabels {
    fn add(
        &mut self,
        c: Camera,
        points: &mut Vec<(i32, i32, u32)>,
        region: Region,
        slot: usize,
        banners: &[structures::Banner],
    ) {
        let Some(first) = banners.first() else { return };
        let (x, z) = region.chunk(slot);
        let left = (x as f64 + 0.5 - c.x) * c.scale + c.width / 2.;
        let top = (z as f64 + 0.5 - c.z) * c.scale + c.height / 2.;
        if !(0.0..c.width).contains(&left) || !(0.0..c.height).contains(&top) {
            return;
        }
        points.push((x, z, BANNER));
        if c.scale < 6. || self.labels.len() >= 64 || c.width < 152. || c.height < 60. {
            return;
        }
        let left = (left - 72.).clamp(3., c.width - 147.).round() as f32;
        let gap = (c.scale / 2.).clamp(6., 37.) + 3.;
        let top = if top >= gap + 23. {
            top - gap - 22.
        } else {
            top + gap
        };
        let top = top.round() as f32;
        if self
            .positions
            .iter()
            .any(|&(a, b)| (a - left).abs() < 147. && (b - top).abs() < 25.)
        {
            return;
        }
        self.positions.push((left, top));
        let extra = banners.len() - 1;
        self.labels.push(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(144.))
                .h(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .px(px(6.))
                .border_1()
                .border_color(rgb(0x866937))
                .rounded(px(5.))
                .bg(rgb(0x211f1a))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(rgb(BANNER))
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().min_w_0().truncate().child(first.name.clone()))
                .when(extra != 0, |d| {
                    d.child(div().flex_none().child(format!("+{extra}")))
                }),
        );
    }
}

// Keep the current view and a second view of recent marker results apart
// from terrain textures. Each optional layer distinguishes a completed scan
// with no hits from a layer that has never been requested.
#[derive(Default)]
pub(super) struct Loaded {
    pub layers: structures::MapMarkers,
    pub stamp: Option<Arc<str>>,
}

impl Studio {
    pub(super) fn accept_image(&mut self, r: Region, image: jobs::Image) {
        // A redraw may have picked up a changed .mca or external .mcc.
        if self
            .markers
            .peek(&r)
            .is_some_and(|loaded| loaded.stamp.is_none() || loaded.stamp != image.stamp)
        {
            self.markers.remove(&r);
        }
        self.images.insert(r, image);
    }

    pub(super) fn finish_markers(
        &mut self,
        epoch: u64,
        r: Region,
        preview: structures::MarkerPreview,
    ) {
        let request = self.scanning.remove(&(epoch, r));
        let Some(image) = self.images.get(&r) else {
            return;
        };
        if self.epoch != epoch || request != Some(image.image.id) {
            return;
        }
        let mut cached = self.markers.remove(&r).unwrap_or_else(|| Loaded {
            stamp: image.stamp.clone(),
            ..Default::default()
        });
        if let Some(starts) = preview.layers.starts {
            cached.layers.starts = Some(starts);
        }
        if let Some(banners) = preview.layers.banners {
            cached.layers.banners = Some(banners);
        }
        if let Some(error) = preview.warning {
            cached.stamp = None;
            self.error = true;
            self.status = ui_language::region_error("Could not load map markers", r, &error);
        }
        self.markers.insert(r, cached);
    }

    pub(super) fn marker_layer(&mut self, scene: &mut Scene) -> Legend {
        let mut legend = Legend::default();
        if !(self.map.structures || self.map.banners)
            || scene.header_color.is_some()
            || scene.tiles.len() > MAX_DETAIL
        {
            return legend;
        }
        let Some(world) = &self.world else {
            return legend;
        };
        let c = scene.camera;
        let style = self.map.style.marker.fit(c.scale);
        let mut labels = BannerLabels::default();
        for tile in &scene.tiles {
            let r = tile.region;
            let Some(image) = self.images.get(&r) else {
                continue;
            };
            let markers = self.markers.get(&r).map(|hit| &hit.layers);
            let starts = markers.and_then(|m| m.starts.as_ref());
            let banners = markers.and_then(|m| m.banners.as_ref());
            let need_starts = self.map.structures && starts.is_none();
            let need_banners = self.map.banners && banners.is_none();
            if (need_starts || need_banners)
                && self.scanning.len() < 2
                && !self.scanning.contains_key(&(self.epoch, r))
            {
                self.scanning.insert((self.epoch, r), image.image.id);
                let stamp = image.stamp.clone();
                let (tx, dir, epoch) = (self.tx.clone(), world.layers.region.clone(), self.epoch);
                rayon::spawn(move || {
                    let result = std::panic::catch_unwind(|| {
                        structures::MarkerPreview::for_tile(
                            &dir,
                            r,
                            need_starts,
                            need_banners,
                            stamp.as_deref(),
                        )
                    })
                    .unwrap_or_else(|_| {
                        structures::MarkerPreview::failed(
                            need_starts,
                            need_banners,
                            anyhow::anyhow!("Map marker reader failed"),
                        )
                    });
                    let _ = tx.try_send(Message::Markers(epoch, r, result));
                });
            }
            if self.map.banners
                && let Some(banners) = banners
            {
                for (&slot, names) in banners {
                    labels.add(c, &mut scene.points, r, slot, names);
                }
            }
            let Some(markers) = starts.filter(|_| self.map.structures) else {
                continue;
            };
            for (&i, names) in markers {
                let (x, z) = r.chunk(i);
                let left = (x as f64 + 0.5 - c.x) * c.scale + c.width / 2.;
                let top = (z as f64 + 0.5 - c.z) * c.scale + c.height / 2.;
                if !(0.0..c.width).contains(&left) || !(0.0..c.height).contains(&top) {
                    continue;
                }
                if self.map.open && self.map.section == map_controls::Section::Map {
                    for id in names {
                        if let Some(count) = legend.counts.get_mut(id) {
                            *count += 1;
                        } else {
                            legend.counts.insert(id.clone(), 1);
                        }
                    }
                }
                let mut active = names.iter().filter(|id| self.map.marker_visible(id));
                let Some(first) = active.next() else { continue };
                let tint = color(first);
                if let Some(style) = style
                    && legend.labels.len() < 192
                {
                    let caption = if active.next().is_some() {
                        "+".into()
                    } else {
                        initials(first)
                    };
                    legend.labels.push(
                        badge(caption, tint, style)
                            .absolute()
                            .left(px(left.round() as f32 - style.diameter() / 2.))
                            .top(px(top.round() as f32 - style.diameter() / 2.)),
                    );
                } else {
                    scene.points.push((x, z, tint));
                }
            }
        }
        legend.labels.extend(labels.labels);
        legend
    }

    pub(super) fn hovered_markers(&self, r: Region, i: usize, block: Option<(i64, i64)>) -> String {
        if !self.images.contains_key(&r) {
            return String::new();
        }
        let Some(markers) = self.markers.peek(&r).map(|hit| &hit.layers) else {
            return String::new();
        };
        let mut text = String::new();
        if self.map.banners
            && let Some(names) = markers.banners.as_ref().and_then(|m| m.get(&i))
            && let Some(closest) = names.iter().min_by_key(|b| {
                block.map_or(0, |(x, z)| {
                    let dx = x - i64::from(b.x);
                    let dz = z - i64::from(b.z);
                    dx * dx + dz * dz
                })
            })
        {
            let label: String = closest.name.chars().take(48).collect();
            text = format!(
                "{label}  ({}, {}, {})      ",
                closest.x, closest.y, closest.z
            );
        }
        if self.map.structures
            && let Some(ids) = markers.starts.as_ref().and_then(|m| m.get(&i))
        {
            let starts = ids
                .iter()
                .filter(|s| self.map.marker_visible(s))
                .take(3)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            if !starts.is_empty() {
                text.extend(starts.chars().take(48));
                text.push_str("      ");
            }
        }
        text
    }
    fn marker_settings(&self, cx: &mut Context<Self>) -> Div {
        let style = self.map.style.marker;
        let mut controls = div().flex().flex_col().gap_2();
        for (key, title, current, min, max, steps) in [
            (
                "marker-width",
                "Icon size",
                style.size,
                16,
                64,
                &[16, 24, 32, 48, 64][..],
            ),
            (
                "marker-border",
                "Border size",
                style.border,
                0,
                5,
                &[0, 1, 2, 3, 4, 5][..],
            ),
        ] {
            let change = |n| {
                if key == "marker-width" {
                    MarkerStyle { size: n, ..style }
                } else {
                    MarkerStyle { border: n, ..style }
                }
            };
            let mut sizes = row().gap(px(3.));
            for &n in steps {
                let active = n == current;
                sizes = sizes.child(
                    div()
                        .id(("marker-preset", n as usize))
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .h(px(26.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .bg(rgb(if active { ACCENT } else { 0x273443 }))
                        .text_color(rgb(if active { BASE } else { FG }))
                        .text_size(px(12.))
                        .hover(move |s| s.bg(rgb(if active { 0x93f2da } else { 0x35475b })))
                        .on_click(cx.listener({
                            let style = change(n);
                            move |studio, _, win, cx| {
                                studio.act(Action::Map(Control::MarkerStyle(style)), win, cx)
                            }
                        }))
                        .child(n.to_string()),
                );
            }
            controls = controls.child(
                div()
                    .id(key)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        row()
                            .flex_wrap()
                            .child(div().text_size(px(12.)).child(tr(title)))
                            .child(div().flex_1())
                            .child(button(
                                cx,
                                "−",
                                Action::Map(Control::MarkerStyle(change(
                                    current.saturating_sub(1).max(min),
                                ))),
                                false,
                            ))
                            .child(
                                div()
                                    .w(px(24.))
                                    .text_center()
                                    .text_size(px(13.))
                                    .child(current.to_string()),
                            )
                            .child(button(
                                cx,
                                "+",
                                Action::Map(Control::MarkerStyle(change((current + 1).min(max)))),
                                false,
                            )),
                    )
                    .child(sizes),
            );
        }
        controls.child(
            row()
                .flex_wrap()
                .bg(rgb(BASE))
                .p_2()
                .rounded_md()
                .child(badge("VI".into(), color("village"), style))
                .child(div().flex_1())
                .child(button(
                    cx,
                    "Reset markers",
                    Action::Map(Control::MarkerStyle(MarkerStyle::default())),
                    false,
                )),
        )
    }

    fn group_controls(&self, cx: &mut Context<Self>) -> Div {
        let groups = self.map.hidden_groups;
        let total = groups.entries().len();
        let visible = groups.entries().filter(|&(_, _, on)| on).count();
        let name = "Select structures";
        let mut panel = div().flex().flex_col().gap_1().child(caption_button(
            cx,
            name,
            format!("{}   ·   {visible}/{total}", tr(name)).into(),
            Action::Map(Control::MarkerGroups),
            self.map.show_groups,
        ));
        if self.map.show_groups {
            panel = self.reveal_list(panel, ScrollPanel::View, &self.reveal_groups);
            for (id, label, enabled) in groups.entries() {
                panel = panel.child(setting(
                    cx,
                    label,
                    Action::Map(Control::MarkerGroup(id)),
                    enabled,
                ));
            }
        }
        panel
    }

    pub(super) fn structure_controls(
        &self,
        mut counts: BTreeMap<String, usize>,
        cx: &mut Context<Self>,
    ) -> Div {
        // Keep the exact, in-view switches for variants and modded starts.
        // A blocked variant is controlled by its parent in the group list.
        if !self.map.hidden_groups.is_empty() {
            counts.retain(|id, _| !self.map.hidden_groups.hides(id));
        }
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
        panel = panel
            .child(self.marker_settings(cx))
            .child(self.group_controls(cx))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child(tr(note)),
            );
        for (idx, (id, n)) in counts.into_iter().take(128).enumerate() {
            let visible = !self.map.hidden.contains(&id);
            let name = id.replace('_', " ");
            let tint = if visible { color(&id) } else { MUTED };
            let icon = badge(
                initials(&id),
                tint,
                MarkerStyle {
                    size: 18,
                    border: 2,
                },
            );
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
        if !self.map.hidden.is_empty() || !self.map.hidden_groups.is_empty() {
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
    use super::*;
    use core::prelude::v1::test;

    struct Groups(Entity<Studio>);

    impl Render for Groups {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0
                .update(cx, |s, cx| div().w(px(240.)).child(s.group_controls(cx)))
        }
    }

    #[gpui::test]
    fn toggle_groups_without_scanning_a_world(cx: &mut TestAppContext) {
        let (panel, cx) =
            cx.add_window_view(|win, cx| Groups(cx.new(|cx| Studio::empty(None, win, cx))));
        cx.run_until_parked();
        let studio = panel.read_with(cx, |p, _| p.0.clone());
        cx.simulate_click(point(px(119.), px(16.)), Default::default());
        cx.run_until_parked();
        studio.read_with(cx, |s, _| assert!(s.map.show_groups));
        // First row, Abandoned Camp. Clicking the text and switch should
        // both work before any structure points have been read.
        for (x, visible) in [(60., false), (217., true)] {
            cx.simulate_click(point(px(x), px(53.)), Default::default());
            cx.run_until_parked();
            studio.read_with(cx, |s, _| {
                assert_eq!(s.map.marker_visible("abandoned_camp_meadow"), visible);
                assert!(s.map.marker_visible("pack:abandoned_camp_meadow"));
                assert!(s.images.is_empty() && s.scanning.is_empty());
            });
        }
        studio.update(cx, |s, _| {
            s.map.hidden.insert("shipwreck_beached".into());
            s.control(Control::MarkerGroup("shipwreck"));
            assert!(!s.map.marker_visible("shipwreck"));
            s.control(Control::MarkerGroup("shipwreck"));
            assert!(s.map.marker_visible("shipwreck"));
            assert!(!s.map.marker_visible("shipwreck_beached"));
            s.control(Control::MarkerGroup("shipwreck"));
            s.control(Control::AllMarkers);
            assert!(s.map.marker_visible("shipwreck_beached"));
        });
    }

    #[test]
    fn crowded_banner_chunks_keep_their_points_and_bound_the_label_count() {
        let camera = Camera {
            x: 16.,
            z: 16.,
            scale: 48.,
            width: 1600.,
            height: 1600.,
        };
        let mut labels = BannerLabels::default();
        let mut points = vec![];
        let names = [structures::Banner {
            name: "Home".into(),
            x: 0,
            y: 64,
            z: 0,
        }];
        for slot in 0..1024 {
            labels.add(camera, &mut points, Region(0, 0), slot, &names);
        }
        assert_eq!(points.len(), 1024);
        assert_eq!(labels.labels.len(), 64);
        for (i, &(x, y)) in labels.positions.iter().enumerate() {
            assert!(
                labels.positions[..i]
                    .iter()
                    .all(|&(u, v)| (x - u).abs() >= 147. || (y - v).abs() >= 25.)
            );
        }
        let mut distant = BannerLabels::default();
        distant.add(
            Camera {
                scale: 2.,
                ..camera
            },
            &mut points,
            Region(0, 0),
            0,
            &names,
        );
        assert!(distant.labels.is_empty());
        assert_eq!(points.len(), 1025);
    }

    #[test]
    fn resize_with_zoom_without_covering_adjacent_labels() {
        for size in 16..=64 {
            for border in 0..=5 {
                let style = MarkerStyle { size, border };
                style.validate().unwrap();
                for scale in [0.125, 16., 17.99, 20., 31.5, 33., 48., 64., 74., 160.] {
                    let fit = style.fit(scale);
                    if let Some(rendered) = fit {
                        assert!(f64::from(rendered.diameter()) <= scale);
                        assert!(rendered.size <= size);
                        assert_eq!(rendered.border, border);
                        if scale >= f64::from(style.diameter()) {
                            assert_eq!(rendered, style);
                        }
                    } else {
                        assert!(scale < 16. + 2. * f64::from(border));
                    }
                }
            }
        }
        for (size, border) in [(15, 0), (65, 1), (32, 6)] {
            assert!(MarkerStyle { size, border }.validate().is_err());
        }
    }
    #[test]
    fn distinguish_variants_and_mod_names() {
        assert_eq!(initials("ocean_ruin_warm"), "OW");
        assert_eq!(initials("ocean_ruin_cold"), "OC");
        assert_eq!(initials("custom:mineshaft"), "MI");
    }
}
