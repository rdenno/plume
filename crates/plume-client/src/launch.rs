//! Building and running the game process.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use plume_core::manifest::safe_join;
use plume_core::meta::{GameMeta, LaunchTarget, Platform};

use crate::config::Config;
use crate::error::{Error, Result};

/// How a game build is executed on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    /// A build for this OS, started directly.
    Native(Platform),
    /// A Windows build started through umu-launcher / Proton (Linux only).
    Proton,
}

/// A fully resolved process invocation (pure data, easy to test and to print for dry runs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchCommand {
    pub mode: RunMode,
    pub program: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: PathBuf,
}

impl LaunchCommand {
    /// Program followed by arguments, as reported in `PlayReport::command`.
    pub fn argv(&self) -> Vec<String> {
        std::iter::once(self.program.clone())
            .chain(self.args.iter().cloned())
            .collect()
    }
}

/// Pick the launch target for `platform`: a native build when declared, otherwise a Windows
/// build under Proton on Linux.
pub fn select_target(meta: &GameMeta, platform: Platform) -> Result<(RunMode, &LaunchTarget)> {
    if let Some(t) = meta.launch_target(platform) {
        return Ok((RunMode::Native(platform), t));
    }
    match platform {
        Platform::Linux => meta
            .launch
            .windows
            .as_ref()
            .map(|t| (RunMode::Proton, t))
            .ok_or_else(|| {
                Error::NoLaunchTarget(
                    "this game declares no Linux or Windows launch target in plume.toml".into(),
                )
            }),
        Platform::Macos => Err(Error::NoLaunchTarget(
            "this game has no native macOS build (Windows builds cannot run on macOS)".into(),
        )),
        Platform::Windows => Err(Error::NoLaunchTarget(
            "this game has no Windows launch target in plume.toml".into(),
        )),
    }
}

/// Build the launch command for an installed game. Pure: touches no files or processes.
pub fn build_launch_command(
    cfg: &Config,
    game_id: &str,
    meta: &GameMeta,
    install_dir: &Path,
    platform: Platform,
) -> Result<LaunchCommand> {
    let (mode, target) = select_target(meta, platform)?;
    if target.exe.trim().is_empty() {
        return Err(Error::NoLaunchTarget(
            "launch target has an empty `exe` in plume.toml".into(),
        ));
    }
    let exe = safe_join(install_dir, &target.exe)?;
    let cwd = match &target.working_dir {
        Some(w) if !w.is_empty() && w != "." => safe_join(install_dir, w)?,
        _ => exe
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| install_dir.to_path_buf()),
    };
    match mode {
        RunMode::Native(_) => Ok(LaunchCommand {
            mode,
            program: exe.to_string_lossy().into_owned(),
            args: target.args.clone(),
            env: target.env.clone(),
            cwd,
        }),
        RunMode::Proton => {
            let mut env = BTreeMap::new();
            env.insert(
                "WINEPREFIX".to_string(),
                cfg.prefixes_dir
                    .join(game_id)
                    .to_string_lossy()
                    .into_owned(),
            );
            env.insert("GAMEID".to_string(), meta.umu_game_id());
            env.insert(
                "PROTONPATH".to_string(),
                meta.compat
                    .proton
                    .clone()
                    .or_else(|| cfg.default_proton.clone())
                    .unwrap_or_else(|| "GE-Proton".to_string()),
            );
            if let Some(store) = &meta.compat.store {
                env.insert("STORE".to_string(), store.clone());
            }
            env.extend(meta.compat.env.clone());
            env.extend(target.env.clone());
            let mut args = vec![exe.to_string_lossy().into_owned()];
            args.extend(target.args.iter().cloned());
            Ok(LaunchCommand {
                mode,
                program: cfg.umu_run.clone(),
                args,
                env,
                cwd,
            })
        }
    }
}

/// Is `program` runnable? Names without a path separator are looked up in `PATH`.
pub fn program_exists(program: &str) -> bool {
    let p = Path::new(program);
    if p.components().count() > 1 {
        return p.is_file();
    }
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        let cand = dir.join(program);
        cand.is_file() || (cfg!(windows) && cand.with_extension("exe").is_file())
    })
}

