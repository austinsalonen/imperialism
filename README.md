# Imperialism Map

A county-based "imperialism map" for US sports leagues, written in Rust.
Every county starts out belonging to the nearest team. When a team loses a game,
the winner takes **every county the loser owns**. Step through the season one result
at a time, scrub the timeline, or leave the page open and watch results land live.

Three variants ship ready to run: **NFL**, **FBS** and **FCS** (2026 alignments).
Any US sport works: a variant is just a list of teams with coordinates and colors.

```
cargo run --release -- serve --variant nfl     # http://127.0.0.1:8080
cargo run --release -- serve --variant fbs -p 8081
cargo run --release -- serve --variant fcs -p 8082
```

The shipped `games.toml` files contain **fictional sample results** (the UI shows a
"sample data" badge). Replace them with real results.

## How it works

| Piece | Where | What it does |
| --- | --- | --- |
| TopoJSON decoder | `src/topo.rs` | Reads the us-atlas county file (lon/lat, 1:10m). |
| Albers USA projection | `src/projection.rs` | d3-compatible composite projection: lower 48 + Alaska and Hawaii insets, 975x610 frame. |
| Engine | `src/engine.rs` | Opening territory (nearest seat by great-circle distance), then replays games into per-step diffs. |
| Server | `src/server.rs` | axum: embedded frontend, `/api/map`, `/api/state`, SSE at `/api/events`, `POST /api/games`, `/map.svg`. Watches the variant folder for edits. |
| Renderer | `src/render.rs` | Static SVG export of any step. |
| Client | `assets/app.js` | Builds the SVG, applies step diffs forward/backward, SMIL + CSS animations, standings, live updates. |

The server does all ownership math and ships compact diffs
(`[county, from_team, to_team]` per transfer). The client only applies them, so
stepping back is exact and instant.

## Data

```
scripts/fetch-data.sh      # downloads data/counties-10m.json from us-atlas (~0.8 MB)
```

The repo already contains the file. Territories (PR, VI, GU, ...) are dropped;
Alaska and Hawaii are kept unless `include_alaska_hawaii = false`.

## Variants

A variant is a folder with two files:

```
variants/<name>/league.toml   # league metadata, rules, teams
variants/<name>/games.toml    # results, oldest first
```

`league.toml`:

```toml
teams = [
  { id = "BUF", name = "Buffalo Bills", abbr = "BUF", city = "Orchard Park, NY",
    lat = 42.7738, lon = -78.7870, color = "#00338D", color2 = "#C60C30", group = "AFC East" },
  # ...
]

[league]
name = "NFL"
sport = "American football"
season = "2026"
description = "32 teams · beat a team, take every county it owns"
group_label = "Division"        # what `group` means on a team
include_alaska_hawaii = true
auto_contrast = true            # paint with color2 when color is nearly black

[rules]
loser_keeps_home = false        # true: a team's own home county can never be taken
show_ties = true                # ties appear in the history (nothing changes hands)
```

* `lat`/`lon` is the team's **seat**: its stadium or campus. The opening map is the
  Voronoi diagram of seats, measured along the globe. Two teams that share a stadium
  (Giants/Jets, Rams/Chargers) would leave one of them landless, so nudge one seat
  into the part of the market you want it to start with. `imperialism check` warns
  about landless teams.
* `color2` is used for the strike animation. `abbr` defaults to `id`.
* The `teams` array has to come before the `[league]` and `[rules]` tables (TOML scoping).

`games.toml`:

```toml
sample = false                  # true shows a "sample data" badge

[[games]]
date = "2026-09-13"
label = "Week 1"
winner = "BUF"
loser = "NYJ"
score = [31, 10]                # optional, [winner, loser]
# tie = true                    # optional: a tie, nothing changes hands
# note = "OT"                   # optional free text
```

Games against teams that are not in the league (FBS vs FCS, exhibitions) are skipped
with a warning. Order matters: each game is one step in the history.

To make a new variant, copy a folder and edit the rosters. Nothing in the code is
football-specific: an MLS, NBA, NHL, MLB, or WNBA variant is just a different
`league.toml`.

## Live updates

The page keeps a Server-Sent Events connection open. Whenever the history grows,
viewers sitting at the latest step see the new results animate in one by one; viewers
scrubbing history get a "N new results" badge instead. Three ways to add a result:

```sh
# 1. CLI (appends to games.toml; the running server picks it up within a second)
imperialism add-game --variant nfl --winner BUF --loser MIA --label "Week 5" --score 27-20

# 2. Edit games.toml in any editor and save.

# 3. HTTP, e.g. from a scraper or a bot
IMPERIALISM_TOKEN=secret imperialism serve --variant nfl
curl -X POST localhost:8080/api/games -H 'Authorization: Bearer secret' \
     -H 'Content-Type: application/json' \
     -d '{"date":"2026-10-11","label":"Week 5","winner":"BUF","loser":"MIA","score":[27,20]}'
```

Without `IMPERIALISM_TOKEN` the POST endpoint is open; the server warns at start-up.
Editing `league.toml` (new team, new color) also hot-reloads.

## CLI

```
imperialism serve    --variant nfl [--host 0.0.0.0] [--port 8080]
imperialism check    --variant fbs            # validate, opening territory, history summary
imperialism render   --variant fcs [--step 12] --out map.svg
imperialism add-game --variant nfl --winner X --loser Y [--date D] [--label L] [--score 21-17] [--tie] [--note N]
```

Global flags: `--variants-dir` (default `variants`), `--data` (default `data/counties-10m.json`).
`--variant` also accepts a path to a variant folder.

## Keyboard

`←`/`→` step, `Home`/`End` jump, `Space` play/pause, `Esc` clear team highlight.
Click a team on the map or in the standings to highlight its empire. The URL carries
`#step=N`, so a specific moment can be linked.

## Development

```
cargo test                       # projection sanity tests
RUST_LOG=debug cargo run -- serve --variant nfl
```

Frontend files in `assets/` are embedded into the binary at compile time
(`include_str!`), so a release build is a single executable plus the `data/` and
`variants/` folders.

## Credits

County geometry from [us-atlas](https://github.com/topojson/us-atlas) (US Census
Bureau cartographic boundaries). Projection parameters follow
[d3-geo](https://github.com/d3/d3-geo)'s `geoAlbersUsa`.
