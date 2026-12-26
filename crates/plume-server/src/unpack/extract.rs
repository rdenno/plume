//! Blocking extraction of archives and installers into a staging directory.
//!
//! Every extractor validates entry paths (no absolute paths, no `..`), skips symlinks and
//! hard links (manifests cannot represent them) and counts the bytes it writes against the
//! configured cap, so a hostile or corrupt archive cannot escape the staging directory or
//! fill the disk. External tools (`innoextract`, `7z`, `unrar`) get a final tree sanitising
//! pass that enforces the same rules.

use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use plume_core::api::UnpackPhase;

use super::progress::{Total, Watch};
use crate::config::UnpackConfig;

#[derive(Debug)]
pub enum UnpackError {
    /// Recognised format, but nothing available to unpack it.
    Unsupported(String),
    Failed(String),
}

impl UnpackError {
    pub fn failed(msg: impl Into<String>) -> Self {
        UnpackError::Failed(msg.into())
    }
}

impl From<std::io::Error> for UnpackError {
    fn from(e: std::io::Error) -> Self {
        UnpackError::Failed(format!("I/O error: {e}"))
    }
}

type Res<T> = Result<T, UnpackError>;

/// Detected format of a source file (by name).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Zip,
    SevenZ,
    Tar(TarComp),
    Rar,
    /// GOG Linux MojoSetup installer (`.sh` with an embedded zip).
    MojoSh,
    /// Windows `.exe` installer (Inno Setup / GOG, NSIS).
    Exe,
    /// `.dmg` / `.pkg`.
    Apple,
    /// Disc image (`.iso`), opened with 7z.
    Iso,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TarComp {
    None,
    Gz,
    Xz,
    Zst,
    Bz2,
}

impl Format {
    pub fn from_name(name: &str) -> Option<Format> {
        let n = name.to_ascii_lowercase();
        let ends = |s: &str| n.ends_with(s);
        Some(if ends(".zip") {
            Format::Zip
        } else if ends(".7z") {
            Format::SevenZ
        } else if ends(".tar.gz") || ends(".tgz") {
            Format::Tar(TarComp::Gz)
        } else if ends(".tar.xz") || ends(".txz") {
            Format::Tar(TarComp::Xz)
        } else if ends(".tar.zst") || ends(".tzst") {
            Format::Tar(TarComp::Zst)
        } else if ends(".tar.bz2") || ends(".tar.bz") || ends(".tbz2") || ends(".tbz") {
            Format::Tar(TarComp::Bz2)
        } else if ends(".tar") {
            Format::Tar(TarComp::None)
        } else if ends(".rar") {
            Format::Rar
        } else if ends(".sh") {
            Format::MojoSh
        } else if ends(".exe") {
            Format::Exe
        } else if ends(".iso") {
            Format::Iso
        } else if ends(".dmg") || ends(".pkg") {
            Format::Apple
        } else {
            return None;
        })
    }

    /// Archives (as opposed to installers) get single-top-level-directory unwrapping.
    pub fn is_archive(self) -> bool {
        matches!(
            self,
            Format::Zip | Format::SevenZ | Format::Tar(_) | Format::Rar | Format::Iso
        )
    }

    /// Unpacked by an external tool, so the size cap is applied to what it produced.
    fn external(self) -> bool {
        matches!(self, Format::Rar | Format::Exe | Format::Iso)
    }
}

// ---- helpers ---------------------------------------------------------------------------

/// Resolve a program name or path to an existing executable file.
pub fn find_tool(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let p = Path::new(name);
    if p.components().count() > 1 || p.is_absolute() {
        return is_exec_file(p).then(|| p.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|c| is_exec_file(c))
}

fn is_exec_file(p: &Path) -> bool {
    let Ok(md) = fs::metadata(p) else {
        return false;
    };
    if !md.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        md.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Validate an archive entry name and turn it into a relative path. `None` for an empty path
/// (the archive root); `Err` for absolute paths and `..`.
pub fn safe_rel(name: &str) -> Res<Option<PathBuf>> {
    let norm = name.replace('\\', "/");
    if norm.contains('\0') {
        return Err(UnpackError::failed(format!(
            "unsafe path in archive: {name:?}"
        )));
    }
    let mut out = PathBuf::new();
    for c in Path::new(&norm).components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            _ => {
                return Err(UnpackError::failed(format!(
                    "unsafe path in archive (absolute or ..): {name:?}"
                )))
            }
        }
    }
    // Windows-style drive paths (`C:/x`) are normal components on Unix.
    if norm.len() >= 2 && norm.as_bytes()[1] == b':' && norm.as_bytes()[0].is_ascii_alphabetic() {
        return Err(UnpackError::failed(format!(
            "unsafe path in archive (drive letter): {name:?}"
        )));
    }
    Ok((!out.as_os_str().is_empty()).then_some(out))
}

/// Byte budget shared by all extractions of one game.
pub struct Budget {
    max: u64,
    written: u64,
    pub skipped_links: usize,
}

impl Budget {
    pub fn new(max: u64) -> Self {
        Budget {
            max,
            written: 0,
            skipped_links: 0,
        }
    }
    fn charge(&mut self, n: u64) -> Res<()> {
        self.written = self.written.saturating_add(n);
        if self.written > self.max {
            return Err(UnpackError::failed(format!(
                "extracted size exceeds max_unpack_bytes ({} bytes)",
                self.max
            )));
        }
        Ok(())
    }
    /// Give back bytes that were counted but are not part of the game (wrapper archives).
    fn refund(&mut self, n: u64) {
        self.written = self.written.saturating_sub(n);
    }
}

fn write_capped(reader: &mut dyn Read, dest: &Path, budget: &mut Budget, exec: bool) -> Res<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    // Never write through a pre-existing symlink.
    if let Ok(md) = fs::symlink_metadata(dest) {
        if md.file_type().is_symlink() {
            fs::remove_file(dest)?;
        }
    }
    let mut f = File::create(dest)?;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        budget.charge(n as u64)?;
        f.write_all(&buf[..n])?;
    }
    drop(f);
    set_mode(dest, exec);
    Ok(())
}

#[cfg(unix)]
fn set_mode(p: &Path, exec: bool) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(
        p,
        fs::Permissions::from_mode(if exec { 0o755 } else { 0o644 }),
    );
}
#[cfg(not(unix))]
fn set_mode(_: &Path, _: bool) {}

// ---- zip ------------------------------------------------------------------------------

fn extract_zip<R: Read + Seek>(
    mut zip: zip::ZipArchive<R>,
    out: &Path,
    budget: &mut Budget,
    prefix: Option<&str>,
) -> Res<usize> {
    let mut files = 0;
    for i in 0..zip.len() {
        let mut f = zip
            .by_index(i)
            .map_err(|e| UnpackError::failed(format!("reading zip entry: {e}")))?;
        let name = f.name().to_string();
        let rel_name = match prefix {
            Some(p) => match name.strip_prefix(p) {
                Some(rest) => rest.to_string(),
                None => continue,
            },
            None => name.clone(),
        };
        let Some(rel) = safe_rel(&rel_name)? else {
            continue;
        };
        if let Some(mode) = f.unix_mode() {
            if mode & 0o170000 == 0o120000 {
                budget.skipped_links += 1;
                continue;
            }
        }
        let dest = out.join(&rel);
        if f.is_dir() {
            fs::create_dir_all(&dest)?;
            continue;
        }
        if f.size() > budget.max.saturating_sub(budget.written) {
            return Err(UnpackError::failed(format!(
                "extracted size exceeds max_unpack_bytes ({} bytes)",
                budget.max
            )));
        }
        let exec = f.unix_mode().is_some_and(|m| m & 0o111 != 0);
        write_capped(&mut f, &dest, budget, exec)?;
        files += 1;
    }
    Ok(files)
}

fn open_zip(file: &Path, out: &Path, budget: &mut Budget) -> Res<()> {
    let f = BufReader::new(File::open(file)?);
    let zip = zip::ZipArchive::new(f)
        .map_err(|e| UnpackError::failed(format!("not a valid zip: {e}")))?;
    extract_zip(zip, out, budget, None)?;
    Ok(())
}

// ---- GOG MojoSetup ----------------------------------------------------------------------

/// A window onto a file starting at `start` (so a zip appended to a shell script opens as if
/// it began at offset 0).
struct OffsetReader {
    inner: BufReader<File>,
    start: u64,
    len: u64,
    pos: u64,
}

impl OffsetReader {
    fn new(mut f: File, start: u64) -> std::io::Result<Self> {
        let total = f.seek(SeekFrom::End(0))?;
        f.seek(SeekFrom::Start(start))?;
        Ok(OffsetReader {
            inner: BufReader::new(f),
            start,
            len: total - start,
            pos: 0,
        })
    }
}