/// Run the command to completion. Returns `(exit_code, seconds played)`.
///
/// The game is started in its own process group. On Linux the session lasts until no
/// process of that group is left (helpers such as `wineserver` aside), so launchers that
/// start the real game and exit right away are still timed correctly, like Steam does with
/// its process reaper. Elsewhere the session ends with the started process. Seconds come
/// from a monotonic clock, which does not advance while the machine sleeps.
pub(crate) async fn run(
    cmd: &LaunchCommand,
    on_spawn: impl FnOnce(),
) -> Result<(Option<i32>, u64)> {
    let mut c = tokio::process::Command::new(&cmd.program);
    // Run from an AppImage: the game gets the environment Plume was started with, not the
    // one the AppImage set up for itself (its libraries, GTK modules, font config).
    if let Ok(appdir) = std::env::var("APPDIR") {
        for (key, value) in appimage_env_fixes(&appdir, std::env::vars_os()) {
            match value {
                Some(v) => c.env(key, v),
                None => c.env_remove(key),
            };
        }
    }
    c.args(&cmd.args).envs(&cmd.env).current_dir(&cmd.cwd);
    #[cfg(unix)]
    c.process_group(0);
    let started = Instant::now();
    let mut child = c
        .spawn()
        .map_err(|e| Error::LaunchFailed(format!("{}: {e}", cmd.program)))?;
    let pgid = child.id();
    on_spawn();
    let status = child
        .wait()
        .await
        .map_err(|e| Error::LaunchFailed(format!("waiting for {}: {e}", cmd.program)))?;
    if let Some(pgid) = pgid {
        let mut logged = false;
        while group_alive(pgid).await {
            if !logged {
                tracing::info!(
                    "{} exited; waiting for the rest of its process group",
                    cmd.program
                );
                logged = true;
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }
    Ok((status.code(), started.elapsed().as_secs()))
}

/// Environment changes that undo what an AppImage at `appdir` set up for itself: a variable
/// pointing into it is removed, and in a `:`-separated list only its entries inside are
/// dropped. `(name, None)` removes the variable. A stray `APPDIR` (shorter than `/x/y`) is
/// ignored rather than taken to cover everything.
fn appimage_env_fixes(
    appdir: &str,
    vars: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<(std::ffi::OsString, Option<std::ffi::OsString>)> {
    let appdir = appdir.trim_end_matches('/');
    if appdir.len() < 4 || !appdir.starts_with('/') {
        return Vec::new();
    }
    let inside = |p: &str| p == appdir || p.starts_with(&format!("{appdir}/"));
    let mut out = Vec::new();
    for (key, value) in vars {
        let Some(v) = value.to_str() else {
            continue;
        };
        if !v.contains(appdir) {
            continue;
        }
        let kept: Vec<&str> = v.split(':').filter(|p| !inside(p)).collect();
        let changed = kept.len() != v.split(':').count();
        if !changed {
            continue;
        }
        let kept = kept.join(":");
        out.push((key, (!kept.is_empty()).then(|| kept.into())));
    }
    out
}

/// Processes that outlive a game without being part of it (Wine/Proton services, the
/// Steam Runtime container helpers). Names as in `/proc/<pid>/comm` (15 bytes max).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const HELPER_PROCESSES: &[&str] = &[
    "wineserver",
    "wineserver64",
    "winedevice.exe",
    "services.exe",
    "plugplay.exe",
    "explorer.exe",
    "rpcss.exe",
    "svchost.exe",
    "winedbg",
    "conhost.exe",
    "start.exe",
    "tabtip.exe",
    "rundll32.exe",
    "pressure-vessel",
    "pv-adverb",
    "srt-bwrap",
    "bwrap",
    "steam-runtime-l",
    "reaper",
];

/// From `/proc/<pid>/stat`: `(comm, state, pgrp)`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_proc_stat(stat: &str) -> Option<(&str, char, u32)> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let comm = stat.get(open + 1..close)?;
    let mut rest = stat.get(close + 1..)?.split_whitespace();
    let state = rest.next()?.chars().next()?;
    let _ppid = rest.next()?;
    let pgrp = rest.next()?.parse().ok()?;
    Some((comm, state, pgrp))
}

/// Is any non-helper, non-zombie process of group `pgid` still running?
#[cfg(target_os = "linux")]
async fn group_alive(pgid: u32) -> bool {
    tokio::task::spawn_blocking(move || {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return false;
        };
        dir.flatten().any(|e| {
            let name = e.file_name();
            let Some(pid) = name.to_str().and_then(|n| n.parse::<u32>().ok()) else {
                return false;
            };
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                return false;
            };
            matches!(parse_proc_stat(&stat), Some((comm, state, pgrp))
                if pgrp == pgid && state != 'Z' && state != 'X' && !HELPER_PROCESSES.contains(&comm))
        })
    })
    .await
    .unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
