//! Drive real GPUI save jobs on an isolated Windows desktop. The Python
//! driver accepts only the expected dialogs and checks each result on disk.
use super::{
    compact_layout::{compact_async, wait_for_single_tile},
    *,
};
use anyhow::{Result, ensure};
use std::{fs, path::Path};

#[test]
#[ignore = "requires Windows GPU, Python, nbtlib and a private desktop for native file dialogs"]
fn save_and_reopen_selection_then_export_trim_and_swap() -> Result<()> {
    let Some(dir) = std::env::var_os("MCA_SELECTOR_DIALOG_DESKTOP") else {
        let driver = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/verify_dialogs.py");
        let result = std::process::Command::new("python")
            .args(["-B", "-X", "utf8"])
            .arg(driver)
            .arg(std::env::current_exe()?)
            .arg("--writes")
            .status()?;
        ensure!(result.success(), "File workflow failed: {result}");
        return Ok(());
    };
    let root = PathBuf::from(&dir);
    ensure!(std::env::current_dir()? == root);
    ensure!(std::env::var_os("LOCALAPPDATA").as_ref() == Some(&dir));
    let source = root.join("source");
    mca_selector::fixture::generate(&source, 1, false)?;
    let region = source.join("region/r.0.0.mca");
    let original = fs::read(&region)?;
    let metadata = fs::read(source.join("level.dat"))?;
    let world = Arc::new(World::open(&source)?);
    compact_async(None, async move |cx, handle, _| {
        let mut selected = Selection::default();
        selected.set(1, 2, true);
        selected.set(2, 2, true);
        cx.update_window(handle, |root, _, cx| {
            root.downcast::<Studio>().unwrap().update(cx, |s, _| {
                ui_language::set(0);
                s.enter_dimension(Ok(None));
                s.accept_index(world.clone());
                s.map.java_keys = true;
                s.change(selected.clone());
            });
        })?;
        wait_for_single_tile(cx, handle).await?;
        for key in [
            "ctrl-e",
            "ctrl-i",
            "ctrl-shift-e",
            "ctrl-d",
            "ctrl-m",
            "ctrl-p",
        ] {
            cx.update_window(handle, |root, window, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                if key == "ctrl-e" {
                    ensure!(studio.read(cx).unsaved_selection());
                }
                if key == "ctrl-i" {
                    window.dispatch_keystroke(Keystroke::parse("ctrl-l")?, cx);
                    ensure!(studio.read(cx).count == 0);
                }
                window.dispatch_keystroke(Keystroke::parse(key)?, cx);
                let state = studio.read(cx);
                ensure!(state.busy, "{key} did not start");
                ensure!(state.writing.is_some() == (key != "ctrl-i"));
                ensure!(state.scan.is_some() == (key == "ctrl-i"));
                Ok(())
            })??;
            wait_for_single_tile(cx, handle).await?;
            cx.update_window(handle, |root, _, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                let state = studio.read(cx);
                ensure!(
                    !state.error && state.status != "Ready",
                    "{key}: {}",
                    state.status
                );
                ensure!(state.writing.is_none() && state.scan.is_none());
                ensure!(state.world.as_ref().is_some_and(|w| Arc::ptr_eq(w, &world)));
                ensure!(*state.selected == selected && state.count == 2, "{key}");
                ensure!(!state.unsaved_selection(), "{key}");
                Ok(())
            })??;
            eprintln!("Completed {key} with the expected selection");
        }
        Ok(())
    })?;
    ensure!(original == fs::read(region)?);
    ensure!(metadata == fs::read(source.join("level.dat"))?);
    fs::File::create_new(root.join("completed"))?;
    Ok(())
}
