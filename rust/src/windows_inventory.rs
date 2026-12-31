//! Read the NTFS change time alongside the ordinary last-write time. Opening
//! every Anvil file for this would turn each indexed filter into thousands of
//! individual opens. FileFullDirectoryInfo returns both times in one scan.
use super::Files;
use anyhow::{Result, ensure};
use std::{
    fs::File,
    io,
    mem::{offset_of, size_of_val},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, ERROR_NOT_SUPPORTED,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FULL_DIR_INFO as Entry,
        FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FileBasicInfo, FileFullDirectoryInfo,
        GetFileInformationByHandleEx, GetVolumeInformationByHandleW,
    },
};

/// Only trust persistent coordinate checks on local NTFS volumes. The
/// portable fallback may have just the length and the last write time.
pub(super) fn ntfs_volume(path: &Path) -> Option<u32> {
    use std::path::{Component, Prefix};
    if !matches!(
        path.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    ) {
        return None;
    }
    let dir = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let mut serial = 0;
    let mut name = [0u16; 32];
    // SAFETY: dir owns the handle for this call. The filesystem name
    // buffer holds the advertised number of UTF-16 units.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            dir.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    (ok != 0 && name[..5].iter().copied().eq("NTFS\0".encode_utf16())).then_some(serial)
}

fn unsupported(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error().map(|e| e as u32),
        Some(ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED)
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    bytes: u64,
    written: u64,
    changed: i64,
}

impl Stamp {
    pub(super) fn new(meta: std::fs::Metadata) -> Result<Self> {
        use std::os::windows::fs::MetadataExt;
        ensure!(meta.is_file(), "Expected a regular file");
        Ok(Self {
            bytes: meta.len(),
            written: meta.last_write_time(),
            changed: 0,
        })
    }

    pub(super) fn persistent(&self) -> bool {
        self.changed > 0
    }

    pub(super) fn key(&self) -> String {
        format!("{}:{}:{}", self.bytes, self.written, self.changed)
    }

    pub(super) fn read(path: &Path) -> Result<Self> {
        let file = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let mut stamp = Stamp::new(file.metadata()?)?;
        let mut info = FILE_BASIC_INFO::default();
        // SAFETY: the handle stays open for the call. FileBasicInfo writes exactly
        // one FILE_BASIC_INFO to the supplied, aligned output buffer.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileBasicInfo,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
            )
        } != 0
        {
            stamp.changed = info.ChangeTime;
        } else {
            let err = io::Error::last_os_error();
            if !unsupported(&err) {
                return Err(err.into());
            }
        }
        Ok(stamp)
    }
}

// The Windows SDK's FILE_STAT_BASIC_INFORMATION from winnt.h. windows-sys
// 0.61 has no binding for this API. Keep the entire output buffer, including
// fields after EndOfFile, at the documented size and alignment.
#[repr(C)]
#[derive(Default)]
struct FileStatBasicInformation {
    file_id: i64,
    creation_time: i64,
    last_access_time: i64,
    last_write_time: i64,
    change_time: i64,
    allocation_size: i64,
    end_of_file: i64,
    attributes: u32,
    reparse_tag: u32,
    links: u32,
    device_type: u32,
    device_characteristics: u32,
    reserved: u32,
    volume_serial: i64,
    file_id_128: [u8; 16],
}

type StatByName = unsafe extern "system" fn(*const u16, i32, *mut std::ffi::c_void, u32) -> i32;

fn stat_by_name() -> Option<StatByName> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    // SAFETY: kernel32 is already loaded for the lifetime of this program.
    // Both strings are NUL-terminated constants. The signature matches
    // GetFileInformationByName in WinBase.h. Older Windows may lack the export.
    unsafe {
        let module = GetModuleHandleW(windows_sys::w!("kernel32.dll"));
        if module.is_null() {
            return None;
        }
        let proc = GetProcAddress(module, c"GetFileInformationByName".as_ptr().cast())?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            StatByName,
        >(proc))
    }
}

