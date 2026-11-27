//! Builds the projected county map and replays game results into an ownership history.

use crate::geo;
use crate::model::{GamesFile, League, LeagueFile, Rules};
use crate::projection::{AlbersUsa, Region};
use crate::topo::Topology;
use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Serialize, Clone)]
pub struct County {
    pub id: String,
    pub name: String,
    pub state: String,
    /// SVG path data in map pixel space.
    pub d: String,
    /// Projected centroid.
    pub x: f64,
    pub y: f64,
    /// Geographic centroid (used for nearest-seat assignment).
    #[serde(skip)]
    pub lon: f64,
    #[serde(skip)]
    pub lat: f64,
    /// Projected area (pixel^2); proportional to land area since Albers is equal-area.
    pub area: f64,
}

#[derive(Serialize, Clone)]
pub struct StateOutline {
    pub id: String,
    pub d: String,
}

#[derive(Serialize)]
pub struct MapData {
    pub width: f64,
    pub height: f64,
    pub counties: Vec<County>,
    pub states: Vec<StateOutline>,
    /// Indexes of the counties that share a border with each county.
    pub neighbors: Vec<Vec<usize>>,
    #[serde(skip)]
    pub polygons: Vec<Vec<Vec<Vec<(f64, f64)>>>>,
    #[serde(skip)]
    pub proj: AlbersUsa,
}

pub fn build_map(topojson: &str, include_alaska_hawaii: bool) -> Result<MapData> {
    let topo = Topology::parse(topojson)?;
    let proj = AlbersUsa::standard();
    let keep = |id: &str| -> bool {
        let state: u32 = id.get(0..2).and_then(|s| s.parse().ok()).unwrap_or(99);
        if state > 56 {
            return false; // territories (PR, VI, GU, ...) are outside the Albers USA frame
        }
        include_alaska_hawaii || (state != 2 && state != 15)
    };

    let mut counties = Vec::new();
    let mut polygons = Vec::new();
    let mut arc_users: HashMap<usize, Vec<usize>> = HashMap::new();
    for f in topo.features("counties").context("counties layer")? {
        if !keep(&f.id) {
            continue;
        }
        let region = Region::from_state_fips(&f.id[0..2]);
        let (_, lon, lat) = geo::polygons_area_centroid(&f.polygons);
        let projected: Vec<Vec<Vec<(f64, f64)>>> = f
            .polygons
            .iter()
            .map(|poly| {
                poly.iter()
                    .map(|ring| ring.iter().map(|&(lo, la)| proj.project_in(region, lo, la)).collect())
                    .collect()
            })
            .collect();
        let (area, x, y) = geo::polygons_area_centroid(&projected);
        for &a in &f.arcs {
            arc_users.entry(a).or_default().push(counties.len());
        }
        counties.push(County {
            state: f.id[0..2].to_string(),
            id: f.id,
            name: f.name,
            d: geo::svg_path(&projected),
            x,
            y,
            lon,
            lat,
            area,
        });
        polygons.push(projected);
    }

    let mut neighbors: Vec<Vec<usize>> = vec![Vec::new(); counties.len()];
    for users in arc_users.values() {
        for &a in users {
            for &b in users {
                if a != b && !neighbors[a].contains(&b) {
                    neighbors[a].push(b);
                }
            }
        }
    }

    let mut states = Vec::new();
    for f in topo.features("states").context("states layer")? {
        if !keep(&f.id) {
            continue;
        }
        let region = Region::from_state_fips(&f.id);
        let projected: Vec<Vec<Vec<(f64, f64)>>> = f
            .polygons
            .iter()
            .map(|poly| {
                poly.iter()
                    .map(|ring| ring.iter().map(|&(lo, la)| proj.project_in(region, lo, la)).collect())
                    .collect()
            })
            .collect();
        states.push(StateOutline { id: f.id, d: geo::svg_path(&projected) });
    }

    Ok(MapData { width: proj.width, height: proj.height, counties, states, neighbors, polygons, proj })
}

#[derive(Serialize, Clone)]
pub struct TeamOut {
    pub id: String,
    pub name: String,
    pub abbr: String,
    pub city: String,
    pub color: String,
    pub color2: String,
    /// Color actually painted on the map (primary unless it is too dark to tell apart).
    pub fill: String,
    pub group: String,
    pub x: f64,
    pub y: f64,
    /// Index of the county containing the seat, if any.
    pub home: Option<usize>,
}

#[derive(Serialize, Clone)]
pub struct Step {
    pub i: usize,
    pub date: String,
    pub label: String,
    pub winner: usize,
    pub loser: usize,
    pub score: Option<[u32; 2]>,
    pub tie: bool,
    pub note: String,
    /// Counties that moved from `loser` to `winner` at this step (indexes into the map).
    pub transfers: Vec<usize>,
}