impl Read for OffsetReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for OffsetReader {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::End(d) => self.len as i64 + d,
            SeekFrom::Current(d) => self.pos as i64 + d,
        };
        if target < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seek before start",
            ));
        }
        self.inner
            .seek(SeekFrom::Start(self.start + target as u64))?;
        self.pos = target as u64;
        Ok(self.pos)
    }
}

/// Offsets of every `PK\x03\x04` local-file-header signature (bounded).
fn local_header_offsets(path: &Path, limit: usize) -> std::io::Result<Vec<u64>> {
    let mut f = BufReader::with_capacity(1 << 20, File::open(path)?);
    let mut out = Vec::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut carry: Vec<u8> = Vec::new();
    let mut base = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let mut data = std::mem::take(&mut carry);
        let carried = data.len() as u64;
        data.extend_from_slice(&buf[..n]);
        let mut i = 0;
        while i + 4 <= data.len() {
            if &data[i..i + 4] == b"PK\x03\x04" {
                out.push(base - carried + i as u64);
                if out.len() >= limit {
                    return Ok(out);
                }
                i += 4;
            } else {
                i += 1;
            }
        }
        let keep = data.len().min(3);
        carry = data[data.len() - keep..].to_vec();
        base += n as u64;
    }
    Ok(out)
}

const MOJO_PREFIX: &str = "data/noarch/";

/// The zip embedded in a GOG MojoSetup `.sh` installer, if `file` is one.
fn mojo_zip(file: &Path) -> std::io::Result<Option<zip::ZipArchive<OffsetReader>>> {
    let try_open = |start: u64| -> Option<zip::ZipArchive<OffsetReader>> {
        let r = OffsetReader::new(File::open(file).ok()?, start).ok()?;
        zip::ZipArchive::new(r).ok()
    };
    let has_game_data =
        |z: &zip::ZipArchive<OffsetReader>| z.file_names().any(|n| n.starts_with(MOJO_PREFIX));
    // The zip crate copes with data prepended to an archive; if that fails try each local
    // file header as the start of the embedded zip.
    if let Some(z) = try_open(0).filter(has_game_data) {
        return Ok(Some(z));
    }
    for off in local_header_offsets(file, 64)? {
        if let Some(z) = try_open(off).filter(has_game_data) {
            return Ok(Some(z));
        }
    }
    Ok(None)
}

fn extract_mojo(file: &Path, out: &Path, budget: &mut Budget) -> Res<()> {
    const PREFIX: &str = MOJO_PREFIX;
    let zip = mojo_zip(file)?.ok_or_else(|| {
        UnpackError::failed(
            "not a GOG MojoSetup installer: no embedded zip with data/noarch/ found",
        )
    })?;
    let n = extract_zip(zip, out, budget, Some(PREFIX))?;
    if n == 0 {
        return Err(UnpackError::failed("installer contains no game files"));
    }
    Ok(())
}

// ---- 7z -------------------------------------------------------------------------------

fn extract_7z(file: &Path, out: &Path, budget: &mut Budget) -> Res<()> {
    let mut reader = sevenz_rust::SevenZReader::open(file, sevenz_rust::Password::empty())
        .map_err(|e| UnpackError::failed(format!("not a valid 7z archive: {e}")))?;
    let mut failure: Option<UnpackError> = None;
    let res = reader.for_each_entries(|entry, r| {
        let step = (|| -> Res<()> {
            let Some(rel) = safe_rel(entry.name())? else {
                return Ok(());
            };
            let dest = out.join(rel);
            if entry.is_directory() {
                fs::create_dir_all(&dest)?;
            } else if entry.has_stream() {
                if entry.size() > budget.max.saturating_sub(budget.written) {
                    return Err(UnpackError::failed(format!(
                        "extracted size exceeds max_unpack_bytes ({} bytes)",
                        budget.max
                    )));
                }
                write_capped(r, &dest, budget, false)?;
            } else {
                write_capped(&mut std::io::empty(), &dest, budget, false)?;
            }
            Ok(())
        })();
        match step {
            Ok(()) => Ok(true),
            Err(e) => {
                failure = Some(e);
                Err(sevenz_rust::Error::other("aborted"))
            }
        }
    });
    if let Some(e) = failure {
        return Err(e);
    }
    res.map_err(|e| UnpackError::failed(format!("7z extraction failed: {e}")))
}

// ---- tar ------------------------------------------------------------------------------

fn extract_tar_stream<R: Read>(r: R, out: &Path, budget: &mut Budget) -> Res<()> {
    let mut ar = tar::Archive::new(r);
    let entries = ar
        .entries()
        .map_err(|e| UnpackError::failed(format!("not a valid tar archive: {e}")))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| UnpackError::failed(format!("reading tar: {e}")))?;
        let ty = entry.header().entry_type();
        let name = entry
            .path()
            .map_err(|e| UnpackError::failed(format!("bad tar path: {e}")))?
            .to_string_lossy()
            .into_owned();
        if ty.is_symlink() || ty.is_hard_link() {
            // Still validate the entry name so hostile archives fail loudly.
            safe_rel(&name)?;
            budget.skipped_links += 1;
            continue;
        }
        let Some(rel) = safe_rel(&name)? else {
            continue;
        };
        let dest = out.join(rel);
        if ty.is_dir() {
            fs::create_dir_all(&dest)?;
        } else if ty.is_file() || ty.is_contiguous() {
            let exec = entry.header().mode().is_ok_and(|m| m & 0o111 != 0);
            write_capped(&mut entry, &dest, budget, exec)?;
        }
        // Other entry kinds (devices, fifos, pax extension headers) are ignored.
    }
    Ok(())
}

fn extract_tar(file: &Path, comp: TarComp, out: &Path, budget: &mut Budget) -> Res<()> {
    let f = BufReader::new(File::open(file)?);
    match comp {
        TarComp::None => extract_tar_stream(f, out, budget),
        TarComp::Gz => extract_tar_stream(flate2::read::MultiGzDecoder::new(f), out, budget),
        TarComp::Bz2 => extract_tar_stream(bzip2::read::MultiBzDecoder::new(f), out, budget),
        TarComp::Zst => {
            let d = zstd::stream::read::Decoder::new(f)?;
            extract_tar_stream(d, out, budget)
        }
        TarComp::Xz => {
            // lzma-rs only decodes into a writer: go through a capped temporary file.
            let tmp = out.with_extension("xz-tmp.tar");
            struct CapWriter<'a> {
                f: File,
                budget: &'a mut Budget,
            }
            impl Write for CapWriter<'_> {
                fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                    self.budget
                        .charge(b.len() as u64)
                        .map_err(|_| std::io::Error::other("size cap exceeded"))?;
                    self.f.write(b)
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    self.f.flush()
                }
            }
            let mut input = f;
            let before = budget.written;
            let res = {
                let mut w = CapWriter {
                    f: File::create(&tmp)?,
                    budget,
                };
                lzma_rs::xz_decompress(&mut input, &mut w)
            };
            // The temporary tar does not count towards the final size.
            budget.written = before;
            let result = match res {
                Ok(()) => extract_tar_stream(BufReader::new(File::open(&tmp)?), out, budget),
                Err(e) => Err(UnpackError::failed(format!("xz decompression failed: {e}"))),
            };
            let _ = fs::remove_file(&tmp);
            result
        }
    }
}

// ---- external tools -----------------------------------------------------------------------

fn run_tool(mut cmd: Command, what: &str) -> Res<()> {
    let output = cmd
        .output()
        .map_err(|e| UnpackError::failed(format!("running {what}: {e}")))?;
    if output.status.success() {
        return Ok(());
    }
    let mut text = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if text.is_empty() {
        text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    }
    let tail: String = text
        .lines()
        .rev()
        .take(5)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");
    Err(UnpackError::failed(format!(
        "{what} failed ({}){}{}",
        output.status,
        if tail.is_empty() { "" } else { ": " },
        tail
    )))
}

fn sevenzip_extract(tool: &Path, file: &Path, out: &Path) -> Res<()> {
    let mut o = std::ffi::OsString::from("-o");
    o.push(out);
    let mut cmd = Command::new(tool);
    cmd.arg("x").arg("-y").arg("-bd").arg(o).arg(file);
    run_tool(cmd, "7z")
}

fn unrar_extract(tool: &Path, file: &Path, out: &Path) -> Res<()> {
    let mut dest = out.as_os_str().to_os_string();
    dest.push("/");
    let mut cmd = Command::new(tool);
    cmd.arg("x").arg("-y").arg("-idq").arg(file).arg(dest);
    run_tool(cmd, "unrar")
}

fn innoextract_run(tool: &Path, file: &Path, out: &Path) -> Res<()> {
    let mut cmd = Command::new(tool);
    cmd.arg("--gog")
        .arg("--silent")
        .arg("-d")
        .arg(out)
        .arg(file);
    run_tool(cmd, "innoextract")
}