impl Stamp {
    /// NTFS can leave the directory record of one hard link stale after a
    /// write through another. A cached CSV might never open the region, so
    /// confirm its timestamps against the file itself before skipping it.
    pub(super) fn current(&self, path: &Path) -> bool {
        use std::{os::windows::ffi::OsStrExt, sync::LazyLock};
        static LOOKUP: LazyLock<Option<StatByName>> = LazyLock::new(stat_by_name);
        const FILE_STAT_BASIC_BY_NAME_INFO: i32 = 3;
        if let Some(lookup) = *LOOKUP {
            let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            let mut info = FileStatBasicInformation::default();
            // SAFETY: path comes from the canonical region folder and an
            // Anvil file name. It stays NUL-terminated and the synchronous
            // call receives an aligned buffer for the requested class.
            if unsafe {
                lookup(
                    name.as_ptr(),
                    FILE_STAT_BASIC_BY_NAME_INFO,
                    (&raw mut info).cast(),
                    size_of_val(&info) as u32,
                )
            } != 0
            {
                return info.attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
                    == 0
                    && info.end_of_file as u64 == self.bytes
                    && info.last_write_time as u64 == self.written
                    && info.change_time == self.changed;
            }
        }
        Self::read(path).is_ok_and(|actual| &actual == self)
    }
}

impl Files {
    /// Confirm the source itself, even if the output needs none of its slots.
    /// Keep the ordinary index and read-only queries on the batched path.
    pub(super) fn confirm_for_save(
        &self,
        dir: &Path,
        progress: &super::WriteProgress,
    ) -> Result<()> {
        use rayon::prelude::*;

        let regions = self
            .regions
            .par_iter()
            .with_min_len(32)
            .map(|(region, stamp)| (region.name(), stamp));
        let external = self
            .external
            .par_iter()
            .with_min_len(32)
            .map(|((x, z), stamp)| (format!("c.{x}.{z}.mcc"), stamp));
        regions.chain(external).try_for_each(|(name, stamp)| {
            progress.check()?;
            if stamp.persistent() {
                let path = dir.join(name);
                if !stamp.current(&path) {
                    // Opening the stale link refreshes its directory record
                    // for the next reload. Always reject the current edit.
                    let _ = Stamp::read(&path);
                    anyhow::bail!(super::WorldPathError::Changed(path));
                }
            }
            Ok(())
        })
    }
}

/// None requests the portable scan for drivers without this information class.
/// Never return a partial inventory on an error or cancellation.
pub(super) fn inventory(path: &Path, check: &impl Fn() -> Result<()>) -> Result<Option<Files>> {
    let mut files = Files::default();
    let dir = match File::options()
        .access_mode(FILE_LIST_DIRECTORY)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
    {
        Ok(dir) => dir,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Some(files)),
        Err(e) => return Err(e.into()),
    };
    // Keep the start of the buffer eight-byte aligned as required by Win32.
    let mut buffer = vec![0u64; 8192];
    let mut first = true;
    loop {
        check()?;
        // SAFETY: the buffer owns this many initialized, writable bytes.
        // The synchronous API does not retain a pointer after returning.
        if unsafe {
            GetFileInformationByHandleEx(
                dir.as_raw_handle(),
                FileFullDirectoryInfo,
                buffer.as_mut_ptr().cast(),
                size_of_val(buffer.as_slice()) as u32,
            )
        } == 0
        {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                return Ok(Some(files));
            }
            if first && unsupported(&err) {
                return Ok(None);
            }
            return Err(err.into());
        }
        first = false;
        scan_page(bytemuck::cast_slice(&buffer), &mut files, path, check)?;
    }
}

// Only canonical ASCII Anvil names can match. The buffer fits two signed
// i32 coordinates, separators and a suffix. Do not truncate Unicode names.
fn anvil_name<'a>(bytes: &[u8], ascii: &'a mut [u8; 32]) -> Option<&'a str> {
    let (units, _) = bytes.as_chunks::<2>();
    let out = ascii.get_mut(..units.len())?;
    if !matches!(bytes.first(), Some(b'r' | b'c')) {
        return None;
    }
    for (dst, &[low, high]) in out.iter_mut().zip(units) {
        if high != 0 || !low.is_ascii() {
            return None;
        }
        *dst = low;
    }
    std::str::from_utf8(out).ok()
}

