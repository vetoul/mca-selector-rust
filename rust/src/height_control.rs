//! Dragging previews a ceiling without invalidating the terrain on every move.
use super::*;

const LOW: i32 = -64;
const HIGH: i32 = 319;
const INSET: f32 = 8.;
pub(super) const HEIGHTS: std::ops::RangeInclusive<i32> = -2048..=2047;

#[derive(Default)]
pub(super) struct Picker {
    pub(super) text: String,
    pub(super) preview: Option<i32>,
    pub(super) track: Rc<Cell<Bounds<Pixels>>>,
}

fn span(track: Bounds<Pixels>) -> f32 {
    (f32::from(track.size.width) - 2. * INSET).max(1.)
}

fn position(y: i32, track: Bounds<Pixels>) -> Pixels {
    let fraction = (y.clamp(LOW, HIGH) - LOW) as f32 / (HIGH - LOW) as f32;
    track.left() + px(INSET + fraction * span(track))
}

impl Picker {
    pub(super) fn at(&self, x: Pixels) -> i32 {
        let track = self.track.get();
        let t = ((f32::from(x - track.left()) - INSET) / span(track)).clamp(0., 1.);
        LOW + (t * (HIGH - LOW) as f32).round() as i32
    }

    pub(super) fn parsed(&self) -> Option<i32> {
        self.text
            .trim()
            .parse()
            .ok()
            .filter(|y| HEIGHTS.contains(y))
    }
}

fn paint_track(track: Bounds<Pixels>, y: i32, dragging: bool, window: &mut Window) {
    let mid = track.center().y;
    let x = position(y, track);
    let left = position(LOW, track);
    let right = position(HIGH, track);
    let mut bar = |x, width, height, radius, color| {
        let area = Bounds::new(point(x, mid - height / 2.), size(width, height));
        window.paint_quad(fill(area, rgb(color)).corner_radii(px(radius)));
    };
    bar(left, right - left, px(4.), 2., 0x47596b);
    if x > left {
        bar(left, x - left, px(4.), 2., ACCENT);
    }
    for mark in (0..HIGH).step_by(64) {
        bar(position(mark, track), px(1.), px(8.), 0., MUTED);
    }
    let r = px(if dragging { 8. } else { 6. });
    bar(x - r, r * 2., r * 2., f32::from(r), ACCENT);
    bar(x - px(3.), px(6.), px(6.), 3., BASE);
}

impl Studio {
    pub(super) fn set_height(&mut self, step: i32) {
        let y = self
            .height
            .saturating_add(step)
            .clamp(*HEIGHTS.start(), *HEIGHTS.end());
        let view = match self.display.view {
            VerticalView::Layer(_) => VerticalView::Layer(y),
            VerticalView::Caves(_) => VerticalView::Caves(y),
            _ => VerticalView::Below(y),
        };
        self.height = y;
        self.set_view(view);
    }

    pub(super) fn set_view(&mut self, view: VerticalView) {
        if self.display.view != view {
            self.display.view = view;
            self.redraw_tiles();
        }
    }

    fn start_height(&mut self, e: &MouseDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        if self.map_button().is_some() {
            return;
        }
        self.editing = None;
        self.focus.focus(win, cx);
        self.height_picker.preview = Some(self.height_picker.at(e.position.x));
        cx.notify();
    }

    pub(super) fn drag_height(
        &mut self,
        e: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picker = &mut self.height_picker;
        if picker.preview.is_none() {
            return;
        }
        let next = (e.pressed_button == Some(MouseButton::Left)).then(|| picker.at(e.position.x));
        if picker.preview != next {
            picker.preview = next;
            cx.notify();
        }
    }

    fn scroll_height(&mut self, e: &ScrollEvent, win: &mut Window, cx: &mut Context<Self>) {
        let delta = f32::from(e.delta.pixel_delta(px(24.)).y);
        if delta != 0. {
            cx.stop_propagation();
            if self.height_picker.preview.is_none() {
                self.act(Action::Height(delta.signum() as i32), win, cx);
            }
        }
    }

