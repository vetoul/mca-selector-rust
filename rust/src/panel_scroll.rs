//! Draw after layout so the thumb reflects the current content, including
//! newly opened options. Use GPUI's own offset for wheel, drag and shortcuts.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Panel {
    Selection,
    Tools,
    View,
    Help,
    Settings,
}

impl Panel {
    fn id(self) -> &'static str {
        match self {
            Self::Selection => "sidebar",
            Self::Tools => "tools",
            Self::View => "view-settings",
            Self::Help => "help-panel",
            Self::Settings => "welcome-settings",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    panel: Panel,
    grab: f32,
}

#[derive(Clone, Copy)]
pub(super) struct Thumb {
    pub(super) top: f32,
    pub(super) height: f32,
    travel: f32,
    limit: f32,
}

impl Thumb {
    pub(super) fn new(view: f32, limit: f32, offset: f32) -> Option<Self> {
        if limit <= 0. || view <= 1. {
            return None;
        }
        let height = (view * view / (view + limit)).max(26.).min(view * 0.9);
        let travel = view - height;
        Some(Self {
            top: travel * (-offset / limit).clamp(0., 1.),
            height,
            travel,
            limit,
        })
    }

    fn read(handle: &ScrollHandle) -> Option<Self> {
        Self::new(
            handle.bounds().size.height.into(),
            handle.max_offset().y.into(),
            handle.offset().y.into(),
        )
    }

    pub(super) fn grab(self, y: f32) -> f32 {
        if (self.top..=self.top + self.height).contains(&y) {
            y - self.top
        } else {
            self.height / 2.
        }
    }

    pub(super) fn fraction(self, y: f32, grab: f32) -> f32 {
        ((y - grab) / self.travel).clamp(0., 1.)
    }

    fn offset(self, y: f32, grab: f32) -> f32 {
        -self.limit * self.fraction(y, grab)
    }
}

impl Studio {
    pub(super) fn panel_scroll(&self, panel: Panel) -> &ScrollHandle {
        &self.scroll[panel as usize]
    }

    // Layout knows where a newly expanded list starts, including any
    // wrapping above it. Reveal it just once so wheel input always wins.
    pub(super) fn reveal_list(&self, list: Div, panel: Panel, request: &Rc<Cell<bool>>) -> Div {
        if !request.get() {
            return list;
        }
        let scroll = self.panel_scroll(panel).clone();
        let request = request.clone();
        list.on_children_prepainted(move |rows, win, _| {
            let Some(first) = rows.first() else { return };
            let bounds = scroll.bounds();
            if bounds.size.height > px(0.) && request.replace(false) {
                let at = scroll.offset();
                let y = (at.y + bounds.top() - first.top() + px(4.))
                    .clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(point(at.x, y));
                win.on_next_frame(|win, _| win.refresh());
            }
        })
    }

    pub(super) fn titled_panel(
        &self,
        panel: Panel,
        title: &'static str,
        back: Action,
        content: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .w(px(panel_width()))
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .child(
                row()
                    .px_4()
                    .pt_3()
                    .justify_between()
                    .child(label(title))
                    .child(button(cx, "Back", back, false)),
            )
            .child(self.scroll_panel(panel, content, cx))
    }

