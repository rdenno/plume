//! Running games on an Android device.
//!
//! Plume knows these runners on Android:
//!
//! * **APK**: a native Android game (`.apk` files in the game's library folder), installed with
//!   Android's package installer and started by package name.
//! * **Windows, built in**: Winlator (Wine + Box64), built into the app. The game's files stay
//!   in shared storage, which Winlator maps to drive `D:`. The default.
//! * **Windows via a compatibility app**: an installed app that bundles Wine + Box64/FEXCore
//!   (GameNative, Winlator and forks, GameHub) is asked to run the files, or at least opened.
//!   Used when the user picks one.
//!
//! This module is pure logic plus the small helper files those apps read; it builds on every
//! platform so it can be tested on a desktop. The Android calls themselves (installing,
//! starting activities, the built-in runtime) live in the app's Kotlin plugin.
//!
//! What each compatibility app accepts was taken from its source code; see `docs/ANDROID.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use plume_core::manifest::safe_join;
use plume_core::meta::{GameMeta, LaunchTarget};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

/// How Plume can start a compatibility app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CompatLaunch {
    /// GameNative's `app.gamenative.LAUNCH_GAME` intent for a folder added as a custom game.
    GameNative,
    /// The exported `XServerDisplayActivity` of the Winlator forks, given a `.desktop` file.
    WinlatorShortcut,
    /// No usable way to pass a game: Plume can only open the app.
    OpenOnly,
}

/// An Android app that can run Windows games.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CompatApp {
    /// Stable key, stored in [`crate::Config::android_compat_app`].
    pub id: &'static str,
    pub name: &'static str,
    pub package: &'static str,
    /// Activity to start for a direct launch (checked at runtime: it must be exported).
    pub activity: Option<&'static str>,
    pub launch: CompatLaunch,
}

const GAMENATIVE_ACTIVITY: &str = "app.gamenative.MainActivity";
const GAMENATIVE_ACTION: &str = "app.gamenative.LAUNCH_GAME";
const WINLATOR_ACTIVITY: &str = "com.winlator.cmod.XServerDisplayActivity";

const fn winlator_fork(id: &'static str, name: &'static str, package: &'static str) -> CompatApp {
    CompatApp {
        id,
        name,
        package,
        activity: Some(WINLATOR_ACTIVITY),
        launch: CompatLaunch::WinlatorShortcut,
    }
}

const fn open_only(id: &'static str, name: &'static str, package: &'static str) -> CompatApp {
    CompatApp {
        id,
        name,
        package,
        activity: None,
        launch: CompatLaunch::OpenOnly,
    }
}

const fn gamenative(id: &'static str, name: &'static str, package: &'static str) -> CompatApp {
    CompatApp {
        id,
        name,
        package,
        activity: Some(GAMENATIVE_ACTIVITY),
        launch: CompatLaunch::GameNative,
    }
}

/// Known compatibility apps, in the order Plume prefers them when the user has not chosen one.
///
/// Forks are told apart by package name, and a direct launch is only attempted when the
/// installed package really exports [`CompatApp::activity`], so a wrong or renamed entry here
/// degrades to "not found" or "open the app" rather than to a broken launch.
pub const COMPAT_APPS: &[CompatApp] = &[
    winlator_fork(
        "winlator-cmod",
        "Winlator (Cmod / Bionic)",
        "com.winlator.cmod",
    ),
    winlator_fork(
        "winlator-vanilla",
        "Winlator Bionic (vanilla)",
        "com.winlator.vanilla",
    ),
    winlator_fork(
        "winlator-ludashi",
        "Winlator Bionic (Ludashi)",
        "com.ludashi.benchmark",
    ),
    gamenative("gamenative", "GameNative", "app.gamenative"),
    gamenative("gamenative-gold", "GameNative Gold", "app.gamenative.gold"),
    open_only("winlator", "Winlator", "com.winlator"),
    open_only("gamehub-lite", "GameHub Lite", "gamehub.lite"),
    open_only("gamehub", "GameHub", "com.xiaoji.egggame"),
];

pub fn compat_app(id: &str) -> Option<&'static CompatApp> {
    COMPAT_APPS.iter().find(|a| a.id == id)
}

/// [`crate::Config::android_compat_app`] for the built-in runtime (also what `None` means).
pub const BUILTIN_RUNTIME: &str = "builtin";

/// What runs a Windows game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsRunner {
    /// Winlator, built into Plume.
    Builtin,
    /// An installed compatibility app, and whether it can be asked to start the game directly.
    App(&'static CompatApp, bool),
}