/// Does the exe look like an Inno Setup installer? (name or marker in the first MiBs)
fn sniff_inno(file: &Path) -> bool {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.starts_with("setup_") {
        return true;
    }
    let mut buf = Vec::new();
    if let Ok(f) = File::open(file) {
        let _ = f.take(8 << 20).read_to_end(&mut buf);
    }
    buf.windows(15).any(|w| w == b"Inno Setup Setu")
}

// ---- repacks ----------------------------------------------------------------------------------

/// Is this listing of a folder (its files and subfolders) a repack: a `setup*.exe` that
/// rebuilds the game from its own compressed `.bin` archives (FitGirl, DODI, ElAmigos, ...)?
/// innoextract cannot unpack those archives, only running the installer can. A GOG installer's
/// `setup_x-1.bin` parts carry the installer's own name and do not count.
pub fn is_repack_listing(files: &[String], dirs: &[String]) -> bool {
    let lower: Vec<String> = files.iter().map(|f| f.to_ascii_lowercase()).collect();
    let Some(setup) = repack_setup(files) else {
        return false;
    };
    let stem = setup
        .to_ascii_lowercase()
        .trim_end_matches(".exe")
        .to_string();
    let foreign_bins = lower.iter().any(|f| {
        f.ends_with(".bin") && !f.starts_with(&format!("{stem}-")) && *f != format!("{stem}.bin")
    });
    let marker = lower.iter().any(|f| {
        (f.ends_with(".bin")
            && ["fitgirl", "fg-", "dodi", "elamigos"]
                .iter()
                .any(|m| f.starts_with(m)))
            || f.contains("verify bin")
    }) || dirs.iter().any(|d| d.eq_ignore_ascii_case("md5"));
    foreign_bins && marker
}

/// The installer of a repack folder: `setup.exe`, else the only `setup*.exe`.
pub fn repack_setup(files: &[String]) -> Option<&String> {
    let setups: Vec<&String> = files
        .iter()
        .filter(|f| {
            let l = f.to_ascii_lowercase();
            l.starts_with("setup") && l.ends_with(".exe")
        })
        .collect();
    setups
        .iter()
        .find(|f| f.eq_ignore_ascii_case("setup.exe"))
        .copied()
        .or_else(|| (setups.len() == 1).then(|| setups[0]))
}

/// Is `file` a repack's installer? Either its folder looks like one ([`is_repack_listing`]), or
/// it is an Inno Setup installer that carries nothing but its own helpers (`ISDone.dll`,
/// `unarc.dll`): the game sits in archives next to it (`setup-1.bin`, ...) that only those
/// helpers unpack, at install time. Scene releases (RUNE, ...) name their archives like GOG
/// parts, so only the installer's own file list tells them apart. `inno`: innoextract, to read
/// that list.
fn is_repack_installer(file: &Path, inno: Option<&Path>) -> bool {
    repack_by_listing(file) || inno.is_some_and(|i| unpacks_at_install(i, file))
}

/// The installer's file list, from `innoextract --list`, says it is an archive unpacker.
fn unpacks_at_install(inno: &Path, file: &Path) -> bool {
    // Only `setup.exe` with a `setup-1.bin` next to it: GOG's installers are named
    // `setup_<game>_<version>.exe` and innoextract unpacks their parts itself.
    let named = file
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("setup.exe"));
    let parts = file
        .parent()
        .and_then(|d| fs::read_dir(d).ok())
        .is_some_and(|rd| {
            rd.flatten().any(|e| {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                n.starts_with("setup-") && n.ends_with(".bin")
            })
        });
    if !named || !parts || !sniff_inno(file) {
        return false;
    }
    let Ok(out) = Command::new(inno).arg("--list").arg(file).output() else {
        return false;
    };
    listing_unpacks_at_install(&String::from_utf8_lossy(&out.stdout))
}

/// `innoextract --list` output of an installer whose files are only temporary helpers, among
/// them an archive unpacker (ISDone / FreeArc's unarc).
fn listing_unpacks_at_install(listing: &str) -> bool {
    let entries: Vec<&str> = listing
        .lines()
        .map(str::trim_start)
        .filter(|l| l.starts_with("- \""))
        .collect();
    let unpacker = entries.iter().any(|l| {
        let l = l.to_ascii_lowercase();
        l.contains("isdone.dll") || l.contains("unarc.dll")
    });
    unpacker && entries.iter().all(|l| l.contains("[temp]"))
}

fn repack_by_listing(file: &Path) -> bool {
    let Some(dir) = file.parent() else {
        return false;
    };
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        match e.file_type() {
            Ok(t) if t.is_dir() => dirs.push(name),
            Ok(_) => files.push(name),
            Err(_) => {}
        }
    }
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
    is_repack_listing(&files, &dirs) && repack_setup(&files).cloned() == name
}

/// The folder the installer is told to install into, inside the staging directory (Inno Setup
/// will not install to the root of a drive).
const INSTALL_SUBDIR: &str = "game";

/// Run a repack's installer silently with its default choices and keep what it installed.
fn run_installer(file: &Path, out: &Path, cfg: &UnpackConfig) -> Res<()> {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !cfg.run_installers {
        return Err(UnpackError::Unsupported(format!(
            "{name} is a repack: only running its installer rebuilds the game. Set [unpack] \
             run_installers = true to let Plume run it (under Wine on Linux), or install it on a \
             PC and put the game's folder in the library"
        )));
    }
    let timeout = std::time::Duration::from_secs(cfg.installer_timeout_secs.max(60));
    fs::create_dir_all(out)?;
    let status = if cfg!(windows) {
        let target = out.join(INSTALL_SUBDIR);
        let mut cmd = Command::new(file);
        cmd.args(inno_silent_args())
            .arg(format!("/DIR={}", target.display()));
        if let Some(dir) = file.parent() {
            cmd.current_dir(dir);
        }
        wait_with_timeout(cmd, timeout, &name, None, stall_watch(out, cfg), None)?
    } else {
        wine_install(file, out, cfg, timeout, &name)?
    };
    if let Some(code) = status {
        return Err(UnpackError::failed(format!(
            "the {name} installer stopped with exit code {code} (a damaged download, not enough \
             disk space, or an installer that needs a person)"
        )));
    }
    let installed = out.join(INSTALL_SUBDIR);
    if !installed.is_dir() || is_empty_dir(&installed) {
        return Err(UnpackError::failed(format!(
            "the {name} installer finished but installed nothing"
        )));
    }
    // The game is what was installed; uninstaller files are not part of it.
    for e in fs::read_dir(&installed)?.flatten() {
        let n = e.file_name().to_string_lossy().to_ascii_lowercase();
        if n.starts_with("unins")
            && (n.ends_with(".exe") || n.ends_with(".dat") || n.ends_with(".msg"))
        {
            let _ = fs::remove_file(e.path());
        }
    }
    let tmp = out.with_extension("installed");
    let _ = fs::remove_dir_all(&tmp);
    move_path(&installed, &tmp)?;
    reset_dir(out)?;
    fs::remove_dir(out)?;
    move_path(&tmp, out)?;
    Ok(())
}

/// Inno Setup's unattended install: no questions, no message boxes, no reboot, defaults kept.
fn inno_silent_args() -> [&'static str; 5] {
    [
        "/VERYSILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/NOCANCEL",
        "/SP-",
    ]
}

