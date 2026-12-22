//! A Wine prefix owned by Plume, and the environment Wine runs with.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::{at, remove_tree, unpack, Archive};
use crate::error::Result;

/// The Windows user of the prefix template.
const USER: &str = "xuser";

/// Proton's template keeps the prefix below `.wine/` and ships drive links that point into
/// other apps; only the files are wanted.
fn template_path(path: &Path) -> Option<PathBuf> {
    let path = path.strip_prefix(".wine").ok()?;
    if path.starts_with("dosdevices") {
        return None;
    }
    unpack::without_junk(path)
}

/// Copies the DLLs and programs of `from` that `to` does not have yet.
fn copy_missing(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to).map_err(at(to))?;
    for entry in fs::read_dir(from).map_err(at(from))? {
        let entry = entry.map_err(at(from))?;
        let source = entry.path();
        if source.extension().is_some_and(|e| e == "a") || !source.is_file() {
            continue;
        }
        let dest = to.join(entry.file_name());
        if fs::symlink_metadata(&dest).is_err() {
            fs::copy(&source, &dest).map_err(at(&dest))?;
        }
    }
    Ok(())
}

/// Creates a fresh prefix at `prefix`, replacing what was there: the template that comes with
/// Proton, the `c:` and `z:` drives, Proton's Windows files, and FEXCore.
pub fn create_prefix(
    proton: &Path,
    fexcore: &Path,
    prefix: &Path,
    cancel: &AtomicBool,
) -> Result<()> {
    remove_tree(prefix)?;
    unpack::unpack(
        &proton.join("prefixPack.txz"),
        Archive::TarXz,
        prefix,
        &template_path,
        cancel,
        &|_| {},
    )?;

    let drives = prefix.join("dosdevices");
    fs::create_dir_all(&drives).map_err(at(&drives))?;
    #[cfg(unix)]
    for (name, target) in [("c:", "../drive_c"), ("z:", "/")] {
        let link = drives.join(name);
        std::os::unix::fs::symlink(target, &link).map_err(at(&link))?;
    }

    let windows = prefix.join("drive_c/windows");
    copy_missing(
        &proton.join("lib/wine/aarch64-windows"),
        &windows.join("system32"),
    )?;
    copy_missing(
        &proton.join("lib/wine/i386-windows"),
        &windows.join("syswow64"),
    )?;
    for dll in ["libarm64ecfex.dll", "libwow64fex.dll"] {
        let source = fexcore.join("system32").join(dll);
        let dest = windows.join("system32").join(dll);
        fs::copy(&source, &dest).map_err(at(&dest))?;
    }
    Ok(())
}

/// The variables Wine needs to run from the unpacked Proton. `scratch` must be writable.
pub fn wine_env(proton: &Path, prefix: &Path, scratch: &Path) -> Vec<(&'static str, OsString)> {
    let mut path = proton.join("bin").into_os_string();
    path.push(":/system/bin");
    let mut libraries = proton.join("lib").into_os_string();
    libraries.push(":");
    libraries.push(proton.join("lib/wine/aarch64-unix"));
    vec![
        ("HOME", scratch.into()),
        ("TMPDIR", scratch.into()),
        ("USER", USER.into()),
        ("WINEPREFIX", prefix.into()),
        ("PATH", path),
        ("LD_LIBRARY_PATH", libraries),
        // The emulator for 32-bit programs; the one for x86-64 is set in the registry.
        ("HODLL", "libwow64fex.dll".into()),
    ]
}