/// The built-in runtime, unless the user picked an app that is installed.
///
/// `installed` holds `(id, can_launch_directly)` as reported by the device.
pub fn choose_runner(preferred: Option<&str>, installed: &[(String, bool)]) -> WindowsRunner {
    let picked = preferred
        .filter(|id| *id != BUILTIN_RUNTIME)
        .and_then(|id| installed.iter().find(|(i, _)| i == id))
        .and_then(|(id, direct)| compat_app(id).map(|a| (a, *direct)));
    match picked {
        Some((app, direct)) => WindowsRunner::App(app, direct),
        None => WindowsRunner::Builtin,
    }
}

/// A Windows game as the built-in runtime starts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinLaunch {
    /// Absolute path of the executable, below the `Download` folder (drive `D:`).
    pub exe_path: String,
    /// The arguments, joined into the command line Winlator appends to the executable.
    pub args: String,
    /// Box64 preset to run with instead of the container's (`STABILITY` for Unity games).
    pub box64_preset: Option<&'static str>,
    /// A Unity 6 game: needs the pointer fix for its clicks to register (the runtime's Wine
    /// lacks `EnableMouseInPointer`; see `winlator/unity6-ptrfix`).
    pub unity6_pointer_fix: bool,
}

/// The Unity version a game was built with (`6000.3.10f1`), read from the start of its
/// `<exe>_Data/globalgamemanagers` (or `data.unity3d`), where Unity writes it.
pub fn unity_version(exe: &Path) -> Option<String> {
    use std::io::Read;
    let dir = exe.parent()?;
    let data = dir.join(format!("{}_Data", exe.file_stem()?.to_str()?));
    ["globalgamemanagers", "data.unity3d", "mainData"]
        .iter()
        .find_map(|name| {
            let mut head = Vec::with_capacity(8192);
            std::fs::File::open(data.join(name))
                .ok()?
                .take(8192)
                .read_to_end(&mut head)
                .ok()?;
            find_unity_version(&head)
        })
}

/// The first `YYYY.N.Nx N` version string in `bytes` (x is a, b, f, p or x).
fn find_unity_version(bytes: &[u8]) -> Option<String> {
    let digits = |s: &[u8], at: usize| s[at..].iter().take_while(|b| b.is_ascii_digit()).count();
    (0..bytes.len()).find_map(|start| {
        if start > 0 && bytes[start - 1].is_ascii_digit() {
            return None;
        }
        let mut at = start;
        if digits(bytes, at) != 4 {
            return None;
        }
        at += 4;
        for _ in 0..2 {
            if bytes.get(at) != Some(&b'.') || digits(bytes, at + 1) == 0 {
                return None;
            }
            at += 1 + digits(bytes, at + 1);
        }
        if !matches!(bytes.get(at), Some(b'a' | b'b' | b'f' | b'p' | b'x'))
            || digits(bytes, at + 1) == 0
        {
            return None;
        }
        at += 1 + digits(bytes, at + 1);
        std::str::from_utf8(&bytes[start..at])
            .ok()
            .map(str::to_string)
    })
}

/// Unity's Windows player sits next to the game's executable.
fn is_unity(exe: &Path) -> bool {
    exe.parent()
        .is_some_and(|dir| dir.join("UnityPlayer.dll").is_file())
}

/// Check the game can be started by the built-in runtime and say how.
pub fn builtin_launch(game: &WindowsGame<'_>, downloads_dir: &Path) -> Result<BuiltinLaunch> {
    let exe = safe_join(game.install_dir, &game.target.exe)?;
    if !exe.is_file() {
        return Err(Error::NoLaunchTarget(format!(
            "'{}' is not in the installed files; reinstall or pick another launch target",
            game.target.exe
        )));
    }
    if exe.strip_prefix(downloads_dir).is_err() {
        return Err(Error::Config(format!(
            "the built-in Windows runtime runs games from the Download folder (drive D:), but \
             this one is installed in {}",
            game.install_dir.display()
        )));
    }
    let exe_path = exe
        .to_str()
        .ok_or_else(|| Error::Config(format!("{} is not valid UTF-8", exe.display())))?
        .to_string();
    // Unity games are the usual trouble under Box64's default (fastest) preset: Winlator's
    // advice is its Stability preset and `-force-gfx-direct` (no separate render thread).
    let unity = is_unity(&exe);
    let mut args = game.target.args.clone();
    if unity
        && !args
            .iter()
            .any(|a| a.eq_ignore_ascii_case("-force-gfx-direct"))
    {
        args.push("-force-gfx-direct".into());
    }
    let unity6 = unity
        && unity_version(&exe)
            .and_then(|v| v.split('.').next()?.parse::<u32>().ok())
            .is_some_and(|major| major >= 6000);
    Ok(BuiltinLaunch {
        exe_path,
        args: winlator_args(&args),
        box64_preset: unity.then_some("STABILITY"),
        unity6_pointer_fix: unity6,
    })
}

