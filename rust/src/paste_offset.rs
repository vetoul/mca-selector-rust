//! Stage all three offsets before replacing a live placement. The existing
//! preview keeps ownership of any outstanding count until it reports back.
use super::*;
use std::ops::RangeInclusive;

#[cfg(all(test, windows))]
#[path = "paste_offset_native.rs"]
mod native;

const AXES: [&str; 3] = ["Chunk X", "Section Y", "Chunk Z"];

pub(super) struct Draft {
    pub(super) text: [String; 3],
    limits: [RangeInclusive<i32>; 3],
    #[cfg(all(test, windows))]
    buttons: Rc<Cell<[Bounds<Pixels>; 2]>>,
}

impl Draft {
    pub(super) fn value(&self, i: usize) -> Result<i32, &'static str> {
        let n = self.text[i].trim().parse().map_err(|_| "Invalid value")?;
        // At the original coordinates the importer also accepts terrain
        // saved outside vanilla's horizontal range.
        let stationary = i != 1 && n == 0 && self.text[2 - i].trim().parse::<i32>() == Ok(0);
        if stationary || self.limits[i].contains(&n) {
            Ok(n)
        } else if i == 1 {
            Err("Invalid value")
        } else {
            Err("Outside world limits")
        }
    }

    fn offsets(&self) -> Result<[i32; 3], usize> {
        let mut values = [0; 3];
        for (i, value) in values.iter_mut().enumerate() {
            *value = self.value(i).map_err(|_| i)?;
        }
        Ok(values)
    }
}

impl Studio {
    pub(super) fn open_offset(&mut self) {
        let (Some((x, z)), Some(source)) = (self.tools.offset, self.tools.clipboard.as_ref())
        else {
            return;
        };
        let [dx, dz] = source.offset_limits.clone();
        self.cancel_map_gesture();
        self.scroll_drag = None;
        self.offset_draft = Some(Box::new(Draft {
            text: [x, self.tools.vertical, z].map(|n| n.to_string()),
            limits: [dx, -255..=255, dz],
            #[cfg(all(test, windows))]
            buttons: Default::default(),
        }));
        self.edit(Field::Offset(0));
    }

    pub(super) fn finish_offset(&mut self, apply: bool) {
        let Some(draft) = &self.offset_draft else {
            return;
        };
        if apply && self.tools.offset.is_some() {
            match draft.offsets() {
                Ok([x, y, z]) => {
                    // Starting a new placement would clear links and lift an empty mask.
                    self.tools.offset = Some((x, z));
                    self.tools.vertical = y;
                }
                Err(i) => {
                    if self
                        .editing
                        .as_ref()
                        .is_none_or(|e| e.field != Field::Offset(i))
                    {
                        self.edit(Field::Offset(i));
                    }
                    return;
                }
            }
        }
        self.offset_draft = None;
        self.editing = None;
    }

    pub(super) fn offset_key(&mut self, k: &Keystroke, win: &mut Window, cx: &mut Context<Self>) {
        if self.editing.as_ref().is_some_and(Editing::composing) {
            return;
        }
        match k.key.as_str() {
            "escape" | "enter" if !k.modifiers.control && !k.modifiers.shift => {
                self.act(Action::CloseOffset(k.key == "enter"), win, cx);
            }
            "tab" if !k.modifiers.control => {
                let active = self.editing.as_ref().and_then(|e| match e.field {
                    Field::Offset(i) => Some(i),
                    _ => None,
                });
                let next = if k.modifiers.shift {
                    (active.unwrap_or(0) + 2) % 3
                } else {
                    (active.unwrap_or(2) + 1) % 3
                };
                self.edit(Field::Offset(next));
            }
            "escape" | "enter" => {}
            _ => return self.type_key(k, win, cx),
        }
        cx.stop_propagation();
    }

    pub(super) fn offset_dialog(
        &self,
        draft: &Draft,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = AXES
            .into_iter()
            .enumerate()
            .map(|(i, label)| {
                let value = draft.value(i);
                let detail = match value {
                    Ok(n) => format!("{:+} {}", i64::from(n) * 16, tr("blocks")),
                    Err(msg) if i == 1 => format!("{}  ·  −255 … 255", tr(msg)),
                    Err(msg) => tr(msg).to_owned(),
                };
                row()
                    .gap_3()
                    .child(
                        div().flex_1().min_w_0().child(tr(label)).child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(if value.is_ok() { MUTED } else { 0xff998c }))
                                .child(detail),
                        ),
                    )
                    .child(div().w(px(150.)).child(self.entry(cx, Field::Offset(i))))
            })
            .collect::<Vec<_>>();
        let buttons = row()
            .justify_end()
            .mt_1()
            .child(button(cx, "Cancel", Action::CloseOffset(false), false))
            .child(
                button(cx, "OK", Action::CloseOffset(true), draft.offsets().is_ok()).min_w(px(78.)),
            );
        #[cfg(all(test, windows))]
        let buttons = {
            let bounds = draft.buttons.clone();
            buttons.on_children_prepainted(move |items, _, _| {
                bounds.set([items[0], items[1]]);
            })
        };
        let card = dialog_card("offset-dialog")
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Edit offset")),
            )
            .children(rows)
            .child(buttons);
        dialog_layer("offset-overlay").child(card)
    }
}

