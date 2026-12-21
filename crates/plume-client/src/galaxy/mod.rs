//! A local stand-in for the GOG Galaxy communication service, so GOG builds that use the
//! Galaxy SDK report achievements and stats to Plume instead of GOG. No GOG account is
//! involved: the game is told it is signed in as a local user, and achievement definitions
//! come from the Plume server (the SDK can only unlock keys it was given).
//!
//! Protocol: TCP `127.0.0.1:9977`, frames of a big-endian `u16` header length, a
//! `gog.protocols.pb.Header` and a payload; answers carry the request's `oseq` as `rseq`.
//! Message numbers follow the public `gog_protocols` definitions and Comet's implementation.

pub(crate) mod peer;
pub(crate) mod proto;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use plume_core::achievements::{
    AchievementSchema, AchievementState, AchievementUnlock, StatKind, StatValue,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use proto::{frame, Fields, Header, Writer};

/// Where the Galaxy SDK looks for the service.
pub(crate) const PORT: u16 = 9977;

const SORT_COMMUNICATION: u32 = 1;
const SORT_WEBBROKER: u32 = 2;

// Communication service message types.
const LIBRARY_INFO_REQUEST: u32 = 1;
const LIBRARY_INFO_RESPONSE: u32 = 2;
const AUTH_INFO_REQUEST: u32 = 3;
const AUTH_INFO_RESPONSE: u32 = 4;
const GET_USER_STATS_REQUEST: u32 = 15;
const GET_USER_STATS_RESPONSE: u32 = 16;
const UPDATE_USER_STAT_REQUEST: u32 = 17;
const UPDATE_USER_STAT_RESPONSE: u32 = 18;
const DELETE_USER_STATS_REQUEST: u32 = 19;
const DELETE_USER_STATS_RESPONSE: u32 = 20;
const GET_USER_ACHIEVEMENTS_REQUEST: u32 = 23;
const GET_USER_ACHIEVEMENTS_RESPONSE: u32 = 24;
const UNLOCK_USER_ACHIEVEMENT_REQUEST: u32 = 25;
const UNLOCK_USER_ACHIEVEMENT_RESPONSE: u32 = 26;
const CLEAR_USER_ACHIEVEMENT_REQUEST: u32 = 27;
const CLEAR_USER_ACHIEVEMENT_RESPONSE: u32 = 28;
const DELETE_USER_ACHIEVEMENTS_REQUEST: u32 = 29;
const DELETE_USER_ACHIEVEMENTS_RESPONSE: u32 = 30;
const GET_LEADERBOARDS_REQUEST: u32 = 31;
const GET_LEADERBOARDS_RESPONSE: u32 = 32;
const GET_LEADERBOARD_ENTRIES_GLOBAL_REQUEST: u32 = 33;
const GET_LEADERBOARD_ENTRIES_AROUND_USER_REQUEST: u32 = 34;
const GET_LEADERBOARD_ENTRIES_FOR_USERS_REQUEST: u32 = 35;
const GET_LEADERBOARD_ENTRIES_RESPONSE: u32 = 36;
const SET_LEADERBOARD_SCORE_REQUEST: u32 = 37;
const SET_LEADERBOARD_SCORE_RESPONSE: u32 = 38;
const GET_LEADERBOARDS_BY_KEY_REQUEST: u32 = 40;
const CREATE_LEADERBOARD_REQUEST: u32 = 41;
const CREATE_LEADERBOARD_RESPONSE: u32 = 42;
const GET_USER_TIME_PLAYED_REQUEST: u32 = 43;
const GET_USER_TIME_PLAYED_RESPONSE: u32 = 44;
const START_GAME_SESSION_REQUEST: u32 = 49;
const START_GAME_SESSION_RESPONSE: u32 = 50;
const OVERLAY_STATE_CHANGE_NOTIFICATION: u32 = 58;
const CONFIGURE_ENVIRONMENT_REQUEST: u32 = 59;
const CONFIGURE_ENVIRONMENT_RESPONSE: u32 = 60;
// Webbroker.
const SUBSCRIBE_TOPIC_REQUEST: u32 = 3;
const SUBSCRIBE_TOPIC_RESPONSE: u32 = 4;

const COMPILER_MSVC: u64 = 3;
const UPDATE_COMPLETE: u64 = 3;
const OVERLAY_STATE_INITIALIZED: u64 = 3;
const VALUE_TYPE_INT: u64 = 1;
const VALUE_TYPE_FLOAT: u64 = 2;
const VALUE_TYPE_AVGRATE: u64 = 3;
const STATUS_NOT_FOUND: u32 = 404;
/// Galaxy entity ids carry their kind in the top byte (2 = user).
const USER_ID_FLAG: u64 = 2 << 56;

/// Stable 48-bit id for a key (the SDK refers to achievements and stats by number).
pub(crate) fn key_id(kind: &str, key: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in kind.bytes().chain([0]).chain(key.bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (h & 0xffff_ffff_ffff).max(1)
}

/// Everything the stand-in needs for one play session.
#[derive(Debug, Clone)]
pub(crate) struct Setup {
    pub schema: AchievementSchema,
    /// Progress so far (server state merged with anything pending on this device).
    pub state: AchievementState,
    /// Total play time across devices before this session.
    pub time_played_secs: u64,
    /// Directory the peer library was downloaded to (`<dir>/peer/...`).
    pub peer_dir: PathBuf,
    /// The game runs under Wine/Proton: hand out a `Z:` path.
    pub wine: bool,
    pub user_name: String,
    /// Local user number (without the Galaxy kind flag).
    pub user_id: u64,
}

struct Shared {
    setup: Setup,
    started: Instant,
    achievement_ids: HashMap<u64, String>,
    stat_ids: HashMap<u64, String>,
    state: AchievementState,
    unlocked: mpsc::UnboundedSender<String>,
}

/// The running service. Dropping it stops it; [`Service::finish`] also returns the progress.
pub(crate) struct Service {
    shared: Arc<Mutex<Shared>>,
    port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Service {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Service {
    /// Listen on `127.0.0.1:port`. Fails when the port is taken (GOG Galaxy or another
    /// launcher already provides the service). Unlocked keys are sent to `unlocked`.
    pub async fn start(
        setup: Setup,
        port: u16,
        unlocked: mpsc::UnboundedSender<String>,
    ) -> std::io::Result<Service> {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Mutex::new(Shared {
            achievement_ids: setup
                .schema
                .achievements
                .iter()
                .map(|a| (key_id("achievement", &a.key), a.key.clone()))
                .collect(),
            stat_ids: setup
                .schema
                .stats
                .iter()
                .map(|s| (key_id("stat", &s.key), s.key.clone()))
                .collect(),
            state: setup.state.clone(),
            setup,
            started: Instant::now(),
            unlocked,
        }));
        let s = shared.clone();
        let task = tokio::spawn(async move {
            let mut conns = JoinSet::new();
            loop {
                match listener.accept().await {
                    Ok((sock, _)) => {
                        let s = s.clone();
                        conns.spawn(async move {
                            if let Err(e) = serve(sock, s).await {
                                tracing::debug!("Galaxy connection ended: {e}");
                            }
                        });
                    }
                    Err(e) => {
                        tracing::warn!("Galaxy stand-in accept failed: {e}");
                        break;
                    }
                }
            }
        });
        Ok(Service { shared, port, task })
    }

    #[cfg(test)]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Stop listening and return the progress as the game left it.
    pub fn finish(self) -> AchievementState {
        tracing::debug!("stopping Galaxy stand-in on port {}", self.port);
        self.task.abort();
        let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.state.clone()
    }
}

async fn serve(mut sock: TcpStream, shared: Arc<Mutex<Shared>>) -> std::io::Result<()> {
    loop {
        let hlen = match sock.read_u16().await {
            Ok(n) => n as usize,
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        };
        let mut hbuf = vec![0u8; hlen];
        sock.read_exact(&mut hbuf).await?;
        let header = Header::decode(&hbuf).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "bad Galaxy header")
        })?;
        if header.size > 16 * 1024 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "oversized Galaxy message",
            ));
        }
        let mut payload = vec![0u8; header.size as usize];
        sock.read_exact(&mut payload).await?;
        let out = {
            let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
            handle(&mut g, &header, &payload)
        };
        for f in out {
            sock.write_all(&f).await?;
        }
    }
}

