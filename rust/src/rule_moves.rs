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
        self.replace_tree(next, path);
        Ok(())
    }

    pub(super) fn reveal_active(&self) {
        let rows = self.lines();
        if !fits(rows.len())
            && let Some(i) = rows.iter().position(|row| row.active)
        {
            self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }
    }

    pub(super) fn navigation(&self, key: &str) -> Option<Edit> {
        let rows = self.lines();
        let last = rows.len() - 1;
        let active = rows.iter().position(|row| row.active)?;
        Some(Edit::Select(match key {
            "up" => active.saturating_sub(1),
            "down" => (active + 1).min(last),
            "home" => 0,
            "end" => last,
            _ => return None,
        }))
    }
}

// The handle and all row geometry are in logical pixels. Include the gap
// in the stride so hit testing and virtual scrolling stay aligned.
const HEIGHT: f32 = 36.;
const GAP: f32 = 4.;
const STRIDE: f32 = HEIGHT + GAP;
const VIEW_HEIGHT: f32 = 220.;

fn fits(count: usize) -> bool {
    count as f32 * STRIDE - GAP <= VIEW_HEIGHT
}

type Rows = Rc<[Rc<Line>]>;

#[derive(Default)]
pub(super) struct Revision {
    rows: std::cell::OnceCell<Rows>,
    pub(super) preview: std::cell::OnceCell<SharedString>,
    // Several native input events can arrive before the next paint.
    previous: std::cell::Cell<Option<Rows>>,
}

#[derive(Clone)]
struct Line {
    index: usize,
    path: Vec<Branch>,
    title: SharedString,
    active: bool,
    movable: bool,
    group: bool,
    scroll: ScrollHandle,
}

// Input handlers remain specific to a revision, even when two frames
// share the same immutable row data.
#[derive(Clone)]
struct Handle {
    revision: Weak<Revision>,
    line: Rc<Line>,
}

impl Handle {
    fn insertion(&self, drag: &Handle, win: &Window) -> Option<Move> {
        if self.revision.strong_count() == 0
            || !self.revision.ptr_eq(&drag.revision)
            || self.line.path.starts_with(&drag.line.path)
        {
            return None;
        }
        let row = &self.line;
        let top = row.scroll.bounds().top() + px(STRIDE * row.index as f32);
        let y = win.mouse_position().y - row.scroll.offset().y - top;
        let height = px(HEIGHT);
        let place = if row.group && y >= height * 0.25 && y < height * 0.75 {
            Place::Inside
        } else if y < height * 0.5 {
            Place::Before
        } else {
            Place::After
        };
        Some(Move {
            from: drag.line.index,
            to: row.index,
            place,
        })
    }
}

// Late timer callbacks should still move the list at about the same
// speed. Limit a single jump to one row after a longer UI stall.
fn scroll_step(elapsed: std::time::Duration) -> Pixels {
    px((elapsed.as_secs_f32() * 340.).min(STRIDE))
}

struct Badge {
    title: SharedString,
    offset: Point<Pixels>,
}

