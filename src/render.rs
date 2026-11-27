//! Static SVG export of the map at a given step.

use crate::engine::{GameState, MapData};
use std::fmt::Write;

/// Regions smaller than this (map px^2, roughly three average counties) only get a label
/// when they are the team's biggest holding.
pub const MIN_LABEL_AREA: f64 = 150.0;

pub fn render_svg(map: &MapData, state: &GameState, step: usize) -> String {
    let owner = state.owners_at(step.min(state.steps.len()));
    let mut s = String::new();
    let _ = write!(
        s,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" font-family="system-ui, sans-serif">"##,
        w = map.width,
        h = map.height
    );
    s.push_str(r##"<rect width="100%" height="100%" fill="#0f141a"/>"##);
    s.push_str(r##"<g stroke="#0f141a" stroke-width="0.25" stroke-linejoin="round">"##);
    for (i, c) in map.counties.iter().enumerate() {
        let color = &state.teams[owner[i]].fill;
        let _ = write!(s, r##"<path d="{}" fill="{}"><title>{}, {}</title></path>"##, c.d, color, c.name, state.teams[owner[i]].name);
    }
    s.push_str("</g>");
    s.push_str(r##"<g fill="none" stroke="#e8edf2" stroke-opacity="0.55" stroke-width="0.8" stroke-linejoin="round">"##);
    for st in &map.states {
        let _ = write!(s, r##"<path d="{}"/>"##, st.d);
    }
    s.push_str("</g>");

    // One label per connected region a team controls (the largest region always, smaller ones if sizable).
    let regions = crate::engine::territories(map, &owner);
    let mut largest: Vec<f64> = vec![0.0; state.teams.len()];
    for r in &regions {
        largest[r.team] = largest[r.team].max(r.area);
    }
    s.push_str(r##"<g text-anchor="middle" font-weight="700" paint-order="stroke" stroke="#0f141a" stroke-width="2.5" stroke-linejoin="round" fill="#fff">"##);
    for r in &regions {
        if r.area < MIN_LABEL_AREA && r.area < largest[r.team] {
            continue;
        }
        let size = (6.0 + (r.area / 400.0).sqrt()).min(26.0);
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" font-size="{:.1}">{}</text>"#,
            r.x,
            r.y + size * 0.35,
            size,
            escape(&state.teams[r.team].abbr)
        );
    }
    s.push_str("</g>");

    let title = if step == 0 {
        format!("{} {} — opening map", state.league.name, state.league.season)
    } else {
        let st = &state.steps[step.min(state.steps.len()) - 1];
        format!(
            "{} {} — after {} ({} over {})",
            state.league.name,
            state.league.season,
            st.label,
            state.teams[st.winner].abbr,
            state.teams[st.loser].abbr
        )
    };
    let _ = write!(
        s,
        r##"<text x="12" y="{}" fill="#e8edf2" font-size="13" font-weight="600">{}</text>"##,
        map.height - 12.0,
        escape(&title)
    );
    s.push_str("</svg>");
    s
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
