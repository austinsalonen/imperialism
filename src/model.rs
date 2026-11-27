//! Variant configuration: `league.toml` (league, rules, teams) and `games.toml` (results).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeagueFile {
    pub league: League,
    #[serde(default)]
    pub rules: Rules,
    /// Optional results feed used by `imperialism sync` and the server's poller.
    #[serde(default)]
    pub source: Option<Source>,
    #[serde(default)]
    pub teams: Vec<Team>,
}

/// Where real results come from. Only `kind = "espn"` is implemented: ESPN's public
/// scoreboard JSON (`site.api.espn.com/apis/site/v2/sports/<path>/scoreboard`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub kind: String,
    /// ESPN sport path, e.g. "football/nfl" or "football/college-football".
    pub path: String,
    /// ESPN `groups` filter (college football: 80 = FBS, 81 = FCS).
    #[serde(default)]
    pub groups: Option<String>,
    #[serde(default = "default_regular_weeks")]
    pub regular_weeks: u32,
    #[serde(default = "default_post_weeks")]
    pub post_weeks: u32,
    /// Extra ESPN (season_type, weeks) pairs to fetch besides regular (2) and postseason (3),
    /// e.g. `[[5, 11], [6, 1]]` for the FCS spring season of 2020-21.
    #[serde(default)]
    pub extra: Vec<[u32; 2]>,
    /// The server re-fetches this often (seconds). 0 disables polling.
    #[serde(default)]
    pub poll_secs: u64,
    /// While games are in progress the server polls the live scoreboard this often (seconds)
    /// and pushes scores to open pages. 0 disables live polling.
    #[serde(default = "default_live_poll_secs")]
    pub live_poll_secs: u64,
}

