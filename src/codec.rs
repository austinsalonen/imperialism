//! gzip + base64 so JSON can ride inside the HTML page.

use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::io::Write;

pub fn gz_b64(text: &str) -> String {
    let mut enc = GzEncoder::new(Vec::new(), Compression::best());
    enc.write_all(text.as_bytes()).expect("in-memory write");
    let bytes = enc.finish().expect("gzip finish");
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Replace the `<!--DATA-->` slot in index.html with embedded blobs.
pub fn embed(html: &str, state_b64: &str, map_b64: Option<&str>, static_page: bool) -> String {
    let mut data = String::new();
    if static_page {
        data.push_str("<script>window.IMPERIALISM_STATIC = true;</script>\n");
    }
    if let Some(m) = map_b64 {
        data.push_str(&format!("<script id=\"map-gz\" type=\"text/plain\">{m}</script>\n"));
    }
    data.push_str(&format!("<script id=\"state-gz\" type=\"text/plain\">{state_b64}</script>\n<!--SEASONS-->"));
    html.replacen("<!--DATA-->", &data, 1)
}

/// A fully self-contained page: CSS, JS, map and every season's results inline.
/// `seasons` is (season, state_json); the first entry is shown on load.
pub fn static_page(seasons: &[(String, String)], map_json: &str) -> String {
    let html = include_str!("../assets/index.html")
        .replacen(
            r#"<link rel="stylesheet" href="/style.css">"#,
            &format!("<style>\n{}\n</style>", include_str!("../assets/style.css")),
            1,
        )
        .replacen(
            r#"<script src="/app.js"></script>"#,
            &format!("<script>\n{}\n</script>", include_str!("../assets/app.js")),
            1,
        );
    let mut extra = String::new();
    for (season, json) in seasons {
        extra.push_str(&format!(
            "<script id=\"state-gz-{season}\" type=\"text/plain\">{}</script>\n",
            gz_b64(json)
        ));
    }
    let first = seasons.first().map(|(_, j)| gz_b64(j)).unwrap_or_default();
    embed(&html, &first, Some(&gz_b64(map_json)), true).replacen("<!--SEASONS-->", &extra, 1)
}
