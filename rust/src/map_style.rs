//! View-only rendering choices. The map scale is in logical pixels per
//! chunk, whereas the original zoom levels count blocks per logical pixel.
use super::*;
use serde::{Deserialize, Serialize};
use viewport::{Backdrop, Highlights};

const LEVELS: [u8; 8] = [1, 2, 4, 8, 16, 32, 64, 0];
const DEFAULT_COLOR: u32 = 0x367287ff;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Style {
    pub level: u8,
    #[serde(default)]
    pub budget: preview::Budget,
    pub color: String,
    pub background: Backdrop,
    #[serde(default)]
    pub show_missing: bool,
    #[serde(default = "previous_sampling")]
    pub smooth: bool,
    #[serde(default = "default_highlights")]
    pub tints: [String; 3],
    #[serde(default)]
    pub marker: markers::MarkerStyle,
}

// Before a per-draw sampler was available, profiles always used linear filtering.
fn previous_sampling() -> bool {
    true
}

fn values(colors: Highlights) -> [u32; 3] {
    [colors.chunk, colors.region, colors.paste]
}

fn default_highlights() -> [String; 3] {
    values(Highlights::default()).map(|v| format!("#{v:08X}"))
}

fn parse_color(input: &str, default: u32) -> Option<u32> {
    let input = input.trim();
    let hex = input.strip_prefix('#').unwrap_or(input);
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some(if hex.len() == 6 {
        (n << 8) | (default & 255)
    } else {
        n
    })
}

impl Default for Style {
    fn default() -> Self {
        Self {
            level: 16,
            budget: Default::default(),
            color: format!("#{:06X}", DEFAULT_COLOR >> 8),
            background: Backdrop::Slate,
            show_missing: true,
            smooth: false,
            tints: default_highlights(),
            marker: Default::default(),
        }
    }
}

impl Settings {
    pub(super) fn script_defaults(
        &self,
        terrain: Display,
    ) -> Arc<mca_selector::groovy::WorldDefaults> {
        Arc::new(mca_selector::groovy::WorldDefaults {
            terrain,
            style: self.script_style(),
        })
    }

    fn script_style(&self) -> mca_selector::groovy::WorldStyle {
        let style = &self.style;
        mca_selector::groovy::WorldStyle {
            smooth: style.smooth,
            smooth_overlays: self.overlay.smooth,
            show_missing: style.show_missing,
            icon_size: style.marker.size,
            icon_border: style.marker.border,
            // Java's slider stops at 64, above its largest tile zoom (32).
            header_level: if style.level == 0 { 64 } else { style.level },
            background: match style.background {
                Backdrop::Slate | Backdrop::Black => "BLACK",
                Backdrop::Grey => "GREY",
                Backdrop::White => "WHITE",
                Backdrop::Checks => "GREY_CHECKERBOARD",
                Backdrop::Purple => "PURPLE_CHECKERBOARD",
                Backdrop::Blue => "BLUE_CHECKERBOARD",
            },
            detail_rgba: style.detail_rgba().unwrap_or(DEFAULT_COLOR),
        }
    }

    pub(super) fn script_settings(
        &self,
        grid: Grid,
        locale: &'static str,
        saves_folder: Option<Arc<std::path::Path>>,
        workers: usize,
        limits: Limits,
        debug: bool,
    ) -> mca_selector::groovy::DesktopSettings {
        use coordinates::Coordinates;
        let style = &self.style;
        let colors = style.highlights();
        mca_selector::groovy::DesktopSettings {
            script_file: None,
            shared: None,
            history: None,
            worlds: None,
            presets: self.presets.clone(),
            debug,
            style: self.script_style(),
            defaults: None,
            chunk_grid: grid.chunks,
            region_grid: grid.regions,
            show_coordinates: self.visible_coordinates() != Coordinates::Off,
            coordinates: match self.coordinates {
                Coordinates::Off => None,
                Coordinates::Dynamic => Some("DYNAMIC"),
                Coordinates::Edge => Some("EDGE"),
                Coordinates::Grid => Some("GRID"),
            },
            hidden_groups: self.hidden_groups,
            locale,
            saves_folder,
            process_threads: workers as u32,
            write_threads: limits.writers() as u32,
            max_loaded_files: limits.loaded_files() as u32,
            colors: [colors.chunk, colors.region, colors.paste],
        }
    }
}

