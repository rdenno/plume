//! The on-device self test: runs the downloaded runtime one stage at a time and writes down
//! what happened, so a failure on a phone can be diagnosed from the shared log.
//!
//! It covers running programs only. Nothing is drawn or played, so passing does not mean that
//! games work.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::{at, create_prefix, remove_tree, wine_env, WindowsSupport, FEXCORE, PROTON};
use crate::error::{Error, Result};

/// Windows programs that do a little arithmetic and print the result (see `probe/probe.c`).
const PROBE_X64: &[u8] = include_bytes!("../../probe/probe-x86_64.exe");
const PROBE_X86: &[u8] = include_bytes!("../../probe/probe-x86.exe");
/// What both probes print after their name when the arithmetic came out right.
pub const PROBE_RESULT: &str = "int=6fbe40e5 float=0019197c";

/// Free space a test prefix takes.
const PREFIX_SPACE: u64 = 1_100_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StageState {
    Running,
    Passed,
    /// Works, but only with a setting a game should not need.
    Warning,
    Failed,
    /// An earlier stage it depends on failed.
    Skipped,
}

#[derive(Debug, Clone, Serialize)]
pub struct Stage {
    pub id: &'static str,
    pub title: &'static str,
    pub state: StageState,
    pub seconds: f32,
    pub detail: String,
    pub command: Option<String>,
    #[serde(skip)]
    pub output: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    /// Every stage passed, possibly with warnings.
    pub passed: bool,
    pub stages: Vec<Stage>,
    pub text: String,
}

/// Limits and requirements, which tests relax.
#[derive(Debug, Clone)]
pub(super) struct Options {
    pub require_arm64: bool,
    pub prefix_space: u64,
    pub quick: Duration,
    pub command: Duration,
    pub boot: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            require_arm64: true,
            prefix_space: PREFIX_SPACE,
            quick: Duration::from_secs(60),
            command: Duration::from_secs(180),
            boot: Duration::from_secs(600),
        }
    }
}

/// Runs the self test. Blocks for as long as it takes (minutes on a first run); call it from a
/// blocking thread. `about` is written at the top of the report; `on_stage` hears about each
/// stage as it starts and ends. The report is saved after every stage, so it survives Android
/// killing the app halfway.
pub fn run_self_test(
    support: &WindowsSupport,
    about: &[(String, String)],
    cancel: &AtomicBool,
    on_stage: &dyn Fn(&Stage),
) -> Result<Report> {
    run_with(support, about, cancel, on_stage, Options::default())
}

pub(super) fn run_with(
    support: &WindowsSupport,
    about: &[(String, String)],
    cancel: &AtomicBool,
    on_stage: &dyn Fn(&Stage),
    options: Options,
) -> Result<Report> {
    let dir = support.root().join("selftest");
    let test = SelfTest {
        proton: support.component_dir(PROTON),
        fexcore: support.component_dir(FEXCORE),
        prefix: dir.join("prefix"),
        scratch: dir.join("tmp"),
        dir,
        options,
        cancel,
    };
    // Nothing of an earlier, interrupted run may still be running in the old prefix.
    kill_leftovers(&test.prefix);
    remove_tree(&test.dir)?;
    fs::create_dir_all(&test.scratch).map_err(at(&test.scratch))?;

    let mut log = Log {
        path: support.report_path(),
        header: header(support, about),
        stages: Vec::new(),
        on_stage,
    };
    log.save()?;

    let device = log.stage("device", "Check this device", true, || test.device())?;
    let components = log.stage("components", "Check the downloaded files", true, || {
        test.components(support)
    })?;
    let ready = device && components;
    let exec = log.stage("exec", "Run a downloaded program", ready, || test.version())?;
    let prefix = log.stage("prefix", "Create a test Windows folder", ready, || {
        test.prefix()
    })?;
    let server = log.stage(
        "wineserver",
        "Start the Wine server",
        exec && prefix,
        || test.start_server(),
    )?;
    log.stage("wineboot", "Set up Windows", server, || test.boot())?;
    log.stage("cmd", "Run a Windows command (cmd /c ver)", server, || {
        test.cmd()
    })?;
    log.stage("x64", "Run 64-bit x86 code through FEXCore", server, || {
        test.probe("x86_64", "libarm64ecfex.dll")
    })?;
    log.stage("x86", "Run 32-bit x86 code through FEXCore", server, || {
        test.probe("x86", "libwow64fex.dll")
    })?;
    log.stage("stop", "Stop Wine", server, || test.stop_server())?;

    // The test prefix is large and has served its purpose.
    let left = kill_leftovers(&test.prefix);
    let _ = remove_tree(&test.dir);
    if left > 0 {
        log.header
            .push_str(&format!("Processes that had to be killed: {left}\n"));
    }
    if log.stages.iter().any(|s| s.state == StageState::Failed) {
        if let Some(lines) = system_log() {
            log.header.push_str("\nAndroid log (filtered):\n");
            log.header.push_str(&lines);
        }
    }
    log.save()?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::WindowsSupport("The self test was cancelled.".into()));
    }
    Ok(Report {
        passed: log
            .stages
            .iter()
            .all(|s| matches!(s.state, StageState::Passed | StageState::Warning)),
        text: log.text(),
        stages: log.stages,
    })
}