#[derive(Serialize, Clone)]
pub struct GameState {
    pub version: u64,
    /// Season this state describes, and every season that has a results file.
    pub season: String,
    pub seasons: Vec<String>,
    pub league: League,
    pub rules: Rules,
    pub sample: bool,
    pub teams: Vec<TeamOut>,
    /// Owner team index per county at step 0.
    pub initial: Vec<usize>,
    pub steps: Vec<Step>,
    pub warnings: Vec<String>,
}

impl GameState {
    /// Ownership after `step` games (0 = initial).
    pub fn owners_at(&self, step: usize) -> Vec<usize> {
        let mut owner = self.initial.clone();
        for s in self.steps.iter().take(step) {
            for &c in &s.transfers {
                owner[c] = s.winner;
            }
        }
        owner
    }
}

pub fn replay(map: &MapData, league: &LeagueFile, games: &GamesFile, version: u64) -> GameState {
    let mut warnings = Vec::new();

    let teams: Vec<TeamOut> = league
        .teams
        .iter()
        .map(|t| {
            let (x, y) = map.proj.project(t.lon, t.lat);
            let home = map
                .polygons
                .iter()
                .position(|p| geo::point_in_polygons(p, x, y))
                .or_else(|| nearest_county(map, x, y));
            TeamOut {
                id: t.id.clone(),
                name: t.name.clone(),
                abbr: t.abbr.clone(),
                city: t.city.clone(),
                color: t.color.clone(),
                color2: t.color2.clone(),
                fill: map_fill(&t.color, &t.color2, league.league.auto_contrast),
                group: t.group.clone(),
                x,
                y,
                home,
            }
        })
        .collect();

    // Initial territory: every county goes to the team whose seat is nearest (great-circle).
    let initial: Vec<usize> = map
        .counties
        .iter()
        .map(|c| {
            let mut best = 0;
            let mut best_d = f64::INFINITY;
            for (i, t) in league.teams.iter().enumerate() {
                let d = geo::haversine_km(c.lon, c.lat, t.lon, t.lat);
                if d < best_d {
                    best_d = d;
                    best = i;
                }
            }
            best
        })
        .collect();

    let mut counts = vec![0usize; teams.len()];
    for &o in &initial {
        counts[o] += 1;
    }
    for (i, t) in teams.iter().enumerate() {
        if counts[i] == 0 {
            warnings.push(format!(
                "{} ({}) starts with no counties: another team's seat is nearer to every county. Nudge its lat/lon to split the market.",
                t.name, t.id
            ));
        }
    }

    let index = team_index(&league.teams);
    let mut owner = initial.clone();
    let mut steps = Vec::new();
    for (n, g) in games.games.iter().enumerate() {
        let (Some(&w), Some(&l)) = (
            index.get(&g.winner.to_ascii_uppercase()),
            index.get(&g.loser.to_ascii_uppercase()),
        ) else {
            warnings.push(format!(
                "game #{} ({} over {}): unknown team id, skipped",
                n + 1,
                g.winner,
                g.loser
            ));
            continue;
        };
        if w == l {
            warnings.push(format!("game #{}: winner and loser are both {}, skipped", n + 1, g.winner));
            continue;
        }
        let mut transfers = Vec::new();
        if g.tie {
            if !league.rules.show_ties {
                continue;
            }
        } else {
            for (ci, o) in owner.iter_mut().enumerate() {
                if *o != l {
                    continue;
                }
                if league.rules.loser_keeps_home && teams[l].home == Some(ci) {
                    continue;
                }
                transfers.push(ci);
                *o = w;
            }
        }
        steps.push(Step {
            i: steps.len() + 1,
            date: g.date.clone(),
            label: g.label.clone(),
            winner: w,
            loser: l,
            score: g.score,
            tie: g.tie,
            note: g.note.clone(),
            transfers,
        });
    }

    GameState {
        version,
        season: String::new(),
        seasons: Vec::new(),
        league: league.league.clone(),
        rules: league.rules.clone(),
        sample: games.sample,
        teams,
        initial,
        steps,
        warnings,
    }
}

/// A connected region of one team's territory.
pub struct Territory {
    pub team: usize,
    pub area: f64,
    /// Label anchor: the owned county centroid nearest the region's area-weighted centroid.
    pub x: f64,
    pub y: f64,
}

