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
    #[serde(default)]
    pub teams: Vec<Team>,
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

pub fn load_games(dir: &Path) -> Result<GamesFile> {
    let path = dir.join("games.toml");
    if !path.exists() {
        return Ok(GamesFile::default());
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let gf: GamesFile = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    Ok(gf)
}

/// Append one game to games.toml without disturbing the rest of the file.
pub fn append_game(dir: &Path, game: &Game) -> Result<()> {
    use std::io::Write;
    let path = dir.join("games.toml");
    let mut block = String::from("\n[[games]]\n");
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
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    f.write_all(block.as_bytes())?;
    Ok(())
}

fn toml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}
