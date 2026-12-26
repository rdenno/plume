//! Picks releases for wishlist games when downloads go through a debrid service (TorBox,
//! Real-Debrid), so nothing waits on a person in Questarr.
//!
//! Questarr ranks releases by its score and only breaks ties on seeders, and it cannot tell a
//! torrent TorBox already has from one TorBox must first fetch from peers. A dead torrent then
//! sits at 0 % forever. Every pass the bridge looks at the Plume wishlist games Questarr has:
//!
//! - A wanted game with no download: search through Questarr (results scored for the game, its
//!   blacklist applied) and grab, in this order: releases TorBox has cached (best score
//!   first), then uncached ones with at least the user's minimum seeders (most seeders first),
//!   then any other with seeders. Searches that find nothing back off (15 min, doubling, up to
//!   4 h).
//! - A download the service is still fetching from peers: once it is a few minutes old, if a
//!   cached release exists the download is replaced by it; and if it makes no progress for
//!   `stall`, it is replaced by the next release. A replaced release is blacklisted for the game,
//!   so Questarr never takes it again.
//!
//! Only downloads Questarr tracks for wishlist games are touched, never anything else in the
//! download client.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use plume_core::api::WishlistStatus;
use plume_core::meta::normalize_title;
use serde::Serialize;
use tokio::sync::{Mutex, Notify};

use crate::questarr::{split_debrid, QDownloader, QGame, QGameDownload, QLiveDownload, QRelease};
use crate::torbox::TorBox;
use crate::App;

/// A fetch younger than this may still turn out cached (the service reports it late).
const SWAP_AFTER: i64 = 120;
/// Releases whose magnet is not in the search result are resolved over HTTP, at most this many.
const MAX_RESOLVE: usize = 12;
/// Backoff after a search that found nothing to grab.
const BACKOFF_FIRST: i64 = 15 * 60;
const BACKOFF_MAX: i64 = 4 * 3600;
/// When the service has no free download slot, try again this soon.
const SLOT_RETRY: i64 = 5 * 60;
/// Actions kept for `/healthz`.
const LOG_LEN: usize = 20;

#[derive(Debug, Clone, Serialize)]
pub struct Action {
    pub at: i64,
    pub game: String,
    pub what: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub cache_check: bool,
    pub last_pass: Option<i64>,
    pub last_error: Option<String>,
    pub actions: Vec<Action>,
}

/// Progress of one download the service is fetching.
#[derive(Debug, Clone, Copy)]
struct Watch {
    first_seen: i64,
    progress: f64,
    since: i64,
    swap_checked: bool,
}

#[derive(Default)]
struct Inner {
    watches: HashMap<String, Watch>,
    /// Game id -> (next search allowed at, searches that found nothing).
    backoff: HashMap<String, (i64, u32)>,
    /// Games whose last grab found every download slot of the service in use.
    slot_wait: HashSet<String>,
    /// Whether the last pass found a debrid download client, so the picker grabs for wishlist
    /// games (otherwise Questarr, or a person in it, does).
    active: bool,
    report: Report,
}

#[derive(Clone)]
pub struct Picker {
    torbox: Option<TorBox>,
    /// For indexer links that redirect to a magnet: redirects are read, not followed.
    resolver: reqwest::Client,
    stall: Duration,
    interval: Duration,
    /// Whether repacks may be grabbed (Plume can install them).
    repacks: bool,
    kick: Arc<Notify>,
    inner: Arc<Mutex<Inner>>,
}

/// One release considered for a game.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub release: QRelease,
    pub hash: Option<String>,
    pub cached: bool,
}

impl Candidate {
    fn seeders(&self) -> i64 {
        self.release.seeders.unwrap_or(0)
    }

    fn score(&self) -> f64 {
        self.release.evaluation.as_ref().map_or(0.0, |e| e.score)
    }

    fn describe(&self) -> String {
        if self.cached {
            format!("{} (cached)", self.release.title)
        } else {
            format!("{} ({} seeders)", self.release.title, self.seeders())
        }
    }
}

/// Words in a release title that mark a repack: an installer that rebuilds the game from its
/// own compressed archives, which only its setup program can unpack.
const REPACK_MARKERS: &[&str] = &[
    "repack",
    "fitgirl",
    "dodi",
    "elamigos",
    "xatab",
    "decepticon",
    "kaos",
    "masquerade",
];

/// Editions of the same game; Questarr takes a title that adds one of these for a spin-off.
const EDITIONS: &[&str] = &[
    "digital deluxe edition",
    "deluxe edition",
    "game of the year edition",
    "goty edition",
    "goty",
    "complete edition",
    "definitive edition",
    "ultimate edition",
    "gold edition",
    "premium edition",
    "enhanced edition",
    "anniversary edition",
    "special edition",
    "collectors edition",
    "collector's edition",
    "directors cut",
    "director's cut",
];

pub fn is_repack(title: &str) -> bool {
    let t = title.to_ascii_lowercase();
    REPACK_MARKERS.iter().any(|m| t.contains(m))
}

/// What follows `game`'s title at the start of `release` (`Some("")` for the bare title), or
/// `None` when the release does not start with the title, e.g. "Ultimate Doom, Doom II ...
/// Doom 64 ..." for "Doom 64". Punctuation and case are ignored, and the title must end on a
/// word boundary ("Doom 640" is not "Doom 64").
fn after_title<'a>(game: &str, release: &'a str) -> Option<&'a str> {
    let key = normalize_title(game);
    if key.is_empty() {
        return None;
    }
    let mut seen = String::new();
    for (at, c) in release.char_indices() {
        if c.is_alphanumeric() {
            if seen == key {
                // The title ended inside a word ("Doom 640").
                return None;
            }
            seen.extend(c.to_lowercase());
            if !key.starts_with(&seen) {
                return None;
            }
        } else if seen == key {
            return Some(&release[at..]);
        }
    }
    (seen == key).then_some("")
}

