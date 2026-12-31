//! Drive real GPUI save jobs on an isolated Windows desktop. The Python
//! driver accepts only the expected dialogs and checks each result on disk.
use super::{
    compact_layout::{compact_async, wait_for_single_tile},
    *,
};
use anyhow::{Result, ensure};
use mca_selector::region::{Writer, encode};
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
    // The terrain ends at X=31. Leave X=32 vacant for the move and
    // create entity records without terrain in the next three positions.
    fs::create_dir(source.join("entities"))?;
    let entities = source.join("entities/r.1.0.mca");
    let mut writer = Writer::create(&entities)?;
    for x in 33..=35 {
        let data = fastnbt::nbt!({"DataVersion":3465, "Position":[I;x,0], "Entities":[]});
        writer.push(
            (x - 32) as usize,
            x as u32,
            &encode(&fastnbt::to_bytes(&data)?)?,
        )?;
    }
    writer.finish()?;
    let original_entities = fs::read(&entities)?;
    let world = Arc::new(World::open(&source)?);
    compact_async(None, async move |cx, handle, _| {
        let mut selected = Selection::default();
        selected.set(1, 2, true);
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
        for (key, cancel, positions) in [
            ("ctrl-e", false, None),
            ("ctrl-s", true, None),
            ("ctrl-s", false, None),
            ("ctrl-i", false, None),
            ("ctrl-shift-e", false, None),
            ("ctrl-d", false, None),
            ("ctrl-m", false, None),
            ("ctrl-p", false, None),
            ("ctrl-m", false, Some([31, 32])),
            ("ctrl-shift-e", false, Some([33, 34])),
            ("ctrl-d", false, Some([33, 34])),
        ] {
            cx.update_window(handle, |root, window, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                if let Some(xs) = positions {
                    selected = Selection::default();
                    for x in xs {
                        selected.set(x, 0, true);
                    }
                    studio.update(cx, |s, _| s.change(selected.clone()));
                } else if cancel {
                    selected.set(2, 2, true);
                    studio.update(cx, |s, _| s.change(selected.clone()));
                }
                if matches!(key, "ctrl-e" | "ctrl-s") {
                    ensure!(studio.read(cx).unsaved_selection());
                }
                if key == "ctrl-i" {
                    window.dispatch_keystroke(Keystroke::parse("ctrl-l")?, cx);
                    ensure!(studio.read(cx).selected.is_empty());
                    studio.update(cx, |s, _| s.filter.mode = Combine::Subtract);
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
                    !state.error && (state.status == "Ready") == cancel,
                    "{key}: {}",
                    state.status
                );
                ensure!(state.writing.is_none() && state.scan.is_none());
                ensure!(state.world.as_ref().is_some_and(|w| Arc::ptr_eq(w, &world)));
                let count = match positions {
                    Some([31, 32]) => 1,
                    Some(_) => 0,
                    None if key == "ctrl-e" => 1,
                    None => 2,
                };
                ensure!(*state.selected == selected && state.count == count, "{key}");
                ensure!(
                    state.unsaved_selection() == (cancel || positions.is_some()),
                    "{key}"
                );
                if key == "ctrl-i" {
                    ensure!(state.filter.mode == Combine::Subtract);
                }
                Ok(())
            })??;
            eprintln!("Completed {key} with the expected selection");
        }
        Ok(())
    })?;
    ensure!(original == fs::read(region)?);
    ensure!(original_entities == fs::read(entities)?);
    ensure!(metadata == fs::read(source.join("level.dat"))?);
    fs::File::create_new(root.join("completed"))?;
    Ok(())
}
