use super::{coordinates::Coordinates, preferences::Defaults, *};
use mca_selector::overlay::{InvalidBound, Metric, Overlay};

pub(super) const DEFAULT_HEIGHT: i32 = 56;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    Map,
    Overlay,
    Style,
    World,
}

#[derive(Clone, Copy)]
pub(super) enum Control {
    Panel,
    Section(Section),
    Go { zoom_in: bool },
    Focus,
    ResetZoom,
    ResetView,
    Cycle,
    FindOverlay(field_search::Target),
    PickOverlay(field_search::Target, Option<&'static str>),
    Apply,
    Smooth,
    Hues,
    FlipHues,
    Remember,
    UpdatePreset(usize),
    Range,
    Group,
    Choose(usize),
    Toggle(usize),
    Remove(usize),
    Page(usize),
    Shading,
    Water,
    Altitude,
    Detail(u8),
    Budget(preview::Budget),
    Backdrop(viewport::Backdrop),
    Sampling,
    Missing,
    ColorReset,
    HighlightReset,
    Tint(usize, u32),
    Refresh,
    Coordinates,
    ToggleCoordinates,
    Markers,
    Banners,
    MarkerGroups,
    MarkerGroup(&'static str),
    AllMarkers,
    MarkerStyle(markers::MarkerStyle),
    Save,
    DimensionView(bool),
    SaveThreads,
    Path(world_paths::Layer, bool),
}
#[derive(Clone)]
pub(super) struct Settings {
    pub open: bool,
    pub section: Section,
    pub style: map_style::Style,
    pub java_keys: bool,
    pub coordinates: Coordinates,
    pub coordinates_hidden: bool,
    pub structures: bool,
    pub banners: bool,
    pub show_groups: bool,
    pub hidden_groups: mca_selector::structures::HiddenGroups,
    pub hidden: std::collections::BTreeSet<String>,
    pub active: bool,
    pub overlay: Overlay,
    // The data editor can hold an unfinished draft while the map stays visible.
    pub applied_caption: Option<SharedString>,
    pub presets: mca_selector::overlay::Presets,
    pub preset_page: usize,
    pub selected_preset: Option<usize>,
    pub hues: Option<[String; 2]>,
    pub data: String,
    // The Script editor belongs to the session, even while another metric is visible.
    pub parked_script: Option<String>,
    pub low: String,
    pub high: String,
    pub jump: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            open: false,
            section: Section::Map,
            style: Default::default(),
            java_keys: false,
            coordinates: Coordinates::Off,
            coordinates_hidden: false,
            structures: false,
            banners: false,
            show_groups: false,
            hidden_groups: Default::default(),
            hidden: Default::default(),
            active: false,
            overlay: Overlay::preset(Metric::InhabitedTime),
            applied_caption: None,
            presets: Default::default(),
            preset_page: 0,
            selected_preset: None,
            hues: None,
            data: String::new(),
            parked_script: None,
            low: "0".into(),
            high: "12000".into(),
            jump: "0, 0".into(),
        }
    }
}
impl Settings {
    pub(super) fn visible_coordinates(&self) -> Coordinates {
        if self.coordinates_hidden {
            Coordinates::Off
        } else {
            self.coordinates
        }
    }

    fn toggle_coordinates(&mut self) {
        if self.coordinates == Coordinates::Off {
            self.coordinates = Coordinates::Dynamic;
            self.coordinates_hidden = false;
        } else {
            self.coordinates_hidden = !self.coordinates_hidden;
        }
    }

    pub(super) fn script_source(&self) -> &str {
        if self.overlay.metric == Metric::Script {
            &self.data
        } else {
            self.parked_script.as_deref().unwrap_or_default()
        }
    }

    pub(super) fn take_script(&mut self) -> Option<String> {
        if self.overlay.metric == Metric::Script {
            Some(std::mem::take(&mut self.data))
        } else {
            self.parked_script.take()
        }
    }

    // Reset presentation only. Keep the user's resource limit, shortcuts,
    // navigation input, overlay expressions and preset list intact.
    fn reset_view(&mut self) {
        self.style = map_style::Style {
            budget: self.style.budget,
            ..Default::default()
        };
        self.coordinates = Coordinates::Off;
        self.coordinates_hidden = false;
        self.structures = false;
        self.banners = false;
        self.show_groups = false;
        self.show_all_markers();
        self.active = false;
        self.selected_preset = None;
        self.overlay.smooth = false;
    }

