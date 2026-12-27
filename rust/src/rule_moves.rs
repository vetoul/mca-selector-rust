//! Relocate a whole expression in the rule editor. Row numbers are only
//! meaningful for the exact draft revision that started the drag.
use super::*;
use std::rc::Weak;

#[cfg(test)]
#[path = "rule_moves_tests.rs"]
mod tests;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    Before,
    After,
    Inside,
}

#[derive(Clone, Copy)]
pub(in super::super) struct Move {
    from: usize,
    to: usize,
    place: Place,
}

#[derive(Clone, Copy)]
enum Join {
    And,
    Or,
}

impl Join {
    fn of(rule: &Rule) -> Option<Self> {
        match rule {
            Rule::And(..) => Some(Self::And),
            Rule::Or(..) => Some(Self::Or),
            _ => None,
        }
    }

    fn pair(self, left: Box<Rule>, right: Box<Rule>) -> Rule {
        match self {
            Self::And => Rule::And(left, right),
            Self::Or => Rule::Or(left, right),
        }
    }
}

impl Builder {
    pub(super) fn move_rule(&mut self, action: Move) -> anyhow::Result<()> {
        use anyhow::{Context as _, ensure};
        let Move { from, to, place } = action;
        let rows = self.rows();
        let (source, _) = rows.get(from).context("Unknown condition")?;
        let (destination, target) = rows.get(to).context("Unknown condition")?;
        ensure!(
            !destination.starts_with(source),
            "Cannot move a group into itself"
        );
        let (&side, parent) = source.split_last().context("Cannot move the root")?;
        let join = Join::of(self.node(parent)).context("Move the enclosing NOT rule")?;
        let mut path = destination.clone();

        // At an edge keep the joining operator of the moved expression.
        // Inside a group use that group's operator, staying under any NOT.
        let join = match (place, target) {
            (Place::Inside, Rule::Check(..)) => anyhow::bail!("Choose a group"),
            (Place::Inside, Rule::Not(inner)) => {
                path.push(Branch::First);
                Join::of(inner).unwrap_or(join)
            }
            (Place::Inside, group) => Join::of(group).unwrap_or(join),
            _ => join,
        };

        // Removing the source promotes its sibling. Only destinations in that
        // sibling lose a path component. The parent itself remains addressable.
        if path.starts_with(parent) && path.len() > parent.len() {
            path.remove(parent.len());
        }

        // A deeply nested insertion can overflow the text parser's budget.
        // Check the new tree before committing either half of the operation.
        let mut next = self.root.clone();
        let slot = at_mut(&mut next, parent);
        let (Rule::And(a, b) | Rule::Or(a, b)) = take_node(slot) else {
            unreachable!("only binary parents have a joining operator");
        };
        let (moved, sibling) = match side {
            Branch::First => (a, b),
            Branch::Second => (b, a),
        };
        *slot = *sibling;
        let target = at_mut(&mut next, &path);
        let other = Box::new(take_node(target));
        *target = if place == Place::Before {
            path.push(Branch::First);
            join.pair(moved, other)
        } else {
            path.push(Branch::Second);
            join.pair(other, moved)
        };
        next.source()?;
        self.root = next;
        self.path = path;
        if let Some(i) = self.rows().iter().position(|(path, _)| *path == self.path) {
            self.scroll.scroll_to_item(i);
        }
        Ok(())
    }
}

struct DragRule {
    revision: Weak<()>,
    index: usize,
    path: Vec<Branch>,
    title: SharedString,
}

struct TargetRow {
    revision: Weak<()>,
    index: usize,
    path: Vec<Branch>,
    group: bool,
    scroll: ScrollHandle,
}

impl TargetRow {
    fn insertion(&self, drag: &DragRule, win: &Window) -> Option<Move> {
        if self.revision.strong_count() == 0
            || !self.revision.ptr_eq(&drag.revision)
            || self.path.starts_with(&drag.path)
        {
            return None;
        }
        let bounds = self.scroll.bounds_for_item(self.index)?;
        let y = win.mouse_position().y - self.scroll.offset().y - bounds.top();
        let height = bounds.size.height;
        let place = if self.group && y >= height * 0.25 && y < height * 0.75 {
            Place::Inside
        } else if y < height * 0.5 {
            Place::Before
        } else {
            Place::After
        };
        Some(Move {
            from: drag.index,
            to: self.index,
            place,
        })
    }
}

struct Badge {
    title: SharedString,
    offset: Point<Pixels>,
}

