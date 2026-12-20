//! Copy through the platform API on Windows to keep file attributes and
//! alternate streams. Large auxiliary files can belong to other dimensions,
//! backups and mod data, so poll for cancellation inside each copy as well.
use crate::write_progress::WriteProgress;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

const MIB: u64 = 1024 * 1024;

struct Copy<'a> {
    progress: &'a WriteProgress,
    reported: AtomicUsize,
    total: usize,
}

impl Copy<'_> {
    fn transferred(&self, bytes: u64) -> bool {
        if self.total != 0 {
            let count = ((bytes / MIB) as usize).min(self.total);
            let old = self.reported.fetch_max(count, Ordering::Relaxed);
            if count > old {
                self.progress.advance(count - old);
            }
        }
        !self.progress.cancelled()
    }
}

pub(crate) fn auxiliary(src: &Path, dst: &Path, progress: &WriteProgress) -> Result<()> {
    copy(src, dst, progress, true)
}
pub(crate) fn external(src: &Path, dst: &Path, progress: &WriteProgress) -> Result<()> {
    copy(src, dst, progress, false)
}

fn copy(src: &Path, dst: &Path, progress: &WriteProgress, show_size: bool) -> Result<()> {
    progress.check()?;
    let before = fs::symlink_metadata(src)?;
    ensure!(before.is_file(), "Expected a file at {}", src.display());
    // Only serial auxiliary copies own the progress display. Sidecars
    // may be copied concurrently and must not reset the layer counter.
    let total = if show_size && before.len() >= 16 * MIB {
        let total = usize::try_from(before.len().div_ceil(MIB))?;
        progress.layer("MiB", total)?;
        total
    } else {
        0
    };
    let state = Copy {
        progress,
        total,
        reported: AtomicUsize::new(0),
    };
    let result = transfer(src, dst, &state);
    progress.check()?;
    result.with_context(|| format!("Copying {}", src.display()))?;
    let after = fs::symlink_metadata(src)?;
    ensure!(
        before.len() == after.len()
            && before.modified()? == after.modified()?
            && after.is_file()
            && fs::metadata(dst)?.len() == before.len(),
        "File changed during copy: {}",
        src.display()
    );
    if total != 0 {
        progress.advance(total.saturating_sub(state.reported.load(Ordering::Relaxed)));
    }
    Ok(())
}

#[cfg(windows)]
fn transfer(src: &Path, dst: &Path, state: &Copy) -> Result<()> {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            COPY_FILE_FAIL_IF_EXISTS, CopyFileExW, PROGRESS_CANCEL, PROGRESS_CONTINUE,
        },
    };

    // https://learn.microsoft.com/windows/win32/api/winbase/nc-winbase-lpprogress_routine
    unsafe extern "system" fn report(
        _: i64,
        transferred: i64,
        _: i64,
        _: i64,
        _: u32,
        _: u32,
        _: HANDLE,
        _: HANDLE,
        data: *const c_void,
    ) -> u32 {
        // SAFETY: the synchronous CopyFileExW call below passes this immutable
        // reference as its context. No callback retains it after returning.
        let state = unsafe { &*data.cast::<Copy>() };
        if state.transferred(transferred.max(0) as u64) {
            PROGRESS_CONTINUE
        } else {
            PROGRESS_CANCEL
        }
    }

    fn wide(path: &Path) -> Result<Vec<u16>> {
        let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
        ensure!(!name.contains(&0), "Invalid file name");
        name.push(0);
        Ok(name)
    }
    let from = wide(src)?;
    let to = wide(dst)?;
    // SAFETY: both buffers are NUL-terminated UTF-16, all three references
    // live across the call, and the optional cancellation pointer is unused.
    let ok = unsafe {
        CopyFileExW(
            from.as_ptr(),
            to.as_ptr(),
            Some(report),
            ptr::from_ref(state).cast(),
            ptr::null_mut(),
            COPY_FILE_FAIL_IF_EXISTS,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn transfer(src: &Path, dst: &Path, state: &Copy) -> Result<()> {
    use std::io::{Read, Write};
    let mut input = fs::File::open(src)?;
    let mut output = fs::File::create_new(dst)?;
    let meta = input.metadata()?;
    let mut transferred = 0;
    let mut buffer = vec![0; meta.len().clamp(1, MIB) as usize];
    while transferred < meta.len() {
        let size = (meta.len() - transferred).min(MIB) as usize;
        input.read_exact(&mut buffer[..size])?;
        output.write_all(&buffer[..size])?;
        transferred += size as u64;
        if !state.transferred(transferred) {
            state.progress.check()?;
        }
    }
    output.set_modified(meta.modified()?)?;
    output.set_permissions(meta.permissions())?;
    Ok(())
}