impl Style {
    pub fn validate(&self) -> anyhow::Result<()> {
        self.marker.validate()?;
        anyhow::ensure!(
            LEVELS.contains(&self.level),
            "Unknown low detail zoom level"
        );
        anyhow::ensure!(
            self.detail_rgba().is_some(),
            "Enter a color such as #00A300"
        );
        anyhow::ensure!(
            self.tints.iter().all(|t| parse_color(t, 0).is_some()),
            "Enter a selection color as #RRGGBB or #RRGGBBAA"
        );
        Ok(())
    }

    pub fn tint_rgb(&mut self, index: usize, rgb: u32) {
        let opacity = values(self.highlights())[index] & 255;
        self.tints[index] = format!("#{rgb:06X}{opacity:02X}");
    }

    pub fn highlights(&self) -> Highlights {
        let mut slots = values(Highlights::default());
        for (slot, input) in slots.iter_mut().zip(&self.tints) {
            *slot = parse_color(input, *slot).unwrap_or(*slot);
        }
        let [chunk, region, paste] = slots;
        Highlights {
            chunk,
            region,
            paste,
        }
    }

    fn detail_rgba(&self) -> Option<u32> {
        parse_color(&self.color, DEFAULT_COLOR)
    }

    pub fn header_color(&self, scale: f64, overlay: bool) -> Option<u32> {
        // An active overlay needs actual values, even when zoomed out.
        // Level one includes magnifications where a block spans several pixels.
        if overlay || self.level == 0 || (self.level != 1 && scale * f64::from(self.level) > 16.) {
            return None;
        }
        Some(self.detail_rgba().unwrap_or(DEFAULT_COLOR))
    }
}

fn option(
    cx: &mut Context<Studio>,
    group: &'static str,
    n: usize,
    active: bool,
    control: Control,
) -> impl IntoElement + use<> {
    div()
        .id((group, n))
        .flex()
        .items_center()
        .justify_center()
        .flex_1()
        .h(px(30.))
        .rounded(px(5.))
        .cursor_pointer()
        .bg(rgb(if active { ACCENT } else { 0x273443 }))
        .text_color(rgb(if active { BASE } else { FG }))
        .text_size(px(12.))
        .hover(move |s| s.bg(rgb(if active { 0x93f2da } else { 0x35475b })))
        .on_click(cx.listener(move |this, _, win, cx| this.act(Action::Map(control), win, cx)))
        .child(if n == 0 {
            "×".to_string()
        } else {
            n.to_string()
        })
}

