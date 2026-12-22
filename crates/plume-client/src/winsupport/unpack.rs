//! Unpacks the component archives. They are checksum-pinned, but the unpacker still refuses
//! anything that would write outside its destination.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read};
use std::path::{Component as Part, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use tar::EntryType;

use super::{at, Archive};
use crate::error::{Error, Result};

fn refuse(what: impl std::fmt::Display) -> Error {
    Error::WindowsSupport(format!("Refused to unpack the archive: {what}"))
}

/// The entry path as plain names, or an error for absolute paths and `..`.
fn clean(path: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Part::Normal(name) => out.push(name),
            Part::CurDir => {}
            _ => return Err(refuse(format!("unsafe path {}", path.display()))),
        }
    }
    Ok(out)
}

/// Whether a relative link at `link` (relative to the root) stays inside the root.
fn stays_inside(link: &Path, target: &Path) -> bool {
    let mut depth = link.components().count().saturating_sub(1);
    for part in target.components() {
        match part {
            Part::Normal(_) => depth += 1,
            Part::CurDir => {}
            Part::ParentDir if depth > 0 => depth -= 1,
            _ => return false,
        }
    }
    true
}

/// A later entry must not be written through a link that an earlier entry created.
fn no_link_on_the_way(root: &Path, relative: &Path) -> Result<()> {
    let mut path = root.to_path_buf();
    for part in relative.components() {
        path.push(part);
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(refuse(format!(
                "{} goes through a link",
                relative.display()
            )));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(_target: &Path, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "links are only created on Unix",
    ))
}

/// What to do with an entry: `None` skips it, `Some` is where it goes below the destination.
pub type Rename<'a> = &'a dyn Fn(&Path) -> Option<PathBuf>;

/// macOS resource forks and static link libraries: dead weight in these archives.
pub fn without_junk(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy();
    let junk = name.starts_with("._") || name.ends_with(".a");
    (!junk).then(|| path.to_path_buf())
}

/// Unpacks `archive` below `dest`. `progress` gets the number of compressed bytes read.
pub fn unpack(
    archive: &Path,
    kind: Archive,
    dest: &Path,
    rename: Rename,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> Result<()> {
    let file = File::open(archive).map_err(at(archive))?;
    let read = std::cell::Cell::new(0u64);
    let counted = Counted {
        inner: BufReader::new(file),
        read: &read,
    };
    let reader: Box<dyn Read + '_> = match kind {
        Archive::TarZstd => Box::new(zstd::Decoder::new(counted).map_err(at(archive))?),
        Archive::TarXz => Box::new(xz2::read::XzDecoder::new(counted)),
    };
    fs::create_dir_all(dest).map_err(at(dest))?;
    let mut tar = tar::Archive::new(reader);
    for entry in tar.entries().map_err(at(archive))? {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::WindowsSupport("Cancelled.".into()));
        }
        let mut entry = entry.map_err(at(archive))?;
        let kind = entry.header().entry_type();
        let path = clean(&entry.path().map_err(at(archive))?)?;
        let Some(relative) = rename(&path) else {
            continue;
        };
        let relative = clean(&relative)?;
        if relative.as_os_str().is_empty() {
            continue;
        }
        let out = dest.join(&relative);
        if let Some(parent) = relative.parent() {
            no_link_on_the_way(dest, parent)?;
            fs::create_dir_all(dest.join(parent)).map_err(at(&out))?;
        }
        match kind {
            EntryType::Directory => {
                no_link_on_the_way(dest, &relative)?;
                fs::create_dir_all(&out).map_err(at(&out))?;
            }
            EntryType::Regular => {
                let mode = entry.header().mode().map_err(at(archive))?;
                no_link_on_the_way(dest, &relative)?;
                let mut file = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(&out)
                    .map_err(at(&out))?;
                io::copy(&mut entry, &mut file).map_err(at(&out))?;
                set_mode(&out, mode).map_err(at(&out))?;
            }
            EntryType::Symlink => {
                let target = entry
                    .link_name()
                    .map_err(at(archive))?
                    .ok_or_else(|| refuse("a link without a target"))?
                    .into_owned();
                if !stays_inside(&relative, &target) {
                    return Err(refuse(format!(
                        "{} links outside the archive",
                        relative.display()
                    )));
                }
                let _ = fs::remove_file(&out);
                symlink(&target, &out).map_err(at(&out))?;
            }
            EntryType::XGlobalHeader | EntryType::XHeader => {}
            other => return Err(refuse(format!("{} is a {other:?}", relative.display()))),
        }
        progress(read.get());
    }
    Ok(())
}

struct Counted<'a, R> {
    inner: R,
    read: &'a std::cell::Cell<u64>,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read.set(self.read.get() + n as u64);
        Ok(n)
    }
}
