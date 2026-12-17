//! End-to-end tests against mock Plume and mock Questarr servers on ephemeral ports.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use plume_core::api::{HDR_EVENT, HDR_SIGNATURE};
use plume_questarr::config::Config;
use plume_questarr::state::Outcome;
use plume_questarr::{server, sig, App};
use serde_json::{json, Value};

#[derive(Default)]
struct PlumeMock {
    wishlist: Vec<Value>,
    patches: Vec<(i64, Value)>,
    scans: usize,
    auth_ok: bool,
}
type Plume = Arc<Mutex<PlumeMock>>;

#[derive(Default)]
struct QuestarrMock {
    imports: Vec<(Value, Option<String>)>,
}
type Questarr = Arc<Mutex<QuestarrMock>>;

async fn serve(router: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
    format!("http://{addr}")
}

fn wish(id: i64, title: &str, status: &str, gog: Option<u64>) -> Value {
    json!({"id": id, "title": title, "igdb_id": null, "steam_appid": null, "platform": null,
           "status": status, "game_id": null, "notes": null, "gog_id": gog, "cover_url": null,
           "store_url": null, "created_at": 0, "updated_at": 0})
}

async fn start_plume(items: Vec<Value>) -> (String, Plume) {
    let st: Plume = Arc::new(Mutex::new(PlumeMock {
        wishlist: items,
        auth_ok: true,
        ..Default::default()
    }));
    let r = Router::new()
        .route(
            "/api/v1/info",
            get(|| async { Json(json!({"name":"plume","version":"0","api_version":"1","auth_required":true})) }),
        )
        .route(
            "/api/v1/wishlist",
            get(|State(s): State<Plume>, h: HeaderMap| async move {
                let mut g = s.lock().unwrap();
                if h.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer ptok") {
                    g.auth_ok = false;
                }
                Json(Value::Array(g.wishlist.clone()))
            }),
        )
        .route(
            "/api/v1/wishlist/{id}",
            patch(|State(s): State<Plume>, Path(id): Path<i64>, Json(b): Json<Value>| async move {
                let mut g = s.lock().unwrap();
                g.patches.push((id, b.clone()));
                if let Some(w) = g.wishlist.iter_mut().find(|w| w["id"] == id) {
                    for (k, v) in b.as_object().unwrap() {
                        w[k] = v.clone();
                    }
                }
                Json(json!({}))
            }),
        )
        .route(
            "/api/v1/library/scan",
            post(|State(s): State<Plume>| async move {
                s.lock().unwrap().scans += 1;
                Json(json!({"added":[],"updated":[],"removed":[],"wishlist_fulfilled":[],"errors":[],"duration_ms":1}))
            }),
        )
        .with_state(st.clone());
    (serve(r).await, st)
}

/// Titles containing "nomatch" are not_found, "have" are existing, everything else added.
async fn start_questarr() -> (String, Questarr) {
    let st: Questarr = Arc::default();
    let r = Router::new()
        .route(
            "/api/integration/ping",
            get(|| async {
                Json(json!({"service":"questarr","version":"1","scope":"library:write"}))
            }),
        )
        .route(
            "/api/integration/wishlist/import",
            post(
                |State(s): State<Questarr>, h: HeaderMap, Json(b): Json<Value>| async move {
                    let key = h
                        .get("x-api-key")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    s.lock().unwrap().imports.push((b.clone(), key));
                    let results: Vec<Value> = b["games"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|g| {
                            let t = g["title"].as_str().unwrap();
                            let r = if t.contains("nomatch") {
                                "not_found"
                            } else if t.contains("have") {
                                "existing"
                            } else {
                                "added"
                            };
                            json!({"externalId": g["externalId"], "title": t, "result": r})
                        })
                        .collect();
                    Json(
                        json!({"store": b["store"], "received": results.len(), "results": results}),
                    )
                },
            ),
        )
        .with_state(st.clone());
    (serve(r).await, st)
}

struct Env {
    app: App,
    base: String,
    plume: Plume,
    questarr: Questarr,
    _dir: tempfile::TempDir,
}

async fn env(items: Vec<Value>, delays: &[u64]) -> Env {
    let (purl, plume) = start_plume(items).await;
    let (qurl, questarr) = start_questarr().await;
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        plume_url: purl,
        plume_token: Some("ptok".into()),
        plume_webhook_secret: Some("psecret".into()),
        questarr_url: qurl,
        questarr_api_key: "qkey".into(),
        questarr_webhook_secret: Some("qsecret-qsecret-1".into()),
        bind: "127.0.0.1:0".into(),
        state_path: dir.path().join("state.json"),
        reconcile_interval: None,
        scan_delays: delays.iter().map(|ms| Duration::from_millis(*ms)).collect(),
        annotate_notes: true,
    };
    let app = App::new(cfg).unwrap();
    let base = serve(server::router(app.clone())).await;
    Env {
        app,
        base,
        plume,
        questarr,
        _dir: dir,
    }
}

async fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..200 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for: {what}");
}

async fn post_plume_hook(e: &Env, event: &str, data: Value, secret: &str) -> u16 {
    let body = serde_json::to_vec(&json!({"event": event, "timestamp": 1, "data": data})).unwrap();
    reqwest::Client::new()
        .post(format!("{}/plume", e.base))
        .header(HDR_EVENT, event)
        .header(HDR_SIGNATURE, sig::plume_sign(secret, &body))
        .body(body)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

async fn post_questarr_hook(e: &Env, event: &str, data: Value, secret: &str, ts: i64) -> u16 {
    let body =
        serde_json::to_vec(&json!({"id":"x","type":event,"createdAt":"","data":data})).unwrap();
    let tss = ts.to_string();
    reqwest::Client::new()
        .post(format!("{}/questarr", e.base))
        .header("x-questarr-event", event)
        .header("x-questarr-timestamp", &tss)
        .header(
            "x-questarr-signature",
            sig::questarr_sign(secret, &tss, &body),
        )
        .body(body)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

#[tokio::test]
async fn plume_webhook_triggers_import_with_expected_body() {
    let e = env(vec![wish(7, "Hades", "wanted", Some(1207658791))], &[]).await;
    let item = wish(7, "Hades", "wanted", Some(1207658791));
    assert_eq!(
        post_plume_hook(&e, "wishlist.added", item, "psecret").await,
        202
    );
    wait_until("import", || !e.questarr.lock().unwrap().imports.is_empty()).await;
    {
        let q = e.questarr.lock().unwrap();
        assert_eq!(q.imports.len(), 1);
        assert_eq!(
            q.imports[0].0,
            json!({"store": "gog", "games": [{"title": "Hades", "externalId": "7"}]})
        );
        assert_eq!(q.imports[0].1.as_deref(), Some("qkey"));
    }
    // state recorded + note written
    wait_until("note", || !e.plume.lock().unwrap().patches.is_empty()).await;
    assert_eq!(
        e.plume.lock().unwrap().patches[0],
        (7, json!({"notes": "[plume-questarr] Sent to Questarr"}))
    );
    assert_eq!(
        e.app.state.lock().await.get(7).unwrap().outcome,
        Outcome::Added
    );
}

#[tokio::test]
async fn plume_webhook_without_gog_id_uses_other_and_ignores_other_events() {
    let e = env(vec![], &[]).await;
    assert_eq!(
        post_plume_hook(
            &e,
            "wishlist.removed",
            wish(1, "X", "wanted", None),
            "psecret"
        )
        .await,
        202
    );
    assert_eq!(
        post_plume_hook(
            &e,
            "wishlist.added",
            wish(2, "Celeste", "wanted", None),
            "psecret"
        )
        .await,
        202
    );
    wait_until("import", || !e.questarr.lock().unwrap().imports.is_empty()).await;
    let q = e.questarr.lock().unwrap();
    assert_eq!(q.imports.len(), 1);
    assert_eq!(q.imports[0].0["store"], "other");
}

#[tokio::test]
async fn reconcile_skips_synced_and_only_sends_wanted() {
    let e = env(
        vec![
            wish(1, "Hades", "wanted", None),
            wish(2, "Owned already", "available", None),
            wish(3, "Celeste", "wanted", Some(5)),
        ],
        &[],
    )
    .await;
    let r = plume_questarr::sync::reconcile(&e.app).await.unwrap();
    assert_eq!((r.sent, r.added), (2, 2));
    assert_eq!(e.questarr.lock().unwrap().imports.len(), 2); // gog + other batches
    assert!(e.plume.lock().unwrap().auth_ok);
    // second pass: nothing to do
    let r = plume_questarr::sync::reconcile(&e.app).await.unwrap();
    assert_eq!(r.sent, 0);
    assert_eq!(e.questarr.lock().unwrap().imports.len(), 2);
    // a new item is picked up alone
    e.plume
        .lock()
        .unwrap()
        .wishlist
        .push(wish(4, "Inscryption", "wanted", None));
    let r = plume_questarr::sync::reconcile(&e.app).await.unwrap();
    assert_eq!(r.sent, 1);
    // healthz reports it
    let h: Value = reqwest::get(format!("{}/healthz", e.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(h["last_reconcile"]["ok"], true);
    assert_eq!(h["synced"]["added"], 3);
}

#[tokio::test]
async fn not_found_retried_at_most_daily_and_foreign_notes_kept() {
    let mut item = wish(1, "nomatch game", "wanted", None);
    item["notes"] = json!("my own note");
    let e = env(vec![item], &[]).await;
    let r = plume_questarr::sync::reconcile(&e.app).await.unwrap();
    assert_eq!(r.not_found, 1);
    assert!(
        e.plume.lock().unwrap().patches.is_empty(),
        "user note must not be overwritten"
    );
    // within a day: not retried
    assert_eq!(
        plume_questarr::sync::reconcile(&e.app).await.unwrap().sent,
        0
    );
    // pretend the last attempt was > 24h ago
    {
        let mut st = e.app.state.lock().await;
        st.record(1, "nomatch game", Outcome::NotFound, now() - 24 * 3600 - 5);
    }
    assert_eq!(
        plume_questarr::sync::reconcile(&e.app).await.unwrap().sent,
        1
    );
    assert_eq!(e.questarr.lock().unwrap().imports.len(), 2);
}

#[tokio::test]
async fn download_completed_marks_downloading_and_schedules_coalesced_scans() {
    let e = env(
        vec![wish(9, "Hollow Knight: Silksong", "wanted", None)],
        &[50, 200],
    )
    .await;
    let data = json!({"gameId":"g","gameTitle":"hollow knight silksong","downloadId":"d","downloadTitle":"t"});
    assert_eq!(
        post_questarr_hook(
            &e,
            "download.completed",
            data.clone(),
            "qsecret-qsecret-1",
            now()
        )
        .await,
        202
    );
    wait_until("downloading", || {
        e.plume
            .lock()
            .unwrap()
            .patches
            .iter()
            .any(|(id, b)| *id == 9 && b["status"] == "downloading")
    })
    .await;
    // a second completion for the same game restarts, not multiplies, the schedule
    assert_eq!(
        post_questarr_hook(&e, "download.completed", data, "qsecret-qsecret-1", now()).await,
        202
    );
    wait_until("two scans", || e.plume.lock().unwrap().scans >= 2).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(e.plume.lock().unwrap().scans, 2);
    assert_eq!(e.app.scans.pending(), 0);
}

#[tokio::test]
async fn failures_put_item_back_to_wanted() {
    let e = env(
        vec![
            wish(3, "Celeste", "downloading", None),
            wish(4, "Other", "downloading", None),
        ],
        &[],
    )
    .await;
    let data = json!({"gameId":"g","gameTitle":"Celeste","reason":"disk full"});
    assert_eq!(
        post_questarr_hook(&e, "import.failed", data, "qsecret-qsecret-1", now()).await,
        202
    );
    wait_until("wanted", || !e.plume.lock().unwrap().patches.is_empty()).await;
    let p = e.plume.lock().unwrap();
    assert_eq!(p.patches.len(), 1);
    assert_eq!(p.patches[0].0, 3);
    assert_eq!(p.patches[0].1["status"], "wanted");
    assert!(p.patches[0].1["notes"]
        .as_str()
        .unwrap()
        .contains("disk full"));
}

#[tokio::test]
async fn bad_signatures_and_stale_timestamps_rejected() {
    let e = env(vec![wish(3, "Celeste", "downloading", None)], &[10]).await;
    let data = json!({"gameTitle":"Celeste"});
    assert_eq!(
        post_questarr_hook(
            &e,
            "download.failed",
            data.clone(),
            "wrong-secret-wrong",
            now()
        )
        .await,
        401
    );
    assert_eq!(
        post_questarr_hook(
            &e,
            "download.failed",
            data.clone(),
            "qsecret-qsecret-1",
            now() - 600
        )
        .await,
        401
    );
    assert_eq!(
        post_plume_hook(&e, "wishlist.added", wish(1, "A", "wanted", None), "nope").await,
        401
    );
    // unsigned
    let c = reqwest::Client::new();
    assert_eq!(
        c.post(format!("{}/questarr", e.base))
            .body("{}")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        c.post(format!("{}/plume", e.base))
            .body("{}")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(e.plume.lock().unwrap().patches.is_empty());
    assert!(e.questarr.lock().unwrap().imports.is_empty());
    // test event with a valid signature is accepted and does nothing
    assert_eq!(
        post_questarr_hook(&e, "webhook.test", json!({}), "qsecret-qsecret-1", now()).await,
        202
    );
    assert_eq!(e.plume.lock().unwrap().scans, 0);
}

#[tokio::test]
async fn preflight_reports_health() {
    let e = env(vec![], &[]).await;
    assert!(server::preflight(&e.app).await);
    let h: Value = reqwest::get(format!("{}/healthz", e.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(h["plume_reachable"], true);
    assert_eq!(h["questarr_reachable"], true);
}
