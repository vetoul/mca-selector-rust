//! Explicit Save updates only the script selected in this session.
//! Save As, world outputs and CLI operations always use new paths.
use super::validate_text;
use crate::write_progress::WriteProgress;
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::File,
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, ReplaceFileW,
};

pub fn script_path(path: &Path) -> bool {
    path.is_absolute()
        && path
            .file_name()
            .is_some_and(|name| !name.as_encoded_bytes().contains(&b':'))
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ["rhai", "groovy", "txt"]
                    .iter()
                    .any(|&allowed| ext.eq_ignore_ascii_case(allowed))
            })
}

// Keep a handle denying writes during the comparison. A competing rename
// remains possible, so also verify the actual backup after replacement.
fn current(path: &Path, expected: &str) -> Result<(File, String)> {
    let mut file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let info = file.metadata()?;
    ensure!(
        info.is_file() && !info.file_type().is_symlink() && !info.permissions().readonly(),
        "Expected a writable regular script file"
    );
    ensure!(
        info.len() <= 65539,
        "Script changed on disk. Use Save script as…"
    );
    let mut raw = String::new();
    (&mut file).take(65540).read_to_string(&mut raw)?;
    ensure!(
        raw.trim_start_matches('\u{feff}') == expected,
        "Script changed on disk. Use Save script as…"
    );
    Ok((file, raw))
}

pub fn replace_file(
    path: &Path,
    expected: &str,
    text: &str,
    progress: &WriteProgress,
) -> Result<()> {
    let _active = progress.begin()?;
    ensure!(script_path(path), "Expected a script file");
    validate_text(expected)?;
    validate_text(text)?;
    let parent = path.parent().context("Missing script directory")?;
    let (_guard, raw) = current(path, expected)?;
    let stage = tempfile::Builder::new()
        .prefix(".mca-script-")
        .tempdir_in(parent)?;
    let replacement = stage.path().join("new");
    let backup = stage.path().join("previous");
    {
        let mut file = File::create_new(&replacement)?;
        file.write_all(&raw.as_bytes()[..raw.len() - expected.len()])?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    // A rename can replace the path even while our first handle blocks writes.
    let (_last_guard, latest) = current(path, expected)?;
    ensure!(latest == raw, "Script changed on disk. Use Save script as…");
    progress.publishing()?;
    if let Err(error) = replace(path, &replacement, &backup) {
        if !matches!(backup.try_exists(), Ok(false)) {
            let dir = stage.keep();
            bail!(
                "Could not finish saving. Check the previous script in {} ({error})",
                dir.display()
            );
        }
        return Err(error.into());
    }
    // Never remove an unexpected revision, including on read errors.
    if !matches!(File::open(&backup).and_then(|f| {
        let mut bytes = Vec::new();
        f.take(65540).read_to_end(&mut bytes)?;
        Ok(bytes)
    }), Ok(bytes) if bytes == raw.as_bytes())
    {
        let dir = stage.keep();
        bail!(
            "Another editor changed this script during the save. Check the previous file in {}",
            dir.display()
        );
    }
    Ok(())
}

fn replace(path: &Path, replacement: &Path, backup: &Path) -> std::io::Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }
    let (dest, source, previous) = (wide(path), wide(replacement), wide(backup));
    // SAFETY: All paths were opened or created by std::fs (no embedded NULs).
    // The three terminated buffers outlive this synchronous call.
    if unsafe {
        ReplaceFileW(
            dest.as_ptr(),
            source.as_ptr(),
            previous.as_ptr(),
            0,
            ptr::null(),
            ptr::null(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn saving_preserves_encoding_and_refuses_external_changes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let old = "  // 雪\r\ntrue\r\n";
        let edit = "// こんにちは\r\nx > 0\r\n";
        for bom in ["", "\u{feff}"] {
            let file = dir.path().join("🌲.RHAI");
            fs::write(&file, format!("{bom}{old}"))?;
            let save = |before: &str, after: &str| {
                replace_file(&file, before, after, &WriteProgress::default())
            };
            save(old, edit)?;
            assert_eq!(fs::read_to_string(&file)?, format!("{bom}{edit}"));
            assert_eq!(fs::read_dir(dir.path())?.count(), 1);
            for invalid in ["", "\0", &"a".repeat(65537)] {
                assert!(save(edit, invalid).is_err());
            }
            assert!(save(old, "later").is_err());
            assert_eq!(fs::read_to_string(&file)?, format!("{bom}{edit}"));
            fs::write(&file, "outside edit")?;
            assert!(save(edit, old).is_err());
            assert_eq!(fs::read_to_string(&file)?, "outside edit");
            fs::remove_file(&file)?;
            assert!(save(edit, old).is_err());
            assert!(!file.exists());
        }
        for name in ["level.dat", "r.0.0.mca", "data.nbt", "file", "session.lock"] {
            let path = dir.path().join(name);
            fs::write(&path, old)?;
            assert!(replace_file(&path, old, edit, &WriteProgress::default()).is_err());
            assert_eq!(fs::read_to_string(&path)?, old);
        }
        Ok(())
    }
}