/// Run the installer under Wine in a throwaway prefix whose Windows drives are only the
/// installer's folder (`D:`, read) and the staging directory (`E:`), not the whole server (Wine
/// maps `Z:` to `/` by default). Returns the exit code when it failed.
fn wine_install(
    file: &Path,
    out: &Path,
    cfg: &UnpackConfig,
    timeout: std::time::Duration,
    name: &str,
) -> Res<Option<i32>> {
    let Some(wine) = find_tool(&cfg.wine) else {
        return Err(UnpackError::Unsupported(format!(
            "{name} is a repack and running its installer needs Wine on the server: use the \
             plume-server image built with WINE=true, or install wine (32-bit too) and set \
             [unpack] wine"
        )));
    };
    let display = std::env::var_os("DISPLAY").is_some();
    let xvfb = find_tool(&cfg.xvfb_run);
    if !display && xvfb.is_none() {
        return Err(UnpackError::Unsupported(format!(
            "{name} is a repack and its installer needs a display: install xvfb (xvfb-run) or \
             set [unpack] xvfb_run"
        )));
    }
    let src = file
        .parent()
        .ok_or_else(|| UnpackError::failed("installer has no folder"))?;
    let prefix = out.with_extension("wineprefix");
    let _ = fs::remove_dir_all(&prefix);
    fs::create_dir_all(&prefix)?;
    let result = (|| {
        let base = |mut c: Command| {
            c.env("WINEPREFIX", &prefix)
                .env("WINEDEBUG", "-all")
                // Wine names files in the Unix locale's charset: without UTF-8, a file whose
                // name is not ASCII ("Sigur Rós.mp3") cannot be created and the install fails.
                .env("LANG", "C.UTF-8")
                .env("LC_ALL", "C.UTF-8")
                // No Mono / Gecko download prompts, no desktop menu entries.
                .env("WINEDLLOVERRIDES", "mscoree,mshtml=;winemenubuilder.exe=d")
                .env("XDG_CACHE_HOME", prefix.join(".cache"))
                .env("XDG_DATA_HOME", prefix.join(".local"));
            c
        };
        let wrap = |program: &Path| -> Command {
            match (&xvfb, display) {
                (Some(x), false) => {
                    let mut c = Command::new(x);
                    c.arg("-a").arg(program);
                    base(c)
                }
                _ => base(Command::new(program)),
            }
        };
        let mut init = wrap(&wine);
        init.arg("wineboot").arg("--init");
        wait_with_timeout(
            init,
            std::time::Duration::from_secs(600),
            "wineboot",
            None,
            None,
            None,
        )?;
        // Only the installer's folder and the staging directory are visible as drives.
        let dosdevices = prefix.join("dosdevices");
        for d in ["z:", "d:", "e:"] {
            let _ = fs::remove_file(dosdevices.join(d));
        }
        link_dir(src, &dosdevices.join("d:"))?;
        link_dir(out, &dosdevices.join("e:"))?;
        let setup = file.file_name().unwrap_or_default().to_string_lossy();
        let mut cmd = wrap(&wine);
        cmd.arg(format!("D:\\{setup}"))
            .args(inno_silent_args())
            .arg(format!("/DIR=E:\\{INSTALL_SUBDIR}"))
            .current_dir(src);
        let log = prefix.join("installer.log");
        let helpers = Helpers {
            prefix: &prefix,
            drives: [('d', src), ('e', out)],
        };
        wait_with_timeout(
            cmd,
            timeout,
            name,
            Some(&log),
            stall_watch(out, cfg),
            Some(&helpers),
        )
    })();
    // Installers leave helpers running (wineserver, services): stop them, then drop the prefix.
    let mut kill = Command::new(&wine);
    kill.arg("wineboot")
        .arg("--kill")
        .env("WINEPREFIX", &prefix);
    let _ = kill.output();
    if let Some(server) = find_tool("wineserver") {
        let _ = Command::new(server)
            .arg("-k")
            .env("WINEPREFIX", &prefix)
            .output();
    }
    let _ = fs::remove_dir_all(&prefix);
    result
}

#[cfg(unix)]
fn link_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn link_dir(_target: &Path, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("Wine drives need symlinks"))
}

// ---- a repack's post-install helpers --------------------------------------------------------

/// How often the processes of an installer's Wine prefix are looked at.
const HELPERS_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// Redistributable installers (DirectX, Visual C++, .NET, ...) a repack runs after it unpacked
/// the game. They would only install into the throwaway prefix, and they wait for clicks.
const REDIST_NAMES: &[&str] = &[
    "dxwebsetup",
    "dxwsetup",
    "dxsetup",
    "directx",
    "vcredist",
    "vc_redist",
    "vc-redist",
    "dotnetfx",
    "ndp4",
    "netfx",
    "windowsdesktop-runtime",
    "dotnet-runtime",
    "oalinst",
    "physx",
    "xnafx",
];

/// What a process of the installer's prefix is, by its Windows path.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Helper {
    /// QuickSFV checking the installed files against the repack's `.md5` list: done, it shows
    /// its result in a window that waits for a click.
    Verifier,
    Redist,
}

pub(crate) fn classify_helper(argv0: &str) -> Option<Helper> {
    let lower = argv0.to_ascii_lowercase().replace('/', "\\");
    let base = lower.rsplit('\\').next().unwrap_or(&lower);
    if !base.ends_with(".exe") {
        return None;
    }
    if base == "quicksfv.exe" {
        return Some(Helper::Verifier);
    }
    let in_redist = [
        "\\_redist\\",
        "\\__redist\\",
        "\\redist\\",
        "\\_commonredist\\",
    ]
    .iter()
    .any(|d| lower.contains(d));
    (in_redist || REDIST_NAMES.iter().any(|n| base.starts_with(n))).then_some(Helper::Redist)
}

/// The installer's Wine prefix and its drives, to find and judge the helpers it starts.
struct Helpers<'a> {
    prefix: &'a Path,
    drives: [(char, &'a Path); 2],
}

impl Helpers<'_> {
    /// A Windows path (`E:\game\_Redist`) as a path on the server, for the mapped drives.
    fn unix_path(&self, win: &str) -> Option<PathBuf> {
        let mut chars = win.chars();
        let letter = chars.next()?.to_ascii_lowercase();
        if chars.next() != Some(':') {
            return None;
        }
        let (_, root) = self.drives.iter().find(|(l, _)| *l == letter)?;
        let rest = &win[2..];
        let mut p = root.to_path_buf();
        for part in rest.split(['\\', '/']).filter(|s| !s.is_empty()) {
            if part == ".." {
                return None;
            }
            p.push(part);
        }
        Some(p)
    }

    /// End the helpers running now. `Ok(true)` when one was handled; `Err` when the repack's
    /// checksums show a damaged install.
    fn handle(&self, handled: &mut std::collections::HashSet<u32>) -> Res<bool> {
        let mut any = false;
        for (pid, argv0) in prefix_processes(self.prefix) {
            if handled.contains(&pid) {
                continue;
            }
            let Some(kind) = classify_helper(&argv0) else {
                continue;
            };
            handled.insert(pid);
            any = true;
            if kind == Helper::Verifier {
                let dir = argv0
                    .rsplit_once(['\\', '/'])
                    .and_then(|(d, _)| self.unix_path(d));
                match dir.map(|d| verify_md5_lists(&d, self.drives[1].1)) {
                    Some(Ok(0)) | None => {
                        tracing::warn!("repack checksum list not found; its check is skipped")
                    }
                    Some(Ok(n)) => tracing::info!(files = n, "repack checksums verified"),
                    Some(Err(e)) => return Err(e),
                }
            } else {
                tracing::info!(helper = %argv0, "skipping a repack's redistributable installer");
            }
            end_process(pid);
        }
        Ok(any)
    }
}

/// Processes running in `prefix` (by their `WINEPREFIX`), with their first argument: the
/// Windows path of the program under Wine.
#[cfg(target_os = "linux")]
fn prefix_processes(prefix: &Path) -> Vec<(u32, String)> {
    let want = format!("WINEPREFIX={}", prefix.display()).into_bytes();
    let Ok(rd) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let env = fs::read(e.path().join("environ")).ok()?;
            if !env.split(|b| *b == 0).any(|v| v == want.as_slice()) {
                return None;
            }
            let cmd = fs::read(e.path().join("cmdline")).ok()?;
            let argv0 = cmd.split(|b| *b == 0).next()?;
            Some((pid, String::from_utf8_lossy(argv0).into_owned()))
        })
        .collect()
}

#[cfg(not(target_os = "linux"))]
fn prefix_processes(_prefix: &Path) -> Vec<(u32, String)> {
    Vec::new()
}

#[cfg(unix)]
fn end_process(pid: u32) {
    if let Ok(pid) = i32::try_from(pid) {
        // SAFETY: kill(2) only sends a signal; the pid belongs to this installer's prefix.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

#[cfg(not(unix))]
fn end_process(_pid: u32) {}

/// A checksum list (`.sfv`, `.md5`, `.sha1`, `.crc`), by its name.
fn is_checksum_list(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| {
            ["sfv", "md5", "sha1", "sha256", "crc"].contains(&x.to_ascii_lowercase().as_str())
        })
}

/// Check the files listed in every `.md5` file of `dir` (QuickSFV's lists: `<md5> *<path>`,
/// paths relative to the list, Windows separators). Files must lie inside `root`. Returns how
/// many were checked.
pub(crate) fn verify_md5_lists(dir: &Path, root: &Path) -> Res<usize> {
    use md5::{Digest, Md5};
    let root = root.canonicalize()?;
    let mut checked = 0;
    let mut bad: Vec<String> = Vec::new();
    let lists = fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("md5")));
    for list in lists {
        let text = String::from_utf8_lossy(&fs::read(&list)?).into_owned();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            let Some((want, name)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let name = name.trim_start().trim_start_matches('*').replace('\\', "/");
            // Another checksum list (`0.sfv`): not a game file, and the installer may leave it
            // out or rewrite it.
            if is_checksum_list(&name) {
                continue;
            }
            let path = dir.join(&name);
            let ok = path
                .canonicalize()
                .ok()
                .filter(|p| p.starts_with(&root))
                .and_then(|p| {
                    let mut f = File::open(p).ok()?;
                    let mut h = Md5::new();
                    std::io::copy(&mut f, &mut h).ok()?;
                    Some(hex::encode(h.finalize()))
                })
                .is_some_and(|got| got.eq_ignore_ascii_case(want));
            checked += 1;
            if !ok {
                bad.push(name);
            }
        }
    }
    if bad.is_empty() {
        return Ok(checked);
    }
    let shown: Vec<&str> = bad.iter().take(3).map(String::as_str).collect();
    Err(UnpackError::failed(format!(
        "{} of {checked} installed files do not match the repack's checksums ({}{}): the \
         download is damaged",
        bad.len(),
        shown.join(", "),
        if bad.len() > 3 { ", ..." } else { "" }
    )))
}

