mod codec;
mod engine;
mod espn;
mod geo;
mod model;
mod projection;
mod render;
mod server;
mod topo;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(name = "imperialism", version, about = "County imperialism maps for US sports leagues")]
struct Cli {
    /// Variant name (a folder under --variants-dir) or a path to a variant folder.
    #[arg(short, long, global = true, default_value = "example")]
    variant: String,
    /// Folder that holds the variant folders.
    #[arg(long, global = true, default_value = "variants")]
    variants_dir: PathBuf,
    /// County TopoJSON (lon/lat), e.g. us-atlas counties-10m.json.
    #[arg(long, global = true, default_value = "data/counties-10m.json")]
    data: PathBuf,
    /// Season to work on (default: the league's current season from league.toml).
    #[arg(short, long, global = true)]
    season: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the web server.
    Serve {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(short, long, default_value_t = 8080)]
        port: u16,
    },
    /// Pull real results from the configured feed into games/<season>.toml.
    Sync {
        /// Seasons to fetch: "2026", "2024,2025" or a range "2015-2026". Default: --season / current.
        #[arg(long)]
        seasons: Option<String>,
    },
    /// Write a single self-contained HTML file (map + every season, compressed inline).
    Export {
        #[arg(short, long, default_value = "imperialism.html")]
        out: PathBuf,
    },
    /// Export a static SVG of the map at a step (default: latest).
    Render {
        #[arg(long)]
        step: Option<usize>,
        #[arg(short, long, default_value = "map.svg")]
        out: PathBuf,
    },
    /// Append a result to the season file.
    AddGame {
        #[arg(long)]
        winner: String,
        #[arg(long)]
        loser: String,
        #[arg(long, default_value = "")]
        date: String,
        #[arg(long, default_value = "")]
        label: String,
        /// Winner-loser, e.g. 31-17
        #[arg(long)]
        score: Option<String>,
        #[arg(long)]
        tie: bool,
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Validate a variant and print the opening territory and history summary.
    Check,
    /// Read the live scoreboard once and print JSON: games in progress, finals missing from
    /// the season file, and the next kick-off. For schedulers that rebuild when a game ends.
    Live,
}

fn variant_dir(cli: &Cli) -> Result<PathBuf> {
    let p = Path::new(&cli.variant);
    let dir = if p.is_dir() { p.to_path_buf() } else { cli.variants_dir.join(&cli.variant) };
    if !dir.join("league.toml").exists() {
        bail!("no league.toml in {}", dir.display());
    }
    Ok(dir)
}

fn load_map(cli: &Cli, include_ak_hi: bool) -> Result<engine::MapData> {
    let text = std::fs::read_to_string(&cli.data).with_context(|| {
        format!("reading {} (run scripts/fetch-data.sh to download it)", cli.data.display())
    })?;
    engine::build_map(&text, include_ak_hi)
}

