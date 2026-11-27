//! Results from ESPN's public scoreboard JSON.
//! `https://site.api.espn.com/apis/site/v2/sports/<path>/scoreboard?dates=<year>&seasontype=<t>&week=<w>`
//! Without `dates`/`week` the same endpoint returns the current week, which is what the live
//! poller reads for in-progress scores.

use crate::engine::team_index;
use crate::model::{Game, Source, Team};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub struct Unmatched {
    pub name: String,
    pub games: usize,
    /// The feed lists a conference for it, so it is a Division I program (a likely roster gap)
    /// rather than a lower-division opponent.
    pub division_one: bool,
}

pub struct Fetched {
    pub games: Vec<Game>,
    /// Team codes seen in the feed that match no team, with how often they appeared.
    pub unmatched: BTreeMap<String, Unmatched>,
    pub pending: usize,
}

/// A game in progress between two roster teams.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct LiveGame {
    pub id: String,
    pub label: String,
    /// Clock and period as the feed shows it, e.g. "12:40 - 2nd" or "Halftime".
    pub detail: String,
    pub start: String,
    /// Roster team ids, feed order.
    pub teams: [String; 2],
    pub score: [u32; 2],
}

pub struct Live {
    pub games: Vec<LiveGame>,
    /// Finals on the current scoreboard between roster teams (feed ids, "espn:..."); the caller
    /// compares them with the season file to decide whether a full sync is due.
    pub finals: Vec<String>,
    /// Kick-off of the next game that has not started (ISO 8601), to tighten the poll interval.
    pub next_start: Option<String>,
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("imperialism-map/0.1")
        .timeout(std::time::Duration::from_secs(30))
        .build()?)
}

fn scoreboard_url(src: &Source, query: &str) -> String {
    let mut url = format!("https://site.api.espn.com/apis/site/v2/sports/{}/scoreboard?{query}limit=400", src.path);
    if let Some(g) = &src.groups {
        url.push_str(&format!("&groups={g}"));
    }
    url
}

/// Week labels ("Week 12", "Wild Card", ...) keyed by (season type, week) from a response's calendar.
fn calendar_labels(json: &Value) -> HashMap<(u32, u32), String> {
    let mut labels = HashMap::new();
    for cal in json["leagues"][0]["calendar"].as_array().into_iter().flatten() {
        let st: u32 = cal["value"].as_str().and_then(|v| v.parse().ok()).unwrap_or(0);
        for e in cal["entries"].as_array().into_iter().flatten() {
            if let (Some(label), Some(w)) = (e["label"].as_str(), e["value"].as_str().and_then(|v| v.parse().ok())) {
                labels.insert((st, w), label.to_string());
            }
        }
    }
    labels
}

/// Maps a feed team to a roster index: by code (id/abbr/aliases), then by name.
struct Resolver<'a> {
    teams: &'a [Team],
    index: HashMap<String, usize>,
    by_name: HashMap<String, usize>,
}

impl<'a> Resolver<'a> {
    fn new(teams: &'a [Team]) -> Self {
        let mut by_name: HashMap<String, usize> = HashMap::new();
        for (i, t) in teams.iter().enumerate() {
            by_name.entry(norm(&t.name)).or_insert(i);
        }
        Resolver { teams, index: team_index(teams), by_name }
    }
    fn resolve(&self, team: &Value) -> (String, Option<usize>) {
        let code = team["abbreviation"].as_str().unwrap_or("").to_string();
        if let Some(&i) = self.index.get(&code.to_ascii_uppercase()) {
            return (code, Some(i));
        }
        // Fallback: the feed's "location" ("Georgia", "App State") against our team names.
        for key in ["location", "shortDisplayName", "displayName"] {
            if let Some(&i) = team[key].as_str().and_then(|n| self.by_name.get(&norm(n))) {
                return (code, Some(i));
            }
        }
        (code, None)
    }
}

fn competitors(ev: &Value) -> Option<(&Value, &Value)> {
    let cs = ev["competitions"][0]["competitors"].as_array()?;
    if cs.len() != 2 {
        return None;
    }
    Some((&cs[0], &cs[1]))
}

fn score_of(c: &Value) -> u32 {
    c["score"].as_str().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0)
}

