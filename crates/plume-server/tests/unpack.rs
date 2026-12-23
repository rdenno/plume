//! Archives and installers in the library become games (`docs/CONTRACTS.md` §5.3).

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::TestServer;
use plume_core::api::*;
use plume_core::manifest::GameManifest;

// ---- fixtures -------------------------------------------------------------------------

type Entry<'a> = (&'a str, &'a [u8]);

fn zip_bytes(entries: &[Entry]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn tar_bytes(entries: &[Entry]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for (name, data) in entries {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, name, *data).unwrap();
    }
    b.into_inner().unwrap()
}

fn gz(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn bz2(data: &[u8]) -> Vec<u8> {
    let mut e = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn xz(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    lzma_rs::xz_compress(&mut std::io::Cursor::new(data), &mut out).unwrap();
    out
}

fn sevenz_bytes(entries: &[Entry]) -> Vec<u8> {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    for (name, data) in entries {
        let p = src.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
    let dest = tmp.path().join("a.7z");
    sevenz_rust::compress_to_path(&src, &dest).unwrap();
    std::fs::read(dest).unwrap()
}

/// A GOG MojoSetup `.sh`: shell header, some binary payload, then the game zip.
fn mojo_sh(entries: &[Entry]) -> Vec<u8> {
    let mut out = b"#!/bin/sh\n# MojoSetup self-extracting installer\nexec ./mojosetup\n".to_vec();
    out.extend_from_slice(&[
        0x1f, 0x8b, 0x08, 0x00, 0x13, 0x37, 0xff, 0x00, b'P', b'K', 0x01,
    ]);
    out.extend_from_slice(&vec![0xAB; 2048]);
    out.extend_from_slice(&zip_bytes(entries));
    out
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Fake `innoextract`: logs its arguments and writes a GOG-like `app/` tree plus junk dirs.
fn fake_innoextract(dir: &Path, delay_secs: u32) -> (PathBuf, PathBuf) {
    let log = dir.join("innoextract.log");
    let bin = dir.join("innoextract");
    script(
        &bin,
        &format!(
            r#"echo "$@" >> '{log}'
sleep {delay_secs}
out=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-d" ]; then out="$a"; fi
  prev="$a"
done
mkdir -p "$out/app/data" "$out/tmp" "$out/__redist" "$out/commonappdata/GOG.com"
echo game > "$out/app/game.exe"
echo level > "$out/app/data/level1.dat"
echo junk > "$out/tmp/junk.txt"
echo vc > "$out/__redist/vcredist.exe"
echo x > "$out/commonappdata/GOG.com/x"
"#,
            log = log.display()
        ),
    );
    (bin, log)
}

fn nonexistent(dir: &Path) -> String {
    dir.join("no-such-tool").to_string_lossy().into_owned()
}

fn lib_write(library: &Path, name: &str, data: &[u8]) {
    let p = library.join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

// ---- helpers ------------------------------------------------------------------------------

async fn idle(s: &TestServer) {
    tokio::time::timeout(Duration::from_secs(30), s.state.wait_for_unpack_idle())
        .await
        .expect("unpack did not finish");
}

async fn info(s: &TestServer, id: &str) -> GameInfo {
    let r = s.get(&format!("/games/{id}")).send().await.unwrap();
    assert_eq!(r.status(), 200, "game {id}");
    r.json().await.unwrap()
}

async fn manifest_paths(s: &TestServer, id: &str) -> Vec<String> {
    let r = s
        .get(&format!("/games/{id}/manifest"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "manifest of {id}: {:?}", r.text().await);
    let m: GameManifest = s
        .get(&format!("/games/{id}/manifest"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    m.files.into_iter().map(|f| f.path).collect()
}

async fn api_error(r: reqwest::Response) -> (u16, ApiError) {
    (r.status().as_u16(), r.json().await.unwrap())
}

fn no_tools(c: &mut plume_server::Config) {
    c.unpack.innoextract = nonexistent(&c.data_dir);
    c.unpack.sevenzip = nonexistent(&c.data_dir);
    c.unpack.unrar = nonexistent(&c.data_dir);
}

// ---- zip ---------------------------------------------------------------------------------

#[tokio::test]
async fn loose_zip_becomes_a_game_and_single_top_dir_is_unwrapped() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(
                lib,
                "Celeste v1.4.zip",
                &zip_bytes(&[
                    ("Celeste/Celeste.exe", b"MZ-celeste"),
                    ("Celeste/Content/map.bin", b"map"),
                    ("__MACOSX/junk", b"x"),
                ]),
            );
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    let g = info(&s, "celeste").await;
    assert_eq!(g.source.status, UnpackStatus::Ready);
    assert_eq!(g.source.kind, SourceKind::Archive);
    assert_eq!(g.source.files, vec!["Celeste v1.4.zip"]);
    assert_eq!(g.title, "Celeste");
    assert_eq!(
        manifest_paths(&s, "celeste").await,
        vec!["Celeste.exe", "Content/map.bin"]
    );
    // Files are served from the unpacked tree.
    let body = s
        .get("/games/celeste/files/Content/map.bin")
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(&body[..], b"map");
    assert!(s.data.join("unpacked/celeste/Celeste.exe").is_file());
    // The library listing includes it.
    let all: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert!(all.iter().any(|g| g.id == "celeste"));
}

#[tokio::test]
async fn zip_without_wrapper_dir_keeps_layout() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(
                lib,
                "flat.zip",
                &zip_bytes(&[
                    ("run.exe", b"MZ"),
                    ("data/a.dat", b"a"),
                    ("data/b/c.dat", b"c"),
                ]),
            );
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    assert_eq!(
        manifest_paths(&s, "flat").await,
        vec!["data/a.dat", "data/b/c.dat", "run.exe"]
    );
}

// ---- other archive formats -----------------------------------------------------------------

#[tokio::test]
async fn all_archive_formats_unpack() {
    let entries: [Entry; 2] = [("Game/game.bin", b"payload"), ("Game/data/x.dat", b"xx")];
    let tar = tar_bytes(&entries);
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("zipgame.zip", zip_bytes(&entries)),
        ("sevenzgame.7z", sevenz_bytes(&entries)),
        ("plain.tar", tar.clone()),
        ("gzgame.tar.gz", gz(&tar)),
        ("tgzgame.tgz", gz(&tar)),
        ("xzgame.tar.xz", xz(&tar)),
        ("zstgame.tar.zst", zstd::encode_all(&tar[..], 3).unwrap()),
        ("bzgame.tar.bz2", bz2(&tar)),
    ];
    let slugs: Vec<&str> = vec![
        "zipgame",
        "sevenzgame",
        "plain",
        "gzgame",
        "tgzgame",
        "xzgame",
        "zstgame",
        "bzgame",
    ];
    let s = TestServer::start_prepared(
        |lib| {
            for (n, d) in &files {
                lib_write(lib, n, d);
            }
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    for slug in slugs {
        let g = info(&s, slug).await;
        assert_eq!(
            g.source.status,
            UnpackStatus::Ready,
            "{slug}: {:?}",
            g.source.message
        );
        assert_eq!(
            manifest_paths(&s, slug).await,
            vec!["data/x.dat", "game.bin"],
            "{slug}"
        );
    }
}

// ---- GOG installers ------------------------------------------------------------------------

#[tokio::test]
async fn gog_linux_sh_extracts_data_noarch() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(
                lib,
                "stardew_valley_1_6_9_24310_70161.sh",
                &mojo_sh(&[
                    ("meta/title", b"ignored"),
                    ("scripts/install.sh", b"ignored"),
                    ("data/noarch/start.sh", b"#!/bin/sh\nexec game/Stardew\n"),
                    ("data/noarch/game/Stardew", b"\x7fELF-fake"),
                    ("data/noarch/game/Content/x.xnb", b"xnb"),
                    ("data/noarch/gameinfo", b"Stardew Valley\n1.6.9\n"),
                ]),
            );
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    let g = info(&s, "stardew-valley").await;
    assert_eq!(
        g.source.status,
        UnpackStatus::Ready,
        "{:?}",
        g.source.message
    );
    assert_eq!(g.source.kind, SourceKind::Installer);
    assert_eq!(
        manifest_paths(&s, "stardew-valley").await,
        vec!["game/Content/x.xnb", "game/Stardew", "gameinfo", "start.sh"]
    );
}

#[tokio::test]
async fn gog_exe_uses_innoextract_and_keeps_only_app() {
    let tools = tempfile::tempdir().unwrap();
    let (bin, log) = fake_innoextract(tools.path(), 0);
    let s = TestServer::start_full(
        |lib| {
            lib_write(
                lib,
                "setup_hollow_knight_1.5.78.11833_(64bit)_(51298).exe",
                b"MZ pretend installer",
            );
        },
        |_| {},
        |c| {
            c.unpack.innoextract = bin.to_string_lossy().into_owned();
            c.unpack.sevenzip = nonexistent(&c.data_dir);
        },
    )
    .await;
    idle(&s).await;
    let g = info(&s, "hollow-knight").await;
    assert_eq!(
        g.source.status,
        UnpackStatus::Ready,
        "{:?}",
        g.source.message
    );
    assert_eq!(g.source.kind, SourceKind::Installer);
    assert_eq!(
        manifest_paths(&s, "hollow-knight").await,
        vec!["data/level1.dat", "game.exe"]
    );
    let args = std::fs::read_to_string(log).unwrap();
    assert!(args.contains("--gog"), "{args}");
    assert!(args.contains("--silent"), "{args}");
    assert!(args.contains("-d"), "{args}");
}

#[tokio::test]
async fn multipart_gog_installer_is_one_game() {
    let tools = tempfile::tempdir().unwrap();
    let (bin, log) = fake_innoextract(tools.path(), 0);
    let s = TestServer::start_full(
        |lib| {
            for n in [
                "setup_baldurs_gate_3_1.0.0.1_(54321).exe",
                "setup_baldurs_gate_3_1.0.0.1_(54321)-1.bin",
                "setup_baldurs_gate_3_1.0.0.1_(54321)-2.bin",
            ] {
                lib_write(lib, n, b"MZ part");
            }
        },
        |_| {},
        |c| c.unpack.innoextract = bin.to_string_lossy().into_owned(),
    )
    .await;
    idle(&s).await;
    let all: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert_eq!(
        all.len(),
        1,
        "{:?}",
        all.iter().map(|g| &g.id).collect::<Vec<_>>()
    );
    let g = &all[0];
    assert_eq!(g.id, "baldurs-gate-3");
    assert_eq!(g.source.files.len(), 3);
    assert_eq!(g.source.status, UnpackStatus::Ready);
    // Only the .exe is handed to innoextract (it finds the .bin parts itself).
    let log = std::fs::read_to_string(log).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains(".exe") && !log.contains(".bin"), "{log}");
}

#[tokio::test]
async fn installer_only_directory_uses_dir_name_and_plume_toml() {
    let tools = tempfile::tempdir().unwrap();
    let (bin, _) = fake_innoextract(tools.path(), 0);
    let s = TestServer::start_full(
        |lib| {
            let d = lib.join("my-game");
            std::fs::create_dir_all(d.join(".plume")).unwrap();
            std::fs::write(d.join("setup_whatever_1.0.exe"), b"MZ").unwrap();
            std::fs::write(d.join("setup_whatever_1.0-1.bin"), b"part").unwrap();
            std::fs::write(
                d.join("plume.toml"),
                "title = \"My Custom Title\"\nversion = \"1.0\"\n",
            )
            .unwrap();
            std::fs::write(d.join(".plume/cover.png"), b"\x89PNG fake").unwrap();
            std::fs::write(d.join("readme.txt"), b"hello").unwrap();
        },
        |_| {},
        |c| c.unpack.innoextract = bin.to_string_lossy().into_owned(),
    )
    .await;
    idle(&s).await;
    let all: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert_eq!(all.len(), 1);
    let g = &all[0];
    assert_eq!(g.id, "my-game");
    assert_eq!(g.title, "My Custom Title");
    assert_eq!(g.version.as_deref(), Some("1.0"));
    assert_eq!(
        g.source.files,
        vec![
            "my-game/setup_whatever_1.0-1.bin",
            "my-game/setup_whatever_1.0.exe"
        ]
    );
    assert_eq!(
        g.source.status,
        UnpackStatus::Ready,
        "{:?}",
        g.source.message
    );
    // plume.toml and .plume stay in the original location and are not in the manifest.
    assert_eq!(
        manifest_paths(&s, "my-game").await,
        vec!["data/level1.dat", "game.exe"]
    );
    assert!(g.art.cover);
    let r = s.get("/games/my-game/cover").send().await.unwrap();
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn loose_archive_with_metadata_directory() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(lib, "Celeste v1.4.zip", &zip_bytes(&[("run.exe", b"MZ")]));
            lib_write(lib, "celeste/plume.toml", b"title = \"Celeste (Deluxe)\"\n");
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    let all: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert_eq!(all.len(), 1, "metadata dir must not become a second game");
    assert_eq!(all[0].id, "celeste");
    assert_eq!(all[0].title, "Celeste (Deluxe)");
    assert_eq!(all[0].source.status, UnpackStatus::Ready);
}

#[tokio::test]
async fn plain_directory_containing_an_archive_is_not_unpacked() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(lib, "plain-game/game.exe", b"MZ");
            lib_write(lib, "plain-game/extras.zip", &zip_bytes(&[("a", b"a")]));
        },
        |_| {},
    )
    .await;
    let g = info(&s, "plain-game").await;
    assert_eq!(g.source.kind, SourceKind::Directory);
    assert_eq!(g.source.status, UnpackStatus::Ready);
    assert_eq!(
        manifest_paths(&s, "plain-game").await,
        vec!["extras.zip", "game.exe"]
    );
}

// ---- status / not_ready / re-unpack ---------------------------------------------------------

#[tokio::test]
async fn not_ready_409_until_unpacked() {
    let tools = tempfile::tempdir().unwrap();
    let (bin, _) = fake_innoextract(tools.path(), 2);
    let s = TestServer::start_full(
        |lib| lib_write(lib, "setup_slow_game_1.0.exe", b"MZ"),
        |_| {},
        |c| c.unpack.innoextract = bin.to_string_lossy().into_owned(),
    )
    .await;
    // Listed immediately, while the worker is busy.
    let g = info(&s, "slow-game").await;
    assert!(
        matches!(
            g.source.status,
            UnpackStatus::Pending | UnpackStatus::Unpacking
        ),
        "{:?}",
        g.source.status
    );
    for path in [
        "/games/slow-game/manifest",
        "/games/slow-game/files/game.exe",
    ] {
        let (status, err) = api_error(s.get(path).send().await.unwrap()).await;
        assert_eq!((status, err.code.as_str()), (409, "not_ready"), "{path}");
    }
    idle(&s).await;
    assert_eq!(
        info(&s, "slow-game").await.source.status,
        UnpackStatus::Ready
    );
    assert_eq!(
        manifest_paths(&s, "slow-game").await,
        vec!["data/level1.dat", "game.exe"]
    );
    let r = s
        .get("/games/slow-game/files/game.exe")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn changed_source_is_unpacked_again() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(
                lib,
                "evolving.zip",
                &zip_bytes(&[("old.txt", b"old"), ("keep.txt", b"k")]),
            )
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    let before = info(&s, "evolving").await;
    assert_eq!(
        manifest_paths(&s, "evolving").await,
        vec!["keep.txt", "old.txt"]
    );

    // Unchanged rescan does not unpack again.
    let report: ScanReport = s
        .client
        .post(s.url("/library/scan"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(report.updated.is_empty(), "{report:?}");

    lib_write(
        &s.library,
        "evolving.zip",
        &zip_bytes(&[
            ("new.txt", b"newer"),
            ("keep.txt", b"k"),
            ("more.txt", b"m"),
        ]),
    );
    s.client.post(s.url("/library/scan")).send().await.unwrap();
    idle(&s).await;
    let after = info(&s, "evolving").await;
    assert_eq!(after.source.status, UnpackStatus::Ready);
    assert_ne!(after.manifest_hash, before.manifest_hash);
    assert_eq!(
        manifest_paths(&s, "evolving").await,
        vec!["keep.txt", "more.txt", "new.txt"]
    );
}

#[tokio::test]
async fn removing_the_source_removes_the_game_and_unpacked_files() {
    let s = TestServer::start_prepared(
        |lib| lib_write(lib, "gone.zip", &zip_bytes(&[("a.txt", b"a")])),
        |_| {},
    )
    .await;
    idle(&s).await;
    assert!(s.data.join("unpacked/gone").is_dir());
    std::fs::remove_file(s.library.join("gone.zip")).unwrap();
    let report: ScanReport = s
        .client
        .post(s.url("/library/scan"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(report.removed, vec!["gone"]);
    assert!(!s.data.join("unpacked/gone").exists());
    assert_eq!(s.get("/games/gone").send().await.unwrap().status(), 404);
}

#[tokio::test]
async fn delete_source_after_keeps_the_game() {
    let s = TestServer::start_full(
        |lib| lib_write(lib, "consumed.zip", &zip_bytes(&[("a.txt", b"a")])),
        |_| {},
        |c| c.unpack.delete_source_after = true,
    )
    .await;
    idle(&s).await;
    assert!(!s.library.join("consumed.zip").exists());
    s.client.post(s.url("/library/scan")).send().await.unwrap();
    let g = info(&s, "consumed").await;
    assert_eq!(g.source.status, UnpackStatus::Ready);
    assert_eq!(manifest_paths(&s, "consumed").await, vec!["a.txt"]);
}

#[tokio::test]
async fn disabled_unpacking_ignores_loose_archives() {
    let s = TestServer::start_full(
        |lib| lib_write(lib, "ignored.zip", &zip_bytes(&[("a.txt", b"a")])),
        |_| {},
        |c| c.unpack.enabled = false,
    )
    .await;
    let all: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert!(all.is_empty());
}

// ---- unsupported / external tools ------------------------------------------------------------

#[tokio::test]
async fn unsupported_without_tools() {
    let s = TestServer::start_full(
        |lib| {
            lib_write(lib, "setup_some_game_2.0.exe", b"MZ");
            lib_write(lib, "Packed Game.rar", b"Rar!\x1a\x07\x00");
            lib_write(lib, "cool_game.dmg", b"dmg");
        },
        |_| {},
        no_tools,
    )
    .await;
    idle(&s).await;
    let exe = info(&s, "some-game").await;
    assert_eq!(exe.source.status, UnpackStatus::Unsupported);
    assert!(
        exe.source
            .message
            .as_deref()
            .unwrap_or("")
            .contains("innoextract"),
        "{:?}",
        exe.source.message
    );
    let rar = info(&s, "packed-game").await;
    assert_eq!(rar.source.status, UnpackStatus::Unsupported);
    assert!(rar
        .source
        .message
        .as_deref()
        .unwrap_or("")
        .contains("unrar"));
    let dmg = info(&s, "cool-game").await;
    assert_eq!(dmg.source.status, UnpackStatus::Unsupported);
    let (status, err) = api_error(s.get("/games/some-game/manifest").send().await.unwrap()).await;
    assert_eq!((status, err.code.as_str()), (409, "not_ready"));
    assert!(err.message.contains("unsupported"), "{}", err.message);
}

#[tokio::test]
async fn rar_uses_external_unrar() {
    let tools = tempfile::tempdir().unwrap();
    let unrar = tools.path().join("unrar");
    // unrar x -y -idq <file> <dest/>
    script(
        &unrar,
        r#"for a in "$@"; do dest="$a"; done
mkdir -p "$dest/Wrapped"
echo hi > "$dest/Wrapped/game.bin"
ln -s /etc/passwd "$dest/Wrapped/evil-link""#,
    );
    let s = TestServer::start_full(
        |lib| lib_write(lib, "Rarred Game.rar", b"Rar!"),
        |_| {},
        |c| {
            no_tools(c);
            c.unpack.unrar = unrar.to_string_lossy().into_owned();
        },
    )
    .await;
    idle(&s).await;
    let g = info(&s, "rarred-game").await;
    assert_eq!(
        g.source.status,
        UnpackStatus::Ready,
        "{:?}",
        g.source.message
    );
    // Wrapper removed, symlink dropped.
    assert_eq!(manifest_paths(&s, "rarred-game").await, vec!["game.bin"]);
}

#[tokio::test]
async fn failing_tool_marks_the_game_failed() {
    let tools = tempfile::tempdir().unwrap();
    let bin = tools.path().join("innoextract");
    script(&bin, "echo 'not an Inno Setup file' >&2\nexit 1");
    let s = TestServer::start_full(
        |lib| lib_write(lib, "setup_broken_1.0.exe", b"MZ"),
        |_| {},
        |c| {
            c.unpack.innoextract = bin.to_string_lossy().into_owned();
            c.unpack.sevenzip = nonexistent(&c.data_dir);
        },
    )
    .await;
    idle(&s).await;
    let g = info(&s, "broken").await;
    assert_eq!(g.source.status, UnpackStatus::Failed);
    assert!(g.source.message.unwrap().contains("not an Inno Setup file"));
}

// ---- disc images ---------------------------------------------------------------------------

/// Fake `7z`: an `.iso` opens to the given shell commands' tree; any `.exe` opens to the
/// sections of a Windows program, as real 7z does with one it cannot unpack.
fn fake_7z(dir: &Path, disc: &str) -> String {
    let bin = dir.join("7z");
    script(
        &bin,
        &format!(
            r#"for a in "$@"; do case "$a" in -o*) out="${{a#-o}}";; esac; file="$a"; done
mkdir -p "$out" && cd "$out" || exit 1
case "$file" in
  *.iso) {disc} ;;
  *.exe) mkdir .rsrc && echo x > .text && echo x > .rsrc/ICON ;;
esac"#
        ),
    );
    bin.to_string_lossy().into_owned()
}

#[tokio::test]
async fn a_disc_image_is_unpacked_through_its_installer() {
    let tools = tempfile::tempdir().unwrap();
    let (inno, _) = fake_innoextract(tools.path(), 0);
    let sevenzip = fake_7z(
        tools.path(),
        "echo MZ > setup_moomin.exe; echo data > setup_moomin-1.bin; \
         printf '[autorun]\\nopen=setup_moomin.exe' > autorun.inf; \
         mkdir Redist && echo vc > Redist/vcredist.exe",
    );
    let s = TestServer::start_full(
        |lib| lib_write(lib, "Moomin Valley/moomin.valley.iso", b"CD001"),
        |_| {},
        |c| {
            c.unpack.innoextract = inno.to_string_lossy().into_owned();
            c.unpack.sevenzip = sevenzip.clone();
        },
    )
    .await;
    idle(&s).await;
    let g = info(&s, "moomin-valley").await;
    assert_eq!(
        g.source.status,
        UnpackStatus::Ready,
        "{:?}",
        g.source.message
    );
    assert_eq!(
        manifest_paths(&s, "moomin-valley").await,
        vec!["data/level1.dat", "game.exe"]
    );
}

#[tokio::test]
async fn a_disc_whose_installer_cannot_be_unpacked_is_unsupported() {
    let tools = tempfile::tempdir().unwrap();
    let sevenzip = fake_7z(
        tools.path(),
        "echo MZ > SETUP.exe; echo scrambled > SETUP.bin; echo x > autorun.inf; \
         mkdir -p Extras && echo x > Extras/readme.dll",
    );
    // A downloader learns of it, to fetch another release.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
    let hook = axum::Router::new().route(
        "/hook",
        axum::routing::post(move |axum::Json(b): axum::Json<serde_json::Value>| {
            let tx = tx.clone();
            async move {
                let _ = tx.send(b);
            }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook_url = format!("http://{}/hook", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, hook).await.unwrap() });
    let s = TestServer::start_full(
        |lib| lib_write(lib, "Snufkin/snufkin.iso", b"CD001"),
        |_| {},
        |c| {
            c.unpack.innoextract = nonexistent(&c.data_dir);
            c.unpack.sevenzip = sevenzip.clone();
            c.webhooks = vec![plume_server::WebhookConfig {
                url: hook_url.clone(),
                events: vec!["library.unpack_failed".into()],
                secret: None,
            }];
        },
    )
    .await;
    idle(&s).await;
    let g = info(&s, "snufkin").await;
    assert_eq!(g.source.status, UnpackStatus::Unsupported);
    let why = g.source.message.unwrap();
    assert!(
        why.contains("SETUP.exe is an installer Plume cannot unpack"),
        "{why}"
    );
    let sent = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent["event"], "library.unpack_failed");
    let d = &sent["data"];
    assert_eq!(d["game_id"], "snufkin");
    assert_eq!(d["status"], "unsupported");
    assert_eq!(d["library_paths"], serde_json::json!(["Snufkin"]));
    assert!(d["message"].as_str().unwrap().contains("SETUP.exe"));
}

#[tokio::test]
async fn a_disc_without_an_installer_is_unsupported() {
    let tools = tempfile::tempdir().unwrap();
    let sevenzip = fake_7z(tools.path(), "mkdir Docs && echo x > Docs/manual.pdf");
    let s = TestServer::start_full(
        |lib| lib_write(lib, "Artbook/artbook.iso", b"CD001"),
        |_| {},
        |c| c.unpack.sevenzip = sevenzip.clone(),
    )
    .await;
    idle(&s).await;
    let g = info(&s, "artbook").await;
    assert_eq!(g.source.status, UnpackStatus::Unsupported);
    assert!(g.source.message.unwrap().contains("holds no installer"));
}

// ---- guards ----------------------------------------------------------------------------------

#[tokio::test]
async fn zip_slip_is_rejected() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(
                lib,
                "evil.zip",
                &zip_bytes(&[("ok.txt", b"ok"), ("../escaped.txt", b"pwned")]),
            );
            lib_write(
                lib,
                "abs.zip",
                &zip_bytes(&[("/tmp/plume-abs-escape.txt", b"pwned")]),
            );
            lib_write(
                lib,
                "winpath.zip",
                &zip_bytes(&[("..\\..\\winescape.txt", b"pwned")]),
            );
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    for slug in ["evil", "abs", "winpath"] {
        let g = info(&s, slug).await;
        assert_eq!(g.source.status, UnpackStatus::Failed, "{slug}");
        assert!(g.source.message.unwrap().contains("unsafe path"), "{slug}");
    }
    assert!(!s.data.join("escaped.txt").exists());
    assert!(!s.data.join("unpacked/escaped.txt").exists());
    assert!(!Path::new("/tmp/plume-abs-escape.txt").exists());
    // A failed unpack leaves no half-written game directory behind.
    assert!(!s.data.join("unpacked/evil").exists());
}

#[tokio::test]
async fn tar_path_traversal_and_symlinks_are_handled() {
    // Hand-built tar: a `..` entry written into the raw name field (the builder refuses it).
    fn raw_entry(name: &str, data: &[u8]) -> Vec<u8> {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::Regular);
        let raw = h.as_old_mut();
        raw.name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_cksum();
        let mut out = h.as_bytes().to_vec();
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
        out
    }
    let mut evil = raw_entry("../escape.txt", b"pwned");
    evil.extend_from_slice(&[0u8; 1024]);

    // Valid tar with a symlink pointing outside: the link is skipped, files unpack.
    let mut b = tar::Builder::new(Vec::new());
    let mut h = tar::Header::new_gnu();
    h.set_size(2);
    h.set_mode(0o755);
    b.append_data(&mut h, "game/run.sh", &b"ok"[..]).unwrap();
    let mut l = tar::Header::new_gnu();
    l.set_entry_type(tar::EntryType::Symlink);
    l.set_size(0);
    l.set_mode(0o777);
    b.append_link(&mut l, "game/passwd", "/etc/passwd").unwrap();
    let with_link = b.into_inner().unwrap();

    let s = TestServer::start_prepared(
        |lib| {
            lib_write(lib, "evil-tar.tar", &evil);
            lib_write(lib, "links.tar", &with_link);
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    let e = info(&s, "evil-tar").await;
    assert_eq!(
        e.source.status,
        UnpackStatus::Failed,
        "{:?}",
        e.source.message
    );
    assert!(!s.data.join("escape.txt").exists());
    let l = info(&s, "links").await;
    assert_eq!(
        l.source.status,
        UnpackStatus::Ready,
        "{:?}",
        l.source.message
    );
    assert_eq!(manifest_paths(&s, "links").await, vec!["run.sh"]);
    assert!(l.source.message.unwrap().contains("skipped"));
}

#[tokio::test]
async fn size_cap_is_enforced() {
    let big = vec![0u8; 400_000];
    let s = TestServer::start_full(
        |lib| {
            lib_write(
                lib,
                "bomb.zip",
                &zip_bytes(&[("a.bin", &big), ("b.bin", &big)]),
            );
            lib_write(lib, "small.zip", &zip_bytes(&[("a.txt", b"tiny")]));
        },
        |_| {},
        |c| c.unpack.max_unpack_bytes = 500_000,
    )
    .await;
    idle(&s).await;
    let g = info(&s, "bomb").await;
    assert_eq!(g.source.status, UnpackStatus::Failed);
    assert!(g.source.message.unwrap().contains("max_unpack_bytes"));
    assert!(!s.data.join("unpacked/bomb").exists());
    assert_eq!(info(&s, "small").await.source.status, UnpackStatus::Ready);
}

#[tokio::test]
async fn restart_retries_unsupported_games() {
    // Same data dir, first without the tool, then with it.
    let tmp = tempfile::tempdir().unwrap();
    let library = tmp.path().join("library");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&library).unwrap();
    lib_write(&library, "setup_late_tool_1.0.exe", b"MZ");
    let tools = tempfile::tempdir().unwrap();
    let (bin, _) = fake_innoextract(tools.path(), 0);

    let mut cfg = plume_server::Config::for_dirs(&library, &data);
    no_tools(&mut cfg);
    let (_app, state) = plume_server::build_app(cfg).await.unwrap();
    state.wait_for_unpack_idle().await;
    let job = plume_server::unpack::get_job(state.db(), "late-tool")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.status, "unsupported");
    drop(state);

    let mut cfg = plume_server::Config::for_dirs(&library, &data);
    cfg.unpack.innoextract = bin.to_string_lossy().into_owned();
    let (_app, state) = plume_server::build_app(cfg).await.unwrap();
    state.wait_for_unpack_idle().await;
    let job = plume_server::unpack::get_job(state.db(), "late-tool")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.status, "ready", "{:?}", job.message);
}

// ---- installers and archives inside an archive ---------------------------------------------

#[tokio::test]
async fn archive_wrapping_an_installer_unpacks_the_installer() {
    let tools = tempfile::tempdir().unwrap();
    let (bin, log) = fake_innoextract(tools.path(), 0);
    let s = TestServer::start_full(
        |lib| {
            lib_write(
                lib,
                "Undertale.v1.08-GOG.zip",
                &zip_bytes(&[
                    (
                        "Undertale.v1.08.GOG/setup_undertale_1.08_(18328).exe",
                        b"MZ pretend installer",
                    ),
                    ("Undertale.v1.08.GOG/README.txt", b"release notes"),
                    ("Undertale.v1.08.GOG/GAMES.url", b"[InternetShortcut]"),
                    ("Undertale.v1.08.GOG/release.nfo", b"nfo"),
                ]),
            );
        },
        |_| {},
        |c| {
            c.unpack.innoextract = bin.to_string_lossy().into_owned();
            c.unpack.sevenzip = nonexistent(&c.data_dir);
        },
    )
    .await;
    idle(&s).await;
    let id = info_by_source(&s, "Undertale.v1.08-GOG.zip").await;
    let g = info(&s, &id).await;
    assert_eq!(
        g.source.status,
        UnpackStatus::Ready,
        "{:?}",
        g.source.message
    );
    assert_eq!(g.source.kind, SourceKind::Archive);
    // The installed tree, not the installer next to the release's README and links.
    assert_eq!(
        manifest_paths(&s, &id).await,
        vec!["data/level1.dat", "game.exe"]
    );
    let args = std::fs::read_to_string(log).unwrap();
    assert!(args.contains("setup_undertale_1.08_(18328).exe"), "{args}");
}

#[tokio::test]
async fn archive_wrapping_an_archive_unpacks_both() {
    let inner = zip_bytes(&[
        ("Tunic/Tunic.exe", b"MZ-tunic"),
        ("Tunic/data/a.pak", b"pak"),
    ]);
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(
                lib,
                "Tunic-Release.zip",
                &zip_bytes(&[
                    ("Tunic-Release/tunic.zip", &inner),
                    ("Tunic-Release/info.txt", b"x"),
                ]),
            );
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    let id = info_by_source(&s, "Tunic-Release.zip").await;
    let g = info(&s, &id).await;
    assert_eq!(
        g.source.status,
        UnpackStatus::Ready,
        "{:?}",
        g.source.message
    );
    assert_eq!(
        manifest_paths(&s, &id).await,
        vec!["Tunic.exe", "data/a.pak"]
    );
}

#[tokio::test]
async fn archive_wrapping_a_gog_linux_installer_unpacks_it_but_a_launcher_script_stays() {
    let installer = mojo_sh(&[
        ("data/noarch/start.sh", b"#!/bin/sh"),
        ("data/noarch/game/Stardew", b"ELF"),
    ]);
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(
                lib,
                "Stardew-Linux.zip",
                &zip_bytes(&[
                    ("Stardew/stardew_valley_1_6_9_24310_70161.sh", &installer),
                    ("Stardew/README.txt", b"x"),
                ]),
            );
            // A game whose archive holds just its launcher script is a game, not an installer.
            lib_write(
                lib,
                "Tiny.zip",
                &zip_bytes(&[("Tiny/run.sh", b"#!/bin/sh\necho hi")]),
            );
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    let id = info_by_source(&s, "Stardew-Linux.zip").await;
    let g = info(&s, &id).await;
    assert_eq!(
        g.source.status,
        UnpackStatus::Ready,
        "{:?}",
        g.source.message
    );
    assert_eq!(
        manifest_paths(&s, &id).await,
        vec!["game/Stardew", "start.sh"]
    );
    let t = info(&s, "tiny").await;
    assert_eq!(
        t.source.status,
        UnpackStatus::Ready,
        "{:?}",
        t.source.message
    );
    assert_eq!(manifest_paths(&s, "tiny").await, vec!["run.sh"]);
}

#[tokio::test]
async fn game_archive_with_its_own_setup_exe_is_not_treated_as_a_wrapper() {
    let s = TestServer::start_full(
        |lib| {
            lib_write(
                lib,
                "Fez.zip",
                &zip_bytes(&[
                    ("Fez/Fez.exe", b"MZ-fez"),
                    ("Fez/Setup.exe", b"MZ-config-tool"),
                    ("Fez/README.txt", b"x"),
                ]),
            );
        },
        |_| {},
        no_tools,
    )
    .await;
    idle(&s).await;
    let g = info(&s, "fez").await;
    assert_eq!(
        g.source.status,
        UnpackStatus::Ready,
        "{:?}",
        g.source.message
    );
    assert_eq!(
        manifest_paths(&s, "fez").await,
        vec!["Fez.exe", "README.txt", "Setup.exe"]
    );
}

/// Id of the game whose source is the library file `name`.
async fn info_by_source(s: &TestServer, name: &str) -> String {
    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    games
        .into_iter()
        .find(|g| g.source.files.iter().any(|f| f == name))
        .unwrap_or_else(|| panic!("no game from {name}"))
        .id
}

// ---- add-ons: Questarr's `<game>/update/<release>` and `<game>/dlc/<release>` ----------------

#[tokio::test]
async fn update_and_dlc_folders_apply_over_an_archive_game() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(
                lib,
                "Kaizen/Kaizen.v1.0.zip",
                &zip_bytes(&[
                    ("Kaizen/Kaizen.exe", b"v1.0"),
                    ("Kaizen/data/levels.dat", b"base"),
                ]),
            );
            lib_write(
                lib,
                "Kaizen/dlc/Kaizen.Extra.Levels/extra.zip",
                &zip_bytes(&[("data/extra.dat", b"dlc"), ("Kaizen.exe", b"dlc-exe")]),
            );
            // Applied in version order: v1.9, then v1.10.
            lib_write(
                lib,
                "Kaizen/update/Kaizen.Update.v1.10/u.zip",
                &zip_bytes(&[("Kaizen.exe", b"v1.10")]),
            );
            lib_write(
                lib,
                "Kaizen/update/Kaizen.Update.v1.9/u.zip",
                &zip_bytes(&[("Kaizen.exe", b"v1.9"), ("data/levels.dat", b"patched")]),
            );
            lib_write(lib, "Kaizen/update/Kaizen.Update.v1.9/readme.nfo", b"x");
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    let g = info(&s, "kaizen").await;
    assert_eq!(g.source.status, UnpackStatus::Ready, "{:?}", g.source);
    assert_eq!(
        manifest_paths(&s, "kaizen").await,
        vec!["Kaizen.exe", "data/extra.dat", "data/levels.dat"]
    );
    let file = |p: &str| std::fs::read(s.data.join("unpacked/kaizen").join(p)).unwrap();
    assert_eq!(file("Kaizen.exe"), b"v1.10");
    assert_eq!(file("data/levels.dat"), b"patched");
    assert_eq!(file("data/extra.dat"), b"dlc");

    // A newer update arriving later re-applies everything; clients see a changed manifest.
    let before = g.manifest_hash;
    lib_write(
        &s.library,
        "Kaizen/update/Kaizen.Update.v1.11/u.zip",
        &zip_bytes(&[("Kaizen.exe", b"v1.11")]),
    );
    s.client.post(s.url("/library/scan")).send().await.unwrap();
    idle(&s).await;
    let after = info(&s, "kaizen").await;
    assert_eq!(after.source.status, UnpackStatus::Ready);
    assert_ne!(after.manifest_hash, before);
    assert_eq!(file("Kaizen.exe"), b"v1.11");
}

