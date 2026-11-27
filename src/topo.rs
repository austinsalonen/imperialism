//! Minimal TopoJSON decoder (enough for the us-atlas county/state files).

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize)]
struct RawTopology {
    transform: Option<Transform>,
    arcs: Vec<Vec<Vec<f64>>>,
    objects: HashMap<String, RawObject>,
}

#[derive(Deserialize)]
struct Transform {
    scale: [f64; 2],
    translate: [f64; 2],
}

#[derive(Deserialize)]
struct RawObject {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    geometries: Vec<RawGeometry>,
}

#[derive(Deserialize)]
struct RawGeometry {
    #[serde(rename = "type")]
    kind: String,
    id: Option<serde_json::Value>,
    #[serde(default)]
    properties: HashMap<String, serde_json::Value>,
    #[serde(default)]
    arcs: serde_json::Value,
}

/// A ring is a closed sequence of (lon, lat) points.
pub type Ring = Vec<(f64, f64)>;

/// One feature: a set of polygons, each polygon is a list of rings (first = exterior).
pub struct Feature {
    pub id: String,
    pub name: String,
    pub polygons: Vec<Vec<Ring>>,
    /// Absolute indexes of every arc this feature uses (shared arcs = shared borders).
    pub arcs: Vec<usize>,
}

pub struct Topology {
    arcs: Vec<Ring>,
    objects: HashMap<String, Vec<RawGeometry>>,
}

impl Topology {
    pub fn parse(json: &str) -> Result<Self> {
        let raw: RawTopology = serde_json::from_str(json).context("parsing TopoJSON")?;
        let arcs = raw
            .arcs
            .iter()
            .map(|arc| decode_arc(arc, raw.transform.as_ref()))
            .collect();
        let objects = raw
            .objects
            .into_iter()
            .map(|(k, o)| {
                if o.kind != "GeometryCollection" {
                    tracing::warn!("object {k} is a {}, expected GeometryCollection", o.kind);
                }
                (k, o.geometries)
            })
            .collect();
        Ok(Self { arcs, objects })
    }

    pub fn features(&self, object: &str) -> Result<Vec<Feature>> {
        let geoms = self
            .objects
            .get(object)
            .ok_or_else(|| anyhow!("TopoJSON has no object named {object:?}"))?;
        geoms.iter().map(|g| self.feature(g)).collect()
    }

    fn feature(&self, g: &RawGeometry) -> Result<Feature> {
        let id = match &g.id {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => String::new(),
        };
        let name = g
            .properties
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let mut arcs: Vec<usize> = Vec::new();
        let polygons = match g.kind.as_str() {
            "Polygon" => {
                let rings: Vec<Vec<i64>> = serde_json::from_value(g.arcs.clone())?;
                arcs.extend(rings.iter().flatten().map(|&i| abs_arc(i)));
                vec![rings.iter().map(|r| self.ring(r)).collect()]
            }
            "MultiPolygon" => {
                let polys: Vec<Vec<Vec<i64>>> = serde_json::from_value(g.arcs.clone())?;
                arcs.extend(polys.iter().flatten().flatten().map(|&i| abs_arc(i)));
                polys
                    .iter()
                    .map(|rings| rings.iter().map(|r| self.ring(r)).collect())
                    .collect()
            }
            other => {
                tracing::warn!("skipping geometry {id} of type {other}");
                vec![]
            }
        };
        arcs.sort_unstable();
        arcs.dedup();
        Ok(Feature { id, name, polygons, arcs })
    }

    fn ring(&self, arc_indexes: &[i64]) -> Ring {
        let mut out: Ring = Vec::new();
        for &ix in arc_indexes {
            let (arc, reverse) = if ix < 0 {
                (&self.arcs[(!ix) as usize], true)
            } else {
                (&self.arcs[ix as usize], false)
            };
            let mut pts: Vec<(f64, f64)> = arc.clone();
            if reverse {
                pts.reverse();
            }
            // Consecutive arcs share their endpoint; drop the duplicate.
            if !out.is_empty() && !pts.is_empty() {
                pts.remove(0);
            }
            out.extend(pts);
        }
        out
    }
}

fn abs_arc(i: i64) -> usize {
    if i < 0 {
        (!i) as usize
    } else {
        i as usize
    }
}

fn decode_arc(arc: &[Vec<f64>], transform: Option<&Transform>) -> Ring {
    let mut x = 0.0;
    let mut y = 0.0;
    arc.iter()
        .map(|p| {
            match transform {
                Some(t) => {
                    // Quantized + delta-encoded.
                    x += p[0];
                    y += p[1];
                    (x * t.scale[0] + t.translate[0], y * t.scale[1] + t.translate[1])
                }
                None => (p[0], p[1]),
            }
        })
        .collect()
}
