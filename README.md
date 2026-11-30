# Imperialism Map

A county-based "imperialism map" for US sports leagues, written in Rust.
Every county starts out belonging to the nearest team. When a team loses a game,
the winner takes **every county the loser owns**. Step through the season one result
at a time, scrub the timeline, or leave the page open and watch results land live.

This repo is the template: the engine, server, client and a fictional eight-team
`example` variant. Real leagues live in their own variant repos (NFL, FBS and FCS are
kept private) and are cloned into `variants/<name>/`, which is git-ignored here. Any US
sport works: a variant is just a list of teams with coordinates and colors, plus
results that `imperialism sync` pulls from ESPN's public scoreboard.

```
cargo run --release -- serve                   # example variant, http://127.0.0.1:8080

git clone <your-nfl-repo> variants/nfl         # a real league: clone it in, then
cargo run --release -- serve --variant nfl     # http://127.0.0.1:8080
cargo run --release -- serve --variant fbs -p 8081
cargo run --release -- serve --variant fcs -p 8082
```

Season files produced by `imperialism sync` are real results. A file with
`sample = true` (the example variant) shows a "sample data" badge in the UI.

## How it works

| Piece | Where | What it does |
| --- | --- | --- |
| TopoJSON decoder | `src/topo.rs` | Reads the us-atlas county file (lon/lat, 1:10m). |
| Albers USA projection | `src/projection.rs` | d3-compatible composite projection: lower 48 + Alaska and Hawaii insets, 975x610 frame. |
| Engine | `src/engine.rs` | Opening territory (nearest seat by great-circle distance), then replays games into per-step diffs. |
| Server | `src/server.rs` | axum: page with the current season embedded as gzip+base64, `/api/map`, `/api/state?season=`, SSE at `/api/events`, `POST /api/games`, `/map.svg`. Watches the variant folder for edits and polls the results feed. |
| Results feed | `src/espn.rs` | Pulls completed games from ESPN's public scoreboard JSON for any season. |
| Codec | `src/codec.rs` | gzip+base64 blobs and the self-contained static export. |
| Renderer | `src/render.rs` | Static SVG export of any step. |
| Client | `assets/app.js` | Builds the SVG, applies step diffs forward/backward, SMIL + CSS animations, standings, live updates. |

The server does all ownership math and ships compact diffs (the county indexes that
changed hands at each step). The whole season is gzip+base64 encoded and embedded in
the page (about 27 KB for a full NFL season), decoded in the browser with
`DecompressionStream`. The client only applies diffs, so stepping back is exact and
instant.

## Data

```
scripts/fetch-data.sh      # downloads data/counties-10m.json from us-atlas (~0.8 MB)
```

The repo already contains the file. Territories (PR, VI, GU, ...) are dropped;
Alaska and Hawaii are kept unless `include_alaska_hawaii = false`.

## Variants

A variant is a folder:

```
variants/<name>/league.toml        # league metadata, rules, teams, optional results feed
variants/<name>/games/<season>.toml # results for one season, oldest first
```

Every season file becomes an entry in the page's season picker. `league.season` names
the current season: the one embedded in the page, polled from the feed, and used by
commands when `--season` is not given.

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

[source]                        # optional: where `sync` and the server's poller get results
kind = "espn"
path = "football/nfl"           # ESPN sport path; college: "football/college-football"
# groups = "80"                 # ESPN group filter (college: 80 = FBS, 81 = FCS)
regular_weeks = 18
post_weeks = 5
poll_secs = 600                 # server re-fetches the current season this often; 0 = off
live_poll_secs = 60             # while games are on, poll the live scoreboard this often; 0 = off
```

* `lat`/`lon` is the team's **seat**: its stadium or campus. The opening map is the
  Voronoi diagram of seats, measured along the globe. Two teams that share a stadium
  (Giants/Jets, Rams/Chargers) would leave one of them landless, so nudge one seat
  into the part of the market you want it to start with. `imperialism check` warns
  about landless teams.
* `color2` is used for the strike animation. `abbr` defaults to `id`.
* `aliases` lists other codes a team goes by in the feed (`WSH` for Washington; `OAK`,
  `SD`, `STL` for relocated franchises; ESPN's older college codes), so older seasons
  replay onto today's seat. The feed's team name is also tried, so most codes match
  without an alias.
* `from` / `until` give the first and last season a team belongs to this league. One
  roster then covers years of realignment: James Madison has `until = 2021` in FCS and
  `from = 2022` in FBS. `group` (conference) is the current one and is not tracked per
  season.
* The `teams` array has to come before the `[league]` and `[rules]` tables (TOML scoping).

`games/2026.toml`:

```toml
sample = false                  # true shows a "sample data" badge

[[games]]
id = "espn:401872656"           # optional: stable id from the feed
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

To make a new variant, follow [docs/new-variant.md](docs/new-variant.md) (a step-by-step
recipe, including the ESPN settings for NFL, FBS and FCS), or copy `variants/example/` and edit the rosters. Nothing in the
code is football-specific: an MLS, NBA, NHL, MLB, or WNBA variant is just a different
`league.toml`. Keep a real league in its own repo and clone it into `variants/<name>/`;
everything under `variants/` except `example/` is ignored by this repo's git.

