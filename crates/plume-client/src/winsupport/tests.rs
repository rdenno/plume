use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::IntoResponse;
use sha2::{Digest, Sha256};

use super::selftest::{run_with, Options};
use super::*;

/// A download server with range support. `honour_range` can be switched off.
#[derive(Clone, Default)]
struct Files {
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    ranges: Arc<Mutex<Vec<String>>>,
    requests: Arc<AtomicUsize>,
    ignore_range: Arc<AtomicBool>,
}

async fn serve(State(files): State<Files>, uri: Uri, headers: HeaderMap) -> impl IntoResponse {
    files.requests.fetch_add(1, Ordering::SeqCst);
    let Some(body) = files.files.lock().unwrap().get(uri.path()).cloned() else {
        return (StatusCode::NOT_FOUND, HeaderMap::new(), Vec::new());
    };
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    if let Some(range) = range {
        files.ranges.lock().unwrap().push(range.to_string());
    }
    let start = range
        .filter(|_| !files.ignore_range.load(Ordering::SeqCst))
        .and_then(|r| {
            r.strip_prefix("bytes=")?
                .strip_suffix('-')?
                .parse::<usize>()
                .ok()
        });
    match start {
        Some(start) if start < body.len() => {
            let mut out = HeaderMap::new();
            let range = format!("bytes {start}-{}/{}", body.len() - 1, body.len());
            out.insert(header::CONTENT_RANGE, range.parse().unwrap());
            (StatusCode::PARTIAL_CONTENT, out, body[start..].to_vec())
        }
        _ => (StatusCode::OK, HeaderMap::new(), body),
    }
}

async fn server(files: Files) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().fallback(serve).with_state(files);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

fn leak(text: impl Into<String>) -> &'static str {
    Box::leak(text.into().into_boxed_str())
}

fn tar_of(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, data, mode) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(*mode);
        header.set_cksum();
        tar.append_data(&mut header, path, *data).unwrap();
    }
    tar.into_inner().unwrap()
}

fn xz(data: &[u8]) -> Vec<u8> {
    let mut out = xz2::write::XzEncoder::new(Vec::new(), 1);
    out.write_all(data).unwrap();
    out.finish().unwrap()
}

fn zst(data: &[u8]) -> Vec<u8> {
    zstd::encode_all(data, 1).unwrap()
}

fn pin(
    base: &str,
    files: &Files,
    id: &'static str,
    version: &'static str,
    archive: Archive,
    data: Vec<u8>,
    key_files: &'static [&'static str],
) -> Component {
    let path = format!("/{id}-{version}.wcp");
    let component = Component {
        id,
        name: id,
        version,
        url: leak(format!("{base}{path}")),
        size: data.len() as u64,
        sha256: leak(hex::encode(Sha256::digest(&data))),
        unpacked_size: 1000,
        archive,
        license: "test",
        source: "test",
        key_files,
    };
    files.files.lock().unwrap().insert(path, data);
    component
}

/// A stand-in for Wine: a shell script that answers like the real one. `$BROKEN` names a
/// command that fails.
const WINE: &str = r#"#!/bin/sh
case "$*" in
  --version) echo wine-11.0 ;;
  "wineboot -u") [ -f "$WINEPREFIX/system.reg" ] ;;
  "cmd /c ver") echo "Microsoft Windows 10.0.19045" ;;
  *probe-x86_64.exe)
    echo "Loaded libarm64ecfex.dll"
    echo "plume-probe x86_64 int=6fbe40e5 float=0019197c" ;;
  *probe-x86.exe)
    # Only works without memory ordering emulation, as under qemu-user.
    [ "$FEX_TSOENABLED" = 0 ] || exit 5
    echo "Loaded libwow64fex.dll"
    echo "plume-probe x86 int=6fbe40e5 float=0019197c" ;;
  *) exit 1 ;;
esac
"#;