    fn show_all_markers(&mut self) {
        self.hidden.clear();
        self.hidden_groups = Default::default();
    }

    pub(super) fn style_only(&self) -> anyhow::Result<Overlay> {
        let hues = match &self.hues {
            None => None,
            Some([a, b]) => {
                let hue = |v: &str| {
                    v.trim()
                        .parse::<f32>()
                        .map_err(|_| anyhow::anyhow!("Set both hues from 0 to 1"))
                };
                Some((hue(a)?, hue(b)?))
            }
        };
        Ok(
            Overlay::parse(self.overlay.metric, &self.low, &self.high, hues)?
                .with_smoothing(self.overlay.smooth),
        )
    }

    pub fn parsed(&self) -> anyhow::Result<Overlay> {
        let overlay = self.style_only()?;
        if self.active
            && self.overlay.metric == Metric::Script
            && let Some(reused) = self.overlay.restyle_map(overlay.clone(), &self.data)
        {
            return Ok(reused);
        }
        if overlay.metric.default_data().is_some() {
            overlay.with_data(&self.data)
        } else {
            Ok(overlay)
        }
    }

    pub(super) fn set_applied_overlay(&mut self, overlay: Overlay) {
        self.applied_caption = overlay_scale::caption(overlay.metric, &self.data);
        self.overlay = overlay;
    }

    pub(super) fn apply_overlay(&mut self) -> anyhow::Result<()> {
        self.set_applied_overlay(self.parsed()?);
        Ok(())
    }

    pub fn current(&self) -> Option<Overlay> {
        self.active.then(|| {
            let overlay = self.overlay.clone();
            if overlay.smooth {
                overlay.continuous()
            } else {
                overlay
            }
        })
    }
}

const JUMP_HINT: &str = "Enter block X, Z or use c X Z for a chunk and r X Z for a region.";

fn location(text: &str) -> anyhow::Result<(f64, f64)> {
    let parts = text
        .split([',', ' ', ';'])
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>();
    let (factor, center, x, z) = match parts.as_slice() {
        [x, z] | ["b", x, z] => (1. / 16., 0., x, z),
        ["c", x, z] => (1., 0.5, x, z),
        ["r", x, z] => (32., 16., x, z),
        _ => anyhow::bail!(JUMP_HINT),
    };
    let convert = |n: &str| -> anyhow::Result<f64> {
        let coordinate = n.parse::<i32>().map_err(|_| anyhow::anyhow!(JUMP_HINT))?;
        let p = f64::from(coordinate) * factor + center;
        anyhow::ensure!(
            World::HORIZONTAL_CHUNKS.contains(&(p.floor() as i32)),
            "Outside world limits"
        );
        Ok(p)
    };
    Ok((convert(x)?, convert(z)?))
}
impl Studio {
    /// Keep the field and a valid example in the footer. Details and the
    /// clipboard also include the original parser error, in full.
    pub(super) fn view_error(&mut self, error: anyhow::Error) {
        self.error = true;
        let Some(bound) = error.downcast_ref::<InvalidBound>() else {
            self.status = tr(&error.to_string()).to_owned();
            return;
        };
        let (low, high) = self.map.overlay.metric.default_range();
        let (key, example) = match bound {
            InvalidBound::Minimum => ("MINIMUM", low),
            InvalidBound::Maximum => ("MAXIMUM", high),
        };
        self.status = format!(
            "{}   ·   {}   ·   {}   {example}\n{error:#}",
            tr(key),
            tr("Invalid value"),
            tr("Example"),
        );
    }

