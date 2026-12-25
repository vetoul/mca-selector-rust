//! Publish a completed directory on the same volume as its staging area.
use anyhow::{Context, Result};
use std::{io, path::Path};

/// Move a staged directory to a new name. On Windows the destination check
/// and rename are a single operation, including on every retry.
pub fn publish_directory(staged: tempfile::TempDir, to: &Path) -> Result<()> {
    move_directory(staged.path(), to)?;
    // The staging name is free again. Don't remove a new arrival on drop.
    let _ = staged.keep();
    Ok(())
}

pub(crate) fn move_directory(from: &Path, to: &Path) -> Result<()> {
    #[cfg(windows)]
    let result = move_new(from, to, std::thread::sleep);
    #[cfg(not(windows))]
    let result = match std::fs::symlink_metadata(to) {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::rename(from, to),
        Err(e) => Err(e),
    };
    result.with_context(|| format!("publishing {}", to.display()))
}

#[cfg(windows)]
fn move_new(from: &Path, to: &Path, mut wait: impl FnMut(std::time::Duration)) -> io::Result<()> {
    use std::{os::windows::ffi::OsStrExt, time::Duration};
    use windows_sys::Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION},
        Storage::FileSystem::MoveFileExW,
    };

    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut path = std::path::absolute(path)?;
        // A new destination cannot itself be canonicalized. Obtain the
        // extended-length prefix from its existing parent for long paths.
        if path.as_os_str().len() >= 248
            && let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        {
            path = parent.canonicalize()?.join(name);
        }
        let mut units: Vec<_> = path.as_os_str().encode_wide().collect();
        if units.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        units.push(0);
        Ok(units)
    }

    let (from, to) = (wide(from)?, wide(to)?);
    let mut delays = [10, 20, 40, 80, 160, 160, 160].into_iter();
    loop {
        // SAFETY: both terminated UTF-16 buffers live through the call.
        // Flags zero forbids replacement and cross-volume copying.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        // An open child can deny the directory move with ACCESS_DENIED.
        // Bound total requested sleep to 630 ms even for permanent denials.
        if matches!(
            error.raw_os_error().map(|code| code as u32),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
        ) && let Some(ms) = delays.next()
        {
            wait(Duration::from_millis(ms));
        } else {
            return Err(error);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{fs, os::windows::fs::OpenOptionsExt, time::Duration};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    fn lock(path: &Path) -> io::Result<fs::File> {
        fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
    }

    #[test]
    fn open_child_or_directory_can_be_released_during_publication() -> Result<()> {
        for child in [true, false] {
            let tmp = tempfile::tempdir()?;
            let stage = tmp.path().join("stage");
            let target = tmp.path().join("雪 🌲");
            fs::create_dir(&stage)?;
            let file = stage.join("r.0.0.mca");
            fs::write(&file, b"staged")?;
            let mut guard = Some(lock(if child { &file } else { &stage })?);
            move_new(&stage, &target, |_| {
                drop(guard.take());
            })?;
            assert!(guard.is_none());
            assert!(!stage.exists());
            assert_eq!(fs::read(target.join("r.0.0.mca"))?, b"staged");
        }
        Ok(())
    }

    #[test]
    fn a_file_or_directory_arriving_during_retry_wins() -> Result<()> {
        for directory in [true, false] {
            let tmp = tempfile::tempdir()?;
            let stage = tmp.path().join("stage");
            let target = tmp.path().join("copy");
            fs::create_dir(&stage)?;
            fs::write(stage.join("ours"), b"staged")?;
            let mut guard = Some(lock(&stage)?);
            let error = move_new(&stage, &target, |_| {
                drop(guard.take().expect("a collision must stop retries"));
                if directory {
                    fs::create_dir(&target).unwrap();
                } else {
                    fs::write(&target, b"other").unwrap();
                }
            })
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(stage.join("ours"))?, b"staged");
            if directory {
                assert_eq!(fs::read_dir(&target)?.count(), 0);
            } else {
                assert_eq!(fs::read(&target)?, b"other");
            }
        }
        Ok(())
    }

    #[test]
    fn persistent_lock_is_bounded_and_missing_source_never_waits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let stage = tmp.path().join("stage");
        let target = tmp.path().join("copy");
        let missing = move_new(&stage, &target, |_| panic!("missing source")).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        fs::create_dir(&stage)?;
        let _guard = lock(&stage)?;
        let mut waited = Duration::ZERO;
        assert!(move_new(&stage, &target, |delay| waited += delay).is_err());
        assert_eq!(waited, Duration::from_millis(630));
        assert!(stage.is_dir());
        assert!(!target.exists());
        Ok(())
    }

    #[test]
    fn long_unicode_paths_and_invalid_names() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("a".repeat(150)).join("b".repeat(150));
        fs::create_dir_all(&root)?;
        let stage = root.join("stage");
        fs::create_dir(&stage)?;
        assert!(move_directory(&stage, &root.join("copy\0other")).is_err());
        let target = root.join("copy 🌍");
        assert!(!root.join("copy").exists());
        move_directory(&stage, &target)?;
        assert!(target.is_dir());
        assert!(!stage.exists());
        Ok(())
    }
}