/// Arguments as Winlator's command splitter reads them: separated by spaces, with one that
/// holds a space wrapped in double quotes (which it cannot escape, so they are dropped).
fn winlator_args(args: &[String]) -> String {
    args.iter()
        .map(|a| a.replace('"', ""))
        .filter(|a| !a.is_empty())
        .map(|a| {
            if a.contains(char::is_whitespace) {
                format!("\"{a}\"")
            } else {
                a
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// An Android intent, as data. With neither `activity` nor `action` the app's normal launcher
/// entry is started.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntentSpec {
    #[serde(rename = "packageName")]
    pub package: String,
    pub activity: Option<String>,
    pub action: Option<String>,
    pub string_extras: BTreeMap<String, String>,
    pub int_extras: BTreeMap<String, i32>,
}

/// What to start, and what to tell the user about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOff {
    pub intent: IntentSpec,
    /// The app was asked to start this game (not merely opened).
    pub direct: bool,
    pub message: String,
}

/// An installed Windows game about to be handed to a compatibility app.
#[derive(Debug, Clone)]
pub struct WindowsGame<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub install_dir: &'a Path,
    pub target: &'a LaunchTarget,
}

/// Device facts the hand-off depends on.
#[derive(Debug, Clone)]
pub struct HandOffOptions<'a> {
    /// The public `Download` folder (`/storage/emulated/0/Download`).
    pub downloads_dir: &'a Path,
    /// Winlator container to run in.
    pub winlator_container: u32,
}

/// Prepare the files `app` needs and say what to start. `can_launch_direct` is the device's
/// answer to "is the activity there and exported".
pub fn prepare_handoff(
    app: &CompatApp,
    can_launch_direct: bool,
    game: &WindowsGame<'_>,
    opts: &HandOffOptions<'_>,
) -> Result<HandOff> {
    let exe = safe_join(game.install_dir, &game.target.exe)?;
    if !exe.is_file() {
        return Err(Error::NoLaunchTarget(format!(
            "'{}' is not in the installed files; reinstall or pick another launch target",
            game.target.exe
        )));
    }
    let folder = display_path(game.install_dir, opts.downloads_dir);
    let exe_rel = &game.target.exe;
    let open = |message: String| HandOff {
        intent: IntentSpec {
            package: app.package.to_string(),
            ..IntentSpec::default()
        },
        direct: false,
        message,
    };
    Ok(match app.launch {
        CompatLaunch::GameNative if can_launch_direct => {
            let app_id = gamenative_app_id(game.install_dir, game.id)?;
            HandOff {
                intent: IntentSpec {
                    package: app.package.to_string(),
                    activity: app.activity.map(str::to_string),
                    action: Some(GAMENATIVE_ACTION.to_string()),
                    string_extras: BTreeMap::from([(
                        "game_source".to_string(),
                        "CUSTOM_GAME".to_string(),
                    )]),
                    int_extras: BTreeMap::from([("app_id".to_string(), app_id)]),
                },
                direct: true,
                message: format!(
                    "Asked {name} to start {title}. The first time, add the folder {folder} in \
                     {name} as a custom game (and pick {exe_rel} if it asks), then press Play \
                     again.",
                    name = app.name,
                    title = game.title,
                ),
            }
        }
        CompatLaunch::WinlatorShortcut if can_launch_direct => {
            match winlator_exec(&exe, game.target, opts.downloads_dir) {
                Some(exec) => {
                    let shortcut = write_winlator_shortcut(game, opts.winlator_container, &exec)?;
                    HandOff {
                        intent: IntentSpec {
                            package: app.package.to_string(),
                            activity: app.activity.map(str::to_string),
                            action: None,
                            string_extras: BTreeMap::from([(
                                "shortcut_path".to_string(),
                                shortcut.to_string_lossy().into_owned(),
                            )]),
                            int_extras: BTreeMap::from([(
                                "container_id".to_string(),
                                i32::try_from(opts.winlator_container).unwrap_or(1),
                            )]),
                        },
                        direct: true,
                        message: format!(
                            "Asked {name} to start {title} in container {container}. If nothing \
                             happens, create a container in {name} first, or set its number in \
                             Plume's settings.",
                            name = app.name,
                            title = game.title,
                            container = opts.winlator_container,
                        ),
                    }
                }
                None => open(format!(
                    "Opened {name}. Plume cannot pass this game to it automatically: open a \
                     container and run {exe_rel} from {folder}.",
                    name = app.name,
                )),
            }
        }
        CompatLaunch::OpenOnly if app.id.starts_with("gamehub") => open(format!(
            "Opened {}. Plume cannot start games in it: import {exe_rel} from {folder} as a \
             local game.",
            app.name
        )),
        _ => open(format!(
            "Opened {}. Plume cannot start games in it: run {exe_rel} from {folder} (the drive \
             mapped to Download, normally D:).",
            app.name
        )),
    })
}

