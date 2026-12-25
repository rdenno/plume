//! Devices and the install/uninstall commands queued for them.
//!
//! A device reports itself with a heartbeat and polls its commands; any token holder may queue
//! commands for a device that opted in (`accepts_commands`).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use plume_core::api::{
    CommandAction, CommandStatus, Device, DeviceCommand, DeviceCommandPatch, DevicePlatform,
    DeviceReport, InstalledGame, NewDeviceCommand, DEVICE_ONLINE_SECS,
};

use crate::db::{CommandRow, DeviceRow};
use crate::error::{AppError, AppResult};
use crate::{db, AppState};

const MAX_ID: usize = 128;
const MAX_NAME: usize = 256;
const MAX_INSTALLED: usize = 10_000;
const MAX_MESSAGE: usize = 2000;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn command(r: CommandRow) -> AppResult<DeviceCommand> {
    let corrupt = || AppError::Internal(anyhow::anyhow!("corrupt device command {}", r.id));
    Ok(DeviceCommand {
        id: r.id,
        action: CommandAction::parse(&r.action).ok_or_else(corrupt)?,
        status: CommandStatus::parse(&r.status).ok_or_else(corrupt)?,
        device_id: r.device_id,
        game_id: r.game_id,
        message: r.message,
        progress: r.progress,
        created_at: r.created_at,
        updated_at: r.updated_at,
    })
}

async fn device(state: &AppState, r: DeviceRow) -> AppResult<Device> {
    let commands = db::device_commands(state.db(), &r.id)
        .await?
        .into_iter()
        .map(command)
        .collect::<AppResult<Vec<_>>>()?;
    let installed: Vec<InstalledGame> = serde_json::from_str(&r.installed_json).unwrap_or_default();
    Ok(Device {
        platform: DevicePlatform::parse(&r.platform).ok_or_else(|| {
            AppError::Internal(anyhow::anyhow!("corrupt platform of device {}", r.id))
        })?,
        online: now() - r.last_seen_at <= DEVICE_ONLINE_SECS,
        id: r.id,
        name: r.name,
        accepts_commands: r.accepts_commands,
        installed,
        free_bytes: r.free_bytes.map(|v| v.max(0) as u64),
        last_seen_at: r.last_seen_at,
        commands,
    })
}

async fn require_device(state: &AppState, id: &str) -> AppResult<DeviceRow> {
    db::get_device(state.db(), id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("device {id} not found")))
}

async fn require_command(state: &AppState, device_id: &str, id: i64) -> AppResult<CommandRow> {
    db::get_command(state.db(), device_id, id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("command {id} not found")))
}

fn check_report(id: &str, report: &DeviceReport) -> AppResult<()> {
    let plain = |s: &str, max: usize| {
        !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
    };
    if !plain(id, MAX_ID) || id == "." || id == ".." || id.contains(['/', '\\']) {
        return Err(AppError::bad_request("invalid device id"));
    }
    if !plain(&report.name, MAX_NAME) {
        return Err(AppError::bad_request("invalid device name"));
    }
    if report.installed.len() > MAX_INSTALLED
        || report
            .installed
            .iter()
            .any(|g| !plain(&g.game_id, 255) || g.manifest_hash.len() > MAX_ID)
    {
        return Err(AppError::bad_request("invalid installed game list"));
    }
    Ok(())
}

pub async fn heartbeat(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(report): Json<DeviceReport>,
) -> AppResult<Json<Device>> {
    check_report(&id, &report)?;
    let _guard = state.device_lock().lock().await;
    let now = now();
    let row = DeviceRow {
        id: id.clone(),
        name: report.name.trim().to_string(),
        platform: report.platform.as_str().to_string(),
        accepts_commands: report.accepts_commands,
        installed_json: serde_json::to_string(&report.installed)
            .map_err(|e| AppError::Internal(e.into()))?,
        free_bytes: report.free_bytes.map(|v| v.min(i64::MAX as u64) as i64),
        last_seen_at: now,
    };
    db::upsert_device(state.db(), &row).await?;
    if !report.accepts_commands {
        // Nothing queued earlier may run if the owner opts in again later.
        let why = "the device turned remote management off";
        db::cancel_pending_commands(state.db(), &id, None, why, now).await?;
    }
    Ok(Json(device(&state, row).await?))
}

pub async fn list(State(state): State<AppState>) -> AppResult<Json<Vec<Device>>> {
    let mut out = Vec::new();
    for row in db::list_devices(state.db()).await? {
        out.push(device(&state, row).await?);
    }
    Ok(Json(out))
}

