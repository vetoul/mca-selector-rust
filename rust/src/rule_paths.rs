//! A file dropped on a path rule belongs to the draft. It must never reach
//! the root drop handler, which loads selections and opens worlds.
use super::*;
use mca_selector::world::dimension_id;
use std::path::Path;

#[cfg(test)]
#[path = "rule_paths_tests.rs"]
mod tests;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Selection,
    Players,
}

enum PathCheck {
    Cancelled,
    Invalid,
    Found(String),
}

impl Builder {
    pub(super) fn source_kind(&self) -> Option<Kind> {
        if self.picker.is_some() || self.query.is_some() {
            return None;
        }
        let Rule::Check(spec, ..) = self.node(&self.path) else {
            return None;
        };
        Kind::for_field(spec.name)
    }

    pub(in super::super) fn rule_path(&self) -> Option<&str> {
        Some(self.source_kind()?.parts(self.value()).0)
    }

    fn assign_path(&mut self, kind: Kind, mut path: String, active_dimension: &str) {
        if kind == Kind::Players {
            let dimension = kind
                .parts(self.value())
                .1
                .map(str::trim)
                .filter(|dim| !dim.is_empty())
                .unwrap_or(active_dimension);
            path.push(';');
            path.push_str(dimension);
        }
        self.finish_value();
        *self.value_mut() = path;
        self.finish_value();
        self.reveal_active();
    }
}

impl Kind {
    pub(super) fn for_field(name: &str) -> Option<Self> {
        match name {
            "Selection" => Some(Self::Selection),
            "PlayerLocation" | "PlayerSpawn" => Some(Self::Players),
            _ => None,
        }
    }

    pub(super) fn parts(self, value: &str) -> (&str, Option<&str>) {
        if self == Self::Players
            && let Some((path, dimension)) = value.rsplit_once(';')
        {
            return (path, Some(dimension));
        }
        (value, None)
    }

    pub(super) fn filename(self, value: &str) -> &str {
        Path::new(self.parts(value).0)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(value)
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Selection => "Drop a selection CSV here",
            Self::Players => "Drop a player folder here",
        }
    }

    pub(super) fn controls(self, draft: &Builder, cx: &mut Context<Studio>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                row()
                    .flex_wrap()
                    .child(command(cx, "Browse…", Edit::Browse, false))
                    .when(self == Self::Players, |r| {
                        r.child(command(
                            cx,
                            "@world",
                            Edit::CurrentWorld,
                            draft.value() == "@world",
                        ))
                    }),
            )
            .child(label(if draft.pending_path.is_some() {
                "Checking path…"
            } else {
                self.hint()
            }))
    }

    async fn browse(self) -> Option<PathBuf> {
        let dialog = rfd::AsyncFileDialog::new();
        let file = match self {
            Self::Selection => {
                dialog
                    .set_title(tr("CSV selection"))
                    .add_filter("MCA Selector CSV", &["csv"])
                    .pick_file()
                    .await?
            }
            Self::Players => dialog.set_title(tr("Choose folder")).pick_folder().await?,
        };
        Some(file.path().to_owned())
    }

    // Only check the path here. The scan reads the actual records when the
    // user runs the filter. Never turn an unrepresentable path into another
    // filename by inserting replacement characters.
    fn candidate(self, path: &Path) -> Option<String> {
        let text = path.to_str()?;
        let valid = match self {
            Self::Selection => {
                path.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
                    && path.is_file()
            }
            Self::Players => mca_selector::query::has_player_files(path).unwrap_or(false),
        };
        valid.then(|| text.to_owned())
    }

    async fn check(
        self,
        dropped: Option<ExternalPaths>,
        background: BackgroundExecutor,
    ) -> PathCheck {
        let paths = match dropped {
            Some(paths) => paths,
            None => {
                let Some(path) = self.browse().await else {
                    return PathCheck::Cancelled;
                };
                ExternalPaths([path].into_iter().collect())
            }
        };
        background
            .spawn(async move {
                paths
                    .paths()
                    .iter()
                    .find_map(|path| self.candidate(path))
                    .map_or(PathCheck::Invalid, PathCheck::Found)
            })
            .await
    }
}

impl Studio {
    pub(in super::super) fn choose_rule_path(
        &mut self,
        dropped: Option<ExternalPaths>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(builder) = self.builder.as_mut() else {
            return;
        };
        let Some(kind) = builder.source_kind() else {
            return;
        };
        if self.busy || (dropped.is_none() && builder.pending_path.is_some()) {
            return;
        }
        // Any edit, new request or closing the draft invalidates this result,
        // even if the next rule has the same field and text.
        let request = Rc::new(());
        let ticket = Rc::downgrade(&request);
        builder.revision = Rc::default();
        builder.pending_path = Some(request);
        cx.notify();
        let background = cx.background_executor().clone();
        cx.spawn_in(win, async move |this, cx| {
            let result = kind.check(dropped, background).await;
            let _ = this.update_in(cx, |studio, win, cx| {
                if ticket.upgrade().is_some() {
                    studio.finish_rule_path(kind, result, win);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn finish_rule_path(&mut self, kind: Kind, result: PathCheck, win: &mut Window) {
        let Some(draft) = self.builder.as_mut() else {
            return;
        };
        draft.pending_path = None;
        let Some(world) = &self.world else { return };
        if self.busy
            || self.sidebar != Sidebar::Main
            || self.tools_open
            || self.map.open
            || self.inspector.is_some()
            || self.png.is_some()
            || self.dimension_picker.is_some()
        {
            return;
        }
        match result {
            PathCheck::Found(path) => {
                let dimension = dimension_id(&world.dimensions[world.dimension].0);
                draft.assign_path(kind, path, dimension);
                self.editing = None;
                win.notify_text_input_changed(&self.focus);
            }
            PathCheck::Invalid => {
                self.status = tr(match kind {
                    Kind::Selection => kind.hint(),
                    Kind::Players => "Choose a folder with UUID-named .dat files",
                })
                .into();
                self.error = true;
                return;
            }
            PathCheck::Cancelled => {}
        }
        self.status = "Ready".into();
        self.error = false;
    }
}
