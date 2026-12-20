//! Map commands are only considered after text fields and the NBT editor
//! have handled their own shortcuts.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Scope {
    Dimension,
    Visible,
    Selected,
}
impl Scope {
    fn mask(self, studio: &Studio) -> Option<Arc<Selection>> {
        match self {
            Self::Dimension => Some(Arc::new(Selection {
                inverted: true,
                ..Selection::default()
            })),
            Self::Selected => (studio.count > 0).then(|| studio.selected.clone()),
            Self::Visible => {
                let world = studio.world.as_ref()?;
                let [left, top, right, bottom] = studio.camera.region_bounds();
                let mut visible = Selection::default();
                for x in left..=right {
                    for (&r, &mask) in world.regions.range(Region(x, top)..=Region(x, bottom)) {
                        visible.set_mask(r, mask);
                    }
                }
                (!visible.regions.is_empty()).then(|| Arc::new(visible))
            }
        }
    }
}

impl Studio {
    pub(super) fn clear_cache(&mut self, scope: Scope) {
        if self.busy {
            return;
        }
        let Some(world) = self.world.clone() else {
            return;
        };
        let Some(regions) = scope.mask(self) else {
            self.status = "No regions in this area".into();
            return;
        };
        self.cache_clear = CacheClear::Waiting(world, regions);
        self.busy = true;
        self.status = "Waiting for active renders…".into();
    }
    pub(super) fn focus_panel(&mut self, field: Field, win: &mut Window, cx: &mut Context<Self>) {
        if self.world.is_none() {
            return;
        }
        if field == Field::Query {
            self.builder = None;
        }
        self.tools_open = field == Field::Changes;
        self.map.open = field == Field::Low;
        if self.map.open {
            self.control(Control::Section(map_controls::Section::Overlay));
        }
        self.tools.offset = None;
        self.grab = None;
        if field == Field::Changes
            && let Some(draft) = &self.changes
        {
            if draft.editing_value() {
                self.edit(Field::ChangeValue);
            }
            return;
        }
        self.edit(field);
        let index = match field {
            Field::Query => 0,
            Field::Changes => 1,
            Field::Low => 2,
            _ => return,
        };
        let anchor = ScrollAnchor::for_handle(self.scroll[index].clone());
        self.jump_anchor = Some(anchor.clone());
        // The new panel needs one layout to record the anchor. GPUI applies
        // its offset on the following frame, which needs a redraw when idle.
        win.on_next_frame(move |win, cx| {
            anchor.scroll_to(win, cx);
            win.on_next_frame(|win, _| win.refresh());
        });
        cx.notify();
    }
}

pub(super) fn shortcut(key: &str, shift: bool, java: bool, mode: Combine) -> Option<Action> {
    Some(match (key, shift) {
        ("c", false) => Action::Copy,
        ("v", false) => Action::ClipboardPaste,
        ("e", true) => Action::Job(Command::Export),
        ("e", false) if java => Action::Job(Command::Save),
        ("e" | "b", false) => Action::Tag(Tool::Open),
        ("s", false) => Action::Job(Command::Save),
        ("i", true) => Action::Job(Command::Source),
        ("i", false) => Action::Job(Command::Load(mode)),
        ("g", false) => Action::Map(Control::Focus),
        ("p", false) => Action::Screenshot,
        ("t", false) => Action::ChunkGrid,
        ("r", false) => Action::RegionGrid,
        ("0", false) => Action::Map(Control::ResetZoom),
        ("z", false) if java => Action::Map(Control::Coordinates),
        ("y", false) if java => Action::Map(Control::Markers),
        ("z", false) => Action::Undo,
        ("y", false) | ("z", true) => Action::Redo,
        ("u", false) => Action::Invert,
        ("u", true) => Action::InvertRegions,
        ("l", false) => Action::Clear,
        ("d", false) => Action::Job(Command::Delete),
        ("m", false) => Action::Job(Command::Swap),
        ("k", true) => Action::ClearCache(Scope::Dimension),
        ("k", false) => Action::ClearCache(Scope::Visible),
        ("j", false) => Action::ClearCache(Scope::Selected),
        ("f", false) => Action::FocusPanel(Field::Query),
        ("n", false) => Action::FocusPanel(Field::Changes),
        ("h", false) => Action::FocusPanel(Field::Low),
        ("," | "comma", false) => Action::Map(Control::Panel),
        ("o", false) => Action::Job(Command::Open),
        ("o", true) => Action::History,
        ("a", false) => Action::All,
        ("=" | "+", _) => Action::Zoom(1.4),
        ("-", _) => Action::Zoom(1. / 1.4),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shifted_commands_cannot_be_shadowed_by_plain_bindings() {
        let command = |key, shift| shortcut(key, shift, false, Combine::Add);
        assert!(matches!(
            command("i", false),
            Some(Action::Job(Command::Load(Combine::Add)))
        ));
        assert!(matches!(
            command("i", true),
            Some(Action::Job(Command::Source))
        ));
        assert!(matches!(
            command("e", true),
            Some(Action::Job(Command::Export))
        ));
        assert!(matches!(
            command("k", false),
            Some(Action::ClearCache(Scope::Visible))
        ));
        assert!(matches!(
            command("k", true),
            Some(Action::ClearCache(Scope::Dimension))
        ));
        assert!(matches!(
            command("j", false),
            Some(Action::ClearCache(Scope::Selected))
        ));
        assert!(command("d", true).is_none());
    }
    #[test]
    fn java_bindings_are_opt_in() {
        let command = |key, java| shortcut(key, false, java, Combine::Replace);
        assert!(matches!(
            command("e", true),
            Some(Action::Job(Command::Save))
        ));
        assert!(matches!(command("e", false), Some(Action::Tag(Tool::Open))));
        assert!(matches!(
            command("z", true),
            Some(Action::Map(Control::Coordinates))
        ));
        assert!(matches!(command("z", false), Some(Action::Undo)));
        assert!(matches!(
            command("y", true),
            Some(Action::Map(Control::Markers))
        ));
        assert!(matches!(command("y", false), Some(Action::Redo)));
    }
}