#[cfg(test)]
#[test]
fn stationary_offsets_preserve_existing_out_of_bounds_positions() {
    let mut draft = Draft {
        text: ["0", "4", "0"].map(str::to_owned),
        limits: [-200..=-1, -255..=255, -25..=40],
        #[cfg(windows)]
        buttons: Default::default(),
    };
    assert_eq!(draft.offsets(), Ok([0, 4, 0]));
    draft.text[2] = "1".into();
    assert_eq!(draft.offsets(), Err(0));
    draft.text[0] = "-1".into();
    assert_eq!(draft.offsets(), Ok([-1, 4, 1]));
}

#[cfg(test)]
#[gpui::test]
fn exact_offsets_commit_together_and_keep_an_empty_destination_limit(
    cx: &mut gpui::TestAppContext,
) {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("world");
    mca_selector::fixture::generate(&folder, 1, false).unwrap();
    let world = Arc::new(World::open(&folder).unwrap());
    let mut source = Selection::default();
    source.set(0, 0, true);
    source.set(1, 0, true);
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.tools.clipboard = Some(jobs::Clipboard::copy(world.clone(), &source).unwrap());
        s.world = Some(world);
        s.pending.insert((s.epoch, Region(0, 0)));
        s.place_at((-3, 4));
        s.tools.vertical = 2;
        s.tools.overwrite = true;
        s.tools.structure_links = Some(LinkScope::Dimension);
        s.tools.sections = "-1:2".into();
        s.refresh_placement();
        assert!(s.can_import());
        s
    });
    view.update_in(cx, |s, win, cx| {
        s.act(Action::EditOffset, win, cx);
        assert_eq!(s.offset_draft.as_ref().unwrap().text, ["-3", "2", "4"]);
        assert!(!s.can_import());
        for action in [
            Action::Move(1, 0),
            Action::Original,
            Action::Vertical(1),
            Action::Job(Command::Paste),
            Action::CancelPaste,
            Action::Edit(Field::Sections),
        ] {
            s.act(action, win, cx);
        }
        assert!(!s.busy && s.writing.is_none());
    });
    // TestAppContext has a private clipboard. Neither Ctrl+V nor an OS text
    // replacement may silently concatenate separate spreadsheet cells.
    view.update(cx, |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("12\t34".into()))
    });
    cx.simulate_keystrokes("ctrl-v enter");
    view.read_with(cx, |s, _| {
        assert_eq!(s.offset_draft.as_ref().unwrap().text[0], "12 34");
        assert_eq!(s.tools.offset, Some((-3, 4)));
    });
    cx.simulate_keystrokes("ctrl-a");
    view.update_in(cx, |s, w, cx| {
        s.replace_text_in_range(None, "12\r\n34", w, cx)
    });
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |s, _| {
        assert_eq!(s.offset_draft.as_ref().unwrap().offsets(), Err(0));
        assert_eq!(s.tools.offset, Some((-3, 4)));
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("17");
    cx.simulate_keystrokes("shift-tab");
    cx.simulate_input("-32");
    cx.simulate_keystrokes("escape");
    view.update_in(cx, |s, win, cx| {
        assert!(s.can_import() && s.offset_draft.is_none() && s.editing.is_none());
        assert_eq!((s.tools.offset, s.tools.vertical), (Some((-3, 4)), 2));
        s.tools.limit = true;
        s.act(Action::EditOffset, win, cx);
    });
    // The second chunk must still fit even when it is outside the mask.
    for text in ["1874999", "-256", "2147483648"] {
        cx.simulate_input(text);
        cx.simulate_keystrokes("tab");
    }
    for (i, text) in ["+1874998\r\n", "-255", "-1875000"].into_iter().enumerate() {
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            assert!(
                s.editing
                    .as_ref()
                    .is_some_and(|e| e.field == Field::Offset(i))
            );
            assert_eq!((s.tools.offset, s.tools.vertical), (Some((-3, 4)), 2));
            assert!(!s.can_import());
        });
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(text);
    }
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(
            (s.tools.offset, s.tools.vertical),
            (Some((1_874_998, -1_875_000)), -255)
        );
        assert!(s.tools.limit && s.tools.overwrite && s.selected.is_empty());
        assert_eq!(s.tools.sections, "-1:2");
        assert_eq!(s.tools.structure_links, Some(LinkScope::Dimension));
        s.refresh_placement();
        assert!(!s.can_import() && s.placement_counts().unwrap().is_ok());
        s.act(Action::Edit(Field::Offset(1)), win, cx);
        assert!(s.editing.is_none());
        s.act(Action::LimitPaste, win, cx);
        s.refresh_placement();
        assert!(s.can_import());
        s.act(Action::Original, win, cx);
        assert_eq!((s.tools.offset, s.tools.vertical), (Some((0, 0)), 0));
        s.act(Action::EditOffset, win, cx);
        s.end_placement();
        s.act(Action::CloseOffset(true), win, cx);
        assert!(s.offset_draft.is_none() && s.tools.offset.is_none() && s.editing.is_none());
    });
}
