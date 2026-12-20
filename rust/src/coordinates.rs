//! Block coordinates on chunk or region boundaries. The tick interval is
//! anchored to the world origin so panning never changes the labelled lines.
use super::{Camera, Div, div, px, rgb, rgba};
use gpui::prelude::*;

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Coordinates {
    #[default]
    Off,
    Dynamic,
    Edge,
    Grid,
}

impl Coordinates {
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Dynamic => "Dynamic",
            Self::Edge => "Edge",
            Self::Grid => "Grid",
        }
    }
    pub fn parse(name: &str) -> anyhow::Result<Self> {
        [Self::Off, Self::Dynamic, Self::Edge, Self::Grid]
            .into_iter()
            .find(|style| style.name() == name)
            .ok_or_else(|| anyhow::anyhow!("Invalid coordinate style"))
    }
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Dynamic,
            Self::Dynamic => Self::Edge,
            Self::Edge => Self::Grid,
            Self::Grid => Self::Off,
        }
    }
    fn edge(self, camera: Camera) -> bool {
        self == Self::Edge || (self == Self::Dynamic && camera.scale < 4.)
    }

    pub fn render(self, camera: Camera) -> Vec<Div> {
        if self == Self::Off {
            return vec![];
        }
        let edge = self.edge(camera);
        let mut step = if camera.scale < 13. { 32 } else { 1 };
        while f64::from(step) * camera.scale < if edge { 112. } else { 156. } {
            step *= 2;
        }
        // Bound the number of GPUI elements even on very large monitors.
        while !edge
            && (camera.width / (f64::from(step) * camera.scale) + 1.)
                * (camera.height / (f64::from(step) * camera.scale) + 1.)
                > 128.
        {
            step *= 2;
        }
        let xs = ticks(camera.x, camera.width, camera.scale, step);
        let zs = ticks(camera.z, camera.height, camera.scale, step);
        let mut labels = Vec::new();
        let mut badge = |x: f32, y: f32, caption: String| {
            labels.push(
                div()
                    .absolute()
                    .left(px(x.round() + 3.))
                    .top(px(y.round() + 3.))
                    .bg(rgba(0x0a141ed9))
                    .text_color(rgb(0xdbeeea))
                    .font_family("Consolas")
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .rounded(px(3.))
                    .px(px(5.))
                    .py(px(1.))
                    .whitespace_nowrap()
                    .child(caption),
            );
        };
        if edge {
            for &(x, v) in &xs {
                if x >= 86. && x + 82. < camera.width as f32 {
                    badge(x, 2., format!("X {v}"));
                }
            }
            for &(z, v) in &zs {
                if z >= 28. && z + 22. < camera.height as f32 {
                    badge(2., z, format!("Z {v}"));
                }
            }
        } else {
            for &(x, a) in &xs {
                for &(z, b) in &zs {
                    let text = format!("{a}, {b}");
                    if x + 16. + text.len() as f32 * 6.5 < camera.width as f32
                        && z + 22. < camera.height as f32
                    {
                        badge(x, z, text);
                    }
                }
            }
        }
        labels
    }
}

fn ticks(center: f64, span: f64, scale: f64, step: i32) -> Vec<(f32, i64)> {
    let unit = f64::from(step);
    let first = ((center - span / (2. * scale)) / unit).ceil() as i64;
    let last = ((center + span / (2. * scale)) / unit).floor() as i64;
    (first..=last)
        .map(|n| {
            let chunk = n * i64::from(step);
            (
                ((chunk as f64 - center) * scale + span / 2.) as f32,
                chunk * 16,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Camera, Coordinates, ticks};
    #[test]
    fn negative_boundaries_survive_pan_and_zoom() {
        assert_eq!(
            ticks(-32., 512., 8., 32),
            vec![(0., -1024), (256., -512), (512., 0)]
        );
        assert_eq!(
            ticks(-32.5, 513., 8., 32),
            vec![(4.5, -1024), (260.5, -512)]
        );
        let mut camera = Camera {
            x: -25.,
            z: -32.,
            ..Default::default()
        };
        let anchor = (110., 350.);
        let selected = camera.at(anchor);
        camera.zoom(anchor, 1.8);
        assert_eq!(camera.at(anchor), selected);
        assert!(ticks(camera.x, camera.width, camera.scale, 1).contains(&(110., -944)));
    }
    #[test]
    fn dynamic_uses_edges_for_overview_and_bounds_grid_work() {
        let mut c = Camera {
            scale: 0.4,
            width: 7680.,
            height: 4320.,
            ..Default::default()
        };
        assert!(Coordinates::Dynamic.edge(c));
        assert!(Coordinates::Off.render(c).is_empty());
        for scale in [0.4, 1., 8., 16., 64., 160.] {
            c.scale = scale;
            assert!((1..=128).contains(&Coordinates::Grid.render(c).len()));
        }
        assert!(!Coordinates::Dynamic.edge(c));
    }
}