fn reply(req: &Header, kind: u32, payload: &[u8]) -> Vec<u8> {
    reply_code(req, kind, payload, None)
}

fn reply_code(req: &Header, kind: u32, payload: &[u8], code: Option<u32>) -> Vec<u8> {
    frame(
        &Header {
            sort: req.sort,
            kind,
            size: 0,
            oseq: None,
            rseq: req.oseq,
            code,
        },
        payload,
    )
}

/// Windows path for the peer directory as the game sees it.
fn game_path(p: &std::path::Path, wine: bool) -> String {
    let s = p.to_string_lossy().into_owned();
    if wine && s.starts_with('/') {
        format!("Z:{}", s.replace('/', "\\"))
    } else {
        s
    }
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Answer one message. Returns the frames to send (none for unknown messages, like Galaxy).
fn handle(g: &mut Shared, h: &Header, payload: &[u8]) -> Vec<Vec<u8>> {
    let Some(f) = Fields::decode(payload) else {
        tracing::debug!("undecodable Galaxy message {}/{}", h.sort, h.kind);
        return Vec::new();
    };
    tracing::debug!("Galaxy message {}/{}", h.sort, h.kind);
    if h.sort == SORT_WEBBROKER {
        if h.kind == SUBSCRIBE_TOPIC_REQUEST {
            let topic = f.str(1).unwrap_or_default();
            let body = Writer::new().string(1, topic).finish();
            return vec![reply(h, SUBSCRIBE_TOPIC_RESPONSE, &body)];
        }
        return Vec::new();
    }
    if h.sort != SORT_COMMUNICATION {
        return Vec::new();
    }
    match h.kind {
        LIBRARY_INFO_REQUEST => {
            let msvc = (f.u64(2) == Some(COMPILER_MSVC)).then(|| f.str(3).unwrap_or_default());
            let loc = peer::location(&g.setup.peer_dir, msvc);
            let body = Writer::new()
                .string(1, &game_path(&loc, g.setup.wine))
                .varint(2, UPDATE_COMPLETE)
                .finish();
            vec![reply(h, LIBRARY_INFO_RESPONSE, &body)]
        }
        AUTH_INFO_REQUEST => {
            tracing::info!(
                "Galaxy SDK connected (client {})",
                f.str(1).unwrap_or("unknown")
            );
            let overlay = Writer::new().varint(1, OVERLAY_STATE_INITIALIZED).finish();
            let note = frame(
                &Header {
                    sort: SORT_COMMUNICATION,
                    kind: OVERLAY_STATE_CHANGE_NOTIFICATION,
                    ..Header::default()
                },
                &overlay,
            );
            let body = Writer::new()
                .string(1, "plume-local")
                .varint(2, 0) // production
                .fixed64(3, USER_ID_FLAG | (g.setup.user_id & 0x00ff_ffff_ffff_ffff))
                .string(4, &g.setup.user_name)
                .varint(5, 0) // worldwide
                .finish();
            vec![note, reply(h, AUTH_INFO_RESPONSE, &body)]
        }
        GET_USER_STATS_REQUEST => {
            let mut w = Writer::new();
            for s in &g.setup.schema.stats {
                let v = g.state.stat(&s.key).unwrap_or(s.default);
                let mut m = Writer::new();
                m.fixed64(1, key_id("stat", &s.key)).string(2, &s.key);
                match s.kind {
                    StatKind::Int => {
                        m.varint(3, VALUE_TYPE_INT)
                            .int32(5, v as i32)
                            .int32(8, s.default as i32);
                        if let Some(x) = s.min {
                            m.int32(10, x as i32);
                        }
                        if let Some(x) = s.max {
                            m.int32(12, x as i32);
                        }
                    }
                    StatKind::Float | StatKind::AvgRate => {
                        let vt = if s.kind == StatKind::Float {
                            VALUE_TYPE_FLOAT
                        } else {
                            VALUE_TYPE_AVGRATE
                        };
                        m.varint(3, vt)
                            .float(4, v as f32)
                            .float(7, s.default as f32);
                        if let Some(x) = s.min {
                            m.float(9, x as f32);
                        }
                        if let Some(x) = s.max {
                            m.float(11, x as f32);
                        }
                    }
                }
                m.bool(15, s.increment_only);
                w.bytes(1, &m.finish());
            }
            vec![reply(h, GET_USER_STATS_RESPONSE, &w.finish())]
        }
        UPDATE_USER_STAT_REQUEST => {
            if let Some(key) = f.u64(1).and_then(|id| g.stat_ids.get(&id).cloned()) {
                let value = match f.u64(2) {
                    Some(VALUE_TYPE_INT) => f.i32(4).map(f64::from),
                    _ => f.f32(3).map(f64::from),
                };
                if let Some(value) = value.filter(|v| v.is_finite()) {
                    set_stat(g, &key, value);
                }
            }
            vec![reply(h, UPDATE_USER_STAT_RESPONSE, &[])]
        }
        DELETE_USER_STATS_REQUEST => {
            let now = now_secs();
            let defaults: Vec<StatValue> = g
                .setup
                .schema
                .stats
                .iter()
                .map(|s| StatValue {
                    key: s.key.clone(),
                    value: s.default,
                    updated_at: now,
                })
                .collect();
            g.state.stats = defaults;
            vec![reply(h, DELETE_USER_STATS_RESPONSE, &[])]
        }
        GET_USER_ACHIEVEMENTS_REQUEST => {
            let mut w = Writer::new();
            for a in &g.setup.schema.achievements {
                let mut m = Writer::new();
                m.fixed64(1, key_id("achievement", &a.key))
                    .string(2, &a.key)
                    .string(3, &a.name)
                    .string(4, &a.description);
                let url = |s: &Option<String>| {
                    s.as_deref()
                        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                        .unwrap_or_default()
                        .to_string()
                };
                m.string(5, &url(&a.icon_locked))
                    .string(6, &url(&a.icon))
                    .bool(7, !a.hidden);
                if let Some(u) = g.state.unlock(&a.key) {
                    let t = u.unlocked_at.clamp(1, u32::MAX as i64) as u32;
                    m.fixed32(8, t);
                }
                if let Some(p) = a.global_percent {
                    m.float(9, p);
                }
                w.bytes(1, &m.finish());
            }
            w.string(2, "en-US").string(3, "all_visible");
            vec![reply(h, GET_USER_ACHIEVEMENTS_RESPONSE, &w.finish())]
        }
        UNLOCK_USER_ACHIEVEMENT_REQUEST => {
            match f.u64(1).and_then(|id| g.achievement_ids.get(&id).cloned()) {
                Some(key) if !g.state.is_unlocked(&key) => {
                    let t = f.u32(2).map(i64::from).filter(|t| *t > 0);
                    g.state.unlocks.push(AchievementUnlock {
                        key: key.clone(),
                        unlocked_at: t.unwrap_or_else(now_secs),
                    });
                    tracing::info!("achievement unlocked: {key}");
                    let _ = g.unlocked.send(key);
                }
                Some(_) => {}
                None => tracing::warn!("unlock of unknown Galaxy achievement id {:?}", f.u64(1)),
            }
            vec![reply(h, UNLOCK_USER_ACHIEVEMENT_RESPONSE, &[])]
        }
        CLEAR_USER_ACHIEVEMENT_REQUEST => {
            if let Some(key) = f.u64(1).and_then(|id| g.achievement_ids.get(&id).cloned()) {
                g.state.unlocks.retain(|u| u.key != key);
            }
            vec![reply(h, CLEAR_USER_ACHIEVEMENT_RESPONSE, &[])]
        }
        DELETE_USER_ACHIEVEMENTS_REQUEST => {
            g.state.unlocks.clear();
            vec![reply(h, DELETE_USER_ACHIEVEMENTS_RESPONSE, &[])]
        }
        GET_LEADERBOARDS_REQUEST | GET_LEADERBOARDS_BY_KEY_REQUEST => {
            vec![reply(h, GET_LEADERBOARDS_RESPONSE, &[])]
        }
        GET_LEADERBOARD_ENTRIES_GLOBAL_REQUEST
        | GET_LEADERBOARD_ENTRIES_AROUND_USER_REQUEST
        | GET_LEADERBOARD_ENTRIES_FOR_USERS_REQUEST => vec![reply_code(
            h,
            GET_LEADERBOARD_ENTRIES_RESPONSE,
            &[],
            Some(STATUS_NOT_FOUND),
        )],
        SET_LEADERBOARD_SCORE_REQUEST => vec![reply_code(
            h,
            SET_LEADERBOARD_SCORE_RESPONSE,
            &[],
            Some(STATUS_NOT_FOUND),
        )],
        CREATE_LEADERBOARD_REQUEST => vec![reply_code(
            h,
            CREATE_LEADERBOARD_RESPONSE,
            &[],
            Some(STATUS_NOT_FOUND),
        )],
        GET_USER_TIME_PLAYED_REQUEST => {
            let secs = g.setup.time_played_secs + g.started.elapsed().as_secs();
            let body = Writer::new().varint(1, secs.min(u32::MAX as u64)).finish();
            vec![reply(h, GET_USER_TIME_PLAYED_RESPONSE, &body)]
        }
        START_GAME_SESSION_REQUEST => vec![reply(h, START_GAME_SESSION_RESPONSE, &[])],
        CONFIGURE_ENVIRONMENT_REQUEST => vec![reply(h, CONFIGURE_ENVIRONMENT_RESPONSE, &[])],
        other => {
            tracing::debug!("unhandled Galaxy message type {other}");
            Vec::new()
        }
    }
}

fn set_stat(g: &mut Shared, key: &str, value: f64) {
    let def = g.setup.schema.stat(key);
    let mut value = value;
    if let Some(d) = def {
        if let Some(max) = d.max {
            value = value.min(max);
        }
        if let Some(min) = d.min {
            value = value.max(min);
        }
    }
    let increment_only = def.is_some_and(|d| d.increment_only);
    let now = now_secs();
    match g.state.stats.iter_mut().find(|s| s.key == key) {
        Some(s) => {
            if !increment_only || value > s.value {
                s.value = value;
                s.updated_at = now;
            }
        }
        None => g.state.stats.push(StatValue {
            key: key.to_string(),
            value,
            updated_at: now,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plume_core::achievements::{AchievementDef, SchemaOrigin, StatDef};

    struct Client {
        sock: TcpStream,
        seq: u32,
    }

    impl Client {
        async fn connect(port: u16) -> Client {
            Client {
                sock: TcpStream::connect(("127.0.0.1", port)).await.unwrap(),
                seq: 0,
            }
        }

        async fn read(&mut self) -> (Header, Vec<u8>) {
            let hl = self.sock.read_u16().await.unwrap() as usize;
            let mut hb = vec![0; hl];
            self.sock.read_exact(&mut hb).await.unwrap();
            let h = Header::decode(&hb).unwrap();
            let mut p = vec![0; h.size as usize];
            self.sock.read_exact(&mut p).await.unwrap();
            (h, p)
        }

        async fn call(&mut self, sort: u32, kind: u32, payload: &[u8]) -> (Header, Vec<u8>) {
            self.seq += 1;
            let h = Header {
                sort,
                kind,
                size: 0,
                oseq: Some(self.seq),
                rseq: None,
                code: None,
            };
            self.sock.write_all(&frame(&h, payload)).await.unwrap();
            loop {
                let (rh, p) = self.read().await;
                if rh.rseq == Some(self.seq) {
                    return (rh, p);
                }
            }
        }
    }

    fn setup() -> Setup {
        Setup {
            schema: AchievementSchema {
                origin: SchemaOrigin::Override,
                achievements: vec![
                    AchievementDef {
                        key: "WIN".into(),
                        name: "Winner".into(),
                        description: "Win once".into(),
                        hidden: false,
                        icon: Some("https://cdn.example/win.png".into()),
                        icon_locked: Some("icons/win_locked.png".into()),
                        global_percent: Some(12.5),
                    },
                    AchievementDef {
                        key: "LOSE".into(),
                        name: "Loser".into(),
                        description: String::new(),
                        hidden: true,
                        icon: None,
                        icon_locked: None,
                        global_percent: None,
                    },
                ],
                stats: vec![
                    StatDef {
                        key: "kills".into(),
                        kind: StatKind::Int,
                        default: 0.0,
                        min: None,
                        max: Some(100.0),
                        increment_only: true,
                    },
                    StatDef {
                        key: "accuracy".into(),
                        kind: StatKind::Float,
                        default: 0.5,
                        min: None,
                        max: None,
                        increment_only: false,
                    },
                ],
            },
            state: AchievementState {
                unlocks: vec![AchievementUnlock {
                    key: "LOSE".into(),
                    unlocked_at: 1_600_000_000,
                }],
                stats: vec![StatValue {
                    key: "kills".into(),
                    value: 7.0,
                    updated_at: 1,
                }],
            },
            time_played_secs: 3600,
            peer_dir: PathBuf::from("/data/galaxy"),
            wine: true,
            user_name: "tester".into(),
            user_id: 42,
        }
    }

    #[tokio::test]
    async fn full_sdk_conversation() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let svc = Service::start(setup(), 0, tx).await.unwrap();
        let mut c = Client::connect(svc.port()).await;

        // Library info: Z: path for Wine.
        let req = Writer::new()
            .varint(1, 2)
            .varint(2, COMPILER_MSVC)
            .string(3, "14")
            .finish();
        let (h, p) = c.call(1, LIBRARY_INFO_REQUEST, &req).await;
        assert_eq!(h.kind, LIBRARY_INFO_RESPONSE);
        let f = Fields::decode(&p).unwrap();
        assert_eq!(f.str(1), Some(r"Z:\data\galaxy\peer"));
        assert_eq!(f.u64(2), Some(UPDATE_COMPLETE));

        // Auth: overlay notification first, then the answer.
        let req = Writer::new()
            .string(1, "123")
            .string(2, "secret")
            .varint(5, 99)
            .finish();
        c.seq += 1;
        let h = Header {
            sort: 1,
            kind: AUTH_INFO_REQUEST,
            oseq: Some(c.seq),
            ..Header::default()
        };
        c.sock.write_all(&frame(&h, &req)).await.unwrap();
        let (nh, np) = c.read().await;
        assert_eq!(nh.kind, OVERLAY_STATE_CHANGE_NOTIFICATION);
        assert_eq!(nh.rseq, None);
        assert_eq!(Fields::decode(&np).unwrap().u64(1), Some(3));
        let (ah, ap) = c.read().await;
        assert_eq!(ah.kind, AUTH_INFO_RESPONSE);
        assert_eq!(ah.rseq, Some(c.seq));
        let f = Fields::decode(&ap).unwrap();
        assert_eq!(f.u64(3), Some((2u64 << 56) | 42));
        assert_eq!(f.str(4), Some("tester"));

        // Achievements list.
        let (h, p) = c.call(1, GET_USER_ACHIEVEMENTS_REQUEST, &[]).await;
        assert_eq!(h.kind, GET_USER_ACHIEVEMENTS_RESPONSE);
        let f = Fields::decode(&p).unwrap();
        let items: Vec<Fields> =
            f.0.iter()
                .filter(|(n, _)| *n == 1)
                .map(|(_, v)| match v {
                    proto::Val::Bytes(b) => Fields::decode(b).unwrap(),
                    _ => panic!(),
                })
                .collect();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].str(2), Some("WIN"));
        assert_eq!(items[0].str(6), Some("https://cdn.example/win.png"));
        assert_eq!(items[0].str(5), Some(""), "relative icons are not URLs");
        assert_eq!(items[0].u64(8), None);
        assert_eq!(items[0].f32(9), Some(12.5));
        assert_eq!(items[1].u64(8), Some(1_600_000_000));
        assert_eq!(items[1].u64(7), Some(0), "hidden");
        let win_id = items[0].u64(1).unwrap();
        assert_eq!(win_id, key_id("achievement", "WIN"));

        // Unlock (time 0 = now), unlock again (no second notification), unknown id.
        let req = Writer::new().fixed64(1, win_id).fixed32(2, 0).finish();
        let (h, _) = c.call(1, UNLOCK_USER_ACHIEVEMENT_REQUEST, &req).await;
        assert_eq!(h.kind, UNLOCK_USER_ACHIEVEMENT_RESPONSE);
        c.call(1, UNLOCK_USER_ACHIEVEMENT_REQUEST, &req).await;
        let bad = Writer::new().fixed64(1, 1).finish();
        c.call(1, UNLOCK_USER_ACHIEVEMENT_REQUEST, &bad).await;
        assert_eq!(rx.recv().await.as_deref(), Some("WIN"));
        assert!(rx.try_recv().is_err());

        // Stats: list, increment-only and clamped int, free float.
        let (_, p) = c.call(1, GET_USER_STATS_REQUEST, &[]).await;
        let f = Fields::decode(&p).unwrap();
        assert_eq!(f.0.len(), 2);
        let kills = key_id("stat", "kills");
        let acc = key_id("stat", "accuracy");
        for (id, vt, int, float) in [
            (kills, VALUE_TYPE_INT, Some(500), None),
            (kills, VALUE_TYPE_INT, Some(3), None),
            (acc, VALUE_TYPE_FLOAT, None, Some(0.25f32)),
        ] {
            let mut w = Writer::new();
            w.fixed64(1, id).varint(2, vt);
            if let Some(i) = int {
                w.int32(4, i);
            }
            if let Some(x) = float {
                w.float(3, x);
            }
            let (h, _) = c.call(1, UPDATE_USER_STAT_REQUEST, &w.finish()).await;
            assert_eq!(h.kind, UPDATE_USER_STAT_RESPONSE);
        }

        // Time played includes earlier sessions.
        let (_, p) = c.call(1, GET_USER_TIME_PLAYED_REQUEST, &[]).await;
        assert!(Fields::decode(&p).unwrap().u64(1).unwrap() >= 3600);

        // Leaderboards are absent; webbroker subscriptions are acknowledged.
        let (h, _) = c
            .call(1, SET_LEADERBOARD_SCORE_REQUEST, &Writer::new().finish())
            .await;
        assert_eq!(h.code, Some(404));
        let (h, p) = c
            .call(
                2,
                SUBSCRIBE_TOPIC_REQUEST,
                &Writer::new().string(1, "t").finish(),
            )
            .await;
        assert_eq!((h.sort, h.kind), (2, SUBSCRIBE_TOPIC_RESPONSE));
        assert_eq!(Fields::decode(&p).unwrap().str(1), Some("t"));

        let state = svc.finish();
        assert!(state.is_unlocked("WIN"));
        assert!(state.unlock("WIN").unwrap().unlocked_at > 1_600_000_000);
        assert_eq!(state.stat("kills"), Some(100.0), "clamped, never decreased");
        assert_eq!(state.stat("accuracy"), Some(0.25));
    }

    #[tokio::test]
    async fn port_in_use_is_reported() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, _rx) = mpsc::unbounded_channel();
        assert!(Service::start(setup(), port, tx).await.is_err());
    }

    #[test]
    fn ids_are_stable_and_distinct() {
        assert_eq!(key_id("achievement", "A"), key_id("achievement", "A"));
        assert_ne!(key_id("achievement", "A"), key_id("stat", "A"));
        assert!(key_id("achievement", "A") < (1 << 48));
    }
}
