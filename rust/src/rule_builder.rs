//! Session-local rule editor. The query remains untouched until Use filter
//! or Run filter is pressed. Values are always data, never query fragments.
use super::*;
use mca_selector::query::syntax::{FIELDS, Op, Rule};

use status_picker::{Choice, Target};

#[path = "rule_history.rs"]
mod history;
#[path = "rule_moves.rs"]
mod moves;
#[path = "rule_paths.rs"]
mod paths;
#[path = "rule_query.rs"]
mod query;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pick {
    Replace,
    Stage,
    Name,
    AddName,
    And,
    Or,
}

#[derive(Clone, Copy)]
pub(super) enum Edit {
    Open,
    Query,
    Update,
    Cancel,
    Use,
    Run,
    Undo,
    Redo,
    Select(usize),
    Move(moves::Move),
    Pick(Pick),
    Back,
    Field(usize),
    Browse,
    CurrentWorld,
    Status(Choice),
    Name(field_search::Target, &'static str),
    Compare(Op),
    Negate,
    Switch,
    Remove,
}

#[derive(Clone, Copy, PartialEq)]
enum Branch {
    First,
    Second,
}

pub(super) struct Builder {
    root: Rule,
    pub(super) query: Option<String>,
    #[cfg(test)]
    query_buttons: Rc<Cell<[Bounds<Pixels>; 2]>>,
    path: Vec<Branch>,
    picker: Option<Pick>,
    pending_path: Option<Rc<()>>,
    revision: Rc<moves::Revision>,
    scroll: UniformListScrollHandle,
    history: history::History,
}

// Move a subtree without cloning its child expressions or values.
fn take_node(node: &mut Rule) -> Rule {
    std::mem::replace(node, Rule::Check(&FIELDS[0], Op::Eq, String::new()))
}

fn at_mut<'a>(mut node: &'a mut Rule, path: &[Branch]) -> &'a mut Rule {
    for side in path {
        node = match (node, side) {
            (Rule::And(first, _) | Rule::Or(first, _) | Rule::Not(first), Branch::First) => first,
            (Rule::And(_, second) | Rule::Or(_, second), Branch::Second) => second,
            _ => unreachable!("path must come from the current rule tree"),
        }
    }
    node
}

fn flatten<'a>(node: &'a Rule, path: &mut Vec<Branch>, rows: &mut Vec<(Vec<Branch>, &'a Rule)>) {
    rows.push((path.clone(), node));
    if let Rule::And(left, _) | Rule::Or(left, _) | Rule::Not(left) = node {
        path.push(Branch::First);
        flatten(left, path, rows);
        path.pop();
    }
    if let Rule::And(_, right) | Rule::Or(_, right) = node {
        path.push(Branch::Second);
        flatten(right, path, rows);
        path.pop();
    }
}

impl Builder {
    fn open(query: &str) -> anyhow::Result<Self> {
        let root = if query.trim().is_empty() {
            Rule::new(&FIELDS[0])
        } else {
            Rule::parse(query)?
        };
        Ok(Self {
            root,
            query: None,
            #[cfg(test)]
            query_buttons: Default::default(),
            path: Vec::new(),
            picker: None,
            pending_path: None,
            revision: Rc::default(),
            scroll: UniformListScrollHandle::new(),
            history: history::History::default(),
        })
    }
    fn rows(&self) -> Vec<(Vec<Branch>, &Rule)> {
        let mut rows = Vec::new();
        flatten(&self.root, &mut Vec::new(), &mut rows);
        rows
    }

    fn node(&self, path: &[Branch]) -> &Rule {
        let mut node = &self.root;
        for branch in path {
            node = match (node, branch) {
                (Rule::And(a, _) | Rule::Or(a, _) | Rule::Not(a), Branch::First) => a,
                (Rule::And(_, b) | Rule::Or(_, b), Branch::Second) => b,
                _ => unreachable!("path must come from the current rule tree"),
            };
        }
        node
    }