fn parse_seasons(spec: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for part in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some((a, b)) = part.split_once('-') {
            let (a, b): (u32, u32) = (a.trim().parse()?, b.trim().parse()?);
            if b < a {
                bail!("bad season range {part:?}");
            }
            out.extend((a..=b).map(|y| y.to_string()));
        } else {
            out.push(part.to_string());
        }
    }
    Ok(out)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let cli = Cli::parse();
    let dir = variant_dir(&cli)?;
    let league = model::load_league(&dir)?;
    let current = league.league.season.clone();
    if current.is_empty() {
        bail!("league.season must be set in {}", dir.join("league.toml").display());
    }
    let season = cli.season.clone().unwrap_or_else(|| current.clone());

    match &cli.cmd {
        Cmd::Serve { host, port } => {
            let map = load_map(&cli, league.league.include_alaska_hawaii)?;
            let token = std::env::var("IMPERIALISM_TOKEN").ok().filter(|s| !s.is_empty());
            server::serve(dir, map, host.clone(), *port, token).await
        }
        Cmd::Sync { seasons } => {
            let src = league
                .source
                .clone()
                .context("league.toml has no [source] section; add one to use sync")?;
            let list = match seasons {
                Some(spec) => parse_seasons(spec)?,
                None => vec![season.clone()],
            };
            for s in list {
                let roster: Vec<model::Team> = league.teams.iter().filter(|t| t.active_in(&s)).cloned().collect();
                let fetched = espn::fetch_season(&src, &roster, &s).await.with_context(|| format!("season {s}"))?;
                let header = format!(
                    "Generated by `imperialism sync` from ESPN on {}. Hand edits here are overwritten by the next sync.",
                    model::today_utc()
                );
                model::write_games(&dir, &s, &model::GamesFile { sample: false, games: fetched.games.clone() }, &header)?;
                let lower: usize = fetched.unmatched.values().filter(|u| !u.division_one).map(|u| u.games).sum();
                let mut d1: Vec<(&String, &espn::Unmatched)> = fetched.unmatched.iter().filter(|(_, u)| u.division_one).collect();
                d1.sort_by_key(|(_, u)| std::cmp::Reverse(u.games));
                println!(
                    "{s}: {} final games written to {} ({} not yet final; {} games vs lower-division opponents skipped)",
                    fetched.games.len(),
                    dir.join("games").join(format!("{s}.toml")).display(),
                    fetched.pending,
                    lower
                );
                if !d1.is_empty() {
                    println!(
                        "      Division I codes not on this roster (games): {}",
                        d1.iter().map(|(c, u)| format!("{c}={} ({})", u.name, u.games)).collect::<Vec<_>>().join(", ")
                    );
                }
            }
            Ok(())
        }
        Cmd::Live => {
            let src = league.source.as_ref().context("league.toml has no [source] section")?;
            let roster: Vec<model::Team> = league.teams.iter().filter(|t| t.active_in(&current)).cloned().collect();
            let live = espn::fetch_live(src, &roster).await?;
            let known = model::load_games(&dir, &current, &current)?;
            let new_finals: Vec<&String> = live.finals.iter().filter(|id| !known.games.iter().any(|g| &g.id == *id)).collect();
            println!(
                "{}",
                serde_json::json!({
                    "season": current,
                    "in_progress": live.games.len(),
                    "new_finals": new_finals,
                    "next_start": live.next_start,
                })
            );
            Ok(())
        }
        Cmd::Export { out } => {
            let map = load_map(&cli, league.league.include_alaska_hawaii)?;
            let map_json = serde_json::to_string(&map)?;
            let mut seasons = Vec::new();
            for s in model::list_seasons(&dir, &current) {
                let st = engine::season_state(&map, &league, &dir, &s, 0)?;
                seasons.push((s, serde_json::to_string(&st)?));
            }
            // Show the requested season first.
            if let Some(pos) = seasons.iter().position(|(s, _)| *s == season) {
                let first = seasons.remove(pos);
                seasons.insert(0, first);
            }
            let html = codec::static_page(&seasons, &map_json);
            std::fs::write(out, &html)?;
            println!(
                "wrote {} ({} KB, {} seasons: {})",
                out.display(),
                html.len() / 1024,
                seasons.len(),
                seasons.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>().join(", ")
            );
            Ok(())
        }
        Cmd::Render { step, out } => {
            let map = load_map(&cli, league.league.include_alaska_hawaii)?;
            let st = engine::season_state(&map, &league, &dir, &season, 0)?;
            let step = step.unwrap_or(st.steps.len());
            std::fs::write(out, render::render_svg(&map, &st, step))?;
            println!("wrote {} ({} step {step} of {})", out.display(), season, st.steps.len());
            Ok(())
        }
        Cmd::AddGame { winner, loser, date, label, score, tie, note } => {
            let index = engine::team_index(&league.teams);
            for id in [winner, loser] {
                if !index.contains_key(&id.to_ascii_uppercase()) {
                    let ids: Vec<&str> = league.teams.iter().map(|t| t.id.as_str()).collect();
                    bail!("unknown team id {id:?} (ids: {})", ids.join(", "));
                }
            }
            let score = match score {
                Some(s) => {
                    let (a, b) = s.split_once('-').context("score must look like 31-17")?;
                    Some([a.trim().parse()?, b.trim().parse()?])
                }
                None => None,
            };
            let game = model::Game {
                id: String::new(),
                date: date.clone(),
                label: label.clone(),
                winner: winner.clone(),
                loser: loser.clone(),
                score,
                tie: *tie,
                note: note.clone(),
            };
            model::append_game(&dir, &season, &current, &game)?;
            println!("appended to {}", model::games_path(&dir, &season, &current).display());
            Ok(())
        }
        Cmd::Check => {
            let map = load_map(&cli, league.league.include_alaska_hawaii)?;
            let st = engine::season_state(&map, &league, &dir, &season, 0)?;
            println!(
                "{} {} — {} teams, {} counties, {} games{}; seasons on disk: {}",
                st.league.name,
                st.season,
                st.teams.len(),
                map.counties.len(),
                st.steps.len(),
                if st.sample { " (SAMPLE DATA)" } else { "" },
                st.seasons.join(", ")
            );
            for w in &st.warnings {
                println!("warning: {w}");
            }
            let mut counts = vec![0usize; st.teams.len()];
            for &o in &st.initial {
                counts[o] += 1;
            }
            let mut order: Vec<usize> = (0..st.teams.len()).collect();
            order.sort_by_key(|&i| std::cmp::Reverse(counts[i]));
            println!("\nOpening territory (counties):");
            for i in order {
                let home = st.teams[i].home.map(|h| map.counties[h].name.as_str()).unwrap_or("?");
                println!("  {:>4}  {:<5} {:<32} home: {}", counts[i], st.teams[i].abbr, st.teams[i].name, home);
            }
            if !st.steps.is_empty() {
                println!("\nHistory:");
                for s in &st.steps {
                    println!("  {:>3}. {}", s.i, engine::describe(&st, s));
                }
                let final_owner = st.owners_at(st.steps.len());
                let mut fc = vec![0usize; st.teams.len()];
                for &o in &final_owner {
                    fc[o] += 1;
                }
                let mut order: Vec<usize> = (0..st.teams.len()).collect();
                order.sort_by_key(|&i| std::cmp::Reverse(fc[i]));
                println!("\nCurrent standings (counties):");
                for i in order.iter().take(10) {
                    println!("  {:>4}  {}", fc[*i], st.teams[*i].name);
                }
            }
            Ok(())
        }
    }
}
