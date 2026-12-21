//! `/api/v1/devices`: heartbeats, queued commands and their state machine.

mod common;

use common::{write_game, TestServer};
use plume_core::api::{
    ApiError, CommandAction, CommandStatus, Device, DeviceCommand, DevicePlatform,
};
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

async fn start() -> TestServer {
    TestServer::start_prepared(
        |lib| {
            write_game(lib, "alpha", &[("a.bin", b"a")], None);
            write_game(lib, "beta", &[("b.bin", b"b")], None);
        },
        |_| {},
    )
    .await
}

async fn send(
    s: &TestServer,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> reqwest::Response {
    let mut req = s.client.request(method, s.url(path));
    if let Some(b) = body {
        req = req.json(&b);
    }
    req.send().await.unwrap()
}

async fn heartbeat(s: &TestServer, id: &str, accepts: bool, installed: &[&str]) -> Device {
    let installed: Vec<Value> = installed
        .iter()
        .map(|g| json!({"game_id": g, "manifest_hash": "h", "size_bytes": 7}))
        .collect();
    let body = json!({"name": format!("Name {id}"), "platform": "android",
        "accepts_commands": accepts, "installed": installed, "free_bytes": 1000});
    let r = send(s, Method::PUT, &format!("/devices/{id}"), Some(body)).await;
    assert_eq!(r.status(), StatusCode::OK);
    r.json().await.unwrap()
}

async fn queue(s: &TestServer, dev: &str, action: &str, game: &str) -> reqwest::Response {
    let body = json!({"action": action, "game_id": game});
    send(
        s,
        Method::POST,
        &format!("/devices/{dev}/commands"),
        Some(body),
    )
    .await
}

async fn patch(s: &TestServer, dev: &str, id: i64, body: Value) -> reqwest::Response {
    let path = format!("/devices/{dev}/commands/{id}");
    send(s, Method::PATCH, &path, Some(body)).await
}

async fn devices(s: &TestServer) -> Vec<Device> {
    s.get("/devices")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn error_code(r: reqwest::Response) -> (StatusCode, String) {
    (r.status(), r.json::<ApiError>().await.unwrap().code)
}

#[tokio::test(flavor = "multi_thread")]
async fn heartbeat_list_and_forget() {
    let s = start().await;
    assert!(devices(&s).await.is_empty());

    let d = heartbeat(&s, "phone", true, &["alpha"]).await;
    assert_eq!(d.id, "phone");
    assert_eq!(d.platform, DevicePlatform::Android);
    assert!(d.online && d.accepts_commands && d.commands.is_empty());
    assert_eq!(d.installed[0].game_id, "alpha");
    assert_eq!(d.free_bytes, Some(1000));

    // A later heartbeat replaces the report.
    heartbeat(&s, "phone", false, &[]).await;
    let list = devices(&s).await;
    assert_eq!(list.len(), 1);
    assert!(!list[0].accepts_commands && list[0].installed.is_empty());

    sqlx::query("UPDATE devices SET last_seen_at = last_seen_at - 200")
        .execute(s.state.db())
        .await
        .unwrap();
    assert!(!devices(&s).await[0].online);

    let r = send(&s, Method::DELETE, "/devices/phone", None).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(devices(&s).await.is_empty());
    let r = send(&s, Method::DELETE, "/devices/phone", None).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let bad = json!({"name": "  ", "platform": "linux", "accepts_commands": false});
    let r = send(&s, Method::PUT, "/devices/x", Some(bad)).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn queueing_rejects_dedupes_and_supersedes() {
    let s = start().await;
    heartbeat(&s, "pc", true, &["gone"]).await;
    heartbeat(&s, "closed", false, &[]).await;

    let r = queue(&s, "nobody", "install", "alpha").await;
    assert_eq!(
        error_code(r).await,
        (StatusCode::NOT_FOUND, "not_found".into())
    );
    let r = queue(&s, "pc", "install", "nothing").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = queue(&s, "closed", "install", "alpha").await;
    assert_eq!(
        error_code(r).await,
        (StatusCode::BAD_REQUEST, "bad_request".into())
    );
    // A game that left the library can be uninstalled where it is, not installed.
    assert_eq!(
        queue(&s, "pc", "install", "gone").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        queue(&s, "pc", "uninstall", "gone").await.status(),
        StatusCode::CREATED
    );

    let r = queue(&s, "pc", "install", "alpha").await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let first: DeviceCommand = r.json().await.unwrap();
    assert_eq!(first.status, CommandStatus::Pending);
    assert_eq!(first.action, CommandAction::Install);
    assert!(first.message.is_none() && first.progress.is_none());

    let r = queue(&s, "pc", "install", "alpha").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.json::<DeviceCommand>().await.unwrap().id, first.id);

    // The opposite request replaces the queued one.
    assert_eq!(
        queue(&s, "pc", "uninstall", "alpha").await.status(),
        StatusCode::CREATED
    );
    let d = devices(&s)
        .await
        .into_iter()
        .find(|d| d.id == "pc")
        .unwrap();
    let old = d.commands.iter().find(|c| c.id == first.id).unwrap();
    assert_eq!(old.status, CommandStatus::Cancelled);

    // Opting out cancels what is queued.
    let d = heartbeat(&s, "pc", false, &[]).await;
    assert!(d
        .commands
        .iter()
        .all(|c| c.status == CommandStatus::Cancelled));
}

#[tokio::test(flavor = "multi_thread")]
async fn command_state_machine_and_cancel() {
    let s = start().await;
    heartbeat(&s, "pc", true, &[]).await;
    let a: DeviceCommand = queue(&s, "pc", "install", "alpha")
        .await
        .json()
        .await
        .unwrap();
    let b: DeviceCommand = queue(&s, "pc", "install", "beta")
        .await
        .json()
        .await
        .unwrap();
    let invalid = (StatusCode::CONFLICT, "invalid_state".to_string());

    // pending -> done skips the claim.
    let r = patch(&s, "pc", a.id, json!({"status": "done"})).await;
    assert_eq!(error_code(r).await, invalid);
    let r = patch(
        &s,
        "pc",
        a.id,
        json!({"status": "running", "progress": 2.0}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = patch(&s, "pc", a.id, json!({"status": "running"})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let c: DeviceCommand = patch(
        &s,
        "pc",
        a.id,
        json!({"status": "running", "progress": 0.5}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(c.progress, Some(0.5));
    let path = format!("/devices/pc/commands/{}", a.id);
    let r = send(&s, Method::DELETE, &path, None).await;
    assert_eq!(error_code(r).await, invalid);
    let c: DeviceCommand = patch(&s, "pc", a.id, json!({"status": "done", "message": "ok"}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        (c.status, c.message.as_deref()),
        (CommandStatus::Done, Some("ok"))
    );
    assert_eq!(c.progress, Some(0.5));
    let r = patch(&s, "pc", a.id, json!({"status": "running"})).await;
    assert_eq!(error_code(r).await, invalid);

    // Cancel is idempotent and blocks the claim.
    let path = format!("/devices/pc/commands/{}", b.id);
    for _ in 0..2 {
        let r = send(&s, Method::DELETE, &path, None).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    let r = patch(&s, "pc", b.id, json!({"status": "running"})).await;
    assert_eq!(error_code(r).await, invalid);

    // Another device cannot address this command.
    heartbeat(&s, "other", true, &[]).await;
    let r = patch(&s, "other", a.id, json!({"status": "running"})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    // Only the most recent finished commands are kept.
    for i in 0..30 {
        let game = if i % 2 == 0 { "alpha" } else { "beta" };
        let c: DeviceCommand = queue(&s, "pc", "install", game).await.json().await.unwrap();
        patch(&s, "pc", c.id, json!({"status": "failed"})).await;
    }
    let d = devices(&s)
        .await
        .into_iter()
        .find(|d| d.id == "pc")
        .unwrap();
    assert_eq!(d.commands.len(), 20);
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_need_a_token() {
    let s = TestServer::start_with(|c| c.tokens = vec!["t".into()]).await;
    assert_eq!(s.get("/devices").send().await.unwrap().status(), 401);
    let r = s.get("/devices").bearer_auth("t").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}