    pub(super) fn control(&mut self, control: Control) {
        if !matches!(
            control,
            Control::FindOverlay(_) | Control::PickOverlay(_, None)
        ) {
            self.error = false;
        }
        match control {
            Control::Section(section) => {
                self.section(section);
                return;
            }
            Control::Panel | Control::Focus => {
                self.map.open = !self.map.open || matches!(control, Control::Focus);
                self.tools_open = false;
                self.end_placement();
                if matches!(control, Control::Focus) {
                    self.section(Section::Map);
                    self.edit(Field::Jump);
                }
                return;
            }
            Control::ResetZoom => {
                self.camera.reset_zoom(self.hover.map(|hit| hit.chunk));
                return;
            }
            Control::ResetView => {
                let display = Display::default();
                let refresh = self.display != display || self.map.active;
                self.height = DEFAULT_HEIGHT;
                self.display = display;
                self.grid = Grid::both(true);
                self.map.reset_view();
                self.status = "View reset".into();
                if !refresh {
                    return;
                }
            }
            Control::Go { zoom_in } => {
                match location(&self.map.jump) {
                    Ok((x, z)) => {
                        self.camera.x = x;
                        self.camera.z = z;
                        if zoom_in {
                            self.camera.scale = self.camera.scale.max(16.);
                        }
                        self.hover = None;
                        self.status = format!(
                            "{}   ·   {}, {}",
                            tr("Centered on chunk"),
                            x.floor(),
                            z.floor()
                        );
                    }
                    Err(e) => {
                        self.error = true;
                        self.status = e.to_string();
                    }
                }
                return;
            }
            Control::Smooth => {
                self.map.overlay.smooth = !self.map.overlay.smooth;
                if self.map.overlay.metric != Metric::Script {
                    self.map.active = true;
                }
                self.status = "Overlay updated".into();
            }
            Control::FindOverlay(target) => return self.find_field(target),
            Control::PickOverlay(_, None) => return,
            Control::PickOverlay(field_search::Target::OverlayMetric, Some(id)) => {
                let Ok(metric) = Metric::parse(id) else {
                    return;
                };
                self.install_metric(metric);
            }
            Control::PickOverlay(target, Some(id)) => return self.pick_overlay_block(target, id),
            Control::Cycle => self.install_metric(self.map.overlay.metric.next()),
            Control::Page(page) => {
                self.map.preset_page = page;
                return;
            }
            Control::Toggle(i) => {
                self.map.presets.toggle(i);
                return;
            }
            Control::Remove(i) => {
                self.map.remove_preset(i);
                return;
            }
            Control::Range
            | Control::Group
            | Control::Choose(_)
            | Control::Remember
            | Control::UpdatePreset(_) => {
                let previous = self.map.current();
                let result = match control {
                    Control::Remember => self.map.remember(),
                    Control::UpdatePreset(i) => self.map.update_preset(i),
                    Control::Choose(i) => self.map.choose(i),
                    Control::Range => {
                        let Some(i) = self.map.next_range() else {
                            return;
                        };
                        self.map.choose(i)
                    }
                    _ => match self.map.next_group() {
                        Some(i) => self.map.choose(i),
                        None => {
                            self.map.active = false;
                            Ok(())
                        }
                    },
                };
                if let Err(e) = result {
                    self.view_error(e);
                    return;
                }
                self.status = if matches!(control, Control::UpdatePreset(_)) {
                    tr("Preset updated").into()
                } else if self.map.active {
                    let o = &self.map.overlay;
                    let mut label = format!(
                        "{}   ·   {} – {}",
                        ui_language::metric_label(o.metric),
                        o.low,
                        o.high
                    );
                    if let Some(caption) = &self.map.applied_caption {
                        label.push_str("   ·   ");
                        label.push_str(caption);
                    }
                    label
                } else {
                    tr("Terrain").into()
                };
                self.reveal_preset();
                if previous == self.map.current() {
                    return;
                }
            }
            Control::FlipHues => {
                if let Some(hues) = &mut self.map.hues {
                    hues.swap(0, 1);
                }
                return;
            }
            Control::Hues => {
                self.map.hues = if self.map.hues.is_some() {
                    None
                } else {
                    Some(["0.6666667".into(), "0".into()])
                };
                return self.control(Control::Apply);
            }
            Control::Apply => match self.map.apply_overlay() {
                Ok(()) => {
                    self.map.active = true;
                    self.status = "Overlay updated".into();
                }
                Err(e) => {
                    self.view_error(e);
                    return;
                }
            },
            Control::Banners => {
                self.map.banners = !self.map.banners;
                return;
            }
            Control::Markers => {
                self.map.structures = !self.map.structures;
                self.status = if self.map.structures {
                    "Showing structure starts"
                } else {
                    "Structure markers hidden"
                }
                .into();
                return;
            }
            Control::MarkerGroups => {
                self.map.show_groups = !self.map.show_groups;
                self.reveal_groups.set(self.map.show_groups);
                return;
            }
            Control::MarkerGroup(id) => {
                self.map.hidden_groups.toggle(id);
                return;
            }
            Control::AllMarkers => {
                self.map.show_all_markers();
                return;
            }
            Control::Coordinates | Control::ToggleCoordinates => {
                if matches!(control, Control::ToggleCoordinates) {
                    self.map.toggle_coordinates();
                } else {
                    self.map.coordinates = self.map.visible_coordinates().next();
                    self.map.coordinates_hidden = false;
                }
                self.status = format!(
                    "{}   ·   {}",
                    tr("BLOCK COORDINATES"),
                    tr(self.map.visible_coordinates().name())
                );
                return;
            }
            Control::Path(layer, reset) => {
                self.change_path(layer, reset);
                return;
            }
            Control::DimensionView(save) => {
                self.dimension_view(save);
                return;
            }
            Control::SaveThreads => {
                self.save_threads();
                return;
            }
            Control::Save => {
                match Defaults::capture(&self.map, self.display, self.height, self.grid) {
                    Ok(defaults) => self.start("Saving view defaults…", move || {
                        defaults.save().map(Update::WorldDefaults)
                    }),
                    Err(e) => self.view_error(e),
                }
                return;
            }
            Control::Budget(budget) => {
                let previous = self.map.style.budget;
                self.map.style.budget = budget;
                // A lower limit applies even in occupancy and coverage
                // views where the preview scheduler is inactive.
                if budget.pixels() < previous.pixels()
                    && (!self.pending.is_empty() || self.retained_pixels() > budget.pixels())
                {
                    self.redraw_tiles();
                }
                return;
            }
            Control::Detail(level) => {
                self.map.style.level = level;
                return;
            }
            Control::Sampling => {
                self.map.style.smooth = !self.map.style.smooth;
                return;
            }
            Control::Missing => {
                self.map.style.show_missing = !self.map.style.show_missing;
                return;
            }
            Control::Backdrop(background) => {
                self.map.style.background = background;
                return;
            }
            Control::Tint(i, rgb) => {
                self.map.style.tint_rgb(i, rgb);
                return;
            }
            Control::MarkerStyle(style) => {
                self.map.style.marker = style;
                return;
            }
            Control::HighlightReset => {
                self.map.style.tints = map_style::Style::default().tints;
                return;
            }
            Control::ColorReset => {
                self.map.style.color = map_style::Style::default().color;
                return;
            }
            Control::Shading => self.display.shading = !self.display.shading,
            Control::Water => self.display.water = !self.display.water,
            Control::Altitude => self.display.altitude = !self.display.altitude,
            Control::Refresh => {
                self.status = "Refreshing visible tiles".into();
            }
        }
        if matches!(control, Control::Refresh) {
            self.reset_tiles();
        } else {
            self.redraw_tiles();
        }
    }

