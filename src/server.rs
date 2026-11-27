//! axum server: embedded frontend with compressed results, JSON API, SSE live updates,
//! file watcher, results-feed poller, admin POST.

use crate::codec;
use crate::engine::{self, GameState, MapData};
use crate::espn::{self, LiveGame};
use crate::model::{self, Game, LeagueFile};
use anyhow::{Context, Result};
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        Html, IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use futures::stream::Stream;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};
use tokio::sync::broadcast;
use tokio_stream::{wrappers::BroadcastStream, StreamExt};
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;

#[derive(Clone)]
pub struct SeasonState {
    pub state: Arc<GameState>,
    pub json: Arc<String>,
    /// gzip+base64 of `json`, embedded in the page.
    pub gz: Arc<String>,
}

/// In-progress games pushed to open pages (`/api/live` and SSE `live` messages).
#[derive(Clone, Default, PartialEq, Serialize)]
pub struct LiveSnapshot {
    pub season: String,
    pub games: Vec<LiveGame>,
}

pub struct App {
    pub dir: PathBuf,
    pub map: Arc<MapData>,
    pub map_json: Arc<String>,
    pub map_etag: String,
    pub league: RwLock<Arc<LeagueFile>>,
    pub seasons: RwLock<HashMap<String, SeasonState>>,
    pub version: AtomicU64,
    pub tx: broadcast::Sender<String>,
    pub token: Option<String>,
    pub live: RwLock<Arc<LiveSnapshot>>,
}

impl App {
    fn current(&self) -> String {
        self.league.read().unwrap().league.season.clone()
    }

    fn season(&self, q: Option<&str>) -> Option<SeasonState> {
        let key = q.map(str::to_string).unwrap_or_else(|| self.current());
        self.seasons.read().unwrap().get(&key).cloned()
    }

    /// Re-read league.toml and every season file.
    fn reload(&self) -> Result<Vec<String>> {
        let league = Arc::new(model::load_league(&self.dir)?);
        let version = self.version.fetch_add(1, Ordering::SeqCst) + 1;
        let mut seasons = HashMap::new();
        let current = league.league.season.clone();
        for season in model::list_seasons(&self.dir, &current) {
            let st = engine::season_state(&self.map, &league, &self.dir, &season, version)?;
            for w in &st.warnings {
                tracing::warn!("[{season}] {w}");
            }
            let json = serde_json::to_string(&st)?;
            let gz = codec::gz_b64(&json);
            seasons.insert(season, SeasonState { state: Arc::new(st), json: Arc::new(json), gz: Arc::new(gz) });
        }
        let names: Vec<String> = seasons.keys().cloned().collect();
        *self.league.write().unwrap() = league;
        *self.seasons.write().unwrap() = seasons;
        Ok(names)
    }

    fn broadcast(&self) {
        let version = self.version.load(Ordering::SeqCst);
        let current = self.current();
        let msg = serde_json::json!({ "type": "update", "version": version, "season": current });
        let _ = self.tx.send(msg.to_string());
    }

    fn broadcast_live(&self) {
        let snap = self.live.read().unwrap().clone();
        let msg = serde_json::json!({ "type": "live", "season": snap.season, "games": snap.games });
        let _ = self.tx.send(msg.to_string());
    }
}