async fn fake_components(base: &str, files: &Files, wine: &str) -> &'static [Component] {
    let template = xz(&tar_of(&[
        (".wine/system.reg", b"REGEDIT", 0o644),
        (
            ".wine/drive_c/windows/system32/keep.dll",
            b"template",
            0o644,
        ),
        (".wine/dosdevices/e:", b"skipped", 0o644),
    ]));
    let proton = zst(&tar_of(&[
        ("bin/wine", wine.as_bytes(), 0o755),
        ("bin/wineserver", b"#!/bin/sh\nexit 0\n", 0o755),
        ("lib/wine/aarch64-unix/ntdll.so", b"so", 0o755),
        ("lib/wine/aarch64-windows/ntdll.dll", b"arm", 0o644),
        ("lib/wine/aarch64-windows/keep.dll", b"proton", 0o644),
        ("lib/wine/aarch64-windows/libfoo.a", b"static", 0o644),
        ("lib/wine/i386-windows/ntdll.dll", b"x86", 0o644),
        ("prefixPack.txz", &template, 0o644),
    ]));
    let fex = xz(&tar_of(&[
        ("./system32/libarm64ecfex.dll", b"ec", 0o644),
        ("./system32/libwow64fex.dll", b"wow", 0o644),
    ]));
    Box::leak(Box::new([
        pin(
            base,
            files,
            PROTON,
            "1",
            Archive::TarZstd,
            proton,
            COMPONENTS[0].key_files,
        ),
        pin(
            base,
            files,
            FEXCORE,
            "1",
            Archive::TarXz,
            fex,
            COMPONENTS[1].key_files,
        ),
    ]))
}

async fn install(support: &WindowsSupport) -> Result<()> {
    support
        .install(Arc::new(AtomicBool::new(false)), Arc::new(|_| {}))
        .await
}

fn options() -> Options {
    Options {
        require_arm64: false,
        prefix_space: 0,
        ..Options::default()
    }
}

#[test]
fn pins_are_well_formed() {
    for c in &COMPONENTS {
        assert!(
            c.url.starts_with("https://downloads.gamenative.app/"),
            "{}",
            c.url
        );
        assert_eq!(c.sha256.len(), 64);
        assert!(c.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(c.url.ends_with(&format!("{}.wcp", c.version)));
        assert!(c.size > 0 && c.unpacked_size > c.size);
    }
}

#[tokio::test]
async fn installs_updates_and_removes() {
    let dir = tempfile::tempdir().unwrap();
    let files = Files::default();
    let base = server(files.clone()).await;
    let components = fake_components(&base, &files, WINE).await;
    let support = WindowsSupport::with_components(dir.path(), components);

    let status = support.status();
    assert!(!status.installed && !status.present);
    assert_eq!(
        status.download_bytes,
        components.iter().map(|c| c.size).sum::<u64>()
    );

    install(&support).await.unwrap();
    let status = support.status();
    assert!(status.installed && !status.update_available);
    assert_eq!((status.download_bytes, status.required_bytes), (0, 0));
    let proton = support.component_dir(PROTON);
    assert!(!proton.join("lib/wine/aarch64-windows/libfoo.a").exists());
    let mode = std::fs::metadata(proton.join("bin/wine"))
        .unwrap()
        .permissions();
    assert_eq!(mode.mode() & 0o777, 0o755);
    // The archives are not kept once unpacked, and nothing is fetched again.
    assert_eq!(
        std::fs::read_dir(support.root().join("downloads"))
            .unwrap()
            .count(),
        0
    );
    let requests = files.requests.load(Ordering::SeqCst);
    install(&support).await.unwrap();
    assert_eq!(files.requests.load(Ordering::SeqCst), requests);

    // A damaged install is noticed and repaired.
    std::fs::remove_file(proton.join("bin/wineserver")).unwrap();
    assert_eq!(support.status().components[0].state, ComponentState::Broken);
    install(&support).await.unwrap();
    assert!(support.status().installed);

    // A newer pin shows as an update and replaces the old files.
    let fex = xz(&tar_of(&[
        ("system32/libarm64ecfex.dll", b"newer", 0o644),
        ("system32/libwow64fex.dll", b"newer", 0o644),
    ]));
    let newer: &'static [Component] = Box::leak(Box::new([
        components[0],
        pin(
            &base,
            &files,
            FEXCORE,
            "2",
            Archive::TarXz,
            fex,
            COMPONENTS[1].key_files,
        ),
    ]));
    let support = WindowsSupport::with_components(dir.path(), newer);
    let status = support.status();
    assert!(status.update_available && !status.installed);
    assert_eq!(status.components[1].installed_version.as_deref(), Some("1"));
    install(&support).await.unwrap();
    assert!(support.status().installed);
    let dll = support
        .component_dir(FEXCORE)
        .join("system32/libwow64fex.dll");
    assert_eq!(std::fs::read(dll).unwrap(), b"newer");

    support.remove().unwrap();
    assert!(!support.status().present);
    support.remove().unwrap();
}