    fn section(&mut self, page: Section) {
        self.map.section = page;
        self.map.open = true;
        self.tools_open = false;
        self.end_placement();
        self.panel_scroll(ScrollPanel::View)
            .set_offset(Default::default());
    }

    fn section_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut tabs = row()
            .gap(px(3.))
            .flex_none()
            .rounded_md()
            .bg(rgb(BASE))
            .p(px(3.));
        for (i, (section, title)) in [
            (Section::Map, "Map"),
            (Section::Overlay, "Overlay"),
            (Section::Style, "Style"),
            (Section::World, "World"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.map.section == section;
            tabs = tabs.child(
                div()
                    .id(("view-section", i))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(29.))
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .rounded(px(5.))
                    .bg(rgb(if active { 0x204944 } else { BASE }))
                    .text_color(rgb(if active { ACCENT } else { MUTED }))
                    .hover(move |s| {
                        s.bg(rgb(if active { 0x25564f } else { 0x263443 }))
                            .text_color(rgb(FG))
                    })
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().truncate().child(tr(title)))
                    .on_click(cx.listener(move |this, _, win, cx| {
                        this.act(Action::Map(Control::Section(section)), win, cx)
                    })),
            );
        }
        tabs
    }

    pub(super) fn map_panel(
        &self,
        counts: std::collections::BTreeMap<String, usize>,
        overlay_sample: Option<i64>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if let Some(target) = self.overlay_search() {
            return self.field_picker(target, Action::Map(Control::PickOverlay(target, None)), cx);
        }
        let divider = || div().h(px(1.)).bg(rgb(EDGE)).my_1();
        let hint = |s: &'static str| div().text_size(px(12.)).text_color(rgb(MUTED)).child(tr(s));
        // Keep asynchronously changing marker counts at the bottom of their
        // own page. They must never displace settings under the pointer.
        let content = div().flex().flex_col().gap_3();
        let body = match self.map.section {
            Section::Map => content.child(button(cx, "Reload", Action::Job(Command::Reload), false))
                    .child(button(cx, "Save screenshot", Action::Screenshot, false))
                    .child(
                        row()
                            .child(label("GO TO"))
                            .child(div().flex_1())
                            .child(hint("Shift+Enter  ≥100%").whitespace_nowrap()),
                    )
                    .child(self.entry(cx, Field::Jump))
                    .child(hint(JUMP_HINT))
                    .child(
                        row()
                            .child(button(cx, "Go", Action::Map(Control::Go { zoom_in: false }), true))
                            .child(button(
                                cx,
                                "Reset zoom",
                                Action::Map(Control::ResetZoom),
                                false,
                            )),
                    )
                    .child(divider())
                    .child(
                        row()
                            .child(button(
                                cx,
                                "Chunk grid",
                                Action::ChunkGrid,
                                self.grid.chunks,
                            ))
                            .child(div().flex_1())
                            .child(hint("Ctrl+T")),
                    )
                    .child(
                        row()
                            .child(button(
                                cx,
                                "Region grid",
                                Action::RegionGrid,
                                self.grid.regions,
                            ))
                            .child(div().flex_1())
                            .child(hint("Ctrl+R")),
                    )
                    .child(button(cx, "Java shortcuts", Action::JavaKeys, self.map.java_keys))
                    .when(self.map.java_keys, |panel| panel.child(hint(
                        "Ctrl+Z toggles coordinates. Ctrl+Y toggles structures. Ctrl+E saves CSV. Undo and redo stay in the sidebar."
                    )))
                    .child(label("BLOCK COORDINATES"))
                    .child(
                        row()
                            .child(button(
                                cx,
                                "Cycle  ·  K",
                                Action::Map(Control::Coordinates),
                                false,
                            ))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_color(rgb(ACCENT))
                                    .child(tr(self.map.visible_coordinates().name())),
                            ),
                    )
                    .child(divider())
                    .child(setting(cx, "Named banners", Action::Map(Control::Banners), self.map.banners))
                    .when(self.map.banners, |p| p.child(hint("Zoom in and hover over a banner to see its name and block coordinates.")))
                    .child(self.structure_controls(counts, cx)),
            Section::Overlay => content.child(label("CHUNK OVERLAY").id("overlay-top").anchor_scroll(self.jump_anchor.clone()))
                    .child(self.overlay_metric_control(cx))
                    .child(hint(
                        "Set the gradient endpoints. Hover over a chunk to read its value.",
                    ))
                    .child(self.gradient_scale(overlay_sample))
                    .when(self.map.overlay.metric.default_data().is_some(), |panel| {
                        let blocks = self.map.overlay.metric == Metric::Blocks;
                        let script = self.map.overlay.metric == Metric::Script;
                        panel
                            .child(label(if blocks {
                                "BLOCK IDS"
                            } else if script {
                                "SCRIPT"
                            } else {
                                "NBT PATH"
                            }))
                            .child(self.entry(cx, Field::OverlayData))
                            .when(blocks, |p| p.child(self.overlay_block_controls(cx)))
                            .when(script, |p| p.child(self.script_controls(cx, ScriptTarget::Overlay)))
                            .child(hint(if blocks {
                                "Separate block IDs with commas."
                            } else if script {
                                "Return an integer using region, entities, poi, x or z."
                            } else {
                                "Use region, entities or poi. Add .size to count entries."
                            }))
                    })
                    .child(self.hue_panel(cx))
                    .child(label("MINIMUM"))
                    .child(self.entry(cx, Field::Low))
                    .child(label("MAXIMUM"))
                    .child(self.entry(cx, Field::High))
                    .child(
                        row()
                            .child(button(
                                cx,
                                "Apply overlay",
                                Action::Map(Control::Apply),
                                true,
                            ))
                            .child(button(cx, "Turn off", Action::Heat(false), false)),
                    )
                    .child(self.preset_panel(cx))
                    .when(self.map.active, |d| d.child(self.sum_panel(cx))),
            Section::Style => content
                    .child(label("MAP LAYER"))
                    .child(self.height_controls(cx))
                    .child(divider())
                    .child(label("TERRAIN SHADING"))
                    .child(
                        row()
                            .child(button(
                                cx,
                                "Shade",
                                Action::Map(Control::Shading),
                                self.display.shading,
                            ))
                            .child(button(
                                cx,
                                "Water",
                                Action::Map(Control::Water),
                                self.display.water,
                            ))
                            .child(button(
                                cx,
                                "Height",
                                Action::Map(Control::Altitude),
                                self.display.altitude,
                            )),
                    )
                    .child(button(
                        cx,
                        "Refresh visible tiles",
                        Action::Map(Control::Refresh),
                        false,
                    ))
                    .child(divider())
                    .child(self.style_panel(cx)),
            Section::World => content.child(label("Dimension view"))
                    .child(hint("Restore this view when the dimension opens."))
                    .child(row().flex_wrap()
                        .child(button(cx, "Save view", Action::Map(Control::DimensionView(true)), false))
                        .when(self.views.saved, |r| r.child(
                            button(cx, "Forget view", Action::Map(Control::DimensionView(false)), false)
                        )))
                    .child(divider())
                    .child(self.saves_panel(cx))
                    .child(divider())
                    .child(self.paths_panel(cx))
                    .child(divider())
                    .child(self.thread_panel(cx))
                    .child(divider())
                    .child(self.timing_panel(cx))
                    .child(divider())
                    .child(label("TERRAIN CACHE"))
                    .child(hint(if self.count == 0 {
                        "Applies to the open dimension."
                    } else {
                        "Applies to regions with a selection."
                    }))
                    .child(
                        row()
                            .child(button(cx, "Build cache", Action::Job(Command::Warm), false))
                            .child(button(cx, "Clear cache", Action::ClearCache(if self.count == 0 { Scope::Dimension } else { Scope::Selected }), false)),
                    )
                    .child(button(cx, "Clear visible cache", Action::ClearCache(Scope::Visible), false)),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .h_full()
            .w(px(panel_width()))
            .flex_none()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .py_4()
            .child(
                row()
                    .px_4()
                    .flex_none()
                    .child(label("MAP VIEW"))
                    .child(div().flex_1())
                    .child(button(cx, "Back", Action::Map(Control::Panel), false)),
            )
            .child(div().px_4().flex_none().child(self.section_tabs(cx)))
            .child(self.scroll_panel(ScrollPanel::View, body.px_4(), cx))
            .when(self.map.section != Section::World, |panel| {
                panel.child(
                    row()
                        .px_4()
                        .flex_none()
                        .flex_wrap()
                        .child(button(
                            cx,
                            "Save view defaults",
                            Action::Map(Control::Save),
                            false,
                        ))
                        .child(button(
                            cx,
                            "Reset view",
                            Action::Map(Control::ResetView),
                            false,
                        )),
                )
            })
    }
}
#[cfg(test)]
mod tests {
    use super::{Metric, Overlay, Settings, location};
    #[gpui::test]
    fn invalid_overlay_bounds_keep_the_map_and_identify_the_field_in_every_language(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::{Control, Studio, World, tr, ui_language};
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("world");
        mca_selector::fixture::generate(&path, 1, false).unwrap();
        let world = World::open(&path).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        view.update(cx, |s, _| {
            // Saving a dimension view needs a world. Keep it out of the draw
            // loop so no terrain workers wake GPUI's single-threaded test executor.
            s.world = Some(world.into());
            for index in 0..crate::language::LANGUAGES.len() {
                ui_language::set(index);
                for metric in Metric::ALL {
                    let (min, max) = metric.default_range();
                    for (field, example) in [("MINIMUM", min), ("MAXIMUM", max)] {
                        s.map.install(
                            Overlay::preset(metric),
                            metric.default_data().unwrap_or_default().into(),
                        );
                        if field == "MINIMUM" {
                            s.map.low = "?".into();
                        } else {
                            s.map.high = "?".into();
                        }
                        let before = s.map.current();
                        let details = format!("{:#}", s.map.parsed().unwrap_err());
                        let expected = format!(
                            "{}   ·   {}   ·   {}   {example}\n{details}",
                            tr(field),
                            tr("Invalid value"),
                            tr("Example")
                        );
                        for action in [
                            Control::Apply,
                            Control::Remember,
                            Control::Save,
                            Control::DimensionView(true),
                        ] {
                            // Script overlays cannot be saved even when their range is valid.
                            if metric == Metric::Script && !matches!(action, Control::Apply) {
                                continue;
                            }
                            s.status.clear();
                            s.control(action);
                            assert!(s.error && !s.busy && s.map.presets.is_empty());
                            assert_eq!(s.status, expected);
                            assert_eq!(s.map.current(), before);
                        }
                    }
                }
            }
            ui_language::set(0);
            s.world = None;
        });
    }

