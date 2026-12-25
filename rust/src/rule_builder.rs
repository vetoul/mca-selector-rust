//! Session-local rule editor. The query remains untouched until Use filter
//! or Run filter is pressed. Values are always data, never query fragments.
use super::*;
use mca_selector::query::syntax::{FIELDS, Op, Rule};

use status_picker::{Choice, Target};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pick {
    Replace,
    Stage,
    And,
    Or,
}

#[derive(Clone, Copy)]
pub(super) enum Edit {
    Open,
    Cancel,
    Use,
    Run,
    Select(usize),
    Pick(Pick),
    Back,
    Field(usize),
    Status(Choice),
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
    path: Vec<Branch>,
    picker: Option<Pick>,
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
            path: Vec::new(),
            picker: None,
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

    pub(super) fn value(&self) -> &String {
        let Rule::Check(_, _, value) = self.node(&self.path) else {
            unreachable!("only conditions have a text input")
        };
        value
    }
    pub(super) fn value_mut(&mut self) -> &mut String {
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

    pub(super) fn escape(&self) -> Edit {
        if self.picker.is_some() {
            Edit::Back
        } else {
            Edit::Cancel
        }
    }
    fn edit(&mut self, command: Edit) -> anyhow::Result<()> {
        use anyhow::{Context as _, ensure};
        match command {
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
            Edit::Back => self.picker = None,
            Edit::Field(index) => {
                let field = FIELDS.get(index).context("Unknown field")?;
                let pick = self.picker.context("Choose an operation first")?;
                ensure!(pick != Pick::Stage, "Choose a field");
                if pick != Pick::Replace {
                    ensure!(
                        self.path.len() < 125 && self.rows().len() < 254,
                        "Filter is too complex"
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
                    "Filter is too complex"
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
        Ok(())
    }
}
impl Studio {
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
            }
        }
    }

    fn edit_rules(&mut self, edit: Edit) -> anyhow::Result<()> {
        if matches!(edit, Edit::Open) {
            self.builder = Some(Builder::open(&self.filter.query)?);
            return Ok(());
        }
        let Some(builder) = &mut self.builder else {
            return Ok(());
        };
        match edit {
            Edit::Cancel => self.builder = None,
            Edit::Use | Edit::Run => {
                if matches!(edit, Edit::Run) && self.busy {
                    anyhow::bail!("A job is already running");
                }
                self.filter.query = builder.root.source()?;
                self.builder = None;
                if matches!(edit, Edit::Run) {
                    self.run_filter(filter_panel::Purpose::Select);
                }
            }
            _ => builder.edit(edit)?,
        }
        Ok(())
    }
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
    fn fields(&self, cx: &mut Context<Studio>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                row()
                    .child(label("Choose field"))
                    .child(div().flex_1())
                    .child(command(cx, "Back", Edit::Back, false)),
            )
            .children(FIELDS.chunks(2).enumerate().map(|(i, pair)| {
                row()
                    .gap_1()
                    .children(pair.iter().enumerate().map(|(j, field)| {
                        let index = i * 2 + j;
                        div()
                            .id(("filter-field", index))
                            .flex_1()
                            .min_w_0()
                            .px_1()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(0x273443))
                            .text_size(px(12.))
                            .text_center()
                            .truncate()
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(0x35475b)))
                            .child(field.name)
                            .on_click(cx.listener(move |studio, _, win, cx| {
                                studio.act(Action::Rules(Edit::Field(index)), win, cx)
                            }))
                    }))
            }))
    }

    fn editor(&self, studio: &Studio, cx: &mut Context<Studio>) -> Div {
        let rows = self.rows();
        let selected = self.node(&self.path);
        let mut tree = div().flex().flex_col().gap_1();
        for (index, (path, rule)) in rows.iter().enumerate() {
            let active = *path == self.path;
            let text = match rule {
                Rule::And(..) => "AND".into(),
                Rule::Or(..) => "OR".into(),
                Rule::Not(..) => "NOT".into(),
                Rule::Check(field, op, value) => format!(
                    "{} {} {}",
                    field.name,
                    op.label(),
                    value
                        .chars()
                        .take(80)
                        .collect::<String>()
                        .replace(['\n', '\r', '\t'], " ")
                ),
            };
            tree = tree.child(
                div()
                    .id(("rule", index))
                    .ml(px(10. * path.len().min(8) as f32))
                    .py_2()
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .truncate()
                    .bg(rgb(if active { 0x1e4648 } else { BASE }))
                    .text_color(rgb(if active { ACCENT } else { FG }))
                    .text_size(px(12.))
                    .hover(|d| d.bg(rgb(0x324657)))
                    .child(text)
                    .on_click(cx.listener(move |studio, _, win, cx| {
                        studio.act(Action::Rules(Edit::Select(index)), win, cx)
                    })),
            );
        }
        let mut controls = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                row()
                    .flex_wrap()
                    .child(label("CHUNK FILTER"))
                    .child(div().flex_1())
                    .child(command(cx, "Cancel", Edit::Cancel, false)),
            )
            .child(
                div()
                    .id("rule-list")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .child(tree),
            )
            .child(div().h(px(1.)).bg(rgb(EDGE)).my_1());
        match selected {
            Rule::Check(field, op, _) => {
                controls = controls
                    .child(
                        row()
                            .flex_wrap()
                            .child(label("Field"))
                            .child(div().flex_1())
                            .child(command(cx, field.name, Edit::Pick(Pick::Replace), false)),
                    )
                    .child(
                        row()
                            .flex_wrap()
                            .gap_1()
                            .children(field.operators.iter().map(|&option| {
                                let active = *op == option;
                                div()
                                    .id(("rule-op", option as usize))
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
                                    .hover(move |d| {
                                        d.bg(rgb(if active { 0x93f2da } else { 0x35475b }))
                                    })
                                    .cursor_pointer()
                                    .child(option.label())
                                    .on_click(cx.listener(move |studio, _, win, cx| {
                                        studio.act(Action::Rules(Edit::Compare(option)), win, cx)
                                    }))
                            })),
                    )
                    .child(
                        row()
                            .flex_wrap()
                            .child(label("VALUE"))
                            .when(field.name == "Rectangle", |d| {
                                d.child(div().flex_1()).child(label("X1;Z1;X2;Z2"))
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

    pub(super) fn panel(
        &self,
        studio: &Studio,
        cx: &mut Context<Studio>,
    ) -> impl IntoElement + use<> {
        div()
            .id(if self.picker.is_some() {
                "rule-picker"
            } else {
                "rule-panel"
            })
            .overflow_y_scroll()
            .h_full()
            .w(px(panel_width()))
            .flex_none()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .p_4()
            .child(if self.picker == Some(Pick::Stage) {
                Target::Filter.stages(self.status_value().unwrap_or_default(), cx)
            } else if self.picker.is_some() {
                self.fields(cx)
            } else {
                self.editor(studio, cx)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Builder, Choice, Edit, FIELDS, Op, Pick, Rule};
    use anyhow::Result;
    use mca_selector::{fixture, query::Query, world::World};

    fn field(name: &str) -> Edit {
        Edit::Field(FIELDS.iter().position(|spec| spec.name == name).unwrap())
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