pub async fn forget(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    let _guard = state.device_lock().lock().await;
    if !db::delete_device(state.db(), &id).await? {
        return Err(AppError::not_found(format!("device {id} not found")));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn create_command(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(new): Json<NewDeviceCommand>,
) -> AppResult<(StatusCode, Json<DeviceCommand>)> {
    let _guard = state.device_lock().lock().await;
    let dev = require_device(&state, &id).await?;
    let game_id = new.game_id.as_str();
    // A game that left the library can still be uninstalled where it is installed.
    let known = db::game_exists(state.db(), game_id).await?
        || (new.action == CommandAction::Uninstall
            && serde_json::from_str::<Vec<InstalledGame>>(&dev.installed_json)
                .unwrap_or_default()
                .iter()
                .any(|g| g.game_id == game_id));
    if !known {
        return Err(AppError::not_found(format!("game {game_id} not found")));
    }
    if new.action == CommandAction::Install {
        if let Some(g) = db::get_game(state.db(), game_id)
            .await?
            .filter(|g| g.save_only)
        {
            return Err(super::games::save_only_refusal(&g.title));
        }
    }
    if !dev.accepts_commands {
        return Err(AppError::bad_request(format!(
            "device '{}' does not accept remote commands",
            dev.name
        )));
    }
    let now = now();
    // The newest request wins over a queued opposite one.
    let superseded = (new.action.opposite().as_str(), game_id);
    let why = "superseded by a newer command";
    db::cancel_pending_commands(state.db(), &id, Some(superseded), why, now).await?;
    if let Some(row) = db::open_command(state.db(), &id, new.action.as_str(), game_id).await? {
        return Ok((StatusCode::OK, Json(command(row)?)));
    }
    let cmd = db::insert_command(state.db(), &id, new.action.as_str(), game_id, now).await?;
    let row = require_command(&state, &id, cmd).await?;
    Ok((StatusCode::CREATED, Json(command(row)?)))
}

pub async fn update_command(
    State(state): State<AppState>,
    Path((id, cmd_id)): Path<(String, i64)>,
    Json(patch): Json<DeviceCommandPatch>,
) -> AppResult<Json<DeviceCommand>> {
    if patch.progress.is_some_and(|p| !(0.0..=1.0).contains(&p)) {
        return Err(AppError::bad_request("progress must be between 0 and 1"));
    }
    let _guard = state.device_lock().lock().await;
    let mut row = require_command(&state, &id, cmd_id).await?;
    let current = command(row.clone())?.status;
    if !current.can_become(patch.status) {
        return Err(AppError::InvalidState(format!(
            "command {cmd_id} is {} and cannot become {}",
            current.as_str(),
            patch.status.as_str()
        )));
    }
    let now = now();
    row.status = patch.status.as_str().to_string();
    if let Some(m) = patch.message {
        row.message = Some(m.chars().take(MAX_MESSAGE).collect());
    }
    if let Some(p) = patch.progress {
        row.progress = Some(p);
    }
    row.updated_at = now;
    db::update_command(state.db(), &row).await?;
    // Only the device reports status, so this also proves it is alive.
    db::touch_device(state.db(), &id, now).await?;
    Ok(Json(command(row)?))
}

pub async fn cancel_command(
    State(state): State<AppState>,
    Path((id, cmd_id)): Path<(String, i64)>,
) -> AppResult<StatusCode> {
    let _guard = state.device_lock().lock().await;
    let mut row = require_command(&state, &id, cmd_id).await?;
    match command(row.clone())?.status {
        CommandStatus::Cancelled => {}
        CommandStatus::Pending => {
            row.status = CommandStatus::Cancelled.as_str().to_string();
            row.message = Some("cancelled".to_string());
            row.updated_at = now();
            db::update_command(state.db(), &row).await?;
        }
        other => {
            return Err(AppError::InvalidState(format!(
                "command {cmd_id} is {}; only pending commands can be cancelled",
                other.as_str()
            )))
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Largest diagnostic log a device may send.
pub(crate) const MAX_LOG: usize = 4 * 1024 * 1024;
/// Logs kept per device; older ones are deleted.
const KEEP_LOGS: usize = 20;

#[derive(Debug, serde::Deserialize)]
pub struct LogQuery {
    /// What the log is about, e.g. a game id; becomes part of the file name.
    #[serde(default)]
    pub name: Option<String>,
}

/// `POST /devices/{id}/logs?name=…`: a device's diagnostic log (plain text), such as the
/// Android app's record of a Windows game that would not run. Stored under
/// `<data>/device-logs/<device>/` for whoever runs the server to read; the newest
/// [`KEEP_LOGS`] are kept. Returns the stored file name.
pub async fn upload_log(
    State(state): State<AppState>,
    Path(id): Path<String>,
    axum::extract::Query(q): axum::extract::Query<LogQuery>,
    body: bytes::Bytes,
) -> AppResult<(StatusCode, Json<serde_json::Value>)> {
    let safe = |s: &str| {
        !s.is_empty()
            && s.len() <= MAX_ID
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
            && s != "."
            && s != ".."
    };
    if !safe(&id) {
        return Err(AppError::bad_request("invalid device id"));
    }
    if db::get_device(state.db(), &id).await?.is_none() {
        return Err(AppError::not_found(format!("device {id} not found")));
    }
    if body.len() > MAX_LOG {
        return Err(AppError::bad_request(format!(
            "a log may be at most {MAX_LOG} bytes"
        )));
    }
    let label: String = q
        .name
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let file = if label.is_empty() {
        format!("{stamp}.log")
    } else {
        format!("{stamp}-{label}.log")
    };
    let dir = state.blob_path("device-logs").join(&id);
    let path = dir.join(&file);
    let text = String::from_utf8_lossy(&body).into_owned();
    let keep_dir = dir.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        std::fs::write(&path, text)?;
        // Oldest first by name (names start with a UTC timestamp).
        let mut logs: Vec<_> = std::fs::read_dir(&keep_dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "log"))
            .collect();
        logs.sort();
        let extra = logs.len().saturating_sub(KEEP_LOGS);
        for old in &logs[..extra] {
            let _ = std::fs::remove_file(old);
        }
        Ok(())
    })
    .await
    .map_err(|e| AppError::Internal(e.into()))?
    .map_err(|e| AppError::Internal(e.into()))?;
    tracing::info!("device {id} sent log {file}");
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "name": file })),
    ))
}