fn default_regular_weeks() -> u32 {
    18
}
fn default_post_weeks() -> u32 {
    5
}
fn default_live_poll_secs() -> u64 {
    60
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct League {
    pub name: String,
    #[serde(default)]
    pub sport: String,
    #[serde(default)]
    pub season: String,
    #[serde(default)]
    pub description: String,
    /// Label for the grouping field on teams (e.g. "Conference", "Division").
    #[serde(default = "default_group_label")]
    pub group_label: String,
    /// Include Alaska and Hawaii in the map/territory (default true).
    #[serde(default = "default_true")]
    pub include_alaska_hawaii: bool,
    /// Use `color2` as the map fill when `color` is nearly black (default true).
    #[serde(default = "default_true")]
    pub auto_contrast: bool,
}

fn default_group_label() -> String {
    "Conference".into()
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Rules {
    /// If true, a team never loses the county containing its seat.
    #[serde(default)]
    pub loser_keeps_home: bool,
    /// If true, ties transfer nothing but still appear in the history (default). If false, ties are dropped.
    #[serde(default = "default_true")]
    pub show_ties: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Team {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub abbr: String,
    #[serde(default)]
    pub city: String,
    /// Seat of power (stadium/campus). Initial territory = counties nearest this point.
    pub lat: f64,
    pub lon: f64,
    pub color: String,
    #[serde(default)]
    pub color2: String,
    #[serde(default)]
    pub group: String,
    /// Other codes this team goes by in results feeds (ESPN calls Washington "WSH").
    #[serde(default)]
    pub aliases: Vec<String>,
    /// First / last season (inclusive) the team belongs to this league. Lets one roster
    /// cover years of realignment: a team that moved up in 2022 has `from = 2022` here and
    /// `until = 2021` in the lower league's file.
    #[serde(default)]
    pub from: Option<u32>,
    #[serde(default)]
    pub until: Option<u32>,
}

impl Team {
    pub fn active_in(&self, season: &str) -> bool {
        let Ok(y) = season.parse::<u32>() else { return true };
        self.from.is_none_or(|f| y >= f) && self.until.is_none_or(|u| y <= u)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GamesFile {
    /// Mark the file as demo data; the UI shows a "sample data" badge.
    #[serde(default)]
    pub sample: bool,
    #[serde(default)]
    pub games: Vec<Game>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Game {
    /// Stable id from the source feed (e.g. "espn:401872656"); empty for hand-entered games.
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub date: String,
    /// Display label, e.g. "Week 3" or "Nov 14".
    #[serde(default)]
    pub label: String,
    pub winner: String,
    pub loser: String,
    /// `[winner_points, loser_points]`
    #[serde(default)]
    pub score: Option<[u32; 2]>,
    #[serde(default)]
    pub tie: bool,
    #[serde(default)]
    pub note: String,
}

pub fn load_league(dir: &Path) -> Result<LeagueFile> {
    let path = dir.join("league.toml");
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let mut lf: LeagueFile = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    let mut seen = HashSet::new();
    for t in &mut lf.teams {
        if t.abbr.is_empty() {
            t.abbr = t.id.clone();
        }
        if t.color2.is_empty() {
            t.color2 = "#ffffff".into();
        }
        if !seen.insert(t.id.clone()) {
            bail!("duplicate team id {:?} in {}", t.id, path.display());
        }
    }
    if lf.teams.is_empty() {
        bail!("{} defines no teams", path.display());
    }
    Ok(lf)
}

/// Results live in `games/<season>.toml`. A legacy single `games.toml` serves the league's
/// current season when no per-season file exists.
pub fn games_path(dir: &Path, season: &str, current: &str) -> std::path::PathBuf {
    let per_season = dir.join("games").join(format!("{season}.toml"));
    if !per_season.exists() && season == current && dir.join("games.toml").exists() {
        return dir.join("games.toml");
    }
    per_season
}

/// Seasons with a results file, newest first; always includes `current`.
pub fn list_seasons(dir: &Path, current: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir.join("games"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.strip_suffix(".toml").map(|s| s.to_string())
        })
        .collect();
    if !out.iter().any(|s| s == current) {
        out.push(current.to_string());
    }
    out.sort_by(|a, b| b.cmp(a));
    out.dedup();
    out
}

pub fn load_games(dir: &Path, season: &str, current: &str) -> Result<GamesFile> {
    let path = games_path(dir, season, current);
    if !path.exists() {
        return Ok(GamesFile::default());
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let gf: GamesFile = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    Ok(gf)
}

/// One `[[games]]` block.
fn game_block(game: &Game) -> String {
    let mut block = String::from("\n[[games]]\n");
    if !game.id.is_empty() {
        block.push_str(&format!("id = {}\n", toml_str(&game.id)));
    }
    block.push_str(&format!("date = {}\n", toml_str(&game.date)));
    if !game.label.is_empty() {
        block.push_str(&format!("label = {}\n", toml_str(&game.label)));
    }
    block.push_str(&format!("winner = {}\n", toml_str(&game.winner)));
    block.push_str(&format!("loser = {}\n", toml_str(&game.loser)));
    if let Some([w, l]) = game.score {
        block.push_str(&format!("score = [{w}, {l}]\n"));
    }
    if game.tie {
        block.push_str("tie = true\n");
    }
    if !game.note.is_empty() {
        block.push_str(&format!("note = {}\n", toml_str(&game.note)));
    }
    block
}

/// Rewrite a season file from scratch (used by `sync`; hand edits in the file are replaced).
pub fn write_games(dir: &Path, season: &str, games: &GamesFile, header: &str) -> Result<()> {
    let path = dir.join("games").join(format!("{season}.toml"));
    std::fs::create_dir_all(dir.join("games"))?;
    let mut text = String::new();
    for line in header.lines() {
        text.push_str("# ");
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(&format!("sample = {}\n", games.sample));
    for g in &games.games {
        text.push_str(&game_block(g));
    }
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
}

/// Append one game to a season file without disturbing the rest of it.
pub fn append_game(dir: &Path, season: &str, current: &str, game: &Game) -> Result<()> {
    use std::io::Write;
    let path = games_path(dir, season, current);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let block = game_block(game);
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    f.write_all(block.as_bytes())?;
    Ok(())
}

/// Today's UTC date as YYYY-MM-DD (no chrono dependency).
pub fn today_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let z = secs.div_euclid(86400) + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

fn toml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}
