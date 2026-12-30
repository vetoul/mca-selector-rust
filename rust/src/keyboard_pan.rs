//! Keyboard movement uses elapsed display time, independent of OS repeat settings.
use super::*;
use std::time::{Duration, Instant};

// Java's TileMap moves five logical pixels per axis on each KeyActivator tick.
const TICK: Duration = Duration::from_millis(33);
const STEP: f64 = 5.;

#[derive(Clone, Copy)]
pub(super) struct PanKey(u8);

const LEFT: u8 = 0b0000_0011;
const RIGHT: u8 = 0b0000_1100;
const UP: u8 = 0b0011_0000;
const DOWN: u8 = 0b1100_0000;

impl PanKey {
    pub(super) fn parse(key: &str) -> Option<Self> {
        // Track both bindings separately so releasing W doesn't cancel Up.
        Some(Self(match key {
            "left" => 1,
            "a" => 2,
            "right" => 4,
            "d" => 8,
            "up" => 16,
            "w" => 32,
            "down" => 64,
            "s" => 128,
            _ => return None,
        }))
    }
}

#[derive(Default)]
pub(super) struct KeyboardPan {
    held: u8,
    fast: bool,
    last: Option<Instant>,
}

enum Input {
    Press(PanKey, bool),
    Release(PanKey),
    Shift(bool),
    Frame,
}

impl KeyboardPan {
    fn direction(&self) -> (i8, i8) {
        let active = |mask| i8::from(self.held & mask != 0);
        (active(RIGHT) - active(LEFT), active(DOWN) - active(UP))
    }

    fn step(&self) -> f64 {
        if self.fast { STEP * 2. } else { STEP }
    }

    fn update(&mut self, input: Input, now: Instant, camera: &mut Camera) -> bool {
        let (x, z) = self.direction();
        // Account for the old velocity up to the event, but don't catch up
        // several seconds of missing frames after a stall or system sleep.
        let elapsed = self.last.map_or(Duration::ZERO, |last| {
            now.saturating_duration_since(last).min(2 * TICK)
        });
        let pixels = self.step() * elapsed.div_duration_f64(TICK);
        let mut dx = pixels * f64::from(x);
        let mut dz = pixels * f64::from(z);
        match input {
            Input::Press(key, fast) => {
                self.held |= key.0;
                self.fast = fast;
                // Make a tap visible even between frames. Adding another
                // direction must not give the existing axis an extra step.
                let (nx, nz) = self.direction();
                if x == 0 {
                    dx += self.step() * f64::from(nx);
                }
                if z == 0 {
                    dz += self.step() * f64::from(nz);
                }
            }
            Input::Release(key) => self.held &= !key.0,
            Input::Shift(fast) => self.fast = fast,
            Input::Frame => {}
        }
        self.last = (self.direction() != (0, 0)).then_some(now);
        if dx == 0. && dz == 0. {
            return false;
        }
        camera.x += dx / camera.scale;
        camera.z += dz / camera.scale;
        camera.constrain();
        true
    }
}

pub(super) fn watch_focus(focus: &FocusHandle, window: &mut Window, cx: &mut Context<Studio>) {
    // The key-up can go to another application, or to an input inside this one.
    cx.observe_window_activation(window, |studio, win, cx| {
        if !win.is_window_active() {
            studio.navigation = KeyboardPan::default();
            if let Some(picker) = &mut studio.color_picker
                && picker.drag.take().is_some()
            {
                cx.notify();
            }
            if studio.map_button().is_some()
                || studio.height_picker.preview.is_some()
                || studio.scroll_drag.is_some()
            {
                studio.cancel_map_gesture();
                studio.height_picker.preview = None;
                studio.scroll_drag = None;
                cx.notify();
            }
        }
    })
    .detach();
    cx.on_blur(focus, window, |studio, _, _| {
        studio.navigation = KeyboardPan::default();
    })
    .detach();
}

impl Studio {
    fn pan_input(&mut self, input: Input, win: &Window, cx: &Context<Self>) {
        if !win.is_window_active()
            || !self.focus.is_focused(win)
            || self.world.is_none()
            || self.editing.is_some()
            || self.inspector.is_some()
            || self.png.is_some()
            || self.dimension_picker.is_some()
            || self.color_picker.is_some()
            || self.height_picker.preview.is_some()
        {
            self.navigation = KeyboardPan::default();
            return;
        }
        if self
            .navigation
            .update(input, cx.background_executor().now(), &mut self.camera)
        {
            // A stationary pointer crosses blocks as the keyboard moves the map.
            let bounds = self.bounds.get();
            let position = win.mouse_position();
            let dragging = self.drag.is_some() || self.stroke.is_some() || self.grab.is_some();
            self.hover = if dragging || (self.hover.is_some() && bounds.contains(&position)) {
                let hit = self.hit(viewport::local(position, bounds));
                if dragging {
                    self.extend_pointer(hit.chunk);
                }
                Some(hit)
            } else {
                None
            };
        }
    }

    pub(super) fn begin_pan(&mut self, key: PanKey, fast: bool, win: &Window, cx: &Context<Self>) {
        self.pan_input(Input::Press(key, fast), win, cx);
    }

    pub(super) fn release_pan(&mut self, e: &KeyUpEvent, win: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = PanKey::parse(&e.keystroke.key)
            && self.navigation.held & key.0 != 0
        {
            self.pan_input(Input::Release(key), win, cx);
            cx.notify();
        }
    }

    pub(super) fn pan_modifiers(
        &mut self,
        e: &ModifiersChangedEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.navigation.held == 0 {
            return;
        }
        if e.control || e.alt || e.platform {
            self.navigation = KeyboardPan::default();
        } else if e.shift != self.navigation.fast {
            self.pan_input(Input::Shift(e.shift), win, cx);
            cx.notify();
        }
    }

    pub(super) fn pan_frame(&mut self, win: &Window, cx: &Context<Self>) {
        if self.navigation.last.is_some() {
            self.pan_input(Input::Frame, win, cx);
            if self.navigation.last.is_some() {
                win.request_animation_frame();
            }
        }
    }
}

#[cfg(test)]
#[path = "keyboard_pan_tests.rs"]
mod tests;