/// `Download/Plume/<id>` for messages; the full path when outside `Download`.
fn display_path(dir: &Path, downloads_dir: &Path) -> String {
    match dir.strip_prefix(downloads_dir) {
        Ok(rel) => format!("Download/{}", rel.to_string_lossy()),
        Err(_) => dir.to_string_lossy().into_owned(),
    }
}

/// The GameNative custom-game id of a folder: the one already stored in its `.gamenative` file,
/// otherwise a stable id derived from the Plume game id, which is written there so GameNative
/// picks up the same number when the folder is added.
pub fn gamenative_app_id(install_dir: &Path, game_id: &str) -> Result<i32> {
    let path = install_dir.join(".gamenative");
    let existing = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| {
            let text = text.trim();
            serde_json::from_str::<serde_json::Value>(text)
                .ok()
                .and_then(|v| v.get("appId").unwrap_or(&v).as_i64())
        })
        .and_then(|n| i32::try_from(n).ok())
        .filter(|n| *n > 0);
    if let Some(id) = existing {
        return Ok(id);
    }
    let digest = Sha256::digest(game_id.as_bytes());
    let mut first = [0u8; 4];
    first.copy_from_slice(&digest[..4]);
    let id = i32::try_from(u32::from_be_bytes(first) >> 1)
        .unwrap_or(1)
        .max(1);
    std::fs::write(&path, format!("{{\"appId\":{id}}}")).map_err(|e| Error::io(&path, e))?;
    Ok(id)
}

/// The `Exec=` value for a Winlator shortcut, or `None` when the path or arguments cannot be
/// expressed safely. Winlator maps drive `D:` to `Download`, so only games below it qualify.
fn winlator_exec(exe: &Path, target: &LaunchTarget, downloads_dir: &Path) -> Option<String> {
    // Path components, not the string, so the result does not depend on the separator.
    let rel = exe
        .strip_prefix(downloads_dir)
        .ok()?
        .components()
        .map(|c| c.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()?
        .join("/");
    // Winlator takes everything after the last "wine " as the path.
    if rel.contains("wine ") || rel.contains(['"', '\\']) {
        return None;
    }
    // Its parser strips escaping twice, so a separator is written as four backslashes.
    let sep = "\\\\\\\\";
    let mut exec = format!(
        "wine D:{sep}{}",
        rel.split('/').collect::<Vec<_>>().join(sep)
    );
    if !target.args.is_empty() {
        // Arguments follow the file name; Winlator finds the split at the first space after
        // the last dot, so an argument containing a dot would be read as part of the name.
        let plain = |a: &String| !a.contains(['.', '\\', '"']) && !a.contains("wine ");
        if !target.args.iter().all(plain) || !rel.contains('.') {
            return None;
        }
        for a in &target.args {
            exec.push(' ');
            exec.push_str(a);
        }
    }
    Some(exec)
}

/// Write `<library>/.shortcuts/<id>.desktop`, keeping anything Winlator added to it as long as
/// the command is unchanged.
fn write_winlator_shortcut(game: &WindowsGame<'_>, container: u32, exec: &str) -> Result<PathBuf> {
    let dir = game
        .install_dir
        .parent()
        .unwrap_or(game.install_dir)
        .join(".shortcuts");
    std::fs::create_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
    let path = dir.join(format!("{}.desktop", game.id));
    let exec_line = format!("Exec={exec}");
    // Cmod reads `container_id=`, the Bionic forks read `container_id:`.
    let container_lines = [
        format!("container_id={container}"),
        format!("container_id:{container}"),
    ];
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    let has = |line: &str| current.lines().any(|l| l == line);
    if has(&exec_line) && container_lines.iter().all(|l| has(l)) {
        return Ok(path);
    }
    let name: String = game.title.chars().filter(|c| !c.is_control()).collect();
    let text = format!(
        "[Desktop Entry]\nType=Application\nName={name}\n{exec_line}\n{}\n{}\n",
        container_lines[0], container_lines[1]
    );
    std::fs::write(&path, text).map_err(|e| Error::io(&path, e))?;
    Ok(path)
}

/// Remove the helper files [`prepare_handoff`] created outside the game folder.
pub fn remove_handoff_files(install_dir: &Path, game_id: &str) {
    if let Some(parent) = install_dir.parent() {
        let _ = std::fs::remove_file(parent.join(".shortcuts").join(format!("{game_id}.desktop")));
    }
}

// ---------------------------------------------------------------------------------------
// Native Android games
// ---------------------------------------------------------------------------------------

/// How an installed game can be run on Android.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AndroidRunner {
    Apk,
    Windows,
    /// Neither an APK nor a Windows build (e.g. a Linux-only game).
    Unsupported,
}

