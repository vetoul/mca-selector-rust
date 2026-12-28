use anyhow::Result;
use std::{fs, path::Path, process::Command};

fn importer(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mca-selector"));
    cmd.current_dir(dir)
        .args(["-m", "importTranslations", "--import-file", "updates.txt"]);
    cmd
}

#[test]
fn import_creates_only_selected_catalogs_and_leaves_existing_files_intact() -> Result<()> {
    let work = tempfile::tempdir()?;
    let dir = work.path();
    fs::write(
        dir.join("updates.txt"),
        "\u{feff}ja_JP\r\nstatus.region;雪; 氷\r\nstatus.block;one\\ntwo\r\nstatus.chunk;\r\nen_GB\nmenu.selection.defragment_regions;Compact\n",
    )?;
    let run = importer(dir).args(["-o", "new folder"]).output()?;
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8(run.stdout)?,
        "status.region;雪; 氷\nstatus.block;one\\ntwo\nstatus.chunk;\nmenu.selection.defragment_regions;Compact\n"
    );
    let out = dir.join("new folder");
    assert_eq!(fs::read_dir(&out)?.count(), 2);
    let ja = fs::read_to_string(out.join("ja_JP.txt"))?;
    assert!(ja.starts_with("status.region;雪; 氷\nstatus.chunk;\nstatus.block;one\\ntwo\n"));
    assert_eq!(ja.lines().count(), 221);
    assert!(!ja.ends_with('\n'));
    let en = fs::read_to_string(out.join("en_GB.txt"))?;
    assert!(en.contains("\nmenu.selection.defragment_regions;Compact\n"));
    assert!(en.starts_with("status.region;region\n"));
    assert!(!dir.join("src").exists());
    let run = importer(dir).output()?;
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let default_path = dir.join("src/main/resources/lang/ja_JP.txt");
    assert_eq!(fs::read_to_string(&default_path)?, ja);
    fs::write(&default_path, "user changes")?;
    let run = importer(dir).output()?;
    assert!(!run.status.success());
    assert!(run.stdout.is_empty());
    assert_eq!(fs::read_to_string(default_path)?, "user changes");
    Ok(())
}

#[test]
fn invalid_batches_never_publish_partial_results() -> Result<()> {
    let work = tempfile::tempdir()?;
    let dir = work.path();
    for (batch, diagnostic) in [
        ("  \r\n", "No translation locales"),
        ("status.region;Region", "line 1"),
        ("en_GB\nstatus.region;ok\n\nfr_FR\ntypo;value", "line 5"),
        ("en_GB\nstatus.region;ok\nzz_ZZ", "line 3"),
        ("en_GB\n../test", "line 2"),
        ("en_GB\nstatus.region", "line 2"),
    ] {
        fs::write(dir.join("updates.txt"), batch)?;
        let run = importer(dir).output()?;
        assert!(!run.status.success() && run.stdout.is_empty());
        let error = String::from_utf8_lossy(&run.stderr);
        assert!(error.contains(diagnostic), "{error}");
        assert!(!dir.join("src").exists());
    }
    fs::write(dir.join("updates.txt"), b"en_GB\nstatus.region;\xff")?;
    assert!(!importer(dir).args(["-o", "out"]).output()?.status.success());
    assert!(!dir.join("out").exists());
    Ok(())
}

#[test]
fn import_file_is_required_and_scoped_to_import_mode() -> Result<()> {
    let work = tempfile::tempdir()?;
    for args in [
        &["-m", "importTranslations"][..],
        &["-m", "printTranslationKeys", "--import-file", "updates.txt"],
        &[
            "-m",
            "importTranslations",
            "--import-file",
            "updates.txt",
            "--locale",
            "en_GB",
        ],
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_mca-selector"))
            .current_dir(work.path())
            .args(args)
            .output()?;
        assert!(!run.status.success());
        assert!(String::from_utf8_lossy(&run.stderr).contains("--import-file"));
    }
    Ok(())
}
