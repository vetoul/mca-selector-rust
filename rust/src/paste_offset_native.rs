use super::*;
use anyhow::{Result, ensure};

fn click(view: &Entity<Studio>, button: usize, win: &mut Window, cx: &mut App) -> Result<()> {
    win.draw(cx).clear(cx);
    let buttons = view.read(cx).offset_draft.as_deref().unwrap().buttons.get();
    let viewport = win.viewport_size();
    ensure!(
        buttons[0].right() <= buttons[1].left()
            && buttons.iter().all(|b| b.size.width >= px(32.)
                && b.size.height >= px(26.)
                && b.left() >= px(0.)
                && b.right() <= viewport.width
                && b.top() >= px(0.)
                && b.bottom() <= viewport.height),
        "Clipped offset buttons: {buttons:?}"
    );
    let position = buttons[button].center();
    win.dispatch_event(
        MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }
        .to_platform_input(),
        cx,
    );
    win.dispatch_event(
        MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }
        .to_platform_input(),
        cx,
    );
    win.draw(cx).clear(cx);
    Ok(())
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI offset entry and frame readback"]
fn compact_paste_offsets_in_every_language() -> Result<()> {
    compact_layout::compact_async("MCA_SELECTOR_OFFSET_FRAMES", async |cx, handle, output| {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("Isles");
        mca_selector::fixture::generate(&path, 1, false)?;
        let world = Arc::new(World::open(&path)?);
        let mut source = Selection::default();
        source.set(0, 0, true);
        let clip = jobs::Clipboard::copy(world.clone(), &source)?;
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, win, cx| -> Result<()> {
                let view = root.downcast::<Studio>().unwrap();
                view.update(cx, |s, cx| {
                    ui_language::set(index);
                    s.accept_index(world.clone());
                    s.map.style.level = 1;
                    s.tools.reset_import();
                    s.tools.clipboard = Some(clip.clone());
                    s.place_at((0, 0));
                    s.act(Action::EditOffset, win, cx);
                });
                win.draw(cx).clear(cx);
                win.draw(cx).clear(cx);
                let focused = |s: &Studio, i| {
                    s.editing
                        .as_ref()
                        .is_some_and(|e| e.field == Field::Offset(i))
                };
                let unchanged = |s: &Studio| {
                    s.tools.offset == Some((0, 0))
                        && s.tools.vertical == 0
                        && !s.busy
                        && s.writing.is_none()
                };
                for (i, text) in ["3", "2", "-9"].into_iter().enumerate() {
                    ensure!(focused(view.read(cx), i), "{} field {i}", lang.code);
                    win.dispatch_keystroke(Keystroke::parse("ctrl-a")?, cx);
                    view.update(cx, |s, cx| s.replace_text_in_range(None, text, win, cx));
                    win.dispatch_keystroke(Keystroke::parse("tab")?, cx);
                    ensure!(unchanged(view.read(cx)), "{} committed on Tab", lang.code);
                }
                ensure!(focused(view.read(cx), 0));
                win.dispatch_keystroke(Keystroke::parse("ctrl-a")?, cx);
                view.update(cx, |s, cx| {
                    s.replace_text_in_range(None, "2147483648", win, cx)
                });
                click(&view, 1, win, cx)?;
                let s = view.read(cx);
                ensure!(
                    unchanged(s) && s.offset_draft.is_some() && focused(s, 0),
                    "{} accepted overflow",
                    lang.code
                );
                let invalid = win.render_to_image()?;
                win.dispatch_keystroke(Keystroke::parse("ctrl-a")?, cx);
                view.update(cx, |s, cx| s.replace_text_in_range(None, "17", win, cx));
                win.draw(cx).clear(cx);
                let valid = win.render_to_image()?;
                ensure!(
                    invalid != valid && unchanged(view.read(cx)),
                    "{}",
                    lang.code
                );
                if let Some(dir) = &output {
                    invalid.save(dir.join(format!("invalid-{}.png", lang.code)))?;
                    valid.save(dir.join(format!("valid-{}.png", lang.code)))?;
                }
                click(&view, 1, win, cx)?;
                let committed = |s: &Studio| {
                    s.tools.offset == Some((17, -9))
                        && s.tools.vertical == 2
                        && s.offset_draft.is_none()
                        && s.editing.is_none()
                        && !s.busy
                        && s.writing.is_none()
                };
                ensure!(committed(view.read(cx)), "{} failed to apply", lang.code);
                view.update(cx, |s, cx| {
                    s.act(Action::EditOffset, win, cx);
                    s.replace_text_in_range(None, "42", win, cx);
                });
                click(&view, 0, win, cx)?;
                ensure!(
                    committed(view.read(cx)),
                    "{} Cancel changed placement",
                    lang.code
                );
                Ok(())
            })??;
        }
        Ok(())
    })
}
