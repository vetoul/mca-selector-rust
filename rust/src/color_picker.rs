//! Edit a color in isolation until OK commits all four channels at once.
use super::{map_style::Swatch, *};

#[cfg(test)]
#[path = "color_picker_tests.rs"]
mod tests;

const CHANNELS: [&str; 4] = ["R", "G", "B", "A"];
const PAD: f32 = 9.;

pub(super) struct Picker {
    target: Swatch,
    original: [u8; 4],
    pub(super) text: [String; 4],
    pub(super) drag: Option<usize>,
    tracks: Rc<[Cell<Bounds<Pixels>>; 4]>,
    #[cfg(all(test, windows))]
    buttons: Rc<Cell<[Bounds<Pixels>; 2]>>,
}

pub(super) fn channel(text: &str) -> Option<u8> {
    let text = text.trim();
    if text.len() > 3 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn width(track: Bounds<Pixels>) -> f32 {
    (f32::from(track.size.width) - 2. * PAD).max(1.)
}

fn value_at(track: Bounds<Pixels>, x: Pixels) -> u8 {
    let t = ((f32::from(x - track.left()) - PAD) / width(track)).clamp(0., 1.);
    (t * 255.).round() as u8
}

impl Picker {
    fn new(target: Swatch, color: u32) -> Self {
        let original = color.to_be_bytes();
        Self {
            target,
            original,
            text: original.map(|value| value.to_string()),
            drag: None,
            tracks: Default::default(),
            #[cfg(all(test, windows))]
            buttons: Default::default(),
        }
    }

    fn color(&self) -> Result<u32, usize> {
        let mut bytes = [0; 4];
        for (i, component) in self.text.iter().enumerate() {
            bytes[i] = channel(component).ok_or(i)?;
        }
        Ok(u32::from_be_bytes(bytes))
    }

    fn components(&self) -> [u8; 4] {
        std::array::from_fn(|i| channel(&self.text[i]).unwrap_or(self.original[i]))
    }

    fn slide(&mut self, i: usize, x: Pixels) -> bool {
        let value = value_at(self.tracks[i].get(), x);
        if channel(&self.text[i]) == Some(value) {
            return false;
        }
        self.text[i] = value.to_string();
        true
    }
}

impl Studio {
    pub(super) fn open_color(&mut self, target: Swatch, win: &mut Window, cx: &mut Context<Self>) {
        if self.color_picker.is_some()
            || self.busy
            || self.world.is_none()
            || !self.map.open
            || self.map.section != map_controls::Section::Style
            || self.sidebar != Sidebar::Main
            || self.map_button().is_some()
            || self.png.is_some()
            || self.dimension_picker.is_some()
        {
            return;
        }
        self.release_panel_input();
        self.scroll_drag = None;
        self.navigation = Default::default();
        self.focus.focus(win, cx);
        self.color_picker = Some(Box::new(Picker::new(
            target,
            target.current(&self.map.style),
        )));
        // Wait for a click or Tab so each field selects its whole value on
        // first use and delayed input from the hex field has no destination.
        cx.notify();
    }

    pub(super) fn finish_color(&mut self, apply: bool) {
        let Some(picker) = self.color_picker.as_ref() else {
            return;
        };
        if apply {
            match picker.color() {
                Ok(color) => picker.target.apply(&mut self.map.style, color),
                Err(i) => {
                    self.edit(Field::Channel(i));
                    return;
                }
            }
        }
        self.color_picker = None;
        self.editing = None;
    }

    pub(super) fn color_key(&mut self, k: &Keystroke, win: &mut Window, cx: &mut Context<Self>) {
        if k.key != "escape" && self.color_picker.as_ref().is_some_and(|p| p.drag.is_some()) {
            return;
        }
        if self.editing.as_ref().is_some_and(Editing::composing) {
            return;
        }
        let active = self.editing.as_ref().and_then(|edit| match edit.field {
            Field::Channel(i) => Some(i),
            _ => None,
        });
        match k.key.as_str() {
            "escape" | "enter" if !k.modifiers.control && !k.modifiers.shift => {
                self.act(Action::CloseColor(k.key == "enter"), win, cx);
            }
            "tab" if !k.modifiers.control => {
                let next = if k.modifiers.shift {
                    (active.unwrap_or(0) + 3) % 4
                } else {
                    (active.unwrap_or(3) + 1) % 4
                };
                self.edit(Field::Channel(next));
            }
            "up" | "down" if !k.modifiers.control => {
                if let Some(i) = active {
                    let step = if k.modifiers.shift { 10 } else { 1 };
                    self.step_channel(i, if k.key == "up" { step } else { -step });
                }
            }
            "escape" | "enter" => {}
            _ => return self.type_key(k, win, cx),
        }
        cx.stop_propagation();
    }

    fn step_channel(&mut self, i: usize, delta: i8) -> bool {
        let Some(picker) = &mut self.color_picker else {
            return false;
        };
        let current = channel(&picker.text[i]);
        let next = current
            .unwrap_or(picker.original[i])
            .saturating_add_signed(delta);
        if current == Some(next) {
            return false;
        }
        picker.text[i] = next.to_string();
        // Refresh the caret when a step changes the number of digits.
        // Scrolling another channel must leave the current input alone.
        if self
            .editing
            .as_ref()
            .is_some_and(|e| e.field == Field::Channel(i))
        {
            self.edit(Field::Channel(i));
        }
        true
    }

    fn scroll_channel(&mut self, i: usize, e: &ScrollEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let dy = f32::from(e.delta.pixel_delta(px(24.)).y);
        if dy.is_finite()
            && dy != 0.
            && self.color_picker.as_ref().is_some_and(|p| p.drag.is_none())
            && !self.editing.as_ref().is_some_and(Editing::composing)
            && self.step_channel(i, dy.signum() as i8)
        {
            cx.notify();
        }
    }

    fn press_channel(&mut self, i: usize, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.color_picker else {
            return;
        };
        self.editing = None;
        picker.drag = Some(i);
        picker.slide(i, e.position.x);
        cx.stop_propagation();
        cx.notify();
    }

    fn move_channel(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.color_picker else {
            return;
        };
        let Some(i) = picker.drag else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            picker.drag = None;
        } else if !picker.slide(i, e.position.x) {
            return;
        }
        cx.notify();
    }

    fn release_channel(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.color_picker else {
            return;
        };
        if let Some(i) = picker.drag.take() {
            picker.slide(i, e.position.x);
            self.edit(Field::Channel(i));
            cx.notify();
        }
    }

    pub(super) fn color_dialog(
        &self,
        picker: &Picker,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let components = picker.components();
        let valid = picker.color().is_ok();
        let rows = CHANNELS
            .into_iter()
            .enumerate()
            .map(|(i, code)| {
                let tracks = picker.tracks.clone();
                let dragging = picker.drag == Some(i);
                row()
                    .gap_3()
                    .child(
                        div()
                            .w(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(code),
                    )
                    .child(
                        div()
                            .id(("color-track", i))
                            .flex_1()
                            .h(px(36.))
                            .cursor_pointer()
                            .on_scroll(cx.listener(move |s, e, _, cx| s.scroll_channel(i, e, cx)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |s, e, _, cx| s.press_channel(i, e, cx)),
                            )
                            .child(
                                canvas(
                                    move |b, _, _| tracks[i].set(b),
                                    move |b, (), win, _| {
                                        paint_track(win, b, components, i, dragging)
                                    },
                                )
                                .size_full(),
                            ),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .on_scroll(cx.listener(move |s, e, _, cx| s.scroll_channel(i, e, cx)))
                            .child(self.entry(cx, Field::Channel(i))),
                    )
            })
            .collect::<Vec<_>>();
        let buttons = row()
            .justify_end()
            .mt_1()
            .child(button(cx, "Cancel", Action::CloseColor(false), false))
            .child(button(cx, "OK", Action::CloseColor(true), valid).min_w(px(78.)));
        #[cfg(all(test, windows))]
        let buttons = {
            let bounds = picker.buttons.clone();
            buttons.on_children_prepainted(move |items, _, _| {
                bounds.set([items[0], items[1]]);
            })
        };
        let card = div()
            .id("color-dialog")
            .w(px(424.))
            .max_w_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .rounded_xl()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(EDGE))
            .shadow_lg()
            .child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr(picker.target.title())),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(if valid { MUTED } else { 0xff998c }))
                            .child("0 – 255"),
                    ),
            )
            .child(
                row()
                    .child(sample(picker.original, true))
                    .child(div().text_color(rgb(MUTED)).child("→"))
                    .child(sample(components, valid)),
            )
            .children(rows)
            .child(buttons);
        div()
            .id("color-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x030a148c))
            .flex()
            .items_center()
            .justify_center()
            .p_3()
            .on_mouse_move(cx.listener(Self::move_channel))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release_channel))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_channel))
            .child(card)
    }
}