#[tokio::test]
async fn update_installers_apply_over_a_plain_game_folder() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(lib, "hades/Hades.exe", b"v1");
            lib_write(lib, "hades/Content/a.dat", b"a");
            lib_write(
                lib,
                "hades/update/Hades.v1.2.zip",
                &zip_bytes(&[("Hades.exe", b"v2"), ("Content/b.dat", b"b")]),
            );
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    let g = info(&s, "hades").await;
    assert_eq!(g.source.status, UnpackStatus::Ready, "{:?}", g.source);
    assert_eq!(
        manifest_paths(&s, "hades").await,
        vec!["Content/a.dat", "Content/b.dat", "Hades.exe"]
    );
    assert_eq!(
        std::fs::read(s.data.join("unpacked/hades/Hades.exe")).unwrap(),
        b"v2"
    );
    // The library copy is untouched.
    assert_eq!(
        std::fs::read(s.library.join("hades/Hades.exe")).unwrap(),
        b"v1"
    );
}

#[tokio::test]
async fn a_plain_update_in_its_release_folder_applies_over_a_plain_game() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(lib, "hades/Hades.exe", b"v1");
            lib_write(lib, "hades/Content/a.dat", b"a");
            // How Questarr files a scene update that came as plain files.
            lib_write(lib, "hades/update/Hades.Update.v1.2-GRP/Hades.exe", b"v2");
            lib_write(
                lib,
                "hades/update/Hades.Update.v1.2-GRP/Content/b.dat",
                b"b",
            );
        },
        |_| {},
    )
    .await;
    idle(&s).await;
    let g = info(&s, "hades").await;
    assert_eq!(g.source.status, UnpackStatus::Ready, "{:?}", g.source);
    assert_eq!(
        manifest_paths(&s, "hades").await,
        vec!["Content/a.dat", "Content/b.dat", "Hades.exe"]
    );
    assert_eq!(
        std::fs::read(s.data.join("unpacked/hades/Hades.exe")).unwrap(),
        b"v2"
    );
}