    #[test]
    fn preset_and_panel_describe_the_same_metric() -> anyhow::Result<()> {
        for metric in Metric::ALL {
            let overlay = Overlay::preset(metric);
            let map = Settings {
                low: overlay.low.to_string(),
                high: overlay.high.to_string(),
                data: metric.default_data().unwrap_or_default().into(),
                overlay,
                ..Default::default()
            };
            assert_eq!(map.parsed()?, map.overlay);
        }
        Ok(())
    }

    #[test]
    fn resetting_appearance_keeps_custom_ranges_and_unfinished_input() -> anyhow::Result<()> {
        use super::{Section, preview::Budget};
        let mut map = Settings {
            section: Section::Overlay,
            open: true,
            java_keys: true,
            coordinates: super::Coordinates::Edge,
            coordinates_hidden: true,
            jump: "c -2 14".into(),
            low: "100".into(),
            high: "5000".into(),
            ..Default::default()
        };
        map.style.budget = Budget::MiB32;
        map.style.level = 64;
        map.style.color = "#12345".into();
        map.overlay.smooth = true;
        map.remember()?;
        let presets = map.presets.clone();
        map.low = "-".into();
        map.hidden_groups.toggle("shipwreck");
        map.show_groups = true;
        map.reset_view();
        assert!(!map.coordinates_hidden);
        assert_eq!(map.coordinates, super::Coordinates::Off);
        assert!(map.hidden_groups.is_empty() && !map.show_groups);
        assert!(map.open && map.section == Section::Overlay && map.java_keys);
        assert_eq!(map.jump, "c -2 14");
        assert_eq!(map.style.budget, Budget::MiB32);
        assert_eq!(map.style.level, Settings::default().style.level);
        map.style.validate()?;
        assert!(!map.active && !map.overlay.smooth);
        assert_eq!(map.low, "-");
        assert_eq!(map.high, "5000");
        assert_eq!(map.presets, presets);
        map.choose(0)?;
        assert!(map.active && map.overlay.smooth);
        assert_eq!(map.current(), Some(map.overlay.clone().continuous()));
        assert_eq!(map.overlay.low, 100);
        Ok(())
    }
    #[test]
    fn jump_coordinates() {
        assert_eq!(location("-16, 4").unwrap(), (-1., 0.25));
        assert_eq!(location("c -1 3").unwrap(), (-0.5, 3.5));
        assert_eq!(location("r 0 -1").unwrap(), (16., -16.));
        for bad in ["4,NaN", "0", "c 1", "x 0 0", "1 9223372036854775808"] {
            assert_eq!(location(bad).unwrap_err().to_string(), super::JUMP_HINT);
        }
    }

    #[test]
    fn jump_and_placement_share_horizontal_limits() {
        assert_eq!(
            location("b -30000000 29999999").unwrap(),
            (-1_875_000., 29_999_999. / 16.)
        );
        assert_eq!(
            location("c 1874999 -1875000").unwrap(),
            (1_874_999.5, -1_874_999.5)
        );
        for bad in [
            "0,30000000",
            "-30000001 0",
            "c 1875000 0",
            "c 0 -1875001",
            "r 9999999 0",
        ] {
            assert_eq!(
                location(bad).unwrap_err().to_string(),
                "Outside world limits"
            );
        }
    }
}