#[tokio::test]
async fn downloads_resume_and_are_verified() {
    let dir = tempfile::tempdir().unwrap();
    let files = Files::default();
    let base = server(files.clone()).await;
    let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    files
        .files
        .lock()
        .unwrap()
        .insert("/f".into(), data.clone());
    let sha = hex::encode(Sha256::digest(&data));
    let url = format!("{base}/f");
    let dest = dir.path().join("downloads/f");
    let part = dir.path().join("downloads/f.part");
    let request = download::Request {
        url: &url,
        size: data.len() as u64,
        sha256: &sha,
        dest: &dest,
    };
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let go = AtomicBool::new(false);

    std::fs::create_dir_all(part.parent().unwrap()).unwrap();
    std::fs::write(&part, &data[..40_000]).unwrap();
    download::fetch(&client, &request, &go, &|_| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    assert_eq!(files.ranges.lock().unwrap().last().unwrap(), "bytes=40000-");

    // A server that ignores the range sends everything again.
    std::fs::remove_file(&dest).unwrap();
    std::fs::write(&part, &data[..40_000]).unwrap();
    files.ignore_range.store(true, Ordering::SeqCst);
    download::fetch(&client, &request, &go, &|_| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), data);

    // A wrong file is deleted, not kept and not installed.
    std::fs::remove_file(&dest).unwrap();
    files.ignore_range.store(false, Ordering::SeqCst);
    std::fs::write(&part, vec![0u8; 40_000]).unwrap();
    let error = download::fetch(&client, &request, &go, &|_| {}).await;
    assert!(error.unwrap_err().to_string().contains("checksum"));
    assert!(!dest.exists() && !part.exists());

    // Cancelling keeps what arrived.
    let stop = AtomicBool::new(true);
    assert!(download::fetch(&client, &request, &stop, &|_| {})
        .await
        .is_err());
    assert!(!dest.exists());
}

fn unpacked(entries: impl FnOnce(&mut tar::Builder<Vec<u8>>)) -> Result<tempfile::TempDir> {
    let mut tar = tar::Builder::new(Vec::new());
    entries(&mut tar);
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("a.tar.zst");
    std::fs::write(&archive, zst(&tar.into_inner().unwrap())).unwrap();
    unpack::unpack(
        &archive,
        Archive::TarZstd,
        &dir.path().join("out"),
        &unpack::without_junk,
        &AtomicBool::new(false),
        &|_| {},
    )?;
    Ok(dir)
}

/// Writes the name straight into the header: `tar::Builder` refuses such paths itself.
fn raw_file(tar: &mut tar::Builder<Vec<u8>>, path: &str) {
    let mut header = tar::Header::new_gnu();
    header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
    header.set_size(1);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append(&header, &b"x"[..]).unwrap();
}

fn link(tar: &mut tar::Builder<Vec<u8>>, path: &str, target: &str) {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    header.set_mode(0o777);
    tar.append_link(&mut header, path, target).unwrap();
}

#[test]
fn unpacking_stays_inside_the_destination() {
    for path in ["../escape", "/etc/escape", "a/../../escape"] {
        assert!(unpacked(|t| raw_file(t, path)).is_err(), "{path}");
    }
    for target in ["/etc", "../../x"] {
        assert!(unpacked(|t| link(t, "a/link", target)).is_err(), "{target}");
    }
    // Nothing is written through a link, even one that points inside.
    assert!(unpacked(|t| {
        raw_file(t, "real/file");
        link(t, "alias", "real");
        raw_file(t, "alias/other");
    })
    .is_err());

    let dir = unpacked(|t| {
        raw_file(t, "./lib/tool");
        raw_file(t, "lib/._tool");
        link(t, "bin/tool", "../lib/tool");
    })
    .unwrap();
    assert_eq!(
        std::fs::read(dir.path().join("out/bin/tool")).unwrap(),
        b"x"
    );
    assert!(!dir.path().join("out/lib/._tool").exists());
}