fn sample(bytes: [u8; 4], valid: bool) -> Div {
    let value = u32::from_be_bytes(bytes);
    let label = if valid {
        format!("#{value:08X}")
    } else {
        "—".to_owned()
    };
    div()
        .flex_1()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), win, _| {
                    checkerboard(win, bounds);
                    win.paint_quad(fill(bounds, rgba(value)));
                },
            )
            .w_full()
            .h(px(38.)),
        )
        .child(
            div()
                .font_family("Consolas")
                .text_size(px(13.))
                .text_color(rgb(FG))
                .child(label),
        )
}

fn checkerboard(win: &mut Window, area: Bounds<Pixels>) {
    win.paint_quad(fill(area, rgb(0x657486)));
    let step = px(8.);
    let mut y = area.top();
    let mut odd = false;
    while y < area.bottom() {
        let mut x = area.left() + if odd { step } else { px(0.) };
        while x < area.right() {
            let cell = size(step.min(area.right() - x), step.min(area.bottom() - y));
            win.paint_quad(fill(Bounds::new(point(x, y), cell), rgb(0xb5c4d2)));
            x += step * 2.;
        }
        odd = !odd;
        y += step;
    }
}

fn paint_track(
    win: &mut Window,
    bounds: Bounds<Pixels>,
    mut bytes: [u8; 4],
    i: usize,
    dragging: bool,
) {
    let mid = bounds.center().y;
    let start = bounds.left() + px(PAD);
    let length = width(bounds);
    let x = start + px(length * f32::from(bytes[i]) / 255.);
    let rect = Bounds::new(point(start, mid - px(7.)), size(px(length), px(14.)));
    if i == 3 {
        checkerboard(win, rect);
    } else {
        bytes[3] = 255;
    }
    let mut stop = |v| {
        bytes[i] = v;
        linear_color_stop(rgba(u32::from_be_bytes(bytes)), f32::from(v) / 255.)
    };
    win.paint_quad(fill(rect, linear_gradient(90., stop(0), stop(255))));
    for (radius, color) in [
        (9., BASE),
        (7.5, if dragging { ACCENT } else { FG }),
        (4.5, BASE),
    ] {
        let r = px(radius);
        let b = Bounds::new(point(x - r, mid - r), size(r * 2., r * 2.));
        win.paint_quad(fill(b, rgb(color)).corner_radii(r));
    }
}
