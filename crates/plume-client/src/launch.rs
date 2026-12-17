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
pub(crate) async fn run(
    cmd: &LaunchCommand,
    on_spawn: impl FnOnce(),
) -> Result<(Option<i32>, u64)> {
    let mut c = tokio::process::Command::new(&cmd.program);
    c.args(&cmd.args).envs(&cmd.env).current_dir(&cmd.cwd);
    let started = Instant::now();
    let mut child = c
        .spawn()
        .map_err(|e| Error::LaunchFailed(format!("{}: {e}", cmd.program)))?;
    on_spawn();
    let status = child
        .wait()
        .await
        .map_err(|e| Error::LaunchFailed(format!("waiting for {}: {e}", cmd.program)))?;
    Ok((status.code(), started.elapsed().as_secs()))
}

#[cfg(test)]
mod tests {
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
        assert_eq!(c.program, "/lib/g/run.sh");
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
        assert_eq!(c.args, vec!["/lib/celeste/Celeste.exe", "--x"]);
        assert_eq!(c.env["WINEPREFIX"], "/pfx/celeste");
        assert_eq!(c.env["GAMEID"], "umu-504230");
        assert_eq!(c.env["PROTONPATH"], "GE-Proton9-20");
        assert_eq!(c.env["STORE"], "gog");
        assert_eq!(c.env["PROTON_NO_ESYNC"], "1");
        assert_eq!(c.env["TARGET"], "t");
        assert_eq!(
            c.cwd,
            PathBuf::from("/lib/celeste/Celeste.exe").parent().unwrap()
        );
        assert_eq!(c.argv(), vec!["umu-run", "/lib/celeste/Celeste.exe", "--x"]);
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
}