/// In-progress games on the current scoreboard (one request).
pub async fn fetch_live(src: &Source, teams: &[Team]) -> Result<Live> {
    if src.kind != "espn" {
        bail!("unknown source kind {:?} (only \"espn\" is implemented)", src.kind);
    }
    let url = scoreboard_url(src, "");
    let json: Value = client()?.get(&url).send().await.with_context(|| format!("GET {url}"))?.error_for_status()?.json().await?;
    let labels = calendar_labels(&json);
    let season_type = json["season"]["type"].as_u64().unwrap_or(2) as u32;
    let week = json["week"]["number"].as_u64().unwrap_or(0) as u32;
    let label = labels.get(&(season_type, week)).cloned().unwrap_or_else(|| if week > 0 { format!("Week {week}") } else { String::new() });
    let rs = Resolver::new(teams);
    let mut live = Live { games: Vec::new(), finals: Vec::new(), next_start: None };
    for ev in json["events"].as_array().into_iter().flatten() {
        let id = ev["id"].as_str().unwrap_or("");
        let Some((a, b)) = competitors(ev) else { continue };
        let (Some(ia), Some(ib)) = (rs.resolve(&a["team"]).1, rs.resolve(&b["team"]).1) else { continue };
        let start = ev["date"].as_str().unwrap_or("").to_string();
        match ev["status"]["type"]["state"].as_str().unwrap_or("") {
            "in" => live.games.push(LiveGame {
                id: format!("espn:{id}"),
                label: label.clone(),
                detail: ev["status"]["type"]["shortDetail"].as_str().unwrap_or("").to_string(),
                start,
                teams: [rs.teams[ia].id.clone(), rs.teams[ib].id.clone()],
                score: [score_of(a), score_of(b)],
            }),
            "post" => {
                if ev["status"]["type"]["completed"].as_bool().unwrap_or(false) {
                    live.finals.push(format!("espn:{id}"));
                }
            }
            _ => {
                if live.next_start.as_ref().is_none_or(|n| start < *n) && !start.is_empty() {
                    live.next_start = Some(start);
                }
            }
        }
    }
    live.games.sort_by(|x, y| x.start.cmp(&y.start).then(x.id.cmp(&y.id)));
    Ok(live)
}

pub async fn fetch_season(src: &Source, teams: &[Team], season: &str) -> Result<Fetched> {
    if src.kind != "espn" {
        bail!("unknown source kind {:?} (only \"espn\" is implemented)", src.kind);
    }
    let client = client()?;
    let mut requests = Vec::new();
    let mut plan = vec![(2u32, src.regular_weeks), (3u32, src.post_weeks)];
    plan.extend(src.extra.iter().map(|e| (e[0], e[1])));
    for (season_type, weeks) in plan {
        for week in 1..=weeks {
            let url = scoreboard_url(src, &format!("dates={season}&seasontype={season_type}&week={week}&"));
            let client = client.clone();
            requests.push(async move {
                let resp = client.get(&url).send().await.with_context(|| format!("GET {url}"))?;
                let json: Value = resp.error_for_status()?.json().await.with_context(|| format!("decoding {url}"))?;
                Ok::<(u32, u32, Value), anyhow::Error>((season_type, week, json))
            });
        }
    }
    let pages = futures::future::try_join_all(requests).await?;

    // Week labels ("Week 12", "Wild Card", ...) from the calendar in any response.
    let labels = pages.first().map(|(_, _, any)| calendar_labels(any)).unwrap_or_default();
    let rs = Resolver::new(teams);
    let mut games: Vec<Game> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut unmatched: BTreeMap<String, Unmatched> = BTreeMap::new();
    let mut pending = 0;
    for (season_type, week, json) in &pages {
        for ev in json["events"].as_array().into_iter().flatten() {
            let id = ev["id"].as_str().unwrap_or("").to_string();
            if id.is_empty() || !seen.insert(id.clone()) {
                continue;
            }
            if !ev["status"]["type"]["completed"].as_bool().unwrap_or(false) {
                pending += 1;
                continue;
            }
            let Some((a, b)) = competitors(ev) else { continue };
            let (ca, ia) = rs.resolve(&a["team"]);
            let (cb, ib) = rs.resolve(&b["team"]);
            let (Some(ia), Some(ib)) = (ia, ib) else {
                for (c, i, t) in [(ca, ia, a), (cb, ib, b)] {
                    if i.is_none() {
                        let e = unmatched.entry(c).or_insert_with(|| Unmatched {
                            name: t["team"]["location"].as_str().unwrap_or("").to_string(),
                            games: 0,
                            division_one: t["team"]["conferenceId"].is_string(),
                        });
                        e.games += 1;
                    }
                }
                continue;
            };
            let (sa, sb) = (score_of(a), score_of(b));
            let a_wins = a["winner"].as_bool().unwrap_or(sa > sb);
            let tie = sa == sb && !a["winner"].as_bool().unwrap_or(false) && !b["winner"].as_bool().unwrap_or(false);
            let (w, l, sw, sl) = if a_wins || tie { (ia, ib, sa, sb) } else { (ib, ia, sb, sa) };
            let date = ev["date"].as_str().unwrap_or("").to_string();
            games.push(Game {
                id: format!("espn:{id}"),
                date: date.get(0..10).unwrap_or("").to_string(),
                label: labels
                    .get(&(*season_type, *week))
                    .cloned()
                    .unwrap_or_else(|| format!("Week {week}")),
                winner: teams[w].id.clone(),
                loser: teams[l].id.clone(),
                score: Some([sw, sl]),
                tie,
                note: String::new(),
            });
            // keep the full timestamp for ordering
            games.last_mut().unwrap().note = date;
        }
    }
    games.sort_by(|x, y| x.note.cmp(&y.note).then(x.id.cmp(&y.id)));
    for g in &mut games {
        g.note.clear();
    }
    Ok(Fetched { games, unmatched, pending })
}
