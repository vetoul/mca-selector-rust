//! Keep no-mode launches working in the Windows ZIP without linking GPUI
//! into every command-line process. The package pins its GUI at build time.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{env, fs::File, io::Read, os::windows::fs::OpenOptionsExt, path::Path, process::Command};

const PAIR: &str = "Keep MCA Selector.exe and mca-selector-cli.exe together from the same ZIP";

fn hex(digest: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(text, "{byte:02X}").unwrap();
    }
    text
}

fn verified(path: &Path, expected: &str) -> Result<File> {
    // Deny writes and replacement until the process has started.
    let mut file = File::options()
        .read(true)
        .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
        .open(path)
        .context(PAIR)?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    ensure!(hex(&hash.finalize()) == expected, PAIR);
    Ok(file)
}

pub(super) fn launch() -> Result<()> {
    let expected = option_env!("MCA_SELECTOR_GUI_SHA256").context(PAIR)?;
    let path = env::current_exe()?.with_file_name("MCA Selector.exe");
    let file = verified(&path, expected)?;
    let mut child = Command::new(path)
        .args(env::args_os().skip(1))
        .spawn()
        .context("Start MCA Selector")?;
    drop(file);
    let status = child.wait()?;
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_the_exact_companion_and_hold_it_through_startup() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("MCA Selector.exe");
        let bytes = vec![17; 65539];
        let expected = hex(&Sha256::digest(&bytes));
        assert!(verified(&path, &expected).is_err());
        std::fs::write(&path, &bytes)?;
        let guard = verified(&path, &expected)?;
        assert!(File::options().write(true).open(&path).is_err());
        drop(guard);
        std::fs::write(&path, &bytes[..65538])?;
        assert!(verified(&path, &expected).is_err());
        Ok(())
    }
}