#[tokio::test]
async fn builds_a_prefix_and_removing_it_leaves_linked_files_alone() {
    let dir = tempfile::tempdir().unwrap();
    let files = Files::default();
    let base = server(files.clone()).await;
    let support =
        WindowsSupport::with_components(dir.path(), fake_components(&base, &files, WINE).await);
    install(&support).await.unwrap();
    let prefix = dir.path().join("prefix");
    create_prefix(
        &support.component_dir(PROTON),
        &support.component_dir(FEXCORE),
        &prefix,
        &AtomicBool::new(false),
    )
    .unwrap();
    let read = |p: &str| std::fs::read(prefix.join(p)).unwrap();
    assert_eq!(read("drive_c/windows/system32/keep.dll"), b"template");
    assert_eq!(read("drive_c/windows/system32/ntdll.dll"), b"arm");
    assert_eq!(read("drive_c/windows/syswow64/ntdll.dll"), b"x86");
    assert_eq!(read("drive_c/windows/system32/libwow64fex.dll"), b"wow");
    let link = |name: &str| std::fs::read_link(prefix.join("dosdevices").join(name)).unwrap();
    assert_eq!(link("c:").to_str(), Some("../drive_c"));
    assert_eq!(link("z:").to_str(), Some("/"));
    assert!(!prefix.join("dosdevices/e:").exists());

    // The drives of a prefix link to real folders; removing the prefix must not follow them.
    let saves = dir.path().join("saves");
    std::fs::create_dir_all(&saves).unwrap();
    std::fs::write(saves.join("slot1"), "progress").unwrap();
    std::os::unix::fs::symlink(&saves, prefix.join("dosdevices/d:")).unwrap();
    remove_tree(&prefix).unwrap();
    assert!(!prefix.exists());
    assert_eq!(std::fs::read(saves.join("slot1")).unwrap(), b"progress");
}

fn states(report: &Report) -> Vec<(&str, StageState)> {
    report.stages.iter().map(|s| (s.id, s.state)).collect()
}

async fn self_test(wine: &str, options: Options) -> (Report, String) {
    let dir = tempfile::tempdir().unwrap();
    let files = Files::default();
    let base = server(files.clone()).await;
    let support =
        WindowsSupport::with_components(dir.path(), fake_components(&base, &files, wine).await);
    install(&support).await.unwrap();
    let report = tokio::task::spawn_blocking(move || {
        let about = [("App".to_string(), "test".to_string())];
        let report = run_with(&support, &about, &AtomicBool::new(false), &|_| {}, options);
        let saved = std::fs::read_to_string(support.report_path()).unwrap();
        assert!(!support.root().join("selftest").exists());
        (report.unwrap(), saved)
    })
    .await
    .unwrap();
    report
}

#[tokio::test]
async fn self_test_reports_every_stage() {
    use StageState::{Passed, Warning};
    let (report, saved) = self_test(WINE, options()).await;
    assert!(report.passed, "{}", report.text);
    assert_eq!(
        states(&report),
        [
            ("device", Passed),
            ("components", Passed),
            ("exec", Passed),
            ("prefix", Passed),
            ("wineserver", Passed),
            ("wineboot", Passed),
            ("cmd", Passed),
            ("x64", Passed),
            ("x86", Warning),
            ("stop", Passed),
        ],
        "{}",
        report.text
    );
    assert_eq!(report.text, saved);
    for expected in [
        "App: test",
        "FEX_TSOENABLED=0",
        "Microsoft Windows 10.0.19045",
    ] {
        assert!(saved.contains(expected), "{expected}\n{saved}");
    }
}

#[tokio::test]
async fn self_test_says_which_stage_failed() {
    use StageState::{Failed, Passed, Skipped};
    // A program that cannot start: later stages that need it are skipped, not run.
    let (report, saved) = self_test("#!/nonexistent\n", options()).await;
    assert!(!report.passed);
    let states = states(&report);
    assert_eq!(states[2], ("exec", Failed), "{saved}");
    assert_eq!(states[3], ("prefix", Passed));
    assert!(states[4..].iter().all(|s| s.1 == Skipped), "{saved}");

    // A hang is cut off and reported.
    let hangs = WINE.replace("\"cmd /c ver\")", "\"cmd /c ver\") /bin/sleep 30;");
    let quick = Options {
        command: std::time::Duration::from_secs(1),
        ..options()
    };
    let (report, _) = self_test(&hangs, quick).await;
    let cmd = report.stages.iter().find(|s| s.id == "cmd").unwrap();
    assert_eq!(cmd.state, Failed, "{}", report.text);
    assert!(cmd.detail.contains("in time"), "{}", cmd.detail);
}