/// Split the ownership map into connected regions (flood fill over county adjacency).
pub fn territories(map: &MapData, owner: &[usize]) -> Vec<Territory> {
    let mut seen = vec![false; owner.len()];
    let mut out = Vec::new();
    for start in 0..owner.len() {
        if seen[start] {
            continue;
        }
        let team = owner[start];
        let mut stack = vec![start];
        let mut members = Vec::new();
        seen[start] = true;
        while let Some(c) = stack.pop() {
            members.push(c);
            for &n in &map.neighbors[c] {
                if !seen[n] && owner[n] == team {
                    seen[n] = true;
                    stack.push(n);
                }
            }
        }
        let (mut area, mut sx, mut sy) = (0.0, 0.0, 0.0);
        for &c in &members {
            let k = &map.counties[c];
            area += k.area;
            sx += k.x * k.area;
            sy += k.y * k.area;
        }
        let (cx, cy) = if area > 0.0 { (sx / area, sy / area) } else { (map.counties[start].x, map.counties[start].y) };
        let anchor = members
            .iter()
            .map(|&c| &map.counties[c])
            .min_by(|a, b| {
                let da = (a.x - cx).powi(2) + (a.y - cy).powi(2);
                let db = (b.x - cx).powi(2) + (b.y - cy).powi(2);
                da.partial_cmp(&db).unwrap()
            })
            .unwrap();
        out.push(Territory { team, area, x: anchor.x, y: anchor.y });
    }
    out
}

/// Relative luminance of a #rrggbb color (0 = black, 1 = white).
pub fn luminance(hex: &str) -> f64 {
    let h = hex.trim_start_matches('#');
    if h.len() != 6 {
        return 0.5;
    }
    let ch = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(128) as f64 / 255.0;
    let lin = |c: f64| if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(ch(0)) + 0.7152 * lin(ch(2)) + 0.0722 * lin(ch(4))
}

/// Mix a #rrggbb color toward white by `t` (0..1).
pub fn lighten(hex: &str, t: f64) -> String {
    let h = hex.trim_start_matches('#');
    if h.len() != 6 {
        return hex.to_string();
    }
    let ch = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(128) as f64;
    let mix = |c: f64| (c + (255.0 - c) * t).round() as u8;
    format!("#{:02X}{:02X}{:02X}", mix(ch(0)), mix(ch(2)), mix(ch(4)))
}

fn map_fill(color: &str, color2: &str, auto: bool) -> String {
    if !auto || luminance(color) >= 0.03 {
        return color.to_string();
    }
    let l2 = luminance(color2);
    if (0.08..=0.8).contains(&l2) {
        color2.to_string()
    } else {
        // Secondary is unusable (white, black, missing): brighten the primary instead.
        lighten(color, 0.4)
    }
}

/// Load one season's results from the variant folder and replay them.
pub fn season_state(map: &MapData, league: &LeagueFile, dir: &std::path::Path, season: &str, version: u64) -> Result<GameState> {
    let current = league.league.season.as_str();
    let games = crate::model::load_games(dir, season, current)?;
    // Only teams that were members that season take part.
    let mut league = league.clone();
    league.teams.retain(|t| t.active_in(season));
    let mut st = replay(map, &league, &games, version);
    st.season = season.to_string();
    st.seasons = crate::model::list_seasons(dir, current);
    Ok(st)
}

/// Upper-cased id / abbreviation / alias -> team index.
pub fn team_index(teams: &[crate::model::Team]) -> HashMap<String, usize> {
    let mut m = HashMap::new();
    for (i, t) in teams.iter().enumerate() {
        for k in std::iter::once(&t.id).chain(std::iter::once(&t.abbr)).chain(t.aliases.iter()) {
            m.entry(k.to_ascii_uppercase()).or_insert(i);
        }
    }
    m
}

fn nearest_county(map: &MapData, x: f64, y: f64) -> Option<usize> {
    map.counties
        .iter()
        .enumerate()
        .min_by(|a, b| {
            let da = (a.1.x - x).powi(2) + (a.1.y - y).powi(2);
            let db = (b.1.x - x).powi(2) + (b.1.y - y).powi(2);
            da.partial_cmp(&db).unwrap()
        })
        .map(|(i, _)| i)
}

/// Convenience used by the CLI: a one-line summary of a game.
pub fn describe(state: &GameState, s: &Step) -> String {
    let w = &state.teams[s.winner];
    let l = &state.teams[s.loser];
    let score = s
        .score
        .map(|[a, b]| format!(" {a}-{b}"))
        .unwrap_or_default();
    if s.tie {
        format!("{} {} tied {}{}", s.label, w.abbr, l.abbr, score)
    } else {
        format!(
            "{} {} beat {}{}: +{} counties",
            s.label,
            w.abbr,
            l.abbr,
            score,
            s.transfers.len()
        )
    }
}
