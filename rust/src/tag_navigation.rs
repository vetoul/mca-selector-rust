//! Navigation changes only the open container, viewport and input focus.
//! The NBT history and clipboard belong to the editor, not the cursor.
use super::*;

fn row_index(root: &Value, key: &str) -> Result<usize> {
    match root {
        Value::Compound(items) => Ok(items.keys().filter(|other| other.as_str() < key).count()),
        _ => Ok(key.parse()?),
    }
}

/// Look up a key in display order without allocating a list of matches.
/// A fresh search prefers the exact key. F3 cycles through substrings.
pub(super) fn find(root: &Value, needle: &str, after: Option<&str>) -> Result<usize> {
    let Value::Compound(items) = root else {
        anyhow::bail!("Open a compound first")
    };
    if after.is_none() && items.contains_key(needle) {
        return row_index(root, needle);
    }
    ensure!(!needle.is_empty(), "No matching tag");
    let folded = needle.to_lowercase();
    let found = items
        .keys()
        .map(String::as_str)
        .filter(|key| {
            if key.is_ascii() && folded.is_ascii() {
                key.as_bytes()
                    .windows(folded.len())
                    .any(|part| part.eq_ignore_ascii_case(folded.as_bytes()))
            } else {
                key.to_lowercase().contains(&folded)
            }
        })
        .min_by_key(|key| (after.is_some_and(|previous| *key <= previous), *key))
        .context("No matching tag")?;
    row_index(root, found)
}

impl Editor {
    pub(super) fn rows(&self, root: &Value) -> &[String] {
        self.view.names(root, self.count(root))
    }

    pub(super) fn parent(&mut self, input: &mut Inputs) -> Result<()> {
        let Some((key, path)) = self.path.split_last() else {
            return Ok(());
        };
        let parent = self.doc.get(self.layer, path)?;
        // A drop into the parent can change the ordering.
        let index = row_index(&parent, key)?;
        self.path.pop();
        self.reset();
        input.index.clear();
        self.apply(Tool::Row(index), input)
    }

    fn cursor(&self, key: &str) -> Option<usize> {
        let root = self.doc.get(self.layer, &self.path).ok()?;
        let last = self.count(&root).checked_sub(1)?;
        let first = self.view.first;
        let current = self.visible_selection(&root);
        Some(match key {
            "home" => 0,
            "end" => last,
            "up" => current.map_or((first + self.view.capacity - 1).min(last), |i| {
                i.saturating_sub(1)
            }),
            "down" => current.map_or(first, |i| (i + 1).min(last)),
            _ => return None,
        })
    }

