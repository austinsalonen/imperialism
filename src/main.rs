mod engine;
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
    #[arg(short, long, global = true, default_value = "nfl")]
    variant: String,
    /// Folder that holds the variant folders.
    #[arg(long, global = true, default_value = "variants")]
    variants_dir: PathBuf,
    /// County TopoJSON (lon/lat), e.g. us-atlas counties-10m.json.
    #[arg(long, global = true, default_value = "data/counties-10m.json")]
    data: PathBuf,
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
    /// Export a static SVG of the map at a step (default: latest).
    Render {
        #[arg(long)]
        step: Option<usize>,
        #[arg(short, long, default_value = "map.svg")]
        out: PathBuf,
    },
    /// Append a result to games.toml.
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

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let cli = Cli::parse();
    let dir = variant_dir(&cli)?;
    let league = model::load_league(&dir)?;

    match &cli.cmd {
        Cmd::Serve { host, port } => {
            let map = load_map(&cli, league.league.include_alaska_hawaii)?;
            let token = std::env::var("IMPERIALISM_TOKEN").ok().filter(|s| !s.is_empty());
            server::serve(dir, map, host.clone(), *port, token).await
        }
        Cmd::Render { step, out } => {
            let map = load_map(&cli, league.league.include_alaska_hawaii)?;
            let games = model::load_games(&dir)?;
            let st = engine::replay(&map, &league, &games, 0);
            let step = step.unwrap_or(st.steps.len());
            std::fs::write(out, render::render_svg(&map, &st, step))?;
            println!("wrote {} (step {step} of {})", out.display(), st.steps.len());
            Ok(())
        }
        Cmd::AddGame { winner, loser, date, label, score, tie, note } => {
            let ids: Vec<&str> = league.teams.iter().map(|t| t.id.as_str()).collect();
            for id in [winner, loser] {
                if !ids.contains(&id.as_str()) {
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
                date: date.clone(),
                label: label.clone(),
                winner: winner.clone(),
                loser: loser.clone(),
                score,
                tie: *tie,
                note: note.clone(),
            };
            model::append_game(&dir, &game)?;
            println!("appended to {}", dir.join("games.toml").display());
            Ok(())
        }
        Cmd::Check => {
            let map = load_map(&cli, league.league.include_alaska_hawaii)?;
            let games = model::load_games(&dir)?;
            let st = engine::replay(&map, &league, &games, 0);
            println!(
                "{} {} — {} teams, {} counties, {} games{}",
                st.league.name,
                st.league.season,
                st.teams.len(),
                map.counties.len(),
                st.steps.len(),
                if st.sample { " (SAMPLE DATA)" } else { "" }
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
