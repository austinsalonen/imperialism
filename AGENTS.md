# Notes for agents working in this repo

* This is the template: engine, server, client, and the fictional `example` variant.
  Real leagues are separate (private) repos cloned into `variants/<name>/`, which is
  git-ignored here.
* To build a new league variant, follow `docs/new-variant.md` step by step. It covers
  the file format, the ESPN feed settings per league, and how to read `sync` output.
* `cargo test` and `cargo run --release -- check --variant example` must pass before
  committing. Frontend files in `assets/` are compiled into the binary; rebuild after
  editing them.
* Commit only when asked.