pub async fn serve(dir: PathBuf, map: MapData, host: String, port: u16, token: Option<String>) -> Result<()> {
    let map_json = serde_json::to_string(&map)?;
    let map_etag = format!("\"{:016x}\"", fnv1a(map_json.as_bytes()));
    let (tx, _) = broadcast::channel(64);
    let league = Arc::new(model::load_league(&dir)?);
    let app = Arc::new(App {
        dir: dir.clone(),
        map: Arc::new(map),
        map_json: Arc::new(map_json),
        map_etag,
        league: RwLock::new(league),
        seasons: RwLock::new(HashMap::new()),
        version: AtomicU64::new(0),
        tx,
        token,
        live: RwLock::new(Arc::new(LiveSnapshot::default())),
    });
    app.reload().context("initial load")?;
    {
        let cur = app.season(None).context("current season missing")?;
        tracing::info!(
            "{} {}: {} teams, {} counties, {} games; seasons on disk: {}",
            cur.state.league.name,
            cur.state.season,
            cur.state.teams.len(),
            app.map.counties.len(),
            cur.state.steps.len(),
            cur.state.seasons.join(", ")
        );
    }
    if app.token.is_none() {
        tracing::warn!("no IMPERIALISM_TOKEN set: POST /api/games is open to anyone who can reach this server");
    }

    // Watch league.toml and the season files for edits.
    {
        let app = app.clone();
        tokio::spawn(async move {
            let mut last = mtimes(&app.dir);
            loop {
                tokio::time::sleep(Duration::from_millis(1000)).await;
                let now = mtimes(&app.dir);
                if now != last {
                    last = now;
                    match app.reload() {
                        Ok(_) => {
                            tracing::info!("reloaded after file change");
                            app.broadcast();
                        }
                        Err(e) => tracing::error!("reload failed: {e:#}"),
                    }
                }
            }
        });
    }

    // Poll the results feed for the current season.
    if let Some(src) = app.league.read().unwrap().source.clone() {
        if src.poll_secs > 0 {
            let app = app.clone();
            tokio::spawn(async move {
                loop {
                    match sync_once(&app).await {
                        Ok(Some(n)) => tracing::info!("feed: {n} games, season file updated"),
                        Ok(None) => tracing::debug!("feed: no change"),
                        Err(e) => tracing::warn!("feed sync failed: {e:#}"),
                    }
                    tokio::time::sleep(Duration::from_secs(src.poll_secs.max(30))).await;
                }
            });
        }
    }

    // Poll the live scoreboard while games are in progress and push scores to open pages.
    // One request per poll; the interval relaxes to five minutes when nothing is on.
    if let Some(src) = app.league.read().unwrap().source.clone() {
        if src.live_poll_secs > 0 {
            let app = app.clone();
            tokio::spawn(async move {
                let fast = Duration::from_secs(src.live_poll_secs.max(20));
                let slow = Duration::from_secs((src.live_poll_secs * 5).max(300));
                let mut synced_for: HashSet<String> = HashSet::new();
                loop {
                    let wait = match live_once(&app, &mut synced_for).await {
                        Ok(soon) => {
                            if soon {
                                fast
                            } else {
                                slow
                            }
                        }
                        Err(e) => {
                            tracing::warn!("live poll failed: {e:#}");
                            slow
                        }
                    };
                    tokio::time::sleep(wait).await;
                }
            });
        }
    }

    let router = Router::new()
        .route("/", get(index))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/api/map", get(api_map))
        .route("/api/state", get(api_state))
        .route("/api/live", get(api_live))
        .route("/api/events", get(api_events))
        .route("/api/games", post(api_add_game))
        .route("/map.svg", get(api_svg))
        .layer(CompressionLayer::new())
        .layer(CorsLayer::permissive())
        .with_state(app);

    let addr = format!("{host}:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await.with_context(|| format!("binding {addr}"))?;
    tracing::info!("listening on http://{addr}");
    axum::serve(listener, router).await?;
    Ok(())
}

/// Fetch the current season from the configured feed; write the season file if it changed.
async fn sync_once(app: &App) -> Result<Option<usize>> {
    let league = app.league.read().unwrap().clone();
    let Some(src) = &league.source else { return Ok(None) };
    let season = league.league.season.clone();
    let roster: Vec<model::Team> = league.teams.iter().filter(|t| t.active_in(&season)).cloned().collect();
    let fetched = crate::espn::fetch_season(src, &roster, &season).await?;
    let existing = model::load_games(&app.dir, &season, &season)?;
    if serde_json::to_string(&existing.games)? == serde_json::to_string(&fetched.games)? {
        return Ok(None);
    }
    let header = format!(
        "Generated by `imperialism sync` from ESPN on {}. Hand edits here are overwritten by the next sync.",
        model::today_utc()
    );
    model::write_games(&app.dir, &season, &model::GamesFile { sample: false, games: fetched.games.clone() }, &header)?;
    Ok(Some(fetched.games.len()))
}

/// One live poll. Returns true when a game is on or starts within 15 minutes, so the caller
/// polls at the fast interval. A final the season file does not have yet triggers a full sync,
/// once per final (`synced_for`), so a game the season fetch cannot see does not re-sync forever.
async fn live_once(app: &App, synced_for: &mut HashSet<String>) -> Result<bool> {
    let league = app.league.read().unwrap().clone();
    let Some(src) = &league.source else { return Ok(false) };
    let season = league.league.season.clone();
    let roster: Vec<model::Team> = league.teams.iter().filter(|t| t.active_in(&season)).cloned().collect();
    let live = espn::fetch_live(src, &roster).await?;

    let known = model::load_games(&app.dir, &season, &season)?;
    let new_finals: Vec<&String> = live.finals.iter().filter(|id| !known.games.iter().any(|g| &g.id == *id) && !synced_for.contains(*id)).collect();
    if !new_finals.is_empty() {
        synced_for.extend(new_finals.into_iter().cloned());
        match sync_once(app).await {
            Ok(Some(n)) => tracing::info!("live: new final, season file updated ({n} games)"),
            Ok(None) => {}
            Err(e) => tracing::warn!("live: sync after final failed: {e:#}"),
        }
    }

    let snap = Arc::new(LiveSnapshot { season, games: live.games });
    let prev = app.live.read().unwrap().clone();
    if *prev != *snap {
        if !snap.games.is_empty() || !prev.games.is_empty() {
            tracing::info!(
            "live: {} in progress{}",
            snap.games.len(),
            snap.games.iter().map(|g| format!(" · {} {}-{} {} ({})", g.teams[0], g.score[0], g.score[1], g.teams[1], g.detail)).collect::<String>()
            );
        }
        *app.live.write().unwrap() = snap.clone();
        app.broadcast_live();
    }
    let soon = !snap.games.is_empty() || live.next_start.as_deref().is_some_and(|t| starts_within(t, 15 * 60));
    Ok(soon)
}

/// True when the ISO 8601 UTC timestamp (`2026-11-27T20:00Z`) is already past or less than `secs` away.
fn starts_within(iso: &str, secs: u64) -> bool {
    let Some(ts) = parse_utc(iso) else { return false };
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    ts - now < secs as i64
}

/// Minimal `YYYY-MM-DDTHH:MM[:SS]Z` parser (days from civil, no leap seconds).
fn parse_utc(iso: &str) -> Option<i64> {
    let (date, time) = iso.split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.trim_end_matches('Z').split(':').map(|x| x.parse::<i64>().ok());
    let (hh, mm) = (t.next()??, t.next()??);
    let ss = t.next().flatten().unwrap_or(0);
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + hh * 3600 + mm * 60 + ss)
}