async fn group_alive(_pgid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn appimage_environment_is_not_passed_to_games() {
        use std::ffi::OsString;
        let vars = [
            ("APPDIR", "/tmp/.mount_PlumeX"),
            (
                "FONTCONFIG_FILE",
                "/tmp/.mount_PlumeX/usr/share/plume/no-colrv1.conf",
            ),
            ("PATH", "/tmp/.mount_PlumeX/usr/bin:/usr/bin:/bin"),
            ("XDG_DATA_DIRS", "/tmp/.mount_PlumeX/usr/share:/usr/share"),
            ("LD_LIBRARY_PATH", "/tmp/.mount_PlumeX/usr/lib"),
            ("HOME", "/home/deck"),
            // Another folder whose name starts the same is left alone.
            ("OTHER", "/tmp/.mount_PlumeXY/lib"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let mut fixes = super::appimage_env_fixes("/tmp/.mount_PlumeX/", vars.clone());
        fixes.sort();
        let s = |x: &str| Some(OsString::from(x));
        assert_eq!(
            fixes,
            vec![
                ("APPDIR".into(), None),
                ("FONTCONFIG_FILE".into(), None),
                ("LD_LIBRARY_PATH".into(), None),
                ("PATH".into(), s("/usr/bin:/bin")),
                ("XDG_DATA_DIRS".into(), s("/usr/share")),
            ]
        );
        // A useless APPDIR changes nothing.
        assert!(super::appimage_env_fixes("/", vars.clone()).is_empty());
        assert!(super::appimage_env_fixes("", vars).is_empty());
    }

    use super::*;

    fn meta(toml: &str) -> GameMeta {
        GameMeta::parse(toml).unwrap()
    }

    fn cfg() -> Config {
        Config {
            prefixes_dir: "/pfx".into(),
            umu_run: "umu-run".into(),
            ..Config::default()
        }
    }

    #[test]
    fn windows_build_runs_directly_on_windows() {
        let m = meta("[launch.windows]\nexe = \"bin/Game.exe\"\nargs = [\"-fullscreen\"]\n[launch.windows.env]\nA = \"1\"\n");
        let c =
            build_launch_command(&cfg(), "g", &m, Path::new("/lib/g"), Platform::Windows).unwrap();
        assert_eq!(c.mode, RunMode::Native(Platform::Windows));
        assert_eq!(c.args, vec!["-fullscreen"]);
        assert_eq!(c.env["A"], "1");
        assert!(c.program.ends_with("Game.exe"));
        assert_eq!(c.cwd, PathBuf::from("/lib/g/bin"));
    }

    #[test]
    fn linux_prefers_native_target() {
        let m = meta("[launch.windows]\nexe = \"g.exe\"\n[launch.linux]\nexe = \"run.sh\"\n");
        let c =
            build_launch_command(&cfg(), "g", &m, Path::new("/lib/g"), Platform::Linux).unwrap();
        assert_eq!(c.mode, RunMode::Native(Platform::Linux));
        assert_eq!(Path::new(&c.program), Path::new("/lib/g").join("run.sh"));
    }

    #[test]
    fn linux_windows_build_uses_umu_run() {
        let m = meta(
            r#"
steam_appid = 504230
[launch.windows]
exe = "Celeste.exe"
args = ["--x"]
working_dir = "."
[launch.windows.env]
TARGET = "t"
[compat]
store = "gog"
proton = "GE-Proton9-20"
[compat.env]
PROTON_NO_ESYNC = "1"
"#,
        );
        let c = build_launch_command(
            &cfg(),
            "celeste",
            &m,
            Path::new("/lib/celeste"),
            Platform::Linux,
        )
        .unwrap();
        assert_eq!(c.mode, RunMode::Proton);
        assert_eq!(c.program, "umu-run");
        assert_eq!(
            Path::new(&c.args[0]),
            Path::new("/lib/celeste").join("Celeste.exe")
        );
        assert_eq!(c.args[1..], ["--x"]);
        assert_eq!(
            Path::new(&c.env["WINEPREFIX"]),
            Path::new("/pfx").join("celeste")
        );
        assert_eq!(c.env["GAMEID"], "umu-504230");
        assert_eq!(c.env["PROTONPATH"], "GE-Proton9-20");
        assert_eq!(c.env["STORE"], "gog");
        assert_eq!(c.env["PROTON_NO_ESYNC"], "1");
        assert_eq!(c.env["TARGET"], "t");
        assert_eq!(
            c.cwd,
            PathBuf::from("/lib/celeste/Celeste.exe").parent().unwrap()
        );
        assert_eq!(
            c.argv(),
            [c.program.clone(), c.args[0].clone(), c.args[1].clone()]
        );
    }

    #[test]
    fn proton_default_chain() {
        let m = meta("[launch.windows]\nexe = \"a.exe\"\n");
        let mut c = cfg();
        let cmd = build_launch_command(&c, "g", &m, Path::new("/l/g"), Platform::Linux).unwrap();
        assert_eq!(cmd.env["PROTONPATH"], "GE-Proton");
        assert_eq!(cmd.env["GAMEID"], "umu-default");
        assert!(!cmd.env.contains_key("STORE"));
        c.default_proton = Some("Proton-9".into());
        let cmd = build_launch_command(&c, "g", &m, Path::new("/l/g"), Platform::Linux).unwrap();
        assert_eq!(cmd.env["PROTONPATH"], "Proton-9");
    }

    #[test]
    fn errors_without_target() {
        let m = meta("");
        assert!(matches!(
            build_launch_command(&cfg(), "g", &m, Path::new("/l"), Platform::Linux),
            Err(Error::NoLaunchTarget(_))
        ));
        let m = meta("[launch.windows]\nexe = \"a.exe\"\n");
        assert!(matches!(
            build_launch_command(&cfg(), "g", &m, Path::new("/l"), Platform::Macos),
            Err(Error::NoLaunchTarget(_))
        ));
        let m = meta("[launch.linux]\nexe = \"../evil\"\n");
        assert!(build_launch_command(&cfg(), "g", &m, Path::new("/l"), Platform::Linux).is_err());
    }

    #[test]
    fn proc_stat_parsing() {
        let s = "1234 (Game (x64).exe) S 1 1200 1200 0 -1 4194304";
        assert_eq!(parse_proc_stat(s), Some(("Game (x64).exe", 'S', 1200)));
        assert_eq!(parse_proc_stat("garbage"), None);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn waits_for_children_that_outlive_the_launcher() {
        // The "launcher" starts the "game" in the background and exits immediately.
        let cmd = LaunchCommand {
            mode: RunMode::Native(Platform::Linux),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "sleep 3 & exit 0".into()],
            env: BTreeMap::new(),
            cwd: std::env::temp_dir(),
        };
        let started = Instant::now();
        let (code, secs) = run(&cmd, || {}).await.unwrap();
        assert_eq!(code, Some(0));
        assert!(started.elapsed().as_secs_f32() >= 2.9, "returned too early");
        assert!(secs >= 2);
    }
}