/// Words that mark a release for another platform, or a mod or tool rather than the game.
/// "Native" is how trackers tag a native Linux port ("[Native] [x86]").
/// Only looked for after the game's title, so a title holding one ("Switch 'N' Shoot") is fine.
const NOT_THE_PC_GAME: &[&str] = &[
    "nsp", "nsz", "xci", "switch", "pkg", "ps3", "ps4", "ps5", "psp", "vita", "xbox", "linux",
    "native", "macos", "osx", "android", "apk", "mod", "mods", "addon", "trainer",
];

fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

/// Whether the release is for another platform, or a mod, by the words after the title (all of
/// it when it does not start with the title).
fn not_the_pc_game(game: &str, release: &str) -> bool {
    let rest = after_title(game, release).unwrap_or(release);
    words(rest).any(|w| NOT_THE_PC_GAME.contains(&w.as_str()))
}

/// A version or build: "v1.5.6", "1.2.1", "Build 8972373", "b8972373", "20652841". Not a bare
/// small number, which is more likely a sequel ("shapez 2").
fn is_version(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    if w == "build" {
        return true;
    }
    let digits = w
        .strip_prefix('v')
        .or_else(|| w.strip_prefix('b'))
        .unwrap_or(&w);
    let Some(first) = digits.chars().next() else {
        return false;
    };
    first.is_ascii_digit() && (w.starts_with('v') || digits.contains('.') || digits.len() >= 5)
}

/// Whether the text after the title only describes this game: nothing, a bracket of details
/// ("[Win x64 Multi Portable]", "(v1.16.105 & All DLCs)"), a version or build, an edition name
/// ("Deluxe Edition"), or the game with its DLC ("+ All DLC"), possibly after a separator
/// ("- 1.2.1"). A word that continues the name ("Doom 64 EX", "Vampire Survivors: Emergency
/// Meeting") or a bare number ("shapez 2") means another game, a sequel or a DLC.
fn same_game_rest(rest: &str) -> bool {
    let mut r = rest.trim_start();
    // One separator: "Game - 1.2.1", "Game: GOTY Edition", "Game.Deluxe.Edition-RUNE".
    if let Some(t) = r.strip_prefix(['-', ':', '.', '_', '|', '\u{2013}', '\u{2014}']) {
        r = t.trim_start();
    }
    if r.is_empty() || r.starts_with(['[', '(', '{']) {
        return true;
    }
    if let Some(t) = r.strip_prefix(['+', '&']) {
        return with_dlc(t);
    }
    let lower: String = r
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '\'' {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect();
    if EDITIONS.iter().any(|ed| lower.starts_with(ed)) {
        return true;
    }
    // A named edition EDITIONS does not list ("Voidheart Edition", "Royal Edition").
    if lower.split_whitespace().take(3).any(|w| w == "edition") {
        return true;
    }
    // The first word, dots kept so "1.5.6" reads as a version.
    let first: String = r
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '.')
        .collect();
    is_version(first.trim_end_matches('.'))
}

/// Words that, right after the title, name another product: an enhanced re-release ("Doki Doki
/// Literature Club Plus!"), a sequel ("Hades II", "shapez 2"), a demo or prologue, or the music.
const OTHER_PRODUCT: &[&str] = &[
    "plus",
    "ii",
    "iii",
    "iv",
    "v",
    "demo",
    "prologue",
    "soundtrack",
    "ost",
    "artbook",
    "dlc",
];

/// Whether the text after the title starts another product (see [`OTHER_PRODUCT`]), or a bare
/// small number (a sequel). Scene tags and versions ("PROPER-SiMPLEX", "v1 1 0-Razor1911") do
/// not count.
fn other_product(rest: &str) -> bool {
    // A subtitle: "Hollow Knight: Silksong", "Doom 64 - Absolution". Scene names attach their
    // group with a bare dash ("-Razor1911"), never ": " or " - ". A version, edition or bracket
    // after the separator ("Game: GOTY Edition", "Game - 1.2.1") is still the game.
    let t = rest.trim_start();
    let subtitle = t.starts_with(':') || rest.starts_with(" - ") || rest.starts_with(" \u{2013} ");
    if subtitle && !same_game_rest(rest) {
        return true;
    }
    // The first word, dots kept so "(1.14.105)" reads as a version, not as "1".
    let first: String = rest
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '.')
        .collect::<String>()
        .trim_end_matches('.')
        .to_lowercase();
    if first.is_empty() {
        return false;
    }
    OTHER_PRODUCT.contains(&first.as_str())
        || (first.len() <= 2 && first.chars().all(|c| c.is_ascii_digit()) && !is_version(&first))
}

/// "All DLC", "DLC", "7 DLC", "All DLCs", "Bonus Content": the game with its extras.
fn with_dlc(s: &str) -> bool {
    let mut w = words(s).skip_while(|w| w == "all" || w.chars().all(|c| c.is_ascii_digit()));
    matches!(w.next().as_deref(), Some("dlc" | "dlcs" | "bonus"))
}

/// Whether `release` is `game` with only details after its title: a version, build, edition,
/// bracket of details or its DLC. See [`same_game_rest`].
pub fn is_same_game(game: &str, release: &str) -> bool {
    after_title(game, release).is_some_and(same_game_rest)
}

/// Whether `release` is `game` plus an edition name and nothing before it, e.g. "Snufkin
/// Melody of Moominvalley Digital Deluxe Edition v20240308": the same game, not a spin-off.
pub fn is_edition_of(game: &str, release: &str) -> bool {
    is_same_game(game, release)
        && after_title(game, release).is_some_and(|rest| {
            let lower: String = rest
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || c == '\'' {
                        c.to_ascii_lowercase()
                    } else {
                        ' '
                    }
                })
                .collect();
            EDITIONS.iter().any(|ed| lower.contains(ed))
        })
}

