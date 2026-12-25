//! Prepare only the requested lists on a background thread. The chooser
//! cannot start a worker. The final approval shows what it would receive.
use super::*;
use crate::recent::{scripts, worlds};

pub(super) const CHOOSE_LISTS: &str = "Which recent paths should this run share?";
pub(super) const SCRIPT_PATHS: &str = "Script files";
pub(super) const WORLD_PATHS: &str = "World folders";
pub(super) const BOTH: &str = "Both lists";
pub(super) const SHARE_WORLDS: &str =
    "This run will share recent world and dimension folders and last-opened times.";

impl Request {
    pub(super) fn describe_history(&self, description: &mut String) -> bool {
        let Some(settings) = &self.display.desktop else {
            return false;
        };
        if let Some(history) = &settings.history {
            description.push_str(&format!("\n\n{}", tr(SHARE_PATHS)));
            for (label, count) in [
                ("Filter chunks", history.filter.len()),
                ("Edit fields", history.change.len()),
                ("Overlay", history.overlay.len()),
            ] {
                description.push_str(&format!("\n{} · {count}", tr(label)));
            }
        }
        if let Some(worlds) = &settings.worlds {
            description.push_str(&format!(
                "\n\n{}\n{} · {}",
                tr(SHARE_WORLDS),
                tr(WORLD_PATHS),
                worlds.entries.len()
            ));
        }
        settings.history.is_some() || settings.worlds.is_some()
    }

    pub(super) fn choose_history(
        mut self,
        jar: PathBuf,
        win: &mut Window,
        cx: &mut Context<Studio>,
    ) {
        let answer = win.prompt(
            PromptLevel::Info,
            tr(CHOOSE_LISTS),
            None,
            &[
                PromptButton::cancel(tr("Cancel")),
                PromptButton::new(tr(SCRIPT_PATHS)),
                PromptButton::new(tr(WORLD_PATHS)),
                PromptButton::new(tr(BOTH)),
            ],
            cx,
        );
        cx.spawn_in(win, async move |this, cx| {
            let Ok(choice @ 1..=3) = answer.await else {
                return;
            };
            let snapshot = cx
                .background_executor()
                .spawn(async move {
                    let scripts = (choice != 2).then(scripts::snapshot).transpose()?;
                    let worlds = (choice != 1).then(worlds::snapshot).transpose()?;
                    Ok::<_, anyhow::Error>((scripts, worlds))
                })
                .await;
            let _ = this.update_in(cx, |studio, win, cx| {
                if !self.current(studio) {
                    return;
                }
                match snapshot {
                    Ok((scripts, worlds)) => {
                        if let Some(settings) = &mut self.display.desktop {
                            settings.history = scripts.map(Arc::new);
                            settings.worlds = worlds.map(Arc::new);
                            self.confirm(jar, studio, win, cx);
                        }
                    }
                    Err(error) => {
                        studio.view_error(error);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}