/// A directory an installer should keep writing to, and how long it may stay unchanged.
struct Stall<'a> {
    dir: &'a Path,
    after: std::time::Duration,
}

fn stall_watch<'a>(out: &'a Path, cfg: &UnpackConfig) -> Option<Stall<'a>> {
    (cfg.installer_stall_secs > 0).then(|| Stall {
        dir: out,
        after: std::time::Duration::from_secs(cfg.installer_stall_secs),
    })
}

/// Run `cmd` to the end or until `timeout`. `Ok(None)` on success, `Ok(Some(code))` when it
/// exited with an error; output goes to `log` (its tail is in the error), else nowhere. With
/// `stall`, it is also stopped once its directory has not changed for that long.
fn wait_with_timeout(
    mut cmd: Command,
    timeout: std::time::Duration,
    what: &str,
    log: Option<&Path>,
    stall: Option<Stall<'_>>,
    helpers: Option<&Helpers<'_>>,
) -> Res<Option<i32>> {
    use std::process::Stdio;
    match log {
        Some(l) => {
            let f = File::create(l)?;
            cmd.stdout(f.try_clone()?).stderr(f);
        }
        None => {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    cmd.stdin(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|e| UnpackError::failed(format!("running {what}: {e}")))?;
    let start = std::time::Instant::now();
    // Measured now and then: a big tree takes a while to walk.
    let check_every = stall
        .as_ref()
        .map(|s| (s.after / 4).min(std::time::Duration::from_secs(30)));
    let mut seen = (stall.as_ref().map_or(0, |s| tree_size(s.dir)), start);
    let mut checked = start;
    let mut handled = std::collections::HashSet::new();
    let mut helpers_checked = start;
    loop {
        if let Some(st) = child.try_wait()? {
            return Ok((!st.success()).then(|| st.code().unwrap_or(-1)));
        }
        if let Some(h) = helpers {
            if helpers_checked.elapsed() >= HELPERS_EVERY {
                match h.handle(&mut handled) {
                    // Checking checksums writes nothing: that is not a stall.
                    Ok(true) => seen.1 = std::time::Instant::now(),
                    Ok(false) => {}
                    Err(e) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(e);
                    }
                }
                helpers_checked = std::time::Instant::now();
            }
        }
        if let (Some(s), Some(every)) = (&stall, check_every) {
            if checked.elapsed() >= every {
                checked = std::time::Instant::now();
                let size = tree_size(s.dir);
                if size != seen.0 {
                    seen = (size, checked);
                } else if seen.1.elapsed() >= s.after {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(UnpackError::failed(format!(
                        "{what} wrote nothing for {} minutes and was stopped: it is most likely \
                         showing an error (a damaged download, a full disk, or a file it could \
                         not create)",
                        s.after.as_secs().div_ceil(60)
                    )));
                }
            }
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(UnpackError::failed(format!(
                "{what} did not finish within {} minutes",
                timeout.as_secs() / 60
            )));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

fn extract_exe(file: &Path, out: &Path, cfg: &UnpackConfig) -> Res<()> {
    let inno = find_tool(&cfg.innoextract);
    if is_repack_installer(file, inno.as_deref()) {
        return run_installer(file, out, cfg);
    }
    let sevenz = find_tool(&cfg.sevenzip);
    let is_inno = sniff_inno(file);
    match (inno, sevenz) {
        (Some(i), z) => match innoextract_run(&i, file, out) {
            Ok(()) => Ok(()),
            Err(e) => match z {
                Some(z) if !is_inno => {
                    reset_dir(out)?;
                    sevenzip_extract(&z, file, out).map_err(|_| e)?;
                    not_pe_sections(file, out)
                }
                _ => Err(e),
            },
        },
        (None, _) if is_inno => Err(UnpackError::Unsupported(
            "this looks like a GOG / Inno Setup installer: install innoextract on the server \
             (or set [unpack] innoextract) to unpack it"
                .into(),
        )),
        (None, Some(z)) => {
            sevenzip_extract(&z, file, out).map_err(|e| match e {
                UnpackError::Failed(m) => UnpackError::Failed(format!(
                    "{m}; if this is an Inno Setup installer, install innoextract"
                )),
                o => o,
            })?;
            not_pe_sections(file, out)
        }
        (None, None) => Err(UnpackError::Unsupported(
            "unpacking .exe installers needs innoextract (GOG / Inno Setup) or 7z (NSIS) on \
             the server: install innoextract or p7zip-full"
                .into(),
        )),
    }
}

/// 7z opens any Windows program, not only NSIS installers: from one it cannot unpack it
/// extracts the program's own sections (`.text`, `.rsrc`, ...), which are not a game.
fn not_pe_sections(file: &Path, out: &Path) -> Res<()> {
    let sections = [".text", ".rdata", ".data", ".rsrc", ".reloc", ".pdata"];
    if sections.iter().any(|s| out.join(s).exists()) {
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Err(UnpackError::Unsupported(format!(
            "{name} is an installer Plume cannot unpack (neither Inno Setup nor NSIS): run it on \
             a PC and put the installed game's folder in the library instead"
        )));
    }
    Ok(())
}

fn extract_iso(file: &Path, out: &Path, cfg: &UnpackConfig) -> Res<()> {
    match find_tool(&cfg.sevenzip) {
        Some(z) => sevenzip_extract(&z, file, out),
        None => Err(UnpackError::Unsupported(
            "opening .iso disc images needs 7z on the server: install p7zip-full".into(),
        )),
    }
}

fn reset_dir(dir: &Path) -> std::io::Result<()> {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir)
}

fn extract_rar(file: &Path, out: &Path, cfg: &UnpackConfig) -> Res<()> {
    if let Some(u) = find_tool(&cfg.unrar) {
        return unrar_extract(&u, file, out);
    }
    if let Some(z) = find_tool(&cfg.sevenzip) {
        return sevenzip_extract(&z, file, out);
    }
    Err(UnpackError::Unsupported(
        "unpacking .rar archives needs unrar or 7z on the server: install unrar (or p7zip-full)"
            .into(),
    ))
}

// ---- tree post-processing -----------------------------------------------------------------

/// Drop symlinks, enforce the size cap on what external tools produced.
fn sanitize_tree(dir: &Path, budget: &mut Budget, count: bool) -> Res<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            fs::remove_file(&p)?;
            budget.skipped_links += 1;
        } else if ft.is_dir() {
            sanitize_tree(&p, budget, count)?;
        } else if ft.is_file() && count {
            budget.charge(entry.metadata()?.len())?;
        }
    }
    Ok(())
}

fn is_junk_name(n: &str) -> bool {
    matches!(n, "__MACOSX" | ".DS_Store" | "Thumbs.db")
}

/// What a disc image holds besides its installer: autorun files and folders (redistributables,
/// extras). Not part of the game.
fn is_disc_extra(name: &str, is_dir: bool) -> bool {
    is_dir || name.eq_ignore_ascii_case("autorun.inf")
}

/// Rename `from` to `to`, retrying for a while when the move is refused as "permission
/// denied" or "busy". On a Windows host (Docker Desktop) a folder or file that another program
/// has open cannot be moved: an antivirus or the search indexer looking at files just written,
/// or this server measuring progress. The error names both paths.
pub(super) fn move_path(from: &Path, to: &Path) -> Res<()> {
    let mut wait = std::time::Duration::from_millis(250);
    let mut waited = std::time::Duration::ZERO;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ResourceBusy
                ) && waited < MOVE_PATIENCE =>
            {
                std::thread::sleep(wait);
                waited += wait;
                wait = (wait * 2).min(std::time::Duration::from_secs(4));
            }
            Err(e) => {
                return Err(UnpackError::failed(format!(
                    "moving {} to {}: {e}{}",
                    from.display(),
                    to.display(),
                    if e.kind() == std::io::ErrorKind::PermissionDenied {
                        " (another program kept it open, or the folder is not writable)"
                    } else {
                        ""
                    }
                )))
            }
        }
    }
}

/// How long [`move_path`] keeps trying.
const MOVE_PATIENCE: std::time::Duration = std::time::Duration::from_secs(15);

/// If `dir` contains exactly one directory (ignoring macOS junk), return it.
fn single_subdir(dir: &Path) -> Option<PathBuf> {
    let mut only = None;
    for e in fs::read_dir(dir).ok()? {
        let e = e.ok()?;
        let name = e.file_name().to_string_lossy().into_owned();
        if is_junk_name(&name) {
            continue;
        }
        if only.is_some() || !e.file_type().ok()?.is_dir() {
            return None;
        }
        only = Some(e.path());
    }
    only
}

