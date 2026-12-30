//! In-app reference. Guide links reveal files shipped alongside the
//! executable. Only explicit clicks can start a network request.
use super::*;

const REPO: &str = "https://github.com/vetoul/mca-selector-rust";
pub(super) const REPORT_BUG: &str = "Report a bug";
pub(super) const DISCLAIMER: &str =
    "Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.";
pub(super) const GESTURES: &str = "Hold Ctrl and drag with the left button or pan with two fingers. Pinch or use the wheel to zoom.";

#[cfg(windows)]
#[derive(Default)]
pub(super) enum Updates {
    #[default]
    Idle,
    Checking,
    Current,
    Available(semver::Version),
    Failed,
}

#[cfg(windows)]
impl Studio {
    fn check_updates(&mut self, cx: &mut Context<Self>) {
        if matches!(self.updates, Updates::Checking) {
            return;
        }
        self.updates = Updates::Checking;
        cx.notify();
        // Keep world loading, saves and their cancellation independent.
        let executor = cx.background_executor();
        let deadline = executor.timer(std::time::Duration::from_secs(12));
        let task = executor.spawn(update_check::check(deadline));
        cx.spawn(async move |this, cx| {
            let status = match task.await {
                Ok(None) => Updates::Current,
                Ok(Some(v)) => Updates::Available(v),
                Err(e) => {
                    eprintln!("Update check failed: {e:#}");
                    Updates::Failed
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.updates = status;
                cx.notify();
            });
        })
        .detach();
    }

    fn version_check(&self, cx: &mut Context<Self>) -> Div {
        let (text, color) = match &self.updates {
            Updates::Idle => ("Check for updates", ACCENT),
            Updates::Checking => ("Checking…", MUTED),
            Updates::Available(version) => {
                let url = format!("{REPO}/releases/tag/v{version}");
                return div().child(link("new-version", format!("v{version}  ↗"), move |cx| {
                    cx.open_url(&url)
                }));
            }
            Updates::Current => ("Up to date", ACCENT),
            Updates::Failed => ("Update check failed", 0xffaaaa),
        };
        div().child(
            div()
                .id("check-releases")
                .text_size(px(12.))
                .text_color(rgb(color))
                .child(tr(text))
                .when(!matches!(self.updates, Updates::Checking), |d| {
                    d.cursor_pointer()
                        .hover(|s| s.underline())
                        .on_click(cx.listener(|this, _, _, cx| this.check_updates(cx)))
                }),
        )
    }
}

fn link(
    id: &'static str,
    title: impl Into<SharedString>,
    go: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .text_color(rgb(ACCENT))
        .cursor_pointer()
        .hover(|s| s.underline())
        .on_click(move |_, _, cx| go(cx))
        .child(title.into())
}

fn report_url(version: &str) -> String {
    // The only dynamic field is a Cargo version. Preserve the '+' in build
    // metadata when GitHub decodes form query parameters.
    let version = version.replace('+', "%2B");
    format!("{REPO}/issues/new?template=bug.yml&app-version={version}")
}

fn guide(name: &'static str, file: &'static str) -> impl IntoElement {
    link(file, tr(name), move |cx| {
        if let Some(path) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("docs").join(file)))
            .filter(|path| path.is_file())
        {
            cx.reveal_path(&path);
        } else {
            cx.open_url(&format!("{REPO}/blob/main/docs/{file}"));
        }
    })
}

fn bindings(java: bool) -> [(&'static str, &'static str); 13] {
    [
        ("Open world", "Ctrl+O"),
        ("Open recent", "Ctrl+Shift+O"),
        ("Fit", "F"),
        ("Go to", "Ctrl+G"),
        ("Reset zoom", "Ctrl+0"),
        ("Filter chunks", "Ctrl+F"),
        ("Edit fields", "Ctrl+N"),
        ("Edit chunk NBT", "Ctrl+B"),
        ("Save CSV", "Ctrl+S"),
        ("Load CSV", "Ctrl+I"),
        ("Export chunks", "Ctrl+Shift+E"),
        ("Save screenshot", "Ctrl+P"),
        (if java { "Block coordinates" } else { "Undo" }, "Ctrl+Z"),
    ]
}