    pub(super) fn replacing(&self) -> Option<&'static str> {
        match (self.picker, self.node(&self.path)) {
            (Some(Pick::Replace), Rule::Check(field, ..)) => Some(field.name),
            _ => None,
        }
    }

    pub(super) fn shows_value(&self) -> bool {
        self.query.is_none()
            && self.picker.is_none()
            && matches!(self.node(&self.path), Rule::Check(..))
    }

    pub(super) fn value(&self) -> &String {
        let Rule::Check(_, _, value) = self.node(&self.path) else {
            unreachable!("only conditions have a text input")
        };
        value
    }
    pub(super) fn value_mut(&mut self) -> &mut String {
        self.begin_value();
        self.editing_value();
        self.pending_path = None;
        let Rule::Check(_, _, value) = at_mut(&mut self.root, &self.path) else {
            unreachable!("only conditions have a text input")
        };
        value
    }

    fn status_value(&self) -> Option<&str> {
        match self.node(&self.path) {
            Rule::Check(field, Op::Eq | Op::Ne, value) if field.name == "Status" => {
                Some(value.trim())
            }
            _ => None,
        }
    }

    fn name_target(&self) -> Option<field_search::Target> {
        match self.node(&self.path) {
            Rule::Check(field, ..) => field_search::Target::names(field.name),
            _ => None,
        }
    }

    pub(super) fn picked_name(&self) -> Option<&str> {
        if self.picker == Some(Pick::Name) && self.name_target().is_some() {
            self.value().rsplit(',').next()
        } else {
            None
        }
    }

    pub(super) fn escape(&self) -> Edit {
        if self.picker.is_some() || self.query.is_some() {
            Edit::Back
        } else {
            Edit::Cancel
        }
    }
    fn edit(&mut self, command: Edit) -> anyhow::Result<()> {
        use anyhow::{Context as _, ensure};
        self.finish_value();
        let previous = self.before_edit(command);
        self.revision = Rc::default();
        self.pending_path = None;
        match command {
            Edit::Undo | Edit::Redo if self.picker.is_none() => {
                self.restore(matches!(command, Edit::Redo));
            }
            Edit::Move(action) => self.move_rule(action)?,
            Edit::CurrentWorld if self.source_kind() == Some(paths::Kind::Players) => {
                *self.value_mut() = "@world".into();
            }
            Edit::Select(index) => {
                let path = self
                    .rows()
                    .get(index)
                    .context("Unknown condition")?
                    .0
                    .clone();
                self.path = path;
            }
            Edit::Pick(pick) => {
                if matches!(pick, Pick::Name | Pick::AddName) && self.name_target().is_none() {
                    return Ok(());
                }
                ensure!(
                    pick != Pick::Stage || self.status_value().is_some(),
                    "Choose a status comparison"
                );
                self.picker = Some(pick);
            }
            Edit::Status(choice) => {
                ensure!(
                    !matches!(choice, Choice::Stage(_)) || self.picker == Some(Pick::Stage),
                    "Choose status"
                );
                let current = self.status_value().context("Choose a status comparison")?;
                *self.value_mut() = choice.apply(current)?;
                self.picker = None;
            }
            Edit::Name(target, name)
                if matches!(self.picker, Some(Pick::Name | Pick::AddName))
                    && self.name_target() == Some(target) =>
            {
                let append = self.picker == Some(Pick::AddName);
                target.replace(self.value_mut(), name, append);
                self.picker = None;
            }
            Edit::Back => self.picker = None,
            Edit::Field(index) => {
                let field = FIELDS.get(index).context("Unknown field")?;
                let pick = self.picker.context("Choose an operation first")?;
                ensure!(
                    matches!(pick, Pick::And | Pick::Or | Pick::Replace),
                    "Select a field"
                );
                if pick != Pick::Replace {
                    ensure!(
                        self.path.len() < 125 && self.rows().len() < 254,
                        "{}",
                        tr("Shorten the filter or split it into steps.")
                    );
                }
                let node = at_mut(&mut self.root, &self.path);
                if pick == Pick::Replace {
                    if !matches!(node, Rule::Check(old, ..) if *old == field) {
                        *node = Rule::new(field);
                    }
                } else {
                    let right = Box::new(Rule::new(field));
                    let left = Box::new(take_node(node));
                    *node = if pick == Pick::And {
                        Rule::And(left, right)
                    } else {
                        Rule::Or(left, right)
                    };
                    self.path.push(Branch::Second);
                }
                self.picker = None;
            }
            Edit::Compare(next) => {
                if let Rule::Check(field, op, _) = at_mut(&mut self.root, &self.path) {
                    ensure!(field.operators.contains(&next), "Invalid comparison");
                    *op = next;
                }
            }
            Edit::Switch => {
                let node = at_mut(&mut self.root, &self.path);
                *node = match take_node(node) {
                    Rule::And(a, b) => Rule::Or(a, b),
                    Rule::Or(a, b) => Rule::And(a, b),
                    other => other,
                };
            }
            Edit::Negate => {
                let full = self.rows().len() >= 255 || self.path.len() >= 126;
                let node = at_mut(&mut self.root, &self.path);
                ensure!(
                    !full || matches!(node, Rule::Not(_)),
                    "{}",
                    tr("Shorten the filter or split it into steps.")
                );
                *node = match take_node(node) {
                    Rule::Not(inner) => *inner,
                    other => Rule::Not(Box::new(other)),
                };
            }
            Edit::Remove => {
                if self
                    .path
                    .split_last()
                    .is_some_and(|(_, parent)| matches!(self.node(parent), Rule::Not(_)))
                {
                    return Ok(());
                }
                if let Some(side) = self.path.pop() {
                    let parent = at_mut(&mut self.root, &self.path);
                    *parent = match take_node(parent) {
                        Rule::And(a, b) | Rule::Or(a, b) => match side {
                            Branch::First => *b,
                            Branch::Second => *a,
                        },
                        other => other,
                    };
                }
            }
            _ => {}
        }
        self.finish_value();
        if let Some(step) = previous {
            self.remember(step);
        }
        if self.picker.is_none() {
            self.reveal_active();
        }
        Ok(())
    }
}
impl Studio {
    pub(super) fn rule_key(&self, k: &Keystroke) -> Option<Action> {
        let draft = self.builder.as_ref()?;
        if self.sidebar != Sidebar::Main
            || self.map.open
            || self.tools_open
            || self.world.is_none()
            || self.dimension_picker.is_some()
            || self.png.is_some()
            || draft.picker.is_some()
            || k.modifiers.alt
            || k.modifiers.platform
        {
            return None;
        }
        match (k.key.as_str(), k.modifiers.control, k.modifiers.shift) {
            ("enter", false, false) | ("z" | "y", true, _) if draft.query.is_some() => {
                Some(Action::Rules(Edit::Query))
            }
            _ if draft.query.is_some() => None,
            ("z", true, false) => Some(Action::Rules(Edit::Undo)),
            ("y", true, false) | ("z", true, true) => Some(Action::Rules(Edit::Redo)),
            ("enter", false, false) if matches!(draft.node(&draft.path), Rule::Check(..)) => {
                Some(Action::Edit(Field::RuleValue))
            }
            (key, true, false) => draft.navigation(key).map(Action::Rules),
            _ => None,
        }
    }