## Real results and past seasons

```sh
imperialism sync --variant nfl                      # current season -> games/2026.toml
imperialism sync --variant nfl --seasons 2016-2026  # backfill a range (or "2024,2025")
```

`sync` rewrites the season file from the feed (hand edits there are lost; keep manual
leagues in files without a `[source]`). ESPN's scoreboard covers NFL seasons back well
past 2016 and college football too. Only games between two teams on that season's
roster are kept: FBS-vs-FCS games, lower-division opponents and Pro Bowl squads are
skipped, and `sync` lists any Division I code it could not match so you can add an
alias or a team. Known gaps: the COVID seasons (2020 FBS, and the 2020 FCS season that
was played in spring 2021) have many cancelled games.

While serving, the current season is re-fetched every `poll_secs`; new finals land in
the file, the watcher reloads, and open pages animate the new results.

Games in progress are shown too. The server reads ESPN's current scoreboard (one small
request) every `live_poll_secs` while a game is on or about to start, and every five
minutes otherwise. Scores are pushed to open pages: the side panel lists each game with
its clock and what is at stake, and on the latest step every county of a trailing team
slowly alternates between its own color and the leader's, so you can see the land that
changes hands if the score holds. Ties and landless trailers only appear in the panel.
When a game goes final the live poll notices and triggers a season sync at once, so the
transfer animates in without waiting for the next `poll_secs`. `GET /api/live` returns
the current snapshot; `window.imperialism.setLive(snapshot)` feeds one into a page by hand.

Under the plain rule the league consolidates quickly: every loss hands over an entire
empire, so the number of teams holding land can only go down. A full NFL season ends
with a handful of empires; by Thanksgiving 2026 there were two. That is the classic
imperialism-map behaviour, not a bug. `loser_keeps_home` keeps every team alive but does
not slow the consolidation much.

## Static export

```sh
imperialism export --variant nfl --out site/index.html
```

writes one self-contained HTML file (CSS, JS, the map, and every season, all
compressed inline; about 1.2 MB for eleven NFL seasons). It opens from disk or any
static host, with the season picker and full history but no live updates.

## Live updates

The page keeps a Server-Sent Events connection open. Whenever the history grows,
viewers sitting at the latest step see the new results animate in one by one; viewers
scrubbing history get a "N new results" badge instead. Three ways to add a result:

```sh
# 1. CLI (appends to the season file; the running server picks it up within a second)
imperialism add-game --variant nfl --winner BUF --loser MIA --label "Week 5" --score 27-20

# 2. Edit games/<season>.toml in any editor and save.

# 3. HTTP, e.g. from a scraper or a bot
IMPERIALISM_TOKEN=secret imperialism serve --variant nfl
curl -X POST localhost:8080/api/games -H 'Authorization: Bearer secret' \
     -H 'Content-Type: application/json' \
     -d '{"date":"2026-10-11","label":"Week 5","winner":"BUF","loser":"MIA","score":[27,20]}'
```

Without `IMPERIALISM_TOKEN` the POST endpoint is open; the server warns at start-up.
`POST /api/games?season=2025` targets another season. Editing `league.toml` (new team,
new color) also hot-reloads.

## CLI

```
imperialism serve    --variant nfl [--host 0.0.0.0] [--port 8080]
imperialism sync     --variant nfl [--seasons 2016-2026]
imperialism export   --variant nfl --out imperialism.html
imperialism check    --variant fbs [--season 2026]   # validate, opening territory, history summary
imperialism render   --variant fcs [--step 12] --out map.svg
imperialism add-game --variant nfl --winner X --loser Y [--date D] [--label L] [--score 21-17] [--tie] [--note N]
imperialism live     --variant nfl                       # one scoreboard read as JSON: in progress, unsaved finals, next kick-off
```

Global flags: `--variant` (default `example`), `--variants-dir` (default `variants`),
`--data` (default `data/counties-10m.json`), `--season` (default: the league's current
season). `--variant` also accepts a path to a variant folder, so a results repo can be
run from anywhere: `imperialism serve --variant ../imperialism-nfl`.

## Keyboard

`←`/`→` step, `Home`/`End` jump, `Space` play/pause, `Esc` clear team highlight.
Playback and the arrow keys skip games that could not move any land (ties, or a loser
that already had nothing); those games stay on the slider and in the event panel.
Click a team on the map or in the standings to highlight its empire. The URL carries
`#season=2024&step=N`, so a specific moment can be linked.

## Development

```
cargo test                       # projection sanity tests
RUST_LOG=debug cargo run -- serve --variant example
```

Frontend files in `assets/` are embedded into the binary at compile time
(`include_str!`), so a release build is a single executable plus the `data/` and
`variants/` folders.

## Credits

Results from ESPN's public scoreboard API. County geometry from [us-atlas](https://github.com/topojson/us-atlas) (US Census
Bureau cartographic boundaries). Projection parameters follow
[d3-geo](https://github.com/d3/d3-geo)'s `geoAlbersUsa`.