/// A declared Windows build wins over stray `.apk` files (companion apps and the like).
pub fn runner_for(meta: &GameMeta, apks: &[PathBuf]) -> AndroidRunner {
    if meta.launch.windows.is_some() {
        AndroidRunner::Windows
    } else if !apks.is_empty() {
        AndroidRunner::Apk
    } else {
        AndroidRunner::Unsupported
    }
}

/// Files with extension `ext` in `dir` and up to two folders below it, sorted.
pub fn find_files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, ext: &str, depth: u32, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth > 0 {
                walk(&path, ext, depth - 1, out);
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, ext, 2, &mut out);
    out.sort();
    out
}

/// What the device's package parser says about one `.apk` file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ApkInfo {
    pub path: String,
    /// `None` when the file cannot be parsed on its own (split APKs often cannot).
    pub package: Option<String>,
    pub version_code: i64,
}

/// The files to install together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApkSet {
    pub package: String,
    pub version_code: i64,
    pub paths: Vec<String>,
}

/// `split_*.apk` / `config.*.apk`, as written by split-APK export tools.
fn is_split_name(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("split_") || n.starts_with("config."))
}

/// Choose one app from the APKs of a game: a base APK plus any splits next to it. Of several
/// full APKs of the same app, the newest is used, preferring arm64 or universal builds.
pub fn select_apk_set(infos: &[ApkInfo]) -> Result<ApkSet> {
    let bases: Vec<&ApkInfo> = infos
        .iter()
        .filter(|i| i.package.is_some() && !is_split_name(&i.path))
        .collect();
    let packages: BTreeSet<&str> = bases.iter().filter_map(|i| i.package.as_deref()).collect();
    if packages.len() > 1 {
        return Err(Error::NoLaunchTarget(format!(
            "this game holds APKs of several apps ({}); keep only one in the library folder",
            packages.into_iter().collect::<Vec<_>>().join(", ")
        )));
    }
    let abi_rank = |path: &str| {
        let p = path.to_ascii_lowercase();
        if p.contains("arm64") || p.contains("universal") {
            2
        } else if p.contains("x86") || p.contains("armv7") || p.contains("armeabi") {
            0
        } else {
            1
        }
    };
    let base = bases
        .into_iter()
        .max_by_key(|i| (i.version_code, abi_rank(&i.path)))
        .ok_or_else(|| {
            Error::NoLaunchTarget("Android cannot read any APK in this game's files".into())
        })?;
    let dir = Path::new(&base.path).parent();
    let mut paths = vec![base.path.clone()];
    paths.extend(
        infos
            .iter()
            .filter(|i| is_split_name(&i.path) && Path::new(&i.path).parent() == dir)
            .map(|i| i.path.clone()),
    );
    Ok(ApkSet {
        package: base.package.clone().unwrap_or_default(),
        version_code: base.version_code,
        paths,
    })
}

// ---------------------------------------------------------------------------------------
// Save sync safety
// ---------------------------------------------------------------------------------------

/// Is this template certainly inside the game folder? Only such saves can be seen when the game
/// runs in another app's sandbox.
pub fn is_install_dir_template(template: &str) -> bool {
    let t = template.trim().replace('\\', "/");
    let Some(rest) = t.strip_prefix("<base>") else {
        return false;
    };
    (rest.is_empty() || rest.starts_with('/'))
        && rest.split('/').all(|part| {
            part != ".." && {
                let literal = part.replace("<storeUserId>", "").replace("<game>", "");
                !literal.contains(['<', '>'])
            }
        })
}