    pub(super) fn rules(&mut self, edit: Edit) {
        match self.edit_rules(edit) {
            Ok(()) => {
                if !self.busy {
                    self.status = "Ready".into();
                    self.error = false;
                }
            }
            Err(error) => {
                self.status = error_details::job_error(&error);
                self.error = true;
                if matches!(edit, Edit::Update) && self.editing.is_none() {
                    self.edit(Field::RuleQuery);
                }
            }
        }
    }

    fn edit_rules(&mut self, edit: Edit) -> anyhow::Result<()> {
        // Keep buttons from an older frame from applying the previous tree
        // while its replacement is still being typed.
        if let Some(builder) = &mut self.builder
            && builder.query.is_some()
        {
            match edit {
                Edit::Query => self.edit(Field::RuleQuery),
                Edit::Back | Edit::Update => {
                    builder.finish_query(matches!(edit, Edit::Update))?;
                    self.editing = None;
                }
                _ => {}
            }
            return Ok(());
        }
        if matches!(edit, Edit::Open) {
            self.builder = Some(Builder::open(&self.filter.query)?);
            return Ok(());
        }
        let Some(builder) = &mut self.builder else {
            return Ok(());
        };
        match edit {
            Edit::Query => {
                builder.begin_query()?;
                self.edit(Field::RuleQuery);
            }
            Edit::Update => {}
            Edit::Cancel => self.builder = None,
            Edit::Use | Edit::Run => {
                anyhow::ensure!(builder.pending_path.is_none(), "{}", tr("Checking path…"));
                if matches!(edit, Edit::Run) && self.busy {
                    anyhow::bail!("A job is already running");
                }
                self.filter.query = builder.root.source()?;
                self.builder = None;
                if matches!(edit, Edit::Run) {
                    self.run_filter(filter_panel::Purpose::Select);
                }
            }
            _ => {
                builder.edit(edit)?;
                match builder.picker {
                    Some(Pick::And | Pick::Or | Pick::Replace) => {
                        self.find_field(field_search::Target::Filter)
                    }
                    Some(Pick::Name | Pick::AddName) => {
                        if let Some(target) = builder.name_target() {
                            self.find_field(target);
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

fn name_comparison_hint(op: Op) -> &'static str {
    tr(match op {
        Op::All => "All listed names are present.",
        Op::None => "At least one listed name is missing.",
        Op::Any => "At least one listed name is present.",
        Op::Disjoint => "None of the listed names are present.",
        Op::Eq => "The names match the list exactly.",
        Op::Ne => "The names differ from the list.",
        _ => op.label(),
    })
}

fn comparison_buttons(operators: &[Op], selected: Op, cx: &mut Context<Studio>) -> Div {
    // Keep each name comparison beside its inverse at both panel widths.
    let name_list = operators.contains(&Op::Disjoint);
    let buttons = if name_list {
        div().grid().grid_cols(2)
    } else {
        row().flex_wrap()
    };
    buttons.gap_1().children(operators.iter().map(|&option| {
        let active = selected == option;
        div()
            .id(("rule-op", option as usize))
            .when(name_list, |button| {
                button.aria_label(name_comparison_hint(option))
            })
            .flex()
            .flex_1()
            .min_w(px(if option.label().len() <= 2 { 32. } else { 82. }))
            .justify_center()
            .items_center()
            .h(px(32.))
            .rounded_md()
            .bg(rgb(if active { ACCENT } else { 0x273443 }))
            .text_color(rgb(if active { BASE } else { FG }))
            .text_size(px(13.))
            .hover(move |d| d.bg(rgb(if active { 0x93f2da } else { 0x35475b })))
            .cursor_pointer()
            .child(option.label())
            .on_click(cx.listener(move |studio, _, win, cx| {
                studio.act(Action::Rules(Edit::Compare(option)), win, cx)
            }))
    }))
}

fn command(
    cx: &mut Context<Studio>,
    name: &'static str,
    edit: Edit,
    active: bool,
) -> impl IntoElement + use<> {
    button(cx, name, Action::Rules(edit), active)
}

impl Builder {
    fn editor(&self, studio: &Studio, cx: &mut Context<Studio>) -> Div {
        let selected = self.node(&self.path);
        let typing = studio
            .editing
            .as_ref()
            .is_some_and(|e| e.field == Field::RuleValue);
        let mut controls = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                row()
                    .flex_wrap()
                    .gap_1()
                    .child(label("CHUNK FILTER"))
                    .child(div().flex_1())
                    .child(self.history_buttons(cx))
                    .child(command(cx, "Cancel", Edit::Cancel, false)),
            )
            .child(self.tree(typing, cx))
            .child(self.query_preview(typing, cx));
        #[cfg(test)]
        {
            let bounds = self.query_buttons.clone();
            controls = controls.on_children_prepainted(move |items, _, _| {
                if let &[_, _, preview, ..] = items.as_slice() {
                    bounds.set([preview, Bounds::default()]);
                }
            });
        }
        match selected {
            Rule::Check(field, op, value) => {
                let source = self.source_kind();
                let dimension = source.and_then(|kind| kind.parts(value).1);
                controls = controls
                    .child(
                        row()
                            .flex_wrap()
                            .child(label("Field"))
                            .child(div().flex_1())
                            .child(command(cx, field.name, Edit::Pick(Pick::Replace), false)),
                    )
                    .child(comparison_buttons(field.operators, *op, cx))
                    .when(field.operators.contains(&Op::Disjoint), |controls| {
                        controls.child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(MUTED))
                                .child(name_comparison_hint(*op)),
                        )
                    })
                    .child(
                        row()
                            .flex_wrap()
                            .child(label("VALUE"))
                            .when_some(dimension, |d, id| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_right()
                                        .text_size(px(12.))
                                        .text_color(rgb(ACCENT))
                                        .truncate()
                                        .text_ellipsis_middle()
                                        .child(id.chars().take(128).collect::<String>()),
                                )
                            })
                            .when(field.name == "Rectangle", |d| {
                                d.child(div().flex_1()).child(label("X1;Z1;X2;Z2"))
                            })
                            .when_some(field_search::Target::names(field.name), |d, target| {
                                let buttons = row()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(command(
                                        cx,
                                        if value.contains(',') {
                                            "Replace last"
                                        } else {
                                            target.heading()
                                        },
                                        Edit::Pick(Pick::Name),
                                        false,
                                    ))
                                    .when(
                                        !value.trim().is_empty()
                                            && !value.trim_end().ends_with(','),
                                        |d| {
                                            d.child(command(
                                                cx,
                                                if field.name == "Biome" {
                                                    "Add biome"
                                                } else {
                                                    "Add"
                                                },
                                                Edit::Pick(Pick::AddName),
                                                false,
                                            ))
                                        },
                                    );
                                d.child(div().flex_1()).child(buttons)
                            })
                            .when(self.status_value().is_some(), |d| {
                                d.child(div().flex_1()).child(command(
                                    cx,
                                    "Choose status",
                                    Edit::Pick(Pick::Stage),
                                    false,
                                ))
                            }),
                    )
                    .child(studio.entry(cx, Field::RuleValue));
                if let Some(kind) = source {
                    controls = controls.child(kind.controls(self, cx));
                }
                if let Some(value) = self.status_value() {
                    controls = controls.child(Target::Filter.controls(value, cx));
                }
            }
            Rule::And(..) | Rule::Or(..) => {
                let and = matches!(selected, Rule::And(..));
                controls = controls.child(command(
                    cx,
                    if and { "AND → OR" } else { "OR → AND" },
                    Edit::Switch,
                    false,
                ));
            }
            Rule::Not(..) => {}
        }
        controls
            .child(
                row()
                    .gap_1()
                    .flex_wrap()
                    .child(command(cx, "+ AND", Edit::Pick(Pick::And), false))
                    .child(command(cx, "+ OR", Edit::Pick(Pick::Or), false))
                    .child(command(
                        cx,
                        "NOT",
                        Edit::Negate,
                        matches!(selected, Rule::Not(..)),
                    )),
            )
            .when(
                self.path
                    .split_last()
                    .is_some_and(|(_, parent)| !matches!(self.node(parent), Rule::Not(_))),
                |d| d.child(command(cx, "Remove rule", Edit::Remove, false)),
            )
            .child(div().h(px(1.)).bg(rgb(EDGE)).my_1())
            .child(
                row()
                    .flex_wrap()
                    .child(command(cx, "Use filter", Edit::Use, false))
                    .child(command(cx, "Run filter", Edit::Run, true)),
            )
    }

    pub(super) fn panel(&self, studio: &Studio, cx: &mut Context<Studio>) -> AnyElement {
        let (id, panel) = match (&self.query, self.picker) {
            (Some(_), _) => ("rule-query-panel", self.query_editor(studio, cx)),
            (_, Some(Pick::Stage)) => (
                "rule-stages",
                Target::Filter.stages(self.status_value().unwrap_or_default(), cx),
            ),
            (_, Some(pick)) => {
                let target = match pick {
                    Pick::Name | Pick::AddName => self.name_target(),
                    _ => None,
                }
                .unwrap_or(field_search::Target::Filter);
                return studio
                    .field_picker(target, Action::Rules(Edit::Back), cx)
                    .into_any_element();
            }
            (_, None) => ("rule-panel", self.editor(studio, cx)),
        };
        div()
            .id(id)
            .overflow_y_scroll()
            .h_full()
            .w(px(panel_width()))
            .flex_none()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .when(self.query.is_some(), |panel| {
                panel.on_drop(|_: &ExternalPaths, _, cx| cx.stop_propagation())
            })
            .when(self.source_kind().is_some() && !studio.busy, |panel| {
                panel
                    .drag_over::<ExternalPaths>(|style, _, _, _| {
                        style.bg(rgb(0x1e4648)).border_color(rgb(ACCENT))
                    })
                    .on_drop(cx.listener(|studio, files: &ExternalPaths, win, cx| {
                        studio.choose_rule_path(Some(files.clone()), win, cx)
                    }))
            })
            .p_4()
            .child(panel)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use mca_selector::{fixture, query::Query, world::World};

    pub(super) const QUERY: &str = "xPos = 0 AND (zPos = 1 OR yPos = 2)";

    pub(super) fn setup<'a>(
        query: &str,
        cx: &'a mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<Studio>, &'a mut VisualTestContext) {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("region")).unwrap();
        let world = Arc::new(World::open(tmp.path()).unwrap());
        let (view, cx) = cx.add_window_view(|win, cx| {
            let mut studio = Studio::empty(None, win, cx);
            studio.accept_index(world);
            studio.filter.query = query.into();
            studio
        });
        view.update_in(cx, |s, win, cx| s.act(Action::Rules(Edit::Open), win, cx));
        cx.run_until_parked();
        (tmp, view, cx)
    }