#[tokio::test]
async fn a_games_own_loose_patch_folder_is_served_as_it_is() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(lib, "rts/rts.exe", b"MZ");
            lib_write(lib, "rts/patches/patch01.dat", b"p");
        },
        |_| {},
    )
    .await;
    let g = info(&s, "rts").await;
    assert_eq!(g.source.kind, SourceKind::Directory);
    assert_eq!(
        manifest_paths(&s, "rts").await,
        vec!["patches/patch01.dat", "rts.exe"]
    );
}

#[tokio::test]
async fn deleting_a_game_whose_archive_was_consumed_removes_its_unpacked_copy() {
    let s = TestServer::start_full(
        |lib| lib_write(lib, "consumed.zip", &zip_bytes(&[("game.exe", b"MZ")])),
        |_| {},
        |c| {
            c.unpack.delete_source_after = true;
            c.manage_library = true;
        },
    )
    .await;
    idle(&s).await;
    assert!(!s.library.join("consumed.zip").exists());
    s.client.post(s.url("/library/scan")).send().await.unwrap();
    assert!(s.data.join("unpacked/consumed").is_dir());
    let r = s
        .client
        .delete(s.url("/games/consumed"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let report: plume_core::api::ScanReport = r.json().await.unwrap();
    assert_eq!(report.removed, vec!["consumed"]);
    assert!(!s.data.join("unpacked/consumed").exists());
    assert_eq!(s.get("/games/consumed").send().await.unwrap().status(), 404);
}

#[tokio::test]
async fn a_games_own_dlc_folder_of_plain_files_is_left_alone() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(lib, "rpg/rpg.exe", b"MZ");
            lib_write(lib, "rpg/DLC/pack1/content.pak", b"p");
        },
        |_| {},
    )
    .await;
    let g = info(&s, "rpg").await;
    assert_eq!(g.source.kind, SourceKind::Directory);
    assert_eq!(
        manifest_paths(&s, "rpg").await,
        vec!["DLC/pack1/content.pak", "rpg.exe"]
    );
}

