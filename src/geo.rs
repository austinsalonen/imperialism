//! Planar geometry helpers (shoelace area/centroid, point-in-polygon, SVG paths) and haversine.

pub fn ring_area_centroid(ring: &[(f64, f64)]) -> (f64, f64, f64) {
    // Returns (signed_area, cx, cy). Degenerate rings return the mean point.
    let n = ring.len();
    if n < 3 {
        let (sx, sy) = ring.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
        let n = n.max(1) as f64;
        return (0.0, sx / n, sy / n);
    }
    let mut a = 0.0;
    let mut cx = 0.0;
    let mut cy = 0.0;
    for i in 0..n {
        let (x0, y0) = ring[i];
        let (x1, y1) = ring[(i + 1) % n];
        let cross = x0 * y1 - x1 * y0;
        a += cross;
        cx += (x0 + x1) * cross;
        cy += (y0 + y1) * cross;
    }
    a *= 0.5;
    if a.abs() < 1e-12 {
        let (sx, sy) = ring.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
        return (0.0, sx / n as f64, sy / n as f64);
    }
    (a, cx / (6.0 * a), cy / (6.0 * a))
}

/// Area-weighted centroid over the exterior rings of each polygon. Returns (area, cx, cy).
pub fn polygons_area_centroid(polygons: &[Vec<Vec<(f64, f64)>>]) -> (f64, f64, f64) {
    let mut total = 0.0;
    let mut sx = 0.0;
    let mut sy = 0.0;
    for poly in polygons {
        if let Some(outer) = poly.first() {
            let (a, cx, cy) = ring_area_centroid(outer);
            let w = a.abs();
            total += w;
            sx += cx * w;
            sy += cy * w;
        }
    }
    if total <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    (total, sx / total, sy / total)
}

pub fn point_in_ring(ring: &[(f64, f64)], x: f64, y: f64) -> bool {
    let n = ring.len();
    let mut inside = false;
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (xi, yi) = ring[i];
        let (xj, yj) = ring[j];
        if ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub fn point_in_polygons(polygons: &[Vec<Vec<(f64, f64)>>], x: f64, y: f64) -> bool {
    polygons.iter().any(|poly| {
        let Some(outer) = poly.first() else { return false };
        point_in_ring(outer, x, y) && !poly[1..].iter().any(|hole| point_in_ring(hole, x, y))
    })
}

pub fn svg_path(polygons: &[Vec<Vec<(f64, f64)>>]) -> String {
    let mut s = String::new();
    for poly in polygons {
        for ring in poly {
            if ring.len() < 2 {
                continue;
            }
            for (i, (x, y)) in ring.iter().enumerate() {
                s.push(if i == 0 { 'M' } else { 'L' });
                s.push_str(&fmt1(*x));
                s.push(',');
                s.push_str(&fmt1(*y));
            }
            s.push('Z');
        }
    }
    s
}

fn fmt1(v: f64) -> String {
    let r = (v * 10.0).round() / 10.0;
    if r.fract() == 0.0 {
        format!("{}", r as i64)
    } else {
        format!("{r:.1}")
    }
}

/// Great-circle distance in kilometres.
pub fn haversine_km(lon1: f64, lat1: f64, lon2: f64, lat2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dphi = p2 - p1;
    let dl = (lon2 - lon1).to_radians();
    let a = (dphi / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * 6371.0 * a.sqrt().asin()
}
