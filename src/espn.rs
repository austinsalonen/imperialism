//! Results from ESPN's public scoreboard JSON.
//! `https://site.api.espn.com/apis/site/v2/sports/<path>/scoreboard?dates=<year>&seasontype=<t>&week=<w>`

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

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}

pub async fn fetch_season(src: &Source, teams: &[Team], season: &str) -> Result<Fetched> {
    if src.kind != "espn" {
        bail!("unknown source kind {:?} (only \"espn\" is implemented)", src.kind);
    }
    let client = reqwest::Client::builder()
        .user_agent("imperialism-map/0.1")
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let mut requests = Vec::new();
    let mut plan = vec![(2u32, src.regular_weeks), (3u32, src.post_weeks)];
    plan.extend(src.extra.iter().map(|e| (e[0], e[1])));
    for (season_type, weeks) in plan {
        for week in 1..=weeks {
            let mut url = format!(
                "https://site.api.espn.com/apis/site/v2/sports/{}/scoreboard?dates={}&seasontype={}&week={}&limit=400",
                src.path, season, season_type, week
            );
            if let Some(g) = &src.groups {
                url.push_str(&format!("&groups={g}"));
            }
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
    let mut labels: HashMap<(u32, u32), String> = HashMap::new();
    if let Some((_, _, any)) = pages.first() {
        for cal in any["leagues"][0]["calendar"].as_array().into_iter().flatten() {
            let st: u32 = cal["value"].as_str().and_then(|v| v.parse().ok()).unwrap_or(0);
            for e in cal["entries"].as_array().into_iter().flatten() {
                if let (Some(label), Some(w)) = (e["label"].as_str(), e["value"].as_str().and_then(|v| v.parse().ok())) {
                    labels.insert((st, w), label.to_string());
                }
            }
        }
    }

    let index = team_index(teams);
    // Fallback: the feed's "location" ("Georgia", "App State") against our team names.
    let mut by_name: HashMap<String, usize> = HashMap::new();
    for (i, t) in teams.iter().enumerate() {
        by_name.entry(norm(&t.name)).or_insert(i);
    }
    let resolve = |team: &Value| -> (String, Option<usize>) {
        let code = team["abbreviation"].as_str().unwrap_or("").to_string();
        if let Some(&i) = index.get(&code.to_ascii_uppercase()) {
            return (code, Some(i));
        }
        for key in ["location", "shortDisplayName", "displayName"] {
            if let Some(&i) = team[key].as_str().and_then(|n| by_name.get(&norm(n))) {
                return (code, Some(i));
            }
        }
        (code, None)
    };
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
            let comp = &ev["competitions"][0]["competitors"];
            let Some(cs) = comp.as_array() else { continue };
            if cs.len() != 2 {
                continue;
            }
            let score = |c: &Value| c["score"].as_str().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
            let (a, b) = (&cs[0], &cs[1]);
            let (ca, ia) = resolve(&a["team"]);
            let (cb, ib) = resolve(&b["team"]);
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
            let (sa, sb) = (score(a), score(b));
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