    fn field(name: &str) -> Edit {
        Edit::Field(FIELDS.iter().position(|spec| spec.name == name).unwrap())
    }

    #[gpui::test]
    fn rejected_rule_actions_keep_the_draft_in_every_language(cx: &mut TestAppContext) {
        use crate::language::LANGUAGES;

        let query = "xPos = 0 AND !(zPos = 1 OR yPos = 2)";
        let (_temp, view, cx) = setup(query, cx);
        view.update(cx, |s, _| {
            s.rules(Edit::Select(1));
            s.rules(Edit::Compare(Op::Ge));
            let draft = s.builder.as_ref().unwrap().root.clone();
            for (i, lang) in LANGUAGES.iter().enumerate() {
                ui_language::set(i);
                for (edit, key) in [
                    (Edit::Select(99), "Unknown condition"),
                    (Edit::Pick(Pick::Stage), "Choose a status comparison"),
                    (Edit::Compare(Op::All), "Invalid comparison"),
                    (Edit::Field(FIELDS.len()), "Unknown field"),
                    (field("xPos"), "Choose an operation first"),
                    (Edit::Run, "A job is already running"),
                ] {
                    s.busy = matches!(edit, Edit::Run);
                    s.rules(edit);
                    assert!(s.error, "{}", lang.code);
                    assert_eq!(s.status, key);
                    assert_eq!(tr(&s.status) == key, i == 0, "{} {key}", lang.code);
                    if matches!(edit, Edit::Pick(Pick::Stage)) && i != 0 {
                        assert!(tr(&s.status).contains("Status"));
                    }
                    assert_eq!(s.builder.as_ref().unwrap().root, draft);
                    assert_eq!(s.filter.query, query);
                }
            }
            s.busy = false;
            ui_language::set(0);
            s.rules(Edit::Use);
            assert!(!s.error && s.builder.is_none());
            assert_eq!(s.filter.query, draft.source().unwrap());
        });
    }

