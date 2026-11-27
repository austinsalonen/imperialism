//! axum server: embedded frontend, JSON API, SSE live updates, file watcher, admin POST.

use crate::engine::{self, GameState, MapData};
use crate::model::{self, Game};
use anyhow::{Context, Result};
use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        Html, IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use futures::stream::Stream;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};
use tokio::sync::broadcast;
use tokio_stream::{wrappers::BroadcastStream, StreamExt};
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;

pub struct App {
    pub dir: PathBuf,
    pub map: Arc<MapData>,
    pub map_json: Arc<String>,
    pub map_etag: String,
    pub state: RwLock<Arc<GameState>>,
    pub state_json: RwLock<Arc<String>>,
    pub version: AtomicU64,
    pub tx: broadcast::Sender<String>,
    pub token: Option<String>,
}

impl App {
    fn reload(&self) -> Result<Arc<GameState>> {
        let league = model::load_league(&self.dir)?;
        let games = model::load_games(&self.dir)?;
        let version = self.version.fetch_add(1, Ordering::SeqCst) + 1;
        let st = Arc::new(engine::replay(&self.map, &league, &games, version));
        let json = serde_json::to_string(&*st)?;
        *self.state.write().unwrap() = st.clone();
        *self.state_json.write().unwrap() = Arc::new(json);
        for w in &st.warnings {
            tracing::warn!("{w}");
        }
        Ok(st)
    }

    fn broadcast(&self, st: &GameState) {
        let msg = serde_json::json!({ "type": "update", "version": st.version, "steps": st.steps.len() });
        let _ = self.tx.send(msg.to_string());
    }
}

pub async fn serve(dir: PathBuf, map: MapData, host: String, port: u16, token: Option<String>) -> Result<()> {
    let map_json = serde_json::to_string(&map)?;
    let map_etag = format!("\"{:016x}\"", fnv1a(map_json.as_bytes()));
    let (tx, _) = broadcast::channel(64);
    let dummy = engine::replay(&map, &model::load_league(&dir)?, &model::GamesFile::default(), 0);
    let app = Arc::new(App {
        dir: dir.clone(),
        map: Arc::new(map),
        map_json: Arc::new(map_json),
        map_etag,
        state: RwLock::new(Arc::new(dummy)),
        state_json: RwLock::new(Arc::new(String::new())),
        version: AtomicU64::new(0),
        tx,
        token,
    });
    let st = app.reload().context("initial load")?;
    tracing::info!(
        "{} {}: {} teams, {} counties, {} games",
        st.league.name,
        st.league.season,
        st.teams.len(),
        app.map.counties.len(),
        st.steps.len()
    );
    if app.token.is_none() {
        tracing::warn!("no IMPERIALISM_TOKEN set: POST /api/games is open to anyone who can reach this server");
    }

    // Watch league.toml / games.toml for edits (polling keeps the dependency list short).
    {
        let app = app.clone();
        tokio::spawn(async move {
            let files = [app.dir.join("games.toml"), app.dir.join("league.toml")];
            let mut last = mtimes(&files);
            loop {
                tokio::time::sleep(Duration::from_millis(1000)).await;
                let now = mtimes(&files);
                if now != last {
                    last = now;
                    match app.reload() {
                        Ok(st) => {
                            tracing::info!("reloaded: {} games", st.steps.len());
                            app.broadcast(&st);
                        }
                        Err(e) => tracing::error!("reload failed: {e:#}"),
                    }
                }
            }
        });
    }

    let router = Router::new()
        .route("/", get(index))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/api/map", get(api_map))
        .route("/api/state", get(api_state))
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

fn mtimes(files: &[PathBuf]) -> Vec<Option<SystemTime>> {
    files
        .iter()
        .map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .collect()
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../assets/index.html"))
}
async fn app_js() -> Response {
    ([(header::CONTENT_TYPE, "application/javascript; charset=utf-8")], include_str!("../assets/app.js")).into_response()
}
async fn style_css() -> Response {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], include_str!("../assets/style.css")).into_response()
}

async fn api_map(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    // The map is large but immutable for a given binary+data file: let browsers cache it,
    // but make them revalidate so a new build is picked up immediately.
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

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

async fn api_state(State(app): State<Arc<App>>) -> Response {
    let body = app.state_json.read().unwrap().as_str().to_owned();
    (
        [(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")],
        body,
    )
        .into_response()
}

async fn api_svg(State(app): State<Arc<App>>) -> Response {
    let st = app.state.read().unwrap().clone();
    let svg = crate::render::render_svg(&app.map, &st, st.steps.len());
    ([(header::CONTENT_TYPE, "image/svg+xml")], svg).into_response()
}

async fn api_events(State(app): State<Arc<App>>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let version = app.state.read().unwrap().version;
    let hello = serde_json::json!({ "type": "hello", "version": version }).to_string();
    let rx = BroadcastStream::new(app.tx.subscribe()).filter_map(|m| m.ok());
    let stream = futures::stream::once(async move { hello })
        .chain(rx)
        .map(|data| Ok(Event::default().data(data)));
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

async fn api_add_game(State(app): State<Arc<App>>, headers: HeaderMap, Json(game): Json<Game>) -> Response {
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
    {
        let st = app.state.read().unwrap();
        let known = |id: &str| st.teams.iter().any(|t| t.id == id);
        if !known(&game.winner) || !known(&game.loser) {
            return (StatusCode::BAD_REQUEST, "unknown team id").into_response();
        }
    }
    if let Err(e) = model::append_game(&app.dir, &game) {
        return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response();
    }
    match app.reload() {
        Ok(st) => {
            app.broadcast(&st);
            Json(serde_json::json!({ "ok": true, "version": st.version, "steps": st.steps.len() })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}
