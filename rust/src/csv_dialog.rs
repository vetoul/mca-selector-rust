//! Ask once, after binding an existing selection to an open file handle.
//! The generic Save dialog prompts before returning a path, too early to
//! distinguish the approved file from a later arrival at that path.
use super::tr;
use anyhow::{Result, bail};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::ERROR_CANCELLED,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
        UI::{
            Shell::{
                Common::COMDLG_FILTERSPEC, FOS_FORCEFILESYSTEM, FOS_NODEREFERENCELINKS,
                FOS_NOTESTFILECREATE, FOS_OVERWRITEPROMPT, FileSaveDialog, IFileSaveDialog,
                SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                IDCANCEL, IDOK, MB_DEFBUTTON2, MB_ICONWARNING, MB_OKCANCEL, MessageBoxW,
            },
        },
    },
    core::{HSTRING, w},
};

pub(super) fn choose() -> Result<Option<PathBuf>> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: Created only after successful initialization on this thread.
            unsafe { CoUninitialize() }
        }
    }
    // SAFETY: This synchronous dialog runs on its own worker. All COM
    // objects drop before the apartment, and the result is copied before
    // freeing its shell-allocated, null-terminated path.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            (dialog.GetOptions()? & !FOS_OVERWRITEPROMPT)
                | FOS_FORCEFILESYSTEM
                | FOS_NODEREFERENCELINKS
                | FOS_NOTESTFILECREATE,
        )?;
        dialog.SetTitle(&HSTRING::from(tr("Save CSV")))?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("MCA Selector CSV"),
            pszSpec: w!("*.csv"),
        }])?;
        dialog.SetDefaultExtension(w!("csv"))?;
        dialog.SetFileName(w!("selection.csv"))?;
        if let Err(error) = dialog.Show(None) {
            if error.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(None);
            }
            return Err(error.into());
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let value = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(value.into()))
    }
}

pub(super) fn confirm(path: &Path) -> Result<bool> {
    let title = HSTRING::from(tr("Replace selection CSV?"));
    let file = HSTRING::from(path.as_os_str());
    // SAFETY: Both strings remain valid throughout this synchronous prompt.
    match unsafe {
        MessageBoxW(
            None,
            &file,
            &title,
            MB_ICONWARNING | MB_OKCANCEL | MB_DEFBUTTON2,
        )
    } {
        IDOK => Ok(true),
        IDCANCEL => Ok(false),
        _ => bail!("Could not confirm CSV replacement"),
    }
}