impl Studio {
    pub(super) fn help_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let active = self.sidebar == Sidebar::Help;
        row()
            .id("help")
            .gap_1()
            .cursor_pointer()
            .px_2()
            .h(px(23.))
            .rounded_md()
            .text_color(rgb(if active { BASE } else { FG }))
            .bg(rgb(if active { ACCENT } else { EDGE }))
            .hover(move |d| d.bg(rgb(if active { 0x93f2da } else { 0x35475b })))
            .on_click(cx.listener(|this, _, win, cx| this.act(Action::Help, win, cx)))
            .child("?")
            .child(div().text_size(px(11.)).child("F1"))
    }

    pub(super) fn help_panel(&self, cx: &mut Context<Self>) -> Div {
        let card = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_lg()
            .bg(rgb(0x202f3c))
            .child(
                row().child(mark()).child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("MCA Selector"),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(MUTED))
                                .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                        ),
                ),
            );
        #[cfg(windows)]
        let card = card.child(self.version_check(cx));

        let links = row()
            .flex_wrap()
            .gap_3()
            .child(guide("User guide", "desktop.md"))
            .child(guide("Credits", "credits.md"))
            .child(link("repo", "GitHub ↗", |cx| cx.open_url(REPO)))
            .child(link("report-bug", format!("{} ↗", tr(REPORT_BUG)), |cx| {
                cx.open_url(&report_url(env!("CARGO_PKG_VERSION")))
            }));
        let content = div()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .text_size(px(13.))
            .child(card)
            .child(links)
            .child(label("Shortcuts"))
            .child(div().text_color(rgb(MUTED)).child(tr(GESTURES)))
            .child(div().flex().flex_col().gap_1().children(
                bindings(self.map.java_keys).into_iter().map(|(name, key)| {
                    row()
                        .justify_between()
                        .child(div().flex_1().min_w_0().child(tr(name)))
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .px_2()
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(rgb(EDGE))
                                .child(key),
                        )
                }),
            ))
            .child(
                div()
                    .mt_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(EDGE))
                    .text_color(rgb(MUTED))
                    .text_size(px(11.))
                    .child("MIT  ·  © 2026 MCA Selector Rust contributors")
                    .child(div().child("Querz / MCA Selector  ·  conic-worldmap"))
                    .child(div().mt_1().child(tr(DISCLAIMER))),
            );
        self.titled_panel(ScrollPanel::Help, "About", Action::Help, content, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bug_report_includes_only_the_form_and_version() {
        for (version, field) in [("0.1.0", "0.1.0"), ("0.1.0+dev", "0.1.0%2Bdev")] {
            assert_eq!(
                report_url(version),
                format!(
                    "https://github.com/vetoul/mca-selector-rust/issues/new?template=bug.yml&app-version={field}"
                )
            );
        }
    }

    #[test]
    fn help_keeps_shortcuts_in_sync_with_key_preference() {
        for java in [false, true] {
            for (label, keys) in bindings(java) {
                let key = keys.rsplit('+').next().unwrap().to_ascii_lowercase();
                if keys == "F" {
                    continue;
                }
                let action =
                    shortcuts::shortcut(&key, keys.contains("Shift"), java, Combine::Replace);
                assert!(action.is_some(), "{keys}");
                if keys == "Ctrl+Z" {
                    assert_eq!(matches!(action, Some(Action::Undo)), label == "Undo");
                    assert_eq!(
                        matches!(action, Some(Action::Map(Control::ToggleCoordinates))),
                        java
                    );
                }
            }
        }
    }

    #[test]
    fn help_is_exclusive_and_regular_commands_close_it() {
        let side = Sidebar::Recent.after(Action::Help);
        assert!(side == Sidebar::Help);
        assert!(side.after(Action::Help) == Sidebar::Main);
        assert!(side.after(Action::History) == Sidebar::Recent);
        assert!(side.after(Action::Languages) == Sidebar::Languages);
        assert!(side.after(Action::Undo) == Sidebar::Main);
    }
}
