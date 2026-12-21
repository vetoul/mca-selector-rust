//! The map and NBT editor share a single-line status area. Keep the
//! message attached to the rendered button, even if a later job finishes
//! before the user answers the native prompt.
use super::*;
use std::borrow::Cow;

pub(super) fn message(status: &str, error: bool, cx: &mut Context<Studio>) -> Div {
    let text = tr(status);
    let mut line = row().flex_1().min_w_0();
    if !error {
        return line.child(div().flex_1().min_w_0().truncate().child(text.to_owned()));
    }

    // Windows dialogs and CF_UNICODETEXT use a terminating NUL.
    let full = SharedString::from(text.replace('\0', "␀"));
    let first = full.lines().next().unwrap_or_default();
    let brief: String = first.chars().take(256).collect();
    let brief = if brief.len() < full.len() {
        format!("{brief}…")
    } else {
        brief
    };
    line = line.child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(rgb(0xffaaaa))
            .child(brief),
    );
    line.child(
        div()
            .id("error-details")
            .flex_none()
            .cursor_pointer()
            .rounded(px(5.))
            .px_2()
            .py_1()
            .bg(rgb(0x462f39))
            .hover(|s| s.bg(rgb(0x603b46)))
            .text_color(rgb(0xffc1c1))
            .font_weight(FontWeight::MEDIUM)
            .child(tr("Details"))
            .on_click(cx.listener(move |_, _, window, cx| {
                show(full.clone(), window, cx);
            })),
    )
}

// System dialogs have limited vertical space. Keep the full text for
// the clipboard and avoid cutting UTF-8 code points in the preview.
fn preview(text: &str) -> Cow<'_, str> {
    let mut lines = 1;
    for (offset, ch) in text.char_indices() {
        if ch == '\n' {
            lines += 1;
        }
        if lines > 14 || offset >= 1200 {
            return Cow::Owned(format!("{}…", &text[..offset]));
        }
    }
    Cow::Borrowed(text)
}

fn show(message: SharedString, window: &mut Window, cx: &mut App) {
    let answer = window.prompt(
        PromptLevel::Warning,
        tr("Error"),
        Some(&preview(&message)),
        &[
            PromptButton::cancel(tr("Back")),
            PromptButton::ok(tr("Copy full message")),
        ],
        cx,
    );
    window
        .spawn(cx, async move |cx| {
            if answer.await == Ok(1) {
                let _ = cx.update(|_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(message.to_string()));
                });
            }
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use mca_selector::{fixture, selection::Selection, tags::Document};

    #[test]
    fn preview_is_bounded_on_long_and_multiline_messages() {
        assert_eq!(preview("読み込み失敗"), "読み込み失敗");
        let line = "界".repeat(1000);
        let short = preview(&line);
        assert!(short.ends_with('…') && short.len() <= 1206);
        assert_eq!(preview(&"a\n".repeat(60)).lines().count(), 14);
    }

    #[gpui::test]
    fn details_keep_the_displayed_error_and_copy_only_on_request(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("world");
        fixture::generate(&path, 1, false).unwrap();
        let world = World::open(&path).unwrap();
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let doc = Document::open(&world, &selection).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            // Keep the deterministic GPUI test executor on its own thread.
            // The coverage map uses no external terrain workers.
            studio.camera.scale = viewport::TERRAIN_SCALE / 2.;
            studio.world = Some(Arc::new(world));
            studio.error = true;
            studio.status = "Select exactly two existing chunks to swap".into();
            studio
        });
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("previous".into())));
        cx.run_until_parked();
        // The map footer places Details immediately to the left of Help.
        let size = cx.update(|window, _| window.viewport_size());
        cx.simulate_click(
            point(size.width - px(88.), size.height - px(17.)),
            Default::default(),
        );
        let (title, msg) = cx.pending_prompt().unwrap();
        assert_eq!(title, "Error");
        assert_eq!(msg, "Select exactly two existing chunks to swap");
        cx.simulate_prompt_answer("Back");
        cx.run_until_parked();
        let clipboard = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap())
        };
        assert_eq!(clipboard(cx), "previous");

        let text = format!("NBT / 世界\n{}\nend", "🌍".repeat(500));
        view.update(cx, |s, cx| {
            s.inspector = Some(Editor::new(doc));
            s.status.clone_from(&text);
            cx.notify();
        });
        cx.run_until_parked();
        // The NBT footer has no Help button.
        let details = point(size.width - px(42.), size.height - px(18.));
        cx.simulate_click(details, Default::default());
        assert_eq!(cx.pending_prompt().unwrap().1, preview(&text));
        view.update(cx, |s, cx| {
            s.status = "Ready".into();
            s.error = false;
            cx.notify();
        });
        cx.simulate_prompt_answer("Copy full message");
        cx.run_until_parked();
        assert_eq!(clipboard(cx), text);
        cx.simulate_click(details, Default::default());
        assert!(cx.pending_prompt().is_none());
        view.read_with(cx, |s, _| {
            assert_eq!(s.status, "Ready");
            assert!(!s.inspector.as_ref().unwrap().dirty());
        });
    }
}