/// Templates to sync when only the game folder is readable: all of them, or none. Syncing just
/// the readable part would upload an incomplete save set over the complete one in the cloud.
pub fn templates_in_install_dir(templates: Vec<String>) -> Vec<String> {
    if templates.iter().all(|t| is_install_dir_template(t)) {
        templates
    } else {
        Vec::new()
    }
}

/// The device id for Android's `ANDROID_ID`, which stays the same when the app is reinstalled
/// (it changes with a factory reset or another signing key). Hashed, so the raw value never
/// leaves the device. `None` for values that do not identify a device.
pub fn device_id(android_id: &str) -> Option<String> {
    let android_id = android_id.trim();
    // The second is shared by many old devices with a broken ROM.
    if android_id.is_empty() || android_id == "9774d56d682e549c" {
        return None;
    }
    let digest = Sha256::digest(format!("plume-device:{android_id}").as_bytes());
    let bytes: [u8; 16] = digest[..16].try_into().ok()?;
    Some(
        uuid::Builder::from_random_bytes(bytes)
            .into_uuid()
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_is_stable_and_hides_the_android_id() {
        let id = device_id("a1b2c3d4e5f60718").unwrap();
        assert_eq!(device_id(" a1b2c3d4e5f60718 "), Some(id.clone()));
        assert!(uuid::Uuid::parse_str(&id).is_ok() && !id.contains("a1b2c3d4"));
        assert_ne!(device_id("a1b2c3d4e5f60719"), Some(id));
        assert_eq!(device_id(""), None);
        assert_eq!(device_id("9774d56d682e549c"), None);
    }

    fn target(exe: &str, args: &[&str]) -> LaunchTarget {
        LaunchTarget {
            exe: exe.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            ..LaunchTarget::default()
        }
    }

    /// Winlator's `StringUtils.unescape`, reproduced to check our quoting against it.
    fn winlator_unescape(s: &str) -> String {
        // replaceAll("\\\\([^\\\\]+)", "$1"): drop a backslash that precedes a non-backslash.
        fn strip(s: &str) -> String {
            let chars: Vec<char> = s.chars().collect();
            chars
                .iter()
                .enumerate()
                .filter(|(i, c)| **c != '\\' || chars.get(i + 1).is_none_or(|n| *n == '\\'))
                .map(|(_, c)| *c)
                .collect()
        }
        strip(&strip(s)).replace("\\\\", "\\").trim().to_string()
    }

    fn winlator_path(exec: &str) -> String {
        let at = exec.rfind("wine ").unwrap();
        winlator_unescape(&exec[at + 4..])
    }

    fn installed_game(exe: &str) -> (tempfile::TempDir, PathBuf) {
        let downloads = tempfile::tempdir().unwrap();
        let dir = downloads.path().join("Plume/my-game");
        let path = dir.join(exe);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"MZ").unwrap();
        (downloads, dir)
    }

    #[test]
    fn winlator_exec_round_trips_through_its_parser() {
        let d = Path::new("/sd/Download");
        let exe = d.join("Plume/my-game/Bin Dir/The Game.exe");
        let exec = winlator_exec(&exe, &target("", &[]), d).unwrap();
        assert_eq!(
            winlator_path(&exec),
            "D:\\Plume\\my-game\\Bin Dir\\The Game.exe"
        );
        let exec = winlator_exec(&exe, &target("", &["-windowed"]), d).unwrap();
        assert!(winlator_path(&exec).ends_with("The Game.exe -windowed"));
        assert!(winlator_exec(&exe, &target("", &["-scale=1.5"]), d).is_none());
        assert!(winlator_exec(Path::new("/elsewhere/a.exe"), &target("", &[]), d).is_none());
    }

    #[test]
    fn winlator_handoff_writes_a_shortcut_and_passes_the_container() {
        let (downloads, dir) = installed_game("Game.exe");
        let t = target("Game.exe", &[]);
        let game = WindowsGame {
            id: "my-game",
            title: "My Game",
            install_dir: &dir,
            target: &t,
        };
        let opts = HandOffOptions {
            downloads_dir: downloads.path(),
            winlator_container: 3,
        };
        let app = compat_app("winlator-cmod").unwrap();
        let h = prepare_handoff(app, true, &game, &opts).unwrap();
        assert!(h.direct);
        assert_eq!(h.intent.int_extras["container_id"], 3);
        let path = PathBuf::from(&h.intent.string_extras["shortcut_path"]);
        assert_eq!(
            path,
            downloads.path().join("Plume/.shortcuts/my-game.desktop")
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("container_id=3\ncontainer_id:3\n"), "{text}");

        // Settings Winlator adds survive the next launch.
        std::fs::write(&path, format!("{text}[Extra Data]\nfoo=1\n")).unwrap();
        prepare_handoff(app, true, &game, &opts).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("foo=1"));

        remove_handoff_files(&dir, "my-game");
        assert!(!path.exists());

        // Not exported on this device: just open the app and say what to do.
        let h = prepare_handoff(app, false, &game, &opts).unwrap();
        assert!(!h.direct && h.intent.activity.is_none() && h.intent.action.is_none());
        assert!(
            h.message.contains("Download/Plume/my-game"),
            "{}",
            h.message
        );
    }

    #[test]
    fn gamenative_handoff_uses_the_folders_own_id() {
        let (downloads, dir) = installed_game("Game.exe");
        let t = target("Game.exe", &[]);
        let game = WindowsGame {
            id: "my-game",
            title: "My Game",
            install_dir: &dir,
            target: &t,
        };
        let opts = HandOffOptions {
            downloads_dir: downloads.path(),
            winlator_container: 1,
        };
        let app = compat_app("gamenative").unwrap();
        let h = prepare_handoff(app, true, &game, &opts).unwrap();
        assert_eq!(h.intent.action.as_deref(), Some(GAMENATIVE_ACTION));
        assert_eq!(h.intent.string_extras["game_source"], "CUSTOM_GAME");
        let id = h.intent.int_extras["app_id"];
        assert!(id > 0);
        assert_eq!(gamenative_app_id(&dir, "my-game").unwrap(), id);
        // GameNative may renumber a folder; its file wins.
        std::fs::write(dir.join(".gamenative"), r#"{"appId":42,"releaseDate":1}"#).unwrap();
        assert_eq!(gamenative_app_id(&dir, "my-game").unwrap(), 42);
    }

    #[test]
    fn missing_executable_is_an_error() {
        let (downloads, dir) = installed_game("Game.exe");
        let t = target("Other.exe", &[]);
        let game = WindowsGame {
            id: "my-game",
            title: "My Game",
            install_dir: &dir,
            target: &t,
        };
        let opts = HandOffOptions {
            downloads_dir: downloads.path(),
            winlator_container: 1,
        };
        assert!(prepare_handoff(&COMPAT_APPS[0], true, &game, &opts).is_err());
    }

    #[test]
    fn the_built_in_runtime_runs_games_unless_an_installed_app_is_picked() {
        let installed = vec![
            ("gamehub".to_string(), false),
            ("gamenative".to_string(), true),
        ];
        assert_eq!(choose_runner(None, &installed), WindowsRunner::Builtin);
        assert_eq!(
            choose_runner(Some(BUILTIN_RUNTIME), &installed),
            WindowsRunner::Builtin
        );
        assert_eq!(
            choose_runner(Some("gamenative"), &installed),
            WindowsRunner::App(compat_app("gamenative").unwrap(), true)
        );
        assert_eq!(
            choose_runner(Some("gamehub"), &installed),
            WindowsRunner::App(compat_app("gamehub").unwrap(), false)
        );
        // Picked but since uninstalled: back to the built-in one.
        assert_eq!(
            choose_runner(Some("winlator-cmod"), &installed),
            WindowsRunner::Builtin
        );
        assert_eq!(choose_runner(Some("nonsense"), &[]), WindowsRunner::Builtin);
    }

    #[test]
    fn unity_versions_are_found_in_binary_data() {
        assert_eq!(
            find_unity_version(b"\0\0\x0c6000.3.10f1\0").as_deref(),
            Some("6000.3.10f1")
        );
        assert_eq!(
            find_unity_version(b"xx2022.3.62f2\0").as_deref(),
            Some("2022.3.62f2")
        );
        assert_eq!(find_unity_version(b"12345.1.1f1"), None);
        assert_eq!(find_unity_version(b"2022.3f1 2021.1.1"), None);
    }

    #[test]
    fn builtin_launch_passes_the_exe_below_download_and_quotes_arguments() {
        let downloads = tempfile::tempdir().unwrap();
        let dir = downloads.path().join("Plume").join("towers-of-babble");
        std::fs::create_dir_all(dir.join("game")).unwrap();
        std::fs::write(dir.join("game/TowersOfBabble.exe"), b"MZ").unwrap();
        let t = target(
            "game/TowersOfBabble.exe",
            &["-windowed", "", "--name", "Two words", "say \"hi\""],
        );
        let game = WindowsGame {
            id: "towers-of-babble",
            title: "Towers of Babble",
            install_dir: &dir,
            target: &t,
        };
        let l = builtin_launch(&game, downloads.path()).unwrap();
        assert_eq!(
            PathBuf::from(&l.exe_path),
            dir.join("game").join("TowersOfBabble.exe")
        );
        assert_eq!(l.args, "-windowed --name \"Two words\" \"say hi\"");
        assert_eq!(l.box64_preset, None);

        // A Unity game gets the settings it needs.
        std::fs::write(dir.join("game/UnityPlayer.dll"), b"MZ").unwrap();
        let l = builtin_launch(&game, downloads.path()).unwrap();
        assert_eq!(
            l.args,
            "-windowed --name \"Two words\" \"say hi\" -force-gfx-direct"
        );
        assert_eq!(l.box64_preset, Some("STABILITY"));
        assert!(!l.unity6_pointer_fix, "no data folder: version unknown");

        // Unity 6 (a 6000.x engine) also gets the pointer fix; 2023.x does not.
        let data = dir.join("game/TowersOfBabble_Data");
        std::fs::create_dir_all(&data).unwrap();
        let mut ggm = vec![0u8; 20];
        ggm.extend_from_slice(b"6000.3.10f1\0\0rest");
        std::fs::write(data.join("globalgamemanagers"), &ggm).unwrap();
        assert!(
            builtin_launch(&game, downloads.path())
                .unwrap()
                .unity6_pointer_fix
        );
        std::fs::write(data.join("globalgamemanagers"), b"\0\x152023.2.20f1\0").unwrap();
        assert!(
            !builtin_launch(&game, downloads.path())
                .unwrap()
                .unity6_pointer_fix
        );

        let elsewhere = tempfile::tempdir().unwrap();
        let err = builtin_launch(&game, elsewhere.path()).unwrap_err();
        assert!(err.to_string().contains("Download folder"), "{err}");

        let missing = target("game/Missing.exe", &[]);
        let game = WindowsGame {
            target: &missing,
            ..game
        };
        assert!(builtin_launch(&game, downloads.path()).is_err());
    }

    fn apk(path: &str, package: Option<&str>, version_code: i64) -> ApkInfo {
        ApkInfo {
            path: path.into(),
            package: package.map(str::to_string),
            version_code,
        }
    }

    #[test]
    fn apk_sets_hold_one_base_and_its_splits() {
        let set = select_apk_set(&[
            apk("/g/base.apk", Some("a.b"), 7),
            apk("/g/split_config.arm64_v8a.apk", None, 0),
            apk("/g/other/split_x.apk", None, 0),
        ])
        .unwrap();
        assert_eq!(set.package, "a.b");
        assert_eq!(
            set.paths,
            vec!["/g/base.apk", "/g/split_config.arm64_v8a.apk"]
        );
        let set = select_apk_set(&[
            apk("/g/game-armv7.apk", Some("a.b"), 7),
            apk("/g/game-arm64.apk", Some("a.b"), 7),
            apk("/g/old.apk", Some("a.b"), 6),
        ])
        .unwrap();
        assert_eq!(set.paths, vec!["/g/game-arm64.apk"]);
        assert!(select_apk_set(&[
            apk("/g/a.apk", Some("a.a"), 1),
            apk("/g/b.apk", Some("b.b"), 1)
        ])
        .is_err());
        assert!(select_apk_set(&[apk("/g/broken.apk", None, 0)]).is_err());
    }

    #[test]
    fn only_saves_wholly_inside_the_game_folder_are_synced() {
        for ok in [
            "<base>",
            "<base>/Saves",
            "<base>\\save\\<storeUserId>\\*.sav",
        ] {
            assert!(is_install_dir_template(ok), "{ok}");
        }
        for bad in [
            "<winAppData>/Game",
            "<root>/x",
            "<base>/../x",
            "<base>x",
            "<base>/<home>",
            "C:/x",
        ] {
            assert!(!is_install_dir_template(bad), "{bad}");
        }
        let mixed = vec!["<base>/a".to_string(), "<winDocuments>/b".to_string()];
        assert!(templates_in_install_dir(mixed).is_empty());
    }
}