/// How a stage ended.
struct Outcome {
    state: StageState,
    detail: String,
    command: Option<String>,
    output: String,
}

impl Outcome {
    fn passed(detail: impl Into<String>) -> Self {
        Self::of(StageState::Passed, detail)
    }

    fn failed(detail: impl Into<String>) -> Self {
        Self::of(StageState::Failed, detail)
    }

    fn of(state: StageState, detail: impl Into<String>) -> Self {
        Self {
            state,
            detail: detail.into(),
            command: None,
            output: String::new(),
        }
    }

    fn with_run(mut self, run: &Ran) -> Self {
        self.command = Some(run.command.clone());
        self.output = excerpt(&run.output);
        self
    }
}

struct Log<'a> {
    path: PathBuf,
    header: String,
    stages: Vec<Stage>,
    on_stage: &'a dyn Fn(&Stage),
}

impl Log<'_> {
    fn text(&self) -> String {
        let mut text = self.header.clone();
        text.push_str("\nSummary\n");
        for stage in &self.stages {
            text.push_str(&format!(
                "  {:8} {:11} {}\n",
                format!("{:?}", stage.state).to_uppercase(),
                stage.id,
                stage.detail.lines().next().unwrap_or("")
            ));
        }
        for stage in &self.stages {
            text.push_str(&format!(
                "\n=== {} ({}) {:?}, {:.1} s\n{}\n",
                stage.title, stage.id, stage.state, stage.seconds, stage.detail
            ));
            if let Some(command) = &stage.command {
                text.push_str(&format!("$ {command}\n"));
            }
            if !stage.output.is_empty() {
                text.push_str(&stage.output);
                text.push('\n');
            }
        }
        text
    }

    fn save(&self) -> Result<()> {
        fs::write(&self.path, self.text()).map_err(at(&self.path))
    }

    /// Runs one stage (or marks it skipped) and returns whether later stages can build on it.
    fn stage(
        &mut self,
        id: &'static str,
        title: &'static str,
        ready: bool,
        work: impl FnOnce() -> Result<Outcome>,
    ) -> Result<bool> {
        let mut stage = Stage {
            id,
            title,
            state: StageState::Running,
            seconds: 0.0,
            detail: String::new(),
            command: None,
            output: String::new(),
        };
        (self.on_stage)(&stage);
        self.stages.push(stage.clone());
        self.save()?;
        let started = Instant::now();
        let outcome = if ready {
            work().unwrap_or_else(|e| Outcome::failed(e.to_string()))
        } else {
            Outcome::of(StageState::Skipped, "Needs an earlier stage that failed.")
        };
        stage.seconds = started.elapsed().as_secs_f32();
        stage.state = outcome.state;
        stage.detail = outcome.detail;
        stage.command = outcome.command;
        stage.output = outcome.output;
        (self.on_stage)(&stage);
        let usable = matches!(stage.state, StageState::Passed | StageState::Warning);
        if let Some(last) = self.stages.last_mut() {
            *last = stage;
        }
        self.save()?;
        Ok(usable)
    }
}

/// One program run.
struct Ran {
    command: String,
    status: Option<ExitStatus>,
    timed_out: bool,
    spawn_error: Option<io::Error>,
    output: String,
}

impl Ran {
    fn succeeded(&self) -> bool {
        !self.timed_out && self.status.is_some_and(|s| s.success())
    }