fn finalize_root(format: Format, dir: &Path) -> PathBuf {
    for junk in ["__MACOSX", ".DS_Store", "Thumbs.db"] {
        let p = dir.join(junk);
        if p.is_dir() {
            let _ = fs::remove_dir_all(&p);
        } else if p.exists() {
            let _ = fs::remove_file(&p);
        }
    }
    match format {
        Format::Exe => {
            let drop_dirs = |d: &Path, names: &[&str]| {
                for n in names {
                    let _ = fs::remove_dir_all(d.join(n));
                }
            };
            drop_dirs(dir, &["__redist", "tmp", "commonappdata"]);
            let app = dir.join("app");
            if app.is_dir() {
                drop_dirs(&app, &["__redist"]);
                return app;
            }
            dir.to_path_buf()
        }
        f if f.is_archive() => {
            let mut root = dir.to_path_buf();
            // Wrap `Game/...` (also `Game/Game/...` once).
            for _ in 0..2 {
                match single_subdir(&root) {
                    Some(s) => root = s,
                    None => break,
                }
            }
            root
        }
        _ => dir.to_path_buf(),
    }
}

fn is_empty_dir(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|mut r| r.next().is_none())
        .unwrap_or(true)
}

/// Move the contents of `src` into `dst`, merging directories and replacing files.
fn merge_dir(src: &Path, dst: &Path) -> Res<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        let is_dir = e.file_type()?.is_dir();
        match fs::symlink_metadata(&to) {
            Ok(md) if md.is_dir() && is_dir => merge_dir(&e.path(), &to)?,
            Ok(md) => {
                if md.is_dir() {
                    fs::remove_dir_all(&to)?;
                } else {
                    fs::remove_file(&to)?;
                }
                move_path(&e.path(), &to)?;
            }
            Err(_) => move_path(&e.path(), &to)?,
        }
    }
    Ok(())
}

// ---- entry point ---------------------------------------------------------------------------

pub struct Unpacked {
    pub files: usize,
    pub skipped_links: usize,
}

/// Unpack `sources` (in order, later files overlay earlier ones) into a fresh staging
/// directory under `unpack_dir`, then atomically swap it in as `<unpack_dir>/<slug>`.
pub fn unpack_game(
    cfg: &UnpackConfig,
    slug: &str,
    sources: &[PathBuf],
    unpack_dir: &Path,
    watch: &Watch,
) -> Res<Unpacked> {
    let staging_root = unpack_dir.join(".staging");
    fs::create_dir_all(&staging_root)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = staging_root.join(format!("{slug}-{nanos}"));
    fs::create_dir_all(&staging)?;
    let result = unpack_into(cfg, sources, &staging, watch).and_then(|merged| {
        watch.pause();
        let stats = count_files(&merged.0);
        let final_dir = unpack_dir.join(slug);
        let old = staging.join("old");
        if final_dir.exists() {
            move_path(&final_dir, &old)?;
        }
        if let Err(e) = move_path(&merged.0, &final_dir) {
            if old.exists() {
                let _ = move_path(&old, &final_dir);
            }
            return Err(e);
        }
        Ok(Unpacked {
            files: stats,
            skipped_links: merged.1,
        })
    });
    let _ = fs::remove_dir_all(&staging);
    result
}

fn count_files(dir: &Path) -> usize {
    let mut n = 0;
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => n += count_files(&e.path()),
                Ok(_) => n += 1,
                Err(_) => {}
            }
        }
    }
    n
}

/// Copy a plain layer (a game folder, or an update that came unpacked) into `out`. Links are
/// skipped like everywhere else; the base folder's own add-on folders are left out, since
/// they are layers of their own.
fn copy_tree(src: &Path, out: &Path, skip_addons: bool, budget: &mut Budget) -> Res<()> {
    fs::create_dir_all(out)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let lossy = name.to_string_lossy();
        if skip_addons && super::is_addon_dir(&lossy) {
            continue;
        }
        let ft = entry.file_type()?;
        let to = out.join(&name);
        if ft.is_symlink() {
            budget.skipped_links += 1;
        } else if ft.is_dir() {
            copy_tree(&entry.path(), &to, false, budget)?;
        } else if ft.is_file() {
            budget.charge(entry.metadata()?.len())?;
            fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

fn unpack_into(
    cfg: &UnpackConfig,
    sources: &[PathBuf],
    staging: &Path,
    watch: &Watch,
) -> Res<(PathBuf, usize)> {
    let mut budget = Budget::new(cfg.max_unpack_bytes);
    let merged = staging.join("out");
    for (i, src) in sources.iter().enumerate() {
        if src.is_dir() {
            let part = staging.join(format!("part{i}"));
            let total = Total::About(tree_size(src));
            watch.begin(&part, UnpackPhase::Unpacking, total);
            copy_tree(src, &part, i == 0, &mut budget)?;
            if i == 0 && !merged.exists() {
                watch.pause();
                move_path(&part, &merged)?;
            } else {
                merge_dir(&part, &merged)?;
            }
            continue;
        }
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let format = Format::from_name(&name)
            .ok_or_else(|| UnpackError::failed(format!("unrecognised file type: {name}")))?;
        let part = staging.join(format!("part{i}"));
        fs::create_dir_all(&part)?;
        announce(cfg, watch, format, src, &part, i == 0);
        extract_one(cfg, format, src, &part, &mut budget)?;
        // Native extractors already counted bytes; external tools are measured afterwards.
        sanitize_tree(&part, &mut budget, format.external())?;
        let mut root = finalize_root(format, &part);
        if format.is_archive() {
            let work = staging.join(format!("part{i}-nested"));
            let nest = Nest {
                depth: 1,
                disc: format == Format::Iso,
                base: i == 0,
            };
            root = unpack_nested(cfg, root, &work, &mut budget, nest, watch)?;
        }
        if is_empty_dir(&root) {
            return Err(UnpackError::failed(format!(
                "{name}: no files were extracted"
            )));
        }
        watch.pause();
        if i == 0 && !merged.exists() {
            move_path(&root, &merged)?;
        } else {
            merge_dir(&root, &merged)?;
        }
    }
    Ok((merged, budget.skipped_links))
}

/// How deep [`unpack_nested`] looks: an archive holding an installer, or an archive holding an
/// archive that holds one.
const MAX_NESTING: usize = 2;

/// The installers/archives to unpack when an extracted archive holds nothing else.
///
/// Game releases are often an archive that wraps the real installer (`setup_game.exe`, maybe
/// with `-N.bin` parts) next to a README, `.nfo` or `.url` links. Then the game is what the
/// installer holds. `None` when the tree has a subdirectory or a file that is neither an
/// installer/archive nor ignorable, as a game's own `Game.exe` is (an `.exe` only counts as an
/// installer when named like one or when it has `.bin` parts, see [`super::classify_names`]).
/// In a disc image (`disc`) the extras next to the installer are left out ([`is_disc_extra`]).
fn nested_sources(dir: &Path, disc: bool) -> Option<Vec<PathBuf>> {
    let mut names = Vec::new();
    for e in fs::read_dir(dir).ok()? {
        let e = e.ok()?;
        let name = e.file_name().to_string_lossy().into_owned();
        if is_junk_name(&name) {
            continue;
        }
        let is_file = e.file_type().ok()?.is_file();
        if disc && is_disc_extra(&name, !is_file) {
            continue;
        }
        if !is_file {
            return None;
        }
        names.push(name);
    }
    let (mut primaries, _parts) = super::classify_names(&names)?;
    // `.bin` parts are read by innoextract next to their installer, never extracted alone.
    // Inside an archive a `.sh` is usually the game's own launcher: it only counts when it
    // really is a GOG MojoSetup installer.
    let installer = |p: &String| match Format::from_name(p) {
        None | Some(Format::Apple) => false,
        Some(Format::MojoSh) => matches!(mojo_zip(&dir.join(p)), Ok(Some(_))),
        Some(_) => true,
    };
    if !primaries.iter().all(installer) {
        return None;
    }
    primaries.sort();
    Some(primaries.into_iter().map(|p| dir.join(p)).collect())
}

pub(super) fn tree_size(dir: &Path) -> u64 {
    let mut n = 0;
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => n += tree_size(&e.path()),
                Ok(_) => n += e.metadata().map(|m| m.len()).unwrap_or(0),
                Err(_) => {}
            }
        }
    }
    n
}