/// Whether auto-download may take the release for `game`: a torrent of the full PC game whose
/// name is the game's title with only details after it.
///
/// - Questarr accepted it with an exact title match: taken, as Questarr's own auto-download
///   would.
/// - Questarr accepted it as a partial ("contains") match: only when the name starts with the
///   title, since Questarr also matches the title anywhere in a long list ("Ultimate Doom,
///   Doom II ... Doom 64 ...").
/// - Questarr turned it down only for its score, after calling it a spin-off: taken when the
///   rest of the name is only a version, edition, details or DLC ("Vampire Survivors (v1.16.105
///   & All DLCs)", "shapez [P] [RUS + ENG + 21] (2020, Puzzle) (1.5.6) [Portable]"). Questarr
///   often calls those spin-offs and lowers their score. Then a release Questarr filed under
///   DLC counts too, when its name says it holds the game and its DLC.
///
/// Never a release for a console, Linux or macOS, nor a mod; a repack only when `repacks` is
/// on.
pub fn eligible(r: &QRelease, game: &str, repacks: bool) -> bool {
    let torrent = r.download_type.as_deref().unwrap_or("torrent") == "torrent";
    if !torrent || (!repacks && is_repack(&r.title)) || not_the_pc_game(game, &r.title) {
        return false;
    }
    let Some(e) = &r.evaluation else {
        return false;
    };
    let full_game = |cats: &[&str]| e.category.is_empty() || cats.contains(&e.category.as_str());
    let same = is_same_game(game, &r.title);
    if e.accepted && full_game(&["main"]) {
        match e.title_match.as_str() {
            // Questarr's exact match ignores some words after the title ("Plus").
            "exact" if after_title(game, &r.title).is_some_and(other_product) => return false,
            "exact" => return true,
            "contains" if same => return true,
            _ => {}
        }
    }
    // Turned down only for its score, which the spin-off match pulled down.
    let score_only = !e.accepted && e.rejections.iter().all(|x| x.code == "below_min_score");
    let game_and_dlc = e.category == "dlc"
        && after_title(game, &r.title).is_some_and(|rest| {
            let l = rest.to_lowercase();
            l.contains("dlc") && (l.contains('+') || l.contains('&') || l.contains("all dlc"))
        });
    (e.accepted || score_only)
        && matches!(e.title_match.as_str(), "spinoff" | "exact" | "contains")
        && (full_game(&["main", "extra"]) || game_and_dlc)
        && same
}

/// Best first: cached (by score, then seeders), then uncached with at least `min_seeders` (by
/// seeders, then score), then uncached with any seeders. Torrents without seeders that the
/// service does not have are dropped, and so are repeats of one torrent.
pub fn rank(mut cands: Vec<Candidate>, min_seeders: i64) -> Vec<Candidate> {
    let tier = |c: &Candidate| {
        if c.cached {
            0
        } else if c.seeders() >= min_seeders.max(1) {
            1
        } else {
            2
        }
    };
    cands.retain(|c| c.cached || c.seeders() > 0);
    cands.sort_by(|a, b| {
        let (ta, tb) = (tier(a), tier(b));
        ta.cmp(&tb).then_with(|| {
            let by_score = b.score().total_cmp(&a.score());
            let by_seeders = b.seeders().cmp(&a.seeders());
            if ta == 0 {
                by_score.then(by_seeders)
            } else {
                by_seeders.then(by_score)
            }
        })
    });
    let mut seen = HashSet::new();
    cands.retain(|c| match &c.hash {
        Some(h) => seen.insert(h.clone()),
        None => true,
    });
    cands
}

/// The BitTorrent infohash in a magnet link, as lowercase hex (from hex or base32 form).
pub fn magnet_hash(s: &str) -> Option<String> {
    if !s.starts_with("magnet:") {
        return None;
    }
    let start = s.to_ascii_lowercase().find("xt=urn:btih:")? + "xt=urn:btih:".len();
    let h: &str = s[start..].split('&').next()?;
    match h.len() {
        40 if h.chars().all(|c| c.is_ascii_hexdigit()) => Some(h.to_ascii_lowercase()),
        32 => base32_hex(h),
        _ => None,
    }
}

fn base32_hex(s: &str) -> Option<String> {
    let mut bits: u64 = 0;
    let mut n = 0;
    let mut out = String::with_capacity(40);
    for c in s.chars() {
        let v = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u64 - 'A' as u64,
            c @ '2'..='7' => c as u64 - '2' as u64 + 26,
            _ => return None,
        };
        bits = (bits << 5) | v;
        n += 5;
        if n >= 8 {
            n -= 8;
            out.push_str(&format!("{:02x}", (bits >> n) & 0xff));
        }
    }
    (out.len() == 40).then_some(out)
}

/// Whether the download client is a debrid service, which fetches torrents for us.
/// Whether a grab was refused because the service's download slots are all in use. Questarr
/// words it "TorBox queued the torrent instead of starting it (active download limit)".
fn slots_full(e: &anyhow::Error) -> bool {
    let m = format!("{e:#}").to_lowercase();
    m.contains("download limit") || m.contains("queued the torrent")
}

fn is_debrid(d: &QDownloader) -> bool {
    matches!(d.kind.as_str(), "torbox" | "realdebrid" | "alldebrid")
}

/// Whether the service is still fetching the torrent from peers (the copy here has not begun),
/// and how far it got (0-100).
fn fetching(live: &QLiveDownload, client: Option<&QDownloader>) -> Option<f64> {
    if live.status != "downloading" {
        return None;
    }
    match &live.phase {
        Some(p) if p.starts_with("On ") => Some(live.progress),
        Some(_) => None,
        // Link-only TorBox and the like report the service's own progress.
        None => client
            .filter(|c| is_debrid(c))
            .and_then(|_| (live.progress < 100.0).then_some(live.progress)),
    }
}

/// Releases never to grab again for a game: every one it was sent before (a game that needs a
/// release again gave that one up: it failed, stalled, or Plume could not unpack it, and
/// taking it again would only repeat that) and the game's blacklist.
pub fn skip_titles(downloads: &[QGameDownload], blacklist: &[String]) -> HashSet<String> {
    downloads
        .iter()
        .map(|d| d.download_title.as_str())
        .chain(blacklist.iter().map(String::as_str))
        .map(normalize_title)
        .collect()
}