// The variable length file name begins inside the last field of Entry.
// Validate the whole record before indexing any fixed field or advancing.
fn scan_page(
    mut page: &[u8],
    files: &mut Files,
    path: &Path,
    check: &impl Fn() -> Result<()>,
) -> Result<()> {
    const HEADER: usize = offset_of!(Entry, FileName);
    loop {
        check()?;
        ensure!(page.len() >= HEADER, "Truncated directory entry");
        let u32_at =
            |offset: usize| u32::from_le_bytes(page[offset..offset + 4].try_into().unwrap());
        let i64_at =
            |offset: usize| i64::from_le_bytes(page[offset..offset + 8].try_into().unwrap());
        let next = u32_at(offset_of!(Entry, NextEntryOffset)) as usize;
        let len = u32_at(offset_of!(Entry, FileNameLength)) as usize;
        let end = if next == 0 { page.len() } else { next };
        ensure!(
            end <= page.len()
                && end > HEADER
                && len > 0
                && len.is_multiple_of(2)
                && len <= end - HEADER,
            "Invalid directory entry size"
        );

        let mut ascii = [0u8; 32];
        if let Some(name) = anvil_name(&page[HEADER..HEADER + len], &mut ascii) {
            files.insert(name, || {
                let attrs = u32_at(offset_of!(Entry, FileAttributes));
                ensure!(
                    attrs & FILE_ATTRIBUTE_DIRECTORY == 0,
                    "Expected a regular file"
                );
                if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    return Stamp::read(&path.join(name));
                }
                Ok(Stamp {
                    bytes: i64_at(offset_of!(Entry, EndOfFile)).try_into()?,
                    written: i64_at(offset_of!(Entry, LastWriteTime)) as u64,
                    changed: i64_at(offset_of!(Entry, ChangeTime)),
                })
            })?;
        }
        if next == 0 {
            return Ok(());
        }
        page = &page[next..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::Region;
    use std::fs;

    #[test]
    fn cached_stamp_detects_writes_through_another_hard_link() -> Result<()> {
        let root = tempfile::tempdir()?;
        let file = root.path().join("r.0.0.mca");
        let other = root.path().join("other.mca");
        fs::write(&file, [0; 32])?;
        fs::hard_link(&file, &other)?;
        let stamp = Stamp::read(&file)?;
        let modified = fs::metadata(&file)?.modified()?;
        assert!(stamp.current(&file) && stamp.current(&other));
        std::thread::sleep(std::time::Duration::from_millis(25));
        fs::write(&other, [1; 32])?;
        File::options()
            .write(true)
            .open(&other)?
            .set_modified(modified)?;
        assert!(!stamp.current(&file) && !stamp.current(&other));
        assert!(Stamp::read(&file)?.current(&file));
        Ok(())
    }

    #[test]
    fn directory_batches_match_portable_inventory() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        for x in -500..500 {
            fs::write(dir.join(format!("r.{x}.-12.mca")), [])?;
            fs::write(dir.join(format!("c.{x}.0.mcc")), [1, 2, 3])?;
        }
        for other in [
            "r.1.2.mca.bak",
            "c.01.2.mcc",
            "r.Ā.3.mca",
            "Ų.999.99.mca",
            "r.-0.0.mca",
            "report.txt",
            "r.4000001.0.mca",
            "r.-4000000.4000000.mca",
            "c.-2147483648.2147483647.mcc",
        ] {
            fs::write(dir.join(other), [1])?;
        }
        let check = || Ok(());
        let actual = Files::read(dir, &check)?;
        let mut expected = Files::portable(dir, &check)?;
        expected.regions.sort_unstable_by_key(|(r, _)| *r);
        expected.external.sort_unstable_by_key(|(c, _)| *c);
        assert_eq!(actual.regions.len(), 1001);
        assert_eq!(actual.external.len(), 1001);
        assert_eq!(actual.regions[0].0, Region(-4000000, 4000000));
        // The portable directory iterator has no change time. Independently
        // read it from each file handle for the expected inventory.
        for (region, stamp) in &mut expected.regions {
            stamp.changed = Stamp::read(&dir.join(region.name()))?.changed;
        }
        for ((x, z), stamp) in &mut expected.external {
            stamp.changed = Stamp::read(&dir.join(format!("c.{x}.{z}.mcc")))?.changed;
        }
        assert_eq!(actual, expected);
        fs::create_dir(dir.join("r.0.0.mca"))?;
        assert!(Files::read(dir, &check).is_err());
        Ok(())
    }

    #[test]
    fn reject_truncated_and_overlapping_entries() {
        let mut record = [0u8; 128];
        for (len, next, bytes) in [
            (63, 0, 4),
            (128, 0, 1),
            (128, 0, 0),
            (128, 8, 4),
            (128, 72, 12),
            (128, 252, 2),
            (128, 0, u32::MAX - 1),
            (128, 128, 4),
        ] {
            let set = |data: &mut [u8], offset, value: u32| {
                data[offset..offset + 4].copy_from_slice(&value.to_le_bytes())
            };
            set(&mut record, offset_of!(Entry, NextEntryOffset), next);
            set(&mut record, offset_of!(Entry, FileNameLength), bytes);
            let result = scan_page(
                &record[..len],
                &mut Files::default(),
                Path::new("."),
                &|| Ok(()),
            );
            assert!(result.is_err(), "accepted {len} {next} {bytes}");
        }
    }
}