    #[test]
    fn nested_groups_match_text_queries_and_remove_one_branch() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("test");
        fixture::generate(&path, 2, false)?;
        let world = World::open(&path)?;
        let mut builder = Builder::open("xPos = 0")?;
        builder.edit(Edit::Pick(Pick::Or))?;
        builder.edit(field("zPos"))?;
        builder.edit(Edit::Select(0))?;
        builder.edit(Edit::Pick(Pick::And))?;
        builder.edit(field("xPos"))?;
        builder.edit(Edit::Compare(Op::Ge))?;
        assert_eq!(
            builder.root.source()?,
            "(xPos = 0 OR zPos = 0) AND xPos >= 0"
        );
        builder.edit(Edit::Select(1))?;
        builder.edit(Edit::Negate)?;
        let text = builder.root.source()?;
        assert_eq!(
            Query::parse(&text)?.run(&world, None)?,
            Query::parse("xPos > 0 AND zPos != 0")?.run(&world, None)?
        );
        builder.edit(Edit::Negate)?;
        builder.edit(Edit::Switch)?;
        builder.edit(Edit::Select(2))?;
        builder.edit(Edit::Remove)?;
        assert_eq!(builder.root.source()?, "zPos = 0 AND xPos >= 0");
        builder.edit(Edit::Select(2))?;
        builder.edit(Edit::Remove)?;
        assert_eq!(builder.root.source()?, "zPos = 0");
        Ok(())
    }

    #[test]
    fn status_picker_preserves_exact_names_and_never_edits_other_rules() -> Result<()> {
        use mca_selector::query::syntax::STATUS_NAMES;
        let mut editor = Builder::open("xPos = 2")?;
        assert!(editor.edit(Edit::Pick(Pick::Stage)).is_err());
        editor.edit(Edit::Pick(Pick::And))?;
        editor.edit(field("Status"))?;
        assert!(matches!(editor.root, Rule::And(..)));
        assert_eq!(editor.root.source()?, r#"xPos = 2 AND Status = "full""#);
        editor.edit(Edit::Compare(Op::Ne))?;
        editor.edit(Edit::Pick(Pick::Stage))?;
        // Ignore a field choice that arrived after switching to the status picker.
        let old_field = editor.edit(field("xPos")).unwrap_err();
        assert_eq!(old_field.to_string(), "Select a field");
        assert!(editor.picker == Some(Pick::Stage));
        editor.edit(Edit::Back)?;
        editor.edit(Edit::Status(Choice::Exact))?;
        editor.edit(Edit::Status(Choice::Namespace))?;
        assert_eq!(editor.value(), "'minecraft:full'");
        editor.edit(Edit::Status(Choice::Namespace))?;
        assert_eq!(editor.value(), "'full'");
        editor.edit(Edit::Status(Choice::Namespace))?;
        for (index, name) in STATUS_NAMES.iter().enumerate() {
            editor.edit(Edit::Pick(Pick::Stage))?;
            editor.edit(Edit::Status(Choice::Stage(index)))?;
            assert_eq!(editor.value(), &format!("'minecraft:{name}'"));
            let query = editor.root.source()?;
            assert_eq!(
                query,
                format!(r#"xPos = 2 AND Status != "'minecraft:{name}'""#)
            );
            Query::parse(&query)?;
        }
        editor.edit(Edit::Status(Choice::Exact))?;
        assert!(!editor.value().contains('\''));
        *editor.value_mut() = "mod:phase".into();
        editor.edit(Edit::Status(Choice::Exact))?;
        assert!(editor.edit(Edit::Status(Choice::Namespace)).is_err());
        editor.edit(Edit::Pick(Pick::Stage))?;
        assert!(
            editor
                .edit(Edit::Status(Choice::Stage(usize::MAX)))
                .is_err()
        );
        editor.edit(editor.escape())?;
        assert_eq!(editor.value(), "'mod:phase'");
        let mut saved = Builder::open(r#"Status contains "full,empty""#)?;
        assert!(saved.edit(Edit::Status(Choice::Exact)).is_err());
        assert_eq!(saved.root.source()?, r#"Status contains "full,empty""#);
        Ok(())
    }

    #[test]
    fn each_name_comparison_has_distinct_localized_guidance() {
        let palette = FIELDS.iter().find(|field| field.name == "Palette").unwrap();
        let original = ui_language::current();
        ui_language::set(0);
        let english: Vec<_> = palette
            .operators
            .iter()
            .copied()
            .map(name_comparison_hint)
            .collect();
        for (index, language) in crate::language::LANGUAGES.iter().enumerate() {
            ui_language::set(index);
            let mut hints = std::collections::HashSet::new();
            for (&op, &source) in palette.operators.iter().zip(&english) {
                let hint = name_comparison_hint(op);
                assert_ne!(hint, op.label());
                assert!(hints.insert(hint), "{} {hint}", language.code);
                if index != 0 {
                    assert_ne!(hint, source, "{}", language.code);
                }
            }
        }
        ui_language::set(original);
    }

    #[test]
    fn disjoint_rule_keeps_its_operator_and_values_when_reopened() -> Result<()> {
        let mut builder = Builder::open(r#"Palette intersects "stone,dirt""#)?;
        builder.edit(Edit::Compare(Op::Disjoint))?;
        let text = builder.root.source()?;
        assert_eq!(text, r#"Palette !intersects "stone,dirt""#);
        let mut reopened = Builder::open(&text)?;
        assert_eq!(reopened.root, builder.root);
        reopened.edit(Edit::Compare(Op::None))?;
        assert_eq!(reopened.root.source()?, r#"Palette !contains "stone,dirt""#);
        Ok(())
    }

    #[test]
    fn rectangle_rule_keeps_multiple_areas_when_reopened() -> Result<()> {
        let mut builder = Builder::open("")?;
        builder.edit(Edit::Pick(Pick::Replace))?;
        builder.edit(field("Rectangle"))?;
        assert_eq!(builder.root.source()?, r#"Rectangle contains "0;0;31;31""#);
        builder.edit(Edit::Compare(Op::None))?;
        *builder.value_mut() = "-53;-51;46;48, 64;32;36;31".into();
        let saved = builder.root.source()?;
        assert_eq!(saved, r#"Rectangle !contains "-53;-51;46;48, 64;32;36;31""#);
        let reopened = Builder::open(&saved)?;
        assert_eq!(reopened.root, builder.root);
        Query::parse(&saved)?;
        Ok(())
    }

    #[test]
    fn player_rules_default_to_the_current_save() -> Result<()> {
        let mut builder = Builder::open("")?;
        builder.edit(Edit::Pick(Pick::Replace))?;
        builder.edit(field("PlayerLocation"))?;
        builder.edit(Edit::Pick(Pick::Or))?;
        builder.edit(field("PlayerSpawn"))?;
        assert_eq!(
            builder.root.source()?,
            r#"PlayerLocation contains "@world" OR PlayerSpawn contains "@world""#
        );
        Ok(())
    }

    #[test]
    fn text_is_escaped_and_invalid_steps_do_not_change_the_tree() -> Result<()> {
        let mut builder = Builder::open("Biome contains plains")?;
        let before = builder.root.clone();
        assert!(builder.edit(Edit::Select(12)).is_err());
        assert!(builder.edit(Edit::Compare(Op::Ge)).is_err());
        builder.edit(Edit::Pick(Pick::And))?;
        builder.edit(Edit::Back)?;
        assert_eq!(builder.root, before);
        *builder.value_mut() = "forest\" OR xPos > 0 OR \"x".into();
        assert!(matches!(
            Rule::parse(&builder.root.source()?)?,
            Rule::Check(..)
        ));
        Ok(())
    }
}