    pub(super) fn scroll_panel(&self, panel: Panel, body: Div, cx: &mut Context<Self>) -> Div {
        let handle = self.panel_scroll(panel);
        let paint = handle.clone();
        let active = self.scroll_drag.is_some_and(|drag| drag.panel == panel);
        let rail = div()
            .absolute()
            .top_0()
            .right_0()
            .h_full()
            .w(px(13.))
            .id("panel-scrollbar")
            .when(handle.max_offset().y > px(0.), |track| {
                track.cursor_pointer().hover(|t| t.bg(rgba(0xffffff0c)))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    if this.map_button().is_some() {
                        return;
                    }
                    let handle = this.panel_scroll(panel);
                    if let Some(thumb) = Thumb::read(handle) {
                        let y = f32::from(e.position.y - handle.bounds().top());
                        let grab = thumb.grab(y);
                        handle.set_offset(point(px(0.), px(thumb.offset(y, grab))));
                        this.scroll_drag = Some(Drag { panel, grab });
                        cx.notify();
                    }
                }),
            )
            .on_scroll(cx.listener(move |this, e: &ScrollEvent, _, cx| {
                let handle = this.panel_scroll(panel);
                let y = handle.offset().y + e.delta.pixel_delta(px(24.)).y;
                handle.set_offset(point(px(0.), y.clamp(-handle.max_offset().y, px(0.))));
                cx.notify();
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        if let Some(thumb) = Thumb::read(&paint) {
                            let area = Bounds::new(
                                point(bounds.left() + px(4.), bounds.top() + px(thumb.top)),
                                size(px(5.), px(thumb.height)),
                            );
                            window.paint_quad(
                                fill(area, rgb(if active { ACCENT } else { 0x536477 }))
                                    .corner_radii(px(2.5)),
                            );
                        }
                    },
                )
                .size_full(),
            );
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id(panel.id())
                    .size_full()
                    .track_scroll(handle)
                    .overflow_y_scroll()
                    .child(body),
            )
            .child(rail)
    }

    // Keep dragging if the pointer strays outside the narrow track.
    pub(super) fn move_scrollbar(
        &mut self,
        e: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.scroll_drag else { return };
        let handle = self.panel_scroll(drag.panel);
        if e.pressed_button == Some(MouseButton::Left)
            && let Some(thumb) = Thumb::read(handle)
        {
            let y = f32::from(e.position.y - handle.bounds().top());
            handle.set_offset(point(px(0.), px(thumb.offset(y, drag.grab))));
        } else {
            self.scroll_drag = None;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thumb_tracks_current_page_and_never_jumps_when_grabbed() {
        assert!(Thumb::new(240., 0., 0.).is_none());
        assert!(Thumb::new(0., 100., 0.).is_none());
        for (view, limit) in [(480., 120.), (240., 3600.), (16., 100.), (351.5, 21.25)] {
            for fraction in [0., 0.1, 0.5, 1.] {
                let offset = -limit * fraction;
                let thumb = Thumb::new(view, limit, offset).unwrap();
                for y in [thumb.top, thumb.top + thumb.height * 0.9] {
                    let grab = thumb.grab(y);
                    assert!((thumb.offset(y, grab) - offset).abs() < 0.01);
                    assert_eq!(thumb.offset(-10., grab), 0.);
                    assert_eq!(thumb.offset(view + 10., grab), -limit);
                }
            }
        }
    }

    #[gpui::test]
    fn dragging_the_sidebar_keeps_the_map_and_summary_fixed(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("world");
        mca_selector::fixture::generate(&path, 1, false).unwrap();
        let world = Arc::new(World::open(&path).unwrap());
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut app = Studio::empty(None, window, cx);
            app.world = Some(world);
            app.pending.insert((app.epoch, Region(0, 0)));
            app.filter.options = true;
            app.selected = Arc::new({
                let mut seed = Selection::default();
                seed.set(0, 0, true);
                seed
            });
            app.count = 1;
            app
        });
        let scroll = view.read_with(cx, |app, _| app.panel_scroll(Panel::Selection).clone());
        let bounds = scroll.bounds();
        assert!(
            bounds.top() > px(200.),
            "summary must sit above scrolling controls"
        );
        let thumb = Thumb::read(&scroll).expect("options must overflow");
        let start = point(
            bounds.right() - px(6.),
            bounds.top() + px(thumb.height * 0.35),
        );
        let end = point(bounds.right() + px(48.), bounds.bottom() + px(4.));
        cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
        assert!(view.read_with(cx, |app, _| app.scroll_drag.is_some()));
        cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        assert_eq!(scroll.bounds(), bounds);
        assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        view.read_with(cx, |app, _| {
            assert!(app.scroll_drag.is_none());
            assert!(app.drag.is_none() && app.stroke.is_none());
            assert_eq!(app.count, 1);
            assert!(app.selected.contains(0, 0));
            assert!(app.undo.is_empty());
        });
        // A track click jumps directly to the requested end.
        cx.simulate_click(point(start.x, bounds.top() + px(2.)), Default::default());
        assert_eq!(scroll.offset().y, px(0.));
    }
}