    /// Why it did not succeed, in words.
    fn failure(&self) -> String {
        if let Some(e) = &self.spawn_error {
            return if e.kind() == io::ErrorKind::PermissionDenied {
                format!(
                    "Android did not allow the downloaded program to start ({e}). This is the \
                     W^X restriction for apps that target API 29 or higher."
                )
            } else {
                format!("Could not start the program: {e}")
            };
        }
        if self.timed_out {
            return "Did not finish in time and was stopped.".into();
        }
        let Some(status) = self.status else {
            return "Was cancelled.".into();
        };
        #[cfg(unix)]
        if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
            let hint = match signal {
                6 => " (the program aborted)",
                9 => " (killed, which Android does to save memory or limit background work)",
                11 => " (crashed)",
                31 => " (Android blocked a system call)",
                _ => "",
            };
            return format!("Stopped by signal {signal}{hint}.");
        }
        match status.code() {
            Some(0) => "Finished, but did not print what was expected.".into(),
            Some(code) => format!("Exited with code {code}."),
            None => "Ended abnormally.".into(),
        }
    }
}

struct SelfTest<'a> {
    proton: PathBuf,
    fexcore: PathBuf,
    dir: PathBuf,
    prefix: PathBuf,
    scratch: PathBuf,
    options: Options,
    cancel: &'a AtomicBool,
}