/// When Questarr added a download, in Unix seconds (it sends milliseconds or an ISO date).
fn added_secs(v: &serde_json::Value) -> Option<i64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64().map(|ms| (ms / 1000.0) as i64),
        serde_json::Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|t| t.timestamp()),
        _ => None,
    }
}

fn is_settled(d: &QGameDownload) -> bool {
    matches!(
        d.status.as_str(),
        "completed" | "imported" | "failed" | "error"
    )
}

impl Picker {
    pub fn new(
        torbox_key: Option<String>,
        stall: Duration,
        interval: Duration,
        repacks: bool,
    ) -> anyhow::Result<Self> {
        let torbox = torbox_key.map(TorBox::new).transpose()?;
        let report = Report {
            cache_check: torbox.is_some(),
            ..Report::default()
        };
        Ok(Self {
            torbox,
            resolver: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(15))
                .build()?,
            stall,
            interval,
            repacks,
            kick: Arc::default(),
            inner: Arc::new(Mutex::new(Inner {
                report,
                ..Inner::default()
            })),
        })
    }

    /// Run a pass soon (after `delay`), e.g. once an import added games to Questarr.
    pub fn kick(&self, delay: Duration) {
        let kick = self.kick.clone();
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            kick.notify_one();
        });
    }

    pub async fn report(&self) -> Report {
        self.inner.lock().await.report.clone()
    }

    async fn note(&self, game: &str, what: String) {
        tracing::info!(game, "{what}");
        let mut i = self.inner.lock().await;
        let log = &mut i.report.actions;
        log.push(Action {
            at: chrono::Utc::now().timestamp(),
            game: game.to_string(),
            what,
        });
        if log.len() > LOG_LEN {
            log.remove(0);
        }
    }

    pub async fn run(self, app: App) {
        if self.torbox.is_none() {
            tracing::info!("release picker on; no TORBOX_API_KEY, so it ranks by seeders without checking TorBox's cache");
        }
        loop {
            let res = self.pass(&app).await;
            {
                let mut i = self.inner.lock().await;
                i.report.last_pass = Some(chrono::Utc::now().timestamp());
                i.report.last_error = res.as_ref().err().map(|e| format!("{e:#}"));
            }
            if let Err(e) = res {
                tracing::warn!(error = %format!("{e:#}"), "release picker pass failed");
            }
            tokio::select! {
                _ = tokio::time::sleep(self.interval) => {}
                _ = self.kick.notified() => {}
            }
        }
    }

    async fn pass(&self, app: &App) -> anyhow::Result<()> {
        let Some(session) = &app.session else {
            return Ok(());
        };
        let clients = session
            .call(|c, t| async move { c.downloaders(&t).await })
            .await?;
        let active = clients.iter().any(is_debrid);
        self.inner.lock().await.active = active;
        if !active {
            return Ok(());
        }
        let wishlist = app.plume.wishlist().await?;
        let games = session
            .call(|c, t| async move { c.games(&t).await })
            .await?;
        let mut live = session
            .call(|c, t| async move { c.live_downloads(&t).await })
            .await?;
        split_debrid(&mut live, &clients);
        let state = app.state.lock().await.snapshot();
        let now = chrono::Utc::now().timestamp();
        let mut watched = HashSet::new();

        for item in wishlist
            .iter()
            .filter(|i| i.status != WishlistStatus::Available)
        {
            let known = state
                .get(&item.id.to_string())
                .and_then(|e| e.questarr_id.as_deref());
            let Some(game) = crate::progress::match_wish(&games, item.igdb_id, &item.title, known)
            else {
                continue;
            };
            let gid = game.id.clone();
            let downloads = session
                .call(|c, t| {
                    let gid = gid.clone();
                    async move { c.game_downloads(&t, &gid).await }
                })
                .await
                .unwrap_or_default();
            let unsettled: Vec<QGameDownload> = downloads
                .iter()
                .filter(|d| !is_settled(d))
                .cloned()
                .collect();
            let active = crate::progress::newest(&unsettled);
            match active {
                None if matches!(game.status.as_str(), "wanted" | "downloading") => {
                    if let Err(e) = self.fill(app, game, &downloads, now).await {
                        tracing::warn!(game = %game.title, error = %format!("{e:#}"), "picking a release failed");
                    }
                }
                Some(d) => {
                    watched.insert(d.id.clone());
                    if let Err(e) = self
                        .watch(app, game, d, &downloads, &live, &clients, now)
                        .await
                    {
                        tracing::warn!(game = %game.title, error = %format!("{e:#}"), "checking a download failed");
                    }
                }
                None => {}
            }
        }
        self.inner
            .lock()
            .await
            .watches
            .retain(|id, _| watched.contains(id));
        Ok(())
    }

    /// A game with nothing downloading: pick and grab a release, unless a recent search found
    /// nothing.
    async fn fill(
        &self,
        app: &App,
        game: &QGame,
        downloads: &[QGameDownload],
        now: i64,
    ) -> anyhow::Result<()> {
        if self
            .inner
            .lock()
            .await
            .backoff
            .get(&game.id)
            .is_some_and(|(next, _)| now < *next)
        {
            return Ok(());
        }
        let session = app.session.as_ref().expect("checked in pass");
        if game.status == "downloading" {
            // Questarr says downloading but has nothing for it (removed in the client).
            let gid = game.id.clone();
            session
                .call(|c, t| {
                    let gid = gid.clone();
                    async move { c.set_game_status(&t, &gid, "wanted").await }
                })
                .await?;
        }
        let ranked = self.candidates(app, game, downloads).await?;
        if let Some(c) = self.grab_first(app, game, &ranked).await {
            self.inner.lock().await.backoff.remove(&game.id);
            self.note(&game.title, format!("grabbed {}", c.describe()))
                .await;
        } else {
            let mut i = self.inner.lock().await;
            if i.slot_wait.contains(&game.id) {
                // Not the releases' fault: try again once a slot may be free, without backing
                // off further.
                let tries = i.backoff.get(&game.id).map_or(0, |e| e.1);
                i.backoff.insert(game.id.clone(), (now + SLOT_RETRY, tries));
                tracing::info!(game = %game.title, retry_in_secs = SLOT_RETRY, "no free download slot; waiting");
            } else {
                let e = i.backoff.entry(game.id.clone()).or_insert((0, 0));
                let wait = (BACKOFF_FIRST << e.1.min(8)).min(BACKOFF_MAX);
                *e = (now + wait, e.1 + 1);
                tracing::info!(game = %game.title, retry_in_secs = wait, "no release to grab yet");
            }
        }
        Ok(())
    }

    /// A download in progress: replace it when the service is stuck fetching it, or when a
    /// cached release could replace it.
    #[allow(clippy::too_many_arguments)]
    async fn watch(
        &self,
        app: &App,
        game: &QGame,
        d: &QGameDownload,
        downloads: &[QGameDownload],
        live: &[QLiveDownload],
        clients: &[QDownloader],
        now: i64,
    ) -> anyhow::Result<()> {
        let Some(l) = crate::progress::find_live(d, live) else {
            return Ok(());
        };
        let client = clients.iter().find(|c| c.id == d.downloader_id);
        let Some(progress) = fetching(l, client) else {
            // Copying here, done, or paused: not the service's fetch, nothing to judge.
            self.inner.lock().await.watches.remove(&d.id);
            return Ok(());
        };
        let (stalled, check_swap) = {
            let mut i = self.inner.lock().await;
            // Nothing fetched yet: it has been stuck since it was added, also across restarts.
            let added = added_secs(&d.added_at).filter(|a| *a <= now);
            let since = match added {
                Some(a) if progress <= 0.0 => a,
                _ => now,
            };
            let w = i.watches.entry(d.id.clone()).or_insert(Watch {
                first_seen: added.unwrap_or(now),
                progress,
                since,
                swap_checked: false,
            });
            if progress > w.progress + 0.5 {
                w.progress = progress;
                w.since = now;
            }
            let stalled = now - w.since >= self.stall.as_secs() as i64;
            let check_swap =
                self.torbox.is_some() && !w.swap_checked && now - w.first_seen >= SWAP_AFTER;
            if check_swap {
                w.swap_checked = true;
            }
            (stalled, check_swap)
        };
        if !stalled && !check_swap {
            return Ok(());
        }
        let ranked = self.candidates(app, game, downloads).await?;
        let why = if stalled {
            format!(
                "{} made no progress on the debrid service for {} min",
                d.download_title,
                self.stall.as_secs() / 60
            )
        } else if ranked.first().is_some_and(|c| c.cached) {
            format!(
                "{} is not cached; a cached release exists",
                d.download_title
            )
        } else {
            return Ok(());
        };
        self.replace(app, game, d).await?;
        self.note(&game.title, format!("replaced: {why}")).await;
        match self.grab_first(app, game, &ranked).await {
            Some(c) => {
                self.note(&game.title, format!("grabbed {}", c.describe()))
                    .await
            }
            None => {
                self.note(
                    &game.title,
                    "no other release to grab yet; searching again later".into(),
                )
                .await
            }
        }
        Ok(())
    }

    /// Ranked releases for a game, without those it was sent before or that are blacklisted
    /// for it.
    async fn candidates(
        &self,
        app: &App,
        game: &QGame,
        downloads: &[QGameDownload],
    ) -> anyhow::Result<Vec<Candidate>> {
        let session = app.session.as_ref().expect("checked in pass");
        let (title, gid) = (game.title.clone(), game.id.clone());
        let blacklist = session
            .call(|c, t| {
                let gid = gid.clone();
                async move { c.game_blacklist(&t, &gid).await }
            })
            .await?;
        let skip = skip_titles(downloads, &blacklist);
        let releases = session
            .call(|c, t| {
                let (title, gid) = (title.clone(), gid.clone());
                async move { c.search_releases(&t, &title, &gid).await }
            })
            .await?;
        let mut cands: Vec<Candidate> = releases
            .into_iter()
            .filter(|r| {
                eligible(r, &game.title, self.repacks) && !skip.contains(&normalize_title(&r.title))
            })
            .map(|release| {
                let hash = release
                    .guid
                    .as_deref()
                    .and_then(magnet_hash)
                    .or_else(|| magnet_hash(&release.link));
                Candidate {
                    release,
                    hash,
                    cached: false,
                }
            })
            .collect();
        if let Some(tb) = &self.torbox {
            // Most seeders first, so the few lookups go to the likeliest picks.
            cands.sort_by_key(|c| std::cmp::Reverse(c.seeders()));
            for c in cands
                .iter_mut()
                .filter(|c| c.hash.is_none())
                .take(MAX_RESOLVE)
            {
                c.hash = self.resolve(&c.release.link).await;
            }
            let hashes: Vec<String> = cands.iter().filter_map(|c| c.hash.clone()).collect();
            match tb.cached(&hashes).await {
                Ok(cached) => {
                    for c in &mut cands {
                        c.cached = c.hash.as_ref().is_some_and(|h| cached.contains(h));
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "TorBox cache check failed; ranking by seeders")
                }
            }
        }
        let min_seeders = session
            .call(|c, t| async move { c.min_seeders(&t).await })
            .await
            .unwrap_or(0);
        Ok(rank(cands, min_seeders))
    }

    /// The magnet an indexer link redirects to, if it does.
    async fn resolve(&self, link: &str) -> Option<String> {
        if !link.starts_with("http") {
            return None;
        }
        let resp = self.resolver.get(link).send().await.ok()?;
        resp.headers()
            .get(reqwest::header::LOCATION)?
            .to_str()
            .ok()
            .and_then(magnet_hash)
    }

    /// Grab the best release the download client accepts (it may refuse one, e.g. a dead link).
    async fn grab_first<'a>(
        &self,
        app: &App,
        game: &QGame,
        ranked: &'a [Candidate],
    ) -> Option<&'a Candidate> {
        let session = app.session.as_ref()?;
        for c in ranked.iter().take(3) {
            let (gid, r) = (game.id.clone(), c.release.clone());
            let res = session
                .call(|q, t| {
                    let (gid, r) = (gid.clone(), r.clone());
                    async move { q.grab(&t, &gid, &r).await }
                })
                .await;
            match res {
                Ok(()) => {
                    self.inner.lock().await.slot_wait.remove(&game.id);
                    return Some(c);
                }
                Err(e) if slots_full(&e) => {
                    // Every other release would be refused the same way.
                    tracing::info!(game = %game.title, release = %c.release.title, "the download service has no free slot");
                    self.inner.lock().await.slot_wait.insert(game.id.clone());
                    return None;
                }
                Err(e) => {
                    tracing::warn!(game = %game.title, release = %c.release.title, error = %format!("{e:#}"), "grab failed; trying the next release")
                }
            }
        }
        self.inner.lock().await.slot_wait.remove(&game.id);
        None
    }

    /// Whether the picker will still choose a release for a wanted game on its own: it is in
    /// charge of grabbing, and has not yet searched for the game and found nothing it could take.
    /// Until then a Questarr search that found releases but picked none needs no one: Questarr
    /// searches the moment a game is added, a minute before the picker's first look at it.
    pub async fn will_pick(&self, game_id: &str) -> bool {
        let i = self.inner.lock().await;
        i.active && i.backoff.get(game_id).is_none_or(|(_, tries)| *tries == 0)
    }

    /// Whether the last try to grab a release for the game found every download slot of the
    /// service in use (TorBox's active download limit).
    pub async fn waiting_for_slot(&self, game_id: &str) -> bool {
        self.inner.lock().await.slot_wait.contains(game_id)
    }

    /// Drop a download: blacklist its release for the game, remove it from the client, forget
    /// it, and set the game back to wanted.
    async fn replace(&self, app: &App, game: &QGame, d: &QGameDownload) -> anyhow::Result<()> {
        let session = app.session.as_ref().expect("checked in pass");
        let (gid, d2) = (game.id.clone(), d.clone());
        session
            .call(|c, t| {
                let (gid, title) = (gid.clone(), d2.download_title.clone());
                async move { c.blacklist(&t, &gid, &title).await }
            })
            .await?;
        if let Err(e) = session
            .call(|c, t| {
                let d2 = d2.clone();
                async move {
                    c.remove_from_client(&t, &d2.downloader_id, &d2.download_hash)
                        .await
                }
            })
            .await
        {
            tracing::warn!(error = %format!("{e:#}"), "could not remove the download from the client");
        }
        session
            .call(|c, t| {
                let (gid, id) = (gid.clone(), d2.id.clone());
                async move { c.remove_game_download(&t, &gid, &id).await }
            })
            .await?;
        session
            .call(|c, t| {
                let gid = gid.clone();
                async move { c.set_game_status(&t, &gid, "wanted").await }
            })
            .await?;
        self.inner.lock().await.watches.remove(&d.id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::questarr::QEvaluation;

    fn rel(title: &str, seeders: i64, score: f64) -> QRelease {
        QRelease {
            title: title.into(),
            link: format!("http://indexer/{title}"),
            seeders: Some(seeders),
            evaluation: Some(QEvaluation {
                accepted: true,
                score,
                title_match: "exact".into(),
                category: "main".into(),
                rejections: Vec::new(),
            }),
            ..Default::default()
        }
    }

    fn cand(title: &str, seeders: i64, score: f64, cached: bool) -> Candidate {
        Candidate {
            release: rel(title, seeders, score),
            hash: Some(format!("h-{title}")),
            cached,
        }
    }

    fn titles(c: &[Candidate]) -> Vec<&str> {
        c.iter().map(|c| c.release.title.as_str()).collect()
    }

    #[test]
    fn cached_first_then_seeders() {
        let ranked = rank(
            vec![
                cand("best-score-few-seeders", 45, 135.0, false),
                cand("popular", 215, 100.0, false),
                cand("cached-low", 2, 100.0, true),
                cand("cached-high", 0, 245.0, true),
                cand("below-min", 5, 300.0, false),
                cand("dead", 0, 500.0, false),
            ],
            10,
        );
        assert_eq!(
            titles(&ranked),
            vec![
                "cached-high",
                "cached-low",
                "popular",
                "best-score-few-seeders",
                "below-min"
            ]
        );
    }

    #[test]
    fn repeats_of_one_torrent_count_once() {
        let mut a = cand("Noita-A", 20, 100.0, false);
        let mut b = cand("Noita-B", 10, 100.0, false);
        a.hash = Some("same".into());
        b.hash = Some("same".into());
        assert_eq!(titles(&rank(vec![b, a], 0)), vec!["Noita-A"]);
    }

    #[test]
    fn only_full_game_torrents_matching_the_title() {
        let ok = |r: &QRelease| eligible(r, "Game", false);
        assert!(ok(&rel("ok", 1, 1.0)));
        let mut r = rel("dlc", 1, 1.0);
        r.evaluation.as_mut().unwrap().category = "dlc".into();
        assert!(!ok(&r));
        let mut r = rel("vague", 1, 1.0);
        r.evaluation.as_mut().unwrap().title_match = "ambiguous".into();
        assert!(!ok(&r));
        let mut r = rel("rejected", 1, 1.0);
        r.evaluation.as_mut().unwrap().accepted = false;
        assert!(!ok(&r));
        let mut r = rel("nzb", 1, 1.0);
        r.download_type = Some("usenet".into());
        assert!(!ok(&r));
        let mut r = rel("unscored", 1, 1.0);
        r.evaluation = None;
        assert!(!ok(&r));
    }

    fn spinoff(title: &str, category: &str, rejection: &str) -> QRelease {
        let mut r = rel(title, 40, -142.0);
        let e = r.evaluation.as_mut().unwrap();
        e.accepted = false;
        e.title_match = "spinoff".into();
        e.category = category.into();
        e.rejections = vec![crate::questarr::QRejection {
            code: rejection.into(),
        }];
        r
    }

    #[test]
    fn editions_are_the_game_not_a_spinoff() {
        let game = "Snufkin: Melody of Moominvalley";
        for t in [
            "Snufkin Melody of Moominvalley Digital Deluxe Edition v20240308",
            "Snufkin.Melody.of.Moominvalley.Deluxe.Edition-RUNE",
            "Snufkin: Melody of Moominvalley - GOTY Edition",
        ] {
            assert!(is_edition_of(game, t), "{t}");
            assert!(
                eligible(&spinoff(t, "extra", "below_min_score"), game, false),
                "{t}"
            );
        }
        // A bundle with another game, a real spin-off, or a different rejection: no.
        assert!(!is_edition_of(
            game,
            "Moomintroll Winter's Warmth / Snufkin Melody of Moominvalley Deluxe Edition"
        ));
        assert!(!is_edition_of(game, "Snufkin Melody of Moominvalley 2"));
        let t = "Snufkin Melody of Moominvalley Deluxe Edition";
        assert!(!eligible(
            &spinoff(t, "extra", "size_too_small"),
            game,
            false
        ));
        assert!(!eligible(
            &spinoff(t, "dlc", "below_min_score"),
            game,
            false
        ));
    }

    fn judged(title: &str, accepted: bool, title_match: &str, category: &str) -> QRelease {
        let mut r = rel(title, 20, if accepted { 100.0 } else { -150.0 });
        let e = r.evaluation.as_mut().unwrap();
        e.accepted = accepted;
        e.title_match = title_match.into();
        e.category = category.into();
        if !accepted {
            e.rejections = vec![crate::questarr::QRejection {
                code: "below_min_score".into(),
            }];
        }
        r
    }

    // Titles and verdicts as Questarr gave them in real searches.
    #[test]
    fn partial_matches_must_start_with_the_title() {
        let ok = |t: &str| eligible(&judged(t, true, "contains", "main"), "Doom 64", true);
        assert!(ok(
            "DOOM 64 (MULTi5) [FitGirl Repack, Selective Download from 45.6 MB]"
        ));
        assert!(ok("DOOM 64 [ENG] [+BP 5.05]"));
        assert!(ok("DOOM 64 - b8972373 - MULTi5"));
        for t in [
            "Ultimate Doom, Doom II (2): Hell on Earth (GZDoom) [P] [RUS + ENG] (1993-1994, FPS) [Ashes Afterglow, Doom 64]",
            "RetroPie 4.8 [Raspberry Pi 4b] (Ports: Ultimate Doom, Doom 2, SIGIL, Doom 64)",
            "DOOM 64 EX + The Lost Levels [P] [ENG] (1997, FPS) [P2P]",
            "Doom 64 - Absolution (Win32 Port)",
            "Doom 64 [Brutal Mod] [x86, amd64] [ENG] [Native]",
            "DOOM 64 (A0100 V0100) (CUSA16296) PS4 PKG [AUCTOR.TV]",
            "DOOM 64 - b8972373 - MULTi5 - GNU/Linux Wine - jc141",
            "Doom 640",
        ] {
            assert!(!ok(t), "{t}");
        }
    }

    #[test]
    fn other_products_are_skipped_even_on_an_exact_match() {
        let exact = |t: &str, g: &str| eligible(&judged(t, true, "exact", "main"), g, false);
        assert!(!exact(
            "Doki Doki Literature Club Plus! v17.07.2022",
            "Doki Doki Literature Club!"
        ));
        assert!(!exact("shapez 2", "shapez"));
        assert!(!exact("Hades II v1.0", "Hades"));
        assert!(!exact("Celeste Demo", "Celeste"));
        assert!(exact(
            "Doki Doki Literature Club! v1.1.1",
            "Doki Doki Literature Club!"
        ));
        assert!(!exact(
            "Hollow Knight: Silksong v1.0.28324",
            "Hollow Knight"
        ));
        assert!(!exact("Hollow Knight - Silksong", "Hollow Knight"));
        assert!(!exact("Doom 64 - Absolution (Win32 Port)", "Doom 64"));
        assert!(exact("Hollow Knight: Voidheart Edition", "Hollow Knight"));
        assert!(exact("Gravity Circuit - 1.2.1 - MULTi8", "Gravity Circuit"));
        assert!(exact("Gravity Circuit-Razor1911", "Gravity Circuit"));
        assert!(exact("DOOM.64-GoldBerg", "Doom 64"));
        assert!(exact(
            "Vampire Survivors (1.14.105) [amd64] [Multi] [Unity3D]",
            "Vampire Survivors"
        ));
        assert!(exact("Gravity Circuit Build 12344060", "Gravity Circuit"));
    }

    #[test]
    fn console_releases_are_skipped_even_on_an_exact_match() {
        let exact = |t: &str, g: &str| eligible(&judged(t, true, "exact", "main"), g, false);
        assert!(!exact("DOOM 64 [NSP][ENG]", "Doom 64"));
        assert!(!exact("Gravity Circuit [NSZ][ENG]", "Gravity Circuit"));
        assert!(!exact(
            "Gravity Circuit [1.2.1] [amd64] [ENG + 6] [Native] [GOG] [Love2d]",
            "Gravity Circuit"
        ));
        assert!(exact("Doom 64 PROPER-SiMPLEX", "Doom 64"));
        assert!(exact("Gravity Circuit v1 1 0-Razor1911", "Gravity Circuit"));
        // The words only count after the title.
        assert!(exact("Switch N Shoot v1.2", "Switch N Shoot"));
    }

    #[test]
    fn versions_and_details_are_the_game_not_a_spinoff() {
        let spin =
            |t: &str, g: &str, cat: &str| eligible(&judged(t, false, "spinoff", cat), g, false);
        let vs = "Vampire Survivors";
        assert!(spin("Vampire Survivors (v1.16.105 & All DLCs)", vs, "main"));
        assert!(spin("Vampire Survivors v1.10.105a", vs, "main"));
        assert!(spin(
            "Vampire Survivors [P] [RUS + ENG + 10] (2022, Arcade) (20652841 + 7 DLC) [Portable]",
            vs,
            "dlc"
        ));
        assert!(spin(
            "Vampire Survivors v1.12.105 - ALL DLC [Win x64 Multi Portable]",
            vs,
            "dlc"
        ));
        assert!(spin(
            "shapez [P] [RUS + ENG + 21] (2020, Puzzle) (1.5.6) [Portable]",
            "shapez",
            "main"
        ));
        assert!(spin(
            "Gravity Circuit - 1.2.1 - MULTi8",
            "Gravity Circuit",
            "main"
        ));
        assert!(spin("DOOM 64 Build 8972373", "Doom 64", "main"));
        for (t, cat) in [
            // A DLC, a different game, a sequel, Linux builds, a bare DLC listing.
            ("Vampire Survivors: Emergency Meeting", "main"),
            (
                "Vampire Crawlers: The Turbo Wildcard from Vampire Survivors",
                "main",
            ),
            (
                "Vampire Survivors - 0.5.205 [ENG] [Goldberg] [GNU/Linux Native] [johncena141]",
                "main",
            ),
            ("Vampire Survivors v1.12.105", "dlc"),
        ] {
            assert!(!spin(t, vs, cat), "{t}");
        }
        assert!(!spin("shapez 2", "shapez", "main"));
        assert!(!spin("shapez 2 v1.0", "shapez", "main"));
        assert!(!spin("shapez.io v1.4.0", "shapez", "main"));
        assert!(!spin(
            "shapez.io (UPDATE v1.2.2 (07.12.2020)",
            "shapez",
            "update"
        ));
    }

    #[test]
    fn a_full_download_service_is_told_apart() {
        let e = anyhow::anyhow!(
            "questarr: POST /api/downloads returned HTTP 500: All downloaders failed. Errors: TorBox: TorBox queued the torrent instead of starting it (active download limit)"
        );
        assert!(slots_full(&e));
        assert!(!slots_full(&anyhow::anyhow!(
            "questarr: the download client refused \"x\": dead link"
        )));
    }

    #[test]
    fn repacks_only_when_allowed() {
        let game = "Snufkin: Melody of Moominvalley";
        let t = "Snufkin: Melody of Moominvalley - Digital Deluxe Edition (Build 16780083) [FitGirl Repack]";
        let r = spinoff(t, "extra", "below_min_score");
        assert!(!eligible(&r, game, false));
        assert!(eligible(&r, game, true));
        assert!(!eligible(
            &rel("Noita [DODI Repack]", 9, 100.0),
            "Noita",
            false
        ));
    }

    #[test]
    fn earlier_downloads_and_the_blacklist_are_skipped() {
        let old = QGameDownload {
            download_title: "Snufkin Melody of Moominvalley-TENOKE".into(),
            status: "imported".into(),
            ..Default::default()
        };
        let skip = skip_titles(&[old], &["Some.Other-GROUP".into()]);
        assert!(skip.contains(&normalize_title("Snufkin Melody of Moominvalley-TENOKE")));
        assert!(skip.contains(&normalize_title("Some Other-GROUP")));
        assert!(!skip.contains(&normalize_title(
            "Snufkin Melody of Moominvalley v20241218-TENOKE"
        )));
    }

    #[test]
    fn added_times() {
        use serde_json::json;
        assert_eq!(
            added_secs(&json!("2026-12-23T19:25:46.000Z")),
            Some(1798053946)
        );
        assert_eq!(added_secs(&json!(1798053946000_i64)), Some(1798053946));
        assert_eq!(added_secs(&json!(null)), None);
    }

    #[test]
    fn magnet_hashes() {
        assert_eq!(
            magnet_hash("magnet:?xt=urn:btih:0BE2D8F77B89EDE1C3B01A355B6915F9A944483E&dn=Noita")
                .as_deref(),
            Some("0be2d8f77b89ede1c3b01a355b6915f9a944483e")
        );
        // The same hash in base32.
        assert_eq!(
            magnet_hash("magnet:?xt=urn:btih:BPRNR533RHW6DQ5QDI2VW2IV7GUUISB6").as_deref(),
            Some("0be2d8f77b89ede1c3b01a355b6915f9a944483e")
        );
        assert_eq!(magnet_hash("http://indexer/download?id=1"), None);
        assert_eq!(magnet_hash("magnet:?xt=urn:btih:short"), None);
    }

    #[test]
    fn fetch_phase() {
        let l = |status: &str, progress: f64, phase: Option<&str>| QLiveDownload {
            status: status.into(),
            progress,
            phase: phase.map(str::to_string),
            ..Default::default()
        };
        let tb = QDownloader {
            id: "tb".into(),
            kind: "torbox".into(),
            settings: None,
        };
        let qb = QDownloader {
            id: "qb".into(),
            kind: "qbittorrent".into(),
            settings: None,
        };
        assert_eq!(
            fetching(&l("downloading", 12.0, Some("On TorBox")), None),
            Some(12.0)
        );
        assert_eq!(
            fetching(&l("downloading", 40.0, Some("Copying from TorBox")), None),
            None
        );
        assert_eq!(fetching(&l("paused", 0.0, Some("On TorBox")), None), None);
        assert_eq!(
            fetching(&l("downloading", 30.0, None), Some(&tb)),
            Some(30.0)
        );
        assert_eq!(fetching(&l("downloading", 30.0, None), Some(&qb)), None);
    }

    #[tokio::test]
    async fn needs_no_one_until_the_picker_has_looked() {
        let p = Picker::new(
            None,
            Duration::from_secs(600),
            Duration::from_secs(300),
            false,
        )
        .unwrap();
        // No debrid client seen: Questarr (or a person) picks.
        assert!(!p.will_pick("g").await);
        p.inner.lock().await.active = true;
        assert!(p.will_pick("g").await, "not searched yet");
        p.inner.lock().await.backoff.insert("g".into(), (0, 0));
        assert!(p.will_pick("g").await, "slot wait keeps the count at 0");
        p.inner.lock().await.backoff.insert("g".into(), (0, 1));
        assert!(
            !p.will_pick("g").await,
            "searched and found nothing to take"
        );
    }
}