#[tokio::test]
async fn deleting_an_unpacked_game_removes_its_archive_folder_and_unpacked_copy() {
    let s = TestServer::start_prepared(
        |lib| {
            lib_write(
                lib,
                "Undertale/Undertale.zip",
                &zip_bytes(&[("UNDERTALE.exe", b"MZ")]),
            );
            lib_write(lib, "loose.zip", &zip_bytes(&[("loose.exe", b"MZ")]));
        },
        |c| c.manage_library = true,
    )
    .await;
    idle(&s).await;
    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
    assert!(
        ids.contains(&"undertale") && ids.contains(&"loose"),
        "{ids:?}"
    );
    assert!(s.data.join("unpacked/undertale").is_dir());

    for id in ["undertale", "loose"] {
        let r = s
            .client
            .delete(s.url(&format!("/games/{id}")))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{id}");
    }
    // Nothing left: not the archives, not the folder around one, not the unpacked copies.
    assert!(!s.library.join("Undertale").exists());
    assert!(!s.library.join("loose.zip").exists());
    assert!(!s.data.join("unpacked/undertale").exists());
    assert!(!s.data.join("unpacked/loose").exists());
    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert!(games.is_empty());
}

#[tokio::test]
async fn a_wish_stays_until_its_game_is_unpacked() {
    let s = TestServer::start_full(
        |lib| lib_write(lib, "Packed Game.rar", b"Rar!\x1a\x07\x00"),
        |_| {},
        no_tools,
    )
    .await;
    let r = s
        .client
        .post(s.url("/wishlist"))
        .json(&serde_json::json!({ "title": "Packed Game" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    idle(&s).await;
    let report: plume_core::api::ScanReport = s
        .client
        .post(s.url("/library/scan"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(report.wishlist_fulfilled.is_empty(), "{report:?}");
    assert_eq!(
        info(&s, "packed-game").await.source.status,
        UnpackStatus::Unsupported
    );
    let wish: Vec<plume_core::api::WishlistItem> = s
        .get("/wishlist")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(wish.len(), 1, "{wish:?}");
}

// ---- repacks -------------------------------------------------------------------------------

/// A FitGirl-style repack folder: the installer, its own archives, an MD5 folder.
fn write_repack(lib: &Path, folder: &str) {
    lib_write(lib, &format!("{folder}/setup.exe"), b"MZ");
    lib_write(lib, &format!("{folder}/fitgirl-01.bin"), b"data");
    lib_write(lib, &format!("{folder}/MD5/fitgirl-bins.md5"), b"x");
    lib_write(
        lib,
        &format!("{folder}/Verify BIN files before installation.bat"),
        b"x",
    );
}

#[tokio::test]
async fn a_repack_waits_for_run_installers() {
    let s = TestServer::start_full(
        |lib| write_repack(lib, "Snufkin Melody of Moominvalley [FitGirl Repack]"),
        |_| {},
        |_| {},
    )
    .await;
    idle(&s).await;
    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    // One game, from the installer, not the folder scanned as game files.
    assert_eq!(games.len(), 1, "{games:?}");
    let g = &games[0];
    assert_eq!(g.source.kind, SourceKind::Installer);
    assert_eq!(g.source.status, UnpackStatus::Unsupported);
    assert!(g
        .source
        .message
        .as_deref()
        .unwrap()
        .contains("run_installers"));
    assert!(g
        .source
        .files
        .iter()
        .any(|f| f.ends_with("/fitgirl-01.bin")));
}

/// Fake Wine: `wineboot --init` makes a prefix whose `z:` is `/`, as real Wine does; running the
/// installer checks that only `d:` and `e:` are left and installs a game where `/DIR=` says.
#[cfg(unix)]
fn fake_wine(dir: &Path, exit: u8) -> (String, String) {
    let wine = dir.join("wine");
    script(
        &wine,
        &format!(
            r#"d="$WINEPREFIX/dosdevices"
if [ "$1" = wineboot ]; then mkdir -p "$d" && ln -sfn / "$d/z:"; exit 0; fi
[ -e "$d/z:" ] && {{ echo "z: still mapped" >&2; exit 9; }}
[ "$LC_ALL" = C.UTF-8 ] || {{ echo "not UTF-8" >&2; exit 6; }}
[ -f "$d/d:/fitgirl-01.bin" ] || {{ echo "no d:" >&2; exit 8; }}
for a in "$@"; do case "$a" in /DIR=E:\\*) sub="${{a#/DIR=E:\\}}";; esac; done
[ -n "$sub" ] || exit 7
mkdir -p "$d/e:/$sub/Data" && echo game > "$d/e:/$sub/Game.exe" && echo x > "$d/e:/$sub/Data/a.pak"
echo u > "$d/e:/$sub/unins000.exe" && echo u > "$d/e:/$sub/unins000.dat"
exit {exit}"#
        ),
    );
    let xvfb = dir.join("xvfb-run");
    script(&xvfb, "[ \"$1\" = -a ] && shift\nexec \"$@\"");
    (
        wine.to_string_lossy().into_owned(),
        xvfb.to_string_lossy().into_owned(),
    )
}

#[cfg(unix)]
#[tokio::test]
async fn a_repack_is_installed_by_running_its_setup() {
    let tools = tempfile::tempdir().unwrap();
    let (wine, xvfb) = fake_wine(tools.path(), 0);
    let s = TestServer::start_full(
        |lib| write_repack(lib, "Snufkin [FitGirl Repack]"),
        |_| {},
        |c| {
            c.unpack.run_installers = true;
            c.unpack.wine = wine.clone();
            c.unpack.xvfb_run = xvfb.clone();
        },
    )
    .await;
    idle(&s).await;
    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    let g = &games[0];
    assert_eq!(
        g.source.status,
        UnpackStatus::Ready,
        "{:?}",
        g.source.message
    );
    // What the installer put in its folder, without the uninstaller.
    assert_eq!(
        manifest_paths(&s, &g.id).await,
        vec!["Data/a.pak", "Game.exe"]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_failing_repack_installer_marks_the_game_failed() {
    let tools = tempfile::tempdir().unwrap();
    let (wine, xvfb) = fake_wine(tools.path(), 2);
    let s = TestServer::start_full(
        |lib| write_repack(lib, "Broken [FitGirl Repack]"),
        |_| {},
        |c| {
            c.unpack.run_installers = true;
            c.unpack.wine = wine.clone();
            c.unpack.xvfb_run = xvfb.clone();
        },
    )
    .await;
    idle(&s).await;
    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    let g = &games[0];
    assert_eq!(g.source.status, UnpackStatus::Failed);
    assert!(g.source.message.as_deref().unwrap().contains("exit code 2"));
}

/// While a repack's installer runs, the game shows how much of its expected size is there. The
/// size comes from its store ids, here those of the wish with its title.
#[cfg(unix)]
#[tokio::test]
async fn a_running_installer_reports_its_progress() {
    use axum::{routing::get, Json, Router};
    let store = common::spawn_router(Router::new().route(
        "/v1/info/77",
        get(|| async {
            Json(
                serde_json::json!({"data": {"77": {"depots": {"78": {"manifests":
                {"public": {"size": "4000"}}}}}}}),
            )
        }),
    ))
    .await;
    let tools = tempfile::tempdir().unwrap();
    let go = tools.path().join("go");
    let wine = tools.path().join("wine");
    script(
        &wine,
        &format!(
            r#"d="$WINEPREFIX/dosdevices"
if [ "$1" = wineboot ]; then mkdir -p "$d"; exit 0; fi
mkdir -p "$d/e:/game" && head -c 1000 /dev/zero > "$d/e:/game/a.pak"
n=0; while [ ! -e '{go}' ] && [ $n -lt 300 ]; do sleep 0.1; n=$((n+1)); done
echo game > "$d/e:/game/Game.exe""#,
            go = go.display()
        ),
    );
    let xvfb = tools.path().join("xvfb-run");
    script(&xvfb, "[ \"$1\" = -a ] && shift\nexec \"$@\"");
    let (wine, xvfb) = (wine.display().to_string(), xvfb.display().to_string());
    let s = TestServer::start_full(
        |_| {},
        |_| {},
        |c| {
            c.unpack.run_installers = true;
            c.unpack.wine = wine.clone();
            c.unpack.xvfb_run = xvfb.clone();
            c.sizes.enabled = true;
            c.sizes.steamcmd_base_url = Some(store.clone());
        },
    )
    .await;
    s.client
        .post(s.url("/wishlist"))
        .json(&serde_json::json!({"title": "Snufkin", "steam_appid": 77}))
        .send()
        .await
        .unwrap();
    write_repack(&s.library, "Snufkin [FitGirl Repack]");
    s.state.scan().await.unwrap();

    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    let id = games[0].id.clone();
    let mut seen = None;
    for _ in 0..100 {
        let p = info(&s, &id).await.source.progress;
        if p.as_ref().is_some_and(|p| p.percent.is_some()) {
            seen = p;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    std::fs::write(&go, b"").unwrap();
    assert_eq!(
        seen,
        Some(UnpackProgress {
            phase: UnpackPhase::Installing,
            percent: Some(25),
            estimated: true,
            bytes_done: 1000,
            bytes_total: Some(4000),
        })
    );
    idle(&s).await;
    let g = info(&s, &id).await;
    assert_eq!(g.source.status, UnpackStatus::Ready);
    assert_eq!(g.source.progress, None);
}

/// An installer that writes a little and then waits on an error box nobody can click.
#[cfg(unix)]
#[tokio::test]
async fn a_stalled_repack_installer_is_stopped() {
    let tools = tempfile::tempdir().unwrap();
    let wine = tools.path().join("wine");
    script(
        &wine,
        r#"d="$WINEPREFIX/dosdevices"
if [ "$1" = wineboot ]; then mkdir -p "$d"; exit 0; fi
mkdir -p "$d/e:/game" && echo part > "$d/e:/game/half.pak"
exec sleep 60"#,
    );
    let xvfb = tools.path().join("xvfb-run");
    script(&xvfb, "[ \"$1\" = -a ] && shift\nexec \"$@\"");
    let started = std::time::Instant::now();
    let s = TestServer::start_full(
        |lib| write_repack(lib, "Stuck [FitGirl Repack]"),
        |_| {},
        |c| {
            c.unpack.run_installers = true;
            c.unpack.wine = wine.to_string_lossy().into_owned();
            c.unpack.xvfb_run = xvfb.to_string_lossy().into_owned();
            c.unpack.installer_stall_secs = 2;
        },
    )
    .await;
    idle(&s).await;
    assert!(started.elapsed() < Duration::from_secs(30));
    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    let g = &games[0];
    assert_eq!(g.source.status, UnpackStatus::Failed);
    assert!(
        g.source
            .message
            .as_deref()
            .unwrap()
            .contains("wrote nothing"),
        "{:?}",
        g.source.message
    );
}

/// Fake Wine for a FitGirl-style install: unpacks a game with its checksum list, then starts
/// QuickSFV and the DirectX web installer, which (like the real ones) wait for a click.
#[cfg(target_os = "linux")]
fn fake_wine_with_helpers(dir: &Path, damaged: bool) -> (String, String) {
    let wine = dir.join("wine");
    let sum = if damaged {
        "00000000000000000000000000000000"
    } else {
        "$(md5sum \"$g/Game.exe\" | cut -d' ' -f1)"
    };
    std::fs::write(
        &wine,
        format!(
            r#"#!/bin/bash
d="$WINEPREFIX/dosdevices"
if [ "$1" = wineboot ]; then mkdir -p "$d"; exit 0; fi
g="$d/e:/game"; mkdir -p "$g/_Redist"; echo game > "$g/Game.exe"
printf '%s *..\\Game.exe\r\n' "{sum}" > "$g/_Redist/fitgirl.md5"
(exec -a 'E:\game\_Redist\QuickSFV.exe' sleep 300) & wait $!
(exec -a 'C:\users\plume\Temp\dx\dxwebsetup.exe' sleep 300) & wait $!
exit 0
"#
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&wine, std::fs::Permissions::from_mode(0o755)).unwrap();
    let xvfb = dir.join("xvfb-run");
    script(&xvfb, "[ \"$1\" = -a ] && shift\nexec \"$@\"");
    (
        wine.to_string_lossy().into_owned(),
        xvfb.to_string_lossy().into_owned(),
    )
}

#[cfg(target_os = "linux")]
async fn install_with_helpers(damaged: bool) -> (GameInfo, Vec<String>, Duration) {
    let tools = tempfile::tempdir().unwrap();
    let (wine, xvfb) = fake_wine_with_helpers(tools.path(), damaged);
    let started = std::time::Instant::now();
    let s = TestServer::start_full(
        |lib| write_repack(lib, "Helpers [FitGirl Repack]"),
        |_| {},
        |c| {
            c.unpack.run_installers = true;
            c.unpack.wine = wine.clone();
            c.unpack.xvfb_run = xvfb.clone();
        },
    )
    .await;
    idle(&s).await;
    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    let g = games.into_iter().next().unwrap();
    let paths = if g.source.status == UnpackStatus::Ready {
        manifest_paths(&s, &g.id).await
    } else {
        Vec::new()
    };
    (g, paths, started.elapsed())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_repacks_checks_and_redistributables_do_not_hold_up_the_install() {
    let (g, paths, took) = install_with_helpers(false).await;
    assert_eq!(
        g.source.status,
        UnpackStatus::Ready,
        "{:?}",
        g.source.message
    );
    assert!(paths.contains(&"Game.exe".to_string()), "{paths:?}");
    assert!(took < Duration::from_secs(25), "{took:?}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_damaged_repack_install_fails_its_checksums() {
    let (g, _, _) = install_with_helpers(true).await;
    assert_eq!(g.source.status, UnpackStatus::Failed);
    let m = g.source.message.unwrap_or_default();
    assert!(m.contains("do not match") && m.contains("Game.exe"), "{m}");
}