impl Badge {
    fn start(
        drag: &Handle,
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
                let now = Instant::now();
                let step = scroll_step(now.duration_since(last));
                last = now;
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
                                    (offset.y + step).min(px(0.))
                                } else if p.y > area.bottom() - px(14.) {
                                    (offset.y - step).max(-scroll.max_offset().y)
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
            title: drag.line.title.clone(),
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
    pub(super) fn editing_value(&mut self) {
        let previous = self
            .revision
            .rows
            .get()
            .cloned()
            .or_else(|| self.revision.previous.take());
        self.revision = Rc::new(Revision {
            rows: Default::default(),
            preview: Default::default(),
            previous: std::cell::Cell::new(previous),
        });
    }

    fn lines(&self) -> Rows {
        self.revision
            .rows
            .get_or_init(|| {
                if let Some(mut rows) = self.revision.previous.take()
                    && let Some(index) = rows.iter().position(|row| row.active)
                {
                    let title = summary(self.node(&self.path));
                    if rows[index].title != title {
                        let lines = Rc::make_mut(&mut rows);
                        Rc::make_mut(&mut lines[index]).title = title;
                    }
                    return rows;
                }
                self.rows()
                    .into_iter()
                    .enumerate()
                    .map(|(index, (path, rule))| {
                        let movable = path
                            .split_last()
                            .is_some_and(|(_, parent)| Join::of(self.node(parent)).is_some());
                        Rc::new(Line {
                            index,
                            active: path == self.path,
                            path,
                            title: summary(rule),
                            movable,
                            group: !matches!(rule, Rule::Check(..)),
                            scroll: self.scroll.0.borrow().base_handle.clone(),
                        })
                    })
                    .collect()
            })
            .clone()
    }

    pub(super) fn tree(&self, typing: bool, cx: &mut Context<Studio>) -> AnyElement {
        let rows = self.lines();
        let count = rows.len();
        let edit = Rc::new(cx.listener(move |studio, &edit: &Edit, win, cx| {
            if studio.builder.as_ref().is_some_and(|b| b.picker.is_none()) {
                studio.act(Action::Rules(edit), win, cx)
            }
        }));
        let current = Rc::downgrade(&self.revision);
        let render = move |index: usize| {
            let line = &rows[index];
            let target = Handle {
                revision: current.clone(),
                line: line.clone(),
            };
            let active = line.active;
            let cue = target.clone();
            let drop_rule = edit.clone();
            let select = edit.clone();
            let revision = target.revision.clone();
            let item = row()
                .id(("rule", index))
                .ml(px(10. * line.path.len().min(8) as f32))
                .h(px(HEIGHT))
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .bg(rgb(if active { 0x1e4648 } else { BASE }))
                .text_color(rgb(if active { ACCENT } else { FG }))
                .text_size(px(12.))
                .hover(|d| d.bg(rgb(0x324657)))
                .when(line.movable, |d| {
                    d.child(grip()).cursor(CursorStyle::OpenHand).on_drag(
                        target.clone(),
                        |drag, offset, win, cx| {
                            cx.new(|cx| {
                                Badge::start(drag, offset, drag.line.scroll.clone(), win, cx)
                            })
                        },
                    )
                });
            // Even at maximum indent there is space for ten ASCII characters.
            // Keep groups and short conditions out of the ellipsis layout pass.
            let short = line.title.len() <= 10 && line.title.is_ascii();
            let item = if typing
                && active
                && let Some((end, _)) = line.title.match_indices(' ').nth(1)
                && end <= 10
            {
                // Share the native input's glyph layout across the two views.
                item.child(line.title[..end].to_owned()).child(
                    div()
                        .when(!short, |value| value.flex_1().min_w_0().truncate())
                        .font_family("Consolas")
                        .text_size(px(13.))
                        .child(line.title[end + 1..].to_owned()),
                )
            } else if short {
                item.child(line.title.clone())
            } else {
                item.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(line.title.clone()),
                )
            };
            item.drag_over::<Handle>(move |style, drag, win, _| {
                match cue.insertion(drag, win).map(|m| m.place) {
                    Some(Place::Before) => style.border_t_2().border_color(rgb(ACCENT)),
                    Some(Place::After) => style.border_b_2().border_color(rgb(ACCENT)),
                    Some(Place::Inside) => {
                        style.bg(rgb(0x285d5b)).border_1().border_color(rgb(ACCENT))
                    }
                    None => style,
                }
            })
            .on_drop(move |drag: &Handle, win, cx| {
                if let Some(action) = target.insertion(drag, win) {
                    drop_rule(&Edit::Move(action), win, cx);
                }
            })
            .on_click(move |_, win, cx| {
                if revision.strong_count() > 0 {
                    select(&Edit::Select(index), win, cx);
                }
            })
        };
        // A fully visible list does not need a second measurement pass.
        if fits(count) {
            div()
                .id("rule-list")
                .flex()
                .flex_col()
                .gap(px(GAP))
                .overflow_y_scroll()
                .track_scroll(&self.scroll.0.borrow().base_handle)
                .flex_none()
                .children((0..count).map(render))
                .into_any_element()
        } else {
            uniform_list("rule-list", count, move |range, _, _| {
                range
                    .map(|i| div().h(px(STRIDE)).child(render(i)))
                    .collect()
            })
            .track_scroll(&self.scroll)
            .w_full()
            .flex_none()
            .h(px(VIEW_HEIGHT))
            .into_any_element()
        }
    }
}
