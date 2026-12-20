//! View-only rendering choices. The map scale is in logical pixels per
//! chunk, whereas the original zoom levels count blocks per logical pixel.
use super::*;
use serde::{Deserialize, Serialize};
use viewport::Backdrop;

const LEVELS: [u8; 8] = [1, 2, 4, 8, 16, 32, 64, 0];
const DEFAULT_COLOR: u32 = 0x367287;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Style {
    pub level: u8,
    pub color: String,
    pub background: Backdrop,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            level: 16,
            color: format!("#{DEFAULT_COLOR:06X}"),
            background: Backdrop::Slate,
        }
    }
}

impl Style {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            LEVELS.contains(&self.level),
            "Unknown low detail zoom level"
        );
        anyhow::ensure!(self.rgb().is_some(), "Enter a color such as #00A300");
        Ok(())
    }
    fn rgb(&self) -> Option<u32> {
        let value = self.color.trim();
        let value = value.strip_prefix('#').unwrap_or(value);
        if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(value, 16).ok()
    }

    pub fn header_color(&self, scale: f64, overlay: bool) -> Option<u32> {
        // An active overlay needs actual values, even when zoomed out.
        // Level one includes magnifications where a block spans several pixels.
        if overlay || self.level == 0 || (self.level != 1 && scale * f64::from(self.level) > 16.) {
            return None;
        }
        Some(self.rgb().unwrap_or(DEFAULT_COLOR))
    }
}

impl Studio {
    pub(super) fn style_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let style = &self.map.style;
        let mut levels = row().gap(px(2.));
        for n in LEVELS {
            let active = style.level == n;
            levels = levels.child(
                div()
                    .id(("detail-level", n as usize))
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
                    .on_click(cx.listener(move |this, _, win, cx| {
                        this.act(Action::Map(Control::Detail(n)), win, cx)
                    }))
                    .child(if n == 0 {
                        "×".to_string()
                    } else {
                        n.to_string()
                    }),
            );
        }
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
            .child(label("LOW DETAIL ZOOM LEVEL"))
            .child(levels)
            .child(div().text_size(px(12.)).text_color(rgb(MUTED))
                .child(tr("Show occupied chunks at this many blocks per pixel. × keeps terrain. Overlays use terrain.")))
            .child(label("LOW DETAIL COLOR"))
            .child(row()
                .child(div().flex_1().min_w_0().child(self.entry(cx,Field::MapColor)))
                .child(div().size(px(30.)).rounded(px(6.)).border_1().border_color(rgb(EDGE))
                    .bg(rgb(style.rgb().unwrap_or(DEFAULT_COLOR))))
                .child(button(cx,"Reset",Action::Map(Control::ColorReset),false)))
            .when(style.rgb().is_none(), |d| d.child(div().text_size(px(12.)).text_color(rgb(0xff998c)).child("#RRGGBB")))
            .child(label("BACKGROUND PATTERN"))
            .child(patterns)
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_COLOR, LEVELS, Style};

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
    fn color_accepts_only_rgb_hex() {
        let mut style = Style::default();
        for color in ["#AD50fa", "ad50FA", "  #ad50fa "] {
            style.color = color.into();
            assert_eq!(style.header_color(0.5, false), Some(0xad50fa));
        }
        for color in [
            "", " +12345", "###aaa", "abc", "#zzzzzz", "ff123456", "é1234",
        ] {
            style.color = color.into();
            assert!(style.validate().is_err());
            assert_eq!(style.header_color(0.5, false), Some(DEFAULT_COLOR));
        }
    }
}