    pub(super) fn height_controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let picker = &self.height_picker;
        let editing = self
            .editing
            .as_ref()
            .is_some_and(|e| e.field == Field::Height);
        let dragging = picker.preview.is_some();
        let y = picker.preview.unwrap_or(self.height);
        let track = picker.track.clone();
        let slider = div()
            .id("height-slider")
            .h(px(28.))
            .flex_1()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::start_height))
            .child(
                canvas(
                    move |bounds, _, _| track.set(bounds),
                    move |bounds, (), window, _| paint_track(bounds, y, dragging, window),
                )
                .size_full(),
            );
        let modes = [
            ("Top", VerticalView::Surface),
            ("≤ Y", VerticalView::Below(self.height)),
            ("Layer", VerticalView::Layer(self.height)),
            ("Caves", VerticalView::Caves(self.height)),
        ];
        let step = |cx: &mut Context<Self>, name, n| {
            button(cx, name, Action::Height(n), false)
                .px(px(5.))
                .flex_1()
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .child(
                row()
                    .gap_1()
                    .flex_wrap()
                    .children(modes.map(|(name, mode)| {
                        button(cx, name, Action::View(mode), mode == self.display.view)
                            .px(px(6.))
                            .flex_grow(1.)
                    })),
            )
            .child(
                row()
                    .id("height-track")
                    .gap_1()
                    .on_scroll(cx.listener(Self::scroll_height))
                    .child(label("−64"))
                    .child(slider)
                    .child(label("319")),
            )
            .child(
                row()
                    .gap_1()
                    .child(label("Y"))
                    .child(
                        div()
                            .id("height-input")
                            .w(px(72.))
                            .flex_none()
                            .on_scroll(cx.listener(Self::scroll_height))
                            .child(self.entry(cx, Field::Height)),
                    )
                    .child(step(cx, "−16", -16))
                    .child(step(cx, "−1", -1))
                    .child(step(cx, "+1", 1))
                    .child(step(cx, "+16", 16)),
            )
            .when(editing && picker.parsed().is_none(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(0xffaba0))
                        .child(format!("{}   ·   Y −2048 … 2047", tr("Invalid value"))),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use map_controls::Section;

    #[test]
    fn every_standard_height_round_trips_and_custom_values_pin_the_thumb() {
        let picker = Picker::default();
        let track = Bounds::new(point(px(17.5), px(25.)), size(px(187.), px(28.)));
        picker.track.set(track);
        for y in LOW..=HIGH {
            assert_eq!(picker.at(position(y, track)), y);
        }
        assert_eq!(picker.at(track.left() - px(500.)), LOW);
        assert_eq!(picker.at(track.right() + px(500.)), HIGH);
        assert_eq!(position(-2048, track), position(LOW, track));
        assert_eq!(position(2047, track), position(HIGH, track));
    }

    fn studio(win: &mut Window, cx: &mut Context<Studio>) -> Studio {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let mut s = Studio::empty(None, win, cx);
        s.world = Some(Arc::new(World::open(temp.path()).unwrap()));
        s
    }

    #[gpui::test]
    fn preview_does_not_retire_tiles_until_release(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(studio);
        cx.simulate_keystrokes("e");
        let (track, epoch, scroll) = view.read_with(cx, |s, _| {
            assert!(s.map.open && s.map.section == Section::Style);
            (
                s.height_picker.track.get(),
                s.epoch,
                s.panel_scroll(ScrollPanel::View).clone(),
            )
        });
        assert!(track.size.width > px(150.));
        let start = point(position(64, track), track.center().y);
        let end = point(track.right() + px(120.), start.y);
        let left = MouseButton::Left;
        cx.simulate_mouse_down(start, left, Default::default());
        for i in 0..32 {
            cx.simulate_mouse_move(
                start + point(px(i as f32), px(0.)),
                left,
                Default::default(),
            );
        }
        cx.simulate_mouse_move(end, left, Default::default());
        view.read_with(cx, |s, _| {
            assert_eq!(s.height_picker.preview, Some(HIGH));
            assert_eq!(s.display.view, VerticalView::Surface);
            assert_eq!(s.epoch, epoch);
        });
        cx.simulate_mouse_up(end, left, Default::default());
        cx.simulate_click(point(track.right() - px(4.), start.y), Default::default());
        view.read_with(cx, |s, _| {
            assert_eq!(s.display.view, VerticalView::Below(HIGH));
            assert_eq!(s.epoch, epoch + 1);
            assert_eq!(s.count, 0);
        });
        cx.simulate_mouse_down(start, left, Default::default());
        cx.simulate_keystrokes("escape");
        cx.simulate_mouse_up(start, left, Default::default());
        assert_eq!(view.read_with(cx, |s, _| s.epoch), epoch + 1);
        let before = scroll.offset();
        cx.simulate_event(ScrollEvent {
            position: start,
            delta: ScrollDelta::Lines(point(0., -3.)),
            ..Default::default()
        });
        assert_eq!(scroll.offset(), before);
        assert_eq!(view.read_with(cx, |s, _| s.height), HIGH - 1);
        cx.simulate_keystrokes("ctrl-,");
        view.read_with(cx, |s, _| {
            assert!(s.map.open && s.map.section == Section::World)
        });
        cx.simulate_keystrokes("e e");
        view.read_with(cx, |s, _| {
            assert!(!s.map.open && s.map.section == Section::Style)
        });
    }

    #[gpui::test]
    fn invalid_entry_can_be_corrected_or_cancelled_without_changing_modes(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(studio);
        cx.simulate_keystrokes("e");
        for mode in [
            VerticalView::Layer,
            VerticalView::Caves,
            VerticalView::Below,
        ] {
            view.update_in(cx, |s, win, cx| {
                s.act(Action::View(mode(s.height)), win, cx);
                s.act(Action::Edit(Field::Height), win, cx);
            });
            let epoch = view.read_with(cx, |s, _| s.epoch);
            for bad in ["2048", "-2049", "3.5", "2147483649", "-"] {
                cx.simulate_input(bad);
                cx.simulate_keystrokes("enter");
                view.read_with(cx, |s, _| {
                    assert!(s.editing.as_ref().is_some_and(|e| e.field == Field::Height));
                    assert_eq!(s.height_picker.text, bad);
                    assert_eq!(s.epoch, epoch);
                });
            }
            cx.simulate_input("-2048");
            cx.simulate_keystrokes("enter pagedown");
            view.read_with(cx, |s, _| {
                assert_eq!(s.display.view, mode(-2048));
                assert_eq!(s.epoch, epoch + 1);
                assert!(s.editing.is_none());
            });
            view.update_in(cx, |s, win, cx| s.act(Action::Edit(Field::Height), win, cx));
            cx.simulate_input("200");
            cx.simulate_keystrokes("escape pageup");
            assert_eq!(view.read_with(cx, |s, _| s.display.view), mode(-2047));
            view.update_in(cx, |s, win, cx| s.act(Action::Edit(Field::Height), win, cx));
            cx.simulate_input("2047");
            cx.simulate_keystrokes("enter pageup");
            assert_eq!(view.read_with(cx, |s, _| s.display.view), mode(2047));
        }
    }
}