/// Tell `watch` what extracting `file` into `out` will take. `base`: this is the game itself,
/// not an update or add-on laid over it, so an installer ends up with the size its store gives.
fn announce(
    cfg: &UnpackConfig,
    watch: &Watch,
    format: Format,
    file: &Path,
    out: &Path,
    base: bool,
) {
    let len = |p: &Path| fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let repack =
        format == Format::Exe && is_repack_installer(file, find_tool(&cfg.innoextract).as_deref());
    let phase = if repack {
        UnpackPhase::Installing
    } else {
        UnpackPhase::Unpacking
    };
    let listed = |n: Option<u64>| n.map_or(Total::Unknown, Total::Exact);
    let total = match format {
        Format::Zip => listed(zip_total(file)),
        Format::SevenZ => listed(sevenz_total(file)),
        // Neither is compressed.
        Format::Iso | Format::Tar(TarComp::None) => Total::About(len(file)),
        Format::Exe | Format::MojoSh if base => Total::Game {
            packed: if repack { repack_len(file) } else { len(file) },
        },
        _ => Total::Unknown,
    };
    watch.begin(out, phase, total);
}

/// Extracted size of a zip, from its directory.
fn zip_total(file: &Path) -> Option<u64> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(file).ok()?)).ok()?;
    let mut n = 0u64;
    for i in 0..zip.len() {
        n = n.saturating_add(zip.by_index_raw(i).ok()?.size());
    }
    Some(n)
}

/// Extracted size of a 7z archive, from its header.
fn sevenz_total(file: &Path) -> Option<u64> {
    let reader = sevenz_rust::SevenZReader::open(file, sevenz_rust::Password::empty()).ok()?;
    let files = &reader.archive().files;
    Some(files.iter().fold(0, |n, f| f.size().saturating_add(n)))
}

/// A repack's installer and the archives next to it.
fn repack_len(setup: &Path) -> u64 {
    let Some(rd) = setup.parent().and_then(|d| fs::read_dir(d).ok()) else {
        return 0;
    };
    rd.flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            n.ends_with(".bin") || n.ends_with(".exe")
        })
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

/// Where an extracted archive stands, for [`unpack_nested`].
#[derive(Clone, Copy)]
struct Nest {
    depth: usize,
    /// It came out of a disc image.
    disc: bool,
    /// It is the game itself, not an update or add-on.
    base: bool,
}

/// If the extracted archive at `root` holds only installers/archives ([`nested_sources`]),
/// unpack those (in name order, later ones overlaying earlier ones) under `work` and return
/// that tree instead. Otherwise `root` is the game and is returned unchanged.
fn unpack_nested(
    cfg: &UnpackConfig,
    root: PathBuf,
    work: &Path,
    budget: &mut Budget,
    nest: Nest,
    watch: &Watch,
) -> Res<PathBuf> {
    let Nest { depth, disc, base } = nest;
    if depth > MAX_NESTING {
        return Ok(root);
    }
    let Some(sources) = nested_sources(&root, disc) else {
        if disc {
            // A disc image is not a game folder: without an installer it is nothing to play.
            return Err(UnpackError::Unsupported(
                "this disc image holds no installer or archive Plume can unpack: install the game \
                 on a PC and put its folder in the library instead"
                    .into(),
            ));
        }
        return Ok(root);
    };
    let wrapper_bytes = tree_size(&root);
    let merged = work.join("out");
    for (j, src) in sources.iter().enumerate() {
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(format) = Format::from_name(&name) else {
            continue; // nested_sources only returns recognised formats
        };
        let part = work.join(format!("p{j}"));
        fs::create_dir_all(&part)?;
        announce(cfg, watch, format, src, &part, base && j == 0);
        extract_one(cfg, format, src, &part, budget)?;
        sanitize_tree(&part, budget, format.external())?;
        let mut r = finalize_root(format, &part);
        if format.is_archive() {
            r = unpack_nested(
                cfg,
                r,
                &work.join(format!("p{j}-nested")),
                budget,
                Nest {
                    depth: depth + 1,
                    disc: format == Format::Iso,
                    base: base && j == 0,
                },
                watch,
            )?;
        }
        if is_empty_dir(&r) {
            return Err(UnpackError::failed(format!(
                "{name} (inside the archive): no files were extracted"
            )));
        }
        if !merged.exists() {
            move_path(&r, &merged)?;
        } else {
            merge_dir(&r, &merged)?;
        }
    }
    if disc {
        apply_disc_crack(&root, &merged)?;
    }
    // The wrapper (installers, README, links) was counted when the outer archive was
    // extracted; only what the installers hold is the game.
    budget.refund(wrapper_bytes);
    Ok(merged)
}

/// Folder names a scene release puts its crack in, on the disc next to the installer: the
/// group's name, or plain `Crack`. Its files go over the installed game.
const CRACK_DIRS: &[&str] = &[
    "crack",
    "rune",
    "codex",
    "tenoke",
    "skidrow",
    "plaza",
    "cpy",
    "empress",
    "doge",
    "flt",
    "hoodlum",
    "reloaded",
    "razor1911",
    "darksiders",
    "tinyiso",
    "simplex",
    "elamigos",
];

/// A disc's crack folder ([`CRACK_DIRS`]) laid over the game the disc's installer produced.
/// It is laid where its files replace ones the installer wrote (`RUNE/Ship/Hades2.exe` over
/// `Ship/Hades2.exe`, at the game's root or one folder down); when nothing lines up the game is
/// left as installed.
fn apply_disc_crack(disc: &Path, game: &Path) -> Res<()> {
    let Ok(rd) = fs::read_dir(disc) else {
        return Ok(());
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if !CRACK_DIRS.contains(&name.as_str()) || !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let crack = e.path();
        match crack_target(&crack, game) {
            Some(base) => {
                tracing::info!(crack = %name, into = %base.display(), "applying the disc's crack");
                merge_dir(&crack, &base)?;
            }
            None => tracing::warn!(
                crack = %name,
                "the disc's crack folder matches no installed file; left out"
            ),
        }
    }
    Ok(())
}

/// Where `crack` belongs in `game`: the folder (the root, or a folder directly in it) in which
/// one of the crack's files replaces an installed file.
fn crack_target(crack: &Path, game: &Path) -> Option<PathBuf> {
    fn walk(dir: &Path, rel: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let r = rel.join(e.file_name());
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&e.path(), &r, out),
                Ok(t) if t.is_file() => out.push(r),
                _ => {}
            }
        }
    }
    let mut files = Vec::new();
    walk(crack, Path::new(""), &mut files);
    let mut bases = vec![game.to_path_buf()];
    if let Ok(rd) = fs::read_dir(game) {
        let mut subs: Vec<PathBuf> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect();
        subs.sort();
        bases.extend(subs);
    }
    bases
        .into_iter()
        .find(|b| files.iter().any(|f| b.join(f).is_file()))
}

fn extract_one(
    cfg: &UnpackConfig,
    format: Format,
    file: &Path,
    out: &Path,
    budget: &mut Budget,
) -> Res<()> {
    match format {
        Format::Zip => open_zip(file, out, budget),
        Format::SevenZ => extract_7z(file, out, budget),
        Format::Tar(c) => extract_tar(file, c, out, budget),
        Format::MojoSh => extract_mojo(file, out, budget),
        Format::Rar => extract_rar(file, out, cfg),
        Format::Exe => extract_exe(file, out, cfg),
        Format::Iso => extract_iso(file, out, cfg),
        Format::Apple => Err(UnpackError::Unsupported(
            "macOS .dmg/.pkg installers cannot be unpacked on the server: extract the game \
             and place its folder in the library instead"
                .into(),
        )),
    }
}

