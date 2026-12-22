//! Windows support on Android: install, remove, self test and share the log. The work itself
//! is `plume_client::winsupport`; this keeps one job at a time and tells the UI about it.
//!
//! The job's progress is held here so that the UI can leave the page and come back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use plume_client::winsupport::{run_self_test, Progress, Report, Stage, Status, WindowsSupport};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::android;

#[derive(Default)]
pub struct Jobs(Arc<Mutex<Option<Job>>>);

struct Job {
    kind: JobKind,
    cancel: Arc<AtomicBool>,
    progress: Option<Progress>,
    stages: Vec<Stage>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Install,
    Test,
    Remove,
}

#[derive(Serialize)]
pub struct WindowsStatus {
    #[serde(flatten)]
    status: Status,
    job: Option<JobKind>,
    progress: Option<Progress>,
    stages: Vec<Stage>,
    /// The last self test's log.
    report: Option<String>,
}

type Slot = Arc<Mutex<Option<Job>>>;

fn lock(slot: &Slot) -> MutexGuard<'_, Option<Job>> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The running job; frees the slot when dropped, however the job ended.
struct Running {
    slot: Slot,
    cancel: Arc<AtomicBool>,
}

impl Running {
    fn start(jobs: &Jobs, kind: JobKind) -> Result<Self, String> {
        let mut slot = lock(&jobs.0);
        if slot.is_some() {
            return Err("Windows support is busy; wait for it to finish or cancel it.".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *slot = Some(Job {
            kind,
            cancel: cancel.clone(),
            progress: None,
            stages: Vec::new(),
        });
        Ok(Self {
            slot: jobs.0.clone(),
            cancel,
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        *lock(&self.slot) = None;
    }
}

/// The app's private storage, where downloaded programs can be run. Deliberately not the
/// configurable data directory: shared storage cannot execute anything.
fn support(app: &AppHandle) -> Result<WindowsSupport, String> {
    if !cfg!(target_os = "android") {
        return Err("Windows support is only part of the Android app.".into());
    }
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    Ok(WindowsSupport::new(&dir.join("plume")))
}

#[tauri::command]
pub async fn windows_status(
    app: AppHandle,
    jobs: State<'_, Jobs>,
) -> Result<WindowsStatus, String> {
    let support = support(&app)?;
    let status = support.status();
    let report = std::fs::read_to_string(support.report_path()).ok();
    let slot = lock(&jobs.0);
    let job = slot.as_ref();
    Ok(WindowsStatus {
        status,
        job: job.map(|j| j.kind),
        progress: job.and_then(|j| j.progress.clone()),
        stages: job.map(|j| j.stages.clone()).unwrap_or_default(),
        report,
    })
}

/// Keeps the screen on while a job runs: Android suspends an app soon after it turns off.
async fn keep_awake(app: &AppHandle, on: bool) {
    let _ = android::keep_screen_on(app, on).await;
}

#[tauri::command]
pub async fn windows_install(app: AppHandle, jobs: State<'_, Jobs>) -> Result<(), String> {
    let support = support(&app)?;
    let running = Running::start(&jobs, JobKind::Install)?;
    let slot = running.slot.clone();
    let events = app.clone();
    // One event per percent is plenty for a progress bar.
    let last = Mutex::new(None);
    let progress = move |p: Progress| {
        let step = (p.component, p.phase, p.done * 100 / p.total.max(1));
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if *last != Some(step) {
            *last = Some(step);
            if let Some(job) = lock(&slot).as_mut() {
                job.progress = Some(p.clone());
            }
            let _ = events.emit("windows-progress", p);
        }
    };
    keep_awake(&app, true).await;
    let result = support
        .install(running.cancel.clone(), Arc::new(progress))
        .await;
    keep_awake(&app, false).await;
    result.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn windows_test(app: AppHandle, jobs: State<'_, Jobs>) -> Result<Report, String> {
    let support = support(&app)?;
    let running = Running::start(&jobs, JobKind::Test)?;
    let mut about = vec![("Plume".to_string(), app.package_info().version.to_string())];
    if let Ok(info) = android::device_info(&app).await {
        about.push(("Device".into(), info.device_name));
        about.push(("App targets API".into(), info.target_sdk.to_string()));
        about.push((
            "Vulkan".into(),
            info.vulkan.unwrap_or_else(|| "not reported".into()),
        ));
    }
    keep_awake(&app, true).await;
    let events = app.clone();
    let result = tokio::task::spawn_blocking(move || {
        let slot = running.slot.clone();
        run_self_test(&support, &about, &running.cancel, &|stage: &Stage| {
            if let Some(job) = lock(&slot).as_mut() {
                match job.stages.iter_mut().find(|s| s.id == stage.id) {
                    Some(known) => *known = stage.clone(),
                    None => job.stages.push(stage.clone()),
                }
            }
            let _ = events.emit("windows-stage", stage);
        })
    })
    .await;
    keep_awake(&app, false).await;
    result
        .map_err(|e| format!("The self test stopped: {e}"))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn windows_cancel(jobs: State<'_, Jobs>) -> Result<(), String> {
    if let Some(job) = lock(&jobs.0).as_ref() {
        job.cancel.store(true, Ordering::Relaxed);
    }
    Ok(())
}

#[tauri::command]
pub async fn windows_remove(app: AppHandle, jobs: State<'_, Jobs>) -> Result<(), String> {
    let support = support(&app)?;
    let running = Running::start(&jobs, JobKind::Remove)?;
    tokio::task::spawn_blocking(move || {
        let _running = running;
        support.remove()
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/// Opens Android's share sheet with the self test log.
#[tauri::command]
pub async fn windows_share_log(app: AppHandle) -> Result<(), String> {
    let report = support(&app)?.report_path();
    if !report.is_file() {
        return Err("Run the self test first; there is no log yet.".into());
    }
    android::share_log(&app, &report).await
}