impl Studio {
    pub(super) fn style_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let style = &self.map.style;
        let detail = style.detail_rgba();
        let mut levels = row().gap(px(2.));
        for n in LEVELS {
            let active = style.level == n;
            levels = levels.child(option(
                cx,
                "detail-level",
                n as usize,
                active,
                Control::Detail(n),
            ));
        }
        let budgets = row()
            .gap_1()
            .children(preview::Budget::ALL.into_iter().map(|b| {
                option(
                    cx,
                    "tile-memory",
                    b as usize,
                    b == style.budget,
                    Control::Budget(b),
                )
            }));
        let mut patterns = row().gap(px(5.));
        for (i, bg) in Backdrop::ALL.into_iter().enumerate() {
            let [a, b] = bg.colors();
            let swatch = |color| div().size(px(11.)).bg(rgb(color));
            patterns = patterns.child(
                div()
                    .id(("map-background", i))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .size(px(30.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .border_2()
                    .border_color(rgb(if bg == style.background { ACCENT } else { EDGE }))
                    .hover(|s| s.border_color(rgb(FG)))
                    .on_click(cx.listener(move |this, _, win, cx| {
                        this.act(Action::Map(Control::Backdrop(bg)), win, cx)
                    }))
                    .child(row().gap_0().child(swatch(a)).child(swatch(b)))
                    .child(row().gap_0().child(swatch(b)).child(swatch(a))),
            );
        }
        div().flex().flex_col().gap_2()
            .child(setting(cx,"Smooth rendering",Action::Map(Control::Sampling),style.smooth))
            .child(label("LOW DETAIL ZOOM LEVEL"))
            .child(levels)
            .child(div().text_size(px(12.)).text_color(rgb(MUTED))
                .child(tr("Show occupied chunks at this many blocks per pixel. × keeps terrain. Overlays use terrain.")))
            .child(label("Map tile memory (MiB)"))
            .child(budgets)
            .child(div().text_size(px(12.)).text_color(rgb(MUTED))
                .child(tr("Keep more tiles when panning. This limit covers map pixels only.")))
            .child(label("LOW DETAIL COLOR"))
            .child(row()
                .child(div().flex_1().min_w_0().child(self.entry(cx,Field::MapColor)))
                .child(Swatch::Detail.button(self, cx))
                .child(button(cx,"Reset",Action::Map(Control::ColorReset),false)))
            .child(div().text_size(px(12.)).text_color(rgb(if detail.is_some() { MUTED } else { 0xff998c }))
                .child("#RRGGBB  /  #RRGGBBAA"))
            .child(label("BACKGROUND PATTERN"))
            .child(patterns)
            .child(setting(cx,"Show nonexistent regions",Action::Map(Control::Missing),style.show_missing))
            .child(div().h(px(1.)).my_1().bg(rgb(EDGE)))
            .child(row().flex_wrap()
                .child(label("SELECTION"))
                .child(div().flex_1())
                .child(button(cx,"Reset colors",Action::Map(Control::HighlightReset),false)))
            .children((0..3).map(|i| self.tint_control(cx, i)))
            .child(div().text_size(px(12.)).text_color(rgb(MUTED))
                .child(tr("Use #RRGGBB or add two digits for opacity, from 00 to FF.")))
    }

    fn tint_control(&self, cx: &mut Context<Self>, index: usize) -> Div {
        let style = &self.map.style;
        let target = Swatch::Highlight(index);
        let color = target.value(style);
        let palette = [
            0x27f8d5, 0x69baff, 0xc49bff, 0xf87daf, 0xff805c, 0xffb537, 0xc5ea64, 0xffffff,
        ];
        div()
            .flex()
            .flex_col()
            .gap_1()
            .py_1()
            .child(div().text_size(px(12.)).child(tr(target.title())))
            .child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.entry(cx, Field::Highlight(index))),
                    )
                    .child(target.button(self, cx)),
            )
            .child(
                row()
                    .gap_1()
                    .children(palette.into_iter().enumerate().map(|(n, tint)| {
                        let active = color.is_some_and(|c| c >> 8 == tint);
                        div()
                            .id(("selection-tint", index * palette.len() + n))
                            .flex_1()
                            .h(px(23.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .border_1()
                            .border_color(rgb(if active { FG } else { PANEL }))
                            .hover(|d| d.border_color(rgb(FG)))
                            .p(px(3.))
                            .child(div().size_full().rounded(px(3.)).bg(rgb(tint)))
                            .on_click(cx.listener(move |studio, _, win, cx| {
                                studio.act(Action::Map(Control::Tint(index, tint)), win, cx)
                            }))
                    })),
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Swatch {
    Detail,
    Highlight(usize),
}

impl Swatch {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Detail => "LOW DETAIL COLOR",
            Self::Highlight(i) => ["Chunk color", "Region color", "Pasted chunks color"][i],
        }
    }

    fn fallback(self) -> u32 {
        match self {
            Self::Detail => DEFAULT_COLOR,
            Self::Highlight(i) => values(Highlights::default())[i],
        }
    }

    fn value(self, style: &Style) -> Option<u32> {
        match self {
            Self::Detail => style.detail_rgba(),
            Self::Highlight(i) => parse_color(&style.tints[i], self.fallback()),
        }
    }

    pub(super) fn current(self, style: &Style) -> u32 {
        self.value(style).unwrap_or_else(|| self.fallback())
    }

    pub(super) fn apply(self, style: &mut Style, color: u32) {
        // Preserve the user's six-digit form and capitalization on a no-op.
        if self.value(style) == Some(color) {
            return;
        }
        let output = match self {
            Self::Detail => &mut style.color,
            Self::Highlight(i) => &mut style.tints[i],
        };
        *output = format!("#{color:08X}");
    }

    fn button(self, studio: &Studio, cx: &mut Context<Studio>) -> impl IntoElement + use<> {
        let value = self.value(&studio.map.style);
        let color = value.unwrap_or_else(|| self.fallback());
        let swatch = |bg| {
            div()
                .flex_1()
                .h_full()
                .bg(rgb(bg))
                .child(div().size_full().bg(rgba(color)))
        };
        let button = div();
        #[cfg(all(test, windows))]
        let button = {
            let positions = studio.swatches.clone();
            let slot = match self {
                Self::Detail => 0,
                Self::Highlight(i) => i + 1,
            };
            button.on_children_prepainted(move |items, _, _| {
                positions[slot].set(items[0]);
            })
        };
        button
            .id(self.title())
            .cursor_pointer()
            .w(px(48.))
            .h(px(30.))
            .flex()
            .overflow_hidden()
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(if value.is_some() { EDGE } else { 0xff998c }))
            .hover(|s| s.border_color(rgb(ACCENT)))
            .on_click(cx.listener(move |s, _, win, cx| s.open_color(self, win, cx)))
            .child(swatch(0x192431))
            .child(swatch(0xd2dbe1))
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_COLOR, Grid, LEVELS, Limits, Settings, Style};

    #[test]
    fn groovy_coordinate_styles_are_independent_of_grid_visibility() {
        use super::coordinates::Coordinates;
        for (coordinates, expected) in [
            (Coordinates::Off, None),
            (Coordinates::Dynamic, Some("DYNAMIC")),
            (Coordinates::Edge, Some("EDGE")),
            (Coordinates::Grid, Some("GRID")),
        ] {
            let map = Settings {
                coordinates,
                ..Settings::default()
            };
            for chunks in [false, true] {
                for regions in [false, true] {
                    let grid = Grid { chunks, regions };
                    let settings =
                        map.script_settings(grid, "en_GB", None, 1, Limits::default(), false);
                    assert_eq!(settings.coordinates, expected);
                    assert_eq!(settings.show_coordinates, expected.is_some());
                    let hidden = Settings {
                        coordinates_hidden: true,
                        coordinates,
                        ..Settings::default()
                    }
                    .script_settings(
                        grid,
                        "en_GB",
                        None,
                        1,
                        Limits::default(),
                        false,
                    );
                    assert!(!hidden.show_coordinates);
                    assert_eq!(hidden.coordinates, expected);
                    assert_eq!(
                        (settings.chunk_grid, settings.region_grid),
                        (chunks, regions)
                    );
                }
            }
        }
    }

    #[test]
    fn groovy_uses_java_background_names_and_the_rendered_colors() {
        use super::Backdrop;
        let mut map = Settings {
            style: Style {
                tints: ["#010203".into(), "#04aB0612".into(), "#070809ff".into()],
                color: "aBcD00".into(),
                ..Style::default()
            },
            ..Settings::default()
        };
        for (background, name) in [
            (Backdrop::Slate, "BLACK"),
            (Backdrop::Black, "BLACK"),
            (Backdrop::Grey, "GREY"),
            (Backdrop::White, "WHITE"),
            (Backdrop::Checks, "GREY_CHECKERBOARD"),
            (Backdrop::Blue, "BLUE_CHECKERBOARD"),
            (Backdrop::Purple, "PURPLE_CHECKERBOARD"),
        ] {
            map.style.background = background;
            let settings =
                map.script_settings(Grid::both(true), "pt_BR", None, 5, Limits::default(), false);
            assert_eq!(settings.style.background, name);
            assert_eq!(settings.style.detail_rgba, 0xabcd00ff);
            assert_eq!(
                settings.colors,
                [map.style.highlights().chunk, 0x04ab0612, 0x070809ff]
            );
        }
        for level in LEVELS {
            map.style.level = level;
            let settings = map.script_settings(
                Grid::both(false),
                "en_GB",
                None,
                1,
                Limits::default(),
                false,
            );
            assert_eq!(
                settings.style.header_level,
                if level == 0 { 64 } else { level }
            );
        }
    }

    #[test]
    fn thresholds_cover_java_zoom_levels_and_an_explicit_off_setting() {
        let mut style = Style::default();
        assert_eq!(style.header_color(1., false), Some(DEFAULT_COLOR));
        assert_eq!(style.header_color(1.001, false), None);
        for level in LEVELS {
            style.level = level;
            assert!(style.validate().is_ok());
            for scale in [0.25_f64, 0.5, 0.999, 1., 1.001, 2., 4., 8., 16., 32., 160.] {
                let java_scale = ((16. / scale) as u32).max(1);
                let java_level = 1 << java_scale.ilog2();
                assert_eq!(
                    style.header_color(scale, false).is_some(),
                    level != 0 && java_level >= level
                );
                assert!(style.header_color(scale, true).is_none());
            }
        }
        style.level = 3;
        assert!(style.validate().is_err());
    }

    #[test]
    fn older_styles_load_defaults_and_swatches_preserve_alpha() {
        let mut old = serde_json::to_value(Style::default()).unwrap();
        old.as_object_mut().unwrap().remove("tints");
        old.as_object_mut().unwrap().remove("budget");
        let mut style: Style = serde_json::from_value(old).unwrap();
        assert_eq!(style, Style::default());
        assert_eq!(style.highlights(), super::Highlights::default());
        style.tints = ["#11223300".into(), "dECade".into(), "#FF0000FF".into()];
        assert!(style.validate().is_ok());
        let colors = style.highlights();
        assert_eq!(colors.chunk, 0x11223300);
        assert_eq!(colors.region, 0xdecade70);
        assert_eq!(colors.paste, 0xff0000ff);
        style.tint_rgb(0, 0x5a80ed);
        assert_eq!(style.tints[0], "#5A80ED00");
        for value in ["", "aabbccd", "aaabbccdde", "#++FFFF", "##ff0000", "漢字"] {
            style.tints[1] = value.into();
            assert!(style.validate().is_err(), "{value}");
            assert_eq!(
                style.highlights().region,
                super::Highlights::default().region
            );
        }
    }

    #[test]
    fn an_existing_display_style_keeps_its_original_background() {
        let mut old = serde_json::to_value(Style::default()).unwrap();
        old.as_object_mut().unwrap().remove("show_missing");
        old.as_object_mut().unwrap().remove("smooth");
        let restored: Style = serde_json::from_value(old).unwrap();
        assert!(!restored.show_missing);
        assert!(restored.smooth && !Style::default().smooth);
        assert!(Style::default().show_missing);
    }

    #[test]
    fn low_detail_opacity_reaches_the_map_and_script_settings() {
        let mut map = Settings::default();
        for opacity in 0..=255 {
            map.style.color = format!(" #Ad50Fa{opacity:02x} ");
            map.style.validate().unwrap();
            let expected = 0xad50fa00 | opacity;
            assert_eq!(map.style.header_color(1., false), Some(expected));
            assert_eq!(map.script_style().detail_rgba, expected);
            assert!(map.style.header_color(1., true).is_none());
        }
    }

    #[test]
    fn color_accepts_only_rgb_or_rgba_hex() {
        let mut style = Style::default();
        for color in ["#AD50fa", "ad50FA", "  #ad50fa "] {
            style.color = color.into();
            assert_eq!(style.header_color(0.5, false), Some(0xad50faff));
        }
        for color in [
            "",
            " +12345",
            "###aaa",
            "abc",
            "#zzzzzz",
            "ff12345",
            "#ff1234567",
            "#123456zz",
            "é1234",
        ] {
            style.color = color.into();
            assert!(style.validate().is_err());
            assert_eq!(style.header_color(0.5, false), Some(DEFAULT_COLOR));
        }
    }
}