#[cfg(test)]
mod repack_tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn repack_folders() {
        // FitGirl: setup.exe, its own archives, an MD5 folder and a verify script.
        assert!(is_repack_listing(
            &names(&[
                "setup.exe",
                "fitgirl-01.bin",
                "fg-optional-bonus.bin",
                "Verify BIN files before installation.bat"
            ]),
            &names(&["MD5"])
        ));
        // Archives with an unusual name still count with an MD5 folder.
        assert!(is_repack_listing(
            &names(&["setup.exe", "data-01.bin"]),
            &names(&["MD5", "_Redist"])
        ));
        // GOG: the parts carry the installer's name; innoextract handles those.
        assert!(!is_repack_listing(
            &names(&["setup_game_1.0.exe", "setup_game_1.0-1.bin"]),
            &[]
        ));
        // A .bin of some other name but no repack marker: not sure enough.
        assert!(!is_repack_listing(&names(&["setup.exe", "data.bin"]), &[]));
        // No installer.
        assert!(!is_repack_listing(
            &names(&["fitgirl-01.bin"]),
            &names(&["MD5"])
        ));
        assert_eq!(
            repack_setup(&names(&["setup-helper.exe", "Setup.exe"])).map(String::as_str),
            Some("Setup.exe")
        );
    }

    #[test]
    fn installers_that_unpack_their_archives_at_install() {
        // A scene release (RUNE): setup.exe + setup-1.bin, the game in a FreeArc archive.
        let isdone = "Listing \"Hades II\" - setup data version 5.5.0.1 (unicode)\n \
             - \"tmp/ISDone.dll\" [temp] (446 KiB)\n - \"tmp/english.ini\" [temp] (15.4 KiB)\n \
             - \"tmp/unarc.dll\" [temp] (368 KiB)\nDone.\n";
        assert!(listing_unpacks_at_install(isdone));
        // GOG: real game files (their parts are read by innoextract).
        let gog = " - \"app/game.exe\" (12 MiB)\n - \"tmp/isdone.dll\" [temp] (1 KiB)\n";
        assert!(!listing_unpacks_at_install(gog));
        // Only temporary files, but no archive unpacker among them.
        assert!(!listing_unpacks_at_install(
            " - \"tmp/english.ini\" [temp] (1 KiB)\n"
        ));
        assert!(!listing_unpacks_at_install(""));
    }

    #[test]
    fn a_disc_crack_goes_over_the_installed_files() {
        let tmp = tempfile::tempdir().unwrap();
        let (disc, game) = (tmp.path().join("disc"), tmp.path().join("game"));
        fs::create_dir_all(disc.join("RUNE/Ship")).unwrap();
        fs::write(disc.join("RUNE/Ship/Hades2.exe"), "cracked").unwrap();
        fs::write(disc.join("RUNE/Ship/steam_emu.ini"), "emu").unwrap();
        fs::create_dir_all(disc.join("Redist")).unwrap();
        fs::write(disc.join("Redist/vcredist.exe"), "x").unwrap();
        fs::create_dir_all(game.join("Ship")).unwrap();
        fs::write(game.join("Ship/Hades2.exe"), "original").unwrap();
        apply_disc_crack(&disc, &game).unwrap();
        assert_eq!(
            fs::read_to_string(game.join("Ship/Hades2.exe")).unwrap(),
            "cracked"
        );
        assert!(game.join("Ship/steam_emu.ini").is_file());
        assert!(!game.join("vcredist.exe").exists() && !game.join("Redist").exists());

        // One folder down (the installer made a folder named after the game).
        let (disc2, game2) = (tmp.path().join("disc2"), tmp.path().join("game2"));
        fs::create_dir_all(disc2.join("CODEX")).unwrap();
        fs::write(disc2.join("CODEX/game.exe"), "cracked").unwrap();
        fs::create_dir_all(game2.join("The Game")).unwrap();
        fs::write(game2.join("The Game/game.exe"), "original").unwrap();
        apply_disc_crack(&disc2, &game2).unwrap();
        assert_eq!(
            fs::read_to_string(game2.join("The Game/game.exe")).unwrap(),
            "cracked"
        );

        // Nothing lines up: left out.
        let (disc3, game3) = (tmp.path().join("disc3"), tmp.path().join("game3"));
        fs::create_dir_all(disc3.join("Crack")).unwrap();
        fs::write(disc3.join("Crack/other.dll"), "x").unwrap();
        fs::create_dir_all(&game3).unwrap();
        fs::write(game3.join("game.exe"), "original").unwrap();
        apply_disc_crack(&disc3, &game3).unwrap();
        assert!(!game3.join("other.dll").exists());
    }
}

#[cfg(test)]
mod total_tests {
    use super::*;

    #[test]
    fn archives_list_their_extracted_size() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        fs::create_dir_all(src.join("data")).unwrap();
        fs::write(src.join("game.exe"), vec![0u8; 5000]).unwrap();
        fs::write(src.join("data/a.pak"), vec![1u8; 300]).unwrap();
        let sz = tmp.path().join("a.7z");
        sevenz_rust::compress_to_path(&src, &sz).unwrap();
        assert_eq!(sevenz_total(&sz), Some(5300));

        let zp = tmp.path().join("a.zip");
        let mut w = zip::ZipWriter::new(File::create(&zp).unwrap());
        w.start_file("game.exe", zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(&vec![0u8; 5000]).unwrap();
        w.finish().unwrap();
        assert_eq!(zip_total(&zp), Some(5000));
        assert_eq!(zip_total(&sz), None);
        assert_eq!(tree_size(&src), 5300);
    }

    #[test]
    fn a_repack_is_as_big_as_its_archives() {
        let tmp = tempfile::tempdir().unwrap();
        for (n, len) in [
            ("setup.exe", 10),
            ("fitgirl-01.bin", 200),
            ("readme.txt", 9),
        ] {
            fs::write(tmp.path().join(n), vec![0u8; len]).unwrap();
        }
        assert_eq!(repack_len(&tmp.path().join("setup.exe")), 210);
    }
}

#[cfg(test)]
mod helper_tests {
    use super::*;

    #[test]
    fn post_install_helpers_are_recognised() {
        assert_eq!(
            classify_helper(r"E:\game\_Redist\QuickSFV.exe"),
            Some(Helper::Verifier)
        );
        assert_eq!(
            classify_helper(r"E:\game\_Redist\dxwebsetup.exe"),
            Some(Helper::Redist)
        );
        assert_eq!(
            classify_helper(r"C:\users\plume\Temp\IXP000.TMP\dxwsetup.exe"),
            Some(Helper::Redist)
        );
        assert_eq!(
            classify_helper(r"C:\ProgramData\Package Cache\x\VC_redist.x64.exe"),
            Some(Helper::Redist)
        );
        // The installer itself, its decompressors and Wine's own programs are left alone.
        for keep in [
            r"D:\setup.exe",
            r"C:\users\plume\Temp\is-L40D6.tmp\CLS-srep_x64.exe",
            r"C:\windows\system32\services.exe",
            "/usr/lib/wine/wineserver64",
        ] {
            assert_eq!(classify_helper(keep), None, "{keep}");
        }
    }

    #[test]
    fn repack_checksums() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("game");
        fs::create_dir_all(root.join("_Redist")).unwrap();
        fs::create_dir_all(root.join("Data")).unwrap();
        fs::write(root.join("Game.exe"), b"game").unwrap();
        fs::write(root.join("Data/a.pak"), b"pak").unwrap();
        let list = |entries: &str| fs::write(root.join("_Redist/fitgirl.md5"), entries).unwrap();
        let good = |s: &str| {
            use md5::{Digest, Md5};
            hex::encode(Md5::digest(s.as_bytes()))
        };
        // CRLF and a comment, as QuickSFV writes them.
        list(&format!(
            "; made by QuickSFV\r\n{} *..\\Game.exe\r\n{} *..\\Data\\a.pak\r\n",
            good("game"),
            good("pak")
        ));
        assert_eq!(
            verify_md5_lists(&root.join("_Redist"), tmp.path()).unwrap(),
            2
        );
        // A damaged file, and one outside the game, fail.
        list(&format!(
            "{} *..\\Game.exe\r\n{} *..\\Data\\a.pak\r\n",
            good("game"),
            good("other")
        ));
        let e = verify_md5_lists(&root.join("_Redist"), tmp.path()).unwrap_err();
        assert!(
            matches!(&e, UnpackError::Failed(m) if m.contains("Data/a.pak")),
            "{e:?}"
        );
        // A checksum list named in the list (Stardew Valley's `0.sfv`) is not a game file:
        // missing or different, it is skipped.
        list(&format!(
            "{} *..\\Game.exe\r\n{} *0.sfv\r\n{} *..\\Data\\a.pak\r\n",
            good("game"),
            good("whatever"),
            good("pak")
        ));
        assert_eq!(
            verify_md5_lists(&root.join("_Redist"), tmp.path()).unwrap(),
            2
        );
        fs::write(tmp.path().join("outside.txt"), b"x").unwrap();
        list(&format!("{} *..\\..\\..\\outside.txt\r\n", good("x")));
        assert!(verify_md5_lists(&root.join("_Redist"), &root).is_err());
    }
}

#[cfg(test)]
mod move_tests {
    use super::*;

    /// A folder that cannot be moved for a moment (on Linux: no write permission on it, which
    /// moving it to another parent needs) is moved once it can be.
    #[cfg(unix)]
    #[test]
    fn a_move_refused_for_a_moment_is_retried() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let held = tmp.path().join("a/game");
        fs::create_dir_all(&held).unwrap();
        fs::write(held.join("Game.exe"), b"x").unwrap();
        fs::create_dir_all(tmp.path().join("b")).unwrap();
        fs::set_permissions(&held, fs::Permissions::from_mode(0o555)).unwrap();
        let release = {
            let held = held.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(600));
                fs::set_permissions(&held, fs::Permissions::from_mode(0o755)).unwrap();
            })
        };
        let to = tmp.path().join("b/game");
        move_path(&held, &to).unwrap();
        release.join().unwrap();
        assert!(to.join("Game.exe").is_file());
    }

    #[test]
    fn a_failed_move_names_both_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let e = move_path(&tmp.path().join("missing"), &tmp.path().join("to")).unwrap_err();
        assert!(matches!(&e, UnpackError::Failed(m) if m.contains("missing") && m.contains("to")));
    }
}
