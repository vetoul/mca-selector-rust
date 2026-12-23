//! Keep the normal rectangle even when closing a maximized window.
//! Store logical coordinates relative to the display, never a transient
//! HMONITOR or absolute device pixels.
use super::Defaults;
use gpui::{
    App, Bounds, Pixels, PlatformDisplay, Window, WindowBounds, WindowOptions, point, px, size,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub(super) const KEY: &str = "window-v1";
const MIN_WIDTH: f32 = 880.;
const MIN_HEIGHT: f32 = 680.;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Placement {
    display: String,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    maximized: bool,
}

fn workspace(display: &dyn PlatformDisplay) -> Bounds<Pixels> {
    let work = display.visible_bounds();
    // GPUI's Windows backend round-trips WINDOWPLACEMENT. The workspace
    // already excludes a taskbar at the top or left. Adding its offset
    // again would move the window down or right on every launch.
    #[cfg(windows)]
    let work = Bounds::new(display.bounds().origin, work.size);
    work
}

fn identifier(display: &dyn PlatformDisplay) -> Option<String> {
    display.uuid().ok().map(|id| id.to_string())
}

impl Placement {
    fn capture(window: &Window, cx: &App) -> Option<Self> {
        let display = window.display(cx)?;
        let work = workspace(display.as_ref());
        let state = window.window_bounds();
        let bounds = state.get_bounds();
        let offset = bounds.origin - work.origin;
        Some(Self {
            display: identifier(display.as_ref())?,
            x: offset.x.as_f32(),
            y: offset.y.as_f32(),
            width: bounds.size.width.as_f32(),
            height: bounds.size.height.as_f32(),
            maximized: matches!(state, WindowBounds::Maximized(_)),
        })
    }

    #[cfg(test)]
    fn load(db: &Path) -> Option<Self> {
        Self::parse(super::Snapshot::read(db).ok()?.window.as_deref()?)
    }

    fn parse(json: &str) -> Option<Self> {
        let p: Self = serde_json::from_str(json).ok()?;
        (!p.display.is_empty()
            && p.width > 0.
            && p.height > 0.
            && [p.x, p.y, p.width, p.height]
                .into_iter()
                .all(f32::is_finite))
        .then_some(p)
    }

    fn save(&self, db: &Path) -> anyhow::Result<()> {
        Defaults::store(db, KEY, &serde_json::to_string(self)?)
    }
}

// Keep room for the native frame and caption. A smaller work area can
// result from unplugging a display, increasing DPI or moving a taskbar.
fn fit(work: Bounds<Pixels>, saved: Option<&Placement>) -> WindowBounds {
    let w = work.size.width.as_f32();
    let h = work.size.height.as_f32();
    let available_w = w - 16.;
    let available_h = h - 48.;
    let width = saved
        .map_or(1280., |p| p.width)
        .min(available_w)
        .max(MIN_WIDTH);
    let height = saved
        .map_or(820., |p| p.height)
        .min(available_h)
        .max(MIN_HEIGHT);
    let x = saved
        .map_or((w - width) / 2., |p| p.x)
        .clamp(8., (w - width - 8.).max(8.));
    let y = saved
        .map_or((h - height) / 2., |p| p.y)
        .clamp(24., (h - height - 24.).max(24.));
    let bounds = Bounds::new(
        work.origin + point(px(x), px(y)),
        size(px(width), px(height)),
    );
    if saved.is_some_and(|p| p.maximized) || available_w < MIN_WIDTH || available_h < MIN_HEIGHT {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

pub(crate) fn options(cx: &App, window: Option<&str>) -> WindowOptions {
    let saved = window.and_then(Placement::parse);
    let matched = saved.as_ref().and_then(|p| {
        cx.displays()
            .into_iter()
            .find(|d| identifier(d.as_ref()).as_ref() == Some(&p.display))
    });
    let location = matched.as_ref().and(saved.as_ref());
    let primary = cx.primary_display();
    let display = matched.as_ref().or(primary.as_ref());
    WindowOptions {
        display_id: display.map(|d| d.id()),
        window_bounds: display.map(|d| fit(workspace(d.as_ref()), location)),
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        ..Default::default()
    }
}

/// Only arm the write after the save and discard guards accept closing.
/// No settings I/O during a drag or resize, or while a prompt is open.
pub(crate) fn remember(window: &Window, cx: &App) {
    let Some(placement) = Placement::capture(window, cx) else {
        return;
    };
    cx.on_app_quit(move |cx| {
        let p = placement.clone();
        cx.background_executor().spawn(async move {
            if let Err(err) = Defaults::path().and_then(|db| p.save(&db)) {
                eprintln!("Could not remember window placement: {err:#}");
            }
        })
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> Placement {
        Placement {
            display: "secondary".into(),
            x: 372.,
            y: 100.,
            width: 1032.,
            height: 740.,
            maximized: false,
        }
    }

    #[test]
    fn normal_bounds_follow_the_display_and_survive_maximization() {
        let mut p = saved();
        let frame = |x, y| Bounds::new(point(px(x), px(y)), size(px(1680.), px(980.)));
        let bounds = fit(frame(-1680., -240.), Some(&p));
        assert!(matches!(bounds, WindowBounds::Windowed(_)));
        assert_eq!(bounds.get_bounds().origin, point(px(-1308.), px(-140.)));
        p.maximized = true;
        let moved = fit(frame(1920., 10.), Some(&p));
        assert!(matches!(moved, WindowBounds::Maximized(_)));
        assert_eq!(moved.get_bounds().origin, point(px(2292.), px(110.)));
        assert_eq!(bounds.get_bounds().size, moved.get_bounds().size);
    }

    #[test]
    fn smaller_work_areas_keep_the_caption_visible() {
        let mut p = saved();
        p.x = f32::MAX;
        p.y = -1e12;
        p.height = 2000.;
        p.width = 5.;
        let mut area = Bounds::new(point(px(-1240.), px(70.)), size(px(1240.), px(812.)));
        let b = fit(area, Some(&p)).get_bounds();
        assert_eq!(b.origin, point(px(-888.), px(94.)));
        assert_eq!(b.size, size(px(MIN_WIDTH), px(764.)));
        area.size.height = px(700.);
        assert!(matches!(fit(area, Some(&p)), WindowBounds::Maximized(_)));
        area.size = size(px(1920.), px(1040.));
        let fresh = fit(area, None).get_bounds();
        assert_eq!(fresh.center(), area.center());
        assert_eq!(fresh.size, size(px(1280.), px(820.)));
    }

    #[test]
    fn settings_ignore_invalid_placements_and_preserve_other_preferences() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("settings.sqlite");
        assert!(Placement::load(&db).is_none());
        assert!(!db.exists());
        Defaults::store(&db, "desktop-timing", "1")?;
        let mut p = saved();
        p.save(&db)?;
        assert_eq!(Placement::load(&db).as_ref(), Some(&p));
        p.height = -1.;
        p.save(&db)?;
        assert!(Placement::load(&db).is_none());
        for body in ["bad json", "{}", &" ".repeat(513)] {
            Defaults::store(&db, KEY, body)?;
            assert!(Placement::load(&db).is_none());
        }
        assert!(super::super::Snapshot::read(&db)?.timing);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires Windows and a GPU for hidden GPUI windows"]
    fn placement_on_clean_exit() -> anyhow::Result<()> {
        use crate::desktop::{Studio, compact_layout::compact_async};
        use anyhow::{Context, ensure};
        use gpui::AppContext;

        const CHILD: &str = "MCA_SELECTOR_WINDOW_TEST_CHILD";
        let Ok(pass) = std::env::var(CHILD) else {
            let temp = tempfile::tempdir()?;
            for stage in ["close", "reopen"] {
                let status = std::process::Command::new(std::env::current_exe()?)
                    .args([
                        "--exact",
                        "desktop::preferences::placement::tests::placement_on_clean_exit",
                        "--ignored",
                        "--nocapture",
                    ])
                    .env(CHILD, stage)
                    .env("LOCALAPPDATA", temp.path())
                    .status()?;
                ensure!(status.success());
            }
            ensure!(temp.path().join("MCA Selector/settings.sqlite").is_file());
            return Ok(());
        };
        let db = Defaults::path()?;
        let (send, receive) = std::sync::mpsc::channel();
        compact_async("MCA_SELECTOR_WINDOW_FRAMES", async move |cx, handle, _| {
            cx.update_window(handle, |root, window, cx| -> anyhow::Result<()> {
                let db = Defaults::path()?;
                let before = Placement::capture(window, cx).context("No display")?;
                if pass == "reopen" {
                    let saved = Placement::load(&db).context("Placement was not persisted")?;
                    let opts = options(cx, super::super::Snapshot::read(&db)?.window.as_deref());
                    let d = window.display(cx).context("Monitor unavailable")?;
                    ensure!(opts.display_id == Some(d.id()));
                    ensure!(
                        opts.window_bounds.unwrap().get_bounds()
                            == fit(workspace(d.as_ref()), Some(&saved)).get_bounds()
                    );
                    let missing = Placement {
                        display: "unplugged".into(),
                        maximized: true,
                        ..saved
                    };
                    missing.save(&db)?;
                    let fallback =
                        options(cx, super::super::Snapshot::read(&db)?.window.as_deref());
                    let primary = cx.primary_display().context("No primary display")?;
                    ensure!(fallback.display_id == Some(primary.id()));
                    ensure!(
                        fallback.window_bounds.unwrap().get_bounds()
                            == fit(workspace(primary.as_ref()), None).get_bounds()
                    );
                } else {
                    ensure!(!db.exists(), "Resize wrote to settings");
                }
                send.send(before)?;
                root.downcast::<Studio>()
                    .unwrap()
                    .update(cx, |_, cx| Studio::quit(window, cx));
                Ok(())
            })??;
            Ok(())
        })?;
        let before = receive.try_recv()?;
        println!("Normal window size {} × {}", before.width, before.height);
        ensure!(Placement::load(&db).as_ref() == Some(&before));
        Ok(())
    }
}
