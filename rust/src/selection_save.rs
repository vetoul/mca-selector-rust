//! Windows desktop selection replacement. A new path still uses the
//! no-clobber writer shared with the CLI.
use super::{CsvRows, Selection, WriteProgress};
use anyhow::{Context, Result, bail, ensure};
use same_file::Handle;
use std::{
    fs::File,
    io::{BufReader, BufWriter},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, GetFileInformationByHandle,
};

// Deny concurrent writers. Windows replacement needs delete sharing, so
// retain the handle and verify the object moved to the backup as well.
fn open_original(path: &Path) -> Result<Handle> {
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns this live handle and info is writable for the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        meta.is_file()
            && !meta.permissions().readonly()
            && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && info.nNumberOfLinks == 1,
        "Expected a writable selection CSV without links"
    );
    Ok(Handle::from_file(file)?)
}

impl Selection {
    /// Ask about an existing selection only after opening and validating it.
    /// False means the user declined and no output was published.
    pub fn save_csv_with_confirmation(
        &self,
        path: &Path,
        progress: &WriteProgress,
        confirm: impl FnOnce(&Path) -> Result<bool>,
    ) -> Result<bool> {
        ensure!(
            path.is_absolute()
                && path
                    .file_name()
                    .is_some_and(|s| !s.as_encoded_bytes().contains(&b':'))
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("csv")),
            "Choose a .csv file"
        );
        if !path.try_exists()? {
            self.save_csv(path, progress)?;
            return Ok(true);
        }

        let _active = progress.begin()?;
        let original = open_original(path)?;
        let mut rows = CsvRows::new(BufReader::new(original.as_file()));
        while rows
            .next_row(Some(progress))
            .context("Expected an MCA Selector CSV")?
            .is_some()
        {
            if rows.line_no.is_multiple_of(4096) {
                progress.check()?;
            }
        }
        progress.check()?;
        if !confirm(path)? {
            return Ok(false);
        }
        progress.layer("CSV", self.regions.len())?;
        let parent = path.parent().context("Missing CSV directory")?;
        let stage = tempfile::Builder::new()
            .prefix(".mca-selection-")
            .tempdir_in(parent)?;
        let replacement = stage.path().join("new.csv");
        let backup = stage.path().join("previous.csv");
        {
            let file = File::create_new(&replacement)?;
            self.write_rows(BufWriter::new(&file), Some(progress))?;
            file.sync_all()?;
        }
        ensure!(
            open_original(path)? == original,
            "Selection CSV changed while saving"
        );
        progress.publishing()?;
        if let Err(error) = crate::write_progress::replace(path, &replacement, &backup) {
            if !matches!(backup.try_exists(), Ok(false)) {
                let dir = stage.keep();
                bail!(
                    "Could not finish saving. Check the previous CSV in {} ({error})",
                    dir.display()
                );
            }
            return Err(error.into());
        }
        if !open_original(&backup).is_ok_and(|saved| saved == original) {
            let dir = stage.keep();
            bail!(
                "Selection CSV changed while saving. Check the previous file in {}",
                dir.display()
            );
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn sample() -> Selection {
        let mut selection = Selection::default();
        selection.set(-3, 134, true);
        selection.set(27, 16, true);
        selection
    }

    #[test]
    fn csv_replace_requires_approval_and_leaves_cli_exclusive() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Îles 休.CSV");
        let mut next = sample();
        assert!(
            next.save_csv_with_confirmation(&path, &WriteProgress::default(), |_| panic!(
                "new file"
            ))?
        );
        let old = fs::read(&path)?;
        next.inverted = true;
        assert!(!next.save_csv_with_confirmation(&path, &WriteProgress::default(), |_| Ok(false))?);
        assert!(next.save_csv(&path, &WriteProgress::default()).is_err());
        assert_eq!(fs::read(&path)?, old);
        let progress = WriteProgress::default();
        assert!(next.save_csv_with_confirmation(&path, &progress, |shown| {
            assert_eq!(shown, path);
            Ok(true)
        })?);
        assert_eq!(Selection::load(&path)?, next);
        assert!(!progress.cancel());
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn csv_replace_refuses_unrelated_files_links_and_another_editors_revision() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("selection.csv");
        let next = sample();
        let reject = |file: &Path| {
            assert!(
                next.save_csv_with_confirmation(file, &WriteProgress::default(), |_| panic!(
                    "invalid destination"
                ))
                .is_err()
            );
        };
        for (name, bytes) in [
            ("level.dat", "0;0\n"),
            ("other.csv", "a,b,c\n"),
            ("broken.csv", "0;0;64;1\n"),
        ] {
            let file = dir.path().join(name);
            fs::write(&file, bytes)?;
            reject(&file);
            assert_eq!(fs::read_to_string(file)?, bytes);
        }
        let old = "\u{feff}inverted\r\n-1;0\r\n";
        fs::write(&path, old)?;
        let link = dir.path().join("link.csv");
        fs::hard_link(&path, &link)?;
        reject(&link);
        fs::remove_file(link)?;
        let renamed = dir.path().join("renamed.csv");
        let result = next.save_csv_with_confirmation(&path, &WriteProgress::default(), |p| {
            assert!(File::options().write(true).open(p).is_err());
            fs::rename(p, &renamed)?;
            fs::write(p, "1;1\n")?;
            Ok(true)
        });
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("changed while saving")
        );
        assert_eq!(fs::read_to_string(renamed)?, old);
        assert_eq!(fs::read_to_string(&path)?, "1;1\n");
        Ok(())
    }
}