    pub(in crate::desktop) fn key_action(&self, k: &Keystroke) -> Option<Action> {
        let ctrl = k.modifiers.control && !k.modifiers.alt;
        if let Some(draft) = &self.draft {
            return Some(match k.key.as_str() {
                "escape" => Action::Tag(Tool::Close),
                "enter" => Action::Tag(Tool::Create),
                "tab" => Action::Edit(self.creation_tab(None, k.modifiers.shift)?),
                key if !ctrl && !k.modifiers.alt => Action::Tag(Tool::Choose(draft.step(key)?)),
                _ => return None,
            });
        }
        if self.removing_root() {
            return (k.key == "escape").then_some(Action::Tag(Tool::Close));
        }
        if ctrl && k.key == "tab" {
            let layers = mca_selector::region::LAYERS;
            let current = layers.iter().position(|&name| name == self.layer)?;
            let step = if k.modifiers.shift {
                layers.len() - 1
            } else {
                1
            };
            return Some(Action::Tag(Tool::Layer(
                layers[(current + step) % layers.len()],
            )));
        }
        if !self.doc.has_root(self.layer)
            && k.key != "escape"
            && !(ctrl && matches!(k.key.as_str(), "z" | "y" | "s"))
        {
            return ((ctrl && k.key == "v") || k.key == "insert")
                .then_some(Action::Tag(Tool::PasteRoot));
        }
        let tool = match k.key.as_str() {
            "escape" => Tool::Close,
            "n" if ctrl && !k.modifiers.shift && self.can_create() => Tool::New,
            "a" if ctrl => {
                let root = self.doc.get(self.layer, &self.path).ok()?;
                if !array::numeric(&root) || self.count(&root) == 0 {
                    return None;
                }
                let active = self
                    .selected
                    .as_deref()
                    .and_then(|k| k.parse().ok())
                    .unwrap_or(self.view.first);
                Tool::Mark(active, Pick::All)
            }
            "c" if ctrl && self.root_selected() => Tool::CopyRoot,
            "x" if ctrl && self.root_selected() => Tool::AskCutRoot,
            "c" if ctrl => Tool::Copy,
            "x" if ctrl => Tool::Cut,
            "v" if ctrl => Tool::Paste,
            "insert" => Tool::Paste,
            "delete" => Tool::Remove,
            "pageup" => Tool::Page(-1),
            "pagedown" => Tool::Page(1),
            "z" if ctrl && k.modifiers.shift => Tool::Redo,
            "y" if ctrl => Tool::Redo,
            "z" if ctrl => Tool::Undo,
            "s" if ctrl => Tool::Save,
            "f" if ctrl => return Some(Action::Edit(Field::TagIndex)),
            "f3" if !ctrl
                && !k.modifiers.alt
                && self
                    .doc
                    .get(self.layer, &self.path)
                    .is_ok_and(|v| matches!(v.as_ref(), Value::Compound(_))) =>
            {
                Tool::FindNext
            }
            _ if k.modifiers.control || k.modifiers.alt => return None,
            "left" | "backspace" if !self.path.is_empty() => Tool::Parent,
            "enter" if self.can_set() => return Some(Action::Edit(Field::Value)),
            "right" | "enter" if self.selected.is_some() && !self.can_set() => Tool::Child,
            "f2" if self.selected.is_some()
                && self
                    .doc
                    .get(self.layer, &self.path)
                    .is_ok_and(|v| matches!(v.as_ref(), Value::Compound(_))) =>
            {
                return Some(Action::Edit(Field::Name));
            }
            key @ ("home" | "end" | "up" | "down") => {
                let index = self.cursor(key)?;
                if k.modifiers.shift {
                    Tool::Mark(index, Pick::Extend)
                } else {
                    Tool::Row(index)
                }
            }
            _ => return None,
        };
        Some(Action::Tag(tool))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mca_selector::fixture;

    #[test]
    fn find_prefers_exact_keys_then_cycles_in_display_order() {
        let root = Value::Compound(
            ["", "ACORN", "C", "Cap", "c", "Été", "田 🌿"]
                .into_iter()
                .map(|key| (key.to_owned(), Value::Int(0)))
                .collect(),
        );
        assert_eq!(find(&root, "", None).unwrap(), 0);
        assert_eq!(find(&root, "c", None).unwrap(), 4);
        assert_eq!(find(&root, "c", Some("c")).unwrap(), 1);
        assert_eq!(find(&root, "c", Some("ACORN")).unwrap(), 2);
        assert_eq!(find(&root, "c", Some("C")).unwrap(), 3);
        assert_eq!(find(&root, "été", None).unwrap(), 5);
        assert_eq!(find(&root, "🌿", None).unwrap(), 6);
        assert!(find(&root, "missing", None).is_err());
        assert!(find(&root, "", Some("C")).is_err());
    }

    #[gpui::test]
    fn navigation_follows_the_selected_key_and_ignores_text_carets(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test");
        fixture::generate(&path, 1, false).unwrap();
        let world = World::open(&path).unwrap();
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let mut doc = Document::open(&world, &selection).unwrap();
        let children = (0..23)
            .map(|n| format!("{{value:{n}}}"))
            .collect::<Vec<_>>()
            .join(",");
        // Keep the final key and an F3 target more than a screen apart.
        for i in 0..40 {
            doc.change("region", &[], Mutation::Insert(&format!("zzA{i}"), "1"))
                .unwrap();
        }
        for key in ["z1", "z2", "z3"] {
            doc.change("region", &[], Mutation::Insert(key, "1"))
                .unwrap();
        }
        doc.change(
            "region",
            &[],
            Mutation::Insert("zzList", &format!("[{children}]")),
        )
        .unwrap();
        let (view, cx) = cx.add_window_view(|win, cx| {
            let mut studio = Studio::empty(None, win, cx);
            studio.world = Some(Arc::new(world));
            studio.inspector = Some(Editor::new(doc));
            studio
        });
        let check = |v: &Studio, path: &[&str], key: &str| {
            let editor = v.inspector.as_ref().unwrap();
            assert!(!v.error, "{}", v.status);
            assert_eq!(editor.path, path);
            let start = editor.view.first;
            assert_eq!(editor.selected.as_deref(), Some(key));
            assert_eq!(v.tags.name, key);
            let root = editor.doc.get(editor.layer, &editor.path).unwrap();
            let index = row_index(&root, key).unwrap();
            assert!(editor.view.range(editor.count(&root)).contains(&index));
            assert_eq!(editor.rows(&root)[index - start], key);
        };
        cx.simulate_keystrokes("end");
        view.read_with(cx, |v, _| check(v, &[], "zzList"));
        cx.simulate_keystrokes("right ctrl-f");
        cx.simulate_input("22");
        cx.simulate_keystrokes("enter up");
        view.read_with(cx, |v, _| check(v, &["zzList"], "21"));
        cx.simulate_keystrokes("enter down enter left home");
        view.read_with(cx, |v, _| {
            check(v, &["zzList", "21"], "value");
            assert!(v.editing.is_some());
        });
        cx.simulate_input("4");
        view.read_with(cx, |v, _| assert_eq!(v.tags.value, "421"));
        cx.simulate_keystrokes("escape left");
        view.read_with(cx, |v, _| check(v, &["zzList"], "21"));
        cx.simulate_keystrokes("up up");
        view.read_with(cx, |v, _| check(v, &["zzList"], "19"));
        cx.simulate_keystrokes("down backspace");
        view.read_with(cx, |v, _| check(v, &[], "zzList"));
        view.read_with(cx, |v, _| assert!(v.tags.index.is_empty()));
        cx.simulate_keystrokes("f2");
        cx.simulate_input("AAA");
        cx.simulate_keystrokes("enter home");
        view.read_with(cx, |v, _| check(v, &[], "AAA"));
        cx.simulate_keystrokes("ctrl-z end");
        view.read_with(cx, |v, _| check(v, &[], "zzList"));
        cx.simulate_keystrokes("ctrl-y home down ctrl-c ctrl-v");
        view.read_with(cx, |v, _| {
            let state = v.inspector.as_ref().unwrap();
            check(v, &[], "DataVersion1");
            assert_eq!(state.history.cursor, 2);
        });
        cx.simulate_keystrokes("ctrl-f");
        cx.simulate_input("pos");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |v, _| check(v, &[], "xPos"));
        for key in ["yPos", "zPos", "xPos"] {
            cx.simulate_keystrokes("f3");
            view.read_with(cx, |v, _| check(v, &[], key));
        }
        cx.simulate_keystrokes("pagedown f3");
        view.read_with(cx, |v, _| check(v, &[], "xPos"));
        cx.simulate_keystrokes("ctrl-f");
        cx.simulate_input("missing");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |v, _| {
            let state = v.inspector.as_ref().unwrap();
            assert!(v.error);
            assert_eq!(v.status, "No matching tag");
            assert_eq!(state.selected.as_deref(), Some("xPos"));
            assert_eq!(state.history.cursor, 2);
        });
    }
}