fn mtimes(dir: &PathBuf) -> Vec<(String, Option<SystemTime>)> {
    let mut files = vec![dir.join("league.toml"), dir.join("games.toml")];
    if let Ok(rd) = std::fs::read_dir(dir.join("games")) {
        files.extend(rd.flatten().map(|e| e.path()));
    }
    files.sort();
    files
        .iter()
        .map(|p| {
            (
                p.to_string_lossy().to_string(),
                std::fs::metadata(p).and_then(|m| m.modified()).ok(),
            )
        })
        .collect()
}

#[derive(Deserialize)]
struct SeasonQ {
    season: Option<String>,
}

async fn index(State(app): State<Arc<App>>) -> Response {
    let Some(cur) = app.season(None) else {
        return (StatusCode::SERVICE_UNAVAILABLE, "no season loaded").into_response();
    };
    let html = codec::embed(include_str!("../assets/index.html"), &cur.gz, None, false);
    ([(header::CACHE_CONTROL, "no-store")], Html(html)).into_response()
}
async fn app_js() -> Response {
    (
        [(header::CONTENT_TYPE, "application/javascript; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")],
        include_str!("../assets/app.js"),
    )
        .into_response()
}
async fn style_css() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")],
        include_str!("../assets/style.css"),
    )
        .into_response()
}

