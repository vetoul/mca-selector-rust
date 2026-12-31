//! The track edits the same two strings as the numeric fields. Until release,
//! a drag is just a preview. Neither moving nor flipping starts map workers.
use super::*;
use mca_selector::overlay::{Metric, Overlay};

#[cfg(test)]
#[path = "overlay_gradient_tests.rs"]
mod tests;

const INSET: f32 = 9.;
const OFFSET: f32 = 6.;

#[derive(Default)]
pub(super) struct Picker {
    pub(super) track: Rc<Cell<Bounds<Pixels>>>,
    pub(super) drag: Option<Drag>,
}

pub(super) struct Drag {
    index: usize,
    grab: Option<Pixels>,
    origin: Pixels,
    value: String,
}

fn span(track: Bounds<Pixels>) -> f32 {
    (f32::from(track.size.width) - INSET * 2.).max(1.)
}

fn center(track: Bounds<Pixels>, index: usize, hue: f32) -> Point<Pixels> {
    point(
        track.left() + px(INSET + hue * span(track)),
        track.center().y + px(if index == 0 { -OFFSET } else { OFFSET }),
    )
}

fn parse(text: &str) -> Option<f32> {
    text.trim().parse().ok().filter(|v| (0.0..=1.0).contains(v))
}

impl Drag {
    fn start(track: Bounds<Pixels>, hues: &[String; 2], at: Point<Pixels>) -> Self {
        let delta = |i: usize| {
            let h = parse(&hues[i]).unwrap_or([2. / 3., 0.][i]);
            at - center(track, i, h)
        };
        let distance = |i| f32::from(delta(i).x).hypot(f32::from(delta(i).y));
        let index = usize::from(distance(1) < distance(0));
        // A click right on a handle must preserve even a high-precision typed value.
        let on_thumb = distance(index) <= INSET && parse(&hues[index]).is_some();
        let mut drag = Self {
            index,
            grab: on_thumb.then(|| delta(index).x),
            origin: at.x,
            value: hues[index].clone(),
        };
        if !on_thumb {
            drag.value = drag.at(track, at.x, hues);
        }
        drag
    }

    fn at(&self, track: Bounds<Pixels>, x: Pixels, fields: &[String; 2]) -> String {
        if self.grab.is_some() && self.origin == x {
            return fields[self.index].clone();
        }
        let t = ((f32::from(x - self.grab.unwrap_or_default() - track.left()) - INSET)
            / span(track))
        .clamp(0., 1.);
        ((t * 10000.).round() / 10000.).to_string()
    }
}

impl Picker {
    pub(super) fn field<'a>(&'a self, fields: &'a [String; 2], index: usize) -> &'a String {
        match &self.drag {
            Some(drag) if drag.index == index => &drag.value,
            _ => &fields[index],
        }
    }

    fn values(&self, fields: &[String; 2]) -> [Option<f32>; 2] {
        std::array::from_fn(|index| parse(self.field(fields, index)))
    }
}

fn paint(track: Bounds<Pixels>, hues: [f32; 2], active: Option<usize>, win: &mut Window) {
    // Reuse the map palette, including the wrap from magenta back to red.
    static SPECTRUM: std::sync::LazyLock<Vec<u32>> = std::sync::LazyLock::new(|| {
        let palette = Overlay::parse(Metric::InhabitedTime, "0", "1000", Some((0., 1.))).unwrap();
        overlay_scale::colors(&palette).into()
    });
    let left = track.left() + px(INSET);
    let width = span(track);
    let step = width / SPECTRUM.len() as f32;
    let bar = |x, w| {
        Bounds::new(
            point(left + px(x), track.center().y - px(5.)),
            size(px(w), px(10.)),
        )
    };
    for (i, &color) in SPECTRUM.iter().enumerate() {
        win.paint_quad(fill(bar(step * i as f32, step + 0.5), rgb(color)));
    }
    let lo = hues[0].min(hues[1]) * width;
    let hi = hues[0].max(hues[1]) * width;
    for area in [bar(0., lo), bar(hi, width - hi)] {
        if area.size.width > px(0.) {
            win.paint_quad(fill(area, rgba(0x101a2670)));
        }
    }
    for (i, hue) in hues.into_iter().enumerate() {
        let c = center(track, i, hue);
        let color = SPECTRUM[(hue * (SPECTRUM.len() - 1) as f32).round() as usize];
        let ring = if active == Some(i) { ACCENT } else { 0xffffff };
        for (radius, tint) in [(8., BASE), (6.5, ring), (4., color)] {
            let r = px(radius);
            let bounds = Bounds::new(c - point(r, r), size(r * 2., r * 2.));
            win.paint_quad(fill(bounds, rgb(tint)).corner_radii(r));
        }
    }
}

impl Studio {
    pub(super) fn gradient_scale(&self, sample: Option<i64>) -> Div {
        // Parse only the color and bounds. Never evaluate an unfinished script or path.
        if let Some(fields) = &self.map.hues
            && let [Some(a), Some(b)] = self.gradient.values(fields)
            && let Ok(style) = Overlay::parse(
                self.map.overlay.metric,
                &self.map.low,
                &self.map.high,
                Some((a, b)),
            )
        {
            return overlay_scale::scale(&style.with_smoothing(self.map.overlay.smooth), sample);
        }
        overlay_scale::scale(&self.map.overlay, sample)
    }

    fn gradient_visible(&self) -> bool {
        self.overlay_panel_visible() && self.overlay_search().is_none() && self.map.hues.is_some()
    }

    fn start_gradient(&mut self, e: &MouseDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        if !self.gradient_visible() || self.map_button().is_some() || self.scroll_drag.is_some() {
            return;
        }
        self.release_panel_input();
        self.navigation = Default::default();
        self.focus.focus(win, cx);
        self.gradient.drag = Some(Drag::start(
            self.gradient.track.get(),
            self.map.hues.as_ref().unwrap(),
            e.position,
        ));
        cx.notify();
    }

    pub(super) fn drag_gradient(
        &mut self,
        e: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if e.pressed_button != Some(MouseButton::Left) || !self.gradient_visible() {
            self.gradient.drag = None;
            cx.notify();
            return;
        }
        if let (Some(drag), Some(fields)) = (&mut self.gradient.drag, &self.map.hues) {
            let next = drag.at(self.gradient.track.get(), e.position.x, fields);
            if next != drag.value {
                drag.value = next;
                cx.notify();
            }
        }
    }

    pub(super) fn finish_gradient(&mut self, x: Pixels) {
        if let Some(drag) = self.gradient.drag.take()
            && self.gradient_visible()
            && let Some(fields) = &mut self.map.hues
        {
            fields[drag.index] = drag.at(self.gradient.track.get(), x, fields);
        }
    }

    pub(super) fn gradient_track(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let [a, b] = self
            .gradient
            .values(self.map.hues.as_ref().expect("custom hues enabled"));
        let hues = [a.unwrap_or(2. / 3.), b.unwrap_or(0.)];
        let active = self.gradient.drag.as_ref().map(|drag| drag.index);
        let track = self.gradient.track.clone();
        div()
            .id("overlay-gradient")
            .w_full()
            .flex_none()
            .h(px(32.))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::start_gradient))
            .child(
                canvas(
                    move |bounds, _, _| track.set(bounds),
                    move |bounds, (), win, _| paint(bounds, hues, active, win),
                )
                .size_full(),
            )
    }
}