impl SelfTest<'_> {
    fn run(
        &self,
        program: &str,
        args: &[&str],
        env: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<Ran> {
        let path = self.proton.join("bin").join(program);
        let shown: Vec<String> = env
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .chain([program.to_string()])
            .chain(args.iter().map(|a| a.to_string()))
            .collect();
        // Output goes to a file, not a pipe: Wine leaves services running that keep it open.
        let log = self.dir.join("output.log");
        let out = File::create(&log).map_err(at(&log))?;
        let err = out.try_clone().map_err(at(&log))?;
        let mut command = Command::new(&path);
        command
            .args(args)
            .current_dir(&self.scratch)
            .env_remove("LD_PRELOAD")
            .envs(wine_env(&self.proton, &self.prefix, &self.scratch))
            .env("WINEDEBUG", "err+all")
            .envs(env.iter().map(|(k, v)| (OsString::from(k), v)))
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);

        let mut ran = Ran {
            command: shown.join(" "),
            status: None,
            timed_out: false,
            spawn_error: None,
            output: String::new(),
        };
        match command.spawn() {
            Err(e) => ran.spawn_error = Some(e),
            Ok(mut child) => {
                let started = Instant::now();
                loop {
                    if let Some(status) = child.try_wait().map_err(at(&path))? {
                        ran.status = Some(status);
                        break;
                    }
                    ran.timed_out = started.elapsed() > timeout;
                    if ran.timed_out || self.cancel.load(Ordering::Relaxed) {
                        kill_group(child.id());
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        let bytes = fs::read(&log).unwrap_or_default();
        ran.output = String::from_utf8_lossy(&bytes).into_owned();
        Ok(ran)
    }

    fn device(&self) -> Result<Outcome> {
        let arch = std::env::consts::ARCH;
        if self.options.require_arm64 && arch != "aarch64" {
            return Ok(Outcome::failed(format!(
                "This build of Plume is for {arch}; Windows support needs the ARM64 build."
            )));
        }
        Ok(Outcome::passed(format!("{arch} device")))
    }

    fn components(&self, support: &WindowsSupport) -> Result<Outcome> {
        let status = support.status();
        let list = status
            .components
            .iter()
            .map(|c| {
                format!(
                    "{} {}: {:?}",
                    c.id,
                    c.installed_version.as_deref().unwrap_or("-"),
                    c.state
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        Ok(if status.installed {
            Outcome::passed(list)
        } else {
            Outcome::failed(format!("Install Windows support first. {list}"))
        })
    }

    fn version(&self) -> Result<Outcome> {
        let run = self.run("wine", &["--version"], &[], self.options.quick)?;
        let line = run.output.lines().find(|l| l.starts_with("wine-"));
        Ok(match line {
            Some(version) if run.succeeded() => Outcome::passed(version),
            _ => Outcome::failed(run.failure()),
        }
        .with_run(&run))
    }

    fn prefix(&self) -> Result<Outcome> {
        if let Ok(free) = fs4::available_space(&self.dir) {
            if free < self.options.prefix_space {
                return Ok(Outcome::failed(format!(
                    "Needs {} MB of free space; {} MB are free.",
                    self.options.prefix_space / 1_000_000,
                    free / 1_000_000
                )));
            }
        }
        create_prefix(&self.proton, &self.fexcore, &self.prefix, self.cancel)?;
        for (arch, probe) in [("x86_64", PROBE_X64), ("x86", PROBE_X86)] {
            let path = self.prefix.join(format!("drive_c/plume-probe-{arch}.exe"));
            fs::write(&path, probe).map_err(at(&path))?;
        }
        Ok(Outcome::passed("Created from Proton's template."))
    }

    fn start_server(&self) -> Result<Outcome> {
        // Persistent for long enough to outlast the stages that use it.
        let run = self.run("wineserver", &["-p900"], &[], self.options.quick)?;
        Ok(if run.succeeded() {
            Outcome::passed("Running.")
        } else {
            Outcome::failed(run.failure())
        }
        .with_run(&run))
    }

    fn boot(&self) -> Result<Outcome> {
        let run = self.run("wine", &["wineboot", "-u"], &[], self.options.boot)?;
        Ok(if run.succeeded() {
            Outcome::passed("Done. Errors about windows and graphics are expected here.")
        } else {
            Outcome::failed(run.failure())
        }
        .with_run(&run))
    }

    fn cmd(&self) -> Result<Outcome> {
        let run = self.run("wine", &["cmd", "/c", "ver"], &[], self.options.command)?;
        let line = run.output.lines().find(|l| l.contains("Microsoft Windows"));
        Ok(match line {
            Some(version) if run.succeeded() => Outcome::passed(version.trim()),
            _ => Outcome::failed(run.failure()),
        }
        .with_run(&run))
    }

    fn probe(&self, arch: &str, emulator: &str) -> Result<Outcome> {
        let program = format!("C:\\plume-probe-{arch}.exe");
        let expected = format!("plume-probe {arch} {PROBE_RESULT}");
        let debug = ("WINEDEBUG", "err+all,+loaddll");
        let right = |run: &Ran| run.succeeded() && run.output.contains(&expected);
        let run = self.run("wine", &[&program], &[debug], self.options.command)?;
        if right(&run) {
            return Ok(if run.output.contains(emulator) {
                Outcome::passed(format!("Correct result, with {emulator} loaded."))
            } else {
                Outcome::of(
                    StageState::Warning,
                    format!("Correct result, but {emulator} was not seen being loaded."),
                )
            }
            .with_run(&run));
        }
        // FEX imitates x86 memory ordering by default. Knowing whether the code runs without
        // that separates a broken emulator from a problem with the ordering instructions.
        let without = ("FEX_TSOENABLED", "0");
        let retry = self.run("wine", &[&program], &[debug, without], self.options.command)?;
        Ok(if right(&retry) {
            Outcome::of(
                StageState::Warning,
                format!(
                    "Failed with FEXCore's default settings ({}) and gave the correct result \
                     only with FEX_TSOENABLED=0. Games with several threads may misbehave that \
                     way.",
                    run.failure()
                ),
            )
            .with_run(&run)
        } else {
            let loaded = if run.output.contains(emulator) {
                "was loaded"
            } else {
                "was not seen being loaded"
            };
            Outcome::failed(format!("{} {emulator} {loaded}.", run.failure())).with_run(&run)
        })
    }

    fn stop_server(&self) -> Result<Outcome> {
        let run = self.run("wineserver", &["-k"], &[], self.options.quick)?;
        Ok(if run.succeeded() {
            Outcome::passed("Stopped.")
        } else {
            Outcome::failed(run.failure())
        }
        .with_run(&run))
    }
}

#[cfg(unix)]
fn kill_group(pid: u32) {
    // SAFETY: kill has no memory effects; a negative pid addresses the child's process group.
    unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
}

#[cfg(not(unix))]
fn kill_group(_pid: u32) {}

/// Kills processes that still use `prefix` (Wine services detach from their parent). Only our
/// own processes can be read, and only those carry this `WINEPREFIX`.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn kill_leftovers(prefix: &Path) -> usize {
    use std::os::unix::ffi::OsStrExt;
    let mut wanted = b"WINEPREFIX=".to_vec();
    wanted.extend_from_slice(prefix.as_os_str().as_bytes());
    let Ok(processes) = fs::read_dir("/proc") else {
        return 0;
    };
    let mut killed = 0;
    for process in processes.flatten() {
        let name = process.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<libc::pid_t>().ok()) else {
            continue;
        };
        if pid as u32 == std::process::id() {
            continue;
        }
        let Ok(environment) = fs::read(process.path().join("environ")) else {
            continue;
        };
        if environment.split(|b| *b == 0).any(|v| v == wanted) {
            // SAFETY: kill has no memory effects.
            if unsafe { libc::kill(pid, libc::SIGKILL) } == 0 {
                killed += 1;
            }
        }
    }
    killed
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn kill_leftovers(_prefix: &Path) -> usize {
    0
}

/// The start and end of a program's output, which is where the reasons are.
fn excerpt(output: &str) -> String {
    const HEAD: usize = 60;
    const TAIL: usize = 120;
    const WIDTH: usize = 300;
    let lines: Vec<String> = output
        .lines()
        .map(|l| l.chars().take(WIDTH).collect())
        .collect();
    if lines.len() <= HEAD + TAIL {
        return lines.join("\n");
    }
    format!(
        "{}\n[... {} lines left out ...]\n{}",
        lines[..HEAD].join("\n"),
        lines.len() - HEAD - TAIL,
        lines[lines.len() - TAIL..].join("\n")
    )
}

fn output_of(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// What is known about the device, for the top of the report.
fn header(support: &WindowsSupport, about: &[(String, String)]) -> String {
    let mut text = String::from("Plume Windows support self test\n");
    text.push_str(
        "This checks that Windows programs run. It does not test graphics, sound or \
                   input, which are not built yet.\n\n",
    );
    let mut line = |name: &str, value: String| text.push_str(&format!("{name}: {value}\n"));
    line(
        "Date",
        chrono::Utc::now().format("%Y-%m-%d %H:%M UTC").to_string(),
    );
    for (name, value) in about {
        line(name, value.clone());
    }
    line("Architecture", std::env::consts::ARCH.into());
    let read = |path: &str| fs::read_to_string(path).unwrap_or_default();
    line(
        "Kernel",
        read("/proc/sys/kernel/osrelease").trim().to_string(),
    );
    #[cfg(unix)]
    {
        // SAFETY: sysconf only reads system configuration.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        line("Page size", page.to_string());
    }
    let memory = read("/proc/meminfo");
    if let Some(total) = memory.lines().find(|l| l.starts_with("MemTotal")) {
        line(
            "Memory",
            total.trim_start_matches("MemTotal:").trim().into(),
        );
    }
    let cpu = read("/proc/cpuinfo");
    if let Some(features) = cpu.lines().find(|l| l.starts_with("Features")) {
        line(
            "CPU features",
            features.split_once(':').map_or("", |f| f.1).trim().into(),
        );
    }
    let context = read("/proc/self/attr/current");
    line(
        "Security context",
        context.trim_end_matches(['\0', '\n']).to_string(),
    );
    if Path::new("/system/bin/getprop").exists() {
        for (name, property) in [
            ("Android", "ro.build.version.release"),
            ("API level", "ro.build.version.sdk"),
            ("Model", "ro.product.model"),
            ("SoC", "ro.soc.model"),
            ("Vulkan driver", "ro.hardware.vulkan"),
            ("Build", "ro.build.id"),
        ] {
            if let Some(value) = output_of("/system/bin/getprop", &[property]) {
                line(name, value);
            }
        }
    }
    let status = support.status();
    if let Some(free) = status.free_bytes {
        line("Free space", format!("{} MB", free / 1_000_000));
    }
    for c in &status.components {
        line(c.id, format!("{} (sha256 {})", c.version, c.sha256));
    }
    text
}

/// This app's own recent Android log lines that could explain a failed run.
fn system_log() -> Option<String> {
    if !Path::new("/system/bin/logcat").exists() {
        return None;
    }
    let all = output_of("/system/bin/logcat", &["-d", "-t", "1000"])?;
    let lines: Vec<&str> = all
        .lines()
        .filter(|l| {
            [
                "linker",
                "avc:",
                "libc ",
                "DEBUG ",
                "wine",
                "seccomp",
                "ActivityManager",
            ]
            .iter()
            .any(|mark| l.contains(mark))
        })
        .collect();
    let start = lines.len().saturating_sub(80);
    (!lines.is_empty()).then(|| lines[start..].join("\n") + "\n")
}