async fn api_map(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    // Large but immutable for a given binary+data file: cache, but revalidate.
    let etag = app.map_etag.clone();
    if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response();
    }
    let body = app.map_json.as_str().to_owned();
    (
        [
            (header::CONTENT_TYPE, "application/json".to_string()),
            (header::CACHE_CONTROL, "no-cache".to_string()),
            (header::ETAG, etag),
        ],
        body,
    )
        .into_response()
}

async fn api_state(State(app): State<Arc<App>>, Query(q): Query<SeasonQ>) -> Response {
    match app.season(q.season.as_deref()) {
        Some(s) => (
            [(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")],
            s.json.as_str().to_owned(),
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "unknown season").into_response(),
    }
}

async fn api_live(State(app): State<Arc<App>>) -> Response {
    let snap = app.live.read().unwrap().clone();
    ([(header::CACHE_CONTROL, "no-store")], Json(serde_json::json!({ "season": snap.season, "games": snap.games }))).into_response()
}

async fn api_svg(State(app): State<Arc<App>>, Query(q): Query<SeasonQ>) -> Response {
    match app.season(q.season.as_deref()) {
        Some(s) => {
            let svg = crate::render::render_svg(&app.map, &s.state, s.state.steps.len());
            ([(header::CONTENT_TYPE, "image/svg+xml")], svg).into_response()
        }
        None => (StatusCode::NOT_FOUND, "unknown season").into_response(),
    }
}

async fn api_events(State(app): State<Arc<App>>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let version = app.version.load(Ordering::SeqCst);
    let hello = serde_json::json!({ "type": "hello", "version": version, "season": app.current() }).to_string();
    let rx = BroadcastStream::new(app.tx.subscribe()).filter_map(|m| m.ok());
    let stream = futures::stream::once(async move { hello })
        .chain(rx)
        .map(|data| Ok(Event::default().data(data)));
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

async fn api_add_game(
    State(app): State<Arc<App>>,
    Query(q): Query<SeasonQ>,
    headers: HeaderMap,
    Json(game): Json<Game>,
) -> Response {
    if let Some(tok) = &app.token {
        let ok = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.strip_prefix("Bearer ").unwrap_or(v) == tok)
            .unwrap_or(false);
        if !ok {
            return (StatusCode::UNAUTHORIZED, "bad or missing bearer token").into_response();
        }
    }
    let league = app.league.read().unwrap().clone();
    let index = engine::team_index(&league.teams);
    if !index.contains_key(&game.winner.to_ascii_uppercase()) || !index.contains_key(&game.loser.to_ascii_uppercase()) {
        return (StatusCode::BAD_REQUEST, "unknown team id").into_response();
    }
    let current = app.current();
    let season = q.season.unwrap_or_else(|| current.clone());
    if let Err(e) = model::append_game(&app.dir, &season, &current, &game) {
        return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response();
    }
    match app.reload() {
        Ok(_) => {
            app.broadcast();
            let n = app.season(Some(&season)).map(|s| s.state.steps.len()).unwrap_or(0);
            Json(serde_json::json!({ "ok": true, "season": season, "steps": n })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_utc_timestamps() {
        assert_eq!(super::parse_utc("1970-01-01T00:00Z"), Some(0));
        assert_eq!(super::parse_utc("2026-11-27T20:00Z"), Some(1795809600));
        assert_eq!(super::parse_utc("2024-02-29T12:30:15Z"), Some(1709209815));
        assert_eq!(super::parse_utc("garbage"), None);
    }
}