impl Badge {
    fn start(
        drag: &DragRule,
        offset: Point<Pixels>,
        scroll: ScrollHandle,
        win: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        use std::time::{Duration, Instant};
        // A stationary mouse generates no input, and Windows may stop sending
        // frame requests. Only refresh while the edge actually moves.
        let revision = drag.revision.clone();
        cx.spawn_in(win, async move |badge, cx| {
            let mut last = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let step = (last.elapsed().as_secs_f32() * 340.).min(12.);
                last = Instant::now();
                if revision.strong_count() == 0
                    || badge
                        .update_in(cx, |_, win, cx| {
                            if !cx.has_active_drag() {
                                return false;
                            }
                            let area = scroll.bounds();
                            let p = win.mouse_position();
                            if area.contains(&p) {
                                let offset = scroll.offset();
                                let y = if p.y < area.top() + px(14.) {
                                    (offset.y + px(step)).min(px(0.))
                                } else if p.y > area.bottom() - px(14.) {
                                    (offset.y - px(step)).max(-scroll.max_offset().y)
                                } else {
                                    offset.y
                                };
                                if y != offset.y {
                                    scroll.set_offset(point(offset.x, y));
                                    win.refresh();
                                }
                            }
                            true
                        })
                        .ok()
                        != Some(true)
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            title: drag.title.clone(),
            offset,
        }
    }
}

impl Render for Badge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .pl(self.offset.x + px(14.))
            .pt(self.offset.y + px(10.))
            .child(
                div()
                    .px_3()
                    .py_1()
                    .max_w(px(255.))
                    .truncate()
                    .rounded_md()
                    .shadow_md()
                    .bg(rgb(ACCENT))
                    .text_color(rgb(BASE))
                    .text_size(px(13.))
                    .child(self.title.clone()),
            )
    }
}

fn summary(rule: &Rule) -> SharedString {
    match rule {
        Rule::And(..) => "AND".into(),
        Rule::Or(..) => "OR".into(),
        Rule::Not(..) => "NOT".into(),
        Rule::Check(field, op, value) => format!(
            "{} {} {}",
            field.name,
            op.label(),
            paths::Kind::for_field(field.name)
                .map_or(value.as_str(), |kind| kind.filename(value))
                .chars()
                .take(80)
                .collect::<String>()
                .replace(['\n', '\r', '\t'], " ")
        )
        .into(),
    }
}

fn grip() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |area, _, win, _| {
            for y in [0., 4.5, 9.] {
                for x in [0., 4.5] {
                    let dot =
                        Bounds::new(area.origin + point(px(x), px(y)), size(px(2.5), px(2.5)));
                    win.paint_quad(fill(dot, rgb(MUTED)).corner_radii(px(1.25)));
                }
            }
        },
    )
    .flex_none()
    .w(px(7.))
    .h(px(11.5))
}

impl Builder {
    pub(super) fn tree(&self, cx: &mut Context<Studio>) -> impl IntoElement + use<> {
        let mut tree = div()
            .id("rule-list")
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(220.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        for (index, (path, rule)) in self.rows().into_iter().enumerate() {
            let active = path == self.path;
            let title = summary(rule);
            let movable = path
                .split_last()
                .is_some_and(|(_, parent)| Join::of(self.node(parent)).is_some());
            let target = Rc::new(TargetRow {
                revision: Rc::downgrade(&self.revision),
                index,
                path,
                group: !matches!(rule, Rule::Check(..)),
                scroll: self.scroll.clone(),
            });
            let cue = target.clone();
            tree = tree.child(
                row()
                    .id(("rule", index))
                    .ml(px(10. * target.path.len().min(8) as f32))
                    .h(px(36.))
                    .flex_none()
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if active { 0x1e4648 } else { BASE }))
                    .text_color(rgb(if active { ACCENT } else { FG }))
                    .text_size(px(12.))
                    .hover(|d| d.bg(rgb(0x324657)))
                    .when(movable, |d| {
                        let scroll = self.scroll.clone();
                        d.child(grip()).cursor(CursorStyle::OpenHand).on_drag(
                            DragRule {
                                index,
                                path: target.path.clone(),
                                revision: target.revision.clone(),
                                title: title.clone(),
                            },
                            move |drag, offset, win, cx| {
                                cx.new(|cx| Badge::start(drag, offset, scroll.clone(), win, cx))
                            },
                        )
                    })
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .drag_over::<DragRule>(move |style, drag, win, _| {
                        match cue.insertion(drag, win).map(|m| m.place) {
                            Some(Place::Before) => style.border_t_2().border_color(rgb(ACCENT)),
                            Some(Place::After) => style.border_b_2().border_color(rgb(ACCENT)),
                            Some(Place::Inside) => {
                                style.bg(rgb(0x285d5b)).border_1().border_color(rgb(ACCENT))
                            }
                            None => style,
                        }
                    })
                    .on_drop(cx.listener(move |studio, drag: &DragRule, win, cx| {
                        if let Some(action) = target.insertion(drag, win)
                            && studio.builder.as_ref().is_some_and(|b| b.picker.is_none())
                        {
                            studio.act(Action::Rules(Edit::Move(action)), win, cx)
                        }
                    }))
                    .on_click(cx.listener(move |studio, _, win, cx| {
                        studio.act(Action::Rules(Edit::Select(index)), win, cx)
                    })),
            );
        }
        tree
    }
}
